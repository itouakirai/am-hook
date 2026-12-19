// Run with: node tests/ui/lazy_load_ui.cjs <path-to-playwright-package>
// Offline Playwright test verifying Tier 1 on-demand loading:
// cold-opening `/` skips lyrics, download, artwork menu, pickers and station modules;
// each feature loads its JS/CSS only on first use, and category bricks react to station token events.
const assert = require('node:assert/strict');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

const BASE = 'http://am.test';
const ALBUM_PATH = '/https://music.apple.com/us/album/test-album/100';
const TINY_PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');
const ART_TEMPLATE = 'https://is1-ssl.mzstatic.com/image/thumb/Features/v4/00/00/00/{w}x{h}{c}.{f}';

const STOREFRONTS = {
  data: [
    { id: 'us', attributes: { name: 'United States', defaultLanguageTag: 'en-US', supportedLanguageTags: ['en-US'] } },
    { id: 'cn', attributes: { name: 'China mainland', defaultLanguageTag: 'zh-Hans-CN', supportedLanguageTags: ['zh-Hans-CN'] } },
  ],
};

const CATEGORIES = {
  data: [{
    id: 'rec-1',
    attributes: { title: { stringForDisplay: 'Browse Categories' }, display: { kind: 'MusicNamedBrickShelf' } },
    relationships: {
      contents: {
        data: [{
          id: '1001',
          type: 'apple-curators',
          attributes: {
            shortName: 'Pop',
            url: 'https://music.apple.com/us/curator/pop/1001',
            editorialArtwork: { subscriptionHero: { url: ART_TEMPLATE, bgColor: '334455' } },
          },
        }],
      },
    },
  }],
};

const artist = { id: '42', type: 'artists', attributes: { name: 'Fixture Artist', url: 'https://music.apple.com/us/artist/fixture-artist/42' } };
const album = {
  id: '100', type: 'albums',
  attributes: {
    name: 'Test Album', artistName: 'Fixture Artist', artwork: { url: ART_TEMPLATE, bgColor: '334455' },
    url: 'https://music.apple.com/us/album/test-album/100', releaseDate: '2024-05-01', trackCount: 1,
    genreNames: ['Pop'], playParams: { id: '100', kind: 'album' },
  },
  relationships: {
    artists: { data: [artist] },
    tracks: {
      data: [{
        id: '101', type: 'songs',
        attributes: {
          name: 'Alpha Track', artistName: 'Fixture Artist', albumName: 'Test Album', durationInMillis: 180000,
          trackNumber: 1, discNumber: 1, artwork: { url: ART_TEMPLATE, bgColor: '334455' },
          playParams: { id: '101', kind: 'song' }, url: 'https://music.apple.com/us/album/test-album/100?i=101',
        },
        relationships: { artists: { data: [artist] } },
      }],
    },
  },
};

const FORBIDDEN_ON_HOME = [
  '/assets/lyrics/panel.mjs',
  '/assets/lyrics/amll-core.mjs',
  '/assets/lyrics/amll.css',
  '/assets/lyrics/fonts.mjs',
  '/assets/download/downloads.mjs',
  '/assets/download/center.mjs',
  '/assets/download/downloads.css',
  '/assets/download/zip.mjs',
  '/assets/views/artwork-menu.mjs',
  '/assets/pickers.mjs',
  '/assets/station.mjs',
  '/assets/alac-check.mjs',
  '/assets/motion-art.mjs',
];

async function makePage(browser) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await context.addInitScript(() => localStorage.setItem('am-hook:lang', 'en'));
  const assets = [];
  const errors = [];
  await context.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.hostname === 'is1-ssl.mzstatic.com') return route.fulfill({ contentType: 'image/png', body: TINY_PNG });
    if (url.origin !== BASE) return route.abort();
    if (url.pathname.startsWith('/assets/')) assets.push(url.pathname);
    if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us'] } });
    if (url.pathname === '/amp/v1/storefronts') return route.fulfill({ json: STOREFRONTS });
    if (url.pathname === '/amp/v1/recommendations/us') return route.fulfill({ json: CATEGORIES });
    if (url.pathname === '/amp/v1/catalog/us/albums/100') return route.fulfill({ json: { data: [album] } });
    if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
    if (url.pathname.startsWith('/lyrics/') || url.pathname.startsWith('/parse/')) {
      return route.fulfill({ status: 404, json: { code: 1, msg: 'offline' } });
    }
    return serveWeb(route, url);
  });
  const page = await context.newPage();
  page.on('pageerror', (e) => errors.push(e.message));
  return { context, page, assets, errors };
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    // 1–4. 首页冷启动、为你推荐砖块事件联动、设置面板与封面右键菜单按需加载
    {
      const { context, page, assets, errors } = await makePage(browser);
      await page.goto(BASE + '/');
      await page.locator('.brick-for-you').waitFor();
      await page.locator('.brick:not(.brick-for-you) img').first().waitFor();
      await page.waitForTimeout(250);

      for (const file of FORBIDDEN_ON_HOME) {
        assert.ok(!assets.includes(file), `cold home must not load ${file}`);
      }
      assert.equal(await page.evaluate(() => document.documentElement.classList.contains('amll-icons-ready')), false);

      // forYouBrick 响应 am-hook:station-token 自定义事件更新提示
      const hint = page.locator('.brick-for-you .brick-hint');
      const [needsText, readyText] = await page.evaluate(() => [AmI18n.t('forYou.brickNeedsToken'), AmI18n.t('forYou.brickHint')]);
      assert.equal(await hint.textContent(), needsText);
      await page.evaluate(() => {
        localStorage.setItem('am-hook:station-token', 'a1b2c3');
        dispatchEvent(new CustomEvent('am-hook:station-token', { detail: 'a1b2c3' }));
      });
      await page.waitForFunction((expected) => document.querySelector('.brick-for-you .brick-hint')?.textContent === expected, readyText);

      // 点击主地区按钮按需加载 pickers.mjs 并打开；收起后再点一次验证 pickers.mjs 自身监听接管
      const trigger = page.locator('#nav [data-picker="storefront"]');
      await trigger.click();
      await page.locator('#picker:not([hidden])').waitFor();
      assert.ok(assets.includes('/assets/pickers.mjs'), 'pickers.mjs loaded on click');
      await page.locator('#picker-scrim').click({ position: { x: 10, y: 10 } });
      await page.locator('#picker').waitFor({ state: 'hidden' });
      await trigger.click();
      await page.locator('#picker:not([hidden])').waitFor();
      await page.keyboard.press('Escape');
      await page.locator('#picker').waitFor({ state: 'hidden' });

      // 右键 mzstatic 封面：contextmenu 同步 preventDefault，然后按需加载 artwork-menu.mjs 弹出菜单
      const prevented = await page.locator('.brick:not(.brick-for-you) img').first().evaluate((img) => {
        const rect = img.getBoundingClientRect();
        const event = new MouseEvent('contextmenu', {
          bubbles: true, cancelable: true, button: 2,
          clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
        });
        img.dispatchEvent(event);
        return event.defaultPrevented;
      });
      assert.equal(prevented, true, 'contextmenu must be prevented synchronously');
      await page.locator('.menu:not([hidden])').waitFor();
      assert.ok(assets.includes('/assets/views/artwork-menu.mjs'), 'artwork-menu.mjs loaded on right-click');
      await page.keyboard.press('Escape');
      await page.locator('.menu').waitFor({ state: 'hidden' });

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 5. 专辑页冷启动不加载下载链；检测 / 区域 / 下载对话框加载 downloads.css，开始下载挂载下载中心
    {
      const { context, page, assets, errors } = await makePage(browser);
      await page.goto(BASE + ALBUM_PATH);
      await page.locator('#tracks .track').first().waitFor();
      await page.waitForFunction(() => document.querySelector('.detail-extra .detail-circle-btn[aria-haspopup="menu"]')?.disabled === false);
      await page.waitForTimeout(200);

      assert.ok(!assets.includes('/assets/download/downloads.mjs'), 'album cold load skips downloads.mjs');
      assert.ok(!assets.includes('/assets/download/downloads.css'), 'album cold load skips downloads.css');
      assert.ok(!assets.includes('/assets/download/center.mjs'), 'album cold load skips center.mjs');

      // ALAC 检测对话框
      await page.locator('.detail-extra .detail-circle-btn:not([aria-haspopup="menu"])').click();
      await page.locator('.ac-dialog[open]').waitFor();
      assert.ok(assets.includes('/assets/download/downloads.css'), 'ALAC dialog loads downloads.css');
      const acStyle = await page.locator('.ac-dialog').evaluate((el) => ({ radius: getComputedStyle(el).borderRadius, width: Math.round(el.getBoundingClientRect().width) }));
      assert.deepEqual(acStyle, { radius: '16px', width: 720 });
      await page.keyboard.press('Escape');
      await page.locator('.ac-dialog').waitFor({ state: 'detached' });

      // 区域检测对话框
      await page.locator('.detail-extra .detail-circle-btn[aria-haspopup="menu"]').click();
      await page.locator('.menu .menu-label', { hasText: /^Check regions$/ }).click();
      await page.locator('.rc-dialog[open]').waitFor();
      const rcWidth = await page.locator('.rc-dialog').evaluate((el) => Math.round(el.getBoundingClientRect().width));
      assert.equal(rcWidth, 640);
      await page.keyboard.press('Escape');
      await page.locator('.rc-dialog').waitFor({ state: 'detached' });

      // 下载对话框 → 点击开始 → 自动加载并挂载 #downloads
      await page.locator('.detail-extra .detail-circle-btn[aria-haspopup="menu"]').click();
      await page.locator('.menu .menu-label', { hasText: /^Download album$/ }).click();
      await page.locator('.dl-dialog[open]').waitFor();
      const dlWidth = await page.locator('.dl-dialog').evaluate((el) => Math.round(el.getBoundingClientRect().width));
      assert.equal(dlWidth, 560);
      await page.locator('.dl-dialog-start').click();
      await page.locator('#downloads:not([hidden])').waitFor();
      assert.ok(assets.includes('/assets/download/downloads.mjs'), 'download start loads downloads.mjs');
      assert.ok(assets.includes('/assets/download/center.mjs'), 'download start loads center.mjs');

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 6. 播放触发歌词面板与 amll.css 按需加载，并切换 html.amll-icons-ready
    {
      const { context, page, assets, errors } = await makePage(browser);
      await page.goto(BASE + '/');
      await page.locator('.brick-for-you').waitFor();
      assert.ok(!assets.includes('/assets/lyrics/panel.mjs'));
      assert.ok(!assets.includes('/assets/lyrics/amll.css'));

      await page.evaluate(() => {
        window.fakeTransport = { currentTime: 0, paused: true, play() { this.paused = false; return Promise.resolve(); }, pause() { this.paused = true; } };
        const { player } = window.AmApp;
        player.current = { id: 'fake', track: '101', country: 'us', mode: 'mse', title: 'Alpha Track', codecs: 'mp4a.40.2', badge: 'lossy', label: 'AAC · 256 kbps' };
        player.transport = () => window.fakeTransport;
        player.emit();
        const bar = document.getElementById('player');
        bar.hidden = false;
        document.body.classList.add('has-player');
        player.renderMode();
      });
      await page.waitForFunction(() => document.documentElement.classList.contains('amll-icons-ready'));
      await page.locator('.player-lyrics:not([hidden])').waitFor();
      assert.ok(assets.includes('/assets/lyrics/panel.mjs'), 'lyrics panel loaded on playback');
      assert.ok(assets.includes('/assets/lyrics/amll.css'), 'amll.css loaded on playback');

      await page.locator('.player-track').click();
      await page.locator('#lyrics-overlay:not([hidden])').waitFor();
      await page.keyboard.press('Escape');
      await page.locator('#lyrics-overlay').waitFor({ state: 'hidden' });

      assert.deepEqual(errors, []);
      await context.close();
    }

    console.log('lazy load UI ok (home, token event, pickers, artwork menu, dialogs, download center, lyrics)');
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
