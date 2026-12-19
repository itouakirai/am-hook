//! Apple AudioCodecs 风格 EMDF 容器解析、受保护基础帧归一化与 HMAC-SHA256 校验层。
//!
//! 逐位移植自 PR #18：
//! - `audio/emdf/emdf.hpp`（`variable`、`assemble_segments`、`find_envelope`、`parse`、`inspect_segments`）
//! - `audio/emdf/emdf_normalize.hpp`（`pack_protected_base`、`remove_protected_byte_ranges`）
//! - `audio/emdf/emdf_protection.{hpp,cpp}`（`primary_digest`、`verify_primary`、`verify_atmos_decoder_protection`、`ProtectionHistory`）
//! - `audio/atmos/apple_atmos_frame.hpp`（`VerifiedFrame`、`ProtectedMetadata`、`inspect_protected_metadata`、`decode_verified_frame`）

use sha2::{Digest as _, Sha256};

use crate::apple::oam::{inspect_object_payload, InspectedObjects};
use crate::joc_dec::frame::{decode_parameter_frame, ParameterFrame, PayloadBits};
use crate::joc_dec::recovery::EvolutionStatus;
use crate::{fail, ErrorKind, Result};

/// JOC 参数载荷（ID 14）。
pub const JOC_PARAMETER_PAYLOAD_ID: u64 = 14;
/// 伴随对象元数据载荷（OAM，ID 11）。
pub const COMPANION_PAYLOAD_ID: u64 = 11;
/// EMDF 容器封装同步字。
pub const EMDF_SYNCWORD: u16 = 0x5838;
/// 原生 `evod_process` 暂存区上限（`[4096, 7162)`）。
pub const MAX_ASSEMBLED_BYTES: usize = 3066;
/// EMDF 封装体声明长度上限。
pub const MAX_BODY_BYTES: usize = 0x2552;
/// 原生 `evod` 单帧最多容纳的载荷条目数。
pub const MAX_PAYLOADS: usize = 50;

/// 32 字节 SHA-256 / HMAC-SHA256 摘要。
pub type Digest = [u8; 32];

/// 对应 AudioCodecs `read_variable_bits.11476`（`0x603ee0`）：在调用方已有逃逸基准值上累加而非替换。
pub fn variable(bits: &mut PayloadBits<'_>, width: u32, initial: u64) -> Result<u64> {
    if !(1..=32).contains(&width) {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "Invalid EMDF variable width");
    }
    let mut accumulated = 0u64;
    let mut consumed = 0u32;
    loop {
        let part = u64::from(bits.read(width)?);
        let more = bits.read(1)? != 0;
        if part > u64::MAX - accumulated {
            return fail(ErrorKind::EmdfSyntax, "emdf_v2", "EMDF variable overflow");
        }
        accumulated += part;
        if !more {
            if initial > u64::MAX - accumulated {
                return fail(ErrorKind::EmdfSyntax, "emdf_v2", "EMDF variable overflow");
            }
            return Ok(initial + accumulated);
        }
        let radix = 1u64 << width;
        if consumed + width >= 64 || accumulated > (u64::MAX - radix) / radix {
            return fail(ErrorKind::EmdfSyntax, "emdf_v2", "EMDF variable overflow");
        }
        accumulated = accumulated * radix + radix;
        consumed += width;
    }
}

/// EMDF 容器内的单条载荷。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Payload {
    pub id: u64,
    pub sample_offset: Option<u64>,
    pub duration: Option<u64>,
    pub group: Option<u64>,
    pub codec_data: Option<u32>,
    pub flags: u32,
    pub field5: u32,
    pub field2: u32,
    pub data: Vec<u8>,
}

/// 已解析的 EMDF 容器（注意：仅解析保护字节并不代表完整性校验通过）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    pub version: u64,
    pub key_id: u64,
    pub payloads: Vec<Payload>,
    pub protection: [Vec<u8>; 2],
    pub consumed_bits: usize,
    pub protection_bit_offset: usize,
}

impl Container {
    /// 返回首个匹配给定载荷 ID 的载荷（与原生选择规则一致）。
    pub fn find(&self, id: u64) -> Option<&Payload> {
        self.payloads.iter().find(|p| p.id == id)
    }
}

/// 基础帧中由解码器标记的跳过/辅助数据段（可起始于任意比特偏移）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub bit_offset: usize,
    pub byte_count: usize,
}

/// 对应 `evod_process`（`0x3b1f40`）：按段顺序从基础帧任意比特偏移拼接跳过/辅助字节。
pub fn assemble_segments(frame: &[u8], segments: &[Segment]) -> Result<Vec<u8>> {
    let mut total = 0usize;
    for segment in segments {
        if segment.byte_count > MAX_ASSEMBLED_BYTES - total {
            return fail(ErrorKind::EmdfTransport, "emdf_v2", "EMDF segment buffer overflow");
        }
        let byte_off = segment.bit_offset / 8;
        let bit_rem = segment.bit_offset % 8;
        if byte_off > frame.len()
            || (byte_off == frame.len() && bit_rem != 0)
            || segment.byte_count > frame.len() - byte_off
            || (bit_rem != 0 && segment.byte_count == frame.len() - byte_off && segment.byte_count != 0)
        {
            return fail(ErrorKind::EmdfTransport, "emdf_v2", "EMDF segment lies outside frame");
        }
        total += segment.byte_count;
    }
    let mut assembled = Vec::with_capacity(total);
    for segment in segments {
        let offset = segment.bit_offset / 8;
        let shift = (segment.bit_offset % 8) as u32;
        for i in 0..segment.byte_count {
            let mut value = u32::from(frame[offset + i]) << shift;
            if shift != 0 {
                value |= u32::from(frame[offset + i + 1]) >> (8 - shift);
            }
            assembled.push(value as u8);
        }
    }
    Ok(assembled)
}

/// 在已拼接字节流中定位到的 EMDF 封装体视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvelopeView<'a> {
    pub body: &'a [u8],
    pub offset: usize,
}

/// 仅在已拼接的指定字节内查找首个 `0x5838` 封装；首个同步字损坏时直接报错，不跳过寻找后续封装。
pub fn find_envelope(assembled: &[u8]) -> Result<Option<EnvelopeView<'_>>> {
    for i in 1..assembled.len() {
        let sync = (u16::from(assembled[i - 1]) << 8) | u16::from(assembled[i]);
        if sync != EMDF_SYNCWORD {
            continue;
        }
        let start = i - 1;
        if assembled.len() - start < 4 {
            return fail(ErrorKind::BitstreamTruncated, "emdf_v2", "Truncated EMDF envelope header");
        }
        let length = ((usize::from(assembled[start + 2])) << 8) | usize::from(assembled[start + 3]);
        if length == 0 || length > MAX_BODY_BYTES || length > assembled.len() - start - 4 {
            return fail(ErrorKind::EmdfSyntax, "emdf_v2", "Invalid EMDF envelope length");
        }
        return Ok(Some(EnvelopeView { body: &assembled[start + 4..start + 4 + length], offset: start }));
    }
    Ok(None)
}

/// 对应 `0x39fb10` / `0x39f6f8`：解析已去除 `0x5838` 与两字节长度前缀后的 EMDF 容器体。
pub fn parse(body: &[u8]) -> Result<Container> {
    let mut bits = PayloadBits::new(body);

    let mut version = u64::from(bits.read(2)?);
    if version == 3 {
        version = variable(&mut bits, 2, version)?;
    }
    if version != 0 {
        return fail(ErrorKind::EmdfSyntax, "emdf_v2", "Unsupported EMDF version");
    }

    let mut key_id = u64::from(bits.read(3)?);
    if key_id == 7 {
        key_id = variable(&mut bits, 3, key_id)?;
    }

    let mut result = Container { version, key_id, ..Container::default() };

    loop {
        let mut id = u64::from(bits.read(5)?);
        if id == 31 {
            id = variable(&mut bits, 5, id)?;
        }
        if id == 0 {
            break;
        }
        if result.payloads.len() == MAX_PAYLOADS {
            return fail(ErrorKind::EmdfSyntax, "emdf_v2", "Too many EMDF payloads");
        }
        let mut payload = Payload { id, ..Payload::default() };
        if bits.read(1)? != 0 {
            payload.sample_offset = Some(variable(&mut bits, 11, 0)?);
        }
        if bits.read(1)? != 0 {
            payload.duration = Some(variable(&mut bits, 11, 0)?);
        }
        if bits.read(1)? != 0 {
            payload.group = Some(variable(&mut bits, 2, 0)?);
        }
        if bits.read(1)? != 0 {
            payload.codec_data = Some(bits.read(8)?);
        }
        if bits.read(1)? != 0 {
            payload.flags |= 1;
        } else {
            let mut extra = payload.sample_offset.is_some();
            if !extra && bits.read(1)? != 0 {
                payload.flags |= 8;
                if bits.read(1)? != 0 {
                    payload.flags |= 2;
                }
                if bits.read(1)? != 0 {
                    payload.flags |= 4;
                }
                extra = true;
            }
            if extra {
                payload.field5 = bits.read(5)?;
                payload.field2 = bits.read(2)?;
            }
        }
        let length = variable(&mut bits, 8, 0)?;
        if length > (bits.remaining() / 8) as u64 {
            return fail(ErrorKind::BitstreamTruncated, "emdf_v2", "Truncated EMDF payload data");
        }
        let len_usize = length as usize;
        payload.data.reserve(len_usize);
        for _ in 0..len_usize {
            payload.data.push(bits.read(8)? as u8);
        }
        result.payloads.push(payload);
    }

    // 0x91a720 保护字段字节长度查表
    const PROTECTION_SIZES: [usize; 4] = [0, 1, 4, 16];
    let sizes = [
        PROTECTION_SIZES[bits.read(2)? as usize],
        PROTECTION_SIZES[bits.read(2)? as usize],
    ];
    result.protection_bit_offset = bits.position();
    for i in 0..2 {
        result.protection[i].reserve(sizes[i]);
        for _ in 0..sizes[i] {
            result.protection[i].push(bits.read(8)? as u8);
        }
    }
    result.consumed_bits = bits.position();
    Ok(result)
}

/// 未经 HMAC 校验的容器与 JOC 参数（仅用于诊断检查，不可直接交给实时播放管线）。
#[derive(Clone, Debug)]
pub struct UnverifiedJoc {
    pub container: Container,
    pub parameters: Option<ParameterFrame>,
}

/// 从给定段中提取并解析 EMDF 与首个 ID14 JOC 参数（不校验保护签名）。
pub fn inspect_segments(base_frame: &[u8], segments: &[Segment]) -> Result<Option<UnverifiedJoc>> {
    let bytes = assemble_segments(base_frame, segments)?;
    let Some(envelope) = find_envelope(&bytes)? else {
        return Ok(None);
    };
    let container = parse(envelope.body)?;
    let mut parameters = None;
    for payload in &container.payloads {
        if payload.id == JOC_PARAMETER_PAYLOAD_ID {
            parameters = Some(decode_parameter_frame(&payload.data)?);
            break;
        }
    }
    Ok(Some(UnverifiedJoc { container, parameters }))
}

/// 在仅保留元数据的离线合成样本帧（如 `joc_fixture.eac3`）中扫描 `0x5838` 并以 `parse` 解析。
///
/// 覆盖全部 8 种比特对齐偏移，优先返回同时携带 ID14（JOC）与 ID11（OAM）的容器，
/// 其次回退至首个合法 EMDF 容器；未找到合法容器时返回 `Ok(None)`。
pub fn inspect_raw_emdf_frame(frame: &[u8]) -> Result<Option<Container>> {
    if frame.len() < 4 || frame.len() > usize::MAX / 8 {
        return Ok(None);
    }
    let total_bits = frame.len() * 8;
    let mut offsets = Vec::new();
    for shift in 0..8usize {
        let aligned_len = if shift == 0 { frame.len() } else { frame.len() - 1 };
        if aligned_len < 2 {
            continue;
        }
        let read_byte = |index: usize| -> u8 {
            if shift == 0 {
                frame[index]
            } else {
                let high = u16::from(frame[index]) << shift;
                let low = u16::from(frame[index + 1]) >> (8 - shift);
                ((high | low) & 0xFF) as u8
            }
        };
        for index in 0..aligned_len - 1 {
            if read_byte(index) == 0x58 && read_byte(index + 1) == 0x38 {
                offsets.push(index * 8 + shift);
            }
        }
    }
    offsets.sort_unstable();

    let mut first_valid: Option<Container> = None;
    let mut scratch = Vec::new();
    for start_bit in offsets {
        if start_bit + 32 > total_bits {
            continue;
        }
        let byte_off = start_bit / 8;
        let shift = start_bit % 8;
        let read_at = |rel_byte: usize| -> u8 {
            let idx = byte_off + rel_byte;
            if shift == 0 {
                frame[idx]
            } else {
                let high = u16::from(frame[idx]) << shift;
                let low = u16::from(frame[idx + 1]) >> (8 - shift);
                ((high | low) & 0xFF) as u8
            }
        };
        let length = (usize::from(read_at(2)) << 8) | usize::from(read_at(3));
        if length == 0 || length > MAX_BODY_BYTES {
            continue;
        }
        let Some(end_bit) = start_bit.checked_add(32).and_then(|v| v.checked_add(length * 8)) else {
            continue;
        };
        if end_bit > total_bits {
            continue;
        }
        let body: &[u8] = if shift == 0 {
            &frame[byte_off + 4..byte_off + 4 + length]
        } else {
            scratch.clear();
            scratch.reserve(length);
            for i in 0..length {
                scratch.push(read_at(4 + i));
            }
            &scratch
        };
        if let Ok(container) = parse(body) {
            if container.find(JOC_PARAMETER_PAYLOAD_ID).is_some()
                && container.find(COMPANION_PAYLOAD_ID).is_some()
            {
                return Ok(Some(container));
            }
            if first_valid.is_none() {
                first_valid = Some(container);
            }
        }
    }
    Ok(first_valid)
}

/// 受保护基础帧中的闭区间比特排除范围 `[first, last]`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExcludedBits {
    pub first: usize,
    pub last: usize,
}

/// 受保护基础帧中的半开区间字节排除范围 `[first, end)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExcludedBytes {
    pub first: usize,
    pub end: usize,
}

/// 对应 `evobh_pack`（`0x3925b8`）：从网络序基础帧中剔除所有比特排除区间并按 16-bit 字规则打包。
///
/// 尾部余比特舍入遵循 `0x3928b4..0x392954`：余 1..7 比特丢弃，余 8..15 比特低位补零凑足 16-bit 字。
pub fn pack_protected_base(frame: &[u8], excluded: &[ExcludedBits]) -> Result<Vec<u8>> {
    const MAX_RANGES: usize = 32;
    const WORD_BITS: usize = 16;
    const HALF_WORD_BITS: usize = 8;

    if (frame.len() & 1) != 0 || frame.len() > usize::MAX / 8 {
        return fail(
            ErrorKind::InvalidArgument,
            "emdf_v2",
            "Protected base must contain whole 16-bit words",
        );
    }
    if excluded.len() > MAX_RANGES {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "Too many base exclusions");
    }

    let total_bits = frame.len() * 8;
    let mut ranges: Vec<ExcludedBits> = Vec::with_capacity(excluded.len());
    for &range in excluded {
        if range.first > range.last || range.last >= total_bits {
            return fail(
                ErrorKind::InvalidArgument,
                "emdf_v2",
                "Invalid protected base bit exclusion",
            );
        }
        let at = ranges.partition_point(|existing| existing.first < range.first);
        // evobh_end_excluded_segment 忽略已登记相同起点的区间。
        if at == ranges.len() || ranges[at].first != range.first {
            ranges.insert(at, range);
        }
    }
    for i in 1..ranges.len() {
        if ranges[i].first <= ranges[i - 1].last {
            return fail(ErrorKind::InvalidArgument, "emdf_v2", "Overlapping base exclusions");
        }
    }

    let mut output = vec![0u8; frame.len()];
    let mut written = 0usize;
    let mut bit = 0usize;
    // 按保留区间整段搬运（字节对齐时直接 copy_from_slice，非对齐时按字节移位），替代逐比特循环
    let mut copy_span = |mut src: usize, end: usize| {
        if src >= end {
            return;
        }
        // 先逐位补齐到写对齐或源对齐
        while src < end && ((written & 7) != 0) {
            let value = (frame[src >> 3] >> (7 - (src & 7))) & 1;
            output[written >> 3] |= value << (7 - (written & 7));
            written += 1;
            src += 1;
        }
        let rem = end - src;
        let full_bytes = rem >> 3;
        if full_bytes > 0 {
            let dst_byte = written >> 3;
            let src_byte = src >> 3;
            let shift = src & 7;
            if shift == 0 {
                output[dst_byte..dst_byte + full_bytes]
                    .copy_from_slice(&frame[src_byte..src_byte + full_bytes]);
            } else {
                let rshift = 8 - shift;
                for i in 0..full_bytes {
                    output[dst_byte + i] =
                        (frame[src_byte + i] << shift) | (frame[src_byte + i + 1] >> rshift);
                }
            }
            src += full_bytes << 3;
            written += full_bytes << 3;
        }
        while src < end {
            let value = (frame[src >> 3] >> (7 - (src & 7))) & 1;
            output[written >> 3] |= value << (7 - (written & 7));
            written += 1;
            src += 1;
        }
    };
    for range in &ranges {
        copy_span(bit, range.first);
        bit = range.last + 1;
    }
    copy_span(bit, total_bits);

    let words = (written / WORD_BITS) + usize::from((written % WORD_BITS) >= HALF_WORD_BITS);
    output.resize(words * 2, 0);
    Ok(output)
}

/// 对应 `evo_calculate_unalignedbytes_hmac`（`0x603fc0`）：移除有序的非对齐字节排除区间。
pub fn remove_protected_byte_ranges(packed: &[u8], excluded: &[ExcludedBytes]) -> Result<Vec<u8>> {
    if excluded.len() > 6 {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "Too many unaligned byte exclusions");
    }
    let mut cursor = 0usize;
    let mut output = Vec::with_capacity(packed.len());
    for &range in excluded {
        if range.first < cursor || range.end < range.first || range.end > packed.len() {
            return fail(ErrorKind::InvalidArgument, "emdf_v2", "Invalid unaligned byte exclusion");
        }
        output.extend_from_slice(&packed[cursor..range.first]);
        cursor = range.end;
    }
    output.extend_from_slice(&packed[cursor..]);
    Ok(output)
}

/// EMDF 完整性校验密钥（`id == 0 && bytes.is_empty()` 时自动使用内建默认混淆密钥）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtectionKey {
    pub id: u64,
    pub bytes: Vec<u8>,
}

/// 主保护标签校验结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrimaryStatus {
    Match,
    Mismatch,
    Absent,
}

/// `verify_primary` 返回的完整主校验信息。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PrimaryVerification {
    pub status: PrimaryStatus,
    pub digest: Digest,
    pub secondary_required: bool,
}

/// Atmos 解码器保护校验状态（368 字节无历史状态路径，对应 `ACDDPAtmosDecoder::Initialize`）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecoderProtectionStatus {
    Accepted,
    Missing,
    Mismatch,
}

/// 含历史窗口的保护校验状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProtectionHistoryStatus {
    Absent,
    PrimaryOnly,
    SecondaryOnly,
    Both,
    Mismatch,
}

/// 对应 AudioCodecs `hmac_obf_sha256_init`（`0x39a008`）：十六进制解码后逐字节异或 `0x7a`。
fn default_key() -> [u8; 32] {
    const ENCODED: &[u8; 64] =
        b"2c16951c38232060d8975aa6cbdc54813142dc269dcc5d437697206c93871de4";
    let nibble = |c: u8| -> u8 { if c <= b'9' { c - b'0' } else { c - b'a' + 10 } };
    let mut key = [0u8; 32];
    for i in 0..key.len() {
        key[i] = ((nibble(ENCODED[2 * i]) << 4) | nibble(ENCODED[2 * i + 1])) ^ 0x7a;
    }
    key
}

struct HmacSha256 {
    inner: Sha256,
    outer: Sha256,
}

impl HmacSha256 {
    fn new(entry: &ProtectionKey) -> Self {
        let fallback = default_key();
        let key: &[u8] =
            if entry.id == 0 && entry.bytes.is_empty() { &fallback } else { &entry.bytes };
        let mut pad = [0u8; 64];
        if key.len() > pad.len() {
            let hashed = Sha256::digest(key);
            pad[..32].copy_from_slice(&hashed);
        } else {
            pad[..key.len()].copy_from_slice(key);
        }
        for byte in &mut pad {
            *byte ^= 0x36;
        }
        let mut inner = Sha256::new();
        inner.update(pad);
        for byte in &mut pad {
            *byte ^= 0x36 ^ 0x5c;
        }
        let mut outer = Sha256::new();
        outer.update(pad);
        Self { inner, outer }
    }

    fn update(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    fn finish(mut self) -> Digest {
        let inner_digest = self.inner.finalize();
        self.outer.update(inner_digest);
        let final_digest = self.outer.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&final_digest);
        out
    }
}

fn matches_digest(expected: &[u8], digest: &Digest) -> Result<bool> {
    if expected.len() > digest.len() {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "Oversized EMDF protection");
    }
    let mut difference = 0u8;
    for i in 0..expected.len() {
        difference |= expected[i] ^ digest[i];
    }
    Ok(!expected.is_empty() && difference == 0)
}

/// 计算归一化基础帧 + 清零保护位后的容器体之主 HMAC-SHA256 摘要。
///
/// `normalized_base` 须已经过 `pack_protected_base` 与 `remove_protected_byte_ranges`。
pub fn primary_digest(
    normalized_base: &[u8],
    body: &[u8],
    parsed: &Container,
    entry: &ProtectionKey,
) -> Result<Digest> {
    if entry.id != parsed.key_id {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "EMDF key ID mismatch");
    }
    if body.len() > usize::MAX / 8 {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "EMDF body too large");
    }
    let count = parsed.protection[0].len() + parsed.protection[1].len();
    let start = parsed.protection_bit_offset;
    let body_bits = body.len() * 8;
    if start > body_bits || count > (body_bits - start) / 8 {
        return fail(ErrorKind::InvalidArgument, "emdf_v2", "EMDF protection lies outside body");
    }
    // 原生解析器在计算哈希前仅清零两段保护比特，保留首尾字节的其余比特不变。
    let mut cleared = body.to_vec();
    for bit in start..(start + count * 8) {
        cleared[bit >> 3] &= !(1u8 << (7 - (bit & 7)));
    }
    let mut state = HmacSha256::new(entry);
    state.update(normalized_base);
    state.update(&cleared);
    Ok(state.finish())
}

/// 校验 EMDF 主保护标签，并返回完整摘要及是否存在次保护标签。
pub fn verify_primary(
    normalized_base: &[u8],
    body: &[u8],
    parsed: &Container,
    key: &ProtectionKey,
) -> Result<PrimaryVerification> {
    let digest = primary_digest(normalized_base, body, parsed, key)?;
    let expected = &parsed.protection[0];
    let matched = matches_digest(expected, &digest)?;
    let status = if expected.is_empty() {
        PrimaryStatus::Absent
    } else if matched {
        PrimaryStatus::Match
    } else {
        PrimaryStatus::Mismatch
    };
    Ok(PrimaryVerification {
        status,
        digest,
        secondary_required: !parsed.protection[1].is_empty(),
    })
}

/// 对应 `ACDDPAtmosDecoder` 的 368 字节无历史状态保护校验（`0x3a01b4`）。
///
/// 两个保护标签均为空返回 `Missing`；存在任一标签时仅拒绝显式失配的主标签。
pub fn verify_atmos_decoder_protection(
    normalized_base: &[u8],
    body: &[u8],
    parsed: &Container,
    key: &ProtectionKey,
) -> Result<DecoderProtectionStatus> {
    if parsed.protection[0].is_empty() && parsed.protection[1].is_empty() {
        return Ok(DecoderProtectionStatus::Missing);
    }
    let primary = verify_primary(normalized_base, body, parsed, key)?;
    Ok(if primary.status == PrimaryStatus::Mismatch {
        DecoderProtectionStatus::Mismatch
    } else {
        DecoderProtectionStatus::Accepted
    })
}

/// 维护最近 N 帧主摘要的历史环形缓冲以校验次保护标签（`0x3a01b4`）。
#[derive(Clone, Debug)]
pub struct ProtectionHistory {
    history: Vec<Digest>,
    write: usize,
    count: usize,
}

impl ProtectionHistory {
    pub fn new(capacity: usize) -> Result<Self> {
        if capacity == 0 {
            return fail(
                ErrorKind::InvalidArgument,
                "emdf_v2",
                "EMDF history needs a nonzero capacity",
            );
        }
        Ok(Self { history: vec![[0u8; 32]; capacity], write: 0, count: 0 })
    }

    pub fn reset(&mut self) {
        self.write = 0;
        self.count = 0;
    }

    pub fn verify(
        &mut self,
        normalized_base: &[u8],
        body: &[u8],
        parsed: &Container,
        key: &ProtectionKey,
    ) -> Result<ProtectionHistoryStatus> {
        if parsed.protection[0].is_empty() && parsed.protection[1].is_empty() {
            return Ok(ProtectionHistoryStatus::Absent);
        }
        if parsed.protection[0].len() > 32 || parsed.protection[1].len() > 32 {
            return fail(ErrorKind::InvalidArgument, "emdf_v2", "Oversized EMDF protection");
        }
        let primary = verify_primary(normalized_base, body, parsed, key)?;
        // 0x3a01b4 即便主摘要失配也会先写入历史，再按最新优先逆序遍历计算次摘要。
        let newest = self.write;
        self.history[self.write] = primary.digest;
        self.write = (self.write + 1) % self.history.len();
        self.count = (self.count + 1).min(self.history.len());

        let mut state = HmacSha256::new(key);
        for i in 0..self.count {
            let idx = (newest + self.history.len() - i) % self.history.len();
            state.update(&self.history[idx]);
        }
        let secondary = state.finish();
        let p = primary.status == PrimaryStatus::Match;
        let s = matches_digest(&parsed.protection[1], &secondary)?;
        Ok(if p {
            if s { ProtectionHistoryStatus::Both } else { ProtectionHistoryStatus::PrimaryOnly }
        } else if s {
            ProtectionHistoryStatus::SecondaryOnly
        } else {
            ProtectionHistoryStatus::Mismatch
        })
    }
}

/// 已通过 EMDF 保护校验并完整解析 JOC（ID14）与 OAM（ID11）的 Atmos 帧。
#[derive(Clone, Debug)]
pub struct VerifiedFrame {
    pub metadata: Container,
    pub parameters: ParameterFrame,
    pub objects: InspectedObjects,
}

/// 受保护元数据检查结果，严格保留 EVOD 的缺失（`Absent`）与校验拒绝（`Rejected`）区分。
#[derive(Clone, Debug, Default)]
pub struct ProtectedMetadata {
    pub status: EvolutionStatus,
    pub metadata: Container,
    pub diagnostic: String,
}

/// 对应 `AppleAtmos::InspectProtectedMetadata`：提取、解析并校验受保护 EMDF 容器。
///
/// 封装缺失返回 `Absent`，封装损坏/语法错误/保护失配返回 `Rejected`；
/// 归一化配置或密钥 ID 错误仍作为 `Err` 向上传播。
pub fn inspect_protected_metadata(
    compressed: &[u8],
    segments: &[Segment],
    bit_exclusions: &[ExcludedBits],
    byte_exclusions: &[ExcludedBytes],
    key: &ProtectionKey,
) -> Result<ProtectedMetadata> {
    let assembled = assemble_segments(compressed, segments)?;
    let envelope = match find_envelope(&assembled) {
        Ok(Some(env)) => env,
        Ok(None) => return Ok(ProtectedMetadata::default()),
        Err(err) => {
            return Ok(ProtectedMetadata {
                status: EvolutionStatus::Rejected,
                metadata: Container::default(),
                diagnostic: err.message,
            });
        }
    };
    let metadata = match parse(envelope.body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Ok(ProtectedMetadata {
                status: EvolutionStatus::Rejected,
                metadata: Container::default(),
                diagnostic: err.message,
            });
        }
    };
    let packed = pack_protected_base(compressed, bit_exclusions)?;
    let normalized = remove_protected_byte_ranges(&packed, byte_exclusions)?;
    if verify_atmos_decoder_protection(&normalized, envelope.body, &metadata, key)?
        != DecoderProtectionStatus::Accepted
    {
        return Ok(ProtectedMetadata {
            status: EvolutionStatus::Rejected,
            metadata: Container::default(),
            diagnostic: "Atmos frame protection failed".to_string(),
        });
    }
    Ok(ProtectedMetadata { status: EvolutionStatus::Present, metadata, diagnostic: String::new() })
}

/// 对应 `AppleAtmos::DecodeVerifiedFrame`：验证 EMDF 保护并解析 ID14 参数与 ID11 OAM 对象元数据。
pub fn decode_verified_frame(
    compressed: &[u8],
    segments: &[Segment],
    bit_exclusions: &[ExcludedBits],
    byte_exclusions: &[ExcludedBytes],
    key: &ProtectionKey,
) -> Result<VerifiedFrame> {
    let inspected =
        inspect_protected_metadata(compressed, segments, bit_exclusions, byte_exclusions, key)?;
    if inspected.status != EvolutionStatus::Present {
        let message = if inspected.diagnostic.is_empty() {
            "Atmos EMDF envelope missing".to_string()
        } else {
            inspected.diagnostic
        };
        return fail(ErrorKind::EmdfTransport, "emdf_v2", message);
    }
    let metadata = inspected.metadata;
    let joc = metadata.find(JOC_PARAMETER_PAYLOAD_ID);
    let oam = metadata.find(COMPANION_PAYLOAD_ID);
    let (Some(joc), Some(oam)) = (joc, oam) else {
        return fail(ErrorKind::EmdfSyntax, "emdf_v2", "Atmos frame is missing JOC or OAM metadata");
    };
    let parameters = decode_parameter_frame(&joc.data)?;
    let objects = inspect_object_payload(&oam.data, 160)?;
    Ok(VerifiedFrame { metadata, parameters, objects })
}
