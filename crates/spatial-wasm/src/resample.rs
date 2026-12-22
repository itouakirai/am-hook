//! 任意有理比的多相 FIR 重采样到 48 kHz（Apple 渲染器只支持 48 kHz）。
//!
//! 输出网格是全局的：第 n 个输出样本对应输入时间 n·rate/48000，与从哪里开始解码无关，
//! 因此同一首歌任意分段重新渲染，得到的样本位置都一致。

use std::f64::consts::PI;
use std::rc::Rc;

pub const OUTPUT_RATE: u64 = 48_000;
/// 每侧抽头数（以较低的采样率计）：阻带约 100 dB，44.1 kHz 时通带到约 20.5 kHz
const HALF_TAPS: usize = 48;
const KAISER_BETA: f64 = 10.06;

/// 输入样本位置 `position` 处（或之后）的第一个输出样本
pub fn output_position(position: u64, rate: u32) -> u64 {
    (position * OUTPUT_RATE).div_ceil(u64::from(rate))
}

struct Filter {
    /// 约分后的输出 / 输入采样率
    up: u64,
    down: u64,
    /// 每侧抽头数；0 为直通（输入就是 48 kHz）
    half: usize,
    /// `up` 个相位，每相 `2 * half` 个抽头
    taps: Vec<f32>,
}

#[derive(Clone)]
pub struct Resampler {
    filter: Rc<Filter>,
    /// 平面立体声历史；下标 0 为 `base − half`
    history: [Vec<f32>; 2],
    /// 下一个输出样本相对 `base` 的输入时间，单位 1/up 个输入样本
    time: u64,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        let mut r = Self { filter: Rc::new(Filter::new(rate)), history: [Vec::new(), Vec::new()], time: 0 };
        r.restart(0, None);
        r
    }

    /// 从输入位置 `position` 重新开始；`before` 为紧接在它之前的另一条流的状态（无缝接续的上一首），否则按静音处理
    pub fn restart(&mut self, position: u64, before: Option<&Resampler>) {
        let Filter { up, down, half, .. } = *self.filter;
        for (channel, history) in self.history.iter_mut().enumerate() {
            history.clear();
            if let Some(from) = before.filter(|b| (b.filter.up, b.filter.down) == (up, down)) {
                history.extend_from_slice(&from.history[channel][from.history[channel].len() - half..]);
            }
            history.resize(half, 0.0);
        }
        self.time = (position * up).div_ceil(down) * down - position * up;
    }

    pub fn push(&mut self, left: &[f32], right: &[f32], out: &mut [Vec<f32>; 2]) {
        let Filter { up, down, half, ref taps } = *self.filter;
        if half == 0 {
            out[0].extend_from_slice(left);
            out[1].extend_from_slice(right);
            return;
        }
        self.history[0].extend_from_slice(left);
        self.history[1].extend_from_slice(right);
        let width = 2 * half;
        let available = self.history[0].len();
        loop {
            // 中心在 time/up 与其后一个样本之间，抽头覆盖 [index − half + 1, index + half]
            let start = (self.time / up) as usize + 1;
            if start + width > available {
                break;
            }
            let phase = (self.time % up) as usize * width;
            let taps = &taps[phase..phase + width];
            for (history, out) in self.history.iter().zip(out.iter_mut()) {
                out.push(dot(taps, &history[start..start + width]));
            }
            self.time += down;
        }
        // 丢掉用不到的历史，始终保留最近 half 个样本供 restart / flush 使用
        let consumed = ((self.time / up) as usize).min(available - half);
        for history in &mut self.history {
            history.drain(..consumed);
        }
        self.time -= consumed as u64 * up;
    }

    /// 流结束：以镜像延拓补足滤波器的前瞻，输出余下的样本（可能多出几个，由调用方按位置截断）
    pub fn flush(&mut self, out: &mut [Vec<f32>; 2]) {
        let half = self.filter.half;
        let [left, right] = [0, 1].map(|c| {
            let history = &self.history[c];
            history[history.len() - half..].iter().rev().copied().collect::<Vec<f32>>()
        });
        self.push(&left, &right, out);
    }
}

/// 按 8 路累加，便于编译器向量化
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0.0f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            sum[i] += a[i] * b[i];
        }
    }
    sum.iter().sum()
}

/// 第一类零阶修正贝塞尔函数（Kaiser 窗）
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

impl Filter {
    fn new(rate: u32) -> Self {
        let rate = u64::from(rate);
        let gcd = |mut a: u64, mut b: u64| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let g = gcd(rate, OUTPUT_RATE);
        let (up, down) = (OUTPUT_RATE / g, rate / g);
        if up == down {
            return Self { up, down, half: 0, taps: Vec::new() };
        }
        // 降采样时截止频率按输出采样率降低，抽头相应加长；取 4 的倍数使总抽头数为 8 的倍数
        let cutoff = (up as f64 / down as f64).min(1.0);
        let half = ((HALF_TAPS as f64 / cutoff).ceil() as usize).next_multiple_of(4);
        let mut taps = Vec::with_capacity(up as usize * 2 * half);
        for phase in 0..up {
            let fraction = phase as f64 / up as f64;
            let row: Vec<f64> = (0..2 * half)
                .map(|k| {
                    let x = k as f64 - (half as f64 - 1.0) - fraction;
                    let sinc = if x == 0.0 { 1.0 } else { (PI * cutoff * x).sin() / (PI * cutoff * x) };
                    let w = x / half as f64;
                    sinc * bessel_i0(KAISER_BETA * (1.0 - w * w).max(0.0).sqrt())
                })
                .collect();
            // 各相位的直流增益严格为 1
            let sum: f64 = row.iter().sum();
            taps.extend(row.iter().map(|v| (v / sum) as f32));
        }
        Self { up, down, half, taps }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, from: u64, len: usize) -> Vec<f32> {
        (from..from + len as u64).map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() as f32).collect()
    }

    #[test]
    fn keeps_tones_in_place_and_rejects_aliases() {
        for rate in [32_000u32, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
            // 从任意位置开始，输出仍落在全局网格上
            for position in [0u64, 12_345] {
                let len = rate as usize / 4;
                let mut r = Resampler::new(rate);
                r.restart(position, None);
                let mut out = [Vec::new(), Vec::new()];
                for chunk in tone(rate, 1000.0, position, len).chunks(1024) {
                    r.push(chunk, chunk, &mut out);
                }
                r.flush(&mut out);
                let first = output_position(position, rate);
                let expected = output_position(position + len as u64, rate) - first;
                assert!(out[0].len() as u64 >= expected, "{rate}: {} < {expected}", out[0].len());
                assert_eq!(out[0], out[1]);
                for (i, v) in out[0][400..expected as usize - 400].iter().enumerate() {
                    let t = (first + 400 + i as u64) as f64 / 48000.0;
                    let want = (2.0 * PI * 1000.0 * t).sin() as f32;
                    assert!((v - want).abs() < 2e-5, "{rate} at {i}: {v} vs {want}");
                }
            }
            if rate > 96_000 {
                let mut r = Resampler::new(rate);
                let mut out = [Vec::new(), Vec::new()];
                let input = tone(rate, 40_000.0, 0, rate as usize / 4);
                r.push(&input, &input, &mut out);
                assert!(out[0][400..].iter().all(|v| v.abs() < 3e-5), "{rate}: alias");
            }
        }
    }
}
