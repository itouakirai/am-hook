/*
 * 立体声空间音频：解密后的 ALAC / AAC-LC 分段 → Scotty 5.1 上混 + Apple 耳机渲染（crates/spatial-wasm）→ FLAC fMP4，
 * 交给 MSE 播放。渲染是超前进行的，所以缓冲、后台播放、无缝衔接与过渡都与普通歌曲相同。
 *
 * 消息（page → worker，按顺序执行；track 为页面分配的编号）：
 *   { id, op: 'open', track, previous, preset, buf }  打开一首歌（buf 为 init 段），返回 FLAC 的 init 段；
 *                                                     previous 为无缝接续的上一首，混响尾与响度延续下去
 *   { id, op: 'render', track, last, buf }            渲染一段：陆续发回 { id, part }，最后 { id, ok }
 *   { op: 'cancel', id }                              放弃还没渲染完的一段（拖动进度）
 *   { op: 'close', track }
 */
'use strict';

if (typeof importScripts === 'function') importScripts('/assets/media/fmp4.js');
const { audioTrack, patchInit, sourceSamples, muxFragment } = typeof AmFmp4 === 'object' ? AmFmp4 : require('../media/fmp4.js');

const RATE = 48000;
const BLOCK = 4096; // 与 crates/spatial-wasm 的 engine::BLOCK 一致
/** 首个 fMP4 分段约半秒，尽快开始播放；之后每 2 秒一个 */
const FIRST_FRAMES = 6;
const PART_FRAMES = 24;

let wasmPromise;
let templatePromise;
let scottyPromise;
let engine = null; // { w, ptr, preset }
/** track → { handle, timescale, rate } */
const tracks = new Map();
const cancelled = new Set();
let sequence = 0;
/** 让出一次事件循环，好收到 cancel */
let breathe = () => Promise.resolve();

async function load(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url.split('/').pop()} HTTP ${response.status}`);
  return response;
}

const bytesOf = async (url) => new Uint8Array(await (await load(url)).arrayBuffer());

/** 失败的下载不缓存，下次重试 */
function once(promise, reset) {
  promise.catch(reset);
  return promise;
}

function wasm() {
  wasmPromise ||= once(load('/assets/spatial/spatial.wasm').then(async (response) => {
    const type = response.headers.get('content-type') || '';
    const { instance } = typeof WebAssembly.instantiateStreaming === 'function' && /^application\/wasm\b/.test(type)
      ? await WebAssembly.instantiateStreaming(response, {})
      : await WebAssembly.instantiate(await response.arrayBuffer(), {});
    return instance.exports;
  }), () => { wasmPromise = null; });
  return wasmPromise;
}

function template() {
  templatePromise ||= once(bytesOf('/assets/flac/init.bin'), () => { templatePromise = null; });
  return templatePromise;
}

function scotty() {
  scottyPromise ||= once(bytesOf('/assets/spatial/scotty.bin'), () => { scottyPromise = null; });
  return scottyPromise;
}

function failure(w) {
  return new Error(new TextDecoder().decode(new Uint8Array(w.memory.buffer, w.spatial_error_ptr(), w.spatial_error_len()).slice()) || 'Spatial renderer failed');
}

function withInput(w, bytes, fn) {
  const ptr = w.spatial_alloc(bytes.length);
  if (!ptr) throw new Error('Spatial WASM allocation failed');
  try {
    new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
    return fn(ptr, bytes.length);
  } finally {
    w.spatial_free(ptr, bytes.length);
  }
}

/** 预设变了才重建引擎（页面只在没有别的曲目打开时换预设） */
async function engineFor(preset) {
  if (engine && engine.preset === preset) return engine;
  const pack = preset === 'Movie' ? '/assets/joc/apple/movie.appleir' : '/assets/joc/apple/general.appleir';
  const [w, apple, tables] = await Promise.all([wasm(), bytesOf(pack), scotty()]);
  if (engine) w.spatial_delete(engine.ptr);
  engine = null;
  tracks.clear();
  const ptr = withInput(w, apple, (a, al) => withInput(w, tables, (s, sl) => w.spatial_new(a, al, s, sl, preset === 'Movie' ? 1 : 0)));
  if (!ptr) throw failure(w);
  engine = { w, ptr, preset };
  return engine;
}

async function open({ track, previous, preset, buf }) {
  const source = audioTrack(new Uint8Array(buf));
  const [{ w, ptr }, init] = await Promise.all([engineFor(preset), template()]);
  close(track); // 重试时可能已经打开过
  const before = tracks.get(previous);
  const kind = source.type === 'alac' ? 0 : 1;
  // 音轨的 timescale 即采样率（Apple 的 ALAC 与 AAC 都是）
  const handle = withInput(w, source.config, (p, len) => w.spatial_open(ptr, kind, p, len, source.skip, before ? before.handle : 0));
  if (!handle) throw failure(w);
  tracks.set(track, { handle, timescale: source.timescale, rate: w.spatial_rate(ptr, handle) });
  return patchInit(init, RATE, 2, 24, BLOCK);
}

function close(track) {
  const opened = tracks.get(track);
  if (!opened) return;
  tracks.delete(track);
  engine.w.spatial_close(engine.ptr, opened.handle);
}

/** 渲染一段，每凑够一个 fMP4 分段就交给 emit */
async function render({ id, track, last, buf }, emit) {
  const opened = tracks.get(track);
  if (!opened) throw new Error('Spatial track is not open');
  const { w, ptr } = engine;
  const { baseTime, samples } = sourceSamples(new Uint8Array(buf));
  const start = Number(baseTime * BigInt(opened.rate) / BigInt(opened.timescale));
  let position = w.spatial_begin(ptr, opened.handle, start);
  if (position < 0) throw failure(w);
  let frames = [];
  let target = FIRST_FRAMES;
  const take = (all) => {
    for (let i = 0; i < w.spatial_frames(ptr); i++) {
      const bytes = new Uint8Array(w.memory.buffer, w.spatial_frame_ptr(ptr, i), w.spatial_frame_len(ptr, i)).slice();
      frames.push({ bytes, duration: w.spatial_frame_samples(ptr, i) });
    }
    w.spatial_clear(ptr);
    if (!frames.length || (!all && frames.length < target)) return false;
    emit(muxFragment(frames, position, ++sequence));
    position += frames.reduce((sum, frame) => sum + frame.duration, 0);
    frames = [];
    target = PART_FRAMES;
    return true;
  };
  let decoded = 0;
  for (const sample of samples) {
    const count = withInput(w, sample.bytes, (p, len) => w.spatial_push(ptr, p, len));
    if (count < 0) throw failure(w);
    decoded += count;
    if (take(false) || decoded > opened.rate / 2) {
      decoded = 0;
      await breathe();
      if (cancelled.has(id)) throw new Error('cancelled');
    }
  }
  if (w.spatial_end(ptr, last ? 1 : 0) < 0) throw failure(w);
  take(true);
}

if (typeof self !== 'undefined' && typeof self.postMessage === 'function') {
  const channel = new MessageChannel();
  breathe = () => new Promise((resolve) => {
    channel.port1.onmessage = resolve;
    channel.port2.postMessage(0);
  });
  let queue = Promise.resolve();
  const run = async (data) => {
    const { id, op } = data;
    if (op === 'close') { close(data.track); return; }
    try {
      if (cancelled.has(id)) throw new Error('cancelled');
      const result = op === 'open' ? await open(data)
        : await render(data, (part) => self.postMessage({ id, part }, [part]));
      self.postMessage({ id, ok: true, result }, result ? [result] : []);
    } catch (error) {
      self.postMessage({ id, ok: false, error: error.message || String(error) });
    }
    cancelled.delete(id);
  };
  self.onmessage = ({ data }) => {
    if (data.op === 'cancel') cancelled.add(data.id);
    else queue = queue.then(() => run(data));
  };
}

if (typeof module !== 'undefined') module.exports = { open, render, close };
