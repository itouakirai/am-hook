//! Apple 空间音频基础 DSP 原语：基 2 FFT、均匀分段卷积（带平滑频谱交叉淡化）、
//! 二阶滤波器、全通去相关器、房间对齐/增益/窗、分数延迟线与听者四元数旋转。

use std::f32::consts::PI as PI_F32;
use std::f64::consts::PI as PI_F64;
use std::sync::OnceLock;

use crate::{fail, ErrorKind, Result};

pub const SAMPLE_RATE: f32 = 48_000.0;

#[derive(Clone, Copy, Default)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    pub const fn conj(self) -> Self {
        Self { re: self.re, im: -self.im }
    }
}

/// 非归一化正变换、1/N 逆变换的基 2 FFT。
#[derive(Clone)]
pub struct Radix2Fft {
    n: usize,
    reverse: Vec<usize>,
    roots: Vec<Complex>,
}

impl Radix2Fft {
    pub fn new(n: usize) -> Result<Self> {
        if n < 2 || (n & (n - 1)) != 0 {
            return fail(ErrorKind::InvalidArgument, "apple", "FFT size must be a power of two");
        }
        let mut reverse = vec![0usize; n];
        for (i, slot) in reverse.iter_mut().enumerate() {
            let mut v = i;
            let mut r = 0usize;
            let mut bits = n;
            while bits > 1 {
                r = (r << 1) | (v & 1);
                v >>= 1;
                bits >>= 1;
            }
            *slot = r;
        }
        let mut roots = Vec::with_capacity(n / 2);
        for i in 0..n / 2 {
            let angle = -2.0f32 * PI_F32 * (i as f32) / (n as f32);
            roots.push(Complex::new(angle.cos(), angle.sin()));
        }
        Ok(Self { n, reverse, roots })
    }

    pub fn transform(&self, x: &mut [Complex], inverse: bool) {
        debug_assert_eq!(x.len(), self.n);
        for i in 0..self.n {
            let r = self.reverse[i];
            if r > i {
                x.swap(i, r);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let root_stride = self.n / len;
            let half = len / 2;
            let mut base = 0;
            while base < self.n {
                let mut root = 0;
                for j in 0..half {
                    let w = if inverse { self.roots[root].conj() } else { self.roots[root] };
                    let a = x[base + j];
                    let s = x[base + j + half];
                    let b = Complex::new(w.re * s.re - w.im * s.im, w.re * s.im + w.im * s.re);
                    x[base + j] = Complex::new(a.re + b.re, a.im + b.im);
                    x[base + j + half] = Complex::new(a.re - b.re, a.im - b.im);
                    root += root_stride;
                }
                base += len;
            }
            len <<= 1;
        }
        if inverse {
            let inv = 1.0f32 / (self.n as f32);
            for v in x.iter_mut() {
                v.re *= inv;
                v.im *= inv;
            }
        }
    }
}

/// 均匀分段重叠相加卷积器（块长 128，FFT 大小 256），支持头部旋转时的频谱平滑交叉淡化。
pub struct PartitionedConvolver {
    fft: Radix2Fft,
    partitions: usize,
    position: usize,
    head: usize,
    filters: Vec<Complex>,
    history: Vec<Complex>,
    next_filters: Vec<Complex>,
    pending_filters: Vec<Complex>,
    fade_length: usize,
    fade_remaining: usize,
    pending_fade: usize,
    pending: bool,
    scratch: [Complex; Self::SIZE],
    input: [f32; Self::BLOCK],
    output: [f32; Self::BLOCK],
    overlap: [f32; Self::BLOCK],
    next_overlap: [f32; Self::BLOCK],
}

impl PartitionedConvolver {
    pub const BLOCK: usize = 128;
    pub const SIZE: usize = 2 * Self::BLOCK;

    pub fn new(taps: &[f32]) -> Result<Self> {
        if taps.is_empty() {
            return fail(ErrorKind::InvalidArgument, "apple", "Empty impulse response");
        }
        let fft = Radix2Fft::new(Self::SIZE)?;
        let partitions = taps.len().div_ceil(Self::BLOCK);
        let mut filters = vec![Complex::default(); partitions * Self::SIZE];
        for p in 0..partitions {
            let h = &mut filters[p * Self::SIZE..(p + 1) * Self::SIZE];
            for i in 0..Self::BLOCK {
                let idx = p * Self::BLOCK + i;
                if idx >= taps.len() {
                    break;
                }
                h[i] = Complex::new(taps[idx], 0.0);
            }
            fft.transform(h, false);
        }
        Ok(Self {
            fft,
            partitions,
            position: 0,
            head: 0,
            filters,
            history: vec![Complex::default(); (partitions + 1) * Self::SIZE],
            next_filters: Vec::new(),
            pending_filters: Vec::new(),
            fade_length: 0,
            fade_remaining: 0,
            pending_fade: 0,
            pending: false,
            scratch: [Complex::default(); Self::SIZE],
            input: [0.0; Self::BLOCK],
            output: [0.0; Self::BLOCK],
            overlap: [0.0; Self::BLOCK],
            next_overlap: [0.0; Self::BLOCK],
        })
    }

    pub fn prepare_updates(&mut self) {
        self.next_filters.resize(self.filters.len(), Complex::default());
        self.pending_filters.resize(self.filters.len(), Complex::default());
    }

    pub fn set_taps_immediate(&mut self, taps: &[f32]) -> Result<()> {
        if taps.is_empty() || taps.len() > self.partitions * Self::BLOCK {
            return fail(ErrorKind::InvalidArgument, "apple", "Oversized convolver update");
        }
        if taps.iter().any(|x| !x.is_finite()) {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite convolver update");
        }
        self.filters.fill(Complex::default());
        for p in 0..self.partitions {
            let h = &mut self.filters[p * Self::SIZE..(p + 1) * Self::SIZE];
            for i in 0..Self::BLOCK {
                let idx = p * Self::BLOCK + i;
                if idx >= taps.len() {
                    break;
                }
                h[i] = Complex::new(taps[idx], 0.0);
            }
            self.fft.transform(h, false);
        }
        self.pending = false;
        self.fade_remaining = 0;
        Ok(())
    }

    pub fn queue_taps(&mut self, taps: &[f32], fade_frames: usize) -> Result<()> {
        if self.pending_filters.is_empty() || taps.is_empty() || taps.len() > self.partitions * Self::BLOCK {
            return fail(ErrorKind::InvalidArgument, "apple", "Unprepared or oversized convolver update");
        }
        if taps.iter().any(|x| !x.is_finite()) {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite convolver update");
        }
        self.pending_filters.fill(Complex::default());
        for p in 0..self.partitions {
            let h = &mut self.pending_filters[p * Self::SIZE..(p + 1) * Self::SIZE];
            for i in 0..Self::BLOCK {
                let idx = p * Self::BLOCK + i;
                if idx >= taps.len() {
                    break;
                }
                h[i] = Complex::new(taps[idx], 0.0);
            }
            self.fft.transform(h, false);
        }
        self.pending_fade = fade_frames;
        self.pending = true;
        Ok(())
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let result = self.output[self.position];
        self.input[self.position] = x;
        self.position += 1;
        if self.position == Self::BLOCK {
            self.process_block();
        }
        result
    }

    fn process_block(&mut self) {
        let ring = self.partitions + 1;
        if self.pending && self.fade_remaining == 0 {
            core::mem::swap(&mut self.next_filters, &mut self.pending_filters);
            Self::sum_into(
                &self.fft,
                self.partitions,
                &self.history,
                &self.next_filters,
                (self.head + self.partitions) % ring,
                &mut self.scratch,
            );
            for i in 0..Self::BLOCK {
                self.next_overlap[i] = self.scratch[Self::BLOCK + i].re;
            }
            self.fade_length = self.pending_fade;
            self.fade_remaining = self.fade_length.saturating_sub(1);
            self.pending = false;
            if self.fade_remaining == 0 {
                core::mem::swap(&mut self.filters, &mut self.next_filters);
                self.overlap = self.next_overlap;
            }
        }
        let h = &mut self.history[self.head * Self::SIZE..(self.head + 1) * Self::SIZE];
        h.fill(Complex::default());
        for i in 0..Self::BLOCK {
            h[i] = Complex::new(self.input[i], 0.0);
        }
        self.fft.transform(h, false);
        Self::sum_into(
            &self.fft,
            self.partitions,
            &self.history,
            &self.filters,
            self.head,
            &mut self.scratch,
        );
        for i in 0..Self::BLOCK {
            self.output[i] = self.scratch[i].re + self.overlap[i];
            self.overlap[i] = self.scratch[Self::BLOCK + i].re;
        }
        if self.fade_remaining != 0 {
            Self::sum_into(
                &self.fft,
                self.partitions,
                &self.history,
                &self.next_filters,
                self.head,
                &mut self.scratch,
            );
            for i in 0..Self::BLOCK {
                let next = self.scratch[i].re + self.next_overlap[i];
                self.next_overlap[i] = self.scratch[Self::BLOCK + i].re;
                let old_weight = (self.fade_remaining as f32) / (self.fade_length as f32);
                self.output[i] = old_weight * self.output[i] + (1.0f32 - old_weight) * next;
                if self.fade_remaining != 0 {
                    self.fade_remaining -= 1;
                }
            }
            if self.fade_remaining == 0 {
                core::mem::swap(&mut self.filters, &mut self.next_filters);
                self.overlap = self.next_overlap;
            }
        }
        self.head = (self.head + 1) % ring;
        self.position = 0;
    }

    fn sum_into(
        fft: &Radix2Fft,
        partitions: usize,
        history: &[Complex],
        filters: &[Complex],
        newest: usize,
        scratch: &mut [Complex; Self::SIZE],
    ) {
        scratch.fill(Complex::default());
        let ring = partitions + 1;
        for p in 0..partitions {
            let offset = ((newest + ring - p) % ring) * Self::SIZE;
            let foff = p * Self::SIZE;
            // 实输入与实脉冲响应频谱共轭对称，仅累加 DC 到 Nyquist（0..=128）
            for k in 0..=Self::SIZE / 2 {
                let a = history[offset + k];
                let b = filters[foff + k];
                let s = scratch[k];
                scratch[k] = Complex::new(
                    s.re + (a.re * b.re - a.im * b.im),
                    s.im + (a.re * b.im + a.im * b.re),
                );
            }
        }
        for k in 1..Self::SIZE / 2 {
            scratch[Self::SIZE - k] = scratch[k].conj();
        }
        fft.transform(scratch, true);
    }

    pub fn reset(&mut self) {
        self.history.fill(Complex::default());
        self.input.fill(0.0);
        self.output.fill(0.0);
        self.overlap.fill(0.0);
        self.position = 0;
        self.head = 0;
        if self.fade_remaining != 0 {
            core::mem::swap(&mut self.filters, &mut self.next_filters);
        }
        self.next_overlap.fill(0.0);
        self.fade_remaining = 0;
        self.pending = false;
    }
}

#[derive(Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    pub fn lfe_lowpass(hz: f32, rate: f32) -> Result<Self> {
        if !hz.is_finite() || hz <= 0.0 || !rate.is_finite() || rate <= 0.0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid LFE lowpass frequency");
        }
        let w = f64::from(((hz + hz) / rate).min(0.99f32)) * PI_F64;
        let c = w.cos();
        let alpha = w.sin() / (2.0 * f64::from(0.70710677f32));
        let a0 = 1.0 + alpha;
        Ok(Self {
            b0: (1.0 - c) / (2.0 * a0),
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / (2.0 * a0),
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        })
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let xd = f64::from(x);
        let y = self.b0 * xd + self.z1;
        self.z1 = self.b1 * xd - self.a1 * y + self.z2;
        self.z2 = self.b2 * xd - self.a2 * y;
        y as f32
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

pub struct AllpassComb {
    history: Vec<f32>,
    position: usize,
}

impl AllpassComb {
    pub fn new(delay: usize) -> Self {
        Self { history: vec![0.0; delay], position: 0 }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let d = self.history[self.position];
        let v = x - 0.3f32 * d;
        self.history[self.position] = v;
        self.position += 1;
        if self.position == self.history.len() {
            self.position = 0;
        }
        d + 0.3f32 * v
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.position = 0;
    }
}

/// 后期混响发送去相关器（AudioDSP 0x566F34，每通道三级全通梳状滤波）。
pub struct AppleRoomDecorrelation {
    filters: [AllpassComb; 3],
    enabled: bool,
}

impl AppleRoomDecorrelation {
    const DELAYS: [[usize; 3]; 25] = [
        [2, 1, 1], [19, 33, 15], [37, 30, 26], [67, 105, 48], [148, 192, 26],
        [108, 96, 70], [229, 25, 147], [41, 7, 101], [62, 42, 62], [53, 158, 45],
        [90, 7, 216], [7, 6, 6], [134, 70, 61], [14, 45, 12], [175, 67, 142],
        [4, 9, 17], [76, 84, 51], [60, 52, 4], [76, 121, 128], [16, 22, 25],
        [133, 49, 42], [46, 35, 85], [130, 46, 222], [68, 69, 14], [175, 93, 17],
    ];

    pub fn new(element: usize, ordinal: usize, enabled: bool) -> Self {
        let d = Self::DELAYS[(element % 25 + ordinal % 25) % 25];
        Self {
            filters: [AllpassComb::new(d[0]), AllpassComb::new(d[1]), AllpassComb::new(d[2])],
            enabled,
        }
    }

    #[inline]
    pub fn process(&mut self, mut gained_send: f32) -> f32 {
        if self.enabled {
            for f in &mut self.filters {
                gained_send = f.process(gained_send);
            }
        }
        gained_send
    }

    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.reset();
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomGains {
    pub dry: f32,
    pub wet: f32,
}

impl AppleRoomGains {
    pub fn from_drr(drr_db: f32, blend: f32) -> Result<Self> {
        if !drr_db.is_finite() || !blend.is_finite() || !(0.0..=1.0).contains(&blend) {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid room DRR or blend");
        }
        let g = 10.0f32.powf(drr_db / 20.0);
        if !g.is_finite() || !(g * g).is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Room DRR outside supported numeric range");
        }
        let n = if g == 1.0 {
            1.0
        } else {
            (1.0 / (blend + (1.0 - blend) * (g * g).max(0.0001f32))).sqrt()
        };
        Ok(Self { dry: (1.0 - blend).sqrt() * (g * n), wet: blend.sqrt() * n })
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomWindows {
    pub split: usize,
    pub overlap: usize,
}

impl AppleRoomWindows {
    pub fn fallback(early_length: usize, late_length: usize) -> Result<Self> {
        if early_length == 0 || late_length == 0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Empty room IR");
        }
        Ok(Self {
            split: early_length,
            overlap: if late_length > early_length { early_length.min(100) } else { 0 },
        })
    }

    fn rise(&self, i: usize) -> f32 {
        (0.5 - 0.5 * (PI_F64 * ((i + 1) as f64) / ((self.overlap + 1) as f64)).cos()) as f32
    }

    pub fn early(&self, taps: &mut [f32]) {
        for i in 0..self.overlap {
            taps[self.split - self.overlap + i] *= self.rise(self.overlap - 1 - i);
        }
    }

    pub fn late(&self, taps: &mut [f32]) {
        let start = self.split - self.overlap;
        taps[..start].fill(0.0);
        for i in 0..self.overlap {
            if start + i >= taps.len() {
                break;
            }
            taps[start + i] *= self.rise(i);
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppleRoomAlignment {
    pub target: usize,
    pub direct_padding: usize,
    pub room_padding: usize,
}

impl AppleRoomAlignment {
    pub fn headphone(hrir_modeling_delay: usize, early_modeling_delay: usize) -> Self {
        let direct = hrir_modeling_delay + 5;
        let target = direct.max(early_modeling_delay);
        Self { target, direct_padding: target - direct, room_padding: target - early_modeling_delay }
    }

    pub fn prepend(taps: &mut Vec<f32>, delay: usize) {
        if delay != 0 {
            let mut out = vec![0.0f32; delay + taps.len()];
            out[delay..].copy_from_slice(taps);
            *taps = out;
        }
    }
}

/// 11 tap、128 相位、截止 0.9、80 dB Kaiser 窗的多相分数延迟原型（AudioDSP 0x18a91c）。
pub fn directional_delay_prototype() -> &'static [f32; 1409] {
    static PROTO: OnceLock<[f32; 1409]> = OnceLock::new();
    PROTO.get_or_init(|| {
        let i0 = |x: f64| -> f64 {
            let q = x * x / 4.0;
            let mut sum = 1.0;
            let mut term = 1.0;
            for k in 1..64 {
                term *= q / ((k * k) as f64);
                sum += term;
                if term < sum * 1e-16 {
                    break;
                }
            }
            sum
        };
        let mut p = [0.0f32; 1409];
        let beta = (80.0 - 8.7) * 0.1102;
        let norm = i0(beta);
        for i in 1..1408 {
            let pos = ((i as i32 - 1 - 703) as f64) / 703.0;
            let window = (i0(beta * (1.0 - pos * pos).max(0.0).sqrt()) / norm) as f32;
            let x = 0.9 * PI_F64 * ((i as i32 - 704) as f64) / 128.0;
            p[i] = if i == 704 { 0.9f32 } else { (0.9 * x.sin() / x * f64::from(window)) as f32 };
        }
        p
    })
}

pub fn bake_directional_delay(input: &[f32], delay: f32) -> Result<Vec<f32>> {
    if !delay.is_finite() || !(0.0..=65536.0).contains(&delay) {
        return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay");
    }
    let prototype = directional_delay_prototype();
    let q = ((delay + 11.0f32) * 1024.0f32 + 0.5f32) as i32 + 4 - 512;
    let phase = ((q & 1023) >> 3) as usize;
    let offset = ((q >> 10) - 10) as usize;
    let mut output = vec![0.0f32; input.len() + offset + 10];
    for (i, &sample) in input.iter().enumerate() {
        for k in 0..11 {
            output[i + offset + k] += sample * prototype[128 - phase + 128 * k];
        }
    }
    Ok(output)
}

/// 动态方向分数延迟线（AudioDSP DelayLine type7，8 样本子块指数平滑）。
pub struct AppleDirectionalDelay {
    maximum: usize,
    position: usize,
    history: Vec<f32>,
    subblock: usize,
    target: f32,
    current: f32,
    smoothing: f32,
    reset_flag: bool,
}

impl AppleDirectionalDelay {
    pub fn new(max_delay: usize, subblock_frames: usize) -> Result<Self> {
        if max_delay > 65536 {
            return fail(ErrorKind::InvalidArgument, "apple", "Directional delay capacity too large");
        }
        if subblock_frames != 1 && subblock_frames != 8 {
            return fail(ErrorKind::InvalidArgument, "apple", "Directional delay subblock");
        }
        let ring = (max_delay + 32).next_power_of_two();
        // 预先初始化静态原型表，避免音频热路径首次访问
        let _ = directional_delay_prototype();
        Ok(Self {
            maximum: max_delay,
            position: 0,
            history: vec![0.0; ring],
            subblock: subblock_frames,
            target: 11.0,
            current: 11.0,
            smoothing: 0.0,
            reset_flag: true,
        })
    }

    pub fn set_target(&mut self, samples: f32) -> Result<()> {
        if !samples.is_finite() || samples < 0.0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay target");
        }
        self.target = samples.min(self.maximum as f32) + 11.0;
        Ok(())
    }

    pub fn set_smoothing(&mut self, coefficient: f32) -> Result<()> {
        if !coefficient.is_finite() || !(0.0..1.0).contains(&coefficient) {
            return fail(ErrorKind::InvalidArgument, "apple", "Invalid directional delay smoothing");
        }
        self.smoothing = coefficient;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.position = 0;
        self.reset_flag = true;
    }

    #[inline]
    fn quantize(x: f32) -> i32 {
        (x * 1024.0f32 + 0.5f32) as i32
    }

    pub fn process_in_place(&mut self, buf: &mut [f32]) {
        if buf.is_empty() {
            return;
        }
        if self.reset_flag {
            self.current = self.target;
            self.reset_flag = false;
        }
        let coefficient = self.smoothing.powf(self.subblock as f32);
        let prototype = directional_delay_prototype();
        let mask = self.history.len() - 1;
        let mut offset = 0usize;
        while offset < buf.len() {
            let moving = (Self::quantize(self.current) - Self::quantize(self.target)).abs() > 32;
            let remaining = buf.len() - offset;
            let n = if moving && remaining >= self.subblock {
                self.current = coefficient.mul_add(self.current - self.target, self.target);
                self.subblock
            } else {
                if !moving {
                    self.current = self.target;
                }
                remaining
            };
            let quantized = Self::quantize(self.current);
            let q = quantized + 4 - 512;
            let delay_off = ((q >> 10) - 10) as usize;
            let phase = ((q & 1023) >> 3) as usize;
            for sample in &mut buf[offset..offset + n] {
                self.history[self.position] = *sample;
                let mut acc = 0.0f32;
                for k in 0..11 {
                    let idx = self.position.wrapping_sub(delay_off + k) & mask;
                    acc += self.history[idx] * prototype[128 - phase + 128 * k];
                }
                self.position = (self.position + 1) & mask;
                *sample = acc;
            }
            offset += n;
        }
    }
}

/// Hamilton 约定（XYZW）的听者姿态四元数。
pub type ListenerRotation = [f32; 4];

pub fn normalize_listener(mut q: ListenerRotation) -> Result<ListenerRotation> {
    let mut n = 0.0f64;
    for v in q {
        if !v.is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite listener rotation");
        }
        n += f64::from(v) * f64::from(v);
    }
    if n < 1e-20 {
        return fail(ErrorKind::InvalidArgument, "apple", "Zero listener rotation");
    }
    let inv = n.sqrt();
    for v in &mut q {
        *v = (f64::from(*v) / inv) as f32;
    }
    Ok(q)
}

#[inline]
pub fn hamilton_listener(a: ListenerRotation, b: ListenerRotation) -> ListenerRotation {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn listener_rotation_from_degrees(yaw: f32, pitch: f32, roll: f32) -> Result<ListenerRotation> {
    let half = PI_F32 / 360.0;
    let qz = [0.0, 0.0, (yaw * half).sin(), (yaw * half).cos()];
    let qy = [0.0, (pitch * half).sin(), 0.0, (pitch * half).cos()];
    let qx = [(roll * half).sin(), 0.0, 0.0, (roll * half).cos()];
    normalize_listener(hamilton_listener(hamilton_listener(qz, qy), qx))
}

pub fn listener_ir_direction(az: f32, el: f32, listener: ListenerRotation) -> Result<[f32; 2]> {
    let rad = PI_F32 / 180.0;
    let q = normalize_listener(listener)?;
    let inverse = [-q[0], -q[1], -q[2], q[3]];
    let v = [
        (el * rad).cos() * (az * rad).cos(),
        (el * rad).cos() * (az * rad).sin(),
        -(el * rad).sin(),
        0.0,
    ];
    let rotated = hamilton_listener(hamilton_listener(inverse, v), q);
    Ok([
        rotated[1].atan2(rotated[0]) / rad,
        (-rotated[2]).atan2(rotated[0].hypot(rotated[1])) / rad,
    ])
}
