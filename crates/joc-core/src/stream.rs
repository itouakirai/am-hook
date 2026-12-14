//! 统一流式 E-AC-3 JOC（Dolby Atmos）解码与多引擎渲染流。
//!
//! 同时支持两条输入路径（共用同一套移植自 PR #18 的纯 Rust JOC 重建器与下游渲染器）：
//! - **实时自解码路径（`push_packet`）**：直接送入原始 E-AC-3 syncframe（单独立 5.1 或配对 5.1+7.1），
//!   由内置无 FFmpeg 纯 Rust E-AC-3 解码器完成 CRC 校验、受保护 EMDF 提取、延迟 DRC 增益与 JOC 恢复重建，
//!   并将 1473 样本解码器前导延迟对齐到输出 0 时刻。
//! - **合成床测试路径（`push_eac3` + `push_pcm` + `flush_pending`）**：供离线元数据夹具
//!   （`joc_fixture.eac3` + 合成正弦床）使用，同样走新版 PR #18 JOC 64 带 QMF 对象重建。

use std::collections::VecDeque;

use crate::apple::AppleRuntime;
use crate::binaural::{BinauralRuntime, Controls, Scene};
use crate::eac3_dec::{
    parse_frame_header, verify_frame_crc, EncodedSubstreamFrame, NativeTimeSlicePcmDecoder,
    SubstreamIdentity, TimeSliceCollector, TimeSliceStatus,
};
use crate::emdf_v2::{
    inspect_raw_emdf_frame, COMPANION_PAYLOAD_ID, JOC_PARAMETER_PAYLOAD_ID,
};
use crate::joc_dec::{
    decode_parameter_frame, JocPcmReconstructor, JocPcmRecovery, ParameterFrame, PcmRoute,
};
use crate::jochrtf::{self, Field};
use crate::oamd::{self, OamdUpdate};
use crate::rosella::RosellaRuntime;
use crate::rosella_model;
use crate::speaker::Speaker20;
use crate::{fail, ErrorKind, Result, FRAME_SAMPLES, OUTPUT_CHANNELS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Speaker20,
    Binaural,
    Rosella,
    Apple,
    /// 输出重建后的 16 路对象平面浮点（`[16][1536]`），供比对工具使用。
    Objects16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinauralProfile {
    Near = 0,
    Mid = 1,
    Far = 2,
}

pub struct StreamConfig {
    pub mode: Mode,
    pub gain_db: f64,
    pub object_delay_samples: u32,
    pub tail_seconds: f64,
    pub binaural_profile: BinauralProfile,
    /// 耳机渲染模型字节（`.jochrtf` / `.personalized_headphone` / `.appleir`）；Speaker 2.0 可为空。
    pub hrtf: Option<Vec<u8>>,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            mode: Mode::Speaker20,
            gain_db: 0.0,
            object_delay_samples: 1473,
            tail_seconds: 5.0,
            binaural_profile: BinauralProfile::Mid,
            hrtf: None,
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct StreamInfo {
    pub frames_in: u64,
    pub frames_out: u64,
    pub samples_in: u64,
    pub samples_out: u64,
    pub output_channels: u32,
    pub missing_joc_frames: u64,
    pub objects_clamped_frames: u64,
    pub chanmap_pair_mismatch_frames: u64,
    pub bed_mask_mismatch_frames: u64,
    pub oamd_payloads: u64,
    pub peak: f64,
    pub over_unity: u64,
    pub non_finite: u64,
    pub ended: bool,
}

/// 合成床路径缓存的单帧元数据条目。
struct FixtureFrameMetadata {
    seen_streams: Vec<(u32, u32)>,
    params: Option<ParameterFrame>,
    has_joc: bool,
    has_update: bool,
    update: OamdUpdate,
    oam_payload: Option<Vec<u8>>,
    outer_offset: i64,
}

impl FixtureFrameMetadata {
    fn new() -> Self {
        Self {
            seen_streams: Vec::new(),
            params: None,
            has_joc: false,
            has_update: false,
            update: OamdUpdate::new(),
            oam_payload: None,
            outer_offset: 0,
        }
    }
}

pub struct Stream {
    config: StreamConfig,
    gain: f32,
    // ---- 实时自解码 E-AC-3 + JOC 恢复路径 ----
    collector: TimeSliceCollector,
    eac3_decoder: NativeTimeSlicePcmDecoder,
    joc_recovery: JocPcmRecovery,
    packet_mode_started: bool,
    verified_startup: bool,
    packet_output_skip: usize,
    // ---- 合成床离线测试路径（push_eac3 + push_pcm） ----
    raw_eac3_buf: Vec<u8>,
    pending_fixture: FixtureFrameMetadata,
    fixture_queue: VecDeque<FixtureFrameMetadata>,
    bed_pending: Vec<f32>,
    bed_read_offset: usize,
    bed_input_channels: usize,
    bed_planar: Vec<f32>,
    fixture_reconstructor: JocPcmReconstructor,
    fixture_last_objects: usize,
    // ---- 共享对象与下游渲染器 ----
    speaker: Speaker20,
    binaural: Option<BinauralRuntime>,
    rosella: Option<RosellaRuntime>,
    apple: Option<AppleRuntime>,
    objects16: Vec<f32>,
    output: Vec<f32>,
    read_offset: usize,
    objects_queue: Vec<f32>,
    info: StreamInfo,
}

impl Stream {
    pub fn new(config: StreamConfig) -> Result<Self> {
        let gain = 10f64.powf(config.gain_db / 20.0) as f32;
        let binaural = if config.mode == Mode::Binaural {
            let Some(bytes) = config.hrtf.as_deref() else {
                return fail(
                    ErrorKind::HrtfNotFound,
                    "render",
                    "binaural playback needs a compiled .jochrtf file",
                );
            };
            let field: Field = jochrtf::load_jochrtf(bytes)?;
            let kernels = jochrtf::builtin_kernels();
            let mut runtime = BinauralRuntime::new();
            runtime.open(&field, &kernels, config.binaural_profile as u32)?;
            Some(runtime)
        } else {
            None
        };
        let rosella = if config.mode == Mode::Rosella {
            let Some(bytes) = config.hrtf.as_deref() else {
                return fail(
                    ErrorKind::HrtfNotFound,
                    "render",
                    "Rosella playback needs a .personalized_headphone model",
                );
            };
            let model = rosella_model::load_personalized_headphone(bytes)?;
            let runtime = RosellaRuntime::open(model, config.binaural_profile as u32)?;
            Some(runtime)
        } else {
            None
        };
        let apple = if config.mode == Mode::Apple {
            let Some(bytes) = config.hrtf.as_deref() else {
                return fail(
                    ErrorKind::HrtfNotFound,
                    "render",
                    "Apple Spatial playback needs a compiled .appleir preset pack",
                );
            };
            Some(AppleRuntime::open(bytes)?)
        } else {
            None
        };
        Ok(Self {
            config,
            gain,
            collector: TimeSliceCollector::default(),
            eac3_decoder: NativeTimeSlicePcmDecoder::default(),
            joc_recovery: JocPcmRecovery::new(),
            packet_mode_started: false,
            verified_startup: false,
            packet_output_skip: 0,
            raw_eac3_buf: Vec::new(),
            pending_fixture: FixtureFrameMetadata::new(),
            fixture_queue: VecDeque::new(),
            bed_pending: Vec::new(),
            bed_read_offset: 0,
            bed_input_channels: 0,
            bed_planar: Vec::new(),
            fixture_reconstructor: JocPcmReconstructor::new(),
            fixture_last_objects: 0,
            speaker: Speaker20::new(),
            binaural,
            rosella,
            apple,
            objects16: vec![0.0; OUTPUT_CHANNELS * FRAME_SAMPLES],
            output: Vec::new(),
            read_offset: 0,
            objects_queue: Vec::new(),
            info: StreamInfo { output_channels: 2, ..StreamInfo::default() },
        })
    }

    pub fn info(&self) -> StreamInfo {
        self.info
    }

    /// 更新输出增益（dB），自下一渲染帧起生效。
    pub fn set_gain_db(&mut self, gain_db: f64) {
        self.config.gain_db = gain_db;
        self.gain = 10f64.powf(gain_db / 20.0) as f32;
    }

    /// 交互式双耳控制（头部朝向、听者站位、聚焦、高度与 16 路独奏/静音增益）；Speaker 2.0 忽略。
    pub fn set_controls(&mut self, controls: &Controls) {
        if let Some(binaural) = self.binaural.as_mut() {
            binaural.set_controls(controls);
        }
        if let Some(rosella) = self.rosella.as_mut() {
            rosella.set_controls(controls);
        }
        if let Some(apple) = self.apple.as_mut() {
            apple.set_slot_gains(&controls.gains);
        }
    }

    pub fn controls(&self) -> Option<Controls> {
        if let Some(binaural) = self.binaural.as_ref() {
            return Some(binaural.controls());
        }
        if let Some(rosella) = self.rosella.as_ref() {
            return Some(rosella.controls());
        }
        self.apple.as_ref().map(|apple| Controls {
            gains: apple.slot_gains(),
            ..Controls::default()
        })
    }

    pub fn is_apple(&self) -> bool {
        self.apple.is_some()
    }

    pub fn set_apple_pose(&mut self, yaw: f64, pitch: f64, roll: f64) -> Result<()> {
        if let Some(apple) = self.apple.as_mut() {
            apple.set_pose(yaw as f32, pitch as f32, roll as f32)?;
        }
        Ok(())
    }

    pub fn set_apple_layers(&mut self, mask: u32) {
        if let Some(apple) = self.apple.as_mut() {
            apple.set_layers(mask);
        }
    }

    pub fn write_apple_scene(&self, out: &mut [f32; 64]) -> bool {
        self.apple.as_ref().is_some_and(|apple| apple.write_scene(out))
    }

    pub fn take_scene(&mut self) -> Option<Scene> {
        if let Some(binaural) = self.binaural.as_mut() {
            return Some(binaural.take_scene());
        }
        self.rosella.as_mut().map(RosellaRuntime::take_scene)
    }

    pub fn reset(&mut self) {
        self.collector.reset();
        self.eac3_decoder.reset();
        self.joc_recovery.reset();
        self.packet_mode_started = false;
        self.verified_startup = false;
        self.packet_output_skip = 0;

        self.raw_eac3_buf.clear();
        self.pending_fixture = FixtureFrameMetadata::new();
        self.fixture_queue.clear();
        self.bed_pending.clear();
        self.bed_read_offset = 0;
        self.bed_input_channels = 0;
        self.bed_planar.clear();
        self.fixture_reconstructor.reset();
        self.fixture_last_objects = 0;

        self.output.clear();
        self.read_offset = 0;
        self.objects_queue.clear();
        self.objects16.fill(0.0);
        self.speaker.reset();
        if let Some(binaural) = self.binaural.as_mut() {
            binaural.reset();
        }
        if let Some(rosella) = self.rosella.as_mut() {
            rosella.reset();
        }
        if let Some(apple) = self.apple.as_mut() {
            apple.reset();
        }
        self.info.frames_in = 0;
        self.info.frames_out = 0;
        self.info.samples_in = 0;
        self.info.samples_out = 0;
        self.info.missing_joc_frames = 0;
        self.info.oamd_payloads = 0;
        self.info.ended = false;
    }

    // -----------------------------------------------------------------------
    // 实时自解码路径：push_packet（单 MP4 样本含全部子流 syncframe）
    // -----------------------------------------------------------------------

    /// 送入一个完整的 E-AC-3 访问单元（1 个独立 syncframe，或独立 + 依赖-0 syncframe），
    /// 直接在 Rust 内完成 E-AC-3 解码、受保护 EMDF 校验、JOC 对象重建与目标渲染。
    pub fn push_packet(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if !self.packet_mode_started {
            self.packet_mode_started = true;
            let delay = self.config.object_delay_samples as usize;
            if let Some(apple) = self.apple.as_mut() {
                apple.set_oar_priming(delay);
                self.packet_output_skip = 0;
            } else if self.config.mode == Mode::Objects16 {
                self.packet_output_skip = 0;
            } else {
                self.packet_output_skip = delay;
            }
        }
        let mut offset = 0usize;
        while offset < data.len() {
            let rem = &data[offset..];
            if rem.len() < 6 || rem[0] != 0x0b || rem[1] != 0x77 {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Invalid E-AC-3 syncframe");
            }
            let size = 2 * (1 + (((rem[2] & 7) as usize) << 8 | rem[3] as usize));
            if size < 7 || size > rem.len() {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Truncated E-AC-3 syncframe");
            }
            let frame_bytes = &rem[..size];
            offset += size;

            let mut frame = EncodedSubstreamFrame {
                bytes: frame_bytes.to_vec(),
                identity: None,
                sample_rate: 0,
                blocks: 0,
                header_valid: verify_frame_crc(frame_bytes),
                coherent: true,
            };
            if frame.header_valid {
                let h = parse_frame_header(frame_bytes)?;
                if h.bytes != frame_bytes.len()
                    || h.stream_type > 1
                    || h.substream != 0
                    || h.sample_rate != 48000
                    || h.samples() != FRAME_SAMPLES
                {
                    return fail(ErrorKind::LayoutUnsupported, "eac3", "Unsupported live Atmos frame");
                }
                frame.identity = Some(SubstreamIdentity {
                    stype: h.stream_type as u16,
                    id: h.substream as u16,
                });
                frame.sample_rate = h.sample_rate;
                frame.blocks = 6;
            }
            if self.collector.push(frame)? != TimeSliceStatus::Ok {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Unidentified live Atmos frame");
            }
            if self.collector.ready() {
                self.render_collected_slice()?;
            }
        }
        // 一个 MP4 样本边界即完整时间片边界，立刻排空以避免额外帧延迟
        if self.collector.finish() {
            self.render_collected_slice()?;
        }
        Ok(())
    }

    fn render_collected_slice(&mut self) -> Result<()> {
        let slice = self.collector.take()?;
        let Some(indep) = slice.programs[0].independent.as_ref() else {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "Live Atmos group has no independent frame");
        };
        if !slice.valid || !indep.coherent {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "Incoherent live Atmos group");
        }
        let mut bytes = Vec::with_capacity(
            indep.bytes.len() + slice.programs[0].dependent[0].as_ref().map_or(0, |d| d.bytes.len()),
        );
        let mut sizes = Vec::with_capacity(2);
        bytes.extend_from_slice(&indep.bytes);
        sizes.push(indep.bytes.len());
        if let Some(dep) = slice.programs[0].dependent[0].as_ref() {
            if !dep.coherent {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Incoherent live Atmos group");
            }
            bytes.extend_from_slice(&dep.bytes);
            sizes.push(dep.bytes.len());
        }

        let base = self.eac3_decoder.decode_collected(&bytes, &sizes, true)?;
        if !self.verified_startup && (!base.has_parameters || !base.has_objects) {
            return fail(
                ErrorKind::JocSyntax,
                "joc",
                "Live Atmos requires verified JOC and object metadata at startup",
            );
        }
        self.verified_startup = true;

        if !base.has_parameters {
            self.info.missing_joc_frames += 1;
        }
        if base.has_objects {
            self.info.oamd_payloads += 1;
        }

        let recovered = self.joc_recovery.process(
            base.packet,
            if base.has_parameters { base.parameters.as_ref() } else { None },
            &base.planar,
            base.deferred_gains.as_ref(),
            base.parser_clip_gain,
        )?;
        let base_transition = recovered.route == PcmRoute::Base;
        let verified_base_companion =
            base_transition && base.packet.input_status == 5 && base.packet.pass_companion;
        let verified_parser_companion =
            base.packet.input_status == 6 && base.packet.pass_companion && recovered.mode != 5;
        let silence = !base.has_objects
            || recovered.mode == 5
            || (!base_transition && !base.has_parameters && !verified_parser_companion)
            || (base.packet.input_status != 0
                && !verified_base_companion
                && !verified_parser_companion);

        if let Some(apple) = self.apple.as_mut() {
            if silence {
                apple.submit_silence_frame(self.gain);
            } else if base_transition {
                let oam_bytes = base.oam_payload.as_deref().ok_or_else(|| {
                    crate::Error::new(ErrorKind::State, "apple", "Missing OAM payload on base transition")
                })?;
                apple.submit_base_frame(
                    &recovered.planar,
                    recovered.channels,
                    oam_bytes,
                    base.oam_sample_offset,
                    self.config.object_delay_samples,
                    self.gain,
                )?;
            } else {
                self.objects16.fill(0.0);
                let copy_n = self.objects16.len().min(recovered.planar.len());
                self.objects16[..copy_n].copy_from_slice(&recovered.planar[..copy_n]);
                let n_objects = recovered.channels.saturating_sub(1);
                apple.submit_frame(
                    &self.objects16,
                    n_objects,
                    base.oam_payload.as_deref(),
                    base.oam_sample_offset,
                    self.config.object_delay_samples,
                    self.gain,
                )?;
            }
            let mut rendered = Vec::new();
            apple.take_output(&mut rendered);
            self.info.samples_out += (rendered.len() / 2) as u64;
            self.output.extend_from_slice(&rendered);
            self.info.frames_in += 1;
            self.info.frames_out += 1;
            self.info.samples_in += FRAME_SAMPLES as u64;
            return Ok(());
        }

        // Speaker 2.0 / SADIE II / Dolby Rosella / Objects16
        self.objects16.fill(0.0);
        if !silence {
            let copy_n = self.objects16.len().min(recovered.planar.len());
            self.objects16[..copy_n].copy_from_slice(&recovered.planar[..copy_n]);
            if self.gain != 1.0 && self.config.mode != Mode::Objects16 {
                for v in &mut self.objects16[..copy_n] {
                    *v *= self.gain;
                }
            }
        }
        let update = if !silence {
            base.oam_payload
                .as_deref()
                .map(oamd::parse_id11)
                .transpose()?
        } else {
            None
        };
        let outer_offset = i64::from(base.oam_sample_offset);
        self.render_non_apple_objects(update.as_ref(), outer_offset)?;
        self.info.frames_in += 1;
        self.info.samples_in += FRAME_SAMPLES as u64;
        Ok(())
    }

    fn push_stereo_f64(&mut self, samples: &[f64]) {
        let frames = samples.len() / 2;
        let skip = self.packet_output_skip.min(frames);
        self.packet_output_skip -= skip;
        if skip < frames {
            let slice = &samples[skip * 2..];
            self.output.reserve(slice.len());
            for &value in slice {
                self.output.push(value as f32);
            }
            self.info.samples_out += (frames - skip) as u64;
        }
    }

    fn render_non_apple_objects(&mut self, update: Option<&OamdUpdate>, outer_offset: i64) -> Result<()> {
        let frames_out = self.info.frames_out;
        if self.config.mode == Mode::Objects16 {
            self.objects_queue.extend_from_slice(&self.objects16);
            self.info.frames_out += 1;
            return Ok(());
        }
        if let Some(binaural) = self.binaural.as_mut() {
            binaural.submit_frame(
                &self.objects16,
                update,
                frames_out as i64,
                outer_offset,
                i64::from(self.config.object_delay_samples),
            )?;
            let mut rendered = Vec::new();
            binaural.take_output(&mut rendered);
            self.push_stereo_f64(&rendered);
        } else if let Some(rosella) = self.rosella.as_mut() {
            rosella.submit_frame(
                &self.objects16,
                update,
                frames_out as i64,
                outer_offset,
                i64::from(self.config.object_delay_samples),
            )?;
            let mut rendered = Vec::new();
            rosella.take_output(&mut rendered);
            self.push_stereo_f64(&rendered);
        } else {
            let mut buffer = vec![0.0f64; FRAME_SAMPLES * 2];
            self.speaker.process(&self.objects16, update, &mut buffer);
            self.push_stereo_f64(&buffer);
        }
        self.info.frames_out += 1;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 合成床离线测试路径：push_eac3 + push_pcm + flush_pending
    // -----------------------------------------------------------------------

    /// 送入元数据夹具的 E-AC-3 syncframe（配合 `push_pcm` 提供合成 5.1/7.1 床声道）。
    pub fn push_eac3(&mut self, data: &[u8]) -> Result<()> {
        self.raw_eac3_buf.extend_from_slice(data);
        let mut consumed = 0usize;
        while self.raw_eac3_buf.len() - consumed >= 7 {
            let rem = &self.raw_eac3_buf[consumed..];
            if rem[0] != 0x0b || rem[1] != 0x77 {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Missing E-AC-3 syncword");
            }
            let h = parse_frame_header(rem)?;
            if h.bytes > rem.len() {
                break;
            }
            let frame_bytes = rem[..h.bytes].to_vec();
            consumed += h.bytes;
            self.accept_fixture_frame(h.stream_type, h.substream, &frame_bytes)?;
        }
        if consumed != 0 {
            self.raw_eac3_buf.drain(..consumed);
        }
        self.process_ready_fixture_frames()
    }

    fn accept_fixture_frame(&mut self, stream_type: u32, substream: u32, bytes: &[u8]) -> Result<()> {
        if self.pending_fixture.seen_streams.contains(&(stream_type, substream)) {
            self.flush_pending_fixture_frame();
        }
        self.pending_fixture.seen_streams.push((stream_type, substream));

        let Some(container) = inspect_raw_emdf_frame(bytes)? else {
            return Ok(());
        };
        let Some(joc_payload) = container.find(JOC_PARAMETER_PAYLOAD_ID) else {
            return Ok(());
        };
        let params = decode_parameter_frame(&joc_payload.data)?;
        self.pending_fixture.params = Some(params);
        self.pending_fixture.has_joc = true;
        if let Some(oam) = container.find(COMPANION_PAYLOAD_ID) {
            if self.config.mode == Mode::Apple {
                self.pending_fixture.oam_payload = Some(oam.data.clone());
                self.pending_fixture.has_update = true;
                self.pending_fixture.outer_offset = oam.sample_offset.unwrap_or(0) as i64;
            } else {
                let update = oamd::parse_id11(&oam.data)?;
                self.pending_fixture.update = update;
                self.pending_fixture.has_update = true;
                self.pending_fixture.outer_offset = oam.sample_offset.unwrap_or(0) as i64;
            }
        }
        Ok(())
    }

    fn flush_pending_fixture_frame(&mut self) {
        if self.pending_fixture.seen_streams.is_empty() {
            return;
        }
        let entry = core::mem::replace(&mut self.pending_fixture, FixtureFrameMetadata::new());
        if !entry.has_joc {
            self.info.missing_joc_frames += 1;
        }
        if entry.has_update {
            self.info.oamd_payloads += 1;
        }
        self.fixture_queue.push_back(entry);
    }

    /// 送入交错的 6 声道（5.1）或 8 声道（7.1）核心床 PCM（供离线合成床测试使用）。
    pub fn push_pcm(&mut self, interleaved: &[f32], channels: usize) -> Result<()> {
        if channels != 6 && channels != 8 {
            return fail(
                ErrorKind::InvalidArgument,
                "dsp",
                format!("the core PCM must be interleaved as 6 or 8 channels, got {channels}"),
            );
        }
        if self.bed_input_channels == 0 {
            self.bed_input_channels = channels;
        } else if self.bed_input_channels != channels {
            return fail(
                ErrorKind::InvalidArgument,
                "dsp",
                format!(
                    "the core PCM channel count changed from {} to {channels}",
                    self.bed_input_channels
                ),
            );
        }
        self.bed_pending.extend_from_slice(interleaved);
        self.process_ready_fixture_frames()
    }

    fn process_ready_fixture_frames(&mut self) -> Result<()> {
        let channels = self.bed_input_channels;
        if channels == 0 {
            return Ok(());
        }
        while self.bed_pending.len() - self.bed_read_offset >= FRAME_SAMPLES * channels
            && !self.fixture_queue.is_empty()
        {
            let entry = self.fixture_queue.pop_front().unwrap();
            self.bed_planar.clear();
            self.bed_planar.resize(channels * FRAME_SAMPLES, 0.0);
            let bed = &self.bed_pending[self.bed_read_offset..];
            for sample in 0..FRAME_SAMPLES {
                for ch in 0..channels {
                    self.bed_planar[ch * FRAME_SAMPLES + sample] = bed[sample * channels + ch];
                }
            }
            self.bed_read_offset += FRAME_SAMPLES * channels;
            self.compact_bed_pending();

            self.objects16.fill(0.0);
            let n_objects = if let Some(params) = entry.params.as_ref() {
                let rebuilt = self.fixture_reconstructor.process(params, &self.bed_planar)?;
                let copy_n = self.objects16.len().min(rebuilt.len());
                self.objects16[..copy_n].copy_from_slice(&rebuilt[..copy_n]);
                self.fixture_last_objects = params.object_count;
                params.object_count
            } else if self.fixture_last_objects != 0
                && self.fixture_reconstructor.retained_blocks() < 30
            {
                let rebuilt = self.fixture_reconstructor.process_retained_metadata(&self.bed_planar)?;
                let copy_n = self.objects16.len().min(rebuilt.len());
                self.objects16[..copy_n].copy_from_slice(&rebuilt[..copy_n]);
                self.fixture_last_objects
            } else {
                0
            };
            if n_objects != 0
                && self.config.mode != Mode::Apple
                && self.config.mode != Mode::Objects16
                && self.gain != 1.0
            {
                for v in &mut self.objects16 {
                    *v *= self.gain;
                }
            }

            if let Some(apple) = self.apple.as_mut() {
                apple.submit_frame(
                    &self.objects16,
                    n_objects,
                    entry.oam_payload.as_deref(),
                    entry.outer_offset.max(0) as u32,
                    self.config.object_delay_samples,
                    self.gain,
                )?;
                let mut rendered = Vec::new();
                apple.take_output(&mut rendered);
                self.info.samples_out += (rendered.len() / 2) as u64;
                self.output.extend_from_slice(&rendered);
                self.info.frames_out += 1;
            } else {
                let update = if entry.has_update { Some(&entry.update) } else { None };
                self.render_non_apple_objects(update, entry.outer_offset)?;
            }
            self.info.frames_in += 1;
            self.info.samples_in += FRAME_SAMPLES as u64;
        }
        Ok(())
    }

    fn compact_bed_pending(&mut self) {
        if self.bed_read_offset == 0 {
            return;
        }
        if self.bed_read_offset == self.bed_pending.len() {
            self.bed_pending.clear();
            self.bed_read_offset = 0;
        } else if self.bed_read_offset >= 1 << 20 {
            self.bed_pending.drain(..self.bed_read_offset);
            self.bed_read_offset = 0;
        }
    }

    // -----------------------------------------------------------------------
    // 输出拉取与流结束
    // -----------------------------------------------------------------------

    /// 取出整帧重建后的 16 路对象（`[16][1536]` 平面）。
    pub fn pull_objects16(&mut self, out: &mut [f32]) -> Result<usize> {
        let available = self.objects_queue.len() / OUTPUT_CHANNELS;
        let count = available.min(out.len() / OUTPUT_CHANNELS) * OUTPUT_CHANNELS;
        if count != 0 {
            out[..count].copy_from_slice(&self.objects_queue[..count]);
            self.objects_queue.drain(..count);
        }
        Ok(count / OUTPUT_CHANNELS)
    }

    /// 取出交错立体声浮点样本（最多 `frames` 帧），返回实际写入帧数。
    pub fn pull(&mut self, out: &mut [f32], frames: usize) -> Result<usize> {
        let available = (self.output.len() - self.read_offset) / 2;
        let count = available.min(frames);
        if count != 0 {
            let start = self.read_offset;
            let end = start + count * 2;
            out[..count * 2].copy_from_slice(&self.output[start..end]);
            for value in &out[..count * 2] {
                let magnitude = f64::from(value.abs());
                if !value.is_finite() {
                    self.info.non_finite += 1;
                } else {
                    if magnitude > self.info.peak {
                        self.info.peak = magnitude;
                    }
                    if magnitude > 1.0 {
                        self.info.over_unity += 1;
                    }
                }
            }
            self.read_offset = end;
            if self.read_offset == self.output.len() {
                self.output.clear();
                self.read_offset = 0;
            } else if self.read_offset >= 1 << 20 {
                self.output.drain(..self.read_offset);
                self.read_offset = 0;
            }
        }
        Ok(count)
    }

    pub fn buffered_frames(&self) -> usize {
        (self.output.len() - self.read_offset) / 2
    }

    /// 在分段边界冲刷待组帧数据（不结束流）。
    pub fn flush_pending(&mut self) -> Result<()> {
        if self.collector.finish() {
            self.render_collected_slice()?;
        }
        self.flush_pending_fixture_frame();
        self.process_ready_fixture_frames()
    }

    /// 输入结束：冲刷最后一帧以及耳机空间渲染器的房间尾音。
    pub fn flush(&mut self) -> Result<()> {
        self.flush_pending()?;
        if let Some(binaural) = self.binaural.as_mut() {
            let capacity = binaural.finish_capacity(self.config.tail_seconds);
            let mut tail = Vec::new();
            binaural.finish(capacity, &mut tail)?;
            if !tail.is_empty() {
                self.push_stereo_f64(&tail);
            }
        } else if let Some(rosella) = self.rosella.as_mut() {
            let capacity = rosella.finish_capacity(self.config.tail_seconds);
            let mut tail = Vec::new();
            rosella.finish(capacity, &mut tail)?;
            if !tail.is_empty() {
                self.push_stereo_f64(&tail);
            }
        } else if let Some(apple) = self.apple.as_mut() {
            apple.finish(self.gain);
            let mut tail = Vec::new();
            apple.take_output(&mut tail);
            self.output.extend_from_slice(&tail);
        }
        self.info.ended = true;
        Ok(())
    }

    pub fn tail_capacity(&self) -> u32 {
        if let Some(runtime) = self.binaural.as_ref() {
            return runtime.finish_capacity(self.config.tail_seconds);
        }
        if let Some(runtime) = self.rosella.as_ref() {
            return runtime.finish_capacity(self.config.tail_seconds);
        }
        self.apple
            .as_ref()
            .map(AppleRuntime::drain_capacity)
            .unwrap_or(0)
    }
}
