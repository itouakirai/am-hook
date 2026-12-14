//! E-AC-3 指数解包、比特分配、常规尾数与 AHT 通道解包（移植自 PR #18 `vendor/apple-spatial/audio/eac3/`）。

use crate::{fail, ErrorKind, Result};
use super::bitstream::{
    copy_block_syntax, initialize_block_syntax, make_block_syntax_config, make_frame_syntax_config,
    unpack_bitstream_header, unpack_block_syntax, unpack_frame_syntax, BitAllocationDelta,
    BitReader, BitstreamHeader, BlockSyntaxState, ChannelBitAllocationState, FrameSyntaxState,
    PackedExponents, BLOCKS_PER_AHT_FRAME, SPECTRAL_BINS,
};
use super::tables::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExponentStatus {
    Success = 0,
    InvalidGroup = 1793,
    InvalidStrategy = 1794,
}

/// 展开一组打包指数（`factor` 为 1/2/4 展开倍率）。
pub fn unpack_exponents(
    bytes: &[u8],
    bit_offset: usize,
    strategy: u32,
    groups: usize,
    coupling: bool,
    output: &mut [i16],
) -> Result<ExponentStatus> {
    if strategy != 1 && strategy != 2 && strategy != 4 {
        return Ok(ExponentStatus::InvalidStrategy);
    }
    let required = groups * 3 * strategy as usize + usize::from(!coupling);
    if output.len() < required || bit_offset > bytes.len() * 8 || groups * 7 + 4 > bytes.len() * 8 - bit_offset {
        return fail(ErrorKind::BitstreamTruncated, "eac3", "Truncated E-AC-3 exponents");
    }
    let mut bits = BitReader::new(bytes, bit_offset)?;
    let mut exponent = bits.read(4)? as i32;
    let mut at = 0usize;
    if coupling {
        exponent *= 2;
    } else {
        output[at] = exponent as i16;
        at += 1;
    }
    let mut status = ExponentStatus::Success;
    for _ in 0..groups {
        let mut code = bits.read(7)?;
        if code > 124 {
            status = ExponentStatus::InvalidGroup;
            code = 124;
        }
        let deltas = [code / 25, (code / 5) % 5, code % 5];
        for delta in deltas {
            exponent += delta as i32 - 2;
            for _ in 0..strategy {
                output[at] = exponent as i16;
                at += 1;
            }
        }
    }
    Ok(status)
}

pub fn decode_packed_exponents(bytes: &[u8], packed: &PackedExponents, output: &mut [i16]) -> Result<ExponentStatus> {
    unpack_exponents(bytes, packed.bit_offset, packed.factor, packed.groups, packed.coupling, output)
}

/// `ddp_udc_int_bta_psds2exps`：PSD 转为指数（无符号右移截断低 16 位）。
pub fn psd_to_exponents(psd: &[i16], output: &mut [i16]) -> Result<()> {
    if output.len() != psd.len() {
        return fail(ErrorKind::InvalidArgument, "eac3", "E-AC-3 PSD dimensions mismatch");
    }
    for i in 0..psd.len() {
        output[i] = (((3072 - i32::from(psd[i])) as u32) >> 7) as i16;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BitAllocationParameters {
    pub slow_decay: i32,
    pub fast_decay: i32,
    pub slow_gain: i32,
    pub db_per_bit: i32,
    pub floor: i32,
    pub coarse_snr: i32,
    pub slow_leak: i32,
    pub fast_leak: i32,
    pub fast_gain: i32,
    pub fine_snr: i32,
    pub sample_rate: i32,
    pub start_band: i32,
    pub force_zero: bool,
}

/// 原版 `ddp_udc_int_btad_process` 心理声学比特分配。
pub fn allocate_bits(
    p: &BitAllocationParameters,
    start: usize,
    end: usize,
    exponents: &[i16],
    quantizers: &[i16; 64],
    deltas: &[BitAllocationDelta],
    psd: &mut [i16],
    masks: &mut [i16],
    allocation: &mut [i16],
    end_band: &mut usize,
) -> Result<i32> {
    if end < start
        || end > 253
        || exponents.len() < end
        || psd.len() < end
        || masks.len() < 50
        || allocation.len() <= end
        || !(0..50).contains(&p.start_band)
        || !(0..3).contains(&p.sample_rate)
        || !(0..4).contains(&p.slow_decay)
        || !(0..4).contains(&p.fast_decay)
        || !(0..4).contains(&p.slow_gain)
        || !(0..8).contains(&p.fast_gain)
        || !(0..4).contains(&p.db_per_bit)
        || !(0..8).contains(&p.floor)
        || (start < end && (BAND_ENDS[p.start_band as usize] as usize) <= start)
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid bit allocation buffers or parameters");
    }
    for d in deltas {
        if d.offset < 0 || d.length < 0 || !(0..8).contains(&d.code) {
            return fail(ErrorKind::InvalidArgument, "eac3", "Invalid bit allocation delta");
        }
    }
    for bin in start..end {
        psd[bin] = (3072 - i32::from(exponents[bin]) * 128) as i16;
    }
    let mut fast = p.fast_leak as i16;
    let mut slow = p.slow_leak as i16;
    let mut low_comp = 0i32;
    let mut previous = 0i32;
    let mut band = p.start_band as usize;
    let mut initialized = false;
    let mut bin = start;
    while bin < end {
        let stop = (BAND_ENDS[band] as usize).min(end);
        let mut level = i32::from(psd[bin]);
        let next = if bin + 1 == end { level } else { i32::from(psd[bin + 1]) };
        bin += 1;
        while bin < stop {
            let pb = i32::from(psd[bin]);
            let diff = (level - pb).abs().min(510) as usize;
            level = level.max(pb) + LOG_ADD[diff / 2];
            bin += 1;
        }
        let mut update = initialized;
        if band <= 6 {
            let mut candidate = if level > next { low_comp.max(64) - 64 } else { low_comp };
            if level <= next - 256 {
                candidate = 384;
            }
            if band != 6 || end != 7 {
                low_comp = candidate;
            }
            if band >= 3 && previous <= level {
                update = true;
            }
            if band != 6 {
                previous = level;
            }
        } else {
            let mut candidate = if level > next { low_comp.max(64) - 64 } else { low_comp };
            if level <= next - 256 {
                candidate = 320;
            }
            low_comp = if band <= 19 {
                candidate
            } else if band <= 22 {
                low_comp.max(128) - 128
            } else {
                low_comp
            };
            update = true;
        }
        let fg = i32::from(FAST_GAIN[p.fast_gain as usize]);
        let sg = i32::from(SLOW_GAIN[p.slow_gain as usize]);
        let excitation = if update {
            fast = (i32::from(level as i16) - fg).max(i32::from(fast) - i32::from(FAST_DECAY[p.fast_decay as usize])) as i16;
            slow = (i32::from(level as i16) - sg).max(i32::from(slow) - i32::from(SLOW_DECAY[p.slow_decay as usize])) as i16;
            initialized = true;
            (i32::from(fast) - low_comp).max(i32::from(slow))
        } else {
            fast = (level - fg) as i16;
            slow = (level - sg) as i16;
            i32::from((level - fg - low_comp) as i16)
        };
        let dpb = i32::from(DB_PER_BIT[p.db_per_bit as usize]);
        let knee = if level < dpb { (dpb - level) / 4 } else { 0 };
        let ht = i32::from(HEARING_THRESHOLD[p.sample_rate as usize * 50 + band]);
        masks[band] = ht.max(excitation + knee) as i16;
        band += 1;
    }
    *end_band = band;
    let mut delta_band = p.start_band as usize;
    for d in deltas {
        delta_band += d.offset as usize;
        for _ in 0..d.length {
            if delta_band >= 50 {
                return Ok(2050);
            }
            masks[delta_band] = masks[delta_band].wrapping_add(DELTA[d.code as usize]);
            delta_band += 1;
        }
    }
    if p.force_zero {
        allocation[start..end].fill(0);
    } else {
        let floor = i32::from(FLOOR[p.floor as usize]);
        let offset = p.coarse_snr * 64 + p.fine_snr * 4 - 960 + floor;
        let mut bin = start;
        for b in (p.start_band as usize)..(*end_band) {
            let mask = i32::from((i32::from(masks[b]) - offset) as i16);
            if mask > 8160 {
                return Ok(2049);
            }
            let threshold = i32::from(((mask.max(0) & 0x1fe0) + floor) as i16);
            let stop = (BAND_ENDS[b] as usize).min(end);
            while bin < stop {
                let idx = ((i32::from(psd[bin]) - threshold) >> 5).clamp(0, 63) as usize;
                allocation[bin] = quantizers[idx];
                bin += 1;
            }
        }
    }
    allocation[end] = 0x7fff;
    Ok(0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AuxiliaryData {
    pub present: bool,
    pub bits: usize,
    pub start: usize,
}

pub fn unpack_auxiliary_data(bytes: &[u8]) -> Result<AuxiliaryData> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid auxiliary frame size");
    }
    let end = bytes.len() * 8;
    let mut flag = BitReader::new(bytes, end - 18)?;
    if flag.read(1)? == 0 {
        return Ok(AuxiliaryData::default());
    }
    let mut length = BitReader::new(bytes, end - 32)?;
    let count = length.read(14)? as usize;
    if count > end - 32 {
        return Ok(AuxiliaryData::default());
    }
    Ok(AuxiliaryData { present: true, bits: count, start: end - 32 - count })
}

#[inline]
pub fn next_frame_noise_seed(seed: u16) -> u16 {
    1u16.wrapping_add(47989u16.wrapping_mul(seed))
}

#[derive(Clone, Copy, Debug)]
pub struct FrameNoiseSeeds {
    pub own: [[u16; 6]; 6],
    pub coupling: [[u16; 6]; 6],
    pub synchronization_seed: u16,
}

impl Default for FrameNoiseSeeds {
    fn default() -> Self {
        let mut s = Self {
            own: [[0; 6]; 6],
            coupling: [[0; 6]; 6],
            synchronization_seed: 0,
        };
        let mut seed = 1u16;
        for b in 0..6 {
            for ch in 0..5 {
                seed = next_frame_noise_seed(seed);
                s.own[b][ch] = seed;
                seed = next_frame_noise_seed(seed);
                s.coupling[b][ch] = seed;
            }
        }
        s
    }
}

pub fn synchronize_frame_noise(
    bytes: &[u8],
    auxiliary: &AuxiliaryData,
    s: &mut FrameNoiseSeeds,
) -> Result<()> {
    let end = bytes.len() * 8;
    if end < 34 || (auxiliary.present && auxiliary.start < 16) {
        return fail(ErrorKind::BitstreamTruncated, "eac3", "Truncated noise synchronization seed");
    }
    let mut bits = BitReader::new(bytes, if auxiliary.present { auxiliary.start - 16 } else { end - 34 })?;
    let mut seed = bits.read(16)? as u16;
    s.synchronization_seed = seed;
    for block in &mut s.own {
        for ch in 0..5 {
            seed = next_frame_noise_seed(seed);
            block[ch] = seed;
        }
    }
    for block in &mut s.coupling {
        for ch in 0..5 {
            seed = next_frame_noise_seed(seed);
            block[ch] = seed;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OrdinaryMantissaGroups {
    pub three: i16,
    pub five: i16,
    pub eleven: i16,
}

pub fn decode_ordinary_mantissas(
    bits: &mut BitReader<'_>,
    allocation: &[i16],
    exponents: &mut [i16],
    mantissas: &mut [i16],
    groups: &mut OrdinaryMantissaGroups,
    dither_flag: i16,
    seed: &mut u16,
) -> Result<u32> {
    if allocation.len() != exponents.len() || allocation.len() != mantissas.len() {
        return fail(ErrorKind::InvalidArgument, "eac3", "Ordinary mantissa dimensions mismatch");
    }
    for i in 0..allocation.len() {
        let bap = allocation[i];
        if !(0..=15).contains(&bap) {
            return Ok(10241);
        }
        if bap == 0 {
            if dither_flag == 1 {
                const DITHER_MUL: u32 = 47989;
                let first = (u32::from(*seed).wrapping_mul(DITHER_MUL).wrapping_add(3)) as i16;
                *seed = (u32::from(first as u16).wrapping_mul(DITHER_MUL).wrapping_add(3)) as u16;
                let sum = (i32::from(first) + i32::from(*seed as i16)) as u32;
                let mut product = (23170u32.wrapping_mul(sum >> 1)) as i32;
                if product >= 0x3fff_ffff {
                    product = 0x3fff_ffff;
                }
                mantissas[i] = ((product as u32) >> 15) as i16;
            } else {
                exponents[i] = 24;
                mantissas[i] = 0;
            }
        } else if bap == 1 || bap == 2 || bap == 4 {
            let packed = match bap {
                1 => &mut groups.three,
                2 => &mut groups.five,
                _ => &mut groups.eleven,
            };
            if (*packed as u16) > 15 {
                *packed >>= 4;
            } else if bap == 1 {
                *packed = UNGROUP3[bits.read(5)? as usize];
            } else if bap == 2 {
                *packed = UNGROUP5[bits.read(7)? as usize];
            } else {
                *packed = UNGROUP11[bits.read(7)? as usize];
            }
            let digit = (*packed as u16 & 15) as usize;
            mantissas[i] = match bap {
                1 => *QUANTIZE3.get(digit).ok_or_else(|| crate::Error::new(ErrorKind::Eac3Syncframe, "eac3", "quantize3 oob"))?,
                2 => *QUANTIZE5.get(digit).ok_or_else(|| crate::Error::new(ErrorKind::Eac3Syncframe, "eac3", "quantize5 oob"))?,
                _ => *QUANTIZE11.get(digit).ok_or_else(|| crate::Error::new(ErrorKind::Eac3Syncframe, "eac3", "quantize11 oob"))?,
            };
        } else if bap == 3 {
            mantissas[i] = QUANTIZE7[bits.read(3)? as usize];
        } else if bap == 5 {
            mantissas[i] = QUANTIZE15[bits.read(4)? as usize];
        } else {
            let w = MANTISSA_WIDTHS[bap as usize] as u32;
            mantissas[i] = (bits.read(w)? << (16 - w)) as i16;
        }
    }
    Ok(0)
}

#[derive(Clone, Copy, Debug)]
pub struct OrdinaryAllocationCache {
    pub allocation: [i16; SPECTRAL_BINS],
    pub masks: [i16; 50],
    pub end_band: usize,
}

impl Default for OrdinaryAllocationCache {
    fn default() -> Self {
        Self {
            allocation: [0; SPECTRAL_BINS],
            masks: [0; 50],
            end_band: 0,
        }
    }
}

pub fn decode_ordinary_channel(
    bits: &mut BitReader<'_>,
    start: usize,
    end: usize,
    packed: &PackedExponents,
    parameters: &BitAllocationParameters,
    deltas: &[BitAllocationDelta],
    allocation_dirty: bool,
    cache: &mut OrdinaryAllocationCache,
    exponents: &mut [i16],
    mantissas: &mut [i16],
    groups: &mut OrdinaryMantissaGroups,
    dither: i16,
    seed: &mut u16,
) -> Result<u32> {
    if start > end || end > 253 || exponents.len() < SPECTRAL_BINS || mantissas.len() < end {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid ordinary channel buffers");
    }
    let exp_status = decode_packed_exponents(bits.bytes(), packed, &mut exponents[start..])? as u32;
    if exp_status != 0 {
        return Ok(exp_status);
    }
    if allocation_dirty {
        let mut psd = [0i16; SPECTRAL_BINS];
        let alloc_status = allocate_bits(
            parameters,
            start,
            end,
            exponents,
            &ORDINARY_ALLOCATION,
            deltas,
            &mut psd,
            &mut cache.masks,
            &mut cache.allocation,
            &mut cache.end_band,
        )? as u32;
        if alloc_status != 0 {
            return Ok(alloc_status);
        }
        psd_to_exponents(&psd[start..end], &mut exponents[start..end])?;
    }
    if cache.allocation[end] != 0x7fff {
        return Ok(10242);
    }
    decode_ordinary_mantissas(
        bits,
        &cache.allocation[start..end],
        &mut exponents[start..end],
        &mut mantissas[start..end],
        groups,
        dither,
        seed,
    )
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OrdinaryCouplingReplay {
    pub bit_offset: usize,
    pub groups: OrdinaryMantissaGroups,
    pub valid: bool,
}

pub fn decode_ordinary_coupling(
    bits: &mut BitReader<'_>,
    first_channel: bool,
    replay: &mut OrdinaryCouplingReplay,
    start: usize,
    end: usize,
    packed: &PackedExponents,
    parameters: &BitAllocationParameters,
    deltas: &[BitAllocationDelta],
    allocation_dirty: bool,
    cache: &mut OrdinaryAllocationCache,
    exponents: &mut [i16],
    mantissas: &mut [i16],
    groups: &mut OrdinaryMantissaGroups,
    dither: i16,
    seed: &mut u16,
) -> Result<u32> {
    if first_channel {
        *replay = OrdinaryCouplingReplay {
            bit_offset: bits.position(),
            groups: *groups,
            valid: true,
        };
        return decode_ordinary_channel(
            bits,
            start,
            end,
            packed,
            parameters,
            deltas,
            allocation_dirty,
            cache,
            exponents,
            mantissas,
            groups,
            dither,
            seed,
        );
    }
    if !replay.valid {
        return fail(ErrorKind::InvalidArgument, "eac3", "Coupling replay has no first channel");
    }
    let mut local = BitReader::new(bits.bytes(), replay.bit_offset)?;
    let mut local_groups = replay.groups;
    decode_ordinary_channel(
        &mut local,
        start,
        end,
        packed,
        parameters,
        deltas,
        allocation_dirty,
        cache,
        exponents,
        mantissas,
        &mut local_groups,
        dither,
        seed,
    )
}

/// `ddp_udc_int_remapmant`：AHT 标量尾数重映射。
pub fn remap_mantissa(allocation: u32, gain_code: u32, code_bits: u32, mantissa: i16) -> Result<i16> {
    const COEFFS: [[i16; 6]; 9] = [
        [4681, 0, -10923, 16384, -4681, 8192],
        [2185, 0, -14043, 16384, -6554, 8192],
        [1057, 0, -15292, 16384, -7399, 8192],
        [520, 0, -15855, 16384, -7802, 8192],
        [258, 0, -16124, 16384, -7998, 8192],
        [129, 0, -16255, 16384, -8096, 8192],
        [64, 0, -16320, 16384, -8144, 8192],
        [32, 0, -16352, 16384, -8168, 8192],
        [16, 0, -16368, 16384, -8180, 8192],
    ];
    const HIGH_SCALE: [i16; 3] = [8, 2, 0];
    if !(8..=19).contains(&allocation)
        || gain_code > 2
        || !(2..=16).contains(&code_bits)
        || (gain_code != 0 && (allocation > 16 || code_bits > 11))
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Unsupported E-AC-3 mantissa remap parameters");
    }
    let scale = if allocation > 16 {
        i32::from(HIGH_SCALE[(allocation - 17) as usize])
    } else {
        i32::from(COEFFS[(allocation - 8) as usize][(gain_code * 2) as usize])
    };
    let bias = if allocation > 16 {
        0
    } else {
        i32::from(COEFFS[(allocation - 8) as usize][(gain_code * 2 + 1) as usize])
    };
    let mut magnitude = i32::from(mantissa);
    if mantissa < 0 {
        if gain_code != 0 {
            let mask = (0xffffu32 << (16 - code_bits)) as u16;
            magnitude = i32::from(((mantissa as u16) ^ mask) as i16);
        } else {
            magnitude = i32::from((-i32::from(mantissa)) as i16);
        }
    }
    let product = (magnitude * scale).min(0x3fff_ffff);
    let mut result = (magnitude + i32::from(((product as u32) >> 15) as i16)).clamp(-32768, 32767);
    result = (result + bias).clamp(-32768, 32767);
    Ok((if mantissa < 0 { -result } else { result }) as i16)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AhtCoefficient {
    pub exponent: i16,
    pub mantissa: i16,
}

/// 6 块整数 AHT 逆 DCT（对齐 `ddp_udc_int_inversedct`）。
pub fn inverse_aht_dct(input: &[i16; 6], exponents: &[i16; 6]) -> [AhtCoefficient; 6] {
    const KERNEL: [[i16; 6]; 6] = [
        [8192, 11190, 10033, 8192, 5793, 2998],
        [8192, 8192, 0, -8192, -11585, -8192],
        [8192, 2998, -10033, -8192, 5793, 11190],
        [8192, -2998, -10033, 8192, 5793, -11190],
        [8192, -8192, 0, 8192, -11585, 8192],
        [8192, -11190, 10033, -8192, 5793, -2998],
    ];
    let mut output = [AhtCoefficient::default(); 6];
    for row in 0..6 {
        let mut sum = 0u32;
        for col in 0..6 {
            sum = sum.wrapping_add((i32::from(input[col]) * i32::from(KERNEL[row][col])) as u32);
        }
        if sum < 2 {
            output[row] = AhtCoefficient { exponent: 24, mantissa: 0 };
            continue;
        }
        let signed_sum = sum as i32;
        let half = signed_sum >> 1;
        let shift = ((half ^ (signed_sum >> 31)) as u32).leading_zeros().wrapping_sub(2);
        let normalized = (half as u32).wrapping_shl(shift & 31);
        output[row] = AhtCoefficient {
            exponent: ((i32::from(exponents[row]) - 3) as u32).wrapping_add(shift) as i16,
            mantissa: (normalized >> 15) as i16,
        };
    }
    output
}

pub fn aht_dither(passes: i16, seed: &mut u16, exponent: i16) -> AhtCoefficient {
    if passes <= 0 {
        return AhtCoefficient { exponent: 24, mantissa: 0 };
    }
    let mut output = AhtCoefficient { exponent, mantissa: 0 };
    for _ in 0..passes {
        let first = (3i32.wrapping_sub(17547i32.wrapping_mul(i32::from(*seed)))) as i16;
        let second = (3i32.wrapping_sub(17547i32.wrapping_mul(i32::from(first)))) as i16;
        *seed = second as u16;
        let average = ((i32::from(first) + i32::from(second)) as u32) >> 1;
        output.mantissa = ((28378u32.wrapping_mul(average)) >> 15) as i16;
        output.exponent = output.exponent.wrapping_sub(1);
    }
    output
}

pub fn unpack_aht_gains(bits: &mut BitReader<'_>, allocation: &[i16], output: &mut [i16]) -> Result<()> {
    if output.len() != allocation.len() {
        return fail(ErrorKind::InvalidArgument, "eac3", "AHT gain dimensions mismatch");
    }
    let mode = bits.read(2)?;
    let mut grouped = 0u32;
    let mut remaining = 0u32;
    const GAINS: [i16; 3] = [1, 2, 4];
    for i in 0..allocation.len() {
        let maximum = if mode == 1 { 11 } else { 16 };
        if mode == 0 || allocation[i] < 8 || allocation[i] > maximum {
            output[i] = -1;
            continue;
        }
        if mode < 3 {
            output[i] = if bits.read(1)? != 0 {
                if mode == 1 { 2 } else { 4 }
            } else {
                1
            };
        } else {
            if remaining == 0 {
                grouped = bits.read(5)?.min(26);
                remaining = 3;
            }
            let divisor = match remaining {
                3 => 9,
                2 => 3,
                _ => 1,
            };
            output[i] = GAINS[((grouped / divisor) % 3) as usize];
            remaining -= 1;
        }
    }
    Ok(())
}

pub fn unpack_aht_scalar(
    bits: &mut BitReader<'_>,
    allocation: u32,
    gain: i32,
    mantissas: &mut [i16; 6],
) -> Result<u32> {
    if !(8..=19).contains(&allocation) {
        return Ok(9987);
    }
    if !matches!(gain, -1 | 1 | 2 | 4) {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid AHT scalar gain");
    }
    if allocation > 16 && gain != -1 {
        return fail(ErrorKind::InvalidArgument, "eac3", "AHT gain outside eligible allocation range");
    }
    const WIDTHS: [u32; 12] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];
    let shift = match gain {
        4 => 2,
        2 => 1,
        _ => 0,
    };
    let normal = WIDTHS[(allocation - 8) as usize] - u32::from(gain == 2);
    let reduced = WIDTHS[(allocation - 8) as usize] - shift;
    for slot in mantissas.iter_mut() {
        let mut code = (bits.read(reduced)? << (16 - reduced)) as i16;
        let escape = code == i16::MIN;
        if escape && gain == 1 {
            return Ok(9989);
        }
        if escape {
            code = (bits.read(normal)? << (16 - normal)) as i16;
        }
        *slot = if escape || gain == -1 || gain == 1 {
            remap_mantissa(allocation, shift, normal, code)?
        } else {
            (i32::from(code) >> shift) as i16
        };
    }
    Ok(0)
}

fn aht_vq_table(allocation: u32) -> &'static [i16] {
    match allocation {
        1 => &AHT_VQ_TABLE1,
        2 => &AHT_VQ_TABLE2,
        3 => &AHT_VQ_TABLE3,
        4 => &AHT_VQ_TABLE4,
        5 => &AHT_VQ_TABLE5,
        6 => &AHT_VQ_TABLE6,
        7 => &AHT_VQ_TABLE7,
        _ => &[],
    }
}

pub fn decode_aht_quantized_bin(
    bits: &mut BitReader<'_>,
    allocation: u32,
    gain: i32,
    exponents: &[i16; 6],
    output: &mut [AhtCoefficient; 6],
) -> Result<u32> {
    if allocation == 0 || allocation > 19 {
        return Ok(9987);
    }
    if allocation >= 8 {
        let mut mantissas = [0i16; 6];
        let status = unpack_aht_scalar(bits, allocation, gain, &mut mantissas)?;
        if status == 0 {
            *output = inverse_aht_dct(&mantissas, exponents);
        }
        return Ok(status);
    }
    let code = bits.read(AHT_VQ_WIDTHS[allocation as usize])? as usize;
    let table = aht_vq_table(allocation);
    let mut mantissas = [0i16; 6];
    mantissas.copy_from_slice(&table[code * 6..(code + 1) * 6]);
    *output = inverse_aht_dct(&mantissas, exponents);
    Ok(0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AhtExponentAnalysis {
    pub enabled: bool,
    pub state: i32,
}

pub fn update_aht_exponent_analysis(
    analysis: &mut AhtExponentAnalysis,
    channel_kind: i32,
    exponents: &[i16],
) {
    if !analysis.enabled || channel_kind != 1 {
        return;
    }
    let mut energy = 0u32;
    let mut weighted = 0u32;
    for i in 1..exponents.len() {
        let psd = (3072 - i32::from(exponents[i - 1]) * 128) as i16;
        let delta = (i32::from(exponents[i]) - i32::from(exponents[i - 1])) as i16;
        let magnitude = if delta < 0 { -i32::from(delta) } else { i32::from(delta) };
        energy = energy.wrapping_add(i32::from(psd) as u32);
        weighted = weighted.wrapping_add((magnitude * i32::from(psd)) as u32);
    }
    const SCALE: f32 = f32::from_bits(0x3000_0000); // 0x1p-31f
    let numerator = (weighted as i32 as f32) * SCALE;
    let denominator = if (energy as i32) > 0 {
        energy.wrapping_mul(2) as i32
    } else {
        32767
    };
    let base = (denominator as f32) * SCALE;
    if analysis.state != 0 {
        if numerator < base * 0.4 {
            analysis.state = 0;
        }
    } else if numerator > base * 0.45 {
        analysis.state = 1;
    }
}

#[derive(Clone, Debug)]
pub struct AhtChannelState {
    pub allocation: OrdinaryAllocationCache,
    pub analysis: AhtExponentAnalysis,
    pub coefficients: [AhtCoefficient; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
}

impl Default for AhtChannelState {
    fn default() -> Self {
        Self {
            allocation: OrdinaryAllocationCache::default(),
            analysis: AhtExponentAnalysis::default(),
            coefficients: [AhtCoefficient::default(); SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
        }
    }
}

pub fn decode_aht_channel_block(
    bits: &mut BitReader<'_>,
    block: usize,
    start: usize,
    end: usize,
    packed: &PackedExponents,
    parameters: &BitAllocationParameters,
    deltas: &[BitAllocationDelta],
    channel_kind: i32,
    dither: i16,
    seed: &mut u16,
    state: &mut AhtChannelState,
) -> Result<u32> {
    if block >= BLOCKS_PER_AHT_FRAME || start > end || end > 253 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid AHT channel range");
    }
    if block != 0 {
        for i in start..end {
            if state.allocation.allocation[i] == 0 {
                let exp = state.coefficients[block * SPECTRAL_BINS + i].exponent;
                state.coefficients[block * SPECTRAL_BINS + i] = aht_dither(dither, seed, exp);
            }
        }
        return Ok(0);
    }
    let mut exponents = [0i16; SPECTRAL_BINS];
    let mut psd = [0i16; SPECTRAL_BINS];
    let mut converted = [0i16; SPECTRAL_BINS];
    let mut gains = [0i16; SPECTRAL_BINS];
    let exp_status = decode_packed_exponents(bits.bytes(), packed, &mut exponents[start..])? as u32;
    let expanded = packed.groups * 3 * packed.factor as usize + usize::from(!packed.coupling);
    for i in start..(start + expanded) {
        state.coefficients[i].exponent = exponents[i];
    }
    if exp_status != 0 {
        return Ok(exp_status);
    }
    for b in 1..BLOCKS_PER_AHT_FRAME {
        for i in start..end {
            state.coefficients[b * SPECTRAL_BINS + i].exponent = exponents[i];
        }
    }
    update_aht_exponent_analysis(&mut state.analysis, channel_kind, &exponents[start..end]);
    let alloc_status = allocate_bits(
        parameters,
        start,
        end,
        &exponents,
        &AHT_ALLOCATION,
        deltas,
        &mut psd,
        &mut state.allocation.masks,
        &mut state.allocation.allocation,
        &mut state.allocation.end_band,
    )? as u32;
    if alloc_status != 0 {
        return Ok(alloc_status);
    }
    psd_to_exponents(&psd[start..end], &mut converted[start..end])?;
    for i in start..end {
        state.coefficients[i].exponent = converted[i];
    }
    unpack_aht_gains(bits, &state.allocation.allocation[start..end], &mut gains[start..end])?;
    for i in start..end {
        let alloc = state.allocation.allocation[i];
        if alloc == 0 {
            state.coefficients[i] = aht_dither(dither, seed, converted[i]);
        } else {
            let mut bin_exponents = [exponents[i]; BLOCKS_PER_AHT_FRAME];
            bin_exponents[0] = converted[i];
            let mut decoded = [AhtCoefficient::default(); BLOCKS_PER_AHT_FRAME];
            let status = decode_aht_quantized_bin(bits, alloc as u32, i32::from(gains[i]), &bin_exponents, &mut decoded)?;
            if status != 0 {
                return Ok(status);
            }
            for b in 0..BLOCKS_PER_AHT_FRAME {
                state.coefficients[b * SPECTRAL_BINS + i] = decoded[b];
            }
        }
    }
    Ok(0)
}

pub struct SpectralChannelSyntax<'a> {
    pub start: usize,
    pub end: usize,
    pub packed: PackedExponents,
    pub parameters: BitAllocationParameters,
    pub deltas: &'a [BitAllocationDelta],
    pub allocation_dirty: bool,
    pub aht: bool,
    pub channel_kind: i32,
}

#[derive(Clone, Debug)]
pub struct SpectralChannelState {
    pub decoded: AhtChannelState,
    pub exponents: [i16; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
    pub mantissas: [i16; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
}

impl Default for SpectralChannelState {
    fn default() -> Self {
        Self {
            decoded: AhtChannelState::default(),
            exponents: [0; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
            mantissas: [0; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME],
        }
    }
}

pub fn unpack_spectral_channel(
    bits: &mut BitReader<'_>,
    block: usize,
    syntax: &SpectralChannelSyntax<'_>,
    groups: &mut OrdinaryMantissaGroups,
    dither: i16,
    seed: &mut u16,
    state: &mut SpectralChannelState,
) -> Result<u32> {
    if block >= BLOCKS_PER_AHT_FRAME {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid spectral block");
    }
    if syntax.aht {
        return decode_aht_channel_block(
            bits,
            block,
            syntax.start,
            syntax.end,
            &syntax.packed,
            &syntax.parameters,
            syntax.deltas,
            syntax.channel_kind,
            dither,
            seed,
            &mut state.decoded,
        );
    }
    let off = block * SPECTRAL_BINS;
    decode_ordinary_channel(
        bits,
        syntax.start,
        syntax.end,
        &syntax.packed,
        &syntax.parameters,
        syntax.deltas,
        syntax.allocation_dirty,
        &mut state.decoded.allocation,
        &mut state.exponents[off..off + SPECTRAL_BINS],
        &mut state.mantissas[off..off + SPECTRAL_BINS],
        groups,
        dither,
        seed,
    )
}

pub fn unpack_channel_block(
    bits: &mut BitReader<'_>,
    block: usize,
    channel: usize,
    full_band_channels: usize,
    coupled: bool,
    first_coupled_channel: usize,
    own: &SpectralChannelSyntax<'_>,
    coupling: &SpectralChannelSyntax<'_>,
    groups: &mut OrdinaryMantissaGroups,
    dither: i16,
    own_seed: &mut u16,
    coupling_seed: &mut u16,
    output: &mut SpectralChannelState,
    coupling_output: &mut SpectralChannelState,
    replay: &mut OrdinaryCouplingReplay,
) -> Result<u32> {
    let mut status = unpack_spectral_channel(bits, block, own, groups, dither, own_seed, output)?;
    if status != 0 {
        return Ok(status);
    }
    if !coupled {
        if channel < full_band_channels && !coupling.aht {
            output.decoded.analysis.state = 0;
        }
        return Ok(0);
    }
    if !coupling.aht {
        output.decoded.analysis.state = 0;
        let off = block * SPECTRAL_BINS;
        return decode_ordinary_coupling(
            bits,
            channel == first_coupled_channel,
            replay,
            coupling.start,
            coupling.end,
            &coupling.packed,
            &coupling.parameters,
            coupling.deltas,
            coupling.allocation_dirty,
            &mut coupling_output.decoded.allocation,
            &mut coupling_output.exponents[off..off + SPECTRAL_BINS],
            &mut coupling_output.mantissas[off..off + SPECTRAL_BINS],
            groups,
            dither,
            coupling_seed,
        );
    }
    output.decoded.analysis.enabled = block == 0;
    coupling_output.decoded.analysis = output.decoded.analysis;
    if channel == first_coupled_channel {
        status = unpack_spectral_channel(bits, block, coupling, groups, dither, coupling_seed, coupling_output)?;
        output.decoded.analysis = coupling_output.decoded.analysis;
        if status != 0 {
            return Ok(status);
        }
    } else {
        let mut exponents = [0i16; SPECTRAL_BINS];
        status = decode_packed_exponents(bits.bytes(), &coupling.packed, &mut exponents[coupling.start..])? as u32;
        if status != 0 {
            return Ok(status);
        }
        for i in coupling.start..coupling.end {
            if coupling_output.decoded.allocation.allocation[i] == 0 {
                coupling_output.decoded.coefficients[block * SPECTRAL_BINS + i] =
                    aht_dither(dither, coupling_seed, exponents[i]);
            }
        }
    }
    output.decoded.analysis.enabled = false;
    coupling_output.decoded.analysis = output.decoded.analysis;
    Ok(0)
}

#[derive(Clone, Debug)]
pub struct UnpackedFrame {
    pub frame: Vec<u8>,
    pub header: BitstreamHeader,
    pub syntax: FrameSyntaxState,
    pub auxiliary: AuxiliaryData,
    pub blocks: [BlockSyntaxState; 6],
    pub block_start: [usize; 6],
    pub mantissa_start: [usize; 6],
    pub block_end: [usize; 6],
    pub channels: Box<[SpectralChannelState; 6]>,
    pub coupling_by_channel: Box<[SpectralChannelState; 6]>,
    pub final_bit: usize,
    pub warning: i32,
}

impl Default for UnpackedFrame {
    fn default() -> Self {
        Self {
            frame: Vec::new(),
            header: BitstreamHeader::default(),
            syntax: FrameSyntaxState::default(),
            auxiliary: AuxiliaryData::default(),
            blocks: [BlockSyntaxState::default(); 6],
            block_start: [0; 6],
            mantissa_start: [0; 6],
            block_end: [0; 6],
            channels: Box::new(core::array::from_fn(|_| SpectralChannelState::default())),
            coupling_by_channel: Box::new(core::array::from_fn(|_| SpectralChannelState::default())),
            final_bit: 0,
            warning: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameDitherState {
    pub noise: FrameNoiseSeeds,
    pub analysis: AhtExponentAnalysis,
}

fn frame_allocation_parameters(
    h: &BitstreamHeader,
    s: &BlockSyntaxState,
    channel: &ChannelBitAllocationState,
    coupling: bool,
) -> BitAllocationParameters {
    let a = &s.allocation;
    BitAllocationParameters {
        slow_decay: a.slow_decay as i32,
        fast_decay: a.fast_decay as i32,
        slow_gain: a.slow_gain as i32,
        db_per_bit: a.db_per_bit as i32,
        floor: a.floor as i32,
        coarse_snr: a.coarse_snr as i32,
        slow_leak: if coupling { a.slow_leak as i32 } else { 0 },
        fast_leak: if coupling { a.fast_leak as i32 } else { 0 },
        fast_gain: channel.fast_gain as i32,
        fine_snr: channel.fine_snr as i32,
        sample_rate: h.sample_rate_code as i32,
        start_band: if coupling { s.coupling.strategy.allocation_start_band as i32 } else { 0 },
        force_zero: s.minimum_snr,
    }
}

/// 解包一整帧 E-AC-3 的 BSI、帧语法、块语法及各通道指数/尾数。
pub fn unpack_frame_channels(
    bytes: &[u8],
    dither: &mut FrameDitherState,
    out: &mut UnpackedFrame,
) -> Result<i32> {
    out.frame.clear();
    out.frame.extend_from_slice(bytes);
    out.header = BitstreamHeader::default();
    out.syntax = FrameSyntaxState::default();
    out.auxiliary = AuxiliaryData::default();
    out.blocks = [BlockSyntaxState::default(); 6];
    out.block_start = [0; 6];
    out.mantissa_start = [0; 6];
    out.block_end = [0; 6];
    for ch in out.channels.iter_mut() {
        *ch = SpectralChannelState::default();
    }
    for ch in out.coupling_by_channel.iter_mut() {
        *ch = SpectralChannelState::default();
    }
    out.final_bit = 0;
    out.warning = 0;

    let mut bits = BitReader::new(bytes, 0)?;
    let hdr_status = unpack_bitstream_header(&mut bits, &mut out.header)? as i32;
    if hdr_status != 0 {
        return Ok(hdr_status);
    }
    let h = out.header.clone();
    if bytes.len() != 2 * h.frame_words {
        return fail(ErrorKind::Eac3Syncframe, "eac3", "Expected one complete E-AC-3 frame");
    }
    let config = make_frame_syntax_config(&h);
    unpack_frame_syntax(&mut bits, &config, &mut out.syntax)?;
    out.auxiliary = unpack_auxiliary_data(bytes)?;
    if h.converter_sync && h.stream_type == 0 {
        synchronize_frame_noise(bytes, &out.auxiliary, &mut dither.noise)?;
    }

    initialize_block_syntax(h.channels, h.lfe, &mut out.blocks[0])?;
    out.blocks[0].prefix.first_spx_coordinates = [true; 5];
    out.blocks[0].coupling.strategy.first_coordinates = [true; 5];
    out.blocks[0].coupling.strategy.first_leak = true;
    out.blocks[0].allocation.first_leak = true;
    out.blocks[0].prefix.joined = [
        false, false, false, false, false, false, false, false, true, false,
        true, false, true, false, true, false, true,
    ];

    let mut coupling_output = Box::new(SpectralChannelState::default());
    for b in 0..h.blocks {
        let previous = if b > 0 {
            out.blocks[b - 1]
        } else {
            out.blocks[0]
        };
        if b > 0 {
            copy_block_syntax(h.channels, h.lfe, h.programs, &previous, &mut out.blocks[b])?;
        }
        let mut block_config = make_block_syntax_config(&config, &out.syntax, b)?;
        block_config.bitstream_id = h.bitstream_id;
        out.block_start[b] = bits.position();
        let status = unpack_block_syntax(&mut bits, &block_config, &mut out.blocks[b], &previous)?;
        if status > 0 {
            out.final_bit = bits.position();
            return Ok(status);
        }
        if status != 0 {
            out.warning = status;
        }
        out.mantissa_start[b] = bits.position();
        let mut groups = OrdinaryMantissaGroups::default();
        let mut replay = OrdinaryCouplingReplay::default();
        let s = &out.blocks[b];
        let c = &s.coupling.strategy;
        let coupling = SpectralChannelSyntax {
            start: c.start_bin,
            end: c.end_bin,
            packed: s.exponents.coupling_packed,
            parameters: frame_allocation_parameters(&h, s, &s.allocation.coupling, true),
            deltas: &s.delta.coupling.segments[..s.delta.coupling.count],
            allocation_dirty: s.allocation.coupling.dirty || s.exponents.coupling_strategy != 0,
            aht: out.syntax.coupling_aht,
            channel_kind: s.exponents.coupling_strategy as i32,
        };
        for ch in 0..(h.channels + usize::from(h.lfe)) {
            let e = &s.exponents.channels[ch];
            let deltas: &[BitAllocationDelta] = if ch < h.channels {
                &s.delta.channels[ch].segments[..s.delta.channels[ch].count]
            } else {
                &[]
            };
            let own = SpectralChannelSyntax {
                start: 0,
                end: e.exponent_end,
                packed: e.packed,
                parameters: frame_allocation_parameters(&h, s, &s.allocation.channels[ch], false),
                deltas,
                allocation_dirty: s.allocation.channels[ch].dirty || e.strategy != 0,
                aht: out.syntax.channel_aht[ch],
                channel_kind: e.strategy as i32,
            };
            let coupled = ch < h.channels && c.ordinary.channels[ch].participating;
            out.channels[ch].decoded.analysis = dither.analysis;
            let ch_dither = if ch < h.channels { i16::from(s.prefix.dither[ch]) } else { 0 };
            let st = unpack_channel_block(
                &mut bits,
                b,
                ch,
                h.channels,
                coupled,
                c.first_channel as usize,
                &own,
                &coupling,
                &mut groups,
                ch_dither,
                &mut dither.noise.own[b][ch],
                &mut dither.noise.coupling[b][ch],
                &mut out.channels[ch],
                &mut coupling_output,
                &mut replay,
            )?;
            if st != 0 {
                out.final_bit = bits.position();
                return Ok(st as i32);
            }
            dither.analysis = out.channels[ch].decoded.analysis;
            if coupled {
                let dst = &mut out.coupling_by_channel[ch];
                let off = b * SPECTRAL_BINS;
                dst.exponents[off..off + SPECTRAL_BINS]
                    .copy_from_slice(&coupling_output.exponents[off..off + SPECTRAL_BINS]);
                dst.mantissas[off..off + SPECTRAL_BINS]
                    .copy_from_slice(&coupling_output.mantissas[off..off + SPECTRAL_BINS]);
                dst.decoded.coefficients[off..off + SPECTRAL_BINS]
                    .copy_from_slice(&coupling_output.decoded.coefficients[off..off + SPECTRAL_BINS]);
            }
        }
        out.block_end[b] = bits.position();
    }
    out.final_bit = bits.position();
    Ok(out.warning)
}
