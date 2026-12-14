//! Apple 空间音频紧凑预设包（APIR v1）加载器与双耳脉冲响应插值数据集。
//!
//! 从 `web/joc/apple/{general,movie}.appleir` 解包并校验 SHA-256，逐位无损还原
//! HRIR / BRIR / Reverb 的 `i16` 系数、延迟、三角剖分与预设参数。

use std::f64::consts::PI as PI_F64;
use std::io::Read;

use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};

use super::dsp::bake_directional_delay;
use crate::{fail, ErrorKind, Result};

const MAGIC: &[u8; 4] = b"APIR";
const VERSION: u32 = 1;
const FLAG_AZ_LINEAR: u32 = 1 << 0;
const FLAG_EL_LINEAR: u32 = 1 << 1;
const FLAG_HAS_DELAYS: u32 = 1 << 2;
const FLAG_BAKED_DELAY: u32 = 1 << 3;
const FLAG_HAS_TRIANGULATION: u32 = 1 << 4;
const FLAG_MIRROR_DEDUP: u32 = 1 << 5;

#[derive(Clone, Copy, Debug)]
pub struct ChannelOverride {
    pub label: u32,
    pub azimuth: f32,
    pub elevation: f32,
    pub gain: f32,
    pub drr_adjustment: f32,
    pub distance: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct LimiterParams {
    pub threshold_db: f32,
    pub min_fast_gain_db: f32,
    pub release_ms: f32,
    pub lookahead_ms: f32,
    pub true_peak: bool,
}

#[derive(Clone, Debug)]
pub struct PresetMetadata {
    pub decorrelate: bool,
    pub global_drr: f32,
    pub lfe_lowpass_hz: f32,
    pub normalizer_target_db: f32,
    pub normalizer_ratio: f32,
    pub limiter: LimiterParams,
    pub channels: Vec<ChannelOverride>,
}

struct Triangle {
    vertices: [usize; 3],
    inverse: [[f64; 3]; 3],
}

pub struct IrEvaluation {
    pub coefficients: [Vec<f32>; 2],
    pub delays: [f32; 2],
}

/// 紧凑内存存储的双耳脉冲响应数据集（系数以原始 `i16` + 镜像映射保存，省去约 75% 堆内存，计算逐位一致）。
pub struct AppleBinauralIrDataset {
    length: usize,
    modeling_delay: usize,
    az_linear: bool,
    el_linear: bool,
    baked_delay: bool,
    scale: f32,
    azimuths: Vec<f32>,
    elevations: Vec<f32>,
    /// 若存在左右镜像去重，bit 15 表示交换左右耳，低 15 位指向存储下标
    record_map: Option<Vec<u16>>,
    /// 每个存储记录的 `[ear0_delay, ear1_delay]`（无延迟字段时为 0）
    delays: Vec<[f32; 2]>,
    /// 每个存储记录的 `[ear0(length), ear1(length)]` 原始 `i16` 系数
    coeffs: Vec<i16>,
    triangles: Vec<Triangle>,
}

pub struct ApplePack {
    pub metadata: PresetMetadata,
    pub hrir: AppleBinauralIrDataset,
    pub brir: AppleBinauralIrDataset,
    pub reverb: AppleBinauralIrDataset,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.data.len().saturating_sub(self.pos) {
            return fail(ErrorKind::HrtfFormat, "apple", "Truncated Apple IR pack");
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return fail(ErrorKind::HrtfFormat, "apple", "Nonfinite float in Apple IR pack");
        }
        Ok(v)
    }
}

#[inline]
fn wrap_azimuth(a: f32) -> f32 {
    let r = a % 360.0;
    if r < 0.0 { r + 360.0 } else { r }
}

impl AppleBinauralIrDataset {
    fn decode(cur: &mut Cursor<'_>) -> Result<Self> {
        let flags = cur.u32()?;
        let length = cur.u32()? as usize;
        let modeling_delay = cur.u32()? as usize;
        let coord_count = cur.u32()? as usize;
        let stored_count = cur.u32()? as usize;
        let scale = cur.f32()?;

        if length == 0 || length > 65536 || coord_count == 0 || coord_count > 10000 || stored_count == 0 || stored_count > coord_count {
            return fail(ErrorKind::HrtfFormat, "apple", "Invalid IR dataset dimensions");
        }
        if modeling_delay > 65536 {
            return fail(ErrorKind::HrtfFormat, "apple", "Invalid IR modeling delay");
        }

        let az_linear = (flags & FLAG_AZ_LINEAR) != 0;
        let el_linear = (flags & FLAG_EL_LINEAR) != 0;
        let has_delays = (flags & FLAG_HAS_DELAYS) != 0;
        let baked_delay = (flags & FLAG_BAKED_DELAY) != 0;
        let has_triangulation = (flags & FLAG_HAS_TRIANGULATION) != 0;
        let mirror_dedup = (flags & FLAG_MIRROR_DEDUP) != 0;

        let mut azimuths = Vec::with_capacity(coord_count);
        for _ in 0..coord_count {
            azimuths.push(wrap_azimuth(cur.f32()?));
        }
        let mut elevations = Vec::with_capacity(coord_count);
        for _ in 0..coord_count {
            elevations.push(cur.f32()?);
        }

        let record_map = if mirror_dedup {
            let mut map = Vec::with_capacity(coord_count);
            for _ in 0..coord_count {
                let entry = cur.u16()?;
                if (entry & 0x7fff) as usize >= stored_count {
                    return fail(ErrorKind::HrtfFormat, "apple", "Invalid IR mirror map entry");
                }
                map.push(entry);
            }
            Some(map)
        } else {
            if stored_count != coord_count {
                return fail(ErrorKind::HrtfFormat, "apple", "IR stored/coord count mismatch");
            }
            None
        };

        let mut delays = vec![[0.0f32; 2]; stored_count];
        if has_delays {
            for pair in &mut delays {
                let d0 = cur.f32()?;
                let d1 = cur.f32()?;
                if !(0.0..=4800.0).contains(&d0) || !(0.0..=4800.0).contains(&d1) {
                    return fail(ErrorKind::HrtfFormat, "apple", "IR sample delay outside supported range");
                }
                *pair = [d0, d1];
            }
        }

        let total_taps = stored_count
            .checked_mul(2)
            .and_then(|v| v.checked_mul(length))
            .ok_or_else(|| crate::Error::new(ErrorKind::HrtfFormat, "apple", "IR coefficient size overflow"))?;
        let lo = cur.take(total_taps)?;
        let hi = cur.take(total_taps)?;
        let mut coeffs = Vec::with_capacity(total_taps);
        for i in 0..total_taps {
            coeffs.push(i16::from_le_bytes([lo[i], hi[i]]));
        }

        let mut triangles = Vec::new();
        if has_triangulation {
            if !az_linear || !el_linear {
                return fail(ErrorKind::HrtfFormat, "apple", "Triangulation requires linear az/el");
            }
            let tri_count = cur.u32()? as usize;
            if tri_count == 0 || tri_count != 2 * coord_count - 4 {
                return fail(ErrorKind::HrtfFormat, "apple", "Invalid triangulation count");
            }
            triangles.reserve(tri_count);
            let cross = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] {
                [
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ]
            };
            for _ in 0..tri_count {
                let mut vertices = [0usize; 3];
                let mut v = [[0.0f64; 3]; 3];
                for j in 0..3 {
                    let idx = cur.u16()? as usize;
                    if idx >= coord_count {
                        return fail(ErrorKind::HrtfFormat, "apple", "Triangle vertex out of bounds");
                    }
                    vertices[j] = idx;
                    let a = f64::from(azimuths[idx]) * PI_F64 / 180.0;
                    let e = f64::from(elevations[idx]) * PI_F64 / 180.0;
                    // 与 Apple / C++ 一致：先截断为 f32 再在 f64 下求逆
                    v[j] = [
                        f64::from((a.cos() * e.cos()) as f32),
                        f64::from((a.sin() * e.cos()) as f32),
                        f64::from(e.sin() as f32),
                    ];
                }
                let mut inv = [cross(v[1], v[2]), cross(v[2], v[0]), cross(v[0], v[1])];
                let det = v[0][0] * inv[0][0] + v[0][1] * inv[0][1] + v[0][2] * inv[0][2];
                if det.abs() < 1e-12 {
                    return fail(ErrorKind::HrtfFormat, "apple", "Degenerate triangulation triangle");
                }
                for row in &mut inv {
                    for x in row.iter_mut() {
                        *x /= det;
                    }
                }
                triangles.push(Triangle { vertices, inverse: inv });
            }
        }

        Ok(Self {
            length,
            modeling_delay,
            az_linear,
            el_linear,
            baked_delay,
            scale,
            azimuths,
            elevations,
            record_map,
            delays,
            coeffs,
            triangles,
        })
    }

    pub fn filter_length(&self) -> usize {
        self.length
    }

    pub fn modeling_delay(&self) -> usize {
        self.modeling_delay
    }

    pub fn maximum_directional_delay(&self) -> f32 {
        if self.baked_delay {
            return 0.0;
        }
        let mut m = 0.0f32;
        for pair in &self.delays {
            m = m.max(pair[0]).max(pair[1]);
        }
        m
    }

    #[inline]
    fn resolve(&self, coord_index: usize, ear: usize) -> (usize, usize) {
        if let Some(map) = &self.record_map {
            let entry = map[coord_index];
            let stored = (entry & 0x7fff) as usize;
            let mapped_ear = if (entry & 0x8000) != 0 { 1 - ear } else { ear };
            (stored, mapped_ear)
        } else {
            (coord_index, ear)
        }
    }

    #[inline]
    fn delay_of(&self, coord_index: usize, ear: usize) -> f32 {
        let (stored, mapped_ear) = self.resolve(coord_index, ear);
        self.delays[stored][mapped_ear]
    }

    #[inline]
    fn coeff_slice(&self, coord_index: usize, ear: usize) -> &[i16] {
        let (stored, mapped_ear) = self.resolve(coord_index, ear);
        let start = (stored * 2 + mapped_ear) * self.length;
        &self.coeffs[start..start + self.length]
    }

    pub fn internalized_filter(&self) -> Result<Vec<f32>> {
        let mut impulse = vec![0.0f32; self.modeling_delay + 1];
        *impulse.last_mut().unwrap() = 1.0;
        bake_directional_delay(&impulse, 0.0)
    }

    pub fn evaluate(&self, azimuth: f32, elevation: f32, hrtf_delay: bool) -> Result<[Vec<f32>; 2]> {
        let mut ev = self.evaluate_separate(azimuth, elevation)?;
        if hrtf_delay {
            for ear in 0..2 {
                ev.coefficients[ear] = bake_directional_delay(&ev.coefficients[ear], ev.delays[ear])?;
            }
        }
        Ok(ev.coefficients)
    }

    pub fn evaluate_separate(&self, azimuth: f32, elevation: f32) -> Result<IrEvaluation> {
        if !azimuth.is_finite() || !elevation.is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite IR query direction");
        }
        let az = wrap_azimuth(azimuth);
        let mut chosen = [0usize; 4];
        let mut weights = [0.0f32; 4];
        let eps = f64::from(f32::from_bits(0x3400_0000)); // 2^-23

        if !self.triangles.is_empty() {
            let a = f64::from(az) * PI_F64 / 180.0;
            let e = f64::from(elevation) * PI_F64 / 180.0;
            let dir = [
                (a.cos() * e.cos()) as f32,
                (a.sin() * e.cos()) as f32,
                e.sin() as f32,
            ];
            let mut found = false;
            for t in &self.triangles {
                let mut w = [0.0f64; 3];
                for j in 0..3 {
                    w[j] = t.inverse[j][0] * f64::from(dir[0])
                        + t.inverse[j][1] * f64::from(dir[1])
                        + t.inverse[j][2] * f64::from(dir[2]);
                }
                if w[0] <= -eps || w[1] <= -eps || w[2] <= -eps {
                    continue;
                }
                let mut total = 0.0f32;
                for j in 0..3 {
                    weights[j] = w[j] as f32;
                    total += weights[j].abs();
                }
                if total == 0.0 {
                    return fail(ErrorKind::Render, "apple", "Zero triangle weights");
                }
                chosen[..3].copy_from_slice(&t.vertices);
                for w in &mut weights[..3] {
                    *w /= total;
                }
                chosen[3] = chosen[0];
                weights[3] = 0.0;
                found = true;
                break;
            }
            if !found {
                return fail(ErrorKind::Render, "apple", "Direction outside triangulation");
            }
        } else {
            let mut lo = -1000.0f32;
            let mut hi = 1000.0f32;
            for &el in &self.elevations {
                if el <= elevation {
                    lo = lo.max(el);
                }
                if el >= elevation {
                    hi = hi.min(el);
                }
            }
            if lo == -1000.0 {
                lo = hi;
            }
            if hi == 1000.0 {
                hi = lo;
            }
            if !self.el_linear {
                let pick = if elevation - lo <= hi - elevation { lo } else { hi };
                lo = pick;
                hi = pick;
            }
            let t = if hi == lo { 0.0 } else { (elevation - lo) / (hi - lo) };
            for ring in 0..2usize {
                let e = if ring != 0 { hi } else { lo };
                let mut below = 361.0f32;
                let mut above = 361.0f32;
                let mut l: Option<usize> = None;
                let mut r: Option<usize> = None;
                for i in 0..self.azimuths.len() {
                    if self.elevations[i] == e {
                        let dl = wrap_azimuth(az - self.azimuths[i]);
                        let dr = wrap_azimuth(self.azimuths[i] - az);
                        if dl < below {
                            below = dl;
                            l = Some(i);
                        }
                        if dr < above {
                            above = dr;
                            r = Some(i);
                        }
                    }
                }
                let (mut l, mut r) = match (l, r) {
                    (Some(l), Some(r)) => (l, r),
                    _ => return fail(ErrorKind::Render, "apple", "Empty coordinate ring"),
                };
                if !self.az_linear {
                    let pick = if below <= above { l } else { r };
                    l = pick;
                    r = pick;
                    below = 0.0;
                    above = 0.0;
                }
                let a = if below + above == 0.0 { 0.0 } else { below / (below + above) };
                let rw = if ring != 0 { t } else { 1.0 - t };
                chosen[ring * 2] = l;
                chosen[ring * 2 + 1] = r;
                weights[ring * 2] = rw * (1.0 - a);
                weights[ring * 2 + 1] = rw * a;
            }
        }

        let mut coefficients = [vec![0.0f32; self.length], vec![0.0f32; self.length]];
        let mut delays = [0.0f32; 2];
        for ear in 0..2usize {
            let mut delay = 0.0f32;
            let slices = [
                self.coeff_slice(chosen[0], ear),
                self.coeff_slice(chosen[1], ear),
                self.coeff_slice(chosen[2], ear),
                self.coeff_slice(chosen[3], ear),
            ];
            for i in 0..4 {
                delay += weights[i] * self.delay_of(chosen[i], ear);
            }
            let out = &mut coefficients[ear];
            let scale = self.scale;
            for j in 0..self.length {
                let mut value = 0.0f32;
                for i in 0..4 {
                    value += weights[i] * (scale * f32::from(slices[i][j]));
                }
                out[j] = value;
            }
            delays[ear] = if self.baked_delay { 0.0 } else { delay.max(0.0) };
        }
        Ok(IrEvaluation { coefficients, delays })
    }
}

impl ApplePack {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 44 || &bytes[0..4] != MAGIC {
            return fail(ErrorKind::HrtfFormat, "apple", "Invalid Apple IR pack header");
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != VERSION {
            return fail(ErrorKind::HrtfVersion, "apple", format!("Unsupported Apple IR pack version {version}"));
        }
        let uncompressed_size = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        if uncompressed_size == 0 || uncompressed_size > 16 * 1024 * 1024 {
            return fail(ErrorKind::HrtfFormat, "apple", "Invalid Apple IR pack uncompressed size");
        }
        let expected_hash = &bytes[12..44];
        let mut raw = Vec::with_capacity(uncompressed_size);
        let mut decoder = DeflateDecoder::new(&bytes[44..]);
        decoder
            .read_to_end(&mut raw)
            .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "apple", format!("Apple IR inflate failed: {e}")))?;
        if raw.len() != uncompressed_size {
            return fail(ErrorKind::HrtfFormat, "apple", "Apple IR uncompressed size mismatch");
        }
        let actual_hash = Sha256::digest(&raw);
        if &actual_hash[..] != expected_hash {
            return fail(ErrorKind::HrtfHash, "apple", "Apple IR SHA-256 checksum mismatch");
        }

        let mut cur = Cursor::new(&raw);
        let decorrelate = cur.u8()? != 0;
        let _ = cur.take(3)?;
        let global_drr = cur.f32()?;
        let lfe_lowpass_hz = cur.f32()?;
        let normalizer_target_db = cur.f32()?;
        let normalizer_ratio = cur.f32()?;
        let limiter_threshold_db = cur.f32()?;
        let limiter_min_fast_gain_db = cur.f32()?;
        let limiter_release_ms = cur.f32()?;
        let limiter_lookahead_ms = cur.f32()?;
        let limiter_true_peak = cur.u8()? != 0;
        let channel_count = cur.u8()? as usize;
        let _ = cur.u16()?;
        if channel_count == 0 || channel_count > 16 {
            return fail(ErrorKind::HrtfFormat, "apple", "Invalid Apple IR channel count");
        }
        let mut channels = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            channels.push(ChannelOverride {
                label: cur.u32()?,
                azimuth: cur.f32()?,
                elevation: cur.f32()?,
                gain: cur.f32()?,
                drr_adjustment: cur.f32()?,
                distance: cur.f32()?,
            });
        }
        let metadata = PresetMetadata {
            decorrelate,
            global_drr,
            lfe_lowpass_hz,
            normalizer_target_db,
            normalizer_ratio,
            limiter: LimiterParams {
                threshold_db: limiter_threshold_db,
                min_fast_gain_db: limiter_min_fast_gain_db,
                release_ms: limiter_release_ms,
                lookahead_ms: limiter_lookahead_ms,
                true_peak: limiter_true_peak,
            },
            channels,
        };
        let hrir = AppleBinauralIrDataset::decode(&mut cur)?;
        let brir = AppleBinauralIrDataset::decode(&mut cur)?;
        let reverb = AppleBinauralIrDataset::decode(&mut cur)?;
        if cur.pos != raw.len() {
            return fail(ErrorKind::HrtfFormat, "apple", "Trailing bytes in Apple IR pack");
        }
        Ok(Self { metadata, hrir, brir, reverb })
    }
}
