//! Apple 耳机空间音频后级动态处理管线（48 kHz / 512 样本块）：
//! 响度归一化器（`aufx-ldnm`）+ ControlFreak 真峰值限制器（`aufx-cfrk`）。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/dynamics/`。

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use core::arch::wasm32::*;
use std::f64::consts::PI as PI_F64;

use super::dsp::SAMPLE_RATE;
use super::pack::{LimiterParams, PresetMetadata};
use crate::{fail, ErrorKind, Result};

const DETECTOR_DECIMATION: usize = 64;
const FRONT_END_ENVELOPE_MS: f32 = 30.0;
const FRONT_END_POWER_FLOOR: f32 = 1.0e-12;
const FRONT_END_INITIAL_POWER: f32 = 1.0000002248489182e-7;
const NATIVE_METER_REFERENCE_RESET_DB: f32 = -100.0;

#[derive(Clone, Copy)]
struct DynamicsBiquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl DynamicsBiquad {
    const fn new(b0: f32, b1: f32, b2: f32, a1: f32, a2: f32) -> Self {
        Self { b0, b1, b2, a1, a2, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn reset(&mut self, value: f32) {
        self.x1 = value;
        self.x2 = value;
        self.y1 = value;
        self.y2 = value;
    }
}

#[derive(Clone)]
struct KWeighting {
    shelf: DynamicsBiquad,
    highpass: DynamicsBiquad,
}

impl KWeighting {
    fn new() -> Self {
        Self {
            shelf: DynamicsBiquad::new(
                1.5351248979568481,
                -2.6916961669921875,
                1.1983928680419922,
                -1.6906592845916748,
                0.73248076,
            ),
            highpass: DynamicsBiquad::new(1.0, -2.0, 1.0, -1.9900474548339844, 0.9900722503662109),
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let s = self.shelf.process(x);
        self.highpass.process(s)
    }

    fn reset(&mut self) {
        self.shelf.reset(0.0);
        self.highpass.reset(0.0);
    }
}

#[derive(Clone)]
struct AppleNormalizerCurve {
    coefficients: [[f32; 4]; 21],
}

impl AppleNormalizerCurve {
    fn new(target: f32, ratio: f32) -> Result<Self> {
        if !target.is_finite() || !ratio.is_finite() || !(1.0..=100.0).contains(&ratio) {
            return fail(ErrorKind::InvalidArgument, "apple", "Unsupported normalizer gain-curve mode");
        }
        let slope = 1.0 - 1.0 / ratio;
        let mut knots = [0.0f32; 21];
        for (i, slot) in knots.iter_mut().enumerate() {
            let level = -100.0 + 5.5 * (i as f32);
            *slot = if level < target { 0.0 } else { (target - level) * slope };
        }
        let mut coefficients = [[0.0f32; 4]; 21];
        for i in 0..21usize {
            let prev = knots[i.saturating_sub(1)];
            let cur = knots[i];
            let next = knots[(i + 1).min(20)];
            let last = knots[i.min(18) + 2];
            coefficients[i] = [
                0.5 * cur - prev / 6.0 - 0.5 * next + last / 6.0,
                -cur + 0.5 * prev + 0.5 * next,
                -0.5 * prev + 0.5 * next,
                (2.0 / 3.0) * cur + prev / 6.0 + next / 6.0,
            ];
        }
        Ok(Self { coefficients })
    }

    #[inline]
    fn gain_db(&self, detector_db: f32) -> f32 {
        let position = (detector_db.clamp(-100.0, 10.0) + 100.0) * (1.0 / 5.5);
        let index = (position as usize).min(20);
        let t = position - position.floor();
        let c = self.coefficients[index];
        ((c[0] * t + c[1]) * t + c[2]) * t + c[3]
    }
}

#[derive(Clone)]
struct AppleNormalizerFrontEnd48 {
    left: KWeighting,
    right: KWeighting,
    pole: f32,
    envelope: f32,
    phase: usize,
}

impl AppleNormalizerFrontEnd48 {
    fn new() -> Self {
        Self {
            left: KWeighting::new(),
            right: KWeighting::new(),
            pole: (-1.0 / (SAMPLE_RATE * FRONT_END_ENVELOPE_MS / 1000.0)).exp(),
            envelope: FRONT_END_INITIAL_POWER,
            phase: 0,
        }
    }

    fn process(&mut self, left: f32, right: f32) -> Option<f32> {
        let l = self.left.process(left);
        let r = self.right.process(right);
        let power = (l * l + r * r).max(FRONT_END_POWER_FLOOR);
        self.envelope = (1.0 - self.pole) * power + self.pole * self.envelope;
        let emit = self.phase == 0;
        self.phase = (self.phase + 1) % DETECTOR_DECIMATION;
        if emit { Some(10.0 * self.envelope.log10()) } else { None }
    }

    fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
        self.envelope = FRONT_END_INITIAL_POWER;
        self.phase = 0;
    }

    fn power(&self) -> f32 {
        self.envelope
    }
}

#[derive(Clone)]
struct AppleNormalizerHistory48 {
    energy: [f32; 1001],
    counts: [f32; 1001],
    level: f32,
    average: f32,
    average_pole: f32,
}

impl AppleNormalizerHistory48 {
    const RATE: f32 = SAMPLE_RATE / 4096.0;

    fn new() -> Self {
        let mut energy = [0.0f32; 1001];
        for (i, slot) in energy.iter_mut().enumerate() {
            *slot = ((-100.0 + (i as f32) * 0.1 + 0.691) * 0.23025851).exp();
        }
        let mut s = Self {
            energy,
            counts: [0.0; 1001],
            level: -15.0,
            average: 0.0,
            average_pole: 0.0,
        };
        s.reset(-15.0);
        s
    }

    #[inline]
    fn power_db(power: f32) -> f32 {
        10.0 * (power.abs() + 1.0e-20).log10()
    }

    #[inline]
    fn bin(db: f32) -> usize {
        let rounded = ((db + 100.0) * 10.01).max(0.0).round() as usize;
        if rounded != 0 { rounded.min(1001) - 1 } else { 0 }
    }

    fn reset(&mut self, initial_db: f32) {
        self.level = initial_db;
        self.average = 0.00000010000002;
        self.average_pole = (-1.0 / Self::RATE).exp();
        self.counts.fill(0.0);
        let center = Self::bin(initial_db);
        if center >= 5 {
            for i in center - 5..=center + 5 {
                self.counts[i.min(1000)] = 1.0;
            }
        }
    }

    fn process(&mut self, power: f32) -> f32 {
        let input_db = Self::power_db(power) - 0.691;
        if input_db <= -70.0 {
            return self.level;
        }
        self.average = power * (1.0 - self.average_pole) + self.average * self.average_pole;
        let gate = Self::bin(Self::power_db(self.average) - 20.0 - 0.691);
        self.counts[Self::bin(input_db)] += 1.0;
        let mut weight = 0.0f32;
        let mut sum = 0.0f32;
        for i in gate..self.counts.len() {
            weight += self.counts[i];
            sum += self.counts[i] * self.energy[i];
        }
        if weight > 1.0e-20 {
            self.level = Self::power_db(sum / weight) - 0.691;
        }
        let pivot = Self::bin(self.level);
        let mut above = 1.0e-20f32;
        let mut below = 1.0e-20f32;
        for i in pivot + 1..self.counts.len() {
            above += self.counts[i];
        }
        for i in 0..pivot {
            below += self.counts[i];
        }
        let skew = (20.0 * ((above / below).abs() + 1.0e-6).log10() / -10.0).clamp(0.0, 1.0);
        let square = skew * skew;
        let decay_seconds = (1.0 - square) * 5.0 + 2.0 * square;
        self.average_pole = (-1.0 / (Self::RATE * ((square + (1.0 - square)) * 1000.0) / 1000.0)).exp();
        let decay = (-1.0 / (Self::RATE * (decay_seconds * 1000.0) / 1000.0)).exp();
        for c in &mut self.counts {
            *c *= decay;
        }
        self.level
    }

    fn level(&self) -> f32 {
        self.level
    }

    fn shift_down(&mut self) {
        self.counts.copy_within(15..1001, 0);
        self.counts[986..1001].fill(0.0);
        self.level -= 1.5;
    }
}

#[derive(Clone)]
struct AppleNormalizerArbitration48 {
    median: [f32; 95],
    sorted: [f32; 96],
    cursor: usize,
    phase: usize,
    slow: f32,
    fast: f32,
    adaptation_ms: f32,
    held_slow: f32,
    gated_history: f32,
    previous_probe: f32,
    previous_above: bool,
    slow_release: f32,
    history_release: f32,
}

impl AppleNormalizerArbitration48 {
    fn new() -> Self {
        let mut s = Self {
            median: [0.0; 95],
            sorted: [0.0; 96],
            cursor: 0,
            phase: 0,
            slow: 0.0,
            fast: 0.0,
            adaptation_ms: 1000.0,
            held_slow: 0.0,
            gated_history: 0.0,
            previous_probe: 0.0,
            previous_above: false,
            slow_release: 1.0 - (-1.0 / ((SAMPLE_RATE / 512.0) * 2316.0 / 1000.0)).exp(),
            history_release: 1.0f32 - (-1.0f32 / (750.0f32 * 1.0e10f32 / 1000.0f32)).exp(),
        };
        s.reset(-15.0);
        s
    }

    fn reset(&mut self, seed: f32) {
        self.median.fill(seed);
        self.sorted.fill(seed);
        self.cursor = 0;
        self.phase = 0;
        self.slow = seed;
        self.fast = seed;
        self.adaptation_ms = 1000.0;
        self.held_slow = 0.0;
        self.gated_history = 0.0;
        self.previous_probe = 0.0;
        self.previous_above = false;
    }

    fn insert_median(&mut self, level: f32) -> f32 {
        let old = self.median[self.cursor];
        self.median[self.cursor] = level;
        self.cursor = (self.cursor + 1) % self.median.len();

        let removed = self.sorted.partition_point(|&x| x < old);
        self.sorted.copy_within(removed + 1..96, removed);
        let at = self.sorted[..95].partition_point(|&x| x < level);
        self.sorted.copy_within(at..95, at + 1);
        self.sorted[at] = level;
        self.sorted[47]
    }

    fn process(
        &mut self,
        levels: &[f32],
        history: &[f32],
        history_ref: f32,
        slow_ref: f32,
        output: &mut [f32],
    ) {
        if levels.is_empty() {
            return;
        }
        let mut peak = levels[0];
        for &v in &levels[1..] {
            if v > peak {
                peak = v;
            }
        }
        peak -= 11.0;
        let rate = SAMPLE_RATE / (levels.len() as f32);
        if peak > -70.0 {
            self.adaptation_ms += (1.0 - self.adaptation_ms) * 100.0 / rate;
        }
        let delta = self.fast - history_ref.max(slow_ref);
        let relative = 1.0 - delta.clamp(0.0, 12.0) / 12.0;
        let time_ms = (relative * relative * 99.0 + 1.0).max(self.adaptation_ms);
        let release = 1.0 - (-1.0 / (rate * time_ms / 1000.0)).exp();
        if peak > self.fast {
            self.fast = peak;
        } else if peak + 10.0 < self.fast {
            self.fast += (peak + 10.0 - self.fast) * release;
        }
        let mut hi = 0usize;
        for (i, &lvl) in levels.iter().enumerate() {
            if self.phase == 0 {
                let median = self.insert_median(lvl) - 5.0;
                if median > self.slow {
                    self.slow = median;
                } else if median + 5.0 < self.slow {
                    self.slow += (median + 5.0 - self.slow) * self.slow_release;
                }
                let raw_history = history[hi];
                hi += 1;
                let probe = lvl - 2.0;
                let mut next = raw_history;
                if raw_history >= self.gated_history && probe <= raw_history {
                    if self.previous_above {
                        next = raw_history.min(self.previous_probe);
                    } else {
                        next = self.gated_history
                            + (raw_history - self.gated_history) * self.history_release;
                    }
                }
                self.gated_history = next;
                self.previous_probe = probe;
                self.previous_above = probe > raw_history;
                self.held_slow = self.gated_history.max(self.slow);
            }
            output[i] = self.fast.max(self.held_slow);
            self.phase = (self.phase + 1) % 8;
        }
    }

    fn shift_history_down(&mut self) {
        self.gated_history -= 1.5;
        self.held_slow -= 3.0;
    }
}

#[derive(Clone)]
struct AppleNormalizerGainStage48 {
    curve: AppleNormalizerCurve,
    filter: DynamicsBiquad,
    delay: [[f32; 2]; Self::LATENCY],
    cursor: usize,
    phase: usize,
    held_gain: f32,
}

impl AppleNormalizerGainStage48 {
    const LATENCY: usize = 144;

    fn new(target_db: f32, ratio: f32) -> Result<Self> {
        let curve = AppleNormalizerCurve::new(target_db, ratio)?;
        let k = 1.0 / (200.0 * PI_F64 / f64::from(SAMPLE_RATE)).tan();
        let b0 = (1.0 / (k + 1.0)) as f32;
        let a1 = ((1.0 - k) / (k + 1.0)) as f32;
        let mut s = Self {
            curve,
            filter: DynamicsBiquad::new(b0, b0, 0.0, a1, 0.0),
            delay: [[0.0; 2]; Self::LATENCY],
            cursor: 0,
            phase: 0,
            held_gain: 1.0,
        };
        s.reset(-15.0);
        Ok(s)
    }

    fn reset(&mut self, initial_detector_db: f32) {
        self.held_gain = (self.curve.gain_db(initial_detector_db) * 0.115129255).exp();
        self.filter.reset(self.held_gain);
        self.delay.fill([0.0, 0.0]);
        self.cursor = 0;
        self.phase = 0;
    }

    #[inline]
    fn process(&mut self, left: f32, right: f32, detector_db: Option<f32>) -> [f32; 2] {
        if let Some(db) = detector_db {
            self.held_gain = (self.curve.gain_db(db) * 0.115129255).exp();
        }
        let gain = self.filter.process(self.held_gain);
        let delayed = self.delay[self.cursor];
        self.delay[self.cursor] = [left, right];
        self.cursor = (self.cursor + 1) % Self::LATENCY;
        self.phase = (self.phase + 1) % DETECTOR_DECIMATION;
        [delayed[0] * gain, delayed[1] * gain]
    }
}

#[derive(Clone)]
struct AppleLoudnessNormalizer48 {
    front: AppleNormalizerFrontEnd48,
    history: AppleNormalizerHistory48,
    arbitration: AppleNormalizerArbitration48,
    gain: AppleNormalizerGainStage48,
    powers: [f32; 600],
    history_delay: [f32; 3],
    power_cursor: usize,
    history_phase: usize,
    delay_cursor: usize,
    slow_phase: usize,
    history_held: f32,
    transient_envelope: f32,
    previous_peak: f32,
}

impl AppleLoudnessNormalizer48 {
    const LATENCY: usize = AppleNormalizerGainStage48::LATENCY;
    const INITIAL_DB: f32 = -15.0;

    fn new(target_db: f32, ratio: f32) -> Result<Self> {
        let mut s = Self {
            front: AppleNormalizerFrontEnd48::new(),
            history: AppleNormalizerHistory48::new(),
            arbitration: AppleNormalizerArbitration48::new(),
            gain: AppleNormalizerGainStage48::new(target_db, ratio)?,
            powers: [FRONT_END_INITIAL_POWER; 600],
            history_delay: [-15.0; 3],
            power_cursor: 0,
            history_phase: 0,
            delay_cursor: 0,
            slow_phase: 0,
            history_held: -15.0,
            transient_envelope: 0.0,
            previous_peak: 0.0,
        };
        s.reset();
        Ok(s)
    }

    fn reset(&mut self) {
        self.reset_to(Self::INITIAL_DB);
    }

    /// 清空延迟线与检波状态，响度历史从 `initial_db` 开始（原生复位为 -15 dB）。
    fn reset_to(&mut self, initial_db: f32) {
        self.front.reset();
        self.history.reset(initial_db);
        self.arbitration.reset(initial_db);
        self.gain.reset(initial_db);
        self.powers.fill(FRONT_END_INITIAL_POWER);
        self.history_delay.fill(initial_db);
        self.power_cursor = 0;
        self.history_phase = 0;
        self.delay_cursor = 0;
        self.slow_phase = 0;
        self.history_held = initial_db;
        self.transient_envelope = 0.0;
        self.previous_peak = 0.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len();
        if len == 0 {
            return;
        }
        let mut levels = [0.0f32; 9];
        let mut powers = [0.0f32; 9];
        let mut history_ticks = [0.0f32; 9];
        let mut expanded = [0.0f32; 9];
        let mut detector = [0.0f32; 9];
        let mut positions = [0usize; 9];
        let mut count = 0usize;
        let mut ticks = 0usize;

        for i in 0..len {
            if let Some(level) = self.front.process(left[i], right[i]) {
                levels[count] = level;
                powers[count] = self.front.power();
                positions[count] = i;
                count += 1;
            }
        }
        for i in 0..count {
            if self.history_phase == 0 {
                let mut sum = 0.0f32;
                for j in 0..self.powers.len() {
                    sum += self.powers[(self.power_cursor + j) % self.powers.len()];
                }
                let next = self.history.process(sum / (self.powers.len() as f32));
                history_ticks[ticks] = self.history_delay[self.delay_cursor];
                ticks += 1;
                self.history_delay[self.delay_cursor] = next;
                self.delay_cursor = (self.delay_cursor + 1) % self.history_delay.len();
            }
            self.powers[self.power_cursor] = powers[i];
            self.power_cursor = (self.power_cursor + 1) % self.powers.len();
            self.history_phase = (self.history_phase + 1) % 64;
        }
        if count != 0 {
            let mut peak = levels[0];
            for &v in &levels[1..count] {
                if v > peak {
                    peak = v;
                }
            }
            let probe = peak.max(-70.0);
            let slope = (750.0f64 * f64::from(probe - self.previous_peak) / (count as f64) / 100.0) as f32;
            self.previous_peak = probe;
            let shift =
                probe > self.transient_envelope + 4.0 && slope < 1.0 && peak < self.history.level() - 10.0;
            let mut next = self.transient_envelope
                + (probe - self.transient_envelope) * 10.0 / 750.0 * (count as f32);
            if probe < self.transient_envelope {
                next = probe;
            }
            if probe > self.transient_envelope + 4.0 && slope < 1.0 {
                next = probe;
            }
            self.transient_envelope = next;
            if shift {
                self.history.shift_down();
                for x in &mut self.history_delay {
                    *x -= 1.5;
                }
                for x in &mut history_ticks[..ticks] {
                    *x -= 1.5;
                }
                self.history_held -= 1.5;
                self.arbitration.shift_history_down();
            }
            let mut tick = 0usize;
            let mut slow = 0usize;
            let start_history_phase = (self.history_phase + 64 - count % 64) % 64;
            for i in 0..count {
                if (start_history_phase + i).is_multiple_of(64) {
                    self.history_held = history_ticks[tick];
                    tick += 1;
                }
                if self.slow_phase == 0 {
                    expanded[slow] = self.history_held;
                    slow += 1;
                }
                self.slow_phase = (self.slow_phase + 1) % 8;
            }
            self.arbitration.process(
                &levels[..count],
                &expanded[..slow],
                NATIVE_METER_REFERENCE_RESET_DB,
                NATIVE_METER_REFERENCE_RESET_DB,
                &mut detector[..count],
            );
        }
        let mut used = 0usize;
        for i in 0..len {
            let value = if used < count && positions[used] == i {
                let v = detector[used];
                used += 1;
                Some(v)
            } else {
                None
            };
            let y = self.gain.process(left[i], right[i], value);
            left[i] = y[0];
            right[i] = y[1];
        }
    }
}

#[derive(Clone)]
struct AppleLimiterPeak48 {
    true_peak: bool,
    cursor: usize,
    /// 双倍镜像缓冲，保证连续 12 抽头逆序窗口无取模开销
    left: [f32; 24],
    right: [f32; 24],
}

impl AppleLimiterPeak48 {
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    const PHASES: usize = 4;
    const TAPS_PER_PHASE: usize = 12;
    const INTERPOLATED_PEAK_GAIN: f32 = 1.0824305;
    /// 按 `[phase][k]` 预转置（`k = 0` 对应最新样本，`k = 11` 对应最旧样本）
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    const PHASE_TAPS: [[f32; 12]; 4] = [
        [
            0.001708984375, 0.010986328125, -0.0196533203125, 0.033203125,
            -0.0594482421875, 0.1373291015625, 0.97216796875, -0.102294921875,
            0.047607421875, -0.026611328125, 0.014892578125, -0.00830078125,
        ],
        [
            -0.0291748046875, 0.029296875, -0.0517578125, 0.089111328125,
            -0.16650390625, 0.465087890625, 0.77978515625, -0.2003173828125,
            0.1015625, -0.0582275390625, 0.0330810546875, -0.0189208984375,
        ],
        [
            -0.0189208984375, 0.0330810546875, -0.0582275390625, 0.1015625,
            -0.2003173828125, 0.77978515625, 0.465087890625, -0.16650390625,
            0.089111328125, -0.0517578125, 0.029296875, -0.0291748046875,
        ],
        [
            -0.00830078125, 0.014892578125, -0.026611328125, 0.047607421875,
            -0.102294921875, 0.97216796875, 0.1373291015625, -0.0594482421875,
            0.033203125, -0.0196533203125, 0.010986328125, 0.001708984375,
        ],
    ];
    /// 按 `[k][phase]` 转置的 4 相位系数表，供 wasm simd128 一次并行评估 4 个相位
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    const PHASE_TAPS_T: [[f32; 4]; 12] = [
        [0.001708984375, -0.0291748046875, -0.0189208984375, -0.00830078125],
        [0.010986328125, 0.029296875, 0.0330810546875, 0.014892578125],
        [-0.0196533203125, -0.0517578125, -0.0582275390625, -0.026611328125],
        [0.033203125, 0.089111328125, 0.1015625, 0.047607421875],
        [-0.0594482421875, -0.16650390625, -0.2003173828125, -0.102294921875],
        [0.1373291015625, 0.465087890625, 0.77978515625, 0.97216796875],
        [0.97216796875, 0.77978515625, 0.465087890625, 0.1373291015625],
        [-0.102294921875, -0.2003173828125, -0.16650390625, -0.0594482421875],
        [0.047607421875, 0.1015625, 0.089111328125, 0.033203125],
        [-0.026611328125, -0.0582275390625, -0.0517578125, -0.0196533203125],
        [0.014892578125, 0.0330810546875, 0.029296875, 0.010986328125],
        [-0.00830078125, -0.0189208984375, -0.0291748046875, 0.001708984375],
    ];

    fn new(true_peak: bool) -> Self {
        Self { true_peak, cursor: 0, left: [0.0; 24], right: [0.0; 24] }
    }

    fn reset(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.cursor = 0;
    }

    #[inline]
    fn process(&mut self, left: f32, right: f32) -> f32 {
        let original = left.abs().max(right.abs());
        if !self.true_peak {
            return original;
        }
        let c = self.cursor;
        self.left[c] = left;
        self.left[c + 12] = left;
        self.right[c] = right;
        self.right[c + 12] = right;
        let base = c + 12;
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        let peak = unsafe {
            let mut acc_l = f32x4_splat(0.0);
            let mut acc_r = f32x4_splat(0.0);
            for k in 0..Self::TAPS_PER_PHASE {
                let taps = core::ptr::read_unaligned(Self::PHASE_TAPS_T[k].as_ptr() as *const v128);
                acc_l = f32x4_add(acc_l, f32x4_mul(taps, f32x4_splat(self.left[base - k])));
                acc_r = f32x4_add(acc_r, f32x4_mul(taps, f32x4_splat(self.right[base - k])));
            }
            let p4 = f32x4_pmax(f32x4_abs(acc_l), f32x4_abs(acc_r));
            f32x4_extract_lane::<0>(p4)
                .max(f32x4_extract_lane::<1>(p4))
                .max(f32x4_extract_lane::<2>(p4))
                .max(f32x4_extract_lane::<3>(p4))
        };
        #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
        let peak = {
            let mut mx = 0.0f32;
            for phase in 0..Self::PHASES {
                let taps = &Self::PHASE_TAPS[phase];
                let mut l = 0.0f32;
                let mut r = 0.0f32;
                for k in 0..Self::TAPS_PER_PHASE {
                    let tap = taps[k];
                    l += tap * self.left[base - k];
                    r += tap * self.right[base - k];
                }
                mx = mx.max(l.abs()).max(r.abs());
            }
            mx
        };
        self.cursor = if c + 1 == 12 { 0 } else { c + 1 };
        original.max(peak * Self::INTERPOLATED_PEAK_GAIN)
    }
}

#[derive(Clone)]
struct AppleLimiterMagnitude12 {
    a1: DynamicsBiquad,
    a2: DynamicsBiquad,
    b1: DynamicsBiquad,
    b2: DynamicsBiquad,
}

impl AppleLimiterMagnitude12 {
    fn new() -> Self {
        Self {
            a1: DynamicsBiquad::new(0.9465699791908264, -1.9463000297546387, 1.0, -1.9463200569152832, 0.9465699791908264),
            a2: DynamicsBiquad::new(0.06338000297546387, -0.8377400040626526, 1.0, -0.8377400040626526, 0.06338000297546387),
            b1: DynamicsBiquad::new(-0.26050201058387756, 0.025690000504255295, 1.0, 0.025690000504255295, -0.026050200685858727),
            b2: DynamicsBiquad::new(1.1058000326156616, -2.372999906539917, 1.2699999809265137, -1.868499994277954, 0.8706859946250916),
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let a = self.a2.process(self.a1.process(input));
        let b = self.b2.process(self.b1.process(input));
        (a * a + b * b).sqrt()
    }

    fn reset(&mut self) {
        self.a1.reset(0.0);
        self.a2.reset(0.0);
        self.b1.reset(0.0);
        self.b2.reset(0.0);
    }
}

#[derive(Clone)]
struct AppleLimiterSidechain48 {
    magnitude: AppleLimiterMagnitude12,
    history: [f32; 32],
    cursor: usize,
    phase4: usize,
    phase10: usize,
}

impl AppleLimiterSidechain48 {
    const TAPS: [f32; 32] = [
        0.0004920699284411967, -0.0007719503482803702, -0.0033215414732694626,
        -0.008065648376941681, -0.014786122366786003, -0.022190695628523827, -0.02780645340681076,
        -0.0283405352383852, -0.020507056266069412, -0.0021319263614714146, 0.026811009272933006,
        0.06362766027450562, 0.10308828949928284, 0.13842910528182983, 0.16294525563716888,
        0.17171888053417206, 0.16294525563716888, 0.13842910528182983, 0.10308828949928284,
        0.06362766027450562, 0.026811009272933006, -0.0021319263614714146, -0.020507056266069412,
        -0.0283405352383852, -0.02780645340681076, -0.022190695628523827, -0.014786122366786003,
        -0.008065648376941681, -0.0033215414732694626, -0.0007719503482803702,
        0.0004920699284411967, 0.0,
    ];

    fn new() -> Self {
        Self {
            magnitude: AppleLimiterMagnitude12::new(),
            history: [0.0; 32],
            cursor: 0,
            phase4: 0,
            phase10: 0,
        }
    }

    fn process(&mut self, left: f32, right: f32) -> Option<f32> {
        self.history[self.cursor] = left + right;
        let mut result = None;
        if self.phase4 == 0 {
            let mut filtered = 0.0f32;
            for k in 0..32 {
                filtered += Self::TAPS[k] * self.history[(self.cursor + 32 - k) & 31];
            }
            let mag = self.magnitude.process(filtered);
            if self.phase10 == 0 {
                result = Some(mag);
            }
            self.phase10 = (self.phase10 + 1) % 10;
        }
        self.cursor = (self.cursor + 1) & 31;
        self.phase4 = (self.phase4 + 1) & 3;
        result
    }

    fn reset(&mut self) {
        self.history.fill(0.0);
        self.magnitude.reset();
        self.cursor = 0;
        self.phase4 = 0;
        self.phase10 = 0;
    }
}

#[derive(Clone)]
struct AppleLimiterReleaseControl48 {
    sidechain: AppleLimiterSidechain48,
    power: [f32; 36],
    cursor: usize,
    sum: f64,
    reference: f32,
    hold: u32,
    fast: f32,
    slow: f32,
    held: f32,
}

impl AppleLimiterReleaseControl48 {
    fn new() -> Self {
        Self {
            sidechain: AppleLimiterSidechain48::new(),
            power: [0.0; 36],
            cursor: 0,
            sum: 0.0,
            reference: 0.0,
            hold: 0,
            fast: 1.0 - (-1.0 / (SAMPLE_RATE * 270.0 / 1000.0)).exp(),
            slow: 1.0 - (-1.0 / (SAMPLE_RATE * 10000.0 / 1000.0)).exp(),
            held: 0.0,
        }
    }

    fn process(&mut self, left: f32, right: f32) -> f32 {
        if let Some(sidechain) = self.sidechain.process(left, right) {
            let square = sidechain * sidechain;
            self.sum = self.sum - f64::from(self.power[self.cursor]) + f64::from(square);
            self.power[self.cursor] = square;
            self.cursor = (self.cursor + 1) % 36;
            let p = (self.sum * f64::from(1.0f32 / 36.0f32) + 1.0e-10) as f32;
            if p > self.reference * 1.778279423713684 {
                self.reference = p;
                self.hold += 10;
            } else if p < self.reference * 0.5623413324356079 {
                self.reference = p;
            }
            if self.hold != 0 {
                self.hold -= 1;
                self.held = self.fast;
            } else {
                self.held = self.slow;
            }
        }
        self.held
    }

    fn reset(&mut self) {
        self.sidechain.reset();
        self.power.fill(0.0);
        self.cursor = 0;
        self.sum = 0.0;
        self.reference = 0.0;
        self.hold = 0;
        self.held = 0.0;
    }
}

#[derive(Clone)]
struct AppleLimiterTarget48 {
    window: Vec<f32>,
    cursor: usize,
    lookahead: usize,
    threshold: f32,
    max_val: f32,
    max_idx: usize,
}

impl AppleLimiterTarget48 {
    fn new(p: LimiterParams) -> Self {
        let threshold = ((p.threshold_db - 0.00002) * 0.115129255).exp();
        let lookahead = (f64::from(SAMPLE_RATE) * f64::from(p.lookahead_ms) / 1000.0).round() as usize;
        let release = (f64::from(SAMPLE_RATE) * f64::from(p.release_ms) / 1000.0).round() as usize;
        let window_len = ((lookahead + release) & !1usize) + 2;
        Self { window: vec![0.0; window_len], cursor: 0, lookahead, threshold, max_val: 0.0, max_idx: 0 }
    }

    #[inline]
    fn process_peak(&mut self, peak: f32) -> f32 {
        let idx = self.cursor;
        self.window[idx] = peak;
        self.cursor = if idx + 1 == self.window.len() { 0 } else { idx + 1 };
        if peak >= self.max_val {
            self.max_val = peak;
            self.max_idx = idx;
        } else if idx == self.max_idx {
            let mut mx = 0.0f32;
            let mut mi = 0usize;
            for (i, &v) in self.window.iter().enumerate() {
                if v >= mx {
                    mx = v;
                    mi = i;
                }
            }
            self.max_val = mx;
            self.max_idx = mi;
        }
        self.threshold / self.max_val.max(self.threshold)
    }

    fn gain_window(&self) -> Vec<f32> {
        let mut result = vec![0.0f32; self.lookahead];
        let mut sum = 0.0f32;
        for (i, slot) in result.iter_mut().enumerate() {
            let v = (((i + 1) as f64) * PI_F64 / ((self.lookahead + 1) as f64)).sin() as f32;
            *slot = v;
            sum += v;
        }
        for x in &mut result {
            *x /= sum;
        }
        result
    }

    fn reset(&mut self) {
        self.window.fill(0.0);
        self.cursor = 0;
        self.max_val = 0.0;
        self.max_idx = 0;
    }
}

#[derive(Clone)]
struct AppleControlFreakLimiter48 {
    peak: AppleLimiterPeak48,
    target: AppleLimiterTarget48,
    taps_len: usize,
    taps_rev_padded: Vec<f32>,
    release: AppleLimiterReleaseControl48,
    gain_history: Vec<f32>,
    delay: Vec<[f32; 2]>,
    gain_cursor: usize,
    delay_cursor: usize,
    minimum_fast: f32,
    slow: f32,
    slow_active: bool,
    idle: bool,
}

impl AppleControlFreakLimiter48 {
    const MAX_BLOCK: usize = 512;
    const UNITY_GAIN_IDLE_THRESHOLD: f32 = 0.99;

    fn new(p: LimiterParams) -> Result<Self> {
        let target = AppleLimiterTarget48::new(p);
        let taps = target.gain_window();
        let taps_len = taps.len();
        let taps_pad = ((taps_len + 3) & !3usize).max(4);
        let mut taps_rev_padded = vec![0.0f32; taps_pad];
        for j in 0..taps_len {
            taps_rev_padded[j] = taps[taps_len - 1 - j];
        }
        let gh_len = taps_pad;
        // 双倍镜像缓冲 + 4 零尾垫，消除平滑 FIR 中的取模与越界风险
        let gain_history = vec![0.0f32; gh_len * 2 + 4];
        let delay = vec![[0.0f32; 2]; target.lookahead];
        let minimum_fast = (-p.min_fast_gain_db * 0.115129255).exp();
        if delay.is_empty() || !minimum_fast.is_finite() || minimum_fast <= 0.0 || minimum_fast > 1.0 {
            return fail(ErrorKind::InvalidArgument, "apple", "Unsupported limiter configuration");
        }
        Ok(Self {
            peak: AppleLimiterPeak48::new(p.true_peak),
            target,
            taps_len,
            taps_rev_padded,
            release: AppleLimiterReleaseControl48::new(),
            gain_history,
            delay,
            gain_cursor: 0,
            delay_cursor: 0,
            minimum_fast,
            slow: 1.0,
            slow_active: true,
            idle: false,
        })
    }

    fn latency_frames(&self) -> usize {
        self.delay.len()
    }

    fn reset(&mut self) {
        self.peak.reset();
        self.target.reset();
        self.release.reset();
        self.gain_history.fill(0.0);
        self.delay.fill([0.0, 0.0]);
        self.gain_cursor = 0;
        self.delay_cursor = 0;
        self.slow = 1.0;
        self.slow_active = true;
        self.idle = false;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len();
        if len == 0 {
            return;
        }
        let mut peaks = [0.0f32; Self::MAX_BLOCK];
        let mut gain = [0.0f32; Self::MAX_BLOCK];
        let mut slow_targets = [0.0f32; Self::MAX_BLOCK];
        let mut coefficients = [0.0f32; Self::MAX_BLOCK];
        let mut largest = 0.0f32;
        for i in 0..len {
            peaks[i] = self.peak.process(left[i], right[i]);
            largest = largest.max(peaks[i]);
        }
        if largest > self.target.threshold {
            self.idle = false;
        }
        if !self.idle {
            let mut smallest_slow_target = 1.0f32;
            for i in 0..len {
                let t = self.target.process_peak(peaks[i]);
                slow_targets[i] = (t / self.minimum_fast).clamp(0.0, 1.0);
                smallest_slow_target = smallest_slow_target.min(slow_targets[i]);
                gain[i] = t.clamp(self.minimum_fast, 1.0);
                coefficients[i] = self.release.process(left[i], right[i]);
            }
            let mut smooth_slow = false;
            if smallest_slow_target < Self::UNITY_GAIN_IDLE_THRESHOLD {
                self.slow_active = true;
                smooth_slow = true;
            } else if self.slow <= Self::UNITY_GAIN_IDLE_THRESHOLD {
                smooth_slow = self.slow_active;
            } else {
                self.slow_active = false;
            }
            let gh_len = self.taps_rev_padded.len();
            let taps_len = self.taps_len;
            for i in 0..len {
                let mut s = slow_targets[i];
                if smooth_slow {
                    self.slow = if s >= self.slow {
                        self.slow + (s - self.slow) * coefficients[i]
                    } else {
                        s
                    };
                    s = self.slow;
                }
                let gc = self.gain_cursor;
                let sample = gain[i] * s;
                self.gain_history[gc] = sample;
                self.gain_history[gc + gh_len] = sample;
                let start = gc + gh_len - (taps_len - 1);
                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                let smoothed = unsafe {
                    let h = self.gain_history.as_ptr().add(start);
                    let t = self.taps_rev_padded.as_ptr();
                    let mut acc = f32x4_splat(0.0);
                    let mut j = 0usize;
                    while j < gh_len {
                        let hv = core::ptr::read_unaligned(h.add(j) as *const v128);
                        let tv = core::ptr::read_unaligned(t.add(j) as *const v128);
                        acc = f32x4_add(acc, f32x4_mul(hv, tv));
                        j += 4;
                    }
                    f32x4_extract_lane::<0>(acc)
                        + f32x4_extract_lane::<1>(acc)
                        + f32x4_extract_lane::<2>(acc)
                        + f32x4_extract_lane::<3>(acc)
                };
                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                let smoothed = {
                    let mut acc = 0.0f32;
                    for j in 0..taps_len {
                        acc += self.taps_rev_padded[j] * self.gain_history[start + j];
                    }
                    acc
                };
                gain[i] = smoothed;
                self.gain_cursor = if gc + 1 == gh_len { 0 } else { gc + 1 };
            }
        }
        for i in 0..len {
            let old = self.delay[self.delay_cursor];
            self.delay[self.delay_cursor] = [left[i], right[i]];
            self.delay_cursor = (self.delay_cursor + 1) % self.delay.len();
            let g = if self.idle { 1.0 } else { gain[i] };
            left[i] = old[0] * g;
            right[i] = old[1] * g;
        }
        if !self.idle {
            let mut min_gain = gain[0];
            for &g in &gain[1..len] {
                if g < min_gain {
                    min_gain = g;
                }
            }
            if min_gain > Self::UNITY_GAIN_IDLE_THRESHOLD {
                let mut delayed_peak = 0.0f32;
                for sample in &self.delay {
                    delayed_peak = delayed_peak.max(sample[0].abs()).max(sample[1].abs());
                }
                if delayed_peak <= self.target.threshold {
                    self.idle = true;
                }
            }
        }
    }
}

/// 512 样本定长块驱动的耳机动态处理管线（0 dB 路由增益、响度归一化 + 真峰值限制）。
#[derive(Clone)]
pub struct HeadphoneDynamicsPipeline48 {
    normalizer: AppleLoudnessNormalizer48,
    limiter: AppleControlFreakLimiter48,
    left: [f32; Self::BLOCK],
    right: [f32; Self::BLOCK],
    out_left: [f32; Self::BLOCK],
    out_right: [f32; Self::BLOCK],
    cursor: usize,
}

impl HeadphoneDynamicsPipeline48 {
    pub const BLOCK: usize = 512;

    pub fn new(meta: &PresetMetadata) -> Result<Self> {
        Ok(Self {
            normalizer: AppleLoudnessNormalizer48::new(meta.normalizer_target_db, meta.normalizer_ratio)?,
            limiter: AppleControlFreakLimiter48::new(meta.limiter)?,
            left: [0.0; Self::BLOCK],
            right: [0.0; Self::BLOCK],
            out_left: [0.0; Self::BLOCK],
            out_right: [0.0; Self::BLOCK],
            cursor: 0,
        })
    }

    pub fn latency_frames(&self) -> usize {
        Self::BLOCK + AppleLoudnessNormalizer48::LATENCY + self.limiter.latency_frames()
    }

    pub fn reset(&mut self) {
        self.reset_to(AppleLoudnessNormalizer48::INITIAL_DB);
    }

    /// 同一首歌里拖动后重新开始：清空延迟线，但沿用已测得的响度，音量不会先跳变再慢慢恢复。
    pub fn restart(&mut self) {
        self.reset_to(self.normalizer.history.level());
    }

    fn reset_to(&mut self, initial_db: f32) {
        self.normalizer.reset_to(initial_db);
        self.limiter.reset();
        self.cursor = 0;
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.out_left.fill(0.0);
        self.out_right.fill(0.0);
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        for i in 0..frames {
            self.left[self.cursor] = left[i];
            self.right[self.cursor] = right[i];
            left[i] = self.out_left[self.cursor];
            right[i] = self.out_right[self.cursor];
            self.cursor += 1;
            if self.cursor == Self::BLOCK {
                self.normalizer.process(&mut self.left, &mut self.right);
                self.limiter.process(&mut self.left, &mut self.right);
                self.out_left = self.left;
                self.out_right = self.right;
                self.cursor = 0;
            }
        }
    }
}
