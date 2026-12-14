//! JOC 64 带 QMF 滤波器组、Radix-4 FFT、环绕相移、参数调度与 PCM 重建器。
//!
//! 逐位移植自 PR #18：
//! - `joc_fft64.hpp`（`QmfFft64`）
//! - `joc_phase.hpp`（`SurroundPhase`）
//! - `joc_qmf.hpp`（`upmix_slot`、`upmix_interpolated_slot`、`QmfAnalysisPolyphase`、`QmfSynthesisPolyphase`、`QmfBank`）
//! - `joc_schedule.hpp`（`MatrixSchedule`）
//! - `joc_pcm_reconstructor.hpp`（`JocPcmReconstructor`）
//! - `joc_math.hpp`（`reorder_planar`）

use crate::{fail, ErrorKind, Result};

pub use super::frame::{
    FRAME_SLOTS, MAX_DOWNMIX_CHANNELS, MAX_OBJECTS, PARAMETER_BANDS, QMF_BLOCK_SAMPLES,
};
use super::frame::{
    apply_clip_gain, decode_clip_gain, ParameterFrame, ParameterMatrix, MAX_UPDATES,
};
use super::recovery::RECOVERY_BOUNDARY_BLOCKS;
use super::tables::{
    ANALYSIS_P5, DOWNMIX_CHANNELS, FFT64_TWIDDLES, MODULATION, PHASE_IMAG, PHASE_REAL,
    QMF_PARAMETER_BAND, SYNTHESIS_P5,
};

/// 单帧 PCM 样本数（24 时隙 × 64 样本）。
pub const FRAME_SAMPLES: usize = FRAME_SLOTS * QMF_BLOCK_SAMPLES;
/// 非环绕核心声道（L/R/C/Lrs/Rrs）进入 QMF 分析前的时域对齐延迟。
pub const ANALYSIS_DELAY: usize = 640;
/// LFE 声道的时域对齐延迟（与 QMF 分析/合成总延迟匹配）。
pub const LFE_DELAY: usize = 1217;

/// 单精度复数（对齐 `QmfFft64::Value` 与 `QmfComplex`）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ComplexF32 {
    pub real: f32,
    pub imag: f32,
}

/// 单个 64 带 QMF 时隙的复数子带向量。
pub type QmfSlot = [ComplexF32; QMF_BLOCK_SAMPLES];
/// 单个 64 样本时域 PCM 块。
pub type QmfTimeBlock = [f32; QMF_BLOCK_SAMPLES];
/// 128 样本调制/多相中间块。
pub type QmfModulationBlock = [f32; 2 * QMF_BLOCK_SAMPLES];

/// 对应 `DLB_r4_fft_64` / `DLB_r4_fft_64_s`（`0x5e9dd8` / `0x5e9e68`）。
///
/// 严格保持原生三级基 4 蝶形、旋转因子查表顺序与暂存布局（4 个实部通道后接 4 个虚部通道）。
pub struct QmfFft64;

impl QmfFft64 {
    #[inline]
    fn rotate(x: ComplexF32, branch: usize, index: usize) -> ComplexF32 {
        let c = f32::from_bits(FFT64_TWIDDLES[2 * branch][index]);
        let s = f32::from_bits(FFT64_TWIDDLES[2 * branch + 1][index]);
        ComplexF32 {
            real: (-s).mul_add(x.imag, c * x.real),
            imag: s.mul_add(x.real, c * x.imag),
        }
    }

    /// 中间存储顺序为 `0, 2, 1, 3`（与原生 `first4` / `mid_fwd_pass` 一致）。
    #[inline]
    fn butterfly(x: [ComplexF32; 4]) -> [ComplexF32; 4] {
        let ar = x[0].real + x[2].real;
        let br = x[1].real + x[3].real;
        let cr = x[0].real - x[2].real;
        let dr = x[1].real - x[3].real;
        let ai = x[0].imag + x[2].imag;
        let bi = x[1].imag + x[3].imag;
        let ci = x[0].imag - x[2].imag;
        let di = x[1].imag - x[3].imag;
        [
            ComplexF32 { real: ar + br, imag: ai + bi },
            ComplexF32 { real: ar - br, imag: ai - bi },
            ComplexF32 { real: cr + di, imag: ci - dr },
            ComplexF32 { real: cr - di, imag: ci + dr },
        ]
    }

    /// 原地执行 64 点正向基 4 FFT；`scaled = true` 时首级前乘 `1/64`。
    pub fn transform(data: &mut QmfSlot, scaled: bool) {
        let mut scratch = [0.0f32; 128];
        for n in 0..16 {
            let mut x = [ComplexF32::default(); 4];
            for j in 0..4 {
                x[j] = data[n + 16 * j];
                if scaled {
                    x[j].real *= 1.0f32 / 64.0f32;
                    x[j].imag *= 1.0f32 / 64.0f32;
                }
            }
            let y = Self::butterfly(x);
            for j in 0..4 {
                let p = 32 * j + 8 * (n / 4) + (n % 4);
                scratch[p] = y[j].real;
                scratch[p + 4] = y[j].imag;
            }
        }
        for group in 0..4 {
            for lane in 0..4 {
                let mut x = [ComplexF32::default(); 4];
                for j in 0..4 {
                    let p = 32 * group + 8 * j + lane;
                    x[j] = ComplexF32 { real: scratch[p], imag: scratch[p + 4] };
                    if group != 0 && j != 0 {
                        x[j] = Self::rotate(x[j], j - 1, group);
                    }
                }
                let y = Self::butterfly(x);
                for j in 0..4 {
                    let p = 32 * group + 8 * j + lane;
                    scratch[p] = y[j].real;
                    scratch[p + 4] = y[j].imag;
                }
            }
        }
        const REVERSE2: [usize; 4] = [0, 2, 1, 3];
        for group in 0..4 {
            for lane in 0..4 {
                let mut x = [ComplexF32::default(); 4];
                for j in 0..4 {
                    let p = 32 * group + 8 * lane + j;
                    x[j] = ComplexF32 { real: scratch[p], imag: scratch[p + 4] };
                    if j != 0 {
                        x[j] = Self::rotate(x[j], j - 1, 4 * group + lane);
                    }
                }
                let y = Self::butterfly(x);
                let base = REVERSE2[group] + 4 * REVERSE2[lane];
                for j in 0..4 {
                    data[base + 16 * REVERSE2[j]] = y[j];
                }
            }
        }
    }
}

/// 对应 AudioCodecs `ph90_qmf_process`（`0x39bcac`）/ `ph90_rot_slot`（`0x39c2ec`）。
///
/// 即使未启用 90 度相位旋转，10 时隙延迟仍生效；启用时第 0 子带走 21 抽头复数 FIR，其余子带乘 `-j`。
#[derive(Clone, Debug)]
pub struct SurroundPhase {
    delay: [QmfSlot; Self::DELAY_SLOTS],
    low_history: [ComplexF32; Self::HISTORY_SLOTS],
    cursor: usize,
}

/// 与 C++ `QmfPhase` 同名的类型别名。
pub type QmfPhase = SurroundPhase;

impl Default for SurroundPhase {
    fn default() -> Self {
        Self::new()
    }
}

impl SurroundPhase {
    const DELAY_SLOTS: usize = 10;
    const HISTORY_SLOTS: usize = 20;
    const FILTER_TAPS: usize = 21;

    pub fn new() -> Self {
        Self {
            delay: [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; Self::DELAY_SLOTS],
            low_history: [ComplexF32::default(); Self::HISTORY_SLOTS],
            cursor: 0,
        }
    }

    pub fn reset(&mut self) {
        self.delay = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; Self::DELAY_SLOTS];
        self.low_history = [ComplexF32::default(); Self::HISTORY_SLOTS];
        self.cursor = 0;
    }

    pub fn process(&mut self, slots: &mut [QmfSlot], enabled: bool) {
        for slot in slots.iter_mut() {
            let low = slot[0];
            core::mem::swap(slot, &mut self.delay[self.cursor]);
            self.cursor = (self.cursor + 1) % Self::DELAY_SLOTS;
            if enabled {
                for bin in slot.iter_mut() {
                    *bin = ComplexF32 { real: bin.imag, imag: -bin.real };
                }
                let mut real = 0.0f32;
                let mut imag = 0.0f32;
                for tap in 0..Self::FILTER_TAPS {
                    let x = if tap < Self::HISTORY_SLOTS { self.low_history[tap] } else { low };
                    let re = PHASE_REAL[tap];
                    let im = PHASE_IMAG[tap];
                    real = (-x.imag).mul_add(im, x.real.mul_add(re, real));
                    imag = x.real.mul_add(im, x.imag.mul_add(re, imag));
                }
                slot[0] = ComplexF32 { real: real + real, imag: imag + imag };
            }
            self.low_history.copy_within(1.., 0);
            self.low_history[Self::HISTORY_SLOTS - 1] = low;
        }
    }

    pub fn process_slot(&mut self, slot: &mut QmfSlot, enabled: bool) {
        self.process(core::slice::from_mut(slot), enabled);
    }
}

/// 对应 `0x3a0b50`：实系数矩阵乘以复数 QMF 下混子带（首声道先乘，其余声道融合乘加，末乘 16）。
pub fn upmix_slot(channels: &[QmfSlot], matrix: &ParameterMatrix) -> Result<QmfSlot> {
    const MATRIX_SCALE: f32 = 16.0;
    if channels.len() != 5 && channels.len() != 7 {
        return fail(
            ErrorKind::InvalidArgument,
            "joc_dec",
            "JOC needs five or seven downmix channels",
        );
    }
    let mut output = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
    for bin in 0..QMF_BLOCK_SAMPLES {
        let index = QMF_PARAMETER_BAND[bin] * MAX_DOWNMIX_CHANNELS;
        let mut real = channels[0][bin].real * matrix[index];
        let mut imag = channels[0][bin].imag * matrix[index];
        for c in 1..channels.len() {
            real = matrix[index + c].mul_add(channels[c][bin].real, real);
            imag = matrix[index + c].mul_add(channels[c][bin].imag, imag);
        }
        output[bin] = ComplexF32 { real: real * MATRIX_SCALE, imag: imag * MATRIX_SCALE };
    }
    Ok(output)
}

/// 对前后两帧矩阵按权重线性插值后上混。
///
/// 保持原生向量主体（融合乘加）与末尾标量尾段（5 声道末 3 项 / 7 声道末 1 项独立乘减）的舍入差异。
pub fn upmix_interpolated_slot(
    channels: &[QmfSlot],
    previous: &ParameterMatrix,
    current: &ParameterMatrix,
    weight: f32,
) -> Result<QmfSlot> {
    if channels.len() != 5 && channels.len() != 7 {
        return fail(
            ErrorKind::InvalidArgument,
            "joc_dec",
            "JOC needs five or seven downmix channels",
        );
    }
    let mut interpolated = [0.0f32; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS];
    let old_weight = -(weight - 1.0f32);
    let vector_count = (PARAMETER_BANDS * channels.len()) & !3usize;
    for b in 0..PARAMETER_BANDS {
        for c in 0..channels.len() {
            let i = b * MAX_DOWNMIX_CHANNELS + c;
            if b * channels.len() + c < vector_count {
                interpolated[i] = weight.mul_add(current[i], old_weight * previous[i]);
            } else {
                let now = weight * current[i];
                let old = (weight - 1.0f32) * previous[i];
                interpolated[i] = now - old;
            }
        }
    }
    upmix_slot(channels, &interpolated)
}

/// QMF 分析多相滤波阶段（不含调制与 FFT）。
#[derive(Clone, Debug)]
pub struct QmfAnalysisPolyphase {
    history: [QmfTimeBlock; Self::HISTORY_BLOCKS],
    oldest: usize,
}

impl Default for QmfAnalysisPolyphase {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfAnalysisPolyphase {
    const HISTORY_BLOCKS: usize = 9;

    pub fn new() -> Self {
        Self { history: [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS], oldest: 0 }
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS];
        self.oldest = 0;
    }

    pub fn process(&mut self, input: &QmfTimeBlock) -> QmfModulationBlock {
        let mut output = [0.0f32; 2 * QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let mut even = self.history[self.oldest][n] * ANALYSIS_P5[n];
            let mut odd = self.history[(self.oldest + 1) % Self::HISTORY_BLOCKS][n]
                * ANALYSIS_P5[QMF_BLOCK_SAMPLES + n];
            let mut p = 2;
            while p < Self::HISTORY_BLOCKS {
                even = ANALYSIS_P5[p * QMF_BLOCK_SAMPLES + n].mul_add(
                    self.history[(self.oldest + p) % Self::HISTORY_BLOCKS][n],
                    even,
                );
                p += 2;
            }
            let mut p = 3;
            while p < Self::HISTORY_BLOCKS {
                odd = ANALYSIS_P5[p * QMF_BLOCK_SAMPLES + n].mul_add(
                    self.history[(self.oldest + p) % Self::HISTORY_BLOCKS][n],
                    odd,
                );
                p += 2;
            }
            odd = ANALYSIS_P5[Self::HISTORY_BLOCKS * QMF_BLOCK_SAMPLES + n].mul_add(input[n], odd);
            output[2 * (QMF_BLOCK_SAMPLES - 1 - n)] = odd;
            output[2 * (QMF_BLOCK_SAMPLES - 1 - n) + 1] = even;
        }
        self.history[self.oldest] = *input;
        self.oldest = (self.oldest + 1) % Self::HISTORY_BLOCKS;
        output
    }
}

/// QMF 合成多相滤波阶段（不含逆调制与 FFT）。
#[derive(Clone, Debug)]
pub struct QmfSynthesisPolyphase {
    history: [QmfTimeBlock; Self::HISTORY_BLOCKS],
}

impl Default for QmfSynthesisPolyphase {
    fn default() -> Self {
        Self::new()
    }
}

impl QmfSynthesisPolyphase {
    const HISTORY_BLOCKS: usize = 9;

    pub fn new() -> Self {
        Self { history: [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS] }
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; QMF_BLOCK_SAMPLES]; Self::HISTORY_BLOCKS];
    }

    pub fn process(&mut self, input: &QmfModulationBlock) -> QmfTimeBlock {
        let mut output = [0.0f32; QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let even = input[2 * n];
            let odd = input[2 * n + 1];
            let value = SYNTHESIS_P5[n].mul_add(even, self.history[0][n]);
            output[n] = value + value;
            for p in 0..(Self::HISTORY_BLOCKS - 1) {
                let sample = if (p & 1) != 0 { even } else { odd };
                self.history[p][n] = SYNTHESIS_P5[(p + 1) * QMF_BLOCK_SAMPLES + n]
                    .mul_add(sample, self.history[p + 1][n]);
            }
            self.history[Self::HISTORY_BLOCKS - 1][n] =
                odd * SYNTHESIS_P5[Self::HISTORY_BLOCKS * QMF_BLOCK_SAMPLES + n];
        }
        output
    }
}

/// 64 带模式 0 QMF 分析与合成滤波器组（完整多相 + 调制 + 原生基 4 FFT）。
#[derive(Clone, Debug, Default)]
pub struct QmfBank {
    analysis: QmfAnalysisPolyphase,
    synthesis: QmfSynthesisPolyphase,
}

impl QmfBank {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.analysis.reset();
        self.synthesis.reset();
    }

    pub fn analyze(&mut self, pcm: &QmfTimeBlock) -> QmfSlot {
        let window = self.analysis.process(pcm);
        let mut work = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let a = MODULATION[2 * n];
            let b = MODULATION[2 * n + 1];
            let x = window[2 * n];
            let y = window[2 * n + 1];
            // 0x5e9090 在首级蝶形前按 2^-6 缩放输入。
            work[n] = ComplexF32 { real: a * y - b * x, imag: a * x + b * y };
        }
        QmfFft64::transform(&mut work, true);
        let mut output = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        // ana_post_mini 0x5ebd40：交错拼接 FFT 两端。
        for n in 0..(QMF_BLOCK_SAMPLES / 2) {
            output[2 * n] = ComplexF32 { real: work[n].real, imag: -work[n].imag };
            output[2 * n + 1] = ComplexF32 {
                real: work[QMF_BLOCK_SAMPLES - 1 - n].real,
                imag: work[QMF_BLOCK_SAMPLES - 1 - n].imag,
            };
        }
        output
    }

    pub fn synthesize(&mut self, bins: &QmfSlot) -> QmfTimeBlock {
        let mut work = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
        for n in 0..(QMF_BLOCK_SAMPLES / 2) {
            work[n] = ComplexF32 { real: bins[2 * n].real, imag: -bins[2 * n].imag };
            work[QMF_BLOCK_SAMPLES - 1 - n] =
                ComplexF32 { real: bins[2 * n + 1].real, imag: bins[2 * n + 1].imag };
        }
        // 原生合成路径同样使用正向 FFT。
        QmfFft64::transform(&mut work, false);
        let mut time = [0.0f32; 2 * QMF_BLOCK_SAMPLES];
        for n in 0..QMF_BLOCK_SAMPLES {
            let a = MODULATION[2 * n];
            let b = MODULATION[2 * n + 1];
            let real = b * work[n].real + a * work[n].imag;
            let imag = b * work[n].imag - a * work[n].real;
            time[2 * n] = real + real;
            time[2 * n + 1] = imag + imag;
        }
        self.synthesis.process(&time)
    }
}

/// JOC 时隙矩阵调度器（对应 `0x3aa988` 调度与 `processor_open 0x38f714` 间隔配置）。
#[derive(Clone, Debug)]
pub struct MatrixSchedule {
    frame: ParameterFrame,
    previous: [ParameterMatrix; MAX_OBJECTS],
    previous_active: [bool; MAX_OBJECTS],
    slot: usize,
    channels: usize,
}

impl Default for MatrixSchedule {
    fn default() -> Self {
        Self::new()
    }
}

impl MatrixSchedule {
    pub fn new() -> Self {
        Self {
            frame: ParameterFrame::default(),
            previous: [[0.0; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS]; MAX_OBJECTS],
            previous_active: [false; MAX_OBJECTS],
            slot: FRAME_SLOTS,
            channels: 0,
        }
    }

    pub fn reset(&mut self) {
        self.frame = ParameterFrame::default();
        self.previous = [[0.0; PARAMETER_BANDS * MAX_DOWNMIX_CHANNELS]; MAX_OBJECTS];
        self.previous_active = [false; MAX_OBJECTS];
        self.slot = FRAME_SLOTS;
        self.channels = 0;
    }

    pub fn begin(&mut self, frame: &ParameterFrame) -> Result<()> {
        if self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "Unconsumed JOC parameter frame");
        }
        if (frame.downmix_channels != 5 && frame.downmix_channels != 7)
            || frame.object_count > MAX_OBJECTS
        {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC frame dimensions");
        }
        for i in 0..frame.object_count {
            let o = &frame.objects[i];
            if !o.active {
                continue;
            }
            if o.update_count < 1 || o.update_count > MAX_UPDATES {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC update count");
            }
            if o.explicit_positions
                && (o.positions[0] >= FRAME_SLOTS
                    || (o.update_count == 2
                        && (o.positions[1] >= FRAME_SLOTS || o.positions[1] <= o.positions[0])))
            {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC update positions");
            }
        }
        if self.channels != 0 && self.channels != frame.downmix_channels {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "Reset JOC schedule before changing downmix layout",
            );
        }
        self.channels = frame.downmix_channels;
        self.frame = frame.clone();
        self.slot = 0;
        Ok(())
    }

    pub fn process(&mut self, downmix: &[QmfSlot], objects: &mut [QmfSlot]) -> Result<()> {
        if self.slot >= FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "JOC schedule has no active frame");
        }
        if downmix.len() != self.channels || objects.len() != self.frame.object_count {
            return fail(
                ErrorKind::InvalidArgument,
                "joc_dec",
                "JOC scheduled channel count mismatch",
            );
        }
        for i in 0..objects.len() {
            let o = &self.frame.objects[i];
            if !o.active {
                objects[i] = [ComplexF32::default(); QMF_BLOCK_SAMPLES];
                continue;
            }
            if o.explicit_positions {
                let selected = if self.slot < o.positions[0] && self.previous_active[i] {
                    &self.previous[i]
                } else {
                    let idx = usize::from(o.update_count == 2 && self.slot >= o.positions[1]);
                    &o.matrix[idx]
                };
                objects[i] = upmix_slot(downmix, selected)?;
            } else {
                let interval = FRAME_SLOTS / o.update_count;
                let threshold = interval - 1;
                let step = (1.0f64 / (interval as f64)) as f32;
                if self.slot < threshold && self.previous_active[i] {
                    objects[i] = upmix_interpolated_slot(
                        downmix,
                        &self.previous[i],
                        &o.matrix[0],
                        step * ((self.slot + 1) as f32),
                    )?;
                } else if self.slot <= threshold {
                    objects[i] = upmix_slot(downmix, &o.matrix[0])?;
                } else if self.slot > 2 * threshold {
                    objects[i] = upmix_slot(downmix, &o.matrix[1])?;
                } else {
                    objects[i] = upmix_interpolated_slot(
                        downmix,
                        &o.matrix[0],
                        &o.matrix[1],
                        step * ((self.slot - threshold) as f32),
                    )?;
                }
            }
        }
        self.slot += 1;
        if self.slot == FRAME_SLOTS {
            for i in 0..MAX_OBJECTS {
                self.previous_active[i] = i < self.frame.object_count && self.frame.objects[i].active;
                if self.previous_active[i] {
                    self.previous[i] =
                        self.frame.objects[i].matrix[self.frame.objects[i].update_count - 1];
                }
            }
        }
        Ok(())
    }

    /// 对应解析器工作状态 2/3：直接对全部时隙锁定上一帧末矩阵，避免重复插值导致舍入偏差。
    pub fn begin_retained(&mut self) -> Result<()> {
        if self.channels == 0 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "No completed JOC matrix to retain");
        }
        for i in 0..self.frame.object_count {
            let object = &mut self.frame.objects[i];
            object.active = self.previous_active[i];
            object.explicit_positions = true;
            object.update_count = 1;
            object.positions[0] = 0;
            object.matrix[0] = self.previous[i];
        }
        self.slot = 0;
        Ok(())
    }

    pub fn remaining_slots(&self) -> usize {
        FRAME_SLOTS - self.slot
    }

    pub fn update_retained_clip_gain(&mut self, code: u32) -> Result<()> {
        if code > 255 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "Invalid retained JOC clip gain update");
        }
        self.frame.field8 = code;
        Ok(())
    }

    pub fn retained_frame(&self) -> Result<&ParameterFrame> {
        if self.channels == 0 || self.slot != FRAME_SLOTS {
            return fail(ErrorKind::State, "joc_dec", "No completed JOC metadata frame to retain");
        }
        Ok(&self.frame)
    }

    #[inline]
    fn active_flags(&self) -> [bool; MAX_OBJECTS] {
        let mut flags = [false; MAX_OBJECTS];
        for i in 0..self.frame.object_count {
            flags[i] = self.frame.objects[i].active;
        }
        flags
    }
}

/// 对应 `reorder_joc_pcm_output`（`0x3b1de0`）：将第 0 平面（LFE）移至 `index` 并左移中间平面；
/// `index` 为 `None` 时将该平面清零并移至末尾后丢弃，返回剩余平面数。
pub fn reorder_planar(
    samples: &mut [f32],
    channels: usize,
    frames: usize,
    index: Option<usize>,
) -> Result<usize> {
    if channels == 0 || channels.checked_mul(frames) != Some(samples.len()) {
        return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC PCM dimensions mismatch");
    }
    let (drop, target) = match index {
        None => (true, channels - 1),
        Some(idx) => {
            if idx >= channels {
                return fail(ErrorKind::InvalidArgument, "joc_dec", "Invalid JOC PCM reorder index");
            }
            (false, idx)
        }
    };
    for i in 0..frames {
        let first = if drop { 0.0 } else { samples[i] };
        for c in 0..target {
            samples[c * frames + i] = samples[(c + 1) * frames + i];
        }
        samples[target * frames + i] = first;
    }
    Ok(channels - usize::from(drop))
}

fn boxed_array<T: Default, const N: usize>() -> Box<[T; N]> {
    let mut vec = Vec::with_capacity(N);
    for _ in 0..N {
        vec.push(T::default());
    }
    vec.into_boxed_slice().try_into().ok().expect("boxed array length matches")
}

/// 48 kHz 24 时隙 JOC 对象 PCM 重建器（含短时元数据保持与缺失冲刷）。
///
/// 输出第 0 平面为延迟 LFE，其后 `1..=object_count` 平面为重建对象（尚未做 OAM LFE 重排）。
/// 内部大缓冲采用堆上 `Box` 存放，避免在 wasm32 或默认栈空间下发生栈溢出。
pub struct JocPcmReconstructor {
    analysis: Box<[QmfBank; MAX_DOWNMIX_CHANNELS]>,
    synthesis: Box<[QmfBank; MAX_OBJECTS]>,
    phase: Box<[SurroundPhase; 2]>,
    delay: Box<[[f32; ANALYSIS_DELAY]; MAX_DOWNMIX_CHANNELS]>,
    lfe: Box<[f32; LFE_DELAY]>,
    schedule: Box<MatrixSchedule>,
    delay_cursor: usize,
    lfe_cursor: usize,
    channels: usize,
    retained_blocks: u32,
    gain: f32,
}

impl Default for JocPcmReconstructor {
    fn default() -> Self {
        Self::new()
    }
}

impl JocPcmReconstructor {
    pub const FRAME_SAMPLES: usize = FRAME_SAMPLES;
    pub const ANALYSIS_DELAY: usize = ANALYSIS_DELAY;
    pub const LFE_DELAY: usize = LFE_DELAY;

    pub fn new() -> Self {
        Self {
            analysis: boxed_array::<QmfBank, MAX_DOWNMIX_CHANNELS>(),
            synthesis: boxed_array::<QmfBank, MAX_OBJECTS>(),
            phase: boxed_array::<SurroundPhase, 2>(),
            delay: Box::new([[0.0f32; ANALYSIS_DELAY]; MAX_DOWNMIX_CHANNELS]),
            lfe: Box::new([0.0f32; LFE_DELAY]),
            schedule: Box::new(MatrixSchedule::new()),
            delay_cursor: 0,
            lfe_cursor: 0,
            channels: 0,
            retained_blocks: 0,
            gain: -1.0,
        }
    }

    pub fn reset(&mut self) {
        for bank in self.analysis.iter_mut() {
            bank.reset();
        }
        for bank in self.synthesis.iter_mut() {
            bank.reset();
        }
        for phase in self.phase.iter_mut() {
            phase.reset();
        }
        for line in self.delay.iter_mut() {
            line.fill(0.0);
        }
        self.lfe.fill(0.0);
        self.schedule.reset();
        self.delay_cursor = 0;
        self.lfe_cursor = 0;
        self.channels = 0;
        self.retained_blocks = 0;
        self.gain = -1.0;
    }

    /// 元数据缺失后重新进入对象解码前的复位：保留合成滤波器组尾音（对齐原生行为）。
    pub fn reset_after_absence(&mut self) {
        self.schedule.reset();
        self.retained_blocks = 0;
        self.gain = -1.0;
    }

    /// 将一帧核心 PCM 重建到调用方提供的平面缓冲中，返回有效输出通道数（`object_count + 1`）。
    ///
    /// `output` 长度须至少为 `(parameters.object_count + 1) * FRAME_SAMPLES`；
    /// 本函数会清零有效区域以保证未激活对象输出静默。
    pub fn process_frame_into(
        &mut self,
        parameters: &ParameterFrame,
        base: &[f32],
        output: &mut [f32],
    ) -> Result<usize> {
        let out_channels = self.process_frame_impl(Some(parameters), Some(base), base.len(), Some(output))?;
        self.retained_blocks = 0;
        Ok(out_channels)
    }

    /// 处理一帧有效 JOC 参数并返回新建平面缓冲（长度 `(object_count + 1) * FRAME_SAMPLES`）。
    pub fn process(&mut self, parameters: &ParameterFrame, base: &[f32]) -> Result<Vec<f32>> {
        let mut output = vec![0.0f32; (parameters.object_count + 1) * FRAME_SAMPLES];
        self.process_frame_into(parameters, base, &mut output)?;
        Ok(output)
    }

    /// 对应 `jocd_process_one_frame` 输入状态 7（且前序为对象态 1）：保持上一帧矩阵并继续 QMF/相位/延迟历史。
    ///
    /// 最多保持 5 帧（30 个 256 样本块），第 6 帧须由恢复状态机切入模式 3 基础过渡。
    pub fn process_retained_metadata(&mut self, base: &[f32]) -> Result<Vec<f32>> {
        if self.retained_blocks >= RECOVERY_BOUNDARY_BLOCKS {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "JOC prolonged metadata loss needs the base transition renderer",
            );
        }
        let object_count = self.schedule.retained_frame()?.object_count;
        let mut output = vec![0.0f32; (object_count + 1) * FRAME_SAMPLES];
        self.process_frame_impl(None, Some(base), base.len(), Some(&mut output))?;
        self.retained_blocks += 6;
        Ok(output)
    }

    pub fn retained_blocks(&self) -> u32 {
        self.retained_blocks
    }

    pub fn update_retained_clip_gain(&mut self, code: u32) -> Result<()> {
        self.schedule.update_retained_clip_gain(code)
    }

    pub fn advance_clip_gain_without_pcm(&mut self, code: u32) -> Result<()> {
        self.gain = decode_clip_gain(code)?;
        Ok(())
    }

    /// 元数据缺失（状态 5）离开对象态时，以零输入推进 QMF/相位/延迟历史（不递增保持块计数）。
    pub fn flush_absent_metadata(&mut self, base: &[f32]) -> Result<()> {
        self.process_frame_impl(None, None, base.len(), None)?;
        Ok(())
    }

    /// 对应解析器状态 3（`0x3AB488` 选 `apzerochannels`）：在恰好保持 5 帧后以零输入冲刷历史。
    pub fn advance_metadata_loss_transition(&mut self, base: &[f32]) -> Result<()> {
        if self.retained_blocks != RECOVERY_BOUNDARY_BLOCKS {
            return fail(
                ErrorKind::State,
                "joc_dec",
                "JOC base transition requires exactly five retained frames",
            );
        }
        self.process_frame_impl(None, None, base.len(), None)?;
        self.retained_blocks += 6;
        Ok(())
    }

    fn process_frame_impl(
        &mut self,
        parameters: Option<&ParameterFrame>,
        base: Option<&[f32]>,
        base_len: usize,
        mut output: Option<&mut [f32]>,
    ) -> Result<usize> {
        let (channels, downmix_index, object_count, clip_gain_code) = match parameters {
            Some(p) => (p.downmix_channels, p.downmix_index, p.object_count, p.field8),
            None => {
                let p = self.schedule.retained_frame()?;
                (p.downmix_channels, p.downmix_index, p.object_count, p.field8)
            }
        };
        if (channels != 5 && channels != 7)
            || downmix_index >= DOWNMIX_CHANNELS.len()
            || DOWNMIX_CHANNELS[downmix_index] != channels
            || base_len != (channels + 1) * FRAME_SAMPLES
        {
            return fail(ErrorKind::InvalidArgument, "joc_dec", "JOC PCM frame dimensions mismatch");
        }
        if self.channels != 0 && self.channels != channels {
            return fail(ErrorKind::State, "joc_dec", "Reset JOC PCM at layout changes");
        }
        let out_channels = object_count + 1;
        let out_samples = out_channels * FRAME_SAMPLES;
        if let Some(out) = output.as_deref() {
            if out.len() < out_samples {
                return fail(
                    ErrorKind::InvalidArgument,
                    "joc_dec",
                    "JOC PCM output buffer too small",
                );
            }
        }

        let current = decode_clip_gain(clip_gain_code)?;
        let active_flags = match parameters {
            Some(p) => {
                self.schedule.begin(p)?;
                let mut flags = [false; MAX_OBJECTS];
                for i in 0..p.object_count {
                    flags[i] = p.objects[i].active;
                }
                flags
            }
            None => {
                self.schedule.begin_retained()?;
                self.schedule.active_flags()
            }
        };

        self.channels = channels;
        let previous = if self.gain < 0.0 { current } else { self.gain };
        self.gain = current;
        let rotate = downmix_index == 3 || downmix_index == 4;

        if let Some(out) = output.as_deref_mut() {
            out[..out_samples].fill(0.0);
        }

        let mut downmix = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; MAX_DOWNMIX_CHANNELS];
        let mut objects = [[ComplexF32::default(); QMF_BLOCK_SAMPLES]; MAX_OBJECTS];

        for slot in 0..FRAME_SLOTS {
            let slot_offset = slot * QMF_BLOCK_SAMPLES;
            for channel in 0..channels {
                let base_channel = if channel < 3 { channel } else { channel + 1 };
                let mut pcm = [0.0f32; QMF_BLOCK_SAMPLES];
                if let Some(src) = base {
                    let start = base_channel * FRAME_SAMPLES + slot_offset;
                    pcm.copy_from_slice(&src[start..start + QMF_BLOCK_SAMPLES]);
                }
                // 0x3AA988 先对新进入延迟环的样本施加 ClipGain，环内既有样本保留其历史增益。
                apply_clip_gain(&mut pcm, slot, previous, current);
                if channel != 3 && channel != 4 {
                    for sample in 0..QMF_BLOCK_SAMPLES {
                        let at = (self.delay_cursor + sample) % ANALYSIS_DELAY;
                        core::mem::swap(&mut pcm[sample], &mut self.delay[channel][at]);
                    }
                }
                downmix[channel] = self.analysis[channel].analyze(&pcm);
                if channel == 3 || channel == 4 {
                    self.phase[channel - 3].process_slot(&mut downmix[channel], rotate);
                }
            }

            self.schedule.process(&downmix[..channels], &mut objects[..object_count])?;

            for object in 0..object_count {
                if !active_flags[object] {
                    continue;
                }
                let pcm = self.synthesis[object].synthesize(&objects[object]);
                if let Some(out) = output.as_deref_mut() {
                    let dst = (object + 1) * FRAME_SAMPLES + slot_offset;
                    for sample in 0..QMF_BLOCK_SAMPLES {
                        out[dst + sample] = (pcm[sample] * 16.0).clamp(-1.0, 1.0);
                    }
                }
            }

            let mut lfe = [0.0f32; QMF_BLOCK_SAMPLES];
            if let Some(src) = base {
                let start = 3 * FRAME_SAMPLES + slot_offset;
                lfe.copy_from_slice(&src[start..start + QMF_BLOCK_SAMPLES]);
            }
            apply_clip_gain(&mut lfe, slot, previous, current);
            for sample in 0..QMF_BLOCK_SAMPLES {
                if let Some(out) = output.as_deref_mut() {
                    out[slot_offset + sample] = (self.lfe[self.lfe_cursor] * 16.0).clamp(-1.0, 1.0);
                }
                self.lfe[self.lfe_cursor] = lfe[sample];
                self.lfe_cursor = (self.lfe_cursor + 1) % LFE_DELAY;
            }
            self.delay_cursor = (self.delay_cursor + QMF_BLOCK_SAMPLES) % ANALYSIS_DELAY;
        }
        Ok(out_channels)
    }
}
