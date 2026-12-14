//! 纯 Rust 无 FFmpeg E-AC-3（Dolby Digital Plus）解码器（移植自 PR #18 `vendor/apple-spatial/audio/eac3/`）。
//!
//! 同时服务于：
//! - Atmos JOC 配对 5.1/7.1 床声道解码（含 CRC、受保护 EMDF 提取、延迟增益描述符与丢帧隐藏）；
//! - 普通 EC-3 PCM 回退播放（替代原 `web/ec3/ec3.wasm`）。

pub mod bitstream;
pub mod decorrelation;
pub mod reconstruct;
pub mod synthesis;
pub mod tables;
pub mod transform;
pub mod unpack;

pub use bitstream::{
    parse_frame_header, verify_frame_crc, EncodedSubstreamFrame, EncodedTimeSlice, FrameHeader,
    SubstreamIdentity, TimeSliceCollector, TimeSliceStatus, BLOCKS_PER_AHT_FRAME,
    SAMPLES_PER_BLOCK, SPECTRAL_BINS,
};
pub use synthesis::{
    DecodedBaseFrame, NativeTimeSlicePcmDecoder, StandaloneEc3Decoder, StandaloneEc3Frame,
};
pub use transform::{DecoderGain, DecoderGainControl, DecoderGainPolicy, TargetLevelGain};
