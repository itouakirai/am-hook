// Live test for Spatialize Stereo (web/spatial/, crates/spatial-wasm): ALAC and AAC-LC songs rendered ahead of
// time to headphone spatial audio and played through MSE as FLAC.
// Start am-hook with a cn wrapper-lite, then run:
// node tests/live/stereo_spatial_live.cjs <path-to-playwright-package> [base]
// Set STEREO_SPATIAL_DUMP=1 to write what was appended to the SourceBuffer to target/stereo-spatial-*.mp4.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2] || 'playwright');
const origin = process.argv[3] || process.env.AM_HOOK_URL || 'http://127.0.0.1:8888';

const song = (track, name) => ({ track, country: 'cn', name, artist: '', album: '', href: '' });
const CRUEL_SUMMER = song('1468058171', 'Cruel Summer');
const SCIENTIST = song('1122776155', 'The Scientist');
const AAC_ONLY = song('1569279827', 'Stay With Me'); // no master: AAC-LC 256 only

async function open(browser, name, { playback = {}, joc = {} } = {}) {
  const context = await browser.newContext();
  await context.addInitScript((settings) => {
    if (!localStorage.getItem('am-hook:settings')) localStorage.setItem('am-hook:settings', JSON.stringify(settings));
    localStorage.setItem('am-hook:volume', '0.2');
    window.appended = [];
    const append = SourceBuffer.prototype.appendBuffer;
    SourceBuffer.prototype.appendBuffer = function (buf) {
      window.appended.push({ bytes: buf.slice(0), offset: this.timestampOffset, at: performance.now() });
      return append.call(this, buf);
    };
  }, {
    playback: { wifi: 'hires', spatial: 'off', transition: 'off', ...playback },
    joc: { mode: 'off', stereo: true, applePreset: 'General', ...joc },
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (/播放失败|准备失败/.test(m.text())) errors.push(m.text()); });
  await page.goto(`${origin}/`);
  await page.waitForFunction(() => window.AmApp && window.AmApp.player);
  return {
    page,
    play: (entries) => page.evaluate((list) => { window.started = performance.now(); window.AmApp.player.playQueue(list, 0); }, entries),
    state: () => page.evaluate(() => {
      const { current, audio, mse } = window.AmApp.player;
      const b = audio.buffered;
      return {
        track: current && current.track, mode: current && current.mode, label: current && current.label, time: audio.currentTime,
        paused: audio.paused, base: mse.base, duration: mse.playlist && mse.playlist.duration, volume: audio.volume,
        buffered: Array.from({ length: b.length }, (_, i) => [b.start(i), b.end(i)]),
      };
    }),
    seek: (t) => page.evaluate((time) => { const p = window.AmApp.player; p.audio.currentTime = p.mse.base + time; }, t),
    until: async (fn, arg, what) => {
      try {
        return await page.waitForFunction(fn, arg, { timeout: 60_000, polling: 50 });
      } catch (err) {
        const state = await page.evaluate(() => { const p = window.AmApp.player; return [p.current && p.current.mode, p.audio.currentTime, document.querySelector('.player-error')?.textContent]; });
        throw new Error(`${name}: timed out waiting for ${what}: ${JSON.stringify(state)}`, { cause: err });
      }
    },
    async close() {
      if (process.env.STEREO_SPATIAL_DUMP) {
        const parts = await page.evaluate(() => window.appended.map(({ bytes }) => {
          let s = '';
          const data = new Uint8Array(bytes);
          for (let i = 0; i < data.length; i += 0x8000) s += String.fromCharCode(...data.subarray(i, i + 0x8000));
          return btoa(s);
        }));
        fs.writeFileSync(path.join(__dirname, '..', '..', 'target', `stereo-spatial-${name}.mp4`), Buffer.concat(parts.map((p) => Buffer.from(p, 'base64'))));
      }
      assert.deepEqual(errors, [], name);
      await context.close();
    },
  };
}

const playingPast = (t) => { const p = window.AmApp.player; return !p.audio.paused && !p.audio.seeking && p.audio.currentTime - p.mse.base > t; };
/** 播放位置所在的缓冲区间向后至少有 ahead 秒，中间没有空洞 */
const bufferedPast = (t) => { const { audio } = window.AmApp.player; const b = audio.buffered; for (let i = 0; i < b.length; i++) if (b.start(i) <= audio.currentTime + 0.05 && b.end(i) >= t) return true; return false; };

async function alacGapless(browser) {
  const t = await open(browser, 'alac');
  await t.play([CRUEL_SUMMER, SCIENTIST]);
  await t.until(playingPast, 0.2, 'playback');
  const startup = await t.page.evaluate(() => performance.now() - window.started);
  let s = await t.state();
  assert.equal(s.mode, 'spatial');
  assert.match(s.label, /48 kHz|44\.1 kHz/, 'the 48 kHz output does not need a hi-res source');
  // 向前拖、再拖回来：分段以不同的顺序渲染，拼起来不能有空洞
  await t.seek(61);
  await t.until(playingPast, 62, 'seek forward');
  await t.seek(34);
  await t.until(playingPast, 35, 'seek back');
  await t.until(bufferedPast, 43, 'continuous buffer after seeking back');
  await t.seek(58);
  await t.until(playingPast, 60, 'playing into a segment rendered earlier');
  // 切换预设：从当前位置继续
  await t.page.evaluate(() => window.AmApp.player.setJoc({ applePreset: 'Movie' }));
  await t.until(() => { const { mse, audio } = window.AmApp.player; return mse.transcoder && mse.transcoder.preset === 'Movie' && !audio.paused && audio.currentTime > 60; }, null, 'the Movie preset');
  // 无缝衔接：接上下一首，<audio> 不换源、不暂停
  await t.page.evaluate(() => {
    const { audio } = window.AmApp.player;
    window.breaks = 0;
    for (const type of ['pause', 'ended', 'emptied', 'waiting']) audio.addEventListener(type, () => { if (window.watching) window.breaks++; });
  });
  s = await t.state();
  await t.seek(s.duration - 9);
  await t.until((end) => { const { mse, audio } = window.AmApp.player; return mse.next && mse.next.base !== null && audio.currentTime > end - 8; }, s.duration, 'the next track to be chained');
  await t.until(bufferedPast, s.duration + 3, 'a continuous buffer across the seam');
  await t.page.evaluate(() => { window.watching = true; });
  await t.until((id) => window.AmApp.player.current.track === id, SCIENTIST.track, 'the next track');
  await t.until(playingPast, 1.5, 'playback of the next track');
  await t.page.evaluate(() => { window.watching = false; });
  const next = await t.state();
  assert.equal(next.mode, 'spatial');
  assert.equal(await t.page.evaluate(() => window.breaks), 0, 'the seam must not interrupt playback');
  assert(Math.abs(next.base - s.duration) < 0.2, `seam at ${next.base}, track is ${s.duration}`);
  // 关闭：回到原来的立体声，位置不变
  await t.page.evaluate(() => window.AmApp.player.setJoc({ stereo: false }));
  await t.until(() => { const { current, audio } = window.AmApp.player; return current.mode !== 'spatial' && !audio.paused && audio.currentTime > 1.5; }, null, 'plain stereo after turning it off');
  console.log(`PASS ALAC: starts in ${Math.round(startup)} ms, seeking, preset switch, gapless seam, turning off (${(await t.state()).mode})`);
  await t.close();
}

async function aac(browser) {
  const t = await open(browser, 'aac', { playback: { wifi: 'high' } });
  await t.play([SCIENTIST]);
  await t.until(playingPast, 0.2, 'playback');
  let s = await t.state();
  assert.equal(s.mode, 'spatial');
  assert.match(s.label, /AAC/);
  await t.seek(s.duration - 4);
  await t.until(playingPast, s.duration - 2, 'the end of the song');
  await t.play([AAC_ONLY]);
  await t.until((id) => { const p = window.AmApp.player; return p.current.track === id && p.audio.currentTime > 2; }, AAC_ONLY.track, 'the Widevine AAC-LC song');
  s = await t.state();
  assert.equal(s.mode, 'spatial');
  console.log('PASS AAC-LC: FairPlay and Widevine songs, last segment');
  await t.close();
}

async function crossfade(browser) {
  const t = await open(browser, 'crossfade', { playback: { transition: 'crossfade', crossfade: 3 } });
  await t.play([SCIENTIST, CRUEL_SUMMER]);
  await t.until(playingPast, 0.5, 'playback');
  const { duration } = await t.state();
  await t.seek(duration - 14);
  await t.until(() => window.AmApp.player.mixer.mixing, null, 'the crossfade');
  await t.until((id) => { const p = window.AmApp.player; return p.current.track === id && !p.mixer.mixing && p.audio.currentTime > 4; }, CRUEL_SUMMER.track, 'the next track after the crossfade');
  assert.equal((await t.state()).mode, 'spatial');
  console.log('PASS crossfade between two spatialized songs');
  await t.close();
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true, args: ['--autoplay-policy=no-user-gesture-required'] });
  try {
    const results = await Promise.allSettled([alacGapless(browser), aac(browser), crossfade(browser)]);
    for (const { reason } of results.filter((r) => r.status === 'rejected')) {
      console.error(reason);
      process.exitCode = 1;
    }
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
