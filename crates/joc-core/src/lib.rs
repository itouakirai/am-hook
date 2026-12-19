//! E-AC-3（Dolby Digital Plus）无 FFmpeg 纯 Rust 解码、JOC（Dolby Atmos）对象重建与多引擎立体声渲染。
//!
//! 管线：
//!
//! ```text
//! E-AC-3 syncframes ──> 纯 Rust E-AC-3 解码器（5.1 / 7.1 配对床 + CRC + 延迟增益）
//!                   ├──> 受保护 EMDF 校验 ──> ID14（JOC 参数）+ ID11（OAM / OAMD）
//!                   └──> PR #18 JOC 64 带 QMF 16 路对象重建（含元数据丢失恢复）
//!                                             │
//!              ┌─────────────────────────┼─────────────────────────┐
//!         Speaker 2.0               Dolby Rosella             Apple 空间音频
//! ```

// 保留 DSP 循序求值与浮点运算顺序，避免迭代器改写引入数值偏差。
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

pub mod apple;
pub mod binaural;
pub mod bits;
pub mod eac3_dec;
pub mod emdf_v2;
pub mod joc_dec;
pub mod json;
pub mod oamd;
pub mod rosella;
pub mod rosella_filterbank;
pub mod rosella_model;
pub mod speaker;
pub mod stream;
pub mod timeline;

pub const FRAME_SAMPLES: usize = 1536;
pub const TIMESLOTS: usize = 24;
pub const SUBBANDS: usize = 64;
pub const CORE_CHANNELS: usize = 5;
pub const MAX_CORE_CHANNELS: usize = 7;
pub const OUTPUT_CHANNELS: usize = 16;
pub const MAX_OBJECTS: usize = 15;
pub const MAX_DPOINTS: usize = 2;
pub const MAX_PARAMETER_BANDS: usize = 23;
pub const LFE_DELAY_SAMPLES: usize = 1217;
pub const SPEAKER_BLOCK_SAMPLES: usize = 32;
pub const BINAURAL_BLOCK_SAMPLES: usize = 512;
pub const BINAURAL_QMF_BANDS: usize = 64;
pub const BINAURAL_HYBRID_BANDS: usize = 77;
pub const QMF_HOP_SAMPLES: usize = 64;
pub const BINAURAL_LATENCY_SAMPLES: usize = 961;

/// Error classes, named after the reference's `joc_error` values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorKind {
    InvalidArgument,
    InvalidConfig,
    InputFormat,
    Eac3Syncframe,
    EmdfTransport,
    EmdfSyntax,
    JocSyntax,
    JocUnsupportedVariant,
    OamdSyntax,
    OamdUnsupportedVariant,
    BitstreamTruncated,
    BitstreamPadding,
    HrtfNotFound,
    HrtfFormat,
    HrtfVersion,
    HrtfHash,
    LayoutUnsupported,
    Render,
    State,
    NotSupported,
}

impl ErrorKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::InvalidArgument => "invalid_argument",
            Self::InvalidConfig => "invalid_config",
            Self::InputFormat => "input_format",
            Self::Eac3Syncframe => "eac3_syncframe",
            Self::EmdfTransport => "emdf_transport",
            Self::EmdfSyntax => "emdf_syntax",
            Self::JocSyntax => "joc_syntax",
            Self::JocUnsupportedVariant => "joc_unsupported_variant",
            Self::OamdSyntax => "oamd_syntax",
            Self::OamdUnsupportedVariant => "oamd_unsupported_variant",
            Self::BitstreamTruncated => "bitstream_truncated",
            Self::BitstreamPadding => "bitstream_padding",
            Self::HrtfNotFound => "hrtf_not_found",
            Self::HrtfFormat => "hrtf_format",
            Self::HrtfVersion => "hrtf_version",
            Self::HrtfHash => "hrtf_hash",
            Self::LayoutUnsupported => "layout_unsupported",
            Self::Render => "render_failed",
            Self::State => "state",
            Self::NotSupported => "not_supported",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub stage: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(kind: ErrorKind, stage: &'static str, message: impl Into<String>) -> Self {
        Self { kind, stage, message: message.into() }
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} ({}): {}", self.kind.name(), self.stage, self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = core::result::Result<T, Error>;

pub(crate) fn fail<T>(kind: ErrorKind, stage: &'static str, message: impl Into<String>) -> Result<T> {
    Err(Error::new(kind, stage, message))
}

/// 在支持硬件 FMA 的架构上使用单指令 `f32::mul_add`；在 wasm32 等无硬件 FMA 目标上用内联 `f64` 乘加
/// 避免软件 `libm::fmaf` 调用（24×24 bit 乘积在 f64 下精确无损）。
#[inline(always)]
pub(crate) fn fma_f32(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(any(target_feature = "fma", target_arch = "aarch64"))]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(any(target_feature = "fma", target_arch = "aarch64")))]
    {
        ((a as f64) * (b as f64) + (c as f64)) as f32
    }
}
