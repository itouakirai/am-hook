// Apple 空间音频纯 Rust WASM 渲染器（web/joc/joc.wasm 的 mode = 3 + web/joc/apple/*.appleir）：离线，只需 Node：
//   node --test tests/unit/apple_spatial.mjs
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { performance } from 'node:perf_hooks';
import { test } from 'node:test';

const root = new URL('../../', import.meta.url);
const wasmPath = process.env.JOC_WASM || new URL('web/joc/joc.wasm', root);
const eac3 = readFileSync(new URL('crates/joc-core/tests/fixtures/joc_fixture.eac3', root));
const generalPack = readFileSync(new URL('web/joc/apple/general.appleir', root));
const moviePack = readFileSync(new URL('web/joc/apple/movie.appleir', root));

const CHANNELS = 6;
const FRAME = 1536;
const SCENE_FLOATS = 64;

const frames = [];
for (let offset = 0; offset + 4 <= eac3.length;) {
  const size = ((((eac3[offset + 2] & 0x07) << 8) | eac3[offset + 3]) + 1) * 2;
  frames.push(eac3.subarray(offset, offset + size));
  offset += size;
}
const tones = [440, 554, 659, 880, 110, 55];
const bed = new Float32Array(frames.length * FRAME * CHANNELS);
for (let sample = 0; sample < frames.length * FRAME; sample++) {
  for (let channel = 0; channel < CHANNELS; channel++) {
    bed[sample * CHANNELS + channel] = 0.08 * Math.sin(2 * Math.PI * tones[channel] * (sample / 48000) + channel * 0.3);
  }
}

const { instance } = await WebAssembly.instantiate(readFileSync(wasmPath), {});
const ex = instance.exports;

function error() {
  return new TextDecoder().decode(new Uint8Array(ex.memory.buffer, ex.joc_error_ptr(), ex.joc_error_len()));
}

function copyIn(bytes) {
  const ptr = ex.joc_alloc(bytes.byteLength);
  new Uint8Array(ex.memory.buffer, ptr, bytes.byteLength).set(new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength));
  return ptr;
}

const sha256 = (samples) => createHash('sha256').update(new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength)).digest('hex');

function renderApple(pack, { count = frames.length, repeat = 1, flush = false, opened, frame } = {}) {
  const packPtr = copyIn(pack);
  const handle = ex.joc_open(3, 0, 1, 1473, 5.0, packPtr, pack.length);
  ex.joc_free(packPtr, pack.length);
  assert.ok(handle, `joc_open(3): ${error()}`);
  if (opened) opened(handle);
  const pcmPtr = ex.joc_alloc(FRAME * CHANNELS * 4);
  const outPtr = ex.joc_alloc(4096 * 2 * 4);
  const chunks = [];
  const pullAll = (keep) => {
    for (;;) {
      const produced = ex.joc_pull(handle, outPtr, 4096);
      assert.ok(produced >= 0, error());
      if (!produced) break;
      if (keep) chunks.push(new Float32Array(ex.memory.buffer, outPtr, produced * 2).slice());
    }
  };
  try {
    for (let pass = 0; pass < repeat; pass++) {
      if (pass) assert.equal(ex.joc_reset(handle), 0, error());
      const keep = pass === repeat - 1;
      for (let i = 0; i < count; i++) {
        const ptr = copyIn(frames[i]);
        assert.equal(ex.joc_push_eac3(handle, ptr, frames[i].length), 0, error());
        ex.joc_free(ptr, frames[i].length);
        new Float32Array(ex.memory.buffer, pcmPtr, FRAME * CHANNELS).set(
          bed.subarray(i * FRAME * CHANNELS, (i + 1) * FRAME * CHANNELS),
        );
        assert.equal(ex.joc_push_pcm(handle, pcmPtr, FRAME, CHANNELS), 0, error());
        assert.equal(ex.joc_flush_pending(handle), 0, error());
        if (frame && keep) frame(handle);
        pullAll(keep);
      }
      if (flush && keep) {
        assert.equal(ex.joc_flush(handle), 0, error());
        pullAll(true);
      }
    }
  } finally {
    ex.joc_close(handle);
    ex.joc_free(pcmPtr, FRAME * CHANNELS * 4);
    ex.joc_free(outPtr, 4096 * 2 * 4);
  }
  const out = new Float32Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; }
  return out;
}

test('Apple 空间音频（General / Movie 预设包）可渲染、flush、reset 逐位一致并支持朝向、声层与场景导出', () => {
  const gen = renderApple(generalPack, { count: 10 });
  assert.ok(gen.length > 0 && gen.every(Number.isFinite));
  assert.ok(gen.some((v) => Math.abs(v) > 1e-4), 'General 应有非静音输出');

  const genFlush = renderApple(generalPack, { count: 10, flush: true });
  assert.ok(genFlush.length > gen.length, 'flush 应吐出管线尾音');
  assert.equal(sha256(genFlush.subarray(0, gen.length)), sha256(gen), 'flush 不应改变已输出前缀');

  const genAfterReset = renderApple(generalPack, { count: 10, repeat: 2 });
  assert.equal(sha256(genAfterReset), sha256(gen), 'reset 后输出须逐位一致');

  const movie = renderApple(moviePack, { count: 10 });
  assert.ok(movie.length === gen.length && movie.every(Number.isFinite));
  assert.notEqual(sha256(movie), sha256(gen), 'Movie 与 General 预设输出应不同');

  const gainsPtr = ex.joc_alloc(16 * 4);
  const scenePtr = ex.joc_alloc(SCENE_FLOATS * 4);
  try {
    new Float32Array(ex.memory.buffer, gainsPtr, 16).fill(1);
    const turned = renderApple(generalPack, {
      count: 10,
      opened: (h) => {
        assert.equal(ex.joc_set_controls(h, Math.PI / 4, Math.PI / 18, 0, 0, 0, 0, 0, 1, gainsPtr), 0, error());
      },
    });
    assert.notEqual(sha256(turned), sha256(gen), '头部朝向变化应改变输出');

    const directOnly = renderApple(generalPack, {
      count: 10,
      opened: (h) => { assert.equal(ex.joc_set_layers(h, 1), 0, error()); },
    });
    assert.notEqual(sha256(directOnly), sha256(gen), '关闭反射与混响声层应改变输出');

    const allLayersOff = renderApple(generalPack, {
      count: 10,
      opened: (h) => { assert.equal(ex.joc_set_layers(h, 0), 0, error()); },
    });
    const tailPeak = allLayersOff.subarray(4096).reduce((m, v) => Math.max(m, Math.abs(v)), 0);
    assert.ok(tailPeak < 1e-5, `关闭全部三层后应静音，实测峰值 ${tailPeak}`);

    new Float32Array(ex.memory.buffer, gainsPtr, 16).fill(0);
    const muted = renderApple(generalPack, {
      count: 10,
      opened: (h) => {
        assert.equal(ex.joc_set_controls(h, 0, 0, 0, 0, 0, 0, 0, 1, gainsPtr), 0, error());
      },
    });
    assert.ok(muted.every((v) => Math.abs(v) < 1e-5), '静音全部对象应无声');

    let activeObjects = 0;
    let peakLevel = 0;
    renderApple(generalPack, {
      count: 10,
      frame: (h) => {
        if (ex.joc_scene(h, scenePtr) > 0) {
          const data = new Float32Array(ex.memory.buffer, scenePtr, SCENE_FLOATS);
          for (let s = 0; s < 15; s++) {
            if (Number.isFinite(data[s * 3])) activeObjects++;
          }
          for (let s = 0; s < 16; s++) {
            peakLevel = Math.max(peakLevel, data[45 + s]);
          }
        }
      },
    });
    assert.ok(activeObjects > 0, 'joc_scene 应上报至少一个活跃对象');
    assert.ok(peakLevel > 1e-4, 'joc_scene 应上报非零电平');
  } finally {
    ex.joc_free(gainsPtr, 16 * 4);
    ex.joc_free(scenePtr, SCENE_FLOATS * 4);
  }
});

test('损坏或缺失的 .appleir 预设包被清晰拒绝', () => {
  const badMagic = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7]);
  const badPtr = copyIn(badMagic);
  const h1 = ex.joc_open(3, 0, 1, 1473, 5.0, badPtr, badMagic.length);
  ex.joc_free(badPtr, badMagic.length);
  assert.equal(h1, 0);
  assert.ok(error().length > 0);

  const tampered = Uint8Array.from(generalPack);
  tampered[tampered.length - 17] ^= 0xff;
  const tPtr = copyIn(tampered);
  const h2 = ex.joc_open(3, 0, 1, 1473, 5.0, tPtr, tampered.length);
  ex.joc_free(tPtr, tampered.length);
  assert.equal(h2, 0);
  assert.ok(error().length > 0);
});

test('Apple 空间音频实时倍率（不卡顿）', (t) => {
  const n = 24;
  const seconds = (n * FRAME) / 48000;
  renderApple(generalPack, { count: 4 });
  const t0 = performance.now();
  renderApple(generalPack, { count: n });
  const elapsed = (performance.now() - t0) / 1000;
  const rtf = seconds / elapsed;
  t.diagnostic(`apple(General): ${rtf.toFixed(1)}x real-time (${(elapsed * 1000).toFixed(0)} ms for ${seconds.toFixed(2)} s)`);
  assert.ok(rtf > 1.5, `Apple 空间音频渲染过慢：${rtf.toFixed(2)}x`);
});
