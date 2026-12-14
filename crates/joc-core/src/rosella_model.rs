//! Parser for Dolby `.personalized_headphone` JSON models (`rosella_coefficients`).
//!
//! Ported from JustOneCacophony (`rosella_model.cpp`, MIT License, Copyright 2026 TheM14).

use crate::json::{self, Value};
use crate::{fail, ErrorKind, Result};

const Q15: f32 = 1.0 / 32768.0;

#[derive(Clone, Copy, Default, Debug)]
pub struct RosellaDistanceProfile {
    pub bounds: [f32; 6],
    pub distance_scale_m: f32,
    pub inverse_distance_per_m: f32,
    pub axis_scales_internal: [f32; 3],
    pub minimum_normalized_radius: f32,
}

#[derive(Clone, Default, Debug)]
pub struct RosellaCaptureMetadata {
    pub name: String,
    pub label: String,
    pub capture_type: String,
    pub version: String,
    pub uuid: String,
}

#[derive(Clone, Default, Debug)]
pub struct RosellaModel {
    pub coefficient_version: String,
    pub room_model: String,
    pub capture: RosellaCaptureMetadata,
    pub sample_rate: i32,
    pub table_a_dimension: i32,
    pub table_a_option: i32,
    pub table_a_extra: i32,
    pub table_a_header_field: i32,
    pub table_a_header_25: i32,
    pub table_a_control: i32,
    pub field_exponent: i32,
    pub table_a_option_ids: Vec<i32>,
    pub table_a_option_values: Vec<f32>,
    pub table_a_scalar: f32,
    pub table_a_filter_16x64_padded: Vec<f32>,
    pub table_a_four_integers: [i32; 4],
    pub table_a_integer: i32,
    pub table_a_filter_8x64_padded: Vec<f32>,
    pub table_a_vector16: Vec<f32>,
    pub table_a_filter_4x64_padded: Vec<f32>,
    pub table_a_extra_indices: Vec<i32>,
    pub table_a_extra_fields_padded: Vec<f32>,
    pub table_a_extra_vectors: Vec<f32>,
    pub matrix_exponent: i32,
    pub matrix_left: Vec<f32>,
    pub matrix_right: Vec<f32>,
    pub vector_left: Vec<f32>,
    pub vector_right: Vec<f32>,
    pub field_left_padded: Vec<f32>,
    pub field_right_padded: Vec<f32>,
    pub field_left_odd_serialized_zero: bool,
    pub hybrid_flags: Vec<i32>,
    pub hybrid_values: Vec<f32>,
    pub model_scalars: [f32; 5],
    pub header_float_scalars: [f32; 2],
    pub header_integer_fields: [i32; 2],
    pub profiles: [RosellaDistanceProfile; 4],
    pub profile_tail: [f32; 8],
    pub post_fields: [i32; 3],
}

fn model_fail<T>(kind: ErrorKind, message: impl Into<String>) -> Result<T> {
    fail(kind, "render", message)
}

#[inline]
fn q15(value: i32) -> f32 {
    (value as f32) * Q15
}

#[inline]
fn q15_exp(value: i32, exponent: i32) -> f32 {
    let scale = 2.0f64.powi(exponent) as f32;
    q15(value) * scale
}

#[inline]
fn low16(value: i32) -> u16 {
    (value as u32 & 0xFFFF) as u16
}

fn parse_int_array(raw: &str) -> core::result::Result<Vec<i32>, String> {
    let bytes = raw.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() && bytes[pos] != b'[' {
        pos += 1;
    }
    if pos == bytes.len() {
        return Err("rosella_coefficients must be a JSON array".into());
    }
    pos += 1;
    let mut out = Vec::with_capacity(16384);
    while pos < bytes.len() {
        while pos < bytes.len()
            && matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n' | b',')
        {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        if bytes[pos] == b']' {
            return Ok(out);
        }
        let negative = bytes[pos] == b'-';
        if negative {
            pos += 1;
        }
        if pos >= bytes.len() || !bytes[pos].is_ascii_digit() {
            return Err("rosella_coefficients contains a non-integer value".into());
        }
        let mut value: i64 = 0;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            value = value * 10 + i64::from(bytes[pos] - b'0');
            if value > (1i64 << 40) {
                return Err("rosella_coefficients value is out of range".into());
            }
            pos += 1;
        }
        if pos < bytes.len() && matches!(bytes[pos], b'.' | b'e' | b'E') {
            return Err("rosella_coefficients contains a non-integer value".into());
        }
        if negative {
            value = -value;
        }
        if value < i64::from(i32::MIN) || value > i64::from(i32::MAX) {
            return Err("rosella_coefficients value is outside signed int32".into());
        }
        out.push(value as i32);
    }
    Err("rosella_coefficients array is truncated".into())
}

struct RpHeader {
    checksum_valid: bool,
    table_a_present: bool,
    table_b_present: bool,
    table_c_present: bool,
    table_a_dimension: i32,
    table_a_option: i32,
    table_a_extra: i32,
    table_b_dimension: i32,
    table_b_extra: i32,
    table_b_groups: i32,
    active_lanes: usize,
}

fn inspect_rp(lanes: &[i32]) -> Result<RpHeader> {
    if lanes.len() < 5 {
        return model_fail(ErrorKind::HrtfFormat, "Rosella rp must contain whole int32 lanes");
    }
    if low16(lanes[0]) != 0x7072 {
        return model_fail(ErrorKind::HrtfFormat, "bad Rosella rp magic");
    }
    let stored_checksum = low16(lanes[1]);
    let table_a_present = low16(lanes[2]) != 0;
    let table_b_present = low16(lanes[3]) != 0;
    let table_c_present = low16(lanes[4]) != 0;
    let mut index = 5usize;
    let (table_a_dimension, table_a_option, table_a_extra) = if table_a_present {
        if lanes.len() < index + 5 {
            return model_fail(ErrorKind::HrtfFormat, "Rosella rp table A header is truncated");
        }
        let dim = i32::from(low16(lanes[index]));
        let opt = i32::from(low16(lanes[index + 1]));
        let extra = i32::from(low16(lanes[index + 2]));
        index += 5;
        (dim, opt, extra)
    } else {
        (77, 0, 0)
    };
    let (table_b_dimension, table_b_extra, table_b_groups) = if table_b_present {
        if !table_a_present {
            return model_fail(
                ErrorKind::HrtfFormat,
                "Rosella rp table B cannot be present without table A",
            );
        }
        if lanes.len() < index + 3 {
            return model_fail(ErrorKind::HrtfFormat, "Rosella rp table B header is truncated");
        }
        let dim = i32::from(low16(lanes[index]));
        let extra = i32::from(low16(lanes[index + 1]));
        let groups = i32::from(low16(lanes[index + 2]));
        index += 3;
        (dim, extra, groups)
    } else {
        (0, 0, 0)
    };
    let table_c_dimension = if table_c_present {
        if lanes.len() < index + 1 {
            return model_fail(ErrorKind::HrtfFormat, "Rosella rp table C header is truncated");
        }
        let dim = i32::from(low16(lanes[index]));
        index += 1;
        dim
    } else {
        0
    };
    let payload_words = (index as i64 - 2)
        + if table_b_present {
            i64::from(table_b_dimension)
                + 380 * i64::from(table_b_groups)
                + i64::from(table_b_extra)
                + 79
        } else {
            0
        }
        + if table_a_present {
            171 * i64::from(table_a_extra)
                + 79
                + 2 * (i64::from(table_a_option) + 14 * i64::from(table_a_dimension))
        } else {
            0
        }
        + 11
        + if table_c_present {
            314 * i64::from(table_c_dimension) + 1
        } else {
            0
        };
    if payload_words < 0 {
        return model_fail(ErrorKind::HrtfFormat, "malformed Rosella rp header");
    }
    let active_lanes = (2 + payload_words) as usize;
    if lanes.len() < active_lanes {
        return model_fail(ErrorKind::HrtfFormat, "Rosella rp is truncated");
    }
    let mut computed: u32 = 0xA569;
    for &lane in &lanes[2..active_lanes] {
        computed ^= u32::from(low16(lane));
    }
    let computed_checksum = (computed & 0xFFFF) as u16;
    Ok(RpHeader {
        checksum_valid: computed_checksum == stored_checksum,
        table_a_present,
        table_b_present,
        table_c_present,
        table_a_dimension,
        table_a_option,
        table_a_extra,
        table_b_dimension,
        table_b_extra,
        table_b_groups,
        active_lanes,
    })
}

fn unpack_field(serialized: &[i32], directions: usize, exponent: i32) -> Vec<f32> {
    let mut padded = vec![0.0f32; 160 * directions];
    let stride8 = 8 * directions;
    let stride2 = 2 * directions;
    for source in 0..154 * directions {
        let group4 = (source % stride8) / stride2;
        let destination = (group4 & 3)
            + 4 * (source % stride2 + 2 * directions * (source / stride8 + (group4 >> 2)));
        padded[destination] = q15_exp(serialized[source], exponent);
    }
    padded
}

fn unpack_table_a_grid(
    serialized: &[i32],
    dimension: usize,
    serialized_rows: usize,
    padded_rows: usize,
    lane_group: usize,
) -> Vec<f32> {
    let mut padded = vec![0.0f32; padded_rows * dimension];
    let group_width = lane_group * 4;
    for source in 0..serialized_rows * dimension {
        let remainder = source % group_width;
        let destination = (remainder / lane_group)
            + 4 * (remainder % lane_group + (group_width / 4) * (source / group_width));
        padded[destination] = q15(serialized[source]);
    }
    padded
}

fn unpack_table_a_extra(serialized: &[i32]) -> Vec<f32> {
    let mut padded = vec![0.0f32; 160];
    for source in 0..154 {
        let remainder = source & 7;
        let destination = (remainder >> 1) + 4 * ((source & 1) + 2 * (source >> 3));
        padded[destination] = q15(serialized[source]);
    }
    padded
}

fn raw_member<'a>(members: &'a [json::Member], key: &str) -> Option<&'a str> {
    match json::find(members, key)?.value {
        Value::Raw(ref text) => Some(text.as_str()),
        _ => None,
    }
}

fn string_member(members: &[json::Member], key: &str) -> Option<String> {
    json::find(members, key)?.value.as_str().map(str::to_string)
}

pub fn load_personalized_headphone(data: &[u8]) -> Result<RosellaModel> {
    if data.is_empty() {
        return model_fail(ErrorKind::HrtfFormat, "empty personalized headphone model");
    }
    let text = core::str::from_utf8(data)
        .map_err(|_| crate::Error::new(ErrorKind::HrtfFormat, "render", "model is not valid UTF-8"))?;
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return model_fail(
            ErrorKind::NotSupported,
            "raw rp models are not supported; use a .personalized_headphone JSON",
        );
    }
    let root = json::parse_object(trimmed)
        .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "render", format!("invalid personalized headphone JSON: {e}")))?;
    let personalized_raw = raw_member(&root, "personalized_hrtf")
        .ok_or_else(|| crate::Error::new(ErrorKind::HrtfFormat, "render", "personalized_hrtf is missing"))?;
    let inner = json::parse_object(personalized_raw)
        .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "render", format!("invalid personalized_hrtf object: {e}")))?;
    let virtualizer_raw = raw_member(&inner, "virtualizer_parameters")
        .ok_or_else(|| crate::Error::new(ErrorKind::HrtfFormat, "render", "virtualizer_parameters is missing"))?;
    let parameters = json::parse_object(virtualizer_raw)
        .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "render", format!("invalid virtualizer_parameters: {e}")))?;
    let coefficients_raw = raw_member(&parameters, "rosella_coefficients")
        .ok_or_else(|| crate::Error::new(ErrorKind::HrtfFormat, "render", "rosella_coefficients is missing"))?;

    let mut model = RosellaModel::default();
    if let Some(version) = string_member(&parameters, "rosella_coefficients_version") {
        model.coefficient_version = version;
    }
    if let Some(room) = string_member(&parameters, "room_model") {
        model.room_model = room;
    }
    if let Some(capture_raw) = raw_member(&inner, "phrtf_capture_metadata") {
        if let Ok(fields) = json::parse_object(capture_raw) {
            if let Some(v) = string_member(&fields, "name") { model.capture.name = v; }
            if let Some(v) = string_member(&fields, "label") { model.capture.label = v; }
            if let Some(v) = string_member(&fields, "capture_type") { model.capture.capture_type = v; }
            if let Some(v) = string_member(&fields, "version") { model.capture.version = v; }
            if let Some(v) = string_member(&fields, "uuid") { model.capture.uuid = v; }
        }
    }

    let lanes = parse_int_array(coefficients_raw)
        .map_err(|e| crate::Error::new(ErrorKind::HrtfFormat, "render", e))?;
    let header = inspect_rp(&lanes)?;
    if !header.checksum_valid || header.active_lanes != lanes.len() {
        return model_fail(
            ErrorKind::HrtfFormat,
            "invalid or non-active Rosella rp coefficient sequence",
        );
    }
    if !header.table_a_present || !header.table_b_present || header.table_c_present {
        return model_fail(
            ErrorKind::NotSupported,
            "the renderer requires table A+B and no table C",
        );
    }
    if header.table_a_dimension != 64 || header.table_a_option != 3 {
        return model_fail(
            ErrorKind::NotSupported,
            "the renderer requires the observed 64-channel HQMF layout",
        );
    }
    if header.table_b_dimension != 20 || header.table_b_groups != 36 {
        return model_fail(
            ErrorKind::NotSupported,
            "the renderer requires 20 hybrid groups and 36 direction terms",
        );
    }

    let values = lanes.as_slice();
    let total = values.len();
    let mut position = 13usize;
    let extra = header.table_a_extra as usize;
    let option_count = header.table_a_option as usize;
    let dimension = header.table_a_dimension as usize;

    model.table_a_dimension = header.table_a_dimension;
    model.table_a_option = header.table_a_option;
    model.table_a_extra = header.table_a_extra;
    model.table_a_header_field = i32::from(low16(values[8]));
    model.table_a_header_25 = i32::from(low16(values[9]));
    model.table_a_control = i32::from(low16(values[position]));
    model.field_exponent = values[position];
    position += 1;

    model.table_a_option_ids = (0..option_count)
        .map(|i| i32::from(low16(values[position + i])))
        .collect();
    if model.table_a_option_ids.contains(&0) {
        return model_fail(ErrorKind::HrtfFormat, "Rosella allpass delay must be positive");
    }
    position += option_count;

    model.table_a_option_values = (0..option_count)
        .map(|i| q15(values[position + i]))
        .collect();
    position += option_count;

    model.table_a_scalar = q15(values[position]);
    if f64::from(model.table_a_scalar) >= 0.5 {
        return model_fail(ErrorKind::NotSupported, "alternate Rosella table-A room mode");
    }
    position += 1;

    model.table_a_filter_16x64_padded =
        unpack_table_a_grid(&values[position..], dimension, 16, 20, 16);
    position += 16 * dimension;

    for i in 0..4 {
        model.table_a_four_integers[i] = i32::from(low16(values[position + i]));
        if model.table_a_four_integers[i] <= 0 {
            return model_fail(ErrorKind::HrtfFormat, "Rosella room delay must be positive");
        }
    }
    position += 4;

    model.table_a_integer = i32::from(low16(values[position]));
    position += 1;

    model.table_a_filter_8x64_padded =
        unpack_table_a_grid(&values[position..], dimension, 8, 10, 8);
    position += 8 * dimension;

    model.table_a_vector16 = (0..16).map(|i| q15(values[position + i])).collect();
    position += 16;

    model.table_a_filter_4x64_padded =
        unpack_table_a_grid(&values[position..], dimension, 4, 5, 4);
    position += 4 * dimension;

    model.table_a_extra_indices = (0..extra)
        .map(|i| i32::from(low16(values[position + i])))
        .collect();
    position += extra;

    model.table_a_extra_fields_padded = Vec::with_capacity(extra * 160);
    for _ in 0..extra {
        model
            .table_a_extra_fields_padded
            .extend_from_slice(&unpack_table_a_extra(&values[position..]));
        position += 154;
    }

    model.table_a_extra_vectors = Vec::with_capacity(extra * 16);
    for _ in 0..extra {
        for lane in 0..16 {
            model.table_a_extra_vectors.push(q15(values[position + lane]));
        }
        position += 16;
    }

    let table_b_start = position;
    if table_b_start != 13 + 1821 + 171 * extra {
        return model_fail(ErrorKind::HrtfFormat, "Rosella table-A parser lost its place");
    }

    model.sample_rate = 2 * i32::from(low16(values[position]));
    position += 1;
    model.matrix_exponent = values[position];
    position += 1;

    let matrix_count = 36 * 36;
    model.matrix_left = (0..matrix_count)
        .map(|i| q15_exp(values[position + i], model.matrix_exponent))
        .collect();
    position += matrix_count;
    model.matrix_right = (0..matrix_count)
        .map(|i| q15_exp(values[position + i], model.matrix_exponent))
        .collect();
    position += matrix_count;

    model.vector_left = (0..36)
        .map(|i| q15_exp(values[position + i], model.matrix_exponent))
        .collect();
    position += 36;
    model.vector_right = (0..36)
        .map(|i| q15_exp(values[position + i], model.matrix_exponent))
        .collect();
    position += 36;

    let serialized_count = 154 * 36;
    model.field_left_padded = unpack_field(&values[position..], 36, model.field_exponent);
    let mut odd_zero = true;
    for idx in (1..serialized_count).step_by(2) {
        if q15_exp(values[position + idx], model.field_exponent).abs() > 1.0e-6 {
            odd_zero = false;
            break;
        }
    }
    model.field_left_odd_serialized_zero = odd_zero;
    position += serialized_count;
    model.field_right_padded = unpack_field(&values[position..], 36, model.field_exponent);
    position += serialized_count;

    model.hybrid_flags = Vec::with_capacity(20);
    let mut active_hybrid = 0i32;
    for i in 0..20 {
        let flag = i32::from(low16(values[position + i]));
        if flag == 1 {
            active_hybrid += 1;
        }
        model.hybrid_flags.push(flag);
    }
    position += 20;
    if active_hybrid != header.table_b_extra {
        return model_fail(ErrorKind::HrtfFormat, "hybrid value count does not match the header");
    }
    model.hybrid_values = (0..active_hybrid as usize)
        .map(|i| q15(values[position + i]))
        .collect();
    position += active_hybrid as usize;

    for i in 0..5 {
        model.model_scalars[i] = q15(values[position + i]);
    }
    position += 5;

    let expected_tail = table_b_start
        + (header.table_b_dimension + 380 * header.table_b_groups + header.table_b_extra + 79)
            as usize;
    if position != expected_tail {
        return model_fail(ErrorKind::HrtfFormat, "Rosella table-B parser lost its place");
    }

    model.header_float_scalars[0] = q15(values[position]);
    model.header_float_scalars[1] = q15(values[position + 1]) * 16.0;
    model.header_integer_fields[0] = values[position + 2];
    model.header_integer_fields[1] = i32::from(low16(values[position + 3]));
    position += 4;

    for profile in 0..4 {
        let mut parsed = RosellaDistanceProfile::default();
        for i in 0..6 {
            parsed.bounds[i] = q15(values[position + i]);
        }
        position += 6;
        parsed.distance_scale_m = q15_exp(values[position], values[position + 1]);
        position += 2;
        parsed.inverse_distance_per_m = q15(values[position]);
        parsed.axis_scales_internal[0] = q15(values[position + 1]);
        parsed.axis_scales_internal[1] = q15(values[position + 2]);
        parsed.axis_scales_internal[2] = q15(values[position + 3]);
        parsed.minimum_normalized_radius = q15(values[position + 4]);
        position += 5;
        model.profiles[profile] = parsed;
    }

    for i in 0..8 {
        model.profile_tail[i] = q15(values[position + i]);
    }
    position += 8;

    model.post_fields.copy_from_slice(&values[position..position + 3]);
    position += 3;

    if position != total {
        return model_fail(ErrorKind::HrtfFormat, "unparsed Rosella coefficient lanes");
    }
    if model.sample_rate != 48000 {
        return model_fail(
            ErrorKind::HrtfFormat,
            format!("Rosella model sample rate must be 48000, got {}", model.sample_rate),
        );
    }
    Ok(model)
}
