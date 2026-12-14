/* E-AC-3 fMP4 分段 -> 平面浮点 PCM（复用纯 Rust 无 FFmpeg 的 joc.wasm 内置 E-AC-3 解码器）。 */
'use strict';

let wasmPromise = null;
let wasm = null;
let ctx = 0;
let scratchPtr = 0;
let scratchCapacity = 0;

function boxes(bytes, start = 0, end = bytes.length) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = [];
  for (let p = start; p + 8 <= end;) {
    let size = view.getUint32(p);
    const type = String.fromCharCode(...bytes.subarray(p + 4, p + 8));
    let header = 8;
    if (size === 1) { size = Number(view.getBigUint64(p + 8)); header = 16; }
    else if (size === 0) size = end - p;
    if (size < header || p + size > end) throw new Error(`Invalid MP4 ${type} box`);
    out.push({ type, start: p, body: p + header, end: p + size });
    p += size;
  }
  return out;
}

function child(bytes, parent, type) {
  const result = boxes(bytes, parent.body, parent.end).find((box) => box.type === type);
  if (!result) throw new Error(`Missing MP4 ${type} box`);
  return result;
}

function top(bytes, type) { return child(bytes, { body: 0, end: bytes.length }, type); }

function samplesFromFragment(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const moof = top(bytes, 'moof');
  const traf = child(bytes, moof, 'traf');
  const tfhd = child(bytes, traf, 'tfhd');
  const flags = view.getUint32(tfhd.body) & 0xffffff;
  let cursor = tfhd.body + 8;
  if (flags & 0x01) cursor += 8;
  if (flags & 0x02) cursor += 4;
  const defaultSize = flags & 0x10 ? view.getUint32(cursor + (flags & 0x08 ? 4 : 0)) : 0;
  const out = [];
  let nextData = top(bytes, 'mdat').body;
  for (const trun of boxes(bytes, traf.body, traf.end).filter((box) => box.type === 'trun')) {
    const runFlags = view.getUint32(trun.body) & 0xffffff;
    const count = view.getUint32(trun.body + 4);
    if (count > 100000) throw new Error('Too many EC-3 samples');
    let pos = trun.body + 8;
    let data = nextData;
    if (runFlags & 0x01) { data = moof.start + view.getInt32(pos); pos += 4; }
    if (runFlags & 0x04) pos += 4;
    for (let i = 0; i < count; i++) {
      if (runFlags & 0x100) pos += 4;
      const size = runFlags & 0x200 ? view.getUint32(pos) : defaultSize;
      if (runFlags & 0x200) pos += 4;
      if (runFlags & 0x400) pos += 4;
      if (runFlags & 0x800) pos += 4;
      if (!size || pos > trun.end || data < 0 || data + size > bytes.length) throw new Error('Invalid EC-3 sample range');
      out.push(bytes.subarray(data, data + size));
      data += size;
    }
    nextData = data;
  }
  if (!out.length) throw new Error('No EC-3 samples in fragment');
  return out;
}

function streamable(res) {
  const type = res.headers && res.headers.get && res.headers.get('content-type');
  return typeof WebAssembly.instantiateStreaming === 'function' && /^application\/wasm\b/.test(type || '');
}

async function ensureDecoder() {
  if (!wasmPromise) {
    wasmPromise = fetch('/assets/joc/joc.wasm').then(async (response) => {
      if (!response.ok) throw new Error(`EC-3 WASM HTTP ${response.status}`);
      const { instance } = streamable(response)
        ? await WebAssembly.instantiateStreaming(response, {})
        : await WebAssembly.instantiate(await response.arrayBuffer(), {});
      return instance.exports;
    });
    wasmPromise.catch(() => { wasmPromise = null; });
  }
  wasm = await wasmPromise;
  if (!ctx) {
    ctx = wasm.ec3_open();
    if (!ctx) throw new Error('Cannot open EC-3 decoder');
  }
  return wasm;
}

function wasmError() {
  const text = new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, wasm.joc_error_ptr(), wasm.joc_error_len()));
  return text || 'EC-3 decode failed';
}

function scratch(length) {
  if (length > scratchCapacity) {
    if (scratchPtr) wasm.joc_free(scratchPtr, scratchCapacity);
    scratchPtr = 0;
    scratchCapacity = Math.max(length, 8192);
    scratchPtr = wasm.joc_alloc(scratchCapacity);
    if (!scratchPtr) throw new Error('EC-3 packet allocation failed');
  }
  return scratchPtr;
}

async function decodeFragment(buffer) {
  const w = await ensureDecoder();
  const chunks = [];
  let chunk = null;
  let capacity = 0;
  let filled = 0;
  let channels = 0;
  let rate = 0;
  let total = 0;
  const finishChunk = () => {
    if (filled) chunks.push({ pcm: chunk.buffer, samples: filled, capacity });
    chunk = null;
    filled = 0;
  };
  for (const packet of samplesFromFragment(new Uint8Array(buffer))) {
    const ptr = scratch(packet.length);
    new Uint8Array(w.memory.buffer, ptr, packet.length).set(packet);
    if (w.ec3_decode(ctx, ptr, packet.length) < 0) throw new Error(wasmError());
    const n = w.ec3_samples(ctx);
    const ch = w.ec3_channels(ctx);
    const hz = w.ec3_rate(ctx);
    if (ch < 1 || ch > 8 || hz < 8000 || hz > 192000 || n < 1 || n > 8192) {
      throw new Error(`Unsupported EC-3 PCM format: ${ch} channels, ${hz} Hz`);
    }
    if (channels && (channels !== ch || rate !== hz)) throw new Error('EC-3 channel layout changed mid-segment');
    channels = ch;
    rate = hz;
    if (!chunk || filled + n > capacity) {
      finishChunk();
      capacity = Math.max(hz, n); // 约一秒 PCM 一块
      chunk = new Float32Array(capacity * ch);
    }
    const basePtr = w.ec3_pcm_ptr(ctx);
    if (!basePtr) throw new Error('Missing EC-3 PCM buffer');
    const pcm = new Float32Array(w.memory.buffer, basePtr, ch * n);
    for (let i = 0; i < ch; i++) {
      chunk.set(pcm.subarray(i * n, (i + 1) * n), i * capacity + filled);
    }
    filled += n;
    total += n;
  }
  finishChunk();
  return { chunks, channels, rate, samples: total };
}

self.onmessage = async ({ data }) => {
  try {
    if (data.op === 'flush') {
      if (wasm && ctx) wasm.ec3_flush(ctx);
      self.postMessage({ id: data.id, ok: true });
      return;
    }
    const result = await decodeFragment(data.buf);
    self.postMessage({ id: data.id, ok: true, result }, result.chunks.map((chunk) => chunk.pcm));
  } catch (error) {
    self.postMessage({ id: data.id, ok: false, error: error.message || String(error) });
  }
};
