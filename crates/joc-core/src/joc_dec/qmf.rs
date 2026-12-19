//! JOC 64 带 QMF 滤波器组、Radix-4 FFT、环绕相移、参数调度与 PCM 重建器。
//!
//! 逐位移植自 PR #18：
//! - `joc_fft64.hpp`（`QmfFft64`）
//! - `joc_phase.hpp`（`SurroundPhase`）
//! - `joc_qmf.hpp`（`upmix_slot`、`upmix_interpolated_slot`、`QmfAnalysisPolyphase`、`QmfSynthesisPolyphase`、`QmfBank`）
//! - `joc_schedule.hpp`（`MatrixSchedule`）
//! - `joc_pcm_reconstructor.hpp`（`JocPcmReconstructor`）
//! - `joc_math.hpp`（`reorder_planar`）

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use core::arch::wasm32::*;
use crate::{fail, fma_f32, ErrorKind, Result};

/// wasm32 simd128 上与标量 `fma_f32` 逐位一致的双通道乘加：`(a_f64 * b_f64 + f64(c_f32x2)) as f32`。
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
unsafe fn fma_f32x2(a_f64: v128, b_f64: v128, c_f32x2: v128) -> v128 {
    f32x4_demote_f64x2_zero(f64x2_add(f64x2_mul(a_f64, b_f64), f64x2_promote_low_f32x4(c_f32x2)))
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
unsafe fn fma_pair(a: v128, b: v128, c: v128) -> v128 {
    fma_f32x2(f64x2_promote_low_f32x4(a), f64x2_promote_low_f32x4(b), c)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
unsafe fn load_c32(ptr: *const ComplexF32) -> v128 {
    v128_load64_zero(ptr as *const u64)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
unsafe fn store_c32(ptr: *mut ComplexF32, v: v128) {
    v128_store64_lane::<0>(v, ptr as *mut u64);
}

pub use super::frame::{
    FRAME_SLOTS, MAX_DOWNMIX_CHANNELS, MAX_OBJECTS, PARAMETER_BANDS, QMF_BLOCK_SAMPLES,
};
use super::frame::{
    apply_clip_gain, decode_clip_gain, ParameterFrame, ParameterMatrix, MAX_UPDATES,
};
use super::recovery::RECOVERY_BOUNDARY_BLOCKS;
use super::tables::{
    ANALYSIS_P5, DOWNMIX_CHANNELS, FFT64_TWIDDLES, MODULATION, PHASE_IMAG, PHASE_REAL,
    QMF_PARAMETER_BAND, SYNTHESIS_P5,
};

/// 单帧 PCM 样本数（24 时隙 × 64 样本）。
pub const FRAME_SAMPLES: usize = FRAME_SLOTS * QMF_BLOCK_SAMPLES;
/// 非环绕核心声道（L/R/C/Lrs/Rrs）进入 QMF 分析前的时域对齐延迟。
pub const ANALYSIS_DELAY: usize = 640;
/// LFE 声道的时域对齐延迟（与 QMF 分析/合成总延迟匹配）。
pub const LFE_DELAY: usize = 1217;

/// 单精度复数（对齐 `QmfFft64::Value` 与 `QmfComplex`）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ComplexF32 {
    pub real: f32,
    pub imag: f32,
}

/// 单个 64 带 QMF 时隙的复数子带向量。
pub type QmfSlot = [ComplexF32; QMF_BLOCK_SAMPLES];
/// 单个 64 样本时域 PCM 块。
pub type QmfTimeBlock = [f32; QMF_BLOCK_SAMPLES];
/// 128 样本调制/多相中间块。
pub type QmfModulationBlock = [f32; 2 * QMF_BLOCK_SAMPLES];

/// 对应 `DLB_r4_fft_64` / `DLB_r4_fft_64_s`（`0x5e9dd8` / `0x5e9e68`）。
///
/// 严格保持原生三级基 4 蝶形、旋转因子查表顺序与暂存布局（4 个实部通道后接 4 个虚部通道）。
pub struct QmfFft64;

impl QmfFft64 {
    #[inline]
    fn rotate(x: ComplexF32, branch: usize, index: usize) -> ComplexF32 {
        let c = f32::from_bits(FFT64_TWIDDLES[2 * branch][index]);
        let s = f32::from_bits(FFT64_TWIDDLES[2 * branch + 1][index]);
        ComplexF32 {
            real: fma_f32(-s, x.imag, c * x.real),
            imag: fma_f32(s, x.real, c * x.imag),
        }
    }

    /// 中间存储顺序为 `0, 2, 1, 3`（与原生 `first4` / `mid_fwd_pass` 一致）。
    #[inline]
    fn butterfly(x: [ComplexF32; 4]) -> [ComplexF32; 4] {
        let ar = x[0].real + x[2].real;
        let br = x[1].real + x[3].real;
        let cr = x[0].real - x[2].real;
        let dr = x[1].real - x[3].real;
        let ai = x[0].imag + x[2].imag;
        let bi = x[1].imag + x[3].imag;
        let ci = x[0].imag - x[2].imag;
        let di = x[1].imag - x[3].imag;
        [
            ComplexF32 { real: ar + br, imag: ai + bi },
            ComplexF32 { real: ar - br, imag: ai - bi },
            ComplexF32 { real: cr + di, imag: ci - dr },
            ComplexF32 { real: cr - di, imag: ci + dr },
        ]
    }

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    #[inline(always)]
    unsafe fn rotate_f32x4(r: v128, i: v128, branch: usize, index: usize) -> (v128, v128) {
        let cf = f32::from_bits(FFT64_TWIDDLES[2 * branch][index]);
        let sf = f32::from_bits(FFT64_TWIDDLES[2 * branch + 1][index]);
        let c_v = f32x4_splat(cf);
        let s_d = f64x2_splat(f64::from(sf));
        let ns_d = f64x2_splat(f64::from(-sf));
        let cr = f32x4_mul(c_v, r);
        let ci = f32x4_mul(c_v, i);
        let r_lo = fma_f32x2(ns_d, f64x2_promote_low_f32x4(i), cr);
        let i_lo = fma_f32x2(s_d, f64x2_promote_low_f32x4(r), ci);
        let r_hi_in = i32x4_shuffle::<2, 3, 2, 3>(r, r);
        let i_hi_in = i32x4_shuffle::<2, 3, 2, 3>(i, i);
        let cr_hi = i32x4_shuffle::<2, 3, 2, 3>(cr, cr);
        let ci_hi = i32x4_shuffle::<2, 3, 2, 3>(ci, ci);
        let r_hi = fma_f32x2(ns_d, f64x2_promote_low_f32x4(i_hi_in), cr_hi);
        let i_hi = fma_f32x2(s_d, f64x2_promote_low_f32x4(r_hi_in), ci_hi);
        (i32x4_shuffle::<0, 1, 4, 5>(r_lo, r_hi), i32x4_shuffle::<0, 1, 4, 5>(i_lo, i_hi))
    }

    /// 原地执行 64 点正向基 4 FFT；`scaled = true` 时首级前乘 `1/64`。
    pub fn transform(data: &mut QmfSlot, scaled: bool) {
        let mut scratch = [0.0f32; 128];
        if scaled {
            const INV64: f32 = 1.0f32 / 64.0f32;
            for n in 0..16 {
                let x = [
                    ComplexF32 { real: data[n].real * INV64, imag: data[n].imag * INV64 },
                    ComplexF32 { real: data[n + 16].real * INV64, imag: data[n + 16].imag * INV64 },
                    ComplexF32 { real: data[n + 32].real * INV64, imag: data[n + 32].imag * INV64 },
                    ComplexF32 { real: data[n + 48].real * INV64, imag: data[n + 48].imag * INV64 },
                ];
                let y = Self::butterfly(x);
                let base = 8 * (n / 4) + (n % 4);
                scratch[base] = y[0].real;
                scratch[base + 4] = y[0].imag;
                scratch[32 + base] = y[1].real;
                scratch[36 + base] = y[1].imag;
                scratch[64 + base] = y[2].real;
                scratch[68 + base] = y[2].imag;
                scratch[96 + base] = y[3].real;
                scratch[100 + base] = y[3].imag;
            }
        } else {
            for n in 0..16 {
                let x = [data[n], data[n + 16], data[n + 32], data[n + 48]];
                let y = Self::butterfly(x);
                let base = 8 * (n / 4) + (n % 4);
                scratch[base] = y[0].real;
                scratch[base + 4] = y[0].imag;
                scratch[32 + base] = y[1].real;
                scratch[36 + base] = y[1].imag;
                scratch[64 + base] = y[2].real;
                scratch[68 + base] = y[2].imag;
                scratch[96 + base] = y[3].real;
                scratch[100 + base] = y[3].imag;
            }
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        unsafe {
            let ptr = scratch.as_mut_ptr();
            for group in 0..4 {
                let g = 32 * group;
                let mut r0 = core::ptr::read_unaligned(ptr.add(g) as *const v128);
                let mut i0 = core::ptr::read_unaligned(ptr.add(g + 4) as *const v128);
                let mut r1 = core::ptr::read_unaligned(ptr.add(g + 8) as *const v128);
                let mut i1 = core::ptr::read_unaligned(ptr.add(g + 12) as *const v128);
                let mut r2 = core::ptr::read_unaligned(ptr.add(g + 16) as *const v128);
                let mut i2 = core::ptr::read_unaligned(ptr.add(g + 20) as *const v128);
                let mut r3 = core::ptr::read_unaligned(ptr.add(g + 24) as *const v128);
                let mut i3 = core::ptr::read_unaligned(ptr.add(g + 28) as *const v128);
                if group != 0 {
                    (r1, i1) = Self::rotate_f32x4(r1, i1, 0, group);
                    (r2, i2) = Self::rotate_f32x4(r2, i2, 1, group);
                    (r3, i3) = Self::rotate_f32x4(r3, i3, 2, group);
                }
                let ar = f32x4_add(r0, r2);
                let br = f32x4_add(r1, r3);
                let cr = f32x4_sub(r0, r2);
                let dr = f32x4_sub(r1, r3);
                let ai = f32x4_add(i0, i2);
                let bi = f32x4_add(i1, i3);
                let ci = f32x4_sub(i0, i2);
                let di = f32x4_sub(i1, i3);
                r0 = f32x4_add(ar, br); i0 = f32x4_add(ai, bi);
                r1 = f32x4_sub(ar, br); i1 = f32x4_sub(ai, bi);
                r2 = f32x4_add(cr, di); i2 = f32x4_sub(ci, dr);
                r3 = f32x4_sub(cr, di); i3 = f32x4_add(ci, dr);
                core::ptr::write_unaligned(ptr.add(g) as *mut v128, r0);
                core::ptr::write_unaligned(ptr.add(g + 4) as *mut v128, i0);
                core::ptr::write_unaligned(ptr.add(g + 8) as *mut v128, r1);
                core::ptr::write_unaligned(ptr.add(g + 12) as *mut v128, i1);
                core::ptr::write_unaligned(ptr.add(g + 16) as *mut v128, r2);
                core::ptr::write_unaligned(ptr.add(g + 20) as *mut v128, i2);
                core::ptr::write_unaligned(ptr.add(g + 24) as *mut v128, r3);
                core::ptr::write_unaligned(ptr.add(g + 28) as *mut v128, i3);
            }
        }
        #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
        {
            for group in 0..4 {
                for lane in 0..4 {
                    let mut x = [ComplexF32::default(); 4];
                    for j in 0..4 {
                        let p = 32 * group + 8 * j + lane;
                        x[j] = ComplexF32 { real: scratch[p], imag: scratch[p + 4] };
                        if group != 0 && j != 0 {
                            x[j] = Self::rotate(x[j], j - 1, group);
                        }
                    }
                    let y = Self::butterfly(x);
                    for j in 0..4 {
                        let p = 32 * group + 8 * j + lane;
                        scratch[p] = y[j].real;
                        scratch[p + 4] = y[j].imag;
                    }
                }
            }
        }
        const REVERSE2: [usize; 4] = [0, 2, 1, 3];
        for group in 0..4 {
            for lane in 0..4 {
                let p0 = 32 * group + 8 * lane;
                let tw = 4 * group + lane;
                let x = [
                    ComplexF32 { real: scratch[p0], imag: scratch[p0 + 4] },
                    Self::rotate(ComplexF32 { real: scratch[p0 + 1], imag: scratch[p0 + 5] }, 0, tw),
                    Self::rotate(ComplexF32 { real: scratch[p0 + 2], imag: scratch[p0 + 6] }, 1, tw),
                    Self::rotate(ComplexF32 { real: scratch[p0 + 3], imag: scratch[p0 + 7] }, 2, tw),
                ];
                let y = Self::butterfly(x);
                let base = REVERSE2[group] + 4 * REVERSE2[lane];
                data[base] = y[0];
                data[base + 32] = y[1];
                data[base + 16] = y[2];
                data[base + 48] = y[3];
            }
        }
    }
}

/// 对应 AudioCodecs `ph90_qmf_process`（`0x39bcac`）/ `ph90_rot_slot`（`0x39c2ec`）。
///
/// 即使未启用 90 度相位旋转，10 时隙延迟仍生效；启用时第 0 子带走 21 抽头复数 FIR，其余子带乘 `-j`。
#[derive(Clone, Debug)]
pub struct SurroundPhase {
    delay: [QmfSlot; Self::DELAY_SLOTS],
    low_history: [ComplexF32; Self::HISTORY_SLOTS],
    cursor: usize,
}

/// 与 C++ `QmfPhase` 同名的类型别名。
pub type QmfPhase = SurroundPhase;

impl Default for SurroundPhase {
    fn default() -> Self {
        Self::new()
    }
}

impl SurroundPhase {
    const DELAY_SLOTS: usize = 10;
    const HISTORY_SLOTS: usize = 20;
    const FILTER_TAPS: usize = 21;

    pub fn new() -> Self {
        Self {
            delay: [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; Self::DELAY_SLOTS],
            low_history: [ComplexF32::default(); Self::HISTORY_SLOTS],
            cursor: 0,
        }
    }

    pub fn reset(&mut self) {
        self.delay = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; Self::DELAY_SLOTS];
        self.low_history = [ComplexF32::default(); Self::HISTORY_SLOTS];
        self.cursor = 0;
    }

    pub fn process(&mut self, slots: &mut [QmfSlot], enabled: bool) {
        for slot in slots.iter_mut() {
            let low = slot[0];
            core::mem::swap(slot, &mut self.delay[self.cursor]);
            self.cursor = (self.cursor + 1) % Self::DELAY_SLOTS;
            if enabled {
                for bin in slot.iter_mut() {
                    *bin = ComplexF32 { real: bin.imag, imag: -bin.real };
                }
                let mut real = 0.0f32;
                let mut imag = 0.0f32;
                for tap in 0..Self::FILTER_TAPS {
                    let x = if tap < Self::HISTORY_SLOTS { self.low_history[tap] } else { low };
                    let re = PHASE_REAL[tap];
                    let im = PHASE_IMAG[tap];
                    real = fma_f32(-x.imag, im, fma_f32(x.real, re, real));
                    imag = fma_f32(x.real, im, fma_f32(x.imag, re, imag));
                }
                slot[0] = ComplexF32 { real: real + real, imag: imag + imag };
            }
            self.low_history.copy_within(1.., 0);
            self.low_history[Self::HISTORY_SLOTS - 1] = low;
        }
    }

    pub fn process_slot(&mut self, slot: &mut QmfSlot, enabled: bool) {
        self.process(core::slice::from_mut(slot), enabled);
    }
}

/// 对应 `0x3a0b50`：实系数矩阵乘以复数 QMF 下混子带（首声道先乘，其余声道融合乘加，末乘 16）。
#[inline]
pub fn upmix_slot_into(channels: &[QmfSlot], matrix: &ParameterMatrix, output: &mut QmfSlot) -> Result<()> {
    const MATRIX_SCALE: f32 = 16.0;
    match channels.len() {
        5 => {
            let c0 = &channels[0];
            let c1 = &channels[1];
            let c2 = &channels[2];
            let c3 = &channels[3];
            let c4 = &channels[4];
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            unsafe {
                let scale = f32x4_splat(MATRIX_SCALE);
                for bin in 0..QMF_BLOCK_SAMPLES {
                    let index = QMF_PARAMETER_BAND[bin] * MAX_DOWNMIX_CHANNELS;
                    let mut acc = f32x4_mul(load_c32(c0.as_ptr().add(bin)), f32x4_splat(matrix[index]));
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 1])), f64x2_promote_low_f32x4(load_c32(c1.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 2])), f64x2_promote_low_f32x4(load_c32(c2.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 3])), f64x2_promote_low_f32x4(load_c32(c3.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 4])), f64x2_promote_low_f32x4(load_c32(c4.as_ptr().add(bin))), acc);
                    store_c32(output.as_mut_ptr().add(bin), f32x4_mul(acc, scale));
                }
            }
            #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
            {
                for bin in 0..QMF_BLOCK_SAMPLES {
                    let index = QMF_PARAMETER_BAND[bin] * MAX_DOWNMIX_CHANNELS;
                    let m0 = matrix[index];
                    let m1 = matrix[index + 1];
                    let m2 = matrix[index + 2];
                    let m3 = matrix[index + 3];
                    let m4 = matrix[index + 4];
                    let mut real = c0[bin].real * m0;
                    let mut imag = c0[bin].imag * m0;
                    real = fma_f32(m1, c1[bin].real, real);
                    imag = fma_f32(m1, c1[bin].imag, imag);
                    real = fma_f32(m2, c2[bin].real, real);
                    imag = fma_f32(m2, c2[bin].imag, imag);
                    real = fma_f32(m3, c3[bin].real, real);
                    imag = fma_f32(m3, c3[bin].imag, imag);
                    real = fma_f32(m4, c4[bin].real, real);
                    imag = fma_f32(m4, c4[bin].imag, imag);
                    output[bin] = ComplexF32 { real: real * MATRIX_SCALE, imag: imag * MATRIX_SCALE };
                }
            }
            Ok(())
        }
        7 => {
            let c0 = &channels[0];
            let c1 = &channels[1];
            let c2 = &channels[2];
            let c3 = &channels[3];
            let c4 = &channels[4];
            let c5 = &channels[5];
            let c6 = &channels[6];
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            unsafe {
                let scale = f32x4_splat(MATRIX_SCALE);
                for bin in 0..QMF_BLOCK_SAMPLES {
                    let index = QMF_PARAMETER_BAND[bin] * MAX_DOWNMIX_CHANNELS;
                    let mut acc = f32x4_mul(load_c32(c0.as_ptr().add(bin)), f32x4_splat(matrix[index]));
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 1])), f64x2_promote_low_f32x4(load_c32(c1.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 2])), f64x2_promote_low_f32x4(load_c32(c2.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 3])), f64x2_promote_low_f32x4(load_c32(c3.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 4])), f64x2_promote_low_f32x4(load_c32(c4.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 5])), f64x2_promote_low_f32x4(load_c32(c5.as_ptr().add(bin))), acc);
                    acc = fma_f32x2(f64x2_splat(f64::from(matrix[index + 6])), f64x2_promote_low_f32x4(load_c32(c6.as_ptr().add(bin))), acc);
                    store_c32(output.as_mut_ptr().add(bin), f32x4_mul(acc, scale));
                }
            }
            #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
            {
                for bin in 0..QMF_BLOCK_SAMPLES {
                    let index = QMF_PARAMETER_BAND[bin] * MAX_DOWNMIX_CHANNELS;
                    let m0 = matrix[index];
                    let m1 = matrix[index + 1];
                    let m2 = matrix[index + 2];
                    let m3 = matrix[index + 3];
                    let m4 = matrix[index + 4];
                    let m5 = matrix[index + 5];
                    let m6 = matrix[index + 6];
                    let mut real = c0[bin].real * m0;
                    let mut imag = c0[bin].imag * m0;
                    real = fma_f32(m1, c1[bin].real, real);
                    imag = fma_f32(m1, c1[bin].imag, imag);
                    real = fma_f32(m2, c2[bin].real, real);
                    imag = fma_f32(m2, c2[bin].imag, imag);
                    real = fma_f32(m3, c3[bin].real, real);
                    imag = fma_f32(m3, c3[bin].imag, imag);
                    real = fma_f32(m4, c4[bin].real, real);
                    imag = fma_f32(m4, c4[bin].imag, imag);
                    real = fma_f32(m5, c5[bin].real, real);
                    imag = fma_f32(m5, c5[bin].imag, imag);
                    real = fma_f32(m6, c6[bin].real, real);
                    imag = fma_f32(m6, c6[bin].imag, imag);
                    output[bin] = ComplexF32 { real: real * MATRIX_SCALE, imag: imag * MATRIX_SCALE };
                }
            }
            Ok(())
        }
        _ => fail(
            ErrorKind::InvalidArgument,
            "joc_dec",
            "JOC needs five or seven downmix channels",
        ),
    }
}

pub fn upmix_slot(channels: &[QmfSlot], matrix: &ParameterMatrix) -> Result<QmfSlot> {
    let mut output = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
    upmix_slot_into(channels, matrix, &mut output)?;
    Ok(output)
}

/// 对前后两帧矩阵按权重线性插值后上混。
///
/// 保持原生向量主体（融合乘加）与末尾标量尾段（5 声道末 3 项 / 7 声道末 1 项独立乘减）的舍入差异。
#[inline]
pub fn upmix_interpolated_slot_into(
    channels: &[QmfSlot],
    previous: &ParameterMatrix,
    current: &ParameterMatrix,
    weight: f32,
    output: &mut QmfSlot,
) -> Result<()> {
    let ch = channels.len();
    if ch != 5 && ch != 7 {
        return fail(
            ErrorKind::InvalidArgument,
            "joc_dec",
            "JOC needs five or seven downmix channels",
        );
    }
    let mut interpolated = [0.0f32; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS];
    let old_weight = -(weight - 1.0f32);
    let vector_count = (PARAMETER_BANDS * ch) & !3usize;
    for b in 0..PARAMETER_BANDS {
        for c in 0..ch {
            let i = b * MAX_DOWNMIX_CHANNELS + c;
            if b * ch + c < vector_count {
                interpolated[i] = fma_f32(weight, current[i], old_weight * previous[i]);
            } else {
                let now = weight * current[i];
                let old = (weight - 1.0f32) * previous[i];
                interpolated[i] = now - old;
            }
        }
    }
    upmix_slot_into(channels, &interpolated, output)
}

pub fn upmix_interpolated_slot(
    channels: &[QmfSlot],
    previous: &ParameterMatrix,
    current: &ParameterMatrix,
    weight: f32,
) -> Result<QmfSlot> {
    let mut output = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
    upmix_interpolated_slot_into(channels, previous, current, weight, &mut output)?;
    Ok(output)
}

/// QMF 分析多相滤波阶段（不含调制与 FFT）。
#[derive(Clone, Debug)]
pub struct QmfAnalysisPolyphase {
    history: [QmfTimeBlock; Self::HISTORY_BLOCKS],
    oldest: usize,
}

impl Default for QmfAnalysisPolyphase {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfAnalysisPolyphase {
    const HISTORY_BLOCKS: usize = 9;

    pub fn new() -> Self {
        Self { history: [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS], oldest: 0 }
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS];
        self.oldest = 0;
    }

    pub fn process(&mut self, input: &QmfTimeBlock) -> QmfModulationBlock {
        let mut output = [0.0f32; 2 * QMF_BLOCK_SAMPLES];
        // 在内层循环外预计算 9 个环形缓冲下标，消除 576 次 `% 9` 整数除法
        let o = self.oldest;
        let idx = |p: usize| { let s = o + p; if s >= Self::HISTORY_BLOCKS { s - Self::HISTORY_BLOCKS } else { s } };
        let h0 = &self.history[idx(0)];
        let h1 = &self.history[idx(1)];
        let h2 = &self.history[idx(2)];
        let h3 = &self.history[idx(3)];
        let h4 = &self.history[idx(4)];
        let h5 = &self.history[idx(5)];
        let h6 = &self.history[idx(6)];
        let h7 = &self.history[idx(7)];
        let h8 = &self.history[idx(8)];
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        unsafe {
            let p_ptr = ANALYSIS_P5.as_ptr();
            let mut n = 0usize;
            while n < QMF_BLOCK_SAMPLES {
                let mut even = f32x4_mul(v128_load64_zero(h0.as_ptr().add(n) as *const u64), v128_load64_zero(p_ptr.add(n) as *const u64));
                let mut odd = f32x4_mul(v128_load64_zero(h1.as_ptr().add(n) as *const u64), v128_load64_zero(p_ptr.add(QMF_BLOCK_SAMPLES + n) as *const u64));
                even = fma_pair(v128_load64_zero(p_ptr.add(2 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h2.as_ptr().add(n) as *const u64), even);
                even = fma_pair(v128_load64_zero(p_ptr.add(4 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h4.as_ptr().add(n) as *const u64), even);
                even = fma_pair(v128_load64_zero(p_ptr.add(6 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h6.as_ptr().add(n) as *const u64), even);
                even = fma_pair(v128_load64_zero(p_ptr.add(8 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h8.as_ptr().add(n) as *const u64), even);
                odd = fma_pair(v128_load64_zero(p_ptr.add(3 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h3.as_ptr().add(n) as *const u64), odd);
                odd = fma_pair(v128_load64_zero(p_ptr.add(5 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h5.as_ptr().add(n) as *const u64), odd);
                odd = fma_pair(v128_load64_zero(p_ptr.add(7 * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(h7.as_ptr().add(n) as *const u64), odd);
                odd = fma_pair(v128_load64_zero(p_ptr.add(Self::HISTORY_BLOCKS * QMF_BLOCK_SAMPLES + n) as *const u64), v128_load64_zero(input.as_ptr().add(n) as *const u64), odd);
                let out0 = 2 * (QMF_BLOCK_SAMPLES - 1 - n);
                let out1 = 2 * (QMF_BLOCK_SAMPLES - 2 - n);
                output[out0] = f32x4_extract_lane::<0>(odd);
                output[out0 + 1] = f32x4_extract_lane::<0>(even);
                output[out1] = f32x4_extract_lane::<1>(odd);
                output[out1 + 1] = f32x4_extract_lane::<1>(even);
                n += 2;
            }
        }
        #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
        {
            for n in 0..QMF_BLOCK_SAMPLES {
                let mut even = h0[n] * ANALYSIS_P5[n];
                let mut odd = h1[n] * ANALYSIS_P5[QMF_BLOCK_SAMPLES + n];
                even = fma_f32(ANALYSIS_P5[2 * QMF_BLOCK_SAMPLES + n], h2[n], even);
                even = fma_f32(ANALYSIS_P5[4 * QMF_BLOCK_SAMPLES + n], h4[n], even);
                even = fma_f32(ANALYSIS_P5[6 * QMF_BLOCK_SAMPLES + n], h6[n], even);
                even = fma_f32(ANALYSIS_P5[8 * QMF_BLOCK_SAMPLES + n], h8[n], even);
                odd = fma_f32(ANALYSIS_P5[3 * QMF_BLOCK_SAMPLES + n], h3[n], odd);
                odd = fma_f32(ANALYSIS_P5[5 * QMF_BLOCK_SAMPLES + n], h5[n], odd);
                odd = fma_f32(ANALYSIS_P5[7 * QMF_BLOCK_SAMPLES + n], h7[n], odd);
                odd = fma_f32(ANALYSIS_P5[Self::HISTORY_BLOCKS * QMF_BLOCK_SAMPLES + n], input[n], odd);
                output[2 * (QMF_BLOCK_SAMPLES - 1 - n)] = odd;
                output[2 * (QMF_BLOCK_SAMPLES - 1 - n) + 1] = even;
            }
        }
        self.history[o] = *input;
        self.oldest = if o + 1 == Self::HISTORY_BLOCKS { 0 } else { o + 1 };
        output
    }
}

/// QMF 合成多相滤波阶段（不含逆调制与 FFT）。
#[derive(Clone, Debug)]
pub struct QmfSynthesisPolyphase {
    history: [QmfTimeBlock; Self::HISTORY_BLOCKS],
}

impl Default for QmfSynthesisPolyphase {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfSynthesisPolyphase {
    const HISTORY_BLOCKS: usize = 9;

    pub fn new() -> Self {
        Self { history: [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS] }
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS];
    }

    pub fn process_split(&mut self, even: &QmfTimeBlock, odd: &QmfTimeBlock) -> QmfTimeBlock {
        let mut output = [0.0f32; QMF_BLOCK_SAMPLES];
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        unsafe {
            let p_ptr = SYNTHESIS_P5.as_ptr();
            let h = &mut self.history;
            let mut n = 0usize;
            while n < QMF_BLOCK_SAMPLES {
                let ev = v128_load64_zero(even.as_ptr().add(n) as *const u64);
                let od = v128_load64_zero(odd.as_ptr().add(n) as *const u64);
                let ev_d = f64x2_promote_low_f32x4(ev);
                let od_d = f64x2_promote_low_f32x4(od);
                let val = fma_f32x2(
                    f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(n) as *const u64)),
                    ev_d,
                    v128_load64_zero(h[0].as_ptr().add(n) as *const u64),
                );
                v128_store64_lane::<0>(f32x4_add(val, val), output.as_mut_ptr().add(n) as *mut u64);

                let r0 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(QMF_BLOCK_SAMPLES + n) as *const u64)), od_d, v128_load64_zero(h[1].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r0, h[0].as_mut_ptr().add(n) as *mut u64);
                let r1 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(2 * QMF_BLOCK_SAMPLES + n) as *const u64)), ev_d, v128_load64_zero(h[2].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r1, h[1].as_mut_ptr().add(n) as *mut u64);
                let r2 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(3 * QMF_BLOCK_SAMPLES + n) as *const u64)), od_d, v128_load64_zero(h[3].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r2, h[2].as_mut_ptr().add(n) as *mut u64);
                let r3 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(4 * QMF_BLOCK_SAMPLES + n) as *const u64)), ev_d, v128_load64_zero(h[4].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r3, h[3].as_mut_ptr().add(n) as *mut u64);
                let r4 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(5 * QMF_BLOCK_SAMPLES + n) as *const u64)), od_d, v128_load64_zero(h[5].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r4, h[4].as_mut_ptr().add(n) as *mut u64);
                let r5 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(6 * QMF_BLOCK_SAMPLES + n) as *const u64)), ev_d, v128_load64_zero(h[6].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r5, h[5].as_mut_ptr().add(n) as *mut u64);
                let r6 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(7 * QMF_BLOCK_SAMPLES + n) as *const u64)), od_d, v128_load64_zero(h[7].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r6, h[6].as_mut_ptr().add(n) as *mut u64);
                let r7 = fma_f32x2(f64x2_promote_low_f32x4(v128_load64_zero(p_ptr.add(8 * QMF_BLOCK_SAMPLES + n) as *const u64)), ev_d, v128_load64_zero(h[8].as_ptr().add(n) as *const u64));
                v128_store64_lane::<0>(r7, h[7].as_mut_ptr().add(n) as *mut u64);
                let r8 = f32x4_mul(od, v128_load64_zero(p_ptr.add(9 * QMF_BLOCK_SAMPLES + n) as *const u64));
                v128_store64_lane::<0>(r8, h[8].as_mut_ptr().add(n) as *mut u64);
                n += 2;
            }
        }
        #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
        {
            for n in 0..QMF_BLOCK_SAMPLES {
                let ev = even[n];
                let od = odd[n];
                let value = fma_f32(SYNTHESIS_P5[n], ev, self.history[0][n]);
                output[n] = value + value;
                self.history[0][n] = fma_f32(SYNTHESIS_P5[QMF_BLOCK_SAMPLES + n], od, self.history[1][n]);
                self.history[1][n] = fma_f32(SYNTHESIS_P5[2 * QMF_BLOCK_SAMPLES + n], ev, self.history[2][n]);
                self.history[2][n] = fma_f32(SYNTHESIS_P5[3 * QMF_BLOCK_SAMPLES + n], od, self.history[3][n]);
                self.history[3][n] = fma_f32(SYNTHESIS_P5[4 * QMF_BLOCK_SAMPLES + n], ev, self.history[4][n]);
                self.history[4][n] = fma_f32(SYNTHESIS_P5[5 * QMF_BLOCK_SAMPLES + n], od, self.history[5][n]);
                self.history[5][n] = fma_f32(SYNTHESIS_P5[6 * QMF_BLOCK_SAMPLES + n], ev, self.history[6][n]);
                self.history[6][n] = fma_f32(SYNTHESIS_P5[7 * QMF_BLOCK_SAMPLES + n], od, self.history[7][n]);
                self.history[7][n] = fma_f32(SYNTHESIS_P5[8 * QMF_BLOCK_SAMPLES + n], ev, self.history[8][n]);
                self.history[8][n] = od * SYNTHESIS_P5[9 * QMF_BLOCK_SAMPLES + n];
            }
        }
        output
    }

    pub fn process(&mut self, input: &QmfModulationBlock) -> QmfTimeBlock {
        let mut even = [0.0f32; QMF_BLOCK_SAMPLES];
        let mut odd = [0.0f32; QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            even[n] = input[2 * n];
            odd[n] = input[2 * n + 1];
        }
        self.process_split(&even, &odd)
    }
}

/// 64 带模式 0 QMF 分析与合成滤波器组（完整多相 + 调制 + 原生基 4 FFT）。
#[derive(Clone, Debug, Default)]
pub struct QmfBank {
    analysis: QmfAnalysisPolyphase,
    synthesis: QmfSynthesisPolyphase,
}

impl QmfBank {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.analysis.reset();
        self.synthesis.reset();
    }

    pub fn analyze(&mut self, pcm: &QmfTimeBlock) -> QmfSlot {
        let window = self.analysis.process(pcm);
        let mut work = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let a = MODULATION[2 * n];
            let b = MODULATION[2 * n + 1];
            let x = window[2 * n];
            let y = window[2 * n + 1];
            // 0x5e9090 在首级蝶形前按 2^-6 缩放输入。
            work[n] = ComplexF32 { real: a * y - b * x, imag: a * x + b * y };
        }
        QmfFft64::transform(&mut work, true);
        let mut output = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        // ana_post_mini 0x5ebd40：交错拼接 FFT 两端。
        for n in 0..(QMF_BLOCK_SAMPLES / 2) {
            output[2 * n] = ComplexF32 { real: work[n].real, imag: -work[n].imag };
            output[2 * n + 1] = ComplexF32 {
                real: work[QMF_BLOCK_SAMPLES - 1 - n].real,
                imag: work[QMF_BLOCK_SAMPLES - 1 - n].imag,
            };
        }
        output
    }

    pub fn synthesize(&mut self, bins: &QmfSlot) -> QmfTimeBlock {
        let mut work = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        for n in 0..(QMF_BLOCK_SAMPLES / 2) {
            work[n] = ComplexF32 { real: bins[2 * n].real, imag: -bins[2 * n].imag };
            work[QMF_BLOCK_SAMPLES - 1 - n] =
                ComplexF32 { real: bins[2 * n + 1].real, imag: bins[2 * n + 1].imag };
        }
        // 原生合成路径同样使用正向 FFT。
        QmfFft64::transform(&mut work, false);
        let mut even = [0.0f32; QMF_BLOCK_SAMPLES];
        let mut odd = [0.0f32; QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let a = MODULATION[2 * n];
            let b = MODULATION[2 * n + 1];
            let real = b * work[n].real + a * work[n].imag;
            let imag = b * work[n].imag - a * work[n].real;
            even[n] = real + real;
            odd[n] = imag + imag;
        }
        self.synthesis.process_split(&even, &odd)
    }
}

/// JOC 时隙矩阵调度器（对应 `0x3aa988` 调度与 `processor_open 0x38f714` 间隔配置）。
#[derive(Clone, Debug)]
pub struct MatrixSchedule {
    frame: ParameterFrame,
    previous: [ParameterMatrix; MAX_OBJECTS],
    previous_active: [bool; MAX_OBJECTS],
    slot: usize,
    channels: usize,
}

impl Default for MatrixSchedule {
    fn default() -> Self {
        Self::new()
    }
}

impl MatrixSchedule {
    pub fn new() -> Self {
        Self {
            frame: ParameterFrame::default(),
            previous: [[0.0; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS]; MAX_OBJECTS],
            previous_active: [false; MAX_OBJECTS],
            slot: FRAME_SLOTS,
            channels: 0,
        }
    }

    pub fn reset(&mut self) {
        self.frame = ParameterFrame::default();
        self.previous = [[0.0; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS]; MAX_OBJECTS];
        self.previous_active = [false; MAX_OBJECTS];
        self.slot = FRAME_SLOTS;
        self.channels = 0;
    }

    pub fn begin(&mut self, frame: &ParameterFrame) -> Result<()> {
        if self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "Unconsumed JOC parameter frame");
        }
        if (frame.downmix_channels != 5 && frame.downmix_channels != 7)
            || frame.object_count > MAX_OBJECTS
        {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC frame dimensions");
        }
        for i in 0..frame.object_count {
            let o = &frame.objects[i];
            if !o.active {
                continue;
            }
            if o.update_count < 1 || o.update_count > MAX_UPDATES {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC update count");
            }
            if o.explicit_positions
                && (o.positions[0] >= FRAME_SLOTS
                    || (o.update_count == 2
                        && (o.positions[1] >= FRAME_SLOTS || o.positions[1] <= o.positions[0])))
            {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC update positions");
            }
        }
        if self.channels != 0 && self.channels != frame.downmix_channels {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "Reset JOC schedule before changing downmix layout",
            );
        }
        self.channels = frame.downmix_channels;
        self.frame = frame.clone();
        self.slot = 0;
        Ok(())
    }

    pub fn process(&mut self, downmix: &[QmfSlot], objects: &mut [QmfSlot]) -> Result<()> {
        if self.slot >= FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "JOC schedule has no active frame");
        }
        if downmix.len() != self.channels || objects.len() != self.frame.object_count {
            return fail(
                ErrorKind::InvalidArgument,
                "joc_dec",
                "JOC scheduled channel count mismatch",
            );
        }
        for i in 0..objects.len() {
            let o = &self.frame.objects[i];
            if !o.active {
                objects[i] = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
                continue;
            }
            if o.explicit_positions {
                let selected = if self.slot < o.positions[0] && self.previous_active[i] {
                    &self.previous[i]
                } else {
                    let idx = usize::from(o.update_count == 2 && self.slot >= o.positions[1]);
                    &o.matrix[idx]
                };
                upmix_slot_into(downmix, selected, &mut objects[i])?;
            } else {
                let interval = FRAME_SLOTS / o.update_count;
                let threshold = interval - 1;
                let step = (1.0f64 / (interval as f64)) as f32;
                if self.slot < threshold && self.previous_active[i] {
                    upmix_interpolated_slot_into(
                        downmix,
                        &self.previous[i],
                        &o.matrix[0],
                        step * ((self.slot + 1) as f32),
                        &mut objects[i],
                    )?;
                } else if self.slot <= threshold {
                    upmix_slot_into(downmix, &o.matrix[0], &mut objects[i])?;
                } else if self.slot > 2 * threshold {
                    upmix_slot_into(downmix, &o.matrix[1], &mut objects[i])?;
                } else {
                    upmix_interpolated_slot_into(
                        downmix,
                        &o.matrix[0],
                        &o.matrix[1],
                        step * ((self.slot - threshold) as f32),
                        &mut objects[i],
                    )?;
                }
            }
        }
        self.slot += 1;
        if self.slot == FRAME_SLOTS {
            for i in 0..MAX_OBJECTS {
                self.previous_active[i] = i < self.frame.object_count && self.frame.objects[i].active;
                if self.previous_active[i] {
                    self.previous[i] =
                        self.frame.objects[i].matrix[self.frame.objects[i].update_count - 1];
                }
            }
        }
        Ok(())
    }

    /// 对应解析器工作状态 2/3：直接对全部时隙锁定上一帧末矩阵，避免重复插值导致舍入偏差。
    pub fn begin_retained(&mut self) -> Result<()> {
        if self.channels == 0 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "No completed JOC matrix to retain");
        }
        for i in 0..self.frame.object_count {
            let object = &mut self.frame.objects[i];
            object.active = self.previous_active[i];
            object.explicit_positions = true;
            object.update_count = 1;
            object.positions[0] = 0;
            object.matrix[0] = self.previous[i];
        }
        self.slot = 0;
        Ok(())
    }

    pub fn remaining_slots(&self) -> usize {
        FRAME_SLOTS - self.slot
    }

    pub fn update_retained_clip_gain(&mut self, code: u32) -> Result<()> {
        if code > 255 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "Invalid retained JOC clip gain update");
        }
        self.frame.field8 = code;
        Ok(())
    }

    pub fn retained_frame(&self) -> Result<&ParameterFrame> {
        if self.channels == 0 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "No completed JOC metadata frame to retain");
        }
        Ok(&self.frame)
    }

    #[inline]
    fn active_flags(&self) -> [bool; MAX_OBJECTS] {
        let mut flags = [false; MAX_OBJECTS];
        for i in 0..self.frame.object_count {
            flags[i] = self.frame.objects[i].active;
        }
        flags
    }
}

/// 对应 `reorder_joc_pcm_output`（`0x3b1de0`）：将第 0 平面（LFE）移至 `index` 并左移中间平面；
/// `index` 为 `None` 时将该平面清零并移至末尾后丢弃，返回剩余平面数。
pub fn reorder_planar(
    samples: &mut [f32],
    channels: usize,
    frames: usize,
    index: Option<usize>,
) -> Result<usize> {
    if channels == 0 || channels.checked_mul(frames) != Some(samples.len()) {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC PCM dimensions mismatch");
    }
    let (drop, target) = match index {
        None => (true, channels - 1),
        Some(idx) => {
            if idx >= channels {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC PCM reorder index");
            }
            (false, idx)
        }
    };
    for i in 0..frames {
        let first = if drop { 0.0 } else { samples[i] };
        for c in 0..target {
            samples[c * frames + i] = samples[(c + 1) * frames + i];
        }
        samples[target * frames + i] = first;
    }
    Ok(channels - usize::from(drop))
}

fn boxed_array<T: Default, const N: usize>() -> Box<[T; N]> {
    let mut vec = Vec::with_capacity(N);
    for _ in 0..N {
        vec.push(T::default());
    }
    vec.into_boxed_slice().try_into().ok().expect("boxed array length matches")
}

/// 48 kHz 24 时隙 JOC 对象 PCM 重建器（含短时元数据保持与缺失冲刷）。
///
/// 输出第 0 平面为延迟 LFE，其后 `1..=object_count` 平面为重建对象（尚未做 OAM LFE 重排）。
/// 内部大缓冲采用堆上 `Box` 存放，避免在 wasm32 或默认栈空间下发生栈溢出。
pub struct JocPcmReconstructor {
    analysis: Box<[QmfBank; MAX_DOWNMIX_CHANNELS]>,
    synthesis: Box<[QmfBank; MAX_OBJECTS]>,
    phase: Box<[SurroundPhase; 2]>,
    delay: Box<[[f32; ANALYSIS_DELAY]; MAX_DOWNMIX_CHANNELS]>,
    lfe: Box<[f32; LFE_DELAY]>,
    schedule: Box<MatrixSchedule>,
    delay_cursor: usize,
    lfe_cursor: usize,
    channels: usize,
    retained_blocks: u32,
    gain: f32,
}

impl Default for JocPcmReconstructor {
    fn default() -> Self {
        Self::new()
    }
}

impl JocPcmReconstructor {
    pub const FRAME_SAMPLES: usize = FRAME_SAMPLES;
    pub const ANALYSIS_DELAY: usize = ANALYSIS_DELAY;
    pub const LFE_DELAY: usize = LFE_DELAY;

    pub fn new() -> Self {
        Self {
            analysis: boxed_array::<QmfBank, MAX_DOWNMIX_CHANNELS>(),
            synthesis: boxed_array::<QmfBank, MAX_OBJECTS>(),
            phase: boxed_array::<SurroundPhase, 2>(),
            delay: Box::new([[0.0f32; ANALYSIS_DELAY]; MAX_DOWNMIX_CHANNELS]),
            lfe: Box::new([0.0f32; LFE_DELAY]),
            schedule: Box::new(MatrixSchedule::new()),
            delay_cursor: 0,
            lfe_cursor: 0,
            channels: 0,
            retained_blocks: 0,
            gain: -1.0,
        }
    }

    pub fn reset(&mut self) {
        for bank in self.analysis.iter_mut() {
            bank.reset();
        }
        for bank in self.synthesis.iter_mut() {
            bank.reset();
        }
        for phase in self.phase.iter_mut() {
            phase.reset();
        }
        for line in self.delay.iter_mut() {
            line.fill(0.0);
        }
        self.lfe.fill(0.0);
        self.schedule.reset();
        self.delay_cursor = 0;
        self.lfe_cursor = 0;
        self.channels = 0;
        self.retained_blocks = 0;
        self.gain = -1.0;
    }

    /// 元数据缺失后重新进入对象解码前的复位：保留合成滤波器组尾音（对齐原生行为）。
    pub fn reset_after_absence(&mut self) {
        self.schedule.reset();
        self.retained_blocks = 0;
        self.gain = -1.0;
    }

    /// 将一帧核心 PCM 重建到调用方提供的平面缓冲中，返回有效输出通道数（`object_count + 1`）。
    ///
    /// `output` 长度须至少为 `(parameters.object_count + 1) * FRAME_SAMPLES`；
    /// 本函数会清零有效区域以保证未激活对象输出静默。
    pub fn process_frame_into(
        &mut self,
        parameters: &ParameterFrame,
        base: &[f32],
        output: &mut [f32],
    ) -> Result<usize> {
        let out_channels = self.process_frame_impl(Some(parameters), Some(base), base.len(), Some(output))?;
        self.retained_blocks = 0;
        Ok(out_channels)
    }

    /// 处理一帧有效 JOC 参数并返回新建平面缓冲（长度 `(object_count + 1) * FRAME_SAMPLES`）。
    pub fn process(&mut self, parameters: &ParameterFrame, base: &[f32]) -> Result<Vec<f32>> {
        let mut output = vec![0.0f32; (parameters.object_count + 1) * FRAME_SAMPLES];
        self.process_frame_into(parameters, base, &mut output)?;
        Ok(output)
    }

    /// 对应 `jocd_process_one_frame` 输入状态 7（且前序为对象态 1）：保持上一帧矩阵并继续 QMF/相位/延迟历史（零分配版本）。
    pub fn process_retained_into(&mut self, base: &[f32], output: &mut [f32]) -> Result<usize> {
        if self.retained_blocks >= RECOVERY_BOUNDARY_BLOCKS {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "JOC prolonged metadata loss needs the base transition renderer",
            );
        }
        let object_count = self.schedule.retained_frame()?.object_count;
        let out_channels = self.process_frame_impl(None, Some(base), base.len(), Some(output))?;
        self.retained_blocks += 6;
        debug_assert_eq!(out_channels, object_count + 1);
        Ok(out_channels)
    }

    /// 对应 `jocd_process_one_frame` 输入状态 7（且前序为对象态 1）：保持上一帧矩阵并继续 QMF/相位/延迟历史。
    ///
    /// 最多保持 5 帧（30 个 256 样本块），第 6 帧须由恢复状态机切入模式 3 基础过渡。
    pub fn process_retained_metadata(&mut self, base: &[f32]) -> Result<Vec<f32>> {
        if self.retained_blocks >= RECOVERY_BOUNDARY_BLOCKS {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "JOC prolonged metadata loss needs the base transition renderer",
            );
        }
        let object_count = self.schedule.retained_frame()?.object_count;
        let mut output = vec![0.0f32; (object_count + 1) * FRAME_SAMPLES];
        self.process_retained_into(base, &mut output)?;
        Ok(output)
    }

    pub fn retained_blocks(&self) -> u32 {
        self.retained_blocks
    }

    pub fn update_retained_clip_gain(&mut self, code: u32) -> Result<()> {
        self.schedule.update_retained_clip_gain(code)
    }

    pub fn advance_clip_gain_without_pcm(&mut self, code: u32) -> Result<()> {
        self.gain = decode_clip_gain(code)?;
        Ok(())
    }

    /// 元数据缺失（状态 5）离开对象态时，以零输入推进 QMF/相位/延迟历史（不递增保持块计数）。
    pub fn flush_absent_metadata(&mut self, base: &[f32]) -> Result<()> {
        self.process_frame_impl(None, None, base.len(), None)?;
        Ok(())
    }

    /// 对应解析器状态 3（`0x3AB488` 选 `apzerochannels`）：在恰好保持 5 帧后以零输入冲刷历史。
    pub fn advance_metadata_loss_transition(&mut self, base: &[f32]) -> Result<()> {
        if self.retained_blocks != RECOVERY_BOUNDARY_BLOCKS {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "JOC base transition requires exactly five retained frames",
            );
        }
        self.process_frame_impl(None, None, base.len(), None)?;
        self.retained_blocks += 6;
        Ok(())
    }

    fn process_frame_impl(
        &mut self,
        parameters: Option<&ParameterFrame>,
        base: Option<&[f32]>,
        base_len: usize,
        mut output: Option<&mut [f32]>,
    ) -> Result<usize> {
        let (channels, downmix_index, object_count, clip_gain_code) = match parameters {
            Some(p) => (p.downmix_channels, p.downmix_index, p.object_count, p.field8),
            None => {
                let p = self.schedule.retained_frame()?;
                (p.downmix_channels, p.downmix_index, p.object_count, p.field8)
            }
        };
        if (channels != 5 && channels != 7)
            || downmix_index >= DOWNMIX_CHANNELS.len()
            || DOWNMIX_CHANNELS[downmix_index] != channels
            || base_len != (channels + 1) * FRAME_SAMPLES
        {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC PCM frame dimensions mismatch");
        }
        if self.channels != 0 && self.channels != channels {
            return fail(ErrorKind::State, "joc_dec", "Reset JOC PCM at layout changes");
        }
        let out_channels = object_count + 1;
        let out_samples = out_channels * FRAME_SAMPLES;
        if let Some(out) = output.as_deref() {
            if out.len() < out_samples {
                return fail(
                    ErrorKind::InvalidArgument,
                    "joc_dec",
                    "JOC PCM output buffer too small",
                );
            }
        }

        let current = decode_clip_gain(clip_gain_code)?;
        let active_flags = match parameters {
            Some(p) => {
                self.schedule.begin(p)?;
                let mut flags = [false; MAX_OBJECTS];
                for i in 0..p.object_count {
                    flags[i] = p.objects[i].active;
                }
                flags
            }
            None => {
                self.schedule.begin_retained()?;
                self.schedule.active_flags()
            }
        };

        self.channels = channels;
        let previous = if self.gain < 0.0 { current } else { self.gain };
        self.gain = current;
        let rotate = downmix_index == 3 || downmix_index == 4;

        if let Some(out) = output.as_deref_mut() {
            out[..out_samples].fill(0.0);
        }

        let mut downmix = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; MAX_DOWNMIX_CHANNELS];
        let mut objects = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; MAX_OBJECTS];

        for slot in 0..FRAME_SLOTS {
            let slot_offset = slot * QMF_BLOCK_SAMPLES;
            for channel in 0..channels {
                let base_channel = if channel < 3 { channel } else { channel + 1 };
                let mut pcm = [0.0f32; QMF_BLOCK_SAMPLES];
                if let Some(src) = base {
                    let start = base_channel * FRAME_SAMPLES + slot_offset;
                    pcm.copy_from_slice(&src[start..start + QMF_BLOCK_SAMPLES]);
                }
                // 0x3AA988 先对新进入延迟环的样本施加 ClipGain，环内既有样本保留其历史增益。
                apply_clip_gain(&mut pcm, slot, previous, current);
                if channel != 3 && channel != 4 {
                    for sample in 0..QMF_BLOCK_SAMPLES {
                        let at = (self.delay_cursor + sample) % ANALYSIS_DELAY;
                        core::mem::swap(&mut pcm[sample], &mut self.delay[channel][at]);
                    }
                }
                downmix[channel] = self.analysis[channel].analyze(&pcm);
                if channel == 3 || channel == 4 {
                    self.phase[channel - 3].process_slot(&mut downmix[channel], rotate);
                }
            }

            self.schedule.process(&downmix[..channels], &mut objects[..object_count])?;

            for object in 0..object_count {
                if !active_flags[object] {
                    continue;
                }
                let pcm = self.synthesis[object].synthesize(&objects[object]);
                if let Some(out) = output.as_deref_mut() {
                    let dst = (object + 1) * FRAME_SAMPLES + slot_offset;
                    for sample in 0..QMF_BLOCK_SAMPLES {
                        out[dst + sample] = (pcm[sample] * 16.0).clamp(-1.0, 1.0);
                    }
                }
            }

            let mut lfe = [0.0f32; QMF_BLOCK_SAMPLES];
            if let Some(src) = base {
                let start = 3 * FRAME_SAMPLES + slot_offset;
                lfe.copy_from_slice(&src[start..start + QMF_BLOCK_SAMPLES]);
            }
            apply_clip_gain(&mut lfe, slot, previous, current);
            for sample in 0..QMF_BLOCK_SAMPLES {
                if let Some(out) = output.as_deref_mut() {
                    out[slot_offset + sample] = (self.lfe[self.lfe_cursor] * 16.0).clamp(-1.0, 1.0);
                }
                self.lfe[self.lfe_cursor] = lfe[sample];
                self.lfe_cursor = (self.lfe_cursor + 1) % LFE_DELAY;
            }
            self.delay_cursor = (self.delay_cursor + QMF_BLOCK_SAMPLES) % ANALYSIS_DELAY;
        }
        Ok(out_channels)
    }
}
