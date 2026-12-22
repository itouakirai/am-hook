/*
 * 音频 fMP4 的解析与封装，供 Worker 用 importScripts 加载：ALAC 转 FLAC（flac/transcode-worker.js）与
 * 立体声空间音频（spatial/render-worker.js）。挂全局 AmFmp4；Node 测试中为 module.exports。
 */
'use strict';

(function (global) {
function boxes(bytes, start = 0, end = bytes.length) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const result = [];
  for (let p = start; p + 8 <= end;) {
    let size = view.getUint32(p);
    const type = String.fromCharCode(...bytes.subarray(p + 4, p + 8));
    let header = 8;
    if (size === 1) {
      if (p + 16 > end) throw new Error('Truncated MP4 large-size box');
      size = Number(view.getBigUint64(p + 8));
      header = 16;
    } else if (size === 0) {
      size = end - p;
    }
    if (size < header || p + size > end) throw new Error(`Invalid MP4 ${type} box`);
    result.push({ type, start: p, body: p + header, end: p + size });
    p += size;
  }
  return result;
}

function child(bytes, parent, type) {
  const found = boxes(bytes, parent.body, parent.end).find((box) => box.type === type);
  if (!found) throw new Error(`Missing MP4 ${type} box`);
  return found;
}

function top(bytes, type) {
  const found = boxes(bytes).find((box) => box.type === type);
  if (!found) throw new Error(`Missing MP4 ${type} box`);
  return found;
}

function fourcc(str) {
  return Uint8Array.from(str, (char) => char.charCodeAt(0));
}

function be32(value) {
  const out = new Uint8Array(4);
  new DataView(out.buffer).setUint32(0, value);
  return out;
}

function be64(value) {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(value));
  return out;
}

function join(parts) {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let pos = 0;
  for (const part of parts) {
    out.set(part, pos);
    pos += part.length;
  }
  return out;
}

function box(type, ...parts) {
  const payload = join(parts);
  return join([be32(payload.length + 8), fourcc(type), payload]);
}

/** AAC 的 esds（MPEG-4 描述符，长度可用多字节编码）中的 AudioSpecificConfig */
function audioSpecificConfig(bytes, start, end) {
  for (let p = start; p < end;) {
    const tag = bytes[p++];
    let size = 0;
    for (let more = true; more && p < end;) {
      more = (bytes[p] & 0x80) !== 0;
      size = (size << 7) | (bytes[p++] & 0x7f);
    }
    if (tag === 0x05) return bytes.subarray(p, Math.min(end, p + size));
    // ES_Descriptor 与 DecoderConfigDescriptor 的固定字段之后是子描述符
    if (tag === 0x03) {
      const flags = bytes[p + 2];
      p += 3 + (flags & 0x80 ? 2 : 0) + (flags & 0x40 ? 1 + bytes[p + 3] : 0) + (flags & 0x20 ? 2 : 0);
    } else if (tag === 0x04) p += 13;
    else p += size;
  }
  throw new Error('Missing AAC AudioSpecificConfig');
}

/** init 段里的音轨：{ type: alac / mp4a, config: ALAC 的 magic cookie（含 atom 头）或 AAC 的 AudioSpecificConfig, timescale,
 * skip: 编辑列表声明的开头应跳过的长度（timescale；AAC 编码器的预热，通常 2112 个样本） } */
function audioTrack(bytes) {
  const trak = child(bytes, top(bytes, 'moov'), 'trak');
  const mdia = child(bytes, trak, 'mdia');
  const mdhd = child(bytes, mdia, 'mdhd');
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const timescale = view.getUint32(mdhd.body + (bytes[mdhd.body] === 1 ? 20 : 12));
  if (!timescale) throw new Error('Invalid audio track timescale');
  let skip = 0;
  const edts = boxes(bytes, trak.body, trak.end).find((item) => item.type === 'edts');
  const elst = edts && boxes(bytes, edts.body, edts.end).find((item) => item.type === 'elst');
  if (elst && view.getUint32(elst.body + 4) > 0) {
    // 只看第一项的 media_time；-1 为空编辑
    skip = Math.max(0, bytes[elst.body] === 1 ? Number(view.getBigInt64(elst.body + 16)) : view.getInt32(elst.body + 12));
  }
  const stsd = child(bytes, child(bytes, child(bytes, mdia, 'minf'), 'stbl'), 'stsd');
  const entry = boxes(bytes, stsd.body + 8, stsd.end).find((item) => item.type === 'alac' || item.type === 'mp4a');
  if (!entry) throw new Error('Missing ALAC or AAC sample entry');
  const inner = boxes(bytes, entry.body + 28, entry.end);
  if (entry.type === 'alac') {
    const atom = inner.find((item) => item.type === 'alac');
    if (!atom) throw new Error('Missing ALAC magic cookie');
    return { type: 'alac', config: bytes.subarray(atom.start, atom.end), timescale, skip };
  }
  const esds = inner.find((item) => item.type === 'esds');
  if (!esds) throw new Error('Missing AAC esds');
  return { type: 'mp4a', config: audioSpecificConfig(bytes, esds.body + 4, esds.end), timescale, skip };
}

/** 按流的参数改写 FLAC fMP4 的 init 模板（flac/init.bin） */
function patchInit(template, rate, channels, bits, maxBlock) {
  const out = template.slice();
  const view = new DataView(out.buffer);
  const moov = top(out, 'moov');
  const trak = child(out, moov, 'trak');
  const mdia = child(out, trak, 'mdia');
  const mdhd = child(out, mdia, 'mdhd');
  view.setUint32(mdhd.body + 12, rate);
  const stsd = child(out, child(out, child(out, mdia, 'minf'), 'stbl'), 'stsd');
  const entry = child(out, { body: stsd.body + 8, end: stsd.end }, 'fLaC');
  view.setUint16(entry.start + 24, channels);
  view.setUint16(entry.start + 26, bits);
  // AudioSampleEntry's 16.16 field cannot represent rates above 65535.
  let entryRate = rate;
  while (entryRate > 65535 && entryRate % 2 === 0) entryRate /= 2;
  if (entryRate > 65535) entryRate = 65535;
  view.setUint32(entry.start + 32, entryRate << 16);
  const dfla = child(out, { body: entry.body + 28, end: entry.end }, 'dfLa');
  const streamInfo = dfla.body + 8; // FullBox(4) + metadata header(4)
  view.setUint16(streamInfo, 16);
  view.setUint16(streamInfo + 2, maxBlock);
  out.fill(0, streamInfo + 4, streamInfo + 10); // unknown frame sizes
  const packed = (BigInt(rate) << 44n) | (BigInt(channels - 1) << 41n) | (BigInt(bits - 1) << 36n);
  view.setBigUint64(streamInfo + 10, packed); // unknown total samples
  out.fill(0, streamInfo + 18, streamInfo + 34); // unknown MD5
  return out.buffer;
}

/** 解密后的分段（moof + mdat）里的压缩包与起始时间（轨道的 timescale） */
function sourceSamples(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const moof = top(bytes, 'moof');
  const traf = child(bytes, moof, 'traf');
  const tfhd = child(bytes, traf, 'tfhd');
  const tfdt = child(bytes, traf, 'tfdt');
  const flags = view.getUint32(tfhd.body) & 0xffffff;
  let cursor = tfhd.body + 8;
  if (flags & 0x01) cursor += 8; // base_data_offset
  if (flags & 0x02) cursor += 4; // sample_description_index
  const defaultDuration = flags & 0x08 ? view.getUint32(cursor) : 0;
  if (flags & 0x08) cursor += 4;
  const defaultSize = flags & 0x10 ? view.getUint32(cursor) : 0;
  const baseTime = bytes[tfdt.body] === 1 ? view.getBigUint64(tfdt.body + 4) : BigInt(view.getUint32(tfdt.body + 4));
  const samples = [];
  let nextData = moof.start;
  for (const trun of boxes(bytes, traf.body, traf.end).filter((item) => item.type === 'trun')) {
    const runFlags = view.getUint32(trun.body) & 0xffffff;
    const count = view.getUint32(trun.body + 4);
    if (count > 100000) throw new Error('Too many audio samples');
    let pos = trun.body + 8;
    let data = nextData;
    if (runFlags & 0x01) {
      data = moof.start + view.getInt32(pos);
      pos += 4;
    }
    if (runFlags & 0x04) pos += 4;
    for (let i = 0; i < count; i++) {
      const duration = runFlags & 0x100 ? view.getUint32(pos) : defaultDuration;
      if (runFlags & 0x100) pos += 4;
      const size = runFlags & 0x200 ? view.getUint32(pos) : defaultSize;
      if (runFlags & 0x200) pos += 4;
      if (runFlags & 0x400) pos += 4;
      if (runFlags & 0x800) pos += 4;
      if (!size || data < 0 || data + size > bytes.length || pos > trun.end) throw new Error('Invalid audio sample range');
      samples.push({ bytes: bytes.subarray(data, data + size), duration });
      data += size;
    }
    nextData = data;
  }
  if (!samples.length) throw new Error('No audio samples in fragment');
  return { baseTime, samples };
}

/** 把 FLAC 帧（{ bytes, duration }）封装为一个 fMP4 分段 */
function muxFragment(frames, baseTime, sequence) {
  const payload = join(frames.map((item) => item.bytes));
  const mfhd = box('mfhd', be32(0), be32(sequence));
  const tfhd = box('tfhd', be32(0x020000), be32(1));
  const tfdt = box('tfdt', be32(0x01000000), be64(baseTime));
  const entries = frames.flatMap((item) => [be32(item.duration), be32(item.bytes.length)]);
  let trun = box('trun', be32(0x00000301), be32(frames.length), be32(0), ...entries);
  let moof = box('moof', mfhd, box('traf', tfhd, tfdt, trun));
  trun = box('trun', be32(0x00000301), be32(frames.length), be32(moof.length + 8), ...entries);
  moof = box('moof', mfhd, box('traf', tfhd, tfdt, trun));
  return boxPair(moof, box('mdat', payload)).buffer;
}

function boxPair(a, b) { return join([a, b]); }

const api = { boxes, audioTrack, patchInit, sourceSamples, muxFragment };
if (typeof module !== 'undefined' && module.exports) module.exports = api;
else global.AmFmp4 = api;
})(typeof self !== 'undefined' ? self : globalThis);
