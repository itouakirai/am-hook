// HLS WebVTT 字幕解析、时间戳对齐、去重合并、下载与浏览器 <track> 懒加载播放器。
// 移植并对齐 Hiro PR #3（X-TIMESTAMP-MAP 与 64 位 tfdt 归零对齐、跨分片去重、单调排序与有界并发抓取）。
// 模块顶层不访问浏览器全局对象，以便 Node 单元测试直接 import。
import { attributes, fetchResource } from './hls.mjs';

const MPEGTS_CLOCK = 90000n;
const MPEGTS_MOD = 1n << 33n;
const MPEGTS_HALF = MPEGTS_MOD >> 1n;
const VTT_TS_RE = /^(?:(\d{2,}):)?(\d{2}):(\d{2})\.(\d{3})$/;
const VTT_CUE_RE = /^((?:\d{2,}:)?\d{2}:\d{2}\.\d{3})\s*-->\s*((?:\d{2,}:)?\d{2}:\d{2}\.\d{3})(.*)$/;
/** 直播字幕从窗口末尾往前第几个分片开始加载 */
const LIVE_START_SEGMENTS = 3;
/** 探测 seg0 时先取前 64 KB（tfdt 位于 moof 开头，通常只需几百字节） */
const PROBE_HEAD_BYTES = 65536;

function absolute(uri, base) {
  const u = new URL(uri, base);
  if (u.protocol !== 'https:') throw new Error('Expected an HTTPS subtitle URL');
  return u.href;
}

function modBig(value, modulus) {
  const r = value % modulus;
  return r < 0n ? r + modulus : r;
}

/* ---------- MP4 时间基准提取（全程 BigInt，避免 64 位 tfdt 丢精度） ---------- */

const fourcc = (bytes, at) => String.fromCharCode(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);

function iterBoxes(bytes, start = 0, end = bytes.length) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = [];
  for (let p = start; p + 8 <= end;) {
    let size = view.getUint32(p), header = 8;
    if (size === 1) {
      if (p + 16 > end) break;
      const big = view.getBigUint64(p + 8);
      if (big > BigInt(end - p)) break;
      size = Number(big);
      header = 16;
    } else if (size === 0) {
      size = end - p;
    }
    if (size < header || p + size > end) break;
    out.push({ type: fourcc(bytes, p + 4), start: p, data: p + header, end: p + size });
    p += size;
  }
  return out;
}

/** 初始化分片 moov > trak > mdia > mdhd 中第一个正 timescale（BigInt），取不到时为 null */
export function initTimescale(rawInit) {
  if (!rawInit || !rawInit.length) return null;
  const view = new DataView(rawInit.buffer, rawInit.byteOffset, rawInit.byteLength);
  for (const moov of iterBoxes(rawInit)) {
    if (moov.type !== 'moov') continue;
    for (const trak of iterBoxes(rawInit, moov.data, moov.end)) {
      if (trak.type !== 'trak') continue;
      for (const mdia of iterBoxes(rawInit, trak.data, trak.end)) {
        if (mdia.type !== 'mdia') continue;
        for (const mdhd of iterBoxes(rawInit, mdia.data, mdia.end)) {
          if (mdhd.type !== 'mdhd') continue;
          const len = mdhd.end - mdhd.data;
          if (len < 16) continue;
          const version = rawInit[mdhd.data];
          const ts = version === 1
            ? (len >= 24 ? view.getUint32(mdhd.data + 20) : 0)
            : view.getUint32(mdhd.data + 12);
          if (ts > 0) return BigInt(ts);
        }
      }
    }
  }
  return null;
}

/** 媒体分片 moof > traf > tfdt 中第一个 baseMediaDecodeTime（BigInt），取不到时为 null */
export function firstTfdt(rawSeg) {
  if (!rawSeg || !rawSeg.length) return null;
  const view = new DataView(rawSeg.buffer, rawSeg.byteOffset, rawSeg.byteLength);
  // 兼容只抓了分片头部（截断）的字节：外层 box 未结束时只依赖头 8/16 字节继续下探
  function scan(start, end) {
    for (let p = start; p + 8 <= end;) {
      let size = view.getUint32(p), header = 8;
      if (size === 1) {
        if (p + 16 > end) break;
        const big = view.getBigUint64(p + 8);
        size = big > BigInt(Number.MAX_SAFE_INTEGER) ? end - p : Number(big);
        header = 16;
      } else if (size === 0) {
        size = end - p;
      }
      if (size < header) break;
      const type = fourcc(rawSeg, p + 4);
      const boxEnd = Math.min(end, p + size);
      if (type === 'tfdt') {
        const len = boxEnd - (p + header);
        if (len < 8) return null;
        const version = rawSeg[p + header];
        if (version === 1) return len >= 12 ? view.getBigUint64(p + header + 4) : null;
        return BigInt(view.getUint32(p + header + 4));
      }
      if (type === 'moof' || type === 'traf') {
        const found = scan(p + header, boxEnd);
        if (found !== null) return found;
      }
      if (p + size > end) break;
      p += size;
    }
    return null;
  }
  return scan(0, rawSeg.length);
}

/** fMP4 baseDecodeTime / timescale → 33 位 90 kHz MPEG-TS 时钟值（BigInt），缺失时为 null */
export function mediaBasePts90k(baseDecodeTime, timescale) {
  if (baseDecodeTime === null || baseDecodeTime === undefined || timescale === null || timescale === undefined) return null;
  const bdt = BigInt(baseDecodeTime);
  const ts = BigInt(timescale);
  if (ts <= 0n) return null;
  return modBig((bdt * MPEGTS_CLOCK + ts / 2n) / ts, MPEGTS_MOD);
}

/** 从 media playlist 文本里解析 init 与第一个分片引用（避免依赖 radio.mjs） */
function firstMediaSegment(text, url) {
  if (!text || !text.trimStart().startsWith('#EXTM3U')) return null;
  let init = null, range = null, previous = null;
  function resOf(uri, spec) {
    const r = { url: absolute(uri, url) };
    if (spec) {
      const m = /^(\d+)(?:@(\d+))?$/.exec(spec.trim());
      if (m) {
        const offset = m[2] === undefined ? (previous?.url === r.url ? previous.end : NaN) : Number(m[2]);
        const length = Number(m[1]);
        if (Number.isSafeInteger(offset) && Number.isSafeInteger(length) && length > 0) {
          r.range = { offset, length };
          previous = { url: r.url, end: offset + length };
        } else previous = null;
      } else previous = null;
    } else previous = null;
    return r;
  }
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (line.startsWith('#EXT-X-MAP:')) {
      const a = attributes(line.slice(11));
      if (a.URI) init = resOf(a.URI, a.BYTERANGE);
    } else if (line.startsWith('#EXT-X-BYTERANGE:')) {
      range = line.slice(17);
    } else if (line && !line.startsWith('#')) {
      const seg = resOf(line, range);
      return init ? { init, seg } : null;
    }
  }
  return null;
}

/** 抓取分片头部最多 limit 字节：支持 206 Range；服务器回 200 时用流式读取并提前取消 */
async function fetchHead(seg, limit, signal) {
  if (seg.range) return fetchResource(seg, signal);
  const res = await fetch(seg.url, { headers: { Range: `bytes=0-${limit - 1}` }, signal });
  if (!res.ok) throw new Error(`Media HTTP ${res.status}`);
  if (res.status === 206 || !res.body) return new Uint8Array(await res.arrayBuffer());
  const reader = res.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      chunks.push(value);
      total += value.length;
      if (total >= limit) {
        await reader.cancel().catch(() => {});
        break;
      }
    }
  } finally {
    reader.releaseLock();
  }
  const out = new Uint8Array(Math.min(total, limit));
  let offset = 0;
  for (const chunk of chunks) {
    const take = Math.min(chunk.length, out.length - offset);
    out.set(chunk.subarray(0, take), offset);
    offset += take;
    if (offset >= out.length) break;
  }
  return out;
}

/**
 * 探测视频/音频 media playlist 首分片对应的 90 kHz 基准 PTS（BigInt），用于字幕 X-TIMESTAMP-MAP 归零对齐。
 * 可传入已抓到的 playlist 对象（含 segments[0].init）或 fetchPlaylist 函数避免重复拉取。
 */
export async function probeBasePtsFromPlaylist(mediaUrl, { signal, playlist = null, fetchPlaylist = null } = {}) {
  let first = null;
  if (playlist && Array.isArray(playlist.segments) && playlist.segments.length && playlist.segments[0].init) {
    first = { init: playlist.segments[0].init, seg: playlist.segments[0] };
  } else {
    const loader = fetchPlaylist || (async (u) => {
      const res = await fetch(u, { signal });
      if (!res.ok) throw new Error(`Playlist HTTP ${res.status}`);
      return { text: await res.text(), url: res.url || u };
    });
    const { text, url } = await loader(mediaUrl);
    first = firstMediaSegment(text, url || mediaUrl);
  }
  if (!first) return null;
  const initBytes = await fetchResource(first.init, signal);
  const timescale = initTimescale(initBytes);
  if (!timescale) return null;
  let head = await fetchHead(first.seg, PROBE_HEAD_BYTES, signal);
  let bdt = firstTfdt(head);
  if (bdt === null && !first.seg.range) {
    head = await fetchResource(first.seg, signal);
    bdt = firstTfdt(head);
  }
  return mediaBasePts90k(bdt, timescale);
}

/* ---------- 字幕 media playlist 解析 ---------- */

/**
 * 解析 WebVTT media playlist → { segments, targetDuration, mediaSequence, ended, duration, encrypted }。
 * segments: [{ url, range?, duration, start, seq, encrypted }]
 */
export function parseSubtitlePlaylist(text, url) {
  if (!text.trimStart().startsWith('#EXTM3U')) throw new Error('Invalid HLS subtitle playlist');
  const segments = [];
  let duration, range, time = 0, previous = null, seq = 0, mediaSequence = 0, targetDuration = 6;
  let ended = false, keyEncrypted = false, playlistEncrypted = false;
  function resOf(uri, spec) {
    const r = { url: absolute(uri, url) };
    if (spec) {
      const m = /^(\d+)(?:@(\d+))?$/.exec(spec.trim());
      if (!m) throw new Error('Invalid HLS byte range');
      const offset = m[2] === undefined ? (previous?.url === r.url ? previous.end : NaN) : Number(m[2]);
      const length = Number(m[1]);
      if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) || length <= 0) {
        throw new Error('Invalid HLS byte range offset');
      }
      r.range = { offset, length };
      previous = { url: r.url, end: offset + length };
    } else previous = null;
    return r;
  }
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (line.startsWith('#EXT-X-KEY:')) {
      const a = attributes(line.slice(11));
      keyEncrypted = String(a.METHOD || 'NONE').toUpperCase() !== 'NONE';
    } else if (line.startsWith('#EXT-X-MEDIA-SEQUENCE:')) {
      mediaSequence = seq = Number(line.slice(22)) || 0;
    } else if (line.startsWith('#EXT-X-TARGETDURATION:')) {
      targetDuration = Number(line.slice(22)) || targetDuration;
    } else if (line.startsWith('#EXTINF:')) {
      duration = Number(line.slice(8).split(',')[0]);
    } else if (line.startsWith('#EXT-X-BYTERANGE:')) {
      range = line.slice(17);
    } else if (line === '#EXT-X-ENDLIST') {
      ended = true;
    } else if (line && !line.startsWith('#')) {
      const segDur = Number.isFinite(duration) && duration > 0 ? duration : targetDuration;
      if (keyEncrypted) playlistEncrypted = true;
      segments.push({ ...resOf(line, range), duration: segDur, start: time, seq: seq++, encrypted: keyEncrypted });
      time += segDur;
      duration = undefined;
      range = undefined;
    }
  }
  if (!segments.length) throw new Error('Empty HLS subtitle playlist');
  return { segments, targetDuration, mediaSequence, ended, duration: time, encrypted: playlistEncrypted };
}

/* ---------- WebVTT 解析、X-TIMESTAMP-MAP 对齐、去重与合并 ---------- */

/** `(HH+:)?MM:SS.mmm` → 毫秒（BigInt），格式无效时为 null */
export function parseVttTimestampMs(token) {
  const m = VTT_TS_RE.exec(String(token || '').trim());
  if (!m) return null;
  const hours = BigInt(m[1] || '0');
  const minutes = BigInt(m[2]);
  const seconds = BigInt(m[3]);
  const millis = BigInt(m[4]);
  return ((hours * 60n + minutes) * 60n + seconds) * 1000n + millis;
}

/** 非负毫秒数 → `HH:MM:SS.mmm` */
export function formatVttTimestampMs(ms) {
  const clamped = ms < 0 ? 0 : Math.round(ms);
  const totalS = Math.floor(clamped / 1000);
  const remMs = clamped % 1000;
  const totalM = Math.floor(totalS / 60);
  const sec = totalS % 60;
  const hours = Math.floor(totalM / 60);
  const minutes = totalM % 60;
  return `${String(hours).padStart(2, '0')}:${String(minutes).padStart(2, '0')}:${String(sec).padStart(2, '0')}.${String(remMs).padStart(3, '0')}`;
}

/** 解析 RFC 8216 `X-TIMESTAMP-MAP`（属性顺序任意）→ `{ localMs: BigInt, mpegts: BigInt }` */
export function parseXTimestampMap(line) {
  const eq = String(line || '').indexOf('=');
  if (eq < 0) return null;
  let localMs = null, mpegts = null;
  for (const part of line.slice(eq + 1).split(',')) {
    const item = part.trim();
    const colon = item.indexOf(':');
    if (colon < 0) continue;
    const key = item.slice(0, colon).trim().toUpperCase();
    const val = item.slice(colon + 1).trim();
    if (key === 'LOCAL') localMs = parseVttTimestampMs(val);
    else if (key === 'MPEGTS') {
      if (!/^-?\d+$/.test(val)) return null;
      mpegts = BigInt(val);
    }
  }
  return localMs !== null && mpegts !== null ? { localMs, mpegts } : null;
}

/** 将字幕时间 cueMs（BigInt）按 X-TIMESTAMP-MAP 与基准 90 kHz PTS 折算为相对媒体起点的毫秒（Number） */
export function rebaseVttMs(cueMs, tsMap, basePts90k) {
  const msBig = BigInt(cueMs);
  if (!tsMap || basePts90k === null || basePts90k === undefined) return Number(msBig);
  const base = BigInt(basePts90k);
  const cuePts = modBig(tsMap.mpegts + (msBig - tsMap.localMs) * 90n, MPEGTS_MOD);
  let delta = modBig(cuePts - base, MPEGTS_MOD);
  if (delta >= MPEGTS_HALF) delta -= MPEGTS_MOD;
  return Math.round(Number(delta) / 90);
}

function isVttBlockStart(lines, idx) {
  const stripped = lines[idx].trim();
  if (!stripped) return false;
  if (VTT_CUE_RE.test(stripped)) return true;
  if (/^(STYLE|REGION|NOTE)\b/.test(stripped)) return true;
  if (idx + 1 < lines.length && VTT_CUE_RE.test(lines[idx + 1].trim())) return true;
  return false;
}

/**
 * 解析单个 WebVTT 分片 → `{ headers, cues }`。
 * cue: `{ startMs, endMs, settings, id, payload }`
 */
export function parseWebVttSegment(text, { mediaBasePts90k = null, maxDuration = null } = {}) {
  if (typeof text !== 'string') text = new TextDecoder().decode(text);
  if (text.startsWith('\ufeff')) text = text.slice(1);
  const maxMs = maxDuration !== null && maxDuration > 0 ? Math.round(maxDuration * 1000) : null;
  const lines = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  let index = 0;
  let tsMap = null;
  while (index < lines.length) {
    const stripped = lines[index].trim();
    if (stripped === '') { index++; break; }
    if (stripped.startsWith('X-TIMESTAMP-MAP')) {
      const parsed = parseXTimestampMap(stripped);
      if (parsed) tsMap = parsed;
      index++;
      continue;
    }
    if (stripped === 'WEBVTT' || stripped.startsWith('WEBVTT ') || stripped.startsWith('WEBVTT\t')
      || stripped.startsWith('Kind:') || stripped.startsWith('Language:')) {
      index++;
      continue;
    }
    break;
  }

  const headers = [];
  const cues = [];
  while (index < lines.length) {
    const stripped = lines[index].trim();
    if (!stripped) { index++; continue; }
    if (stripped.startsWith('NOTE')) {
      index++;
      while (index < lines.length && lines[index].trim()) index++;
      continue;
    }
    if (stripped.startsWith('STYLE') || stripped.startsWith('REGION')) {
      const startIdx = index++;
      while (index < lines.length && lines[index].trim()) index++;
      const block = lines.slice(startIdx, index).join('\n').trim();
      if (block) headers.push(block);
      continue;
    }

    let cueId = '';
    let m = VTT_CUE_RE.exec(stripped);
    if (!m && index + 1 < lines.length) {
      const nextMatch = VTT_CUE_RE.exec(lines[index + 1].trim());
      if (nextMatch) { cueId = stripped; index++; m = nextMatch; }
    }
    if (!m) { index++; continue; }

    const rawStart = parseVttTimestampMs(m[1]);
    const rawEnd = parseVttTimestampMs(m[2]);
    const settings = m[3].trim();
    index++;

    // Apple CEA-608 WebVTT 打包器有时会在时间轴与正文之间多插一个空行，下一行不是新块时跳过该空行
    if (index < lines.length && !lines[index].trim()
      && index + 1 < lines.length && lines[index + 1].trim()
      && !isVttBlockStart(lines, index + 1)) {
      index++;
    }

    const payloadLines = [];
    while (index < lines.length && lines[index].trim()) {
      payloadLines.push(lines[index].replace(/\s+$/, ''));
      index++;
    }
    const payload = payloadLines.join('\n').replace(/^\n+|\n+$/g, '');

    if (rawStart === null || rawEnd === null) continue;
    let startMs = rebaseVttMs(rawStart, tsMap, mediaBasePts90k);
    let endMs = rebaseVttMs(rawEnd, tsMap, mediaBasePts90k);
    if (endMs <= 0) continue;
    if (startMs < 0) startMs = 0;
    if (maxMs !== null) {
      if (startMs >= maxMs) continue;
      if (endMs > maxMs) endMs = maxMs;
    }
    if (endMs <= startMs) continue;
    cues.push({ startMs, endMs, settings, id: cueId, payload });
  }
  return { headers, cues };
}

/**
 * 合并多个 WebVTT 分片为单个去重且按时间单调排序的 WebVTT 文档。
 */
export function mergeWebVttSegments(segmentTexts, { mediaBasePts90k = null, maxDuration = null } = {}) {
  const headers = [];
  const seenHeaders = new Set();
  const cues = [];
  const seenCues = new Set();
  for (const text of segmentTexts) {
    const parsed = parseWebVttSegment(text, { mediaBasePts90k, maxDuration });
    for (const block of parsed.headers) {
      if (!seenHeaders.has(block)) { seenHeaders.add(block); headers.push(block); }
    }
    for (const cue of parsed.cues) {
      const key = `${cue.startMs}:${cue.endMs}:${cue.settings}:${cue.payload}`;
      if (!seenCues.has(key)) { seenCues.add(key); cues.push(cue); }
    }
  }
  cues.sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs);
  const blocks = [...headers];
  for (const cue of cues) {
    const timing = `${formatVttTimestampMs(cue.startMs)} --> ${formatVttTimestampMs(cue.endMs)}${cue.settings ? ` ${cue.settings}` : ''}`;
    const parts = [];
    if (cue.id) parts.push(cue.id);
    parts.push(timing);
    if (cue.payload) parts.push(cue.payload);
    blocks.push(parts.join('\n'));
  }
  const body = blocks.join('\n\n');
  return body ? `WEBVTT\n\n${body}\n` : 'WEBVTT\n\n';
}

/* ---------- 独立 WebVTT 下载 ---------- */

/**
 * 下载并合并一条 HLS WebVTT 字幕轨 → `{ text, segments, cues }`。
 * 采用有界并发（默认 6）避免大回放一次性打满连接。
 */
export async function downloadWebVttSubtitle(track, { mediaBasePts90k = null, maxDuration = null, signal, onProgress, concurrency = 6 } = {}) {
  const res = await fetch(track.url, { signal });
  if (!res.ok) throw new Error(`Subtitle playlist HTTP ${res.status}`);
  const playlist = parseSubtitlePlaylist(await res.text(), res.url || track.url);
  if (playlist.encrypted) throw new Error('Encrypted WebVTT subtitles are not supported for standalone download');
  const total = playlist.segments.length;
  const texts = new Array(total);
  let next = 0, done = 0, bytes = 0;
  const workers = Math.max(1, Math.min(concurrency, total));
  async function worker() {
    while (next < total) {
      const i = next++;
      const seg = playlist.segments[i];
      const raw = await fetchResource(seg, signal);
      bytes += raw.length;
      texts[i] = new TextDecoder().decode(raw);
      done++;
      onProgress?.(done / total, bytes);
    }
  }
  await Promise.all(Array.from({ length: workers }, worker));
  const merged = mergeWebVttSegments(texts, { mediaBasePts90k, maxDuration });
  const cues = (merged.match(/-->/g) || []).length;
  return { text: merged, segments: total, cues };
}

/* ---------- 浏览器 <track> 按需窗口加载播放器 ---------- */

function applyCueSettings(cue, settings) {
  if (!settings) return;
  for (const token of settings.split(/\s+/)) {
    const colon = token.indexOf(':');
    if (colon < 0) continue;
    const key = token.slice(0, colon);
    const val = token.slice(colon + 1);
    try {
      if (key === 'align') cue.align = val;
      else if (key === 'vertical') cue.vertical = val;
      else if (key === 'size') cue.size = parseFloat(val);
      else if (key === 'position') cue.position = parseFloat(val.split(',')[0]);
      else if (key === 'line') {
        const main = val.split(',')[0];
        if (main === 'auto') cue.line = 'auto';
        else if (main.endsWith('%')) { cue.snapToLines = false; cue.line = parseFloat(main); }
        else { cue.snapToLines = true; cue.line = Number(main); }
      }
    } catch { /* 忽略浏览器不支持的单个定位属性 */ }
  }
}

function trackKindOf(meta) {
  const ch = String(meta.CHARACTERISTICS || '');
  return /describes-music-and-sound|transcribes-spoken-dialog/.test(ch) ? 'captions' : 'subtitles';
}

function buildLabels(tracks) {
  const base = tracks.map((tr) => tr.NAME || tr.LANGUAGE || 'Subtitles');
  const counts = new Map();
  for (const name of base) counts.set(name, (counts.get(name) || 0) + 1);
  return tracks.map((tr, i) => {
    const name = base[i];
    if (counts.get(name) <= 1) return name;
    const extra = [tr.FORCED === 'YES' ? 'Forced' : '', tr.LANGUAGE && tr.LANGUAGE !== name ? tr.LANGUAGE : ''].filter(Boolean);
    return extra.length ? `${name} (${extra.join(', ')})` : `${name} ${i + 1}`;
  });
}

function pickDefaultIndex(tracks, activeTrack) {
  if (activeTrack) {
    const idx = tracks.findIndex((tr) => tr === activeTrack || tr.url === activeTrack.url);
    if (idx >= 0) return idx;
  }
  const def = tracks.findIndex((tr) => tr.DEFAULT === 'YES');
  if (def >= 0) return def;
  const nonForced = tracks.findIndex((tr) => tr.FORCED !== 'YES');
  return nonForced >= 0 ? nonForced : 0;
}

/**
 * 为 <video> 挂载 HLS WebVTT 字幕轨并按播放窗口懒加载分片（支持点播拖动与直播刷新）。
 * 空 WebVTT Blob + onload 补装 cue 的做法与 captions.mjs 相同，避免 Chrome 在切换 mode 时清空字幕。
 */
export class WebVttPlayer {
  constructor(video, tracks, { mediaBasePts90k = null, activeTrack = null, signal } = {}) {
    this.video = video;
    this.tracks = tracks || [];
    this.basePts90k = mediaBasePts90k;
    this.controller = new AbortController();
    this.destroyed = false;
    this.entries = [];
    this.liveTimer = null;

    if (signal) {
      if (signal.aborted) { this.destroy(); return; }
      signal.addEventListener('abort', () => this.destroy(), { once: true });
    }
    if (!this.tracks.length) return;

    const labels = buildLabels(this.tracks);
    const activeIndex = pickDefaultIndex(this.tracks, activeTrack);
    for (let i = 0; i < this.tracks.length; i++) {
      const meta = this.tracks[i];
      const node = document.createElement('track');
      node.kind = trackKindOf(meta);
      node.label = labels[i];
      node.srclang = meta.LANGUAGE || '';
      node.default = i === activeIndex;
      const blobUrl = URL.createObjectURL(new Blob(['WEBVTT\n\n'], { type: 'text/vtt' }));
      node.src = blobUrl;
      const entry = {
        meta, node, blobUrl, ready: false, cues: new Map(),
        playlist: null, playlistPromise: null, loaded: new Set(), inFlight: new Set(),
      };
      node.onload = () => {
        if (this.destroyed) return;
        entry.ready = true;
        for (const cue of entry.cues.values()) {
          try { node.track.addCue(cue); } catch { /* 忽略重复 */ }
        }
        if (node.track.mode !== 'showing') node.track.mode = 'disabled';
      };
      video.append(node);
      node.track.mode = i === activeIndex ? 'showing' : 'disabled';
      this.entries.push(entry);
    }

    this.onTrackChange = () => this.pump();
    this.onTime = () => this.pump();
    video.textTracks?.addEventListener?.('change', this.onTrackChange);
    video.addEventListener('timeupdate', this.onTime);
    video.addEventListener('seeked', this.onTime);
    this.pump();
  }

  /** 切换当前显示的 WebVTT 字幕轨；传入 null 时关闭全部受管字幕轨 */
  select(track) {
    if (this.destroyed) return;
    for (const entry of this.entries) {
      const match = !!track && (entry.meta === track || entry.meta.url === track.url);
      entry.node.track.mode = match ? 'showing' : 'disabled';
    }
    this.pump();
  }

  pump() {
    if (this.destroyed) return;
    for (const entry of this.entries) {
      if (entry.node.track.mode === 'showing') this.pumpEntry(entry);
    }
  }

  async ensurePlaylist(entry, force = false) {
    if (entry.playlist && !force) return entry.playlist;
    if (entry.playlistPromise && !force) return entry.playlistPromise;
    const promise = (async () => {
      const res = await fetch(entry.meta.url, { signal: this.controller.signal });
      if (!res.ok) throw new Error(`Subtitle playlist HTTP ${res.status}`);
      const playlist = parseSubtitlePlaylist(await res.text(), res.url || entry.meta.url);
      if (this.destroyed) return null;
      entry.playlist = playlist;
      if (!playlist.ended && !this.liveTimer) this.scheduleLiveRefresh();
      return playlist;
    })().finally(() => { if (entry.playlistPromise === promise) entry.playlistPromise = null; });
    entry.playlistPromise = promise;
    return promise;
  }

  scheduleLiveRefresh() {
    if (this.destroyed || this.liveTimer) return;
    const minTarget = Math.min(...this.entries.filter((e) => e.playlist && !e.playlist.ended).map((e) => Math.max(1, e.playlist.targetDuration)));
    if (!Number.isFinite(minTarget)) return;
    this.liveTimer = setTimeout(async () => {
      this.liveTimer = null;
      if (this.destroyed) return;
      for (const entry of this.entries) {
        if (entry.node.track.mode === 'showing' && entry.playlist && !entry.playlist.ended) {
          await this.ensurePlaylist(entry, true).catch(() => {});
          this.pumpEntry(entry);
        }
      }
      if (!this.destroyed && this.entries.some((e) => e.playlist && !e.playlist.ended)) this.scheduleLiveRefresh();
    }, minTarget * 1000);
  }

  async pumpEntry(entry) {
    let playlist;
    try { playlist = await this.ensurePlaylist(entry); } catch { return; }
    if (!playlist || playlist.encrypted || this.destroyed) return;
    let indices = [];
    if (playlist.ended) {
      const now = this.video.currentTime || 0;
      const winStart = Math.max(0, now - 6);
      const winEnd = now + 30;
      for (let i = 0; i < playlist.segments.length; i++) {
        const seg = playlist.segments[i];
        if (seg.start + seg.duration >= winStart && seg.start <= winEnd) indices.push(i);
      }
    } else {
      const startIdx = Math.max(0, playlist.segments.length - LIVE_START_SEGMENTS);
      for (let i = startIdx; i < playlist.segments.length; i++) indices.push(playlist.segments[i].seq);
    }
    const maxConcurrent = 4;
    let running = entry.inFlight.size;
    for (const key of indices) {
      if (running >= maxConcurrent) break;
      if (entry.loaded.has(key) || entry.inFlight.has(key)) continue;
      const seg = playlist.ended ? playlist.segments[key] : playlist.segments.find((s) => s.seq === key);
      if (!seg) continue;
      entry.inFlight.add(key);
      running++;
      fetchResource(seg, this.controller.signal).then((raw) => {
        if (this.destroyed) return;
        const parsed = parseWebVttSegment(new TextDecoder().decode(raw), { mediaBasePts90k: this.basePts90k });
        for (const item of parsed.cues) {
          const cueKey = `${item.startMs}:${item.endMs}:${item.settings}:${item.payload}`;
          if (entry.cues.has(cueKey)) continue;
          const cue = new VTTCue(item.startMs / 1000, item.endMs / 1000, item.payload);
          cue.id = cueKey;
          applyCueSettings(cue, item.settings);
          entry.cues.set(cueKey, cue);
          if (entry.ready) {
            try { entry.node.track.addCue(cue); } catch { /* 忽略重复 */ }
          }
        }
        entry.loaded.add(key);
      }).catch(() => { /* 单个字幕分片失败不中断播放 */ })
        .finally(() => { entry.inFlight.delete(key); });
    }
  }

  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.controller.abort();
    if (this.liveTimer) { clearTimeout(this.liveTimer); this.liveTimer = null; }
    if (this.onTrackChange) this.video.textTracks?.removeEventListener?.('change', this.onTrackChange);
    if (this.onTime) {
      this.video.removeEventListener('timeupdate', this.onTime);
      this.video.removeEventListener('seeked', this.onTime);
    }
    for (const entry of this.entries) {
      entry.node.onload = null;
      entry.node.track.mode = 'disabled';
      entry.node.remove();
      URL.revokeObjectURL(entry.blobUrl);
    }
    this.entries = [];
  }
}
