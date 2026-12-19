//! Apple 对象音频渲染器（OAR）：将 16 路重建对象/床位信号 + OAM 元数据渲染为 7.1.4 扬声器 PCM。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/oar/` 与 `decoder_render_configuration.hpp`。

use super::isf_tables;
use super::oam::{
    BedObjectMetadata, DimensionalTrim, InspectedObjects, MetadataQueue, ObjectBlock,
    SignalAssignment, DIMENSIONAL_TRIM_LAYOUTS,
};
use super::panning::{
    build_room, expand_speaker_configuration, ldexp_f32, oam_zone_to_renderer, trim_for_speakers,
    PointPanner, Position, RoomLayout, SizePanner, SpeakerMask, ATMOS_714_CONFIGURATION,
    NATIVE_SPEAKER_POSITIONS,
};
use crate::{fail, ErrorKind, Result};

pub const RENDER_BLOCK_SAMPLES: usize = 32;
pub const MAXIMUM_SIGNALS: usize = 32;
pub const METADATA_CAPACITY: usize = 8;
pub const MAXIMUM_METADATA_AGE: u32 = 10_240;

const RENDERER_GAIN_SCALE: f32 = 8.0;

/// 床位位图索引 → 原生 35 扬声器 ID。
pub const BED_SPEAKER: [usize; 17] = [0, 1, 2, 3, 4, 5, 6, 7, 13, 14, 17, 18, 21, 22, 11, 12, 3];

/// 对应 AudioCodecs `hdr_P2powLP` 的低精度 2 次幂多项式（保留三次显式 FMA 顺序）。
pub fn trim_power(db: f32) -> Result<f32> {
    if !db.is_finite() || db.abs() > 256.0 {
        return fail(ErrorKind::InvalidArgument, "oar", "Invalid OAR trim");
    }
    let value = db * 0.1660964;
    let integral = value.floor();
    let fraction = value - integral;
    let square = fraction * fraction;
    let linear = fraction * 0.6862793 + 1.0;
    let quadratic = square * 0.25482178 + linear;
    Ok(ldexp_f32((fraction * square) * 0.058898926 + quadratic, integral as i32))
}

fn manual_trim_gain(position: Position, trim_db: [f32; 3]) -> Result<f32> {
    let [x, y, z] = position;
    let mut center = 0.0f32;
    if trim_db[2] != 0.0 {
        let edge = ((x - 0.5).abs() - 0.05)
            .max(y - 0.05)
            .max(z.abs() - 0.05);
        center = trim_db[2] * (1.0 - (edge * 10.0).clamp(0.0, 1.0));
    }
    let row = if y >= 0.5 { trim_db[0] } else { (y * trim_db[0]) + (y * trim_db[0]) };
    trim_power(center + (z * trim_db[1] + (1.0 - z) * row))
}

fn automatic_trim_gain(position: Position, trim_db: f32) -> Result<f32> {
    let row = (position[1] / 0.6).clamp(0.0, 1.0);
    let height = ((position[2] - 0.2) / 0.8).clamp(0.0, 1.0);
    trim_power(trim_db * (row + height).clamp(0.0, 1.0))
}

#[derive(Clone, Copy)]
struct BalanceCurve {
    c: [f32; 4],
}

impl Default for BalanceCurve {
    fn default() -> Self {
        Self { c: [1.0, 0.0, 1.0, 0.5] }
    }
}

impl BalanceCurve {
    fn new(adjustment: i32) -> Result<Self> {
        if !(-16..=16).contains(&adjustment) {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid front/back balance");
        }
        if adjustment == 0 {
            return Ok(Self::default());
        }
        let slope = ((16 - adjustment.abs()) as f32 / 16.0) * 0.8888889 + 0.11111111;
        let other = 2.0 - slope;
        let offset = 0.05 - slope * 0.05;
        let c = if adjustment < 0 {
            [slope, offset, other, slope * 0.5 + offset]
        } else {
            [other, -offset, slope, other * 0.5 - offset]
        };
        Ok(Self { c })
    }

    #[inline]
    fn map(&self, y: f32) -> f32 {
        if y < 0.5 { self.c[0] * y + self.c[1] } else { self.c[2] * (y - 0.5) + self.c[3] }
    }
}

#[inline]
fn balance_position(y: f32, z: f32, floor: BalanceCurve, ceiling: BalanceCurve) -> f32 {
    if y <= 0.05 || y >= 0.95 || (floor.c[2] == 1.0 && ceiling.c[2] == 1.0) {
        return y;
    }
    (1.0 - z) * floor.map(y) + z * ceiling.map(y)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrimMode {
    Automatic = 0,
    Disabled = 1,
    Manual = 2,
}

#[derive(Clone, Copy)]
struct TrimProgram {
    mode: TrimMode,
    manual_db: [f32; 3],
    automatic_db: f32,
    floor: BalanceCurve,
    ceiling: BalanceCurve,
}

impl TrimProgram {
    fn gain(&self, position: Position, bypass: bool) -> Result<f32> {
        if bypass || self.mode == TrimMode::Disabled {
            return Ok(1.0);
        }
        if self.mode == TrimMode::Manual {
            manual_trim_gain(position, self.manual_db)
        } else {
            automatic_trim_gain(position, self.automatic_db)
        }
    }
}

fn configure_trim(
    metadata: Option<&DimensionalTrim>,
    layout: i32,
    center_present: bool,
    automatic_db: f32,
) -> Result<TrimProgram> {
    const GAIN_DB: [f32; 17] = [
        0.0, 6.0, 3.0, 1.5, 0.75, -0.75, -1.5, -3.0, -4.5, -6.0, -7.5, -9.0, -10.5, -12.0, -13.5,
        -15.0, -36.0,
    ];
    if !(-1..DIMENSIONAL_TRIM_LAYOUTS as i32).contains(&layout) {
        return fail(ErrorKind::InvalidArgument, "oar", "Invalid trim layout");
    }
    let mut result = TrimProgram {
        mode: TrimMode::Automatic,
        manual_db: [0.0; 3],
        automatic_db,
        floor: BalanceCurve::default(),
        ceiling: BalanceCurve::default(),
    };
    let Some(metadata) = metadata else {
        return Ok(result);
    };
    let mut automatic = 0usize;
    let mut disabled = 0usize;
    for cfg in &metadata.layouts {
        if cfg.automatic {
            automatic += 1;
        } else if cfg.codes == [16, 16, 16, 0, 0] {
            disabled += 1;
        }
    }
    if automatic == DIMENSIONAL_TRIM_LAYOUTS {
        return Ok(result);
    }
    if disabled == DIMENSIONAL_TRIM_LAYOUTS {
        result.mode = TrimMode::Disabled;
        return Ok(result);
    }
    if layout < 0 || metadata.layouts[layout as usize].automatic {
        return Ok(result);
    }
    let codes = metadata.layouts[layout as usize].codes;
    let convert = |code: i32| -> Result<f32> {
        if !(0..=16).contains(&code) {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid trim code");
        }
        Ok(GAIN_DB[if code == 16 { 0 } else { (code + 1) as usize }])
    };
    result.mode = TrimMode::Manual;
    result.manual_db = [
        convert(codes[1])?.min(0.0),
        convert(codes[2])?.min(0.0),
        if center_present { convert(codes[0])? } else { 0.0 },
    ];
    result.floor = BalanceCurve::new(codes[4])?;
    result.ceiling = BalanceCurve::new(codes[3])?;
    Ok(result)
}

#[derive(Default)]
struct ZonePanner {
    room: RoomLayout,
    point: Option<PointPanner>,
    size: Option<SizePanner>,
}

struct ObjectGainPanner {
    zones: [ZonePanner; 7],
    outputs: usize,
}

impl ObjectGainPanner {
    fn new(speakers: SpeakerMask) -> Result<Self> {
        let outputs = speakers.count_ones() as usize;
        if outputs == 0 {
            return fail(ErrorKind::InvalidArgument, "oar", "Empty object renderer layout");
        }
        let mut zones: [ZonePanner; 7] = Default::default();
        for zone in 0..7usize {
            let room = build_room(speakers, zone as u32, true, false)?;
            if room.dimensions == 0 || room.floor.is_empty() {
                zones[zone].room = room;
                continue;
            }
            let point = room.point_panner()?;
            let mut size = SizePanner::new(&point)?;
            if zone != 0 && zone != 6 && room.dimensions == 3 {
                let full_size = zones[0]
                    .size
                    .as_ref()
                    .ok_or_else(|| crate::Error::new(ErrorKind::InvalidArgument, "oar", "Missing full-room size grid"))?;
                let mut mapping = Vec::with_capacity(room.output_indices.len());
                for &out_idx in &room.output_indices {
                    let Some(pos) = zones[0].room.output_indices.iter().position(|&v| v == out_idx) else {
                        return fail(ErrorKind::InvalidArgument, "oar", "Zone speaker absent from full room");
                    };
                    mapping.push(pos);
                }
                size.share_ceiling(full_size, &mapping, &room.positions)?;
            }
            zones[zone] = ZonePanner { room, point: Some(point), size: Some(size) };
        }
        Ok(Self { zones, outputs })
    }

    fn gains(
        &self,
        object: &ObjectBlock,
        trim: &TrimProgram,
        bypass: bool,
        bed_fallback: bool,
    ) -> Result<Vec<f32>> {
        let mut output = vec![0.0f32; self.outputs];
        if object.inactive || object.gain == 0 {
            return Ok(output);
        }
        let zone = oam_zone_to_renderer(object.zone);
        let selected = &self.zones[zone];
        let Some(point) = &selected.point else {
            return fail(ErrorKind::Render, "oar", "Object zone has no supported floor plane");
        };
        let mut position = [
            object.position[0] as f32 / 32768.0,
            object.position[1] as f32 / 32768.0,
            object.position[2] as f32 / 32768.0,
        ];
        if !object.zone_flag {
            position[2] = 0.0;
        }
        position[2] = position[2].max(0.0);
        let mut floor_y = (position[1] * if selected.room.warp_floor { 2.0 } else { 1.0 }).clamp(0.0, 1.0);
        let mut ceiling_y = position[1].clamp(0.0, 1.0);
        if !bed_fallback && !bypass && trim.mode == TrimMode::Manual {
            floor_y = balance_position(floor_y, position[2], trim.floor, trim.ceiling);
            ceiling_y = balance_position(ceiling_y, position[2], trim.floor, trim.ceiling);
            position[1] = balance_position(position[1], position[2], trim.floor, trim.ceiling);
        }
        let mut gains = point.gains(position, floor_y, ceiling_y)?;
        if object.render_divergence > 0 && !object.snap {
            let amount = (object.render_divergence as f32 / 32768.0)
                .min(position[0].min(1.0 - position[0]));
            let mut left = position;
            let mut right = position;
            left[0] = (left[0] - amount).max(0.0);
            right[0] = (right[0] + amount).min(1.0);
            gains = point.gains(left, floor_y, ceiling_y)?;
            let other = point.gains(right, floor_y, ceiling_y)?;
            let mut energy = 0.0f32;
            for i in 0..gains.len() {
                gains[i] += other[i];
                energy += gains[i] * gains[i];
            }
            if energy > 0.0 {
                let norm = energy.sqrt();
                for g in &mut gains {
                    *g /= norm;
                }
            }
        } else if object.size_mode != 0 && !object.snap {
            let size = if object.size_mode == 2 {
                (object.size[0] + object.size[1] + object.size[2]) / 3
            } else {
                object.size[0]
            };
            let mut sized = position;
            sized[1] = ceiling_y * position[2] + floor_y * (1.0 - position[2]);
            selected.size.as_ref().unwrap().apply(sized, size as f32 / 32768.0, &mut gains)?;
        } else if object.snap {
            let mut best = 0usize;
            for i in 1..gains.len() {
                if gains[i] > gains[best] {
                    best = i;
                }
            }
            let speaker = selected.room.positions[best];
            let inv_warp = if speaker[2] < 0.5 && selected.room.warp_floor { 0.5 } else { 1.0 };
            let dx = position[0] - speaker[0];
            let dy = position[1].min(inv_warp) - speaker[1] * inv_warp;
            let dz = position[2] - speaker[2];
            if dz * dz + (dx * dx + dy * dy) < 0.04 {
                gains.fill(0.0);
                gains[best] = 1.0;
                position = speaker;
            }
        }
        let gain = (object.gain as f32 / 32768.0) * trim.gain(position, bypass)?;
        for (i, &g) in gains.iter().enumerate() {
            output[selected.room.output_indices[i]] = (gain * g) * RENDERER_GAIN_SCALE;
        }
        Ok(output)
    }
}

#[derive(Default)]
struct BedDownmixProgram {
    enabled: bool,
    gains: [i32; 21],
}

fn translate_bed_downmix(
    metadata: &BedObjectMetadata,
    assignments: u32,
    program: &mut BedDownmixProgram,
) {
    program.enabled = metadata.enabled();
    if !program.enabled {
        return;
    }
    const GAIN: [i32; 9] = [5786, 4868, 4096, 3446, 2900, 2440, 2053, 1453, 1029];
    const LFE: [i32; 32] = [
        7715, 6876, 6129, 5462, 4868, 4339, 3867, 3446, 3072, 2738, 2440, 2175, 1938, 1727, 1539,
        1372, 1223, 1090, 971, 866, 772, 688, 613, 546, 487, 434, 387, 345, 307, 274, 244, 217,
    ];
    let codes = &metadata.codes;
    let set = |gains: &mut [i32; 21], offset: usize, code: usize| {
        let index = codes[code] as usize;
        gains[(offset - 244) / 4] = if index < GAIN.len() { GAIN[index] } else { 0 };
    };
    set(&mut program.gains, 316, 1);
    set(&mut program.gains, 248, 3);
    if (assignments & 0x10008) != 0 {
        let idx = codes[5] as usize;
        program.gains[20] = if idx < LFE.len() { LFE[idx] } else { 0 };
    }
    if (assignments & 0xc000) != 0 {
        set(&mut program.gains, 320, 7);
    }
    if (assignments & 0xc0) != 0 {
        set(&mut program.gains, 244, 8);
    }
    if (assignments & 0xc00) != 0 {
        set(&mut program.gains, 256, 10);
        set(&mut program.gains, 268, 9);
        set(&mut program.gains, 260, 11);
        set(&mut program.gains, 252, 13);
        set(&mut program.gains, 264, 12);
    }
    if (assignments & 0x3000) != 0 {
        set(&mut program.gains, 308, 15);
        set(&mut program.gains, 300, 14);
        set(&mut program.gains, 312, 16);
        set(&mut program.gains, 304, 18);
        set(&mut program.gains, 296, 17);
    }
    if (assignments & 0x300) != 0 {
        set(&mut program.gains, 284, 20);
        set(&mut program.gains, 276, 19);
        set(&mut program.gains, 292, 21);
        set(&mut program.gains, 288, 23);
        set(&mut program.gains, 280, 22);
    }
    if (assignments & 0x3300) != 0 {
        set(&mut program.gains, 272, 24);
    }
}

fn bed_downmix_gains(
    speakers: SpeakerMask,
    channel: usize,
    assignments: u32,
    program: &BedDownmixProgram,
) -> Result<Vec<f32>> {
    if channel >= BED_SPEAKER.len() {
        return fail(ErrorKind::InvalidArgument, "oar", "Invalid CBI bed channel");
    }
    let g = &program.gains;
    let mut result = vec![0.0f32; speakers.count_ones() as usize];
    let present = |id: usize| (speakers & (1u64 << id)) != 0;
    let mut put = |id: usize, value: f32| -> Result<()> {
        if !present(id) {
            return fail(ErrorKind::Render, "oar", "CBI downmix requires an absent output speaker");
        }
        let idx = (speakers & ((1u64 << id) - 1)).count_ones() as usize;
        result[idx] = value;
        Ok(())
    };
    let q = |value: i32| (value as f32 / 32768.0) * 8.0;
    let product = |a: i32, b: i32| ((i64::from(a) * i64::from(b)) / 4096) as i32;

    let id = channel + 1;
    let target = BED_SPEAKER[channel];
    if present(target) {
        let missing_rear = (id == 5 || id == 6) && (assignments & 0xc0) != 0 && !present(6) && !present(7);
        put(target, if missing_rear { q(g[0]) } else { 1.0 })?;
    } else {
        match id {
            3 => {
                put(0, q(g[18]))?;
                put(1, q(g[18]))?;
            }
            4 | 17 => {
                put(0, q(g[20]))?;
                put(1, q(g[20]))?;
            }
            5 | 6 => {
                let side = id - 5;
                let v = if (assignments & 0xc0) != 0 && !present(6 + side) {
                    product(g[0], g[1])
                } else {
                    g[1]
                };
                put(side, q(v))?;
            }
            7 | 8 => {
                let side = id - 7;
                if present(4 + side) {
                    put(4 + side, q(g[0]))?;
                } else {
                    put(side, q(product(g[0], g[1])))?;
                }
            }
            9 | 10 | 13 | 14 => {
                let (nearest, middle, rear, side, front, back) = match id {
                    9 => (15, 17, 6, 4, 0, false),
                    10 => (16, 18, 7, 5, 1, false),
                    13 => (19, 17, 6, 4, 0, true),
                    _ => (20, 18, 7, 5, 1, true),
                };
                if present(nearest) {
                    put(nearest, 1.0)?;
                } else if present(middle) {
                    put(middle, q(g[7]))?;
                } else {
                    let (first, second, last) = if back { (14, 16, 17) } else { (8, 10, 12) };
                    let (five_front, five_side) = if back { (13, 15) } else { (9, 11) };
                    if present(rear) {
                        put(front, q(g[first]))?;
                        put(side, q(g[second]))?;
                        put(rear, q(g[last]))?;
                    } else if present(side) {
                        put(front, q(g[five_front]))?;
                        put(side, q(g[five_side]))?;
                    } else {
                        let v = if g[five_front] != 0 { g[five_front] } else { product(g[five_side], g[1]) };
                        put(front, q(v))?;
                    }
                }
            }
            11 | 12 => {
                let (fh, nh, farh, rh, rear, side, front) = if id == 11 {
                    (13, 15, 19, 21, 6, 4, 0)
                } else {
                    (14, 16, 20, 22, 7, 5, 1)
                };
                let (a, b, c, d) = (present(fh), present(nh), present(farh), present(rh));
                let half_power = f32::from_bits(1060453359);
                let near_power = f32::from_bits(1063104471);
                let far_power = f32::from_bits(1056965187);
                if b && c {
                    put(nh, half_power)?;
                    put(farh, half_power)?;
                } else if b && d {
                    put(nh, near_power)?;
                    put(rh, far_power)?;
                } else if a && c {
                    put(fh, far_power)?;
                    put(farh, near_power)?;
                } else if a && d {
                    put(fh, half_power)?;
                    put(rh, half_power)?;
                } else if a || b || c || d {
                    let chosen = if b { nh } else if c { farh } else if a { fh } else { rh };
                    put(chosen, 1.0)?;
                } else if present(rear) {
                    put(side, q(g[3]))?;
                    put(rear, q(g[4]))?;
                    put(front, q(g[6]))?;
                } else if present(side) {
                    put(front, q(g[5]))?;
                    put(side, q(g[2]))?;
                } else {
                    let v = if g[5] != 0 { g[5] } else { product(g[2], g[1]) };
                    put(front, q(v))?;
                }
            }
            15 => put(0, q(g[19]))?,
            16 => put(1, q(g[19]))?,
            _ => {}
        }
    }
    Ok(result)
}

struct BedRouter {
    speakers: SpeakerMask,
    fallback: ObjectGainPanner,
}

impl BedRouter {
    fn new(speakers: SpeakerMask) -> Result<Self> {
        Ok(Self { speakers, fallback: ObjectGainPanner::new(speakers)? })
    }

    fn downmix_gains(
        speakers: SpeakerMask,
        channel: usize,
        object: &ObjectBlock,
        program: &BedDownmixProgram,
        assignments: u32,
    ) -> Result<Vec<f32>> {
        if channel >= BED_SPEAKER.len() {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid CBI bed channel");
        }
        let mut gains = vec![0.0f32; speakers.count_ones() as usize];
        if object.inactive || object.gain == 0 {
            return Ok(gains);
        }
        gains = bed_downmix_gains(speakers, channel, assignments, program)?;
        let gain = object.gain as f32 / 32768.0;
        for value in &mut gains {
            *value = (gain * *value) * RENDERER_GAIN_SCALE;
        }
        Ok(gains)
    }

    fn gains(
        &self,
        assignment_bit: usize,
        object: &ObjectBlock,
        trim: &TrimProgram,
        bypass: bool,
    ) -> Result<Vec<f32>> {
        if assignment_bit >= BED_SPEAKER.len() {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid bed assignment bit");
        }
        let speaker = BED_SPEAKER[assignment_bit];
        let mut gains = vec![0.0f32; self.speakers.count_ones() as usize];
        if object.inactive || object.gain == 0 {
            return Ok(gains);
        }
        let bit = 1u64 << speaker;
        if (self.speakers & bit) == 0 {
            if speaker == 3 {
                return Ok(gains);
            }
            let canonical = NATIVE_SPEAKER_POSITIONS[speaker];
            let mut positioned = ObjectBlock {
                gain: object.gain,
                position: [canonical[0], canonical[1], canonical[2]],
                ..ObjectBlock::default()
            };
            if positioned.position[2] > 0 {
                positioned.position[0] = if positioned.position[0] > 16384 { 32767 } else { 0 };
            }
            return self.fallback.gains(&positioned, trim, bypass, true);
        }
        let canonical = NATIVE_SPEAKER_POSITIONS[speaker];
        let position = [
            canonical[0] as f32 / 32768.0,
            canonical[1] as f32 / 32768.0,
            canonical[2] as f32 / 32768.0,
        ];
        let trim_gain = if speaker == 3 { 1.0 } else { trim.gain(position, bypass)? };
        gains[(self.speakers & (bit - 1)).count_ones() as usize] = 1.0;
        let gain = (object.gain as f32 / 32768.0) * trim_gain;
        for value in &mut gains {
            *value = (gain * *value) * RENDERER_GAIN_SCALE;
        }
        Ok(gains)
    }
}

struct IsfDecoder {
    outputs: usize,
    groups: [usize; 4],
    order: Vec<usize>,
    matrices: [Vec<f32>; 6],
}

impl IsfDecoder {
    fn new(speakers: SpeakerMask) -> Result<Self> {
        let outputs = speakers.count_ones() as usize;
        if outputs == 0 || (speakers >> 35) != 0 {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid ISF speaker layout");
        }
        let present = |id: usize| ((speakers >> id) & 1) as usize;
        let groups = [
            present(2) + 2 * present(9) + 2 * present(23),
            present(11) + present(25) + present(4) + present(27) + present(29) + present(6),
            present(8) + 2 * present(33) + 2 * present(31),
            present(13) + present(15) + present(17) + present(19) + present(21),
        ];
        let mut order = Vec::new();
        for &id in &isf_tables::SPEAKER_ORDER {
            if present(id) != 0 {
                order.push((speakers & ((1u64 << id) - 1)).count_ones() as usize);
            }
        }
        Ok(Self {
            outputs,
            groups,
            order,
            matrices: [Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        })
    }

    fn build(&mut self, format: usize) {
        let data = &isf_tables::FORMATS[format];
        let rows = data.dimensions[4];
        let mut matrix = vec![0.0f32; rows * self.outputs];
        let mut cursor = 0usize;
        let order = &self.order;
        let outputs = self.outputs;
        let columns = |matrix: &mut [f32], cursor: &mut usize, choices: &[usize], count: usize| {
            let mut entry = 0;
            while entry < choices.len() {
                if choices[entry] == count {
                    for column in choices[entry + 1]..choices[entry + 2] {
                        let mut add = |reverse: bool| {
                            let speaker = order[*cursor];
                            *cursor += 1;
                            for row in 0..rows {
                                let source = if reverse { data.reorder[row] } else { row };
                                matrix[row * outputs + speaker] +=
                                    f32::from_bits(data.matrix[source * 73 + column]);
                            }
                        };
                        add(false);
                        if isf_tables::DUPLICATE[column] != 0 {
                            add(true);
                        }
                    }
                    break;
                }
                entry += 3;
            }
        };
        columns(&mut matrix, &mut cursor, &isf_tables::FRONT, self.groups[0]);
        cursor -= 2;
        columns(&mut matrix, &mut cursor, &isf_tables::SIDE, self.groups[1]);
        cursor -= 2;
        columns(&mut matrix, &mut cursor, &isf_tables::BACK, self.groups[2]);
        if self.groups[3] != 0 {
            for row in data.dimensions[0]..data.dimensions[0] + data.dimensions[1] {
                matrix[row * outputs..(row + 1) * outputs].fill(0.0);
            }
            let first = data.dimensions[0] + data.dimensions[1] + data.dimensions[2];
            for row in first..first + data.dimensions[3] {
                matrix[row * outputs..(row + 1) * outputs].fill(0.0);
            }
            columns(&mut matrix, &mut cursor, &isf_tables::TOP, self.groups[3]);
        }
        self.matrices[format] = matrix;
    }

    fn render_gains(
        &mut self,
        format: usize,
        ordinal: usize,
        gain: i32,
        active: bool,
        trim_mode: TrimMode,
        bypass: bool,
        mut trim_db: f32,
    ) -> Result<Vec<f32>> {
        if format >= isf_tables::FORMATS.len() || ordinal >= isf_tables::FORMATS[format].dimensions[4] {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid ISF assignment");
        }
        if !active {
            return Ok(vec![0.0; self.outputs]);
        }
        let data = &isf_tables::FORMATS[format];
        let channel = data.ids[ordinal];
        let Some(row) = data.ids[..data.dimensions[4]].iter().position(|&id| id == channel) else {
            return fail(ErrorKind::InvalidArgument, "oar", "Invalid ISF signal identity");
        };
        if self.matrices[format].is_empty() {
            self.build(format);
        }
        let start = row * self.outputs;
        let mut output = self.matrices[format][start..start + self.outputs].to_vec();
        if trim_mode != TrimMode::Disabled && !bypass {
            let front = data.dimensions[0] as i32;
            if front > row as i32 {
                let distance = (row as i32).min(front - row as i32) as f32;
                let edge = (front as f32 * 0.16666667).max(1.0);
                let weight = if edge < distance {
                    let width = front as f32 * 0.11111111;
                    if width + edge >= distance { (distance - edge) / width } else { 1.0 }
                } else {
                    0.0
                };
                trim_db *= weight;
            }
            let trim = trim_power(trim_db)?;
            for v in &mut output {
                *v *= trim;
            }
        }
        let scale = (gain as f32) * 0.000030517578125;
        for v in &mut output {
            *v = (*v * scale) * 8.0;
        }
        Ok(output)
    }
}

#[derive(Clone, Copy, Default)]
struct GainState {
    current: f32,
    delta_per_block: f32,
    target: f32,
    remaining_blocks: u32,
}

#[inline]
fn ramp_blocks(render_rate_samples: u32) -> u32 {
    ((u64::from(render_rate_samples) + (RENDER_BLOCK_SAMPLES as u64) / 2 - 1)
        / (RENDER_BLOCK_SAMPLES as u64)) as u32
}

#[inline]
fn prepare_gain(gain: &mut GainState, target: f32, ramp: u32, metadata_changed: bool) -> bool {
    const SILENCE_THRESHOLD: f32 = 1e-6;
    const SNAP_THRESHOLD: f32 = 1e-4;
    gain.target = target;
    if target.abs() < SILENCE_THRESHOLD && gain.current.abs() < SILENCE_THRESHOLD {
        return false;
    }
    if (target - gain.current).abs() < SNAP_THRESHOLD {
        gain.current = target;
        gain.remaining_blocks = 0;
    } else if metadata_changed {
        gain.remaining_blocks = ramp;
        if ramp != 0 {
            gain.delta_per_block = (target - gain.current) * (1.0 / (ramp as f32));
        }
    }
    true
}

#[inline]
fn accumulate_block(object: &[f32], speaker: &mut [f32], gain: &mut GainState) {
    let size = RENDER_BLOCK_SAMPLES;
    if gain.remaining_blocks != 0 {
        for i in 0..size {
            let step = ((i as f32) / (size as f32)) * gain.delta_per_block;
            let value = gain.current + step;
            speaker[i] += object[i] * value;
        }
        gain.current += gain.delta_per_block;
        gain.remaining_blocks -= 1;
    } else {
        for i in 0..size {
            speaker[i] += object[i] * gain.target;
        }
        gain.current = gain.target;
    }
}

/// OAR `dvlim` 48 kHz / 32 样本联动峰值限制器（带 1 块前瞻延迟）。
struct OutputLimiter {
    delay: Vec<f32>,
    hold: [f32; 3],
    cursor: usize,
    previous_peak: f32,
    gain: f32,
    adaptive: f32,
    release: f32,
}

impl OutputLimiter {
    const WINDOW_Q15: [u32; RENDER_BLOCK_SAMPLES] = [
        20, 177, 491, 958, 1573, 2331, 3224, 4244, 5381, 6624, 7961, 9379, 10864, 12403, 13980,
        15580, 17188, 18788, 20365, 21904, 23389, 24807, 26144, 27387, 28524, 29544, 30437, 31195,
        31810, 32277, 32591, 32748,
    ];

    fn new(channels: usize) -> Self {
        Self {
            delay: vec![0.0; channels * RENDER_BLOCK_SAMPLES],
            hold: [1.0; 3],
            cursor: 0,
            previous_peak: 0.0,
            gain: 1.0,
            adaptive: 1.0,
            release: 1.0,
        }
    }

    fn reset(&mut self) {
        self.delay.fill(0.0);
        self.hold = [1.0; 3];
        self.cursor = 0;
        self.previous_peak = 0.0;
        self.gain = 1.0;
        self.adaptive = 1.0;
        self.release = 1.0;
    }

    fn process(&mut self, planar: &mut [f32]) {
        let mut peak = 0.0f32;
        for &x in planar.iter() {
            peak = peak.max(x.abs());
        }
        let sensed = self.adaptive * peak.max(self.previous_peak);
        self.previous_peak = peak;
        let target = if sensed > 1.0 { (1.0f64 / f64::from(sensed)) as f32 } else { 1.0 };
        let mut minimum = target;
        for &v in &self.hold {
            minimum = minimum.min(v);
        }
        self.hold[self.cursor] = target;
        self.cursor = (self.cursor + 1) % self.hold.len();
        let old_gain = self.gain;
        let desired = target * self.adaptive;
        let smoothing = if desired < self.gain {
            self.release = target;
            target
        } else {
            const RELEASE_COEFF: f32 = 0.911712646484375;
            let s = self.release * RELEASE_COEFF + (minimum - minimum * RELEASE_COEFF);
            self.release = s;
            s
        };
        self.gain = if desired < old_gain {
            desired
        } else {
            desired.min(old_gain.max(self.adaptive * smoothing))
        };
        if smoothing < 0.84140015 {
            self.adaptive =
                self.adaptive * 0.988525390625 + ((self.adaptive * smoothing) * 1.1884952) * 0.011474609375;
        } else {
            self.adaptive = 0.002899169921875 + self.adaptive * 0.997100830078125;
        }
        let current = self.gain * (1.0 / 256.0);
        let previous = old_gain * (1.0 / 256.0);
        let mut win_f = [0.0f32; RENDER_BLOCK_SAMPLES];
        for i in 0..RENDER_BLOCK_SAMPLES {
            win_f[i] = Self::WINDOW_Q15[i] as f32 * (1.0 / 32768.0);
        }
        // 按声道主序遍历，消除 `% 32` 并利于 SIMD 向量化
        let mut offset = 0usize;
        while offset + RENDER_BLOCK_SAMPLES <= planar.len() {
            let delay_ch = &mut self.delay[offset..offset + RENDER_BLOCK_SAMPLES];
            let out_ch = &mut planar[offset..offset + RENDER_BLOCK_SAMPLES];
            for slot in 0..RENDER_BLOCK_SAMPLES {
                let value = delay_ch[slot];
                delay_ch[slot] = out_ch[slot];
                let window = win_f[slot];
                let reverse = win_f[RENDER_BLOCK_SAMPLES - 1 - slot];
                out_ch[slot] = (window * (value * current) + (value * previous) * reverse) * 256.0;
            }
            offset += RENDER_BLOCK_SAMPLES;
        }
    }
}

/// 3D 场景观测与每路独奏/静音控制（与 `browser.cpp` 的 `MixInspector` 语义一致，同时支持连续线性增益）。
#[derive(Clone, Copy, Default)]
pub struct MixSignal {
    pub sig_type: u32,
    pub channel: u32,
    pub active: bool,
    pub position: [f32; 3],
    pub peak: f32,
}

pub struct MixInspector {
    /// 目标线性增益（按界面槽位：0 = LFE，1..15 = 各对象）
    pub slot_gains: [f32; 16],
    gain: [f32; MAXIMUM_SIGNALS],
    initialized: [bool; MAXIMUM_SIGNALS],
    scratch: [f32; RENDER_BLOCK_SAMPLES],
    pub count: usize,
    pub signals: [MixSignal; MAXIMUM_SIGNALS],
    pub scene_slots: [usize; MAXIMUM_SIGNALS],
    directional_count: usize,
}

impl Default for MixInspector {
    fn default() -> Self {
        Self::new()
    }
}

impl MixInspector {
    pub fn new() -> Self {
        Self {
            slot_gains: [1.0; 16],
            gain: [1.0; MAXIMUM_SIGNALS],
            initialized: [false; MAXIMUM_SIGNALS],
            scratch: [0.0; RENDER_BLOCK_SAMPLES],
            count: 0,
            signals: [MixSignal::default(); MAXIMUM_SIGNALS],
            scene_slots: [0; MAXIMUM_SIGNALS],
            directional_count: 0,
        }
    }

    pub fn reset(&mut self) {
        self.gain = [1.0; MAXIMUM_SIGNALS];
        self.initialized = [false; MAXIMUM_SIGNALS];
        self.count = 0;
        self.directional_count = 0;
    }

    pub fn begin(&mut self, count: usize) {
        self.count = count.min(MAXIMUM_SIGNALS);
        self.directional_count = 0;
    }

    pub fn filter<'a>(
        &'a mut self,
        signal: usize,
        assignment: SignalAssignment,
        object: &ObjectBlock,
        input: &'a [f32],
    ) -> &'a [f32] {
        // 界面固定把 LFE 放在第 0 路，其余按码流顺序排列在 1..=15
        let lfe = assignment.sig_type == 0 && (assignment.channel == 3 || assignment.channel == 16);
        let slot = if lfe {
            0
        } else {
            self.directional_count += 1;
            self.directional_count
        };
        self.scene_slots[signal] = slot;

        let s = &mut self.signals[signal];
        s.sig_type = assignment.sig_type;
        s.channel = assignment.channel;
        s.active = !object.inactive;
        s.position = [
            object.position[0] as f32 / 32768.0,
            object.position[1] as f32 / 32768.0,
            object.position[2] as f32 / 32768.0,
        ];
        let mut peak = 0.0f32;
        for &v in input {
            peak = peak.max(v.abs());
        }
        s.peak = peak;

        let target = if slot < 16 { self.slot_gains[slot] } else { 1.0 };
        let g = &mut self.gain[signal];
        if !self.initialized[signal] {
            *g = target;
            self.initialized[signal] = true;
        }
        if *g == 1.0 && target == 1.0 {
            return input;
        }
        for (dst, &src) in self.scratch.iter_mut().zip(input.iter()) {
            *g += (target - *g).clamp(-1.0 / 128.0, 1.0 / 128.0);
            *dst = src * *g;
        }
        &self.scratch
    }

    /// 导出 64 浮点场景快照（与 `joc_scene` / `spatial_scene` 格式一致）。
    pub fn write_scene(&self, out: &mut [f32; 64]) -> bool {
        out.fill(0.0);
        // 未使用的对象位置设为 NaN，界面据此隐藏
        out[..45].fill(f32::NAN);
        if self.count == 0 {
            return false;
        }
        for i in 0..self.count {
            let s = &self.signals[i];
            let slot = self.scene_slots[i];
            if slot >= 16 || !s.active {
                continue;
            }
            out[45 + slot] = s.peak;
            if slot == 0 || s.sig_type == 1 {
                continue;
            }
            let mut p = s.position;
            if s.sig_type == 0 && (s.channel as usize) < BED_SPEAKER.len() {
                let bed = NATIVE_SPEAKER_POSITIONS[BED_SPEAKER[s.channel as usize]];
                p = [bed[0] as f32 / 32768.0, bed[1] as f32 / 32768.0, bed[2] as f32 / 32768.0];
            }
            let base = 3 * (slot - 1);
            out[base] = 2.0 * p[0] - 1.0;
            out[base + 1] = 1.0 - 2.0 * p[1];
            out[base + 2] = p[2];
        }
        true
    }
}

/// 将 JOC 重建后的平面 PCM（第 0 路为 LFE，1.. 为对象）按 OAM 信号顺序重排 LFE 位置。
pub fn reorder_planar(samples: &mut [f32], channels: usize, frames: usize, lfe_index: Option<usize>) -> usize {
    let target = match lfe_index {
        Some(idx) => idx,
        None => channels - 1,
    };
    let drop_lfe = lfe_index.is_none();
    for i in 0..frames {
        let first = if drop_lfe { 0.0 } else { samples[i] };
        for c in 0..target {
            samples[c * frames + i] = samples[(c + 1) * frames + i];
        }
        samples[target * frames + i] = first;
    }
    channels - usize::from(drop_lfe)
}

/// Atmos 7.1.4 扬声器 PCM 渲染器（固定使用 Apple 7.1.4 布局、输出限制器开启、bass cutoff = -1）。
pub struct SpeakerPcmRenderer {
    speakers: SpeakerMask,
    outputs: usize,
    trim_layout: i32,
    automatic_trim_db: f32,
    objects: ObjectGainPanner,
    beds: BedRouter,
    bed_downmix: BedDownmixProgram,
    soundfield: IsfDecoder,
    metadata: MetadataQueue,
    gains: Vec<Vec<GainState>>,
    active: Vec<bool>,
    last_update: Option<(u64, usize)>,
    limiter: OutputLimiter,
    limiter_pending: bool,
    previous_render_signals: usize,
    pub inspector: MixInspector,
}

impl SpeakerPcmRenderer {
    pub fn new_atmos_714() -> Result<Self> {
        let speakers = expand_speaker_configuration(ATMOS_714_CONFIGURATION);
        let outputs = speakers.count_ones() as usize;
        debug_assert_eq!(outputs, 12);
        let trim = trim_for_speakers(speakers);
        Ok(Self {
            speakers,
            outputs,
            trim_layout: trim.layout as i32,
            automatic_trim_db: trim.automatic_db,
            objects: ObjectGainPanner::new(speakers)?,
            beds: BedRouter::new(speakers)?,
            bed_downmix: BedDownmixProgram::default(),
            soundfield: IsfDecoder::new(speakers)?,
            metadata: MetadataQueue::new(METADATA_CAPACITY, MAXIMUM_METADATA_AGE)?,
            gains: vec![vec![GainState::default(); outputs]; MAXIMUM_SIGNALS],
            active: vec![false; MAXIMUM_SIGNALS],
            last_update: None,
            limiter: OutputLimiter::new(outputs),
            limiter_pending: false,
            previous_render_signals: 0,
            inspector: MixInspector::new(),
        })
    }

    pub fn output_channels(&self) -> usize {
        self.outputs
    }

    pub fn reset(&mut self) {
        self.metadata.reset();
        self.last_update = None;
        self.limiter.reset();
        self.limiter_pending = false;
        self.previous_render_signals = 0;
        self.bed_downmix = BedDownmixProgram::default();
        for signal in &mut self.gains {
            for g in signal.iter_mut() {
                *g = GainState::default();
            }
        }
        self.active.fill(false);
        self.inspector.reset();
    }

    pub fn add_metadata(&mut self, packet: InspectedObjects, offset: u32) -> Result<()> {
        if packet.signals.len() > MAXIMUM_SIGNALS || packet.element.objects.len() != packet.signals.len() {
            return fail(ErrorKind::InvalidArgument, "oar", "OAR signal/metadata count mismatch");
        }
        if let Some(trim) = &packet.dimensional_trim {
            if trim.bypass.len() != packet.signals.len() {
                return fail(ErrorKind::InvalidArgument, "oar", "OAR trim bypass count mismatch");
            }
        }
        for i in 0..packet.signals.len() {
            let s = packet.signals[i];
            if s.sig_type > 2 {
                return fail(ErrorKind::InvalidArgument, "oar", "Invalid OAR signal type");
            }
            if s.sig_type == 1 {
                let fo = packet.header.assignment.field_order;
                if fo == 0 || fo > 6 || (s.channel as usize) >= isf_tables::FORMATS[fo - 1].dimensions[4] {
                    return fail(ErrorKind::InvalidArgument, "oar", "Invalid OAR soundfield assignment");
                }
            }
            if packet.element.objects[i].len() != packet.element.timing.len() {
                return fail(ErrorKind::InvalidArgument, "oar", "OAR object timing count mismatch");
            }
        }
        self.metadata.add(packet, offset);
        Ok(())
    }

    pub fn drain_limiter(&mut self, output: &mut [f32]) -> bool {
        if !self.limiter_pending {
            return false;
        }
        output.fill(0.0);
        self.limiter.process(output);
        self.limiter_pending = false;
        true
    }

    /// 渲染一个 32 样本块：`input` 为 `[signals][32]` 平面信号，`output` 为 `[12][32]` 平面 7.1.4 扬声器 PCM。
    pub fn process(&mut self, input: &[f32], signals: usize, output: &mut [f32]) -> Result<()> {
        self.inspector.begin(0);
        let block = RENDER_BLOCK_SAMPLES;
        if signals > MAXIMUM_SIGNALS
            || input.len() != signals * block
            || output.len() != self.outputs * block
        {
            return fail(ErrorKind::InvalidArgument, "oar", "OAR PCM dimensions mismatch");
        }
        self.limiter_pending = true;
        let Some(selected) = self.metadata.at((block / 2) as u32, MAXIMUM_METADATA_AGE) else {
            output.fill(0.0);
            self.limiter.process(output);
            self.metadata.progress(block as u32);
            return Ok(());
        };
        let packet = selected.objects;
        let render_signals = signals.min(packet.signals.len());
        self.inspector.begin(render_signals);
        let identity = (selected.serial, selected.update.block);
        let changed = self.last_update != Some(identity);
        let trim = configure_trim(
            packet.dimensional_trim.as_ref(),
            self.trim_layout,
            (self.speakers & 4) != 0,
            self.automatic_trim_db,
        )?;
        let mut assignments = 0u32;
        for &bed in &packet.header.assignment.beds {
            assignments |= bed;
        }
        if changed {
            if let Some(bm) = &packet.bed_metadata {
                translate_bed_downmix(bm, assignments, &mut self.bed_downmix);
            } else {
                self.bed_downmix.enabled = false;
            }
        }
        output.fill(0.0);
        let ramp = ramp_blocks(selected.update.remaining_samples);
        let mut targets = [0.0f32; 16];
        debug_assert!(self.outputs <= targets.len());

        for signal in 0..render_signals {
            let assignment = packet.signals[signal];
            let object = &packet.element.objects[signal][selected.update.block];
            let active = !object.inactive;
            if changed && (signal >= self.previous_render_signals || (active && !self.active[signal])) {
                for g in &mut self.gains[signal] {
                    *g = GainState::default();
                }
            }
            if changed {
                self.active[signal] = active;
            }
            let bypass = packet
                .dimensional_trim
                .as_ref()
                .is_some_and(|t| t.bypass[signal]);
            if changed {
                let computed = if assignment.sig_type == 1 {
                    self.soundfield.render_gains(
                        packet.header.assignment.field_order - 1,
                        assignment.channel as usize,
                        object.gain,
                        active,
                        trim.mode,
                        bypass,
                        self.automatic_trim_db,
                    )?
                } else if assignment.sig_type == 0 && self.bed_downmix.enabled {
                    BedRouter::downmix_gains(
                        self.speakers,
                        assignment.channel as usize,
                        object,
                        &self.bed_downmix,
                        assignments,
                    )?
                } else if assignment.sig_type == 0 {
                    self.beds.gains(assignment.channel as usize, object, &trim, bypass)?
                } else {
                    self.objects.gains(object, &trim, bypass, false)?
                };
                targets[..self.outputs].copy_from_slice(&computed);
            } else {
                for spk in 0..self.outputs {
                    targets[spk] = self.gains[signal][spk].target;
                }
            }
            let raw_slice = &input[signal * block..(signal + 1) * block];
            let sig_slice = self.inspector.filter(signal, assignment, object, raw_slice);
            for spk in 0..self.outputs {
                let gain = &mut self.gains[signal][spk];
                let gain_changed = changed && targets[spk] != gain.target;
                if prepare_gain(gain, targets[spk], ramp, gain_changed) {
                    accumulate_block(sig_slice, &mut output[spk * block..(spk + 1) * block], gain);
                }
            }
        }
        self.last_update = Some(identity);
        self.previous_render_signals = render_signals;
        self.limiter.process(output);
        self.metadata.progress(block as u32);
        Ok(())
    }
}
