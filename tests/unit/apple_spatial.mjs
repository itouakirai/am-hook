import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import createSpatial from '../../web/joc/spatial.mjs';

test('Apple 耳机管线与原生 APO 的脉冲响应一致，含头部旋转', async () => {
  const wasmBinary = readFileSync(new URL('../../web/joc/spatial.wasm', import.meta.url));
  const dsp = await createSpatial({ wasmBinary });
  const ptr = dsp._malloc(4096);
  // 原生 HeadphoneSpatialRenderer 与 HeadphoneDynamicsPipeline48 同一输入的交错输出。
  const reference = new Map([
    [5840, -0.17282477], [9877, 0.001613202], [13464, -0.000613212],
    [18128, -0.17432898], [30835, 0.001461469], [41173, 0.000267601],
    [57344, -0.001843541], [67280, -0.12114426], [81920, -0.001846537],
  ]);
  try {
    assert.equal(dsp._spatial_open(0, 0), 0);
    for (let block = 0; block < 96; block++) {
      if (block === 28) assert.equal(dsp._spatial_pose(Math.PI / 4, Math.PI / 18, 0), 0);
      dsp.HEAPF32.fill(0, ptr / 4, ptr / 4 + 1024);
      if (block % 12 === 0) dsp.HEAPF32[ptr / 4] = 0.25;
      assert.equal(dsp._spatial_stereo(ptr, 512), 0);
      assert.equal(dsp._spatial_count(), 1024);
      for (const [sample, expected] of reference) {
        if (sample >>> 10 !== block) continue;
        const value = dsp.HEAPF32[dsp._spatial_output() / 4 + sample % 1024];
        assert.ok(Math.abs(value - expected) < 0.000001, `sample ${sample}: ${value}`);
      }
    }
    assert.equal(dsp._spatial_open(0, 1), 0);
    assert.equal(dsp._spatial_open(1, 0), 0);
    assert.equal(dsp._spatial_packet(ptr, 3), -1);
    assert.match(dsp.UTF8ToString(dsp._spatial_error()), /syncframe/);
  } finally {
    dsp._spatial_close();
    dsp._free(ptr);
  }
});
