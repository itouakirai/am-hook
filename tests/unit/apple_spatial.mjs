import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import createSpatial from '../../web/joc/spatial.mjs';

test('Apple 空间音频 Atmos 模式（General / Movie）可打开、接受朝向与图层控制并拒绝非法 syncframe', async () => {
  const wasmBinary = readFileSync(new URL('../../web/joc/spatial.wasm', import.meta.url));
  const dsp = await createSpatial({ wasmBinary });
  const ptr = dsp._malloc(256);
  const scenePtr = dsp._malloc(64 * 4);
  try {
    for (const movie of [0, 1]) {
      assert.equal(dsp._spatial_open(1, movie), 0);
      assert.ok(dsp._spatial_latency() > 0);
      assert.equal(dsp._spatial_pose(Math.PI / 4, Math.PI / 18, 0), 0);
      dsp._spatial_layers(5);
      dsp._spatial_inspect(1, 0);
      assert.equal(dsp._spatial_scene(scenePtr), 0);
      assert.equal(dsp._spatial_packet(ptr, 3), -1);
      assert.match(dsp.UTF8ToString(dsp._spatial_error()), /syncframe/);
    }
  } finally {
    dsp._spatial_close();
    dsp._free(scenePtr);
    dsp._free(ptr);
  }
});
