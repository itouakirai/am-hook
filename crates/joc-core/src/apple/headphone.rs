//! Apple 耳机空间音频渲染器（Atmos 7.1.4 移动头部跟踪路径）。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/headphone/headphone_spatial_renderer.cpp`
//!（仅保留 Atmos 7.1.4 多声道路径，裁掉未使用的立体声 Scotty 上混分支）。

use super::dsp::{
    listener_ir_direction, normalize_listener, AppleDirectionalDelay, AppleRoomAlignment,
    AppleRoomDecorrelation, AppleRoomGains, AppleRoomWindows, Biquad, ListenerRotation,
    PartitionedConvolver, SAMPLE_RATE,
};
use super::panning::ATMOS_714_LABELS;
use super::pack::{AppleBinauralIrDataset, ApplePack};
use crate::{fail, ErrorKind, Result};

const MAX_CHANNELS: usize = 12;
const LAYER_RAMP_STEP: f32 = 1.0 / 960.0; // 48 kHz 下 20 ms

pub struct HeadphoneSpatialRenderer {
    layer_mask: u32,
    layer_gains: [f32; 3],
    labels: [u32; MAX_CHANNELS],
    lfe_lowpass: [Biquad; MAX_CHANNELS],
    filters: Vec<PartitionedConvolver>,
    early_filters: Vec<PartitionedConvolver>,
    late_filters: [PartitionedConvolver; 2],
    direct_delays: Vec<AppleDirectionalDelay>,
    moving_hrir: AppleBinauralIrDataset,
    moving_brir: AppleBinauralIrDataset,
    base_directions: [[f32; 2]; MAX_CHANNELS],
    last_directions: [[f32; 2]; MAX_CHANNELS],
    direct_gain: [f32; MAX_CHANNELS],
    early_gain: [f32; MAX_CHANNELS],
    direct_padding: usize,
    room_padding: usize,
    early_window: Vec<f32>,
    refresh_directions: bool,
    late_send: [f32; MAX_CHANNELS],
    late_decorrelation: Vec<AppleRoomDecorrelation>,
    tail: usize,
}

impl HeadphoneSpatialRenderer {
    pub fn new(pack: ApplePack) -> Result<Self> {
        let meta = &pack.metadata;
        let labels = ATMOS_714_LABELS;
        let lfe_template = Biquad::lfe_lowpass(meta.lfe_lowpass_hz, SAMPLE_RATE)?;
        let lfe_lowpass = [lfe_template; MAX_CHANNELS];

        let room_windows = AppleRoomWindows::fallback(
            pack.brir.filter_length(),
            pack.reverb.filter_length(),
        )?;
        let alignment = AppleRoomAlignment::headphone(
            pack.hrir.modeling_delay(),
            pack.brir.modeling_delay(),
        );
        let mut early_window = vec![1.0f32; pack.brir.filter_length()];
        room_windows.early(&mut early_window);

        let mut late = pack.reverb.evaluate(0.0, 0.0, false)?;
        let mut tail = 0usize;
        for ear in &mut late {
            room_windows.late(ear);
            AppleRoomAlignment::prepend(ear, alignment.room_padding);
            tail = tail.max(ear.len().saturating_sub(1));
        }
        let late_filters = [
            PartitionedConvolver::new(&late[0])?,
            PartitionedConvolver::new(&late[1])?,
        ];

        let mut filters = Vec::with_capacity(2 * MAX_CHANNELS);
        let mut early_filters = Vec::with_capacity(2 * MAX_CHANNELS);
        let mut direct_delays = Vec::with_capacity(2 * MAX_CHANNELS);
        let mut late_decorrelation = Vec::with_capacity(MAX_CHANNELS);
        let mut base_directions = [[0.0f32; 2]; MAX_CHANNELS];
        let mut last_directions = [[0.0f32; 2]; MAX_CHANNELS];
        let mut direct_gain = [0.0f32; MAX_CHANNELS];
        let mut early_gain = [0.0f32; MAX_CHANNELS];
        let mut late_send = [0.0f32; MAX_CHANNELS];
        let max_delay_cap = pack.hrir.maximum_directional_delay().ceil() as usize;

        for c in 0..MAX_CHANNELS {
            let channel = labels[c];
            let lfe = channel == 4 || channel == 37;
            late_decorrelation.push(AppleRoomDecorrelation::new(0, c, meta.decorrelate));
            let Some(ov) = meta.channels.iter().find(|o| o.label == channel) else {
                return fail(ErrorKind::HrtfFormat, "apple", "Missing renderer channel override");
            };
            let (az, el, gain) = (ov.azimuth, ov.elevation, ov.gain);
            let mut direct = if lfe {
                if ov.distance != 0.0 {
                    return fail(ErrorKind::HrtfFormat, "apple", "Unsupported directional LFE preset");
                }
                let f = pack.hrir.internalized_filter()?;
                [f.clone(), f]
            } else {
                pack.hrir.evaluate(az, el, true)?
            };
            let mut early = pack.brir.evaluate(az, el, false)?;
            for ear in &mut early {
                room_windows.early(ear);
                AppleRoomAlignment::prepend(ear, alignment.room_padding);
            }
            for ear in &mut direct {
                AppleRoomAlignment::prepend(ear, alignment.direct_padding);
            }
            let room_gains = AppleRoomGains::from_drr(meta.global_drr + ov.drr_adjustment, 0.5)?;
            let wet = room_gains.wet;
            late_send[c] = if lfe { 0.0 } else { gain * wet };
            base_directions[c] = [az, el];
            last_directions[c] = [az, el];
            direct_gain[c] = room_gains.dry * gain * if lfe { 3.1622777 } else { 1.0 };
            early_gain[c] = if lfe { 0.0 } else { gain * wet };

            let mut separated = pack.hrir.evaluate_separate(az, el)?;
            for ear in 0..2usize {
                let mut taps = if lfe {
                    core::mem::take(&mut direct[ear])
                } else {
                    let mut t = core::mem::take(&mut separated.coefficients[ear]);
                    AppleRoomAlignment::prepend(&mut t, alignment.direct_padding);
                    t
                };
                for x in &mut taps {
                    *x *= direct_gain[c];
                }
                let mut conv = PartitionedConvolver::new(&taps)?;
                conv.prepare_updates();
                filters.push(conv);

                for x in &mut early[ear] {
                    *x *= early_gain[c];
                }
                let mut econv = PartitionedConvolver::new(&early[ear])?;
                econv.prepare_updates();
                early_filters.push(econv);

                let mut delay_line = AppleDirectionalDelay::new(max_delay_cap, 8)?;
                delay_line.set_target(if lfe { 0.0 } else { separated.delays[ear] })?;
                delay_line.set_smoothing(0.9996667504310608)?;
                direct_delays.push(delay_line);

                tail = tail
                    .max(early[ear].len().saturating_sub(1))
                    .max(taps.len() + max_delay_cap + 10);
            }
        }

        Ok(Self {
            layer_mask: 7,
            layer_gains: [1.0; 3],
            labels,
            lfe_lowpass,
            filters,
            early_filters,
            late_filters,
            direct_delays,
            moving_hrir: pack.hrir,
            moving_brir: pack.brir,
            base_directions,
            last_directions,
            direct_gain,
            early_gain,
            direct_padding: alignment.direct_padding,
            room_padding: alignment.room_padding,
            early_window,
            refresh_directions: false,
            late_send,
            late_decorrelation,
            tail,
        })
    }

    pub const fn latency_frames() -> usize {
        PartitionedConvolver::BLOCK
    }

    pub fn drain_frames(&self) -> usize {
        PartitionedConvolver::BLOCK + self.tail + SAMPLE_RATE as usize
    }

    pub fn set_layers(&mut self, mask: u32) {
        self.layer_mask = mask & 7;
    }

    pub fn set_listener_rotation(&mut self, rotation: ListenerRotation) -> Result<()> {
        self.apply_listener_rotation(rotation, false)
    }

    /// 立即生效当前姿态（用于 reset 后重建滤镜，避免首块产生 128 样本交叉淡化）。
    pub fn snap_listener_rotation(&mut self, rotation: ListenerRotation) -> Result<()> {
        self.apply_listener_rotation(rotation, true)
    }

    fn apply_listener_rotation(&mut self, rotation: ListenerRotation, immediate: bool) -> Result<()> {
        let rotation = normalize_listener(rotation)?;
        for c in 0..MAX_CHANNELS {
            if self.labels[c] == 4 || self.labels[c] == 37 {
                continue;
            }
            let dir = if rotation == [0.0, 0.0, 0.0, 1.0] {
                self.base_directions[c]
            } else {
                listener_ir_direction(
                    self.base_directions[c][0],
                    self.base_directions[c][1],
                    rotation,
                )?
            };
            if !immediate
                && !self.refresh_directions
                && (dir[0] - self.last_directions[c][0]).abs() <= 0.1
                && (dir[1] - self.last_directions[c][1]).abs() <= 0.1
            {
                continue;
            }
            let mut direct = self.moving_hrir.evaluate_separate(dir[0], dir[1])?;
            let mut early = self.moving_brir.evaluate(dir[0], dir[1], false)?;
            for ear in 0..2usize {
                let taps = &mut direct.coefficients[ear];
                AppleRoomAlignment::prepend(taps, self.direct_padding);
                for x in taps.iter_mut() {
                    *x *= self.direct_gain[c];
                }
                for (i, x) in early[ear].iter_mut().enumerate() {
                    *x = (*x * self.early_window[i]) * self.early_gain[c];
                }
                AppleRoomAlignment::prepend(&mut early[ear], self.room_padding);
                if immediate {
                    self.filters[2 * c + ear].set_taps_immediate(taps)?;
                    self.early_filters[2 * c + ear].set_taps_immediate(&early[ear])?;
                } else {
                    self.filters[2 * c + ear].queue_taps(taps, 128)?;
                    self.early_filters[2 * c + ear].queue_taps(&early[ear], 128)?;
                }
                self.direct_delays[2 * c + ear].set_target(direct.delays[ear])?;
            }
            self.last_directions[c] = dir;
        }
        self.refresh_directions = false;
        Ok(())
    }

    pub fn reset(&mut self) {
        for f in &mut self.lfe_lowpass {
            f.reset();
        }
        for f in &mut self.filters {
            f.reset();
        }
        for f in &mut self.early_filters {
            f.reset();
        }
        for d in &mut self.direct_delays {
            d.reset();
        }
        for f in &mut self.late_filters {
            f.reset();
        }
        for d in &mut self.late_decorrelation {
            d.reset();
        }
        self.layer_gains = [1.0; 3];
        self.refresh_directions = true;
    }

    /// 处理 12 路平面 7.1.4 扬声器输入，输出双耳立体声 `out_left` / `out_right`。
    pub fn process_channels(
        &mut self,
        planes: &[&[f32]; MAX_CHANNELS],
        out_left: &mut [f32],
        out_right: &mut [f32],
        frames: usize,
    ) {
        let mut begin = 0usize;
        while begin < frames {
            let count = (frames - begin).min(8);
            let mut direct = [[0.0f32; 8]; 2 * MAX_CHANNELS];
            let mut direct_mix = [0.0f32; 8];

            for j in 0..count {
                let i = begin + j;
                for stage in 0..3usize {
                    let target = if (self.layer_mask & (1u32 << stage)) != 0 { 1.0f32 } else { 0.0f32 };
                    self.layer_gains[stage] +=
                        (target - self.layer_gains[stage]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                }
                direct_mix[j] = self.layer_gains[0];

                let mut l = 0.0f32;
                let mut r = 0.0f32;
                let mut send = 0.0f32;

                for c in 0..MAX_CHANNELS {
                    let mut sample = planes[c][i];
                    if self.labels[c] == 4 || self.labels[c] == 37 {
                        sample = self.lfe_lowpass[c].process(sample);
                    }
                    direct[2 * c][j] = self.filters[2 * c].process(sample);
                    direct[2 * c + 1][j] = self.filters[2 * c + 1].process(sample);
                    l += self.early_filters[2 * c].process(sample);
                    r += self.early_filters[2 * c + 1].process(sample);
                    send += self.late_decorrelation[c].process(self.late_send[c] * sample);
                }
                out_left[i] =
                    l * self.layer_gains[1] + self.late_filters[0].process(send) * self.layer_gains[2];
                out_right[i] =
                    r * self.layer_gains[1] + self.late_filters[1].process(send) * self.layer_gains[2];
            }

            for k in 0..2 * MAX_CHANNELS {
                let block = &mut direct[k][..count];
                if self.labels[k / 2] != 4 && self.labels[k / 2] != 37 {
                    self.direct_delays[k].process_in_place(block);
                }
                let out = if (k & 1) != 0 { &mut *out_right } else { &mut *out_left };
                for j in 0..count {
                    out[begin + j] += block[j] * direct_mix[j];
                }
            }
            begin += count;
        }
    }
}
