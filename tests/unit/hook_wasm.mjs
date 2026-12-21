// Offline unit tests for web/decrypt/hook.wasm: FairPlay AES-128-CBC key loading (compact,
// additive, synthetic x86_64 white-box), fail-closed corruption rejection, and fragment decryption.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createDecipheriv } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const wasmPath = fileURLToPath(new URL('../../web/decrypt/hook.wasm', import.meta.url));
const { instance } = await WebAssembly.instantiate(fs.readFileSync(wasmPath));
const w = instance.exports;

function lastError() {
  return new TextDecoder().decode(new Uint8Array(w.memory.buffer, w.hook_error_ptr(), w.hook_error_len()));
}

function inWasm(bytes, fn) {
  const ptr = w.hook_alloc(bytes.length);
  try {
    new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
    const result = fn(ptr, bytes.length);
    const out = Buffer.from(new Uint8Array(w.memory.buffer, ptr, bytes.length));
    return { result, out };
  } finally {
    w.hook_free(ptr, bytes.length);
  }
}

function mkBox(type, body) {
  const hdr = Buffer.alloc(8);
  hdr.writeUInt32BE(body.length + 8, 0);
  hdr.write(type, 4, 'ascii');
  return Buffer.concat([hdr, body]);
}

function fullBox(flags, rest) {
  const hdr = Buffer.alloc(4);
  hdr.writeUInt32BE(flags, 0);
  return Buffer.concat([hdr, rest]);
}

/** 构造单 sample 的 fMP4 分片（moof + mdat） */
function makeFragment(sample) {
  const tfhdRest = Buffer.alloc(8);
  tfhdRest.writeUInt32BE(1, 0);
  tfhdRest.writeUInt32BE(sample.length, 4);
  const tfhd = mkBox('tfhd', fullBox(0x020010, tfhdRest));
  const senc = mkBox('senc', fullBox(0, Buffer.alloc(4)));
  const trunLen = 8 + 4 + 4 + 4;
  const moofLen = 8 + 8 + tfhd.length + senc.length + trunLen;
  const trunRest = Buffer.alloc(8);
  trunRest.writeUInt32BE(1, 0);
  trunRest.writeUInt32BE(moofLen + 8, 4);
  const trun = mkBox('trun', fullBox(0x01, trunRest));
  const moof = mkBox('moof', mkBox('traf', Buffer.concat([tfhd, senc, trun])));
  assert.equal(moof.length, moofLen);
  return { frag: Buffer.concat([moof, mkBox('mdat', sample)]), sampleOffset: moofLen + 8 };
}

/** 构造满足全部 GF(2) / Td / K10 / K0 / IV 不变量的合成 x86_64 白盒模板 */
function synthX86Template(key, iv) {
  const SBOX = new Uint8Array([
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
  ]);
  const INV_SBOX = new Uint8Array(256);
  for (let i = 0; i < 256; i++) INV_SBOX[SBOX[i]] = i;
  const RCON = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
  const gfMul = (a, b) => {
    let r = 0;
    for (let i = 0; i < 8; i++) {
      if (b & 1) r ^= a;
      a = ((a << 1) ^ (a & 0x80 ? 0x1b : 0)) & 0xff;
      b >>>= 1;
    }
    return r;
  };
  const rotl8 = (v, n) => ((v << n) | (v >>> (8 - n))) & 0xff;

  const L = new Uint8Array(256);
  const Linv = new Uint8Array(256);
  const s2 = new Uint8Array(256);
  const s2Inv = new Uint8Array(256);
  for (let x = 0; x < 256; x++) {
    const y = x ^ rotl8(x, 1) ^ rotl8(x, 3);
    L[x] = y;
    Linv[y] = x;
    const z = (x * 131 + 73) & 0xff;
    s2[x] = z;
    s2Inv[z] = x;
  }

  const cIn = 0x44;
  const cOut = 0x12;
  const r10 = 0x44;
  const cin = 0x09;
  const ctx = Buffer.alloc(0x8000);
  for (let x = 0; x < 256; x++) {
    ctx[0x4180 + x] = L[x] ^ cIn;
    ctx[0x5300 + x] = Linv[x] ^ cOut;
    ctx[0x2ee0 + x] = s2[x];
  }
  ctx[14573] = r10;
  for (let x = 0; x < 256; x++) {
    const idx = L[x] ^ cin;
    const val = L[gfMul(INV_SBOX[x], 0x0e)] ^ 0x3a;
    ctx.writeUInt32LE(((val << 16) ^ 0x11002233) >>> 0, 19136 + idx * 4);
  }

  let rk = Uint8Array.from(key);
  for (let r = 0; r < 10; r++) {
    const next = new Uint8Array(16);
    next[0] = rk[0] ^ SBOX[rk[13]] ^ RCON[r];
    next[1] = rk[1] ^ SBOX[rk[14]];
    next[2] = rk[2] ^ SBOX[rk[15]];
    next[3] = rk[3] ^ SBOX[rk[12]];
    for (let i = 4; i < 16; i++) next[i] = rk[i] ^ next[i - 4];
    rk = next;
  }

  const state = Buffer.alloc(0x2000);
  const z = (r10 ^ ctx[0x4180]) & 0xff;
  const k10Slots = [
    [888, -1], [1736, -1], [1304, -1], [1680, -1],
    [760, -1], [1712, -1], [1128, -1], [1288, -1],
    [0, 0], [0, 1], [1280, -1], [1320, -1],
    [776, -1], [1672, -1], [1312, -1], [1096, -1],
  ];
  const k0Slots = [0x3f8, 0x760, 0x5d8, 0x548, 0x430, 0x700, 0x578, 0x510, 0x348, 0x770, 0x780, 0x740, 0x4d8, 0x640, 0x560, 0x5c0];
  const ivSlots = [376, 400, 280, 992, 352, 392, 224, 288, 256, 208, 248, 264, 240, 232, 1040, 192];
  let rcx = 0;
  let rax = 0;
  for (let i = 0; i < 16; i++) {
    const raw = L[rk[i]] ^ cin ^ z ^ 0x4d;
    const [off, reg] = k10Slots[i];
    if (reg === 0) rcx = s2Inv[raw];
    else if (reg === 1) rax = raw;
    else state[0x2000 - off] = s2Inv[raw];
  }
  for (let i = 0; i < 16; i++) {
    state[0x2000 - k0Slots[i]] = s2Inv[L[key[i] ^ 0x76 ^ cOut] ^ 0x4d];
    state[0x2000 - ivSlots[i]] = L[iv[i]];
  }
  return {
    ctx: ctx.toString('base64'),
    state: state.toString('base64'),
    rcx: `0x${rcx.toString(16)}`,
    rax: `0x${rax.toString(16)}`,
    rdx: '0x40',
    r9: '0x0',
    rbp: '0x0',
  };
}

test('hook.wasm prefetch key decrypts golden Temari vector byte-for-byte', () => {
  const sample = Buffer.from('031425364758697a8b9cadbecfe0f102132435465768798a9bacbdcedff00112233445566778899aabbccddeef001122334455', 'hex');
  const expected = Buffer.from('32e86069db9721d692d525aadf37a730d36736580cad8f4e3e93e4becf8e3c0daf8b0f90b3351d64e06ccd33a5b8e914334455', 'hex');
  const prefetch = w.hook_prefetch_key();
  const keyOut = inWasm(Buffer.alloc(32), (ptr) => w.hook_key_bytes(prefetch, ptr));
  assert.equal(keyOut.result, 1);
  assert.equal(keyOut.out.subarray(0, 16).toString('hex'), '32b8ade1769e26b1ffb8986352793fc6');
  assert.equal(keyOut.out.subarray(16, 32).toString('hex'), '01fd9a7b55fb7021ec2a7421e38a21f7');
  const { frag, sampleOffset } = makeFragment(sample);
  const { result, out } = inWasm(frag, (ptr, len) => w.hook_decrypt_fragment(prefetch, ptr, len));
  assert.equal(result, 1);
  assert.deepEqual(out.subarray(sampleOffset, sampleOffset + sample.length), expected);
  assert.equal(out.includes(Buffer.from('senc')), false);
});

test('hook.wasm loads compact aes128cbc, additive aesKey/aesIv, and x86 white-box templates', () => {
  const key = Buffer.from('2f8d8ddce4b2f51a38f732b01dfb7d77', 'hex');
  const iv = Buffer.from('36977bf2526db267bd47aa4fc3e5ffed', 'hex');
  const sample = Buffer.alloc(53);
  for (let i = 0; i < sample.length; i++) sample[i] = (i * 29 + 7) & 0xff;

  // Node crypto 参考结果（前 48 字节 AES-128-CBC，后 5 字节明文保留）
  const decipher = createDecipheriv('aes-128-cbc', key, iv);
  decipher.setAutoPadding(false);
  const expected = Buffer.concat([decipher.update(sample.subarray(0, 48)), decipher.final(), sample.subarray(48)]);

  const payloads = [
    JSON.stringify({ arch: 'aes128cbc', key: key.toString('base64').replace(/=+$/, ''), iv: iv.toString('base64').replace(/=+$/, '') }),
    JSON.stringify({ aesKey: key.toString('base64'), aesIv: iv.toString('base64') }),
    JSON.stringify(synthX86Template(key, iv)),
  ];

  for (const json of payloads) {
    const { result: handle } = inWasm(Buffer.from(json), (ptr, len) => w.hook_key_load(ptr, len));
    assert.ok(handle !== 0, `expected valid handle, got error: ${lastError()}`);
    try {
      const keyOut = inWasm(Buffer.alloc(32), (ptr) => w.hook_key_bytes(handle, ptr));
      assert.equal(keyOut.result, 1, lastError());
      assert.deepEqual(keyOut.out, Buffer.concat([key, iv]));
      const { frag, sampleOffset } = makeFragment(sample);
      const { result: ok, out } = inWasm(frag, (ptr, len) => w.hook_decrypt_fragment(handle, ptr, len));
      assert.equal(ok, 1, lastError());
      assert.deepEqual(out.subarray(sampleOffset, sampleOffset + sample.length), expected);
    } finally {
      w.hook_key_free(handle);
    }
  }
});

test('hook.wasm fails closed on corrupted templates', () => {
  const bad = [
    JSON.stringify({ ctx: 'invalid', state: 'invalid' }),
    JSON.stringify({ arch: 'aes128cbc', key: 'AAAA', iv: 'AAAA' }),
    'not json',
  ];
  for (const json of bad) {
    const { result: handle } = inWasm(Buffer.from(json), (ptr, len) => w.hook_key_load(ptr, len));
    assert.equal(handle, 0);
    assert.ok(lastError().length > 0);
  }
  const nullKey = inWasm(Buffer.alloc(32), (ptr) => w.hook_key_bytes(0, ptr));
  assert.equal(nullKey.result, 0);
  assert.ok(lastError().length > 0);
  assert.equal(w.hook_key_bytes(w.hook_prefetch_key(), 0), 0);
  assert.ok(lastError().length > 0);
});
