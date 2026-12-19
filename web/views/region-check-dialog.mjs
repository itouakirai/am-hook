// 「区域检测」对话框：专辑页「更多」菜单、本地区曲目不全或专辑加载失败时的提示打开，查询这张专辑在各地区能否播放。
//
// 每个地区一个请求：/v1/catalog/{cc}/albums?filter[equivalents]=<id>。它返回该地区的同一张专辑，或者 ID 不同的地区版本
// （如 Are You Experienced 在 us / jp / de 是另外的发行），曲目只取 playParams 与编号等少量字段（约 5 KB / 地区）。
// 地区只上架部分曲目时，曲目关系里只有那几首（trackCount 不变），没有 playParams 的曲目同样算不可播放。
// 不带 l：请求地址与语言无关，服务端缓存可在不同访问者之间复用。
//
// amp-api 按出口 IP 限流，服务端遇到 429 后会整体冷却（见 src/amp.rs 的 Cooldown），所以逐个地区依次请求（不并发），
// 收到 429 立即停止，已有结果保留。打开后不自动开始；默认只查主要地区（wrapper-lite 账号地区、页面地区、主地区、收藏地区），
// 勾选「所有地区」才查其余约 170 个。
// 结果按「完整 / 部分 / 其他版本 / 预售 / 不可用 / 出错」分组，情况相同的地区合在一行；本页会话内记住每张专辑最近一次的结果。
import { artUrl } from '../amp.mjs';
import { prepareModal, CHEVRON_ICON } from './dialog-shell.mjs';

const { AmI18n } = window;
const { t } = AmI18n;

/** 分组的地区超过这么多、且另有其他内容时默认折叠（见 renderSection） */
const COLLAPSE = 24;
/** 结果保留多久，期间再次打开直接显示 */
const CACHE_MS = 30 * 60 * 1000;
const FIELDS = {
  'fields[albums]': 'name,artistName,artwork,url,upc,trackCount,isPrerelease,releaseDate,playParams,tracks',
  'fields[songs]': 'name,trackNumber,discNumber,playParams',
  'fields[music-videos]': 'name,trackNumber,discNumber,playParams',
};
const SECTIONS = ['full', 'partial', 'edition', 'pre', 'none', 'error'];

/** albumId → { results, run, meta }，同一页面会话内共用 */
const cache = new Map();

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

const locale = () => (AmI18n.lang === 'zh' ? 'zh-CN' : 'en');
const regionNames = new Map();
/** 按界面语言显示的地区名，取不到时用 amp-api 的地区名或代码 */
function regionName(cc, map) {
  const fallback = (map && map[cc] && map[cc].name) || cc.toUpperCase();
  try {
    if (!regionNames.has(locale())) regionNames.set(locale(), new Intl.DisplayNames([locale()], { type: 'region', fallback: 'none' }));
    return regionNames.get(locale()).of(cc.toUpperCase()) || fallback;
  } catch {
    return fallback;
  }
}

function dateTime(date) {
  return date ? new Intl.DateTimeFormat(locale(), { dateStyle: 'medium', timeStyle: 'short' }).format(date) : '';
}

/** music.apple.com 地址 → 本站页面路径 */
const localPath = (url) => (/^https:\/\/music\.apple\.com\//.test(url || '') ? `/${url}` : '');

/** 一个地区的查询：返回 { album } 或 { album: null }；HTTP 错误抛出带 status（429 时还有 retryAfter 秒数）的 Error */
async function query(cc, id, signal) {
  const url = new URL(`/amp/v1/catalog/${cc}/albums`, location.origin);
  url.searchParams.set('filter[equivalents]', id);
  for (const [key, value] of Object.entries(FIELDS)) url.searchParams.set(key, value);
  let res = await fetch(url, { signal });
  // 偶发的 5xx 稍等重试一次（与 amp.mjs 相同）
  if (res.status >= 500) {
    await new Promise((resolve) => setTimeout(resolve, 600));
    signal.throwIfAborted();
    res = await fetch(url, { signal });
  }
  const data = await res.json().catch(() => null);
  if (res.status === 404) return { album: null };
  if (!res.ok || !data) {
    const detail = data && ((data.errors && data.errors[0] && (data.errors[0].detail || data.errors[0].title)) || data.msg);
    throw Object.assign(new Error(detail || `HTTP ${res.status}`), { status: res.status, retryAfter: Number(res.headers.get('retry-after')) || 0 });
  }
  const a = (data.data || []).find((r) => r && r.attributes);
  if (!a) return { album: null };
  const rel = a.relationships && a.relationships.tracks;
  const listed = ((rel && rel.data) || []).filter((r) => r.attributes);
  return {
    album: {
      id: a.id,
      name: a.attributes.name || '',
      artistName: a.attributes.artistName || '',
      artwork: a.attributes.artwork || null,
      url: a.attributes.url || '',
      upc: a.attributes.upc || '',
      trackCount: a.attributes.trackCount || 0,
      prerelease: !!a.attributes.isPrerelease,
      releaseDate: a.attributes.releaseDate || '',
      tracks: listed.map((r) => ({ id: r.id, name: r.attributes.name || '', disc: r.attributes.discNumber || 1, number: r.attributes.trackNumber || 0, playable: !!r.attributes.playParams })),
      // 超过一页（300 首以上）时只看第一页，不再追加请求
      more: !!(rel && rel.next),
    },
  };
}

/** 曲目数：上架的曲目与 trackCount 取大者 */
const totalOf = (album) => Math.max(album.trackCount, album.tracks.length);
const playableOf = (album) => album.tracks.filter((tr) => tr.playable);

/** 一个地区的结论：{ section, key, album? }，key 相同的地区合在一行 */
function classify(result, id) {
  if (result.error) return { section: 'error', key: 'error' };
  const album = result.album;
  if (!album) return { section: 'none', key: 'none' };
  const ok = playableOf(album);
  if (!ok.length) return album.prerelease ? { section: 'pre', key: `pre:${album.id}:${album.releaseDate}`, album } : { section: 'none', key: 'none' };
  const complete = ok.length >= totalOf(album) || (album.more && ok.length === album.tracks.length);
  if (album.id !== id) return { section: 'edition', key: `edition:${album.id}:${ok.length}/${totalOf(album)}`, album };
  if (complete) return { section: 'full', key: 'full', album };
  return { section: 'partial', key: `partial:${ok.map((tr) => tr.id).sort().join(',')}`, album };
}

/** 连续编号压成区间：1, 2, 3, 5 → 1–3, 5 */
function ranges(numbers) {
  const out = [];
  for (const n of numbers) {
    const last = out[out.length - 1];
    if (last && n === last[1] + 1) last[1] = n; else out.push([n, n]);
  }
  return out.map(([a, b]) => (a === b ? String(a) : b === a + 1 ? `${a}, ${b}` : `${a}–${b}`)).join(', ');
}

/**
 * id：专辑 ID；country：页面所在地区；resource：页面已取到的 amp-api 专辑（加载失败时为 null，标题等取自查到的第一个地区）；
 * tracks：页面已取到的曲目（用来列出其他地区缺少的曲目名）；slug：链接里的专辑名（哪里都查不到时用来搜索）；
 * toast(message)：底部提示。地区标签与版本链接是普通的站内链接，由 app.mjs 的链接处理跳转
 */
export async function openRegionCheckDialog({ id, country, resource = null, tracks = [], slug = '', toast }) {
  const map = await AmI18n.storefronts();
  if (!map) throw new Error(t('rc.noStorefronts'));
  const wrapperRegions = AmI18n.regions.filter((cc) => map[cc]);
  // 主要地区：wrapper-lite 账号地区、页面地区、主地区、收藏地区；勾选「所有地区」时其余按代码排在后面
  const main = [...new Set([...wrapperRegions, country, AmI18n.storefront, ...AmI18n.favorites])].filter((cc) => map[cc]);
  const everywhere = [...new Set([...main, ...Object.keys(map).sort()])];

  const saved = cache.get(id);
  const fresh = saved && saved.run && saved.run.finished && Date.now() - saved.run.finished < CACHE_MS;
  const state = fresh ? saved : { results: new Map(), run: null, stopped: null };
  cache.set(id, state);
  let controller = null;

  const dialog = el('dialog', { className: 'dl-dialog rc-dialog' });
  dialog.setAttribute('aria-labelledby', 'rc-dialog-title');
  const shell = prepareModal(dialog, { lightDismiss: true, onBeforeClose: stop });
  const art = el('img', { className: 'dl-dialog-art', alt: '' });
  const title = el('h2', { className: 'dl-dialog-title', id: 'rc-dialog-title' });
  const sub = el('p', { className: 'dl-dialog-sub' });
  const metaLine = el('p', { className: 'ac-head-meta' });
  const keyLine = el('div', { className: 'rc-key' });
  const summary = el('span', { className: 'dl-dialog-count', role: 'status' });
  const progressFill = el('i');
  const progressBar = el('div', { className: 'dlg-progress', hidden: true }, progressFill);
  progressBar.setAttribute('aria-hidden', 'true');
  const body = el('div', { className: 'rc-body' });
  const copy = el('button', { type: 'button', className: 'dl-dialog-cancel dl-dialog-util', textContent: t('ac.copy') });
  const close = el('button', { type: 'button', className: 'dl-dialog-cancel', textContent: t('ac.close') });
  const runBtn = el('button', { type: 'button', className: 'dl-dialog-start' });
  // 「所有地区」默认不勾选（不记住上次的选择）：约 170 个请求，逐个查要一两分钟
  const allBox = el('input', { type: 'checkbox', checked: !!(state.run && state.run.all) });
  allBox.addEventListener('change', () => renderNow());
  const scope = () => (allBox.checked ? everywhere : main);
  /** 用户展开 / 折叠过的分组（默认状态见 renderSection） */
  const toggled = new Map();

  /** 标题等信息：页面的专辑，加载失败时取查到的第一个同 ID 专辑（没有时取任一版本） */
  function meta() {
    if (resource && resource.attributes) {
      const a = resource.attributes;
      return { name: a.name, artistName: a.artistName, artwork: a.artwork, upc: a.upc };
    }
    const found = [...state.results.values()].map((r) => r.album).filter(Boolean);
    return found.find((a) => a.id === id) || found[0] || { name: slug.replace(/-/g, ' '), artistName: '', artwork: null, upc: '' };
  }

  /** 参考曲目表：页面的曲目与各地区同 ID 专辑的曲目合并，按碟号、曲号排序（列出缺少的曲目名用） */
  function referenceTracks() {
    const byId = new Map();
    for (const tr of tracks) {
      const a = tr.attributes || {};
      byId.set(tr.id, { id: tr.id, name: a.name || '', disc: a.discNumber || 1, number: a.trackNumber || 0 });
    }
    for (const r of state.results.values()) {
      if (r.album && r.album.id === id) for (const tr of r.album.tracks) if (!byId.has(tr.id)) byId.set(tr.id, tr);
    }
    return [...byId.values()].sort((x, y) => x.disc - y.disc || x.number - y.number);
  }

  /** 各分组：section → [{ key, ccs, album, ... }]，地区按名称排序 */
  function groups() {
    const out = Object.fromEntries(SECTIONS.map((s) => [s, new Map()]));
    for (const cc of everywhere) {
      const r = state.results.get(cc);
      if (!r) continue;
      const c = classify(r, id);
      const g = out[c.section].get(c.key) || { key: c.key, section: c.section, album: c.album, ccs: [], errors: [] };
      g.ccs.push(cc);
      if (r.error) g.errors.push(`${cc.toUpperCase()}: ${r.error}`);
      out[c.section].set(c.key, g);
    }
    const byName = (a, b) => regionName(a, map).localeCompare(regionName(b, map), locale());
    return Object.fromEntries(SECTIONS.map((s) => [s, [...out[s].values()]
      .map((g) => ({ ...g, ccs: g.ccs.sort(byName) }))
      .sort((a, b) => b.ccs.length - a.ccs.length)]));
  }

  /** 一个地区的简短结论（wrapper-lite 地区一栏与报告用） */
  function shortStatus(cc) {
    const r = state.results.get(cc);
    if (!r) return { text: controller ? '…' : '—', kind: 'muted' };
    const c = classify(r, id);
    if (c.section === 'full') return { text: t('rc.short.full'), kind: 'ok' };
    if (c.section === 'partial' || c.section === 'edition') {
      const n = `${playableOf(c.album).length}/${totalOf(c.album)}`;
      return { text: c.section === 'edition' ? t('rc.short.edition', { n }) : n, kind: c.section === 'edition' ? 'info' : 'warn' };
    }
    if (c.section === 'pre') return { text: t('rc.short.pre'), kind: 'info' };
    if (c.section === 'error') return { text: t('rc.short.error'), kind: 'bad', title: r.error };
    return { text: t('rc.short.none'), kind: 'bad' };
  }

  /** 地区标签：查到专辑的地区链接到该地区的专辑页（地址各地区不同）；wrapper-lite 地区高亮，当前地区加框 */
  function chip(cc) {
    const r = state.results.get(cc);
    const href = r && r.album ? localPath(r.album.url) : '';
    const node = el(href ? 'a' : 'span', { className: 'rc-chip', textContent: regionName(cc, map), title: `${cc.toUpperCase()} · ${map[cc].name}` });
    if (href) node.href = href;
    if (wrapperRegions.includes(cc)) node.classList.add('is-wrapper');
    if (cc === country) node.classList.add('is-current');
    return node;
  }

  function sectionTitle(section, count) {
    return t(`rc.section.${section}`, { n: count });
  }

  /** 一个分组的说明（部分可用时可展开缺少的曲目） */
  function groupInfo(g) {
    const a = g.album;
    if (g.section === 'partial') {
      const ok = new Set(playableOf(a).map((tr) => tr.id));
      const missing = referenceTracks().filter((tr) => !ok.has(tr.id));
      const head = el('span', { className: 'rc-group-label', textContent: t('rc.tracksOf', { n: ok.size, total: totalOf(a) }) });
      if (!missing.length) return [head];
      const discs = new Set(missing.map((tr) => tr.disc)).size > 1;
      const label = (tr) => `${discs ? `${tr.disc}-` : ''}${tr.number || '?'}`;
      const list = el('details', { className: 'rc-missing' },
        el('summary', { textContent: t('rc.missing', { list: discs ? missing.map(label).join(', ') : ranges(missing.map((tr) => tr.number)) }) }),
        el('ul', {}, ...missing.map((tr) => el('li', { textContent: `${label(tr)}. ${tr.name}` }))));
      return [head, list];
    }
    if (g.section === 'edition') {
      const link = el('a', { href: localPath(a.url), textContent: t('rc.editionId', { id: a.id }) });
      return [el('span', { className: 'rc-group-label' }, link, ` · ${t('rc.tracksOf', { n: playableOf(a).length, total: totalOf(a) })}`)];
    }
    if (g.section === 'pre') return [el('span', { className: 'rc-group-label', textContent: t('rc.releases', { date: a.releaseDate || '?' }) })];
    if (g.section === 'error') return [el('span', { className: 'rc-group-label ac-error', textContent: [...new Set(g.errors.map((e) => e.replace(/^\w+: /, '')))].join(' · ') })];
    return [];
  }

  /**
   * all：groups() 的结果。地区很多的分组在另有其他内容时默认折叠：值得看的是例外
   * （大多数地区完整可用时看缺的那几个，只在少数地区上架时看那几个；哪里都没有时看「查不到」的提示）
   */
  function renderSection(section, all) {
    const list = all[section];
    const count = list.reduce((n, g) => n + g.ccs.length, 0);
    if (!count) return null;
    const others = SECTIONS.some((s) => s !== section && all[s].length) || section === 'none';
    const open = toggled.has(section) ? toggled.get(section) : !(count > COLLAPSE && others);
    const dot = el('span', { className: 'rc-section-dot' });
    dot.setAttribute('aria-hidden', 'true');
    const chevron = el('span', { className: 'rc-section-chevron', innerHTML: CHEVRON_ICON });
    chevron.setAttribute('aria-hidden', 'true');
    const details = el('details', { className: `rc-section is-${section}`, open },
      el('summary', { className: 'rc-section-head' }, dot, el('span', { textContent: sectionTitle(section, count) }), chevron),
      ...list.map((g) => el('div', { className: 'rc-group' }, ...groupInfo(g), el('div', { className: 'rc-chips' }, ...g.ccs.map(chip)))));
    // 创建时设置 open 也会触发 toggle：只记下与默认不同的（用户点过的）状态
    details.addEventListener('toggle', () => { if (details.open !== open) toggled.set(section, details.open); });
    return details;
  }

  /** 查过的地区都没有时：查了所有地区则提示可能已下架或换了 ID，否则建议查所有地区；都给出按专辑名搜索的链接 */
  function notFound() {
    const name = meta().name || slug.replace(/-/g, ' ');
    return el('div', { className: 'rc-empty' },
      el('p', { textContent: state.run.all ? t('rc.nowhere') : t('rc.notInMain', { n: state.run.total }) }),
      name ? el('p', {}, el('a', { href: `/?q=${encodeURIComponent(name)}`, textContent: t('rc.search', { name }) })) : null);
  }

  let scheduled = false;
  function render() {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => { scheduled = false; renderNow(); });
  }

  function renderNow() {
    if (!dialog.isConnected) return;
    const m = meta();
    title.textContent = t('rc.title', { name: m.name || t('ac.id.album', { id }) });
    sub.textContent = m.artistName || '';
    const src = artUrl(m.artwork, 112);
    art.hidden = !src;
    if (src && art.getAttribute('src') !== src) art.src = src;
    const run = state.run;
    metaLine.textContent = [m.upc && `UPC ${m.upc}`, t('ac.id.album', { id }),
      run && run.finished && t('ac.ranAt', { time: dateTime(new Date(run.started)), s: Math.max(1, Math.round((run.finished - run.started) / 1000)) })].filter(Boolean).join(' · ');

    // wrapper-lite 账号地区的结论放在最上面：下载与无损播放都要经过它们
    keyLine.replaceChildren(...(wrapperRegions.length ? [el('span', { className: 'rc-key-label', textContent: t('rc.wrapper') }),
      ...wrapperRegions.map((cc) => {
        const s = shortStatus(cc);
        const node = chip(cc);
        node.append(el('span', { className: `rc-key-status is-${s.kind}`, textContent: s.text }));
        if (s.title) node.title = s.title;
        return node;
      })] : []));
    keyLine.hidden = !wrapperRegions.length;

    const g = groups();
    const done = state.results.size;
    const counts = SECTIONS.map((s) => [s, g[s].reduce((n, x) => n + x.ccs.length, 0)]).filter(([, n]) => n);
    const tally = counts.map(([s, n]) => t(`rc.count.${s}`, { n })).join(' · ');
    const total = run ? run.total : 0;
    const names = (list) => list.map((cc) => regionName(cc, map)).join(AmI18n.lang === 'zh' ? '、' : ', ');
    if (controller) summary.textContent = t('rc.progress', { done, total });
    else if (state.stopped === 'throttled' || state.stopped === 'limited') {
      // Apple 的 429 与本服务器按访问者的限流（--amp-client-rate）分开说明
      summary.textContent = t(state.stopped === 'throttled' ? 'rc.throttled' : 'rc.limited', { n: total - done, s: state.retryAfter || 60 });
    } else if (state.stopped === 'stopped') summary.textContent = `${t('rc.stoppedAt', { done, total })}${tally ? ` · ${tally}` : ''}`;
    else if (run) summary.textContent = tally;
    // 开始前说明要查哪些地区
    else summary.textContent = allBox.checked ? t('rc.scopeAll', { n: everywhere.length }) : t('rc.scope', { n: main.length, list: names(main) });
    summary.classList.toggle('is-bad', !controller && (state.stopped === 'throttled' || state.stopped === 'limited'));

    const sections = SECTIONS.map((s) => renderSection(s, g)).filter(Boolean);
    const found = SECTIONS.some((s) => s !== 'none' && s !== 'error' && g[s].length);
    const complete = !controller && run && done === total;
    body.replaceChildren(...(complete && !found ? [notFound()] : []), ...sections);
    body.hidden = !run;

    runBtn.textContent = controller ? t('ac.stop') : done ? t('ac.rerun') : t('ac.start');
    allBox.disabled = !!controller;
    progressBar.hidden = !controller;
    if (controller) {
      const pct = total ? Math.min(100, Math.round((done / total) * 100)) : 0;
      progressFill.style.width = `${pct}%`;
    }
    shell.setLightDismiss(!controller);
    dialog.dataset.state = controller ? 'running' : run && run.finished ? 'done' : 'idle';
    copy.disabled = !done;
  }

  async function start() {
    controller = new AbortController();
    const { signal } = controller;
    const list = scope();
    Object.assign(state, { results: new Map(), run: { started: Date.now(), finished: null, total: list.length, all: allBox.checked }, stopped: null, retryAfter: 0 });
    toggled.clear();
    render();
    // 逐个地区依次请求，不并发
    for (const cc of list) {
      if (signal.aborted) break;
      try {
        state.results.set(cc, await query(cc, id, signal));
      } catch (error) {
        if (signal.aborted) break;
        if (error.status === 429) {
          // 限流：停下，继续只会延长冷却。Apple 的 429 由服务端转成「Apple rate limited this server」，
          // 其余是本服务器按访问者的限流（limit.rs）
          Object.assign(state, { stopped: /apple/i.test(error.message) ? 'throttled' : 'limited', retryAfter: error.retryAfter });
          break;
        }
        state.results.set(cc, { album: null, error: error.message || String(error) });
      }
      render();
    }
    if (controller && controller.signal === signal) controller = null;
    state.run.finished = Date.now();
    render();
  }

  function stop() {
    if (!controller) return;
    controller.abort(new DOMException('region check stopped', 'AbortError'));
    controller = null;
    state.stopped = 'stopped';
    if (state.run) state.run.finished = Date.now();
    render();
  }

  /** 纯文字报告：每组一行地区代码 */
  function report() {
    const m = meta();
    const g = groups();
    const lines = [`${t('rc.title', { name: m.name || '' })}${m.artistName ? ` — ${m.artistName}` : ''}`,
      [m.upc && `UPC ${m.upc}`, t('ac.id.album', { id }), state.run && t('ac.checkedAt', { date: dateTime(new Date(state.run.started)) })].filter(Boolean).join(' · ')];
    if (wrapperRegions.length) lines.push(`${t('rc.wrapper')} ${wrapperRegions.map((cc) => `${cc.toUpperCase()} ${shortStatus(cc).text}`).join(', ')}`);
    for (const s of SECTIONS) {
      for (const x of g[s]) {
        const info = groupInfo(x).map((n) => (n.tagName === 'DETAILS' ? n.querySelector('summary').textContent : n.textContent)).join(' · ');
        lines.push(`${t(`rc.section.${s}`, { n: x.ccs.length })}${info ? ` ${info}` : ''}: ${x.ccs.map((cc) => cc.toUpperCase()).join(', ')}`);
      }
    }
    if (controller || state.stopped) lines.push(summary.textContent);
    return lines.join('\n');
  }

  // 点地区标签或版本链接跳到对应的专辑页：先立即关闭对话框，跳转交给 app.mjs 的链接处理
  body.addEventListener('click', (e) => { if (e.target instanceof Element && e.target.closest('a[href]') && !e.defaultPrevented) void shell.close({ immediate: true }); });
  keyLine.addEventListener('click', (e) => { if (e.target instanceof Element && e.target.closest('a[href]')) void shell.close({ immediate: true }); });
  runBtn.addEventListener('click', () => (controller ? stop() : start()));
  close.addEventListener('click', () => { void shell.close(); });
  copy.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(report());
      toast(t('ac.copied'));
    } catch (error) {
      toast(error.message || String(error));
    }
  });

  const help = el('p', { className: 'rc-help', textContent: t('rc.intro') });
  const controls = el('div', { className: 'rc-controls' },
    help,
    el('div', { className: 'ac-options' },
      el('label', { className: 'ac-option', title: t('rc.allHint') }, allBox, el('span', { textContent: t('rc.all', { n: everywhere.length }) }))));
  dialog.append(
    shell.grabber(),
    el('div', { className: 'dl-dialog-head' }, art, el('div', { className: 'dl-dialog-titles' }, title, sub, metaLine), shell.closeButton(t('ac.close'))),
    controls,
    keyLine,
    el('div', { className: 'dl-dialog-tools' }, summary, progressBar),
    body,
    el('div', { className: 'dl-dialog-foot' }, copy, close, runBtn));
  document.body.append(dialog);
  renderNow();
  dialog.showModal();
  // 不自动开始（按「开始检测」）；本页会话内查过的直接显示上次的结果
  runBtn.focus();
  return dialog;
}
