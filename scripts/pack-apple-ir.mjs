#!/usr/bin/env node
// 将 Apple 空间音频的原始 .ir / .aupreset 资产无损打包为按预设分拆的紧凑二进制包（APIR v1）：
//   web/joc/apple/general.appleir
//   web/joc/apple/movie.appleir
// 以及立体声上混（Scotty，crates/joc-core/src/apple/scotty.rs）的参数与转向表：
//   web/spatial/scotty.bin
//
// 优化手段全部 100% 逐位无损：
//   1. 剥离运行时未使用的 bplist 三角剖分加速桶、球面权重（立体声路径与多声道共用这些包，只有方位角不同）；
//   2. 仅保留 7.1.4 多声道所需 preset 参数与 u16 三角网格索引；
//   3. 自动检测左右方位角（az 与 360 - az）完全镜像对称的坐标对（HRIR_General 全部 1385 对精确匹配），
//      只存半球并在加载时逐位还原；
//   4. int16 脉冲响应系数按低字节 / 高字节拆分后再做原始 deflate（level 9），并附带 SHA-256 校验。
//
// 用法：node scripts/pack-apple-ir.mjs <含原始 .ir 与 .aupreset 的目录> [输出目录，默认 web/joc/apple] [scotty.bin 目录，默认 web/spatial]
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

const srcDir = process.argv[2];
const outDir = process.argv[3] || path.join('web', 'joc', 'apple');
const scottyDir = process.argv[4] || path.join('web', 'spatial');
if (!srcDir) {
  console.error('Usage: node scripts/pack-apple-ir.mjs <assets-dir> [out-dir]');
  process.exit(1);
}

const LABELS_714 = [1, 2, 3, 4, 5, 6, 33, 34, 13, 15, 52, 54];
const f32 = Math.fround;

function wrapAzimuth(a) {
  const r = f32(a % 360);
  return r < 0 ? f32(r + 360) : r;
}

function parseBplist(b) {
  if (b.length < 40 || b.subarray(0, 8).toString('ascii') !== 'bplist00') {
    throw new Error('Invalid bplist00 header');
  }
  const t = b.subarray(b.length - 32);
  const offSize = t[6];
  const refSize = t[7];
  const numObj = Number(t.readBigUInt64BE(8));
  const topObj = Number(t.readBigUInt64BE(16));
  const offTable = Number(t.readBigUInt64BE(24));
  const readU = (pos, sz) => {
    let v = 0;
    for (let i = 0; i < sz; i++) v = v * 256 + b[pos + i];
    return v;
  };
  const offsets = Array.from({ length: numObj }, (_, i) => readU(offTable + i * offSize, offSize));
  const cache = new Map();
  const readObj = (idx) => {
    if (cache.has(idx)) return cache.get(idx);
    let p = offsets[idx];
    const m = b[p++];
    const hi = m >> 4;
    const lo = m & 0xf;
    let len = lo;
    if ((hi === 4 || hi === 5 || hi === 6 || hi === 0xa || hi === 0xd) && lo === 0xf) {
      const im = b[p++];
      const isz = 1 << (im & 0xf);
      len = readU(p, isz);
      p += isz;
    }
    let res;
    if (hi === 0) res = lo === 9 ? 1 : 0;
    else if (hi === 1) {
      const sz = 1 << lo;
      res = sz === 8 ? Number(b.readBigInt64BE(p)) : readU(p, sz);
    } else if (hi === 2) {
      res = (1 << lo) === 4 ? b.readFloatBE(p) : b.readDoubleBE(p);
    } else if (hi === 4) res = b.subarray(p, p + len);
    else if (hi === 5) res = b.subarray(p, p + len).toString('ascii');
    else if (hi === 6) {
      let s = '';
      for (let i = 0; i < len; i++) s += String.fromCharCode(b.readUInt16BE(p + 2 * i));
      res = s;
    } else if (hi === 0xa) {
      res = Array.from({ length: len }, (_, i) => readObj(readU(p + i * refSize, refSize)));
    } else if (hi === 0xd) {
      res = {};
      for (let i = 0; i < len; i++) {
        const k = readObj(readU(p + i * refSize, refSize));
        res[k] = readObj(readU(p + (len + i) * refSize, refSize));
      }
    } else {
      throw new Error(`Unsupported bplist type ${hi}`);
    }
    cache.set(idx, res);
    return res;
  };
  return readObj(topObj);
}

function parseIrFile(filePath) {
  const b = fs.readFileSync(filePath);
  const plistLen = b.readUInt32LE(0);
  const d = parseBplist(b.subarray(4, 4 + plistLen));
  if (d.SampleRate !== 48000 || d.NumChannels !== 2) throw new Error(`Unsupported IR format in ${filePath}`);
  if (d.CoefficientFormat !== 'int16') throw new Error(`Expected int16 coeffs in ${filePath}`);
  const filterLength = d.FilterLength;
  const coordCount = d.TotalNumCoordinates;
  const dims = d.Dimensions;
  let azDim = -1, elDim = -1, azLinear = false, elLinear = false;
  for (let i = 0; i < dims.length; i++) {
    const interp = dims[i].Interpolation ?? 0;
    if (dims[i].Name === 'Azimuth') { azDim = i; azLinear = interp === 1; }
    else if (dims[i].Name === 'Elevation') { elDim = i; elLinear = interp === 1; }
    else throw new Error(`Unsupported axis ${dims[i].Name}`);
  }
  const hasDelays = Object.hasOwn(d, 'DelayFormat');
  if (hasDelays && d.DelayFormat !== 'float32') throw new Error('Unsupported DelayFormat');
  const userData = d.UserData || {};
  const modelingDelay = userData.ModelingDelay ?? 0;
  const bakedDelay = Boolean(userData.DelayBakedInCoeffs);
  let scale = f32(d.FilterScaleFactor ?? 1);
  const rms = f32(userData.DiffuseFieldPowerRMS ?? 1);
  if (Math.abs(rms) > 2 ** -23) scale = f32(scale / rms);

  const stride = 4 * dims.length + 2 * (filterLength * 2 + (hasDelays ? 4 : 0));
  const payload = b.subarray(4 + plistLen);
  if (payload.length !== coordCount * stride) throw new Error(`Payload size mismatch in ${filePath}`);

  const azimuths = new Float32Array(coordCount);
  const elevations = new Float32Array(coordCount);
  const records = [];
  for (let i = 0; i < coordCount; i++) {
    let off = i * stride;
    azimuths[i] = azDim >= 0 ? wrapAzimuth(payload.readFloatLE(off + azDim * 4)) : 0;
    elevations[i] = elDim >= 0 ? payload.readFloatLE(off + elDim * 4) : 0;
    off += 4 * dims.length;
    const earCoeffs = [];
    const earDelays = new Float32Array(2);
    for (let ear = 0; ear < 2; ear++) {
      earCoeffs.push(Buffer.from(payload.subarray(off, off + filterLength * 2)));
      off += filterLength * 2;
      if (hasDelays) {
        earDelays[ear] = payload.readFloatLE(off);
        off += 4;
      }
    }
    records.push({ earCoeffs, earDelays });
  }

  let triangles = null;
  if (d.TriangulationData) {
    const mesh = d.TriangulationData.TriVertices[0];
    if (mesh.length % 12 !== 0 || mesh.length / 12 !== 2 * coordCount - 4) {
      throw new Error('Unexpected triangulation mesh dimensions');
    }
    triangles = new Uint16Array(mesh.length / 4);
    for (let i = 0; i < triangles.length; i++) {
      const v = mesh.readUInt32BE(i * 4);
      if (v >= coordCount || v > 0xffff) throw new Error(`Triangle vertex out of u16 range: ${v}`);
      triangles[i] = v;
    }
  }

  // 检测左右精确镜像对称（az 与 360 - az 互换 L/R 后系数和延迟字节完全一致）
  const keyToStored = new Map();
  const stored = [];
  const recordMap = new Uint16Array(coordCount);
  let mirrorCount = 0;
  for (let i = 0; i < coordCount; i++) {
    const az = azimuths[i];
    const el = elevations[i];
    const rec = records[i];
    let mirroredFrom = -1;
    if (az > 0 && az < 360 && az !== 180) {
      const mirrorAz = wrapAzimuth(360 - az);
      const cand = keyToStored.get(`${el}_${mirrorAz}`);
      if (cand !== undefined) {
        const base = stored[cand];
        if (
          base.earCoeffs[0].equals(rec.earCoeffs[1]) &&
          base.earCoeffs[1].equals(rec.earCoeffs[0]) &&
          Object.is(base.earDelays[0], rec.earDelays[1]) &&
          Object.is(base.earDelays[1], rec.earDelays[0])
        ) {
          mirroredFrom = cand;
        }
      }
    }
    if (mirroredFrom >= 0) {
      recordMap[i] = 0x8000 | mirroredFrom;
      mirrorCount++;
    } else {
      const idx = stored.length;
      if (idx >= 0x8000) throw new Error('Too many unique IR records');
      stored.push(rec);
      recordMap[i] = idx;
      keyToStored.set(`${el}_${az}`, idx);
    }
  }

  const mirrorDedup = mirrorCount > 0;
  const finalRecords = mirrorDedup ? stored : records;

  // 逐位校验还原与原数据完全一致
  for (let i = 0; i < coordCount; i++) {
    const orig = records[i];
    const entry = mirrorDedup ? recordMap[i] : i;
    const isMirror = mirrorDedup && (entry & 0x8000) !== 0;
    const src = finalRecords[entry & 0x7fff];
    const e0 = isMirror ? 1 : 0;
    const e1 = isMirror ? 0 : 1;
    if (
      !src.earCoeffs[e0].equals(orig.earCoeffs[0]) ||
      !src.earCoeffs[e1].equals(orig.earCoeffs[1]) ||
      !Object.is(src.earDelays[e0], orig.earDelays[0]) ||
      !Object.is(src.earDelays[e1], orig.earDelays[1])
    ) {
      throw new Error(`Mirror verification failed at record ${i}`);
    }
  }

  return {
    azLinear,
    elLinear,
    hasDelays,
    bakedDelay,
    hasTriangulation: triangles !== null,
    mirrorDedup,
    mirrorCount,
    filterLength,
    modelingDelay,
    coordCount,
    storedCount: finalRecords.length,
    scale,
    azimuths,
    elevations,
    recordMap: mirrorDedup ? recordMap : null,
    records: finalRecords,
    triangles,
  };
}

function encodeIrDataset(ir) {
  const parts = [];
  const hdr = Buffer.alloc(24);
  let flags = 0;
  if (ir.azLinear) flags |= 1;
  if (ir.elLinear) flags |= 2;
  if (ir.hasDelays) flags |= 4;
  if (ir.bakedDelay) flags |= 8;
  if (ir.hasTriangulation) flags |= 16;
  if (ir.mirrorDedup) flags |= 32;
  hdr.writeUInt32LE(flags, 0);
  hdr.writeUInt32LE(ir.filterLength, 4);
  hdr.writeUInt32LE(ir.modelingDelay, 8);
  hdr.writeUInt32LE(ir.coordCount, 12);
  hdr.writeUInt32LE(ir.storedCount, 16);
  hdr.writeFloatLE(ir.scale, 20);
  parts.push(hdr);

  parts.push(Buffer.from(ir.azimuths.buffer, ir.azimuths.byteOffset, ir.azimuths.byteLength));
  parts.push(Buffer.from(ir.elevations.buffer, ir.elevations.byteOffset, ir.elevations.byteLength));
  if (ir.mirrorDedup) {
    parts.push(Buffer.from(ir.recordMap.buffer, ir.recordMap.byteOffset, ir.recordMap.byteLength));
  }
  if (ir.hasDelays) {
    const delays = Buffer.alloc(ir.storedCount * 8);
    for (let i = 0; i < ir.storedCount; i++) {
      delays.writeFloatLE(ir.records[i].earDelays[0], i * 8);
      delays.writeFloatLE(ir.records[i].earDelays[1], i * 8 + 4);
    }
    parts.push(delays);
  }
  const totalTaps = ir.storedCount * 2 * ir.filterLength;
  const lo = Buffer.alloc(totalTaps);
  const hi = Buffer.alloc(totalTaps);
  let pos = 0;
  for (let i = 0; i < ir.storedCount; i++) {
    for (let ear = 0; ear < 2; ear++) {
      const c = ir.records[i].earCoeffs[ear];
      for (let j = 0; j < ir.filterLength; j++) {
        lo[pos] = c[j * 2];
        hi[pos] = c[j * 2 + 1];
        pos++;
      }
    }
  }
  parts.push(lo, hi);

  if (ir.hasTriangulation) {
    const th = Buffer.alloc(4);
    th.writeUInt32LE(ir.triangles.length / 3, 0);
    parts.push(th);
    parts.push(Buffer.from(ir.triangles.buffer, ir.triangles.byteOffset, ir.triangles.byteLength));
  }
  return Buffer.concat(parts);
}

function parseDynamicsPresets() {
  const ldnm = parseBplist(fs.readFileSync(path.join(srcDir, 'aufx-ldnm-appl-headphone.aupreset'))).data;
  const ldnmParams = new Map();
  for (let at = 12; at < ldnm.length; at += 8) {
    ldnmParams.set(ldnm.readUInt32BE(at), ldnm.readFloatBE(at + 4));
  }
  const cfrk = parseBplist(fs.readFileSync(path.join(srcDir, 'aufx-cfrk-appl-headphone.aupreset'))).data;
  const cfrkParams = new Map();
  for (let at = 12; at < 84; at += 8) {
    cfrkParams.set(cfrk.readUInt32BE(at), cfrk.readFloatBE(at + 4));
  }
  return {
    normalizerTargetDb: ldnmParams.get(2),
    normalizerRatio: ldnmParams.get(38),
    limiterThresholdDb: cfrkParams.get(3),
    limiterMinFastGainDb: cfrkParams.get(4),
    limiterReleaseMs: cfrkParams.get(5),
    limiterTruePeak: cfrkParams.get(6) >= 0.5,
    limiterLookaheadMs: cfrkParams.get(7),
  };
}

function buildPresetPack(presetName) {
  const cat = presetName.toLowerCase();
  const spatial = parseBplist(
    fs.readFileSync(path.join(srcDir, `aumx-3dem-appl-headphone-${cat}-multichannel.aupreset`)),
  );
  const input0 = spatial.InputProperties.find((v) => v.ElementNumber === 0);
  const globals0 = spatial.GlobalProperties[0];
  const dynamics = parseDynamicsPresets();

  const meta = Buffer.alloc(40 + LABELS_714.length * 24);
  meta[0] = input0['3214'] !== 0 ? 1 : 0;
  meta.writeFloatLE(f32(globals0['3265']), 4);
  meta.writeFloatLE(f32(globals0['3108']), 8);
  meta.writeFloatLE(dynamics.normalizerTargetDb, 12);
  meta.writeFloatLE(dynamics.normalizerRatio, 16);
  meta.writeFloatLE(dynamics.limiterThresholdDb, 20);
  meta.writeFloatLE(dynamics.limiterMinFastGainDb, 24);
  meta.writeFloatLE(dynamics.limiterReleaseMs, 28);
  meta.writeFloatLE(dynamics.limiterLookaheadMs, 32);
  meta[36] = dynamics.limiterTruePeak ? 1 : 0;
  meta[37] = LABELS_714.length;

  let off = 40;
  for (const label of LABELS_714) {
    const ov = spatial.AUSMChannelOverrides.find((v) => v.ChannelLabel === label);
    if (!ov) throw new Error(`Missing channel override ${label} in ${presetName}`);
    meta.writeUInt32LE(label, off);
    meta.writeFloatLE(f32(ov.Azimuth), off + 4);
    meta.writeFloatLE(f32(ov.Elevation), off + 8);
    meta.writeFloatLE(f32(ov.Gain), off + 12);
    meta.writeFloatLE(f32(ov.DRRAdjustment), off + 16);
    meta.writeFloatLE(f32(ov.Distance), off + 20);
    off += 24;
  }

  const hrir = parseIrFile(path.join(srcDir, `HRIR_${presetName}.ir`));
  const brir = parseIrFile(path.join(srcDir, `BRIR_${presetName}_2026.ir`));
  const reverb = parseIrFile(path.join(srcDir, `Reverb_${presetName}_2026.ir`));

  const uncompressed = Buffer.concat([
    meta,
    encodeIrDataset(hrir),
    encodeIrDataset(brir),
    encodeIrDataset(reverb),
  ]);
  const digest = crypto.createHash('sha256').update(uncompressed).digest();
  const compressed = zlib.deflateRawSync(uncompressed, { level: 9 });

  const header = Buffer.alloc(44);
  header.write('APIR', 0, 'ascii');
  header.writeUInt32LE(1, 4);
  header.writeUInt32LE(uncompressed.length, 8);
  digest.copy(header, 12);

  const pack = Buffer.concat([header, compressed]);
  fs.mkdirSync(outDir, { recursive: true });
  const outPath = path.join(outDir, `${cat}.appleir`);
  fs.writeFileSync(outPath, pack);
  console.log(
    `${outPath}: ${(pack.length / 1024).toFixed(1)} KB ` +
      `(uncompressed ${(uncompressed.length / 1024).toFixed(1)} KB, ` +
      `HRIR mirrors=${hrir.mirrorCount}, sha256=${digest.toString('hex').slice(0, 16)}...)`,
  );
}

/**
 * Scotty 包：'SCTY'、u32 版本 1，之后 raw deflate：全部 f32 按 4 个字节平面分开存放，依次为
 * General、Movie 各 34 个参数与 6 个方位角（立体声预设，标签 1–6），再是前方与环绕转向表（各 91 × 81）
 */
function buildScottyPack() {
  const values = [];
  for (const cat of ['general', 'movie']) {
    const data = parseBplist(fs.readFileSync(path.join(srcDir, `aufx-scty-appl-headphone-${cat}-stereo.aupreset`))).data;
    if (data.length !== 12 + 34 * 8) throw new Error('Unsupported Scotty preset payload');
    const params = new Array(34).fill(null);
    for (let at = 12; at < data.length; at += 8) params[data.readUInt32BE(at)] = data.readFloatBE(at + 4);
    if (params.some((v) => v === null)) throw new Error('Missing Scotty parameter');
    values.push(...params);

    // 立体声预设除方位角外须与多声道预设一致，渲染时才能共用 .appleir 包
    const load = (kind) => parseBplist(fs.readFileSync(path.join(srcDir, `aumx-3dem-appl-headphone-${cat}-${kind}.aupreset`)));
    const [stereo, multi] = [load('stereo'), load('multichannel')];
    const strip = (preset) => JSON.stringify({
      ...preset, name: '', AUSMChannelOverrides: preset.AUSMChannelOverrides.map((o) => ({ ...o, Azimuth: 0 })),
    });
    if (strip(stereo) !== strip(multi)) throw new Error(`Stereo preset ${cat} differs from multichannel in more than azimuth`);
    for (let label = 1; label <= 6; label++) {
      values.push(stereo.AUSMChannelOverrides.find((v) => v.ChannelLabel === label).Azimuth);
    }
  }
  const tables = fs.readFileSync(path.join(srcDir, 'scotty-tables.bin'));
  if (tables.length !== 8 + 7371 * 8 + 24 || tables.subarray(0, 8).toString('ascii') !== 'SCTYTB01') {
    throw new Error('Invalid Scotty steering tables');
  }
  for (let i = 0; i < 7371 * 2; i++) values.push(tables.readFloatLE(8 + i * 4));

  const bytes = new Uint8Array(Float32Array.from(values).buffer);
  const planes = Buffer.alloc(bytes.length);
  for (let i = 0; i < bytes.length; i++) planes[(i % 4) * values.length + (i >> 2)] = bytes[i];
  const header = Buffer.from('SCTY\x01\0\0\0', 'latin1');
  const pack = Buffer.concat([header, zlib.deflateRawSync(planes, { level: 9 })]);
  fs.mkdirSync(scottyDir, { recursive: true });
  const outPath = path.join(scottyDir, 'scotty.bin');
  fs.writeFileSync(outPath, pack);
  console.log(`${outPath}: ${(pack.length / 1024).toFixed(1)} KB (uncompressed ${(bytes.length / 1024).toFixed(1)} KB)`);
}

buildPresetPack('General');
buildPresetPack('Movie');
buildScottyPack();
