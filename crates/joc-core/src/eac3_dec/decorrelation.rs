//! E-AC-3 BED 去相关（Decorrelation）DSP 层。
//!
//! 逐行移植自 PR #18 `vendor/apple-spatial/audio/eac3/` 的去相关头文件
//! （`serialized_allpass.hpp` 与 `decorrelation_*.hpp`），保持与原生
//! ARM64/Apple 实现一致的浮点运算顺序、FMA 舍入及位级常量。

use crate::{fail, fma_f32, ErrorKind, Result};
use super::tables::{
    DECORR_BAND_MAP, DECORR_BAND_VARIANCE, DECORR_LOG_TABLE,
    DECORR_MAPPED_VARIANCE, DECORR_TRANSIENT_TABLE,
};

/// 4 个轮转历史平面的 256 频点全通滤波器缓冲。
pub type AllpassHistory = [[f32; 256]; 4];

/// 单个声道的 23 子带去相关数组。
pub type DecorrelationBands = [f32; 23];

/// 最多 6 个声道的 23 子带去相关矩阵。
pub type DecorrelationChannelBands = [DecorrelationBands; 6];

/// 去相关 23 个子带各自的频点数（覆盖频点 13..256）。
pub const DECORRELATION_BAND_SIZES: [usize; 23] = [
    6, 6, 6, 6, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 3,
];

/// 去相关 23 个子带的起始频点索引。
pub const DECORRELATION_BAND_OFFSETS: [usize; 23] = [
    13, 19, 25, 31, 37, 49, 61, 73, 85, 97, 109, 121, 133, 145, 157, 169, 181, 193, 205, 217, 229,
    241, 253,
];

/// 去相关 23 个子带所属的功率分组（0..=2）。
pub const DECORRELATION_POWER_GROUPS: [usize; 23] = [
    0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
];

/// 去相关相关性/能量分析所用的 22 频带宽度（DC..12、20 个 12 频点带、253..255）。
pub const DECORRELATION_ANALYSIS_SIZES: [usize; 22] = [
    13, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 3,
];

// 精确复现 C++ std::max / std::min / std::clamp 语义（非 fmax/fmin）。
#[inline]
fn cpp_max(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

#[inline]
fn cpp_min(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

#[inline]
fn cpp_clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if hi < v {
        hi
    } else {
        v
    }
}

// ---------------------------------------------------------------------------
// serialized_allpass.hpp
// ---------------------------------------------------------------------------

/// 串行三阶全通滤波器核心（`run_allpass_serialized`）。
///
/// `order` 指定四个轮转历史平面的索引 `[current, first, second, third]`，
/// 消费后的 `input[current]` 对应频点范围会被清零。
pub fn run_serialized_allpass(
    begin: usize,
    end: usize,
    coefficients: &[f32; 3],
    order: [usize; 4],
    input: &mut AllpassHistory,
    output: &mut AllpassHistory,
) -> Result<()> {
    if begin > end || end > 256 {
        return fail(ErrorKind::InvalidArgument, "eac3.decorrelation", "invalid allpass bin range");
    }
    for plane in order {
        if plane >= 4 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid allpass history plane",
            );
        }
    }
    let [current, first, second, third] = order;
    for bin in begin..end {
        let a = coefficients[0] * (input[first][bin] - output[third][bin]);
        let b = fma_f32(coefficients[1], input[second][bin] - output[second][bin], a);
        let c = fma_f32(coefficients[2], input[third][bin] - output[first][bin], b);
        output[current][bin] = c + input[current][bin];
        input[current][bin] = 0.0;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// decorrelation_power.hpp
// ---------------------------------------------------------------------------

/// 单块去相关功率测量结果。
#[derive(Clone, Copy, Debug)]
pub struct DecorrelationPower {
    /// 恢复缩放后的逐子带能量。
    pub bands: [f32; 23],
    /// 保留临时缩放并钳位到 `[0, 1]` 的 3 组能量，未激活组为 `-1.0`。
    pub groups: [f32; 3],
    /// 临时缩放位移（0..=14）。
    pub scale_shift: u32,
}

impl Default for DecorrelationPower {
    fn default() -> Self {
        Self {
            bands: [0.0; 23],
            groups: [-1.0, -1.0, -1.0],
            scale_shift: 14,
        }
    }
}

/// 计算去相关子带与分组功率（对应 `bed_decfrm` 0x378640..0x37883C）。
pub fn measure_decorrelation_power(
    spectrum: &[f32],
    first: usize,
    end: usize,
    first_bin: usize,
) -> Result<DecorrelationPower> {
    if first > end || first >= DECORRELATION_BAND_SIZES.len() || end > DECORRELATION_BAND_SIZES.len()
    {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation band interval",
        );
    }
    let mut count = 0usize;
    for band in first..end {
        count += DECORRELATION_BAND_SIZES[band];
    }
    if first_bin > spectrum.len() || count > spectrum.len() - first_bin {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "truncated decorrelation spectrum",
        );
    }
    let mut out = DecorrelationPower::default();
    let last_group = if end != 0 {
        DECORRELATION_POWER_GROUPS[end - 1]
    } else {
        DECORRELATION_POWER_GROUPS[first]
    };
    for group in DECORRELATION_POWER_GROUPS[first]..=last_group {
        out.groups[group] = 0.0;
    }
    if first == end {
        return Ok(out);
    }
    let mut peak = 0.0f32;
    for &sample in &spectrum[first_bin..first_bin + count] {
        peak = cpp_max(peak, sample.abs());
    }
    let exponent = (peak.to_bits() >> 23) & 255;
    out.scale_shift = (124i32 - exponent as i32).clamp(0, 14) as u32;
    let scale = f32::from_bits(0x3f80_0000u32.wrapping_add(out.scale_shift << 23));
    let restore = f32::from_bits(0x3f80_0000u32.wrapping_sub(out.scale_shift << 24));
    let mut bin = first_bin;
    for band in first..end {
        let mut sum = 0.0f32;
        for _ in 0..DECORRELATION_BAND_SIZES[band] {
            let value = spectrum[bin] * scale;
            bin += 1;
            sum = fma_f32(value, value, sum);
        }
        out.bands[band] = sum * restore;
        let group = &mut out.groups[DECORRELATION_POWER_GROUPS[band]];
        *group = cpp_max(sum + *group, 0.0).min(1.0);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// decorrelation_level.hpp
// ---------------------------------------------------------------------------

/// 计算去相关缩放对数电平（非 dBFS，驱动瞬态与门控逻辑）。
pub fn decorrelation_level(
    power: &[f32; 3],
    first: usize,
    end: usize,
    scale_shift: u32,
) -> Result<f32> {
    if first > end || end > 3 || scale_shift > 14 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation level range",
        );
    }
    if first == end {
        return Ok(0.0);
    }
    const RECIPROCAL: [u32; 4] = [0x3f80_0000, 0x3f80_0000, 0x3f00_0000, 0x3eaa_aaab];
    let weight = f32::from_bits(RECIPROCAL[end - first]);
    let threshold =
        f32::from_bits(0x3f80_0000u32 + (scale_shift << 24)) * f32::from_bits(0x3109_705f);
    let mut level = 0.0f32;
    for group in first..end {
        let value = power[group];
        if !(0.0..=1.0).contains(&value) {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation group power",
            );
        }
        let mut logarithm = f32::from_bits(0xbf20_3d71);
        if value > threshold {
            let exponent = (((value.to_bits() >> 23) & 255) as i32) - 126;
            let normalize = (-exponent).clamp(0, 60) as u32;
            let normalized = value * f32::from_bits(0x3f80_0000u32 + (normalize << 23));
            let centered = normalized - 0.5;
            let quantized = ((centered * 32768.0).round_ties_even() as i32).clamp(-32768, 32767);
            let index = (quantized >> 5).min(511);
            if index < 0 {
                return fail(
                    ErrorKind::Render,
                    "eac3.decorrelation",
                    "invalid decorrelation logarithm index",
                );
            }
            let correction =
                ((normalize + 2 * scale_shift) as f32) * f32::from_bits(0xbcb1_7218);
            logarithm = f32::from_bits(DECORR_LOG_TABLE[index as usize]) + correction;
        }
        level = fma_f32(logarithm, weight, level);
    }
    Ok(level)
}

// ---------------------------------------------------------------------------
// decorrelation_transient.hpp
// ---------------------------------------------------------------------------

/// 比较当前块与两块前的电平，查表得到瞬态抑制量（0..=1）。
pub fn decorrelation_transient_amount(current: f32, previous: f32) -> Result<f32> {
    if current < -0.65625 {
        return Ok(0.0);
    }
    let mut difference = current - previous;
    if difference < 0.0 {
        difference *= 0.5;
    }
    difference = difference.abs();
    const LOW: f32 = f32::from_bits(0x3cc2_2ede);
    const HIGH: f32 = f32::from_bits(0x3d9c_a7e2);
    if difference < LOW {
        return Ok(0.0);
    }
    if difference > HIGH {
        return Ok(1.0);
    }
    let shifted = difference - LOW;
    let scaled = shifted * f32::from_bits(0x3f17_79ae);
    let fixed = (scaled * 2147483648.0).round_ties_even() as i64;
    let shifted_idx = fixed >> 15;
    if shifted_idx < 0 || (shifted_idx as usize) >= DECORR_TRANSIENT_TABLE.len() {
        return fail(
            ErrorKind::Render,
            "eac3.decorrelation",
            "decorrelation transient index out of range",
        );
    }
    Ok(f32::from_bits(DECORR_TRANSIENT_TABLE[shifted_idx as usize]))
}

/// 逐声道的瞬态保持与衰减状态机。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationTransientControl {
    pub amount: f32,
    pub hold: i32,
}

impl DecorrelationTransientControl {
    /// 根据检测到的瞬态量与自适应模式标志更新状态。
    pub fn update(&mut self, detected: f32, adaptive: bool) {
        if adaptive {
            let decayed = self.amount * f32::from_bits(0x3f47_5f70);
            let held = if self.hold > 0 { 1.0 } else { 0.0 };
            self.hold = if self.hold > 1 { self.hold - 1 } else { -1 };
            self.amount = cpp_max(cpp_max(detected, held), decayed);
        } else {
            self.amount = 1.0;
            if self.hold > 0 {
                self.hold -= 1;
            } else if self.hold < 0 {
                self.hold = 1;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// decorrelation_envelope.hpp
// ---------------------------------------------------------------------------

/// 逐声道、逐子带的包络跟踪与衰减状态。
#[derive(Clone, Copy, Debug)]
pub struct DecorrelationEnvelope {
    pub average: f32,
    pub peak: f32,
    pub difference: f32,
    pub attenuation: f32,
}

impl Default for DecorrelationEnvelope {
    fn default() -> Self {
        Self {
            average: 0.0,
            peak: 0.0,
            difference: 0.0,
            attenuation: 1.0,
        }
    }
}

impl DecorrelationEnvelope {
    /// 利用当前块与延迟一拍的子带能量更新包络衰减系数。
    pub fn update(&mut self, current_energy: f32, delayed_energy: f32) {
        const DECAY: f32 = f32::from_bits(0x3f47_5f70);
        const RATIO: f32 = f32::from_bits(0x3f2a_aaab);
        let next_average = fma_f32(current_energy, 0.5, self.average * 0.5);
        let threshold = next_average * RATIO;
        let decayed = self.peak * DECAY;
        let next_peak = if decayed < delayed_energy { delayed_energy } else { decayed };
        let next_difference = fma_f32(next_peak - current_energy, 0.5, self.difference * 0.5);
        self.attenuation = if threshold < next_difference {
            threshold / next_difference
        } else {
            1.0
        };
        self.average = next_average;
        self.peak = next_peak;
        self.difference = next_difference;
    }
}

// ---------------------------------------------------------------------------
// decorrelation_mix.hpp
// ---------------------------------------------------------------------------

/// 单个子带的直达声与全通去相关声混合系数。
#[derive(Clone, Copy, Debug)]
pub struct DecorrelationMix {
    pub direct: f32,
    pub allpass: f32,
    pub attenuation: f32,
}

impl Default for DecorrelationMix {
    fn default() -> Self {
        Self {
            direct: 1.0,
            allpass: 0.0,
            attenuation: 1.0,
        }
    }
}

/// 当去相关贡献为零时锁定极性，一旦去相关贡献转正则释放极性锁。
pub fn update_decorrelation_polarity(
    previous: i32,
    correlation: f32,
    attenuation: f32,
    transient: f32,
) -> i32 {
    if cpp_min(attenuation * attenuation, 1.0 - transient) > 0.0 {
        return 0;
    }
    if previous != 0 {
        return previous;
    }
    if cpp_clamp(correlation, -1.0, 1.0) >= -0.2 { 1 } else { -1 }
}

/// 根据目标相关性、包络衰减、瞬态量、子带极性锁及声道方向生成混合系数。
pub fn make_decorrelation_mix(
    correlation: f32,
    attenuation: f32,
    transient: f32,
    latch: i32,
    direction: i32,
) -> DecorrelationMix {
    let corr = cpp_clamp(correlation, -1.0, 1.0);
    let power = cpp_min(attenuation * attenuation, 1.0 - transient);
    let product = corr * power;
    let positive = (1.0 - power) + product;
    let negative = (power - 1.0) + product;
    let mut direct = if corr < 0.0 {
        ((corr + 1.0) * power) - 1.0
    } else {
        1.0 - ((1.0 - corr) * power)
    };
    if latch != 0 {
        direct = negative;
    }
    if latch == 1 {
        direct = positive;
    }
    let mut allpass = 0.0f32;
    if direct == 0.0 {
        allpass = 1.0;
    } else if direct != 1.0 && direct != -1.0 {
        allpass = (1.0 - direct * direct).sqrt();
    }
    if direction < 0 {
        allpass = -allpass;
    }
    DecorrelationMix {
        direct,
        allpass,
        attenuation,
    }
}

/// 将直达频谱与全通输出按混合系数原地合成。
pub fn apply_decorrelation_mix(
    direct: &mut [f32],
    allpass: &[f32],
    mix: &DecorrelationMix,
) -> Result<()> {
    if direct.len() != allpass.len() {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "decorrelation mix dimensions mismatch",
        );
    }
    for i in 0..direct.len() {
        let original = mix.direct * direct[i];
        direct[i] = if mix.attenuation == 1.0 {
            fma_f32(mix.allpass, allpass[i], original)
        } else {
            fma_f32(mix.allpass * allpass[i], mix.attenuation, original)
        };
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// decorrelation_channel.hpp
// ---------------------------------------------------------------------------

/// 单个声道的 BED 去相关持久 DSP 状态。
#[derive(Clone, Debug)]
pub struct DecorrelationChannel {
    input: AllpassHistory,
    output: AllpassHistory,
    power: [[f32; 23]; 4],
    levels: [f32; 4],
    envelopes: [DecorrelationEnvelope; 23],
    polarity: [i32; 23],
    transient: DecorrelationTransientControl,
}

impl Default for DecorrelationChannel {
    fn default() -> Self {
        Self {
            input: [[0.0; 256]; 4],
            output: [[0.0; 256]; 4],
            power: [[0.0; 23]; 4],
            levels: [0.0; 4],
            envelopes: [DecorrelationEnvelope::default(); 23],
            polarity: [0; 23],
            transient: DecorrelationTransientControl::default(),
        }
    }
}

impl DecorrelationChannel {
    pub fn new() -> Self {
        Self::default()
    }

    /// 重置声道全部历史、包络、极性与瞬态状态。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// 测量子带功率、电平并更新瞬态状态（在全通滤波之前执行）。
    pub fn measure(
        &mut self,
        cursor: usize,
        spectrum: &[f32],
        first: usize,
        end: usize,
        first_bin: usize,
        adaptive: bool,
    ) -> Result<()> {
        if cursor >= 4 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation cursor",
            );
        }
        let measured = measure_decorrelation_power(spectrum, first, end, first_bin)?;
        self.power[cursor] = measured.bands;
        let last_group = if end != 0 {
            DECORRELATION_POWER_GROUPS[end - 1]
        } else {
            DECORRELATION_POWER_GROUPS[first]
        };
        let level = decorrelation_level(
            &measured.groups,
            DECORRELATION_POWER_GROUPS[first],
            last_group + 1,
            measured.scale_shift,
        )?;
        self.levels[cursor] = level;
        let transient_amount = decorrelation_transient_amount(level, self.levels[cursor ^ 2])?;
        self.transient.update(transient_amount, adaptive);
        Ok(())
    }

    pub fn transient_amount(&self) -> f32 {
        self.transient.amount
    }

    pub fn level(&self, cursor: usize) -> Result<f32> {
        if cursor >= 4 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation cursor",
            );
        }
        Ok(self.levels[cursor])
    }

    /// 对指定频点区间执行一拍串行全通滤波。
    pub fn allpass(
        &mut self,
        cursor: usize,
        coefficients: &[f32; 3],
        begin: usize,
        end: usize,
    ) -> Result<()> {
        if cursor >= 4 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation cursor",
            );
        }
        self.output[cursor].fill(0.0);
        run_serialized_allpass(
            begin,
            end,
            coefficients,
            [cursor, (cursor + 3) & 3, cursor ^ 2, (cursor + 1) & 3],
            &mut self.input,
            &mut self.output,
        )
    }

    /// 更新指定子带区间的包络衰减与极性锁。
    pub fn update_envelopes(
        &mut self,
        cursor: usize,
        first: usize,
        end: usize,
        correlation: &[f32; 23],
    ) -> Result<()> {
        if cursor >= 4 || first > end || end > 23 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation envelope interval",
            );
        }
        for band in first..end {
            let envelope = &mut self.envelopes[band];
            envelope.update(self.power[cursor][band], self.power[(cursor + 3) & 3][band]);
            self.polarity[band] = update_decorrelation_polarity(
                self.polarity[band],
                correlation[band],
                envelope.attenuation,
                self.transient.amount,
            );
        }
        Ok(())
    }

    /// 将当前未修改的耦合频谱捕获进全通输入历史平面。
    pub fn capture(
        &mut self,
        cursor: usize,
        spectrum: &[f32],
        begin: usize,
        end: usize,
    ) -> Result<()> {
        if cursor >= 4 || begin > end || end > 256 || end > spectrum.len() {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation capture interval",
            );
        }
        self.input[cursor].fill(0.0);
        self.input[cursor][begin..end].copy_from_slice(&spectrum[begin..end]);
        Ok(())
    }

    /// 按目标相关性与声道方向，将全通输出混合回当前频谱。
    pub fn mix(
        &self,
        cursor: usize,
        spectrum: &mut [f32],
        first: usize,
        end: usize,
        first_bin: usize,
        correlation: &[f32; 23],
        direction: i32,
    ) -> Result<()> {
        if cursor >= 4 || first > end || end > 23 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation mix interval",
            );
        }
        let mut count = 0usize;
        for band in first..end {
            count += DECORRELATION_BAND_SIZES[band];
        }
        if first_bin > spectrum.len() || count > spectrum.len() - first_bin || first_bin + count > 256
        {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation mix spectrum",
            );
        }
        let mut bin = first_bin;
        for band in first..end {
            let mix = make_decorrelation_mix(
                correlation[band],
                self.envelopes[band].attenuation,
                self.transient.amount,
                self.polarity[band],
                direction,
            );
            let size = DECORRELATION_BAND_SIZES[band];
            apply_decorrelation_mix(
                &mut spectrum[bin..bin + size],
                &self.output[cursor][bin..bin + size],
                &mix,
            )?;
            bin += size;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// decorrelation_analysis.hpp
// ---------------------------------------------------------------------------

/// 22 带分析网格的起始频点偏移（`band == 22` 返回 256）。
pub fn decorrelation_analysis_offset(band: usize) -> Result<usize> {
    if band > 22 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation analysis band",
        );
    }
    Ok(if band == 0 {
        0
    } else if band == 22 {
        256
    } else {
        13 + 12 * (band - 1)
    })
}

/// 耦合边界映射出的低频/高频分析带范围。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationAnalysisRange {
    pub first: usize,
    pub split: usize,
    pub end: usize,
}

/// 将 23 带耦合区间映射到 22 带相关性/能量分析范围。
pub fn decorrelation_analysis_bands(
    first: usize,
    end: usize,
) -> Result<DecorrelationAnalysisRange> {
    if first > end || end >= DECORR_BAND_MAP.len() {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation analysis interval",
        );
    }
    let split = DECORR_BAND_MAP[first];
    Ok(DecorrelationAnalysisRange {
        first: if split < 5 { 1 } else { split - 3 },
        split,
        end: DECORR_BAND_MAP[end],
    })
}

/// 耦合边界以下与以上的平均频带能量。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationAnalysisEnergy {
    pub below: f32,
    pub above: f32,
}

/// 测量单声道频谱在分析带划分下的低频/高频带均值能量（BED 0x376F48..0x37707C）。
pub fn measure_decorrelation_analysis_energy(
    spectrum: &[f32; 256],
    bands: DecorrelationAnalysisRange,
) -> Result<DecorrelationAnalysisEnergy> {
    if bands.first > bands.split || bands.split > bands.end || bands.end > 22 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation power bands",
        );
    }
    let mut result = DecorrelationAnalysisEnergy::default();
    let mut bin = decorrelation_analysis_offset(bands.first)?;
    for band in bands.first..bands.end {
        let mut power = 0.0f32;
        for _ in 0..DECORRELATION_ANALYSIS_SIZES[band] {
            let s = spectrum[bin];
            bin += 1;
            power = fma_f32(s, s, power);
        }
        if band < bands.split {
            result.below += power;
        } else {
            result.above += power;
        }
    }
    result.below *= 1.0f32 / ((bands.split - bands.first).max(1) as f32);
    result.above *= 1.0f32 / ((bands.end - bands.split).max(1) as f32);
    Ok(result)
}

// ---------------------------------------------------------------------------
// decorrelation_capture_policy.hpp
// ---------------------------------------------------------------------------

/// 判断声道是否允许参与去相关（排除 3/0 与 3/2 的中置以及 2/1 的环绕）。
pub fn decorrelation_channel_eligible(coding_mode: u32, channel_id: u32) -> bool {
    !(((coding_mode == 3 || coding_mode == 7) && channel_id == 1)
        || (coding_mode == 4 && channel_id == 3))
}

/// 单声道单块的去相关混合与历史捕获策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationCapturePolicy {
    pub mix: bool,
    pub capture: bool,
}

/// 根据声道模式、耦合参与状态、短块标志和电平决定混合与捕获开关（BED 0x379600..0x3796A4）。
pub fn select_decorrelation_capture(
    coding_mode: u32,
    channel_id: u32,
    coupling: bool,
    participating: bool,
    short_block: bool,
    level: f32,
) -> DecorrelationCapturePolicy {
    let mix = coupling
        && participating
        && decorrelation_channel_eligible(coding_mode, channel_id)
        && level >= -0.65625;
    DecorrelationCapturePolicy {
        mix,
        capture: mix && !short_block,
    }
}

// ---------------------------------------------------------------------------
// decorrelation_correlation.hpp
// ---------------------------------------------------------------------------

/// 计算单声道频带与参考和频带之间的归一化频谱相关性（静音输入返回 1.0）。
pub fn decorrelation_correlation(a: &[f32], b: &[f32]) -> Result<f32> {
    if a.len() != b.len() {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "decorrelation correlation dimensions mismatch",
        );
    }
    let mut peak_a = 0.0f32;
    let mut peak_b = 0.0f32;
    for i in 0..a.len() {
        peak_a = cpp_max(peak_a, a[i].abs());
        peak_b = cpp_max(peak_b, b[i].abs());
    }
    if peak_a <= 0.0 || peak_b <= 0.0 {
        return Ok(1.0);
    }
    let scale = |peak: f32| -> f32 {
        let bounded = peak.min(1.0);
        let exponent = (((bounded.to_bits() >> 23) & 255) as i32) - 126;
        let shift = (-exponent).clamp(0, 33) as u32;
        f32::from_bits(0x3e80_0000u32 + (shift << 23))
    };
    let scale_a = scale(peak_a);
    let scale_b = scale(peak_b);
    let mut aa = 0.0f32;
    let mut bb = 0.0f32;
    let mut ab = 0.0f32;
    for i in 0..a.len() {
        let x = a[i] * scale_a;
        let y = b[i] * scale_b;
        aa = fma_f32(x, x, aa);
        bb = fma_f32(y, y, bb);
        ab = fma_f32(x, y, ab);
    }
    let denominator = (aa * bb).sqrt();
    if ab.abs() < denominator {
        return Ok(ab / denominator);
    }
    Ok(if ab < denominator { -1.0 } else { 1.0 })
}

// ---------------------------------------------------------------------------
// decorrelation_energy.hpp
// ---------------------------------------------------------------------------

/// 一阶指数平滑（`was_active` 为假时直接取 `current`）。
pub fn smooth_decorrelation_value(current: f32, previous: f32, was_active: bool) -> f32 {
    if was_active {
        fma_f32(previous, 0.8, current * 0.2)
    } else {
        current
    }
}

/// 低频/高频能量比偏置估计结果。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationEnergyBias {
    pub amount: f32,
    pub force_unity: bool,
}

/// 估计低频相对高频的能量偏置（BED 0x37B0A8..0x37B18C）。
///
/// 严格保留连续减法循环：直接做浮点除法并截断会在精确整数倍附近选错索引。
pub fn estimate_decorrelation_energy_bias(
    channel: f32,
    mut reference: f32,
) -> Result<DecorrelationEnergyBias> {
    if !channel.is_finite() || !reference.is_finite() || channel < 0.0 || reference < 0.0 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation power",
        );
    }
    if channel >= reference {
        return Ok(DecorrelationEnergyBias::default());
    }
    if channel <= reference * f32::from_bits(0x3d43_0c31) {
        return Ok(DecorrelationEnergyBias {
            amount: 0.0,
            force_unity: true,
        });
    }
    let denominator = channel.max(f32::from_bits(0x3089_705f));
    let mut index = 0usize;
    if denominator < reference {
        let mut count = -1i32;
        while denominator < reference {
            reference -= denominator;
            count += 1;
        }
        if count != 0 {
            index = ((count + 1).min(20) - 1) as usize;
        }
    }
    const TABLE: [u32; 20] = [
        1018643177, 1021302272, 1023980137, 1025963589, 1028386182, 1031345145, 1033379007,
        1035586134, 1038281924, 1040880981, 1042891805, 1045347830, 1048347626, 1050293793,
        1052531378, 1055264370, 1057783531, 1059822104, 1062312023, 1065353216,
    ];
    Ok(DecorrelationEnergyBias {
        amount: f32::from_bits(TABLE[index]),
        force_unity: false,
    })
}

// ---------------------------------------------------------------------------
// decorrelation_filters.hpp
// ---------------------------------------------------------------------------

/// 全通滤波器系数族（`decorr_f1` / `decorr_f2`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DecorrelationFilter {
    #[default]
    First,
    Second,
}

/// 返回指定滤波器族的 3 个分子系数（第 4 个系数恒为 1，隐含于全通核心）。
pub const fn decorrelation_coefficients(filter: DecorrelationFilter) -> [f32; 3] {
    const FIRST: [u32; 3] = [3200947882, 1019605912, 3183558928];
    const SECOND: [u32; 3] = [1054322349, 1048732836, 1052360940];
    let words = match filter {
        DecorrelationFilter::First => FIRST,
        DecorrelationFilter::Second => SECOND,
    };
    [
        f32::from_bits(words[0]),
        f32::from_bits(words[1]),
        f32::from_bits(words[2]),
    ]
}

/// 6 个声道的滤波器族与去相关混合极性方向（部分声道在模式切换时保留旧方向）。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationFilters {
    pub family: [DecorrelationFilter; 6],
    pub direction: [i32; 6],
}

impl DecorrelationFilters {
    /// 按音频编码模式、输出模式与流类型更新滤波器配置（BED 0x37671C / 0x37AA74）。
    pub fn update(&mut self, coding_mode: u32, output_mode: u32, stream_type: u32) {
        self.family.fill(DecorrelationFilter::First);
        if stream_type != 0 {
            for i in 0..4 {
                self.family[i] = DecorrelationFilter::Second;
            }
            self.direction[0] = 1;
            self.direction[1] = -1;
            self.direction[2] = -1;
            self.direction[3] = 1;
        } else if coding_mode == 2 {
            self.direction[0] = 1;
            self.direction[1] = -1;
        } else if coding_mode == 7 {
            if output_mode == 2 {
                self.family[3] = DecorrelationFilter::Second;
                self.family[4] = DecorrelationFilter::Second;
            }
            self.direction[0] = 1;
            self.direction[1] = 1;
            self.direction[2] = -1;
            self.direction[3] = -1;
            self.direction[4] = 1;
        }
    }
}

// ---------------------------------------------------------------------------
// decorrelation_schedule.hpp
// ---------------------------------------------------------------------------

/// 23 子带网格内的半开区间 `[first, end)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationInterval {
    pub first: usize,
    pub end: usize,
}

/// 256 频点网格内的半开区间 `[first, end)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationBinInterval {
    pub first: usize,
    pub end: usize,
}

/// 共享同一耦合策略的连续块分组。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationBlockGroup {
    pub first: usize,
    pub count: usize,
}

/// 一帧内按耦合策略划分的块分组表（最多 6 组）。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationBlockGroups {
    pub groups: [DecorrelationBlockGroup; 6],
    pub count: usize,
}

/// 按各块的 `new_strategy` 标志把一帧划分为耦合策略分组（BED 0x3778A0..0x377948）。
pub fn group_decorrelation_blocks(new_strategy: &[bool]) -> Result<DecorrelationBlockGroups> {
    if new_strategy.is_empty() || new_strategy.len() > 6 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation block count",
        );
    }
    let mut groups = [DecorrelationBlockGroup::default(); 6];
    groups[0] = DecorrelationBlockGroup { first: 0, count: 1 };
    let mut result = DecorrelationBlockGroups { groups, count: 1 };
    for block in 1..new_strategy.len() {
        if new_strategy[block] {
            result.groups[result.count] = DecorrelationBlockGroup {
                first: block,
                count: 1,
            };
            result.count += 1;
        } else {
            result.groups[result.count - 1].count += 1;
        }
    }
    Ok(result)
}

/// 扩展活跃子带并集，保证耦合区间缩小时旧全通子带仍继续步进。
pub fn update_decorrelation_interval(
    active: &mut DecorrelationInterval,
    current: DecorrelationInterval,
    syntax_active: bool,
) -> Result<()> {
    let valid = |v: DecorrelationInterval| v.first <= v.end && v.first < 23 && v.end <= 23;
    if !valid(*active) || !valid(current) {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation active bands",
        );
    }
    if syntax_active && active.first == active.end {
        *active = current;
    } else {
        active.first = active.first.min(current.first);
        active.end = active.end.max(current.end);
    }
    Ok(())
}

/// 将 23 子带半开区间转换为 256 频点半开区间。
pub fn decorrelation_bins(bands: DecorrelationInterval) -> Result<DecorrelationBinInterval> {
    if bands.first > bands.end || bands.first >= 23 || bands.end > 23 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation bin bands",
        );
    }
    let mut count = 0usize;
    for band in bands.first..bands.end {
        count += DECORRELATION_BAND_SIZES[band];
    }
    let first = DECORRELATION_BAND_OFFSETS[bands.first];
    Ok(DecorrelationBinInterval {
        first,
        end: first + count,
    })
}

// ---------------------------------------------------------------------------
// decorrelation_statistics.hpp
// ---------------------------------------------------------------------------

/// 低频相关性样本组的均值与半标准差。
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorrelationStatistics {
    pub mean: f32,
    pub half_deviation: f32,
}

/// 统计策略分组内激活低频相关性样本的均值和半标准差（最多 18 个样本）。
pub fn measure_decorrelation_statistics(values: &[f32]) -> Result<DecorrelationStatistics> {
    const RECIPROCAL: [u32; 19] = [
        1065353216, 1065353216, 1056964608, 1051372203, 1048576000, 1045220557, 1042983595,
        1041385765, 1040187392, 1038323257, 1036831949, 1035611788, 1034594987, 1033734617,
        1032997157, 1032358025, 1031798784, 1030811889, 1029934649,
    ];
    if values.len() >= RECIPROCAL.len() {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "too many decorrelation statistics values",
        );
    }
    let weight = f32::from_bits(RECIPROCAL[values.len()]);
    let mut mean = 0.0f32;
    let mut square = 0.0f32;
    for &value in values {
        mean = fma_f32(weight, value, mean);
        square = fma_f32(weight, value * value, square);
    }
    let variance = square - mean * mean;
    Ok(DecorrelationStatistics {
        mean,
        half_deviation: if variance < 0.0 { 0.0 } else { variance.sqrt() * 0.5 },
    })
}

// ---------------------------------------------------------------------------
// decorrelation_target.hpp
// ---------------------------------------------------------------------------

/// 生成单个子带的目标相关性值（BED 0x37B1F8..0x37B348）。
pub fn decorrelation_target(
    mean: f32,
    spread: f32,
    bias: f32,
    band: usize,
    seed: &mut u32,
    previous: Option<f32>,
) -> Result<f32> {
    if band >= DECORR_BAND_MAP.len() || !(-1.0..=1.0).contains(&mean) {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation target input",
        );
    }
    const SCALE_2_NEG31: f32 = f32::from_bits(0x3000_0000);
    let mut noise = 0.0f32;
    for _ in 0..12 {
        *seed = seed.wrapping_mul(0x91e6_d6a5).wrapping_add(0x91e6_d6a5);
        // 精确等价于 std::ldexp(float(int32_t(seed)), -31)。
        let normalized = ((*seed as i32) as f32) * SCALE_2_NEG31;
        noise += normalized * 0.00390625;
    }
    let quantized = ((mean * 32768.0).round_ties_even() as i32).clamp(-32768, 32767);
    let variance_index = ((quantized >> 8) + 128) as usize;
    noise *= 16.0;
    noise *= f32::from_bits(DECORR_BAND_VARIANCE[DECORR_BAND_MAP[band]]);
    noise *= f32::from_bits(DECORR_MAPPED_VARIANCE[variance_index]);
    noise *= spread;
    noise *= 64.0;
    let mut target = fma_f32(-mean, bias, bias + mean);
    target = fma_f32(-noise, bias, target + noise);
    if let Some(prev) = previous {
        target = fma_f32(target, 0.5, prev * 0.5);
    }
    // 保留 std::fmin(std::fmax(target, -1.f), 1.f) 的 IEEE fmin/fmax 语义（区别于 f32::clamp）。
    #[allow(clippy::manual_clamp)]
    let clamped = target.max(-1.0).min(1.0);
    Ok(clamped)
}

/// 策略分组边界处的历史平滑选择：块 0 读取上一帧，组内后续块读取上一块，其余组首不平滑。
pub fn decorrelation_target_history(
    block: usize,
    group_first: usize,
    previous_frame: f32,
    previous_block: f32,
) -> Option<f32> {
    if block == 0 {
        Some(previous_frame)
    } else if block > group_first {
        Some(previous_block)
    } else {
        None
    }
}

/// 为指定块及子带区间依次生成全部目标相关性值。
pub fn generate_decorrelation_band_targets(
    targets: &mut [f32; 23],
    bands: DecorrelationInterval,
    group_mean: f32,
    spread: f32,
    bias: f32,
    block: usize,
    group_first: usize,
    previous_frame: &[f32; 23],
    previous_block: &[f32; 23],
    seed: &mut u32,
) -> Result<()> {
    if bands.first > bands.end || bands.end > 23 || block >= 6 || group_first > block {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.decorrelation",
            "invalid decorrelation target schedule",
        );
    }
    let mut mean = cpp_clamp(group_mean * 0.98, -1.0, 1.0);
    for band in bands.first..bands.end {
        targets[band] = decorrelation_target(
            mean,
            spread,
            bias,
            band,
            seed,
            decorrelation_target_history(
                block,
                group_first,
                previous_frame[band],
                previous_block[band],
            ),
        )?;
        mean *= 0.98;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// decorrelation_frame_analysis.hpp
// ---------------------------------------------------------------------------

/// 供帧级去相关分析使用的单块输入数据（逻辑声道顺序）。
#[derive(Clone, Debug)]
pub struct DecorrelationAnalysisBlock {
    pub new_strategy: bool,
    pub bands: DecorrelationInterval,
    pub participating: [bool; 6],
    pub spectrum: [[f32; 256]; 6],
}

impl Default for DecorrelationAnalysisBlock {
    fn default() -> Self {
        Self {
            new_strategy: false,
            bands: DecorrelationInterval::default(),
            participating: [false; 6],
            spectrum: [[0.0; 256]; 6],
        }
    }
}

/// 帧级 BED 去相关分析器：计算跨块相关性、统计离散度、能量偏置并生成逐带目标。
#[derive(Clone, Debug)]
pub struct DecorrelationFrameAnalysis {
    correlation: [DecorrelationChannelBands; 6],
    targets: [DecorrelationChannelBands; 6],
    energy: [[DecorrelationAnalysisEnergy; 6]; 6],
    previous_correlation: DecorrelationChannelBands,
    previous_targets: DecorrelationChannelBands,
    previous_participating: [bool; 6],
    smoothed_energy: [DecorrelationAnalysisEnergy; 6],
    variance_weight: f32,
    seed: u32,
}

impl DecorrelationFrameAnalysis {
    /// 以指定的初始随机种子构造分析器。
    pub fn new(seed: u32) -> Self {
        Self {
            correlation: [[[0.0; 23]; 6]; 6],
            targets: [[[0.0; 23]; 6]; 6],
            energy: [[DecorrelationAnalysisEnergy::default(); 6]; 6],
            previous_correlation: [[0.0; 23]; 6],
            previous_targets: [[0.0; 23]; 6],
            previous_participating: [false; 6],
            smoothed_energy: [DecorrelationAnalysisEnergy::default(); 6],
            variance_weight: 0.0,
            seed,
        }
    }

    pub fn targets(&self) -> &[DecorrelationChannelBands; 6] {
        &self.targets
    }

    pub fn correlations(&self) -> &[DecorrelationChannelBands; 6] {
        &self.correlation
    }

    pub fn seed(&self) -> u32 {
        self.seed
    }

    pub fn variance_weight(&self) -> f32 {
        self.variance_weight
    }

    /// 对应 `decorr_init`：仅清零平滑能量、方差权重与种子，保留参与标志、相关性与目标矩阵。
    pub fn reinitialize(&mut self) {
        self.smoothed_energy = [DecorrelationAnalysisEnergy::default(); 6];
        self.variance_weight = 0.0;
        self.seed = 0;
    }

    /// 对一整帧的所有块运行去相关相关性分析与目标相关性生成。
    pub fn process(
        &mut self,
        blocks: &[DecorrelationAnalysisBlock],
        channels: usize,
        coding_mode: u32,
        channel_ids: &[u32],
        variance_context_flag: bool,
    ) -> Result<()> {
        if blocks.is_empty()
            || blocks.len() > 6
            || channels == 0
            || channels > 6
            || channel_ids.len() != channels
        {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation frame analysis",
            );
        }
        let mut ranges = [DecorrelationAnalysisRange::default(); 6];
        let mut strategies = [false; 6];
        for b in 0..blocks.len() {
            ranges[b] = decorrelation_analysis_bands(blocks[b].bands.first, blocks[b].bands.end)?;
            strategies[b] = blocks[b].new_strategy;
        }
        let old_participation = self.previous_participating;
        for b in 0..blocks.len() {
            let input = &blocks[b];
            let range = ranges[b];
            let mut reference = [0.0f32; 256];
            let begin = decorrelation_analysis_offset(range.first)?;
            let end = decorrelation_analysis_offset(range.split)?;
            for ch in 0..channels {
                if input.participating[ch] {
                    self.energy[b][ch] =
                        measure_decorrelation_analysis_energy(&input.spectrum[ch], range)?;
                    for bin in begin..end {
                        reference[bin] += input.spectrum[ch][bin];
                    }
                }
            }
            for ch in 0..channels {
                if input.participating[ch] {
                    let mut bin = begin;
                    for band in range.first..range.split {
                        let count = DECORRELATION_ANALYSIS_SIZES[band];
                        let mut value = decorrelation_correlation(
                            &input.spectrum[ch][bin..bin + count],
                            &reference[bin..bin + count],
                        )?;
                        if self.previous_participating[ch] {
                            let previous = if b != 0 {
                                self.correlation[b - 1][ch][band]
                            } else {
                                self.previous_correlation[ch][band]
                            };
                            // 相关性平滑的 FMA 操作数顺序与功率平滑相反，必须保留。
                            value = fma_f32(value, 0.2, previous * 0.8);
                        }
                        self.correlation[b][ch][band] = value;
                        bin += count;
                    }
                }
            }
            self.previous_participating = input.participating;
        }
        let groups = group_decorrelation_blocks(&strategies[..blocks.len()])?;
        for g in 0..groups.count {
            let group = groups.groups[g];
            let range = ranges[group.first];
            self.variance_weight *= 0.5;
            if !variance_context_flag {
                self.variance_weight += 0.5;
            }
            let variance_scale = self.variance_weight.max(0.1);
            for ch in 0..channels {
                let id = channel_ids[ch];
                if !decorrelation_channel_eligible(coding_mode, id) {
                    continue;
                }
                let mut samples = [0.0f32; 18];
                let mut count = 0usize;
                for b in group.first..(group.first + group.count) {
                    if blocks[b].participating[ch] {
                        for band in range.first..range.split {
                            samples[count] = self.correlation[b][ch][band];
                            count += 1;
                        }
                    }
                }
                let statistics = measure_decorrelation_statistics(&samples[..count])?;
                let spread = variance_scale * statistics.half_deviation;
                for b in group.first..(group.first + group.count) {
                    if !blocks[b].participating[ch] {
                        continue;
                    }
                    let was_active = if b != 0 {
                        blocks[b - 1].participating[ch]
                    } else {
                        old_participation[ch]
                    };
                    let smooth = &mut self.smoothed_energy[ch];
                    smooth.below =
                        smooth_decorrelation_value(self.energy[b][ch].below, smooth.below, was_active);
                    smooth.above =
                        smooth_decorrelation_value(self.energy[b][ch].above, smooth.above, was_active);
                    let bias = estimate_decorrelation_energy_bias(smooth.below, smooth.above)?;
                    let bands = blocks[group.first].bands;
                    if bias.force_unity {
                        self.targets[b][ch][bands.first..bands.end].fill(1.0);
                        continue;
                    }
                    let prev_block = if b != 0 {
                        self.targets[b - 1][ch]
                    } else {
                        self.previous_targets[ch]
                    };
                    generate_decorrelation_band_targets(
                        &mut self.targets[b][ch],
                        bands,
                        statistics.mean,
                        spread,
                        bias.amount,
                        b,
                        group.first,
                        &self.previous_targets[ch],
                        &prev_block,
                        &mut self.seed,
                    )?;
                }
            }
        }
        self.previous_correlation = self.correlation[blocks.len() - 1];
        self.previous_targets = self.targets[blocks.len() - 1];
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// decorrelation_processor.hpp
// ---------------------------------------------------------------------------

/// 逐块、逐声道的 BED 去相关执行处理器。
#[derive(Clone, Debug)]
pub struct DecorrelationProcessor {
    channels: [DecorrelationChannel; 6],
    filters: DecorrelationFilters,
    active: DecorrelationInterval,
    cursor: usize,
}

impl Default for DecorrelationProcessor {
    fn default() -> Self {
        Self {
            channels: core::array::from_fn(|_| DecorrelationChannel::default()),
            filters: DecorrelationFilters::default(),
            active: DecorrelationInterval::default(),
            cursor: 3,
        }
    }
}

impl DecorrelationProcessor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 对应 `decorr_init` 0x392B4C：重置全通历史、包络、活跃区间与游标，不清空方向表。
    pub fn reinitialize(&mut self) {
        for channel in &mut self.channels {
            channel.reset();
        }
        self.active = DecorrelationInterval::default();
        self.cursor = 3;
    }

    /// 配置当前帧的滤波器族与混合方向。
    pub fn configure(&mut self, coding_mode: u32, output_mode: u32, stream_type: u32) {
        self.filters.update(coding_mode, output_mode, stream_type);
    }

    /// 每块开始时推进共享历史游标（0..=3 轮转）。
    pub fn begin_block(&mut self) {
        self.cursor = (self.cursor + 1) & 3;
    }

    /// 对单个声道当前块的频谱执行测量、全通、包络更新、捕获与混合。
    pub fn process(
        &mut self,
        channel: usize,
        channel_id: u32,
        coding_mode: u32,
        spectrum: &mut [f32; 256],
        bands: DecorrelationInterval,
        first_bin: usize,
        coupling: bool,
        participating: bool,
        short_block: bool,
        targets: &[f32; 23],
    ) -> Result<()> {
        if channel >= self.channels.len() {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.decorrelation",
                "invalid decorrelation channel",
            );
        }
        let state = &mut self.channels[channel];
        state.measure(
            self.cursor,
            spectrum,
            bands.first,
            bands.end,
            first_bin,
            coupling && participating && !short_block,
        )?;
        update_decorrelation_interval(&mut self.active, bands, coupling)?;
        let bins = decorrelation_bins(self.active)?;
        let coeffs = decorrelation_coefficients(self.filters.family[channel]);
        state.allpass(self.cursor, &coeffs, bins.first, bins.end)?;
        state.update_envelopes(self.cursor, bands.first, bands.end, targets)?;
        let level = state.level(self.cursor)?;
        let policy = select_decorrelation_capture(
            coding_mode,
            channel_id,
            coupling,
            participating,
            short_block,
            level,
        );
        if policy.capture {
            let mut count = 0usize;
            for band in bands.first..bands.end {
                count += DECORRELATION_BAND_SIZES[band];
            }
            state.capture(self.cursor, spectrum, first_bin, first_bin + count)?;
        }
        if policy.mix {
            state.mix(
                self.cursor,
                spectrum,
                bands.first,
                bands.end,
                first_bin,
                targets,
                self.filters.direction[channel],
            )?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// decorrelation_policy.hpp
// ---------------------------------------------------------------------------

/// `decorrelation_eligible` 所需的最小比特流头摘要（与 `bitstream.rs` 解耦）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorrelationHeaderInfo {
    pub blocks: u32,
    pub sample_rate_code: u32,
    pub bitstream_id: u32,
    pub audio_coding_mode: u32,
}

/// 初始去相关资格判定（对应 `check_decorrelator` 0x385F48）。
///
/// `output_mode` 为 UDC 输出模式码（含 `0xffff` 自动直通哨兵），非声道数。
pub fn decorrelation_eligible(
    input: DecorrelationHeaderInfo,
    output_mode: u16,
    dependent_channel_map: u16,
) -> bool {
    if input.blocks != 6
        || input.sample_rate_code != 0
        || input.bitstream_id < 11
        || input.bitstream_id > 16
    {
        return false;
    }
    if dependent_channel_map != 0 {
        if input.audio_coding_mode != 7
            || (dependent_channel_map != 0x1a00 && dependent_channel_map != 0x1900)
        {
            return false;
        }
        const MODES: [bool; 17] = [
            false, false, true, false, false, false, false, true, false, false, false, true, false,
            false, false, false, false,
        ];
        return (output_mode as usize) >= MODES.len() || MODES[output_mode as usize];
    }
    if input.audio_coding_mode == 2 {
        return output_mode >= 2;
    }
    if input.audio_coding_mode != 7 {
        return false;
    }
    const MODES: [bool; 17] = [
        false, false, true, false, false, false, false, true, false, false, true, true, false,
        false, false, false, false,
    ];
    (output_mode as usize) >= MODES.len() || MODES[output_mode as usize]
}

/// 第二轮 `check_decorrelator` 判定：附加 BSI 标记是否禁用基础去相关。
pub fn additional_bsi_disables_decorrelation(
    input_coding_mode: u32,
    output_mode: u16,
    dependent_header_present: bool,
    dependent_channel_map: u16,
    primary_marker: bool,
    dependent_marker: bool,
) -> bool {
    let mode = (output_mode as i16) as i32;
    let use_dependent = dependent_header_present && (mode > 7 || mode == -1);
    let map = if use_dependent { dependent_channel_map } else { 0 };
    if !(if use_dependent { dependent_marker } else { primary_marker }) {
        return false;
    }
    if input_coding_mode != 7 {
        return false;
    }
    if map != 0 {
        return map == 0x1a00 && (output_mode == 21 || output_mode == 0xffff);
    }
    let exception = mode < 7 || mode == 13 || mode == 14 || mode == 16;
    mode == -1 || !exception
}

/// 检测帧头附加 BSI 首字节低两位是否为去相关禁用标记（`== 1`）。
pub fn has_decorrelation_add_bsi_marker(
    frame: &[u8],
    additional_data_start: usize,
    additional_data_count: usize,
) -> bool {
    if additional_data_count < 8 {
        return false;
    }
    let byte_idx = additional_data_start / 8;
    let bit_off = additional_data_start % 8;
    if bit_off == 0 {
        if byte_idx >= frame.len() {
            return false;
        }
        return (frame[byte_idx] & 3) == 1;
    }
    if byte_idx + 1 >= frame.len() {
        return false;
    }
    let byte = (frame[byte_idx] << bit_off) | (frame[byte_idx + 1] >> (8 - bit_off));
    (byte & 3) == 1
}

/// 当启用元数据解码、未抑制且所选路径无错时，EMDF ID14 负载禁用基础去相关。
pub fn emdf_disables_decorrelation(
    metadata_enabled: bool,
    suppressed: bool,
    selected_path_error: bool,
    has_payload14: bool,
) -> bool {
    metadata_enabled && !suppressed && !selected_path_error && has_payload14
}
