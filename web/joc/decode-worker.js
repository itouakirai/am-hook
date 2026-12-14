/** 空间音频 Worker：立体声走 Scotty，Atmos 走原生 E-AC-3/JOC 与 7.1.4 渲染。 */
import createSpatial from './spatial.mjs';

const RATE = 48000;

/** Seek 的预滚：与参考实现相同，从目标前 64 个 syncframe 开始解码；更早的样本不解码直接丢掉 */
const PREROLL_SAMPLES = 64 * 1536;
/** 一个分段（Apple Music 约 15 秒）分批渲染，每批约 0.75 秒先发回主线程排进 Web Audio，开始播放与 Seek 不必等整段 */
const BATCH_PACKETS = 24;
/** 低延迟模式比播放位置提前渲染的帧数：起始约 96 ms，播放端断粮时每次加一个 syncframe，最多约 0.4 秒 */
const LIVE_TARGET = 3 * 1536;
const LIVE_MAX_TARGET = 12 * 1536;
/** spatial_scene 的快照容量：15 组方向、16 路电平及保留位 */
const SCENE_FLOATS = 64;

let modulePromise, dsp;
let handle = false;
let stereo = false;
let movie = false;
let attenuation = 1;
let pendingSkip = 0;
let scratchPtr = 0, scratchCapacity = 0;
/** reset / open / close / abort 时加一：进行中的分段在下一批之前发现已过时就停下，Seek 不必等它解完 */
let epoch = 0;
/**
 * 低延迟模式的状态：{ port, queue（待渲染的 syncframe）, sent / played（本轮发出 / 已播放的帧数）, target, out（本轮输出的帧数）,
 * inputEnded, ended, primed, running, scene（主线程要不要场景）, peakAt }；普通模式为 null
 */
let live = null;
/** 交互控制（双耳）：头部朝向（弧度）、站位（米）、聚焦、高度倍率与 16 路增益；新打开的流照此设置 */
const controls = { yaw: 0, pitch: 0, roll: 0, layers: 7, gains: new Float32Array(16).fill(1) };

let scenePtr = 0;

// 两批之间让出线程，排在后面的 abort / reset 消息才能先处理（MessageChannel 没有 setTimeout 的最小间隔）
const yielder = new MessageChannel();
const yieldQueue = [];
yielder.port1.onmessage = () => yieldQueue.shift()();
function yieldToMessages() {
  return new Promise((resolve) => { yieldQueue.push(resolve); yielder.port2.postMessage(0); });
}

/** E-AC-3 syncframe 头部的样本数（numblkscod：1/2/3/6 个 256 样本的块；fscod = 3 时固定 6 块） */
function frameSamples(packet) {
  if (packet.length < 5 || packet[0] !== 0x0b || packet[1] !== 0x77) return 1536;
  const fscod = packet[4] >> 6;
  const numblkscod = fscod === 3 ? 3 : (packet[4] >> 4) & 3;
  return [1, 2, 3, 6][numblkscod] * 256;
}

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

/** fMP4 分段中的 EC-3 样本（与 ec3/decode-worker.js 相同）；每个样本是同一时刻全部子流的 syncframe */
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

function check(status) {
  if (status < 0) throw new Error(dsp.UTF8ToString(dsp._spatial_error()));
  return status;
}

function resetRenderer() {
  check(dsp._spatial_open(stereo ? 0 : 1, Number(movie)));
  handle = true;
  pendingSkip = dsp._spatial_latency();
  applyControls();
}

async function open(options) {
  close();
  if (options.port) attachLive(options.port);
  else if (!options.live) detachLive();
  const mine = epoch;
  modulePromise ??= createSpatial({ locateFile: () => '/assets/joc/spatial.wasm' })
    .catch(error => { modulePromise = null; throw error; });
  dsp = await modulePromise;
  if (mine !== epoch) throw new DOMException('Spatial stream replaced', 'AbortError');
  if (!scenePtr) scenePtr = dsp._malloc(SCENE_FLOATS * 4);
  stereo = Boolean(options.stereo);
  movie = options.dataset === 'Movie';
  attenuation = 10 ** ((Number(options.gainDb) || 0) / 20);
  if (options.controls) setControls(options.controls);
  resetRenderer();
  if (live) restartLive();
  return { live: Boolean(live) };
}

function setControls(patch) {
  for (const key of ['yaw', 'pitch', 'roll']) {
    if (Number.isFinite(patch[key])) controls[key] = patch[key];
  }
  if (Number.isInteger(patch.layers)) controls.layers = patch.layers & 7;
  if (patch.gains?.length === 16) controls.gains.set(patch.gains);
  if (handle) applyControls();
}

function applyControls() {
  check(dsp._spatial_pose(controls.yaw, controls.pitch, controls.roll));
  dsp._spatial_layers(controls.layers);
  let muted = 0;
  controls.gains.forEach((gain, i) => { if (!gain) muted |= 1 << i; });
  dsp._spatial_inspect(Number(Boolean(live?.scene)), muted);
}

function packetsFrom(buffer) {
  if (!stereo) return samplesFromFragment(new Uint8Array(buffer));
  const pcm = new Float32Array(buffer);
  const packets = [];
  for (let i = 0; i < pcm.length; i += 3072) packets.push(pcm.subarray(i, i + 3072));
  return packets;
}

function attachLive(port) {
  detachLive();
  live = {
    port, queue: [], sent: 0, played: 0, target: LIVE_TARGET, out: 0,
    inputEnded: false, ended: false, primed: false, running: false, scene: false, peakAt: -Infinity,
  };
  const state = live;
  // 播放端每播约 1024 帧报一次进度；断粮（starved）时加大提前量
  port.onmessage = ({ data }) => {
    if (live !== state || data.epoch !== epoch) return;
    state.played = data.played;
    if (data.starved && state.target < LIVE_MAX_TARGET) state.target += 1536;
    pumpLive();
  };
}

function detachLive() {
  if (!live) return;
  live.port.onmessage = null;
  live.port.close();
  live = null;
}

/** 新的一轮（打开或 Seek）：清空队列与计数，播放端丢掉旧的音频并等主线程的 start */
function restartLive() {
  Object.assign(live, { queue: [], sent: 0, played: 0, out: 0, inputEnded: false, ended: false, primed: false, peakAt: -Infinity });
  live.port.postMessage({ epoch, flush: true });
}

/** 低延迟模式的 decode：只拆出 syncframe 排队 */
function queueFragment(buffer) {
  if (!handle) throw new Error('JOC stream is not open');
  const packets = packetsFrom(buffer);
  for (const packet of packets) live.queue.push(packet);
  pumpLive();
  return { queued: packets.length };
}

/**
 * 按需渲染：预滚阶段全速（每 8 帧让出一次），之后只渲染到比播放位置提前 target 帧，每帧之间让出线程，
 * 控制项与进度消息随时插进来。Seek（reset）在让出期间清空队列，循环接着处理新的一轮
 */
async function pumpLive() {
  const state = live;
  if (!state || state.running || !handle) return;
  state.running = true;
  try {
    let since = 0;
    while (live === state && handle) {
      if (state.queue.length) {
        const prerolling = pendingSkip > 0;
        if (!prerolling && state.sent - state.played >= state.target) break;
        const packet = state.queue.shift();
        const length = stereo ? packet.length / 2 : frameSamples(packet);
        if (pendingSkip - length >= PREROLL_SAMPLES) {
          pendingSkip -= length;
          continue;
        }
        const chunks = [];
        const stats = { peak: 0, over: 0 };
        decodePacket(packet, chunks, stats);
        sendLive(state, chunks, stats);
        if (++since >= (prerolling ? 8 : 1)) {
          since = 0;
          await yieldToMessages();
        }
      } else if (state.inputEnded && !state.ended) {
        // 输入结束：取出渲染器留着的帧（DSP 延迟与房间尾音），播放端放完就停，不算断粮
        state.ended = true;
        check(dsp._spatial_finish());
        const chunks = [];
        const stats = { peak: 0, over: 0 };
        drain(chunks, stats);
        sendLive(state, chunks, stats);
        state.port.postMessage({ epoch, end: true });
        if (!state.primed) {
          state.primed = true;
          self.postMessage({ event: 'primed', epoch });
        }
      } else {
        break;
      }
    }
  } catch (error) {
    if (live === state) self.postMessage({ event: 'error', epoch, error: error.message || String(error) });
  } finally {
    state.running = false;
  }
}

/** 渲染好的立体声交给播放端；第一批到了通知主线程（primed），需要时附上这一帧的对象场景，削波最多每秒报一次 */
function sendLive(state, chunks, stats) {
  if (!chunks.length) return;
  const frames = joinChunks(chunks);
  const samples = frames.length / 2;
  state.port.postMessage({ epoch, frames }, [frames.buffer]);
  state.sent += samples;
  state.out += samples;
  if (!state.primed) {
    state.primed = true;
    self.postMessage({ event: 'primed', epoch });
  }
  if (stats.peak > 1 && state.out - state.peakAt >= RATE) {
    state.peakAt = state.out;
    self.postMessage({ event: 'peak', peak: stats.peak });
  }
  if (state.scene && dsp._spatial_scene(scenePtr)) {
    const data = new Float32Array(dsp.HEAPU8.buffer, scenePtr, SCENE_FLOATS).slice();
    self.postMessage({ event: 'scene', epoch, at: state.out, lead: state.sent - state.played, data }, [data.buffer]);
  }
}

function close() {
  epoch++;
  if (handle) dsp._spatial_close();
  handle = 0;
  pendingSkip = 0;
}

/** 取出渲染器里已经算好的立体声，按 pendingSkip 丢掉预滚部分，并统计峰值与超过满刻度的样本数 */
function drain(chunks, stats) {
  const count = dsp._spatial_count();
  const skip = Math.min(pendingSkip, count / 2);
  pendingSkip -= skip;
  if (2 * skip === count) return;
  const ptr = dsp._spatial_output() / 4;
  const frames = dsp.HEAPF32.slice(ptr + 2 * skip, ptr + count);
  for (let i = 0; i < frames.length; i++) {
    frames[i] *= attenuation;
    const value = Math.abs(frames[i]);
    stats.peak = Math.max(stats.peak, value);
    if (value > 1) stats.over++;
  }
  chunks.push(frames);
}

function joinChunks(chunks) {
  const out = new Float32Array(chunks.reduce((n, chunk) => n + chunk.length, 0));
  let at = 0;
  for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; }
  return out;
}

/**
 * 解一个分段：每 BATCH_PACKETS 个样本把已渲染的立体声作为 part 发回（onPart），之间让出线程；
 * 期间收到 abort / reset / open 就停下，返回 { aborted: true }
 */
async function decodeFragment(buffer, onPart) {
  if (!handle) throw new Error('JOC stream is not open');
  const mine = epoch;
  const packets = packetsFrom(buffer);
  let chunks = [];
  let stats = { peak: 0, over: 0 };
  let samples = 0;
  const flush = () => {
    if (!chunks.length) return;
    const frames = joinChunks(chunks);
    samples += frames.length / 2;
    onPart({ rate: RATE, samples: frames.length / 2, frames, peak: stats.peak, over: stats.over });
    chunks = [];
    stats = { peak: 0, over: 0 };
  };
  for (let index = 0; index < packets.length; index++) {
    const packet = packets[index];
    // Seek 的目标还远：只有最后 64 个 syncframe 用来重建状态，更早的不必解码
    const length = stereo ? packet.length / 2 : frameSamples(packet);
    if (pendingSkip - length >= PREROLL_SAMPLES) {
      pendingSkip -= length;
      continue;
    }
    decodePacket(packet, chunks, stats);
    if ((index + 1) % BATCH_PACKETS === 0 && index + 1 < packets.length) {
      flush();
      await yieldToMessages();
      if (mine !== epoch || !handle) return { aborted: true };
    }
  }
  flush();
  return { rate: RATE, samples };
}

function decodePacket(packet, chunks, stats) {
  if (packet.byteLength > scratchCapacity) {
    dsp._free(scratchPtr);
    scratchCapacity = Math.max(16384, packet.byteLength);
    scratchPtr = dsp._malloc(scratchCapacity);
    if (!scratchPtr) throw new Error('Spatial input allocation failed');
  }
  if (stereo) {
    dsp.HEAPF32.set(packet, scratchPtr / 4);
    check(dsp._spatial_stereo(scratchPtr, packet.length / 2));
  } else {
    dsp.HEAPU8.set(packet, scratchPtr);
    check(dsp._spatial_packet(scratchPtr, packet.length));
  }
  drain(chunks, stats);
}

/** 输入结束：取出渲染器还留着的帧（含 DSP 延迟与房间尾音） */
function finish() {
  if (!handle) return { rate: RATE, samples: 0, frames: new Float32Array(0), peak: 0, over: 0 };
  check(dsp._spatial_finish());
  const chunks = [];
  const stats = { peak: 0, over: 0 };
  drain(chunks, stats);
  const frames = joinChunks(chunks);
  return { rate: RATE, samples: frames.length / 2, frames, peak: stats.peak, over: stats.over };
}

self.onmessage = async ({ data }) => {
  try {
    let result;
    let transfer = [];
    switch (data.op) {
      case 'open':
        result = await open(data);
        break;
      case 'decode':
        if (live) {
          result = queueFragment(data.buf);
          break;
        }
        result = await decodeFragment(data.buf, (part) => {
          self.postMessage({ id: data.id, ok: true, part: true, result: part }, [part.frames.buffer]);
        });
        break;
      case 'abort':
        // Seek 开始：让进行中的分段在下一批之前停下（reset 随后才到）；低延迟模式不再渲染排着的旧位置
        epoch++;
        if (live) live.queue = [];
        break;
      case 'reset':
        if (!handle) throw new Error('JOC stream is not open');
        epoch++;
        resetRenderer();
        pendingSkip += Math.max(0, Math.round(Number(data.skipFrames)) || 0);
        if (live) restartLive();
        break;
      case 'gain':
        attenuation = 10 ** ((Number(data.gainDb) || 0) / 20);
        break;
      case 'controls':
        setControls(data.controls || {});
        break;
      case 'scene':
        // 声场界面打开时才每帧发场景
        if (live) live.scene = Boolean(data.on);
        if (handle) applyControls();
        break;
      case 'finish':
        if (live) {
          live.inputEnded = true;
          pumpLive();
          break;
        }
        result = finish();
        transfer = [result.frames.buffer];
        break;
      case 'close':
        close();
        detachLive();
        break;
      default:
        throw new Error(`Unknown JOC worker operation ${data.op}`);
    }
    if (data.id) self.postMessage({ id: data.id, ok: true, result }, transfer);
  } catch (error) {
    if (data.id) self.postMessage({ id: data.id, ok: false, error: error.message || String(error) });
  }
};
