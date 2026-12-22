//! 分段渲染的时间线。播放器按 HLS 分段取数据、随时可能拖动，而渲染有约 60 ms 的延迟与数秒的状态；
//! 这里保证不论按什么顺序渲染，各段的输出在 48 kHz 网格上首尾相接，既无空洞也无重叠。
//!
//! 记 P(E) 为输入到 E 为止已送入渲染器的位置、L 为渲染延迟，则一段 [S, E) 正常输出 [P(S) − L, P(E) − L)：
//! 末尾 L 帧要等下一段的输入。几种情形：
//!   * 接着上一段：直接继续；
//!   * 上一段早先渲染过（其间播放器又拖动过，或渲染过别的曲目）：从它结束时的检查点恢复；
//!   * 没有上一段（拖动后的第一段）：冷启动，从 S 开始输出，并记下 S 与开头的几个包。以后渲染到前一段时，
//!     借这几个包作前瞻，一直输出到 S；
//!   * 曲目的最后一段：以镜像延拓补足前瞻，恰好输出到结尾；
//!   * 无缝接续的下一首：从上一首结尾的检查点恢复，混响尾与响度都延续下去。

use std::collections::BTreeMap;
use std::rc::Rc;

use am_flac::FrameEncoder;
use joc_core::apple::stereo::{Checkpoint, StereoRenderer};

use crate::resample::{output_position, Resampler};
use crate::source::Source;

/// FLAC 块长（STREAMINFO 的最大块长）
pub const BLOCK: usize = 4096;
/// 段尾不单独成块的最小长度：FLAC 只允许流末尾的块短于 16 个样本
const MIN_BLOCK: usize = 576;
pub const BITS: u8 = 24;
/// 每首歌保留的检查点数（各约 200 KB），超出时丢掉离当前位置最远的；约合 20 分钟
const MAX_POINTS: usize = 128;
/// 分段起点与上一段终点相差不超过这么多样本时视为相接（时间戳取整）
const SNAP: u64 = 16;

type Stereo = [Vec<f32>; 2];

/// 一段渲染结束时的状态
struct Point {
    resampler: Resampler,
    renderer: Checkpoint,
    /// 最近送入渲染器的输入，见 `StereoRenderer::WARMUP`
    tail: Stereo,
    /// 已送入渲染器的位置（48 kHz）
    fed: i64,
    /// 已输出到的位置（48 kHz）
    emitted: i64,
    /// 最后一个压缩包（AAC 的重叠相加要用）
    packet: Vec<u8>,
}

struct Track {
    source: Source,
    /// 开头要裁掉的样本数（AAC 编码器的预热，来自 init 段的编辑列表）；以下位置都从裁掉之后算起
    skip: u64,
    resampler: Resampler,
    /// 无缝接续的上一首
    previous: Option<u32>,
    inherited: Option<Rc<Point>>,
    points: BTreeMap<u64, Rc<Point>>,
    end: Option<Rc<Point>>,
    /// 冷启动过的位置 → 从那里开始的几个包
    cold: BTreeMap<u64, Head>,
}

#[derive(Default)]
struct Head {
    packets: Vec<Vec<u8>>,
    samples: u64,
}

struct Segment {
    track: u32,
    /// 起点（源采样率）；`capture` 时把开头的包记入 `cold[start]`
    start: u64,
    capture: bool,
    position: u64,
    /// 还要裁掉的样本数
    skip: u64,
    packet: Vec<u8>,
}

/// 编码好的一帧 FLAC
pub struct Frame {
    pub bytes: Vec<u8>,
    pub samples: usize,
}

pub struct Engine {
    renderer: StereoRenderer,
    latency: i64,
    tracks: BTreeMap<u32, Track>,
    next_id: u32,
    segment: Option<Segment>,
    /// 渲染器当前正停在哪首歌的哪个位置，可以直接继续
    live: Option<(u32, u64)>,
    last_track: Option<u32>,
    tail: Stereo,
    fed: i64,
    /// 只输出 [from, to) 内的样本
    from: i64,
    to: i64,
    pending: Stereo,
    /// `pending` 第一个样本的位置
    position: i64,
    encoder: FrameEncoder,
    frames: Vec<Frame>,
}

impl Engine {
    pub fn new(apple: &[u8], scotty: &[u8], preset: usize) -> Result<Self, String> {
        let renderer = StereoRenderer::new(apple, scotty, preset).map_err(|e| e.to_string())?;
        Ok(Self {
            latency: renderer.latency() as i64,
            renderer,
            tracks: BTreeMap::new(),
            next_id: 1,
            segment: None,
            live: None,
            last_track: None,
            tail: Default::default(),
            fed: 0,
            from: 0,
            to: i64::MAX,
            pending: Default::default(),
            position: 0,
            encoder: FrameEncoder::new(2, BITS),
            frames: Vec::new(),
        })
    }

    /// `skip`：开头要裁掉的样本数；`previous`：无缝接续的上一首（须是同一个引擎里的曲目）
    pub fn open(&mut self, source: Source, skip: u64, previous: Option<u32>) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let resampler = Resampler::new(source.rate());
        self.tracks.insert(id, Track {
            source,
            skip,
            resampler,
            previous,
            inherited: None,
            points: BTreeMap::new(),
            end: None,
            cold: BTreeMap::new(),
        });
        id
    }

    pub fn close(&mut self, id: u32) {
        let Some(track) = self.tracks.remove(&id) else { return };
        for next in self.tracks.values_mut().filter(|t| t.previous == Some(id)) {
            next.previous = None;
            next.inherited = track.end.clone();
        }
        if self.segment.as_ref().is_some_and(|s| s.track == id) {
            self.segment = None;
        }
        self.live = self.live.filter(|&(track, _)| track != id);
    }

    /// 这一段里已编码、还没有取走的帧
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn clear_frames(&mut self) {
        self.frames.clear();
    }

    pub fn rate(&self, id: u32) -> Option<u32> {
        self.tracks.get(&id).map(|t| t.source.rate())
    }

    /// 开始渲染从 `start`（源采样率，含要裁掉的部分）开始的一段，返回输出的起始位置（48 kHz）
    pub fn begin(&mut self, id: u32, start: u64) -> Result<i64, String> {
        self.segment = None;
        self.frames.clear();
        self.pending.iter_mut().for_each(Vec::clear);
        self.to = i64::MAX;
        let live = self.live.take();
        let trim = self.tracks.get(&id).ok_or("unknown track")?.skip;
        let (start, skip) = (start.saturating_sub(trim), trim.saturating_sub(start));
        let inherited = (start == 0).then(|| self.inherited(id)).flatten();
        let track = self.tracks.get_mut(&id).ok_or("unknown track")?;

        let near = |at: u64| at.abs_diff(start) <= SNAP;
        let point = track.points.range(start.saturating_sub(SNAP)..=start + SNAP).next().map(|(&at, p)| (at, p.clone()));
        let mut at = start;
        let warm = if let Some((_, position)) = live.filter(|&(track, position)| track == id && near(position)) {
            at = position;
            Some(self.from.max(self.fed - self.latency))
        } else if let Some((position, point)) = point {
            at = position;
            self.renderer.resume(&point.renderer, &point.tail[0], &point.tail[1]);
            track.source.restart(Some(&point.packet));
            track.resampler = point.resampler.clone();
            self.tail = point.tail.clone();
            self.fed = point.fed;
            Some(point.emitted)
        } else {
            track.source.restart(None);
            track.resampler.restart(start, inherited.as_ref().map(|p| &p.resampler));
            if let Some(point) = &inherited {
                self.renderer.resume(&point.renderer, &point.tail[0], &point.tail[1]);
                self.tail = point.tail.clone();
            } else {
                self.renderer.reset(self.last_track == Some(id));
                self.tail = Default::default();
                // 0 之前不会再有别的分段
                if start > 0 {
                    track.cold.entry(start).or_default();
                }
            }
            self.fed = output_position(start, track.source.rate()) as i64;
            None
        };
        let rate = track.source.rate();
        let cold = track.cold.get(&at);
        self.from = match warm {
            Some(emitted) if cold.is_none() => emitted,
            _ => output_position(at, rate) as i64,
        };
        let capture = cold.is_some_and(|head| head.samples < lookahead(self.latency, rate));
        if capture {
            track.cold.insert(at, Head::default());
        }
        self.position = self.from;
        self.last_track = Some(id);
        self.segment = Some(Segment { track: id, start: at, capture, position: at, skip, packet: Vec::new() });
        Ok(self.from)
    }

    fn inherited(&self, id: u32) -> Option<Rc<Point>> {
        let track = self.tracks.get(&id)?;
        track.inherited.clone().or_else(|| self.tracks.get(&track.previous?)?.end.clone())
    }

    /// 解码并渲染一个包，编码好的帧追加到 `frames`；返回包内的样本数
    pub fn push(&mut self, packet: &[u8]) -> Result<usize, String> {
        let mut segment = self.segment.take().ok_or("no open segment")?;
        let (samples, kept) = self.render(segment.track, packet, segment.skip)?;
        segment.skip -= samples - kept;
        let track = self.tracks.get_mut(&segment.track).ok_or("unknown track")?;
        if segment.capture {
            let head = track.cold.entry(segment.start).or_default();
            head.packets.push(packet.to_vec());
            head.samples += kept;
            segment.capture = head.samples < lookahead(self.latency, track.source.rate());
        }
        segment.position += kept;
        segment.packet.clear();
        segment.packet.extend_from_slice(packet);
        self.segment = Some(segment);
        Ok(samples as usize)
    }

    /// 返回包内的样本数与裁掉开头 `skip` 个之后的样本数
    fn render(&mut self, id: u32, packet: &[u8], skip: u64) -> Result<(u64, u64), String> {
        let track = self.tracks.get_mut(&id).ok_or("unknown track")?;
        let mut pcm = Stereo::default();
        track.source.decode(packet, &mut pcm)?;
        let samples = pcm[0].len();
        let skip = samples.min(skip as usize);
        let mut input = Stereo::default();
        track.resampler.push(&pcm[0][skip..], &pcm[1][skip..], &mut input);
        self.feed(&input);
        Ok((samples as u64, (samples - skip) as u64))
    }

    /// 结束一段；`last` 为曲目的最后一段
    pub fn end(&mut self, last: bool) -> Result<(), String> {
        let segment = self.segment.take().ok_or("no open segment")?;
        let id = segment.track;
        let end = segment.position;
        let track = self.tracks.get_mut(&id).ok_or("unknown track")?;
        let target = output_position(end, track.source.rate()) as i64;
        if last {
            let resampler = track.resampler.clone();
            let mut input = Stereo::default();
            track.resampler.flush(&mut input);
            let left = (target - self.fed).max(0) as usize;
            input.iter_mut().for_each(|c| c.truncate(left));
            self.feed(&input);
            let point = Rc::new(self.point(resampler, segment.packet));
            self.tracks.get_mut(&id).ok_or("unknown track")?.end = Some(point);
            self.finish(target);
        } else {
            let resampler = track.resampler.clone();
            // 后一段曾经冷启动：用它开头的包作前瞻，一直输出到它的起点
            let ahead = track.cold.range(end.saturating_sub(SNAP)..=end + SNAP).next().map(|(&at, head)| (at, head.packets.clone()));
            let point = Rc::new(self.point(resampler, segment.packet));
            let track = self.tracks.get_mut(&id).ok_or("unknown track")?;
            let at = ahead.as_ref().map_or(end, |(at, _)| *at);
            track.points.insert(at, point);
            if track.points.len() > MAX_POINTS {
                let far = track.points.keys().copied().max_by_key(|p| p.abs_diff(at));
                track.points.remove(&far.unwrap_or(at));
            }
            if let Some((at, packets)) = ahead {
                let target = output_position(at, track.source.rate()) as i64;
                self.to = target;
                for packet in packets {
                    if self.fed - self.latency >= target || self.render(id, &packet, 0).is_err() {
                        break;
                    }
                }
                self.finish(target);
            } else {
                self.live = Some((id, end));
            }
        }
        self.encode(true);
        Ok(())
    }

    fn point(&self, resampler: Resampler, packet: Vec<u8>) -> Point {
        let skip = trim(self.tail[0].len());
        Point {
            resampler,
            renderer: self.renderer.checkpoint(),
            tail: self.tail.each_ref().map(|c| c[skip..].to_vec()),
            fed: self.fed,
            emitted: self.from.max(self.fed - self.latency),
            packet,
        }
    }

    /// 以镜像延拓补足前瞻，恰好输出到 `target`
    fn finish(&mut self, target: i64) {
        self.to = target;
        let need = (target + self.latency - self.fed).max(0) as usize;
        let input = self.tail.each_ref().map(|c| {
            let mut mirrored: Vec<f32> = c.iter().rev().skip(1).take(need).copied().collect();
            mirrored.resize(need, 0.0);
            mirrored
        });
        self.feed(&input);
    }

    fn feed(&mut self, input: &Stereo) {
        let n = input[0].len();
        if n == 0 {
            return;
        }
        let mut out = [vec![0.0; n], vec![0.0; n]];
        let [left, right] = &mut out;
        self.renderer.process(&input[0], &input[1], left, right);
        for (tail, input) in self.tail.iter_mut().zip(input) {
            tail.extend_from_slice(input);
            if tail.len() > 4 * StereoRenderer::WARMUP {
                tail.drain(..trim(tail.len()));
            }
        }
        let start = self.fed - self.latency;
        self.fed += n as i64;
        let clip = |at: i64| (at.saturating_sub(start)).clamp(0, n as i64) as usize;
        let (a, b) = (clip(self.from), clip(self.to));
        for (pending, out) in self.pending.iter_mut().zip(&out) {
            pending.extend_from_slice(&out[a.min(b)..b]);
        }
        self.encode(false);
    }

    fn encode(&mut self, all: bool) {
        let mut at = 0;
        loop {
            let left = self.pending[0].len() - at;
            let n = if left >= BLOCK + MIN_BLOCK {
                BLOCK
            } else if !all || left == 0 {
                break;
            } else if left > BLOCK {
                left / 2
            } else {
                left
            };
            const SCALE: f32 = (1i32 << (BITS - 1)) as f32;
            let quantize = |v: f32| (v * SCALE).round_ties_even().clamp(-SCALE, SCALE - 1.0) as i32;
            let [l, r] = &self.pending;
            let pcm = l[at..at + n].iter().zip(&r[at..at + n]).flat_map(|(&l, &r)| [quantize(l), quantize(r)]);
            let mut bytes = Vec::new();
            self.encoder.encode(pcm, self.position.max(0) as u64, &mut bytes);
            self.frames.push(Frame { bytes, samples: n });
            self.position += n as i64;
            at += n;
        }
        self.pending.iter_mut().for_each(|c| drop(c.drain(..at)));
    }
}

/// 冷启动位置要记下的样本数：渲染延迟加重采样滤波器的前瞻（源采样率）
fn lookahead(latency: i64, rate: u32) -> u64 {
    (latency as u64 + 256) * u64::from(rate) / 48_000 + 1
}

/// 保留 `WARMUP` 以上且与原长度对 `FRAME` 同余时，可以丢掉的开头长度
fn trim(len: usize) -> usize {
    (len.saturating_sub(StereoRenderer::WARMUP)) / StereoRenderer::FRAME * StereoRenderer::FRAME
}
