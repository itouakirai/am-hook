//! FairPlay 歌曲密钥解析、x86_64 白盒模板转 AES-128-CBC 密钥/IV，以及 SAMPLE-AES 样本解密。
//!
//! 支持三种 `/key` 响应 `data` 格式（与 hiro-manager / amcore-hiro-ts 一致）：
//!   1. 紧凑 AES-128-CBC：`{"arch":"aes128cbc","key":"<b64>","iv":"<b64>"}`；
//!   2. 附加字段：`{"aesKey":"<b64>","aesIv":"<b64>", ...}`（无效且含 `ctx` 时回退到白盒提取）；
//!   3. 传统 wrapper-lite x86_64 白盒模板（`ctx`、`state`、`rcx`、`rax`、`rdx`、`r9`、`rbp`）：
//!      通过 GF(2) 线性映射与 Td 表提取第 10 轮密钥 `K10`，反推 AES-128 主密钥 `K0`，
//!      再与第 10 轮状态槽中的 `K0` 交叉校验（不匹配时 fail-closed），并提取 16 字节 IV。

// cipher 0.4 以 generic-array 0.14 表示块，最新 0.14 标了 deprecated（与 crates/am-media/src/crypto.rs 相同）
#![allow(deprecated)]

use std::collections::HashMap;
use std::sync::OnceLock;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};

/// 预取 key：每条轨道开头的 fragment 使用（通常只有第一个，也可能更多），之后换成轨道 key
pub const PREFETCH_KEY_URI: &str = "skd://itunes.apple.com/P000000000/s1/e1";

/// 内嵌的预取密钥 AES-128-CBC 密钥与 IV（提取自固定的 Apple 预取白盒模板，32 字节替代原先的 40 KB 白盒表）
const PREFETCH_KEY: [u8; 16] = [
    0x32, 0xb8, 0xad, 0xe1, 0x76, 0x9e, 0x26, 0xb1,
    0xff, 0xb8, 0x98, 0x63, 0x52, 0x79, 0x3f, 0xc6,
];
const PREFETCH_IV: [u8; 16] = [
    0x01, 0xfd, 0x9a, 0x7b, 0x55, 0xfb, 0x70, 0x21,
    0xec, 0x2a, 0x74, 0x21, 0xe3, 0x8a, 0x21, 0xf7,
];

const CTX_SIZE: usize = 0x8000;
const STATE_SIZE: usize = 0x2000;
const TD_OFFSET: usize = 19136;

/// x86_64 白盒 `state` 中存放第 10 轮明文密钥 `K0` 的 16 个槽位偏移（相对 `0x2000`）
const X86_K0_SLOTS: [usize; 16] = [
    0x3f8, 0x760, 0x5d8, 0x548, 0x430, 0x700, 0x578, 0x510,
    0x348, 0x770, 0x780, 0x740, 0x4d8, 0x640, 0x560, 0x5c0,
];

/// x86_64 白盒 `state` 中存放 16 字节 IV 的槽位偏移（相对 `0x2000`）
const X86_IV_SLOTS: [usize; 16] = [
    376, 400, 280, 992,
    352, 392, 224, 288,
    256, 208, 248, 264,
    240, 232, 1040, 192,
];

const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_INV_SBOX: [u8; 256] = {
    let mut inv = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        inv[AES_SBOX[i] as usize] = i as u8;
        i += 1;
    }
    inv
};

const AES_RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

/// FairPlay SAMPLE-AES 解密密钥（AES-128-CBC 密钥、IV 与预展开轮密钥）
#[derive(Clone)]
pub struct FairPlayKey {
    key: [u8; 16],
    iv: [u8; 16],
    cipher: aes::Aes128,
}

impl FairPlayKey {
    pub fn new(key: [u8; 16], iv: [u8; 16]) -> Self {
        let cipher = aes::Aes128::new(GenericArray::from_slice(&key));
        Self { key, iv, cipher }
    }

    pub fn key(&self) -> &[u8; 16] {
        &self.key
    }

    pub fn iv(&self) -> &[u8; 16] {
        &self.iv
    }

    /// 解析 `/key` 响应的 `data` JSON（紧凑 `aes128cbc`、`aesKey`/`aesIv` 或 x86_64 白盒模板）
    pub fn from_json(json: &str) -> Result<Self, String> {
        let map = parse_json_object(json)?;
        let get_str = |name: &str| match map.get(name) {
            Some(JsonVal::Str(s)) => Some(s.as_str()),
            _ => None,
        };

        if get_str("arch") == Some("aes128cbc") {
            let key_b64 = get_str("key").ok_or("aes128cbc key payload requires 'key' field")?;
            let iv_b64 = get_str("iv").ok_or("aes128cbc key payload requires 'iv' field")?;
            let (key, iv) = decode_key_iv(key_b64, iv_b64)?;
            return Ok(Self::new(key, iv));
        }

        if let (Some(key_b64), Some(iv_b64)) = (get_str("aesKey"), get_str("aesIv")) {
            match decode_key_iv(key_b64, iv_b64) {
                Ok((key, iv)) => return Ok(Self::new(key, iv)),
                Err(err) if get_str("ctx").is_none() => return Err(err),
                Err(_) => {}
            }
        }

        let ctx_b64 = get_str("ctx").ok_or("key payload has neither aes128cbc nor ctx field")?;
        let state_b64 = get_str("state").ok_or("key template missing 'state' field")?;
        let ctx = base64_decode(ctx_b64).map_err(|e| format!("decode key template ctx: {e}"))?;
        if ctx.len() < CTX_SIZE {
            return Err(format!("key template ctx is {} bytes, want at least {CTX_SIZE}", ctx.len()));
        }
        let state = base64_decode(state_b64).map_err(|e| format!("decode key template state: {e}"))?;
        if state.len() < STATE_SIZE {
            return Err(format!("key template state is {} bytes, want at least {STATE_SIZE}", state.len()));
        }
        let rcx = parse_optional_register("rcx", map.get("rcx"))?;
        let rax = parse_optional_register("rax", map.get("rax"))?;
        let _ = parse_optional_register("rdx", map.get("rdx"))?;
        let _ = parse_optional_register("r9", map.get("r9"))?;
        let _ = parse_optional_register("rbp", map.get("rbp"))?;

        let (key, iv) = extract_x86_aes_key(&ctx, &state, rcx, rax)?;
        Ok(Self::new(key, iv))
    }

    /// 序列化为与 hiro-manager / amcore-hiro-ts 一致的紧凑 JSON（~85 字节，无填充 base64）
    pub fn to_compact_json(&self) -> String {
        format!(
            r#"{{"arch":"aes128cbc","key":"{}","iv":"{}"}}"#,
            base64_encode_nopad(&self.key),
            base64_encode_nopad(&self.iv)
        )
    }

    /// 原地解密一个 FairPlay SAMPLE-AES 样本：每条样本重置 IV，按 AES-128-CBC 解密整 16 字节块，
    /// 末尾不足 16 字节的尾部保持明文不变。
    pub fn decrypt_sample_in_place(&self, sample: &mut [u8]) {
        let mut prev = self.iv;
        for block in sample.chunks_exact_mut(16) {
            let saved: [u8; 16] = block.try_into().unwrap();
            self.cipher.decrypt_block(GenericArray::from_mut_slice(block));
            for (b, p) in block.iter_mut().zip(prev.iter()) {
                *b ^= p;
            }
            prev = saved;
        }
    }
}

/// 内嵌的预取密钥（首次调用时初始化）
pub fn prefetch_key() -> &'static FairPlayKey {
    static PREFETCH: OnceLock<FairPlayKey> = OnceLock::new();
    PREFETCH.get_or_init(|| FairPlayKey::new(PREFETCH_KEY, PREFETCH_IV))
}

/// 解析 `/key` 响应 `data` JSON 为 [`FairPlayKey`]
pub fn key_from_json(json: &str) -> Result<FairPlayKey, String> {
    FairPlayKey::from_json(json)
}

/* ---------- x86_64 白盒模板 -> AES-128-CBC 提取 ---------- */

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            r ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    r
}

fn is_gf2_linear(tbl: &[u8; 256]) -> bool {
    if tbl[0] != 0 {
        return false;
    }
    for i in 1..256usize {
        let lb = i & i.wrapping_neg();
        if tbl[i] != (tbl[i ^ lb] ^ tbl[lb]) {
            return false;
        }
    }
    true
}

fn build_linear_maps(t_in: &[u8], t_out: &[u8]) -> Option<([u8; 256], [u8; 256])> {
    if t_in.len() < 256 || t_out.len() < 256 {
        return None;
    }
    let c_in = t_in[0];
    let c_out = t_out[0];
    let mut l = [0u8; 256];
    let mut l_inv = [0u8; 256];
    for i in 0..256 {
        l[i] = t_in[i] ^ c_in;
        l_inv[i] = t_out[i] ^ c_out;
    }
    if !is_gf2_linear(&l) {
        return None;
    }
    for i in 0..256 {
        if l_inv[l[i] as usize] != i as u8 {
            return None;
        }
    }
    Some((l, l_inv))
}

fn find_td_cin(td_bytes: &[u8], l: &[u8; 256], l_inv: &[u8; 256]) -> Option<u8> {
    if td_bytes.len() < 1024 {
        return None;
    }
    let word = |idx: u8| -> u32 {
        let off = (idx as usize) << 2;
        u32::from_le_bytes(td_bytes[off..off + 4].try_into().unwrap())
    };
    let mut target = [0u8; 256];
    for x in 0..256 {
        target[x] = gf_mul(AES_INV_SBOX[x], 0x0e);
    }
    let check = |cin: u8| -> bool {
        for shift in [0u32, 8, 16, 24] {
            let c0 = l_inv[((word(l[0] ^ cin) >> shift) & 0xff) as usize] ^ target[0];
            if (1..256).all(|x| (l_inv[((word(l[x] ^ cin) >> shift) & 0xff) as usize] ^ target[x]) == c0) {
                return true;
            }
        }
        false
    };
    if check(0xe5) {
        return Some(0xe5);
    }
    (0u8..=255).find(|&c| c != 0xe5 && check(c))
}

/// 由 AES-128 第 10 轮密钥 `K10` 逆推原始密钥 `K0`
fn invert_aes128_key_schedule(k10: [u8; 16]) -> [u8; 16] {
    let mut rk = k10;
    for r in (0..10).rev() {
        let mut prev = [0u8; 16];
        for i in 0..4 {
            prev[12 + i] = rk[12 + i] ^ rk[8 + i];
            prev[8 + i] = rk[8 + i] ^ rk[4 + i];
            prev[4 + i] = rk[4 + i] ^ rk[i];
        }
        prev[0] = rk[0] ^ AES_SBOX[prev[13] as usize] ^ AES_RCON[r];
        prev[1] = rk[1] ^ AES_SBOX[prev[14] as usize];
        prev[2] = rk[2] ^ AES_SBOX[prev[15] as usize];
        prev[3] = rk[3] ^ AES_SBOX[prev[12] as usize];
        rk = prev;
    }
    rk
}

/// 从 x86_64 白盒模板提取 16 字节 AES-128 密钥与 16 字节 IV，并与第 10 轮 `K0` 槽位交叉校验。
/// 不执行完整白盒轮链：第 1 轮在全零密文下直接给出编码后的 `K10`，与第 10 轮的 `K0` 槽位经 10 轮
/// 非线性密钥扩展校验，二者不一致或表结构无效时一律失败返回。
fn extract_x86_aes_key(ctx: &[u8], state: &[u8], rcx: u32, rax: u32) -> Result<([u8; 16], [u8; 16]), String> {
    let s1 = &ctx[0x5300..0x5400];
    let s2 = &ctx[0x2ee0..0x2fe0];
    let t_in = &ctx[0x4180..0x4280];

    let (l, l_inv) = build_linear_maps(t_in, s1)
        .ok_or("AES-128-CBC key extraction failed: x86 input/output tables are not a GF(2)-linear bijection")?;
    let cin = find_td_cin(&ctx[TD_OFFSET..TD_OFFSET + 1024], &l, &l_inv)
        .ok_or("AES-128-CBC key extraction failed: x86 Td input mask not found")?;

    let st_byte = |off: usize| -> u8 { state[STATE_SIZE - off] };
    let b = |off: usize| -> u8 { s2[st_byte(off) as usize] };
    let z = ctx[14573] ^ t_in[0];

    // 与 round1_mid 中第 2 列合并逻辑逐位一致（兼容 rax 高位非零的情况）
    let rcx_8 = ((s2[(rcx & 0xff) as usize] as u32) << 16) ^ 0x004d_0000;
    let rax_7 = ((rax ^ 14) << 8).wrapping_sub(0x5101_0000) ^ 0xaeff_4300;
    let rcx_32 = (b(1280) as u32) ^ 0x4d;
    let rcx_40 = (rax_7 | rcx_8 | rcx_32) << 8;

    let idx: [u8; 16] = [
        b(888) ^ z ^ 0x4d,
        b(1736) ^ z ^ 0x4d,
        b(1304) ^ z ^ 0x4d,
        b(1680) ^ z ^ 0x4d,
        b(760) ^ z ^ 0x4d,
        b(1712) ^ z ^ 0x4d,
        b(1128) ^ z ^ 0x4d,
        b(1288) ^ z ^ 0x4d,
        ((rcx_40 >> 24) as u8) ^ z,
        ((rcx_40 >> 16) as u8) ^ z,
        ((rcx_40 >> 8) as u8) ^ z,
        b(1320) ^ z ^ 0x4d,
        b(776) ^ z ^ 0x4d,
        b(1672) ^ z ^ 0x4d,
        b(1312) ^ z ^ 0x4d,
        b(1096) ^ z ^ 0x4d,
    ];

    let mut k10 = [0u8; 16];
    for i in 0..16 {
        k10[i] = l_inv[(idx[i] ^ cin) as usize];
    }
    let key = invert_aes128_key_schedule(k10);

    // 与第 10 轮状态槽中的 K0 交叉校验，防止损坏或不兼容的白盒模板静默产出错误密钥
    let mut k0 = [0u8; 16];
    for i in 0..16 {
        k0[i] = s1[(b(X86_K0_SLOTS[i]) ^ 0x4d) as usize] ^ 0x76;
    }
    if key != k0 {
        return Err("AES-128-CBC self-verification failed: x86 K10/K0 key mismatch".into());
    }

    let mut iv = [0u8; 16];
    for i in 0..16 {
        iv[i] = l_inv[st_byte(X86_IV_SLOTS[i]) as usize];
    }
    Ok((key, iv))
}

fn decode_key_iv(key_b64: &str, iv_b64: &str) -> Result<([u8; 16], [u8; 16]), String> {
    let key = base64_decode(key_b64).map_err(|e| format!("decode aes key: {e}"))?;
    let key: [u8; 16] = key
        .try_into()
        .map_err(|v: Vec<u8>| format!("aes key is {} bytes, want 16", v.len()))?;
    let iv = base64_decode(iv_b64).map_err(|e| format!("decode aes iv: {e}"))?;
    let iv: [u8; 16] = iv
        .try_into()
        .map_err(|v: Vec<u8>| format!("aes iv is {} bytes, want 16", v.len()))?;
    Ok((key, iv))
}

fn parse_optional_register(name: &str, val: Option<&JsonVal>) -> Result<u32, String> {
    let s = match val {
        None | Some(JsonVal::Null) => return Ok(0),
        Some(JsonVal::Str(s)) => s.as_str(),
        Some(JsonVal::Other) => return Err(format!("key template {name} must be a hex string")),
    };
    let clean = s.trim();
    let clean = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")).unwrap_or(clean);
    if clean.is_empty() || clean.len() > 16 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("key template {name} is not valid hex"));
    }
    let v = u64::from_str_radix(clean, 16).map_err(|e| format!("bad hex for {name}: {e}"))?;
    Ok(v as u32)
}

/* ---------- 轻量 JSON 对象解析（无 serde 依赖，避免增大 wasm） ---------- */

enum JsonVal {
    Str(String),
    Null,
    Other,
}

fn parse_json_object(input: &str) -> Result<HashMap<String, JsonVal>, String> {
    let mut p = JsonParser { input, b: input.as_bytes(), pos: 0 };
    p.skip_ws();
    if p.peek() != Some(b'{') {
        return Err("key payload must be a JSON object".into());
    }
    p.pos += 1;
    let mut map = HashMap::new();
    p.skip_ws();
    if p.peek() == Some(b'}') {
        p.pos += 1;
        p.skip_ws();
        return if p.pos == p.b.len() { Ok(map) } else { Err("trailing characters after JSON object".into()) };
    }
    loop {
        p.skip_ws();
        let key = p.parse_string()?;
        p.skip_ws();
        if p.peek() != Some(b':') {
            return Err("expected ':' in JSON object".into());
        }
        p.pos += 1;
        p.skip_ws();
        let val = match p.peek() {
            Some(b'"') => JsonVal::Str(p.parse_string()?),
            Some(b'n') => {
                p.expect_bytes(b"null")?;
                JsonVal::Null
            }
            _ => {
                p.skip_value(0)?;
                JsonVal::Other
            }
        };
        map.insert(key, val);
        p.skip_ws();
        match p.peek() {
            Some(b',') => p.pos += 1,
            Some(b'}') => {
                p.pos += 1;
                break;
            }
            _ => return Err("expected ',' or '}' in JSON object".into()),
        }
    }
    p.skip_ws();
    if p.pos != p.b.len() {
        return Err("trailing characters after JSON object".into());
    }
    Ok(map)
}

struct JsonParser<'a> {
    input: &'a str,
    b: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.peek() {
            self.pos += 1;
        }
    }

    fn expect_bytes(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.b.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err("invalid JSON literal".into())
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected JSON string".into());
        }
        self.pos += 1;
        let start = self.pos;
        // 快路径：没有转义字符时直接切片（ctx / state 等长 base64 字段都走这里）
        let mut has_escape = false;
        while self.pos < self.b.len() {
            match self.b[self.pos] {
                b'"' => {
                    let s = self.input[start..self.pos].to_owned();
                    self.pos += 1;
                    return Ok(s);
                }
                b'\\' => {
                    has_escape = true;
                    break;
                }
                0x00..=0x1f => return Err("unescaped control character in JSON string".into()),
                _ => self.pos += 1,
            }
        }
        if !has_escape {
            return Err("unterminated JSON string".into());
        }
        let mut out = String::from(&self.input[start..self.pos]);
        while self.pos < self.b.len() {
            let ch = self.b[self.pos];
            if ch == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if ch == b'\\' {
                self.pos += 1;
                let esc = *self.b.get(self.pos).ok_or("truncated JSON escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.b.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("unpaired UTF-16 high surrogate in JSON string".into());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid UTF-16 low surrogate in JSON string".into());
                            }
                            let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            out.push(char::from_u32(cp).ok_or("invalid Unicode scalar value")?);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err("unpaired UTF-16 low surrogate in JSON string".into());
                        } else {
                            out.push(char::from_u32(code as u32).ok_or("invalid Unicode escape")?);
                        }
                    }
                    _ => return Err("invalid JSON escape sequence".into()),
                }
            } else if ch < 0x20 {
                return Err("unescaped control character in JSON string".into());
            } else {
                let seg_start = self.pos;
                while self.pos < self.b.len() && self.b[self.pos] != b'"' && self.b[self.pos] != b'\\' && self.b[self.pos] >= 0x20 {
                    self.pos += 1;
                }
                out.push_str(&self.input[seg_start..self.pos]);
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let hex = self
            .input
            .get(self.pos..self.pos + 4)
            .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("invalid \\uXXXX escape in JSON string")?;
        self.pos += 4;
        u16::from_str_radix(hex, 16).map_err(|_| "invalid \\uXXXX escape in JSON string".into())
    }

    fn skip_value(&mut self, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err("JSON nesting too deep".into());
        }
        self.skip_ws();
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    let _ = self.parse_string()?;
                    self.skip_ws();
                    if self.peek() != Some(b':') {
                        return Err("expected ':' in nested JSON object".into());
                    }
                    self.pos += 1;
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected ',' or '}' in nested JSON object".into()),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected ',' or ']' in JSON array".into()),
                    }
                }
            }
            Some(b't') => self.expect_bytes(b"true"),
            Some(b'f') => self.expect_bytes(b"false"),
            Some(b'n') => self.expect_bytes(b"null"),
            Some(b'-' | b'0'..=b'9') => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                if self.pos == start { Err("invalid JSON number".into()) } else { Ok(()) }
            }
            _ => Err("unexpected token in JSON".into()),
        }
    }
}

/* ---------- base64（支持标准与 URL 安全字母表、有无 `=` 填充） ---------- */

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode_nopad(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..=chunk.len() {
            out.push(B64_ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buf = 0u32;
    let mut bits = 0u32;
    let mut saw_pad = false;
    let mut count = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return Err("non-padding character after '='".into());
        }
        let v = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("invalid base64 character".into()),
        };
        buf = (buf << 6) | v;
        bits += 6;
        count += 1;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    if count % 4 == 1 {
        return Err("invalid base64 length".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_decode(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// 构造一个满足全部白盒不变量的合成 x86_64 白盒模板，用于离线验证提取与校验逻辑
    fn synth_test_x86_template(key: [u8; 16], iv: [u8; 16], cin: u8, c_in: u8, c_out: u8, r10_3: u8) -> (Vec<u8>, Vec<u8>, u32, u32) {
        // 非平凡可逆 GF(2) 线性映射：L(x) = x ^ rotl(x, 1) ^ rotl(x, 3)（在 GF(2)^8 上满秩）
        let mut l = [0u8; 256];
        let mut l_inv = [0u8; 256];
        for (x, slot) in l.iter_mut().enumerate() {
            let b = x as u8;
            let y = b ^ b.rotate_left(1) ^ b.rotate_left(3);
            *slot = y;
            l_inv[y as usize] = b;
        }
        assert!(is_gf2_linear(&l));
        for x in 0..256 {
            assert_eq!(l_inv[l[x] as usize], x as u8);
        }

        // 可逆 s2 表
        let mut s2 = [0u8; 256];
        let mut s2_inv = [0u8; 256];
        for (x, slot) in s2.iter_mut().enumerate() {
            let y = (x as u8).wrapping_mul(131).wrapping_add(73);
            *slot = y;
            s2_inv[y as usize] = x as u8;
        }

        let mut ctx = vec![0u8; CTX_SIZE];
        let mut s1 = [0u8; 256];
        for x in 0..256 {
            ctx[0x4180 + x] = l[x] ^ c_in;
            s1[x] = l_inv[x] ^ c_out;
            ctx[0x5300 + x] = s1[x];
            ctx[0x2ee0 + x] = s2[x];
        }
        ctx[14573] = r10_3;

        // 填充 Td 表（在 shift = 16 上放入 L[gf_mul(INV_SBOX[x], 0x0e)] ^ mask）
        for x in 0..256usize {
            let table_idx = (l[x] ^ cin) as usize;
            let val = l[gf_mul(AES_INV_SBOX[x], 0x0e) as usize] ^ 0x3a;
            let word = ((val as u32) << 16) ^ 0x1100_2233;
            let off = TD_OFFSET + table_idx * 4;
            ctx[off..off + 4].copy_from_slice(&word.to_le_bytes());
        }

        // 正向扩展 key -> k10
        let mut rk = key;
        for &rcon in &AES_RCON {
            let mut next = [0u8; 16];
            next[0] = rk[0] ^ AES_SBOX[rk[13] as usize] ^ rcon;
            next[1] = rk[1] ^ AES_SBOX[rk[14] as usize];
            next[2] = rk[2] ^ AES_SBOX[rk[15] as usize];
            next[3] = rk[3] ^ AES_SBOX[rk[12] as usize];
            for i in 4..16 {
                next[i] = rk[i] ^ next[i - 4];
            }
            rk = next;
        }
        let k10 = rk;

        let mut state = vec![0u8; STATE_SIZE];
        let z = r10_3 ^ ctx[0x4180];
        let k10_slots: [(usize, i32); 16] = [
            (888, -1), (1736, -1), (1304, -1), (1680, -1),
            (760, -1), (1712, -1), (1128, -1), (1288, -1),
            (0, 0), (0, 1), (1280, -1), (1320, -1),
            (776, -1), (1672, -1), (1312, -1), (1096, -1),
        ];
        let mut rcx = 0u32;
        let mut rax = 0u32;
        for i in 0..16 {
            let raw = l[k10[i] as usize] ^ cin ^ z ^ 0x4d;
            let (off, reg) = k10_slots[i];
            if reg == 0 {
                rcx = s2_inv[raw as usize] as u32;
            } else if reg == 1 {
                rax = raw as u32;
            } else {
                state[STATE_SIZE - off] = s2_inv[raw as usize];
            }
        }
        for i in 0..16 {
            // s1[s2[x] ^ 0x4d] ^ 0x76 == key[i]
            let s1_idx = l[(key[i] ^ 0x76 ^ c_out) as usize];
            state[STATE_SIZE - X86_K0_SLOTS[i]] = s2_inv[(s1_idx ^ 0x4d) as usize];
            state[STATE_SIZE - X86_IV_SLOTS[i]] = l[iv[i] as usize];
        }
        (ctx, state, rcx, rax)
    }

    /// 预取密钥的黄金测试向量（由旧版 Temari 预取模板对 51 字节输入解密产出），保证逐字节兼容
    #[test]
    fn prefetch_key_matches_temari_golden_vector() {
        let mut buf = hex_decode("031425364758697a8b9cadbecfe0f102132435465768798a9bacbdcedff00112233445566778899aabbccddeef001122334455");
        let expected = hex_decode("32e86069db9721d692d525aadf37a730d36736580cad8f4e3e93e4becf8e3c0daf8b0f90b3351d64e06ccd33a5b8e914334455");
        prefetch_key().decrypt_sample_in_place(&mut buf);
        assert_eq!(buf, expected);
    }

    #[test]
    fn parses_compact_and_additive_aes_payloads() {
        let compact = prefetch_key().to_compact_json();
        assert_eq!(compact, r#"{"arch":"aes128cbc","key":"Mrit4XaeJrH/uJhjUnk/xg","iv":"Af2ae1X7cCHsKnQh44oh9w"}"#);
        let parsed = key_from_json(&compact).unwrap();
        assert_eq!(parsed.key(), &PREFETCH_KEY);
        assert_eq!(parsed.iv(), &PREFETCH_IV);

        // 带填充与 base64url、嵌套附加字段均可解析
        let url_safe = r#"{"meta":{"x":[1,true,null,"ok"]},"arch":"aes128cbc","key":"Mrit4XaeJrH_uJhjUnk_xg==","iv":"Af2ae1X7cCHsKnQh44oh9w=="}"#;
        let parsed = key_from_json(url_safe).unwrap();
        assert_eq!(parsed.key(), &PREFETCH_KEY);
        assert_eq!(parsed.iv(), &PREFETCH_IV);

        // 附加字段 aesKey / aesIv
        let additive = r#"{"aesKey":"Mrit4XaeJrH/uJhjUnk/xg","aesIv":"Af2ae1X7cCHsKnQh44oh9w","extra":123}"#;
        let parsed = key_from_json(additive).unwrap();
        assert_eq!(parsed.key(), &PREFETCH_KEY);
        assert_eq!(parsed.iv(), &PREFETCH_IV);
    }

    #[test]
    fn extracts_x86_template_and_fails_closed_on_corruption() {
        let key = [0x2f, 0x8d, 0x8d, 0xdc, 0xe4, 0xb2, 0xf5, 0x1a, 0x38, 0xf7, 0x32, 0xb0, 0x1d, 0xfb, 0x7d, 0x77];
        let iv = [0x36, 0x97, 0x7b, 0xf2, 0x52, 0x6d, 0xb2, 0x67, 0xbd, 0x47, 0xaa, 0x4f, 0xc3, 0xe5, 0xff, 0xed];
        let (ctx, state, rcx, rax) = synth_test_x86_template(key, iv, 0x09, 0x44, 0x12, 0x44);
        let json = format!(
            r#"{{"adamId":"1691044818","ctx":"{}","state":"{}","rcx":"0x{rcx:x}","rax":"0x{rax:x}","rdx":"0x40","r9":"0x7e913c0f1470","rbp":"0x7e913c0fbe90"}}"#,
            base64_encode_nopad(&ctx),
            base64_encode_nopad(&state),
        );
        let parsed = key_from_json(&json).unwrap();
        assert_eq!(parsed.key(), &key);
        assert_eq!(parsed.iv(), &iv);

        // 无效的 aesKey/aesIv 且带有合法 ctx 时回退到白盒提取
        let fallback_json = format!(
            r#"{{"aesKey":"bad","aesIv":"bad","ctx":"{}","state":"{}","rcx":"0x{rcx:x}","rax":"0x{rax:x}"}}"#,
            base64_encode_nopad(&ctx),
            base64_encode_nopad(&state),
        );
        let parsed = key_from_json(&fallback_json).unwrap();
        assert_eq!(parsed.key(), &key);
        assert_eq!(parsed.iv(), &iv);

        // 篡改 K0 槽位 -> K10/K0 交叉校验必须失败（fail-closed）
        let mut bad_state = state.clone();
        bad_state[STATE_SIZE - X86_K0_SLOTS[0]] ^= 1;
        assert!(extract_x86_aes_key(&ctx, &bad_state, rcx, rax).is_err());

        // 篡改 rcx -> K10 变化，交叉校验失败
        assert!(extract_x86_aes_key(&ctx, &state, rcx ^ 1, rax).is_err());

        // 篡改 L 表破坏 GF(2) 线性 -> 失败
        let mut bad_ctx = ctx.clone();
        bad_ctx[0x4180 + 5] ^= 1;
        assert!(extract_x86_aes_key(&bad_ctx, &state, rcx, rax).is_err());

        // 篡改 Td 表（shift = 16 对应的第 2 字节）-> 失败
        let mut bad_td = ctx.clone();
        bad_td[TD_OFFSET + 2] ^= 0xff;
        assert!(extract_x86_aes_key(&bad_td, &state, rcx, rax).is_err());
    }

    #[test]
    fn json_parser_rejects_malformed_and_handles_multibyte_after_backslash_u() {
        assert!(key_from_json(r#"{"arch":"aes128cbc","x":"\u中文"}"#).is_err());
        assert!(key_from_json("[]").is_err());
        assert!(key_from_json(r#"{"ctx":"invalid","state":"invalid"}"#).is_err());
        assert!(key_from_json(r#"{"arch":"aes128cbc","key":"AAAA","iv":"AAAA"}"#).is_err());
    }
}
