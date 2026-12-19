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
    /// 三角剖分球面加速网格（36×18，按三角形原始升序存储，与线性扫描严格等价）
    tri_cell_offsets: Vec<u32>,
    tri_cell_indices: Vec<u16>,
}

const TRI_AZ_BINS: usize = 36;
const TRI_EL_BINS: usize = 18;

#[inline]
fn build_triangle_grid(azimuths: &[f32], elevations: &[f32], triangles: &[Triangle]) -> (Vec<u32>, Vec<u16>) {
    let cell_count = TRI_AZ_BINS * TRI_EL_BINS;
    let mut cells: Vec<Vec<u16>> = vec![Vec::new(); cell_count];
    for (idx, t) in triangles.iter().enumerate() {
        let mut min_el = 90.0f32;
        let mut max_el = -90.0f32;
        let mut azs = [0.0f32; 3];
        for (j, &v) in t.vertices.iter().enumerate() {
            let el = elevations[v];
            if el < min_el { min_el = el; }
            if el > max_el { max_el = el; }
            azs[j] = azimuths[v];
        }
        let el_lo = (((min_el - 2.0 + 90.0) / 10.0).floor() as isize).clamp(0, TRI_EL_BINS as isize - 1) as usize;
        let el_hi = (((max_el + 2.0 + 90.0) / 10.0).floor() as isize).clamp(0, TRI_EL_BINS as isize - 1) as usize;
        // 靠近极点或跨 0°/360° 经线的大跨度三角形保守放入整条纬带
        let near_pole = min_el < -75.0 || max_el > 75.0;
        let mut min_az = azs[0].min(azs[1]).min(azs[2]);
        let mut max_az = azs[0].max(azs[1]).max(azs[2]);
        let wrap = max_az - min_az > 180.0;
        if near_pole {
            for e in el_lo..=el_hi {
                for a in 0..TRI_AZ_BINS {
                    cells[e * TRI_AZ_BINS + a].push(idx as u16);
                }
            }
        } else if wrap {
            // 跨 0°/360°：把 >= 180 的角减去 360 再计算连续区间
            min_az = 360.0;
            max_az = -360.0;
            for &az in &azs {
                let s = if az >= 180.0 { az - 360.0 } else { az };
                if s < min_az { min_az = s; }
                if s > max_az { max_az = s; }
            }
            let a_lo = ((min_az - 2.0) / 10.0).floor() as isize;
            let a_hi = ((max_az + 2.0) / 10.0).floor() as isize;
            for e in el_lo..=el_hi {
                for a in a_lo..=a_hi {
                    let bin = a.rem_euclid(TRI_AZ_BINS as isize) as usize;
                    cells[e * TRI_AZ_BINS + bin].push(idx as u16);
                }
            }
        } else {
            let a_lo = ((min_az - 2.0) / 10.0).floor() as isize;
            let a_hi = ((max_az + 2.0) / 10.0).floor() as isize;
            for e in el_lo..=el_hi {
                for a in a_lo..=a_hi {
                    let bin = a.rem_euclid(TRI_AZ_BINS as isize) as usize;
                    cells[e * TRI_AZ_BINS + bin].push(idx as u16);
                }
            }
        }
    }
    let mut offsets = Vec::with_capacity(cell_count + 1);
    let mut indices = Vec::new();
    offsets.push(0u32);
    for c in cells {
        indices.extend_from_slice(&c);
        offsets.push(indices.len() as u32);
    }
    (offsets, indices)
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

        let (tri_cell_offsets, tri_cell_indices) = if !triangles.is_empty() {
            build_triangle_grid(&azimuths, &elevations, &triangles)
        } else {
            (Vec::new(), Vec::new())
        };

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
            tri_cell_offsets,
            tri_cell_indices,
        })
    }

    pub fn filter_length(&self) -> usize {
        self.length
    }

    pub fn coord_count(&self) -> usize {
        self.azimuths.len()
    }

    pub fn is_nearest_neighbor(&self) -> bool {
        !self.az_linear && !self.el_linear && self.triangles.is_empty()
    }

    /// 若数据集采用最近邻查表（如 Apple BRIR 72 格点），直接返回匹配的坐标索引。
    pub fn nearest_record_index(&self, azimuth: f32, elevation: f32) -> Result<Option<usize>> {
        if !self.is_nearest_neighbor() {
            return Ok(None);
        }
        if !azimuth.is_finite() || !elevation.is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite IR query direction");
        }
        let az = wrap_azimuth(azimuth);
        let mut lo = -1000.0f32;
        let mut hi = 1000.0f32;
        for &el in &self.elevations {
            if el <= elevation { lo = lo.max(el); }
            if el >= elevation { hi = hi.min(el); }
        }
        if lo == -1000.0 { lo = hi; }
        if hi == 1000.0 { hi = lo; }
        let pick_el = if elevation - lo <= hi - elevation { lo } else { hi };
        let mut below = 361.0f32;
        let mut above = 361.0f32;
        let mut l: Option<usize> = None;
        let mut r: Option<usize> = None;
        for i in 0..self.azimuths.len() {
            if self.elevations[i] == pick_el {
                let dl = wrap_azimuth(az - self.azimuths[i]);
                let dr = wrap_azimuth(self.azimuths[i] - az);
                if dl < below { below = dl; l = Some(i); }
                if dr < above { above = dr; r = Some(i); }
            }
        }
        match (l, r) {
            (Some(l), Some(r)) => Ok(Some(if below <= above { l } else { r })),
            _ => fail(ErrorKind::Render, "apple", "Empty coordinate ring"),
        }
    }

    /// 解码指定坐标记录的双耳脉冲响应系数到调用方缓冲（零分配）。
    pub fn evaluate_record_into(&self, record: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        let len = self.length;
        let scale = self.scale;
        let sl = self.coeff_slice(record, 0);
        let sr = self.coeff_slice(record, 1);
        for j in 0..len {
            out_l[j] = scale * f32::from(sl[j]);
            out_r[j] = scale * f32::from(sr[j]);
        }
    }

    pub fn modeling_delay(&self) -> usize {
        self.modeling_delay
    }

    pub fn has_baked_delay(&self) -> bool {
        self.baked_delay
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
        let mut out_l = vec![0.0f32; self.length];
        let mut out_r = vec![0.0f32; self.length];
        let delays = self.evaluate_separate_into(azimuth, elevation, &mut out_l, &mut out_r)?;
        Ok(IrEvaluation { coefficients: [out_l, out_r], delays })
    }

    /// 零分配版本的双耳 IR 插值求值（使用球面网格加速三角剖分查询，与原线性扫描严格同序）。
    pub fn evaluate_separate_into(
        &self,
        azimuth: f32,
        elevation: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) -> Result<[f32; 2]> {
        if !azimuth.is_finite() || !elevation.is_finite() {
            return fail(ErrorKind::InvalidArgument, "apple", "Nonfinite IR query direction");
        }
        let az = wrap_azimuth(azimuth);
        let mut chosen = [0usize; 4];
        let mut weights = [0.0f32; 4];
        let eps = f64::from(f32::from_bits(0x3400_0000)); // 2^-23
        let mut is_tri = false;

        if !self.triangles.is_empty() {
            let a = f64::from(az) * PI_F64 / 180.0;
            let e = f64::from(elevation) * PI_F64 / 180.0;
            let dir = [
                (a.cos() * e.cos()) as f32,
                (a.sin() * e.cos()) as f32,
                e.sin() as f32,
            ];
            let d0 = f64::from(dir[0]);
            let d1 = f64::from(dir[1]);
            let d2 = f64::from(dir[2]);
            let try_tri = |t: &Triangle, chosen: &mut [usize; 4], weights: &mut [f32; 4]| -> Result<bool> {
                let w0 = t.inverse[0][0] * d0 + t.inverse[0][1] * d1 + t.inverse[0][2] * d2;
                if w0 <= -eps { return Ok(false); }
                let w1 = t.inverse[1][0] * d0 + t.inverse[1][1] * d1 + t.inverse[1][2] * d2;
                if w1 <= -eps { return Ok(false); }
                let w2 = t.inverse[2][0] * d0 + t.inverse[2][1] * d1 + t.inverse[2][2] * d2;
                if w2 <= -eps { return Ok(false); }
                let wf = [w0 as f32, w1 as f32, w2 as f32];
                let total = wf[0].abs() + wf[1].abs() + wf[2].abs();
                if total == 0.0 {
                    return fail(ErrorKind::Render, "apple", "Zero triangle weights");
                }
                chosen[..3].copy_from_slice(&t.vertices);
                chosen[3] = chosen[0];
                weights[0] = wf[0] / total;
                weights[1] = wf[1] / total;
                weights[2] = wf[2] / total;
                weights[3] = 0.0;
                Ok(true)
            };
            let mut found = false;
            if !self.tri_cell_offsets.is_empty() {
                let ab = ((az / 10.0).floor() as isize).rem_euclid(TRI_AZ_BINS as isize) as usize;
                let eb = (((elevation + 90.0) / 10.0).floor() as isize).clamp(0, TRI_EL_BINS as isize - 1) as usize;
                let cell = eb * TRI_AZ_BINS + ab;
                let start = self.tri_cell_offsets[cell] as usize;
                let end = self.tri_cell_offsets[cell + 1] as usize;
                for &ti in &self.tri_cell_indices[start..end] {
                    if try_tri(&self.triangles[ti as usize], &mut chosen, &mut weights)? {
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                for t in &self.triangles {
                    if try_tri(t, &mut chosen, &mut weights)? {
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                return fail(ErrorKind::Render, "apple", "Direction outside triangulation");
            }
            is_tri = true;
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

        let len = self.length;
        let scale = self.scale;
        let mut delays = [0.0f32; 2];
        for ear in 0..2usize {
            let out = if ear == 0 { &mut *out_l } else { &mut *out_r };
            let s0 = self.coeff_slice(chosen[0], ear);
            let s1 = self.coeff_slice(chosen[1], ear);
            let s2 = self.coeff_slice(chosen[2], ear);
            let w0 = weights[0] * scale;
            let w1 = weights[1] * scale;
            let w2 = weights[2] * scale;
            if is_tri {
                let delay = weights[0] * self.delay_of(chosen[0], ear)
                    + weights[1] * self.delay_of(chosen[1], ear)
                    + weights[2] * self.delay_of(chosen[2], ear);
                delays[ear] = if self.baked_delay { 0.0 } else { delay.max(0.0) };
                for j in 0..len {
                    out[j] = w0 * f32::from(s0[j]) + w1 * f32::from(s1[j]) + w2 * f32::from(s2[j]);
                }
            } else {
                let s3 = self.coeff_slice(chosen[3], ear);
                let w3 = weights[3] * scale;
                let delay = weights[0] * self.delay_of(chosen[0], ear)
                    + weights[1] * self.delay_of(chosen[1], ear)
                    + weights[2] * self.delay_of(chosen[2], ear)
                    + weights[3] * self.delay_of(chosen[3], ear);
                delays[ear] = if self.baked_delay { 0.0 } else { delay.max(0.0) };
                for j in 0..len {
                    out[j] = w0 * f32::from(s0[j])
                        + w1 * f32::from(s1[j])
                        + w2 * f32::from(s2[j])
                        + w3 * f32::from(s3[j]);
                }
            }
        }
        Ok(delays)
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
