// Run with: node tests/ui/cli_command_ui.cjs <path-to-playwright-package>
// 离线 Playwright 测试：验证歌曲页音质行「更多 → 复制为 n-m3u8dl-re 命令」按需加载、真实 hook.wasm
// hook_key_bytes 提取密钥、终端/样式/排版/清理/文件名交互、密钥详情折叠区、复制反馈、Atmos 封装分支、
// 明暗主题与桌面/手机布局无溢出、Esc 与遮罩关闭，并输出截图到 target/cli-dialog-review/。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

const BASE = 'http://am.test';
const SONG_PATH = '/https://music.apple.com/us/song/cruel-summer/1001';
const SHOTS = path.join(__dirname, '..', '..', 'target', 'cli-dialog-review');
const TINY_PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');
const ART_TEMPLATE = 'https://is1-ssl.mzstatic.com/image/thumb/Features/v4/00/00/00/{w}x{h}{c}.{f}';
const TRACK_KEY_HEX = 'eb9699f61e836c94f4e58189e6534afa';
const TRACK_IV_HEX = '56a7d3bab99d84e37acac8f5bed24d7e';
const PREFETCH_KEY_HEX = '32b8ade1769e26b1ffb8986352793fc6';

const STOREFRONTS = {
  data: [
    { id: 'us', attributes: { name: 'United States', defaultLanguageTag: 'en-US', supportedLanguageTags: ['en-US'] } },
    { id: 'cn', attributes: { name: 'China mainland', defaultLanguageTag: 'zh-Hans-CN', supportedLanguageTags: ['zh-Hans-CN'] } },
  ],
};

const artist = { id: '42', type: 'artists', attributes: { name: 'Taylor Swift', url: 'https://music.apple.com/us/artist/taylor-swift/42' } };
const song = {
  id: '1001',
  type: 'songs',
  attributes: {
    name: 'Cruel Summer',
    artistName: 'Taylor Swift',
    albumName: 'Lover',
    durationInMillis: 178425,
    trackNumber: 2,
    discNumber: 1,
    releaseDate: '2019-08-23',
    genreNames: ['Pop'],
    audioTraits: ['lossless', 'atmos'],
    artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
    url: 'https://music.apple.com/us/album/lover/100?i=1001',
    playParams: { id: '1001', kind: 'song' },
  },
  relationships: { artists: { data: [artist] } },
};

const MASTER_M3U8 = [
  '#EXTM3U',
  '#EXT-X-VERSION:7',
  '#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-alac-stereo-96000-24",NAME="songEnhanced",CHANNELS="2",SAMPLE-RATE=96000,BIT-DEPTH=24',
  '#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-atmos-2768",NAME="songEnhanced",CHANNELS="16/JOC"',
  '#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=3200000,BANDWIDTH=3500000,CODECS="alac",AUDIO="audio-alac-stereo-96000-24"',
  'P1001_A1001_alac.m3u8',
  '#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=768000,BANDWIDTH=772000,CODECS="ec-3",AUDIO="audio-atmos-2768"',
  'P1001_A1001_atmos.m3u8',
].join('\n');

function mediaM3u8(file) {
  return [
    '#EXTM3U',
    '#EXT-X-TARGETDURATION:15',
    '#EXT-X-VERSION:7',
    '#EXT-X-PLAYLIST-TYPE:VOD',
    '#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://itunes.apple.com/P000000000/s1/e1",KEYFORMAT="com.apple.streamingkeydelivery"',
    `#EXT-X-MAP:URI="${file}",BYTERANGE="1020@0"`,
    '#EXTINF:14.95,',
    '#EXT-X-BYTERANGE:1000@1020',
    file,
    '#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://itunes.apple.com/p1001/c6",KEYFORMAT="com.apple.streamingkeydelivery"',
    '#EXTINF:14.95,',
    '#EXT-X-BYTERANGE:1000@2020',
    file,
    '#EXTINF:14.95,',
    '#EXT-X-BYTERANGE:1000@3020',
    file,
    '#EXT-X-ENDLIST',
  ].join('\n');
}

const COMPACT_KEY = {
  arch: 'aes128cbc',
  key: Buffer.from(TRACK_KEY_HEX, 'hex').toString('base64').replace(/=+$/, ''),
  iv: Buffer.from(TRACK_IV_HEX, 'hex').toString('base64').replace(/=+$/, ''),
};

async function openContext(browser, { viewport, colorScheme = 'dark', lang = 'zh' }) {
  const context = await browser.newContext({ viewport, colorScheme });
  await context.addInitScript((l) => {
    localStorage.setItem('am-hook:lang', l);
    localStorage.setItem('am-hook:storefront', 'us');
    window.__copied = [];
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: async (text) => { window.__copied.push(text); } },
    });
    const origExec = document.execCommand.bind(document);
    document.execCommand = (cmd, ...args) => {
      if (cmd === 'copy' && document.activeElement && typeof document.activeElement.value === 'string') {
        window.__copied.push(document.activeElement.value);
        return true;
      }
      return origExec(cmd, ...args);
    };
  }, lang);
  const assets = [];
  const errors = [];
  await context.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.hostname === 'is1-ssl.mzstatic.com') return route.fulfill({ contentType: 'image/png', body: TINY_PNG });
    if (url.origin === 'https://aod.test') {
      if (url.pathname === '/1001/master.m3u8') return route.fulfill({ contentType: 'application/vnd.apple.mpegurl', body: MASTER_M3U8 });
      if (url.pathname === '/1001/P1001_A1001_alac.m3u8') return route.fulfill({ contentType: 'application/vnd.apple.mpegurl', body: mediaM3u8('P1001_A1001_alac_m.mp4') });
      if (url.pathname === '/1001/P1001_A1001_atmos.m3u8') return route.fulfill({ contentType: 'application/vnd.apple.mpegurl', body: mediaM3u8('P1001_A1001_atmos_m.mp4') });
      return route.fulfill({ status: 404, body: '' });
    }
    if (url.origin !== BASE) return route.abort();
    if (url.pathname.startsWith('/assets/')) assets.push(url.pathname);
    if (url.pathname === '/assets/host.js') {
      return route.fulfill({ contentType: 'text/javascript', body: 'window.AM_HOOK_HOST = { serverWrapper: true };\n' });
    }
    if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us'] } });
    if (url.pathname === '/amp/v1/storefronts') return route.fulfill({ json: STOREFRONTS });
    if (url.pathname === '/amp/v1/catalog/us/songs/1001') return route.fulfill({ json: { data: [song] } });
    if (url.pathname === '/parse/song/1001') return route.fulfill({ json: { code: 0, data: { masterUrl: 'https://aod.test/1001/master.m3u8' } } });
    if (url.pathname === '/key') return route.fulfill({ json: COMPACT_KEY });
    if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
    return serveWeb(route, url);
  });
  const page = await context.newPage();
  page.on('pageerror', (e) => errors.push(e.message));
  return { context, page, assets, errors };
}

async function assertNoOverflow(page, label) {
  const info = await page.evaluate(() => {
    const dlg = document.querySelector('dialog.cmd-dialog');
    const body = dlg.querySelector('.cmd-body');
    return {
      pageOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1,
      dlgOverflow: dlg.scrollWidth > dlg.clientWidth + 1,
      bodyOverflow: body.scrollWidth > body.clientWidth + 1,
    };
  });
  assert.equal(info.pageOverflow, false, `${label}: page horizontal overflow`);
  assert.equal(info.dlgOverflow, false, `${label}: dialog horizontal overflow`);
  assert.equal(info.bodyOverflow, false, `${label}: dialog body horizontal overflow`);
}

(async () => {
  fs.mkdirSync(SHOTS, { recursive: true });
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    // 1. Desktop dark (Chinese): lazy loading, real hook.wasm key extraction, controls, details, copy, Atmos, dismiss
    {
      const { context, page, assets, errors } = await openContext(browser, {
        viewport: { width: 1280, height: 900 },
        colorScheme: 'dark',
        lang: 'zh',
      });
      await page.goto(BASE + SONG_PATH);
      await page.locator('.variant').first().waitFor();
      await page.waitForTimeout(200);

      // 按需加载：打开歌曲页时不加载对话框模块与命令生成器
      assert.ok(!assets.includes('/assets/views/cli-command-dialog.mjs'), 'must lazy-load cli-command-dialog.mjs');
      assert.ok(!assets.includes('/assets/download/cli-command.mjs'), 'must lazy-load cli-command.mjs');

      // 打开 ALAC 行的「更多」菜单 -> 下载命令
      await page.locator('.variant').first().locator('.variant-more').click();
      await page.locator('[role="menuitem"]', { hasText: '复制为 n-m3u8dl-re 命令' }).click();
      const dlg = page.locator('dialog.cmd-dialog[open]');
      await dlg.waitFor();
      const snippet = dlg.locator('#cmd-snippet');
      await snippet.waitFor();
      await page.waitForFunction(() => {
        const el = document.querySelector('#cmd-snippet');
        return el && el.textContent.includes('32b8ade1769e26b1ffb8986352793fc6');
      });

      const initialCmd = await snippet.textContent();
      assert.ok(initialCmd.includes(PREFETCH_KEY_HEX), 'contains prefetch key');
      assert.ok(initialCmd.includes(TRACK_KEY_HEX), 'contains hook.wasm extracted track key');
      assert.ok(assets.includes('/assets/views/cli-command-dialog.mjs'), 'loaded dialog module');
      assert.ok(assets.includes('/assets/download/cli-command.mjs'), 'loaded command module');
      await assertNoOverflow(page, 'desktop-dark-collapsed');

      // 展开「密钥与分片详情」并截图
      await dlg.locator('.cmd-details-head').click();
      const detailsText = await dlg.locator('.cmd-kv').textContent();
      assert.ok(detailsText.includes(TRACK_KEY_HEX), 'details show track key');
      assert.ok(detailsText.includes(PREFETCH_KEY_HEX), 'details show prefetch key');
      assert.ok(detailsText.includes(TRACK_IV_HEX), 'details show track IV');
      assert.ok(detailsText.includes('P1001_A1001_alac.m3u8'), 'details show media m3u8 URL');
      await assertNoOverflow(page, 'desktop-dark-expanded');
      await page.waitForTimeout(320);
      await page.screenshot({ path: path.join(SHOTS, 'desktop-dark.png') });

      // 切换终端、样式、排版、清理开关、文件名
      await dlg.locator('input[name="cmd-shell"][value="bash"]').click({ force: true });
      assert.ok((await snippet.textContent()).includes(' && \\\n'), 'bash multi-line continuation');

      await dlg.locator('input[name="cmd-mode"][value="re-ffmpeg"]').click({ force: true });
      assert.ok((await snippet.textContent()).includes('ffmpeg -y -f concat'), 're-ffmpeg uses ffmpeg concat');

      await dlg.locator('input[name="cmd-layout"][value="single"]').click({ force: true });
      assert.ok(!(await snippet.textContent()).includes('\n'), 'single-line has no newlines');

      await dlg.locator('.cmd-check input[type="checkbox"]').uncheck();
      assert.ok(!(await snippet.textContent()).includes('rm -f'), 'cleanup off omits rm -f');

      await dlg.locator('#cmd-filename').fill('Taylor Swift - Cruel Summer (Custom)');
      assert.ok((await snippet.textContent()).includes('Taylor Swift - Cruel Summer (Custom).m4a'), 'custom filename applied');

      // CMD 终端
      await dlg.locator('input[name="cmd-shell"][value="cmd"]').click({ force: true });
      assert.ok((await snippet.textContent()).includes('echo file '), 'cmd concat list syntax');

      // 点击复制按钮并校验反馈与不禁用状态
      const copyBtn = dlg.locator('.cmd-copy-btn');
      await copyBtn.click();
      await page.waitForFunction(() => document.querySelector('.cmd-copy-btn')?.hasAttribute('data-copied') && document.querySelector('.cmd-status')?.textContent.includes('已复制'));
      assert.equal(await copyBtn.isDisabled(), false, 'copy button stays enabled');
      assert.ok((await dlg.locator('.cmd-status').textContent()).includes('已复制'), 'live region announces copied');
      const copied = await page.evaluate(() => window.__copied[window.__copied.length - 1]);
      assert.equal(copied, await snippet.textContent(), 'clipboard matches snippet');

      // Esc 关闭
      await page.keyboard.press('Escape');
      await dlg.waitFor({ state: 'detached' });

      // Dolby Atmos 行：验证 re-merge 经 .mp4 中转改名、re-ffmpeg 直写 -f mp4 .m4a
      await page.locator('.variant').nth(1).locator('.variant-more').click();
      await page.locator('[role="menuitem"]', { hasText: '复制为 n-m3u8dl-re 命令' }).click();
      await dlg.waitFor();
      await dlg.locator('input[name="cmd-shell"][value="pwsh"]').click({ force: true });
      await dlg.locator('input[name="cmd-mode"][value="re-merge"]').click({ force: true });
      await dlg.locator('input[name="cmd-layout"][value="multi"]').click({ force: true });
      await page.waitForFunction(() => {
        const el = document.querySelector('#cmd-snippet');
        return el && el.textContent.includes('Move-Item -Force');
      });
      assert.ok((await snippet.textContent()).includes('.mp4'), 'Atmos re-merge uses .mp4 intermediate');
      await dlg.locator('input[name="cmd-mode"][value="re-ffmpeg"]').click({ force: true });
      assert.ok((await snippet.textContent()).includes('-f mp4 '), 'Atmos re-ffmpeg uses -f mp4');
      assert.ok(!(await snippet.textContent()).includes('Move-Item'), 'Atmos re-ffmpeg skips rename');

      // 点击对话框外部遮罩关闭
      const box = await dlg.boundingBox();
      await page.mouse.click(Math.max(4, box.x - 20), Math.max(4, box.y - 20));
      await dlg.waitFor({ state: 'detached' });

      assert.deepEqual(errors, [], `desktop-dark page errors: ${errors.join('; ')}`);
      await context.close();
    }

    // 2. Desktop light (English) screenshot
    {
      const { context, page, errors } = await openContext(browser, {
        viewport: { width: 1280, height: 900 },
        colorScheme: 'light',
        lang: 'en',
      });
      await page.goto(BASE + SONG_PATH);
      await page.locator('.variant').first().waitFor();
      await page.locator('.variant').first().locator('.variant-more').click();
      await page.locator('[role="menuitem"]', { hasText: 'Copy as n-m3u8dl-re command' }).click();
      const dlg = page.locator('dialog.cmd-dialog[open]');
      await dlg.waitFor();
      await page.waitForFunction(() => document.querySelector('#cmd-snippet')?.textContent.includes('32b8ade1769e26b1ffb8986352793fc6'));
      await assertNoOverflow(page, 'desktop-light');
      await page.waitForTimeout(320);
      await page.screenshot({ path: path.join(SHOTS, 'desktop-light.png') });
      assert.deepEqual(errors, [], `desktop-light page errors: ${errors.join('; ')}`);
      await context.close();
    }

    // 3. Mobile dark (390x844, Chinese) bottom sheet screenshot
    {
      const { context, page, errors } = await openContext(browser, {
        viewport: { width: 390, height: 844 },
        colorScheme: 'dark',
        lang: 'zh',
      });
      await page.goto(BASE + SONG_PATH);
      await page.locator('.variant').first().waitFor();
      await page.locator('.variant').first().locator('.variant-more').click();
      await page.locator('[role="menuitem"]', { hasText: '复制为 n-m3u8dl-re 命令' }).click();
      const dlg = page.locator('dialog.cmd-dialog[open]');
      await dlg.waitFor();
      await page.waitForFunction(() => document.querySelector('#cmd-snippet')?.textContent.includes('32b8ade1769e26b1ffb8986352793fc6'));
      await assertNoOverflow(page, 'mobile-dark');
      await page.waitForTimeout(350);
      const mobileBox = await dlg.boundingBox();
      assert.ok(mobileBox && mobileBox.y + mobileBox.height <= 845, `mobile bottom sheet fits viewport: ${JSON.stringify(mobileBox)}`);
      await page.screenshot({ path: path.join(SHOTS, 'mobile-dark.png') });
      assert.deepEqual(errors, [], `mobile-dark page errors: ${errors.join('; ')}`);
      await context.close();
    }

    console.log('cli_command_ui passed');
  } finally {
    await browser.close();
  }
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
