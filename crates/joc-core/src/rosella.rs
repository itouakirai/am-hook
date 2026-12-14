//! Dolby Rosella `.personalized_headphone` direct-object binaural renderer.
//!
//! Ported from JustOneCacophony (`rosella_renderer.cpp`, MIT License, Copyright 2026 TheM14),
//! adapted for low-latency real-time streaming: runs the recursive Table-A room model directly
//! slot-by-slot with pre-allocated scratch buffers (zero per-slot allocations, zero startup cost),
//! and supports the same interactive 3D controls (head rotation, walk, focus, height, per-object
//! solo/mute) and 8-slot crossfade as [`crate::binaural::BinauralRuntime`].

use crate::binaural::{Controls, Scene};
use crate::oamd::OamdUpdate;
use crate::rosella_filterbank::{
    RosellaFilterbank, BANDS as QMF_BANDS, HYBRID_BANDS, LATENCY_SAMPLES as ROSELLA_LATENCY,
};
use crate::rosella_model::{RosellaDistanceProfile, RosellaModel};
use crate::sofa_binaural::{self, Complex, RoomConstants};
use crate::timeline::OamdPositionTimeline;
use crate::{fail, ErrorKind, Result, BINAURAL_BLOCK_SAMPLES, FRAME_SAMPLES};

const SOURCE_COUNT: usize = 16;
const OBJECTS: usize = SOURCE_COUNT - 1;
const OUTPUT_CHANNELS: usize = 2;
const DIRECTION_TERMS: usize = 36;
const ROOM_BANDS: usize = 64;
const BLOCK_SLOTS: usize = BINAURAL_BLOCK_SAMPLES / QMF_BANDS; // 512 / 64 = 8
const ROOM_INPUT_GAIN: f64 = 0.70710677;
const CENTRE_EQUAL: f64 = 0.9998489618301392;
const CENTRE_ALTERNATE: f64 = 0.7070000171661377;
const LFE_POSITION: [f64; 3] = [0.0, 1.0, 0.0];
const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

// Fixed 16-band low-pass for the LFE channel (`rosella_direct._SPECIAL_LFE_LOW_16`).
const SPECIAL_LFE_LOW_BITS: [u32; 16] = [
    0x402695EA, 0x3FE75979, 0x3F28CAAA, 0xBCE1FB2E, 0xBDD8AF65, 0xBD8F426E, 0x3D996821, 0xBC16B3A0,
    0x3B64BAF1, 0xBC81ECFD, 0xBA3D892F, 0x3AF6A9F0, 0xB9DD1C5F, 0x380A193F, 0x38052059, 0x351BCB34,
];

#[inline]
fn c_add(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re + b.re, im: a.im + b.im }
}

#[inline]
fn c_mul(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re * b.re - a.im * b.im, im: a.re * b.im + a.im * b.re }
}

#[inline]
fn c_scale(a: Complex, s: f64) -> Complex {
    Complex { re: a.re * s, im: a.im * s }
}

#[inline]
fn rotate(matrix: &[[f64; 3]; 3], vector: &[f64; 3]) -> [f64; 3] {
    [
        matrix[0][0] * vector[0] + matrix[0][1] * vector[1] + matrix[0][2] * vector[2],
        matrix[1][0] * vector[0] + matrix[1][1] * vector[1] + matrix[1][2] * vector[2],
        matrix[2][0] * vector[0] + matrix[2][1] * vector[1] + matrix[2][2] * vector[2],
    ]
}

/// Maps `BinauralProfile` (`0 = Near, 1 = Mid, 2 = Far`) to Rosella's internal profile table index
/// (`1 = Near, 2 = Far, 3 = Mid`).
fn rosella_profile_index(binaural_profile: u32) -> usize {
    match binaural_profile {
        0 => 1, // Near
        2 => 2, // Far
        _ => 3, // Mid
    }
}

fn direction_basis(x: f64, y: f64, z: f64, out: &mut [f64; DIRECTION_TERMS]) {
    let yz = y * z;
    let x2 = x * x;
    let y2 = y * y;
    let x2m02 = x2 - 0.2;
    let xy = x * y;
    out[0] = 1.0;
    out[1] = x;
    out[2] = y;
    out[3] = z;
    out[4] = x2 - (1.0 / 3.0);
    out[5] = xy;
    out[6] = x * z;
    out[7] = y2 - (1.0 / 3.0);
    out[8] = yz;
    out[9] = (x2 - 0.6) * x;
    out[10] = x2m02 * y;
    out[11] = x2m02 * z;
    out[12] = (y2 - 0.2) * x;
    out[13] = yz * x;
    out[14] = (y2 - 0.6) * y;
    out[15] = (y2 - 0.2) * z;
    out[16] = x2 * x2 - 0.2;
    out[17] = xy * x2;
    out[18] = (x * z) * x2;
    out[19] = y2 * x2 - (1.0 / 15.0);
    out[20] = yz * x2;
    out[21] = x * y2 * y;
    out[22] = x * y2 * z;
    out[23] = y2 * y2 - 0.2;
    let x4 = x2 * x2;
    let x2y2 = y2 * x2;
    let y4 = y2 * y2;
    out[24] = yz * y2;
    out[25] = (x4 - (3.0 / 7.0)) * x;
    out[26] = (x4 - (3.0 / 35.0)) * y;
    out[27] = (x4 - (3.0 / 35.0)) * z;
    out[28] = (x2y2 - (3.0 / 35.0)) * x;
    out[29] = (x2 * z) * xy;
    out[30] = (x2y2 - (3.0 / 35.0)) * y;
    out[31] = (x2y2 - (1.0 / 35.0)) * z;
    out[32] = (y4 - (3.0 / 35.0)) * x;
    out[33] = (y2 * z) * xy;
    out[34] = (y4 - (3.0 / 7.0)) * y;
    out[35] = (y4 - (3.0 / 35.0)) * z;
}

fn logical_field(padded: &[f32]) -> Vec<f64> {
    let mut out = vec![0.0f64; HYBRID_BANDS * DIRECTION_TERMS * 2];
    for band in 0..HYBRID_BANDS {
        let block = band / 4;
        let lane = band % 4;
        for term in 0..DIRECTION_TERMS {
            for component in 0..2 {
                let source = lane + 4 * (term * 2 + component + 72 * block);
                out[(band * DIRECTION_TERMS + term) * 2 + component] =
                    if source < padded.len() { f64::from(padded[source]) } else { 0.0 };
            }
        }
    }
    out
}

#[inline]
fn round_away_from_zero(value: f64) -> f64 {
    if value >= 0.0 {
        (value + 0.5).floor()
    } else {
        (value - 0.5).ceil()
    }
}

fn q15_position(position: &[f64; 3]) -> [i32; 3] {
    let raw = [
        ((position[0] + 1.0) * 0.5).clamp(0.0, 1.0),
        ((1.0 - position[1]) * 0.5).clamp(0.0, 1.0),
        position[2].clamp(-1.0, 1.0),
    ];
    let mut encoded = [0i32; 3];
    for axis in 0..3 {
        encoded[axis] = round_away_from_zero(raw[axis] * 32768.0).min(32767.0) as i32;
    }
    encoded
}

struct ProfileGeometry {
    direction: [f64; 3],
    radius: f64,
    clamped: f64,
    alpha: f64,
}

fn profile_geometry(
    model: &RosellaModel,
    position: &[f64; 3],
    profile_index: usize,
) -> ProfileGeometry {
    let profile = &model.profiles[profile_index];
    let encoded = q15_position(position);
    let q_front = 1.0 - 2.0 * f64::from(encoded[1]) / 32768.0;
    let q_x = 2.0 * f64::from(encoded[0]) / 32768.0 - 1.0;
    let q_vertical = f64::from(encoded[2]) / 32768.0;
    let mut mapped_front = q_front;
    let mut mapped_lateral = -q_x;
    let mut mapped_vertical = q_vertical;
    if model.header_integer_fields[0] != 0 {
        if q_x == 0.0 && q_front == 0.0 {
            mapped_front = 0.0;
            mapped_lateral = 0.0;
            mapped_vertical = q_vertical;
        } else {
            let horizontal_max = q_x.abs().max(q_front.abs());
            let horizontal_norm = (q_x / horizontal_max) * (q_x / horizontal_max)
                + (q_front / horizontal_max) * (q_front / horizontal_max);
            let mut vertical_norm = 1.0;
            if q_vertical != 0.0 {
                let smaller = q_vertical.abs().min(horizontal_max);
                let larger = q_vertical.abs().max(horizontal_max);
                vertical_norm = 1.0 + (smaller / larger) * (smaller / larger);
            }
            let horizontal_factor = 1.0 / (horizontal_norm * vertical_norm).sqrt();
            let vertical_factor = 1.0 / vertical_norm.sqrt();
            mapped_front = q_front * horizontal_factor;
            mapped_lateral = -q_x * horizontal_factor;
            mapped_vertical = q_vertical * vertical_factor;
        }
    }
    let mut scaled = [
        mapped_front * f64::from(profile.axis_scales_internal[2]),
        mapped_lateral * f64::from(profile.axis_scales_internal[0]),
        mapped_vertical * f64::from(profile.axis_scales_internal[1]),
    ];
    let mut ray = 1.0f64;
    for axis in 0..3 {
        let value = scaled[axis];
        let lower = f64::from(profile.bounds[axis * 2]);
        let upper = f64::from(profile.bounds[axis * 2 + 1]);
        if value < lower {
            ray = ray.min(lower / value);
        } else if value > upper {
            ray = ray.min(upper / value);
        }
    }
    if ray < 1.0 {
        for v in &mut scaled {
            *v *= ray;
        }
    }
    let radius = (scaled[0] * scaled[0] + scaled[1] * scaled[1] + scaled[2] * scaled[2]).sqrt();
    let clamped = radius.max(f64::from(profile.minimum_normalized_radius));
    let alpha = radius / clamped;
    let mut direction = [1.0, 0.0, 0.0];
    if radius > 1.0e-30 {
        for axis in 0..3 {
            direction[axis] = scaled[axis] / radius;
        }
    }
    ProfileGeometry { direction, radius, clamped, alpha }
}

struct EarGeometry {
    basis_minus: [f64; DIRECTION_TERMS],
    basis_plus: [f64; DIRECTION_TERMS],
    path_minus: f64,
    path_plus: f64,
}

fn ear_geometry(
    model: &RosellaModel,
    profile: &RosellaDistanceProfile,
    direction: &[f64; 3],
    clamped: f64,
    offset: f64,
    correction: f64,
) -> EarGeometry {
    let x = direction[0];
    let y = direction[1];
    let z = direction[2];
    let inverse_distance = f64::from(profile.inverse_distance_per_m);
    let ear = offset * inverse_distance / clamped;
    let y_minus = y - ear;
    let y_plus = y + ear;
    let common = x * x + z * z;
    let length_minus = (y_minus * y_minus + common).sqrt();
    let length_plus = (y_plus * y_plus + common).sqrt();
    let mut result = EarGeometry {
        basis_minus: [0.0; DIRECTION_TERMS],
        basis_plus: [0.0; DIRECTION_TERMS],
        path_minus: length_minus * clamped,
        path_plus: length_plus * clamped,
    };
    direction_basis(
        x / length_minus,
        y_minus / length_minus,
        z / length_minus,
        &mut result.basis_minus,
    );
    direction_basis(
        x / length_plus,
        y_plus / length_plus,
        z / length_plus,
        &mut result.basis_plus,
    );
    if correction != 0.0 {
        let multiplier = 2.0 * correction * inverse_distance;
        let mut left = 0.0;
        let mut right = 0.0;
        for term in 0..DIRECTION_TERMS {
            left += f64::from(model.vector_left[term]) * result.basis_minus[term];
            right += f64::from(model.vector_right[term]) * result.basis_plus[term];
        }
        result.path_minus += left.max(0.0) * multiplier;
        result.path_plus += right.max(0.0) * multiplier;
    }
    result
}

fn phase_groups(model: &RosellaModel, delay_samples: f64) -> [Complex; HYBRID_BANDS] {
    let mut out = [Complex { re: 1.0, im: 0.0 }; HYBRID_BANDS];
    let mut current = Complex { re: 1.0, im: 0.0 };
    let mut step = Complex { re: 1.0, im: 0.0 };
    let mut value_index = 0usize;
    let count = model.hybrid_flags.len().min(HYBRID_BANDS);
    for band in 0..count {
        let flag = model.hybrid_flags[band];
        if flag != 2 {
            if flag == 1 {
                let angle = f64::from(model.hybrid_values[value_index]) * delay_samples;
                value_index += 1;
                step = Complex { re: angle.cos(), im: angle.sin() };
            }
            current = c_mul(current, step);
        }
        out[band] = current;
    }
    out
}

struct DirectResult {
    gains: [[Complex; HYBRID_BANDS]; 2],
    room_send: f64,
}

fn special_lfe_direct(gain: f64) -> DirectResult {
    let mut gains = [[Complex::default(); HYBRID_BANDS]; 2];
    for (index, &bits) in SPECIAL_LFE_LOW_BITS.iter().enumerate() {
        let value = f64::from(f32::from_bits(bits)) * gain;
        gains[0][index] = Complex { re: value, im: 0.0 };
        gains[1][index] = Complex { re: value, im: 0.0 };
    }
    DirectResult { gains, room_send: 0.0 }
}

fn direct_and_room_send(
    model: &RosellaModel,
    field_left: &[f64],
    field_right: &[f64],
    position: &[f64; 3],
    profile_index: usize,
    head: &[[f64; 3]; 3],
    head_turned: bool,
    walk: &[f64; 3],
    walking: bool,
    gain: f64,
) -> DirectResult {
    let profile = &model.profiles[profile_index];
    let mut geometry = profile_geometry(model, position, profile_index);
    let mut proximity = 1.0;

    if walking || head_turned {
        // Rosella geometry.direction is [+front, +left, +up] -> ADM world [+right, +front, +up].
        let mut dir_adm = [-geometry.direction[1], geometry.direction[0], geometry.direction[2]];
        if walking {
            let scale_m = f64::from(profile.distance_scale_m).max(1.0e-6);
            let orig_m = geometry.radius * scale_m;
            let rel = [
                dir_adm[0] * orig_m - walk[0],
                dir_adm[1] * orig_m - walk[1],
                dir_adm[2] * orig_m - walk[2],
            ];
            let dist_m = (rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2]).sqrt();
            if dist_m > 1.0e-9 {
                dir_adm = [rel[0] / dist_m, rel[1] / dist_m, rel[2] / dist_m];
            }
            let walked_m = dist_m.max(0.10);
            proximity = (orig_m.max(0.10) / walked_m).clamp(0.25, 4.0);
            geometry.radius = dist_m / scale_m;
            geometry.clamped = geometry.radius.max(f64::from(profile.minimum_normalized_radius));
            geometry.alpha = geometry.radius / geometry.clamped;
        }
        if head_turned {
            dir_adm = rotate(head, &dir_adm);
        }
        geometry.direction = [dir_adm[1], -dir_adm[0], dir_adm[2]];
    }

    let delay_ears = ear_geometry(
        model,
        profile,
        &geometry.direction,
        geometry.clamped,
        f64::from(model.model_scalars[1]),
        f64::from(model.model_scalars[2]),
    );
    let delay = (delay_ears.path_plus - delay_ears.path_minus).abs()
        * f64::from(profile.distance_scale_m)
        * (f64::from(model.sample_rate) / 343.3)
        * geometry.alpha;
    let delayed_ear = if delay_ears.path_minus > delay_ears.path_plus {
        0
    } else if delay_ears.path_plus > delay_ears.path_minus {
        1
    } else {
        -1
    };

    let weight_ears = ear_geometry(
        model,
        profile,
        &geometry.direction,
        geometry.clamped,
        f64::from(model.model_scalars[3]),
        f64::from(model.model_scalars[4]),
    );
    let weight_norm = (weight_ears.path_minus * weight_ears.path_minus
        + weight_ears.path_plus * weight_ears.path_plus)
        .sqrt();
    let weight_left = weight_ears.path_plus / weight_norm;
    let weight_right = weight_ears.path_minus / weight_norm;

    let final_offset = f64::from(model.model_scalars[0]);
    let mut basis_minus = [0.0f64; DIRECTION_TERMS];
    let mut basis_plus = [0.0f64; DIRECTION_TERMS];
    if final_offset == 0.0 {
        direction_basis(
            geometry.direction[0],
            geometry.direction[1],
            geometry.direction[2],
            &mut basis_minus,
        );
        basis_plus = basis_minus;
    } else {
        let x = geometry.direction[0];
        let y = geometry.direction[1];
        let z = geometry.direction[2];
        let ear = final_offset * f64::from(profile.inverse_distance_per_m) / geometry.clamped;
        let y_minus = y - ear;
        let y_plus = y + ear;
        let common_length = x * x + z * z;
        let length_minus = (y_minus * y_minus + common_length).sqrt();
        let length_plus = (y_plus * y_plus + common_length).sqrt();
        direction_basis(
            x / length_minus,
            y_minus / length_minus,
            z / length_minus,
            &mut basis_minus,
        );
        direction_basis(
            x / length_plus,
            y_plus / length_plus,
            z / length_plus,
            &mut basis_plus,
        );
    }

    let mut left = [Complex::default(); HYBRID_BANDS];
    let mut right = [Complex::default(); HYBRID_BANDS];
    for band in 0..HYBRID_BANDS {
        let mut left_real = 0.0;
        let mut left_imag = 0.0;
        let mut right_real = 0.0;
        let mut right_imag = 0.0;
        for term in 0..DIRECTION_TERMS {
            let index = (band * DIRECTION_TERMS + term) * 2;
            left_real += field_left[index] * basis_minus[term];
            left_imag += field_left[index + 1] * basis_minus[term];
            right_real += field_right[index] * basis_plus[term];
            right_imag += field_right[index + 1] * basis_plus[term];
        }
        left[band] = Complex { re: left_real, im: left_imag };
        right[band] = Complex { re: right_real, im: right_imag };
    }
    if delayed_ear >= 0 {
        let phase = phase_groups(model, delay);
        let target = if delayed_ear == 0 { &mut left } else { &mut right };
        for band in 0..HYBRID_BANDS {
            target[band] = c_mul(target[band], phase[band]);
        }
    }

    let effective_radius = geometry.radius
        * f64::from(model.header_float_scalars[0])
        * f64::from(profile.distance_scale_m);
    let mut common = 1.0;
    let mut room_send = 0.0;
    if profile_index == 2 || profile_index == 3 {
        common = 1.0
            / (1.0
                + f64::from(model.header_float_scalars[1]) * effective_radius * effective_radius)
                .sqrt();
        room_send = effective_radius * common;
    }

    let weights_are_default_equal =
        model.model_scalars[3] == 0.0 && model.model_scalars[4] == 0.0;
    let (centre_left, centre_right, right_direction_weight) = if weights_are_default_equal {
        let c = weight_left * (1.0 - geometry.alpha) * CENTRE_EQUAL;
        (c, c, weight_left)
    } else {
        let c = (1.0 - geometry.alpha) * CENTRE_ALTERNATE;
        (c, c, weight_right)
    };

    let direct_scale = common * gain * proximity;
    let mut gains = [[Complex::default(); HYBRID_BANDS]; 2];
    for band in 0..HYBRID_BANDS {
        let t0_idx = band * DIRECTION_TERMS * 2;
        let left_t0 = Complex { re: field_left[t0_idx], im: field_left[t0_idx + 1] };
        let right_t0 = Complex { re: field_right[t0_idx], im: field_right[t0_idx + 1] };
        gains[0][band] = c_scale(
            c_add(
                c_scale(left[band], weight_left * geometry.alpha),
                c_scale(left_t0, centre_left),
            ),
            direct_scale,
        );
        gains[1][band] = c_scale(
            c_add(
                c_scale(right[band], right_direction_weight * geometry.alpha),
                c_scale(right_t0, centre_right),
            ),
            direct_scale,
        );
    }
    DirectResult { gains, room_send: room_send * gain }
}

/// Recursive Table-A room model running directly slot-by-slot with pre-allocated scratch buffers.
struct RoomState {
    bands: usize,
    delays: [usize; 4],
    capacity: usize,
    table_a_integer: usize,
    matrix: [f64; 16],
    feedback_real: Vec<f64>,
    feedback_imag: Vec<f64>,
    output_tap: Vec<f64>,
    left_real: Vec<f64>,
    left_imag: Vec<f64>,
    right_real: Vec<f64>,
    right_imag: Vec<f64>,
    allpass_gain: Vec<f64>,
    allpass_delay: Vec<usize>,
    allpass_real: Vec<Vec<f64>>,
    allpass_imag: Vec<Vec<f64>>,
    allpass_position: Vec<usize>,
    memory_real: Vec<f64>,
    memory_imag: Vec<f64>,
    position: usize,
    extra_matrices: Vec<[f64; 16]>,
    extra_indices: Vec<usize>,
    extra_fields: Vec<f32>,
    // Pre-allocated per-slot scratch (zero heap allocations on the audio path)
    input_real: [f64; ROOM_BANDS],
    input_imag: [f64; ROOM_BANDS],
    branch_real: [f64; ROOM_BANDS * 4],
    branch_imag: [f64; ROOM_BANDS * 4],
    delayed_real: [f64; ROOM_BANDS * 4],
    delayed_imag: [f64; ROOM_BANDS * 4],
    tap_real: [f64; ROOM_BANDS * 4],
    tap_imag: [f64; ROOM_BANDS * 4],
    extra_real: [f64; ROOM_BANDS * 4],
    extra_imag: [f64; ROOM_BANDS * 4],
}

impl RoomState {
    fn new(model: &RosellaModel) -> Self {
        let bands = ROOM_BANDS.min(model.table_a_dimension as usize);
        let delays = [
            model.table_a_four_integers[0] as usize,
            model.table_a_four_integers[1] as usize,
            model.table_a_four_integers[2] as usize,
            model.table_a_four_integers[3] as usize,
        ];
        let capacity = delays.iter().copied().max().unwrap_or(1).max(1);
        let mut matrix = [0.0f64; 16];
        for row in 0..4 {
            for col in 0..4 {
                matrix[row + 4 * col] = f64::from(model.table_a_vector16[row + 4 * col]);
            }
        }
        let f8 = &model.table_a_filter_8x64_padded;
        let f4 = &model.table_a_filter_4x64_padded;
        let f16 = &model.table_a_filter_16x64_padded;
        let mut feedback_real = vec![0.0f64; bands * 4];
        let mut feedback_imag = vec![0.0f64; bands * 4];
        let mut output_tap = vec![0.0f64; bands * 4];
        let mut left_real = vec![0.0f64; bands * 4];
        let mut left_imag = vec![0.0f64; bands * 4];
        let mut right_real = vec![0.0f64; bands * 4];
        let mut right_imag = vec![0.0f64; bands * 4];
        for band in 0..bands {
            let group = band / 4;
            let lane = band % 4;
            for tap in 0..4 {
                let target = band * 4 + tap;
                let g8 = ((group * 4 + tap) * 2) * 4 + lane;
                feedback_real[target] = f64::from(f8[g8]);
                feedback_imag[target] = f64::from(f8[g8 + 4]);
                output_tap[target] = f64::from(f4[(group * 4 + tap) * 4 + lane]);
                let g16 = ((group * 4 + tap) * 4) * 4;
                left_real[target] = f64::from(f16[g16 + lane]);
                left_imag[target] = f64::from(f16[g16 + 4 + lane]);
                right_real[target] = f64::from(f16[g16 + 8 + lane]);
                right_imag[target] = f64::from(f16[g16 + 12 + lane]);
            }
        }
        let allpass_gain: Vec<f64> =
            model.table_a_option_values.iter().map(|&v| f64::from(v)).collect();
        let allpass_delay: Vec<usize> =
            model.table_a_option_ids.iter().map(|&d| (d as usize).max(1)).collect();
        let allpass_real = allpass_delay.iter().map(|&d| vec![0.0f64; d * bands]).collect();
        let allpass_imag = allpass_delay.iter().map(|&d| vec![0.0f64; d * bands]).collect();
        let allpass_position = vec![0usize; allpass_delay.len()];
        let mem_len = capacity * bands * 4;
        let extra_indices: Vec<usize> =
            model.table_a_extra_indices.iter().map(|&d| d as usize).collect();
        let mut extra_matrices = Vec::with_capacity(extra_indices.len());
        for index in 0..extra_indices.len() {
            let mut m = [0.0f64; 16];
            for row in 0..4 {
                for col in 0..4 {
                    m[row + 4 * col] =
                        f64::from(model.table_a_extra_vectors[index * 16 + row + 4 * col]);
                }
            }
            extra_matrices.push(m);
        }
        Self {
            bands,
            delays,
            capacity,
            table_a_integer: model.table_a_integer as usize,
            matrix,
            feedback_real,
            feedback_imag,
            output_tap,
            left_real,
            left_imag,
            right_real,
            right_imag,
            allpass_gain,
            allpass_delay,
            allpass_real,
            allpass_imag,
            allpass_position,
            memory_real: vec![0.0f64; mem_len],
            memory_imag: vec![0.0f64; mem_len],
            position: 0,
            extra_matrices,
            extra_indices,
            extra_fields: model.table_a_extra_fields_padded.clone(),
            input_real: [0.0; ROOM_BANDS],
            input_imag: [0.0; ROOM_BANDS],
            branch_real: [0.0; ROOM_BANDS * 4],
            branch_imag: [0.0; ROOM_BANDS * 4],
            delayed_real: [0.0; ROOM_BANDS * 4],
            delayed_imag: [0.0; ROOM_BANDS * 4],
            tap_real: [0.0; ROOM_BANDS * 4],
            tap_imag: [0.0; ROOM_BANDS * 4],
            extra_real: [0.0; ROOM_BANDS * 4],
            extra_imag: [0.0; ROOM_BANDS * 4],
        }
    }

    fn reset(&mut self) {
        for buf in &mut self.allpass_real {
            buf.fill(0.0);
        }
        for buf in &mut self.allpass_imag {
            buf.fill(0.0);
        }
        self.allpass_position.fill(0);
        self.memory_real.fill(0.0);
        self.memory_imag.fill(0.0);
        self.position = 0;
    }

    /// Processes one hybrid slot (`room_send[0..bands]`) and adds the room output directly into
    /// `dst_left[0..bands]` and `dst_right[0..bands]`.
    fn process_slot_add(
        &mut self,
        room_send: &[Complex],
        dst_left: &mut [Complex],
        dst_right: &mut [Complex],
    ) {
        let bands = self.bands;
        let cap = self.capacity;
        for band in 0..bands {
            self.input_real[band] = room_send[band].re * ROOM_INPUT_GAIN;
            self.input_imag[band] = room_send[band].im * ROOM_INPUT_GAIN;
        }
        for index in 0..self.allpass_gain.len() {
            let delay = self.allpass_delay[index];
            let pos = self.allpass_position[index];
            let gain = self.allpass_gain[index];
            let ap_re = &mut self.allpass_real[index];
            let ap_im = &mut self.allpass_imag[index];
            for band in 0..bands {
                let cell = pos * bands + band;
                let prev_re = ap_re[cell];
                let prev_im = ap_im[cell];
                let res_re = self.input_real[band] - prev_re * gain;
                let res_im = self.input_imag[band] - prev_im * gain;
                self.input_real[band] = res_re * gain + prev_re;
                self.input_imag[band] = res_im * gain + prev_im;
                ap_re[cell] = res_re;
                ap_im[cell] = res_im;
            }
            self.allpass_position[index] = (pos + 1) % delay;
        }

        for branch in 0..4 {
            let slot = (self.position + cap - (self.delays[branch] % cap)) % cap;
            for band in 0..bands {
                let source = (slot * bands + band) * 4 + branch;
                self.delayed_real[band * 4 + branch] = self.memory_real[source];
                self.delayed_imag[band * 4 + branch] = self.memory_imag[source];
            }
        }
        for band in 0..bands {
            let base = band * 4;
            for row in 0..4 {
                let mut re = self.input_real[band];
                let mut im = self.input_imag[band];
                for col in 0..4 {
                    let c = self.matrix[row + 4 * col];
                    re += self.delayed_real[base + col] * c;
                    im += self.delayed_imag[base + col] * c;
                }
                self.branch_real[base + row] = re;
                self.branch_imag[base + row] = im;
            }
        }

        let tap_slot = (self.position + cap - (self.table_a_integer % cap)) % cap;
        let tap_base = tap_slot * bands * 4;
        self.tap_real[..bands * 4].copy_from_slice(&self.memory_real[tap_base..tap_base + bands * 4]);
        self.tap_imag[..bands * 4].copy_from_slice(&self.memory_imag[tap_base..tap_base + bands * 4]);

        let write_base = self.position * bands * 4;
        for cell in 0..bands * 4 {
            let re = self.branch_real[cell];
            let im = self.branch_imag[cell];
            let f_re = self.feedback_real[cell];
            let f_im = self.feedback_imag[cell];
            self.memory_real[write_base + cell] = re * f_re - im * f_im;
            self.memory_imag[write_base + cell] = im * f_re + re * f_im;
        }
        self.position = (self.position + 1) % cap;

        let has_extra = !self.extra_indices.is_empty();
        if has_extra {
            self.extra_real[..bands * 4].fill(0.0);
            self.extra_imag[..bands * 4].fill(0.0);
            for index in 0..self.extra_indices.len() {
                let delay = self.extra_indices[index];
                let slot = ((self.position as isize - delay as isize - 1).rem_euclid(cap as isize))
                    as usize;
                let mat = &self.extra_matrices[index];
                for band in 0..bands {
                    let group = band / 4;
                    let lane = band % 4;
                    let field = (index * 20 + group) * 8;
                    let c_re = f64::from(self.extra_fields[field + lane]);
                    let c_im = f64::from(self.extra_fields[field + 4 + lane]);
                    let src_base = (slot * bands + band) * 4;
                    for row in 0..4 {
                        let mut mix_re = 0.0;
                        let mut mix_im = 0.0;
                        for col in 0..4 {
                            let c = mat[row + 4 * col];
                            mix_re += self.memory_real[src_base + col] * c;
                            mix_im += self.memory_imag[src_base + col] * c;
                        }
                        let target = band * 4 + row;
                        self.extra_real[target] += mix_re * c_re - mix_im * c_im;
                        self.extra_imag[target] += mix_im * c_re + mix_re * c_im;
                    }
                }
            }
        }

        for band in 0..bands {
            let mut l_re = 0.0;
            let mut l_im = 0.0;
            let mut r_re = 0.0;
            let mut r_im = 0.0;
            let base = band * 4;
            for lane in 0..4 {
                let cell = base + lane;
                let mut re = self.tap_real[cell] * self.output_tap[cell];
                let mut im = self.tap_imag[cell] * self.output_tap[cell];
                if has_extra {
                    re += self.extra_real[cell];
                    im += self.extra_imag[cell];
                }
                l_re += self.left_real[cell] * re - self.left_imag[cell] * im;
                l_im += self.left_imag[cell] * re + self.left_real[cell] * im;
                r_re += self.right_real[cell] * re - self.right_imag[cell] * im;
                r_im += self.right_imag[cell] * re + self.right_real[cell] * im;
            }
            dst_left[band].re += l_re;
            dst_left[band].im += l_im;
            dst_right[band].re += r_re;
            dst_right[band].im += r_im;
        }
    }
}

#[derive(Clone, PartialEq)]
struct SourceKey {
    valid: bool,
    special_lfe: bool,
    profile_index: usize,
    position: [f64; 3],
    gain: f64,
    head: [[f64; 3]; 3],
    walk: [f64; 3],
}

impl Default for SourceKey {
    fn default() -> Self {
        Self {
            valid: false,
            special_lfe: false,
            profile_index: 0,
            position: [0.0; 3],
            gain: 0.0,
            head: IDENTITY,
            walk: [0.0; 3],
        }
    }
}

#[derive(Clone)]
struct SourceState {
    key: SourceKey,
    prev_gains: [[Complex; HYBRID_BANDS]; 2],
    curr_gains: [[Complex; HYBRID_BANDS]; 2],
    prev_room_send: f64,
    curr_room_send: f64,
    fading: bool,
}

impl Default for SourceState {
    fn default() -> Self {
        Self {
            key: SourceKey::default(),
            prev_gains: [[Complex::default(); HYBRID_BANDS]; 2],
            curr_gains: [[Complex::default(); HYBRID_BANDS]; 2],
            prev_room_send: 0.0,
            curr_room_send: 0.0,
            fading: false,
        }
    }
}

pub struct RosellaRuntime {
    model: RosellaModel,
    field_left: Vec<f64>,
    field_right: Vec<f64>,
    room: RoomState,
    analysis_bank: RosellaFilterbank,
    synthesis_bank: RosellaFilterbank,
    binaural_profile: u32,
    profile_index: usize,
    timeline: OamdPositionTimeline,
    sources: Vec<SourceState>,
    staging: Vec<f64>,
    staged: usize,
    hops: Vec<f64>,
    qmf: Vec<Complex>,
    hybrid: Vec<Complex>,
    rendered: Vec<Complex>,
    room_sends: Vec<Complex>,
    qmf_out: Vec<Complex>,
    bands_out: Vec<f64>,
    output: Vec<f64>,
    input_samples: u64,
    processed_samples: i64,
    raw_output_samples: u64,
    blocks_processed: u64,
    controls: Controls,
    head_turned: bool,
    walking: bool,
    scene_positions: [[f64; 3]; OBJECTS],
    scene_energy: [f64; SOURCE_COUNT],
    scene_samples: u64,
}

impl RosellaRuntime {
    pub fn open(model: RosellaModel, binaural_profile: u32) -> Result<Self> {
        let field_left = logical_field(&model.field_left_padded);
        let field_right = logical_field(&model.field_right_padded);
        let room = RoomState::new(&model);
        let profile_index = rosella_profile_index(binaural_profile);
        let mut runtime = Self {
            model,
            field_left,
            field_right,
            room,
            analysis_bank: RosellaFilterbank::new(SOURCE_COUNT),
            synthesis_bank: RosellaFilterbank::new(OUTPUT_CHANNELS),
            binaural_profile,
            profile_index,
            timeline: OamdPositionTimeline::new(),
            sources: vec![SourceState::default(); SOURCE_COUNT],
            staging: vec![0.0; BINAURAL_BLOCK_SAMPLES * SOURCE_COUNT],
            staged: 0,
            hops: vec![0.0; BLOCK_SLOTS * SOURCE_COUNT * QMF_BANDS],
            qmf: Vec::new(),
            hybrid: Vec::new(),
            rendered: vec![Complex::default(); BLOCK_SLOTS * OUTPUT_CHANNELS * HYBRID_BANDS],
            room_sends: vec![Complex::default(); BLOCK_SLOTS * HYBRID_BANDS],
            qmf_out: Vec::new(),
            bands_out: Vec::new(),
            output: Vec::new(),
            input_samples: 0,
            processed_samples: 0,
            raw_output_samples: 0,
            blocks_processed: 0,
            controls: Controls::default(),
            head_turned: false,
            walking: false,
            scene_positions: [[0.0, 1.0, 0.0]; OBJECTS],
            scene_energy: [0.0; SOURCE_COUNT],
            scene_samples: 0,
        };
        // Initialize every source at default position (matches upstream `Core::configure`).
        runtime.update_source(0, &LFE_POSITION, true, 1.0, false);
        for object in 0..OBJECTS {
            runtime.update_source(object + 1, &[0.0, 1.0, 0.0], false, 1.0, false);
        }
        Ok(runtime)
    }

    pub fn reset(&mut self) {
        self.room.reset();
        self.analysis_bank.reset();
        self.synthesis_bank.reset();
        self.timeline = OamdPositionTimeline::new();
        self.staged = 0;
        self.output.clear();
        self.input_samples = 0;
        self.processed_samples = 0;
        self.raw_output_samples = 0;
        self.blocks_processed = 0;
        self.scene_energy = [0.0; SOURCE_COUNT];
        self.scene_samples = 0;
        for state in &mut self.sources {
            state.key.valid = false;
            state.fading = false;
        }
    }

    pub fn set_controls(&mut self, controls: &Controls) {
        // Clamp walk identically to `sofa_binaural::BinauralRenderer` (default 18x18x14 m room).
        let room = RoomConstants::default();
        let mut clamped_walk = [0.0f64; 3];
        for axis in 0..3 {
            let margin = 0.5f64.min(room.dims[axis] / 2.0);
            let low = margin - room.listener[axis];
            let high = room.dims[axis] - margin - room.listener[axis];
            clamped_walk[axis] = if controls.walk[axis].is_finite() {
                controls.walk[axis].clamp(low.min(0.0), high.max(0.0))
            } else {
                0.0
            };
        }
        self.controls = *controls;
        self.controls.walk = clamped_walk;
        self.head_turned = self.controls.head != IDENTITY;
        self.walking = clamped_walk != [0.0; 3];
        self.controls.focus =
            if controls.focus.is_finite() { controls.focus.clamp(0.0, 1.0) } else { 0.0 };
        self.controls.height =
            if controls.height.is_finite() { controls.height.clamp(0.0, 4.0) } else { 1.0 };
        for gain in &mut self.controls.gains {
            *gain = if gain.is_finite() { gain.clamp(0.0, 4.0) } else { 1.0 };
        }
    }

    pub fn controls(&self) -> Controls {
        self.controls
    }

    pub fn take_scene(&mut self) -> Scene {
        let mut levels = [0.0f64; SOURCE_COUNT];
        if self.scene_samples > 0 {
            for channel in 0..SOURCE_COUNT {
                levels[channel] = (self.scene_energy[channel] / self.scene_samples as f64).sqrt();
            }
        }
        self.scene_energy = [0.0; SOURCE_COUNT];
        self.scene_samples = 0;
        Scene { positions: self.scene_positions, levels }
    }

    pub fn submit_frame(
        &mut self,
        objects16: &[f32],
        update: Option<&OamdUpdate>,
        frame_index: i64,
        outer_sample_offset: i64,
        object_delay_samples: i64,
    ) -> Result<()> {
        let _ = frame_index;
        if objects16.len() < SOURCE_COUNT * FRAME_SAMPLES {
            return fail(ErrorKind::InvalidArgument, "render", "null frame");
        }
        if let Some(update) = update {
            self.timeline.submit_update(
                update,
                self.input_samples as i64,
                outer_sample_offset,
                object_delay_samples,
                self.processed_samples,
            )?;
        }
        let mut offset = 0usize;
        while offset < FRAME_SAMPLES {
            let room = BINAURAL_BLOCK_SAMPLES - self.staged;
            let count = room.min(FRAME_SAMPLES - offset);
            for sample in 0..count {
                let row = (self.staged + sample) * SOURCE_COUNT;
                for channel in 0..SOURCE_COUNT {
                    self.staging[row + channel] =
                        f64::from(objects16[channel * FRAME_SAMPLES + offset + sample]);
                }
            }
            self.staged += count;
            offset += count;
            if self.staged == BINAURAL_BLOCK_SAMPLES {
                self.process_staged_block()?;
                self.staged = 0;
            }
        }
        self.input_samples += FRAME_SAMPLES as u64;
        Ok(())
    }

    pub fn take_output(&mut self, out: &mut Vec<f64>) {
        out.append(&mut self.output);
    }

    pub fn finish_capacity(&self, tail_seconds: f64) -> u32 {
        let samples = tail_seconds.max(0.0) * 48000.0
            + ROSELLA_LATENCY as f64
            + BINAURAL_BLOCK_SAMPLES as f64;
        let blocks = (samples / BINAURAL_BLOCK_SAMPLES as f64).ceil() as u32;
        blocks * BINAURAL_BLOCK_SAMPLES as u32
    }

    pub fn finish(&mut self, flush_samples: u32, out: &mut Vec<f64>) -> Result<()> {
        out.clear();
        let program_end = self.output.len();
        if self.staged > 0 {
            self.staging[self.staged * SOURCE_COUNT..].fill(0.0);
            self.process_staged_block()?;
            self.staged = 0;
        }
        let blocks = (flush_samples as usize).div_ceil(BINAURAL_BLOCK_SAMPLES);
        self.staging.fill(0.0);
        for _ in 0..blocks {
            self.process_staged_block()?;
        }
        out.extend_from_slice(&self.output[program_end..]);
        self.output.truncate(program_end);
        Ok(())
    }

    fn focus_gain(&self, position: &[f64; 3]) -> f64 {
        let focus = self.controls.focus;
        if focus == 0.0 {
            return 1.0;
        }
        let offset = sofa_binaural::source_offset(position, self.binaural_profile);
        let walk = self.controls.walk;
        let vector = [offset[0] - walk[0], offset[1] - walk[1], offset[2] - walk[2]];
        let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
        if length < 1.0e-9 {
            return 10f64.powf(6.0 * focus / 20.0);
        }
        let face = self.controls.head[1];
        let cosine = (face[0] * vector[0] + face[1] * vector[1] + face[2] * vector[2]) / length;
        let weight = ((cosine + 1.0) / 2.0).powi(4);
        10f64.powf(focus * (-15.0 + 21.0 * weight) / 20.0)
    }

    fn update_source(
        &mut self,
        source: usize,
        position: &[f64; 3],
        special_lfe: bool,
        gain: f64,
        allow_fade: bool,
    ) {
        let effective_profile = if special_lfe { 0 } else { self.profile_index };
        let key = SourceKey {
            valid: true,
            special_lfe,
            profile_index: effective_profile,
            position: *position,
            gain,
            head: if special_lfe { IDENTITY } else { self.controls.head },
            walk: if special_lfe { [0.0; 3] } else { self.controls.walk },
        };
        if self.sources[source].key == key {
            self.sources[source].fading = false;
            return;
        }
        let direct = if special_lfe {
            special_lfe_direct(gain)
        } else {
            direct_and_room_send(
                &self.model,
                &self.field_left,
                &self.field_right,
                position,
                effective_profile,
                &self.controls.head,
                self.head_turned,
                &self.controls.walk,
                self.walking,
                gain,
            )
        };
        let state = &mut self.sources[source];
        if allow_fade && state.key.valid {
            state.prev_gains = state.curr_gains;
            state.prev_room_send = state.curr_room_send;
            state.fading = true;
        } else {
            state.prev_gains = direct.gains;
            state.prev_room_send = direct.room_send;
            state.fading = false;
        }
        state.curr_gains = direct.gains;
        state.curr_room_send = direct.room_send;
        state.key = key;
    }

    fn process_staged_block(&mut self) -> Result<()> {
        let mut positions = self.timeline.positions_at(self.processed_samples)?;
        self.scene_positions = positions;
        for sample in 0..BINAURAL_BLOCK_SAMPLES {
            let row = sample * SOURCE_COUNT;
            for channel in 0..SOURCE_COUNT {
                let value = self.staging[row + channel];
                self.scene_energy[channel] += value * value;
            }
        }
        self.scene_samples += BINAURAL_BLOCK_SAMPLES as u64;

        let height = self.controls.height;
        if height != 1.0 {
            for pos in &mut positions {
                pos[2] = (pos[2] * height).clamp(-1.0, 1.0);
            }
        }

        let allow_fade = self.blocks_processed > 0;
        let lfe_gain = self.controls.gains[0];
        self.update_source(0, &LFE_POSITION, true, lfe_gain, allow_fade);
        for object in 0..OBJECTS {
            let gain = self.controls.gains[object + 1] * self.focus_gain(&positions[object]);
            self.update_source(object + 1, &positions[object], false, gain, allow_fade);
        }

        // Transpose [512][16] -> [8 slots][16 ch][64 hop].
        for slot in 0..BLOCK_SLOTS {
            for channel in 0..SOURCE_COUNT {
                let dst = (slot * SOURCE_COUNT + channel) * QMF_BANDS;
                for i in 0..QMF_BANDS {
                    self.hops[dst + i] =
                        self.staging[(slot * QMF_BANDS + i) * SOURCE_COUNT + channel];
                }
            }
        }
        self.analysis_bank.analyze_qmf(&self.hops, BLOCK_SLOTS, &mut self.qmf);
        self.analysis_bank.analyze_hybrid(&self.qmf, BLOCK_SLOTS, &mut self.hybrid);

        self.rendered.fill(Complex::default());
        self.room_sends.fill(Complex::default());

        // Reverse source order preserves upstream floating-point summation order.
        for source in (0..SOURCE_COUNT).rev() {
            let state = &self.sources[source];
            let base = source * HYBRID_BANDS;
            if !state.fading {
                let g_l = &state.curr_gains[0];
                let g_r = &state.curr_gains[1];
                let rs = state.curr_room_send;
                for slot in 0..BLOCK_SLOTS {
                    let in_off = slot * SOURCE_COUNT * HYBRID_BANDS + base;
                    let out_l = slot * 2 * HYBRID_BANDS;
                    let out_r = out_l + HYBRID_BANDS;
                    let room_off = slot * HYBRID_BANDS;
                    for band in 0..HYBRID_BANDS {
                        let v = self.hybrid[in_off + band];
                        self.rendered[out_l + band] =
                            c_add(self.rendered[out_l + band], c_mul(v, g_l[band]));
                        self.rendered[out_r + band] =
                            c_add(self.rendered[out_r + band], c_mul(v, g_r[band]));
                        self.room_sends[room_off + band] =
                            c_add(self.room_sends[room_off + band], c_scale(v, rs));
                    }
                }
            } else {
                let p_l = &state.prev_gains[0];
                let p_r = &state.prev_gains[1];
                let c_l = &state.curr_gains[0];
                let c_r = &state.curr_gains[1];
                let p_rs = state.prev_room_send;
                let c_rs = state.curr_room_send;
                for slot in 0..BLOCK_SLOTS {
                    let t = (slot + 1) as f64 / BLOCK_SLOTS as f64;
                    let w0 = 1.0 - t;
                    let rs = p_rs * w0 + c_rs * t;
                    let in_off = slot * SOURCE_COUNT * HYBRID_BANDS + base;
                    let out_l = slot * 2 * HYBRID_BANDS;
                    let out_r = out_l + HYBRID_BANDS;
                    let room_off = slot * HYBRID_BANDS;
                    for band in 0..HYBRID_BANDS {
                        let v = self.hybrid[in_off + band];
                        let gl = Complex {
                            re: p_l[band].re * w0 + c_l[band].re * t,
                            im: p_l[band].im * w0 + c_l[band].im * t,
                        };
                        let gr = Complex {
                            re: p_r[band].re * w0 + c_r[band].re * t,
                            im: p_r[band].im * w0 + c_r[band].im * t,
                        };
                        self.rendered[out_l + band] =
                            c_add(self.rendered[out_l + band], c_mul(v, gl));
                        self.rendered[out_r + band] =
                            c_add(self.rendered[out_r + band], c_mul(v, gr));
                        self.room_sends[room_off + band] =
                            c_add(self.room_sends[room_off + band], c_scale(v, rs));
                    }
                }
            }
        }
        for state in &mut self.sources {
            state.fading = false;
        }

        // Recursive room state (mathematically identical to RoomFir without 4096-slot truncation).
        for slot in 0..BLOCK_SLOTS {
            let send = &self.room_sends[slot * HYBRID_BANDS..(slot + 1) * HYBRID_BANDS];
            let slot_base = slot * 2 * HYBRID_BANDS;
            let (left_slice, right_slice) =
                self.rendered[slot_base..slot_base + 2 * HYBRID_BANDS].split_at_mut(HYBRID_BANDS);
            self.room.process_slot_add(send, left_slice, right_slice);
        }

        self.synthesis_bank.synthesize_hybrid(&self.rendered, BLOCK_SLOTS, &mut self.qmf_out);
        self.synthesis_bank.synthesize_qmf(&self.qmf_out, BLOCK_SLOTS, &mut self.bands_out);

        // Skip the 448-sample filterbank startup latency, then append interleaved stereo.
        let remaining = (ROSELLA_LATENCY as i64) - (self.raw_output_samples as i64);
        let skip = remaining.clamp(0, BINAURAL_BLOCK_SAMPLES as i64) as usize;
        self.raw_output_samples += BINAURAL_BLOCK_SAMPLES as u64;
        if skip < BINAURAL_BLOCK_SAMPLES {
            self.output.reserve((BINAURAL_BLOCK_SAMPLES - skip) * 2);
            for sample in skip..BINAURAL_BLOCK_SAMPLES {
                let slot = sample / QMF_BANDS;
                let idx = sample % QMF_BANDS;
                let left = self.bands_out[(slot * 2) * QMF_BANDS + idx];
                let right = self.bands_out[(slot * 2 + 1) * QMF_BANDS + idx];
                self.output.push(left);
                self.output.push(right);
            }
        }

        self.processed_samples += BINAURAL_BLOCK_SAMPLES as i64;
        self.blocks_processed += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rosella_model::load_personalized_headphone;
    use crate::sofa_binaural::head_rotation;

    const BUILTIN_PHRTF: &[u8] =
        include_bytes!("../../../web/joc/rosella/builtin.personalized_headphone");

    fn render_impulse(position: [f64; 3], profile: u32, controls: Option<Controls>) -> (f64, f64) {
        let model = load_personalized_headphone(BUILTIN_PHRTF).expect("load builtin phrtf");
        let mut rt = RosellaRuntime::open(model, profile).expect("open rosella");
        if let Some(c) = controls {
            rt.set_controls(&c);
        }
        // Place object 0 (channel 1) at `position` via an OAMD slot update.
        let mut update = OamdUpdate::new();
        update.object_count = 1;
        update.slots[1].q1 = Some((((position[0] + 1.0) * 0.5).clamp(0.0, 1.0) * 32767.0).round() as i16);
        update.slots[1].q2 = Some((((1.0 - position[1]) * 0.5).clamp(0.0, 1.0) * 32767.0).round() as i16);
        update.slots[1].q3 = Some((position[2].clamp(-1.0, 1.0) * 32767.0).round() as i16);
        let mut objects = vec![0.0f32; SOURCE_COUNT * FRAME_SAMPLES];
        objects[FRAME_SAMPLES] = 1.0; // channel 1 (first non-LFE object)
        rt.submit_frame(&objects, Some(&update), 0, 0, 0).expect("frame 0");
        objects[FRAME_SAMPLES] = 0.0;
        for f in 1..6 {
            rt.submit_frame(&objects, None, f, 0, 0).expect("frame");
        }
        let mut out = Vec::new();
        rt.take_output(&mut out);
        let mut left = 0.0;
        let mut right = 0.0;
        for frame in out.as_chunks::<2>().0 {
            left += frame[0] * frame[0];
            right += frame[1] * frame[1];
        }
        (left, right)
    }

    #[test]
    fn builtin_model_loads_and_rejects_corrupt() {
        let model = load_personalized_headphone(BUILTIN_PHRTF).expect("builtin loads");
        assert_eq!(model.sample_rate, 48000);
        assert_eq!(model.table_a_dimension, 64);
        assert_eq!(model.table_a_option, 3);
        assert_eq!(model.field_left_padded.len(), 160 * 36);
        assert_eq!(model.field_right_padded.len(), 160 * 36);

        assert!(load_personalized_headphone(b"").is_err());
        assert!(load_personalized_headphone(b"not json").is_err());
        assert!(load_personalized_headphone(b"{}").is_err());
        // Flip one digit inside rosella_coefficients to break checksum.
        let mut corrupted = String::from_utf8(BUILTIN_PHRTF.to_vec()).unwrap();
        let needle = "\"rosella_coefficients\":[28786,";
        let pos = corrupted.find(needle).expect("magic in builtin");
        corrupted.replace_range(pos + needle.len()..pos + needle.len() + 1, "9");
        assert!(load_personalized_headphone(corrupted.as_bytes()).is_err());
    }

    #[test]
    fn rosella_maps_left_right_front_and_head_pose() {
        let (ll, lr) = render_impulse([-1.0, 0.0, 0.0], 1, None);
        let (rl, rr) = render_impulse([1.0, 0.0, 0.0], 1, None);
        let (fl, fr) = render_impulse([0.0, 1.0, 0.0], 1, None);
        assert!(ll > lr * 1.2, "ADM left: L={ll} R={lr}");
        assert!(rr > rl * 1.2, "ADM right: L={rl} R={rr}");
        assert!((fl - fr).abs() / (fl + fr) < 0.15, "front centered: L={fl} R={fr}");

        // Turning head 90 deg left puts front source on the right ear.
        let mut c = Controls {
            head: head_rotation(std::f64::consts::FRAC_PI_2, 0.0, 0.0),
            ..Controls::default()
        };
        let (tl, tr) = render_impulse([0.0, 1.0, 0.0], 1, Some(c));
        assert!(tr > tl * 1.2, "head turned left -> front on right: L={tl} R={tr}");

        // Turning head 90 deg right puts front source on the left ear.
        c.head = head_rotation(-std::f64::consts::FRAC_PI_2, 0.0, 0.0);
        let (tl, tr) = render_impulse([0.0, 1.0, 0.0], 1, Some(c));
        assert!(tl > tr * 1.2, "head turned right -> front on left: L={tl} R={tr}");

        // Muting all gains produces silence.
        let muted = Controls { gains: [0.0; SOURCE_COUNT], ..Controls::default() };
        let (ml, mr) = render_impulse([0.0, 1.0, 0.0], 1, Some(muted));
        assert_eq!(ml, 0.0);
        assert_eq!(mr, 0.0);
    }

    #[test]
    fn rosella_profiles_near_mid_far_differ_and_reset_is_exact() {
        let near = render_impulse([0.5, 0.8, 0.2], 0, None);
        let mid = render_impulse([0.5, 0.8, 0.2], 1, None);
        let far = render_impulse([0.5, 0.8, 0.2], 2, None);
        assert!(near.0 > 0.0 && mid.0 > 0.0 && far.0 > 0.0);
        assert_ne!(near, mid);
        assert_ne!(mid, far);

        let model = load_personalized_headphone(BUILTIN_PHRTF).unwrap();
        let mut rt = RosellaRuntime::open(model, 1).unwrap();
        let mut objects = vec![0.0f32; SOURCE_COUNT * FRAME_SAMPLES];
        for i in 0..FRAME_SAMPLES {
            objects[FRAME_SAMPLES + i] = ((i as f32) * 0.05).sin() * 0.25;
        }
        rt.submit_frame(&objects, None, 0, 0, 0).unwrap();
        let mut first = Vec::new();
        rt.take_output(&mut first);
        rt.reset();
        rt.submit_frame(&objects, None, 0, 0, 0).unwrap();
        let mut second = Vec::new();
        rt.take_output(&mut second);
        assert_eq!(first, second);
    }
}
