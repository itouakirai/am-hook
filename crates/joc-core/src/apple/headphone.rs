//! Apple 耳机空间音频渲染器（Atmos 7.1.4 移动头部跟踪路径）。
//!
//! 性能优化要点（数学上与原 PR #18 管线严格等价）：
//! - 128 样本块级处理，每通道仅执行 1 次 256 点实数 FFT（替代原每通道 4 次复数 FFT）；
//! - LFE 直达路径仅卷积 1 次并同步输出到左右耳，跳过 LFE 的早反射与后期混响去相关；
//! - 早反射（BRIR）按 72 个最近邻格点懒加载缓存频谱，全部 11 通道在频域合并后仅做 2 次实数 IFFT
//!   （格点切换时使用差分频谱交叉淡化），巡游时 >92% 帧零 BRIR 重算；
//! - 后期混响采用零额外延迟三层非均匀分段立体声卷积（`StereoStaticConvolver`），自动跳过全零前导分段；
//! - 头部姿态合并（`pending_rotation`），在音频块边界按最新姿态更新一次，避免高频 `controls` 重复计算。

use super::dsp::{
    listener_ir_direction, normalize_listener, spectrum_mac_delta_into, spectrum_mac_into,
    spectrum_mul_into, AppleDirectionalDelay, AppleRoomAlignment, AppleRoomDecorrelation,
    AppleRoomGains, AppleRoomWindows, Biquad, ListenerRotation, RealFft, StereoStaticConvolver,
    SAMPLE_RATE,
};
use super::pack::{AppleBinauralIrDataset, ApplePack};
use super::panning::ATMOS_714_LABELS;
use crate::{fail, ErrorKind, Result};

const MAX_CHANNELS: usize = 12;
const BLOCK: usize = 128;
const DELAY_CHUNK: usize = 512;
const FFT_SIZE: usize = 2 * BLOCK; // 256
const HALF: usize = BLOCK; // 128
const LAYER_RAMP_STEP: f32 = 1.0 / 960.0; // 48 kHz 下 20 ms

/// 单个 BRIR 坐标格点的预计算 SoA 频谱（双耳 × `early_partitions` 段）。
struct BrirRecordSpectra {
    left_re: Vec<f32>,
    left_im: Vec<f32>,
    right_re: Vec<f32>,
    right_im: Vec<f32>,
}

/// 单通道单耳直达 HRIR 的 SoA 频谱与重叠状态（支持 1 分段快速路径与任意多分段）。
struct DirectFilterState {
    partitions: usize,
    active_re: Vec<f32>,
    active_im: Vec<f32>,
    next_re: Vec<f32>,
    next_im: Vec<f32>,
    pending_re: Vec<f32>,
    pending_im: Vec<f32>,
    overlap: [f32; BLOCK],
    next_overlap: [f32; BLOCK],
    pending: bool,
    fading: bool,
}

impl DirectFilterState {
    fn new(partitions: usize) -> Self {
        let len = partitions * HALF;
        Self {
            partitions,
            active_re: vec![0.0; len],
            active_im: vec![0.0; len],
            next_re: vec![0.0; len],
            next_im: vec![0.0; len],
            pending_re: vec![0.0; len],
            pending_im: vec![0.0; len],
            overlap: [0.0; BLOCK],
            next_overlap: [0.0; BLOCK],
            pending: false,
            fading: false,
        }
    }

    fn reset(&mut self) {
        self.overlap.fill(0.0);
        self.next_overlap.fill(0.0);
        if self.fading {
            core::mem::swap(&mut self.active_re, &mut self.next_re);
            core::mem::swap(&mut self.active_im, &mut self.next_im);
        }
        self.fading = false;
        self.pending = false;
    }

    fn load_into(fft: &RealFft, taps: &[f32], partitions: usize, dst_re: &mut [f32], dst_im: &mut [f32], pad: &mut [f32; BLOCK]) {
        for p in 0..partitions {
            let start = p * BLOCK;
            pad.fill(0.0);
            if start < taps.len() {
                let end = (start + BLOCK).min(taps.len());
                pad[..end - start].copy_from_slice(&taps[start..end]);
            }
            let off = p * HALF;
            fft.forward_zero_padded(pad, &mut dst_re[off..off + HALF], &mut dst_im[off..off + HALF]);
        }
    }

    fn set_immediate(&mut self, fft: &RealFft, taps: &[f32], pad: &mut [f32; BLOCK]) -> Result<()> {
        if taps.is_empty() || taps.len() > self.partitions * BLOCK {
            return fail(ErrorKind::InvalidArgument, "apple", "Oversized convolver update");
        }
        if taps.iter().any(|x| !x.is_finite()) {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite convolver update");
        }
        Self::load_into(fft, taps, self.partitions, &mut self.active_re, &mut self.active_im, pad);
        self.pending = false;
        self.fading = false;
        Ok(())
    }

    fn queue(&mut self, fft: &RealFft, taps: &[f32], pad: &mut [f32; BLOCK]) -> Result<()> {
        if taps.is_empty() || taps.len() > self.partitions * BLOCK {
            return fail(ErrorKind::InvalidArgument, "apple", "Oversized convolver update");
        }
        if taps.iter().any(|x| !x.is_finite()) {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite convolver update");
        }
        Self::load_into(fft, taps, self.partitions, &mut self.pending_re, &mut self.pending_im, pad);
        self.pending = true;
        Ok(())
    }
}

pub struct HeadphoneSpatialRenderer {
    fft: RealFft,
    layer_mask: u32,
    layer_gains: [f32; 3],
    is_lfe: [bool; MAX_CHANNELS],
    lfe_lowpass: [Biquad; MAX_CHANNELS],

    // 128 样本块级输入与分声层输出缓冲（维持 exact 128 样本算法延迟）
    block_pos: usize,
    in_buf: [[f32; BLOCK]; MAX_CHANNELS],
    direct_out_l: [f32; BLOCK],
    direct_out_r: [f32; BLOCK],
    early_out_l: [f32; BLOCK],
    early_out_r: [f32; BLOCK],
    late_out_l: [f32; BLOCK],
    late_out_r: [f32; BLOCK],

    // 共享每通道历史频谱（环形槽数 = ring_len = max(direct, early) + 1）
    early_partitions: usize,
    ring_len: usize,
    hist_head: usize,
    /// 未缩放的通道频谱（供直达 HRIR 使用）：`[c][slot * HALF .. +HALF]`
    hist_re: Vec<f32>,
    hist_im: Vec<f32>,
    /// 已乘 `early_gain[c]` 的通道频谱（供共享 BRIR 频域合并使用）
    early_hist_re: Vec<f32>,
    early_hist_im: Vec<f32>,

    // 直达 HRIR（LFE 仅索引 2*c 有效，左右共用；非 LFE 使用 2*c 和 2*c+1）
    hrir_baked_delay: bool,
    direct_filters: Vec<DirectFilterState>,
    direct_delays: Vec<AppleDirectionalDelay>,
    direct_overlap_l: [f32; BLOCK],
    direct_overlap_r: [f32; BLOCK],
    shared_direct_delay_l: AppleDirectionalDelay,
    shared_direct_delay_r: AppleDirectionalDelay,
    direct_ch_out: Vec<[f32; BLOCK]>,
    direct_ch_frame: Vec<f32>,
    direct_mix_buf: [f32; DELAY_CHUNK],
    direct_gain: [f32; MAX_CHANNELS],
    direct_padding: usize,

    // 早反射 BRIR：最近邻格点懒加载缓存 + 频域合并
    brir_nearest: bool,
    early_gain: [f32; MAX_CHANNELS],
    room_padding: usize,
    early_window: Vec<f32>,
    brir_cache: Vec<Option<BrirRecordSpectra>>,
    curr_brir_rec: [usize; MAX_CHANNELS],
    pending_brir_rec: [Option<usize>; MAX_CHANNELS],
    early_overlap_l: [f32; BLOCK],
    early_overlap_r: [f32; BLOCK],
    /// 非最近邻自定义 BRIR 回退路径
    fallback_early_filters: Vec<DirectFilterState>,

    // 后期混响（跳过 LFE）
    late_send: [f32; MAX_CHANNELS],
    late_decorrelation: Vec<AppleRoomDecorrelation>,
    late_convolver: StereoStaticConvolver,

    // 数据集与姿态状态
    moving_hrir: AppleBinauralIrDataset,
    moving_brir: AppleBinauralIrDataset,
    base_directions: [[f32; 2]; MAX_CHANNELS],
    last_directions: [[f32; 2]; MAX_CHANNELS],
    pending_rotation: Option<ListenerRotation>,
    refresh_directions: bool,
    tail: usize,

    // 复用暂存缓冲（音频与姿态热路径零堆分配）
    hrir_buf_l: Vec<f32>,
    hrir_buf_r: Vec<f32>,
    brir_buf_l: Vec<f32>,
    brir_buf_r: Vec<f32>,
    pad_buf: [f32; BLOCK],
    padded_taps: Vec<f32>,
    acc_l_re: [f32; HALF],
    acc_l_im: [f32; HALF],
    acc_r_re: [f32; HALF],
    acc_r_im: [f32; HALF],
    delta_l_re: [f32; HALF],
    delta_l_im: [f32; HALF],
    delta_r_re: [f32; HALF],
    delta_r_im: [f32; HALF],
    work_re: [f32; HALF],
    work_im: [f32; HALF],
    time_out: [f32; FFT_SIZE],
}

impl HeadphoneSpatialRenderer {
    pub fn new(pack: ApplePack) -> Result<Self> {
        let meta = &pack.metadata;
        let labels = ATMOS_714_LABELS;
        let is_lfe: [bool; MAX_CHANNELS] = labels.map(|l| l == 4 || l == 37);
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
        let late_convolver = StereoStaticConvolver::new(&late[0], &late[1])?;

        let fft = RealFft::new(FFT_SIZE);
        let direct_len = (pack.hrir.filter_length() + alignment.direct_padding)
            .max(pack.hrir.modeling_delay() + 1 + 11 + alignment.direct_padding);
        let direct_partitions = direct_len.div_ceil(BLOCK);
        let early_len = pack.brir.filter_length() + alignment.room_padding;
        let early_partitions = early_len.div_ceil(BLOCK);
        let ring_len = direct_partitions.max(early_partitions) + 1;
        let brir_nearest = pack.brir.is_nearest_neighbor();
        let max_delay_cap = pack.hrir.maximum_directional_delay().ceil() as usize;
        let hrir_baked_delay = pack.hrir.has_baked_delay() || max_delay_cap == 0;
        let mut shared_direct_delay_l = AppleDirectionalDelay::new(0, 8)?;
        shared_direct_delay_l.set_target(0.0)?;
        shared_direct_delay_l.set_smoothing(0.9996667504310608)?;
        let mut shared_direct_delay_r = AppleDirectionalDelay::new(0, 8)?;
        shared_direct_delay_r.set_target(0.0)?;
        shared_direct_delay_r.set_smoothing(0.9996667504310608)?;

        let mut direct_filters = Vec::with_capacity(2 * MAX_CHANNELS);
        let mut fallback_early_filters = Vec::with_capacity(if brir_nearest { 0 } else { 2 * MAX_CHANNELS });
        let mut direct_delays = Vec::with_capacity(if hrir_baked_delay { 0 } else { 2 * MAX_CHANNELS });
        let mut late_decorrelation = Vec::with_capacity(MAX_CHANNELS);
        let mut base_directions = [[0.0f32; 2]; MAX_CHANNELS];
        let mut last_directions = [[0.0f32; 2]; MAX_CHANNELS];
        let mut direct_gain = [0.0f32; MAX_CHANNELS];
        let mut early_gain = [0.0f32; MAX_CHANNELS];
        let mut late_send = [0.0f32; MAX_CHANNELS];
        let mut curr_brir_rec = [0usize; MAX_CHANNELS];
        let mut brir_cache: Vec<Option<BrirRecordSpectra>> =
            if brir_nearest { (0..pack.brir.coord_count()).map(|_| None).collect() } else { Vec::new() };
        let mut pad_buf = [0.0f32; BLOCK];
        let mut brir_buf_l = vec![0.0f32; pack.brir.filter_length()];
        let mut brir_buf_r = vec![0.0f32; pack.brir.filter_length()];
        let mut padded_taps = vec![0.0f32; early_len.max(direct_len)];

        for c in 0..MAX_CHANNELS {
            let channel = labels[c];
            let lfe = is_lfe[c];
            late_decorrelation.push(AppleRoomDecorrelation::new(0, c, meta.decorrelate));
            let Some(ov) = meta.channels.iter().find(|o| o.label == channel) else {
                return fail(ErrorKind::HrtfFormat, "apple", "Missing renderer channel override");
            };
            let (az, el, gain) = (ov.azimuth, ov.elevation, ov.gain);
            let room_gains = AppleRoomGains::from_drr(meta.global_drr + ov.drr_adjustment, 0.5)?;
            let wet = room_gains.wet;
            late_send[c] = if lfe { 0.0 } else { gain * wet };
            base_directions[c] = [az, el];
            last_directions[c] = [az, el];
            direct_gain[c] = room_gains.dry * gain * if lfe { 3.1622777 } else { 1.0 };
            early_gain[c] = if lfe { 0.0 } else { gain * wet };

            let (direct_taps_l, direct_taps_r, delays) = if lfe {
                if ov.distance != 0.0 {
                    return fail(ErrorKind::HrtfFormat, "apple", "Unsupported directional LFE preset");
                }
                let mut f = pack.hrir.internalized_filter()?;
                AppleRoomAlignment::prepend(&mut f, alignment.direct_padding);
                for x in &mut f {
                    *x *= direct_gain[c];
                }
                (f.clone(), f, [0.0, 0.0])
            } else {
                let mut sep = pack.hrir.evaluate_separate(az, el)?;
                for ear in 0..2 {
                    AppleRoomAlignment::prepend(&mut sep.coefficients[ear], alignment.direct_padding);
                    for x in &mut sep.coefficients[ear] {
                        *x *= direct_gain[c];
                    }
                }
                let [l, r] = sep.coefficients;
                (l, r, sep.delays)
            };

            let dp = direct_taps_l.len().max(direct_taps_r.len()).div_ceil(BLOCK).max(1);
            let mut df_l = DirectFilterState::new(dp);
            df_l.set_immediate(&fft, &direct_taps_l, &mut pad_buf)?;
            let mut df_r = DirectFilterState::new(dp);
            if !lfe {
                df_r.set_immediate(&fft, &direct_taps_r, &mut pad_buf)?;
            }
            direct_filters.push(df_l);
            direct_filters.push(df_r);

            if !hrir_baked_delay {
                for ear in 0..2usize {
                    let mut delay_line = AppleDirectionalDelay::new(max_delay_cap, 8)?;
                    delay_line.set_target(if lfe { 0.0 } else { delays[ear] })?;
                    delay_line.set_smoothing(0.9996667504310608)?;
                    direct_delays.push(delay_line);
                }
            }

            if brir_nearest && !lfe {
                let rec = pack
                    .brir
                    .nearest_record_index(az, el)?
                    .expect("brir_nearest checked");
                curr_brir_rec[c] = rec;
                if brir_cache[rec].is_none() {
                    brir_cache[rec] = Some(Self::build_brir_record(
                        &fft,
                        &pack.brir,
                        rec,
                        &early_window,
                        alignment.room_padding,
                        early_partitions,
                        &mut brir_buf_l,
                        &mut brir_buf_r,
                        &mut padded_taps,
                        &mut pad_buf,
                    ));
                }
            } else if !brir_nearest {
                let mut early = pack.brir.evaluate(az, el, false)?;
                for ear in 0..2 {
                    room_windows.early(&mut early[ear]);
                    AppleRoomAlignment::prepend(&mut early[ear], alignment.room_padding);
                    for x in &mut early[ear] {
                        *x *= early_gain[c];
                    }
                    let mut ef = DirectFilterState::new(early_partitions);
                    ef.set_immediate(&fft, &early[ear], &mut pad_buf)?;
                    fallback_early_filters.push(ef);
                }
            }

            tail = tail
                .max(early_len.saturating_sub(1))
                .max(direct_taps_l.len() + max_delay_cap + 10);
        }

        let hist_total = MAX_CHANNELS * ring_len * HALF;
        let hrir_len = pack.hrir.filter_length();
        let brir_len = pack.brir.filter_length();

        Ok(Self {
            fft,
            layer_mask: 7,
            layer_gains: [1.0; 3],
            is_lfe,
            lfe_lowpass,
            block_pos: 0,
            in_buf: [[0.0; BLOCK]; MAX_CHANNELS],
            direct_out_l: [0.0; BLOCK],
            direct_out_r: [0.0; BLOCK],
            early_out_l: [0.0; BLOCK],
            early_out_r: [0.0; BLOCK],
            late_out_l: [0.0; BLOCK],
            late_out_r: [0.0; BLOCK],
            early_partitions,
            ring_len,
            hist_head: 0,
            hist_re: vec![0.0; hist_total],
            hist_im: vec![0.0; hist_total],
            early_hist_re: vec![0.0; hist_total],
            early_hist_im: vec![0.0; hist_total],
            hrir_baked_delay,
            direct_filters,
            direct_delays,
            direct_overlap_l: [0.0; BLOCK],
            direct_overlap_r: [0.0; BLOCK],
            shared_direct_delay_l,
            shared_direct_delay_r,
            direct_ch_out: if hrir_baked_delay { Vec::new() } else { vec![[0.0; BLOCK]; 2 * MAX_CHANNELS] },
            direct_ch_frame: if hrir_baked_delay { Vec::new() } else { vec![0.0; 2 * MAX_CHANNELS * DELAY_CHUNK] },
            direct_mix_buf: [0.0; DELAY_CHUNK],
            direct_gain,
            direct_padding: alignment.direct_padding,
            brir_nearest,
            early_gain,
            room_padding: alignment.room_padding,
            early_window,
            brir_cache,
            curr_brir_rec,
            pending_brir_rec: [None; MAX_CHANNELS],
            early_overlap_l: [0.0; BLOCK],
            early_overlap_r: [0.0; BLOCK],
            fallback_early_filters,
            late_send,
            late_decorrelation,
            late_convolver,
            moving_hrir: pack.hrir,
            moving_brir: pack.brir,
            base_directions,
            last_directions,
            pending_rotation: None,
            refresh_directions: false,
            tail,
            hrir_buf_l: vec![0.0; hrir_len],
            hrir_buf_r: vec![0.0; hrir_len],
            brir_buf_l: vec![0.0; brir_len],
            brir_buf_r: vec![0.0; brir_len],
            pad_buf: [0.0; BLOCK],
            padded_taps,
            acc_l_re: [0.0; HALF],
            acc_l_im: [0.0; HALF],
            acc_r_re: [0.0; HALF],
            acc_r_im: [0.0; HALF],
            delta_l_re: [0.0; HALF],
            delta_l_im: [0.0; HALF],
            delta_r_re: [0.0; HALF],
            delta_r_im: [0.0; HALF],
            work_re: [0.0; HALF],
            work_im: [0.0; HALF],
            time_out: [0.0; FFT_SIZE],
        })
    }

    fn build_brir_record(
        fft: &RealFft,
        brir: &AppleBinauralIrDataset,
        rec: usize,
        early_window: &[f32],
        room_padding: usize,
        early_partitions: usize,
        buf_l: &mut [f32],
        buf_r: &mut [f32],
        padded: &mut [f32],
        pad_buf: &mut [f32; BLOCK],
    ) -> BrirRecordSpectra {
        brir.evaluate_record_into(rec, buf_l, buf_r);
        let spec_len = early_partitions * HALF;
        let mut left_re = vec![0.0f32; spec_len];
        let mut left_im = vec![0.0f32; spec_len];
        let mut right_re = vec![0.0f32; spec_len];
        let mut right_im = vec![0.0f32; spec_len];
        let ir_len = buf_l.len();

        padded[..room_padding].fill(0.0);
        for i in 0..ir_len {
            padded[room_padding + i] = buf_l[i] * early_window[i];
        }
        DirectFilterState::load_into(fft, &padded[..room_padding + ir_len], early_partitions, &mut left_re, &mut left_im, pad_buf);

        for i in 0..ir_len {
            padded[room_padding + i] = buf_r[i] * early_window[i];
        }
        DirectFilterState::load_into(fft, &padded[..room_padding + ir_len], early_partitions, &mut right_re, &mut right_im, pad_buf);

        BrirRecordSpectra { left_re, left_im, right_re, right_im }
    }

    pub const fn latency_frames() -> usize {
        BLOCK
    }

    pub fn drain_frames(&self) -> usize {
        BLOCK + self.tail + SAMPLE_RATE as usize
    }

    pub fn set_layers(&mut self, mask: u32) {
        self.layer_mask = mask & 7;
    }

    /// 合并高频姿态更新：仅校验并记录最新四元数，实际滤镜更新推迟到下一个音频块边界执行。
    pub fn set_listener_rotation(&mut self, rotation: ListenerRotation) -> Result<()> {
        let normalized = normalize_listener(rotation)?;
        self.pending_rotation = Some(normalized);
        Ok(())
    }

    /// 立即生效当前姿态（用于 reset 后重建滤镜，避免首块产生 128 样本交叉淡化）。
    pub fn snap_listener_rotation(&mut self, rotation: ListenerRotation) -> Result<()> {
        self.pending_rotation = None;
        self.apply_listener_rotation(rotation, true)
    }

    fn apply_listener_rotation(&mut self, rotation: ListenerRotation, immediate: bool) -> Result<()> {
        let rotation = normalize_listener(rotation)?;
        let hrir_len = self.hrir_buf_l.len();
        let dp_total = self.direct_padding + hrir_len;
        let brir_len = self.brir_buf_l.len();
        let ep_total = self.room_padding + brir_len;

        for c in 0..MAX_CHANNELS {
            if self.is_lfe[c] {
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

            // 直达 HRIR：球面网格加速查询 + 零分配缓冲
            let delays = self.moving_hrir.evaluate_separate_into(
                dir[0],
                dir[1],
                &mut self.hrir_buf_l,
                &mut self.hrir_buf_r,
            )?;
            let gain_d = self.direct_gain[c];
            for ear in 0..2usize {
                self.padded_taps[..self.direct_padding].fill(0.0);
                let src = if ear == 0 { &self.hrir_buf_l } else { &self.hrir_buf_r };
                for i in 0..hrir_len {
                    self.padded_taps[self.direct_padding + i] = src[i] * gain_d;
                }
                let taps = &self.padded_taps[..dp_total];
                if immediate {
                    self.direct_filters[2 * c + ear].set_immediate(&self.fft, taps, &mut self.pad_buf)?;
                } else {
                    self.direct_filters[2 * c + ear].queue(&self.fft, taps, &mut self.pad_buf)?;
                }
                if !self.hrir_baked_delay {
                    self.direct_delays[2 * c + ear].set_target(delays[ear])?;
                }
            }

            // 早反射 BRIR：最近邻格点查缓存（>92% 巡游帧格点未变，零 FFT！）
            if self.brir_nearest {
                let rec = self
                    .moving_brir
                    .nearest_record_index(dir[0], dir[1])?
                    .expect("brir_nearest checked");
                if immediate {
                    if self.brir_cache[rec].is_none() {
                        self.brir_cache[rec] = Some(Self::build_brir_record(
                            &self.fft,
                            &self.moving_brir,
                            rec,
                            &self.early_window,
                            self.room_padding,
                            self.early_partitions,
                            &mut self.brir_buf_l,
                            &mut self.brir_buf_r,
                            &mut self.padded_taps,
                            &mut self.pad_buf,
                        ));
                    }
                    self.curr_brir_rec[c] = rec;
                    self.pending_brir_rec[c] = None;
                } else if rec != self.curr_brir_rec[c] {
                    if self.brir_cache[rec].is_none() {
                        self.brir_cache[rec] = Some(Self::build_brir_record(
                            &self.fft,
                            &self.moving_brir,
                            rec,
                            &self.early_window,
                            self.room_padding,
                            self.early_partitions,
                            &mut self.brir_buf_l,
                            &mut self.brir_buf_r,
                            &mut self.padded_taps,
                            &mut self.pad_buf,
                        ));
                    }
                    self.pending_brir_rec[c] = Some(rec);
                } else {
                    self.pending_brir_rec[c] = None;
                }
            } else {
                let _ = self.moving_brir.evaluate_separate_into(
                    dir[0],
                    dir[1],
                    &mut self.brir_buf_l,
                    &mut self.brir_buf_r,
                )?;
                let gain_e = self.early_gain[c];
                for ear in 0..2usize {
                    self.padded_taps[..self.room_padding].fill(0.0);
                    let src = if ear == 0 { &self.brir_buf_l } else { &self.brir_buf_r };
                    for i in 0..brir_len {
                        self.padded_taps[self.room_padding + i] = (src[i] * self.early_window[i]) * gain_e;
                    }
                    let taps = &self.padded_taps[..ep_total];
                    if immediate {
                        self.fallback_early_filters[2 * c + ear].set_immediate(&self.fft, taps, &mut self.pad_buf)?;
                    } else {
                        self.fallback_early_filters[2 * c + ear].queue(&self.fft, taps, &mut self.pad_buf)?;
                    }
                }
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
        for f in &mut self.direct_filters {
            f.reset();
        }
        for f in &mut self.fallback_early_filters {
            f.reset();
        }
        for d in &mut self.direct_delays {
            d.reset();
        }
        self.shared_direct_delay_l.reset();
        self.shared_direct_delay_r.reset();
        self.direct_overlap_l.fill(0.0);
        self.direct_overlap_r.fill(0.0);
        for buf in &mut self.direct_ch_out {
            buf.fill(0.0);
        }
        for d in &mut self.late_decorrelation {
            d.reset();
        }
        self.late_convolver.reset();
        self.block_pos = 0;
        for buf in &mut self.in_buf {
            buf.fill(0.0);
        }
        self.direct_out_l.fill(0.0);
        self.direct_out_r.fill(0.0);
        self.early_out_l.fill(0.0);
        self.early_out_r.fill(0.0);
        self.late_out_l.fill(0.0);
        self.late_out_r.fill(0.0);
        self.hist_head = 0;
        self.hist_re.fill(0.0);
        self.hist_im.fill(0.0);
        self.early_hist_re.fill(0.0);
        self.early_hist_im.fill(0.0);
        self.early_overlap_l.fill(0.0);
        self.early_overlap_r.fill(0.0);
        for (cur, pend) in self.curr_brir_rec.iter_mut().zip(self.pending_brir_rec.iter_mut()) {
            if let Some(next) = pend.take() {
                *cur = next;
            }
        }
        self.layer_gains = [1.0; 3];
        self.pending_rotation = None;
        self.refresh_directions = true;
    }

    /// 处理单个通道单耳直达/回退卷积器（共享 `hist_re`/`hist_im`）。
    fn run_shared_convolver(
        fft: &RealFft,
        filter: &mut DirectFilterState,
        ch_hist_re: &[f32],
        ch_hist_im: &[f32],
        ring_len: usize,
        head: usize,
        acc_re: &mut [f32; HALF],
        acc_im: &mut [f32; HALF],
        work_re: &mut [f32; HALF],
        work_im: &mut [f32; HALF],
        time_out: &mut [f32; FFT_SIZE],
        out: &mut [f32; BLOCK],
    ) {
        let parts = filter.partitions;
        if filter.pending && !filter.fading {
            core::mem::swap(&mut filter.next_re, &mut filter.pending_re);
            core::mem::swap(&mut filter.next_im, &mut filter.pending_im);
            let prev = (head + ring_len - 1) % ring_len;
            if parts == 1 {
                let s = prev * HALF;
                spectrum_mul_into(
                    &ch_hist_re[s..s + HALF],
                    &ch_hist_im[s..s + HALF],
                    &filter.next_re[..HALF],
                    &filter.next_im[..HALF],
                    acc_re,
                    acc_im,
                );
            } else {
                acc_re.fill(0.0);
                acc_im.fill(0.0);
                for p in 0..parts {
                    let s = ((prev + ring_len - p) % ring_len) * HALF;
                    let f = p * HALF;
                    spectrum_mac_into(
                        &ch_hist_re[s..s + HALF],
                        &ch_hist_im[s..s + HALF],
                        &filter.next_re[f..f + HALF],
                        &filter.next_im[f..f + HALF],
                        acc_re,
                        acc_im,
                    );
                }
            }
            fft.inverse(acc_re, acc_im, work_re, work_im, time_out);
            filter.next_overlap.copy_from_slice(&time_out[BLOCK..FFT_SIZE]);
            filter.fading = true;
            filter.pending = false;
        }

        // 当前活跃滤镜
        if parts == 1 {
            let s = head * HALF;
            spectrum_mul_into(
                &ch_hist_re[s..s + HALF],
                &ch_hist_im[s..s + HALF],
                &filter.active_re[..HALF],
                &filter.active_im[..HALF],
                acc_re,
                acc_im,
            );
        } else {
            acc_re.fill(0.0);
            acc_im.fill(0.0);
            for p in 0..parts {
                let s = ((head + ring_len - p) % ring_len) * HALF;
                let f = p * HALF;
                spectrum_mac_into(
                    &ch_hist_re[s..s + HALF],
                    &ch_hist_im[s..s + HALF],
                    &filter.active_re[f..f + HALF],
                    &filter.active_im[f..f + HALF],
                    acc_re,
                    acc_im,
                );
            }
        }
        fft.inverse(acc_re, acc_im, work_re, work_im, time_out);
        for i in 0..BLOCK {
            out[i] = time_out[i] + filter.overlap[i];
            filter.overlap[i] = time_out[BLOCK + i];
        }

        // 128 样本平滑交叉淡化（权重与原 `PartitionedConvolver` 严格一致）
        if filter.fading {
            if parts == 1 {
                let s = head * HALF;
                spectrum_mul_into(
                    &ch_hist_re[s..s + HALF],
                    &ch_hist_im[s..s + HALF],
                    &filter.next_re[..HALF],
                    &filter.next_im[..HALF],
                    acc_re,
                    acc_im,
                );
            } else {
                acc_re.fill(0.0);
                acc_im.fill(0.0);
                for p in 0..parts {
                    let s = ((head + ring_len - p) % ring_len) * HALF;
                    let f = p * HALF;
                    spectrum_mac_into(
                        &ch_hist_re[s..s + HALF],
                        &ch_hist_im[s..s + HALF],
                        &filter.next_re[f..f + HALF],
                        &filter.next_im[f..f + HALF],
                        acc_re,
                        acc_im,
                    );
                }
            }
            fft.inverse(acc_re, acc_im, work_re, work_im, time_out);
            const INV_BLOCK: f32 = 1.0 / (BLOCK as f32);
            for i in 0..BLOCK {
                let next = time_out[i] + filter.next_overlap[i];
                filter.next_overlap[i] = time_out[BLOCK + i];
                let old_weight = ((BLOCK - 1 - i) as f32) * INV_BLOCK;
                out[i] = old_weight * out[i] + (1.0 - old_weight) * next;
            }
            core::mem::swap(&mut filter.active_re, &mut filter.next_re);
            core::mem::swap(&mut filter.active_im, &mut filter.next_im);
            filter.overlap = filter.next_overlap;
            filter.fading = false;
        }
    }

    fn process_block(&mut self) {
        let ring = self.ring_len;
        let head = self.hist_head;
        let ch_stride = ring * HALF;

        // 1. 后期混响发送（跳过 LFE）+ 每通道 1 次 256 点实数前向 FFT
        let mut send_block = [0.0f32; BLOCK];
        for c in 0..MAX_CHANNELS {
            let lfe = self.is_lfe[c];
            if !lfe {
                let send_gain = self.late_send[c];
                let dec = &mut self.late_decorrelation[c];
                for i in 0..BLOCK {
                    send_block[i] += dec.process(send_gain * self.in_buf[c][i]);
                }
            }
            let base = c * ch_stride + head * HALF;
            self.fft.forward_zero_padded(
                &self.in_buf[c],
                &mut self.hist_re[base..base + HALF],
                &mut self.hist_im[base..base + HALF],
            );
            if self.brir_nearest && !lfe {
                let eg = self.early_gain[c];
                let src_re = &self.hist_re[base..base + HALF];
                let src_im = &self.hist_im[base..base + HALF];
                let dst_re = &mut self.early_hist_re[base..base + HALF];
                let dst_im = &mut self.early_hist_im[base..base + HALF];
                for k in 0..HALF {
                    dst_re[k] = src_re[k] * eg;
                    dst_im[k] = src_im[k] * eg;
                }
            }
        }

        // 2. 直达 HRIR 路径
        self.direct_out_l.fill(0.0);
        self.direct_out_r.fill(0.0);
        let mut tmp_block = [0.0f32; BLOCK];
        if self.hrir_baked_delay {
            // 烘焙延迟预设（general.appleir）：全部 11 个非 LFE 声道频域合并，仅做 2 次 IFFT 与 2 次共享延迟
            self.acc_l_re.fill(0.0);
            self.acc_l_im.fill(0.0);
            self.acc_r_re.fill(0.0);
            self.acc_r_im.fill(0.0);
            let mut any_pending = false;
            for c in 0..MAX_CHANNELS {
                if self.is_lfe[c] {
                    continue;
                }
                let fl = &self.direct_filters[2 * c];
                let fr = &self.direct_filters[2 * c + 1];
                if fl.pending || fr.pending {
                    any_pending = true;
                }
                let h_base = c * ch_stride;
                let parts = fl.partitions;
                if parts == 1 {
                    let s = h_base + head * HALF;
                    let x_re = &self.hist_re[s..s + HALF];
                    let x_im = &self.hist_im[s..s + HALF];
                    spectrum_mac_into(
                        x_re, x_im,
                        &fl.active_re[..HALF], &fl.active_im[..HALF],
                        &mut self.acc_l_re, &mut self.acc_l_im,
                    );
                    spectrum_mac_into(
                        x_re, x_im,
                        &fr.active_re[..HALF], &fr.active_im[..HALF],
                        &mut self.acc_r_re, &mut self.acc_r_im,
                    );
                } else {
                    for p in 0..parts {
                        let s = h_base + ((head + ring - p) % ring) * HALF;
                        let f = p * HALF;
                        let x_re = &self.hist_re[s..s + HALF];
                        let x_im = &self.hist_im[s..s + HALF];
                        spectrum_mac_into(
                            x_re, x_im,
                            &fl.active_re[f..f + HALF], &fl.active_im[f..f + HALF],
                            &mut self.acc_l_re, &mut self.acc_l_im,
                        );
                        spectrum_mac_into(
                            x_re, x_im,
                            &fr.active_re[f..f + HALF], &fr.active_im[f..f + HALF],
                            &mut self.acc_r_re, &mut self.acc_r_im,
                        );
                    }
                }
            }

            self.fft.inverse(&self.acc_l_re, &self.acc_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
            for i in 0..BLOCK {
                self.direct_out_l[i] = self.time_out[i] + self.direct_overlap_l[i];
                self.direct_overlap_l[i] = self.time_out[BLOCK + i];
            }
            self.fft.inverse(&self.acc_r_re, &self.acc_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
            for i in 0..BLOCK {
                self.direct_out_r[i] = self.time_out[i] + self.direct_overlap_r[i];
                self.direct_overlap_r[i] = self.time_out[BLOCK + i];
            }

            if any_pending {
                let prev = (head + ring - 1) % ring;
                self.acc_l_re.fill(0.0);
                self.acc_l_im.fill(0.0);
                self.acc_r_re.fill(0.0);
                self.acc_r_im.fill(0.0);
                self.delta_l_re.fill(0.0);
                self.delta_l_im.fill(0.0);
                self.delta_r_re.fill(0.0);
                self.delta_r_im.fill(0.0);

                for c in 0..MAX_CHANNELS {
                    if self.is_lfe[c] {
                        continue;
                    }
                    let h_base = c * ch_stride;
                    for ear in 0..2usize {
                        let f = &mut self.direct_filters[2 * c + ear];
                        if !f.pending {
                            continue;
                        }
                        let parts = f.partitions;
                        let (p_re, p_im, d_re, d_im) = if ear == 0 {
                            (&mut self.acc_l_re, &mut self.acc_l_im, &mut self.delta_l_re, &mut self.delta_l_im)
                        } else {
                            (&mut self.acc_r_re, &mut self.acc_r_im, &mut self.delta_r_re, &mut self.delta_r_im)
                        };
                        if parts == 1 {
                            let sp = h_base + prev * HALF;
                            let sc = h_base + head * HALF;
                            spectrum_mac_delta_into(
                                &self.hist_re[sp..sp + HALF], &self.hist_im[sp..sp + HALF],
                                &f.pending_re[..HALF], &f.pending_im[..HALF],
                                &f.active_re[..HALF], &f.active_im[..HALF],
                                p_re, p_im,
                            );
                            spectrum_mac_delta_into(
                                &self.hist_re[sc..sc + HALF], &self.hist_im[sc..sc + HALF],
                                &f.pending_re[..HALF], &f.pending_im[..HALF],
                                &f.active_re[..HALF], &f.active_im[..HALF],
                                d_re, d_im,
                            );
                        } else {
                            for p in 0..parts {
                                let off = p * HALF;
                                let sp = h_base + ((prev + ring - p) % ring) * HALF;
                                let sc = h_base + ((head + ring - p) % ring) * HALF;
                                spectrum_mac_delta_into(
                                    &self.hist_re[sp..sp + HALF], &self.hist_im[sp..sp + HALF],
                                    &f.pending_re[off..off + HALF], &f.pending_im[off..off + HALF],
                                    &f.active_re[off..off + HALF], &f.active_im[off..off + HALF],
                                    p_re, p_im,
                                );
                                spectrum_mac_delta_into(
                                    &self.hist_re[sc..sc + HALF], &self.hist_im[sc..sc + HALF],
                                    &f.pending_re[off..off + HALF], &f.pending_im[off..off + HALF],
                                    &f.active_re[off..off + HALF], &f.active_im[off..off + HALF],
                                    d_re, d_im,
                                );
                            }
                        }
                        core::mem::swap(&mut f.active_re, &mut f.pending_re);
                        core::mem::swap(&mut f.active_im, &mut f.pending_im);
                        f.pending = false;
                    }
                }

                const INV_BLOCK: f32 = 1.0 / (BLOCK as f32);
                let mut d_prev_ov = [0.0f32; BLOCK];
                self.fft.inverse(&self.acc_l_re, &self.acc_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                d_prev_ov.copy_from_slice(&self.time_out[BLOCK..FFT_SIZE]);
                self.fft.inverse(&self.delta_l_re, &self.delta_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                for i in 0..BLOCK {
                    let new_weight = 1.0 - ((BLOCK - 1 - i) as f32) * INV_BLOCK;
                    self.direct_out_l[i] += new_weight * (self.time_out[i] + d_prev_ov[i]);
                    self.direct_overlap_l[i] += self.time_out[BLOCK + i];
                }
                self.fft.inverse(&self.acc_r_re, &self.acc_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                d_prev_ov.copy_from_slice(&self.time_out[BLOCK..FFT_SIZE]);
                self.fft.inverse(&self.delta_r_re, &self.delta_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                for i in 0..BLOCK {
                    let new_weight = 1.0 - ((BLOCK - 1 - i) as f32) * INV_BLOCK;
                    self.direct_out_r[i] += new_weight * (self.time_out[i] + d_prev_ov[i]);
                    self.direct_overlap_r[i] += self.time_out[BLOCK + i];
                }
            }

            self.shared_direct_delay_l.process_in_place(&mut self.direct_out_l);
            self.shared_direct_delay_r.process_in_place(&mut self.direct_out_r);

            for c in 0..MAX_CHANNELS {
                if !self.is_lfe[c] {
                    continue;
                }
                let h_base = c * ch_stride;
                let h_re = &self.hist_re[h_base..h_base + ch_stride];
                let h_im = &self.hist_im[h_base..h_base + ch_stride];
                Self::run_shared_convolver(
                    &self.fft,
                    &mut self.direct_filters[2 * c],
                    h_re,
                    h_im,
                    ring,
                    head,
                    &mut self.acc_l_re,
                    &mut self.acc_l_im,
                    &mut self.work_re,
                    &mut self.work_im,
                    &mut self.time_out,
                    &mut tmp_block,
                );
                for i in 0..BLOCK {
                    self.direct_out_l[i] += tmp_block[i];
                    self.direct_out_r[i] += tmp_block[i];
                }
            }
        } else {
            // 动态分数延迟预设（movie.appleir）：保留每声道输出，待块外统一执行延迟线以保持精确子块时序
            for c in 0..MAX_CHANNELS {
                let h_base = c * ch_stride;
                let h_re = &self.hist_re[h_base..h_base + ch_stride];
                let h_im = &self.hist_im[h_base..h_base + ch_stride];
                if self.is_lfe[c] {
                    Self::run_shared_convolver(
                        &self.fft,
                        &mut self.direct_filters[2 * c],
                        h_re,
                        h_im,
                        ring,
                        head,
                        &mut self.acc_l_re,
                        &mut self.acc_l_im,
                        &mut self.work_re,
                        &mut self.work_im,
                        &mut self.time_out,
                        &mut tmp_block,
                    );
                    for i in 0..BLOCK {
                        self.direct_out_l[i] += tmp_block[i];
                        self.direct_out_r[i] += tmp_block[i];
                    }
                } else {
                    for ear in 0..2usize {
                        let idx = 2 * c + ear;
                        Self::run_shared_convolver(
                            &self.fft,
                            &mut self.direct_filters[idx],
                            h_re,
                            h_im,
                            ring,
                            head,
                            &mut self.acc_l_re,
                            &mut self.acc_l_im,
                            &mut self.work_re,
                            &mut self.work_im,
                            &mut self.time_out,
                            &mut self.direct_ch_out[idx],
                        );
                    }
                }
            }
        }

        // 3. 早反射 BRIR 路径
        if self.brir_nearest {
            self.acc_l_re.fill(0.0);
            self.acc_l_im.fill(0.0);
            self.acc_r_re.fill(0.0);
            self.acc_r_im.fill(0.0);
            let ep = self.early_partitions;
            let mut any_pending = false;

            for c in 0..MAX_CHANNELS {
                if self.is_lfe[c] {
                    continue;
                }
                if self.pending_brir_rec[c].is_some() {
                    any_pending = true;
                }
                let rec = self.curr_brir_rec[c];
                let spec = self.brir_cache[rec].as_ref().expect("brir cached");
                let h_base = c * ch_stride;
                for p in 0..ep {
                    let slot = (head + ring - p) % ring;
                    let s = h_base + slot * HALF;
                    let f = p * HALF;
                    let x_re = &self.early_hist_re[s..s + HALF];
                    let x_im = &self.early_hist_im[s..s + HALF];
                    spectrum_mac_into(
                        x_re, x_im,
                        &spec.left_re[f..f + HALF], &spec.left_im[f..f + HALF],
                        &mut self.acc_l_re, &mut self.acc_l_im,
                    );
                    spectrum_mac_into(
                        x_re, x_im,
                        &spec.right_re[f..f + HALF], &spec.right_im[f..f + HALF],
                        &mut self.acc_r_re, &mut self.acc_r_im,
                    );
                }
            }

            self.fft.inverse(&self.acc_l_re, &self.acc_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
            for i in 0..BLOCK {
                self.early_out_l[i] = self.time_out[i] + self.early_overlap_l[i];
                self.early_overlap_l[i] = self.time_out[BLOCK + i];
            }
            self.fft.inverse(&self.acc_r_re, &self.acc_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
            for i in 0..BLOCK {
                self.early_out_r[i] = self.time_out[i] + self.early_overlap_r[i];
                self.early_overlap_r[i] = self.time_out[BLOCK + i];
            }

            // 若有通道发生 BRIR 格点跳变，仅对变动通道计算增量 (H_new - H_old) 交叉淡化
            if any_pending {
                let prev = (head + ring - 1) % ring;
                self.acc_l_re.fill(0.0);
                self.acc_l_im.fill(0.0);
                self.acc_r_re.fill(0.0);
                self.acc_r_im.fill(0.0);
                self.delta_l_re.fill(0.0);
                self.delta_l_im.fill(0.0);
                self.delta_r_re.fill(0.0);
                self.delta_r_im.fill(0.0);

                for c in 0..MAX_CHANNELS {
                    if self.is_lfe[c] {
                        continue;
                    }
                    let Some(new_rec) = self.pending_brir_rec[c].take() else {
                        continue;
                    };
                    let old_rec = self.curr_brir_rec[c];
                    self.curr_brir_rec[c] = new_rec;
                    let old_s = self.brir_cache[old_rec].as_ref().expect("old brir cached");
                    let new_s = self.brir_cache[new_rec].as_ref().expect("new brir cached");
                    let h_base = c * ch_stride;
                    for p in 0..ep {
                        let f = p * HALF;
                        let sp = h_base + ((prev + ring - p) % ring) * HALF;
                        let sc = h_base + ((head + ring - p) % ring) * HALF;
                        spectrum_mac_delta_into(
                            &self.early_hist_re[sp..sp + HALF], &self.early_hist_im[sp..sp + HALF],
                            &new_s.left_re[f..f + HALF], &new_s.left_im[f..f + HALF],
                            &old_s.left_re[f..f + HALF], &old_s.left_im[f..f + HALF],
                            &mut self.acc_l_re, &mut self.acc_l_im,
                        );
                        spectrum_mac_delta_into(
                            &self.early_hist_re[sp..sp + HALF], &self.early_hist_im[sp..sp + HALF],
                            &new_s.right_re[f..f + HALF], &new_s.right_im[f..f + HALF],
                            &old_s.right_re[f..f + HALF], &old_s.right_im[f..f + HALF],
                            &mut self.acc_r_re, &mut self.acc_r_im,
                        );
                        spectrum_mac_delta_into(
                            &self.early_hist_re[sc..sc + HALF], &self.early_hist_im[sc..sc + HALF],
                            &new_s.left_re[f..f + HALF], &new_s.left_im[f..f + HALF],
                            &old_s.left_re[f..f + HALF], &old_s.left_im[f..f + HALF],
                            &mut self.delta_l_re, &mut self.delta_l_im,
                        );
                        spectrum_mac_delta_into(
                            &self.early_hist_re[sc..sc + HALF], &self.early_hist_im[sc..sc + HALF],
                            &new_s.right_re[f..f + HALF], &new_s.right_im[f..f + HALF],
                            &old_s.right_re[f..f + HALF], &old_s.right_im[f..f + HALF],
                            &mut self.delta_r_re, &mut self.delta_r_im,
                        );
                    }
                }

                const INV_BLOCK: f32 = 1.0 / (BLOCK as f32);
                // 左耳增量淡化
                let mut d_prev_ov = [0.0f32; BLOCK];
                self.fft.inverse(&self.acc_l_re, &self.acc_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                d_prev_ov.copy_from_slice(&self.time_out[BLOCK..FFT_SIZE]);
                self.fft.inverse(&self.delta_l_re, &self.delta_l_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                for i in 0..BLOCK {
                    let new_weight = 1.0 - ((BLOCK - 1 - i) as f32) * INV_BLOCK;
                    self.early_out_l[i] += new_weight * (self.time_out[i] + d_prev_ov[i]);
                    self.early_overlap_l[i] += self.time_out[BLOCK + i];
                }
                // 右耳增量淡化
                self.fft.inverse(&self.acc_r_re, &self.acc_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                d_prev_ov.copy_from_slice(&self.time_out[BLOCK..FFT_SIZE]);
                self.fft.inverse(&self.delta_r_re, &self.delta_r_im, &mut self.work_re, &mut self.work_im, &mut self.time_out);
                for i in 0..BLOCK {
                    let new_weight = 1.0 - ((BLOCK - 1 - i) as f32) * INV_BLOCK;
                    self.early_out_r[i] += new_weight * (self.time_out[i] + d_prev_ov[i]);
                    self.early_overlap_r[i] += self.time_out[BLOCK + i];
                }
            }
        } else {
            self.early_out_l.fill(0.0);
            self.early_out_r.fill(0.0);
            for c in 0..MAX_CHANNELS {
                let h_base = c * ch_stride;
                let h_re = &self.hist_re[h_base..h_base + ch_stride];
                let h_im = &self.hist_im[h_base..h_base + ch_stride];
                for ear in 0..2usize {
                    Self::run_shared_convolver(
                        &self.fft,
                        &mut self.fallback_early_filters[2 * c + ear],
                        h_re,
                        h_im,
                        ring,
                        head,
                        &mut self.acc_l_re,
                        &mut self.acc_l_im,
                        &mut self.work_re,
                        &mut self.work_im,
                        &mut self.time_out,
                        &mut tmp_block,
                    );
                    let dst = if ear == 0 { &mut self.early_out_l } else { &mut self.early_out_r };
                    for i in 0..BLOCK {
                        dst[i] += tmp_block[i];
                    }
                }
            }
        }

        // 4. 后期混响（零额外延迟三层非均匀分段立体声卷积）
        self.late_convolver.process_block_128(&send_block, &mut self.late_out_l, &mut self.late_out_r);

        self.hist_head = (head + 1) % ring;
    }

    /// 处理 12 路平面 7.1.4 扬声器输入，输出双耳立体声 `out_left` / `out_right`。
    pub fn process_channels(
        &mut self,
        planes: &[&[f32]; MAX_CHANNELS],
        out_left: &mut [f32],
        out_right: &mut [f32],
        frames: usize,
    ) {
        // 在音频块边界消费合并后的最新头部姿态
        if let Some(rot) = self.pending_rotation.take() {
            let _ = self.apply_listener_rotation(rot, false);
        }

        if self.hrir_baked_delay {
            let mut i = 0usize;
            while i < frames {
                let count = (frames - i).min(BLOCK - self.block_pos);
                let pos = self.block_pos;

                // 复制本段 12 路输入（LFE 施加低通）
                for c in 0..MAX_CHANNELS {
                    let src = &planes[c][i..i + count];
                    let dst = &mut self.in_buf[c][pos..pos + count];
                    if self.is_lfe[c] {
                        let lp = &mut self.lfe_lowpass[c];
                        for j in 0..count {
                            dst[j] = lp.process(src[j]);
                        }
                    } else {
                        dst.copy_from_slice(src);
                    }
                }

                // 输出上一块的结果并按样本平滑三声层增益
                let t0 = if (self.layer_mask & 1) != 0 { 1.0f32 } else { 0.0f32 };
                let t1 = if (self.layer_mask & 2) != 0 { 1.0f32 } else { 0.0f32 };
                let t2 = if (self.layer_mask & 4) != 0 { 1.0f32 } else { 0.0f32 };
                for j in 0..count {
                    self.layer_gains[0] += (t0 - self.layer_gains[0]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                    self.layer_gains[1] += (t1 - self.layer_gains[1]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                    self.layer_gains[2] += (t2 - self.layer_gains[2]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                    let g0 = self.layer_gains[0];
                    let g1 = self.layer_gains[1];
                    let g2 = self.layer_gains[2];
                    let k = pos + j;
                    out_left[i + j] = self.direct_out_l[k] * g0 + self.early_out_l[k] * g1 + self.late_out_l[k] * g2;
                    out_right[i + j] = self.direct_out_r[k] * g0 + self.early_out_r[k] * g1 + self.late_out_r[k] * g2;
                }

                self.block_pos += count;
                i += count;
                if self.block_pos == BLOCK {
                    self.process_block();
                    self.block_pos = 0;
                }
            }
        } else {
            let mut base = 0usize;
            while base < frames {
                let chunk_len = (frames - base).min(DELAY_CHUNK);
                let mut rel = 0usize;
                while rel < chunk_len {
                    let count = (chunk_len - rel).min(BLOCK - self.block_pos);
                    let pos = self.block_pos;

                    for c in 0..MAX_CHANNELS {
                        let src = &planes[c][base + rel..base + rel + count];
                        let dst = &mut self.in_buf[c][pos..pos + count];
                        if self.is_lfe[c] {
                            let lp = &mut self.lfe_lowpass[c];
                            for j in 0..count {
                                dst[j] = lp.process(src[j]);
                            }
                        } else {
                            dst.copy_from_slice(src);
                        }
                    }

                    let t0 = if (self.layer_mask & 1) != 0 { 1.0f32 } else { 0.0f32 };
                    let t1 = if (self.layer_mask & 2) != 0 { 1.0f32 } else { 0.0f32 };
                    let t2 = if (self.layer_mask & 4) != 0 { 1.0f32 } else { 0.0f32 };
                    for j in 0..count {
                        self.layer_gains[0] += (t0 - self.layer_gains[0]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                        self.layer_gains[1] += (t1 - self.layer_gains[1]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                        self.layer_gains[2] += (t2 - self.layer_gains[2]).clamp(-LAYER_RAMP_STEP, LAYER_RAMP_STEP);
                        let g0 = self.layer_gains[0];
                        let g1 = self.layer_gains[1];
                        let g2 = self.layer_gains[2];
                        let k = pos + j;
                        self.direct_mix_buf[rel + j] = g0;
                        out_left[base + rel + j] = self.direct_out_l[k] * g0 + self.early_out_l[k] * g1 + self.late_out_l[k] * g2;
                        out_right[base + rel + j] = self.direct_out_r[k] * g0 + self.early_out_r[k] * g1 + self.late_out_r[k] * g2;
                    }
                    for c in 0..MAX_CHANNELS {
                        if self.is_lfe[c] {
                            continue;
                        }
                        let idx0 = 2 * c;
                        let idx1 = idx0 + 1;
                        self.direct_ch_frame[idx0 * DELAY_CHUNK + rel..idx0 * DELAY_CHUNK + rel + count]
                            .copy_from_slice(&self.direct_ch_out[idx0][pos..pos + count]);
                        self.direct_ch_frame[idx1 * DELAY_CHUNK + rel..idx1 * DELAY_CHUNK + rel + count]
                            .copy_from_slice(&self.direct_ch_out[idx1][pos..pos + count]);
                    }

                    self.block_pos += count;
                    rel += count;
                    if self.block_pos == BLOCK {
                        self.process_block();
                        self.block_pos = 0;
                    }
                }

                // 在块外统一执行每声道动态分数延迟线，保证与原实现一致的 8 样本子块对齐与即时目标响应
                for c in 0..MAX_CHANNELS {
                    if self.is_lfe[c] {
                        continue;
                    }
                    for ear in 0..2usize {
                        let idx = 2 * c + ear;
                        let slice = &mut self.direct_ch_frame[idx * DELAY_CHUNK..idx * DELAY_CHUNK + chunk_len];
                        self.direct_delays[idx].process_in_place(slice);
                        let out = if ear == 0 { &mut *out_left } else { &mut *out_right };
                        for j in 0..chunk_len {
                            out[base + j] += slice[j] * self.direct_mix_buf[j];
                        }
                    }
                }
                base += chunk_len;
            }
        }
    }
}
