//! 立体声的 Apple 耳机空间音频：Scotty 上混为 5.1 → `HeadphoneSpatialRenderer` → 动态处理。
//!
//! 渲染是超前进行的（结果编码为 FLAC 交给 MSE，见 `crates/spatial-wasm`），不跟踪头部；为了在分段边界
//! 中断后能无缝继续，提供检查点（`Checkpoint`）：动态处理的状态原样保存（响度历史有数秒的记忆，输出中还有
//! 在途样本），上混与卷积的状态则由最近一小段输入重新预热。

use super::dynamics::HeadphoneDynamicsPipeline48;
use super::headphone::HeadphoneSpatialRenderer;
use super::pack::ApplePack;
use super::scotty::{ScottyPack, ScottyUpmixer, CHANNELS, LABELS};
use crate::{fail, ErrorKind, Result};

const BLOCK: usize = 512;

pub struct StereoRenderer {
    upmixer: ScottyUpmixer,
    renderer: HeadphoneSpatialRenderer<CHANNELS>,
    dynamics: HeadphoneDynamicsPipeline48,
    planes: Box<[[f32; BLOCK]; CHANNELS]>,
}

/// 动态处理的状态快照，见 `StereoRenderer::resume`
#[derive(Clone)]
pub struct Checkpoint(HeadphoneDynamicsPipeline48);

impl StereoRenderer {
    /// 上混的帧长：预热输入的长度与已渲染的长度对它同余时，STFT 的分帧与不中断时一致
    pub const FRAME: usize = 1024;
    /// 预热上混与卷积用的输入长度（约 0.4 秒）：覆盖增益平滑（最长 0.13 秒）与房间混响的主要部分
    pub const WARMUP: usize = 18 * Self::FRAME;

    /// `preset`：0 = General，1 = Movie，须与 `apple`（.appleir 包）一致
    pub fn new(apple: &[u8], scotty: &[u8], preset: usize) -> Result<Self> {
        if preset > 1 {
            return fail(ErrorKind::InvalidArgument, "scotty", "Unknown Scotty preset");
        }
        let scotty = ScottyPack::load(scotty)?;
        let mut pack = ApplePack::load(apple)?;
        // 立体声预设与多声道预设只有方位角不同
        for (label, azimuth) in LABELS.into_iter().zip(scotty.azimuths(preset)) {
            for channel in pack.metadata.channels.iter_mut().filter(|c| c.label == label) {
                channel.azimuth = azimuth;
            }
        }
        Ok(Self {
            upmixer: ScottyUpmixer::new(&scotty, preset)?,
            dynamics: HeadphoneDynamicsPipeline48::new(&pack.metadata)?,
            renderer: HeadphoneSpatialRenderer::new(pack, LABELS)?,
            planes: Box::new([[0.0; BLOCK]; CHANNELS]),
        })
    }

    /// 输入样本到对应输出样本的延迟（帧）：上混 2048 + 卷积 128 + 动态处理
    pub fn latency(&self) -> usize {
        ScottyUpmixer::LATENCY + HeadphoneSpatialRenderer::<CHANNELS>::latency_frames() + self.dynamics.latency_frames()
    }

    /// 重新开始；`keep_loudness` 时沿用已测得的响度（同一首歌里拖动）
    pub fn reset(&mut self, keep_loudness: bool) {
        self.upmixer.reset();
        self.renderer.reset();
        if keep_loudness {
            self.dynamics.restart();
        } else {
            self.dynamics.reset();
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint(self.dynamics.clone())
    }

    /// 从检查点继续：`left` / `right` 为检查点之前的一小段输入（见 `WARMUP`、`FRAME`），此后的输出与不中断时衔接
    pub fn resume(&mut self, checkpoint: &Checkpoint, left: &[f32], right: &[f32]) {
        self.upmixer.reset();
        self.renderer.reset();
        let mut discard = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
        for (l, r) in left.chunks(BLOCK).zip(right.chunks(BLOCK)) {
            self.spatialize(l, r, &mut discard.0[..l.len()], &mut discard.1[..r.len()]);
        }
        self.dynamics = checkpoint.0.clone();
    }

    fn spatialize(&mut self, left: &[f32], right: &[f32], out_left: &mut [f32], out_right: &mut [f32]) {
        let n = left.len();
        self.upmixer.process(left, right, &mut self.planes.each_mut().map(|p| &mut p[..n]));
        self.renderer.process_channels(&self.planes.each_ref().map(|p| &p[..n]), out_left, out_right, n);
    }

    /// 渲染一段 48 kHz 立体声，输出与输入等长，内容比输入晚 `latency()`
    pub fn process(&mut self, left: &[f32], right: &[f32], out_left: &mut [f32], out_right: &mut [f32]) {
        let chunks = left.chunks(BLOCK).zip(right.chunks(BLOCK));
        for ((l, r), (ol, or)) in chunks.zip(out_left.chunks_mut(BLOCK).zip(out_right.chunks_mut(BLOCK))) {
            self.spatialize(l, r, ol, or);
            self.dynamics.process(ol, or, l.len());
        }
    }
}
