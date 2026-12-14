//! Apple 空间声像平移器（点声源平移、尺寸虚拟源网格平移、房间布局与 7.1.4 扬声器映射）。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/panning/` 与 `audio/atmos/apple_atmos_layout.hpp`。

#![allow(clippy::approx_constant)]

use crate::{fail, ErrorKind, Result};

pub type Position = [f32; 3];
pub type SpeakerMask = u64;
pub type Row = Vec<usize>;
pub type Layer = Vec<Row>;

pub const MAX_PANNER_SPEAKERS: usize = 35;
pub const MINIMUM_SIZE: f32 = 0.000_025;
pub const SIZE_STEPS: usize = 20;
pub const SIZE_STEP: f32 = 0.036_842_104;

/// AudioCodecs 原生 35 扬声器房间坐标（Q15 定点，第 4 项为依赖的后置/替代扬声器下标，35 表示无依赖）。
pub const NATIVE_SPEAKER_POSITIONS: [[i32; 4]; 35] = [
    [0, 0, 0, 35],
    [32767, 0, 0, 35],
    [16384, 0, 0, 35],
    [-1, -1, -1, 35],
    [0, 16384, 0, 6],
    [32767, 16384, 0, 7],
    [0, 32767, 0, 35],
    [32767, 32767, 0, 35],
    [16384, 32767, 0, 35],
    [5285, 0, 0, 23],
    [27483, 0, 0, 24],
    [0, 5285, 0, 35],
    [32767, 5285, 0, 35],
    [7928, 0, 32767, 35],
    [24840, 0, 32767, 35],
    [7928, 7928, 32767, 35],
    [24840, 7928, 32767, 35],
    [7928, 16384, 32767, 35],
    [24840, 16384, 32767, 35],
    [7928, 24840, 32767, 35],
    [24840, 24840, 32767, 35],
    [7928, 32767, 32767, 35],
    [24840, 32767, 32767, 35],
    [11099, 0, 0, 35],
    [21669, 0, 0, 35],
    [0, 11099, 0, 35],
    [32767, 11099, 0, 35],
    [0, 21669, 0, 35],
    [32767, 21669, 0, 35],
    [0, 27483, 0, 27],
    [32767, 27483, 0, 28],
    [5285, 32767, 0, 35],
    [27483, 32767, 0, 35],
    [11099, 32767, 0, 31],
    [21669, 32767, 0, 32],
];

/// Atmos 7.1.4 压缩布局位图（对应 12 声道：L, R, C, LFE, Ls, Rs, Rls, Rrs, Ltf, Rtf, Ltr, Rtr）。
pub const ATMOS_714_CONFIGURATION: u32 = 2591;

/// 7.1.4 扬声器通道标签（供 HeadphoneSpatialRenderer 查表）。
pub const ATMOS_714_LABELS: [u32; 12] = [1, 2, 3, 4, 5, 6, 33, 34, 13, 15, 52, 54];

pub fn expand_speaker_configuration(packed: u32) -> SpeakerMask {
    const GROUPS: [SpeakerMask; 18] = [
        0x3, 0x4, 0x8, 0x30, 0xc0, 0x100, 0x600, 0x1800, 0x6000, 0x18000, 0x60000, 0x180000,
        0x600000, 0x1800000, 0x6000000, 0x18000000, 0x60000000, 0x80000000,
    ];
    let mut result = 0u64;
    for (bit, &group) in GROUPS.iter().enumerate() {
        if (packed & (1u32 << bit)) != 0 {
            result |= group;
        }
    }
    result
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutTrim {
    pub layout: usize,
    pub automatic_db: f32,
}

pub fn trim_for_speakers(speakers: SpeakerMask) -> LayoutTrim {
    let present = |id: u32| -> u32 { ((speakers >> id) & 1) as u32 };
    let mut heights = 0u32;
    for id in [13, 15, 17, 19, 21] {
        heights += 2 * present(id);
    }
    let mut surrounds = 0u32;
    for id in [11, 25, 4, 27, 29, 6, 31, 33] {
        surrounds += 2 * present(id);
    }
    surrounds += present(8);
    let h = if heights == 0 { 0 } else if heights == 2 { 1 } else { 2 };
    let s = if surrounds == 0 { 0 } else if (surrounds & !1u32) == 2 { 1 } else { 2 };
    let attenuation = 4.5f32 - 0.375f32 * (heights.min(4) as f32) - 0.75f32 * (surrounds.min(4) as f32);
    LayoutTrim { layout: (3 * h + s) as usize, automatic_db: -attenuation.max(0.0) }
}

#[inline]
pub fn frexp_f32(x: f32) -> (f32, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    let bits = x.to_bits();
    let sign = bits & 0x8000_0000;
    let exp = ((bits >> 23) & 0xff) as i32;
    if exp == 0 {
        let scaled = x * (1u32 << 25) as f32;
        let (m, e) = frexp_f32(scaled);
        return (m, e - 25);
    }
    let mant = (bits & 0x007f_ffff) | 0x3f00_0000 | sign;
    (f32::from_bits(mant), exp - 126)
}

#[inline]
pub fn ldexp_f32(x: f32, exp: i32) -> f32 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let e = exp.clamp(-300, 300);
    let scale = f64::from_bits(((e + 1023) as u64) << 52);
    (f64::from(x) * scale) as f32
}

#[inline]
fn pair(fraction: f32) -> [f32; 2] {
    const QUARTER_PI: f32 = 0.7853982;
    let value = if fraction > 0.5 { 1.0 - fraction } else { fraction };
    let angle = ((value * QUARTER_PI) * 0.5) * 4.0;
    let s = angle.sin();
    let c = angle.cos();
    if fraction > 0.5 { [s, c] } else { [c, s] }
}

pub struct PointPanner {
    speakers: Vec<Position>,
    floor: Layer,
    ceiling: Layer,
    dimensions: u32,
}

impl PointPanner {
    pub fn new(
        speakers: Vec<Position>,
        floor: Layer,
        ceiling: Layer,
        dimensions: u32,
    ) -> Result<Self> {
        if speakers.is_empty() || speakers.len() > MAX_PANNER_SPEAKERS || !(1..=3).contains(&dimensions) {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid Apple point panner layout");
        }
        let p = Self { speakers, floor, ceiling, dimensions };
        p.validate(&p.floor)?;
        if p.dimensions == 3 {
            p.validate(&p.ceiling)?;
        }
        Ok(p)
    }

    pub fn dimensions(&self) -> u32 {
        self.dimensions
    }

    pub fn speakers(&self) -> usize {
        self.speakers.len()
    }

    fn validate(&self, layer: &Layer) -> Result<()> {
        if layer.is_empty() {
            return fail(ErrorKind::InvalidArgument, "oar", "Empty panner layer");
        }
        let mut seen = vec![false; self.speakers.len()];
        let mut prev_y = f32::NEG_INFINITY;
        for row in layer {
            if row.is_empty() {
                return fail(ErrorKind::InvalidArgument, "oar", "Empty panner row");
            }
            let mut prev_x = f32::NEG_INFINITY;
            let mut y = 0.0f32;
            for (i, &index) in row.iter().enumerate() {
                if index >= self.speakers.len() || seen[index] {
                    return fail(ErrorKind::InvalidArgument, "oar", "Invalid panner speaker index");
                }
                seen[index] = true;
                let p = self.speakers[index];
                if p.iter().any(|v| !v.is_finite()) {
                    return fail(ErrorKind::InvalidArgument, "oar", "Nonfinite speaker coordinate");
                }
                if p[0] <= prev_x {
                    return fail(ErrorKind::InvalidArgument, "oar", "Panner row must increase in x");
                }
                if i != 0 && p[1] != y {
                    return fail(ErrorKind::InvalidArgument, "oar", "Inconsistent panner row y");
                }
                prev_x = p[0];
                y = p[1];
            }
            if y <= prev_y {
                return fail(ErrorKind::InvalidArgument, "oar", "Panner rows must increase in y");
            }
            prev_y = y;
        }
        Ok(())
    }

    fn along(&self, layer: &Layer, x: f32) -> Vec<f32> {
        let mut out = vec![0.0f32; self.speakers.len()];
        for row in layer {
            let first = *row.first().unwrap();
            let last = *row.last().unwrap();
            if x <= self.speakers[first][0] {
                out[first] = 1.0;
            } else if x >= self.speakers[last][0] {
                out[last] = 1.0;
            } else {
                for i in 1..row.len() {
                    if x <= self.speakers[row[i]][0] {
                        let left = self.speakers[row[i - 1]][0];
                        let right = self.speakers[row[i]][0];
                        let p = pair((x - left) / (right - left));
                        out[row[i - 1]] = p[0];
                        out[row[i]] = p[1];
                        break;
                    }
                }
            }
        }
        out
    }

    fn between(&self, layer: &Layer, y: f32) -> Vec<f32> {
        let mut out = vec![0.0f32; self.speakers.len()];
        let fill = |out: &mut [f32], row: &Row, gain: f32| {
            for &i in row {
                out[i] = gain;
            }
        };
        if y <= self.speakers[layer.first().unwrap()[0]][1] {
            fill(&mut out, layer.first().unwrap(), 1.0);
        } else if y > self.speakers[layer.last().unwrap()[0]][1] {
            fill(&mut out, layer.last().unwrap(), 1.0);
        } else {
            for i in 1..layer.len() {
                if y <= self.speakers[layer[i][0]][1] {
                    let front = self.speakers[layer[i - 1][0]][1];
                    let back = self.speakers[layer[i][0]][1];
                    let p = pair((y - front) / (back - front));
                    fill(&mut out, &layer[i - 1], p[0]);
                    fill(&mut out, &layer[i], p[1]);
                    break;
                }
            }
        }
        out
    }

    fn layer_gains(&self, layer: &Layer, x: f32, y: f32) -> Vec<f32> {
        let mut along = self.along(layer, x);
        if self.dimensions < 2 {
            return along;
        }
        let between = self.between(layer, y);
        for i in 0..along.len() {
            along[i] *= between[i];
        }
        along
    }

    pub fn gains(&self, position: Position, floor_y: f32, ceiling_y: f32) -> Result<Vec<f32>> {
        if position.iter().any(|v| !v.is_finite()) || !floor_y.is_finite() || !ceiling_y.is_finite() {
            return fail(ErrorKind::InvalidArgument, "oar", "Nonfinite object position");
        }
        let mut gains = self.layer_gains(&self.floor, position[0], floor_y);
        if self.dimensions != 3 {
            return Ok(gains);
        }
        let upper = self.layer_gains(&self.ceiling, position[0], ceiling_y);
        let weights = if position[2] <= 0.0 {
            [1.0f32, 0.0]
        } else if (position[2] * 32768.0).floor() >= 32767.0 {
            [0.0, 1.0]
        } else {
            pair(position[2])
        };
        for i in 0..gains.len() {
            // 与 C++ 保持分离乘加顺序，避免 FMA 收缩差异
            let low = gains[i] * weights[0];
            let high = upper[i] * weights[1];
            gains[i] = low + high;
        }
        Ok(gains)
    }

    pub fn axis_gains(&self, axis: usize, coordinate: f32) -> Result<Vec<f32>> {
        if axis > 2 || !coordinate.is_finite() {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid panner axis");
        }
        if axis == 2 {
            let p = if coordinate <= 0.0 {
                [1.0f32, 0.0]
            } else if coordinate >= 0.9999695 {
                [0.0, 1.0]
            } else {
                let angle = (coordinate * 0.3926991) * 4.0;
                [angle.cos(), angle.sin()]
            };
            let mut gains = vec![0.0f32; self.speakers.len()];
            for i in 0..gains.len() {
                gains[i] = p[usize::from(self.speakers[i][2] >= 0.5)];
            }
            return Ok(gains);
        }
        let mut gains = if axis == 0 {
            self.along(&self.floor, coordinate)
        } else {
            self.between(&self.floor, coordinate)
        };
        if self.dimensions == 3 {
            let upper = if axis == 0 {
                self.along(&self.ceiling, coordinate)
            } else {
                self.between(&self.ceiling, coordinate)
            };
            for i in 0..gains.len() {
                gains[i] += upper[i];
            }
        }
        Ok(gains)
    }
}

#[inline]
fn native_exp2(value: f32) -> f32 {
    let integral = value.floor();
    let f = value - integral;
    let square = f * f;
    ldexp_f32(((f * 0.6862793 + 1.0) + square * 0.25482178) + (f * square) * 0.058898926, integral as i32)
}

#[inline]
fn native_log2(value: f32) -> f32 {
    let (f, exponent) = frexp_f32(value);
    ((f * 4.0793457 + -2.6931152) + (f * f) * -1.3862305) + (exponent as f32)
}

#[inline]
fn native_pow(value: f32, exponent: f32) -> f32 {
    if value == 0.0 { 0.0 } else { native_exp2(native_log2(value) * exponent) }
}

fn scale_size(size: f32) -> Result<f32> {
    if !size.is_finite() {
        return fail(ErrorKind::InvalidArgument, "oar", "Nonfinite object size");
    }
    if size <= 0.0 {
        return Ok(0.0);
    }
    if size >= 1.0 {
        return Ok(1.0);
    }
    const TABLE: [[f32; 2]; 5] = [[0.0, 0.0], [0.2, 0.075], [0.5, 0.25], [0.75, 0.45], [1.0, 0.7]];
    for i in 1..TABLE.len() {
        if size <= TABLE[i][0] {
            return Ok(
                TABLE[i - 1][1] + ((size - TABLE[i - 1][0]) / (TABLE[i][0] - TABLE[i - 1][0])) * (TABLE[i][1] - TABLE[i - 1][1]),
            );
        }
    }
    Ok(1.0)
}

#[inline]
fn addition_exponent(size: f32) -> f32 {
    if size > 0.125 { size * -6.956522 + 6.869565 } else { 6.0 }
}

fn axis_weight(axis: usize, source: f32, position: f32, size: f32) -> f32 {
    if size < MINIMUM_SIZE {
        return 0.0;
    }
    let distance = (source - position) * 0.25;
    if size < distance.abs() {
        return 0.0;
    }
    let ratio = distance / size;
    let square = ratio * ratio;
    let mut gain = native_exp2(((square * square) * -0.6328125) * 26.575424);
    let (_, exponent) = frexp_f32(gain);
    if !(-31..=1).contains(&exponent) {
        return 0.0;
    }
    if axis == 2 {
        gain *= ((source * 0.34147748) * 4.0).cos();
    }
    gain
}

struct GridInterval {
    low: usize,
    high: usize,
    fraction: f32,
}

fn grid_interval(axis: usize, value: f32) -> Result<GridInterval> {
    if !value.is_finite() || value < 0.0 {
        return fail(ErrorKind::InvalidArgument, "oar", "Invalid size-grid coordinate");
    }
    let (maximum, step, scaled) = match axis {
        2 => (3usize, 0.33333334f32, value),
        3 => (19usize, SIZE_STEP, (value * 0.71428573f32) + (value * 0.71428573f32)),
        _ => (34usize, 0.029411765f32, value),
    };
    if scaled >= 1.0 {
        return Ok(GridInterval { low: maximum, high: maximum, fraction: 0.0 });
    }
    let low = (scaled * (maximum as f32)).floor() as usize;
    Ok(GridInterval {
        low,
        high: (low + 1).min(maximum),
        fraction: ((value - step * (low as f32)) / step).max(0.0),
    })
}

#[inline]
fn grid_weights(position: f32, size: f32) -> [f32; 4] {
    let mut w = [
        1.0 - size.max(position),
        1.0 - size.max(1.0 - position),
        1.0 - (1.0 - size).max(position),
        1.0 - (1.0 - size).max(1.0 - position),
    ];
    let sum = ((w[0] + w[1]) + w[2]) + w[3];
    for v in &mut w {
        *v /= sum;
    }
    w
}

fn inside_fade(p: Position, dimensions: u32, size: f32) -> f32 {
    if size < MINIMUM_SIZE {
        return 1.0;
    }
    let mut nearest = p[0].min(1.0 - p[0]);
    if dimensions >= 2 {
        nearest = nearest.min(p[1]).min(1.0 - p[1]);
    }
    if dimensions == 3 {
        nearest = nearest.min(1.0 - p[2]);
    }
    if size < nearest * 0.25 && nearest * 0.25 > 0.05 {
        return 1.0;
    }
    (nearest / (size * 4.0)) * ((nearest * 5.0) * (nearest * 5.0))
}

fn normalize_pseudo(gains: &mut [f32]) {
    let mut energy = 0.0f32;
    for &g in gains.iter() {
        energy += g * g;
    }
    let length = if energy.abs() < f32::MIN_POSITIVE { 0.0 } else { energy.sqrt() };
    let divisor = length.max(0.00001);
    for g in gains.iter_mut() {
        *g /= divisor;
        if g.abs() < f32::MIN_POSITIVE {
            *g = 0.0;
        }
    }
}

fn normalize_energy(gains: &mut [f32]) {
    let mut energy = 0.0f32;
    for &v in gains.iter() {
        energy += v * v;
    }
    if energy == 0.0 {
        return;
    }
    let scale = 1.0 / energy.sqrt();
    for v in gains.iter_mut() {
        *v *= scale;
    }
}

pub struct SizePanner {
    dimensions: u32,
    speakers: usize,
    grid: [Vec<f32>; 3],
    boundary: [Vec<f32>; 5],
}

impl SizePanner {
    pub fn new(point: &PointPanner) -> Result<Self> {
        let dimensions = point.dimensions();
        let speakers = point.speakers();
        if speakers > 34 {
            return fail(ErrorKind::InvalidArgument, "oar", "Native size panner supports at most 34 speakers");
        }
        let mut grid = [Vec::new(), Vec::new(), Vec::new()];
        for axis in 0..dimensions as usize {
            let positions = if axis == 2 { 4 } else { 35 };
            let sources = if axis == 2 { 8 } else { 20 };
            let position_step = if axis == 2 { 0.33333334f32 } else { 0.029411765f32 };
            let source_step = if axis == 2 { 0.14285715f32 } else { 0.05263158f32 };
            let mut source_gains = Vec::with_capacity(sources);
            let mut source = 0.0f32;
            for _ in 0..sources {
                source_gains.push(point.axis_gains(axis, source)?);
                source += source_step;
            }
            let mut axis_grid = vec![0.0f32; positions * SIZE_STEPS * speakers];
            let mut position = 0.0f32;
            for p in 0..positions {
                let mut size = 0.0f32;
                for s in 0..SIZE_STEPS {
                    let exponent = addition_exponent(size);
                    source = 0.0;
                    let base = (p * SIZE_STEPS + s) * speakers;
                    for n in 0..sources {
                        let weight = axis_weight(axis, source, position, size);
                        let sg = &source_gains[n];
                        for c in 0..speakers {
                            axis_grid[base + c] += native_pow(weight * sg[c], exponent);
                        }
                        source += source_step;
                    }
                    size += SIZE_STEP;
                }
                position += position_step;
            }
            grid[axis] = axis_grid;
        }
        let boundary = [
            point.axis_gains(0, 0.0)?,
            point.axis_gains(0, 1.0)?,
            point.axis_gains(1, 0.0)?,
            point.axis_gains(1, 1.0)?,
            point.axis_gains(2, 1.0)?,
        ];
        Ok(Self { dimensions, speakers, grid, boundary })
    }

    pub fn share_ceiling(
        &mut self,
        full: &SizePanner,
        local_to_full: &[usize],
        positions: &[Position],
    ) -> Result<()> {
        if local_to_full.len() != self.speakers || positions.len() != self.speakers {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid shared size-grid mapping");
        }
        if self.dimensions != 3 {
            return Ok(());
        }
        for c in 0..self.speakers {
            if positions[c][2] >= 0.5 {
                if local_to_full[c] >= full.speakers || full.dimensions != 3 {
                    return fail(ErrorKind::InvalidArgument, "oar", "Missing shared ceiling speaker");
                }
                for axis in 0..3 {
                    let cells = (if axis == 2 { 4 } else { 35 }) * SIZE_STEPS;
                    for cell in 0..cells {
                        self.grid[axis][cell * self.speakers + c] =
                            full.grid[axis][cell * full.speakers + local_to_full[c]];
                    }
                }
            }
        }
        Ok(())
    }

    fn interpolate(&self, axis: usize, coordinate: f32, size: f32) -> Result<Vec<f32>> {
        let p = grid_interval(axis, coordinate)?;
        let s = grid_interval(3, size)?;
        let w = grid_weights(p.fraction, s.fraction);
        let indices = [
            p.low * SIZE_STEPS + s.low,
            p.high * SIZE_STEPS + s.low,
            p.low * SIZE_STEPS + s.high,
            p.high * SIZE_STEPS + s.high,
        ];
        let g = &self.grid[axis];
        let mut out = vec![0.0f32; self.speakers];
        for c in 0..self.speakers {
            out[c] = ((w[0] * g[indices[0] * self.speakers + c]
                + w[1] * g[indices[1] * self.speakers + c])
                + w[2] * g[indices[2] * self.speakers + c])
                + w[3] * g[indices[3] * self.speakers + c];
        }
        Ok(out)
    }

    pub fn apply(&self, position: Position, object_size: f32, gains: &mut [f32]) -> Result<()> {
        if gains.len() != self.speakers {
            return fail(ErrorKind::InvalidArgument, "oar", "Size panner gain count mismatch");
        }
        if position.iter().any(|&p| !p.is_finite() || !(0.0..=1.0).contains(&p)) {
            return fail(ErrorKind::InvalidArgument, "oar", "Size position outside native room");
        }
        let size = scale_size(object_size)?;
        if size < MINIMUM_SIZE {
            return Ok(());
        }
        let exponent = addition_exponent(size);
        let inverse = 1.0 / exponent;
        let x = self.interpolate(0, position[0], size)?;
        let y = if self.dimensions >= 2 {
            self.interpolate(1, position[1], size)?
        } else {
            vec![1.0; self.speakers]
        };
        let z = if self.dimensions == 3 {
            self.interpolate(2, position[2], size)?
        } else {
            vec![1.0; self.speakers]
        };
        let mut inside = vec![0.0f32; self.speakers];
        let mut result = vec![0.0f32; self.speakers];
        for c in 0..self.speakers {
            inside[c] = (x[c] * y[c]) * z[c];
        }
        normalize_pseudo(&mut inside);
        if self.dimensions >= 2 {
            let left = axis_weight(0, 0.0, position[0], size);
            let right = axis_weight(0, 1.0, position[0], size);
            let front = axis_weight(1, 0.0, position[1], size);
            let back = axis_weight(1, 1.0, position[1], size);
            let top = if self.dimensions == 3 { axis_weight(2, 1.0, position[2], size) } else { 0.0 };
            let mut outside = vec![0.0f32; self.speakers];
            for c in 0..self.speakers {
                let l = native_pow(left * self.boundary[0][c], exponent) * (y[c] * z[c]);
                let r = native_pow(right * self.boundary[1][c], exponent) * (y[c] * z[c]);
                let f = native_pow(front * self.boundary[2][c], exponent) * (x[c] * z[c]);
                let b = native_pow(back * self.boundary[3][c], exponent) * (x[c] * z[c]);
                let t = native_pow(top * self.boundary[4][c], exponent) * (x[c] * y[c]);
                outside[c] = if self.dimensions == 3 {
                    (((t + l) + r) + f) + b
                } else {
                    ((l + r) + f) + b
                };
            }
            normalize_pseudo(&mut outside);
            let fade = inside_fade(position, self.dimensions, size);
            for c in 0..self.speakers {
                let value = ((outside[c] + fade * inside[c]) * 0.5) * 0.0625;
                result[c] = if value.abs() < f32::MIN_POSITIVE { 0.0 } else { native_pow(value, inverse) };
            }
        } else {
            for c in 0..self.speakers {
                result[c] = if inside[c].abs() < f32::MIN_POSITIVE { 0.0 } else { native_pow(inside[c], inverse) };
            }
        }
        normalize_energy(&mut result);
        let (mut point_weight, mut size_weight) = (0.0f32, 1.0f32);
        if size <= 0.05 {
            let mix = ((size * 4.0) * 0.625) * 8.0;
            if mix <= 0.0 {
                point_weight = 0.5;
                size_weight = 0.0;
            } else if mix < 0.9999695 {
                let angle = (mix * 0.3926991) * 4.0;
                point_weight = angle.cos() * 0.5;
                size_weight = angle.sin() * 0.5;
            } else {
                size_weight = 0.5;
            }
        }
        for c in 0..self.speakers {
            gains[c] = point_weight * gains[c] + size_weight * result[c];
        }
        normalize_energy(gains);
        Ok(())
    }
}

const fn speaker_set(ids: &[u32]) -> SpeakerMask {
    let mut mask = 0u64;
    let mut i = 0;
    while i < ids.len() {
        mask |= 1u64 << ids[i];
        i += 1;
    }
    mask
}

pub fn zone_configuration(zone: u32) -> u32 {
    const MAPPING: [u32; 6] = [4, 2, 1, 3, 5, 6];
    if (1..=6).contains(&zone) { MAPPING[(zone - 1) as usize] } else { 0 }
}

pub fn oam_zone_to_renderer(zone: u32) -> usize {
    const CONVERSION: [usize; 6] = [3, 2, 4, 1, 5, 6];
    if (1..=6).contains(&zone) { CONVERSION[(zone - 1) as usize] } else { 0 }
}

fn room_zone_mask(present: SpeakerMask, configuration: u32) -> SpeakerMask {
    const FRONT: SpeakerMask = speaker_set(&[0, 1, 2, 9, 10, 23, 24]);
    const SIDE: SpeakerMask = speaker_set(&[25, 26, 27, 28, 11, 12, 4, 5]);
    const BACK: SpeakerMask = speaker_set(&[6, 7, 29, 30, 31, 32, 8, 33, 34]);
    const SURROUND: SpeakerMask =
        speaker_set(&[4, 5, 25, 26, 27, 28, 6, 7, 29, 30, 31, 32, 8, 33, 34]);
    const FULL: SpeakerMask = speaker_set(&[
        0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 25, 26, 27, 28, 29, 30, 31, 32, 23, 24, 33, 34,
    ]);
    const HEIGHT: SpeakerMask = speaker_set(&[13, 14, 15, 16, 17, 18, 19, 20, 21, 22]);

    let has_back = (present & (BACK & !speaker_set(&[8]))) != 0;
    let mut mask = HEIGHT;
    match configuration {
        1 => mask |= FRONT | SIDE,
        2 => {
            mask |= FRONT | BACK;
            if !has_back {
                mask |= speaker_set(&[4, 5]);
            }
        }
        3 => {
            mask |= speaker_set(&[6, 7, 31, 32, 8, 33, 34]);
            if !has_back {
                mask |= speaker_set(&[4, 5]);
            }
            mask |= if (present & speaker_set(&[2])) != 0 {
                speaker_set(&[2])
            } else {
                speaker_set(&[0, 1])
            };
        }
        4 => mask |= FRONT,
        5 => mask |= if (present & SURROUND) != 0 { SURROUND } else { FULL },
        6 => mask = FRONT | speaker_set(&[13, 14, 15, 16, 11, 12]),
        _ => mask |= FULL,
    }
    mask & present
}

fn speaker_position(id: usize, present: SpeakerMask, wide_height: bool) -> Position {
    let entry = NATIVE_SPEAKER_POSITIONS[id];
    let mut p = [entry[0], entry[1], entry[2]];
    if entry[3] != 35 && (present & (1u64 << (entry[3] as u32))) == 0 {
        p = match id {
            4 => [0, 32767, 0],
            5 => [32767, 32767, 0],
            9 => [7928, 0, 0],
            10 => [24840, 0, 0],
            29 => [0, 24840, 0],
            30 => [32767, 24840, 0],
            33 => [7928, 32767, 0],
            _ => [24840, 32767, 0],
        };
    }
    if wide_height && p[2] > 0 {
        p[0] = if p[0] <= 16384 { 0 } else { 32767 };
    }
    [p[0] as f32 / 32768.0, p[1] as f32 / 32768.0, p[2] as f32 / 32768.0]
}

#[derive(Default)]
pub struct RoomLayout {
    pub positions: Vec<Position>,
    pub output_indices: Vec<usize>,
    pub floor: Layer,
    pub ceiling: Layer,
    pub dimensions: u32,
    pub warp_floor: bool,
}

impl RoomLayout {
    pub fn point_panner(&self) -> Result<PointPanner> {
        PointPanner::new(
            self.positions.clone(),
            self.floor.clone(),
            self.ceiling.clone(),
            self.dimensions,
        )
    }
}

pub fn build_room(present: SpeakerMask, zone: u32, warp: bool, wide_height: bool) -> Result<RoomLayout> {
    if (present >> 35) != 0 {
        return fail(ErrorKind::InvalidArgument, "oar", "Invalid native speaker mask");
    }
    let selected = room_zone_mask(present, zone_configuration(zone));
    let mut out = RoomLayout::default();
    let mut output = 0usize;
    let mut layer_entries: [Vec<(f32, usize)>; 2] = [Vec::new(), Vec::new()];
    for id in 0..35usize {
        if (present & (1u64 << id)) != 0 {
            if (selected & (1u64 << id)) != 0 {
                let p = speaker_position(id, present, wide_height);
                let idx = out.positions.len();
                out.positions.push(p);
                out.output_indices.push(output);
                layer_entries[usize::from(p[2] >= 0.5)].push((p[1], idx));
            }
            output += 1;
        }
    }
    for (layer_idx, entries) in layer_entries.iter_mut().enumerate() {
        entries.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut rows: Layer = Vec::new();
        for &(y, idx) in entries.iter() {
            let same_row = rows
                .last()
                .is_some_and(|r: &Row| out.positions[r[0]][1] == y);
            if same_row {
                rows.last_mut().unwrap().push(idx);
            } else {
                rows.push(vec![idx]);
            }
        }
        for row in &mut rows {
            row.sort_by(|&a, &b| out.positions[a][0].total_cmp(&out.positions[b][0]));
        }
        if layer_idx == 0 {
            out.floor = rows;
        } else {
            out.ceiling = rows;
        }
    }
    out.dimensions = if !out.ceiling.is_empty() {
        3
    } else if out.floor.is_empty() {
        0
    } else if out.floor.len() == 1 {
        1
    } else {
        2
    };
    out.warp_floor = warp && (present & 0x18c0) == 0 && (present & 0x130) != 0;
    Ok(out)
}
