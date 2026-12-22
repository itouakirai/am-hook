// Spatialize Stereo in the player: when it applies, and how rendered parts reach the SourceBuffer.
const assert = require('node:assert/strict');
const { test } = require('node:test');
const { itemModes, pickPlayable, useJocSettings, AmPlayer, MseEngine, SpatialTranscoder } = require('../../web/player/player.js');

let joc = { mode: 'off', gain: 0, applePreset: 'General', stereo: true, stereoGain: -8 };
useJocSettings({ get: () => joc, set: () => {} });

class FakeWorker {
  constructor() { this.sent = []; FakeWorker.all.push(this); }
  postMessage(message) { this.sent.push(message); }
  reply(data) { this.onmessage({ data }); }
  terminate() { this.terminated = true; }
}
FakeWorker.all = [];

function browser(types = () => true) {
  global.Worker = FakeWorker;
  global.AmDecrypt = { supported: () => true };
  global.MediaSource = { isTypeSupported: types };
}

test('only stereo ALAC and AAC-LC are spatialized, with the usual modes as fallbacks', () => {
  browser();
  assert.deepEqual(itemModes({ id: '1:audio-alac-stereo-44100-16', codecs: 'alac' }), ['spatial', 'mse', 'flac']);
  assert.deepEqual(itemModes({ id: '1:audio-stereo-256', codecs: 'mp4a.40.2' }), ['spatial', 'mse']);
  // Atmos mixes (and their binaural / downmix versions) and HE-AAC stay as they are
  assert.deepEqual(itemModes({ id: '1:audio-atmos-2768', codecs: 'ec-3' })[0], 'mse');
  assert.deepEqual(itemModes({ id: '1:x', codecs: 'mp4a.40.2', variant: { group_id: 'audio-stereo-256-binaural' } }), ['mse']);
  assert.deepEqual(itemModes({ id: '1:x', codecs: 'mp4a.40.2', variant: { group_id: 'audio-stereo-256-downmix' } }), ['mse']);
  assert.deepEqual(itemModes({ id: '1:audio-HE-stereo-64', codecs: 'mp4a.40.5' }), ['mse']);
  browser((type) => !/flac/.test(type));
  assert.deepEqual(itemModes({ id: '1:audio-stereo-256', codecs: 'mp4a.40.2' }), ['mse']);
  browser();
  joc = { ...joc, stereo: false };
  assert.deepEqual(itemModes({ id: '1:audio-stereo-256', codecs: 'mp4a.40.2' }), ['mse']);
  joc = { ...joc, stereo: true };
});

test('lossless above 48 kHz is only used when there is nothing else', () => {
  browser();
  const alac = (rate, bits) => ({ group_id: `audio-alac-stereo-${rate}-${bits}`, codecs: 'alac', sample_rate: rate, bit_depth: bits });
  const pick = (...list) => pickPlayable(list, { quality: 'hires', spatial: 'off' }).group_id;
  assert.equal(pick(alac(44100, 16), alac(192000, 24), alac(48000, 24)), 'audio-alac-stereo-48000-24');
  assert.equal(pick(alac(192000, 24), alac(96000, 24)), 'audio-alac-stereo-96000-24');
  joc = { ...joc, stereo: false };
  assert.equal(pick(alac(44100, 16), alac(192000, 24), alac(48000, 24)), 'audio-alac-stereo-192000-24');
  joc = { ...joc, stereo: true };
});

test('the non-spatial volume offset does not apply; the renderer attenuation does', () => {
  const player = Object.assign(Object.create(AmPlayer.prototype), { volume: 1 });
  const item = { id: '1:audio-alac-stereo-44100-16', codecs: 'alac' };
  assert.equal(player.baseGain(item, 'mse'), 10 ** (-8 / 20));
  assert.equal(player.baseGain(item, 'spatial'), 1);
  joc = { ...joc, mode: 'apple', gain: -4 };
  assert.equal(player.baseGain(item, 'spatial'), 10 ** (-4 / 20));
  joc = { ...joc, mode: 'off', gain: 0 };
});

test('segments are handed over while they are rendered; the next track shares the worker; seeking cancels', async () => {
  browser();
  FakeWorker.all.length = 0;
  const current = new SpatialTranscoder(null);
  const next = new SpatialTranscoder(current);
  assert.equal(FakeWorker.all.length, 1);
  const [worker] = FakeWorker.all;

  const opened = next.open(new ArrayBuffer(1));
  assert.deepEqual([worker.sent[0].op, worker.sent[0].previous, worker.sent[0].preset], ['open', current.track, 'General']);
  worker.reply({ id: worker.sent[0].id, ok: true, result: 'init' });
  assert.equal(await opened, 'init');

  const pending = current.segment(new ArrayBuffer(1), { last: true });
  const { id, last } = worker.sent[1];
  assert.equal(last, true);
  worker.reply({ id, part: 'a' });
  const queue = await pending;
  assert.deepEqual([...queue], ['a']);
  const more = queue.more;
  worker.reply({ id, part: 'b' });
  await more;
  assert.deepEqual([...queue], ['a', 'b']);
  worker.reply({ id, ok: true });
  assert.equal(queue.more, null);

  const controller = new AbortController();
  const aborted = current.segment(new ArrayBuffer(1), { signal: controller.signal });
  const job = worker.sent[2].id;
  controller.abort();
  await assert.rejects(aborted, { name: 'AbortError' });
  assert.deepEqual(worker.sent[3], { op: 'cancel', id: job });
  worker.reply({ id: job, ok: false, error: 'cancelled' }); // too late, ignored

  current.destroy();
  assert.deepEqual(worker.sent[4], { op: 'close', track: current.track });
  // A different preset needs its own renderer
  joc = { ...joc, applePreset: 'Movie' };
  const movie = new SpatialTranscoder(next);
  assert.equal(FakeWorker.all.length, 2);
  joc = { ...joc, applePreset: 'General' };
  next.destroy();
  movie.destroy();
  const reused = new SpatialTranscoder(null);
  assert.equal(FakeWorker.all.length, 2, 'idle workers are reused');
  reused.destroy();
  for (const host of SpatialTranscoder.idle) clearTimeout(host.timer);
});

test('the pump appends parts as they arrive and drops a segment that failed halfway', async () => {
  const mse = new MseEngine({ currentTime: 0 });
  Object.assign(mse, {
    playlist: { segments: [{ time: 0, duration: 10 }] },
    sb: { buffered: { length: 0 } },
    ms: { readyState: 'open', endOfStream() {} },
    transcoder: {},
    appendedSegments: new Set(),
    pendingSegments: new Map(),
    segmentController: new AbortController(),
    pumpSerial: 0,
    seekSerial: 0,
  });
  const appended = [];
  mse.append = async (buf) => { appended.push(buf.byteLength); };
  mse.evict = async () => {};
  let queue;
  mse.fetchRange = async () => queue;

  queue = [new ArrayBuffer(1)];
  let finish;
  queue.more = new Promise((resolve) => { finish = () => { queue.push(new ArrayBuffer(2)); queue.more = null; resolve(); }; });
  const pumped = mse.pump(0);
  await new Promise(setImmediate);
  assert.deepEqual(appended, [1], 'playable before the segment is complete');
  assert.equal(mse.appendedSegments.has(0), false);
  finish();
  await pumped;
  assert.deepEqual(appended, [1, 2]);
  assert.equal(mse.appendedSegments.has(0), true);
  assert.equal(mse.flacByteRate, 0.3);

  mse.appendedSegments.clear();
  queue = [];
  queue.more = Promise.reject(new Error('decode'));
  let reported;
  mse.onError = (err) => { reported = err.message; };
  await mse.pump(0);
  assert.equal(reported, 'decode');
  assert.equal(mse.pendingSegments.size, 0, 'the retry must render it again');
  clearTimeout(mse.retryTimer);
});
