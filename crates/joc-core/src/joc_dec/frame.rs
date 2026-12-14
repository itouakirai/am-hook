//! JOC 参数帧解码与基础数学原语（移植自 PR #18 `joc_math.hpp` 与 `joc_frame.hpp`）。
//!
//! 保留原生定点数反量化截断（低 16 位回绕）、单精度 ClipGain 迭代坡度与 Huffman 解码边界。

use core::fmt;

use crate::{fail, Error, ErrorKind, Result};

use super::tables::{
    BAND_EXPANSION, COARSE_COEFF_SPARSE, COARSE_GENERIC, DENSE_SEEDS, DOWNMIX_CHANNELS,
    FINE_COEFF_SPARSE, FINE_GENERIC, FREQUENCY_BANDS, POS5, POS7, QUANT_STEPS, SPARSE_SEEDS,
};

/// 单个 QMF 时隙的样本数。
pub const QMF_BLOCK_SAMPLES: usize = 64;
/// ClipGain 线性坡道跨越的样本数（前 4 个 64 样本块）。
pub const CLIP_GAIN_RAMP_SAMPLES: usize = 256;
/// JOC 最多重建的对象数。
pub const MAX_OBJECTS: usize = 15;
/// 最高频带分辨率的参数带数。
pub const PARAMETER_BANDS: usize = 23;
/// 最大下混核心声道数（5.1 核心为 5，7.1 核心为 7，不含 LFE）。
pub const MAX_DOWNMIX_CHANNELS: usize = 7;
/// 每帧 1536 样本对应的 QMF 时隙数。
pub const FRAME_SLOTS: usize = 24;
/// 每个对象在一帧内最多携带的参数更新点数。
pub const MAX_UPDATES: usize = 2;

/// 展平的参数矩阵：`[parameter_band * MAX_DOWNMIX_CHANNELS + downmix_channel]`。
pub type ParameterMatrix = [f32; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS];

/// 解码 8-bit 载荷字段中的 ClipGain 增益（对应原生 `jocd_process_one_frame` 状态字 56）。
pub fn decode_clip_gain(code: u32) -> Result<f32> {
    if code > 255 {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC clip gain code");
    }
    let mantissa = ((((code & 31) << 6) | 0x800) as f32) * (1.0f32 / 32768.0f32);
    let scale = f32::from_bits(((code >> 5) << 23).wrapping_add(1_031_798_784u32));
    Ok(mantissa * scale)
}

/// 对应 `apply_clipgain`（`0x3b51a4`）：前四个 64 样本块按单精度累加线性过渡 `previous -> current`。
pub fn apply_clip_gain(
    samples: &mut [f32; QMF_BLOCK_SAMPLES],
    block: usize,
    previous: f32,
    current: f32,
) {
    let delta = current - previous;
    if block > 3 || delta == 0.0 {
        for x in samples.iter_mut() {
            *x *= current;
        }
        return;
    }
    let step = delta * (1.0f32 / (CLIP_GAIN_RAMP_SAMPLES as f32));
    let mut gain = previous + step * ((block * QMF_BLOCK_SAMPLES) as f32);
    for x in samples.iter_mut() {
        *x *= gain;
        gain += step;
    }
}

/// 对应 `ddp_udc_int_huff_read`（`0x383080`）：正值为子节点下标，非正叶节点按位取反（含 `0 -> -1`）。
pub fn read_huffman<F>(tree: &[[i32; 2]], mut read_bit: F) -> Result<Option<i32>>
where
    F: FnMut() -> Option<bool>,
{
    let mut node = 0usize;
    for _depth in 0..=tree.len() {
        if node >= tree.len() {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC Huffman tree");
        }
        let Some(bit) = read_bit() else {
            return Ok(None);
        };
        let next = tree[node][usize::from(bit)];
        if next <= 0 {
            return Ok(Some(!next));
        }
        node = next as usize;
    }
    fail(ErrorKind::InvalidArgument, "joc_dec", "Cyclic JOC Huffman tree")
}

/// 对应 ARM64 `__jocdec_dequantize`（`0x3a9bdc`）：保持无符号低 16 位回绕后按位解释为 `i16`。
pub fn dequantize(input: &[u16], output: &mut [i16], mode: u32) -> Result<()> {
    const COARSE_STEP: u32 = 410;
    const FINE_STEP: u32 = 205;
    const OFFSET: u32 = 19680;
    if input.len() != output.len() {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC coefficient size mismatch");
    }
    // 原生实现对其他模式保持目标缓冲不变。
    if mode > 1 {
        return Ok(());
    }
    let step = if mode != 0 { FINE_STEP } else { COARSE_STEP };
    for i in 0..input.len() {
        let wrapped = u32::from(input[i]).wrapping_mul(step).wrapping_sub(OFFSET) as u16;
        output[i] = wrapped as i16;
    }
    Ok(())
}

/// `jocd_process_one_frame` 传给 `set_operating_state` 的可恢复语法事件码。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum ParameterErrorCode {
    DownmixSelector = 2,
    ObjectCount = 3,
    UpdatePosition = 5,
    TrailingData = 6,
}

/// 可恢复的 JOC 参数解析错误：携带状态码与已解析的 ClipGain 编码供恢复状态机（状态 6）接管。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ParameterError {
    pub code: ParameterErrorCode,
    pub message: &'static str,
    pub clip_gain: u32,
}

impl ParameterError {
    pub const fn new(code: ParameterErrorCode, message: &'static str, clip_gain: u32) -> Self {
        Self { code, message, clip_gain }
    }

    pub const fn code(self) -> ParameterErrorCode {
        self.code
    }

    pub const fn clip_gain(self) -> u32 {
        self.clip_gain
    }
}

impl fmt::Display for ParameterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ParameterError {}

impl From<ParameterError> for Error {
    fn from(err: ParameterError) -> Self {
        Error::new(ErrorKind::JocSyntax, "joc_dec", err.message)
    }
}

/// JOC 参数帧解码错误：区分可由恢复策略接管的 `Parameter` 与不可恢复的截断/越界错误 `Fatal`。
#[derive(Clone, Debug)]
pub enum JocParseError {
    Parameter(ParameterError),
    Fatal(Error),
}

impl JocParseError {
    pub fn into_error(self) -> Error {
        match self {
            Self::Parameter(err) => err.into(),
            Self::Fatal(err) => err,
        }
    }
}

impl fmt::Display for JocParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parameter(err) => fmt::Display::fmt(err, f),
            Self::Fatal(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for JocParseError {}

impl From<ParameterError> for JocParseError {
    fn from(err: ParameterError) -> Self {
        Self::Parameter(err)
    }
}

impl From<Error> for JocParseError {
    fn from(err: Error) -> Self {
        Self::Fatal(err)
    }
}

impl From<JocParseError> for Error {
    fn from(err: JocParseError) -> Self {
        err.into_error()
    }
}

/// MSB 优先的字节流比特读取器（供 JOC 参数载荷与 EMDF 容器解析共用）。
#[derive(Clone, Copy, Debug)]
pub struct PayloadBits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> PayloadBits<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_mul(8).saturating_sub(self.position)
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn read(&mut self, count: u32) -> Result<u32> {
        let n = count as usize;
        if count > 32 || n > self.remaining() {
            return fail(ErrorKind::BitstreamTruncated, "joc_dec", "Truncated JOC payload");
        }
        let mut value = 0u32;
        for _ in 0..n {
            let bit = (self.bytes[self.position >> 3] >> (7 - (self.position & 7))) & 1;
            value = (value << 1) | u32::from(bit);
            self.position += 1;
        }
        Ok(value)
    }

    pub fn align(&mut self) -> Result<()> {
        let rem = self.position & 7;
        if rem != 0 {
            self.read((8 - rem) as u32)?;
        }
        Ok(())
    }

    pub fn symbol(&mut self, tree: &[[i32; 2]]) -> Result<i32> {
        let value = read_huffman(tree, || {
            if self.remaining() == 0 {
                return None;
            }
            let bit = (self.bytes[self.position >> 3] >> (7 - (self.position & 7))) & 1;
            self.position += 1;
            Some(bit != 0)
        })?;
        match value {
            Some(v) => Ok(v),
            None => fail(ErrorKind::BitstreamTruncated, "joc_dec", "Truncated JOC Huffman code"),
        }
    }
}

/// 单个 JOC 对象的解码参数与上混矩阵。
#[derive(Clone, Debug)]
pub struct ObjectParameters {
    pub active: bool,
    pub sparse: bool,
    pub explicit_positions: bool,
    pub band_index: usize,
    pub quant_mode: u32,
    pub update_count: usize,
    pub positions: [usize; MAX_UPDATES],
    /// `[update][parameter_band * MAX_DOWNMIX_CHANNELS + downmix_channel]`，未用声道保持为 0。
    pub matrix: [ParameterMatrix; MAX_UPDATES],
}

impl Default for ObjectParameters {
    fn default() -> Self {
        Self {
            active: false,
            sparse: false,
            explicit_positions: false,
            band_index: 0,
            quant_mode: 0,
            update_count: 0,
            positions: [0; MAX_UPDATES],
            matrix: [[0.0; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS]; MAX_UPDATES],
        }
    }
}

/// 解码后的单帧 JOC 参数。
#[derive(Clone, Debug)]
pub struct ParameterFrame {
    pub downmix_index: usize,
    pub downmix_channels: usize,
    pub object_count: usize,
    /// 保留下游含义仍在跟踪或用作 ClipGain（`field8`）的字段。
    pub field3: u32,
    pub field8: u32,
    pub field10: u32,
    pub objects: [ObjectParameters; MAX_OBJECTS],
    pub consumed_bits: usize,
}

impl Default for ParameterFrame {
    fn default() -> Self {
        Self {
            downmix_index: 0,
            downmix_channels: 0,
            object_count: 0,
            field3: 0,
            field8: 0,
            field10: 0,
            objects: core::array::from_fn(|_| ObjectParameters::default()),
            consumed_bits: 0,
        }
    }
}

/// 解析 EMDF ID14 的 JOC 参数载荷（对应 AudioCodecs `0x3aa988` 参数解码段）。
///
/// 输入从 3-bit `downmix_index` 开始（不含 E-AC-3 同步头或 EMDF 头）。
/// 本函数无状态、具备事务性：失败不会污染上一帧状态。
pub fn decode_parameter_frame(payload: &[u8]) -> core::result::Result<ParameterFrame, JocParseError> {
    let mut bits = PayloadBits::new(payload);
    let mut frame = ParameterFrame {
        downmix_index: bits.read(3)? as usize,
        object_count: bits.read(6)? as usize + 1,
        field3: bits.read(3)?,
        ..ParameterFrame::default()
    };
    if frame.downmix_index >= DOWNMIX_CHANNELS.len() {
        return Err(ParameterError::new(
            ParameterErrorCode::DownmixSelector,
            "Invalid JOC downmix selector",
            128,
        )
        .into());
    }
    if frame.object_count > MAX_OBJECTS {
        return Err(ParameterError::new(
            ParameterErrorCode::ObjectCount,
            "Invalid JOC object count",
            128,
        )
        .into());
    }
    frame.downmix_channels = DOWNMIX_CHANNELS[frame.downmix_index];
    frame.field8 = bits.read(8)?;
    frame.field10 = bits.read(10)?;

    for i in 0..frame.object_count {
        let object = &mut frame.objects[i];
        object.active = bits.read(1)? != 0;
        if !object.active {
            continue;
        }
        object.band_index = bits.read(3)? as usize;
        object.sparse = bits.read(1)? != 0;
        object.quant_mode = bits.read(1)?;
        object.explicit_positions = bits.read(1)? != 0;
        object.update_count = bits.read(1)? as usize + 1;
        if object.explicit_positions {
            for u in 0..object.update_count {
                object.positions[u] = bits.read(5)? as usize;
                if object.positions[u] >= FRAME_SLOTS
                    || (u != 0 && object.positions[u] <= object.positions[u - 1])
                {
                    return Err(ParameterError::new(
                        ParameterErrorCode::UpdatePosition,
                        "Invalid JOC update position",
                        frame.field8,
                    )
                    .into());
                }
            }
        }
    }

    for i in 0..frame.object_count {
        let object = &mut frame.objects[i];
        if !object.active {
            continue;
        }
        let bands = FREQUENCY_BANDS[object.band_index];
        let quant_idx = object.quant_mode as usize;
        let modulus = QUANT_STEPS[quant_idx];
        let coefficients: &[[i32; 2]] = if object.sparse {
            if object.quant_mode != 0 { &FINE_COEFF_SPARSE } else { &COARSE_COEFF_SPARSE }
        } else if object.quant_mode != 0 {
            &FINE_GENERIC
        } else {
            &COARSE_GENERIC
        };

        for u in 0..object.update_count {
            let matrix = &mut object.matrix[u];
            let mut positions = [0usize; PARAMETER_BANDS];
            if object.sparse {
                let tree: &[[i32; 2]] = if frame.downmix_channels == 5 { &POS5 } else { &POS7 };
                positions[0] = bits.read(3)? as usize;
                for b in 1..bands {
                    let sym = bits.symbol(tree)? as usize;
                    let mut value = positions[b - 1].wrapping_add(sym);
                    if value >= frame.downmix_channels {
                        value -= frame.downmix_channels;
                    }
                    positions[b] = value;
                }
                for b in 0..bands {
                    if positions[b] >= frame.downmix_channels {
                        return Err(Error::new(
                            ErrorKind::JocSyntax,
                            "joc_dec",
                            "Invalid sparse JOC channel",
                        )
                        .into());
                    }
                }
            }
            let columns = if object.sparse { 1 } else { frame.downmix_channels };
            for c in 0..columns {
                let mut quantized = [0u16; PARAMETER_BANDS];
                let mut dequantized = [0i16; PARAMETER_BANDS];
                let mut previous =
                    if object.sparse { SPARSE_SEEDS[quant_idx] } else { DENSE_SEEDS[quant_idx] };
                for b in 0..bands {
                    let mut value = previous + bits.symbol(coefficients)?;
                    if value >= modulus {
                        value -= modulus;
                    }
                    quantized[b] = value as u16;
                    previous = i32::from(quantized[b] as i16);
                }
                dequantize(&quantized[..bands], &mut dequantized[..bands], object.quant_mode)?;
                for b in 0..bands {
                    let col = if object.sparse { positions[b] } else { c };
                    matrix[b * MAX_DOWNMIX_CHANNELS + col] =
                        (dequantized[b] as f32) * (1.0f32 / 32768.0f32);
                }
            }
            // 逆序遍历以在原地展开参数带时保留源频带数据。
            let row_offset = (FREQUENCY_BANDS.len() - 1 - object.band_index) * PARAMETER_BANDS;
            for b in (0..PARAMETER_BANDS).rev() {
                // 查表按 23, 15, ..., 1 排列，与码流中的 band_index 方向相反。
                let source = BAND_EXPANSION[row_offset + b];
                for c in 0..frame.downmix_channels {
                    matrix[b * MAX_DOWNMIX_CHANNELS + c] =
                        matrix[source * MAX_DOWNMIX_CHANNELS + c];
                }
            }
        }
    }

    bits.align()?;
    frame.consumed_bits = bits.position();
    if frame.field3 == 0 && bits.remaining() != 0 {
        return Err(ParameterError::new(
            ParameterErrorCode::TrailingData,
            "Unexpected trailing JOC payload",
            frame.field8,
        )
        .into());
    }
    Ok(frame)
}
