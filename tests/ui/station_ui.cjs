// node tests/station_ui.cjs <path-to-playwright-package>
// Local fixtures (no wrapper-lite, amp-api or Apple CDN) for Radio and the station pages (views/browse.mjs radio, views/station.mjs,
// station.mjs, mv/radio.mjs, mv/webvtt.mjs): the nav entry between Top Charts and Settings, the radio grouping with the live radio shelf and
// "Your Stations", pasting a station link on /, the media-user-token prompt on the first station visit (rejected, then a pasted Cookie),
// track stations with more batches and an endless queue, episodes and live radio (with backup CDN deduplication), live-labeled VOD video replays
// with WebVTT subtitle rebasing & download, /nogeo/ warnings, and the token row in Settings.
const assert = require('node:assert/strict');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

/** 单页应用：页面地址返回 app.html，/assets/<path> 即 web/<path> */
const asset = serveWeb;

const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n >>> 0); return b; };
const u64 = (n) => { const b = Buffer.alloc(8); b.writeBigUInt64BE(BigInt(n)); return b; };
const box = (type, ...parts) => { const data = Buffer.concat(parts); return Buffer.concat([u32(data.length + 8), Buffer.from(type), data]); };
const full = (type, ver, flags, ...parts) => box(type, Buffer.from([ver, (flags >> 16) & 0xff, (flags >> 8) & 0xff, flags & 0xff]), ...parts);
const replayInit = box('moov', box('trak', box('mdia', full('mdhd', 0, 0, u32(0), u32(0), u32(30000), u32(0), Buffer.alloc(4)))));
const replaySeg0 = Buffer.concat([box('moof', box('traf', full('tfdt', 1, 0, u64(4623868080506n)))), box('mdat', Buffer.alloc(16, 1))]);

const art = (id) => ({ url: `https://img.test/${id}/{w}x{h}{c}.{f}`, width: 1080, height: 1080, bgColor: '336699' });
const station = (id, name, attributes = {}, cc = 'cn') => ({ id, type: 'stations', href: `/v1/catalog/${cc}/stations/${id}`, attributes: {
  name, artwork: art(id), url: `https://music.apple.com/${cc}/station/${encodeURIComponent(name)}/${id}`, mediaKind: 'audio', isLive: false,
  plainEditorialNotes: { short: `${name} short`, standard: `${name} standard` }, ...attributes } });
const TRACKS = station('ra.100', 'Pop Station', { kind: 'editorial', playParams: { format: 'tracks', id: 'ra.100', kind: 'radioStation' } });
const EPISODE = station('ra.200', 'An Episode', { kind: 'streaming', streamingRadioSubType: 'Episode', durationInMillis: 3600000,
  airTime: { start: '2026-10-01T10:00:00Z', end: '2026-10-01T11:00:00Z' },
  playParams: { format: 'stream', hasDrm: true, id: 'ra.200', kind: 'radioStation', mediaType: 0, stationHash: 'h200', streamingKind: 1 } });
const now = Date.now();
const LIVE = station('ra.300', 'Live One', { kind: 'streaming', isLive: true, stationProviderName: 'Apple Music',
  editorialArtwork: { brandLogo: art('logo300') },
  playParams: { format: 'stream', hasDrm: true, id: 'ra.300', kind: 'radioStation', mediaType: 0, stationHash: 'h300' } });
LIVE.relationships = { events: { data: [0, 1].map((i) => ({ id: `ra.300-${i}`, type: 'station-events', attributes: {
  title: `Show ${i}`, startTime: new Date(now + (i - 0.5) * 3600e3).toISOString(), endTime: new Date(now + (i + 0.5) * 3600e3).toISOString(),
  description: { standard: `About show ${i}` }, heroArtwork: art(`show${i}`) } })) } };
const PERSONAL = station('ra.u-abc', 'My Station', { kind: 'user', playParams: { format: 'tracks', id: 'ra.u-abc', kind: 'radioStation' } });
const REPLAY = station('ra.6834006511', 'Charli xcx: Apple Music Live', {
  kind: 'streaming', isLive: true, mediaKind: 'video',
  airTime: { start: '2026-12-02T21:30:00Z', end: '2026-12-02T23:00:00Z' },
  playParams: { format: 'stream', hasDrm: true, id: 'ra.6834006511', kind: 'radioStation', mediaType: 1, stationHash: 'h6834' },
}, 'us');
const NOGEO = station('ra.999', 'Blocked Live', {
  kind: 'streaming', isLive: true, mediaKind: 'video',
  playParams: { format: 'stream', hasDrm: true, id: 'ra.999', kind: 'radioStation', mediaType: 1, stationHash: 'h999' },
}, 'us');

let songSeq = 0;
const song = () => {
  const id = String(1000 + ++songSeq);
  return { id, type: 'songs', attributes: { name: `Song ${id}`, artistName: 'Artist', albumName: 'Album', durationInMillis: 180000, artwork: art(id),
    url: `https://music.apple.com/cn/album/album/9/${id}?i=${id}`, playParams: { id, kind: 'song' } } };
};

const element = (id, kind, attributes = {}, relationships = {}) => ({ id, type: 'editorial-elements', attributes: { editorialElementKind: kind, ...attributes }, relationships });
const grouping = { data: [{ id: 'g', type: 'groupings', attributes: { name: 'Radio' }, relationships: { tabs: { data: [element('tab', '382', {}, { children: { data: [
  element('live', '488', { name: 'Live Radio' }, { children: { data: [element('l1', '489', {}, { contents: { data: [LIVE] } })] } }),
  element('swoosh', '326', { name: 'Episodes', displayStyle: 'expanded' }, { contents: { data: [EPISODE, TRACKS] } }),
] } })] } } }] };

const episodeMaster = '#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS="mp4a.40.5"\n64/prog.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS="mp4a.40.2"\n256/prog.m3u8\n';
const liveMaster = `#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS="mp4a.40.5",AUDIO="audio_1"
https://cdn.test/live/primary_64.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS="mp4a.40.2",AUDIO="audio_0"
https://cdn.test/live/primary_256.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS="mp4a.40.2",AUDIO="audio_0"
https://backup.test/live/backup_256.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS="mp4a.40.5",AUDIO="audio_1"
https://backup.test/live/backup_64.m3u8
`;
const replayMaster = `#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_40",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="a40.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_256",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="a256.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_96",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="a96.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="cc",NAME="English",LANGUAGE="en",CHARACTERISTICS="public.accessibility.describes-music-and-sound",URI="vtt/index.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=8756000,RESOLUTION=1920x1080,FRAME-RATE=29.97,CODECS="avc1.640028,mp4a.40.2",AUDIO="aac_256",SUBTITLES="cc"
v1080.m3u8
`;
const episodeMedia = '#EXTM3U\n#EXT-X-TARGETDURATION:16\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:16,\nseg0.m4s\n#EXT-X-ENDLIST\n';
const liveMedia = '#EXTM3U\n#EXT-X-TARGETDURATION:16\n#EXT-X-MEDIA-SEQUENCE:10\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:16,\nseg10.m4s\n';
const replayMedia = '#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:6,\nseg0.m4s\n#EXT-X-ENDLIST\n';
const vttPlaylist = '#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\nseg0.vtt\n#EXTINF:6,\nseg1.vtt\n#EXT-X-ENDLIST\n';
const vttSeg0 = 'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:453298512\n\n21:35:52.599 --> 21:35:56.737\n>> This feeling.\n';
const vttSeg1 = 'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:453298512\n\n21:35:52.599 --> 21:35:56.737\n>> This feeling.\n\n21:35:56.837 --> 21:36:02.843\n>> That energy.\n';

async function toggleLang(page) {
  const menu = page.locator('#nav-toggle');
  const mobile = await menu.isVisible();
  if (mobile) await menu.click();
  await page.locator('[data-lang-toggle]').click();
  if (mobile) await page.keyboard.press('Escape');
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    for (const width of [390, 1440]) for (const lang of ['zh', 'en']) {
      const context = await browser.newContext({ viewport: { width, height: 900 }, acceptDownloads: true });
      await context.addInitScript((l) => {
        if (sessionStorage.getItem('am-test')) return;
        sessionStorage.setItem('am-test', '1');
        localStorage.setItem('am-hook:lang', l);
        localStorage.setItem('am-hook:storefront', 'cn');
      }, lang);
      const seen = { token: [], license: 0 };
      let cookieToken = null;
      await context.route('**/*', (route) => {
        const request = route.request();
        const url = new URL(request.url());
        const cors = { 'access-control-allow-origin': '*' };
        if (url.hostname === 'img.test') return route.fulfill({ status: 404, body: '' });
        if (url.hostname === 'cdn.test') {
          if (url.pathname === '/episode/index.m3u8') return route.fulfill({ body: episodeMaster, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname.startsWith('/episode/')) return route.fulfill({ body: episodeMedia, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname === '/live/index.m3u8') return route.fulfill({ body: liveMaster, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname.startsWith('/live/')) return route.fulfill({ body: liveMedia, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname === '/replay/master.m3u8') return route.fulfill({ body: replayMaster, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname === '/replay/v1080.m3u8') return route.fulfill({ body: replayMedia, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname === '/replay/init.mp4') return route.fulfill({ body: replayInit, contentType: 'video/mp4', headers: cors });
          if (url.pathname === '/replay/seg0.m4s') return route.fulfill({ body: replaySeg0, contentType: 'video/mp4', headers: cors });
          if (url.pathname === '/replay/vtt/index.m3u8') return route.fulfill({ body: vttPlaylist, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          if (url.pathname === '/replay/vtt/seg0.vtt') return route.fulfill({ body: vttSeg0, contentType: 'text/vtt', headers: cors });
          if (url.pathname === '/replay/vtt/seg1.vtt') return route.fulfill({ body: vttSeg1, contentType: 'text/vtt', headers: cors });
          return route.fulfill({ body: episodeMaster, contentType: 'application/vnd.apple.mpegurl', headers: cors });
        }
        if (url.hostname === 'events.applemusic.com') {
          if (url.pathname.includes('/nogeo/')) return route.fulfill({ body: liveMedia, contentType: 'application/vnd.apple.mpegurl', headers: cors });
          return route.fulfill({ status: 404, body: '' });
        }
        if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['cn'] } });
        if (url.pathname === '/amp/v1/editorial/cn/groupings') {
          assert.equal(url.searchParams.get('name'), 'radio');
          return route.fulfill({ json: grouping });
        }
        const one = url.pathname.match(/^\/amp\/v1\/catalog\/(?:cn|us)\/stations\/(ra\.[\w.-]+)$/);
        if (one) {
          const found = [TRACKS, EPISODE, LIVE, PERSONAL, REPLAY, NOGEO].find((s) => s.id === one[1]);
          return route.fulfill(found ? { json: { data: [found] } } : { status: 404, json: { errors: [{ detail: 'Not found' }] } });
        }
        if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
        if (url.pathname === '/station/token') {
          if (request.method() === 'DELETE') cookieToken = null;
          else cookieToken = JSON.parse(request.postData()).token;
          return route.fulfill({ status: 204, body: '' });
        }
        if (url.pathname.startsWith('/station/')) {
          assert.equal(request.headers()['x-media-user-token'], undefined, 'the page never sends the token itself');
          const token = cookieToken;
          seen.token.push(token);
          if (token !== 'good-token') return route.fulfill({ status: 401, json: { errors: [{ detail: 'Unauthorized' }] } });
          if (url.pathname === '/station/storefront') return route.fulfill({ json: { data: [{ id: 'cn', attributes: { name: '中国大陆' } }] } });
          if (url.pathname === '/station/recent') return route.fulfill({ json: { data: [EPISODE] } });
          if (url.pathname === '/station/catalog/cn/stations') {
            assert.equal(url.searchParams.get('filter[identity]'), 'personal');
            return route.fulfill({ json: { data: [PERSONAL] } });
          }
          if (url.pathname.startsWith('/station/next-tracks/')) {
            assert.equal(request.method(), 'POST');
            assert.equal(url.searchParams.get('limit'), '10');
            return route.fulfill({ json: { data: [song(), song()] } });
          }
          if (url.pathname === '/station/assets') {
            assert.equal(url.searchParams.get('keyFormat'), 'web');
            const sid = url.searchParams.get('id');
            const streamUrl = sid === 'ra.300' ? 'https://cdn.test/live/index.m3u8'
              : sid === 'ra.6834006511' ? 'https://cdn.test/replay/master.m3u8'
                : sid === 'ra.999' ? 'https://events.applemusic.com/nogeo/index.m3u8'
                  : 'https://cdn.test/episode/index.m3u8';
            return route.fulfill({ json: { results: { assets: [{ url: streamUrl, keyServerUrl: 'https://play.itunes.apple.com/WebObjects/MZPlay.woa/web/radio/versions/1/license' }] } } });
          }
          return route.fulfill({ status: 404, json: {} });
        }
        if (url.pathname.startsWith('/parse/') || url.pathname.startsWith('/lyrics/')) return route.fulfill({ status: 500, json: { code: 1, msg: 'Fixture failure' } });
        return asset(route, url);
      });
      const page = await context.newPage();
      const errors = [];
      page.on('pageerror', (e) => errors.push(e.message));
      const fits = async (where) => assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `overflow ${where} ${width}/${lang}`);
      const zh = lang === 'zh';

      // The nav entry sits between Top Charts and Settings
      await page.goto('http://am.test/');
      assert.deepEqual(await page.locator('.nav-list > .nav-item > [data-nav]').evaluateAll((n) => n.map((a) => a.dataset.nav)).then((list) => list.slice(0, 5)),
        ['home', 'new', 'charts', 'radio', 'settings']);

      // Pasting a station URL on / recognizes it and navigates to the station page
      await page.locator('#input').fill('https://music.apple.com/us/station/charli-xcx-apple-music-live/ra.6834006511');
      assert(await page.locator('#detect').isVisible());
      assert.match(await page.locator('#detect').textContent(), zh ? /电台 · US/ : /Station · US/);

      // Radio without a token: editorial content only, the live shelf, local station links
      await page.goto('http://am.test/radio');
      await page.locator('.ed-live').first().waitFor();
      assert.equal((await page.locator('#title').textContent()).trim(), zh ? '广播' : 'Radio');
      assert.equal(await page.locator('[data-nav="radio"]').getAttribute('aria-current'), 'page');
      assert.equal(await page.locator('.ed-live-badge').first().textContent(), zh ? '直播' : 'LIVE');
      assert.match(await page.locator('.ed-live').first().textContent(), /Live One.*Show 0/);
      assert.equal(await page.locator('.ed-live').first().getAttribute('href'), '/https://music.apple.com/cn/station/Live%20One/ra.300');
      assert.deepEqual(await page.locator('.ed-horizontal').evaluateAll((n) => n.map((a) => a.getAttribute('href'))),
        ['/https://music.apple.com/cn/station/An%20Episode/ra.200', '/https://music.apple.com/cn/station/Pop%20Station/ra.100']);
      assert.equal(seen.token.length, 0, 'no token requests without a token');
      await fits('radio');

      // First station visit asks for the token; a rejected token keeps the dialog open with the reason
      await page.locator('.ed-horizontal').nth(1).click();
      const dialog = page.locator('dialog.lib-dialog');
      await dialog.waitFor();
      await dialog.locator('textarea').fill('bad-token');
      await dialog.locator('.lib-dialog-btn.primary').click();
      await page.waitForFunction(() => /Unauthorized/.test(document.querySelector('dialog.lib-dialog .lib-dialog-message')?.textContent || ''));
      // A whole Cookie header also works
      await dialog.locator('textarea').fill('itspod=1; media-user-token=good-token; other=x');
      await dialog.locator('.lib-dialog-btn.primary').click();
      await page.locator('#tracks .pl-track').nth(1).waitFor();
      assert.equal(cookieToken, 'good-token');
      assert.deepEqual(await page.evaluate(() => [localStorage.getItem('am-hook:station-token'), localStorage.getItem('am-hook:media-user-token')]), ['-token', null]);
      assert.equal((await page.locator('#title').textContent()).trim(), 'Pop Station');
      assert.equal((await page.locator('#eyebrow').textContent()).trim(), zh ? '电台' : 'Station');
      assert.equal(await page.locator('[data-nav="radio"]').getAttribute('aria-current'), 'page');
      await page.locator('#more').click();
      await page.locator('#tracks .pl-track').nth(3).waitFor();
      assert.equal(await page.locator('#tracks .track-rank').nth(3).textContent(), '4');
      const listed = await page.locator('#tracks .track-title').allTextContents();
      await page.locator('#refresh').click();
      await page.waitForFunction((before) => document.querySelectorAll('#tracks .pl-track').length === 2
        && !before.includes(document.querySelector('#tracks .track-title').textContent), listed);
      assert(await page.locator('#alert').isHidden());
      await page.locator('#play-all').click();
      await page.waitForFunction(() => window.AmApp.player.queue && window.AmApp.player.queue.entries.length === 4);
      assert.equal(await page.locator('#tracks .pl-track').count(), 4);
      await fits('tracks');
      await toggleLang(page);
      assert.equal((await page.locator('#eyebrow').textContent()).trim(), zh ? 'Station' : '电台');
      await toggleLang(page);

      // Radio with a token: Your Stations (personal station first, then recently played)
      await page.goto('http://am.test/radio');
      await page.locator('.ed-live').first().waitFor();
      assert.equal(await page.locator('.ed-heading').first().textContent(), zh ? '你的电台' : 'Your Stations');
      assert.deepEqual(await page.locator('.ed-section').first().locator('.shelf-title').allTextContents(), ['My Station', 'An Episode']);

      // An episode: MV layout, the two audio variants (highest first), downloadable as M4A
      await page.goto('http://am.test/https://music.apple.com/cn/station/an-episode/ra.200');
      await page.waitForFunction(() => document.querySelector('#play') && !document.querySelector('#play').disabled);
      assert.equal(await page.locator('#audio-count').textContent(), '2');
      assert(await page.locator('#video-tracks').isHidden());
      assert.match(await page.locator('#audio-trigger').textContent(), /AAC.*256 kbps/);
      assert.match(await page.locator('#selection').textContent(), /AAC 256 kbps/);
      assert(await page.locator('#download').isVisible());
      assert.match(await page.locator('#download').textContent(), /M4A/);
      assert.equal((await page.locator('#kind-badge').textContent()).trim(), zh ? '广播单集' : 'Episode');
      await page.locator('#audio-trigger').click();
      await page.locator('#audios .mv-option').nth(1).click();
      assert.match(await page.locator('#selection').textContent(), /HE-AAC 64 kbps/);
      await fits('episode');

      // Live radio with backup CDN variants deduplicated to 2 audio tracks
      await page.goto('http://am.test/https://music.apple.com/cn/station/live-one/ra.300');
      await page.waitForFunction(() => document.querySelector('#play') && !document.querySelector('#play').disabled);
      assert.equal(await page.locator('#audio-count').textContent(), '2');
      assert(await page.locator('#download').isHidden());
      assert.equal(await page.locator('#schedule-list li').count(), 2);
      assert.equal(await page.locator('#schedule-list li.on-air').count(), 1);
      assert.equal((await page.locator('#artist').textContent()).trim(), 'Apple Music');
      await fits('live');
      if (width === 1440) await page.screenshot({ path: `target/station-ui-live-${lang}.png`, fullPage: true });

      // Live-labeled VOD video replay (Charli xcx shape): treated as Video Replay, downloadable MP4, audio sorted 256 > 96 > 40, WebVTT rebased & deduplicated
      await page.goto('http://am.test/https://music.apple.com/us/station/charli-xcx-apple-music-live/ra.6834006511');
      await page.waitForFunction(() => document.querySelector('#play') && !document.querySelector('#play').disabled);
      assert.equal((await page.locator('#kind-badge').textContent()).trim(), zh ? '视频回放' : 'Video Replay');
      assert(await page.locator('#download').isVisible(), 'replay should be downloadable');
      assert.match(await page.locator('#download').textContent(), /MP4/);
      assert.equal(await page.locator('#audio-count').textContent(), '3');
      assert.match(await page.locator('#audio-trigger').textContent(), /256 kbps/);
      const audioOptions = await page.locator('#audios .mv-option').evaluateAll((els) => els.map((e) => e.textContent));
      assert.match(audioOptions[0], /256 kbps/);
      assert.match(audioOptions[1], /96 kbps/);
      assert.match(audioOptions[2], /40 kbps/);
      assert(await page.locator('#subtitle-group').isVisible());
      assert.equal(await page.locator('#subtitle-count').textContent(), '1');
      await page.locator('#download-subtitle').click();
      await page.locator('#save-subtitle').waitFor({ state: 'visible' });
      const vttText = await page.evaluate(async () => (await fetch(document.getElementById('save-subtitle').href)).text());
      assert.ok(vttText.startsWith('WEBVTT\n\n'), vttText);
      assert.ok(vttText.includes('00:00:13.582 --> 00:00:17.720'), vttText);
      assert.equal((vttText.match(/This feeling\./g) || []).length, 1, 'boundary duplicate cue collapsed');
      await fits('replay');

      // /nogeo/ warning banner
      await page.goto('http://am.test/https://music.apple.com/us/station/blocked/ra.999');
      await page.locator('#warning').waitFor({ state: 'visible' });
      assert.match(await page.locator('#warning').textContent(), /nogeo/);

      // A rejected token on a station page offers to enter it again
      cookieToken = 'expired';
      await page.evaluate(() => localStorage.setItem('am-hook:station-token', 'xpired'));
      await page.goto('http://am.test/https://music.apple.com/cn/station/an-episode/ra.200');
      await dialog.waitFor();
      assert.match(await dialog.locator('.lib-dialog-message').textContent(), /Unauthorized/);
      await dialog.locator('.lib-dialog-btn:not(.primary):not(.danger)').click();
      await page.locator('#token-box').waitFor();
      assert(await page.locator('#play').isDisabled());

      // Settings shows whether a token is set and can clear it
      cookieToken = 'good-token';
      await page.evaluate(() => localStorage.setItem('am-hook:station-token', '-token'));
      await page.goto('http://am.test/settings');
      await page.locator('#user-token-value').waitFor();
      assert.match(await page.locator('#user-token-value').textContent(), /…-token$/);
      await page.locator('#user-token').click();
      await dialog.locator('.lib-dialog-btn.danger').click();
      await page.waitForFunction(() => !localStorage.getItem('am-hook:station-token'));
      assert.equal(cookieToken, null, 'clearing deletes the cookie');
      assert.equal(await page.locator('#user-token-value').textContent(), zh ? '未填写' : 'Not set');

      assert.deepEqual(errors, []);
      await context.close();
    }
    console.log('station UI ok');
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exit(1); });
