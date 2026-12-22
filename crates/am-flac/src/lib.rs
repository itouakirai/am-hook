//! FLAC 帧编码（RFC 9639），供浏览器里把 PCM 封装进 fMP4 交给 MSE 播放：
//! `am-flac-wasm`（ALAC 无损转码）与 `spatial-wasm`（立体声空间音频）共用。
//!
//! 只求快而小：0–4 阶固定预测、分区 Rice 编码，立体声在 L/R、L/S、S/R、M/S 中取估算最小的一种，
//! 都不划算时原样写入（verbatim / constant）。帧头用可变块长（样本序号），位深与采样率从 STREAMINFO 取。

const MAX_ORDER: usize = 4;
const MAX_PARTITION_ORDER: u32 = 6;

pub struct FrameEncoder {
    channels: usize,
    bits: u32,
    /// 各声道的样本，立体声另有 M、S
    planes: Vec<Vec<i32>>,
    residual: Vec<i32>,
    best: Vec<i32>,
}

impl FrameEncoder {
    /// `bits`：每样本位数（1–32）；`channels`：1–8
    pub fn new(channels: usize, bits: u8) -> Self {
        assert!((1..=8).contains(&channels) && (1..=32).contains(&bits));
        Self {
            channels,
            bits: u32::from(bits),
            planes: vec![Vec::new(); if channels == 2 { 4 } else { channels }],
            residual: Vec::new(),
            best: Vec::new(),
        }
    }

    /// 编码一帧，写入 `out`（先清空）。`pcm` 为交错样本，右对齐；每帧 1–65535 个样本，不足 16 个只允许出现在流末尾。
    pub fn encode(&mut self, pcm: impl Iterator<Item = i32>, sample_number: u64, out: &mut Vec<u8>) -> usize {
        for plane in &mut self.planes {
            plane.clear();
        }
        let mut channel = 0;
        for value in pcm {
            self.planes[channel].push(value);
            channel = if channel + 1 == self.channels { 0 } else { channel + 1 };
        }
        let samples = self.planes[0].len();
        assert!(channel == 0 && (1..=65535).contains(&samples), "invalid FLAC block");

        // (子帧用的声道下标, 位数)；side 多一位，32 位输入的 side 放不进 i32，不做立体声去相关
        let mut layout: Vec<(usize, u32)> = (0..self.channels).map(|c| (c, self.bits)).collect();
        let mut assignment = self.channels as u8 - 1;
        if self.channels == 2 && self.bits < 32 {
            let [l, r, m, s] = &mut self.planes[..] else { unreachable!() };
            m.extend(l.iter().zip(r.iter()).map(|(&l, &r)| ((i64::from(l) + i64::from(r)) >> 1) as i32));
            s.extend(l.iter().zip(r.iter()).map(|(&l, &r)| l - r));
            let cost = [0, 1, 2, 3].map(|c| magnitude(&self.planes[c]));
            let candidates = [(1u8, 0, 1), (8, 0, 3), (9, 3, 1), (10, 2, 3)];
            let (id, a, b) = candidates.into_iter().min_by_key(|&(_, a, b)| cost[a] + cost[b]).unwrap();
            assignment = id;
            let width = |plane: usize| self.bits + u32::from(plane == 3);
            layout = vec![(a, width(a)), (b, width(b))];
        }

        out.clear();
        // 同步码 + 可变块长；块长用 16 位扩展，采样率与位深从 STREAMINFO 取
        out.extend_from_slice(&[0xff, 0xf9, 0x70, assignment << 4]);
        write_utf8(out, sample_number);
        out.extend_from_slice(&((samples - 1) as u16).to_be_bytes());
        out.push(crc8(out));
        let mut writer = BitWriter::new(out);
        for (plane, bits) in layout {
            write_subframe(&mut writer, &self.planes[plane], bits, &mut self.residual, &mut self.best);
        }
        writer.finish();
        let crc = crc16(out);
        out.extend_from_slice(&crc.to_be_bytes());
        samples
    }
}

/// 二阶差分的绝对值之和，用来比较立体声去相关的方式
fn magnitude(x: &[i32]) -> u64 {
    x.windows(3).map(|w| (i64::from(w[2]) - 2 * i64::from(w[1]) + i64::from(w[0])).unsigned_abs()).sum()
}

/// `order` 阶固定预测的残差写入 `out`；放不进 i32 时返回 false
fn predict(x: &[i32], order: usize, out: &mut Vec<i32>) -> bool {
    out.clear();
    let mut fits = true;
    let mut push = |v: i64| {
        // RFC 9639 §9.2.7.3：残差不能是 i32 的最小值
        fits &= v.unsigned_abs() <= i32::MAX as u64;
        out.push(v as i32);
    };
    let at = |w: &[i32], back: usize| i64::from(w[order - back]);
    for w in x.windows(order + 1) {
        push(match order {
            0 => at(w, 0),
            1 => at(w, 0) - at(w, 1),
            2 => at(w, 0) - 2 * at(w, 1) + at(w, 2),
            3 => at(w, 0) - 3 * at(w, 1) + 3 * at(w, 2) - at(w, 3),
            _ => at(w, 0) - 4 * at(w, 1) + 6 * at(w, 2) - 4 * at(w, 3) + at(w, 4),
        });
    }
    fits
}

fn fold(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

/// 一个分区最省的 Rice 参数与位数（按均值估计后在邻近值中取最小）
fn rice(residual: &[i32]) -> (u32, u64) {
    if residual.is_empty() {
        return (0, 0);
    }
    let n = residual.len() as u64;
    let sum: u64 = residual.iter().map(|&v| u64::from(fold(v))).sum();
    let guess = (sum / n).max(1).ilog2().min(30);
    (guess.saturating_sub(1)..=(guess + 1).min(30))
        .map(|k| (k, n * u64::from(k + 1) + residual.iter().map(|&v| u64::from(fold(v) >> k)).sum::<u64>()))
        .min_by_key(|&(_, bits)| bits)
        .unwrap()
}

/// 残差的最佳分区：(分区阶数, 各分区的 Rice 参数, 总位数)
fn partition(residual: &[i32], order: usize, samples: usize) -> (u32, Vec<u32>, u64) {
    let mut best: Option<(u32, Vec<u32>, u64)> = None;
    for p in 0..=MAX_PARTITION_ORDER {
        let size = samples >> p;
        // 各分区等长，第一个分区扣除预热样本
        if size << p != samples || size <= order {
            break;
        }
        let mut parameters = Vec::with_capacity(1 << p);
        let mut bits = 6u64;
        let mut at = 0;
        for i in 0..1usize << p {
            let len = if i == 0 { size - order } else { size };
            let (k, cost) = rice(&residual[at..at + len]);
            parameters.push(k);
            bits += cost;
            at += len;
        }
        // 参数超过 14 时整帧改用 5 位参数（15 与 31 是转义码）
        bits += (parameters.len() as u64) * if parameters.iter().any(|&k| k > 14) { 5 } else { 4 };
        if best.as_ref().is_none_or(|b| bits < b.2) {
            best = Some((p, parameters, bits));
        }
    }
    best.unwrap_or((0, Vec::new(), u64::MAX))
}

fn write_subframe(w: &mut BitWriter, x: &[i32], bits: u32, residual: &mut Vec<i32>, best: &mut Vec<i32>) {
    if x.iter().all(|&v| v == x[0]) {
        w.write(0x00, 8);
        w.write_signed(x[0], bits);
        return;
    }
    // 阶数按残差绝对值之和选，再对选中的一阶算分区
    let mut chosen: Option<(usize, u64)> = None;
    for order in 0..=MAX_ORDER.min(x.len() - 1) {
        if !predict(x, order, residual) {
            continue;
        }
        let sum: u64 = residual.iter().map(|v| u64::from(v.unsigned_abs())).sum();
        if chosen.is_none_or(|(_, s)| sum < s) {
            chosen = Some((order, sum));
            std::mem::swap(residual, best);
        }
    }
    if let Some((order, _)) = chosen {
        let (p, parameters, cost) = partition(best, order, x.len());
        if cost.saturating_add(order as u64 * u64::from(bits)) < x.len() as u64 * u64::from(bits) {
            w.write(0x10 | (order as u32) << 1, 8);
            for &v in &x[..order] {
                w.write_signed(v, bits);
            }
            let width = if parameters.iter().any(|&k| k > 14) { 5 } else { 4 };
            w.write(width - 4, 2);
            w.write(p, 4);
            let mut at = 0;
            for (i, &k) in parameters.iter().enumerate() {
                let len = (x.len() >> p) - if i == 0 { order } else { 0 };
                w.write(k, width);
                for &v in &best[at..at + len] {
                    w.write_rice(fold(v), k);
                }
                at += len;
            }
            return;
        }
    }
    w.write(0x02, 8);
    for &v in x {
        w.write_signed(v, bits);
    }
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    held: u64,
    used: u32,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self { out, held: 0, used: 0 }
    }

    /// 写入 `value` 的低 `bits` 位（0–32），高位须为零
    #[inline]
    fn write(&mut self, value: u32, bits: u32) {
        debug_assert!(bits == 32 || value >> bits == 0);
        self.held = (self.held << bits) | u64::from(value);
        self.used += bits;
        if self.used >= 32 {
            self.used -= 32;
            self.out.extend_from_slice(&((self.held >> self.used) as u32).to_be_bytes());
        }
    }

    #[inline]
    fn write_signed(&mut self, value: i32, bits: u32) {
        self.write(value as u32 & (u32::MAX >> (32 - bits)), bits);
    }

    #[inline]
    fn write_rice(&mut self, value: u32, k: u32) {
        let mut zeros = value >> k;
        while zeros >= 32 {
            self.write(0, 32);
            zeros -= 32;
        }
        self.write(0, zeros);
        self.write(1, 1);
        self.write(value & ((1u32 << k) - 1), k);
    }

    fn finish(self) {
        let bytes = self.used.div_ceil(8);
        let value = (self.held << (32 - self.used)) as u32;
        self.out.extend_from_slice(&value.to_be_bytes()[..bytes as usize]);
    }
}

/// 帧头里的样本序号（扩展到 36 位的 UTF-8 编码）
fn write_utf8(out: &mut Vec<u8>, n: u64) {
    if n < 0x80 {
        out.push(n as u8);
        return;
    }
    let mut extra = 1;
    while extra < 6 && n >> (6 * extra + 6 - extra) != 0 {
        extra += 1;
    }
    out.push(((0xff00u32 >> (extra + 1)) as u8) | (n >> (6 * extra)) as u8);
    for i in (0..extra).rev() {
        out.push(0x80 | ((n >> (6 * i)) & 0x3f) as u8);
    }
}

const fn crc8_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const fn crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

pub fn crc8(bytes: &[u8]) -> u8 {
    const TABLE: [u8; 256] = crc8_table();
    bytes.iter().fold(0, |crc, &b| TABLE[usize::from(crc ^ b)])
}

pub fn crc16(bytes: &[u8]) -> u16 {
    const TABLE: [u16; 256] = crc16_table();
    bytes.iter().fold(0, |crc, &b| (crc << 8) ^ TABLE[usize::from((crc >> 8) as u8 ^ b)])
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BitReader<'a>(&'a [u8], usize);
    impl BitReader<'_> {
        fn read(&mut self, bits: u32) -> u64 {
            (0..bits).fold(0, |v, _| {
                let bit = self.0[self.1 / 8] >> (7 - self.1 % 8) & 1;
                self.1 += 1;
                v << 1 | u64::from(bit)
            })
        }
        fn signed(&mut self, bits: u32) -> i64 {
            let v = self.read(bits);
            (v << (64 - bits)) as i64 >> (64 - bits)
        }
    }

    /// 按规范独立解码一帧（只覆盖编码器会写出的子帧类型）
    fn decode(frame: &[u8], channels: usize, bits: u32) -> (u64, Vec<i32>) {
        assert_eq!(&frame[..3], [0xff, 0xf9, 0x70]);
        assert_eq!(crc16(frame), 0);
        let extra = if frame[4] < 0x80 { 0 } else { frame[4].leading_ones() as usize - 1 };
        let number = frame[5..5 + extra].iter().fold(
            u64::from(frame[4] & (0xffu16 >> if extra == 0 { 1 } else { extra + 2 }) as u8),
            |n, &b| n << 6 | u64::from(b & 0x3f),
        );
        let at = 5 + extra;
        assert_eq!(crc8(&frame[..at + 3]), 0);
        let samples = usize::from(u16::from_be_bytes([frame[at], frame[at + 1]])) + 1;
        let assignment = frame[3] >> 4;
        let mut r = BitReader(frame, (at + 3) * 8);
        let mut planes = Vec::new();
        for c in 0..channels {
            let side = matches!((assignment, c), (8, 1) | (9, 0) | (10, 1));
            let bits = bits + u32::from(side);
            let kind = r.read(8) >> 1;
            let mut x: Vec<i64> = Vec::new();
            match kind {
                0 => x = vec![r.signed(bits); samples],
                1 => x.extend((0..samples).map(|_| r.signed(bits))),
                8..=12 => {
                    let order = kind as usize - 8;
                    x.extend((0..order).map(|_| r.signed(bits)));
                    let width = 4 + r.read(2) as u32;
                    let p = r.read(4) as usize;
                    for i in 0..1usize << p {
                        let k = r.read(width) as u32;
                        assert_ne!(k, (1 << width) - 1, "escape code");
                        for _ in 0..(samples >> p) - if i == 0 { order } else { 0 } {
                            let mut q = 0;
                            while r.read(1) == 0 {
                                q += 1;
                            }
                            let v = q << k | r.read(k);
                            let e = (v >> 1) as i64 ^ -((v & 1) as i64);
                            let b = |i: usize| x[x.len() - i];
                            let y = match order {
                                0 => 0,
                                1 => b(1),
                                2 => 2 * b(1) - b(2),
                                3 => 3 * b(1) - 3 * b(2) + b(3),
                                _ => 4 * b(1) - 6 * b(2) + 4 * b(3) - b(4),
                            };
                            x.push(e + y);
                        }
                    }
                }
                other => panic!("unexpected subframe type {other}"),
            }
            planes.push(x);
        }
        assert_eq!(r.1.div_ceil(8), frame.len() - 2);
        for i in 0..samples {
            let (a, b) = (planes[0][i], planes.get(1).map_or(0, |p| p[i]));
            match assignment {
                8 => planes[1][i] = a - b,
                9 => planes[0][i] = a + b,
                10 => {
                    let mid = a << 1 | (b & 1);
                    planes[0][i] = (mid + b) >> 1;
                    planes[1][i] = (mid - b) >> 1;
                }
                other => assert_eq!(usize::from(other), channels - 1),
            }
        }
        (number, (0..samples * channels).map(|i| i32::try_from(planes[i % channels][i / channels]).unwrap()).collect())
    }

    #[test]
    fn every_signal_survives_a_round_trip() {
        let mut seed = 7u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as i32
        };
        for channels in [1usize, 2, 6] {
            for bits in [8u8, 16, 20, 24, 32] {
                let shift = 32 - u32::from(bits);
                let (min, max) = (i32::MIN >> shift, i32::MAX >> shift);
                for samples in [1usize, 2, 4, 5, 13, 16, 576, 4096, 4608] {
                    let n = samples * channels;
                    let tone = |i: usize, f: f64| ((i / channels) as f64 * f + (i % channels) as f64).sin();
                    let signals: [Vec<i32>; 7] = [
                        vec![0; n],
                        vec![min; n],
                        (0..n).map(|_| noise() >> shift).collect(),
                        (0..n).map(|i| if i / channels % 2 == 0 { min } else { max }).collect(),
                        // 左右反相满幅：side 用满多出的一位
                        (0..n).map(|i| if i % channels == 0 { min } else { max }).collect(),
                        (0..n).map(|i| (tone(i, 0.05) * f64::from(max) * 0.7) as i32).collect(),
                        (0..n).map(|i| (tone(i, 0.01) * f64::from(max) * 0.01) as i32 + (noise() >> shift) / 4096).collect(),
                    ];
                    for (which, pcm) in signals.iter().enumerate() {
                        let mut out = vec![1, 2, 3];
                        let number = [0, 0x7f, 0x80, 0x7ff, 0x800, 0xffff, 0x1_0000, 0xf_ffff_ffff][(which + samples) % 8];
                        let written = FrameEncoder::new(channels, bits).encode(pcm.iter().copied(), number, &mut out);
                        assert_eq!(written, samples);
                        assert_eq!(decode(&out, channels, u32::from(bits)), (number, pcm.clone()), "signal {which}, {channels} ch, {bits} bit, {samples}");
                        // side 比原声道多 1 位
                        assert!(out.len() <= (n * usize::from(bits) + samples).div_ceil(8) + 32, "expanded: {}", out.len());
                    }
                }
            }
        }
    }
}
