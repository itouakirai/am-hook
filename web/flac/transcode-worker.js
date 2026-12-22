/* ALAC fMP4 -> FLAC fMP4 for MSE. Loaded only when an ALAC track is played. */
'use strict';

if (typeof importScripts === 'function') importScripts('/assets/media/fmp4.js');
const { boxes, audioTrack, patchInit, sourceSamples, muxFragment } = typeof AmFmp4 === 'object' ? AmFmp4 : require('../media/fmp4.js');

const FLAC_WASM_URL = '/assets/flac/flac.wasm';
// Minimal ftyp+moov reference from an FFmpeg FLAC fMP4; patchInit fills stream-specific fields.
const FLAC_INIT_URL = '/assets/flac/init.bin';
const MAX_FRAGMENT_BYTES = 1_500_000;
let wasmPromise;
let templatePromise;
let codec;
let sequence = 0;
let inputTimescale = 0;

/**
 * 边下载边编译（instantiateStreaming），Chrome 还会缓存编译结果，下次不必重新编译；
 * 响应不是 application/wasm 或不支持时退回整体读取后编译
 */
function streamable(res) {
  const type = res.headers && res.headers.get && res.headers.get('content-type');
  return typeof WebAssembly.instantiateStreaming === 'function' && /^application\/wasm\b/.test(type || '');
}
async function instantiateWasm(res, imports) {
  if (streamable(res)) return WebAssembly.instantiateStreaming(res, imports);
  return WebAssembly.instantiate(await res.arrayBuffer(), imports);
}

async function wasm() {
  if (!wasmPromise) {
    wasmPromise = fetch(FLAC_WASM_URL).then(async (response) => {
      if (!response.ok) throw new Error(`FLAC WASM HTTP ${response.status}`);
      return (await instantiateWasm(response, {})).instance.exports;
    });
  }
  return wasmPromise;
}

async function initTemplate() {
  if (!templatePromise) {
    templatePromise = fetch(FLAC_INIT_URL).then(async (response) => {
      if (!response.ok) throw new Error(`FLAC init HTTP ${response.status}`);
      return new Uint8Array(await response.arrayBuffer());
    });
  }
  return templatePromise;
}

function withWasmInput(w, bytes, fn) {
  const ptr = w.flac_alloc(bytes.length);
  if (!ptr) throw new Error('FLAC WASM allocation failed');
  try {
    new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
    return fn(ptr, bytes.length);
  } finally {
    w.flac_free(ptr, bytes.length);
  }
}

function cookieFromInit(bytes) {
  const track = audioTrack(bytes);
  if (track.type !== 'alac') throw new Error('Missing ALAC sample entry');
  inputTimescale = track.timescale;
  return track.config;
}

async function openTrack(buf) {
  const w = await wasm();
  const cookie = cookieFromInit(new Uint8Array(buf));
  if (!withWasmInput(w, cookie, (ptr, len) => w.flac_open(ptr, len))) throw new Error('Unsupported ALAC track');
  codec = w;
  sequence = 0;
  return patchInit(await initTemplate(), w.flac_rate(), w.flac_channels(), w.flac_bits(), w.flac_max_block());
}

async function transcode(buf) {
  if (!codec) throw new Error('ALAC transcoder is not open');
  const { baseTime, samples } = sourceSamples(new Uint8Array(buf));
  const rate = codec.flac_rate();
  const start = baseTime * BigInt(rate) / BigInt(inputTimescale);
  const output = [];
  let frames = [];
  let frameBytes = 0;
  let fragmentStart = start;
  let sampleNumber = start;
  for (const sample of samples) {
    const encoded = withWasmInput(codec, sample.bytes, (ptr, len) => {
      if (!codec.flac_encode(ptr, len, Number(sampleNumber & 0xffffffffn), Number(sampleNumber >> 32n))) {
        throw new Error('ALAC packet decoding failed');
      }
      return new Uint8Array(codec.memory.buffer, codec.flac_frame_ptr(), codec.flac_frame_len()).slice();
    });
    const duration = codec.flac_samples();
    if (sample.duration && Math.abs(Number(BigInt(sample.duration) * BigInt(rate) / BigInt(inputTimescale)) - duration) > 1) {
      throw new Error('ALAC sample duration mismatch');
    }
    if (frames.length && frameBytes + encoded.length > MAX_FRAGMENT_BYTES) {
      output.push(muxFragment(frames, fragmentStart, ++sequence));
      frames = [];
      frameBytes = 0;
      fragmentStart = sampleNumber;
    }
    frames.push({ bytes: encoded, duration });
    frameBytes += encoded.length;
    sampleNumber += BigInt(duration);
  }
  if (frames.length) output.push(muxFragment(frames, fragmentStart, ++sequence));
  return output;
}

/**
 * Album page ALAC check (alac-check.mjs): decode a decrypted fragment and report what the PCM really
 * contains (crates/am-flac-wasm/src/analysis.rs). `init` must already be patched (enca -> alac).
 * Closes any open transcoding track: the check uses a worker of its own.
 */
async function analyze(init, frag) {
  const w = await wasm();
  codec = undefined;
  const cookie = cookieFromInit(new Uint8Array(init));
  if (!withWasmInput(w, cookie, (ptr, len) => w.flac_open(ptr, len)) || !w.flac_analyze_begin()) throw new Error('Unsupported ALAC track');
  try {
    let failed = 0;
    for (const sample of sourceSamples(new Uint8Array(frag)).samples) {
      if (!withWasmInput(w, sample.bytes, (ptr, len) => w.flac_analyze(ptr, len))) failed++;
    }
    if (!w.flac_analyze_end()) throw new Error('ALAC analysis failed');
    const report = JSON.parse(new TextDecoder().decode(new Uint8Array(w.memory.buffer, w.flac_report_ptr(), w.flac_report_len())));
    return { ...report, failedPackets: failed };
  } finally {
    w.flac_close();
  }
}

if (typeof self !== 'undefined' && typeof self.postMessage === 'function') {
  self.onmessage = async ({ data }) => {
    const { id, op, buf } = data;
    // The page reuses this worker for the next track: forget the open track, keep the loaded wasm.
    if (op === 'reset') { codec = undefined; return; }
    try {
      const result = op === 'open' ? await openTrack(buf) : op === 'analyze' ? await analyze(data.init, data.frag) : await transcode(buf);
      const transfer = Array.isArray(result) ? result : result instanceof ArrayBuffer ? [result] : [];
      self.postMessage({ id, ok: true, result }, transfer);
    } catch (error) {
      self.postMessage({ id, ok: false, error: error.message || String(error) });
    }
  };
}

if (typeof module !== 'undefined') module.exports = { boxes, cookieFromInit, patchInit, sourceSamples, muxFragment, openTrack, transcode, analyze };
