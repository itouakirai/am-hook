// Run with: node tests/live/region_check_ui.cjs <path-to-playwright-package> [base]
// Live: needs a running am-hook with access to amp-api (default http://127.0.0.1:8888). Requests go one at a time; only the
// first album is checked in all ~170 storefronts (about a minute), the others in the default main regions.
// Covers the album "Check regions" dialog (views/region-check-dialog.mjs): the More menu entry, no request before Start, the
// default scope vs "All regions", full / partial / other-release / unavailable groups, links to the album in another storefront,
// the hint when this storefront lacks tracks, the cached result, and the album that no storefront has any more
// (404 page → dialog → search link).
const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.argv[2] || 'playwright');
const { openPage } = require('../support/app.cjs');

const base = (process.argv[3] || process.env.AM_HOOK_URL || 'http://127.0.0.1:8888').replace(/\/$/, '');
const shots = process.env.REGION_UI_SHOTS;
const album = (cc, slug, id) => `/https://music.apple.com/${cc}/album/${slug}/${id}`;
// F.T.W：大多数地区完整，by / bf 等 10 个地区只有 6/12 首，cn 3/12，al / pk / st 没有
const FTW = '1638299783';
// Are You Experienced (Deluxe Version)：us / jp / de / at 是 ID 不同的地区版本
const HENDRIX = '344789894';
// 已从所有地区下架
const GONE = '1616997043';

/** 打开后不自动开始：all 为 true 时勾选「所有地区」，按「开始检测」并等查完 */
async function run(page, { all = false } = {}) {
  const dialog = page.locator('dialog.rc-dialog[open]');
  await dialog.waitFor();
  if (all) await dialog.locator('.ac-option input').check();
  await dialog.locator('.dl-dialog-start').click();
  await page.locator('dialog.rc-dialog[data-state="done"]').waitFor({ timeout: 300000 });
  return dialog;
}

/** 各分组：section → [{ label, ccs }]（地区代码取自标签的 title） */
async function sections(dialog) {
  return dialog.evaluate((d) => Object.fromEntries([...d.querySelectorAll('.rc-section')].map((s) => [
    [...s.classList].find((c) => c.startsWith('is-')).slice(3),
    [...s.querySelectorAll('.rc-group')].map((g) => ({
      label: (g.querySelector('.rc-group-label') || { textContent: '' }).textContent,
      missing: (g.querySelector('.rc-missing summary') || { textContent: '' }).textContent,
      ccs: [...g.querySelectorAll('.rc-chip')].map((c) => c.title.slice(0, 2).toLowerCase()),
      hrefs: [...g.querySelectorAll('.rc-chip')].map((c) => c.getAttribute('href')),
    })),
  ])));
}

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 860 } });
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    // 只在第一次打开时设为英文，之后的场景改成中文
    await page.addInitScript(() => {
      if (!sessionStorage.getItem('rc-lang')) { localStorage.setItem('am-hook:lang', 'en'); sessionStorage.setItem('rc-lang', '1'); }
    });
    let amp = 0;
    page.on('request', (req) => { if (/\/amp\/v1\/catalog\/[a-z]{2}\/albums\?filter%5Bequivalents%5D=/.test(req.url())) amp++; });

    // 1. us F.T.W：从「更多」菜单打开
    await openPage(page, base + album('us', 'f-t-w', FTW));
    await page.waitForFunction(() => !document.getElementById('title').classList.contains('skeleton'), null, { timeout: 20000 });
    assert.ok(await page.locator('#alert').isHidden(), 'no hint when every track plays here');
    // wrapper-lite 账号地区一栏：测试用的 wrapper-lite 不在线时假定账号在 cn
    const status = await (await fetch(base + '/status')).json().catch(() => ({}));
    if (!(status.regions || []).includes('cn')) await page.evaluate(() => window.AmI18n.setRegions(['cn']));
    await page.locator('.detail-extra [aria-haspopup="menu"]').click();
    const item = page.locator('[role="menuitem"]').filter({ hasText: 'Check regions' });
    await item.first().click();
    let dialog = page.locator('dialog.rc-dialog[open]');
    await dialog.waitFor();
    // 打开时不请求；默认只查主要地区（cn、页面的 us、收藏的 jp 等），勾选「所有地区」后才查全部
    assert.equal(await dialog.getAttribute('data-state'), 'idle');
    assert.ok(await dialog.locator('.rc-body').isHidden());
    assert.match(await dialog.locator('.dl-dialog-count').textContent(), /^Will check \d+ regions: .*China.*United States.*Japan/);
    assert.equal(await dialog.locator('.ac-option input').isChecked(), false);
    await dialog.locator('.ac-option input').check();
    assert.match(await dialog.locator('.dl-dialog-count').textContent(), /^Will check all \d{3} regions/);
    assert.equal(amp, 0, 'nothing requested before Start');
    dialog = await run(page, { all: true });
    let s = await sections(dialog);
    const full = s.full[0];
    assert.ok(full.ccs.length > 100, `most storefronts have the full album (${full.ccs.length})`);
    assert.ok(full.ccs.includes('us') && full.ccs.includes('jp'));
    assert.match(full.hrefs[full.ccs.indexOf('jp')], /^\/https:\/\/music\.apple\.com\/jp\/album\/[^/]+\/1638299783$/);
    const six = s.partial.find((g) => g.ccs.includes('by'));
    assert.ok(six && /6\/12/.test(six.label) && six.ccs.length >= 5, `6/12 group: ${JSON.stringify(six)}`);
    assert.match(six.missing, /Missing tracks \d/);
    const cn = s.partial.find((g) => g.ccs.includes('cn'));
    assert.ok(cn && /3\/12/.test(cn.label), 'cn has 3 of 12 tracks');
    assert.ok(['al', 'pk', 'st'].every((cc) => s.none[0].ccs.includes(cc)), 'not available in al / pk / st');
    assert.ok(!s.error, 'no failed lookups');
    // 「完整可用」很多且另有例外时默认折叠
    assert.equal(await dialog.locator('.rc-section.is-full').evaluate((d) => d.open), false);
    assert.match(await dialog.locator('.dl-dialog-count').textContent(), /full \d+ · partial \d+ · none \d+/);
    assert.match(await dialog.locator('.ac-head-meta').textContent(), /UPC 3616849943247 · Album ID 1638299783 · Checked/);
    assert.match(await dialog.locator('.rc-key').textContent(), /China3\/12/, 'wrapper-lite cn region shows 3/12');
    assert.match(await dialog.locator('.rc-key .rc-chip.is-wrapper').getAttribute('href'), /\/cn\/album\//);
    const requests = amp;
    assert.ok(requests >= 150, `one request per storefront (${requests})`);
    if (shots) await page.screenshot({ path: path.join(shots, 'region-check-desktop.png') });

    // 点「部分可用」里的 cn：跳到 cn 的专辑页，提示本地区只有 3/12 首，点提示里的按钮直接显示刚才的结果
    await dialog.locator('.rc-section.is-partial .rc-chip[title^="CN"]').click();
    await page.waitForURL(/\/cn\/album\//);
    await page.waitForFunction(() => !document.getElementById('title').classList.contains('skeleton'), null, { timeout: 20000 });
    assert.equal(await page.locator('dialog.rc-dialog').count(), 0, 'dialog closed on navigation');
    await page.locator('#alert .alert-action').waitFor();
    assert.match(await page.locator('#alert').textContent(), /3 of 12 tracks are playable in this region/);
    await page.locator('#alert .alert-action').click();
    dialog = page.locator('dialog.rc-dialog[data-state="done"]');
    await dialog.waitFor();
    assert.equal(await dialog.locator('.ac-option input').isChecked(), true, 'the cached run checked all regions');
    assert.equal(amp, requests, 'reopening within the session shows the cached result');
    assert.ok((await sections(dialog)).partial.length >= 2);
    await dialog.locator('.dl-dialog-foot .dl-dialog-cancel').last().click();

    // 2. in Hendrix（默认的主要地区）：us / jp 列为其他版本，de 不在默认范围内
    await openPage(page, base + album('in', 'are-you-experienced-deluxe-version', HENDRIX));
    await page.waitForFunction(() => !document.getElementById('title').classList.contains('skeleton'), null, { timeout: 20000 });
    await page.locator('.detail-extra [aria-haspopup="menu"]').click();
    await item.first().click();
    const before = amp;
    dialog = await run(page);
    assert.ok(amp - before <= 8, `only the main regions are checked (${amp - before})`);
    s = await sections(dialog);
    const us = s.edition.find((g) => g.ccs.includes('us'));
    assert.ok(us && /Album ID 357225315/.test(us.label) && /18\/18/.test(us.label), `us release: ${JSON.stringify(us)}`);
    const jp = s.edition.find((g) => g.ccs.includes('jp'));
    assert.ok(jp && /345300270/.test(jp.label) && !jp.ccs.includes('de'), `jp release: ${JSON.stringify(jp)}`);
    assert.match(jp.hrefs[0], /\/album\/[^/]+\/345300270$/);
    await dialog.locator('.dl-dialog-foot .dl-dialog-cancel').last().click();

    // 3. 已下架的专辑：页面加载失败，提示里有区域检测；查完显示搜索链接（中文界面，窄屏）
    await page.setViewportSize({ width: 390, height: 800 });
    await page.evaluate(() => localStorage.setItem('am-hook:lang', 'zh'));
    await openPage(page, base + album('hk', 'nando-datte-yakusoku', GONE));
    await page.locator('#alert.error .alert-action').waitFor({ timeout: 20000 });
    assert.equal(await page.locator('#alert .alert-action').textContent(), '区域检测');
    await page.locator('#alert .alert-action').click();
    dialog = await run(page);
    assert.match(await dialog.locator('.rc-empty').textContent(), /检测的 \d+ 个地区都没有这张专辑，可勾选「所有地区」再检测/);
    assert.equal(await dialog.locator('.rc-empty a').getAttribute('href'), '/?q=nando%20datte%20yakusoku');
    assert.match(await dialog.locator('.rc-section.is-none .rc-section-head').textContent(), /不可用 · \d+ 个地区/);
    const box = await dialog.boundingBox();
    assert.ok(box.width <= 390, 'dialog fits a phone screen');
    if (shots) await page.screenshot({ path: path.join(shots, 'region-check-mobile.png') });

    assert.deepEqual(errors, []);
    console.log('region_check_ui: ok');
  } finally {
    await browser.close();
  }
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
