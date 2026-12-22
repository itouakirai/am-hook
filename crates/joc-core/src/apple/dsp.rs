//! Apple 空间音频基础 DSP 原语：高速实数 FFT（SoA 分离实虚部 + wasm simd128）、
//! 零额外延迟非均匀分段立体声卷积器（NUPC）、二阶滤波器、全通去相关器、
//! 房间对齐/增益/窗、分数延迟线与听者四元数旋转。

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use core::arch::wasm32::*;
use std::f32::consts::PI as PI_F32;
use std::f64::consts::PI as PI_F64;
use std::sync::OnceLock;

use crate::{fail, ErrorKind, Result};

pub const SAMPLE_RATE: f32 = 48_000.0;

#[derive(Clone, Copy, Default)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    pub const fn conj(self) -> Self {
        Self { re: self.re, im: -self.im }
    }
}

/// 实数 FFT 打包的 SoA 频谱（长度 `HALF = N / 2`，`re[0]` 存 DC、`im[0]` 存 Nyquist，
/// `1..HALF` 存正频率实部/虚部）。长度恒为 2 的幂（4 的倍数），便于 16 字节对齐 SIMD。
#[inline(always)]
pub fn spectrum_mul_into(
    a_re: &[f32],
    a_im: &[f32],
    b_re: &[f32],
    b_im: &[f32],
    out_re: &mut [f32],
    out_im: &mut [f32],
) {
    let n = a_re.len();
    debug_assert!(n >= 4 && (n & 3) == 0);
    debug_assert_eq!(a_im.len(), n);
    debug_assert_eq!(b_re.len(), n);
    debug_assert_eq!(b_im.len(), n);
    debug_assert_eq!(out_re.len(), n);
    debug_assert_eq!(out_im.len(), n);

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    unsafe {
        let mut k = 0usize;
        while k < n {
            let ar = v128_load(a_re.as_ptr().add(k) as *const v128);
            let ai = v128_load(a_im.as_ptr().add(k) as *const v128);
            let br = v128_load(b_re.as_ptr().add(k) as *const v128);
            let bi = v128_load(b_im.as_ptr().add(k) as *const v128);
            let rr = f32x4_sub(f32x4_mul(ar, br), f32x4_mul(ai, bi));
            let ri = f32x4_add(f32x4_mul(ar, bi), f32x4_mul(ai, br));
            v128_store(out_re.as_mut_ptr().add(k) as *mut v128, rr);
            v128_store(out_im.as_mut_ptr().add(k) as *mut v128, ri);
            k += 4;
        }
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    {
        for k in 1..n {
            out_re[k] = a_re[k] * b_re[k] - a_im[k] * b_im[k];
            out_im[k] = a_re[k] * b_im[k] + a_im[k] * b_re[k];
        }
    }
    // DC 与 Nyquist 为纯实数，单独写入以覆盖 lane 0
    out_re[0] = a_re[0] * b_re[0];
    out_im[0] = a_im[0] * b_im[0];
}

/// SoA 打包频谱复数乘加：`acc += a * b`（`k = 0` 的 DC/Nyquist 分量按纯实数相乘）。
#[inline(always)]
pub fn spectrum_mac_into(
    a_re: &[f32],
    a_im: &[f32],
    b_re: &[f32],
    b_im: &[f32],
    acc_re: &mut [f32],
    acc_im: &mut [f32],
) {
    let n = a_re.len();
    debug_assert!(n >= 4 && (n & 3) == 0);
    debug_assert_eq!(a_im.len(), n);
    debug_assert_eq!(b_re.len(), n);
    debug_assert_eq!(b_im.len(), n);
    debug_assert_eq!(acc_re.len(), n);
    debug_assert_eq!(acc_im.len(), n);

    let dc = acc_re[0] + a_re[0] * b_re[0];
    let nyq = acc_im[0] + a_im[0] * b_im[0];

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    unsafe {
        let mut k = 0usize;
        while k < n {
            let ar = v128_load(a_re.as_ptr().add(k) as *const v128);
            let ai = v128_load(a_im.as_ptr().add(k) as *const v128);
            let br = v128_load(b_re.as_ptr().add(k) as *const v128);
            let bi = v128_load(b_im.as_ptr().add(k) as *const v128);
            let sr = v128_load(acc_re.as_ptr().add(k) as *const v128);
            let si = v128_load(acc_im.as_ptr().add(k) as *const v128);
            let rr = f32x4_add(sr, f32x4_sub(f32x4_mul(ar, br), f32x4_mul(ai, bi)));
            let ri = f32x4_add(si, f32x4_add(f32x4_mul(ar, bi), f32x4_mul(ai, br)));
            v128_store(acc_re.as_mut_ptr().add(k) as *mut v128, rr);
            v128_store(acc_im.as_mut_ptr().add(k) as *mut v128, ri);
            k += 4;
        }
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    {
        for k in 1..n {
            acc_re[k] += a_re[k] * b_re[k] - a_im[k] * b_im[k];
            acc_im[k] += a_re[k] * b_im[k] + a_im[k] * b_re[k];
        }
    }
    acc_re[0] = dc;
    acc_im[0] = nyq;
}

/// SoA 打包频谱差分乘加：`acc += a * (new_b - old_b)`（用于 BRIR 切换的增量交叉淡化）。
#[inline(always)]
pub fn spectrum_mac_delta_into(
    a_re: &[f32],
    a_im: &[f32],
    new_re: &[f32],
    new_im: &[f32],
    old_re: &[f32],
    old_im: &[f32],
    acc_re: &mut [f32],
    acc_im: &mut [f32],
) {
    let n = a_re.len();
    debug_assert!(n >= 4 && (n & 3) == 0);
    let dc = acc_re[0] + a_re[0] * (new_re[0] - old_re[0]);
    let nyq = acc_im[0] + a_im[0] * (new_im[0] - old_im[0]);

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    unsafe {
        let mut k = 0usize;
        while k < n {
            let ar = v128_load(a_re.as_ptr().add(k) as *const v128);
            let ai = v128_load(a_im.as_ptr().add(k) as *const v128);
            let br = f32x4_sub(
                v128_load(new_re.as_ptr().add(k) as *const v128),
                v128_load(old_re.as_ptr().add(k) as *const v128),
            );
            let bi = f32x4_sub(
                v128_load(new_im.as_ptr().add(k) as *const v128),
                v128_load(old_im.as_ptr().add(k) as *const v128),
            );
            let sr = v128_load(acc_re.as_ptr().add(k) as *const v128);
            let si = v128_load(acc_im.as_ptr().add(k) as *const v128);
            let rr = f32x4_add(sr, f32x4_sub(f32x4_mul(ar, br), f32x4_mul(ai, bi)));
            let ri = f32x4_add(si, f32x4_add(f32x4_mul(ar, bi), f32x4_mul(ai, br)));
            v128_store(acc_re.as_mut_ptr().add(k) as *mut v128, rr);
            v128_store(acc_im.as_mut_ptr().add(k) as *mut v128, ri);
            k += 4;
        }
    }
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    {
        for k in 1..n {
            let br = new_re[k] - old_re[k];
            let bi = new_im[k] - old_im[k];
            acc_re[k] += a_re[k] * br - a_im[k] * bi;
            acc_im[k] += a_re[k] * bi + a_im[k] * br;
        }
    }
    acc_re[0] = dc;
    acc_im[0] = nyq;
}

/// 分离实虚部（SoA）基 2 复数 FFT（内部供 `RealFft` 使用；`size` 为 2 的幂且 >= 8）。
#[derive(Clone)]
struct SplitComplexFft {
    n: usize,
    reverse: Vec<usize>,
    /// 每级连续存储的旋转因子（正变换 `exp(-2πi j / len)`）
    stage_re: Vec<Vec<f32>>,
    stage_im: Vec<Vec<f32>>,
}

impl SplitComplexFft {
    fn new(n: usize) -> Self {
        assert!(n >= 8 && n.is_power_of_two());
        let mut reverse = vec![0usize; n];
        let bits = n.trailing_zeros();
        for (i, slot) in reverse.iter_mut().enumerate() {
            *slot = i.reverse_bits() >> (usize::BITS - bits);
        }
        let mut stage_re = Vec::new();
        let mut stage_im = Vec::new();
        let mut half = 8usize;
        while half < n {
            let len = half * 2;
            let mut wr = Vec::with_capacity(half);
            let mut wi = Vec::with_capacity(half);
            for j in 0..half {
                let angle = -2.0 * PI_F64 * (j as f64) / (len as f64);
                wr.push(angle.cos() as f32);
                wi.push(angle.sin() as f32);
            }
            stage_re.push(wr);
            stage_im.push(wi);
            half <<= 1;
        }
        Self { n, reverse, stage_re, stage_im }
    }

    /// 原地正向或逆向（未归一化）复数 FFT。
    #[inline]
    fn transform(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = self.n;
        debug_assert_eq!(re.len(), n);
        debug_assert_eq!(im.len(), n);

        // 位反转重排
        for i in 0..n {
            let r = self.reverse[i];
            if r > i {
                re.swap(i, r);
                im.swap(i, r);
            }
        }

        // 融合前三级（len = 2, 4, 8），无查表且全部展开在寄存器内
        let mut base = 0usize;
        while base < n {
            // len = 2
            let (r0, i0) = (re[base], im[base]);
            let (r1, i1) = (re[base + 1], im[base + 1]);
            let (r2, i2) = (re[base + 2], im[base + 2]);
            let (r3, i3) = (re[base + 3], im[base + 3]);
            let (r4, i4) = (re[base + 4], im[base + 4]);
            let (r5, i5) = (re[base + 5], im[base + 5]);
            let (r6, i6) = (re[base + 6], im[base + 6]);
            let (r7, i7) = (re[base + 7], im[base + 7]);

            let a0r = r0 + r1; let a0i = i0 + i1;
            let a1r = r0 - r1; let a1i = i0 - i1;
            let a2r = r2 + r3; let a2i = i2 + i3;
            let a3r = r2 - r3; let a3i = i2 - i3;
            let a4r = r4 + r5; let a4i = i4 + i5;
            let a5r = r4 - r5; let a5i = i4 - i5;
            let a6r = r6 + r7; let a6i = i6 + i7;
            let a7r = r6 - r7; let a7i = i6 - i7;

            // len = 4 (j=0: w=1, j=1: w=-i fwd / +i inv)
            let b0r = a0r + a2r; let b0i = a0i + a2i;
            let b2r = a0r - a2r; let b2i = a0i - a2i;
            let b4r = a4r + a6r; let b4i = a4i + a6i;
            let b6r = a4r - a6r; let b6i = a4i - a6i;
            let (b1r, b1i, b3r, b3i, b5r, b5i, b7r, b7i) = if inverse {
                (
                    a1r - a3i, a1i + a3r, a1r + a3i, a1i - a3r,
                    a5r - a7i, a5i + a7r, a5r + a7i, a5i - a7r,
                )
            } else {
                (
                    a1r + a3i, a1i - a3r, a1r - a3i, a1i + a3r,
                    a5r + a7i, a5i - a7r, a5r - a7i, a5i + a7r,
                )
            };

            // len = 8 (w1 = c*(1,-1), w2 = (0,-1), w3 = c*(-1,-1) for fwd)
            const C: f32 = core::f32::consts::FRAC_1_SQRT_2;
            re[base] = b0r + b4r; im[base] = b0i + b4i;
            re[base + 4] = b0r - b4r; im[base + 4] = b0i - b4i;
            if inverse {
                let t1r = C * (b5r - b5i); let t1i = C * (b5r + b5i);
                let t3r = C * (-b7r - b7i); let t3i = C * (b7r - b7i);
                re[base + 1] = b1r + t1r; im[base + 1] = b1i + t1i;
                re[base + 5] = b1r - t1r; im[base + 5] = b1i - t1i;
                re[base + 2] = b2r - b6i; im[base + 2] = b2i + b6r;
                re[base + 6] = b2r + b6i; im[base + 6] = b2i - b6r;
                re[base + 3] = b3r + t3r; im[base + 3] = b3i + t3i;
                re[base + 7] = b3r - t3r; im[base + 7] = b3i - t3i;
            } else {
                let t1r = C * (b5r + b5i); let t1i = C * (b5i - b5r);
                let t3r = C * (b7i - b7r); let t3i = C * (-b7r - b7i);
                re[base + 1] = b1r + t1r; im[base + 1] = b1i + t1i;
                re[base + 5] = b1r - t1r; im[base + 5] = b1i - t1i;
                re[base + 2] = b2r + b6i; im[base + 2] = b2i - b6r;
                re[base + 6] = b2r - b6i; im[base + 6] = b2i + b6r;
                re[base + 3] = b3r + t3r; im[base + 3] = b3i + t3i;
                re[base + 7] = b3r - t3r; im[base + 7] = b3i - t3i;
            }
            base += 8;
        }

        // 后续级（half >= 8，可整组 4-wide f32x4 SIMD）
        let mut half = 8usize;
        for (wr, wi) in self.stage_re.iter().zip(self.stage_im.iter()) {
            let len = half << 1;
            let mut start = 0usize;
            while start < n {
                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                unsafe {
                    let mut j = 0usize;
                    while j < half {
                        let a_ptr_r = re.as_ptr().add(start + j) as *const v128;
                        let a_ptr_i = im.as_ptr().add(start + j) as *const v128;
                        let b_ptr_r = re.as_ptr().add(start + j + half) as *const v128;
                        let b_ptr_i = im.as_ptr().add(start + j + half) as *const v128;
                        let ar = v128_load(a_ptr_r);
                        let ai = v128_load(a_ptr_i);
                        let br = v128_load(b_ptr_r);
                        let bi = v128_load(b_ptr_i);
                        let w_r = v128_load(wr.as_ptr().add(j) as *const v128);
                        let w_i = v128_load(wi.as_ptr().add(j) as *const v128);
                        let (tr, ti) = if inverse {
                            (
                                f32x4_add(f32x4_mul(w_r, br), f32x4_mul(w_i, bi)),
                                f32x4_sub(f32x4_mul(w_r, bi), f32x4_mul(w_i, br)),
                            )
                        } else {
                            (
                                f32x4_sub(f32x4_mul(w_r, br), f32x4_mul(w_i, bi)),
                                f32x4_add(f32x4_mul(w_r, bi), f32x4_mul(w_i, br)),
                            )
                        };
                        v128_store(re.as_mut_ptr().add(start + j) as *mut v128, f32x4_add(ar, tr));
                        v128_store(im.as_mut_ptr().add(start + j) as *mut v128, f32x4_add(ai, ti));
                        v128_store(re.as_mut_ptr().add(start + j + half) as *mut v128, f32x4_sub(ar, tr));
                        v128_store(im.as_mut_ptr().add(start + j + half) as *mut v128, f32x4_sub(ai, ti));
                        j += 4;
                    }
                }
                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                {
                    for j in 0..half {
                        let ar = re[start + j];
                        let ai = im[start + j];
                        let br = re[start + j + half];
                        let bi = im[start + j + half];
                        let w_r = wr[j];
                        let w_i = wi[j];
                        let (tr, ti) = if inverse {
                            (w_r * br + w_i * bi, w_r * bi - w_i * br)
                        } else {
                            (w_r * br - w_i * bi, w_r * bi + w_i * br)
                        };
                        re[start + j] = ar + tr;
                        im[start + j] = ai + ti;
                        re[start + j + half] = ar - tr;
                        im[start + j + half] = ai - ti;
                    }
                }
                start += len;
            }
            half = len;
        }
    }
}

/// 高速实数 FFT（通过 `N/2` 点 SoA 复数 FFT + 正/逆解包旋转因子实现）。
/// `N` 为 2 的幂且 `>= 16`；频谱按 `re[0]=DC, im[0]=Nyquist, 1..N/2` 紧凑存储。
#[derive(Clone)]
pub struct RealFft {
    n: usize,
    half: usize,
    cfft: SplitComplexFft,
    tw_re: Vec<f32>,
    tw_im: Vec<f32>,
    inv_scale: f32,
}

impl RealFft {
    pub fn new(n: usize) -> Self {
        assert!(n >= 16 && n.is_power_of_two());
        let half = n / 2;
        let mut tw_re = Vec::with_capacity(half / 2 + 1);
        let mut tw_im = Vec::with_capacity(half / 2 + 1);
        for k in 0..=half / 2 {
            let angle = -2.0 * PI_F64 * (k as f64) / (n as f64);
            tw_re.push(angle.cos() as f32);
            tw_im.push(angle.sin() as f32);
        }
        Self {
            n,
            half,
            cfft: SplitComplexFft::new(half),
            tw_re,
            tw_im,
            inv_scale: 1.0 / (n as f32),
        }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    pub fn half(&self) -> usize {
        self.half
    }

    /// 前半段为实数输入（长度 `N/2`），后半段自动补零（卷积前向 FFT 专用）。
    pub fn forward_zero_padded(&self, input_half: &[f32], out_re: &mut [f32], out_im: &mut [f32]) {
        let half = self.half;
        let quarter = half / 2;
        debug_assert_eq!(input_half.len(), half);
        debug_assert_eq!(out_re.len(), half);
        debug_assert_eq!(out_im.len(), half);

        for i in 0..quarter {
            out_re[i] = input_half[2 * i];
            out_im[i] = input_half[2 * i + 1];
        }
        out_re[quarter..half].fill(0.0);
        out_im[quarter..half].fill(0.0);
        self.finish_forward(out_re, out_im);
    }

    /// 完整实数输入（长度 `N`）的前向 RFFT。
    pub fn forward(&self, input: &[f32], out_re: &mut [f32], out_im: &mut [f32]) {
        let half = self.half;
        debug_assert_eq!(input.len(), self.n);
        debug_assert_eq!(out_re.len(), half);
        debug_assert_eq!(out_im.len(), half);

        for i in 0..half {
            out_re[i] = input[2 * i];
            out_im[i] = input[2 * i + 1];
        }
        self.finish_forward(out_re, out_im);
    }

    fn finish_forward(&self, re: &mut [f32], im: &mut [f32]) {
        let half = self.half;
        let quarter = half / 2;
        self.cfft.transform(re, im, false);

        let z0r = re[0];
        let z0i = im[0];
        re[0] = z0r + z0i;
        im[0] = z0r - z0i;

        for k in 1..quarter {
            let m = half - k;
            let zr = re[k];
            let zi = im[k];
            let cr = re[m];
            let ci = im[m];
            let er = 0.5 * (zr + cr);
            let ei = 0.5 * (zi - ci);
            let or = 0.5 * (zi + ci);
            let oi = 0.5 * (cr - zr);
            let wr = self.tw_re[k];
            let wi = self.tw_im[k];
            let tr = wr * or - wi * oi;
            let ti = wr * oi + wi * or;
            re[k] = er + tr;
            im[k] = ei + ti;
            re[m] = er - tr;
            im[m] = ti - ei;
        }
        // k = quarter: W = -i
        im[quarter] = -im[quarter];
    }

    /// 逆向 RFFT（原地使用 `work_re` / `work_im` 作为暂存缓冲），写出 `N` 个归一化实数样本。
    pub fn inverse(
        &self,
        in_re: &[f32],
        in_im: &[f32],
        work_re: &mut [f32],
        work_im: &mut [f32],
        out: &mut [f32],
    ) {
        let half = self.half;
        let quarter = half / 2;
        debug_assert_eq!(in_re.len(), half);
        debug_assert_eq!(in_im.len(), half);
        debug_assert_eq!(work_re.len(), half);
        debug_assert_eq!(work_im.len(), half);
        debug_assert_eq!(out.len(), self.n);

        // 打包时省略 0.5 因子，统一在末尾乘 `inv_scale = 1 / N`
        let dc = in_re[0];
        let nyq = in_im[0];
        work_re[0] = dc + nyq;
        work_im[0] = dc - nyq;

        for k in 1..quarter {
            let m = half - k;
            let ar = in_re[k];
            let ai = in_im[k];
            let br = in_re[m];
            let bi = in_im[m];
            let er = ar + br;
            let ei = ai - bi;
            let dr = ar - br;
            let di = ai + bi;
            let wr = self.tw_re[k];
            let wi = self.tw_im[k];
            // conj(W_k) * D[k]
            let or = wr * dr + wi * di;
            let oi = wr * di - wi * dr;
            work_re[k] = er - oi;
            work_im[k] = ei + or;
            work_re[m] = er + oi;
            work_im[m] = or - ei;
        }
        // k = quarter: 2 * conj(X[quarter])
        work_re[quarter] = 2.0 * in_re[quarter];
        work_im[quarter] = -2.0 * in_im[quarter];

        self.cfft.transform(work_re, work_im, true);
        let scale = self.inv_scale;
        for i in 0..half {
            out[2 * i] = work_re[i] * scale;
            out[2 * i + 1] = work_im[i] * scale;
        }
    }
}

/// 单个非均匀静态卷积层级（单声道输入 -> 双耳立体声输出，自动跳过全零 IR 分段）。
struct StaticStereoTier {
    block: usize,
    half: usize,
    fft: RealFft,
    active_partitions: Vec<usize>,
    /// 每有效分段的左/右耳频谱（连续扁平数组：`active_idx * half .. +half`）
    left_re: Vec<f32>,
    left_im: Vec<f32>,
    right_re: Vec<f32>,
    right_im: Vec<f32>,
    /// 输入历史环形频谱（槽数 `ring_len = max_p + 1`）
    ring_len: usize,
    head: usize,
    hist_re: Vec<f32>,
    hist_im: Vec<f32>,
    /// 左右耳重叠相加尾段（长度 `block`）
    overlap_l: Vec<f32>,
    overlap_r: Vec<f32>,
    /// 复用暂存缓冲
    acc_re: Vec<f32>,
    acc_im: Vec<f32>,
    work_re: Vec<f32>,
    work_im: Vec<f32>,
    time_out: Vec<f32>,
    /// 当前准备输出的 `block` 样本块
    out_l: Vec<f32>,
    out_r: Vec<f32>,
}

impl StaticStereoTier {
    fn new(block: usize, ir_start: usize, ir_end: usize, left: &[f32], right: &[f32]) -> Option<Self> {
        let max_len = left.len().max(right.len());
        let end = ir_end.min(max_len);
        if ir_start >= end {
            return None;
        }
        let half = block; // FFT size = 2 * block, half = block
        let total_p = (end - ir_start).div_ceil(block);
        let fft = RealFft::new(2 * block);
        let mut active_partitions = Vec::new();
        let mut left_re = Vec::new();
        let mut left_im = Vec::new();
        let mut right_re = Vec::new();
        let mut right_im = Vec::new();
        let mut pad = vec![0.0f32; block];
        let mut tmp_re = vec![0.0f32; half];
        let mut tmp_im = vec![0.0f32; half];
        let mut max_p = 0usize;

        for p in 0..total_p {
            let start = ir_start + p * block;
            let l_end = (start + block).min(left.len());
            let r_end = (start + block).min(right.len());
            let l_nz = start < l_end && left[start..l_end].iter().any(|&v| v != 0.0);
            let r_nz = start < r_end && right[start..r_end].iter().any(|&v| v != 0.0);
            if !l_nz && !r_nz {
                continue;
            }
            active_partitions.push(p);
            max_p = p;

            pad.fill(0.0);
            if start < l_end {
                pad[..l_end - start].copy_from_slice(&left[start..l_end]);
            }
            fft.forward_zero_padded(&pad, &mut tmp_re, &mut tmp_im);
            left_re.extend_from_slice(&tmp_re);
            left_im.extend_from_slice(&tmp_im);

            pad.fill(0.0);
            if start < r_end {
                pad[..r_end - start].copy_from_slice(&right[start..r_end]);
            }
            fft.forward_zero_padded(&pad, &mut tmp_re, &mut tmp_im);
            right_re.extend_from_slice(&tmp_re);
            right_im.extend_from_slice(&tmp_im);
        }
        if active_partitions.is_empty() {
            return None;
        }
        let ring_len = max_p + 1;
        Some(Self {
            block,
            half,
            fft,
            active_partitions,
            left_re,
            left_im,
            right_re,
            right_im,
            ring_len,
            head: 0,
            hist_re: vec![0.0; ring_len * half],
            hist_im: vec![0.0; ring_len * half],
            overlap_l: vec![0.0; block],
            overlap_r: vec![0.0; block],
            acc_re: vec![0.0; half],
            acc_im: vec![0.0; half],
            work_re: vec![0.0; half],
            work_im: vec![0.0; half],
            time_out: vec![0.0; 2 * block],
            out_l: vec![0.0; block],
            out_r: vec![0.0; block],
        })
    }

    fn reset(&mut self) {
        self.hist_re.fill(0.0);
        self.hist_im.fill(0.0);
        self.overlap_l.fill(0.0);
        self.overlap_r.fill(0.0);
        self.out_l.fill(0.0);
        self.out_r.fill(0.0);
        self.head = 0;
    }

    fn process_block(&mut self, input: &[f32]) {
        let half = self.half;
        let block = self.block;
        let h_off = self.head * half;
        self.fft.forward_zero_padded(
            input,
            &mut self.hist_re[h_off..h_off + half],
            &mut self.hist_im[h_off..h_off + half],
        );

        // 左耳
        self.acc_re.fill(0.0);
        self.acc_im.fill(0.0);
        for (i, &p) in self.active_partitions.iter().enumerate() {
            let slot = (self.head + self.ring_len - p) % self.ring_len;
            let s_off = slot * half;
            let f_off = i * half;
            spectrum_mac_into(
                &self.hist_re[s_off..s_off + half],
                &self.hist_im[s_off..s_off + half],
                &self.left_re[f_off..f_off + half],
                &self.left_im[f_off..f_off + half],
                &mut self.acc_re,
                &mut self.acc_im,
            );
        }
        self.fft.inverse(&self.acc_re, &self.acc_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
        for i in 0..block {
            self.out_l[i] = self.time_out[i] + self.overlap_l[i];
            self.overlap_l[i] = self.time_out[block + i];
        }

        // 右耳
        self.acc_re.fill(0.0);
        self.acc_im.fill(0.0);
        for (i, &p) in self.active_partitions.iter().enumerate() {
            let slot = (self.head + self.ring_len - p) % self.ring_len;
            let s_off = slot * half;
            let f_off = i * half;
            spectrum_mac_into(
                &self.hist_re[s_off..s_off + half],
                &self.hist_im[s_off..s_off + half],
                &self.right_re[f_off..f_off + half],
                &self.right_im[f_off..f_off + half],
                &mut self.acc_re,
                &mut self.acc_im,
            );
        }
        self.fft.inverse(&self.acc_re, &self.acc_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
        for i in 0..block {
            self.out_r[i] = self.time_out[i] + self.overlap_r[i];
            self.overlap_r[i] = self.time_out[block + i];
        }

        self.head = (self.head + 1) % self.ring_len;
    }
}

/// 零额外延迟非均匀分段立体声卷积器（用于静态后期混响，三层：128 / 512 / 2048）。
/// 与逐样本直接卷积在 `lag = 0` 下完全对齐，自动跳过全零 IR 前导分段。
pub struct StereoStaticConvolver {
    tier0: Option<StaticStereoTier>,
    tier1: Option<StaticStereoTier>,
    tier2: Option<StaticStereoTier>,
    input_ring: [f32; 2048],
    pos_512: usize,
    pos_2048: usize,
}

impl StereoStaticConvolver {
    pub const BLOCK: usize = 128;

    pub fn new(left: &[f32], right: &[f32]) -> Result<Self> {
        if left.is_empty() || right.is_empty() {
            return fail(ErrorKind::InvalidArgument, "apple", "Empty stereo impulse response");
        }
        let max_len = left.len().max(right.len());
        Ok(Self {
            tier0: StaticStereoTier::new(128, 0, 512, left, right),
            tier1: StaticStereoTier::new(512, 512, 2048, left, right),
            tier2: StaticStereoTier::new(2048, 2048, max_len, left, right),
            input_ring: [0.0; 2048],
            pos_512: 0,
            pos_2048: 0,
        })
    }

    pub fn reset(&mut self) {
        if let Some(t) = self.tier0.as_mut() {
            t.reset();
        }
        if let Some(t) = self.tier1.as_mut() {
            t.reset();
        }
        if let Some(t) = self.tier2.as_mut() {
            t.reset();
        }
        self.input_ring.fill(0.0);
        self.pos_512 = 0;
        self.pos_2048 = 0;
    }

    /// 处理一个 128 样本单声道块，输出与 `input` 零额外延迟对齐的立体声 128 样本块。
    pub fn process_block_128(
        &mut self,
        input: &[f32; Self::BLOCK],
        out_l: &mut [f32; Self::BLOCK],
        out_r: &mut [f32; Self::BLOCK],
    ) {
        let p2 = self.pos_2048;
        let p1 = self.pos_512;
        self.input_ring[p2..p2 + 128].copy_from_slice(input);

        if let Some(t0) = self.tier0.as_mut() {
            t0.process_block(input);
            out_l.copy_from_slice(&t0.out_l);
            out_r.copy_from_slice(&t0.out_r);
        } else {
            out_l.fill(0.0);
            out_r.fill(0.0);
        }
        if let Some(t1) = self.tier1.as_ref() {
            for i in 0..128 {
                out_l[i] += t1.out_l[p1 + i];
                out_r[i] += t1.out_r[p1 + i];
            }
        }
        if let Some(t2) = self.tier2.as_ref() {
            for i in 0..128 {
                out_l[i] += t2.out_l[p2 + i];
                out_r[i] += t2.out_r[p2 + i];
            }
        }

        let next_p1 = (p1 + 128) & 511;
        let next_p2 = (p2 + 128) & 2047;
        self.pos_512 = next_p1;
        self.pos_2048 = next_p2;

        if next_p1 == 0 {
            if let Some(t1) = self.tier1.as_mut() {
                let start = (next_p2 + 2048 - 512) & 2047;
                t1.process_block(&self.input_ring[start..start + 512]);
            }
        }
        if next_p2 == 0 {
            if let Some(t2) = self.tier2.as_mut() {
                t2.process_block(&self.input_ring);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    pub fn lfe_lowpass(hz: f32, rate: f32) -> Result<Self> {
        if !hz.is_finite() || hz <= 0.0 || !rate.is_finite() || rate <= 0.0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid LFE lowpass frequency");
        }
        let w = f64::from(((hz + hz) / rate).min(0.99f32)) * PI_F64;
        let c = w.cos();
        let alpha = w.sin() / (2.0 * f64::from(0.70710677f32));
        let a0 = 1.0 + alpha;
        Ok(Self {
            b0: (1.0 - c) / (2.0 * a0),
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / (2.0 * a0),
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        })
    }

    /// 直接给定系数（Scotty 分频的一阶节：`b2 = a2 = 0`）。
    pub const fn from_coefficients(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self { b0, b1, b2, a1, a2, z1: 0.0, z2: 0.0 }
    }

    /// RBJ 高架滤波器（斜率 S = 1）。
    pub fn high_shelf(hz: f64, db: f64, rate: f64) -> Self {
        let a = 10f64.powf(db / 40.0);
        let w = 2.0 * PI_F64 * hz / rate;
        let c = w.cos();
        let beta = w.sin() * (2.0 * a).sqrt();
        let a0 = (a + 1.0) - (a - 1.0) * c + beta;
        Self::from_coefficients(
            a * ((a + 1.0) + (a - 1.0) * c + beta) / a0,
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c) / a0,
            a * ((a + 1.0) + (a - 1.0) * c - beta) / a0,
            2.0 * ((a - 1.0) - (a + 1.0) * c) / a0,
            ((a + 1.0) - (a - 1.0) * c - beta) / a0,
        )
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let xd = f64::from(x);
        let y = self.b0 * xd + self.z1;
        self.z1 = self.b1 * xd - self.a1 * y + self.z2;
        self.z2 = self.b2 * xd - self.a2 * y;
        y as f32
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

pub struct AllpassComb {
    history: Vec<f32>,
    position: usize,
}

impl AllpassComb {
    pub fn new(delay: usize) -> Self {
        Self { history: vec![0.0; delay], position: 0 }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let d = self.history[self.position];
        let v = x - 0.3f32 * d;
        self.history[self.position] = v;
        self.position += 1;
        if self.position == self.history.len() {
            self.position = 0;
        }
        d + 0.3f32 * v
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.position = 0;
    }
}

/// 后期混响发送去相关器（AudioDSP 0x566F34，每通道三级全通梳状滤波）。
pub struct AppleRoomDecorrelation {
    filters: [AllpassComb; 3],
    enabled: bool,
}

impl AppleRoomDecorrelation {
    const DELAYS: [[usize; 3]; 25] = [
        [2, 1, 1], [19, 33, 15], [37, 30, 26], [67, 105, 48], [148, 192, 26],
        [108, 96, 70], [229, 25, 147], [41, 7, 101], [62, 42, 62], [53, 158, 45],
        [90, 7, 216], [7, 6, 6], [134, 70, 61], [14, 45, 12], [175, 67, 142],
        [4, 9, 17], [76, 84, 51], [60, 52, 4], [76, 121, 128], [16, 22, 25],
        [133, 49, 42], [46, 35, 85], [130, 46, 222], [68, 69, 14], [175, 93, 17],
    ];

    pub fn new(element: usize, ordinal: usize, enabled: bool) -> Self {
        let d = Self::DELAYS[(element % 25 + ordinal % 25) % 25];
        Self {
            filters: [AllpassComb::new(d[0]), AllpassComb::new(d[1]), AllpassComb::new(d[2])],
            enabled,
        }
    }

    #[inline]
    pub fn process(&mut self, mut gained_send: f32) -> f32 {
        if self.enabled {
            for f in &mut self.filters {
                gained_send = f.process(gained_send);
            }
        }
        gained_send
    }

    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.reset();
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomGains {
    pub dry: f32,
    pub wet: f32,
}

impl AppleRoomGains {
    pub fn from_drr(drr_db: f32, blend: f32) -> Result<Self> {
        if !drr_db.is_finite() || !blend.is_finite() || !(0.0..=1.0).contains(&blend) {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid room DRR or blend");
        }
        let g = 10.0f32.powf(drr_db / 20.0);
        if !g.is_finite() || !(g * g).is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Room DRR outside supported numeric range");
        }
        let n = if g == 1.0 {
            1.0
        } else {
            (1.0 / (blend + (1.0 - blend) * (g * g).max(0.0001f32))).sqrt()
        };
        Ok(Self { dry: (1.0 - blend).sqrt() * (g * n), wet: blend.sqrt() * n })
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomWindows {
    pub split: usize,
    pub overlap: usize,
}

impl AppleRoomWindows {
    pub fn fallback(early_length: usize, late_length: usize) -> Result<Self> {
        if early_length == 0 || late_length == 0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Empty room IR");
        }
        Ok(Self {
            split: early_length,
            overlap: if late_length > early_length { early_length.min(100) } else { 0 },
        })
    }

    fn rise(&self, i: usize) -> f32 {
        (0.5 - 0.5 * (PI_F64 * ((i + 1) as f64) / ((self.overlap + 1) as f64)).cos()) as f32
    }

    pub fn early(&self, taps: &mut [f32]) {
        for i in 0..self.overlap {
            taps[self.split - self.overlap + i] *= self.rise(self.overlap - 1 - i);
        }
    }

    pub fn late(&self, taps: &mut [f32]) {
        let start = self.split - self.overlap;
        taps[..start].fill(0.0);
        for i in 0..self.overlap {
            if start + i >= taps.len() {
                break;
            }
            taps[start + i] *= self.rise(i);
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomAlignment {
    pub target: usize,
    pub direct_padding: usize,
    pub room_padding: usize,
}

impl AppleRoomAlignment {
    pub fn headphone(hrir_modeling_delay: usize, early_modeling_delay: usize) -> Self {
        let direct = hrir_modeling_delay + 5;
        let target = direct.max(early_modeling_delay);
        Self { target, direct_padding: target - direct, room_padding: target - early_modeling_delay }
    }

    pub fn prepend(taps: &mut Vec<f32>, delay: usize) {
        if delay != 0 {
            let mut out = vec![0.0f32; delay + taps.len()];
            out[delay..].copy_from_slice(taps);
            *taps = out;
        }
    }
}

/// 11 tap、128 相位、截止 0.9、80 dB Kaiser 窗的多相分数延迟原型（AudioDSP 0x18a91c）。
pub fn directional_delay_prototype() -> &'static [f32; 1409] {
    static PROTO: OnceLock<[f32; 1409]> = OnceLock::new();
    PROTO.get_or_init(|| {
        let i0 = |x: f64| -> f64 {
            let q = x * x / 4.0;
            let mut sum = 1.0;
            let mut term = 1.0;
            for k in 1..64 {
                term *= q / ((k * k) as f64);
                sum += term;
                if term < sum * 1e-16 {
                    break;
                }
            }
            sum
        };
        let mut p = [0.0f32; 1409];
        let beta = (80.0 - 8.7) * 0.1102;
        let norm = i0(beta);
        for i in 1..1408 {
            let pos = ((i as i32 - 1 - 703) as f64) / 703.0;
            let window = (i0(beta * (1.0 - pos * pos).max(0.0).sqrt()) / norm) as f32;
            let x = 0.9 * PI_F64 * ((i as i32 - 704) as f64) / 128.0;
            p[i] = if i == 704 { 0.9f32 } else { (0.9 * x.sin() / x * f64::from(window)) as f32 };
        }
        p
    })
}

/// 预转置的 128 相位 × 12 抽头（升序排列，第 12 项补 0）连续系数表，供分数延迟线 3 条 f32x4 SIMD 乘加使用。
fn directional_delay_taps() -> &'static [[f32; 12]; 128] {
    static TAPS: OnceLock<[[f32; 12]; 128]> = OnceLock::new();
    TAPS.get_or_init(|| {
        let prototype = directional_delay_prototype();
        let mut table = [[0.0f32; 12]; 128];
        for (phase, row) in table.iter_mut().enumerate() {
            for k in 0..11 {
                row[k] = prototype[128 - phase + 128 * (10 - k)];
            }
        }
        table
    })
}

pub fn bake_directional_delay(input: &[f32], delay: f32) -> Result<Vec<f32>> {
    if !delay.is_finite() || !(0.0..=65536.0).contains(&delay) {
        return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay");
    }
    let prototype = directional_delay_prototype();
    let q = ((delay + 11.0f32) * 1024.0f32 + 0.5f32) as i32 + 4 - 512;
    let phase = ((q & 1023) >> 3) as usize;
    let offset = ((q >> 10) - 10) as usize;
    let mut output = vec![0.0f32; input.len() + offset + 10];
    for (i, &sample) in input.iter().enumerate() {
        for k in 0..11 {
            output[i + offset + k] += sample * prototype[128 - phase + 128 * k];
        }
    }
    Ok(output)
}

/// 动态方向分数延迟线（AudioDSP DelayLine type7，8 样本子块指数平滑，镜像环缓冲 + 缓存平滑系数）。
pub struct AppleDirectionalDelay {
    maximum: usize,
    ring_len: usize,
    position: usize,
    /// 双倍镜像历史缓冲，确保 `history[pos - delay_off - 10 ..= pos - delay_off]` 恒连续可读
    history: Vec<f32>,
    subblock: usize,
    target: f32,
    current: f32,
    smoothing: f32,
    /// 预计算的 `smoothing.powf(subblock as f32)`，消除音频热路径上的 `powf` 调用
    subblock_coeff: f32,
    reset_flag: bool,
}

impl AppleDirectionalDelay {
    pub fn new(max_delay: usize, subblock_frames: usize) -> Result<Self> {
        if max_delay > 65536 {
            return fail(ErrorKind::InvalidArgument, "apple", "Directional delay capacity too large");
        }
        if subblock_frames != 1 && subblock_frames != 8 {
            return fail(ErrorKind::InvalidArgument, "apple", "Directional delay subblock");
        }
        let ring_len = (max_delay + 32).next_power_of_two();
        // 预先初始化静态原型表，避免音频热路径首次访问
        let _ = directional_delay_taps();
        Ok(Self {
            maximum: max_delay,
            ring_len,
            position: 0,
            // 末尾额外补 4 个零，确保 12 抽头 SIMD 连续读取永不越界
            history: vec![0.0; ring_len * 2 + 4],
            subblock: subblock_frames,
            target: 11.0,
            current: 11.0,
            smoothing: 0.0,
            subblock_coeff: 0.0,
            reset_flag: true,
        })
    }

    pub fn set_target(&mut self, samples: f32) -> Result<()> {
        if !samples.is_finite() || samples < 0.0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay target");
        }
        self.target = samples.min(self.maximum as f32) + 11.0;
        Ok(())
    }

    pub fn set_smoothing(&mut self, coefficient: f32) -> Result<()> {
        if !coefficient.is_finite() || !(0.0..1.0).contains(&coefficient) {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay smoothing");
        }
        self.smoothing = coefficient;
        self.subblock_coeff = coefficient.powf(self.subblock as f32);
        Ok(())
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.position = 0;
        self.reset_flag = true;
    }

    #[inline]
    fn quantize(x: f32) -> i32 {
        (x * 1024.0f32 + 0.5f32) as i32
    }

    pub fn process_in_place(&mut self, buf: &mut [f32]) {
        if buf.is_empty() {
            return;
        }
        if self.reset_flag {
            self.current = self.target;
            self.reset_flag = false;
        }
        let coefficient = self.subblock_coeff;
        let taps_table = directional_delay_taps();
        let ring = self.ring_len;
        let mask = ring - 1;
        let mut offset = 0usize;
        while offset < buf.len() {
            let moving = (Self::quantize(self.current) - Self::quantize(self.target)).abs() > 32;
            let remaining = buf.len() - offset;
            let n = if moving && remaining >= self.subblock {
                self.current = crate::fma_f32(coefficient, self.current - self.target, self.target);
                self.subblock
            } else {
                if !moving {
                    self.current = self.target;
                }
                remaining
            };
            let quantized = Self::quantize(self.current);
            let q = quantized + 4 - 512;
            let delay_off = ((q >> 10) - 10) as usize;
            let phase = ((q & 1023) >> 3) as usize;
            let taps = &taps_table[phase];
            for sample in &mut buf[offset..offset + n] {
                let p = self.position;
                self.history[p] = *sample;
                self.history[p + ring] = *sample;
                let start = p + ring - delay_off - 10;
                // taps[k] 对应 history[start + k]（k = 0..11，taps[11] = 0）
                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                let acc = unsafe {
                    let h = self.history.as_ptr().add(start);
                    let t = taps.as_ptr();
                    let s0 = f32x4_mul(
                        core::ptr::read_unaligned(h as *const v128),
                        core::ptr::read_unaligned(t as *const v128),
                    );
                    let s1 = f32x4_mul(
                        core::ptr::read_unaligned(h.add(4) as *const v128),
                        core::ptr::read_unaligned(t.add(4) as *const v128),
                    );
                    let s2 = f32x4_mul(
                        core::ptr::read_unaligned(h.add(8) as *const v128),
                        core::ptr::read_unaligned(t.add(8) as *const v128),
                    );
                    let sum = f32x4_add(f32x4_add(s0, s1), s2);
                    f32x4_extract_lane::<0>(sum)
                        + f32x4_extract_lane::<1>(sum)
                        + f32x4_extract_lane::<2>(sum)
                        + f32x4_extract_lane::<3>(sum)
                };
                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                let acc = {
                    let mut sum = 0.0f32;
                    for k in 0..11 {
                        sum += self.history[start + k] * taps[k];
                    }
                    sum
                };
                self.position = (p + 1) & mask;
                *sample = acc;
            }
            offset += n;
        }
    }
}

/// Hamilton 约定（XYZW）的听者姿态四元数。
pub type ListenerRotation = [f32; 4];

pub fn normalize_listener(mut q: ListenerRotation) -> Result<ListenerRotation> {
    let mut n = 0.0f64;
    for v in q {
        if !v.is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite listener rotation");
        }
        n += f64::from(v) * f64::from(v);
    }
    if n < 1e-20 {
        return fail(ErrorKind::InvalidArgument, "apple", "Zero listener rotation");
    }
    let inv = n.sqrt();
    for v in &mut q {
        *v = (f64::from(*v) / inv) as f32;
    }
    Ok(q)
}

#[inline]
pub fn hamilton_listener(a: ListenerRotation, b: ListenerRotation) -> ListenerRotation {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn listener_rotation_from_degrees(yaw: f32, pitch: f32, roll: f32) -> Result<ListenerRotation> {
    let half = PI_F32 / 360.0;
    let qz = [0.0, 0.0, (yaw * half).sin(), (yaw * half).cos()];
    let qy = [0.0, (pitch * half).sin(), 0.0, (pitch * half).cos()];
    let qx = [(roll * half).sin(), 0.0, 0.0, (roll * half).cos()];
    normalize_listener(hamilton_listener(hamilton_listener(qz, qy), qx))
}

pub fn listener_ir_direction(az: f32, el: f32, listener: ListenerRotation) -> Result<[f32; 2]> {
    let rad = PI_F32 / 180.0;
    let q = normalize_listener(listener)?;
    let inverse = [-q[0], -q[1], -q[2], q[3]];
    let v = [
        (el * rad).cos() * (az * rad).cos(),
        (el * rad).cos() * (az * rad).sin(),
        -(el * rad).sin(),
        0.0,
    ];
    let rotated = hamilton_listener(hamilton_listener(inverse, v), q);
    Ok([
        rotated[1].atan2(rotated[0]) / rad,
        (-rotated[2]).atan2(rotated[0].hypot(rotated[1])) / rad,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_fft_roundtrip_and_linear_convolution() {
        for &n in &[256usize, 1024, 4096] {
            let fft = RealFft::new(n);
            let half = n / 2;
            let mut input = vec![0.0f32; n];
            for (i, slot) in input.iter_mut().enumerate() {
                *slot = ((i as f32) * 0.37).sin() * 0.5 + ((i as f32) * 0.013).cos() * 0.3;
            }
            let mut re = vec![0.0f32; half];
            let mut im = vec![0.0f32; half];
            fft.forward(&input, &mut re, &mut im);
            let mut wr = vec![0.0f32; half];
            let mut wi = vec![0.0f32; half];
            let mut back = vec![0.0f32; n];
            fft.inverse(&re, &im, &mut wr, &mut wi, &mut back);
            let max_err = input
                .iter()
                .zip(back.iter())
                .fold(0.0f32, |m, (&a, &b)| m.max((a - b).abs()));
            assert!(max_err < 1e-5, "RealFft({n}) roundtrip max_err={max_err}");

            // 线性卷积（长度 half 与 half 卷积结果长 n - 1）
            let x: Vec<f32> = input[..half].to_vec();
            let h: Vec<f32> = (0..half).map(|i| ((i as f32) * 0.19).cos() * 0.1).collect();
            let mut x_re = vec![0.0f32; half];
            let mut x_im = vec![0.0f32; half];
            let mut h_re = vec![0.0f32; half];
            let mut h_im = vec![0.0f32; half];
            fft.forward_zero_padded(&x, &mut x_re, &mut x_im);
            fft.forward_zero_padded(&h, &mut h_re, &mut h_im);
            let mut y_re = vec![0.0f32; half];
            let mut y_im = vec![0.0f32; half];
            spectrum_mul_into(&x_re, &x_im, &h_re, &h_im, &mut y_re, &mut y_im);
            fft.inverse(&y_re, &y_im, &mut wr, &mut wi, &mut back);

            let mut conv_err = 0.0f32;
            for i in 0..n - 1 {
                let mut ref_v = 0.0f64;
                let lo = (i + 1).saturating_sub(half);
                let hi = (i + 1).min(half);
                for j in lo..hi {
                    ref_v += f64::from(x[j]) * f64::from(h[i - j]);
                }
                conv_err = conv_err.max((back[i] - ref_v as f32).abs());
            }
            assert!(conv_err < 1e-4, "RealFft({n}) conv_err={conv_err}");
        }
    }

    #[test]
    fn stereo_static_convolver_matches_direct_zero_lag() {
        let len = 5000usize;
        let mut ir_l = vec![0.0f32; len];
        let mut ir_r = vec![0.0f32; len];
        // 模拟 Apple 混响 IR：前 950 样本全零
        for i in 950..len {
            let decay = (-(i as f32) / 1200.0).exp() * 0.05;
            ir_l[i] = ((i as f32) * 0.17).sin() * decay;
            ir_r[i] = ((i as f32) * 0.23).cos() * decay;
        }
        let mut conv = StereoStaticConvolver::new(&ir_l, &ir_r).unwrap();
        let blocks = 48usize;
        let total = blocks * 128;
        let x: Vec<f32> = (0..total).map(|i| ((i as f32) * 0.09).sin() * 0.4).collect();
        let mut got_l = Vec::with_capacity(total);
        let mut got_r = Vec::with_capacity(total);
        let mut bl = [0.0f32; 128];
        let mut br = [0.0f32; 128];
        for b in 0..blocks {
            let chunk: &[f32; 128] = x[b * 128..(b + 1) * 128].try_into().unwrap();
            conv.process_block_128(chunk, &mut bl, &mut br);
            got_l.extend_from_slice(&bl);
            got_r.extend_from_slice(&br);
        }
        let mut max_err = 0.0f32;
        for i in 0..total {
            let mut rl = 0.0f64;
            let mut rr = 0.0f64;
            let kmax = i.min(len - 1);
            for k in 950..=kmax {
                let s = f64::from(x[i - k]);
                rl += s * f64::from(ir_l[k]);
                rr += s * f64::from(ir_r[k]);
            }
            max_err = max_err.max((got_l[i] - rl as f32).abs()).max((got_r[i] - rr as f32).abs());
        }
        assert!(max_err < 1e-5, "StereoStaticConvolver max_err={max_err}");
    }
}
