//! JOC 元数据分类、丢包恢复策略、核心 PCM 延迟、延迟输出增益与恢复状态机。
//!
//! 逐位移植自 PR #18：
//! - `joc_packet_classification.hpp`（`EvolutionStatus`、`PacketClassification`、`classify_packet`）
//! - `joc_recovery_policy.hpp`（`MetadataInputDecision`、`RecoveryDecision`、`select_metadata_input`、`select_recovery`）
//! - `joc_base_pcm_delay.hpp`（`BasePcmDelay`）
//! - `joc_gain_descriptor.hpp`（`GainDescriptor`）
//! - `joc_output_gain.hpp`（`OutputGain`、`OUTPUT_GAIN_WINDOW_BITS`、`apply_output_gain`）
//! - `joc_gain_history.hpp`（`GainHistory`）
//! - `joc_pcm_recovery.hpp`（`PcmRoute`、`RecoveredPcmFrame`、`JocPcmRecovery`）

use crate::{fail, fma_f32, ErrorKind, Result};

use super::frame::ParameterFrame;
use super::qmf::{JocPcmReconstructor, FRAME_SAMPLES};

/// 允许元数据保持的最大 256 样本块数（5 帧 × 6 块 = 30 块）。
pub const RECOVERY_BOUNDARY_BLOCKS: u32 = 30;
/// 超过保持上限后钳位使用的累计块数基准（6 帧 × 6 块 = 36 块）。
pub const CLAMPED_RECOVERY_BLOCKS: u32 = 36;

/// EMDF/EVOD 传输层状态（区分存在、缺失与校验拒绝）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u32)]
pub enum EvolutionStatus {
    Present = 0,
    #[default]
    Absent = 1,
    Rejected = 2,
}

/// 传给 `JocPcmRecovery` 的包分类结果。
///
/// `classify_packet` 产生传输判定 0/5/7；上层适配器在参数解析抛 `ParameterError` 时可改为 6。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PacketClassification {
    pub input_status: u32,
    pub pass_joc: bool,
    pub pass_companion: bool,
}

/// 对应 `mainprogram_process`（`0x38C590..0x38C640` 与 `0x38DE24` 起）的 JOC 输入状态分类。
pub fn classify_packet(
    base_error: bool,
    evolution: EvolutionStatus,
    frame_error: bool,
    joc_present: bool,
    companion_present: bool,
    sample_rate: u32,
    audio_coding_mode: u32,
    dependent_mask: u32,
) -> PacketClassification {
    if base_error {
        return PacketClassification { input_status: 5, pass_joc: false, pass_companion: false };
    }
    if evolution == EvolutionStatus::Rejected || frame_error {
        return PacketClassification { input_status: 7, pass_joc: false, pass_companion: false };
    }
    if evolution == EvolutionStatus::Absent {
        return PacketClassification { input_status: 5, pass_joc: false, pass_companion: false };
    }
    if !joc_present {
        return PacketClassification {
            input_status: 5,
            pass_joc: false,
            pass_companion: companion_present,
        };
    }
    let supported = sample_rate == 48000
        && audio_coding_mode == 7
        && (dependent_mask == 0
            || dependent_mask == 6148
            || dependent_mask == 6656
            || dependent_mask == 40976);
    PacketClassification {
        input_status: if supported { 0 } else { 7 },
        pass_joc: true,
        pass_companion: companion_present,
    }
}

/// `jocd_process_one_frame` 入口元数据选择结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct MetadataInputDecision {
    pub status: u32,
    pub payload_bytes: u32,
    pub reuse_metadata: bool,
    pub base_metadata: bool,
    pub decode_candidate: bool,
    pub force_decode: bool,
    pub map_parser_error_to_loss: bool,
}

impl MetadataInputDecision {
    pub const fn can_decode(self, blocks: u32) -> bool {
        (blocks == 6 && self.decode_candidate) || self.force_decode
    }
}

/// 对应 `0x3AA9FC..0x3AAA98`（含 `0x3AAE4C..0x3AAE9C`）的入口元数据决策。
///
/// 状态 7 仅在前序输出态为对象态（1）时触发元数据保持；在基础态下转为状态 5 以清零丢失计数。
pub fn select_metadata_input(
    present: bool,
    payload_bytes: u32,
    mut status: u32,
    previous_state: u32,
    decoder_mode: u32,
    prior_base_metadata: bool,
) -> Result<MetadataInputDecision> {
    if status > 7 || previous_state > 2 || decoder_mode > 2 {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC metadata input state");
    }
    if present && status == 0 {
        return Ok(MetadataInputDecision {
            status: 0,
            payload_bytes,
            reuse_metadata: false,
            base_metadata: prior_base_metadata,
            decode_candidate: true,
            force_decode: false,
            map_parser_error_to_loss: true,
        });
    }
    if status == 7 && previous_state == 1 {
        return Ok(MetadataInputDecision {
            status: 7,
            payload_bytes: 0,
            reuse_metadata: true,
            base_metadata: prior_base_metadata,
            decode_candidate: true,
            force_decode: false,
            map_parser_error_to_loss: true,
        });
    }
    if status == 7 {
        status = 5;
    }
    let base = status == 5 && previous_state == 1;
    let force = base && decoder_mode == 1;
    Ok(MetadataInputDecision {
        status,
        payload_bytes: 0,
        reuse_metadata: false,
        base_metadata: base || prior_base_metadata,
        decode_candidate: false,
        force_decode: force,
        map_parser_error_to_loss: !force,
    })
}

/// `jocd_process_one_frame` 内部恢复模式决策结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RecoveryDecision {
    pub mode: u32,
    pub reported_status: u32,
    pub accumulated_blocks: u32,
    pub output_mode_flag: bool,
    pub next_state: u32,
}

/// 对应 `0x3AAE1C..0x3AB220` 的恢复模式与状态迁移判定。
pub fn select_recovery(
    status: u32,
    mut reported_status: u32,
    previous_state: u32,
    blocks: u32,
    accumulated_blocks: u32,
    initial_mode: u32,
) -> Result<RecoveryDecision> {
    if status > 7
        || previous_state > 2
        || blocks > 6
        || initial_mode > 6
        || accumulated_blocks > i32::MAX as u32
    {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid native JOC recovery state");
    }
    let mut mode = initial_mode;
    let mut next_blocks = 0u32;
    if status == 6 || status == 7 {
        if accumulated_blocks == RECOVERY_BOUNDARY_BLOCKS {
            mode = 3;
        } else if accumulated_blocks > RECOVERY_BOUNDARY_BLOCKS {
            mode = 1;
        }
        let base_blocks = if accumulated_blocks > RECOVERY_BOUNDARY_BLOCKS {
            CLAMPED_RECOVERY_BLOCKS
        } else {
            accumulated_blocks
        };
        next_blocks = base_blocks + blocks;
    }
    if previous_state == 1 && status == 5 {
        mode = 3;
    }
    if previous_state == 2 && status == 5 {
        mode = 1;
    }
    if previous_state == 2 && status == 0 {
        mode = 2;
    }
    if blocks != 6 {
        mode = 6;
        reported_status = 7;
    }
    let base = mode != 0 && mode != 2 && mode != 5;
    Ok(RecoveryDecision {
        mode,
        reported_status,
        accumulated_blocks: next_blocks,
        output_mode_flag: base,
        next_state: if base { 2 } else { 1 },
    })
}

/// 对应 `jocd_process_one_frame` 模式 1/2/3（`0x3AFA70` / `0x3AFB68`）的基础核心 PCM 1217 样本延迟线。
///
/// 该基础通路不施加载荷 ClipGain 或 ×16 合成缩放；延迟 DRC 与渲染布局切换在下游完成。
#[derive(Clone, Debug)]
pub struct BasePcmDelay {
    tail: Box<[[f32; Self::DELAY_SAMPLES]; Self::MAX_CHANNELS]>,
    channels: usize,
}

impl Default for BasePcmDelay {
    fn default() -> Self {
        Self::new()
    }
}

impl BasePcmDelay {
    pub const FRAME_SAMPLES: usize = 1536;
    pub const DELAY_SAMPLES: usize = 1217;
    pub const CURRENT_SAMPLES: usize = Self::FRAME_SAMPLES - Self::DELAY_SAMPLES;
    pub const MAX_CHANNELS: usize = 8;

    pub fn new() -> Self {
        Self {
            tail: Box::new([[0.0f32; Self::DELAY_SAMPLES]; Self::MAX_CHANNELS]),
            channels: 0,
        }
    }

    pub fn reset(&mut self) {
        for plane in self.tail.iter_mut() {
            plane.fill(0.0);
        }
        self.channels = 0;
    }

    fn validate(&self, base: &[f32], channels: usize) -> Result<()> {
        if (channels != 6 && channels != 8) || base.len() != channels * Self::FRAME_SAMPLES {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC base delay frame");
        }
        if self.channels != 0 && self.channels != channels {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "Reset JOC base delay before changing layout",
            );
        }
        Ok(())
    }

    /// 每完成一帧 BED 解码后调用（包括对象渲染帧），保留末尾 1217 样本供后续基础路由拼帧。
    pub fn retain(&mut self, base: &[f32], channels: usize) -> Result<()> {
        self.validate(base, channels)?;
        for c in 0..channels {
            let start = c * Self::FRAME_SAMPLES + Self::CURRENT_SAMPLES;
            self.tail[c].copy_from_slice(&base[start..start + Self::DELAY_SAMPLES]);
        }
        self.channels = channels;
        Ok(())
    }

    /// 在调用 `retain` 更新延迟尾之前，物化 1217 样本延迟后的基础路由平面 PCM。
    pub fn read(&self, base: &[f32], channels: usize, output: &mut [f32]) -> Result<()> {
        self.validate(base, channels)?;
        if output.len() != base.len() {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC delayed base output size");
        }
        let mut prefix = [0.0f32; Self::CURRENT_SAMPLES];
        for c in 0..channels {
            let base_off = c * Self::FRAME_SAMPLES;
            prefix.copy_from_slice(&base[base_off..base_off + Self::CURRENT_SAMPLES]);
            output[base_off..base_off + Self::DELAY_SAMPLES].copy_from_slice(&self.tail[c]);
            output[base_off + Self::DELAY_SAMPLES..base_off + Self::FRAME_SAMPLES]
                .copy_from_slice(&prefix);
        }
        Ok(())
    }

    /// 原地物化 1217 样本延迟后的基础路由平面 PCM。
    pub fn read_in_place(&self, pcm: &mut [f32], channels: usize) -> Result<()> {
        self.validate(pcm, channels)?;
        let mut prefix = [0.0f32; Self::CURRENT_SAMPLES];
        for c in 0..channels {
            let base_off = c * Self::FRAME_SAMPLES;
            prefix.copy_from_slice(&pcm[base_off..base_off + Self::CURRENT_SAMPLES]);
            pcm[base_off..base_off + Self::DELAY_SAMPLES].copy_from_slice(&self.tail[c]);
            pcm[base_off + Self::DELAY_SAMPLES..base_off + Self::FRAME_SAMPLES]
                .copy_from_slice(&prefix);
        }
        Ok(())
    }
}

/// BED 的 12 字节主增益描述符（保留 `control` 与 `reserved` 透传字）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct GainDescriptor {
    pub control: u32,
    pub exponent: i16,
    pub reserved: u16,
    pub mantissa: f32,
}

const _: () = assert!(core::mem::size_of::<GainDescriptor>() == 12);

/// 输出增益指数/尾数对。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputGain {
    pub exponent: i16,
    pub mantissa: f32,
}

impl Default for OutputGain {
    fn default() -> Self {
        Self { exponent: 0, mantissa: 1.0 }
    }
}

/// 输出增益 32 样本交叉淡化窗（原始 IEEE-754 位模式）。
pub const OUTPUT_GAIN_WINDOW_BITS: [u32; 32] = [
    0x3a20_0000, 0x3bb1_0000, 0x3c75_8000, 0x3cef_8000, 0x3d44_a000, 0x3d91_b000, 0x3dc9_8000,
    0x3e04_a000, 0x3e28_2800, 0x3e4f_0000, 0x3e78_c800, 0x3e92_8c00, 0x3ea9_c000, 0x3ec1_cc00,
    0x3eda_7000, 0x3ef3_7000, 0x3f06_4800, 0x3f12_c800, 0x3f1f_1a00, 0x3f2b_2000, 0x3f36_ba00,
    0x3f41_ce00, 0x3f4c_4000, 0x3f55_f600, 0x3f5e_d800, 0x3f66_d000, 0x3f6d_ca00, 0x3f73_b600,
    0x3f78_8400, 0x3f7c_2a00, 0x3f7e_9e00, 0x3f7f_d800,
];

#[inline]
fn output_gain_scale(exponent: i16) -> f32 {
    f32::from_bits(0x3f80_0000u32.wrapping_add(u32::from(exponent as u16) << 23))
}

#[inline]
fn clip_unit_fmin(v: f32) -> f32 {
    (if v < -1.0 { -1.0 } else { v }).min(1.0)
}

/// 对应 `jocd_process_one_frame` 跨步输出增益内核（`0x3B0298..0x3B0484`）。
///
/// 增益变化时按 176 样本旧增益 + 32 样本交叉淡化 + 48 样本新增益施加；独立于 QMF 分析前 ClipGain。
pub fn apply_output_gain(
    pcm: &mut [f32],
    old_gain: OutputGain,
    new_gain: OutputGain,
    stride: usize,
) -> Result<()> {
    let min_len = stride
        .checked_mul(255)
        .and_then(|v| v.checked_add(1))
        .unwrap_or(usize::MAX);
    if stride == 0 || pcm.len() < min_len {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC output gain view");
    }
    let changed = old_gain.exponent != new_gain.exponent || old_gain.mantissa != new_gain.mantissa;
    if !changed
        && old_gain.exponent >= 0
        && (old_gain.mantissa
            - f32::from_bits(0x3f80_0000u32.wrapping_sub((old_gain.exponent as u32) << 23)))
            == 0.0
    {
        return Ok(());
    }
    let old_scale = output_gain_scale(old_gain.exponent);
    let new_scale = output_gain_scale(new_gain.exponent);
    let head = if changed { 176 } else { 256 };
    for i in 0..head {
        let v = (old_gain.mantissa * pcm[i * stride]) * old_scale;
        pcm[i * stride] = if old_gain.exponent >= 0 { clip_unit_fmin(v) } else { v };
    }
    if !changed {
        return Ok(());
    }
    for i in 0..32 {
        let idx = (176 + i) * stride;
        let x = pcm[idx];
        let a = clip_unit_fmin((old_gain.mantissa * x) * old_scale);
        let b = clip_unit_fmin((new_gain.mantissa * x) * new_scale);
        pcm[idx] = fma_f32(
            b,
            f32::from_bits(OUTPUT_GAIN_WINDOW_BITS[i]),
            a * f32::from_bits(OUTPUT_GAIN_WINDOW_BITS[31 - i]),
        );
    }
    for i in 208..256 {
        let idx = i * stride;
        pcm[idx] = clip_unit_fmin((new_gain.mantissa * pcm[idx]) * new_scale);
    }
    Ok(())
}

/// 对应 `mainprogram_process` 前 288 字节的延迟输出增益历史队列。
///
/// 布局：12 个主描述符 + 11 个镜像描述符 + 槽位 23 保存最近一次非零描述符。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainHistory {
    pub descriptors: [GainDescriptor; 24],
}

impl Default for GainHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl GainHistory {
    pub fn new() -> Self {
        let mut hist = Self { descriptors: [GainDescriptor::default(); 24] };
        hist.initialize_gains();
        hist
    }

    /// 对应 `jocd_open`（`0x3AA8F4..0x3AA96C`）：仅重置 `exponent = 1` 与 `mantissa = 0.5`，保留透传字。
    pub fn initialize_gains(&mut self) {
        for d in &mut self.descriptors {
            d.exponent = 1;
            d.mantissa = 0.5;
        }
    }

    pub fn prepare(&mut self, incoming: &[GainDescriptor]) -> Result<()> {
        if incoming.len() > 6 {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC gain block count");
        }
        for (i, &d) in incoming.iter().enumerate() {
            if d.mantissa != 0.0 {
                self.descriptors[23] = d;
            }
            self.descriptors[6 + i] = self.descriptors[23];
        }
        for i in 0..incoming.len() {
            self.descriptors[17 + i] = self.descriptors[6 + i];
        }
        let level = |d: &GainDescriptor| -> f32 {
            let v = d.mantissa * output_gain_scale(d.exponent);
            clip_unit_fmin(v)
        };
        if level(&self.descriptors[5]) > level(&self.descriptors[6]) {
            self.descriptors[5] = self.descriptors[6];
            self.descriptors[16] = self.descriptors[5];
        }
        Ok(())
    }

    /// 对应 `mainprogram_process`（`0x38C8F0..0x38C984`）：渲染后左移固定长度历史并保留槽 23。
    pub fn advance(&mut self, blocks: usize) -> Result<()> {
        if blocks > 6 {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC gain advancement count");
        }
        let mut primary = [GainDescriptor::default(); 6];
        let mut mirrored = [GainDescriptor::default(); 5];
        primary.copy_from_slice(&self.descriptors[blocks..blocks + 6]);
        mirrored.copy_from_slice(&self.descriptors[12 + blocks..12 + blocks + 5]);
        self.descriptors[0..6].copy_from_slice(&primary);
        self.descriptors[12..17].copy_from_slice(&mirrored);
        Ok(())
    }

    /// 将主描述符序列施加到给定平面 PCM 上。
    pub fn apply_planar(&self, pcm: &mut [f32], channels: usize, blocks: usize) -> Result<()> {
        if blocks > 6 || channels == 0 || pcm.len() != channels * blocks * 256 {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC gain planar shape");
        }
        for channel in 0..channels {
            for b in 0..blocks {
                let old_d = self.descriptors[b];
                let new_d = self.descriptors[b + 1];
                let start = (channel * blocks + b) * 256;
                apply_output_gain(
                    &mut pcm[start..start + 256],
                    OutputGain { exponent: old_d.exponent, mantissa: old_d.mantissa },
                    OutputGain { exponent: new_d.exponent, mantissa: new_d.mantissa },
                    1,
                )?;
            }
        }
        Ok(())
    }
}

/// 恢复帧使用的 PCM 路由类型：基础通路平面绝不可套用旧的 OAM 对象分配。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PcmRoute {
    #[default]
    Objects,
    Base,
}

/// `JocPcmRecovery::process` 输出的单帧恢复结果。
#[derive(Clone, Debug, Default)]
pub struct RecoveredPcmFrame {
    pub planar: Vec<f32>,
    pub route: PcmRoute,
    pub channels: usize,
    pub mode: u32,
}

/// 对应 `jocd_process_one_frame` 的六块 PCM 恢复总控状态机。
///
/// 协调对象重建、短时元数据保持、基础 1217 样本延迟通路过渡以及延迟输出增益。
pub struct JocPcmRecovery {
    objects: JocPcmReconstructor,
    base: BasePcmDelay,
    gains: GainHistory,
    state: u32,
    blocks: u32,
    previous_status: u32,
    object_channels: usize,
    failed: bool,
}

impl Default for JocPcmRecovery {
    fn default() -> Self {
        Self::new()
    }
}

impl JocPcmRecovery {
    pub fn new() -> Self {
        Self {
            objects: JocPcmReconstructor::new(),
            base: BasePcmDelay::new(),
            gains: GainHistory::new(),
            state: 0,
            blocks: 0,
            previous_status: 0,
            object_channels: 0,
            failed: false,
        }
    }

    pub fn reset(&mut self) {
        self.objects.reset();
        self.base.reset();
        self.gains = GainHistory::new();
        self.state = 0;
        self.blocks = 0;
        self.previous_status = 0;
        self.object_channels = 0;
        self.failed = false;
    }

    pub fn process(
        &mut self,
        packet: PacketClassification,
        parameters: Option<&ParameterFrame>,
        base: &[f32],
        gains: Option<&[GainDescriptor; 6]>,
        parser_clip_gain: Option<u32>,
    ) -> Result<RecoveredPcmFrame> {
        let mut out = RecoveredPcmFrame::default();
        self.process_into(packet, parameters, base, gains, parser_clip_gain, &mut out)?;
        Ok(out)
    }

    /// 零堆分配版本：复用调用方持有的 `RecoveredPcmFrame` 平面缓冲。
    pub fn process_into(
        &mut self,
        packet: PacketClassification,
        parameters: Option<&ParameterFrame>,
        base: &[f32],
        gains: Option<&[GainDescriptor; 6]>,
        parser_clip_gain: Option<u32>,
        result: &mut RecoveredPcmFrame,
    ) -> Result<()> {
        if self.failed {
            return fail(ErrorKind::State, "joc_dec", "Reset JOC recovery after failure");
        }
        let base_channels = base.len() / FRAME_SAMPLES;
        if (base_channels != 6 && base_channels != 8) || base.len() != base_channels * FRAME_SAMPLES {
            return fail(
                ErrorKind::InvalidArgument,
                "joc_dec",
                "JOC recovery requires six or eight base planes",
            );
        }
        if packet.input_status != 0
            && packet.input_status != 5
            && packet.input_status != 6
            && packet.input_status != 7
        {
            return fail(
                ErrorKind::InvalidArgument,
                "joc_dec",
                "Unsupported JOC packet classification",
            );
        }
        if packet.input_status == 0 && (!packet.pass_joc || parameters.is_none()) {
            return fail(
                ErrorKind::InvalidArgument,
                "joc_dec",
                "Valid JOC packet requires parameters",
            );
        }

        if let Err(err) = self.process_inner(packet, parameters, base, base_channels, gains, parser_clip_gain, result) {
            self.failed = true;
            return Err(err);
        }
        Ok(())
    }

    fn process_inner(
        &mut self,
        packet: PacketClassification,
        parameters: Option<&ParameterFrame>,
        base: &[f32],
        base_channels: usize,
        gains: Option<&[GainDescriptor; 6]>,
        parser_clip_gain: Option<u32>,
        result: &mut RecoveredPcmFrame,
    ) -> Result<()> {
        // 状态 6 来自参数解析器错误而非传输层输入：前序为基础态时不得重映射为缺失（5）。
        let parser_failure = packet.input_status == 6;
        // 原生实现在缺失（5）后的下一帧存在载荷解析前复位；即使该返回载荷语法出错也须复位。
        if self.state != 0 && self.previous_status == 5 && (packet.input_status == 0 || parser_failure)
        {
            self.objects.reset_after_absence();
            self.object_channels = 0;
            self.blocks = 0;
        }

        let input = if parser_failure {
            MetadataInputDecision {
                status: 6,
                payload_bytes: 0,
                reuse_metadata: self.object_channels != 0,
                base_metadata: false,
                decode_candidate: true,
                force_decode: false,
                map_parser_error_to_loss: true,
            }
        } else {
            select_metadata_input(
                packet.pass_joc && parameters.is_some(),
                0,
                packet.input_status,
                self.state,
                1,
                false,
            )?
        };

        // 0x3AAE1C：未进入元数据解码时初始模式为 4；无历史对象且进入解析失败时启动态用 4、已运行态用 5。
        let initial_mode = if input.can_decode(6) && input.status != 0 && self.object_channels == 0
        {
            if self.state != 0 { 5 } else { 4 }
        } else if input.can_decode(6) {
            0
        } else {
            4
        };

        let decision = select_recovery(
            input.status,
            if input.reuse_metadata { 6 } else { input.status },
            self.state,
            6,
            self.blocks,
            initial_mode,
        )?;

        // 解析器入口默认将 ClipGain 设为 128，若后续步骤报错则保留已消费的 8-bit 编码。
        if parser_failure && self.object_channels != 0 {
            let code = parser_clip_gain.unwrap_or(128);
            self.objects.update_retained_clip_gain(code)?;
            // 基础模式 1 下虽不跑对象 QMF 合成，但原生处理器仍推进 ClipGain 历史。
            if decision.mode == 1 {
                self.objects.advance_clip_gain_without_pcm(code)?;
            }
        }

        result.route = PcmRoute::Objects;
        result.channels = 0;
        result.mode = decision.mode;

        if input.status == 0 {
            // 0x3AAA98..0x3AAB78：即使当前输出处于基础过渡模式 2，返回的首个有效帧仍须预热重建器。
            let params = parameters.expect("validated valid JOC packet carries parameters");
            let need = (params.object_count + 1) * FRAME_SAMPLES;
            if result.planar.len() != need {
                result.planar.resize(need, 0.0);
            }
            self.objects.process_frame_into(params, base, &mut result.planar)?;
            self.object_channels = params.object_count + 1;
        } else if decision.mode == 0 {
            let need = self.object_channels * FRAME_SAMPLES;
            if result.planar.len() != need {
                result.planar.resize(need, 0.0);
            }
            self.objects.process_retained_into(base, &mut result.planar)?;
        } else if input.reuse_metadata && self.object_channels != 0 && decision.mode == 3 {
            self.objects.advance_metadata_loss_transition(base)?;
        } else if input.status == 5 && self.state == 1 && self.object_channels != 0 {
            self.objects.flush_absent_metadata(base)?;
        }

        if (1..=4).contains(&decision.mode) {
            result.route = PcmRoute::Base;
            result.channels = base_channels;
            result.planar.resize(base.len(), 0.0);
            self.base.read(base, base_channels, &mut result.planar)?;
        } else if decision.mode == 5 {
            // 0x3AA988 模式 5 清零全部输出平面；首帧有效参数到达前仅有 1 路 LFE。
            result.channels = if self.object_channels != 0 { self.object_channels } else { 1 };
            let need = result.channels * FRAME_SAMPLES;
            result.planar.resize(need, 0.0);
            result.planar.fill(0.0);
        } else {
            result.channels = self.object_channels;
        }

        self.base.retain(base, base_channels)?;
        if let Some(incoming) = gains {
            self.gains.prepare(incoming)?;
            self.gains.apply_planar(&mut result.planar, result.channels, 6)?;
            self.gains.advance(6)?;
        }

        self.state = decision.next_state;
        self.blocks = decision.accumulated_blocks;
        self.previous_status = input.status;
        Ok(())
    }
}
