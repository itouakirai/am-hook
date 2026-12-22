//! Scotty：Apple 的立体声 → 5.1 频域上混器（AudioDSP `AUScotty` 的立体声耳机预设，48 kHz）。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/scotty/`。每 1024 样本一帧（2048 点 STFT，根号 Hann 窗）：
//!   1. 按对数频率平滑左右声道的功率与互谱，由 2×2 协方差的较小特征值得到各频点的环境声功率；
//!   2. 直达声按左右功率比与相位差查转向表，分到 L / R / C（Movie 预设还有环绕），环境声经串音抵消后送环绕；
//!   3. 增益再做一次频率平滑与时间平滑后作用于原频谱，环绕声道经三级全通去相关与高架滤波。
//!
//! General 预设另以 80 Hz 分频，把低频之和送入 LFE。
//!
//! 与参考实现数学等价的化简：环绕直达声与环境声所经的去相关、高架滤波完全相同，因此在频域先相加，
//! 每帧只做 2 次前向与 5 次逆向实数 FFT（原实现为 2 + 8 次复数 FFT）。

use std::f32::consts::PI;
use std::io::Read;

use flate2::read::DeflateDecoder;

use super::dsp::{AllpassComb, Biquad, RealFft, SAMPLE_RATE};
use crate::{fail, ErrorKind, Result};

const FFT_SIZE: usize = 2048;
const HOP: usize = 1024;
const BINS: usize = 1024;
/// 转向表：91 个相位（0–180°，步长 2°）× 81 个功率比（-40–40 dB，步长 1 dB）
const PHASES: usize = 91;
const RATIOS: usize = 81;
const TABLE: usize = PHASES * RATIOS;
const PARAMETERS: usize = 34;
const EPSILON: f32 = 2.220446e-16;
const COS_LIMIT: f32 = 0.9949874;

/// 上混输出的声道：L R C LFE Ls Rs
pub const CHANNELS: usize = 6;
/// CoreAudio 声道标签（与 `ApplePack` 预设中的标签对应）
pub const LABELS: [u32; CHANNELS] = [1, 2, 3, 4, 5, 6];

fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

/// `web/spatial/scotty.bin`（`scripts/pack-apple-ir.mjs` 生成）：两个预设的参数、立体声布局的方位角与转向表。
pub struct ScottyPack {
    presets: [ScottyPreset; 2],
    front: Vec<f32>,
    surround: Vec<f32>,
}

struct ScottyPreset {
    parameters: [f32; PARAMETERS],
    azimuths: [f32; CHANNELS],
}

impl ScottyPack {
    /// 预设下标：0 = General，1 = Movie
    pub fn load(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 8 || &bytes[..4] != b"SCTY" || bytes[4..8] != 1u32.to_le_bytes() {
            return fail(ErrorKind::HrtfFormat, "scotty", "Invalid Scotty pack header");
        }
        let floats = 2 * (PARAMETERS + CHANNELS) + 2 * TABLE;
        let mut raw = Vec::with_capacity(floats * 4 + 1);
        DeflateDecoder::new(&bytes[8..])
            .take(floats as u64 * 4 + 1)
            .read_to_end(&mut raw)
            .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "scotty", format!("Scotty pack inflate failed: {e}")))?;
        if raw.len() != floats * 4 {
            return fail(ErrorKind::HrtfFormat, "scotty", "Scotty pack size mismatch");
        }
        // 各字节平面分开存放（压缩率更高）
        let value = |i: usize| f32::from_le_bytes([raw[i], raw[floats + i], raw[2 * floats + i], raw[3 * floats + i]]);
        if (0..floats).any(|i| !value(i).is_finite()) {
            return fail(ErrorKind::HrtfFormat, "scotty", "Scotty pack contains a non-finite value");
        }
        let preset = |index: usize| {
            let at = index * (PARAMETERS + CHANNELS);
            ScottyPreset {
                parameters: std::array::from_fn(|i| value(at + i)),
                azimuths: std::array::from_fn(|i| value(at + PARAMETERS + i)),
            }
        };
        let presets = [preset(0), preset(1)];
        for ScottyPreset { parameters: p, .. } in &presets {
            // 只实现了耳机立体声预设用到的分支
            if p[14] != 4.0 || p[6] != 0.0 || p[2] != 1.0 || (p[4] != 0.0 && p[4] != 2.0) {
                return fail(ErrorKind::HrtfFormat, "scotty", "Unsupported Scotty configuration");
            }
        }
        let tables = 2 * (PARAMETERS + CHANNELS);
        Ok(Self {
            presets,
            front: (0..TABLE).map(|i| value(tables + i)).collect(),
            surround: (0..TABLE).map(|i| value(tables + TABLE + i)).collect(),
        })
    }

    /// 立体声布局中各声道（`LABELS` 顺序）的方位角，其余参数与多声道预设相同
    pub fn azimuths(&self, preset: usize) -> [f32; CHANNELS] {
        self.presets[preset].azimuths
    }
}

/// 80 Hz 分频（AudioDSP `CalculateCrossoverCoeffs`，order = 2）：每支两个一阶节，高通第二节反相。
#[derive(Clone)]
struct Crossover {
    low: [Biquad; 2],
    high: [Biquad; 2],
}

impl Crossover {
    fn new(hz: f32) -> Self {
        let w = 2.0 * std::f64::consts::PI * f64::from(hz) / f64::from(SAMPLE_RATE);
        let a = (w - 2.0) / (w + 2.0);
        let low = Biquad::from_coefficients(w / (w + 2.0), w / (w + 2.0), 0.0, a, 0.0);
        let g = 2.0 / (w + 2.0);
        Self {
            low: [low; 2],
            high: [
                Biquad::from_coefficients(g, -g, 0.0, a, 0.0),
                Biquad::from_coefficients(-g, g, 0.0, a, 0.0),
            ],
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> (f32, f32) {
        let low = self.low[0].process(x);
        let high = self.high[0].process(x);
        (self.low[1].process(low), self.high[1].process(high))
    }

    fn reset(&mut self) {
        for f in self.low.iter_mut().chain(&mut self.high) {
            f.reset();
        }
    }
}

/// 一个频点的平滑窗与时间常数
struct Band {
    start: usize,
    /// 在 `weights` 中的范围
    from: usize,
    to: usize,
    correlation: f32,
    direct: f32,
}

type Spectrum = ([f32; BINS], [f32; BINS]);

/// 逐频点状态（约 200 KB，放在堆上）
struct State {
    input: [[f32; FFT_SIZE]; 2],
    /// 输入频谱（打包：`re[0]` 为 DC、`im[0]` 为 Nyquist）
    source: [Spectrum; 2],
    /// 输出频谱：L R C Ls Rs
    output: [Spectrum; 5],
    overlap: [[f32; HOP]; 5],
    ready: [[f32; HOP]; 5],
    /// 每频点 4 个量：|L|²、|R|²、conj(L)·R 的实部与虚部
    instantaneous: [[f32; 4]; BINS],
    statistics: [[f32; 4]; BINS],
    /// 各频点的直达声比例（L、R）
    direct: [[f32; 2]; BINS],
    ambient: [[f32; 4]; BINS],
    /// 每频点的目标增益：L、R、C、Ls、Rs（余下补零，便于向量化）
    target: [[f32; 8]; BINS],
    /// 时间平滑后的增益：L、R、C←L、C←R、Ls、Rs
    gain: [[f32; 6]; BINS],
    low_delay: [f32; FFT_SIZE],
    work: Spectrum,
    time: [f32; FFT_SIZE],
}

pub struct ScottyUpmixer {
    p: [f32; PARAMETERS],
    fft: RealFft,
    window: Vec<f32>,
    bands: Vec<Band>,
    weights: Vec<f32>,
    front: Vec<f32>,
    center: Vec<f32>,
    surround: Vec<f32>,
    crossover: Option<[Crossover; 2]>,
    lfe_gain: f32,
    allpass: [[AllpassComb; 3]; 2],
    shelf: [Biquad; 2],
    surround_gain: f32,
    position: usize,
    low_position: usize,
    state: Box<State>,
}

impl ScottyUpmixer {
    /// 输入样本到对应输出样本的延迟
    pub const LATENCY: usize = FFT_SIZE;

    pub fn new(pack: &ScottyPack, preset: usize) -> Result<Self> {
        let p = pack.presets[preset].parameters;
        let comb = || [AllpassComb::new(105), AllpassComb::new(116), AllpassComb::new(17)];
        let shelf = Biquad::high_shelf(7000.0, if p[24] != 0.0 { f64::from(p[25]) } else { 0.0 }, f64::from(SAMPLE_RATE));
        let (bands, weights) = frequency_bands(&p);
        let (front, center, surround) = steering_tables(&p, pack);
        // SAFETY: State 只含 f32 数组，全零是有效值；直接在堆上清零，不经过 wasm 的栈
        let state = unsafe { Box::<State>::new_zeroed().assume_init() };
        let mut upmixer = Self {
            fft: RealFft::new(FFT_SIZE),
            window: (0..FFT_SIZE).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f32 / FFT_SIZE as f32).cos()).sqrt()).collect(),
            bands,
            weights,
            front,
            center,
            surround,
            crossover: (p[4] != 0.0).then(|| [Crossover::new(p[27]), Crossover::new(p[27])]),
            lfe_gain: 0.316_227_76 * db(p[33]) * if p[32] != 0.0 { 1.0 } else { 0.0 },
            allpass: [comb(), comb()],
            shelf: [shelf; 2],
            surround_gain: db(p[31]),
            position: 0,
            low_position: 0,
            state,
            p,
        };
        upmixer.reset();
        Ok(upmixer)
    }

    pub fn reset(&mut self) {
        // SAFETY: 同 new
        unsafe { std::ptr::write_bytes(&mut *self.state as *mut State, 0, 1) };
        for g in &mut self.state.gain {
            g[0] = 1.0;
            g[1] = 1.0;
        }
        for f in self.allpass.iter_mut().flatten() {
            f.reset();
        }
        for f in &mut self.shelf {
            f.reset();
        }
        for c in self.crossover.iter_mut().flatten() {
            c.reset();
        }
        self.position = 0;
        self.low_position = 0;
    }

    /// 上混一段（长度任意）：`out` 为 L R C LFE Ls Rs，各与输入等长。
    pub fn process(&mut self, left: &[f32], right: &[f32], out: &mut [&mut [f32]; CHANNELS]) {
        let mut at = 0;
        while at < left.len() {
            let n = (left.len() - at).min(HOP - self.position);
            self.process_part(&left[at..at + n], &right[at..at + n], out, at);
            at += n;
            self.position += n;
            if self.position == HOP {
                self.process_frame();
                self.position = 0;
            }
        }
    }

    fn process_part(&mut self, left: &[f32], right: &[f32], out: &mut [&mut [f32]; CHANNELS], at: usize) {
        let n = left.len();
        let pos = self.position;
        let s = &mut *self.state;
        if let Some([cl, cr]) = &mut self.crossover {
            for i in 0..n {
                let (ll, lh) = cl.process(left[i]);
                let (rl, rh) = cr.process(right[i]);
                s.input[0][HOP + pos + i] = lh;
                s.input[1][HOP + pos + i] = rh;
                out[3][at + i] = s.low_delay[self.low_position];
                s.low_delay[self.low_position] = (ll + rl) * self.lfe_gain;
                self.low_position = (self.low_position + 1) % FFT_SIZE;
            }
        } else {
            s.input[0][HOP + pos..HOP + pos + n].copy_from_slice(left);
            s.input[1][HOP + pos..HOP + pos + n].copy_from_slice(right);
            out[3][at..at + n].fill(0.0);
        }
        for c in 0..3 {
            out[c][at..at + n].copy_from_slice(&s.ready[c][pos..pos + n]);
        }
        for side in 0..2 {
            let [a, b, c] = &mut self.allpass[side];
            let shelf = &mut self.shelf[side];
            let src = &s.ready[3 + side][pos..pos + n];
            for (dst, &x) in out[4 + side][at..at + n].iter_mut().zip(src) {
                *dst = shelf.process(c.process(b.process(a.process(x)))) * self.surround_gain;
            }
        }
    }

    fn process_frame(&mut self) {
        let s = &mut *self.state;
        for channel in 0..2 {
            for i in 0..FFT_SIZE {
                s.time[i] = s.input[channel][i] * self.window[i];
            }
            let (re, im) = &mut s.source[channel];
            self.fft.forward(&s.time, re, im);
        }
        self.analyze();
        self.synthesize();
        let s = &mut *self.state;
        for input in &mut s.input {
            input.copy_within(HOP.., 0);
        }
    }

    /// 由输入频谱求各频点的增益与环境声
    fn analyze(&mut self) {
        let s = &mut *self.state;
        let p = &self.p;
        let [(lr, li), (rr, ri)] = &s.source;
        for k in 0..BINS {
            // 打包格式的 im[0] 是 Nyquist，不参与分析
            let (l, r) = if k == 0 { ((lr[0], 0.0), (rr[0], 0.0)) } else { ((lr[k], li[k]), (rr[k], ri[k])) };
            s.instantaneous[k] = [
                l.0 * l.0 + l.1 * l.1,
                r.0 * r.0 + r.1 * r.1,
                l.0 * r.0 + l.1 * r.1,
                l.0 * r.1 - l.1 * r.0,
            ];
        }
        for (band, state) in self.bands.iter().zip(&mut s.statistics) {
            let mut sum = [0.0f32; 4];
            let weights = &self.weights[band.from..band.to];
            for (w, v) in weights.iter().zip(&s.instantaneous[band.start..band.start + weights.len()]) {
                for q in 0..4 {
                    sum[q] += w * v[q];
                }
            }
            let a = band.correlation;
            for q in 0..4 {
                state[q] = a * state[q] + (1.0 - a) * sum[q];
            }
        }

        let amount = p[12];
        let cross_talk = p[13];
        let leak = p[11];
        let center_gain = db(p[1]);
        let ambient_floor = 1.0 - amount * amount;
        for k in 0..BINS {
            let [pl, pr, cr, ci] = s.statistics[k];
            let (l, r) = if k == 0 { ((lr[0], 0.0), (rr[0], 0.0)) } else { ((lr[k], li[k]), (rr[k], ri[k])) };
            let a = ambient_power(pl, pr, cr, ci);
            let dl = ((pl - a).max(0.0) / (pl + EPSILON)).sqrt();
            let dr = ((pr - a).max(0.0) / (pr + EPSILON)).sqrt();
            let norm = (pl * pr + EPSILON).sqrt();
            let (hr, hi) = (cr / norm, ci / norm);
            let denominator = (1.0 + (cross_talk * cross_talk - 2.0 * cross_talk) * (hr * hr + hi * hi)).max(0.0);
            let gl = (a / (pl * denominator + EPSILON)).sqrt();
            let gr = (a / (pr * denominator + EPSILON)).sqrt();
            // 环境声：各减去另一声道的相关部分（conj(h)·r 与 h·l）
            s.ambient[k] = [
                amount * (gl * l.0 - cross_talk * gr * (hr * r.0 + hi * r.1)),
                amount * (gl * l.1 - cross_talk * gr * (hr * r.1 - hi * r.0)),
                amount * (gr * r.0 - cross_talk * gl * (hr * l.0 - hi * l.1)),
                amount * (gr * r.1 - cross_talk * gl * (hr * l.1 + hi * l.0)),
            ];
            let power_ratio = ((1.0 - leak) * (pr - a).max(0.0) + leak * pr + EPSILON)
                / ((1.0 - leak) * (pl - a).max(0.0) + leak * pl + EPSILON);
            let ratio = (0.5 + 0.0125 * 10.0 * power_ratio.log10()).clamp(0.0, 1.0);
            let phase = ci.atan2(cr).abs();
            let row = ((phase / PI).clamp(0.0, 1.0) * 90.0).round_ties_even() as usize * RATIOS;
            let toward_right = (row + (ratio * 80.0 + 0.5) as usize).min(TABLE - 1);
            let toward_left = (row + ((1.0 - ratio) * 80.0 + 0.5) as usize).min(TABLE - 1);
            s.target[k] = [
                (self.front[toward_left] * dl * dl + ambient_floor * (1.0 - dl * dl)).max(0.0).sqrt(),
                (self.front[toward_right] * dr * dr + ambient_floor * (1.0 - dr * dr)).max(0.0).sqrt(),
                self.center[toward_right] * center_gain,
                self.surround[toward_left] * ((1.0 - leak) * dl + leak),
                self.surround[toward_right] * ((1.0 - leak) * dr + leak),
                0.0,
                0.0,
                0.0,
            ];
            s.direct[k] = [dl, dr];
        }

        for (k, band) in self.bands.iter().enumerate() {
            let mut sum = [0.0f32; 8];
            let weights = &self.weights[band.from..band.to];
            for (w, v) in weights.iter().zip(&s.target[band.start..band.start + weights.len()]) {
                for q in 0..8 {
                    sum[q] += w * v[q];
                }
            }
            let [dl, dr] = s.direct[k];
            let value = [
                sum[0],
                sum[1],
                sum[2] * ((1.0 - leak) * dl + leak),
                sum[2] * ((1.0 - leak) * dr + leak),
                sum[3],
                sum[4],
            ];
            for (state, v) in s.gain[k].iter_mut().zip(value) {
                *state = band.direct * *state + (1.0 - band.direct) * v;
            }
        }
    }

    /// 增益作用于输入频谱，逆变换并重叠相加
    fn synthesize(&mut self) {
        let s = &mut *self.state;
        let p = &self.p;
        let extract = p[29] != 0.0;
        let center_gain = db(p[1]) * std::f32::consts::SQRT_2;
        let [(lr, li), (rr, ri)] = &s.source;
        let [out_l, out_r, out_c, out_ls, out_rs] = &mut s.output;
        for k in 0..BINS {
            let (l, r) = if k == 0 { ((lr[0], 0.0), (rr[0], 0.0)) } else { ((lr[k], li[k]), (rr[k], ri[k])) };
            let g = &s.gain[k];
            let a = &s.ambient[k];
            let mut fl = (l.0 * g[0], l.1 * g[0]);
            let mut fr = (r.0 * g[1], r.1 * g[1]);
            let mut c = (
                (l.0 * g[2] + r.0 * g[3]) * std::f32::consts::FRAC_1_SQRT_2,
                (l.1 * g[2] + r.1 * g[3]) * std::f32::consts::FRAC_1_SQRT_2,
            );
            if extract {
                let common = common_center(fl, fr, p[30]);
                fl = (fl.0 - common.0, fl.1 - common.1);
                fr = (fr.0 - common.0, fr.1 - common.1);
                c = (common.0 * center_gain, common.1 * center_gain);
            }
            (out_l.0[k], out_l.1[k]) = fl;
            (out_r.0[k], out_r.1[k]) = fr;
            (out_c.0[k], out_c.1[k]) = c;
            (out_ls.0[k], out_ls.1[k]) = (l.0 * g[4] + a[0], l.1 * g[4] + a[1]);
            (out_rs.0[k], out_rs.1[k]) = (r.0 * g[5] + a[2], r.1 * g[5] + a[3]);
        }
        // 左右声道的 Nyquist 分量不经转向直接通过，其余声道没有
        out_l.1[0] = li[0];
        out_r.1[0] = ri[0];
        out_c.1[0] = 0.0;
        out_ls.1[0] = 0.0;
        out_rs.1[0] = 0.0;
        for c in 0..5 {
            let (re, im) = &s.output[c];
            self.fft.inverse(re, im, &mut s.work.0, &mut s.work.1, &mut s.time);
            for i in 0..HOP {
                s.ready[c][i] = s.overlap[c][i] + s.time[i] * self.window[i];
                s.overlap[c][i] = s.time[HOP + i] * self.window[HOP + i];
            }
        }
    }
}

/// `[[PL, C*], [C, PR]]` 的较小特征值（用双精度，相关度高时两项几乎相消）
#[inline]
fn ambient_power(pl: f32, pr: f32, cr: f32, ci: f32) -> f32 {
    let (l, r, cr, ci) = (f64::from(pl), f64::from(pr), f64::from(cr), f64::from(ci));
    (0.5 * (l + r - ((l - r) * (l - r) + 4.0 * (cr * cr + ci * ci)).sqrt())).max(0.0) as f32
}

/// Movie 预设的中置提取：解复二次方程得到左右共有的分量，按相位一致程度加权。
fn common_center(l: (f32, f32), r: (f32, f32), percent: f32) -> (f32, f32) {
    let (lr, li, rr, ri) = (f64::from(l.0), f64::from(l.1), f64::from(r.0), f64::from(r.1));
    let epsilon = f64::from(EPSILON);
    let (sr, si) = (lr + rr, li + ri);
    // divisor = sum²，实部过小时换成同号的 epsilon
    let (mut dr, di) = (sr * sr - si * si, 2.0 * sr * si);
    if dr.abs() < epsilon {
        dr = epsilon.copysign(dr);
    }
    let (pr, pi) = (lr * rr - li * ri, lr * ri + li * rr);
    let d = dr * dr + di * di;
    // root = sqrt(1/4 − L·R / sum²)（主值）
    let (qr, qi) = (0.25 - (pr * dr + pi * di) / d, -(pi * dr - pr * di) / d);
    let m = qr.hypot(qi);
    let (root_r, root_i) = (((m + qr) * 0.5).max(0.0).sqrt(), ((m - qr) * 0.5).max(0.0).sqrt().copysign(qi));
    let gate = 0.5 + 0.5 * (lr * rr + li * ri) / (lr.hypot(li) * rr.hypot(ri)).max(epsilon);
    let factor = (0.5 + root_r).hypot(root_i).min((0.5 - root_r).hypot(root_i)) * gate.clamp(0.0, 1.0)
        * f64::from(percent)
        / 100.0;
    ((sr * factor) as f32, (si * factor) as f32)
}

/// 对数频率上的 Hann 平滑窗（两端低于峰值 15% 的部分截去），约 8 kHz 以上带宽不再加宽；
/// 相关统计的时间常数随带宽变化，增益的时间常数在 p17–p18（500 Hz–5 kHz）之间过渡。
fn frequency_bands(p: &[f32; PARAMETERS]) -> (Vec<Band>, Vec<f32>) {
    let rate = SAMPLE_RATE;
    let hop = HOP as f32;
    let width = p[8].clamp(0.0, 1.0);
    let (low, high) = ((-width / 2.0).exp2(), (width / 2.0).exp2());
    let cap = ((BINS as f32 * 16000.0 / rate).round() as i32).max(2);
    let pivot = if (cap + 1) as f32 / cap as f32 <= high { cap } else { 0 } as usize;
    let mut bands = Vec::with_capacity(BINS);
    let mut all = Vec::new();
    for k in 0..BINS {
        let mut start = k;
        let mut weights = vec![1.0f32];
        if k != 0 && width > 0.0 {
            let edge = |ratio: f32| if k < pivot { k as f32 * ratio } else { k as f32 + pivot as f32 * (ratio - 1.0) };
            let (a, b) = (edge(low), edge(high));
            let begin = (a.ceil() as i32).max(1);
            let end = (b.floor() as i32).min(BINS as i32 - 1);
            if end >= begin && b > a {
                let w: Vec<f32> = (begin..=end)
                    .map(|j| {
                        let j = j as f32;
                        let x = (j.ln() - a.ln()) / (b.ln() - a.ln() + EPSILON);
                        (0.5 - 0.5 * (2.0 * PI * x).cos()) * ((j + 0.5).ln() - (j - 0.5).ln())
                    })
                    .collect();
                let peak = w.iter().copied().fold(f32::MIN, f32::max);
                if peak > 0.0 {
                    let first = w.iter().position(|&v| v >= 0.15 * peak).unwrap_or(w.len());
                    let last = w.iter().rposition(|&v| v >= 0.15 * peak).map_or(0, |i| i + 1);
                    let total: f32 = w[first.min(last)..last].iter().sum();
                    if total > 0.0 {
                        start = begin as usize + first;
                        weights = w[first..last].iter().map(|v| v / total).collect();
                    }
                }
            }
        }
        let peak = weights.iter().copied().fold(f32::MIN, f32::max);
        let correlation = (-hop / (rate * p[10])).exp().max((-hop / (rate * p[9] * peak)).exp());
        let hz = k as f32 * rate / FFT_SIZE as f32;
        let t = ((hz - p[17]) / (p[18] - p[17])).clamp(0.0, 1.0);
        let tau = p[15] * (1.0 - t) + p[16] * t;
        let from = all.len();
        all.extend_from_slice(&weights);
        bands.push(Band { start, from, to: all.len(), correlation, direct: (-hop / (rate * tau)).exp() });
    }
    (bands, all)
}

/// 由预设参数与原始表生成前方（功率）、中置与环绕的转向增益表
fn steering_tables(p: &[f32; PARAMETERS], pack: &ScottyPack) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let center = p[2] != 0.0 && p[29] == 0.0;
    let surround = p[3] != 0.0;
    let mut tables = (Vec::with_capacity(TABLE), Vec::with_capacity(TABLE), Vec::with_capacity(TABLE));
    for i in 0..TABLE {
        let (phase, ratio) = ((i / RATIOS) as f32, (i % RATIOS) as f32);
        let (mut c, mut f) = (0.0f32, 1.0f32);
        if center {
            let a = db((ratio * 2.0 / 80.0 - 1.0) * 40.0);
            let angle = ((a - 1.0) / (a + 1.0)).asin();
            let minimum = db(p[23]).min(COS_LIMIT);
            c = minimum
                + (COS_LIMIT - minimum) * (-(phase * 2.0) / (2.0 * p[22]) - angle.abs().powf(p[21]) / (2.0 * p[20])).exp();
            f = (1.0 - c.powf(p[19])).max(0.0).powf(1.0 / p[19]);
        }
        if surround {
            f *= pack.front[i];
        }
        f = f.max(0.01);
        tables.0.push(f * f);
        tables.1.push(c);
        tables.2.push(if surround { pack.surround[i] } else { 0.0 });
    }
    tables
}
