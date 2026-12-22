//! 分段时间线：任意顺序渲染，拼起来都首尾相接，且与从头连续渲染一致。

use std::collections::BTreeMap;

use spatial_wasm::engine::Engine;
use spatial_wasm::source::Source;

const PACKET: usize = 4096;

fn root(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn engine(preset: usize) -> Engine {
    let pack = root(["web/joc/apple/general.appleir", "web/joc/apple/movie.appleir"][preset]);
    Engine::new(&pack, &root("web/spatial/scotty.bin"), preset).unwrap()
}

fn alac(rate: u32) -> Source {
    let mut cookie = vec![0, 0, 0x10, 0, 0, 16, 40, 10, 14, 2, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0];
    cookie.extend_from_slice(&rate.to_be_bytes());
    Source::alac(&cookie).unwrap()
}

/// 位置 `at` 处的测试信号：左右不同的音与固定种子的噪声
fn sample(rate: u32, at: u64) -> [i16; 2] {
    let t = at as f64 / f64::from(rate);
    let noise = |k: u64| ((at ^ k).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as f64 / f64::from(1 << 24) - 0.5;
    let common = 0.2 * (t * 1382.0).sin() + 0.1 * (t * 345.0).sin();
    [common + 0.1 * (t * 2764.0).sin() + 0.02 * noise(1), common + 0.08 * (t * 4000.0).sin() + 0.02 * noise(2)]
        .map(|v| (v * 32767.0) as i16)
}

/// 不压缩的 ALAC 包
fn packet(rate: u32, start: u64, samples: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |v: u32, n: u32| bits.extend((0..n).rev().map(|i| v >> i & 1 != 0));
    put(1, 3);
    put(0, 16);
    put(1, 1);
    put(0, 2);
    put(1, 1);
    put(samples as u32, 32);
    for i in 0..samples as u64 {
        for v in sample(rate, start + i) {
            put(u32::from(v as u16), 16);
        }
    }
    put(7, 3);
    bits.chunks(8).map(|b| b.iter().enumerate().fold(0, |v, (i, &b)| v | u8::from(b) << (7 - i))).collect()
}

/// 渲染 `bounds` 的第 `i` 段，返回 (起点, 样本)
fn segment(e: &mut Engine, id: u32, rate: u32, bounds: &[u64], i: usize) -> (i64, Vec<[i32; 2]>) {
    let (start, end) = (bounds[i], bounds[i + 1]);
    let from = e.begin(id, start).unwrap();
    let mut at = start;
    while at < end {
        let n = PACKET.min((end - at) as usize);
        assert_eq!(e.push(&packet(rate, at, n)).unwrap(), n);
        at += n as u64;
    }
    e.end(i + 2 == bounds.len()).unwrap();
    let mut pcm = Vec::new();
    for frame in e.frames() {
        assert!(frame.samples >= 16, "tiny FLAC block {}", frame.samples);
        let decoded = flac::decode(&frame.bytes, (from + pcm.len() as i64) as u64);
        assert_eq!(decoded.len(), frame.samples);
        pcm.extend(decoded);
    }
    (from, pcm)
}

fn snr(reference: &[[i32; 2]], got: &[[i32; 2]]) -> f64 {
    let (mut signal, mut error) = (0f64, 1e-9);
    for (a, b) in reference.iter().flatten().zip(got.iter().flatten()) {
        signal += f64::from(*a).powi(2);
        error += f64::from(a - b).powi(2);
    }
    10.0 * (signal / error).log10()
}

fn tiles(preset: usize, rate: u32) {
    // 每段约 1.5 秒，边界不在 48 kHz 网格上；末段很短
    let step = u64::from(rate) * 3 / 2 / PACKET as u64 * PACKET as u64;
    let mut bounds: Vec<u64> = (0..=6).map(|i| i * step).collect();
    bounds.push(6 * step + 1013);
    let count = bounds.len() - 1;
    let total = (bounds[count] * 48_000).div_ceil(u64::from(rate)) as i64;

    let mut e = engine(preset);
    let id = e.open(alac(rate), 0, None);
    let mut length = 0;
    for i in 0..count {
        let (from, pcm) = segment(&mut e, id, rate, &bounds, i);
        assert_eq!(from, length, "continuous rendering must be gapless");
        length += pcm.len() as i64;
    }
    assert_eq!(length, total);

    let mut seed = 5u32 + rate;
    for round in 0..3 {
        let mut e = engine(preset);
        let id = e.open(alac(rate), 0, None);
        // 模拟 SourceBuffer：后写入的分段覆盖先前的同一段
        let mut buffered: BTreeMap<usize, (i64, usize)> = BTreeMap::new();
        while buffered.len() < count {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let from = (seed >> 16) as usize % count;
            let run = 1 + (seed >> 8) as usize % 3;
            for i in from..count.min(from + run) {
                let (from, pcm) = segment(&mut e, id, rate, &bounds, i);
                buffered.insert(i, (from, pcm.len()));
            }
        }
        let mut at = 0;
        for (i, (from, len)) in &buffered {
            assert_eq!(*from, at, "preset {preset}, {rate} Hz, round {round}, segment {i}");
            at += *len as i64;
        }
        assert_eq!(at, total);
    }
}

#[test]
fn any_order_of_segments_tiles_the_timeline_44100() {
    tiles(0, 44_100);
}

#[test]
fn any_order_of_segments_tiles_the_timeline_48000_movie() {
    tiles(1, 48_000);
}

#[test]
fn any_order_of_segments_tiles_the_timeline_96000() {
    tiles(0, 96_000);
}

#[test]
fn resuming_from_a_checkpoint_matches_continuous_rendering() {
    let rate = 44_100;
    let bounds: Vec<u64> = (0..=4).map(|i| i * 16 * PACKET as u64).collect();
    let mut e = engine(0);
    let id = e.open(alac(rate), 0, None);
    let continuous: Vec<_> = (0..4).map(|i| segment(&mut e, id, rate, &bounds, i)).collect();
    // 中间插入别的曲目，再重新渲染第 2 段
    let other = e.open(alac(48_000), 0, None);
    segment(&mut e, other, 48_000, &bounds, 0);
    let again = segment(&mut e, id, rate, &bounds, 2);
    assert_eq!(again.0, continuous[2].0);
    let quality = snr(&continuous[2].1, &again.1);
    println!("resumed: {quality:.1} dB");
    assert!(quality > 45.0, "resumed segment differs: {quality:.1} dB");
}

#[test]
fn next_track_continues_the_previous_one() {
    // 同一段连续的声音切成两首歌：接缝处应与不切开时接近
    let rate = 44_100;
    let cut = 24 * PACKET as u64;
    let mut e = engine(0);
    let whole = e.open(alac(rate), 0, None);
    let reference = segment(&mut e, whole, rate, &[0, 2 * cut], 0).1;
    let mut e = engine(0);
    let first = e.open(alac(rate), 0, None);
    let second = e.open(alac(rate), 0, Some(first));
    let mut joined = segment(&mut e, first, rate, &[0, cut], 0).1;
    let seam = joined.len();
    e.close(first);
    assert_eq!(e.begin(second, 0).unwrap(), 0);
    for i in 0..24 {
        e.push(&packet(rate, cut + i * PACKET as u64, PACKET)).unwrap();
    }
    e.end(true).unwrap();
    for frame in e.frames() {
        joined.extend(flac::decode(&frame.bytes, (joined.len() - seam) as u64));
    }
    let quality = |from: usize, to: usize| snr(&reference[from..to], &joined[from..to]);
    let (before, after) = (quality(seam - 4800, seam), quality(seam, seam + 4800));
    println!("seam: {before:.1} dB before, {after:.1} dB after");
    assert!(before > 15.0 && after > 30.0, "seam: {before:.1} dB before, {after:.1} dB after");
}

#[test]
fn encoder_priming_is_trimmed() {
    // 裁掉开头 2112 个样本，与从那里开始的歌一致；各段照样首尾相接
    let rate = 44_100;
    let skip = 2112;
    let bounds: Vec<u64> = (0..=3).map(|i| i * 16 * PACKET as u64).collect();
    let mut e = engine(0);
    let id = e.open(alac(rate), skip, None);
    let mut trimmed = Vec::new();
    for i in 0..3 {
        let (from, pcm) = segment(&mut e, id, rate, &bounds, i);
        assert_eq!(from, trimmed.len() as i64);
        trimmed.extend(pcm);
    }
    assert_eq!(trimmed.len() as u64, ((bounds[3] - skip) * 48_000).div_ceil(u64::from(rate)));
    let mut e = engine(0);
    let id = e.open(alac(rate), 0, None);
    assert_eq!(e.begin(id, 0).unwrap(), 0);
    let mut at = skip;
    while at < bounds[3] {
        let n = PACKET.min((bounds[3] - at) as usize);
        e.push(&packet(rate, at, n)).unwrap();
        at += n as u64;
    }
    e.end(true).unwrap();
    let mut plain = Vec::new();
    for frame in e.frames() {
        plain.extend(flac::decode(&frame.bytes, plain.len() as u64));
    }
    assert!(snr(&plain, &trimmed) > 100.0);
}

#[test]
fn bad_input_is_an_error_not_a_panic() {
    let mut e = engine(0);
    assert!(e.begin(9, 0).is_err());
    assert!(e.push(&[1, 2, 3]).is_err());
    let id = e.open(alac(44_100), 0, None);
    e.begin(id, 0).unwrap();
    assert!(e.push(&[0xff; 7]).is_err());
    assert!(e.end(false).is_err(), "a failed segment must be restarted");
    assert_eq!(e.begin(id, 0).unwrap(), 0);
    assert!(Source::alac(&[0; 24]).is_err());
    assert!(Source::aac(&[]).is_err());
    // HE-AAC（SBR）不支持，由播放器改走原来的方式
    assert!(Source::aac(&[0x2b, 0x92, 0x08, 0x00]).is_err());
}

/// 独立的解码，只覆盖 am-flac 写出的帧
mod flac {
    pub fn decode(frame: &[u8], number: u64) -> Vec<[i32; 2]> {
        let extra = if frame[4] < 0x80 { 0 } else { frame[4].leading_ones() as usize - 1 };
        let lead = if extra == 0 { u64::from(frame[4]) } else { u64::from(frame[4]) & ((1 << (6 - extra)) - 1) };
        assert_eq!(frame[5..5 + extra].iter().fold(lead, |n, &b| n << 6 | u64::from(b & 0x3f)), number, "FLAC sample number");
        let at = 5 + extra;
        let samples = usize::from(u16::from_be_bytes([frame[at], frame[at + 1]])) + 1;
        let mode = frame[3] >> 4;
        let mut pos = (at + 3) * 8;
        let mut read = |n: u32| {
            (0..n).fold(0u64, |v, _| {
                pos += 1;
                v << 1 | u64::from(frame[(pos - 1) / 8] >> (7 - (pos - 1) % 8) & 1)
            })
        };
        let sign = |v: u64, n: u32| (v << (64 - n)) as i64 >> (64 - n);
        let mut planes: Vec<Vec<i64>> = Vec::new();
        for c in 0..2 {
            let bits = 24 + u32::from(matches!((mode, c), (8, 1) | (9, 0) | (10, 1)));
            let kind = read(8) >> 1;
            let mut x = Vec::new();
            match kind {
                0 => x = vec![sign(read(bits), bits); samples],
                1 => x.extend((0..samples).map(|_| sign(read(bits), bits))),
                _ => {
                    let order = kind as usize - 8;
                    x.extend((0..order).map(|_| sign(read(bits), bits)));
                    let width = 4 + read(2) as u32;
                    let p = read(4);
                    for i in 0..1usize << p {
                        let k = read(width) as u32;
                        for _ in 0..(samples >> p) - if i == 0 { order } else { 0 } {
                            let mut q = 0;
                            while read(1) == 0 {
                                q += 1;
                            }
                            let v = q << k | read(k);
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
            }
            planes.push(x);
        }
        (0..samples)
            .map(|i| {
                let (a, b) = (planes[0][i], planes[1][i]);
                let (l, r) = match mode {
                    8 => (a, a - b),
                    9 => (a + b, b),
                    10 => (((a << 1 | (b & 1)) + b) >> 1, ((a << 1 | (b & 1)) - b) >> 1),
                    _ => (a, b),
                };
                [l as i32, r as i32]
            })
            .collect()
    }
}
