//! Apple AudioCodecs 风格单精度 JOC 解码、64 带 QMF 重建与丢包恢复子系统。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/joc/`，保留逐位对齐的常量查找表、
//! FMA 运算顺序与状态机边界。

pub mod frame;
pub mod qmf;
pub mod recovery;
pub mod tables;

pub use frame::{
    apply_clip_gain, decode_clip_gain, decode_parameter_frame, dequantize, read_huffman,
    JocParseError, ObjectParameters, ParameterError, ParameterErrorCode, ParameterFrame,
    ParameterMatrix, PayloadBits, CLIP_GAIN_RAMP_SAMPLES, FRAME_SLOTS, MAX_DOWNMIX_CHANNELS,
    MAX_OBJECTS, MAX_UPDATES, PARAMETER_BANDS, QMF_BLOCK_SAMPLES,
};
pub use qmf::{
    reorder_planar, upmix_interpolated_slot, upmix_slot, ComplexF32, JocPcmReconstructor,
    MatrixSchedule, QmfAnalysisPolyphase, QmfBank, QmfFft64, QmfModulationBlock, QmfPhase, QmfSlot,
    QmfSynthesisPolyphase, QmfTimeBlock, SurroundPhase, ANALYSIS_DELAY, FRAME_SAMPLES, LFE_DELAY,
};
pub use recovery::{
    apply_output_gain, classify_packet, select_metadata_input, select_recovery, BasePcmDelay,
    EvolutionStatus, GainDescriptor, GainHistory, JocPcmRecovery, MetadataInputDecision,
    OutputGain, PacketClassification, PcmRoute, RecoveredPcmFrame, RecoveryDecision,
    CLAMPED_RECOVERY_BLOCKS, OUTPUT_GAIN_WINDOW_BITS, RECOVERY_BOUNDARY_BLOCKS,
};
