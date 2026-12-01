// Run with: node tests/ui/head_trackers.cjs <path-to-playwright-package>
// 声场的头部跟踪（joc/scene.mjs + joc/galaxy-buds.mjs），不需要耳机：选型号、请求的服务、出错提示、回正、
// 连着时其他转头方式停用、关掉声场 / 标签页在后台时朝向直接交给播放器、重新打开沿用连接、断开。
const assert = require('node:assert/strict');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1200, height: 900 }, locale: 'en-US' });
    const errors = [];
    page.on('pageerror', (error) => errors.push(error));
    await page.route('http://headtrack.test/**', (route) => {
      const url = new URL(route.request().url());
      if (url.pathname === '/') return route.fulfill({ contentType: 'text/html', body: '<!doctype html><link rel="stylesheet" href="/assets/app.css"><script src="/assets/i18n.js"></script>' });
      return serveWeb(route, url);
    });
    await page.goto('http://headtrack.test/');
    await page.evaluate(async () => {
      window.AmI18n.setLang('en');
      Object.defineProperty(navigator, 'serial', { configurable: true, value: {} });
      const { open } = await import('/assets/joc/scene.mjs');
      const { BUDS_SERVICES } = await import('/assets/joc/galaxy-buds.mjs');
      window.BUDS_SERVICES = BUDS_SERVICES;
      const listeners = new Set();
      const player = {
        spatial: { yaw: 0, pitch: 0, roll: 0, x: 0, y: 0, z: 0 },
        onSpatial(fn) { listeners.add(fn); return () => listeners.delete(fn); },
        setSpatial(patch) { this.spatial = { ...this.spatial, ...patch }; for (const fn of listeners) fn(this.spatial); },
        spatialEngine() { return null; }, setSceneOpen() {},
      };
      window.testPlayer = player;
      window.openScene = () => { window.scene = open(player); };
      window.openScene();
      const tracker = window.scene.budsTracker;
      window.connectError = null;
      tracker.connect = async (service) => {
        window.selectedService = service;
        if (window.connectError) throw new Error(window.connectError);
        tracker.port = {};
        tracker.onStatus('connected');
      };
      tracker.disconnect = async () => { tracker.port = null; tracker.onStatus('disconnected'); };
      tracker.recenter = () => { window.recentered = true; };
    });
    const connect = page.getByRole('button', { name: 'Head tracking', exact: true });
    const stop = page.getByRole('button', { name: 'Stop head tracking', exact: true });
    const tour = page.getByRole('button', { name: 'Tour', exact: true });
    const alert = page.locator('.joc-tracker-error');

    // 选型号：两个选项，Esc 只关选择框
    await connect.click();
    const dialog = page.locator('dialog.joc-tracker-dialog');
    await dialog.waitFor({ state: 'visible' });
    assert.equal(await dialog.locator('.joc-tracker-option').count(), 2);
    assert.equal(await dialog.locator('img').count(), 0);
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await page.locator('.joc-scene').count(), 1, 'Escape closes only the picker');

    // 连接失败：提示错误，按钮恢复
    await page.evaluate(() => { window.connectError = 'Failed to open serial port.'; });
    await connect.click();
    await page.getByRole('button', { name: /^Galaxy Buds2 and newer/ }).click();
    await page.waitForFunction(() => document.querySelector('.joc-tracker-error').textContent !== '');
    assert.equal(await alert.textContent(), 'Head tracking failed: Failed to open serial port.');
    assert(await connect.isEnabled());
    await page.evaluate(() => { window.connectError = null; });

    // Buds Pro 用 SPP 服务；连着时回正调到跟踪器、其他转头方式停用
    await connect.click();
    await page.getByRole('button', { name: /^Galaxy Buds Pro/ }).click();
    await stop.waitFor();
    assert.equal(await page.evaluate(() => window.selectedService), await page.evaluate(() => window.BUDS_SERVICES[1]));
    assert.equal(await alert.textContent(), '', 'connecting clears the previous error');
    assert(await tour.isDisabled(), 'Tour would fight the tracker');
    await page.getByRole('button', { name: 'Recenter', exact: true }).click();
    assert(await page.evaluate(() => window.recentered));
    const pose = await page.evaluate(() => {
      window.scene.pose({ yaw: 1, x: 0.5 });
      return { yaw: window.scene.state.yaw, x: window.scene.state.x };
    });
    assert.deepEqual(pose, { yaw: 0, x: 0.5 }, 'dragging / arrow keys only walk while tracking');

    await stop.click();
    await connect.waitFor();
    assert(await page.getByRole('button', { name: 'Reset', exact: true }).isVisible());
    assert(await tour.isEnabled());

    // Buds2 及更新型号用专用服务
    await connect.click();
    await page.getByRole('button', { name: /^Galaxy Buds2 and newer/ }).click();
    await stop.waitFor();
    assert.equal(await page.evaluate(() => window.selectedService), await page.evaluate(() => window.BUDS_SERVICES[0]));

    // 标签页在后台（rAF 不跑）：朝向直接交给播放器
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
      window.viewPoses = 0;
      window.scene.headPose = () => { window.viewPoses++; };
      window.scene.budsTracker.onPose({ yaw: 0.3, pitch: 0.1, roll: 0 });
    });
    await page.waitForFunction(() => window.testPlayer.spatial.yaw === 0.3);
    assert.equal(await page.evaluate(() => window.viewPoses), 0, 'a hidden scene does not get poses its paused rAF would never send');
    await page.evaluate(() => { delete document.hidden; delete window.scene.headPose; });

    // 关掉声场也继续跟踪；重新打开沿用同一个连接
    await page.evaluate(() => {
      window.savedTracker = window.scene.budsTracker;
      window.scene.close();
      window.savedTracker.onPose({ yaw: 0.7, pitch: 0.2, roll: 0.1 });
    });
    await page.waitForFunction(() => window.testPlayer.spatial.yaw === 0.7 && window.testPlayer.spatial.roll === 0.1);
    assert(await page.evaluate(() => Boolean(window.savedTracker.port)), 'closing the scene keeps the connection');
    await page.evaluate(() => window.openScene());
    assert(await page.evaluate(() => window.scene.budsTracker === window.savedTracker), 'reopening reuses the tracker');
    await stop.waitFor();
    assert(await page.getByRole('button', { name: 'Recenter', exact: true }).isVisible());
    await stop.click();
    await connect.waitFor();
    assert(await page.evaluate(() => window.savedTracker.port === null), 'Stop head tracking closes the connection');
    await page.evaluate(() => window.scene.close());
    assert.deepEqual(errors, []);
    console.log('Head tracking: picker, services, errors, recenter, other head inputs paused, hidden tab and closed scene, reopen, stop: passed.');
  } finally { await browser.close(); }
})().catch((error) => { console.error(error); process.exitCode = 1; });
