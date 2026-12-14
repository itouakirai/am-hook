//! E-AC-3 增益、子流路由、混音、变换滤波组、瞬态处理与 PCM 恢复 DSP 层。
//!
//! 逐行移植自 PR #18 `vendor/apple-spatial/audio/eac3/` 的合成与变换头文件：
//! `exp2_float.hpp`、`coefficient_denormalization.hpp`、`decoder_gain*.hpp`、
//! `target_level_gain.hpp`、`substream_gain.hpp`、`substream_routing.hpp`、
//! `output_mixer*.hpp`、`transform_*.hpp`、`fft_*.hpp`、`complex_fft.hpp`、
//! `dct_*.hpp`、`synthesis_*.hpp`、`window_overlap.hpp`、`lfe_transform.hpp`、
//! `transient_processing.hpp`、`pcm_recovery.hpp` 以及 `frame_synthesis.hpp::WriteDirectPcm`。

use crate::{fail, ErrorKind, Result};
use super::tables::{
    EXP2_FLOAT_TABLE, LFE_COS, LFE_EVEN2, LFE_EVEN46, LFE_ODD31, LFE_ODD75, LFE_SIN,
    SYNTHESIS_WINDOW, TRANSIENT_WINDOW_BITS,
};

// 精确复现 C++ std::max 语义（非 fmax）。
#[inline]
fn cpp_max(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

// ---------------------------------------------------------------------------
// exp2_float.hpp
// ---------------------------------------------------------------------------

/// `libsystem_m` `exp2f` 的位精确复现（双精度归约 + 显式 FMA 后转单精度）。
pub fn exp2_float(input: f32) -> f32 {
    let bits = input.to_bits();
    if ((bits >> 23) & 255) >= 135 {
        if input >= 0.0 || input.is_nan() {
            return input * f32::MAX;
        }
        let minimum = if bits < 0xff80_0000 { f32::MIN_POSITIVE } else { 0.0 };
        return minimum * minimum;
    }
    // 0x1.8p45
    const BIAS: f64 = f64::from_bits(0x42c8_0000_0000_0000);
    let x = input as f64;
    let rounded = x + BIAS;
    let reduced = x - (rounded - BIAS);
    let word = rounded.to_bits();
    let scale = f64::from_bits(
        EXP2_FLOAT_TABLE[(word & 127) as usize].wrapping_add(word.wrapping_shl(45)),
    );
    let polynomial = f64::from_bits(0x3fce_bfbd_ff30_d656)
        .mul_add(reduced, f64::from_bits(0x3fe6_2e44_53e1_0dae));
    let product = polynomial * reduced;
    product.mul_add(scale, scale) as f32
}

// ---------------------------------------------------------------------------
// output_mixer.hpp + output_mixer_window.hpp
// ---------------------------------------------------------------------------

/// 原生 `dmxd_process` 声道槽位映射（按 `acmod` 索引：L, C, R, Ls, Rs, LFE）。
pub const OUTPUT_CHANNEL_MAP: [[i32; 6]; 8] = [
    [0, 2, 5, -1, -1, -1],
    [1, 5, -1, -1, -1, 0],
    [0, 2, 5, -1, -1, -1],
    [0, 1, 2, 5, -1, -1],
    [0, 2, 3, 5, -1, -1],
    [0, 1, 2, 3, 5, -1],
    [0, 2, 3, 4, 5, -1],
    [0, 1, 2, 3, 4, 5],
];

/// 原生 `ddp_udc_int_window2`（0x859FC0）混音过渡窗系数。
pub const OUTPUT_MIXER_WINDOW: [f32; 256] = [
    f32::from_bits(0x329edc7b), f32::from_bits(0x337f7f49), f32::from_bits(0x34103ab8), f32::from_bits(0x348a69c8),
    f32::from_bits(0x34f1073d), f32::from_bits(0x35446ab1), f32::from_bits(0x359877cc), f32::from_bits(0x35e3fa13),
    f32::from_bits(0x36256162), f32::from_bits(0x366a0d0e), f32::from_bits(0x36a22ead), f32::from_bits(0x36dcc1c8),
    f32::from_bits(0x3713e89c), f32::from_bits(0x37437b96), f32::from_bits(0x377f3413), f32::from_bits(0x37a4c17b),
    f32::from_bits(0x37d29d05), f32::from_bits(0x380565bf), f32::from_bits(0x382793cd), f32::from_bits(0x3850e718),
    f32::from_bits(0x3881493e), f32::from_bits(0x389ef867), f32::from_bits(0x38c2444e), f32::from_bits(0x38ec0814),
    f32::from_bits(0x390e9c60), f32::from_bits(0x392b73b6), f32::from_bits(0x394d21c2), f32::from_bits(0x39744e8e),
    f32::from_bits(0x3990d9d7), f32::from_bits(0x39ab0ebd), f32::from_bits(0x39c9362d), f32::from_bits(0x39ebcb07),
    f32::from_bits(0x3a09a9c0), f32::from_bits(0x3a2030e7), f32::from_bits(0x3a39ca6b), f32::from_bits(0x3a56cc6c),
    f32::from_bits(0x3a77940b), f32::from_bits(0x3a8e42e3), f32::from_bits(0x3aa306e2), f32::from_bits(0x3aba5019),
    f32::from_bits(0x3ad45cc2), f32::from_bits(0x3af16f69), f32::from_bits(0x3b08e787), f32::from_bits(0x3b1ae3a1),
    f32::from_bits(0x3b2ed429), f32::from_bits(0x3b44e3af), f32::from_bits(0x3b5d3f37), f32::from_bits(0x3b78164a),
    f32::from_bits(0x3b8acd7f), f32::from_bits(0x3b9b00fc), f32::from_bits(0x3bacc13e), f32::from_bits(0x3bc02b31),
    f32::from_bits(0x3bd55d12), f32::from_bits(0x3bec7668), f32::from_bits(0x3c02cc03), f32::from_bits(0x3c107202),
    f32::from_bits(0x3c1f3edc), f32::from_bits(0x3c2f44da), f32::from_bits(0x3c4096da), f32::from_bits(0x3c53484e),
    f32::from_bits(0x3c676d35), f32::from_bits(0x3c7d1a10), f32::from_bits(0x3c8a31ef), f32::from_bits(0x3c96b008),
    f32::from_bits(0x3ca41242), f32::from_bits(0x3cb263b8), f32::from_bits(0x3cc1afb2), f32::from_bits(0x3cd20198),
    f32::from_bits(0x3ce364ef), f32::from_bits(0x3cf5e550), f32::from_bits(0x3d04c732), f32::from_bits(0x3d0f35e9),
    f32::from_bits(0x3d1a44a4), f32::from_bits(0x3d25f92e), f32::from_bits(0x3d32594a), f32::from_bits(0x3d3f6aac),
    f32::from_bits(0x3d4d32f3), f32::from_bits(0x3d5bb7a2), f32::from_bits(0x3d6afe21), f32::from_bits(0x3d7b0bb1),
    f32::from_bits(0x3d85f2b5), f32::from_bits(0x3d8ec81c), f32::from_bits(0x3d980868), f32::from_bits(0x3da1b5d7),
    f32::from_bits(0x3dabd289), f32::from_bits(0x3db6607a), f32::from_bits(0x3dc16181), f32::from_bits(0x3dccd751),
    f32::from_bits(0x3dd8c36f), f32::from_bits(0x3de52738), f32::from_bits(0x3df203d5), f32::from_bits(0x3dff5a44),
    f32::from_bits(0x3e0695a6), f32::from_bits(0x3e0dbbbf), f32::from_bits(0x3e151f9d), f32::from_bits(0x3e1cc14f),
    f32::from_bits(0x3e24a0cc), f32::from_bits(0x3e2cbde8), f32::from_bits(0x3e35185c), f32::from_bits(0x3e3dafc0),
    f32::from_bits(0x3e46838d), f32::from_bits(0x3e4f931c), f32::from_bits(0x3e58dda7), f32::from_bits(0x3e626245),
    f32::from_bits(0x3e6c1fef), f32::from_bits(0x3e76157d), f32::from_bits(0x3e8020d3), f32::from_bits(0x3e855181),
    f32::from_bits(0x3e8a9c05), f32::from_bits(0x3e8fff8c), f32::from_bits(0x3e957b34), f32::from_bits(0x3e9b0e0b),
    f32::from_bits(0x3ea0b713), f32::from_bits(0x3ea6753e), f32::from_bits(0x3eac4772), f32::from_bits(0x3eb22c89),
    f32::from_bits(0x3eb8234e), f32::from_bits(0x3ebe2a84), f32::from_bits(0x3ec440e2), f32::from_bits(0x3eca6515),
    f32::from_bits(0x3ed095c0), f32::from_bits(0x3ed6d182), f32::from_bits(0x3edd16ed), f32::from_bits(0x3ee36490),
    f32::from_bits(0x3ee9b8f4), f32::from_bits(0x3ef0129e), f32::from_bits(0x3ef6700f), f32::from_bits(0x3efccfc4),
    f32::from_bits(0x3f01981e), f32::from_bits(0x3f04c7f9), f32::from_bits(0x3f07f6b1), f32::from_bits(0x3f0b2386),
    f32::from_bits(0x3f0e4db8), f32::from_bits(0x3f11748a), f32::from_bits(0x3f14973f), f32::from_bits(0x3f17b520),
    f32::from_bits(0x3f1acd76), f32::from_bits(0x3f1ddf8f), f32::from_bits(0x3f20eabe), f32::from_bits(0x3f23ee59),
    f32::from_bits(0x3f26e9bc), f32::from_bits(0x3f29dc47), f32::from_bits(0x3f2cc561), f32::from_bits(0x3f2fa476),
    f32::from_bits(0x3f3278fa), f32::from_bits(0x3f354266), f32::from_bits(0x3f38003a), f32::from_bits(0x3f3ab1fd),
    f32::from_bits(0x3f3d573f), f32::from_bits(0x3f3fef97), f32::from_bits(0x3f427aa1), f32::from_bits(0x3f44f804),
    f32::from_bits(0x3f47676f), f32::from_bits(0x3f49c896), f32::from_bits(0x3f4c1b39), f32::from_bits(0x3f4e5f1d),
    f32::from_bits(0x3f509410), f32::from_bits(0x3f52b9e9), f32::from_bits(0x3f54d086), f32::from_bits(0x3f56d7cd),
    f32::from_bits(0x3f58cfac), f32::from_bits(0x3f5ab819), f32::from_bits(0x3f5c9110), f32::from_bits(0x3f5e5a97),
    f32::from_bits(0x3f6014b7), f32::from_bits(0x3f61bf85), f32::from_bits(0x3f635b19), f32::from_bits(0x3f64e792),
    f32::from_bits(0x3f666516), f32::from_bits(0x3f67d3d0), f32::from_bits(0x3f6933f1), f32::from_bits(0x3f6a85af),
    f32::from_bits(0x3f6bc945), f32::from_bits(0x3f6cfef3), f32::from_bits(0x3f6e26fc), f32::from_bits(0x3f6f41a9),
    f32::from_bits(0x3f704f45), f32::from_bits(0x3f71501e), f32::from_bits(0x3f724486), f32::from_bits(0x3f732cd1),
    f32::from_bits(0x3f740955), f32::from_bits(0x3f74da6b), f32::from_bits(0x3f75a06d), f32::from_bits(0x3f765bb6),
    f32::from_bits(0x3f770ca1), f32::from_bits(0x3f77b38d), f32::from_bits(0x3f7850d5), f32::from_bits(0x3f78e4d9),
    f32::from_bits(0x3f796ff3), f32::from_bits(0x3f79f282), f32::from_bits(0x3f7a6ce2), f32::from_bits(0x3f7adf6e),
    f32::from_bits(0x3f7b4a80), f32::from_bits(0x3f7bae71), f32::from_bits(0x3f7c0b98), f32::from_bits(0x3f7c624b),
    f32::from_bits(0x3f7cb2df), f32::from_bits(0x3f7cfda5), f32::from_bits(0x3f7d42ed), f32::from_bits(0x3f7d8305),
    f32::from_bits(0x3f7dbe38), f32::from_bits(0x3f7df4d0), f32::from_bits(0x3f7e2713), f32::from_bits(0x3f7e5546),
    f32::from_bits(0x3f7e7faa), f32::from_bits(0x3f7ea67e), f32::from_bits(0x3f7ec9fe), f32::from_bits(0x3f7eea65),
    f32::from_bits(0x3f7f07ea), f32::from_bits(0x3f7f22c1), f32::from_bits(0x3f7f3b1c), f32::from_bits(0x3f7f512c),
    f32::from_bits(0x3f7f651c), f32::from_bits(0x3f7f7718), f32::from_bits(0x3f7f8748), f32::from_bits(0x3f7f95d2),
    f32::from_bits(0x3f7fa2d8), f32::from_bits(0x3f7fae7d), f32::from_bits(0x3f7fb8df), f32::from_bits(0x3f7fc21b),
    f32::from_bits(0x3f7fca4d), f32::from_bits(0x3f7fd18d), f32::from_bits(0x3f7fd7f4), f32::from_bits(0x3f7fdd96),
    f32::from_bits(0x3f7fe287), f32::from_bits(0x3f7fe6d9), f32::from_bits(0x3f7fea9e), f32::from_bits(0x3f7fede5),
    f32::from_bits(0x3f7ff0bb), f32::from_bits(0x3f7ff32e), f32::from_bits(0x3f7ff549), f32::from_bits(0x3f7ff716),
    f32::from_bits(0x3f7ff8a0), f32::from_bits(0x3f7ff9ee), f32::from_bits(0x3f7ffb08), f32::from_bits(0x3f7ffbf6),
    f32::from_bits(0x3f7ffcbc), f32::from_bits(0x3f7ffd62), f32::from_bits(0x3f7ffdea), f32::from_bits(0x3f7ffe5b),
    f32::from_bits(0x3f7ffeb6), f32::from_bits(0x3f7fff01), f32::from_bits(0x3f7fff3d), f32::from_bits(0x3f7fff6c),
    f32::from_bits(0x3f7fff92), f32::from_bits(0x3f7fffaf), f32::from_bits(0x3f7fffc5), f32::from_bits(0x3f7fffd7),
    f32::from_bits(0x3f7fffe4), f32::from_bits(0x3f7fffed), f32::from_bits(0x3f7ffff4), f32::from_bits(0x3f7ffff8),
    f32::from_bits(0x3f7ffffc), f32::from_bits(0x3f7ffffe), f32::from_bits(0x3f7fffff), f32::from_bits(0x3f800000),
];

/// 按 `std::fmin(v < -1.0f ? -1.0f : v, 1.0f)` 语义将采样钳位至 `[-1.0, 1.0]`。
#[inline]
pub fn clip_output_sample(value: f32) -> f32 {
    (if value < -1.0 { -1.0 } else { value }).min(1.0)
}

/// 单条启用的 `dmxd_process` 混音路由（零/零增益路由不修改输出并返回 `false`）。
pub fn mix_pcm_route(
    input_slot: usize,
    output_slot: usize,
    input: &[f32; 256],
    output: &mut [f32],
    current_gain: f32,
    previous_gain: f32,
    direct: bool,
    stride: usize,
) -> Result<bool> {
    if input_slot >= 6
        || output_slot >= 6
        || stride == 0
        || (output.len() as u64) < 255u64 * (stride as u64) + 1
    {
        return fail(ErrorKind::InvalidArgument, "eac3.transform", "output mixer route");
    }
    if current_gain == 0.0 && previous_gain == 0.0 {
        return Ok(false);
    }
    if direct {
        for i in 0..256 {
            output[i * stride] = clip_output_sample(input[i] + input[i]);
        }
        return Ok(true);
    }
    // 仅对 LFE -> L/C/R 应用额外 2 bit 增益提升（dnmixtabshift）。
    let lfe_boost = input_slot == 5 && output_slot < 3;
    let transition = current_gain != previous_gain;
    let start = current_gain * 0.5;
    let delta = previous_gain * 0.5 - start;
    for i in 0..256 {
        let destination = &mut output[i * stride];
        if transition {
            let windowed = delta * OUTPUT_MIXER_WINDOW[255 - i];
            let gain = start + windowed;
            let contribution = gain * input[i];
            if lfe_boost {
                let boosted = clip_output_sample(contribution * 8.0);
                let old = *destination * 0.5;
                let mixed = clip_output_sample(boosted + old);
                *destination = clip_output_sample(mixed + mixed);
            } else {
                let old = *destination * 0.25;
                *destination = clip_output_sample(clip_output_sample(contribution + old) * 4.0);
            }
        } else {
            let contribution = current_gain * input[i];
            let scaled = if lfe_boost {
                clip_output_sample(contribution * 4.0)
            } else {
                contribution
            };
            let old = *destination * 0.5;
            let mixed = clip_output_sample(scaled + old);
            *destination = clip_output_sample(mixed + mixed);
        }
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// coefficient_denormalization.hpp
// ---------------------------------------------------------------------------

/// 将指数与浮点尾数按增益去归一化并钳位到 `[-1, 1]`（`exmd_denorm` 0x388D74）。
pub fn denormalize_coefficients(
    start: usize,
    end: usize,
    exponents: &[i16],
    mantissas: &[f32],
    gain_mantissa: f32,
    gain_exponent: i16,
    scale_state: &mut i16,
    output: &mut [f32; 256],
) -> Result<()> {
    if (start & 1) != 0
        || end < start
        || end > 256
        || exponents.len() < end
        || mantissas.len() < end
    {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid coefficient denormalization range",
        );
    }
    let adjusted = (*scale_state as i32 + i32::from(gain_mantissa == 0.5) - gain_exponent as i32)
        as i16;
    *scale_state = (adjusted as i32).clamp(0, 3) as i16;
    for i in start..end {
        let shift = (exponents[i] as i32 - gain_exponent as i32).min(31);
        // 保留原生指数字段构造及其无符号回绕语义。
        let scale = f32::from_bits(0x3f80_0000u32.wrapping_sub((shift as u32).wrapping_shl(23)));
        let product = gain_mantissa * mantissas[i];
        let value = product * scale;
        output[i] = clip_output_sample(value);
    }
    output[end..].fill(0.0);
    Ok(())
}

// ---------------------------------------------------------------------------
// decoder_gain.hpp
// ---------------------------------------------------------------------------

/// `ddp_udc_int_drcd_setup`（0x39EF4C）线序控制参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderGainControl {
    pub mode: u16,
    pub suppress: u16,
    pub scale_percent: i16,
    pub cut_percent: i16,
    pub boost_percent: i16,
}

impl Default for DecoderGainControl {
    fn default() -> Self {
        Self {
            mode: 0,
            suppress: 0,
            scale_percent: 100,
            cut_percent: 0,
            boost_percent: 0,
        }
    }
}

/// 比特流头中的对白电平与压缩字元数据。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecoderGainMetadata {
    pub dialogue: i16,
    pub compression_present: i16,
    pub compression: i16,
}

/// BED 解码器增益（归一化尾数 + 指数）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DecoderGain {
    pub mantissa: f32,
    pub exponent: i16,
}

const DIALOGUE_EXPONENT: [i16; 32] = [
    0, -5, -4, -4, -4, -4, -4, -4, -3, -3, -3, -3, -3, -3, -2, -2, -2, -2, -2, -2, -1, -1, -1, -1,
    -1, -1, 0, 0, 0, 0, 0, 0,
];

const DIALOGUE_MANTISSA: [u32; 32] = [
    0x3f800000, 0x3f800000, 0x3f0facd6, 0x3f214518, 0x3f3504f3, 0x3f4b2ff5, 0x3f6411f0, 0x3f800000,
    0x3f0facd6, 0x3f214518, 0x3f3504f3, 0x3f4b2ff5, 0x3f6411f0, 0x3f800000, 0x3f0facd6, 0x3f214518,
    0x3f3504f3, 0x3f4b2ff5, 0x3f6411f0, 0x3f800000, 0x3f0facd6, 0x3f214518, 0x3f3504f3, 0x3f4b2ff5,
    0x3f6411f0, 0x3f800000, 0x3f0facd6, 0x3f214518, 0x3f3504f3, 0x3f4b2ff5, 0x3f6411f0, 0x3f800000,
];

#[inline]
fn gain_percent(value: i16) -> f32 {
    // 使用 MADD 加有符号右移取低 16 位，而非除以 100。
    let word = ((41943i32.wrapping_mul(value as i32).wrapping_add(128)) >> 8) as i16;
    (word as f32) * f32::from_bits(0x3800_0000)
}

/// 根据 DRC 控制字、对白归一化设置与有符号动态范围控制字计算块增益。
pub fn setup_decoder_gain(
    adjustment: bool,
    control: &DecoderGainControl,
    metadata: &DecoderGainMetadata,
    dynamic_range: i16,
) -> Result<DecoderGain> {
    if control.mode != 0 && (metadata.dialogue < 0 || metadata.dialogue >= 32) {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "E-AC-3 dialogue index out of range",
        );
    }
    const OFFSET: f32 = f32::from_bits(0x3dea_a800);
    const SCALE_2_NEG15: f32 = f32::from_bits(0x3800_0000);
    const SCALE_2_POS31: f32 = f32::from_bits(0x4f00_0000);
    const NEG_SCALE_2_POS31: f32 = f32::from_bits(0xcf00_0000);
    const SCALE_2_NEG31: f32 = f32::from_bits(0x3000_0000);

    let mut value = 0.0f32;
    if control.suppress == 0 {
        let half = (dynamic_range as f32) * SCALE_2_NEG15 * 0.5;
        if control.mode >= 3 && control.mode <= 7 {
            if metadata.compression_present != 0 {
                let src = if metadata.compression != 0 {
                    metadata.compression
                } else {
                    dynamic_range
                };
                value = (src as f32) * SCALE_2_NEG15 * 0.5 + OFFSET;
            } else {
                value = half - if adjustment { OFFSET } else { 0.0 };
            }
        } else if control.mode <= 2 {
            value = half;
            if !(control.mode == 2 && dynamic_range <= 0 && adjustment) {
                let pct = if dynamic_range > 0 {
                    control.boost_percent
                } else {
                    control.cut_percent
                };
                let product = value * gain_percent(pct);
                value = product + product;
            }
            if control.mode < 2 && adjustment {
                value -= OFFSET;
            }
        }
    }
    let fixed: i32 = if value >= 1.0 {
        i32::MAX
    } else {
        cpp_max(value * SCALE_2_POS31, NEG_SCALE_2_POS31).round_ties_even() as i32
    };
    let fraction = (((fixed as u32) >> 7) & 0x000f_ffff) << 10;
    let mut mantissa = ((fraction | 0x4000_0000) as f32) * SCALE_2_NEG31;
    let mut exponent = (fixed >> 27) + 1;
    if control.mode != 0 {
        let dlg = metadata.dialogue as usize;
        exponent += DIALOGUE_EXPONENT[dlg] as i32;
        mantissa *= f32::from_bits(DIALOGUE_MANTISSA[dlg]);
    }
    let product = mantissa * gain_percent(control.scale_percent);
    mantissa = product + product;
    let bits = mantissa.to_bits();
    let magnitude = if (bits << 1) == 0 {
        -127
    } else {
        (((bits >> 23) & 255) as i32) - 126
    };
    let shift = if magnitude > 0 { 0 } else { (-magnitude).min(60) };
    Ok(DecoderGain {
        mantissa: mantissa * f32::from_bits(0x3f80_0000u32.wrapping_add((shift as u32) << 23)),
        exponent: (exponent - shift) as i16,
    })
}

// ---------------------------------------------------------------------------
// decoder_gain_policy.hpp
// ---------------------------------------------------------------------------

/// E-AC-3 DRC 压缩模式枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum CompressionMode {
    Custom0 = 0,
    Custom1 = 1,
    Line = 2,
    Rf = 3,
    PortableL8 = 4,
    PortableL11 = 5,
    PortableL14 = 6,
    PortableTest = 7,
}

/// 解码器 DRC 策略包装（对应 `ACDDPAtmosDecoder::SetDialogueNormalizationStatus`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecoderGainPolicy {
    pub control: DecoderGainControl,
}

impl DecoderGainPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// 切换对白归一化与 RF 模式偏好（仅启用 RF 时覆盖 cut/boost 为 100）。
    pub fn set_dialogue_normalization(&mut self, enabled: bool, rf_preference: bool) {
        if enabled {
            self.control.mode = CompressionMode::Line as u16;
        } else if rf_preference {
            self.control.mode = CompressionMode::Rf as u16;
            self.control.cut_percent = 100;
            self.control.boost_percent = 100;
        } else {
            self.control.mode = CompressionMode::Custom0 as u16;
        }
    }
}

// ---------------------------------------------------------------------------
// target_level_gain.hpp
// ---------------------------------------------------------------------------

/// 目标输出响度预设档位（`pptl`/`ptlc`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TargetLevelMode {
    Off = 0,
    Minus31 = 1,
    Minus23 = 2,
    Minus20 = 3,
}

/// 解码器后级线性目标响度增益（对应 `ACDDPAtmosDecoder::UpdateLinearGain`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetLevelGain {
    pub enabled: bool,
    pub target_db: f32,
    pub linear: f32,
}

impl Default for TargetLevelGain {
    fn default() -> Self {
        Self {
            enabled: false,
            target_db: -31.0,
            linear: 1.0,
        }
    }
}

impl TargetLevelGain {
    pub fn new() -> Self {
        Self::default()
    }

    /// 根据当前 DRC 控制字刷新线性增益（禁用状态保留缓存值）。
    pub fn update(&mut self, control: &DecoderGainControl) {
        if !self.enabled {
            return;
        }
        let rf = control.mode >= 3 && control.mode <= 7 && control.suppress != 1;
        let shifted = self.target_db + if rf { 20.0 } else { 31.0 };
        self.linear = exp2_float(shifted / 6.02);
    }

    /// 以 dB 值设定目标响度（常规范围 `[-31, -20]`，私有属性允许至 `-9`）。
    pub fn set_level(
        &mut self,
        db: f32,
        control: &DecoderGainControl,
        private_property: bool,
    ) -> Result<()> {
        let max_db = if private_property { -9.0 } else { -20.0 };
        if !db.is_finite() || db < -31.0 || db > max_db {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "target level outside property range",
            );
        }
        self.target_db = db;
        self.enabled = true;
        self.update(control);
        Ok(())
    }

    /// 设定目标响度预设模式并更新线性增益。
    pub fn set_mode(&mut self, mode: TargetLevelMode, control: &DecoderGainControl) {
        self.enabled = mode != TargetLevelMode::Off;
        if self.enabled {
            self.target_db = match mode {
                TargetLevelMode::Minus31 => -31.0,
                TargetLevelMode::Minus23 => -23.0,
                TargetLevelMode::Minus20 => -20.0,
                TargetLevelMode::Off => unreachable!(),
            };
        }
        self.update(control);
    }

    /// 对输出 PCM 原地乘以线性增益（不做钳位，独立于 BED 与 JOC 下混输入）。
    pub fn apply(&self, pcm: &mut [f32]) {
        if self.enabled && self.linear != 1.0 {
            for value in pcm {
                *value *= self.linear;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// substream_gain.hpp
// ---------------------------------------------------------------------------

/// 单个子流的增益元数据及 6 块打包控制字（低 16 位 `dynrnge`，高 16 位有符号 DRC 值）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubstreamGainInput {
    pub metadata: DecoderGainMetadata,
    pub controls: [u32; 6],
}

/// 独立子流与依赖子流共享的 DRC 归属与控制字。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SharedSubstreamGain {
    pub dependent_owns_gain: bool,
    pub metadata: DecoderGainMetadata,
    pub controls: [u32; 6],
}

/// 在配对子流间仲裁 DRC 归属（对白电平始终取独立子流，若依赖流带压缩字且未禁用则接管）。
pub fn select_substream_gain(
    independent: &SubstreamGainInput,
    dependent: &SubstreamGainInput,
    disable_dependent_compression: bool,
) -> SharedSubstreamGain {
    let from_dependent =
        !disable_dependent_compression && dependent.metadata.compression_present != 0;
    let selected = if from_dependent { dependent } else { independent };
    let mut metadata = selected.metadata;
    metadata.dialogue = independent.metadata.dialogue;
    SharedSubstreamGain {
        dependent_owns_gain: from_dependent,
        metadata,
        controls: selected.controls,
    }
}

// ---------------------------------------------------------------------------
// substream_routing.hpp
// ---------------------------------------------------------------------------

/// 原生 `ddp_udc_int_valid_chan_configs`（0x85A628）中的一条声道配置项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelConfiguration {
    pub independent_mode: i32,
    pub dependent_map: u16,
    pub replacement_slot: i32,
}

/// 29 组有效声道配置表（前 8 项对应标准 `acmod`，其余附加依赖子流映射）。
pub const CHANNEL_CONFIGURATIONS: [ChannelConfiguration; 29] = [
    ChannelConfiguration { independent_mode: 0, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 1, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 2, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 3, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 4, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 5, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 3, dependent_map: 0x4008, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0x1880, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1880, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x4008, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 3, dependent_map: 0xe400, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0xa020, replacement_slot: 1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0xa010, replacement_slot: 1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0x1840, replacement_slot: 1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0x1a00, replacement_slot: 1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0xe400, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0xa020, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0xa010, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1840, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1a00, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x5888, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0x1900, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1900, replacement_slot: 7 },
    ChannelConfiguration { independent_mode: 6, dependent_map: 0x1980, replacement_slot: 1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x5908, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1980, replacement_slot: -1 },
    ChannelConfiguration { independent_mode: 7, dependent_map: 0x1804, replacement_slot: -1 },
];

/// 比特流声道槽位到共享 PCM 输出平面的默认映射。
pub const BITSTREAM_SLOT_TO_OUTPUT: [i32; 8] = [0, 2, 1, 4, 5, 3, 6, 7];

pub const PAIRED_CHANNEL_MAP_BITS: u16 = 0x0674;
pub const EXTENDED_CHANNEL_MAP_BITS: u16 = 0x07fe;
pub const EXTENDED_FULL_RANGE_MAP_BITS: u16 = 0x07fc;

/// 统计 16 位 `chanmap` 掩码表示的总声道数（成对位按 2 计）。
pub fn channel_map_count(map: u16) -> u32 {
    let mut count = 0u32;
    let mut bit = 1u32;
    while bit <= 0x8000 {
        if (map as u32 & bit) != 0 {
            count += if (bit & PAIRED_CHANNEL_MAP_BITS as u32) != 0 { 2 } else { 1 };
        }
        bit <<= 1;
    }
    count
}

/// 独立子流与依赖子流到共享 PCM/重叠缓冲输出平面的绑定关系（`-1` 表示未绑定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubstreamRouting {
    pub independent: [i32; 6],
    pub dependent: [i32; 6],
    pub extended_channels: i32,
    pub replacement_slot: i32,
    pub dependent_disposition: i32,
}

impl Default for SubstreamRouting {
    fn default() -> Self {
        Self {
            independent: [0, 2, 1, 4, 5, 3],
            dependent: [-1; 6],
            extended_channels: 0,
            replacement_slot: -1,
            dependent_disposition: 0,
        }
    }
}

/// 对应 `mapdecbufs`（0x38FCF0）的无指针子流声道路由计算。
///
/// 当依赖子流配置被拒绝时，保留独立子流的默认映射并返回 `dependent_disposition == 0`。
pub fn map_substream_channels(
    split_surround: bool,
    output_configuration: i32,
    output_lfe: bool,
    dependent_eligible: bool,
    independent_mode: u32,
    independent_lfe: bool,
    dependent_mode: u32,
    dependent_lfe: bool,
    dependent_map: u16,
) -> Result<SubstreamRouting> {
    if independent_mode > 7
        || dependent_mode > 7
        || !(-1..29).contains(&output_configuration)
    {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "E-AC-3 substream routing configuration",
        );
    }
    let mut result = SubstreamRouting::default();
    if !dependent_eligible || (0..8).contains(&output_configuration) {
        return Ok(result);
    }
    let reject = |mut r: SubstreamRouting| -> Result<SubstreamRouting> {
        r.extended_channels = 0;
        r.dependent_disposition = 0;
        Ok(r)
    };
    let extended = channel_map_count(dependent_map & EXTENDED_FULL_RANGE_MAP_BITS);
    result.extended_channels = extended as i32;
    const CHANNELS: [u32; 8] = [2, 1, 2, 3, 3, 4, 4, 5];
    if extended > 3
        || channel_map_count(dependent_map)
            != CHANNELS[dependent_mode as usize] + u32::from(dependent_lfe)
        || (dependent_map & 3) == 2
        || (!independent_lfe && (dependent_map & 1) != 0)
    {
        return reject(result);
    }
    if (dependent_map & 0xfffe) == 2 {
        result.replacement_slot = 6;
    } else if (dependent_map & EXTENDED_CHANNEL_MAP_BITS) != 0 {
        let mut found = false;
        for config in &CHANNEL_CONFIGURATIONS[8..] {
            if config.independent_mode == independent_mode as i32
                && config.dependent_map == (dependent_map & 0xfffc)
            {
                if (dependent_map & 2) != 0 {
                    result.replacement_slot = config.replacement_slot;
                }
                found = true;
                break;
            }
        }
        if !found || ((dependent_map & 2) != 0 && result.replacement_slot == -1) {
            return reject(result);
        }
    }
    if output_configuration == -1 {
        result.dependent_disposition = 2;
    } else {
        let selected = CHANNEL_CONFIGURATIONS[output_configuration as usize].dependent_map;
        let common = channel_map_count(dependent_map & selected & EXTENDED_FULL_RANGE_MAP_BITS)
            + u32::from((dependent_map & 0x8) != 0 && (selected & 0x10) != 0)
            + u32::from((dependent_map & 0x100) != 0 && (selected & 0x200) != 0)
            + u32::from((dependent_map & 0x80) != 0 && (selected & 0x4) != 0);
        if common == 2 || (common == 1 && extended == 1) {
            result.dependent_disposition = 2;
        } else if common == 1 && extended == 2 {
            result.dependent_disposition = 1;
        } else {
            return reject(result);
        }
    }
    let mut channel = 0usize;
    let mut extra = 0usize;
    let bind = |res: &mut SubstreamRouting, ordinal: usize, output: i32| -> Result<()> {
        if ordinal >= 6 || !(0..8).contains(&output) {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "E-AC-3 dependent channel extent",
            );
        }
        let slot = OUTPUT_CHANNEL_MAP[dependent_mode as usize][ordinal];
        if slot < 0 {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "E-AC-3 dependent channel slot",
            );
        }
        res.dependent[slot as usize] = output;
        Ok(())
    };
    for bit_index in 0..14usize {
        let bit = 0x8000u16 >> bit_index;
        if (dependent_map & bit) == 0 {
            continue;
        }
        if (bit & 0xf801) != 0 {
            result.independent[bit_index] = -1;
            bind(&mut result, channel, BITSTREAM_SLOT_TO_OUTPUT[bit_index])?;
            channel += 1;
        } else {
            bind(&mut result, channel, (6 + extra) as i32)?;
            channel += 1;
            extra += 1;
            if (bit & PAIRED_CHANNEL_MAP_BITS) != 0 {
                bind(&mut result, channel, (6 + extra) as i32)?;
                channel += 1;
                extra += 1;
            }
        }
    }
    let preserve_layout = !split_surround && output_configuration == -1;
    if preserve_layout && (dependent_map & 2) != 0 {
        let repl_out = BITSTREAM_SLOT_TO_OUTPUT[result.replacement_slot as usize];
        bind(&mut result, channel, repl_out)?;
        channel += 1;
        if result.replacement_slot <= 5 {
            result.independent[result.replacement_slot as usize] = -1;
        } else {
            result.extended_channels += 1;
        }
    } else {
        result.replacement_slot = -1;
        if split_surround && (dependent_map & 0xfffc) == 0x1900 {
            let slot = if dependent_mode == 7 {
                3
            } else if dependent_mode == 6 {
                1
            } else {
                OUTPUT_CHANNEL_MAP[dependent_mode as usize]
                    [(CHANNELS[dependent_mode as usize] - 1) as usize]
                    + 1
            };
            if !(0..6).contains(&slot) || extra + 6 >= 8 {
                return fail(
                    ErrorKind::InvalidArgument,
                    "eac3.transform",
                    "E-AC-3 split surround extent",
                );
            }
            result.dependent[slot as usize] = (extra + 6) as i32;
            result.extended_channels += 1;
        }
    }
    if output_lfe && (dependent_map & 1) != 0 && ((dependent_map & 2) == 0 || preserve_layout) {
        result.independent[5] = -1;
        if dependent_lfe {
            result.dependent[5] = 3;
        } else {
            bind(&mut result, channel, 3)?;
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// transform_layout.hpp
// ---------------------------------------------------------------------------

/// `bed_decfrm` 的 DCT-IV 输入重排（缓冲区不可重叠）。
pub fn prepare_dct_input(input: &[f32; 256], output: &mut [f32; 256], short_blocks: bool) {
    if short_blocks {
        for i in 0..64 {
            output[2 * i] = input[254 - 4 * i];
            output[2 * i + 1] = -input[252 - 4 * i];
            output[128 + 2 * i] = input[255 - 4 * i];
            output[129 + 2 * i] = -input[253 - 4 * i];
        }
    } else {
        for i in 0..128 {
            output[2 * i] = input[255 - 2 * i];
            output[2 * i + 1] = -input[254 - 2 * i];
        }
    }
}

/// `bed_decfrm` 的 DCT-IV 输出逆重排与可选钳位（原生钳位条件为 `scale_state < 2`）。
pub fn restore_dct_output(
    input: &[f32; 256],
    output: &mut [f32; 256],
    short_blocks: bool,
    clipped: bool,
) {
    let clip = |x: f32| if clipped { clip_output_sample(x) } else { x };
    if short_blocks {
        for i in 0..64 {
            output[i] = clip(input[2 * i]);
            output[255 - i] = clip(input[2 * i + 1]);
            output[64 + i] = clip(input[128 + 2 * i]);
            output[191 - i] = clip(input[129 + 2 * i]);
        }
    } else {
        for i in 0..128 {
            output[i] = clip(input[2 * i]);
            output[255 - i] = clip(input[2 * i + 1]);
        }
    }
}

// ---------------------------------------------------------------------------
// transform_coefficients.hpp + fft_coefficients.hpp
// ---------------------------------------------------------------------------

// 原生 ARM64 初始化 + libsystem_m sincos 生成的固定位级旋转因子。
const FFT_MIDDLE_64: [u32; 24] = [
    1065353216, 0, 1065353216, 0, 1065353216, 0, 1060439283, 1065353216,
    613232946, 1516770484, 3212836864, 3212836864, 1064076126, 1054086093, 1060439283, 1065353216,
    1054086093, 1075479162, 1053028117, 1075479162, 3207922931, 3212836864, 3222962810, 1054086093,
];

const FFT_FINAL_64: [u32; 96] = [
    1065353216, 1065272429, 1065030846, 1064630795, 0, 1036629468, 1045147567, 1050366018,
    1065353216, 1065030846, 1064076126, 1062525745, 0, 1045147567, 1054086093, 1059786177,
    1065353216, 1064708477, 1062799037, 1059698275, 0, 1050366018, 1059786177, 1067186156,
    1064076126, 1063372184, 1062525745, 1061544963, 1054086093, 1057543609, 1059786177, 1062344705,
    1060439283, 1057896922, 1053028117, 1044891074, 1065353216, 1069519047, 1075479162, 1084284919,
    1054086093, 1038327197, 3195028395, 3206290719, 1075479162, 1092776803, 3231768567, 3220142238,
    1060439283, 1059219353, 1057896922, 1056004842, 1065353216, 1067186156, 1069519047, 1072658590,
    613232946, 3192374722, 3200511765, 3205380570, 1516770484, 3231768567, 3222962810, 3217002695,
    3212836864, 3216109936, 3219257227, 3221691629, 3212836864, 3205027257, 3192631215, 1036629468,
    1053028117, 1049927729, 1044891074, 1036565814, 1075479162, 1079179983, 1084284919, 1092776803,
    3207922931, 3210009393, 3211559774, 3212514494, 3212836864, 3207269825, 3201569741, 3192631215,
    3222962810, 3224006041, 3224781231, 3225258591, 1054086093, 1062344705, 1069519047, 1079179983,
];

const FFT_MIDDLE_128: [u32; 48] = [
    1065353216, 0, 1065353216, 0, 1065353216, 0, 1060439283, 1065353216,
    613232946, 1516770484, 3212836864, 3212836864, 1064076126, 1054086093, 1060439283, 1065353216,
    1054086093, 1075479162, 1053028117, 1075479162, 3207922931, 3212836864, 3222962810, 1054086093,
    1065030846, 1045147567, 1064076126, 1054086093, 1062799037, 1059786177, 1057896922, 1069519047,
    3200511765, 3222962810, 3219257227, 3192631215, 1062525745, 1059786177, 1053028117, 1075479162,
    3195028395, 3231768567, 1044891074, 1084284919, 3211559774, 3201569741, 3224781231, 1069519047,
];

const FFT_FINAL_128: [u32; 192] = [
    1065353216, 1065333007, 1065272429, 1065171628, 0, 1028208956, 1036629468, 1041753444,
    1065353216, 1065272429, 1065030846, 1064630795, 0, 1036629468, 1045147567, 1050366018,
    1065353216, 1065191642, 1064708477, 1063908373, 0, 1041753444, 1050366018, 1056057456,
    1065030846, 1064850424, 1064630795, 1064372488, 1045147567, 1048592340, 1050366018, 1052193360,
    1064076126, 1063372184, 1062525745, 1061544963, 1054086093, 1057543609, 1059786177, 1062344705,
    1062799037, 1061391151, 1059698275, 1057736711, 1059786177, 1063781982, 1067186156, 1070960155,
    1060439283, 1059842890, 1059219353, 1058570176, 1065353216, 1066220011, 1067186156, 1068275337,
    613232946, 3184049462, 3192374722, 3197411377, 1516770484, 3240260451, 3231768567, 3226663631,
    3212836864, 3214481319, 3216109936, 3217707033, 3212836864, 3208502479, 3205027257, 3199677008,
    1057896922, 1057201213, 1056004842, 1054533760, 1069519047, 1070960155, 1072658590, 1074221327,
    3200511765, 3203488490, 3205380570, 3206703001, 3222962810, 3220142238, 3217002695, 3214669804,
    3219257227, 3220745589, 3221691629, 3222352845, 3192631215, 3175692604, 1036629468, 1048592340,
    1064076126, 1063742424, 1063372184, 1062966298, 1054086093, 1056057456, 1057543609, 1058631876,
    1060439283, 1059219353, 1057896922, 1056004842, 1065353216, 1067186156, 1069519047, 1072658590,
    1054086093, 1049206373, 1038327197, 3177861476, 1075479162, 1082097816, 1092776803, 3248674815,
    1062525745, 1062051586, 1061544963, 1061007097, 1059786177, 1061018831, 1062344705, 1063781982,
    1053028117, 1049927729, 1044891074, 1036565814, 1075479162, 1079179983, 1084284919, 1092776803,
    3195028395, 3201744797, 3206290719, 3209547955, 3231768567, 3224559158, 3220142238, 3215758985,
    1053028117, 1051491540, 1049927729, 1048104908, 1075479162, 1077075510, 1079179983, 1082097816,
    3207922931, 3209028611, 3210009393, 3210855832, 3212836864, 3209828353, 3207269825, 3205027257,
    3222962810, 3223515650, 3224006041, 3224429260, 1054086093, 1058631876, 1062344705, 1066220011,
    1044891074, 1041645699, 1036565814, 1028193072, 1084284919, 1087879674, 1092776803, 1101191167,
    3211559774, 3212114443, 3212514494, 3212756077, 3201569741, 3197849666, 3192631215, 3184113116,
    3224781231, 3225058565, 3225258591, 3225379383, 1069519047, 1074221327, 1079179983, 1087879674,
];

const DCT_ROTATION_128: [u32; 128] = [
    1065353137, 1065346821, 1065330403, 1065303892, 1065267305, 1065220664, 1065163997, 1065097338,
    1065020727, 1064934211, 1064837841, 1064731675, 1064615778, 1064490219, 1064355073, 1064210424,
    1064056356, 1063892964, 1063720345, 1063538604, 1063347850, 1063148198, 1062939769, 1062722687,
    1062497083, 1062263095, 1062020861, 1061770529, 1061512249, 1061246177, 1060972472, 1060691301,
    1060402831, 1060107238, 1059804699, 1059495395, 1059179515, 1058857247, 1058528786, 1058194330,
    1057854081, 1057508242, 1057157023, 1056636663, 1055913979, 1055181822, 1054440633, 1053690858,
    1052932949, 1052167363, 1051394561, 1050615007, 1049829173, 1049037530, 1047905114, 1046301466,
    1044689081, 1043068932, 1041441994, 1039431104, 1036155961, 1032873140, 1027370453, 1018161769,
    994643910, 1021454970, 1029015566, 1033694457, 1036975543, 1040217925, 1041849312, 1043474644,
    1045092943, 1046703235, 1048304548, 1049235959, 1050026194, 1050810503, 1051588412, 1052359454,
    1053123164, 1053879082, 1054626753, 1055365725, 1056095555, 1056815803, 1057245321, 1057595214,
    1057939675, 1058278495, 1058611471, 1058938402, 1059259091, 1059573345, 1059880975, 1060181794,
    1060475623, 1060762284, 1061041605, 1061313417, 1061577556, 1061833863, 1062082185, 1062322370,
    1062554276, 1062777761, 1062992692, 1063198939, 1063396378, 1063584889, 1063764359, 1063934681,
    1064095751, 1064247472, 1064389754, 1064522510, 1064645661, 1064759131, 1064862854, 1064956766,
    1065040811, 1065114938, 1065179102, 1065233266, 1065277396, 1065311465, 1065335454, 1065349347,
];

const DCT_ROTATION_256: [u32; 256] = [
    1065353196, 1065351617, 1065347512, 1065340881, 1065331725, 1065320045, 1065305844, 1065289124,
    1065269887, 1065248136, 1065223874, 1065197104, 1065167832, 1065136061, 1065101797, 1065065043,
    1065025806, 1064984092, 1064939907, 1064893258, 1064844151, 1064792595, 1064738596, 1064682163,
    1064623305, 1064562030, 1064498348, 1064432268, 1064363799, 1064292954, 1064219741, 1064144173,
    1064066260, 1063986014, 1063903447, 1063818572, 1063731402, 1063641950, 1063550228, 1063456252,
    1063360034, 1063261590, 1063160935, 1063058083, 1062953050, 1062845852, 1062736505, 1062625026,
    1062511431, 1062395737, 1062277962, 1062158123, 1062036240, 1061912329, 1061786409, 1061658500,
    1061528621, 1061396792, 1061263031, 1061127360, 1060989799, 1060850369, 1060709089, 1060565983,
    1060421071, 1060274375, 1060125918, 1059975721, 1059823807, 1059670200, 1059514922, 1059357996,
    1059199447, 1059039297, 1058877572, 1058714296, 1058549493, 1058383188, 1058215406, 1058046172,
    1057875512, 1057703452, 1057530017, 1057355234, 1057179128, 1057001727, 1056681506, 1056321683,
    1055959429, 1055594800, 1055227851, 1054858637, 1054487213, 1054113636, 1053737962, 1053360247,
    1052980548, 1052598923, 1052215428, 1051830123, 1051443063, 1051054309, 1050663918, 1050271950,
    1049878463, 1049483516, 1049087169, 1048689482, 1048005030, 1047204655, 1046401960, 1045597065,
    1044790093, 1043981164, 1043170401, 1042357925, 1041543858, 1040728325, 1039635500, 1037999300,
    1036360902, 1034720555, 1033078503, 1031071209, 1027781777, 1024490424, 1018985115, 1009773826,
    986255317, 1013067775, 1020631718, 1025313416, 1028604335, 1031845996, 1033489162, 1035130811,
    1036770694, 1038408566, 1040044178, 1040932339, 1041747517, 1042561197, 1043373257, 1044183573,
    1044992024, 1045798488, 1046602844, 1047404971, 1048204747, 1048789026, 1049186384, 1049582386,
    1049976973, 1050370087, 1050761666, 1051151653, 1051539989, 1051926616, 1052311474, 1052694507,
    1053075656, 1053454864, 1053832074, 1054207229, 1054580273, 1054951150, 1055319803, 1055686177,
    1056050217, 1056411868, 1056771076, 1057046197, 1057223277, 1057399054, 1057573503, 1057746597,
    1057918309, 1058088615, 1058257488, 1058424903, 1058590835, 1058755259, 1058918150, 1059079483,
    1059239235, 1059397380, 1059553896, 1059708759, 1059861945, 1060013432, 1060163196, 1060311215,
    1060457467, 1060601930, 1060744581, 1060885400, 1061024366, 1061161456, 1061296651, 1061429931,
    1061561275, 1061690663, 1061818076, 1061943495, 1062066901, 1062188276, 1062307600, 1062424856,
    1062540027, 1062653095, 1062764043, 1062872854, 1062979512, 1063084001, 1063186305, 1063286409,
    1063384298, 1063479957, 1063573371, 1063664526, 1063753409, 1063840007, 1063924306, 1064006293,
    1064085957, 1064163285, 1064238266, 1064310887, 1064381140, 1064449012, 1064514494, 1064577575,
    1064638247, 1064696499, 1064752324, 1064805713, 1064856658, 1064905151, 1064951185, 1064994753,
    1065035848, 1065074464, 1065110596, 1065144238, 1065175385, 1065204032, 1065230174, 1065253809,
    1065274932, 1065293540, 1065309631, 1065323202, 1065334250, 1065342775, 1065348775, 1065352249,
];

/// 64/128 点复数 FFT 的中级与末级系数表。
#[derive(Clone, Copy, Debug)]
pub struct FftCoefficients {
    pub count: usize,
    pub middle: [f32; 48],
    pub final_stage: [f32; 192],
}

/// 生成 64 点或 128 点 FFT 所需的固定位级系数。
pub fn make_fft_coefficients(n: usize) -> Result<FftCoefficients> {
    if n != 64 && n != 128 {
        return fail(ErrorKind::InvalidArgument, "eac3.transform", "invalid FFT coefficient length");
    }
    let mut result = FftCoefficients {
        count: n,
        middle: [0.0; 48],
        final_stage: [0.0; 192],
    };
    let mid_src: &[u32] = if n == 64 { &FFT_MIDDLE_64 } else { &FFT_MIDDLE_128 };
    let fin_src: &[u32] = if n == 64 { &FFT_FINAL_64 } else { &FFT_FINAL_128 };
    for i in 0..(n * 3 / 8) {
        result.middle[i] = f32::from_bits(mid_src[i]);
    }
    for i in 0..(n * 3 / 2) {
        result.final_stage[i] = f32::from_bits(fin_src[i]);
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// dct_prerotation.hpp
// ---------------------------------------------------------------------------

/// vDSP 异地 DCT-IV 前旋转（`sub_190429144`，`twiddles` 为前 N/2 余弦 + 后 N/2 正弦）。
pub fn pre_rotate_dct(input: &[f32], twiddles: &[f32], output: &mut [f32]) -> Result<()> {
    let n = input.len();
    let half = n / 2;
    if (n != 128 && n != 256) || twiddles.len() != n || output.len() != n {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid DCT pre-rotation dimensions",
        );
    }
    for i in 0..half {
        let real = input[2 * i];
        let imag = input[n - 1 - 2 * i];
        let cosine = twiddles[i];
        let sine = twiddles[half + i];
        let imag_product = imag * sine;
        let real_product = real * (-sine);
        output[i] = cosine.mul_add(real, imag_product);
        output[half + i] = cosine.mul_add(imag, real_product);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// fft_initial_stage.hpp
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct FftComplex {
    real: f32,
    imag: f32,
}

#[inline]
fn initial_radix_four(x: [FftComplex; 4]) -> [FftComplex; 4] {
    let ra = x[0].real + x[2].real;
    let rb = x[1].real + x[3].real;
    let rd = x[0].real - x[2].real;
    let re = x[1].real - x[3].real;
    let ia = x[0].imag + x[2].imag;
    let ib = x[1].imag + x[3].imag;
    let id = x[0].imag - x[2].imag;
    let ie = x[1].imag - x[3].imag;
    [
        FftComplex { real: ra + rb, imag: ia + ib },
        FftComplex { real: ra - rb, imag: ia - ib },
        FftComplex { real: rd - ie, imag: id + re },
        FftComplex { real: rd + ie, imag: id - re },
    ]
}

#[inline]
fn initial_fft_butterfly(radix: usize, x: [FftComplex; 8]) -> [FftComplex; 8] {
    // 0x1.6a09e6p-1f = 1 / sqrt(2)
    const INV_SQRT_2: f32 = f32::from_bits(0x3f35_04f3);
    let mut y = [FftComplex::default(); 8];
    if radix == 4 {
        let a = initial_radix_four([x[0], x[1], x[2], x[3]]);
        y[..4].copy_from_slice(&a);
    } else {
        let even = initial_radix_four([x[0], x[2], x[4], x[6]]);
        let odd = initial_radix_four([x[1], x[3], x[5], x[7]]);
        y[0] = FftComplex { real: even[0].real + odd[0].real, imag: even[0].imag + odd[0].imag };
        y[1] = FftComplex { real: even[0].real - odd[0].real, imag: even[0].imag - odd[0].imag };
        y[2] = FftComplex { real: even[1].real - odd[1].imag, imag: even[1].imag + odd[1].real };
        y[3] = FftComplex { real: even[1].real + odd[1].imag, imag: even[1].imag - odd[1].real };
        let r1 = (odd[2].real - odd[2].imag) * INV_SQRT_2;
        let i1 = (odd[2].real + odd[2].imag) * INV_SQRT_2;
        let r3 = (odd[3].real + odd[3].imag) * INV_SQRT_2;
        let i3 = (odd[3].real - odd[3].imag) * INV_SQRT_2;
        y[4] = FftComplex { real: even[2].real + r1, imag: even[2].imag + i1 };
        y[5] = FftComplex { real: even[2].real - r1, imag: even[2].imag - i1 };
        y[6] = FftComplex { real: even[3].real - r3, imag: even[3].imag + i3 };
        y[7] = FftComplex { real: even[3].real + r3, imag: even[3].imag - i3 };
    }
    y
}

/// 64/128 点复数 FFT 初级基-4/基-8 蝶形（异地版本，对应 `sub_19042F9B0` / `sub_190433B40`）。
pub fn initial_fft_stage(
    real: &[f32],
    imag: &[f32],
    out_real: &mut [f32],
    out_imag: &mut [f32],
) -> Result<()> {
    let n = real.len();
    if (n != 64 && n != 128) || imag.len() != n || out_real.len() != n || out_imag.len() != n {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid initial FFT dimensions",
        );
    }
    let radix = if n == 64 { 4 } else { 8 };
    let stride = n / radix;
    for i in 0..stride {
        let mut x = [FftComplex::default(); 8];
        for j in 0..radix {
            x[j] = FftComplex {
                real: real[i + j * stride],
                imag: imag[i + j * stride],
            };
        }
        let y = initial_fft_butterfly(radix, x);
        for j in 0..radix {
            out_real[i + j * stride] = y[j].real;
            out_imag[i + j * stride] = y[j].imag;
        }
    }
    Ok(())
}

/// 64/128 点复数 FFT 初级基-4/基-8 蝶形（原地版本）。
pub fn initial_fft_stage_in_place(real: &mut [f32], imag: &mut [f32]) -> Result<()> {
    let n = real.len();
    if (n != 64 && n != 128) || imag.len() != n {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid initial FFT dimensions",
        );
    }
    let radix = if n == 64 { 4 } else { 8 };
    let stride = n / radix;
    for i in 0..stride {
        let mut x = [FftComplex::default(); 8];
        for j in 0..radix {
            x[j] = FftComplex {
                real: real[i + j * stride],
                imag: imag[i + j * stride],
            };
        }
        let y = initial_fft_butterfly(radix, x);
        for j in 0..radix {
            real[i + j * stride] = y[j].real;
            imag[i + j * stride] = y[j].imag;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// fft_middle_stage.hpp
// ---------------------------------------------------------------------------

/// 64/128 点复数 FFT 步长 4 的中间级蝶形（`sub_190426190`）。
pub fn middle_fft_stage(real: &mut [f32], imag: &mut [f32], coefficients: &[f32]) -> Result<()> {
    let n = real.len();
    if (n != 64 && n != 128) || imag.len() != n || coefficients.len() != n * 3 / 8 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid middle FFT dimensions",
        );
    }
    for group in 0..(n / 16) {
        for lane in 0..4 {
            let base = 16 * group + lane;
            let mut x = [FftComplex::default(); 4];
            for j in 0..4 {
                x[j] = FftComplex {
                    real: real[base + 4 * j],
                    imag: imag[base + 4 * j],
                };
            }
            let y = if group == 0 {
                initial_radix_four(x)
            } else if group == 1 {
                let c = coefficients[6];
                let a = x[3].real + x[3].imag;
                let b = x[3].imag - x[3].real;
                let d = x[1].imag + x[1].real;
                let e = x[1].real - x[1].imag;
                let f = x[0].real - x[2].imag;
                let g = x[0].real + x[2].imag;
                let h = e - a;
                let j = e + a;
                let k = d - b;
                let l = d + b;
                let m = x[0].imag + x[2].real;
                let p = x[0].imag - x[2].real;
                [
                    FftComplex { real: h.mul_add(c, f), imag: k.mul_add(c, m) },
                    FftComplex { real: (-h).mul_add(c, f), imag: (-k).mul_add(c, m) },
                    FftComplex { real: (-l).mul_add(c, g), imag: j.mul_add(c, p) },
                    FftComplex { real: l.mul_add(c, g), imag: (-j).mul_add(c, p) },
                ]
            } else {
                let c = &coefficients[group * 6..group * 6 + 6];
                let r1 = (-x[1].imag).mul_add(c[1], x[1].real);
                let i1 = x[1].real.mul_add(c[1], x[1].imag);
                let r2 = (-x[2].imag).mul_add(c[3], x[2].real);
                let i2 = x[2].real.mul_add(c[3], x[2].imag);
                let r3 = (-x[3].imag).mul_add(c[5], x[3].real);
                let i3 = x[3].real.mul_add(c[5], x[3].imag);
                let ra = r2.mul_add(c[2], x[0].real);
                let rd = (-r2).mul_add(c[2], x[0].real);
                let ia = i2.mul_add(c[2], x[0].imag);
                let id = (-i2).mul_add(c[2], x[0].imag);
                let rb = r3.mul_add(c[4], r1);
                let re = (-r3).mul_add(c[4], r1);
                let ib = i3.mul_add(c[4], i1);
                let ie = (-i3).mul_add(c[4], i1);
                [
                    FftComplex { real: rb.mul_add(c[0], ra), imag: ib.mul_add(c[0], ia) },
                    FftComplex { real: (-rb).mul_add(c[0], ra), imag: (-ib).mul_add(c[0], ia) },
                    FftComplex { real: (-ie).mul_add(c[0], rd), imag: re.mul_add(c[0], id) },
                    FftComplex { real: ie.mul_add(c[0], rd), imag: (-re).mul_add(c[0], id) },
                ]
            };
            for j in 0..4 {
                real[base + 4 * j] = y[j].real;
                imag[base + 4 * j] = y[j].imag;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// fft_final_stage.hpp
// ---------------------------------------------------------------------------

/// 64/128 点复数 FFT 末级融合蝶形、转置与位反转重排（`sub_1904C9A10`）。
pub fn final_fft_stage(real: &mut [f32], imag: &mut [f32], coefficients: &[f32]) -> Result<()> {
    let n = real.len();
    let quarter = n / 4;
    let blocks = n / 16;
    if (n != 64 && n != 128) || imag.len() != n || coefficients.len() != 6 * quarter {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid final FFT dimensions",
        );
    }
    let mut source_real = [0.0f32; 128];
    let mut source_imag = [0.0f32; 128];
    source_real[..n].copy_from_slice(real);
    source_imag[..n].copy_from_slice(imag);

    let reverse = |mut index: usize| -> usize {
        let mut result = 0usize;
        let mut bits = blocks;
        while bits > 1 {
            result = (result << 1) | (index & 1);
            index >>= 1;
            bits >>= 1;
        }
        result
    };
    let mut coefficient_block = 0usize;
    let mut process = |destination: usize| {
        let source = reverse(destination) * 4;
        let c = &coefficients[coefficient_block * 24..(coefficient_block + 1) * 24];
        coefficient_block += 1;
        for lane in 0..4 {
            // 两级 ZIP 转置，原生四分之一块顺序为 0, 2, 1, 3。
            let source_quarter = (lane >> 1) | ((lane & 1) << 1);
            let s = source + source_quarter * quarter;
            let (r0, i0) = (source_real[s], source_imag[s]);
            let (r1, i1) = (source_real[s + 1], source_imag[s + 1]);
            let (r2, i2) = (source_real[s + 2], source_imag[s + 2]);
            let (r3, i3) = (source_real[s + 3], source_imag[s + 3]);
            let (c1, t1, c2, t2) = (c[lane], c[4 + lane], c[8 + lane], c[12 + lane]);
            let (ratio, t3) = (c[16 + lane], c[20 + lane]);
            let a = (-i1).mul_add(t1, r1);
            let b = r1.mul_add(t1, i1);
            let d = (-i2).mul_add(t2, r2);
            let e = r2.mul_add(t2, i2);
            let f = (-i3).mul_add(t3, r3);
            let g = r3.mul_add(t3, i3);
            let ra = d.mul_add(c2, r0);
            let rd = (-d).mul_add(c2, r0);
            let rb = f.mul_add(ratio, a);
            let re = (-f).mul_add(ratio, a);
            let ib = g.mul_add(ratio, b);
            let ie = (-g).mul_add(ratio, b);
            let ia = e.mul_add(c2, i0);
            let id = (-e).mul_add(c2, i0);
            let o = destination * 4 + lane;
            real[o] = rb.mul_add(c1, ra);
            real[o + 2 * quarter] = (-rb).mul_add(c1, ra);
            real[o + quarter] = (-ie).mul_add(c1, rd);
            real[o + 3 * quarter] = ie.mul_add(c1, rd);
            imag[o] = ib.mul_add(c1, ia);
            imag[o + 2 * quarter] = (-ib).mul_add(c1, ia);
            imag[o + quarter] = re.mul_add(c1, id);
            imag[o + 3 * quarter] = (-re).mul_add(c1, id);
        }
    };
    process(0);
    for i in 1..blocks {
        let mut paired = reverse(i);
        let mut destination = i;
        if i > paired {
            break;
        }
        loop {
            process(destination);
            if destination == paired {
                break;
            }
            process(paired);
            paired += 1;
            destination = reverse(paired);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// complex_fft.hpp
// ---------------------------------------------------------------------------

/// 正向 64/128 点分离实虚部复数 DFT（对应 vDSP 0x190512CD4 -> 0x190513450）。
pub fn forward_complex_fft(
    real: &mut [f32],
    imag: &mut [f32],
    middle_coefficients: &[f32],
    final_coefficients: &[f32],
) -> Result<()> {
    let n = real.len();
    if (n != 64 && n != 128)
        || imag.len() != n
        || middle_coefficients.len() != n * 3 / 8
        || final_coefficients.len() != n * 3 / 2
    {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid forward FFT dimensions",
        );
    }
    // 原生正向调度器在进入正号蝶形核之前交换实部与虚部参数。
    initial_fft_stage_in_place(imag, real)?;
    middle_fft_stage(imag, real, middle_coefficients)?;
    final_fft_stage(imag, real, final_coefficients)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// dct_postrotation.hpp
// ---------------------------------------------------------------------------

/// DCT-IV 后旋转（对齐单位步长 `vDSP_zvcmul` 路径，输入与输出缓冲区须分离）。
pub fn post_rotate_dct(fft: &[f32], twiddles: &[f32], output: &mut [f32]) -> Result<()> {
    let n = fft.len();
    let half = n / 2;
    if (n != 128 && n != 256) || twiddles.len() != n || output.len() != n {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid DCT post-rotation dimensions",
        );
    }
    for i in 0..half {
        let real = fft[i];
        let imag = fft[half + i];
        let cosine = twiddles[i];
        let sine = twiddles[half + i];
        let real_product = imag * sine;
        let imag_product = imag * (-cosine);
        output[2 * i] = cosine.mul_add(real, real_product);
        output[n - 1 - 2 * i] = sine.mul_add(real, imag_product);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// dct_iv.hpp
// ---------------------------------------------------------------------------

/// 128 点或 256 点 vDSP DCT-IV 变换器（内含固定位级旋转与 FFT 系数）。
#[derive(Clone, Copy, Debug)]
pub struct DctIv<const N: usize> {
    fft: FftCoefficients,
    rotation: [f32; N],
}

impl DctIv<128> {
    pub fn new() -> Self {
        let fft = make_fft_coefficients(64).expect("64-point FFT coefficients");
        let mut rotation = [0.0f32; 128];
        for i in 0..128 {
            rotation[i] = f32::from_bits(DCT_ROTATION_128[i]);
        }
        Self { fft, rotation }
    }
}

impl Default for DctIv<128> {
    fn default() -> Self {
        Self::new()
    }
}

impl DctIv<256> {
    pub fn new() -> Self {
        let fft = make_fft_coefficients(128).expect("128-point FFT coefficients");
        let mut rotation = [0.0f32; 256];
        for i in 0..256 {
            rotation[i] = f32::from_bits(DCT_ROTATION_256[i]);
        }
        Self { fft, rotation }
    }
}

impl Default for DctIv<256> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DctIv<N> {
    /// 执行一次 `N` 点 DCT-IV（前旋转 → `N/2` 点复数 FFT → 后旋转）。
    pub fn execute(&self, input: &[f32; N], output: &mut [f32; N]) -> Result<()> {
        let mut scratch = [0.0f32; N];
        pre_rotate_dct(input, &self.rotation, &mut scratch)?;
        let (real, imag) = scratch.split_at_mut(N / 2);
        forward_complex_fft(
            real,
            imag,
            &self.fft.middle[..3 * N / 16],
            &self.fft.final_stage[..3 * N / 4],
        )?;
        post_rotate_dct(&scratch, &self.rotation, output)
    }
}

// ---------------------------------------------------------------------------
// window_overlap.hpp
// ---------------------------------------------------------------------------

/// `woad_decode`（0x382DD4）合成加窗与重叠相加（显式 FMA 保持 ARM64 FMSUB/FMADD 舍入）。
pub fn window_overlap(transformed: &[f32; 256], history: &mut [f32; 128], pcm: &mut [f32; 256]) {
    for i in 0..64 {
        let front = transformed[192 + i];
        let old_front = history[i];
        let low = SYNTHESIS_WINDOW[2 * i];
        let high = SYNTHESIS_WINDOW[255 - 2 * i];
        let front_product = front * high;
        let history_product = -(high * old_front);
        pcm[255 - 2 * i] = clip_output_sample((-old_front).mul_add(low, front_product));
        pcm[2 * i] = clip_output_sample((-front).mul_add(low, history_product));

        let back = transformed[63 - i];
        let old_back = history[127 - i];
        let next_low = SYNTHESIS_WINDOW[2 * i + 1];
        let next_high = SYNTHESIS_WINDOW[254 - 2 * i];
        let old_product = next_low * old_back;
        let back_product = next_low * back;
        pcm[254 - 2 * i] = clip_output_sample((-back).mul_add(next_high, old_product));
        pcm[2 * i + 1] = clip_output_sample(old_back.mul_add(next_high, back_product));
    }
    history.copy_from_slice(&transformed[64..192]);
}

// ---------------------------------------------------------------------------
// synthesis_output.hpp
// ---------------------------------------------------------------------------

/// 仅执行 DCT 之后的输出逆重排与加窗重叠相加。
pub fn synthesize_dct_output(
    dct_output: &[f32; 256],
    short_blocks: bool,
    clip_transform: bool,
    history: &mut [f32; 128],
    pcm: &mut [f32; 256],
) {
    let mut transformed = [0.0f32; 256];
    restore_dct_output(dct_output, &mut transformed, short_blocks, clip_transform);
    window_overlap(&transformed, history, pcm);
}

// ---------------------------------------------------------------------------
// synthesis_filterbank.hpp
// ---------------------------------------------------------------------------

/// `bed_decfrm` 频谱到时域 PCM 的长/短块 IMDCT 合成滤波组。
#[derive(Clone, Debug)]
pub struct SynthesisFilterbank {
    short_dct: DctIv<128>,
    long_dct: DctIv<256>,
}

impl Default for SynthesisFilterbank {
    fn default() -> Self {
        Self::new()
    }
}

impl SynthesisFilterbank {
    pub fn new() -> Self {
        Self {
            short_dct: DctIv::<128>::new(),
            long_dct: DctIv::<256>::new(),
        }
    }

    /// 仅执行输入重排、长/短块 DCT-IV 与输出逆重排（供 PCM 隐藏缓存 post-transform 块）。
    pub fn transform(
        &self,
        coefficients: &[f32; 256],
        short_blocks: bool,
        clip_transform: bool,
        transformed: &mut [f32; 256],
    ) -> Result<()> {
        let mut input = [0.0f32; 256];
        let mut output = [0.0f32; 256];
        prepare_dct_input(coefficients, &mut input, short_blocks);
        if short_blocks {
            let in0: &[f32; 128] = input[..128].try_into().unwrap();
            let in1: &[f32; 128] = input[128..].try_into().unwrap();
            let (out0_s, out1_s) = output.split_at_mut(128);
            let out0: &mut [f32; 128] = out0_s.try_into().unwrap();
            let out1: &mut [f32; 128] = out1_s.try_into().unwrap();
            self.short_dct.execute(in0, out0)?;
            self.short_dct.execute(in1, out1)?;
        } else {
            self.long_dct.execute(&input, &mut output)?;
        }
        restore_dct_output(&output, transformed, short_blocks, clip_transform);
        Ok(())
    }

    /// 执行完整的变换 + 加窗重叠相加，输出 256 点时域 PCM。
    pub fn process(
        &self,
        coefficients: &[f32; 256],
        short_blocks: bool,
        clip_transform: bool,
        history: &mut [f32; 128],
        pcm: &mut [f32; 256],
    ) -> Result<()> {
        let mut transformed = [0.0f32; 256];
        self.transform(coefficients, short_blocks, clip_transform, &mut transformed)?;
        window_overlap(&transformed, history, pcm);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// lfe_transform.hpp
// ---------------------------------------------------------------------------

/// `bed_decfrm` 专用 LFE 合成变换分支（直接由前 7 个非零频点构造重叠相加输入）。
pub fn transform_lfe(input: &[f32; 256], output: &mut [f32; 256]) {
    let mut scratch = [0.0f32; 256];
    let f = f32::from_bits;
    let base_a = input[0] * 0.0015339801_f32;
    let base_b = input[0] * -0.9999988_f32;
    for i in 0..64 {
        let j = 4 * i;
        let a = ((base_a + input[4] * f(LFE_EVEN46[j])) + input[7] * f(LFE_ODD75[j]))
            + input[3] * f(LFE_ODD31[j]);
        let b = ((input[2] * f(LFE_EVEN2[2 * i]) + input[6] * f(LFE_EVEN46[j + 2]))
            + input[5] * f(LFE_ODD75[j + 2]))
            + input[1] * f(LFE_ODD31[j + 2]);
        let c = ((base_b + input[4] * f(LFE_EVEN46[j + 1])) + input[7] * f(LFE_ODD75[j + 1]))
            + input[3] * f(LFE_ODD31[j + 1]);
        let d = ((input[2] * f(LFE_EVEN2[2 * i + 1]) + input[6] * f(LFE_EVEN46[j + 3]))
            + input[5] * f(LFE_ODD75[j + 3]))
            + input[1] * f(LFE_ODD31[j + 3]);
        scratch[i] = a + b;
        scratch[i + 64] = a - b;
        scratch[i + 128] = c + d;
        scratch[i + 192] = c - d;
    }
    for i in 0..128 {
        let c = f(LFE_COS[i]);
        let s = f(LFE_SIN[i]);
        output[i] = c * scratch[i] - s * scratch[i + 128];
        output[i + 128] = s * scratch[i] + c * scratch[i + 128];
    }
}

// ---------------------------------------------------------------------------
// transient_processing.hpp
// ---------------------------------------------------------------------------

/// 单个全频声道的瞬态预噪声处理状态（`tpnd_decode` 0x394160）。
#[derive(Clone, Debug)]
pub struct TransientState {
    pub active: i16,
    pub location: i16,
    pub length: i16,
    pub block: i16,
    pub pending: i16,
    pub elapsed: i16,
    pub history: [f32; 1024],
    pub write_position: usize,
    pub read_position: usize,
}

impl Default for TransientState {
    fn default() -> Self {
        Self {
            active: 0,
            location: 0,
            length: 0,
            block: 0,
            pending: 0,
            elapsed: 1536,
            history: [0.0; 1024],
            write_position: 0,
            read_position: 0,
        }
    }
}

impl TransientState {
    pub fn new() -> Self {
        Self::default()
    }
}

/// 在重叠相加之后、输出混音之前执行瞬态预噪声替换（`location` 为原始 10 bit 语法值）。
pub fn process_transient(
    block: usize,
    syntax: bool,
    present: bool,
    location: u32,
    length: u32,
    s: &mut TransientState,
    pcm: &mut [f32; 256],
) -> Result<()> {
    if block >= 6
        || location > 1023
        || length > 255
        || s.write_position >= 1024
        || s.read_position >= 1024
    {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3.transform",
            "invalid transient state or metadata",
        );
    }
    let mut update = s.pending != 0;
    if !update {
        if s.elapsed < 1536 {
            s.elapsed = s.elapsed.wrapping_add(256);
        }
        if syntax && present {
            s.block = (block as i32 - 2) as i16;
            s.length = length as i16;
            s.location = (4 * location) as i16;
            s.pending =
                i16::from((((s.location as i32 as u32).wrapping_sub(1024)) & 0xfffc) < 0x5fd);
            update = (s.elapsed as i32) - (block as i32 - 1) * 256 + (s.location as i32) >= 1536;
        }
    }
    let mut next_pending: i16 = 0;
    if update {
        next_pending = s.pending;
        if s.pending == 1 {
            let next = (s.block as i32 + 1) * 256;
            if next > s.location as i32 {
                s.elapsed = (next - s.location as i32) as i16;
                s.active = 0;
                next_pending = 0;
            } else {
                let threshold = ((s.location as i32 & 0xff00) - (s.length as i32) - 512) as i16;
                s.active = i16::from(next + 256 > threshold as i32);
                next_pending = 1;
            }
            s.block = s.block.wrapping_add(1);
        }
    }
    s.pending = next_pending;
    s.write_position = (s.write_position + 256) % 1024;
    s.history[s.write_position..s.write_position + 256].copy_from_slice(pcm);
    if s.active != 1 {
        return Ok(());
    }
    let start = (s.location as i32 & 0xff00) - (s.length as i32) - 512;
    if start / 256 == s.block as i32 {
        let mut read = (s.write_position as i32)
            - ((s.location as i32) % 256 + 256)
            - if s.length != 0 { 0 } else { 256 };
        if read < 0 {
            read += 1024;
        }
        if !(0..1024).contains(&read) {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "invalid transient history position",
            );
        }
        s.read_position = read as usize;
    }
    let window = |i: i32| -> Result<f32> {
        if !(0..256).contains(&i) {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "invalid transient window index",
            );
        }
        Ok(f32::from_bits(TRANSIENT_WINDOW_BITS[i as usize]))
    };
    for i in 0..256 {
        let position = (s.block as i32) * 256 + (i as i32);
        if position >= start && position < start + 256 {
            let current = pcm[i] * window(start + 255 - position)?;
            let previous = s.history[s.read_position] * window(position - start)?;
            pcm[i] = previous + current;
        } else if position < s.location as i32 && position >= s.location as i32 - 128 {
            let current = pcm[i] * window(2 * (position - s.location as i32) + 256)?;
            let previous = s.history[s.read_position] * window(2 * (s.location as i32 - position - 1))?;
            pcm[i] = previous + current;
        } else if position >= start + 256 && position < s.location as i32 - 128 {
            pcm[i] = s.history[s.read_position];
        }
        if position >= start && position < s.location as i32 {
            s.read_position = (s.read_position + 1) % 1024;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// pcm_recovery.hpp
// ---------------------------------------------------------------------------

/// `bed_concealpcm`（0x37B518）丢块隐藏状态，保存上一有效块的变换后 256 点数据。
#[derive(Clone, Debug)]
pub struct PcmConcealmentState {
    pub transformed: [[f32; 256]; 6],
    pub repeated_blocks: i16,
}

impl Default for PcmConcealmentState {
    fn default() -> Self {
        Self {
            transformed: [[0.0; 256]; 6],
            repeated_blocks: 0,
        }
    }
}

impl PcmConcealmentState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 仅在 FED 状态 <= 1 时重置连续重复块计数。
    pub fn reset_repeat_count(&mut self) {
        self.repeated_blocks = 0;
    }

    /// 对可选重叠视图执行单块隐藏（`None` 视图表示未绑定声道，输出清零）。
    pub fn conceal_block_views(
        &mut self,
        repeat_limit: i32,
        channels: usize,
        overlap: &mut [Option<&mut [f32; 128]>],
        output: &mut [[f32; 256]; 6],
    ) -> Result<()> {
        if channels > self.transformed.len() || overlap.len() < channels {
            return fail(
                ErrorKind::InvalidArgument,
                "eac3.transform",
                "concealment channel count",
            );
        }
        if repeat_limit >= 0 {
            if repeat_limit <= self.repeated_blocks as i32 {
                self.transformed = [[0.0; 256]; 6];
            } else {
                self.repeated_blocks = (self.repeated_blocks as u16).wrapping_add(1) as i16;
            }
        }
        for ch in 0..channels {
            if let Some(ref mut hist) = overlap[ch] {
                window_overlap(&self.transformed[ch], hist, &mut output[ch]);
            } else {
                output[ch].fill(0.0);
            }
        }
        Ok(())
    }

    /// 对完整 6 声道重叠缓冲执行单块隐藏。
    pub fn conceal_block(
        &mut self,
        repeat_limit: i32,
        channels: usize,
        overlap: &mut [[f32; 128]; 6],
        output: &mut [[f32; 256]; 6],
    ) -> Result<()> {
        let mut views: [Option<&mut [f32; 128]>; 6] = overlap.each_mut().map(Some);
        self.conceal_block_views(repeat_limit, channels, &mut views, output)
    }
}

/// `bed_fadeout`（0x37B9C0）：对单个 256 采样块应用反向合成窗淡出。
pub fn fade_out_pcm(pcm: &mut [f32], stride: usize) -> Result<()> {
    if stride == 0 || (pcm.len() as u64) < 255u64 * (stride as u64) + 1 {
        return fail(ErrorKind::InvalidArgument, "eac3.transform", "fade output view");
    }
    for i in 0..256 {
        pcm[i * stride] *= SYNTHESIS_WINDOW[255 - i];
    }
    Ok(())
}

/// `bed_silence`（0x37BAEC）：向所选输出采样写入 `+0.0`。
pub fn silence_pcm(pcm: &mut [f32], blocks: usize, stride: usize) -> Result<()> {
    if stride == 0
        || (blocks != 0
            && (pcm.len() as u64) < (256u64 * (blocks as u64) - 1) * (stride as u64) + 1)
    {
        return fail(ErrorKind::InvalidArgument, "eac3.transform", "silence output view");
    }
    for i in 0..(256 * blocks) {
        pcm[i * stride] = 0.0;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// frame_synthesis.hpp::WriteDirectPcm
// ---------------------------------------------------------------------------

/// `dmxd_process` 直通输出分支：恢复重叠相加后的 2 倍幅度并钳位至 `[-1, 1]`。
pub fn write_direct_pcm(input: &[f32], output: &mut [f32]) -> Result<()> {
    if input.len() != output.len() {
        return fail(ErrorKind::InvalidArgument, "eac3.transform", "PCM output size mismatch");
    }
    for i in 0..input.len() {
        let value = input[i] + input[i];
        output[i] = clip_output_sample(value);
    }
    Ok(())
}
