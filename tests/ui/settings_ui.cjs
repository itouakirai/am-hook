// Run with: node tests/ui/settings_ui.cjs <path-to-playwright-package>
// Offline Playwright test for the redesigned Settings Center (/settings):
// tabs, document title, keyboard radiogroups, playback/download persistence,
// tag counter, armed reset with cancel, font catalog invariants and responsive layout.
const assert = require('node:assert/strict');
const { chromium } = require(process.argv[2] || 'playwright');
const { serveWeb } = require('../support/web.cjs');

const STOREFRONTS = {
  data: [
    { id: 'us', attributes: { name: 'United States', defaultLanguageTag: 'en-US', supportedLanguageTags: ['en-US', 'es-MX'] } },
    { id: 'cn', attributes: { name: 'China mainland', defaultLanguageTag: 'zh-Hans-CN', supportedLanguageTags: ['zh-Hans-CN', 'en-GB'] } },
    { id: 'jp', attributes: { name: 'Japan', defaultLanguageTag: 'ja-JP', supportedLanguageTags: ['ja-JP', 'en-US'] } },
  ],
};

async function openContext(browser, { width = 1280, height = 900, colorScheme = 'dark', lang = 'zh' } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, colorScheme });
  await context.addInitScript((l) => {
    localStorage.setItem('am-hook:lang', l);
    localStorage.setItem('am-hook:station-token', 'a8f3e9');
  }, lang);
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === '/status') return route.fulfill({ json: { code: 0, regions: ['us', 'cn', 'jp'] } });
    if (url.pathname === '/amp/v1/storefronts') return route.fulfill({ json: STOREFRONTS });
    if (url.origin !== 'http://am.test') return route.abort();
    return serveWeb(route, url);
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  return { context, page, errors };
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    // 1. 标签页切换、键盘操作、保存、重置取消与目录不变量
    {
      const { context, page, errors } = await openContext(browser, { width: 1280, height: 900, colorScheme: 'dark', lang: 'zh' });
      await page.goto('http://am.test/settings');
      await page.locator('#user-token-value').waitFor();

      assert.equal(await page.locator('.nav-link[data-nav="settings"]').getAttribute('aria-current'), 'page');
      assert.match(await page.title(), /^通用 · 设置 · am-hook$/);
      for (const id of ['general', 'playback', 'download', 'play-quality', 'transition', 'spatial', 'volume', 'play-lyrics', 'lyrics-font', 'quality', 'mv', 'performance', 'save', 'naming', 'tags', 'cover', 'lyrics']) {
        assert.ok(await page.locator(`#${id}`).count(), `missing #${id}`);
      }
      assert.equal(await page.locator('#general').isVisible(), true);
      assert.equal(await page.locator('#playback').isHidden(), true);
      assert.equal(await page.locator('#download').isHidden(), true);
      assert.ok(await page.locator('#user-token-dot.is-set').count(), 'token dot reflects set state');

      // 通用页图标保持统一单色
      const iconColors = await page.locator('#general .set-row-icon').evaluateAll((els) => [...new Set(els.map((el) => getComputedStyle(el).color))]);
      assert.equal(iconColors.length, 1, `general row icons should use one unified color, got ${JSON.stringify(iconColors)}`);

      // 标签页点击与键盘切换
      await page.click('[data-tab="playback"]');
      assert.equal(await page.locator('#playback').isVisible(), true);
      assert.match(page.url(), /#playback$/);
      assert.match(await page.title(), /^播放 · 设置 · am-hook$/);

      // 音质卡片：鼠标与方向键操作
      await page.click('#play-quality .set-tiers >> nth=1 >> .set-tier.is-efficient');
      await page.click('#spatial [role="radio"] >> nth=1');
      const savedPlay = await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).playback);
      assert.deepEqual({ wifi: savedPlay.wifi, cellular: savedPlay.cellular, spatial: savedPlay.spatial }, { wifi: 'hires', cellular: 'efficient', spatial: 'always' });
      assert.equal(await page.locator('#play-quality .set-tiers >> nth=1 >> [aria-checked="true"]').textContent().then((s) => /HE-AAC/.test(s)), true);
      // 空间音频：Dolby Rosella（Near/Mid/Far + 内置 Studio2F 与 20 套 SADIE II 头模 + 自定义 PHRTF 导入）与 Apple 空间音频（General / Movie）共存
      const rosellaModelSelect = page.getByRole('combobox', { name: 'HRTF 模型 (PHRTF)' });
      const rosellaGroup = page.getByRole('radiogroup', { name: 'Rosella 距离档位' });
      const rosellaImport = page.getByRole('button', { name: '导入模型' });
      const applePresetSelect = page.getByRole('combobox', { name: 'Apple 耳机预设' });
      // 空间化立体声与全景声的渲染方式无关，开启后显示共用的预设
      const stereo = page.getByRole('radiogroup', { name: '空间化立体声' });
      assert.equal(await stereo.getByRole('radio', { name: '关闭' }).getAttribute('aria-checked'), 'true');
      await stereo.getByRole('radio', { name: '开启' }).click();
      assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).joc.stereo), true);
      assert.equal(await applePresetSelect.isVisible(), true);
      await stereo.getByRole('radio', { name: '关闭' }).click();
      assert.equal(await page.getByRole('radio', { name: '双耳 (SADIE II)', exact: true }).count(), 0);
      await page.getByRole('radio', { name: 'Dolby Rosella', exact: true }).click();
      assert.equal(await rosellaGroup.isVisible(), true);
      assert.equal(await rosellaModelSelect.isVisible(), true);
      assert.equal(await rosellaImport.isVisible(), true);
      assert.equal(await applePresetSelect.isVisible(), false);
      // builtin + 20 套 SADIE II（不含隐藏的 __custom__ 占位）
      assert.equal(await rosellaModelSelect.locator('option:not([hidden])').count(), 21);
      await rosellaModelSelect.selectOption('H10');
      await rosellaGroup.getByRole('radio', { name: 'Far', exact: true }).click();
      await page.getByRole('radio', { name: 'Apple 空间音频', exact: true }).click();
      assert.equal(await rosellaModelSelect.isVisible(), false);
      assert.equal(await rosellaGroup.isVisible(), false);
      assert.equal(await applePresetSelect.isVisible(), true);
      await applePresetSelect.selectOption('Movie');
      const savedJoc = await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).joc);
      assert.deepEqual({ mode: savedJoc.mode, rosellaModel: savedJoc.rosellaModel, rosellaProfile: savedJoc.rosellaProfile, applePreset: savedJoc.applePreset },
        { mode: 'apple', rosellaModel: 'H10', rosellaProfile: 'far', applePreset: 'Movie' });
      // 方向键切换 Wi-Fi 音质（从 hires 左移到 lossless）
      await page.locator('#play-quality .set-tiers >> nth=0 >> [aria-checked="true"]').focus();
      await page.keyboard.press('ArrowLeft');
      assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).playback.wifi), 'lossless');

      // 播放页重置：先进入确认态并显示取消按钮，取消后不重置，确认后恢复默认
      const playReset = page.locator('#playback .set-btn-danger');
      const playCancel = page.locator('#playback .set-reset-pair .set-btn-subtle');
      assert.equal(await playCancel.isHidden(), true);
      await playReset.click();
      assert.equal(await playCancel.isVisible(), true);
      assert.ok(await playReset.evaluate((el) => el.classList.contains('is-armed')));
      await playCancel.click();
      assert.equal(await playCancel.isHidden(), true);
      assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).playback.wifi), 'lossless');
      await playReset.click();
      await playReset.click();
      assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).playback.wifi), 'hires');
      assert.match(await page.locator('#toast').textContent(), /已恢复默认播放设置/);

      // 下载页深链接、模板预览精确文本与标签计数
      await page.goto('http://am.test/settings#naming');
      assert.equal(await page.locator('#download').isVisible(), true);
      assert.match(await page.title(), /^下载 · 设置 · am-hook$/);
      assert.equal(await page.locator('#toc .set-toc-link[data-toc-for="naming"]').getAttribute('aria-current'), 'location');
      assert.equal(await page.getByRole('switch', { name: '修复 ALAC 的 END 标记' }).isChecked(), false, 'alacRepair defaults to off');
      await page.selectOption('#quality select >> nth=0', 'aac');
      assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('am-hook:settings')).download.codec), 'aac');

      const songTplReset = page.locator('#naming .set-template-box >> nth=1 >> .set-mini');
      assert.equal(await songTplReset.isDisabled(), true, 'default button disabled when unchanged');
      await page.fill('.set-template >> nth=1', '{tracknum:02d}. {title}');
      await page.locator('.set-template >> nth=1').blur();
      assert.match(await page.locator('.set-preview >> nth=1').textContent(), /^02\. Blank Space\.m4a$/);
      assert.equal(await songTplReset.isDisabled(), false, 'default button enabled after customizing');

      assert.match(await page.locator('.set-embed-count').textContent(), /19\/19/);
      await page.locator('#tags .set-checks-tools .set-mini >> nth=1').click();
      assert.match(await page.locator('.set-embed-count').textContent(), /0\/19/);
      await page.locator('#tags .set-checks-tools .set-mini >> nth=0').click();
      assert.match(await page.locator('.set-embed-count').textContent(), /19\/19/);

      // 中文网字计划目录保持单列与 7:1 预览框比例不裁切
      await page.click('[data-tab="playback"]');
      await page.click('.set-font-add-btn[data-kind="catalog"]');
      await page.locator('.set-font-card-preview').first().waitFor();
      const catalogLayout = await page.evaluate(() => {
        const grid = document.querySelector('.set-font-grid');
        const preview = document.querySelector('.set-font-card-preview');
        const img = preview.querySelector('img');
        const cols = getComputedStyle(grid).gridTemplateColumns.trim().split(/\s+/).length;
        return { cols, ratio: getComputedStyle(preview).aspectRatio, fit: getComputedStyle(img).objectFit };
      });
      assert.equal(catalogLayout.cols, 1, 'font catalog stays single column');
      assert.equal(catalogLayout.ratio, '7 / 1', 'font catalog preview keeps 7/1 aspect ratio');
      assert.equal(catalogLayout.fit, 'contain', 'font catalog preview uses object-fit contain');

      assert.deepEqual(errors, []);
      await context.close();
    }

    // 2. 多视口 / 明暗主题 / 中英文无横向溢出检查
    for (const [width, colorScheme, lang] of [
      [320, 'dark', 'zh'],
      [390, 'light', 'zh'],
      [768, 'light', 'en'],
      [1280, 'dark', 'en'],
    ]) {
      const { context, page, errors } = await openContext(browser, { width, height: 844, colorScheme, lang });
      for (const hash of ['#general', '#playback', '#download']) {
        await page.goto(`http://am.test/settings${hash}`);
        await page.locator('.set-title').waitFor();
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
        assert.equal(overflow, false, `overflow at ${width}/${colorScheme}/${lang}/${hash}`);
      }
      assert.deepEqual(errors, []);
      await context.close();
    }

    // 3. 移动端窄屏下播放与下载页向下滚动不被横向目录拉回顶部，目录同步滚动且点击跳转正常
    {
      const { context, page, errors } = await openContext(browser, { width: 390, height: 844, colorScheme: 'dark', lang: 'zh' });
      for (const [tab, firstId, lastId] of [
        ['playback', 'play-quality', 'lyrics-font'],
        ['download', 'quality', 'lyrics'],
      ]) {
        await page.goto(`http://am.test/settings#${tab}`);
        await page.locator('.set-title').waitFor();
        const tocOverflow = await page.evaluate((name) => {
          const list = document.querySelector(`#${name} .set-toc-list`);
          return list.scrollWidth > list.clientWidth + 2;
        }, tab);
        assert.equal(tocOverflow, true, `${tab} horizontal TOC should overflow on mobile`);

        const maxY = await page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight);
        assert.ok(maxY > 1000, `${tab} should be tall enough to scroll on mobile`);
        for (const ratio of [0.25, 0.5, 0.75, 1]) {
          const targetY = Math.round(maxY * ratio);
          await page.evaluate((y) => window.scrollTo(0, y), targetY);
          await page.waitForTimeout(120);
          const actualY = await page.evaluate(() => window.scrollY);
          assert.ok(Math.abs(actualY - targetY) <= 2, `${tab} scroll pulled back at ratio ${ratio}: expected ${targetY}, got ${actualY}`);
        }

        const atBottom = await page.evaluate((name) => {
          const list = document.querySelector(`#${name} .set-toc-list`);
          const active = document.querySelector(`#${name} .set-toc-link[aria-current="location"]`);
          const lr = list.getBoundingClientRect();
          const ar = active.getBoundingClientRect();
          return {
            id: active.dataset.tocFor,
            scrollLeft: list.scrollLeft,
            visible: ar.left >= lr.left - 1 && ar.right <= lr.right + 1,
          };
        }, tab);
        assert.equal(atBottom.id, lastId, `${tab} scroll-spy should highlight #${lastId} at bottom`);
        assert.ok(atBottom.scrollLeft > 0, `${tab} horizontal TOC should scroll to reveal #${lastId}`);
        assert.equal(atBottom.visible, true, `${tab} active TOC link should stay inside TOC viewport`);

        // 回到顶部后，首项重新高亮且横向目录回到起点
        await page.evaluate(() => window.scrollTo(0, 0));
        await page.waitForTimeout(150);
        const atTop = await page.evaluate((name) => {
          const list = document.querySelector(`#${name} .set-toc-list`);
          const active = document.querySelector(`#${name} .set-toc-link[aria-current="location"]`);
          return { id: active.dataset.tocFor, scrollLeft: list.scrollLeft };
        }, tab);
        assert.equal(atTop.id, firstId, `${tab} scroll-spy should return to #${firstId} at top`);
        assert.equal(atTop.scrollLeft, 0, `${tab} horizontal TOC should scroll back to start`);

        // 点击横向目录中的尾部项，页面应顺利滚到目标分组而不被中断
        await page.evaluate((name) => {
          const list = document.querySelector(`#${name} .set-toc-list`);
          list.scrollLeft = list.scrollWidth;
        }, tab);
        await page.click(`#${tab} .set-toc-link[data-toc-for="${lastId}"]`);
        await page.waitForFunction((id) => {
          const top = document.querySelector(`#${id}`).getBoundingClientRect().top;
          return window.scrollY > 500 && top >= 0 && top < 180;
        }, lastId, { timeout: 3000 });
      }
      assert.deepEqual(errors, []);
      await context.close();
    }

    console.log('Passed settings UI: monochrome general icons, tabs, keyboard radiogroups, persistence, reset cancel, font catalog invariants, mobile scroll and responsive layout.');
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
