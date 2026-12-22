//! Apple 空间音频 Atmos 耳机渲染运行时（纯 Rust 移植自 PR #18 `vendor/apple-spatial/`）。
//!
//! 复用 `joc-core` 已完成的 E-AC-3 JOC 64 带 QMF 16 路对象重建，接续完整 Apple 管线：
//!   OAM（EMDF ID11）+ 16 路对象 → Apple OAR 7.1.4 扬声器渲染与限幅
//!   → Apple HeadphoneSpatialRenderer（HRIR 直达 + BRIR 早反射 + 后期混响 + 头部旋转）
//!   → Apple HeadphoneDynamicsPipeline48（响度归一化 + ControlFreak 真峰值限幅）→ 立体声输出。

#![allow(clippy::excessive_precision)]

pub mod dsp;
pub mod dynamics;
pub mod headphone;
pub mod isf_tables;
pub mod oam;
pub mod oar;
pub mod pack;
pub mod panning;
pub mod scotty;
pub mod stereo;

use std::f32::consts::PI as PI_F32;

use crate::{fail, ErrorKind, Result, FRAME_SAMPLES, OUTPUT_CHANNELS};
use dsp::listener_rotation_from_degrees;
use dynamics::HeadphoneDynamicsPipeline48;
use headphone::HeadphoneSpatialRenderer;
use oam::inspect_object_payload;
use oar::{reorder_planar, SpeakerPcmRenderer, RENDER_BLOCK_SAMPLES};
use pack::ApplePack;
use panning::ATMOS_714_LABELS;

const CHANNELS_714: usize = 12;
const CHUNK_FRAMES: usize = 512;

/// Apple 空间音频 Atmos 耳机运行时：每帧收 16 路 JOC 对象 PCM 与原始 OAM 载荷，输出交错立体声。
pub struct AppleRuntime {
    oar: SpeakerPcmRenderer,
    renderer: HeadphoneSpatialRenderer,
    dynamics: HeadphoneDynamicsPipeline48,
    /// 送入耳机渲染器前要跳过的 JOC 解码前导延迟（实时流为 1473，合成床测试为 0）
    oar_priming_skip: usize,
    /// 待跳过的前导管线延迟帧数（PartitionedConvolver 128 + Dynamics 690 = 818 帧）
    pending_skip: usize,
    /// 当前姿态（弧度：yaw / pitch / roll）与图层掩码（bit 0/1/2）
    pose_rad: [f32; 3],
    layers: u32,
    /// 最近一次有效 OAM 的 LFE 下标与重排后通道数（供无新 OAM 载荷的保持帧复用）
    last_lfe_index: Option<Option<usize>>,
    last_n_objects: usize,
    /// 复用缓冲，避免每帧分配
    reordered: Vec<f32>,
    block_in: Vec<f32>,
    block_714: Vec<f32>,
    planes_714: [[f32; CHUNK_FRAMES]; CHANNELS_714],
    planes_fill: usize,
    left_buf: [f32; CHUNK_FRAMES],
    right_buf: [f32; CHUNK_FRAMES],
    output: Vec<f32>,
}

impl AppleRuntime {
    pub fn open(pack_bytes: &[u8]) -> Result<Self> {
        let pack = ApplePack::load(pack_bytes)?;
        let dynamics = HeadphoneDynamicsPipeline48::new(&pack.metadata)?;
        let renderer = HeadphoneSpatialRenderer::new(pack, ATMOS_714_LABELS)?;
        let oar = SpeakerPcmRenderer::new_atmos_714()?;
        let latency = HeadphoneSpatialRenderer::<CHANNELS_714>::latency_frames() + dynamics.latency_frames();
        Ok(Self {
            oar,
            renderer,
            dynamics,
            oar_priming_skip: 0,
            pending_skip: latency,
            pose_rad: [0.0; 3],
            layers: 7,
            last_lfe_index: None,
            last_n_objects: 0,
            reordered: vec![0.0; OUTPUT_CHANNELS * FRAME_SAMPLES],
            block_in: vec![0.0; OUTPUT_CHANNELS * RENDER_BLOCK_SAMPLES],
            block_714: vec![0.0; CHANNELS_714 * RENDER_BLOCK_SAMPLES],
            planes_714: [[0.0; CHUNK_FRAMES]; CHANNELS_714],
            planes_fill: 0,
            left_buf: [0.0; CHUNK_FRAMES],
            right_buf: [0.0; CHUNK_FRAMES],
            output: Vec::new(),
        })
    }

    /// 设定在 7.1.4 输出进入耳机卷积器之前丢弃的前导样本数（对齐 PR #18 `PresentationPriming{0, 1473}`）。
    pub fn set_oar_priming(&mut self, samples: usize) {
        self.oar_priming_skip = samples;
    }

    pub fn latency_frames(&self) -> usize {
        HeadphoneSpatialRenderer::<CHANNELS_714>::latency_frames() + self.dynamics.latency_frames()
    }

    pub fn pose(&self) -> [f32; 3] {
        self.pose_rad
    }

    pub fn set_pose(&mut self, yaw: f32, pitch: f32, roll: f32) -> Result<()> {
        let yaw = if yaw.is_finite() { yaw } else { 0.0 };
        let pitch = if pitch.is_finite() { pitch } else { 0.0 };
        let roll = if roll.is_finite() { roll } else { 0.0 };
        self.pose_rad = [yaw, pitch, roll];
        let deg = 180.0 / PI_F32;
        let rot = listener_rotation_from_degrees(-yaw * deg, pitch * deg, roll * deg)?;
        self.renderer.set_listener_rotation(rot)
    }

    pub fn set_layers(&mut self, mask: u32) {
        self.layers = mask & 7;
        self.renderer.set_layers(self.layers);
    }

    pub fn layers(&self) -> u32 {
        self.layers
    }

    pub fn set_slot_gains(&mut self, gains: &[f64; 16]) {
        for (dst, &src) in self.oar.inspector.slot_gains.iter_mut().zip(gains.iter()) {
            *dst = if src.is_finite() { (src as f32).clamp(0.0, 4.0) } else { 1.0 };
        }
    }

    pub fn slot_gains(&self) -> [f64; 16] {
        let mut out = [1.0f64; 16];
        for (dst, &src) in out.iter_mut().zip(self.oar.inspector.slot_gains.iter()) {
            *dst = f64::from(src);
        }
        out
    }

    pub fn write_scene(&self, out: &mut [f32; 64]) -> bool {
        self.oar.inspector.write_scene(out)
    }

    pub fn reset(&mut self) {
        self.oar.reset();
        self.renderer.reset();
        self.dynamics.reset();
        self.oar_priming_skip = 0;
        self.pending_skip = self.latency_frames();
        self.planes_fill = 0;
        self.output.clear();
        self.last_lfe_index = None;
        self.last_n_objects = 0;
        let [yaw, pitch, roll] = self.pose_rad;
        let deg = 180.0 / PI_F32;
        if let Ok(rot) = listener_rotation_from_degrees(-yaw * deg, pitch * deg, roll * deg) {
            let _ = self.renderer.snap_listener_rotation(rot);
        }
        self.renderer.set_layers(self.layers);
    }

    /// 推送一帧静音（对应恢复状态机缺失 OAM 时的 `silence` 分支：冻结 OAR 状态，只推进耳机卷积器与时间轴）。
    pub fn submit_silence_frame(&mut self, output_gain: f32) {
        self.oar.inspector.begin(0);
        self.block_714.fill(0.0);
        let blocks = FRAME_SAMPLES / RENDER_BLOCK_SAMPLES;
        for _ in 0..blocks {
            self.push_714_block(output_gain);
        }
        self.flush_pending_714(output_gain);
    }

    /// 推送一帧基带回退平面（对应 `PreserveRendererAcrossGaps` 下 `baseTransition` 分支：保持基带声道原位，不做 LFE 重排）。
    pub fn submit_base_frame(
        &mut self,
        base_planar: &[f32],
        base_channels: usize,
        oam_payload: &[u8],
        outer_offset: u32,
        object_delay_samples: u32,
        output_gain: f32,
    ) -> Result<()> {
        let inspected = inspect_object_payload(oam_payload, 160)?;
        let signals = inspected.signals.len();
        if (base_channels != 6 && base_channels != 8)
            || signals < base_channels
            || signals > OUTPUT_CHANNELS
            || base_planar.len() != base_channels * FRAME_SAMPLES
        {
            return fail(ErrorKind::LayoutUnsupported, "apple", "Unsupported base-to-object transition layout");
        }
        self.reordered[..signals * FRAME_SAMPLES].fill(0.0);
        self.reordered[..base_channels * FRAME_SAMPLES].copy_from_slice(base_planar);
        if outer_offset < FRAME_SAMPLES as u32 {
            self.oar.add_metadata(inspected, outer_offset + object_delay_samples)?;
        }
        let blocks = FRAME_SAMPLES / RENDER_BLOCK_SAMPLES;
        for b in 0..blocks {
            let start = b * RENDER_BLOCK_SAMPLES;
            for s in 0..signals {
                let src = &self.reordered[s * FRAME_SAMPLES + start..s * FRAME_SAMPLES + start + RENDER_BLOCK_SAMPLES];
                let dst = &mut self.block_in[s * RENDER_BLOCK_SAMPLES..(s + 1) * RENDER_BLOCK_SAMPLES];
                dst.copy_from_slice(src);
            }
            self.oar.process(&self.block_in[..signals * RENDER_BLOCK_SAMPLES], signals, &mut self.block_714)?;
            self.push_714_block(output_gain);
        }
        self.flush_pending_714(output_gain);
        Ok(())
    }

    /// 推送一帧（1536 样本）JOC 重建对象与对应的原始 EMDF ID11（OAM）载荷。
    pub fn submit_frame(
        &mut self,
        objects16: &[f32],
        n_objects: usize,
        oam_payload: Option<&[u8]>,
        outer_offset: u32,
        object_delay_samples: u32,
        output_gain: f32,
    ) -> Result<()> {
        if objects16.len() < OUTPUT_CHANNELS * FRAME_SAMPLES {
            return fail(ErrorKind::InvalidArgument, "apple", "objects16 buffer too small");
        }
        let signals = if let Some(payload) = oam_payload {
            let inspected = inspect_object_payload(payload, 160)?;
            let mut lfe_index: Option<usize> = None;
            for (i, sig) in inspected.signals.iter().enumerate() {
                if sig.sig_type == 0 && (sig.channel == 3 || sig.channel == 16) {
                    if lfe_index.is_some() {
                        return fail(ErrorKind::OamdUnsupportedVariant, "apple", "Multiple OAM LFE signals");
                    }
                    lfe_index = Some(i);
                }
            }
            let reconstructed = (n_objects.min(OUTPUT_CHANNELS - 1)) + 1;
            let total = reconstructed * FRAME_SAMPLES;
            self.reordered[..total].copy_from_slice(&objects16[..total]);
            let eff_lfe = lfe_index.filter(|&idx| idx < reconstructed);
            let reordered_count =
                reorder_planar(&mut self.reordered[..total], reconstructed, FRAME_SAMPLES, eff_lfe);
            self.last_lfe_index = Some(eff_lfe);
            self.last_n_objects = n_objects.min(OUTPUT_CHANNELS - 1);
            if outer_offset < FRAME_SAMPLES as u32 {
                self.oar.add_metadata(inspected, outer_offset + object_delay_samples)?;
            }
            reordered_count
        } else if let Some(eff_lfe) = self.last_lfe_index {
            let reconstructed = (if n_objects != 0 { n_objects } else { self.last_n_objects })
                .min(OUTPUT_CHANNELS - 1)
                + 1;
            let total = reconstructed * FRAME_SAMPLES;
            self.reordered[..total].copy_from_slice(&objects16[..total]);
            reorder_planar(&mut self.reordered[..total], reconstructed, FRAME_SAMPLES, eff_lfe)
        } else {
            0
        };

        let blocks = FRAME_SAMPLES / RENDER_BLOCK_SAMPLES;
        for b in 0..blocks {
            let start = b * RENDER_BLOCK_SAMPLES;
            if signals != 0 {
                for s in 0..signals {
                    let src = &self.reordered[s * FRAME_SAMPLES + start..s * FRAME_SAMPLES + start + RENDER_BLOCK_SAMPLES];
                    let dst = &mut self.block_in[s * RENDER_BLOCK_SAMPLES..(s + 1) * RENDER_BLOCK_SAMPLES];
                    dst.copy_from_slice(src);
                }
                self.oar.process(
                    &self.block_in[..signals * RENDER_BLOCK_SAMPLES],
                    signals,
                    &mut self.block_714,
                )?;
            } else {
                self.oar.process(&[], 0, &mut self.block_714)?;
            }
            self.push_714_block(output_gain);
        }
        self.flush_pending_714(output_gain);
        Ok(())
    }

    fn flush_pending_714(&mut self, output_gain: f32) {
        if self.planes_fill != 0 {
            let n = self.planes_fill;
            self.flush_planes_chunk(n, output_gain);
            self.planes_fill = 0;
        }
    }

    fn push_714_block(&mut self, output_gain: f32) {
        let mut start = 0usize;
        if self.oar_priming_skip != 0 {
            let drop_n = self.oar_priming_skip.min(RENDER_BLOCK_SAMPLES);
            self.oar_priming_skip -= drop_n;
            start = drop_n;
            if start == RENDER_BLOCK_SAMPLES {
                return;
            }
        }
        let mut remain = RENDER_BLOCK_SAMPLES - start;
        let mut src_off = start;
        while remain > 0 {
            let take = remain.min(CHUNK_FRAMES - self.planes_fill);
            let dst_off = self.planes_fill;
            for c in 0..CHANNELS_714 {
                let src = &self.block_714[c * RENDER_BLOCK_SAMPLES + src_off..c * RENDER_BLOCK_SAMPLES + src_off + take];
                self.planes_714[c][dst_off..dst_off + take].copy_from_slice(src);
            }
            self.planes_fill += take;
            src_off += take;
            remain -= take;
            if self.planes_fill == CHUNK_FRAMES {
                self.flush_planes_chunk(CHUNK_FRAMES, output_gain);
                self.planes_fill = 0;
            }
        }
    }

    fn flush_planes_chunk(&mut self, frames: usize, output_gain: f32) {
        if frames == 0 {
            return;
        }
        let ptrs: [&[f32]; CHANNELS_714] = [
            &self.planes_714[0][..frames],
            &self.planes_714[1][..frames],
            &self.planes_714[2][..frames],
            &self.planes_714[3][..frames],
            &self.planes_714[4][..frames],
            &self.planes_714[5][..frames],
            &self.planes_714[6][..frames],
            &self.planes_714[7][..frames],
            &self.planes_714[8][..frames],
            &self.planes_714[9][..frames],
            &self.planes_714[10][..frames],
            &self.planes_714[11][..frames],
        ];
        self.renderer.process_channels(&ptrs, &mut self.left_buf[..frames], &mut self.right_buf[..frames], frames);
        self.dynamics.process(&mut self.left_buf[..frames], &mut self.right_buf[..frames], frames);

        let skip = self.pending_skip.min(frames);
        self.pending_skip -= skip;
        if skip < frames {
            self.output.reserve((frames - skip) * 2);
            for i in skip..frames {
                self.output.push(self.left_buf[i] * output_gain);
                self.output.push(self.right_buf[i] * output_gain);
            }
        }
    }

    pub fn take_output(&mut self, out: &mut Vec<f32>) {
        out.append(&mut self.output);
    }

    pub fn drain_capacity(&self) -> u32 {
        (self.renderer.drain_frames() + self.dynamics.latency_frames()) as u32
    }

    /// 结束流：冲刷当前剩余 7.1.4 缓冲与卷积器、动态管线的全部尾音（与 PR #18 `drainLimiter = false` 一致）。
    pub fn finish(&mut self, output_gain: f32) {
        if self.planes_fill != 0 {
            let n = self.planes_fill;
            self.flush_planes_chunk(n, output_gain);
            self.planes_fill = 0;
        }
        let mut remaining = self.renderer.drain_frames() + self.dynamics.latency_frames();
        for plane in &mut self.planes_714 {
            plane.fill(0.0);
        }
        while remaining > 0 {
            let n = remaining.min(CHUNK_FRAMES);
            self.flush_planes_chunk(n, output_gain);
            remaining -= n;
        }
    }
}
