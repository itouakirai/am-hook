//! E-AC-3 解包后的频谱重建：立体声重矩阵、普通/增强耦合展开与频谱扩展 SPX（移植自 PR #18）。

use crate::{fail, ErrorKind, Result};
use super::bitstream::{
    CouplingCoordinate, RematrixState, SpectralExtensionConfig, BLOCKS_PER_AHT_FRAME,
    REMATRIX_BOUNDARIES, SPECTRAL_BINS,
};
use super::tables::{SPX_INVERSE_END_BIN, SPX_NOTCH_EXPONENT, SPX_NOTCH_MANTISSA};
use super::unpack::{FrameDitherState, UnpackedFrame};

#[inline]
fn spx_wrap16(value: i32) -> i16 {
    (value as u16) as i16
}

#[inline]
fn multiply_coupling(
    exponent: i16,
    mantissa: i16,
    coord_exponent: i32,
    coord_mantissa: i16,
) -> CouplingCoordinate {
    let product = (i32::from(mantissa) * i32::from(coord_mantissa)).min(0x3fff_ffff);
    if product == 0 {
        return CouplingCoordinate { exponent: 24, mantissa: 0 };
    }
    let magnitude = (product as u32) ^ if product < 0 { 0xffff_ffffu32 } else { 0 };
    let shift = magnitude.leading_zeros().wrapping_sub(2);
    let scaled = ((product as u32).wrapping_shl(shift) >> 15) as u16;
    CouplingCoordinate {
        exponent: ((i32::from(exponent) + coord_exponent + shift as i32) as u16) as i16,
        mantissa: scaled as i16,
    }
}

fn validate_coupling_buffers(
    end: usize,
    exponents: &[i16],
    mantissas: &[i16],
    out_exponents: &[i16],
    out_mantissas: &[i16],
) -> Result<()> {
    if end > 256
        || exponents.len() < end
        || mantissas.len() < end
        || out_exponents.len() < end
        || out_mantissas.len() < end
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling spectral buffer");
    }
    Ok(())
}

pub fn reconstruct_coupling(
    start: usize,
    end: usize,
    start_band: usize,
    coordinates: &[CouplingCoordinate],
    exponents: &[i16],
    mantissas: &[i16],
    out_exponents: &mut [i16],
    out_mantissas: &mut [i16],
) -> Result<()> {
    validate_coupling_buffers(end, exponents, mantissas, out_exponents, out_mantissas)?;
    if start >= end || start_band > coordinates.len() || (end - start).div_ceil(12) > coordinates.len() - start_band {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling reconstruction bands");
    }
    for i in start..end {
        let c = coordinates[start_band + (i - start) / 12];
        let v = multiply_coupling(exponents[i], mantissas[i], i32::from(c.exponent) - 3, c.mantissa);
        out_exponents[i] = v.exponent;
        out_mantissas[i] = v.mantissa;
    }
    Ok(())
}

pub fn reconstruct_enhanced_coupling(
    boundaries: &[usize],
    amplitudes: &[u32],
    exponents: &[i16],
    mantissas: &[i16],
    out_exponents: &mut [i16],
    out_mantissas: &mut [i16],
) -> Result<()> {
    if amplitudes.len() > 22 || boundaries.len() != amplitudes.len() + 1 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid enhanced coupling bands");
    }
    validate_coupling_buffers(*boundaries.last().unwrap(), exponents, mantissas, out_exponents, out_mantissas)?;
    for b in 0..amplitudes.len() {
        if amplitudes[b] >= 32 || boundaries[b] > boundaries[b + 1] {
            return fail(ErrorKind::InvalidArgument, "eac3", "Invalid enhanced coupling amplitude or boundary");
        }
    }
    const AMP_MANTISSAS: [i16; 4] = [16384, 27648, 23552, 19456];
    for b in 0..amplitudes.len() {
        let idx = amplitudes[b] as usize;
        let mantissa = if idx == 31 { 0 } else { AMP_MANTISSAS[idx % 4] };
        let exponent = if idx == 31 { 24 } else { (idx as i32 + 3) / 4 - 1 };
        for i in boundaries[b]..boundaries[b + 1] {
            let v = multiply_coupling(exponents[i], mantissas[i], exponent, mantissa);
            out_exponents[i] = v.exponent;
            out_mantissas[i] = v.mantissa;
        }
    }
    Ok(())
}

pub fn rematrix_stereo(
    state: &RematrixState,
    end: usize,
    left_exp: &mut [i16],
    left_man: &mut [i16],
    right_exp: &mut [i16],
    right_man: &mut [i16],
) -> Result<()> {
    if end > 253
        || !(0..=4).contains(&state.count)
        || left_exp.len() < end
        || left_man.len() < end
        || right_exp.len() < end
        || right_man.len() < end
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid stereo rematrix buffers");
    }
    let normalize = |value: i32, exponent: i32| -> (i16, i16) {
        if value != i32::from(value as i16) {
            ((exponent - 1) as i16, ((value as u32) >> 1) as i16)
        } else if value == 0 {
            (24, 0)
        } else {
            let sign_bits = ((i32::from(value as i16)) as u32) >> 15;
            let shift = (((value as u32) ^ sign_bits) << 16).leading_zeros().wrapping_sub(1);
            let out_m = ((value as u32).wrapping_shl(shift)) as i16;
            let out_e = (exponent + shift as i32) as i16;
            (out_e, out_m)
        }
    };
    for band in 0..(state.count as usize) {
        if state.bands[band] != 0 {
            let start_bin = REMATRIX_BOUNDARIES[band] as usize;
            let end_bin = end.min(REMATRIX_BOUNDARIES[band + 1] as usize);
            for bin in start_bin..end_bin {
                let le = i32::from(left_exp[bin]);
                let re = i32::from(right_exp[bin]);
                let lm = i32::from(left_man[bin]);
                let rm = i32::from(right_man[bin]);
                let exponent = le.min(re);
                let left = if le - exponent >= 16 { 0 } else { lm >> (le - exponent) };
                let right = if re - exponent >= 16 { 0 } else { rm >> (re - exponent) };
                let (ole, olm) = normalize(left + right, exponent);
                let (ore, orm) = normalize(left - right, exponent);
                left_exp[bin] = ole;
                left_man[bin] = olm;
                right_exp[bin] = ore;
                right_man[bin] = orm;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SpectralExtensionState {
    pub random_state: u16,
    pub noise: [CouplingCoordinate; 15],
    pub tone: [CouplingCoordinate; 15],
}

#[inline]
fn spx_normalize(exponent: i32, value: i32) -> CouplingCoordinate {
    if value == 0 {
        return CouplingCoordinate { exponent: 24, mantissa: 0 };
    }
    let shift = ((value as u32) ^ if value < 0 { 0xffff_ffffu32 } else { 0 }).leading_zeros().wrapping_sub(2);
    CouplingCoordinate {
        exponent: spx_wrap16(exponent + shift as i32),
        mantissa: spx_wrap16(((value as u32).wrapping_shl(shift) >> 15) as i32),
    }
}

#[inline]
fn spx_add(mut a: CouplingCoordinate, mut b: CouplingCoordinate) -> CouplingCoordinate {
    if a.exponent > b.exponent {
        core::mem::swap(&mut a, &mut b);
    }
    let diff = i32::from(b.exponent) - i32::from(a.exponent);
    let sum = i32::from(a.mantissa) + if diff > 15 { 0 } else { i32::from(b.mantissa) >> diff };
    if sum != i32::from(spx_wrap16(sum)) {
        return CouplingCoordinate {
            exponent: spx_wrap16(i32::from(a.exponent) - 1),
            mantissa: spx_wrap16(sum >> 1),
        };
    }
    if sum == 0 {
        return CouplingCoordinate { exponent: 24, mantissa: 0 };
    }
    let folded = ((sum as u32) ^ if sum < 0 { 0xffffu32 } else { 0 }) << 16;
    let shift = folded.leading_zeros().wrapping_sub(1);
    CouplingCoordinate {
        exponent: spx_wrap16(i32::from(a.exponent) + shift as i32),
        mantissa: spx_wrap16((sum as u32).wrapping_shl(shift) as i32),
    }
}

#[inline]
fn spx_square_root(target: i32, divisor: i32) -> i16 {
    let mut result = 0i32;
    let mut bit = 0x4000i32;
    while bit != 0 {
        let candidate = result + bit;
        let square = (-candidate * candidate) >> 15;
        if square * divisor >= -target {
            result = candidate;
        }
        bit >>= 1;
    }
    result as i16
}

#[inline]
fn spx_sqrt_fraction(fraction: u32) -> CouplingCoordinate {
    if fraction == 0 {
        return CouplingCoordinate { exponent: 12, mantissa: 0 };
    }
    let mut exponent = (fraction << 16).leading_zeros().wrapping_sub(1);
    let mut mantissa = i32::from(spx_wrap16((fraction << exponent) as i32));
    if (exponent & 1) != 0 {
        mantissa >>= 1;
        exponent -= 1;
    }
    CouplingCoordinate {
        exponent: (exponent / 2) as i16,
        mantissa: spx_square_root(mantissa, 1),
    }
}

pub fn extend_spectrum(
    config: &SpectralExtensionConfig,
    state: &mut SpectralExtensionState,
    exponents: &mut [i16],
    mantissas: &mut [i16],
    end_bin: usize,
    output: &mut [f32],
) -> Result<()> {
    if end_bin > 256 || exponents.len() < end_bin || mantissas.len() < end_bin || output.len() < end_bin {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid spectral extension buffers");
    }
    if config.enabled {
        if config.source_band >= config.start_band
            || config.start_band >= config.end_band
            || config.end_band > 17
            || config.start_band - config.source_band > 11
            || config.end_code >= 8
            || config.notch_code >= 32
            || config.band_count == 0
            || config.band_count > 15
            || 25 + 12 * config.end_band > end_bin
        {
            return fail(ErrorKind::InvalidArgument, "eac3", "Invalid spectral extension bands");
        }
        let mut total = 0usize;
        for b in 0..config.band_count {
            if config.band_sizes[b] == 0 || config.band_sizes[b] > config.end_band - config.start_band {
                return fail(ErrorKind::InvalidArgument, "eac3", "Invalid SPX band size");
            }
            total += config.band_sizes[b];
        }
        if total != config.end_band - config.start_band {
            return fail(ErrorKind::InvalidArgument, "eac3", "Inconsistent SPX band sizes");
        }
        let source_count = config.start_band - config.source_band;
        let energy_count = source_count.min(config.end_band - config.start_band);
        let source_start = 25 + 12 * config.source_band;
        let start = 25 + 12 * config.start_band;
        let mut energies = [CouplingCoordinate::default(); 11];
        for b in 0..energy_count {
            let mut minimum = 24i32;
            for i in 0..12 {
                minimum = minimum.min(i32::from(exponents[source_start + 12 * b + i]));
            }
            let mut energy = 0i32;
            for i in 0..12 {
                let bin = source_start + 12 * b + i;
                let shift = i32::from(exponents[bin]) - minimum;
                if shift <= 15 {
                    let value = i32::from(mantissas[bin]) >> shift;
                    energy += value * value;
                    if energy >= 0x4000_0000 {
                        energy = ((energy as u32) >> 2) as i32;
                        minimum -= 1;
                    }
                }
            }
            energies[b] = spx_normalize(2 * minimum, energy);
        }
        if config.new_coordinates {
            let mut bin = start;
            for b in 0..config.band_count {
                let coordinate = config.coordinates[b];
                let center = bin + 6 * config.band_sizes[b];
                let fraction = i32::from(spx_wrap16(
                    center as i32 * i32::from(SPX_INVERSE_END_BIN[config.end_code]) - i32::from(config.blend),
                ));
                if fraction <= 0 {
                    state.noise[b] = CouplingCoordinate { exponent: 24, mantissa: 0 };
                    state.tone[b] = CouplingCoordinate {
                        exponent: spx_wrap16(i32::from(coordinate.exponent) - 5),
                        mantissa: coordinate.mantissa,
                    };
                } else {
                    let noise = spx_sqrt_fraction(fraction as u32);
                    let tone = spx_sqrt_fraction((fraction as u32) ^ 0x7fff);
                    let product = multiply_coupling(
                        coordinate.exponent,
                        coordinate.mantissa,
                        i32::from(noise.exponent),
                        noise.mantissa,
                    );
                    state.noise[b] = multiply_coupling(product.exponent, product.mantissa, -6, 28378);
                    state.tone[b] = multiply_coupling(
                        coordinate.exponent,
                        coordinate.mantissa,
                        i32::from(tone.exponent) - 5,
                        tone.mantissa,
                    );
                }
                bin += 12 * config.band_sizes[b];
            }
        }
        let notch = |exponents: &mut [i16], mantissas: &mut [i16], bin: usize, tap: usize| {
            let v = multiply_coupling(
                exponents[bin],
                mantissas[bin],
                i32::from(SPX_NOTCH_EXPONENT[3 * config.notch_code + tap]),
                SPX_NOTCH_MANTISSA[3 * config.notch_code + tap],
            );
            exponents[bin] = v.exponent;
            mantissas[bin] = v.mantissa;
        };
        let mut source = source_start;
        let mut destination = start;
        let mut source_band = 0usize;
        let mut reset = true;
        for b in 0..config.band_count {
            if reset {
                source = source_start;
                source_band = 0;
            }
            let mut energy = energies[source_band];
            for _ in 0..12 {
                exponents[destination] = exponents[source];
                mantissas[destination] = mantissas[source];
                destination += 1;
                source += 1;
            }
            if config.notch && reset {
                for j in 0..3 {
                    notch(exponents, mantissas, destination - 12 + j, 2 - j);
                }
            }
            source_band += 1;
            for _ in 1..config.band_sizes[b] {
                if source_band == source_count {
                    source_band = 0;
                    source = source_start;
                }
                energy = spx_add(energy, energies[source_band]);
                for _ in 0..12 {
                    exponents[destination] = exponents[source];
                    mantissas[destination] = mantissas[source];
                    destination += 1;
                    source += 1;
                }
                source_band += 1;
            }
            let count = 12 * config.band_sizes[b];
            let root = spx_square_root(i32::from(energy.mantissa) >> (energy.exponent & 1), count as i32);
            let noise = multiply_coupling(
                state.noise[b].exponent,
                state.noise[b].mantissa,
                i32::from(energy.exponent) >> 1,
                root,
            );
            if b + 1 < config.band_count {
                reset = source_band + config.band_sizes[b + 1] > source_count;
                if reset && config.notch {
                    notch(exponents, mantissas, destination - 2, 0);
                    notch(exponents, mantissas, destination - 1, 1);
                }
            }
            for i in (destination - count)..destination {
                state.random_state = 3u16.wrapping_sub(17547u16.wrapping_mul(state.random_state));
                let random = multiply_coupling(noise.exponent, noise.mantissa, 0, state.random_state as i16);
                let tone = multiply_coupling(
                    exponents[i],
                    mantissas[i],
                    i32::from(state.tone[b].exponent),
                    state.tone[b].mantissa,
                );
                let mixed = spx_add(random, tone);
                exponents[i] = mixed.exponent;
                mantissas[i] = mixed.mantissa;
            }
        }
        if config.notch {
            notch(exponents, mantissas, start - 2, 0);
            notch(exponents, mantissas, start - 1, 1);
        }
    }
    const Q15_SCALE: f32 = f32::from_bits(0x3800_0000); // 0x1p-15f
    for i in 0..end_bin {
        output[i] = f32::from(mantissas[i]) * Q15_SCALE;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ReconstructedSpectrum {
    pub exponents: Box<[[i16; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]>,
    pub mantissas: Box<[[f32; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]>,
}

impl Default for ReconstructedSpectrum {
    fn default() -> Self {
        Self {
            exponents: Box::new([[0; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]),
            mantissas: Box::new([[0.0; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FrameReconstructionState {
    pub extension: SpectralExtensionState,
    /// 复用 18 KB 定点尾数缓冲，消除每帧堆分配
    mantissas: Box<[[i16; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]>,
}

impl Default for FrameReconstructionState {
    fn default() -> Self {
        Self {
            extension: SpectralExtensionState::default(),
            mantissas: Box::new([[0i16; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]),
        }
    }
}

pub fn reconstruct_frame_spectrum(
    frame: &UnpackedFrame,
    dither: &mut FrameDitherState,
    state: &mut FrameReconstructionState,
    output: &mut ReconstructedSpectrum,
) -> Result<()> {
    let h = &frame.header;
    for ch in 0..6 {
        output.exponents[ch].fill(0);
        output.mantissas[ch].fill(0.0);
    }
    let mantissas = &mut state.mantissas;
    let total_ch = h.channels + usize::from(h.lfe);
    let total_bins = h.blocks * SPECTRAL_BINS;
    for ch in 0..total_ch {
        let src = &frame.channels[ch];
        if frame.syntax.channel_aht[ch] {
            for i in 0..total_bins {
                output.exponents[ch][i] = src.decoded.coefficients[i].exponent;
                mantissas[ch][i] = src.decoded.coefficients[i].mantissa;
            }
        } else {
            output.exponents[ch][..total_bins].copy_from_slice(&src.exponents[..total_bins]);
            mantissas[ch][..total_bins].copy_from_slice(&src.mantissas[..total_bins]);
        }
    }
    if h.audio_coding_mode == 2 {
        let (exp0, exp_rest) = output.exponents.split_at_mut(1);
        let (man0, man_rest) = mantissas.split_at_mut(1);
        for b in 0..h.blocks {
            let s = &frame.blocks[b];
            let end = s.exponents.channels[0].exponent_end.min(s.exponents.channels[1].exponent_end);
            let off = b * SPECTRAL_BINS;
            rematrix_stereo(
                &s.rematrix,
                end,
                &mut exp0[0][off..off + SPECTRAL_BINS],
                &mut man0[0][off..off + SPECTRAL_BINS],
                &mut exp_rest[0][off..off + SPECTRAL_BINS],
                &mut man_rest[0][off..off + SPECTRAL_BINS],
            )?;
        }
    }
    let mut cpl_exp = [0i16; SPECTRAL_BINS];
    let mut cpl_man = [0i16; SPECTRAL_BINS];
    for ch in 0..total_ch {
        for b in 0..h.blocks {
            let s = &frame.blocks[b];
            let c = &s.coupling.strategy;
            let off = b * SPECTRAL_BINS;
            let exp_blk = &mut output.exponents[ch][off..off + SPECTRAL_BINS];
            let man_blk = &mut mantissas[ch][off..off + SPECTRAL_BINS];
            if ch < h.channels && c.ordinary.channels[ch].participating {
                let src = &frame.coupling_by_channel[ch];
                if frame.syntax.coupling_aht {
                    for i in 0..SPECTRAL_BINS {
                        cpl_exp[i] = src.decoded.coefficients[off + i].exponent;
                        cpl_man[i] = src.decoded.coefficients[off + i].mantissa;
                    }
                } else {
                    cpl_exp.copy_from_slice(&src.exponents[off..off + SPECTRAL_BINS]);
                    cpl_man.copy_from_slice(&src.mantissas[off..off + SPECTRAL_BINS]);
                }
                if c.enhanced {
                    reconstruct_enhanced_coupling(
                        &c.enhanced_boundaries[..=c.enhanced_band_count],
                        &s.coupling.enhanced[ch].amplitudes[..c.enhanced_band_count],
                        &cpl_exp,
                        &cpl_man,
                        exp_blk,
                        man_blk,
                    )?;
                } else {
                    reconstruct_coupling(
                        c.start_bin,
                        c.end_bin,
                        c.ordinary.start_band,
                        &c.ordinary.channels[ch].coordinates,
                        &cpl_exp,
                        &cpl_man,
                        exp_blk,
                        man_blk,
                    )?;
                }
            }
            let mut extension = SpectralExtensionConfig::default();
            if ch < h.channels {
                extension = s.prefix.spx[ch];
                extension.notch = frame.syntax.notch[ch];
                extension.notch_code = frame.syntax.notch_code[ch];
            }
            state.extension.random_state = dither.noise.own[b][ch];
            extend_spectrum(
                &extension,
                &mut state.extension,
                exp_blk,
                man_blk,
                s.exponents.channels[ch].output_end,
                &mut output.mantissas[ch][off..off + SPECTRAL_BINS],
            )?;
            dither.noise.own[b][ch] = state.extension.random_state;
        }
    }
    Ok(())
}
