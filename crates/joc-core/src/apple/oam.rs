//! Apple OAM（Object Audio Metadata，EMDF ID 11）完整比特流解析器与时间队列。
//!
//! 移植自 PR #18 `vendor/apple-spatial/audio/oam/`，保留原生 Q15 定点坐标、床位元数据、
//! 维度修剪（Dimensional Trim）、耳机元数据、对象描述与扩展位置精修。

use std::collections::VecDeque;

use crate::{fail, ErrorKind, Result};

pub const LFE_ASSIGNMENT: u32 = 8;
pub const DIMENSIONAL_TRIM_LAYOUTS: usize = 9;
pub const DISABLED_TRIM_CODE: i32 = 16;
pub const UPDATE_SAMPLE_UNIT: u32 = 32;

const STANDARD_ASSIGNMENTS: [u32; 10] = [
    0x3, 0x4, 0x8, 0x30, 0xc0, 0x300, 0xc00, 0x3000, 0xc000, 0x10000,
];

const POSITION6: [i32; 64] = [
    0, 529, 1057, 1586, 2114, 2643, 3171, 3700, 4228, 4757, 5285, 5814, 6342, 6871, 7399, 7928,
    8456, 8985, 9513, 10042, 10570, 11099, 11627, 12156, 12684, 13213, 13741, 14270, 14798, 15327,
    15855, 16384, 16913, 17441, 17970, 18498, 19027, 19555, 20084, 20612, 21141, 21669, 22198,
    22726, 23255, 23783, 24312, 24840, 25369, 25897, 26426, 26954, 27483, 28011, 28540, 29068,
    29597, 30125, 30654, 31182, 31711, 32239, 32767, 32767,
];

const POSITION4: [i32; 16] = [
    0, 2185, 4369, 6554, 8738, 10923, 13107, 15292, 17476, 19661, 21845, 24030, 26214, 28399,
    30583, 32767,
];

const SIZE5: [i32; 32] = [
    0, 1057, 2114, 3171, 4228, 5285, 6342, 7399, 8456, 9513, 10570, 11627, 12684, 13741, 14798,
    15855, 16913, 17970, 19027, 20084, 21141, 22198, 23255, 24312, 25369, 26426, 27483, 28540,
    29597, 30654, 31711, 32767,
];

const PRIORITY: [i32; 32] = [
    0, 1024, 2048, 3072, 4096, 5120, 6144, 7168, 8192, 9216, 10240, 11264, 12288, 13312, 14336,
    15360, 16384, 17408, 18432, 19456, 20480, 21504, 22528, 23552, 24576, 25600, 26624, 27648,
    28672, 29696, 30720, 31744,
];

const GAIN_DB: [i32; 65] = [
    14, 16, 18, 20, 23, 25, 28, 32, 36, 40, 45, 51, 57, 64, 72, 81, 91, 102, 115, 129, 145, 163,
    182, 205, 230, 258, 289, 325, 365, 409, 459, 515, 578, 649, 728, 817, 916, 1028, 1154, 1295,
    1453, 1630, 1829, 2052, 2303, 2584, 2899, 3253, 3650, 4096, 4595, 5156, 5785, 6491, 7283, 8172,
    9169, 10288, 11544, 12952, 14533, 16306, 18296, 20528, 23033,
];

const FIELD_CHANNELS: [usize; 6] = [4, 8, 10, 14, 15, 30];

const RAMP_SAMPLES: [u32; 16] = [
    32, 64, 128, 256, 320, 480, 1000, 1001, 1024, 1600, 1601, 1602, 1920, 2000, 2002, 2048,
];

const OFFSET_TABLE: [u32; 4] = [8, 16, 18, 24];

const EXTENDED_POSITION_XY: [i32; 315] = [
    0, 0, 0, 106, 211, 317, 423, 529, 634, 740, 846, 951, 1057, 1163, 1268, 1374, 1480, 1586, 1691,
    1797, 1903, 2008, 2114, 2220, 2325, 2431, 2537, 2643, 2748, 2854, 2960, 3065, 3171, 3277, 3383,
    3488, 3594, 3700, 3805, 3911, 4017, 4122, 4228, 4334, 4440, 4545, 4651, 4757, 4862, 4968, 5074,
    5179, 5285, 5391, 5497, 5602, 5708, 5814, 5919, 6025, 6131, 6236, 6342, 6448, 6554, 6659, 6765,
    6871, 6976, 7082, 7188, 7294, 7399, 7505, 7611, 7716, 7822, 7928, 8033, 8139, 8245, 8351, 8456,
    8562, 8668, 8773, 8879, 8985, 9090, 9196, 9302, 9408, 9513, 9619, 9725, 9830, 9936, 10042,
    10148, 10253, 10359, 10465, 10570, 10676, 10782, 10887, 10993, 11099, 11205, 11310, 11416,
    11522, 11627, 11733, 11839, 11944, 12050, 12156, 12262, 12367, 12473, 12579, 12684, 12790,
    12896, 13001, 13107, 13213, 13319, 13424, 13530, 13636, 13741, 13847, 13953, 14059, 14164,
    14270, 14376, 14481, 14587, 14693, 14798, 14904, 15010, 15116, 15221, 15327, 15433, 15538,
    15644, 15750, 15855, 15961, 16067, 16173, 16278, 16384, 16490, 16595, 16701, 16807, 16913,
    17018, 17124, 17230, 17335, 17441, 17547, 17652, 17758, 17864, 17970, 18075, 18181, 18287,
    18392, 18498, 18604, 18709, 18815, 18921, 19027, 19132, 19238, 19344, 19449, 19555, 19661,
    19767, 19872, 19978, 20084, 20189, 20295, 20401, 20506, 20612, 20718, 20824, 20929, 21035,
    21141, 21246, 21352, 21458, 21563, 21669, 21775, 21881, 21986, 22092, 22198, 22303, 22409,
    22515, 22620, 22726, 22832, 22938, 23043, 23149, 23255, 23360, 23466, 23572, 23678, 23783,
    23889, 23995, 24100, 24206, 24312, 24417, 24523, 24629, 24735, 24840, 24946, 25052, 25157,
    25263, 25369, 25474, 25580, 25686, 25792, 25897, 26003, 26109, 26214, 26320, 26426, 26532,
    26637, 26743, 26849, 26954, 27060, 27166, 27271, 27377, 27483, 27589, 27694, 27800, 27906,
    28011, 28117, 28223, 28328, 28434, 28540, 28646, 28751, 28857, 28963, 29068, 29174, 29280,
    29385, 29491, 29597, 29703, 29808, 29914, 30020, 30125, 30231, 30337, 30443, 30548, 30654,
    30760, 30865, 30971, 31077, 31182, 31288, 31394, 31500, 31605, 31711, 31817, 31922, 32028,
    32134, 32239, 32345, 32451, 32557, 32662, 32767, 32767, 32767,
];

const EXTENDED_POSITION_Z: [i32; 80] = [
    -874, -437, 0, 437, 874, 1311, 1748, 2185, 2621, 3058, 3495, 3932, 4369, 4806, 5243, 5680,
    6117, 6554, 6991, 7427, 7864, 8301, 8738, 9175, 9612, 10049, 10486, 10923, 11360, 11796, 12233,
    12670, 13107, 13544, 13981, 14418, 14855, 15292, 15729, 16166, 16602, 17039, 17476, 17913,
    18350, 18787, 19224, 19661, 20098, 20535, 20972, 21408, 21845, 22282, 22719, 23156, 23593,
    24030, 24467, 24904, 25341, 25777, 26214, 26651, 27088, 27525, 27962, 28399, 28836, 29273,
    29710, 30147, 30583, 31020, 31457, 31894, 32331, 32767, 32767, 32767,
];

struct PayloadBits<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> PayloadBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn position(&self) -> usize {
        self.bit_pos
    }

    fn remaining(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.bit_pos)
    }

    fn read(&mut self, count: usize) -> Result<u32> {
        if count > 32 || count > self.remaining() {
            return fail(ErrorKind::BitstreamTruncated, "oam", "OAM bitstream truncated");
        }
        let mut value = 0u32;
        for _ in 0..count {
            let byte = self.data[self.bit_pos >> 3];
            let bit = (byte >> (7 - (self.bit_pos & 7))) & 1;
            value = (value << 1) | u32::from(bit);
            self.bit_pos += 1;
        }
        Ok(value)
    }
}

fn oam_err<T>(msg: impl Into<String>) -> Result<T> {
    fail(ErrorKind::OamdSyntax, "oam", msg)
}

fn expand_assignment(standard: u32) -> u32 {
    let mut result = 0u32;
    for (i, &mask) in STANDARD_ASSIGNMENTS.iter().enumerate() {
        if (standard & (1u32 << i)) != 0 {
            result |= mask;
        }
    }
    result
}

#[derive(Clone, Debug, Default)]
pub struct ProgramAssignment {
    pub dynamic_objects: usize,
    pub bed_flag: bool,
    pub beds: Vec<u32>,
    pub field_order: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Header {
    pub declared_objects: usize,
    pub assignment: ProgramAssignment,
    pub alternate_elements: bool,
    pub elements: usize,
    pub consumed_bits: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SignalAssignment {
    /// 0 = bed，1 = ISF 声场，2 = 动态对象
    pub sig_type: u32,
    pub channel: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct ObjectBlock {
    pub inactive: bool,
    pub gain: i32,
    pub priority: i32,
    pub position: [i32; 3],
    pub zone: u32,
    pub zone_flag: bool,
    pub size_mode: u32,
    pub size: [i32; 3],
    pub divergence: bool,
    pub divergence_amount: i32,
    pub divergence_mode: u32,
    pub snap: bool,
    pub render_divergence: i32,
}

impl Default for ObjectBlock {
    fn default() -> Self {
        Self {
            inactive: false,
            gain: 0,
            priority: 0,
            position: [16384, 16384, 0],
            zone: 0,
            zone_flag: true,
            size_mode: 0,
            size: [0; 3],
            divergence: false,
            divergence_amount: 0,
            divergence_mode: 0,
            snap: false,
            render_divergence: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ObjectTiming {
    pub offset_code: u32,
    pub ramp_samples: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ObjectElement {
    pub offset: u32,
    pub per_object_flag: bool,
    pub field5: u32,
    pub timing: Vec<ObjectTiming>,
    pub objects: Vec<Vec<ObjectBlock>>,
}

#[derive(Clone, Copy, Debug)]
pub struct TrimConfiguration {
    pub automatic: bool,
    pub codes: [i32; 5],
}

impl Default for TrimConfiguration {
    fn default() -> Self {
        Self {
            automatic: true,
            codes: [DISABLED_TRIM_CODE, DISABLED_TRIM_CODE, DISABLED_TRIM_CODE, 0, 0],
        }
    }
}

#[derive(Clone, Debug)]
pub struct DimensionalTrim {
    pub mode: u32,
    pub reserved: u32,
    pub configuration_mode: u32,
    pub layouts: [TrimConfiguration; DIMENSIONAL_TRIM_LAYOUTS],
    pub bypass: Vec<bool>,
}

impl Default for DimensionalTrim {
    fn default() -> Self {
        Self {
            mode: 1,
            reserved: 0,
            configuration_mode: 0,
            layouts: [TrimConfiguration::default(); DIMENSIONAL_TRIM_LAYOUTS],
            bypass: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HeadphoneBlock {
    pub render_mode: u32,
    pub head_tracking_disabled: bool,
}

impl Default for HeadphoneBlock {
    fn default() -> Self {
        Self { render_mode: 0, head_tracking_disabled: true }
    }
}

#[derive(Clone, Debug, Default)]
pub struct HeadphoneElement {
    pub mode: u32,
    pub blocks: usize,
    pub objects: Vec<Vec<HeadphoneBlock>>,
}

#[derive(Clone, Debug, Default)]
pub struct ObjectDescription {
    pub blocks: usize,
    pub dialogue: Vec<Vec<u32>>,
}

#[derive(Clone, Debug)]
pub struct BedObjectMetadata {
    pub codes: [u32; 25],
}

impl Default for BedObjectMetadata {
    fn default() -> Self {
        Self {
            codes: [0, 4, 4, 4, 4, 32, 0, 2, 4, 9, 4, 9, 9, 4, 9, 4, 9, 9, 4, 9, 4, 9, 9, 4, 4],
        }
    }
}

impl BedObjectMetadata {
    pub fn enabled(&self) -> bool {
        self.codes[0] != 0
    }
}

#[derive(Clone, Debug, Default)]
pub struct InspectedObjects {
    pub header: Header,
    pub signals: Vec<SignalAssignment>,
    pub element: ObjectElement,
    pub dimensional_trim: Option<DimensionalTrim>,
    pub headphone: Option<HeadphoneElement>,
    pub description: Option<ObjectDescription>,
    pub bed_metadata: Option<BedObjectMetadata>,
}

fn read_program_assignment(bits: &mut PayloadBits<'_>, objects: usize) -> Result<ProgramAssignment> {
    let mut result = ProgramAssignment::default();
    if bits.read(1)? != 0 {
        let lfe = bits.read(1)? != 0;
        let lfe_u = usize::from(lfe);
        if objects < lfe_u {
            return oam_err("Invalid OAM object count");
        }
        result.dynamic_objects = objects - lfe_u;
        if lfe {
            result.beds.push(LFE_ASSIGNMENT);
        }
        return Ok(result);
    }
    let flags = bits.read(4)?;
    if flags == 8 {
        return oam_err("Invalid OAM program assignment");
    }
    if (flags & 1) != 0 {
        result.bed_flag = bits.read(1)? != 0;
        let count = if bits.read(1)? != 0 { bits.read(3)? as usize + 2 } else { 1 };
        for _ in 0..count {
            let mask = if bits.read(1)? != 0 {
                LFE_ASSIGNMENT
            } else if bits.read(1)? != 0 {
                expand_assignment(bits.read(10)?)
            } else {
                bits.read(17)?
            };
            result.beds.push(mask);
        }
    }
    if (flags & 2) != 0 {
        result.field_order = bits.read(3)? as usize + 1;
        if result.field_order > 6 {
            return oam_err("Invalid OAM field order");
        }
    }
    if (flags & 4) != 0 {
        let mut count = bits.read(5)? as usize;
        if count == 31 {
            count += bits.read(7)? as usize;
        }
        result.dynamic_objects = count + 1;
    }
    if (flags & 8) != 0 {
        let bytes = bits.read(4)? as usize + 1;
        for _ in 0..bytes {
            bits.read(8)?;
        }
    }
    Ok(result)
}

fn read_header(bits: &mut PayloadBits<'_>, capacity: usize) -> Result<Header> {
    let mut version = bits.read(2)?;
    if version == 3 {
        version += bits.read(3)?;
    }
    if version != 0 {
        return oam_err("Unsupported OAM version");
    }
    let mut count = bits.read(5)? as usize;
    if count == 31 {
        count += bits.read(7)? as usize;
    }
    let declared_objects = count + 1;
    if declared_objects > capacity {
        return oam_err("OAM capacity exceeded");
    }
    let assignment = read_program_assignment(bits, declared_objects)?;
    let alternate_elements = bits.read(1)? != 0;
    let mut elements = bits.read(4)? as usize;
    if elements == 15 {
        elements += bits.read(5)? as usize;
    }
    Ok(Header {
        declared_objects,
        assignment,
        alternate_elements,
        elements,
        consumed_bits: bits.position(),
    })
}

fn read_element_byte_count(bits: &mut PayloadBits<'_>) -> Result<usize> {
    let mut value = 0usize;
    for _ in 0..4 {
        value += bits.read(4)? as usize;
        if bits.read(1)? == 0 {
            return Ok(value + 1);
        }
        value = (value + 1) << 4;
    }
    oam_err("OAM element length exceeds four groups")
}

fn apply_assignment(p: &ProgramAssignment, capacity: usize) -> Result<Vec<SignalAssignment>> {
    let mut result = Vec::new();
    let mut append = |sig_type: u32, channel: u32| -> Result<()> {
        if result.len() >= capacity {
            return oam_err("OAM program exceeds capacity");
        }
        result.push(SignalAssignment { sig_type, channel });
        Ok(())
    };
    for &bed in &p.beds {
        for bit in 0..17u32 {
            if (bed & (1u32 << bit)) != 0 {
                append(0, bit)?;
            }
        }
    }
    if p.field_order != 0 {
        for i in 0..FIELD_CHANNELS[p.field_order - 1] {
            append(1, i as u32)?;
        }
    }
    for _ in 0..p.dynamic_objects {
        append(2, 0)?;
    }
    Ok(result)
}

fn read_object_element(bits: &mut PayloadBits<'_>, signals: &[SignalAssignment]) -> Result<ObjectElement> {
    let mut out = ObjectElement::default();
    match bits.read(2)? {
        0 => {}
        1 => out.offset = OFFSET_TABLE[bits.read(2)? as usize],
        2 => out.offset = bits.read(5)?,
        _ => return oam_err("Invalid OAM timing selector"),
    }
    let blocks = bits.read(3)? as usize + 1;
    out.timing.reserve(blocks);
    for _ in 0..blocks {
        let offset_code = bits.read(6)?;
        let ramp_samples = match bits.read(2)? {
            0 => 0,
            1 => 512,
            2 => 1536,
            3 => {
                if bits.read(1)? != 0 {
                    RAMP_SAMPLES[bits.read(4)? as usize]
                } else {
                    bits.read(11)?
                }
            }
            _ => unreachable!(),
        };
        out.timing.push(ObjectTiming { offset_code, ramp_samples });
    }
    out.per_object_flag = bits.read(1)? != 0;
    if !out.per_object_flag {
        out.field5 = bits.read(5)?;
    }
    out.objects.reserve(signals.len());
    for object in 0..signals.len() {
        let mut decoded: Vec<ObjectBlock> = Vec::with_capacity(blocks);
        let (mut x, mut y, mut z) = (0i32, 0i32, 0i32);
        for block in 0..blocks {
            let mut value = ObjectBlock { inactive: bits.read(1)? != 0, ..ObjectBlock::default() };
            let basic = if value.inactive {
                0
            } else if block == 0 {
                1
            } else {
                bits.read(2)?
            };
            let mut mask = match basic {
                1 => 3,
                3 => bits.read(2)?,
                _ => 0,
            };
            if basic >= 2 {
                let Some(prev) = decoded.last() else {
                    return oam_err("OAM update without prior block");
                };
                value.gain = prev.gain;
                value.priority = prev.priority;
            }
            if (mask & 1) != 0 {
                match bits.read(2)? {
                    0 => value.gain = 4096,
                    1 => value.gain = 0,
                    2 => {
                        let code = bits.read(6)? as i32;
                        let db = ((if code >= 15 { 14 } else { 15 }) - code).clamp(-49, 15);
                        value.gain = GAIN_DB[(db + 49) as usize];
                    }
                    3 => {
                        value.gain = if object == 0 {
                            4096
                        } else {
                            let prev_obj = &out.objects[object - 1][block];
                            if prev_obj.inactive { 0 } else { prev_obj.gain }
                        };
                    }
                    _ => unreachable!(),
                }
            }
            if (mask & 2) != 0 {
                value.priority = if bits.read(1)? != 0 {
                    32767
                } else {
                    PRIORITY[bits.read(5)? as usize]
                };
            }
            let spatial = if value.inactive || signals[object].sig_type != 2 {
                0
            } else if block == 0 {
                1
            } else {
                bits.read(2)?
            };
            mask = match spatial {
                1 => 15,
                3 => bits.read(4)?,
                _ => 0,
            };
            if spatial >= 2 {
                let Some(prev) = decoded.last().copied() else {
                    return oam_err("OAM spatial update without prior block");
                };
                let (gain, priority, inactive) = (value.gain, value.priority, value.inactive);
                value = prev;
                value.gain = gain;
                value.priority = priority;
                value.inactive = inactive;
            } else if spatial == 0 {
                x = 31;
                y = 31;
                z = 0;
            }
            if (mask & 1) != 0 {
                let differential = block != 0 && bits.read(1)? != 0;
                if differential {
                    let mut delta = || -> Result<i32> {
                        let v = bits.read(3)? as i32;
                        Ok(if v < 4 { v } else { v - 8 })
                    };
                    x += delta()?;
                    y += delta()?;
                    z += delta()?;
                } else {
                    x = bits.read(6)? as i32;
                    y = bits.read(6)? as i32;
                    let positive = bits.read(1)? != 0;
                    z = bits.read(4)? as i32;
                    if !positive {
                        z = -z;
                    }
                }
                if bits.read(1)? != 0 && bits.read(1)? == 0 {
                    bits.read(4)?;
                }
            }
            x = x.clamp(0, 62);
            y = y.clamp(0, 62);
            z = z.clamp(-15, 15);
            value.position = [
                POSITION6[x as usize],
                POSITION6[y as usize],
                (if z < 0 { -1 } else { 1 }) * POSITION4[z.unsigned_abs() as usize],
            ];
            if (mask & 2) != 0 {
                value.zone = bits.read(3)?;
                if value.zone == 7 {
                    value.zone = 0;
                }
                value.zone_flag = bits.read(1)? != 0;
            }
            if (mask & 4) != 0 {
                value.size_mode = bits.read(2)?;
                if value.size_mode == 1 {
                    value.size[0] = SIZE5[bits.read(5)? as usize];
                } else if value.size_mode == 2 {
                    for axis in &mut value.size {
                        *axis = SIZE5[bits.read(5)? as usize];
                    }
                } else if value.size_mode == 3 {
                    value.size_mode = 0;
                }
            }
            if (mask & 8) != 0 {
                value.divergence = bits.read(1)? != 0;
                value.divergence_amount = 0;
                if value.divergence {
                    let code = bits.read(3)?;
                    value.divergence_amount = if code == 7 { 32767 } else { ((code + 1) * 4096) as i32 };
                    value.divergence_mode = bits.read(2)?;
                }
            }
            if spatial == 1 || spatial == 3 {
                value.snap = bits.read(1)? != 0;
            }
            if bits.read(1)? != 0 {
                let bytes = bits.read(4)? as usize + 1;
                for _ in 0..bytes {
                    bits.read(8)?;
                }
            }
            decoded.push(value);
        }
        out.objects.push(decoded);
    }
    Ok(out)
}

fn read_dimensional_trim(bits: &mut PayloadBits<'_>, signals: usize) -> Result<DimensionalTrim> {
    let mut out = DimensionalTrim { bypass: vec![false; signals], ..DimensionalTrim::default() };
    out.mode = bits.read(2)?;
    out.reserved = bits.read(2)?;
    out.configuration_mode = bits.read(2)?;
    if out.configuration_mode == 1 {
        for layout in &mut out.layouts {
            layout.automatic = false;
        }
    }
    if out.configuration_mode == 2 {
        for layout in &mut out.layouts {
            layout.automatic = bits.read(1)? != 0;
            if layout.automatic {
                continue;
            }
            if bits.read(1)? != 0 {
                continue;
            }
            let flags = bits.read(5)?;
            for i in 0..3 {
                if (flags & (1u32 << i)) != 0 {
                    let code = bits.read(4)?;
                    layout.codes[i] = if i != 0 && code < 4 { DISABLED_TRIM_CODE } else { code as i32 };
                }
            }
            for i in 3..5 {
                if (flags & (1u32 << i)) != 0 {
                    let positive = bits.read(1)? != 0;
                    let magnitude = bits.read(4)? as i32 + 1;
                    layout.codes[i] = if positive { magnitude } else { -magnitude };
                }
            }
        }
    }
    if bits.read(1)? != 0 {
        for slot in &mut out.bypass {
            *slot = bits.read(1)? != 0;
        }
    }
    Ok(out)
}

fn read_headphone_element(
    bits: &mut PayloadBits<'_>,
    signals: &[SignalAssignment],
) -> Result<HeadphoneElement> {
    let mode = bits.read(3)?;
    let blocks = bits.read(3)? as usize + 1;
    if mode > 3 {
        return oam_err("Unsupported OAM headphone metadata mode");
    }
    let mut common = HeadphoneBlock::default();
    if mode == 1 || mode == 2 {
        common.render_mode = mode;
        common.head_tracking_disabled = bits.read(1)? != 0;
    }
    let mut objects: Vec<Vec<HeadphoneBlock>> = Vec::with_capacity(signals.len());
    let mut field_start = 0usize;
    for object in 0..signals.len() {
        if signals[object].sig_type == 1 && (object == 0 || signals[object - 1].sig_type != 1) {
            field_start = object;
        }
        let mut obj_blocks = Vec::with_capacity(blocks);
        for block in 0..blocks {
            let mut value = common;
            if mode == 3 {
                value.render_mode = bits.read(2)?;
                value.head_tracking_disabled = bits.read(1)? != 0;
                if signals[object].sig_type == 1 && field_start < object {
                    value = objects[field_start][block];
                }
            }
            obj_blocks.push(value);
        }
        objects.push(obj_blocks);
    }
    Ok(HeadphoneElement { mode, blocks, objects })
}

fn read_object_description(
    bits: &mut PayloadBits<'_>,
    signals: usize,
    expected_blocks: usize,
) -> Result<ObjectDescription> {
    let blocks = bits.read(3)? as usize + 1;
    if expected_blocks != 0 && expected_blocks != blocks {
        return oam_err("OAM description/object timing block mismatch");
    }
    let mut dialogue = vec![vec![0u32; blocks]; signals];
    if bits.read(1)? == 0 {
        return Ok(ObjectDescription { blocks, dialogue });
    }
    let mode = bits.read(2)?;
    if mode == 0 {
        for obj in &mut dialogue {
            for val in obj {
                *val = if bits.read(1)? != 0 { 1 } else { 2 };
            }
        }
    } else if mode == 1 {
        let extended = bits.read(1)? != 0;
        const INDICATIONS: [u32; 4] = [2, 1, 3, 0];
        for obj in &mut dialogue {
            for val in obj {
                let code = bits.read(2)? as usize;
                *val = INDICATIONS[code];
                if code == 2 && extended {
                    bits.read(5)?;
                }
            }
        }
    } else {
        let mut bytes = bits.read(5)? as usize + 1;
        if bits.read(1)? != 0 {
            let mut value = 0usize;
            let mut ended = false;
            for _ in 0..3 {
                value += bits.read(2)? as usize;
                if bits.read(1)? == 0 {
                    ended = true;
                    break;
                }
                value = (value + 1) << 2;
            }
            if !ended {
                return oam_err("OAM description length exceeds three groups");
            }
            bytes += value + 1;
        }
        for _ in 0..bytes {
            bits.read(8)?;
        }
    }
    Ok(ObjectDescription { blocks, dialogue })
}

fn read_object_extension(
    bits: &mut PayloadBits<'_>,
    signals: &[SignalAssignment],
    element: &mut ObjectElement,
) -> Result<()> {
    const AMOUNTS: [i32; 64] = [
        0, 0, 66, 117, 209, 331, 467, 659, 829, 1042, 1309, 1643, 2059, 2302, 2573, 2872, 3202,
        3564, 3960, 4391, 4856, 5354, 5882, 6437, 7014, 7605, 8204, 8803, 9394, 9970, 10524, 11051,
        11548, 12011, 12441, 12835, 13197, 13525, 13823, 14092, 14335, 14553, 14748, 14924, 15081,
        15221, 15347, 15459, 15559, 15649, 15728, 15799, 15863, 15970, 16055, 16123, 16176, 16219,
        16267, 16301, 16332, 16355, 16368, 16384,
    ];
    const CODES: [usize; 4] = [26, 29, 32, 63];

    if bits.read(1)? != 0 {
        for (object, sig) in signals.iter().enumerate() {
            let Some(blocks) = element.objects.get_mut(object) else {
                return oam_err("OAM extension object index out of range");
            };
            for block in 0..blocks.len() {
                blocks[block].render_divergence = 0;
                if blocks[block].inactive || sig.sig_type != 2 {
                    continue;
                }
                if bits.read(1)? == 0 {
                    continue;
                }
                match bits.read(2)? {
                    0 => blocks[block].render_divergence = AMOUNTS[CODES[bits.read(2)? as usize]],
                    1 => {
                        blocks[block].render_divergence =
                            if block != 0 { blocks[block - 1].render_divergence } else { 0 };
                    }
                    2 => blocks[block].render_divergence = AMOUNTS[bits.read(6)? as usize],
                    3 => {
                        bits.read(6)?;
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    if bits.read(1)? != 0 {
        const REFINEMENTS: [i32; 4] = [1, 2, -1, -2];
        for (object, sig) in signals.iter().enumerate() {
            let Some(blocks) = element.objects.get_mut(object) else {
                return oam_err("OAM extension object index out of range");
            };
            for value in blocks.iter_mut() {
                if value.inactive || sig.sig_type != 2 || bits.read(1)? == 0 {
                    continue;
                }
                let mask = bits.read(3)?;
                if mask == 0 {
                    continue;
                }
                let mut delta = [0i32; 3];
                for axis in 0..3 {
                    if (mask & (1u32 << axis)) != 0 {
                        delta[axis] = REFINEMENTS[bits.read(2)? as usize];
                    }
                }
                let xy_code = |q15: i32| -> i32 {
                    let centered = q15 - 16384;
                    let magnitude = (centered.abs() * 62 + 16384) >> 15;
                    31 + if centered < 0 { -magnitude } else { magnitude }
                };
                let z_sign = if value.position[2] < 0 { -1 } else { 1 };
                let z_code = (value.position[2].abs().min(32767) * 15 + 16384) >> 15;
                let ix = 5 * xy_code(value.position[0]) + 2 + delta[0];
                let iy = 5 * xy_code(value.position[1]) + 2 + delta[1];
                let iz = 5 * z_code + z_sign * delta[2] + 2;
                let Some(&px) = usize::try_from(ix).ok().and_then(|i| EXTENDED_POSITION_XY.get(i)) else {
                    return oam_err("OAM extended X position out of range");
                };
                let Some(&py) = usize::try_from(iy).ok().and_then(|i| EXTENDED_POSITION_XY.get(i)) else {
                    return oam_err("OAM extended Y position out of range");
                };
                let Some(&pz) = usize::try_from(iz).ok().and_then(|i| EXTENDED_POSITION_Z.get(i)) else {
                    return oam_err("OAM extended Z position out of range");
                };
                value.position = [px, py, z_sign * pz];
            }
        }
    }
    Ok(())
}

fn read_bed_object_metadata(
    bits: &mut PayloadBits<'_>,
    assignment: &ProgramAssignment,
) -> Result<BedObjectMetadata> {
    let mut out = BedObjectMetadata::default();
    let c = &mut out.codes;
    c[0] = bits.read(1)?;
    if c[0] == 0 {
        return Ok(out);
    }
    let mut mask = 0u32;
    for &bed in &assignment.beds {
        mask |= bed;
    }
    const NX_GAIN: [u32; 8] = [0, 1, 2, 3, 4, 5, 6, 9];
    let first = bits.read(1)? != 0;
    if first {
        c[1] = NX_GAIN[bits.read(3)? as usize];
        c[3] = NX_GAIN[bits.read(3)? as usize];
        if c[3] < 2 {
            return oam_err("Invalid OAM bed downmix gain");
        }
    }
    let second = bits.read(1)? != 0;
    if second {
        c[2] = NX_GAIN[bits.read(3)? as usize];
        c[4] = NX_GAIN[bits.read(3)? as usize];
        if c[4] < 2 {
            return oam_err("Invalid OAM bed downmix gain");
        }
    }
    if first || second {
        c[6] = bits.read(2)?;
    }
    if (mask & 0x10008) != 0 && bits.read(1)? != 0 {
        c[5] = bits.read(5)?;
    }
    if bits.read(1)? == 0 {
        return Ok(out);
    }
    if (mask & 0xc000) != 0 && bits.read(1)? != 0 {
        c[7] = bits.read(3)? + 2;
    }
    if (mask & 0xc0) != 0 && bits.read(1)? != 0 {
        c[8] = bits.read(3)? + 2;
    }
    for (pair_mask, at) in [(0xc00u32, 9usize), (0x3000, 14), (0x300, 19)] {
        if (mask & pair_mask) == 0 {
            continue;
        }
        if bits.read(1)? != 0 {
            c[at] = 9;
            c[at + 1] = 9;
            c[at + 2] = 9;
            if bits.read(1)? != 0 {
                c[at] = bits.read(3)? + 2;
            } else {
                let first_flag = bits.read(1)? != 0;
                c[at + if first_flag { 1 } else { 2 }] = bits.read(3)? + 2;
            }
        }
        if bits.read(1)? != 0 {
            c[at + 3] = 9;
            c[at + 4] = 9;
            let first_flag = bits.read(1)? != 0;
            c[at + if first_flag { 3 } else { 4 }] = bits.read(3)? + 2;
        }
    }
    if (mask & 0x3300) != 0 && bits.read(1)? != 0 {
        c[24] = bits.read(3)? + 2;
    }
    Ok(out)
}

/// 解析 EMDF ID11 原始载荷为 Apple OAR 使用的完整对象元数据。
pub fn inspect_object_payload(payload: &[u8], capacity: usize) -> Result<InspectedObjects> {
    let mut bits = PayloadBits::new(payload);
    let header = read_header(&mut bits, capacity)?;
    let signals = apply_assignment(&header.assignment, capacity)?;
    let mut result = InspectedObjects { header, signals, ..InspectedObjects::default() };

    let mut found = false;
    let mut present = [false; 7];
    let mut decoded = [false; 7];

    for _ in 0..result.header.elements {
        let kind = bits.read(4)? as usize;
        let bytes = read_element_byte_count(&mut bits)?;
        let start = bits.position();
        if bytes > bits.remaining() / 8 {
            return oam_err("Truncated OAM element");
        }
        if (1..=6).contains(&kind) {
            present[kind] = true;
            let alternate = if result.header.alternate_elements { bits.read(4)? } else { 0 };
            bits.read(1)?;
            if alternate == 0 && !decoded[kind] {
                match kind {
                    1 if !found => {
                        result.element = read_object_element(&mut bits, &result.signals)?;
                        found = true;
                    }
                    2 => {
                        result.dimensional_trim =
                            Some(read_dimensional_trim(&mut bits, result.signals.len())?);
                    }
                    3 => {
                        result.headphone = Some(read_headphone_element(&mut bits, &result.signals)?);
                    }
                    4 => {
                        let expected = if found { result.element.timing.len() } else { 0 };
                        result.description =
                            Some(read_object_description(&mut bits, result.signals.len(), expected)?);
                    }
                    5 => {
                        if !found {
                            return oam_err("OAM extension precedes object element");
                        }
                        read_object_extension(&mut bits, &result.signals, &mut result.element)?;
                    }
                    6 => {
                        result.bed_metadata =
                            Some(read_bed_object_metadata(&mut bits, &result.header.assignment)?);
                    }
                    _ => {}
                }
            }
            if alternate == 0 {
                decoded[kind] = true;
            }
        }
        let end = start + bytes * 8;
        if bits.position() > end {
            return oam_err("OAM element exceeds declared length");
        }
        while bits.position() < end {
            bits.read(1)?;
        }
    }

    if !found {
        return oam_err("OAM object element absent");
    }
    for kind in 1..decoded.len() {
        if present[kind] && !decoded[kind] {
            return oam_err("OAM alternate element has no primary instance");
        }
    }
    if let Some(hp) = &result.headphone {
        if hp.blocks != result.element.timing.len() {
            return oam_err("OAM headphone/object timing block mismatch");
        }
    }
    if let Some(desc) = &result.description {
        if desc.blocks != result.element.timing.len() {
            return oam_err("OAM description/object timing block mismatch");
        }
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TimedUpdate {
    pub block: usize,
    pub sample: u32,
    pub ramp_samples: u32,
    pub remaining_samples: u32,
    pub ramp_active: bool,
}

pub fn update_for_sample(element: &ObjectElement, sample: u32) -> Option<TimedUpdate> {
    let mut result = None;
    for (i, timing) in element.timing.iter().enumerate() {
        let update = element.offset.wrapping_add(UPDATE_SAMPLE_UNIT.wrapping_mul(timing.offset_code));
        if update > sample {
            break;
        }
        let elapsed = sample - update;
        let ramp_active = elapsed <= timing.ramp_samples;
        let remaining_samples = if ramp_active { timing.ramp_samples - elapsed } else { 0 };
        result = Some(TimedUpdate {
            block: i,
            sample: update,
            ramp_samples: timing.ramp_samples,
            remaining_samples,
            ramp_active,
        });
    }
    result
}

struct QueuedPacket {
    timestamp: u32,
    objects: InspectedObjects,
    serial: u64,
}

pub struct Selection<'a> {
    pub objects: &'a InspectedObjects,
    pub update: TimedUpdate,
    pub serial: u64,
}

/// 对应 AudioCodecs `oamd_framer` 的定容时间顺序元数据队列（所有时间戳按 u32 算术）。
pub struct MetadataQueue {
    packets: VecDeque<QueuedPacket>,
    capacity: usize,
    origin: u32,
    next_serial: u64,
}

impl MetadataQueue {
    pub fn new(capacity: usize, origin: u32) -> Result<Self> {
        if capacity == 0 {
            return fail(ErrorKind::InvalidArgument, "oam", "Empty OAM packet capacity");
        }
        Ok(Self { packets: VecDeque::with_capacity(capacity), capacity, origin, next_serial: 0 })
    }

    pub fn reset(&mut self) {
        self.packets.clear();
        self.next_serial = 0;
    }

    pub fn add(&mut self, objects: InspectedObjects, offset: u32) {
        let timestamp = offset.wrapping_add(self.origin).wrapping_sub(1);
        while self.packets.back().is_some_and(|p| timestamp <= p.timestamp) {
            self.packets.pop_back();
        }
        if self.packets.len() == self.capacity {
            self.packets.pop_front();
        }
        let serial = self.next_serial;
        self.next_serial += 1;
        self.packets.push_back(QueuedPacket { timestamp, objects, serial });
    }

    pub fn progress(&mut self, samples: u32) {
        while self.packets.front().is_some_and(|p| p.timestamp < samples) {
            self.packets.pop_front();
        }
        for packet in &mut self.packets {
            packet.timestamp = packet.timestamp.wrapping_sub(samples);
        }
    }

    pub fn at(&self, sample: u32, maximum_age: u32) -> Option<Selection<'_>> {
        let time = self.origin.wrapping_add(sample).wrapping_sub(1);
        let mut candidate = self.packets.len();
        while candidate > 0 && self.packets[candidate - 1].timestamp > time {
            candidate -= 1;
        }
        if candidate == 0 || time.wrapping_sub(self.packets[candidate - 1].timestamp) > maximum_age {
            return None;
        }
        while candidate > 0 {
            candidate -= 1;
            let packet = &self.packets[candidate];
            if let Some(update) = update_for_sample(&packet.objects.element, time.wrapping_sub(packet.timestamp)) {
                return Some(Selection { objects: &packet.objects, update, serial: packet.serial });
            }
        }
        None
    }
}
