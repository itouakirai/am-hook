// Run with: node tests/ui/dialogs_ui.cjs <path-to-playwright-package>
// 离线 Playwright 测试：覆盖重构后的所有二次展开弹窗 / 对话框 / 底部面板（#picker、.dl-dialog、.ac-dialog、
// .rc-dialog、.lib-dialog、.joc-tracker-dialog、.dl-panel），验证明暗主题、中英文、桌面与手机尺寸、
// 无横向溢出、轻点遮罩关闭、Esc 关闭、设置页 popover 宽度约束、连续对话框无重叠、及零自动请求约束，
// 并保存视觉审阅截图到 target/dialogs-review/。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

const BASE = 'http://am.test';
const WRAPPER = 'http://wrapper.test:12340';
const SHOTS = path.join(__dirname, '..', '..', 'target', 'dialogs-review');
const TINY_PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');
const ART_TEMPLATE = 'https://is1-ssl.mzstatic.com/image/thumb/Features/v4/00/00/00/{w}x{h}{c}.{f}';

const STOREFRONTS = {
  data: [
    { id: 'us', attributes: { name: 'United States', defaultLanguageTag: 'en-US', supportedLanguageTags: ['en-US', 'es-MX'] } },
    { id: 'cn', attributes: { name: 'China mainland', defaultLanguageTag: 'zh-Hans-CN', supportedLanguageTags: ['zh-Hans-CN', 'en-GB'] } },
    { id: 'jp', attributes: { name: 'Japan', defaultLanguageTag: 'ja-JP', supportedLanguageTags: ['ja-JP', 'en-US'] } },
    { id: 'gb', attributes: { name: 'United Kingdom', defaultLanguageTag: 'en-GB', supportedLanguageTags: ['en-GB'] } },
    { id: 'de', attributes: { name: 'Germany', defaultLanguageTag: 'de-DE', supportedLanguageTags: ['de-DE', 'en-GB'] } },
    { id: 'fr', attributes: { name: 'France', defaultLanguageTag: 'fr-FR', supportedLanguageTags: ['fr-FR'] } },
    { id: 'hk', attributes: { name: 'Hong Kong', defaultLanguageTag: 'zh-Hant-HK', supportedLanguageTags: ['zh-Hant-HK', 'en-GB'] } },
    { id: 'tw', attributes: { name: 'Taiwan', defaultLanguageTag: 'zh-Hant-TW', supportedLanguageTags: ['zh-Hant-TW', 'en-US'] } },
  ],
};

const artist = { id: '42', type: 'artists', attributes: { name: 'Fixture Artist', url: 'https://music.apple.com/us/artist/fixture-artist/42' } };
const track = (id, name, n, disc = 1, extra = {}) => ({
  id,
  type: extra.type || 'songs',
  attributes: {
    name,
    artistName: 'Fixture Artist',
    albumName: 'Midnight Horizon (Deluxe)',
    durationInMillis: 195000 + n * 12000,
    trackNumber: n,
    discNumber: disc,
    artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
    url: `https://music.apple.com/us/album/midnight-horizon/100?i=${id}`,
    ...(extra.unavailable ? {} : { playParams: { id, kind: extra.type === 'music-videos' ? 'musicVideo' : 'song' } }),
    ...(extra.hls ? { extendedAssetUrls: { enhancedHls: extra.hls } } : {}),
  },
  relationships: { artists: { data: [artist] } },
});

const albumTracks = [
  track('101', 'Opening Lights', 1, 1, { hls: 'https://aod.test/101/master.m3u8' }),
  track('102', 'Silver Skyline', 2, 1, { hls: 'https://aod.test/102/master.m3u8' }),
  track('103', 'Echoes of Rain (Live)', 1, 2, { hls: 'https://aod.test/103/master.m3u8' }),
  track('104', 'Opening Lights (Music Video)', 2, 2, { type: 'music-videos' }),
  track('105', 'Unreleased Bonus', 3, 2, { unavailable: true }),
];

const album = {
  id: '100',
  type: 'albums',
  attributes: {
    name: 'Midnight Horizon (Deluxe)',
    artistName: 'Fixture Artist',
    artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
    editorialVideo: {
      motionDetailSquare: { video: 'https://cdn.test/motion-sq.m3u8' },
      motionDetailTall: { video: 'https://cdn.test/motion-tall.m3u8' },
    },
    url: 'https://music.apple.com/us/album/midnight-horizon/100',
    releaseDate: '2025-09-12',
    trackCount: 5,
    upc: '00602455918284',
    genreNames: ['Pop'],
    playParams: { id: '100', kind: 'album' },
  },
  relationships: {
    artists: { data: [artist] },
    tracks: { data: albumTracks },
  },
};

function regionResponse(cc) {
  if (cc === 'gb' || cc === 'fr') return { data: [] };
  if (cc === 'de') {
    return {
      data: [{
        id: '999',
        type: 'albums',
        attributes: {
          name: 'Midnight Horizon (DE Edition)',
          artistName: 'Fixture Artist',
          artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
          url: 'https://music.apple.com/de/album/midnight-horizon-de/999',
          trackCount: 4,
        },
        relationships: {
          tracks: {
            data: albumTracks.slice(0, 4).map((t, i) => ({
              id: `99${i}`, type: t.type,
              attributes: { name: t.attributes.name, discNumber: t.attributes.discNumber, trackNumber: t.attributes.trackNumber, playParams: { id: `99${i}` } },
            })),
          },
        },
      }],
    };
  }
  if (cc === 'cn') {
    return {
      data: [{
        id: '100',
        type: 'albums',
        attributes: {
          name: 'Midnight Horizon (Deluxe)',
          artistName: 'Fixture Artist',
          artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
          url: 'https://music.apple.com/cn/album/midnight-horizon/100',
          trackCount: 5,
        },
        relationships: {
          tracks: {
            data: albumTracks.slice(0, 2).map((t) => ({
              id: t.id, type: t.type,
              attributes: { name: t.attributes.name, discNumber: t.attributes.discNumber, trackNumber: t.attributes.trackNumber, playParams: { id: t.id } },
            })),
          },
        },
      }],
    };
  }
  return {
    data: [{
      id: '100',
      type: 'albums',
      attributes: {
        name: 'Midnight Horizon (Deluxe)',
        artistName: 'Fixture Artist',
        artwork: { url: ART_TEMPLATE, bgColor: '2a3a5e' },
        url: `https://music.apple.com/${cc}/album/midnight-horizon/100`,
        trackCount: 4,
      },
      relationships: {
        tracks: {
          data: albumTracks.slice(0, 4).map((t) => ({
            id: t.id, type: t.type,
            attributes: { name: t.attributes.name, discNumber: t.attributes.discNumber, trackNumber: t.attributes.trackNumber, playParams: { id: t.id } },
          })),
        },
      },
    }],
  };
}

async function createCtx(browser, { width = 1280, height = 900, colorScheme = 'dark', lang = 'zh' } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme });
  await context.addInitScript((l) => {
    localStorage.setItem('am-hook:lang', l);
    localStorage.setItem('am-hook:station-token', 'a8f3e9');
  }, lang);
  const stats = { regionQueries: 0, alacMasterHits: 0 };
  const cors = { 'access-control-allow-origin': '*', 'access-control-allow-headers': 'authorization, content-type' };
  await context.route('**/*', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.hostname === 'is1-ssl.mzstatic.com') return route.fulfill({ contentType: 'image/png', body: TINY_PNG });
    if (url.origin === WRAPPER) {
      if (req.method() === 'OPTIONS') return route.fulfill({ status: 204, headers: cors });
      return route.fulfill({ headers: cors, json: { code: 0, msg: 'SUCCESS', data: { regions: ['us', 'cn'] } } });
    }
    if (url.hostname === 'aod.test') {
      stats.alacMasterHits++;
      return route.fulfill({ status: 503, body: 'offline fixture' });
    }
    if (url.origin !== BASE) return route.abort();
    if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us', 'cn'] } });
    if (url.pathname === '/amp/v1/storefronts') return route.fulfill({ json: STOREFRONTS });
    if (url.pathname === '/amp/v1/catalog/us/albums/100') return route.fulfill({ json: { data: [album] } });
    const eq = url.pathname.match(/^\/amp\/v1\/catalog\/([a-z]{2})\/albums$/);
    if (eq && url.searchParams.get('filter[equivalents]') === '100') {
      stats.regionQueries++;
      return route.fulfill({ json: regionResponse(eq[1]) });
    }
    if (url.pathname === '/station/token') return route.fulfill({ status: 204, body: '' });
    if (url.pathname === '/station/storefront') return route.fulfill({ status: 401, json: { errors: [{ detail: 'Token expired' }] } });
    if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
    if (url.pathname.startsWith('/lyrics/') || url.pathname.startsWith('/parse/')) return route.fulfill({ status: 404, json: { code: 1, msg: 'offline' } });
    return serveWeb(route, url);
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  return { context, page, errors, stats };
}

async function noOverflow(page, label) {
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1);
  assert.equal(overflow, false, `horizontal overflow in ${label}`);
}

async function assertRcSectionsNotClipped(page, label) {
  const issues = await page.evaluate(() => {
    const out = [];
    for (const sec of document.querySelectorAll('dialog.rc-dialog .rc-section[open]')) {
      const name = sec.className;
      if (sec.scrollHeight > sec.clientHeight + 1) {
        out.push(`${name}: scrollHeight ${sec.scrollHeight} > clientHeight ${sec.clientHeight}`);
      }
      const secRect = sec.getBoundingClientRect();
      const head = sec.querySelector('.rc-section-head');
      if (head) {
        const hr = head.getBoundingClientRect();
        if (hr.top < secRect.top - 1 || hr.bottom > secRect.bottom + 1) {
          out.push(`${name}: head clipped (${hr.top.toFixed(1)}..${hr.bottom.toFixed(1)} vs ${secRect.top.toFixed(1)}..${secRect.bottom.toFixed(1)})`);
        }
      }
      for (const chip of sec.querySelectorAll('.rc-cell')) {
        const cr = chip.getBoundingClientRect();
        if (cr.top < secRect.top - 1 || cr.bottom > secRect.bottom + 1) {
          out.push(`${name}: cell "${chip.textContent}" clipped (${cr.top.toFixed(1)}..${cr.bottom.toFixed(1)} vs ${secRect.top.toFixed(1)}..${secRect.bottom.toFixed(1)})`);
        }
      }
    }
    return out;
  });
  assert.deepEqual(issues, [], `rc-section clipping in ${label}`);
}

async function snap(page, filename) {
  await page.evaluate(async () => {
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const finite = document.getAnimations({ subtree: true }).filter((a) => {
      const timing = a.effect?.getComputedTiming();
      return timing && timing.iterations !== Infinity && a.playState === 'running';
    });
    await Promise.race([
      Promise.allSettled(finite.map((a) => a.finished)),
      new Promise((r) => setTimeout(r, 600)),
    ]);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  });
  await page.screenshot({ path: path.join(SHOTS, filename) });
}

async function openAlbumMore(page) {
  await page.waitForFunction(() => document.querySelector('.detail-extra .detail-circle-btn[aria-haspopup="menu"]')?.disabled === false);
  await page.locator('.detail-extra .detail-circle-btn[aria-haspopup="menu"]').click();
  await page.locator('.menu:not([hidden])').waitFor();
}

(async () => {
  fs.mkdirSync(SHOTS, { recursive: true });
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    // 1. 桌面深色（中文）：全部弹窗交互与截图
    {
      const { context, page, errors, stats } = await createCtx(browser, { width: 1280, height: 900, colorScheme: 'dark', lang: 'zh' });
      await page.goto(BASE + '/https://music.apple.com/us/album/midnight-horizon/100');
      await page.locator('#tracks .track').first().waitFor();
      await page.locator('#nav-status.ok').waitFor();

      // #picker 主地区：展开「更多地区」、搜索、方向键移动、收藏切换
      const sfBtn = page.locator('#nav [data-picker="storefront"]');
      await sfBtn.click();
      const picker = page.locator('#picker:not([hidden])');
      await picker.waitFor();
      assert.ok((await picker.boundingBox()).width <= 360, 'sidebar storefront picker stays compact');
      await picker.locator('.picker-more').click();
      await picker.locator('.picker-search .picker-filter').waitFor();
      await snap(page, 'picker-storefront-dark.png');
      await picker.locator('.picker-option').first().focus();
      await page.keyboard.press('ArrowDown');
      assert.equal(await page.evaluate(() => document.activeElement?.classList.contains('picker-option')), true);
      await picker.locator('.picker-filter').fill('德');
      assert.equal(await picker.locator('.picker-more-list .picker-option').count(), 1);
      await page.keyboard.press('Escape');
      await page.locator('#picker').waitFor({ state: 'hidden' });
      assert.equal(await page.evaluate(() => document.activeElement?.dataset.picker), 'storefront', 'Esc restores focus to picker trigger');

      // #picker 曲库语言：默认徽标使用 neutral .is-default
      await page.locator('#nav [data-picker="ampLang"]').click();
      await picker.waitFor();
      assert.equal(await picker.locator('.picker-badge.is-default').count(), 1, 'default language badge is neutral');
      await page.locator('#picker-scrim').click({ position: { x: 900, y: 200 } });
      await page.locator('#picker').waitFor({ state: 'hidden' });

      // #picker wrapper-lite：本地模式双栏限速/并发、校验提示
      await page.locator('#nav [data-picker="wrapper"]').click();
      await picker.waitFor();
      await picker.locator('.picker-option', { hasText: '本地' }).click();
      await picker.locator('.picker-field-grid').waitFor();
      assert.equal(await picker.locator('.picker-input').count(), 4);
      const gridCols = await picker.locator('.picker-field-grid').evaluate((el) => getComputedStyle(el).gridTemplateColumns.trim().split(/\s+/).length);
      assert.equal(gridCols, 2, 'rate and concurrency use 2-col grid on desktop');
      await picker.locator('.picker-input').nth(0).fill('ftp://bad');
      await picker.locator('.picker-save').click();
      await picker.locator('.picker-result.is-error').waitFor();
      await snap(page, 'picker-wrapper-dark.png');
      await page.keyboard.press('Escape');
      await page.locator('#picker').waitFor({ state: 'hidden' });

      // .dl-dialog：多碟 + MV + 动态封面、点击遮罩轻点关闭
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^下载专辑$/ }).click();
      const dlDialog = page.locator('dialog.dl-dialog:not(.ac-dialog):not(.rc-dialog)[open]');
      await dlDialog.waitFor();
      assert.equal(Math.round((await dlDialog.boundingBox()).width), 560);
      await noOverflow(page, 'dl-dialog dark');
      await snap(page, 'dl-dialog-dark.png');
      await page.mouse.click(20, 20);
      await dlDialog.waitFor({ state: 'detached' });

      // .dl-dialog 启动一次下载，测试下载中心浮层 .dl-panel
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^下载专辑$/ }).click();
      await dlDialog.waitFor();
      await dlDialog.locator('.dl-dialog-start').click();
      await dlDialog.waitFor({ state: 'detached' });
      await page.locator('#downloads:not([hidden])').waitFor();
      await page.locator('.dlc-bar-main').click();
      await page.locator('#downloads-panel:not([hidden])').waitFor();
      await snap(page, 'dl-panel-dark.png');
      await page.keyboard.press('Escape');
      await page.locator('#downloads-panel').waitFor({ state: 'hidden' });

      // .ac-dialog：打开不发请求，展开说明
      await page.locator('.detail-extra .detail-circle-btn:not([aria-haspopup="menu"])').click();
      const acDialog = page.locator('dialog.ac-dialog[open]');
      await acDialog.waitFor();
      assert.equal(stats.alacMasterHits, 0, 'ALAC check must not auto-start on open');
      await acDialog.locator('.ac-help-btn').click();
      await acDialog.locator('.ac-help:not([hidden])').waitFor();
      await noOverflow(page, 'ac-dialog dark');
      await snap(page, 'ac-dialog-dark.png');
      await acDialog.locator('.dlg-close').click();
      await acDialog.waitFor({ state: 'detached' });

      // .rc-dialog：打开不发请求，默认只查主要地区；切到「所有地区」只补查剩下的；每个地区只出现一次；图例可筛选
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^区域检测$/ }).click();
      const rcDialog = page.locator('dialog.rc-dialog[open]');
      const rcDone = page.locator('dialog.rc-dialog[data-state="done"]');
      const rcStart = rcDialog.locator('.dl-dialog-foot button').last();
      await rcDialog.waitFor();
      assert.equal(stats.regionQueries, 0, 'Region check must not auto-start on open');
      assert.equal(await rcDialog.locator('input[value="main"]').isChecked(), true, 'main regions by default');
      assert.match(await rcDialog.locator('.rc-intro').textContent(), /将检测：美国、中国/);
      await snap(page, 'rc-dialog-idle-dark.png');
      await rcStart.click();
      await rcDone.waitFor({ timeout: 15000 });
      const mainQueries = stats.regionQueries;
      assert.ok(mainQueries < 8, 'only the main regions are checked');
      assert.equal(await rcStart.textContent(), '重新检测');
      await rcDialog.locator('.rc-seg-item', { hasText: '所有地区' }).click();
      assert.equal(stats.regionQueries, mainQueries, 'switching the scope requests nothing');
      assert.equal(await rcStart.textContent(), `继续检测（剩 ${8 - mainQueries} 个）`);
      await rcStart.click();
      await page.waitForFunction(() => document.querySelector('dialog.rc-dialog[data-state="done"] .rc-rerun')?.hidden);
      assert.equal(stats.regionQueries, 8, 'regions already checked are not requested again');
      assert.equal(await rcDialog.locator('.rc-summary').textContent(), '8 个地区中有 4 个完整可用');
      for (const kind of ['full', 'edition', 'none']) assert.equal(await rcDialog.locator(`.rc-section.is-${kind}`).count(), 1, kind);
      assert.deepEqual(await rcDialog.locator('.rc-account [data-cc]').evaluateAll((n) => n.map((x) => x.dataset.cc)), ['us', 'cn']);
      assert.match(await rcDialog.locator('.rc-account [data-cc="cn"]').textContent(), /部分 2\/5/);
      const listed = await rcDialog.locator('[data-cc]').evaluateAll((n) => n.map((x) => x.dataset.cc));
      assert.deepEqual([...listed].sort(), ['cn', 'de', 'fr', 'gb', 'hk', 'jp', 'tw', 'us'], 'each region is listed once');
      await rcDialog.locator('.rc-missing summary').first().click();
      await assertRcSectionsNotClipped(page, 'rc-dialog dark');
      await snap(page, 'rc-dialog-dark.png');
      await rcDialog.locator('.rc-pill.is-none').click();
      assert.deepEqual(await rcDialog.locator('[data-cc]').evaluateAll((n) => n.map((x) => x.dataset.cc).sort()), ['fr', 'gb'], 'legend filters the list');
      assert.equal(await page.evaluate(() => document.activeElement?.dataset.focus), 'pill:none', 'focus survives the redraw');
      await rcDialog.locator('.rc-pill.is-none').click();
      assert.equal(await rcDialog.locator('.rc-missing').first().evaluate((d) => d.open), true, 'expanded tracks survive the redraw');
      await rcDialog.locator('.rc-account a[data-cc="cn"]').click();
      await page.locator('dialog.rc-dialog').waitFor({ state: 'detached' });

      // .lib-dialog：新建歌单对话框 + 遮罩轻点关闭
      await page.locator('[data-new-playlist]').click();
      await page.locator('.menu .menu-label', { hasText: /^新建歌单…$/ }).click();
      const libDialog = page.locator('dialog.lib-dialog[open]');
      await libDialog.waitFor();
      await snap(page, 'lib-dialog-dark.png');
      await page.mouse.click(20, 20);
      await libDialog.waitFor({ state: 'detached' });

      // /settings 页触发 #picker：宽度保持 <= 400px（不被 740px 整行撑宽）
      await page.goto(BASE + '/settings');
      await page.locator('#user-token-value').waitFor();
      await page.locator('#region [data-picker="storefront"]').click();
      await picker.waitFor();
      const settingsBox = await picker.boundingBox();
      assert.ok(settingsBox.width <= 400, `settings popover too wide: ${settingsBox.width}`);
      await snap(page, 'picker-settings-dark.png');
      await page.keyboard.press('Escape');
      await page.locator('#picker').waitFor({ state: 'hidden' });

      // media-user-token 对话框连续重试：DOM 中始终只有一个 dialog.lib-dialog
      await page.locator('#user-token').click();
      await libDialog.waitFor();
      await libDialog.locator('textarea').fill('expired-token');
      await libDialog.locator('.lib-dialog-btn.primary').click();
      await page.waitForFunction(() => /Token expired/.test(document.querySelector('dialog.lib-dialog .lib-dialog-message')?.textContent || ''));
      assert.equal(await page.locator('dialog.lib-dialog').count(), 1, 'token retry keeps exactly one dialog in DOM');
      await libDialog.locator('.dlg-close').click();
      await libDialog.waitFor({ state: 'detached' });

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 2. 桌面浅色（英文）：验证浅色对比度与截图
    {
      const { context, page, errors } = await createCtx(browser, { width: 1280, height: 900, colorScheme: 'light', lang: 'en' });
      await page.goto(BASE + '/https://music.apple.com/us/album/midnight-horizon/100');
      await page.locator('#tracks .track').first().waitFor();
      await page.locator('#nav-status.ok').waitFor();

      await page.locator('#nav [data-picker="storefront"]').click();
      await page.locator('#picker:not([hidden])').waitFor();
      await snap(page, 'picker-storefront-light.png');
      await page.keyboard.press('Escape');

      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^Download album$/ }).click();
      await page.locator('dialog.dl-dialog[open]').waitFor();
      await snap(page, 'dl-dialog-light.png');
      await page.keyboard.press('Escape');
      await page.locator('dialog.dl-dialog').waitFor({ state: 'detached' });

      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^Check regions$/ }).click();
      const rcDialog = page.locator('dialog.rc-dialog[open]');
      await rcDialog.waitFor();
      await rcDialog.locator('.rc-seg-item', { hasText: 'All regions' }).click();
      await rcDialog.locator('.dl-dialog-start').click();
      await page.locator('dialog.rc-dialog[data-state="done"]').waitFor({ timeout: 15000 });
      await assertRcSectionsNotClipped(page, 'rc-dialog light');
      await snap(page, 'rc-dialog-light.png');
      await page.keyboard.press('Escape');
      await rcDialog.waitFor({ state: 'detached' });

      await page.goto(BASE + '/settings');
      await page.locator('#user-token').click();
      await page.locator('dialog.lib-dialog[open]').waitFor();
      await snap(page, 'lib-dialog-token-light.png');
      await page.keyboard.press('Escape');

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 3. 空间声场头部跟踪型号选择弹窗
    {
      const { context, page, errors } = await createCtx(browser, { width: 1280, height: 900, colorScheme: 'dark', lang: 'zh' });
      await page.goto(BASE + '/');
      await page.evaluate(async () => {
        Object.defineProperty(navigator, 'serial', { configurable: true, value: {} });
        const { open } = await import('/assets/joc/scene.mjs');
        const player = {
          spatial: { yaw: 0, pitch: 0, roll: 0, x: 0, y: 0, z: 0 },
          onSpatial() { return () => {}; },
          setSpatial() {},
          spatialEngine() { return null; },
          setSceneOpen() {},
        };
        open(player);
      });
      await page.locator('.joc-scene-action').first().click();
      const tracker = page.locator('dialog.joc-tracker-dialog[open]');
      await tracker.waitFor();
      assert.equal(await tracker.locator('.joc-tracker-option').count(), 2);
      assert.equal(await tracker.locator('img').count(), 0);
      await snap(page, 'tracker-dialog-dark.png');
      await page.mouse.click(20, 20);
      await tracker.waitFor({ state: 'detached' });
      assert.equal(await page.locator('.joc-scene').count(), 1, 'light-dismiss closes only tracker dialog');
      assert.deepEqual(errors, []);
      await context.close();
    }

    // 4. 手机视口（390px 深色 & 浅色 + 320px 极窄无溢出）
    for (const [width, scheme, lang, saveShots] of [
      [390, 'dark', 'zh', true],
      [390, 'light', 'en', true],
      [320, 'dark', 'zh', false],
    ]) {
      const { context, page, errors } = await createCtx(browser, { width, height: 844, colorScheme: scheme, lang });
      await page.goto(BASE + '/https://music.apple.com/us/album/midnight-horizon/100');
      await page.locator('#tracks .track').first().waitFor();

      // 底部面板 #picker
      await page.locator('#nav-toggle').click();
      await page.locator('#nav [data-picker="storefront"]').click();
      const picker = page.locator('#picker.is-sheet:not([hidden])');
      await picker.waitFor();
      assert.equal(Math.round((await picker.boundingBox()).width), width, `picker sheet spans ${width}px`);
      await noOverflow(page, `picker ${width}/${scheme}`);
      if (saveShots && scheme === 'dark') await snap(page, 'picker-mobile-dark.png');
      await page.keyboard.press('Escape');
      await page.locator('#picker').waitFor({ state: 'hidden' });
      await page.keyboard.press('Escape');

      // 底部面板 .dl-dialog
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: lang === 'zh' ? /^下载专辑$/ : /^Download album$/ }).click();
      const dlDialog = page.locator('dialog.dl-dialog[open]');
      await dlDialog.waitFor();
      assert.equal(Math.round((await dlDialog.boundingBox()).width), width, `dl-dialog sheet spans ${width}px`);
      await noOverflow(page, `dl-dialog ${width}/${scheme}`);
      if (saveShots && scheme === 'dark') await snap(page, 'dl-dialog-mobile-dark.png');
      await page.keyboard.press('Escape');
      await dlDialog.waitFor({ state: 'detached' });

      // 底部面板 .rc-dialog
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: lang === 'zh' ? /^区域检测$/ : /^Check regions$/ }).click();
      const rcDialog = page.locator('dialog.rc-dialog[open]');
      await rcDialog.waitFor();
      assert.equal(Math.round((await rcDialog.boundingBox()).width), width, `rc-dialog sheet spans ${width}px`);
      await rcDialog.locator('.dl-dialog-start').click();
      await page.locator('dialog.rc-dialog[data-state="done"]').waitFor({ timeout: 15000 });
      await noOverflow(page, `rc-dialog ${width}/${scheme}`);
      await assertRcSectionsNotClipped(page, `rc-dialog ${width}/${scheme}`);
      if (saveShots) await snap(page, `rc-dialog-mobile-${scheme}.png`);
      await page.keyboard.press('Escape');
      await rcDialog.waitFor({ state: 'detached' });

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 5. 区域检测：约 170 个地区，中途被限流 → 保留结果并接着查；大分组折叠、筛选与搜索
    for (const [width, height, scheme] of [[390, 844, 'light'], [1280, 900, 'dark']]) {
      const { context, page, errors } = await createCtx(browser, { width, height, colorScheme: scheme, lang: 'zh' });
      const codes = ('ae ag ai al am ao ar at au az ba bb be bf bg bh bj bm bn bo br bs bt bw by bz ca cd cg ch ci cl cm cn co cr cv cy cz de dk dm do dz ec ee eg es '
        + 'fi fj fm fr ga gb gd ge gh gm gr gt gw gy hk hn hr hu id ie il in iq is it jm jo jp ke kg kh kn kr kw ky kz la lb lc lk lr lt lu lv ly ma md me mg mk ml mm '
        + 'mn mo mr ms mt mu mv mw mx my mz na ne ng ni nl no np nz om pa pe pg ph pk pl pt pw py qa ro rs ru rw sa sb sc se sg si sk sl sn sr st sv sz tc td th tj tm '
        + 'tn to tr tt tw tz ua ug us uy uz vc ve vg vn vu xk ye za zm zw').split(' ');
      const asked = [];
      let limitAt = 60;
      await context.route('**/amp/v1/storefronts', (route) => route.fulfill({ json: { data: codes.map((id) => ({ id, attributes: { name: id.toUpperCase(), defaultLanguageTag: 'en-US', supportedLanguageTags: ['en-US'] } })) } }));
      await context.route(/\/amp\/v1\/catalog\/[a-z]{2}\/albums\?/, (route) => {
        const cc = new URL(route.request().url()).pathname.split('/')[4];
        if (asked.length === limitAt) {
          limitAt = -1;
          return route.fulfill({ status: 429, headers: { 'retry-after': '30' }, json: { errors: [{ detail: 'Apple rate limited this server' }] } });
        }
        asked.push(cc);
        const kind = { by: 'cn', kz: 'cn', uz: 'cn', at: 'de', ch: 'de', al: 'gb', pk: 'gb', st: 'gb', gb: 'us', fr: 'us' }[cc] || cc;
        return route.fulfill({ json: regionResponse(kind) });
      });
      await page.goto(BASE + '/https://music.apple.com/us/album/midnight-horizon/100');
      await page.locator('#tracks .track').first().waitFor();
      await openAlbumMore(page);
      await page.locator('.menu .menu-label', { hasText: /^区域检测$/ }).click();
      const rc = page.locator('dialog.rc-dialog[open]');
      await rc.locator('.rc-seg-item', { hasText: '所有地区' }).click();
      const go = rc.locator('.dl-dialog-foot button').last();
      await go.click();
      await rc.locator('.rc-summary.is-bad').waitFor({ timeout: 20000 });
      assert.match(await rc.locator('.rc-summary').textContent(), new RegExp(`Apple 限制了请求频率，已停止（${codes.length - 60} 个地区未检测），约 30 秒后可继续`));
      await noOverflow(page, `rc limited ${width}`);
      await snap(page, `rc-dialog-limited-${width}.png`);
      await go.click();
      await page.waitForFunction(() => document.querySelector('dialog.rc-dialog[data-state="done"] .rc-rerun')?.hidden, null, { timeout: 30000 });
      assert.deepEqual([...asked].sort(), [...codes].sort(), 'continuing asks each region exactly once');
      assert.equal(await rc.locator('.rc-section.is-full').evaluate((d) => d.open), false, 'the large full group starts collapsed');
      assert.equal(await rc.locator('.rc-section.is-partial').evaluate((d) => d.open), true);
      await noOverflow(page, `rc all ${width}`);
      await snap(page, `rc-dialog-all-${width}.png`);
      await rc.locator('.rc-search').fill('日本');
      assert.deepEqual(await rc.locator('[data-cc]').evaluateAll((n) => n.map((x) => x.dataset.cc)), ['jp']);
      assert.equal(await page.evaluate(() => document.activeElement?.type), 'search', 'typing keeps the focus');
      await rc.locator('.rc-search').fill('');
      await rc.locator('.rc-section.is-full .rc-section-head').click();
      await assertRcSectionsNotClipped(page, `rc all ${width}`);
      await rc.locator('.rc-body').evaluate((n) => { n.scrollTop = 700; });
      await snap(page, `rc-dialog-expanded-${width}.png`);
      assert.deepEqual(errors, []);
      await context.close();
    }

    console.log('Passed dialogs UI: #picker (compact on /settings, search, keyboard, wrapper grid), .dl-dialog, .ac-dialog, .rc-dialog, .lib-dialog (token retry), .joc-tracker-dialog, .dl-panel, dark/light & mobile bottom sheets.');
  } finally {
    await browser.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
