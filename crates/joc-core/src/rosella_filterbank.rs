//! Captured Dolby Rosella 64-band QMF + 77-band hybrid filterbank.
//!
//! Ported from JustOneCacophony (`rosella_filterbank.cpp` / `rosella_filterbank_tables.h`,
//! MIT License, Copyright 2026 TheM14).  Roundtrip latency is 448 samples.

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use core::arch::wasm32::*;
use std::f64::consts::PI;

use crate::binaural::Complex;

pub const BANDS: usize = 64;
pub const HYBRID_BANDS: usize = 77;
pub const LATENCY_SAMPLES: usize = 448;

const QMF_TAPS: usize = 10;
const HYBRID_TAPS: usize = 11;
const HYBRID_DELAY: usize = 3;
const HYBRID_ORDER: [usize; 16] = [0, 7, 1, 6, 2, 9, 3, 4, 10, 5, 11, 15, 8, 12, 13, 14];

#[inline]
fn c_add(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re + b.re, im: a.im + b.im }
}

#[inline]
fn c_sub(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re - b.re, im: a.im - b.im }
}

#[inline]
fn c_mul(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re * b.re - a.im * b.im, im: a.re * b.im + a.im * b.re }
}

#[inline]
fn c_conj(a: Complex) -> Complex {
    Complex { re: a.re, im: -a.im }
}

#[inline]
fn c_scale(a: Complex, s: f64) -> Complex {
    Complex { re: a.re * s, im: a.im * s }
}

#[inline]
fn tap_sign(tap: usize) -> f64 {
    if (tap & 2) == 0 { 1.0 } else { -1.0 }
}

/// Forward radix-2 FFT plan matching `joc::dsp::FftPlan(size, false)`.
struct FftPlan {
    size: usize,
    reverse: Vec<usize>,
    twiddle: Vec<Complex>,
    stage_begin: Vec<usize>,
}

impl FftPlan {
    fn forward(size: usize) -> Self {
        let mut reverse = vec![0usize; size];
        let mut reversed = 0usize;
        for index in 1..size {
            let mut bit = size >> 1;
            while (reversed & bit) != 0 {
                reversed ^= bit;
                bit >>= 1;
            }
            reversed ^= bit;
            reverse[index] = reversed;
        }
        let mut twiddle = Vec::new();
        let mut stage_begin = Vec::new();
        let mut length = 2usize;
        while length <= size {
            let angle = -2.0 * PI / length as f64;
            let step = Complex { re: angle.cos(), im: angle.sin() };
            stage_begin.push(twiddle.len());
            let mut factor = Complex { re: 1.0, im: 0.0 };
            for _ in 0..length / 2 {
                twiddle.push(factor);
                factor = c_mul(factor, step);
            }
            length <<= 1;
        }
        Self { size, reverse, twiddle, stage_begin }
    }

    fn apply(&self, data: &mut [Complex]) {
        let count = self.size;
        debug_assert_eq!(data.len(), count);
        if count < 2 {
            return;
        }
        for index in 1..count {
            let rev = self.reverse[index];
            if index < rev {
                data.swap(index, rev);
            }
        }
        // 特化首级（length == 2，旋转因子恒为 1 + 0i，免乘法且逐位一致）
        {
            let mut start = 0usize;
            while start < count {
                let even = data[start];
                let odd = data[start + 1];
                data[start] = c_add(even, odd);
                data[start + 1] = c_sub(even, odd);
                start += 2;
            }
        }
        let mut stage = 1usize;
        let mut length = 4usize;
        while length <= count {
            let table = &self.twiddle[self.stage_begin[stage]..];
            let half = length / 2;
            let mut start = 0usize;
            while start < count {
                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                {
                    for offset in 0..half {
                        let e = data[start + offset];
                        let o = data[start + offset + half];
                        let w = table[offset];
                        let even = f64x2(e.re, e.im);
                        let t1 = f64x2_mul(f64x2(o.re, o.re), f64x2(w.re, w.im));
                        let t2 = f64x2_mul(f64x2(o.im, o.im), f64x2(-w.im, w.re));
                        let odd = f64x2_add(t1, t2);
                        let a = f64x2_add(even, odd);
                        let b = f64x2_sub(even, odd);
                        data[start + offset] = Complex { re: f64x2_extract_lane::<0>(a), im: f64x2_extract_lane::<1>(a) };
                        data[start + offset + half] = Complex { re: f64x2_extract_lane::<0>(b), im: f64x2_extract_lane::<1>(b) };
                    }
                }
                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                {
                    for offset in 0..half {
                        let even = data[start + offset];
                        let odd = c_mul(data[start + offset + half], table[offset]);
                        data[start + offset] = c_add(even, odd);
                        data[start + offset + half] = c_sub(even, odd);
                    }
                }
                start += length;
            }
            length <<= 1;
            stage += 1;
        }
    }
}

pub struct RosellaFilterbank {
    channels: usize,
    /// 预转置并折叠系数 `0.5 * prototype * tap_sign(tap)` 的 `[QMF_TAPS][BANDS]` 表，便于连续向量化
    analysis_proto: [[f64; BANDS]; QMF_TAPS],
    /// 预转置并折叠系数 `prototype[(63 - band) * 10 + 9 - lag] * tap_sign(lag) * 2.0` 的 `[QMF_TAPS][BANDS]` 表
    synthesis_proto: [[f64; BANDS]; QMF_TAPS],
    rotation: [Complex; 64],
    hybrid_kernel: [Complex; 22],
    fft64: FftPlan,
    fft8: FftPlan,
    fft4: FftPlan,
    analysis_history: Vec<f64>,
    hybrid_history: Vec<Complex>,
    synthesis_history: Vec<Complex>,
    analysis_position: usize,
    hybrid_position: usize,
    synthesis_position: usize,
    spectrum: [Complex; BANDS],
    hybrid_eight: [Complex; 8],
    hybrid_four: [Complex; 4],
}

impl RosellaFilterbank {
    pub fn new(channels: usize) -> Self {
        let mut analysis_proto = [[0.0f64; BANDS]; QMF_TAPS];
        let mut synthesis_proto = [[0.0f64; BANDS]; QMF_TAPS];
        for tap in 0..QMF_TAPS {
            let a_sign = 0.5 * tap_sign(tap);
            let s_sign = 2.0 * tap_sign(tap);
            for band in 0..BANDS {
                analysis_proto[tap][band] =
                    f64::from(f32::from_bits(PROTOTYPE_BITS[band * QMF_TAPS + tap])) * a_sign;
                synthesis_proto[tap][band] =
                    f64::from(f32::from_bits(PROTOTYPE_BITS[(63 - band) * QMF_TAPS + 9 - tap])) * s_sign;
            }
        }
        let mut rotation = [Complex::default(); 64];
        for i in 0..64 {
            rotation[i] = Complex {
                re: f64::from(f32::from_bits(ROTATION_BITS[i][0])),
                im: f64::from(f32::from_bits(ROTATION_BITS[i][1])),
            };
        }
        let mut hybrid_kernel = [Complex::default(); 22];
        for i in 0..22 {
            hybrid_kernel[i] = Complex {
                re: f64::from(f32::from_bits(HYBRID_BITS[i][0])),
                im: f64::from(f32::from_bits(HYBRID_BITS[i][1])),
            };
        }
        Self {
            channels,
            analysis_proto,
            synthesis_proto,
            rotation,
            hybrid_kernel,
            fft64: FftPlan::forward(BANDS),
            fft8: FftPlan::forward(8),
            fft4: FftPlan::forward(4),
            analysis_history: vec![0.0; QMF_TAPS * channels * BANDS],
            hybrid_history: vec![Complex::default(); HYBRID_TAPS * channels * BANDS],
            synthesis_history: vec![Complex::default(); QMF_TAPS * channels * BANDS],
            analysis_position: 0,
            hybrid_position: 0,
            synthesis_position: 0,
            spectrum: [Complex::default(); BANDS],
            hybrid_eight: [Complex::default(); 8],
            hybrid_four: [Complex::default(); 4],
        }
    }

    pub fn reset(&mut self) {
        self.analysis_position = 0;
        self.hybrid_position = 0;
        self.synthesis_position = 0;
        self.analysis_history.fill(0.0);
        self.hybrid_history.fill(Complex::default());
        self.synthesis_history.fill(Complex::default());
    }

    pub fn analyze_qmf(&mut self, hops: &[f64], slots: usize, qmf: &mut Vec<Complex>) {
        let stride = self.channels * BANDS;
        qmf.resize(slots * stride, Complex::default());
        for slot in 0..slots {
            let pos = self.analysis_position;
            let dst_start = pos * stride;
            self.analysis_history[dst_start..dst_start + stride]
                .copy_from_slice(&hops[slot * stride..slot * stride + stride]);
            // 在子带循环外预计算 10 个历史行偏移，消除 640 次 `% 10` 并让内层沿 band 连续向量化
            let mut row_base = [0usize; QMF_TAPS];
            for (tap, rb) in row_base.iter_mut().enumerate() {
                let s = pos + tap + 1;
                let wrapped = if s >= QMF_TAPS { s - QMF_TAPS } else { s };
                *rb = wrapped * stride;
            }
            for channel in 0..self.channels {
                let ch_off = channel * BANDS;
                let mut even = [0.0f64; BANDS];
                let mut odd = [0.0f64; BANDS];
                for tap in 0..QMF_TAPS {
                    let src = &self.analysis_history[row_base[tap] + ch_off..row_base[tap] + ch_off + BANDS];
                    let proto = &self.analysis_proto[tap];
                    let dst = if (tap & 1) == 0 { &mut even } else { &mut odd };
                    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                    unsafe {
                        let s_ptr = src.as_ptr();
                        let p_ptr = proto.as_ptr();
                        let d_ptr = dst.as_mut_ptr();
                        let mut band = 0usize;
                        while band < BANDS {
                            let sv = core::ptr::read_unaligned(s_ptr.add(band) as *const v128);
                            let pv = core::ptr::read_unaligned(p_ptr.add(band) as *const v128);
                            let dv = core::ptr::read_unaligned(d_ptr.add(band) as *const v128);
                            core::ptr::write_unaligned(d_ptr.add(band) as *mut v128, f64x2_add(dv, f64x2_mul(sv, pv)));
                            band += 2;
                        }
                    }
                    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                    for band in 0..BANDS {
                        dst[band] += src[band] * proto[band];
                    }
                }
                for band in 0..BANDS {
                    self.spectrum[band] = c_mul(Complex { re: odd[band], im: even[band] }, self.rotation[band]);
                }
                self.fft64.apply(&mut self.spectrum);
                let out_base = slot * stride + ch_off;
                for band in 0..BANDS / 2 {
                    qmf[out_base + 2 * band] = c_scale(self.spectrum[band], 1.0 / 64.0);
                    qmf[out_base + 2 * band + 1] =
                        c_scale(c_conj(self.spectrum[63 - band]), 1.0 / 64.0);
                }
            }
            self.analysis_position = if pos + 1 == QMF_TAPS { 0 } else { pos + 1 };
        }
    }

    pub fn analyze_hybrid(&mut self, qmf: &[Complex], slots: usize, hybrid: &mut Vec<Complex>) {
        let stride = self.channels * BANDS;
        hybrid.resize(slots * self.channels * HYBRID_BANDS, Complex::default());
        for slot in 0..slots {
            let dst_start = self.hybrid_position * stride;
            self.hybrid_history[dst_start..dst_start + stride]
                .copy_from_slice(&qmf[slot * stride..slot * stride + stride]);
            for channel in 0..self.channels {
                let mut low = [Complex::default(); 16];
                for band in 0..3 {
                    if band == 0 {
                        self.hybrid_eight.fill(Complex::default());
                        for tap in 0..HYBRID_TAPS {
                            let history_slot = (self.hybrid_position + tap + 1) % HYBRID_TAPS;
                            let bin = (tap + HYBRID_DELAY + 1 + 16 - HYBRID_TAPS) % 8;
                            let sample =
                                self.hybrid_history[history_slot * stride + channel * BANDS];
                            self.hybrid_eight[bin] =
                                c_add(self.hybrid_eight[bin], c_mul(sample, self.hybrid_kernel[tap]));
                        }
                        self.fft8.apply(&mut self.hybrid_eight);
                        low[..8].copy_from_slice(&self.hybrid_eight);
                    } else {
                        self.hybrid_four.fill(Complex::default());
                        for tap in 0..HYBRID_TAPS {
                            let history_slot = (self.hybrid_position + tap + 1) % HYBRID_TAPS;
                            let bin = (tap + HYBRID_DELAY + 1 + 8 - HYBRID_TAPS) % 4;
                            let sample =
                                self.hybrid_history[history_slot * stride + channel * BANDS + band];
                            self.hybrid_four[bin] = c_add(
                                self.hybrid_four[bin],
                                c_mul(sample, self.hybrid_kernel[HYBRID_TAPS + tap]),
                            );
                        }
                        self.fft4.apply(&mut self.hybrid_four);
                        let offset = 4 + band * 4;
                        low[offset..offset + 4].copy_from_slice(&self.hybrid_four);
                    }
                }
                let out_base = (slot * self.channels + channel) * HYBRID_BANDS;
                for band in 0..16 {
                    hybrid[out_base + band] = low[HYBRID_ORDER[band]];
                }
                hybrid[out_base + 1] = c_conj(hybrid[out_base + 1]);
                hybrid[out_base + 3] = c_conj(hybrid[out_base + 3]);
                let delayed = (self.hybrid_position + HYBRID_TAPS - HYBRID_DELAY) % HYBRID_TAPS;
                let src_start = delayed * stride + channel * BANDS + 3;
                hybrid[out_base + 16..out_base + HYBRID_BANDS]
                    .copy_from_slice(&self.hybrid_history[src_start..src_start + BANDS - 3]);
            }
            self.hybrid_position = (self.hybrid_position + 1) % HYBRID_TAPS;
        }
    }

    pub fn synthesize_hybrid(&self, hybrid: &[Complex], slots: usize, qmf: &mut Vec<Complex>) {
        qmf.resize(slots * self.channels * BANDS, Complex::default());
        for row in 0..slots * self.channels {
            let src = &hybrid[row * HYBRID_BANDS..];
            let dst = &mut qmf[row * BANDS..];
            let mut b0 = c_add(src[0], src[2]);
            b0 = c_add(b0, src[4]);
            b0 = c_add(b0, src[6]);
            b0 = c_add(b0, src[7]);
            b0 = c_add(b0, src[9]);
            b0 = c_add(b0, c_conj(src[3]));
            b0 = c_add(b0, c_conj(src[1]));
            dst[0] = b0;
            dst[1] = c_add(c_add(c_add(src[12], src[5]), src[8]), src[10]);
            dst[2] = c_add(c_add(c_add(src[13], src[14]), src[15]), src[11]);
            dst[3..BANDS].copy_from_slice(&src[16..HYBRID_BANDS]);
        }
    }

    pub fn synthesize_qmf(&mut self, qmf: &[Complex], slots: usize, hops: &mut Vec<f64>) {
        let stride = self.channels * BANDS;
        hops.resize(slots * stride, 0.0);
        for slot in 0..slots {
            let pos = self.synthesis_position;
            let mut row_base = [0usize; QMF_TAPS];
            for (lag, rb) in row_base.iter_mut().enumerate() {
                let wrapped = if pos >= lag { pos - lag } else { pos + QMF_TAPS - lag };
                *rb = wrapped * stride;
            }
            for channel in 0..self.channels {
                let ch_off = channel * BANDS;
                let src_base = slot * stride + ch_off;
                for band in 0..BANDS / 2 {
                    self.spectrum[band] = c_conj(qmf[src_base + 2 * band]);
                    self.spectrum[32 + band] = qmf[src_base + 63 - 2 * band];
                }
                self.fft64.apply(&mut self.spectrum);
                let hist_base = pos * stride + ch_off;
                for band in 0..BANDS {
                    self.synthesis_history[hist_base + band] =
                        c_mul(self.spectrum[band], self.rotation[band]);
                }
                let out_hop = &mut hops[src_base..src_base + BANDS];
                out_hop.fill(0.0);
                for lag in 0..QMF_TAPS {
                    let src = &self.synthesis_history[row_base[lag] + ch_off..row_base[lag] + ch_off + BANDS];
                    let proto = &self.synthesis_proto[lag];
                    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                    unsafe {
                        let p_ptr = proto.as_ptr();
                        let o_ptr = out_hop.as_mut_ptr();
                        let mut band = 0usize;
                        if (lag & 1) == 0 {
                            while band < BANDS {
                                let sv = f64x2(src[band].re, src[band + 1].re);
                                let pv = core::ptr::read_unaligned(p_ptr.add(band) as *const v128);
                                let ov = core::ptr::read_unaligned(o_ptr.add(band) as *const v128);
                                core::ptr::write_unaligned(o_ptr.add(band) as *mut v128, f64x2_add(ov, f64x2_mul(sv, pv)));
                                band += 2;
                            }
                        } else {
                            while band < BANDS {
                                let sv = f64x2(src[band].im, src[band + 1].im);
                                let pv = core::ptr::read_unaligned(p_ptr.add(band) as *const v128);
                                let ov = core::ptr::read_unaligned(o_ptr.add(band) as *const v128);
                                core::ptr::write_unaligned(o_ptr.add(band) as *mut v128, f64x2_add(ov, f64x2_mul(sv, pv)));
                                band += 2;
                            }
                        }
                    }
                    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                    if (lag & 1) == 0 {
                        for band in 0..BANDS {
                            out_hop[band] += src[band].re * proto[band];
                        }
                    } else {
                        for band in 0..BANDS {
                            out_hop[band] += src[band].im * proto[band];
                        }
                    }
                }
            }
            self.synthesis_position = if pos + 1 == QMF_TAPS { 0 } else { pos + 1 };
        }
    }
}

// IEEE-754 float32 bit patterns from JustOneCacophony `rosella_filterbank_tables.h` (MIT License).
const PROTOTYPE_BITS: [u32; 640] = [
    0x38c4d852, 0xba4a02dc, 0x3a6578cf, 0x3bdc4548, 0x3bd1c4cd, 0xbdfd1143, 0x3dad2a07, 0x3f62101b,
    0x3f0fdb90, 0xb9f5a8cd, 0x38ff34a0, 0xba575f54, 0x3a85863e, 0x3bdd7636, 0x3bbfe0c8, 0xbe0104e4,
    0x3dc423a6, 0x3f63bc0e, 0x3f0c94b4, 0xbb3785cf, 0x39062702, 0xba655efc, 0x3a981cf7, 0x3bdeaf30,
    0x3bac85d3, 0xbe036eb8, 0x3ddb9472, 0x3f654e88, 0x3f094c63, 0xbba186a0, 0x3904d7b9, 0xba738a06,
    0x3aaa9f00, 0x3bdff377, 0x3b97ac0f, 0xbe05c4b0, 0x3df37959, 0x3f66c7c7, 0x3f060337, 0xbbe2fea7,
    0x3900f06b, 0xba80f403, 0x3abd16cf, 0x3be14486, 0x3b814796, 0xbe080537, 0x3e05e794, 0x3f682758,
    0x3f02b9da, 0xbc0ff217, 0x38f264c8, 0xba8841a4, 0x3acf7cd8, 0x3be2a444, 0x3b529b5a, 0xbe0a2eb3,
    0x3e124953, 0x3f696ce8, 0x3efee1fa, 0xbc2c27de, 0x38ddf0f8, 0xba8fa662, 0x3ae1d146, 0x3be4147f,
    0x3b1f6857, 0xbe0c3f8f, 0x3e1ee01a, 0x3f6a9840, 0x3ef8526c, 0xbc464e9c, 0x38c5c1ba, 0xba97211a,
    0x3af413c2, 0x3be5978d, 0x3ad1c5dd, 0xbe0e3631, 0x3e2baa19, 0x3f6ba916, 0x3ef1c662, 0xbc5e6650,
    0x38a8d9ee, 0xba9eace2, 0x3b03213a, 0x3be72fb9, 0x3a3be2ba, 0xbe1010f5, 0x3e38a571, 0x3f6c9f31,
    0x3eeb3f1f, 0xbc74811a, 0x38889a9c, 0xbaa63934, 0x3b0c2787, 0x3be8de7c, 0xb966a1b3, 0xbe11ce45,
    0x3e45d011, 0x3f6d7a64, 0x3ee4bdd6, 0xbc845a9b, 0x3849c020, 0xbaadc132, 0x3b151b5e, 0x3beaa582,
    0xba9ea846, 0xbe136c81, 0x3e5327fb, 0x3f6e3a83, 0x3ede43c9, 0xbc8d88be, 0x37f796e9, 0xbab53ddb,
    0x3b1dfb75, 0x3bec86b4, 0xbb13d6e2, 0xbe14ea02, 0x3e60ab10, 0x3f6edf6c, 0x3ed7d223, 0xbc95d392,
    0x3725c856, 0xbabca339, 0x3b26c72d, 0x3bee83ff, 0xbb5c0039, 0xbe164528, 0x3e6e5711, 0x3f6f6903,
    0x3ed16a25, 0xbc9d4039, 0xb73805ca, 0xbac3ea23, 0x3b2f7c67, 0x3bf09e41, 0xbb93ee66, 0xbe177c54,
    0x3e7c29ca, 0x3f6fd731, 0x3ecb0cf1, 0xbca3d6a6, 0xb808903c, 0xbacb0646, 0x3b3819c0, 0x3bf2d6fd,
    0xbbbbbc3b, 0xbe188de0, 0x3e85106e, 0x3f7029ee, 0x3ec4bbb0, 0xbca99ff1, 0xb8654d4c, 0xbad1efd4,
    0x3b409e92, 0x3bf52e99, 0xbbe56f45, 0xbe197834, 0x3e8c1cf6, 0x3f70612f, 0x3ebe7787, 0xbcaea0d2,
    0xb8a28b05, 0xbad89f0e, 0x3b49088b, 0x3bf7a685, 0xbc0885e6, 0xbe1a39aa, 0x3e933943, 0x3f707cf7,
    0x3eb84191, 0xbcb2dfb5, 0xb8d2eb1e, 0xbadf063e, 0x3b5156a1, 0x3bfa3ef4, 0xbc1f4ab9, 0xbe1ad0ae,
    0x3e9a6413, 0x3f707d50, 0x3eb21ae4, 0xbcb663ec, 0xb901b198, 0xbae51c6f, 0x3b5987e2, 0x3bfcf819,
    0xbc3707a7, 0xbe1b3ba9, 0x3ea19c1e, 0x3f706249, 0x3eac048f, 0xbcb93438, 0xb919d23c, 0xbaead961,
    0x3b619b66, 0x3bffd1b0, 0xbc4fbde9, 0xbe1b790a, 0x3ea8e017, 0x3f702bf9, 0x3ea5ff9a, 0xbcbb5706,
    0xb9318225, 0xbaf0312b, 0x3b699092, 0x3c0165b9, 0xbc696e61, 0xbe1b8745, 0x3eb02eac, 0x3f6fda81,
    0x3ea00d0a, 0xbcbcd1a4, 0xb948ef52, 0xbaf51d36, 0x3b71660e, 0x3c02f24e, 0xbc820c87, 0xbe1b64d0,
    0x3eb7867f, 0x3f6f6e04, 0x3e9a2dcf, 0xbcbdab50, 0xb95fd391, 0xbaf993c9, 0x3b791a1c, 0x3c048e43,
    0xbc8fdf02, 0xbe1b102e, 0x3ebee628, 0x3f6ee6b0, 0x3e9462df, 0xbcbdeb60, 0xb975de58, 0xbafd8bf5,
    0x3b8056cd, 0x3c063880, 0xbc9e2e7d, 0xbe1a87dd, 0x3ec64c4d, 0x3f6e44bb, 0x3e8ead1f, 0xbcbd9754,
    0xb9857f6a, 0xbb007efc, 0x3b840f7a, 0x3c07f055, 0xbcacfa53, 0xbe19ca6f, 0x3ecdb77f, 0x3f6d885c,
    0x3e890d6c, 0xbcbcb5c6, 0xb98f811e, 0xbb01eff8, 0x3b87b68d, 0x3c09b46f, 0xbcbc41c8, 0xbe18d677,
    0x3ed5264a, 0x3f6cb1d7, 0x3e838497, 0xbcbb4da1, 0xb998e9ae, 0xbb031600, 0x3b8b4bb3, 0x3c0b837d,
    0xbccc03ee, 0xbe17aa98, 0x3edc973b, 0x3f6bc171, 0x3e7c26d5, 0xbcb96622, 0xb9a1ae07, 0xbb03ee69,
    0x3b8eced1, 0x3c0d5c1c, 0xbcdc3f83, 0xbe16457a, 0x3ee408da, 0x3f6ab77a, 0x3e71754a, 0xbcb705ec,
    0xb9a9c14a, 0xbb047562, 0x3b923fa0, 0x3c0f3ce7, 0xbcecf323, 0xbe14a5c6, 0x3eeb79a7, 0x3f699446,
    0x3e66f5f0, 0xbcb432f9, 0xb9b125a1, 0xbb04a95c, 0x3b959dee, 0x3c112383, 0xbcfe1d0d, 0xbe12ca48,
    0x3ef2e828, 0x3f68582f, 0x3e5caa17, 0xbcb0f53a, 0xb9b7c7e1, 0xbb0486b5, 0x3b98e92f, 0x3c130dfe,
    0xbd07dda3, 0xbe10b1be, 0x3efa52d5, 0x3f670397, 0x3e5292ef, 0xbcad53da, 0xb9bda9ed, 0xbb040cb0,
    0x3b9c2160, 0x3c14f9ac, 0xbd10e5d6, 0xbe0e5b05, 0x3f00dc17, 0x3f6596e5, 0x3e48b1a9, 0xbca9556d,
    0xb9c2d2ee, 0xbb0338d5, 0x3b9f4593, 0x3c16e3be, 0xbd1a25cf, 0xbe0bc4fe, 0x3f048b54, 0x3f64127e,
    0x3e3f0743, 0xbca5011d, 0xb9c73aa7, 0xbb0208fe, 0x3ba2553c, 0x3c18c931, 0xbd239c29, 0xbe08ee98,
    0x3f08365e, 0x3f6276d6, 0x3e3594b2, 0xbca05df8, 0xb9caedcd, 0xbb007ddd, 0x3ba550eb, 0x3c1aa70b,
    0xbd2d475c, 0xbe05d6cc, 0x3f0bdc6e, 0x3f60c461, 0x3e2c5acf, 0xbc9b73d2, 0xb9cdf339, 0xbafd2d45,
    0x3ba837f4, 0x3c1c79ba, 0xbd3725a6, 0xbe027ca8, 0x3f0f7cc1, 0x3f5efb9a, 0x3e235a5a, 0xbc9649ae,
    0xb9d05708, 0xbaf8a5bb, 0x3bab0a5a, 0x3c1e3dff, 0xbd413593, 0xbdfdbe8e, 0x3f131690, 0x3f5d1d04,
    0x3e1a93f5, 0xbc90e5cf, 0xb9d22d59, 0xbaf365f6, 0x3badc79e, 0x3c1fef7f, 0xbd4b7503, 0xbdf5fbb5,
    0x3f16a918, 0x3f5b2921, 0x3e12081f, 0xbc8b5076, 0xb9d37d43, 0xbaed6e78, 0x3bb06f97, 0x3c218aba,
    0xbd55e1e4, 0xbdedaf0f, 0x3f1a3391, 0x3f59207d, 0x3e09b75e, 0xbc8590bd, 0xb9d45da3, 0xbae6c10f,
    0x3bb302a8, 0x3c230be3, 0xbd6079fb, 0xbde4d777, 0x3f1db538, 0x3f5703a2, 0x3e01a20e, 0xbc7f5a5d,
    0xb9d4f05f, 0xbadf5f79, 0x3bb58026, 0x3c246e25, 0xbd6b3ae1, 0xbddb7357, 0x3f212d4b, 0x3f54d326,
    0x3df390bf, 0xbc735aae, 0xb9d54281, 0xbad74da3, 0x3bb7e806, 0x3c25ac9a, 0xbd7621e4, 0xbdd181d1,
    0x3f249b06, 0x3f528f9a, 0x3de454e9, 0xbc672f05, 0xb9d56f24, 0xbace8dca, 0x3bba3a66, 0x3c26c282,
    0xbd809641, 0xbdc701b0, 0x3f27fda9, 0x3f50399b, 0x3dd590f7, 0xbc5ae749, 0xb9d58e4c, 0xbac5248b,
    0x3bbc7763, 0x3c27aad8, 0xbd862be5, 0xbdbbf239, 0x3f2b5473, 0x3f4dd1c1, 0x3dc744a5, 0xbc4e907f,
    0xb9d5c1a7, 0xbabb1593, 0x3bbe9eef, 0x3c286024, 0xbd8bd057, 0xbdb052ab, 0x3f2e9ea7, 0x3f4b58b4,
    0x3db96fbe, 0xbc42358b, 0xb9d63234, 0xbab066ba, 0x3bc0b12d, 0x3c28dcee, 0xbd9181f7, 0xbda42280,
    0x3f31db8a, 0x3f48cf10, 0x3dac119a, 0xbc35e6c8, 0xb9d6f847, 0xbaa51d61, 0x3bc2ae7f, 0x3c291bb4,
    0xbd973f27, 0xbd97613b, 0x3f350a60, 0x3f46357f, 0x3d9f29dd, 0xbc29b046, 0xb9d836d6, 0xba993df6,
    0x3bc4973c, 0x3c2916ce, 0xbd9d0618, 0xbd8a0eb7, 0x3f382a77, 0x3f438ca7, 0x3d92b7bc, 0xbc1d9d39,
    0xb9da1305, 0xba8ccf88, 0x3bc66c00, 0x3c28c82b, 0xbda2d50a, 0xbd785589, 0x3f3b3b19, 0x3f40d538,
    0x3d86b9d7, 0xbc11bc0a, 0xb9dca34c, 0xba7faed7, 0x3bc82d30, 0x3c2829e9, 0xbda8aa11, 0xbd5b6aea,
    0x3f3e3b97, 0x3f3e0fdc, 0x3d765e1f, 0xbc0614f9, 0xb9e00a8f, 0xba64b78a, 0x3bc9dba3, 0x3c27360f,
    0xbdae8325, 0xbd3d5e3d, 0x3f412b43, 0x3f3b3d43, 0x3d602cd8, 0xbbf56f88, 0xb9e4664e, 0xba48c75c,
    0x3bcb77fd, 0x3c25e629, 0xbdb45e50, 0xbd1e2ff4, 0x3f440974, 0x3f385e1c, 0x3d4adc0c, 0xbbdf5d9c,
    0xb9e9d597, 0xba2bea8f, 0x3bcd03af, 0x3c24343b, 0xbdba395a, 0xbcfbc2d3, 0x3f46d587, 0x3f357324,
    0x3d366852, 0xbbc9fd69, 0xb9f06e87, 0xba0e350a, 0x3bce7f0d, 0x3c22194e, 0xbdc0121d, 0xbcb8e7d2,
    0x3f498edb, 0x3f327d05, 0x3d22cd7d, 0xbbb572ec, 0xb9f83a8f, 0xb9df5437, 0x3bcfebeb, 0x3c1f9008,
    0xbdc5e650, 0xbc67a577, 0x3f4c34d2, 0x3f2f7c78, 0x3d100809, 0xbba1c8bf, 0xba00a6cf, 0xb9a0bb4d,
    0x3bd14b15, 0x3c1c9125, 0xbdcbb39c, 0xbbb21dba, 0x3f4ec6d6, 0x3f2c7231, 0x3cfc282e, 0xbb8f0ada,
    0xba05de8f, 0xb9417ab9, 0x3bd29e41, 0x3c1916d2, 0xbdd1779c, 0x3b67a5f9, 0x3f514459, 0x3f295ee8,
    0x3cd9d490, 0xbb7aafe3, 0xba0bcaa1, 0xb87bc5d2, 0x3bd3e688, 0x3c151a08, 0xbdd72fc9, 0x3c513949,
    0x3f53accd, 0x3f26435e, 0x3cb90c8d, 0xbb593c5e, 0xba126c17, 0x388bb55d, 0x3bd525a0, 0x3c1094bf,
    0xbddcd99a, 0x3cb669b5, 0x3f55ffa8, 0x3f232037, 0x3c99c919, 0xbb3a09a3, 0xba19b8cc, 0x394caa1c,
    0x3bd65d25, 0x3c0b8072, 0xbde27276, 0x3d032a90, 0x3f583c72, 0x3f1ff634, 0x3c77ead1, 0xbb1d1f75,
    0xba21b93d, 0x39aaa138, 0x3bd78ef4, 0x3c05d65a, 0xbde7f7b6, 0x3d2c2ba5, 0x3f5a62b1, 0x3f1cc61e,
    0x3c3f0e8e, 0xbb01cef9, 0xba2a615c, 0x39efaa4b, 0x3bd8bd3a, 0x3bff2102, 0xbded66a6, 0x3d563438,
    0x3f5c71f8, 0x3f19908d, 0x3c08d27c, 0xbad1da75, 0xba338dc4, 0x3a1ab464, 0x3bd9ea29, 0x3bf15237,
    0xbdf2bc90, 0x3d809ffb, 0x3f5e69f7, 0x3f165668, 0x3ba9d8a1, 0xbaa17d8e, 0xba3dcddd, 0x3a3e13c2,
    0x3bdb176a, 0x3be232f3, 0xbdf7f678, 0x3d96a58b, 0x3f6049cb, 0x3f1318ff, 0x3b10daf0, 0xba506296,
];

const ROTATION_BITS: [[u32; 2]; 64] = [
    [0x3f7ffb11, 0xbc490e90], [0x3f7fd397, 0xbd16c32c], [0x3f7f84ab, 0xbd7b2b74], [0x3f7f0e58, 0xbdafb680],
    [0x3f7e70b0, 0xbde1bc2e], [0x3f7dabcc, 0xbe09cf86], [0x3f7cbfc9, 0xbe22abb6], [0x3f7baccd, 0xbe3b6ecf],
    [0x3f7a7302, 0xbe541501], [0x3f791298, 0xbe6c9a7f], [0x3f778bc5, 0xbe827dc0], [0x3f75dec6, 0xbe8e9a22],
    [0x3f740bdd, 0xbe9aa086], [0x3f721352, 0xbea68f12], [0x3f6ff573, 0xbeb263ef], [0x3f6db293, 0xbebe1d4a],
    [0x3f6b4b0c, 0xbec9b953], [0x3f68bf3c, 0xbed53641], [0x3f660f88, 0xbee0924f], [0x3f633c5a, 0xbeebcbbb],
    [0x3f604621, 0xbef6e0cb], [0x3f5d2d53, 0xbf00e7e4], [0x3f59f26a, 0xbf064b82], [0x3f5695e5, 0xbf0b9a6b],
    [0x3f531849, 0xbf10d3cd], [0x3f4f7a1f, 0xbf15f6d9], [0x3f4bbbf8, 0xbf1b02c6], [0x3f47de65, 0xbf1ff6cb],
    [0x3f43e200, 0xbf24d225], [0x3f3fc767, 0xbf299415], [0x3f3b8f3b, 0xbf2e3bde], [0x3f373a23, 0xbf32c8c9],
    [0x3f32c8c9, 0xbf373a23], [0x3f2e3bde, 0xbf3b8f3b], [0x3f299415, 0xbf3fc767], [0x3f24d225, 0xbf43e200],
    [0x3f1ff6cb, 0xbf47de65], [0x3f1b02c6, 0xbf4bbbf8], [0x3f15f6d9, 0xbf4f7a1f], [0x3f10d3cd, 0xbf531849],
    [0x3f0b9a6b, 0xbf5695e5], [0x3f064b82, 0xbf59f26a], [0x3f00e7e4, 0xbf5d2d53], [0x3ef6e0cb, 0xbf604621],
    [0x3eebcbbb, 0xbf633c5a], [0x3ee0924f, 0xbf660f88], [0x3ed53641, 0xbf68bf3c], [0x3ec9b953, 0xbf6b4b0c],
    [0x3ebe1d4a, 0xbf6db293], [0x3eb263ef, 0xbf6ff573], [0x3ea68f12, 0xbf721352], [0x3e9aa086, 0xbf740bdd],
    [0x3e8e9a22, 0xbf75dec6], [0x3e827dc0, 0xbf778bc5], [0x3e6c9a7f, 0xbf791298], [0x3e541501, 0xbf7a7302],
    [0x3e3b6ecf, 0xbf7baccd], [0x3e22abb6, 0xbf7cbfc9], [0x3e09cf86, 0xbf7dabcc], [0x3de1bc2e, 0xbf7e70b0],
    [0x3dafb680, 0xbf7f0e58], [0x3d7b2b74, 0xbf7f84ab], [0x3d16c32c, 0xbf7fd397], [0x3c490e90, 0xbf7ffb11],
];

const HYBRID_BITS: [[u32; 2]; 22] = [
    [0xbc1d3ef4, 0x3b824448], [0xbca79ce3, 0x3ca79ce3], [0xbca7b2c8, 0x3d4a6e07], [0x00000000, 0x3da1c178],
    [0x3d1c2248, 0x3dbc7865], [0x3da2cd88, 0x3da2cd88], [0x3de24f10, 0x3d3b7afb], [0x3e000000, 0x00000000],
    [0x3de21300, 0xbd3b4939], [0x3d16a6c1, 0xbd16a6c1], [0x3cf2014d, 0xbd921020], [0xbc0e704e, 0x3c0e7048],
    [0x00000000, 0x3cdadd8c], [0x3cac3792, 0x3cac3796], [0x00000000, 0x00000000], [0xbd4f5923, 0x3d4f5923],
    [0x00000000, 0x3e280c88], [0x3e28ad47, 0x3e28ad47], [0x3e800000, 0x00000000], [0x3e28adb3, 0xbe28adb3],
    [0x00000000, 0xbe0f9782], [0xbd579b95, 0xbd579b95],
];

#[cfg(test)]
mod tests {
    use super::*;

    const ANALYSIS_VECTORS: [(usize, (f64, f64)); 45] = [
        (0, (7.775565228424679e-06, 7.906356926119044e-05)),
        (1, (0.00012425227206597824, -4.6868619154722554e-05)),
        (31, (-4.138787216985311e-05, 5.162831590295054e-05)),
        (63, (-3.295086025588919e-05, -1.278928940280279e-06)),
        (64, (-3.351389443094305e-05, -0.00022684860394147635)),
        (69, (5.8879855585687005e-05, -0.0002184987979386939)),
        (127, (0.00017914426737246358, 9.642064782431324e-05)),
        (131, (0.0007132287349731125, 0.005832527881460842)),
        (175, (-0.0007411187757106858, 0.0006807654251128285)),
        (242, (-0.00614632667390274, -0.0018421222212599044)),
        (257, (0.019850879270364816, -0.006693042832175101)),
        (293, (-0.012195686344065404, -0.05921478919952099)),
        (301, (-0.002478141082434576, -0.003954837666622094)),
        (326, (-0.0025580636031437235, 0.0011174056358154022)),
        (510, (-0.017663241703992184, 0.0035507173965086524)),
        (544, (-0.008784632095067399, -0.009135393193440677)),
        (574, (-0.0009629093082367752, 0.0013287365759095497)),
        (603, (-0.0005141177077425535, 0.013385273817837683)),
        (637, (0.011278058600388273, 0.005937452476230072)),
        (643, (-0.00696332728884343, -0.004978700787364526)),
        (729, (0.0050457117591332055, 0.0016826727046474407)),
        (775, (0.003469262666915679, -0.004257569406861563)),
        (790, (-0.026299750617793667, 0.00416375313051273)),
        (856, (-0.011484924452018283, -0.00982872323688277)),
        (922, (0.012688560629388848, -0.00728168396968646)),
        (1000, (0.0011519072188212057, 0.006119400449478027)),
        (1061, (0.020940840595677954, -0.06189070534623452)),
        (1207, (0.010885743908845955, -0.006471503744246215)),
        (1431, (-0.007917589523676893, -0.004370087901858095)),
        (1458, (-0.008628466739126659, -0.0049257923325374)),
        (1511, (-0.004288762266687254, -0.0037576188137696497)),
        (1883, (0.008904981656753283, 0.004748622951092901)),
        (1985, (-0.01717853841839118, 0.033529024231708275)),
        (2009, (-0.006341206558393465, -0.0074488295721425605)),
        (2092, (0.004890829038856598, -0.0021667714905464486)),
        (2158, (0.006867229461380485, -0.0007371346599858038)),
        (2334, (-0.008248554400186915, -0.008662518985429475)),
        (2341, (-0.050888945810442746, 0.04982127826658001)),
        (2357, (-0.005734420983740394, -0.00038765299755766716)),
        (2429, (0.005443893166595231, -0.004923640532580573)),
        (2634, (0.011669730754497142, 0.020050423296197745)),
        (2779, (0.00020074872192237295, -0.006839871400930875)),
        (2955, (0.015493214930132214, 0.0018690053738887411)),
        (3008, (-0.011124416898103392, 0.006642606867866255)),
        (3071, (0.01165356921865766, -0.0044997289743379885)),
    ];

    const HYBRID_VECTORS: [(usize, (f64, f64)); 45] = [
        (0, (5.868502326194375e-06, 1.7811152741480289e-06)),
        (1, (-5.4090964786860795e-06, -2.8902191018360635e-06)),
        (31, (0.0, 0.0)),
        (63, (0.0, 0.0)),
        (64, (0.0, 0.0)),
        (83, (-1.5188745949094245e-05, 9.09168380003381e-06)),
        (127, (0.0, 0.0)),
        (158, (0.00022583760103915134, -0.0004918103466920481)),
        (211, (0.0, 0.0)),
        (291, (0.0, 0.0)),
        (309, (-0.00015653046815661031, -0.0007306572668268195)),
        (353, (0.0, 0.0)),
        (362, (0.0, 0.0)),
        (392, (0.0007376543189844669, 0.00037513740947532886)),
        (614, (8.188514820841106e-06, 0.00018887636186503467)),
        (655, (-0.0002652390760717492, -0.0003838899787227982)),
        (691, (-0.0006112716629595866, -0.0002847050760692751)),
        (726, (-0.018681684150467052, 0.0024137001732511764)),
        (766, (-0.0011129045309462016, -0.0020692542444214848)),
        (774, (0.0008947778929531689, 0.0023555612398049788)),
        (878, (0.15610973092082112, 0.027180902851271033)),
        (933, (-0.0009923870793706617, -0.0004164569559879513)),
        (950, (-0.010556238335200434, -0.001222834781836447)),
        (1030, (0.012704796696902542, 0.0067623566227308024)),
        (1109, (-0.15244884147047966, -0.10978580650105556)),
        (1204, (-0.003434582532641294, 0.013677101643146762)),
        (1277, (0.002232145931138603, -0.00245876551959133)),
        (1452, (0.0013877744513344833, 0.010560167634531287)),
        (1722, (-0.008778455102118702, -0.009435079990235172)),
        (1754, (0.0008815091566413778, -0.0035065893857165464)),
        (1818, (-0.016024996427009656, 0.0034474393638554944)),
        (2265, (-0.045198220401304445, -0.10361062266400728)),
        (2388, (0.0005725894600346051, 0.0015359513917156335)),
        (2418, (-0.0019316669156428739, 0.21602300351272932)),
        (2517, (0.00201767915456565, -0.0028188485607173333)),
        (2596, (-0.00038944457447919844, 0.0015101147811087895)),
        (2809, (-0.008143911805470605, 0.01292515077837547)),
        (2817, (-0.0027510729690434243, 0.006659055212161834)),
        (2836, (-9.369629609244992e-05, -0.0026304132267606292)),
        (2922, (0.019245886198162414, -0.009431432730065513)),
        (3169, (-0.010855219707682658, 0.013010869795091879)),
        (3343, (-0.04505161077995541, -0.11044313232127823)),
        (3555, (-0.003976142798898398, -0.007486276873628099)),
        (3619, (0.00010380687898299806, 0.001843237344836469)),
        (3695, (-0.007436310982457473, -0.013161158071572683)),
    ];

    const FOLD_VECTORS: [(usize, (f64, f64)); 45] = [
        (0, (-2.109375, -0.71875)),    (1, (0.046875, 0.0)),          (31, (-0.09375, 0.71875)),
        (63, (0.515625, -0.359375)),   (64, (-1.03125, -0.296875)),   (69, (-0.75, 0.46875)),
        (127, (0.453125, 0.125)),      (131, (0.234375, 0.546875)),   (175, (-0.703125, 0.390625)),
        (242, (0.03125, -0.03125)),    (257, (0.625, 0.171875)),      (293, (-0.328125, -0.671875)),
        (301, (0.21875, -0.5625)),     (326, (-0.734375, -0.421875)), (510, (-0.1875, -0.203125)),
        (544, (-0.328125, 0.25)),      (574, (-0.25, 0.28125)),       (603, (-0.140625, -0.28125)),
        (637, (-0.578125, 0.5625)),    (643, (-0.265625, -0.125)),    (729, (0.78125, 0.28125)),
        (775, (0.671875, 0.140625)),   (790, (-0.078125, 0.15625)),   (856, (0.390625, -0.46875)),
        (922, (-0.71875, 0.421875)),   (1000, (-0.21875, 0.71875)),   (1061, (0.5, 0.59375)),
        (1207, (0.421875, 0.671875)),  (1431, (-0.4375, 0.65625)),    (1458, (0.421875, 0.078125)),
        (1511, (0.59375, -0.15625)),   (1883, (0.1875, 0.3125)),      (1985, (0.1875, -0.5625)),
        (2009, (-0.46875, -0.640625)), (2092, (-0.21875, 0.671875)),  (2158, (0.25, 0.046875)),
        (2334, (0.546875, -0.234375)), (2341, (-0.75, -0.328125)),    (2357, (0.34375, -0.109375)),
        (2429, (-0.75, 0.484375)),     (2634, (-0.34375, -0.359375)), (2779, (-0.6875, -0.484375)),
        (2955, (-0.390625, 0.75)),     (3008, (-0.359375, -0.59375)), (3071, (0.734375, -0.328125)),
    ];

    const SYNTHESIS_VECTORS: [(usize, f64); 45] = [
        (0, -0.001658459165691889),   (1, 0.010948236643244243),   (31, -0.10085266025508711),
        (63, -0.003503870976352294),  (64, 0.0034821124123800007), (69, 0.0036009386713644993),
        (127, -0.004572690451391407), (131, -0.0968983768626099),  (175, 3.956732506047194),
        (242, -0.02213695704158057),  (257, 5.161514411138107),    (293, -2.22783403263535),
        (301, 1.658025919090119),     (326, 0.7270199192910349),   (510, 10.646246826011666),
        (544, 4.02304233235568),      (574, -1.8869149188681806),  (603, -3.6776755660477827),
        (637, 7.303828443375595),     (643, -6.429907198877739),   (729, 0.5963645962389459),
        (775, 3.801043327575303),     (790, -31.546778942872983),  (856, -0.16830000749121746),
        (922, -2.2137404260494975),   (1000, 0.24234450303821295), (1061, 0.13427657788640274),
        (1207, -7.446434384896017),   (1431, -5.137441688406155),  (1458, -6.380668393736482),
        (1511, -5.013969777723457),   (1883, -6.706452727886115),  (1985, 9.437019480312102),
        (2009, -7.787276846635089),   (2092, -1.285900598190846),  (2158, -9.98553088525826),
        (2334, 0.621609996592438),    (2341, 4.2410850082140366),  (2357, 0.7274497164538002),
        (2429, 4.407873764785114),    (2634, -5.023050721472806),  (2779, -0.7007366475135158),
        (2955, 4.26452198462612),     (3008, 4.390815174418314),   (3071, -13.869120688929403),
    ];

    fn c_dist(a: Complex, b: (f64, f64)) -> f64 {
        (a.re - b.0).hypot(a.im - b.1)
    }

    #[test]
    fn reference_vectors_streaming_and_isolation() {
        let slots = 24usize;
        let channels = 2usize;
        let mut input = vec![0.0f64; slots * channels * 64];
        for (index, slot) in input.iter_mut().enumerate() {
            *slot = (((index * 37 + 11) % 257) as i32 - 128) as f64 / 128.0;
        }
        let mut bank = RosellaFilterbank::new(channels);
        let mut qmf = Vec::new();
        let mut hybrid = Vec::new();
        bank.analyze_qmf(&input, slots, &mut qmf);
        bank.analyze_hybrid(&qmf, slots, &mut hybrid);
        for (idx, expected) in ANALYSIS_VECTORS {
            let err = c_dist(qmf[idx], expected);
            assert!(err < 1e-10, "analysis[{idx}] err={err}");
        }
        for (idx, expected) in HYBRID_VECTORS {
            let err = c_dist(hybrid[idx], expected);
            assert!(err < 1e-10, "hybrid[{idx}] err={err}");
        }

        let mut synthetic = vec![Complex::default(); slots * channels * 77];
        for (index, slot) in synthetic.iter_mut().enumerate() {
            *slot = Complex {
                re: (((index * 17 + 3) % 101) as i32 - 50) as f64 / 64.0,
                im: (((index * 13 + 7) % 97) as i32 - 48) as f64 / 64.0,
            };
        }
        let mut folded = Vec::new();
        let mut time = Vec::new();
        bank.synthesize_hybrid(&synthetic, slots, &mut folded);
        bank.synthesize_qmf(&folded, slots, &mut time);
        for (idx, expected) in FOLD_VECTORS {
            let err = c_dist(folded[idx], expected);
            assert!(err < 1e-10, "fold[{idx}] err={err}");
        }
        for (idx, expected) in SYNTHESIS_VECTORS {
            let err = (time[idx] - expected).abs();
            assert!(err < 1e-10, "synthesis[{idx}] err={err}");
        }

        for _ in 0..2 {
            bank.reset();
            let mut joined_qmf = Vec::new();
            let mut joined_hybrid = Vec::new();
            let mut joined_folded = Vec::new();
            let mut joined_time = Vec::new();
            let mut first = 0usize;
            for count in [0usize, 1, 7, 0, 3, 13] {
                let mut pq = Vec::new();
                let mut ph = Vec::new();
                let mut pf = Vec::new();
                let mut pt = Vec::new();
                bank.analyze_qmf(&input[first * channels * 64..(first + count) * channels * 64], count, &mut pq);
                bank.analyze_hybrid(&pq, count, &mut ph);
                bank.synthesize_hybrid(&synthetic[first * channels * 77..(first + count) * channels * 77], count, &mut pf);
                bank.synthesize_qmf(&pf, count, &mut pt);
                joined_qmf.extend_from_slice(&pq);
                joined_hybrid.extend_from_slice(&ph);
                joined_folded.extend_from_slice(&pf);
                joined_time.extend_from_slice(&pt);
                first += count;
            }
            assert!(joined_qmf == qmf);
            assert!(joined_hybrid == hybrid);
            assert!(joined_folded == folded);
            assert_eq!(joined_time, time);
        }

        for channel in 0..channels {
            let mut mono = RosellaFilterbank::new(1);
            let mut mono_in = Vec::with_capacity(slots * 64);
            for slot in 0..slots {
                let start = (slot * channels + channel) * 64;
                mono_in.extend_from_slice(&input[start..start + 64]);
            }
            let mut mq = Vec::new();
            let mut mh = Vec::new();
            mono.analyze_qmf(&mono_in, slots, &mut mq);
            mono.analyze_hybrid(&mq, slots, &mut mh);
            for slot in 0..slots {
                assert!(
                    mh[slot * 77..(slot + 1) * 77]
                        == hybrid[(slot * channels + channel) * 77..(slot * channels + channel + 1) * 77]
                );
            }
        }
    }

    #[test]
    fn roundtrip_latency_and_gain() {
        let mut bank = RosellaFilterbank::new(1);
        let mut impulse = vec![0.0f64; 64 * 64];
        impulse[0] = 1.0;
        let mut qmf = Vec::new();
        let mut hybrid = Vec::new();
        let mut output = Vec::new();
        bank.analyze_qmf(&impulse, 64, &mut qmf);
        bank.analyze_hybrid(&qmf, 64, &mut hybrid);
        bank.synthesize_hybrid(&hybrid, 64, &mut qmf);
        bank.synthesize_qmf(&qmf, 64, &mut output);
        let (peak_idx, &peak_val) = output
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .unwrap();
        assert_eq!(peak_idx, LATENCY_SAMPLES);
        assert!((peak_val - 0.999989847495873).abs() < 1e-10, "peak={peak_val}");
    }
}
