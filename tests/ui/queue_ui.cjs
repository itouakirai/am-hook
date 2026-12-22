// Run with: node tests/ui/queue_ui.cjs <path-to-playwright-package>
// 待播清单重构与「插播 / 最后播放」（web/player/queue.js、player.js、views/actions.mjs、app.css）：
// 使用本地 fixture 与 Chrome 离线运行，不依赖 wrapper-lite 或 Apple CDN。
// 覆盖：桌面右侧玻璃抽屉（非模态、播放条避让、AutoMix 双圆重叠图标）、插播 LIFO / 最后播放 FIFO、
// 专辑头部菜单批量插播 / 最后播放、历史记录切换、行内「…」菜单、Alt+↑/↓ 排序、拖动排序、Delete 移除、清除、
// 以及手机宽度底部抽屉（遮罩关闭、随机/重复移入工具栏、无横向溢出）。
const assert = require('node:assert/strict');
const { chromium } = require(process.argv[2] || 'playwright');

const { serveWeb } = require('../support/web.cjs');
const BASE = 'http://am.test';
const ALBUM_PATH = '/https://music.apple.com/us/album/test-album/100';
const TINY_PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');
const art = (id) => ({ url: `https://img.test/${id}/{w}x{h}bb.jpg`, bgColor: '334455' });
const artist = { id: '42', type: 'artists', attributes: { name: 'Fixture Artist', url: 'https://music.apple.com/us/artist/fixture-artist/42' } };

function song(id, name, n) {
  return {
    id, type: 'songs',
    attributes: {
      name, artistName: 'Fixture Artist', albumName: 'Test Album', durationInMillis: 180000 + n * 1000, trackNumber: n, discNumber: 1,
      artwork: art('100'), playParams: { id, kind: 'song' }, url: `https://music.apple.com/us/album/test-album/100?i=${id}`,
    },
    relationships: { artists: { data: [artist] } },
  };
}

const album = {
  id: '100', type: 'albums',
  attributes: {
    name: 'Test Album', artistName: 'Fixture Artist', artwork: art('100'), url: 'https://music.apple.com/us/album/test-album/100',
    releaseDate: '2024-05-01', trackCount: 5, genreNames: ['Pop'], playParams: { id: '100', kind: 'album' },
  },
  relationships: {
    artists: { data: [artist] },
    tracks: {
      data: [
        song('101', 'Alpha Track', 1),
        song('102', 'Beta Track', 2),
        song('103', 'Gamma Track', 3),
        song('104', 'Delta Track', 4),
        song('105', 'Epsilon Track', 5),
      ],
    },
  },
};

const upcomingNames = (page) => page.locator('#queue-panel .queue-list .queue-name').allTextContents();

async function openContextForTrack(page, index) {
  const row = page.locator('#tracks .track').nth(index);
  await row.hover();
  await row.locator('.track-more').click();
  await page.locator('.menu:not([hidden])').waitFor();
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    // ---------- 桌面（1440×900）：右侧玻璃抽屉、插播 / 最后播放、历史记录、排序与移除 ----------
    const desktopCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await desktopCtx.addInitScript(() => {
      localStorage.setItem('am-hook:lang', 'en');
      localStorage.setItem('am-hook:shuffle', '0');
    });
    await desktopCtx.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === 'https://img.test') return route.fulfill({ contentType: 'image/png', body: TINY_PNG });
      if (url.origin !== BASE) return route.fulfill({ status: 404, body: '' });
      if (url.pathname === '/amp/v1/catalog/us/albums/100') return route.fulfill({ json: { data: [album] } });
      if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
      if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us'] } });
      if (url.pathname.startsWith('/lyrics/') || url.pathname.startsWith('/parse/')) return route.fulfill({ status: 404, json: { code: 1, msg: 'offline' } });
      return serveWeb(route, url);
    });
    const page = await desktopCtx.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const menuItem = (text) => page.locator('.menu .menu-label').filter({ hasText: new RegExp(`^${text}$`) });
    const toastMatches = async (re) => {
      await page.waitForFunction((src) => new RegExp(src).test(document.getElementById('toast').textContent), re.source);
    };

    await page.goto(BASE + ALBUM_PATH);
    await page.locator('#tracks .track').first().waitFor();

    // 离线环境跳过真实音频解码：让 playAt 更新 current 与播放条
    await page.evaluate(() => {
      const p = window.AmApp.player;
      p.playAt = async (pos) => {
        if (!p.queue || !p.queue.entries[pos]) return;
        p.queue.pos = pos;
        const e = p.queue.entries[pos];
        p.current = {
          id: `${e.track}:test`, track: e.track, country: e.country, title: e.name,
          artist: e.artist, artists: e.artists, album: e.album, href: e.href, albumHref: e.albumHref,
          artwork: e.artwork, mode: 'mse', duration: (e.duration || 180000) / 1000,
        };
        p.show();
        p.renderTrackText();
        p.renderArtwork(p.current);
        p.renderModes();
        p.emit();
      };
    });

    // 开始播放专辑第一首，打开右侧待播清单抽屉
    await page.locator('#play-all').click();
    await page.waitForFunction(() => window.AmApp.player.current && window.AmApp.player.current.track === '101');
    await page.locator('#player .player-queue').click();
    await page.locator('#queue-panel:not([hidden])').waitFor();
    await page.waitForFunction(() => document.body.classList.contains('queue-drawer-open'));

    // AutoMix 图标应为两个部分重叠的圆，不包含无穷符号 <path>
    const automixIcon = await page.evaluate(() => {
      const svg = document.querySelector('#queue-panel .queue-automix svg');
      return { circles: svg.querySelectorAll('circle').length, paths: svg.querySelectorAll('path').length };
    });
    assert.deepEqual(automixIcon, { circles: 2, paths: 0 }, 'AutoMix icon uses two overlapping circles');

    // 桌面抽屉贴右侧，播放条避让且不与抽屉重叠
    // 等滑入与避让动画结束（机器忙时会超过标称时长）；超时由下面的断言报告实际位置
    await page.waitForFunction(() => {
      const panel = document.querySelector('#queue-panel').getBoundingClientRect();
      const player = document.querySelector('#player').getBoundingClientRect();
      return Math.abs(panel.right - document.documentElement.clientWidth) <= 1 && player.right <= panel.left + 1;
    }, null, { timeout: 5000 }).catch(() => {});
    const panelBox = await page.locator('#queue-panel').boundingBox();
    const playerBox = await page.locator('#player').boundingBox();
    assert(panelBox.x + panelBox.width >= 1439 && panelBox.width >= 338, `drawer docked right: ${JSON.stringify(panelBox)}`);
    assert(playerBox.x + playerBox.width <= panelBox.x + 1, `player clears drawer: ${JSON.stringify({ playerBox, panelBox })}`);
    assert(await page.locator('#queue-scrim').isHidden(), 'no scrim on desktop drawer');
    assert.deepEqual(await upcomingNames(page), ['Beta Track', 'Gamma Track', 'Delta Track', 'Epsilon Track']);

    // 非模态验证：点击页面空白处抽屉保持打开
    await page.locator('#title').click();
    assert(await page.locator('#queue-panel').isVisible(), 'desktop drawer stays open on outside click');

    // 插播 (Play Next)：LIFO 插在当前曲目之后
    await openContextForTrack(page, 3); // Delta Track
    await menuItem('Play Next').click();
    await toastMatches(/Playing “Delta Track” next/);
    await openContextForTrack(page, 4); // Epsilon Track
    await menuItem('Play Next').click();
    await toastMatches(/Playing “Epsilon Track” next/);

    // 最后播放 (Play Last)：FIFO 追加到队尾
    await openContextForTrack(page, 1); // Beta Track
    await menuItem('Play Last').click();
    await toastMatches(/Playing “Beta Track” last/);
    assert.deepEqual(await upcomingNames(page), ['Epsilon Track', 'Delta Track', 'Beta Track', 'Gamma Track', 'Delta Track', 'Epsilon Track', 'Beta Track']);

    // 专辑头部「…」菜单包含 Play Next / Play Last，且头部可见按钮仍为 4 个
    assert.equal(await page.locator('.detail-actions button:not([hidden])').count(), 4);
    await page.waitForFunction(() => document.querySelector('.detail-extra .detail-circle-btn[aria-haspopup="menu"]')?.disabled === false);
    await page.locator('.detail-extra .detail-circle-btn[aria-haspopup="menu"]').click();
    await page.locator('.menu:not([hidden])').waitFor();
    assert.equal(await menuItem('Play Next').count(), 1);
    assert.equal(await menuItem('Play Last').count(), 1);
    await page.keyboard.press('Escape');

    // 行内「…」菜单：包含 Play Now / Play Next / Play Last / Remove
    const firstRow = page.locator('#queue-panel .queue-item').first();
    await firstRow.hover();
    await firstRow.locator('.queue-more').click();
    await page.locator('.menu:not([hidden])').waitFor();
    assert.equal(await menuItem('Play Now').count(), 1);
    assert.equal(await menuItem('Play Next').count(), 1);
    assert.equal(await menuItem('Play Last').count(), 1);
    // 点菜单内 Play Last 把这首也加到最后
    await menuItem('Play Last').click();
    await toastMatches(/Playing “Epsilon Track” last/);
    assert.equal(await page.locator('#queue-panel .queue-item').count(), 8);

    // 截图：桌面抽屉打开状态
    await page.waitForTimeout(250);
    await page.screenshot({ path: 'target/ui-queue-desktop.png' });

    // 键盘排序 Alt+ArrowDown / Alt+ArrowUp
    await firstRow.focus();
    await page.keyboard.press('Alt+ArrowDown');
    assert.deepEqual((await upcomingNames(page)).slice(0, 3), ['Delta Track', 'Epsilon Track', 'Beta Track']);
    await page.keyboard.press('Alt+ArrowUp');
    assert.deepEqual((await upcomingNames(page)).slice(0, 3), ['Epsilon Track', 'Delta Track', 'Beta Track']);
    await page.waitForTimeout(300); // 等 FLIP 动画结束后再测拖动坐标

    // 鼠标拖动排序：把第 1 行拖到第 2 行下方
    const b0 = await page.locator('#queue-panel .queue-item').nth(0).boundingBox();
    const b1 = await page.locator('#queue-panel .queue-item').nth(1).boundingBox();
    await page.mouse.move(b0.x + b0.width / 2, b0.y + b0.height / 2);
    await page.mouse.down();
    await page.mouse.move(b0.x + b0.width / 2, b1.y + b1.height - 4, { steps: 8 });
    await page.waitForFunction(() => document.querySelector('#queue-panel .queue-list')?.dataset.drop === '1');
    await page.mouse.up();
    await page.waitForTimeout(300);
    assert.deepEqual((await upcomingNames(page)).slice(0, 3), ['Delta Track', 'Epsilon Track', 'Beta Track']);

    // Delete 移除第 1 行
    await page.locator('#queue-panel .queue-item').nth(0).focus();
    await page.keyboard.press('Delete');
    assert.deepEqual((await upcomingNames(page)).slice(0, 2), ['Epsilon Track', 'Beta Track']);

    // 切换到历史记录（先推进一首）
    await page.evaluate(() => window.AmApp.player.playAt(1));
    await page.locator('#queue-panel .queue-tab[data-tab="history"]').click();
    assert.deepEqual(await upcomingNames(page), ['Alpha Track'], 'history shows previously played track');
    assert(await page.locator('#queue-panel .queue-clear').isHidden(), 'clear button hidden on history tab');

    // 切回待播清单并清空
    await page.locator('#queue-panel .queue-tab[data-tab="upcoming"]').click();
    await page.locator('#queue-panel .queue-clear').click();
    assert.equal(await page.locator('#queue-panel .queue-item').count(), 0);
    assert(await page.locator('#queue-panel .queue-empty').isVisible());

    assert.deepEqual(errors, []);
    await desktopCtx.close();

    // ---------- 手机（390×844）：底部抽屉、遮罩关闭、随机/重复移入工具栏、无横向溢出 ----------
    const mobileCtx = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
    await mobileCtx.addInitScript(() => {
      localStorage.setItem('am-hook:lang', 'en');
      localStorage.setItem('am-hook:shuffle', '0');
    });
    await mobileCtx.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === 'https://img.test') return route.fulfill({ contentType: 'image/png', body: TINY_PNG });
      if (url.origin !== BASE) return route.fulfill({ status: 404, body: '' });
      if (url.pathname === '/amp/v1/catalog/us/albums/100') return route.fulfill({ json: { data: [album] } });
      if (url.pathname.startsWith('/amp/')) return route.fulfill({ status: 404, json: { errors: [] } });
      if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us'] } });
      return serveWeb(route, url);
    });
    const mPage = await mobileCtx.newPage();
    const mErrors = [];
    mPage.on('pageerror', (e) => mErrors.push(e.message));
    await mPage.goto(BASE + ALBUM_PATH);
    await mPage.locator('#tracks .track').first().waitFor();
    await mPage.evaluate(() => {
      const p = window.AmApp.player;
      p.playAt = async (pos) => {
        if (!p.queue || !p.queue.entries[pos]) return;
        p.queue.pos = pos;
        const e = p.queue.entries[pos];
        p.current = {
          id: `${e.track}:test`, track: e.track, country: e.country, title: e.name,
          artist: e.artist, artists: e.artists, album: e.album, href: e.href, albumHref: e.albumHref,
          artwork: e.artwork, mode: 'mse', duration: (e.duration || 180000) / 1000,
        };
        p.show();
        p.renderTrackText();
        p.renderArtwork(p.current);
        p.renderModes();
        p.emit();
      };
    });
    await mPage.locator('#play-all').click();
    await mPage.waitForFunction(() => window.AmApp.player.current && window.AmApp.player.current.track === '101');
    await mPage.locator('#player .player-queue').click();
    await mPage.locator('#queue-panel:not([hidden])').waitFor();
    await mPage.waitForTimeout(350);

    assert(await mPage.locator('#queue-scrim').isVisible(), 'scrim shown on mobile sheet');
    assert(await mPage.locator('#queue-panel .player-shuffle').isVisible(), 'shuffle shown in mobile sheet toolbar');
    assert(await mPage.locator('#queue-panel .queue-grabber').isVisible(), 'grabber shown on mobile sheet');
    assert(await mPage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'no horizontal overflow on mobile');
    await mPage.screenshot({ path: 'target/ui-queue-mobile.png' });

    await mPage.locator('#queue-scrim').click({ position: { x: 20, y: 20 } });
    await mPage.locator('#queue-panel').waitFor({ state: 'hidden' });
    assert.deepEqual(mErrors, []);
    await mobileCtx.close();

    console.log('queue UI ok (desktop drawer, play next/last, history, reorder, mobile sheet)');
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
