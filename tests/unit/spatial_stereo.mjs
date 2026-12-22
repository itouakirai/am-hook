// Spatialize Stereo (web/spatial/render-worker.js, spatial.wasm, scotty.bin): offline, needs only Node.
//   node --test tests/unit/spatial_stereo.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const require = createRequire(import.meta.url);
const root = new URL('../../', import.meta.url);
globalThis.fetch = async (url) => new Response(readFileSync(new URL(`web${url.replace(/^\/assets/, '')}`, root)));
const { boxes, audioTrack, muxFragment } = require('../../web/media/fmp4.js');
const worker = require('../../web/spatial/render-worker.js');

// 1 s of synthetic tones, AAC-LC 44.1 kHz stereo, fragmented, with the encoder delay in an edit list
const aac = new Uint8Array(readFileSync(new URL('crates/spatial-wasm/tests/fixtures/tone_aac.mp4', root)));

/** Fragment → { time, frames, size } of the FLAC frames in it, checking that trun durations match the frame headers */
function fragment(buf) {
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  const find = (type, parent) => boxes(bytes, parent ? parent.body : 0, parent ? parent.end : bytes.length).find((b) => b.type === type);
  const traf = find('traf', find('moof'));
  const time = Number(view.getBigUint64(find('tfdt', traf).body + 4));
  const trun = find('trun', traf);
  const count = view.getUint32(trun.body + 4);
  let at = view.getInt32(trun.body + 8);
  let frames = 0;
  for (let i = 0; i < count; i++) {
    const duration = view.getUint32(trun.body + 12 + i * 8);
    assert.equal(view.getUint16(at), 0xfff9, 'FLAC sync code');
    const extra = bytes[at + 4] < 0x80 ? 0 : Math.clz32(~(bytes[at + 4] << 24)) - 1;
    assert.equal(view.getUint16(at + 5 + extra) + 1, duration, 'FLAC block size');
    frames += duration;
    at += view.getUint32(trun.body + 16 + i * 8);
  }
  assert.equal(at, bytes.length);
  return { time, frames };
}

async function render(track, buf, last) {
  const parts = [];
  await worker.render({ id: 0, track, last, buf }, (part) => parts.push(fragment(part)));
  for (let i = 1; i < parts.length; i++) assert.equal(parts[i].time, parts[i - 1].time + parts[i - 1].frames, 'parts must be contiguous');
  const end = parts.at(-1);
  return { from: parts[0].time, to: end.time + end.frames, parts: parts.length };
}

/** Uncompressed 16-bit stereo ALAC packet */
function alacPacket(rate, start, samples) {
  const bits = [];
  const put = (value, n) => { for (let i = n - 1; i >= 0; i--) bits.push((value >>> i) & 1); };
  put(1, 3); put(0, 16); put(1, 1); put(0, 2); put(1, 1); put(samples, 32);
  for (let i = start; i < start + samples; i++) {
    for (const hz of [440, 660]) put(Math.round(8000 * Math.sin((2 * Math.PI * hz * i) / rate)) & 0xffff, 16);
  }
  put(7, 3);
  const out = new Uint8Array(Math.ceil(bits.length / 8));
  bits.forEach((bit, i) => { out[i >> 3] |= bit << (7 - (i & 7)); });
  return { bytes: out, duration: samples };
}

function alacInit(rate) {
  const be = (n, value) => Uint8Array.from({ length: n }, (_, i) => Math.floor(value / 256 ** (n - 1 - i)) & 0xff);
  const join = (...parts) => Uint8Array.from(parts.flatMap((p) => [...p]));
  const box = (type, ...parts) => { const body = join(...parts); return join(be(4, body.length + 8), new TextEncoder().encode(type), body); };
  const cookie = join(be(4, 0), be(4, 4096), [0, 16, 40, 10, 14, 2, 0, 255], be(4, 0), be(4, 0), be(4, rate));
  const entry = box('alac', new Uint8Array(28), box('alac', cookie));
  return box('moov', box('trak', box('mdia', box('mdhd', be(4, 0), be(8, 0), be(4, rate), be(8, 0)), box('minf', box('stbl', box('stsd', be(4, 0), be(4, 1), entry))))));
}

test('AAC-LC: config and encoder delay come from the init segment, output starts at zero', async () => {
  const init = aac.slice(0, boxes(aac).find((b) => b.type === 'moov').end);
  const track = audioTrack(init);
  assert.equal(track.type, 'mp4a');
  assert.equal(track.timescale, 44100);
  assert.deepEqual([...track.config.subarray(0, 2)], [0x12, 0x10]); // AAC-LC, 44.1 kHz, stereo
  assert.equal(track.skip, 1024);

  const flac = new Uint8Array(await worker.open({ track: 1, previous: 0, preset: 'General', buf: init.buffer }));
  assert(Buffer.from(flac).includes('fLaC'));
  const moof = boxes(aac).find((b) => b.type === 'moof').start;
  const out = await render(1, aac.slice(moof).buffer, true);
  assert.equal(out.from, 0);
  // 1 s plus the encoder's padding, never the delay in front
  assert(out.to >= 48000 && out.to < 48000 + 1200, `${out.to}`);
  worker.close(1);
});

test('ALAC segments tile the timeline in any order, across presets and into the next track', async () => {
  const rate = 44100;
  const packets = 30;
  const segment = (i) => muxFragment(Array.from({ length: packets }, (_, k) => alacPacket(rate, (i * packets + k) * 4096, 4096)), i * packets * 4096, 1);
  const boundary = (i) => Math.ceil((i * packets * 4096 * 48000) / rate);
  const init = () => alacInit(rate).buffer;
  for (const preset of ['General', 'Movie']) {
    await worker.open({ track: 1, previous: 0, preset, buf: init() });
    const started = performance.now();
    const last = await render(1, segment(2), true); // seek to the last segment first
    assert.deepEqual([last.from, last.to], [boundary(2), boundary(3)]);
    const first = await render(1, segment(0), false);
    const middle = await render(1, segment(1), false);
    assert.equal(first.from, 0);
    assert.equal(middle.from, first.to);
    assert.equal(middle.to, last.from, 'reaches the segment that was rendered first');
    assert(first.parts > 1, 'a segment is delivered while it is being rendered');
    const speed = boundary(3) / 48000 / ((performance.now() - started) / 1000);
    assert(speed > 2, `${preset}: only ${speed.toFixed(1)}x realtime`);
    await worker.open({ track: 2, previous: 1, preset, buf: init() });
    worker.close(1);
    assert.equal((await render(2, segment(0), false)).from, 0);
    worker.close(2);
  }
});

test('unsupported and damaged input is rejected', async () => {
  const init = aac.slice(0, boxes(aac).find((b) => b.type === 'moov').end);
  const { config } = audioTrack(init);
  config[0] = 0x2b; // HE-AAC (SBR)
  await assert.rejects(worker.open({ track: 3, previous: 0, preset: 'General', buf: init.buffer }));
  await assert.rejects(render(9, aac.slice().buffer, false), /not open/);
  await worker.open({ track: 4, previous: 0, preset: 'General', buf: alacInit(44100).buffer });
  await assert.rejects(render(4, muxFragment([{ bytes: Uint8Array.of(255, 255, 255), duration: 4096 }], 0, 1), false));
  assert.equal((await render(4, muxFragment([alacPacket(44100, 0, 4096)], 0, 1), true)).from, 0, 'recovers afterwards');
  worker.close(4);
});
