// 「区域检测」对话框：专辑页「更多」菜单、本地区曲目不全或专辑加载失败时的提示打开，查询这张专辑在各地区能否播放。
//
// 每个地区一个请求：/v1/catalog/{cc}/albums?filter[equivalents]=<id>。它返回该地区的同一张专辑，或者 ID 不同的地区版本
// （如 Are You Experienced 在 us / jp / de 是另外的发行），曲目只取 playParams 与编号等少量字段（约 5 KB / 地区）。
// 地区只上架部分曲目时，曲目关系里只有那几首（trackCount 不变），没有 playParams 的曲目同样算不可播放。
// 不带 l：请求地址与语言无关，服务端缓存可在不同访问者之间复用。
//
// amp-api 按出口 IP 限流，服务端遇到 429 后会整体冷却（见 src/amp.rs 的 Cooldown），所以逐个地区依次请求（不并发），
// 收到 429 立即停止，已有结果保留，之后可以接着查。打开后不自动开始；默认只查主要地区（wrapper-lite 账号地区、页面地区、
// 主地区、收藏地区），切到「所有地区」才查其余约 170 个（查过的不再请求）。
// 结果按「部分 / 其他版本 / 预售 / 完整 / 不可用 / 出错」分组，情况相同的地区合在一起；本页会话内记住每张专辑最近一次的结果。
import { artUrl } from '../amp.mjs';
import { prepareModal, CHEVRON_ICON } from './dialog-shell.mjs';

const { AmI18n } = window;
const { t } = AmI18n;

/** 完整 / 不可用的地区超过这么多、且另有其他内容时默认折叠（见 sectionNode） */
const COLLAPSE = 12;
/** 查过的地区超过这么多时显示搜索框 */
const SEARCHABLE = 30;
/** 结果保留多久，期间再次打开直接显示 */
const CACHE_MS = 30 * 60 * 1000;
const FIELDS = {
  'fields[albums]': 'name,artistName,artwork,url,upc,trackCount,isPrerelease,releaseDate,playParams,tracks',
  'fields[songs]': 'name,trackNumber,discNumber,playParams',
  'fields[music-videos]': 'name,trackNumber,discNumber,playParams',
};
/** 显示顺序：例外在前，大多数地区所在的「完整」与「不可用」在后 */
const SECTIONS = ['partial', 'edition', 'pre', 'full', 'none', 'error'];
const COPY_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="11" height="11" rx="2.5"/><path d="M5.5 15A1.5 1.5 0 0 1 4 13.5v-8A1.5 1.5 0 0 1 5.5 4h8A1.5 1.5 0 0 1 15 5.5"/></svg>';
const CHECK_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7.5"/></svg>';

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
 * toast(message)：底部提示。地区是普通的站内链接，由 app.mjs 的链接处理跳转
 *
 * 界面自上而下：范围切换 → 结论与状态比例条（检测中兼作进度，下方图例可筛选）→ 结果列表 → 操作按钮。
 * 每个地区只出现一次：wrapper-lite 账号地区逐行列在最前，其余按状态分组。
 */
export async function openRegionCheckDialog({ id, country, resource = null, tracks = [], slug = '', toast }) {
  const map = await AmI18n.storefronts();
  if (!map) throw new Error(t('rc.noStorefronts'));
  const wrapperRegions = AmI18n.regions.filter((cc) => map[cc]);
  // 主要地区：wrapper-lite 账号地区、页面地区、主地区、收藏地区；切到「所有地区」时其余按代码排在后面
  const main = [...new Set([...wrapperRegions, country, AmI18n.storefront, ...AmI18n.favorites])].filter((cc) => map[cc]);
  const everywhere = [...new Set([...main, ...Object.keys(map).sort()])];

  const saved = cache.get(id);
  const fresh = saved && saved.run && saved.run.finished && Date.now() - saved.run.finished < CACHE_MS;
  const state = fresh ? saved : { results: new Map(), run: null, stopped: null };
  cache.set(id, state);
  let controller = null;
  // 范围默认为主要地区，不记住选择（所有地区约 170 个请求，逐个查要一两分钟）；有缓存的结果时恢复那次的范围
  let all = !!(state.run && state.run.all);
  const scope = () => (all ? everywhere : main);
  /** 图例选中的状态（只看这一类），null 为全部 */
  let filter = null;
  /** 用户展开 / 折叠过的分组，与展开了缺少曲目的组（重绘后保持） */
  const toggled = new Map();
  const expanded = new Set();

  const dialog = el('dialog', { className: 'dl-dialog rc-dialog' });
  dialog.setAttribute('aria-labelledby', 'rc-dialog-title');
  const shell = prepareModal(dialog, { lightDismiss: true, onBeforeClose: stop });
  const art = el('img', { className: 'dl-dialog-art', alt: '' });
  const title = el('span');
  const sub = el('p', { className: 'dl-dialog-sub' });
  const copy = el('button', { type: 'button', className: 'dlg-close rc-copy', title: t('ac.copy'), innerHTML: COPY_ICON });
  copy.setAttribute('aria-label', t('ac.copy'));

  const scopeInput = (value) => {
    const input = el('input', { type: 'radio', name: 'rc-scope', value: value ? 'all' : 'main', checked: all === value });
    input.addEventListener('change', () => { if (input.checked) setScope(value); });
    return input;
  };
  const mainInput = scopeInput(false);
  const allInput = scopeInput(true);
  const scopeItem = (input, label, count) => el('label', { className: 'rc-seg-item' }, input,
    el('span', { textContent: label }), el('span', { className: 'rc-seg-count', textContent: count }));
  const scopeBar = el('div', { className: 'rc-seg' },
    scopeItem(mainInput, t('rc.main'), main.length), scopeItem(allInput, t('rc.all'), everywhere.length));
  scopeBar.setAttribute('role', 'radiogroup');
  scopeBar.setAttribute('aria-label', t('rc.scopeLabel'));

  const summary = el('p', { className: 'rc-summary', role: 'status' });
  const bar = el('div', { className: 'rc-bar' });
  bar.setAttribute('aria-hidden', 'true');
  const legend = el('div', { className: 'rc-legend' });
  const search = el('input', { type: 'search', className: 'rc-search', placeholder: t('rc.find'), autocomplete: 'off', spellcheck: false });
  search.setAttribute('aria-label', t('rc.find'));
  search.addEventListener('input', () => renderNow());
  const overview = el('div', { className: 'rc-overview' }, summary, bar, legend, search);

  const body = el('div', { className: 'rc-body' });
  const rerun = el('button', { type: 'button', className: 'dl-dialog-cancel rc-rerun', textContent: t('ac.rerun') });
  const runBtn = el('button', { type: 'button', className: 'dl-dialog-start' });

  function setScope(value) {
    all = value;
    mainInput.checked = !value;
    allInput.checked = value;
    filter = null;
    search.value = '';
    renderNow();
    body.scrollTop = 0;
  }

  /** 标题等信息：页面的专辑，加载失败时取查到的第一个同 ID 专辑（没有时取任一版本） */
  function meta() {
    if (resource && resource.attributes) {
      const a = resource.attributes;
      return { name: a.name, artistName: a.artistName, artwork: a.artwork, upc: a.upc };
    }
    const found = [...state.results.values()].map((r) => r.album).filter(Boolean);
    return found.find((a) => a.id === id) || found[0] || { name: slug.replace(/-/g, ' '), artistName: '', artwork: null, upc: '' };
  }

  /** UPC、ID 与检测时间（列表末尾与报告用） */
  const metaText = () => {
    const run = state.run;
    return [meta().upc && `UPC ${meta().upc}`, t('ac.id.album', { id }),
      run && run.finished && t('ac.ranAt', { time: dateTime(new Date(run.started)), s: Math.max(1, Math.round(run.elapsed / 1000)) })].filter(Boolean).join(' · ');
  };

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

  /** 把地区归入各分组：section → [{ key, ccs, album, errors }]，地区按名称排序 */
  function groups(ccs) {
    const out = Object.fromEntries(SECTIONS.map((s) => [s, new Map()]));
    for (const cc of ccs) {
      const r = state.results.get(cc);
      if (!r) continue;
      const c = classify(r, id);
      const g = out[c.section].get(c.key) || { key: c.key, section: c.section, album: c.album, ccs: [], errors: [] };
      g.ccs.push(cc);
      if (r.error) g.errors.push(r.error);
      out[c.section].set(c.key, g);
    }
    const byName = (a, b) => regionName(a, map).localeCompare(regionName(b, map), locale());
    return Object.fromEntries(SECTIONS.map((s) => [s, [...out[s].values()]
      .map((g) => ({ ...g, ccs: g.ccs.sort(byName) }))
      .sort((a, b) => b.ccs.length - a.ccs.length)]));
  }
  const countOf = (list) => list.reduce((n, g) => n + g.ccs.length, 0);

  /** 部分可用的专辑缺哪些曲目：{ text, items }，不缺（或对不上曲目）时为 null */
  function missingOf(album) {
    const ok = new Set(playableOf(album).map((tr) => tr.id));
    const missing = referenceTracks().filter((tr) => !ok.has(tr.id));
    if (!missing.length) return null;
    const discs = new Set(missing.map((tr) => tr.disc)).size > 1;
    const label = (tr) => `${discs ? `${tr.disc}-` : ''}${tr.number || '?'}`;
    return {
      text: t('rc.missing', { list: discs ? missing.map(label).join(', ') : ranges(missing.map((tr) => tr.number)) }),
      items: missing.map((tr) => `${label(tr)}. ${tr.name}`),
    };
  }

  /** 一组的说明文字：曲目数、版本 ID、发行日期或错误信息 */
  function noteOf(g) {
    const a = g.album;
    if (g.section === 'partial') return t('rc.tracksOf', { n: playableOf(a).length, total: totalOf(a) });
    if (g.section === 'edition') return `${t('rc.editionId', { id: a.id })} · ${t('rc.tracksOf', { n: playableOf(a).length, total: totalOf(a) })}`;
    if (g.section === 'pre') return t('rc.releases', { date: a.releaseDate || '?' });
    if (g.section === 'error') return [...new Set(g.errors)].join(' · ');
    return '';
  }

  /** 可展开的缺少曲目；key 用来在重绘后保持展开 */
  function missingNode(album, key) {
    const missing = missingOf(album);
    if (!missing) return null;
    const head = el('summary', { textContent: missing.text });
    head.dataset.focus = `missing:${key}`;
    head.addEventListener('click', () => { if (expanded.has(key)) expanded.delete(key); else expanded.add(key); });
    return el('details', { className: 'rc-missing', open: expanded.has(key) }, head,
      el('ul', {}, ...missing.items.map((text) => el('li', { textContent: text }))));
  }

  /** 一个地区的简短结论（账号地区一栏与报告用） */
  function shortStatus(cc) {
    const r = state.results.get(cc);
    if (!r) return { section: 'pending', text: controller ? t('rc.short.waiting') : t('rc.short.unchecked') };
    const c = classify(r, id);
    const n = c.album ? `${playableOf(c.album).length}/${totalOf(c.album)}` : '';
    if (c.section === 'partial') return { section: 'partial', text: t('rc.short.partial', { n }) };
    return { section: c.section, text: t(`rc.short.${c.section}`, { n }) };
  }

  /** 一个地区：查到专辑时链接到该地区的专辑页（地址各地区不同），否则是普通文字；extra 接在名称后面 */
  function regionNode(cc, className, ...extra) {
    const r = state.results.get(cc);
    const href = r && r.album ? localPath(r.album.url) : '';
    const code = el('span', { className: 'rc-code', textContent: cc.toUpperCase() });
    code.setAttribute('aria-hidden', 'true');
    const node = el(href ? 'a' : 'div', { className, title: `${cc.toUpperCase()} · ${map[cc].name}` },
      code, el('span', { className: 'rc-name', textContent: regionName(cc, map) }),
      cc === country ? el('span', { className: 'rc-current', textContent: t('rc.current') }) : null, ...extra);
    node.dataset.cc = cc;
    if (href) {
      node.href = href;
      node.dataset.focus = `cc:${cc}`;
    }
    return node;
  }

  function dot() {
    const node = el('span', { className: 'rc-dot' });
    node.setAttribute('aria-hidden', 'true');
    return node;
  }
  function chevron(className) {
    const node = el('span', { className, innerHTML: CHEVRON_ICON });
    node.setAttribute('aria-hidden', 'true');
    return node;
  }

  /** wrapper-lite 账号地区：下载与无损播放都要经过它们，逐行写明结论 */
  function accountNode(ccs) {
    return el('section', { className: 'rc-account' },
      el('h3', { className: 'rc-heading', textContent: t('rc.wrapper') }),
      ...ccs.map((cc) => {
        const s = shortStatus(cc);
        const r = state.results.get(cc);
        const c = r && classify(r, id);
        const row = regionNode(cc, 'rc-row', el('span', { className: 'rc-status' }, dot(), el('span', { textContent: s.text })));
        if (row.href) row.append(chevron('rc-go'));
        let detail = null;
        if (c && c.section === 'partial') detail = missingNode(c.album, `account:${cc}`);
        else if (c && c.section === 'edition') detail = el('p', { className: 'rc-note', textContent: t('rc.editionId', { id: c.album.id }) });
        else if (c && c.section === 'pre') detail = el('p', { className: 'rc-note', textContent: noteOf(c) });
        else if (c && c.section === 'error') detail = el('p', { className: 'rc-note', textContent: r.error });
        return el('div', { className: `rc-account-item is-${s.section}` }, row, detail);
      }));
  }

  /** 完整 / 不可用的地区很多、且另有其他内容时默认折叠：值得看的是例外；筛选或搜索时总是展开 */
  function sectionNode(section, list, others) {
    const count = countOf(list);
    const forced = !!(filter || search.value.trim());
    const byDefault = !((section === 'full' || section === 'none') && count > COLLAPSE && others);
    const open = forced || (toggled.has(section) ? toggled.get(section) : byDefault);
    const head = el('summary', { className: 'rc-section-head' }, dot(),
      el('span', { textContent: t(`rc.section.${section}`) }), el('span', { className: 'rc-count', textContent: count }), chevron('rc-section-chevron'));
    head.dataset.focus = `section:${section}`;
    const details = el('details', { className: `rc-section is-${section}`, open }, head,
      ...list.map((g) => {
        const note = noteOf(g);
        const label = note ? el('p', { className: 'rc-note', textContent: note }) : null;
        return el('div', { className: 'rc-group' }, label, g.section === 'partial' ? missingNode(g.album, g.key) : null,
          el('div', { className: 'rc-grid' }, ...g.ccs.map((cc) => regionNode(cc, 'rc-cell'))));
      }));
    head.addEventListener('click', () => { if (!forced) toggled.set(section, !details.open); });
    return details;
  }

  /** 开始前：说明与将要检测的地区 */
  function introNode() {
    const names = main.map((cc) => regionName(cc, map)).join(AmI18n.lang === 'zh' ? '、' : ', ');
    return el('div', { className: 'rc-intro' },
      el('p', { textContent: t('rc.intro') }),
      el('p', { className: 'rc-scope', textContent: all ? t('rc.scopeAll', { n: everywhere.length }) : t('rc.scope', { list: names }) }));
  }

  /** 查过的地区都没有时：主要地区没有则可改查所有地区，所有地区都没有则可能已下架或换了 ID；都给出按专辑名搜索的链接 */
  function notFound() {
    const name = meta().name || slug.replace(/-/g, ' ');
    const more = !all && everywhere.length > main.length ? el('button', { type: 'button', className: 'dl-dialog-cancel', textContent: t('rc.tryAll') }) : null;
    if (more) more.addEventListener('click', () => { setScope(true); void start(); runBtn.focus(); });
    return el('div', { className: 'rc-empty' },
      el('p', { textContent: all ? t('rc.nowhere') : t('rc.notInMain') }),
      more,
      name ? el('p', {}, el('a', { href: `/?q=${encodeURIComponent(name)}`, textContent: t('rc.search', { name }) })) : null);
  }

  /** 当前范围内还没有结论的地区（没查过或上次出错） */
  const pendingOf = (ccs) => ccs.filter((cc) => !state.results.has(cc) || state.results.get(cc).error);

  let scheduled = false;
  function render() {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => { scheduled = false; renderNow(); });
  }

  function renderNow() {
    if (!dialog.isConnected) return;
    // 重绘会换掉列表与图例的节点：记下焦点所在，画完放回去
    const focused = document.activeElement && dialog.contains(document.activeElement) ? document.activeElement.dataset.focus : '';

    const m = meta();
    title.textContent = m.name || t('ac.id.album', { id });
    sub.textContent = [t('rc.button'), m.artistName].filter(Boolean).join(' · ');
    const src = artUrl(m.artwork, 112);
    art.hidden = !src;
    if (src && art.getAttribute('src') !== src) art.src = src;

    const ccs = scope();
    const done = ccs.filter((cc) => state.results.has(cc)).length;
    const left = ccs.length - done;
    const pending = pendingOf(ccs);
    const g = groups(ccs);
    const counts = SECTIONS.map((s) => [s, countOf(g[s])]).filter(([, n]) => n);
    if (filter && !countOf(g[filter])) filter = null;
    const limited = !controller && left > 0 && (state.stopped === 'throttled' || state.stopped === 'limited');

    // 结论
    overview.hidden = !controller && !done && !limited;
    if (controller) summary.textContent = t('rc.progress', { done, total: ccs.length });
    // Apple 的 429 与本服务器按访问者的限流（--amp-client-rate）分开说明
    else if (limited) summary.textContent = t(state.stopped === 'throttled' ? 'rc.throttled' : 'rc.limited', { n: left, s: state.retryAfter || 60 });
    else if (left) summary.textContent = t('rc.checkedOf', { done, total: ccs.length });
    else summary.textContent = t('rc.result', { n: countOf(g.full), total: ccs.length });
    summary.classList.toggle('is-bad', limited);

    // 比例条：每类一段，没查的部分留空，所以检测中也是进度
    const segment = (kind, n) => {
      const node = el('i', { className: `is-${kind}` });
      node.style.flexGrow = n;
      return node;
    };
    bar.replaceChildren(...counts.map(([s, n]) => segment(s, n)), ...(left ? [segment('pending', left)] : []));
    legend.hidden = !counts.length;
    legend.replaceChildren(...counts.map(([s, n]) => {
      const node = el('button', { type: 'button', className: `rc-pill is-${s}` }, dot(),
        el('span', { textContent: t(`rc.count.${s}`) }), el('span', { className: 'rc-count', textContent: n }));
      node.setAttribute('aria-pressed', String(filter === s));
      node.dataset.focus = `pill:${s}`;
      node.addEventListener('click', () => { filter = filter === s ? null : s; renderNow(); body.scrollTop = 0; });
      return node;
    }));
    search.hidden = done <= SEARCHABLE && !search.value;

    // 列表
    const words = search.value.trim().toLowerCase();
    const matches = (cc) => !words || cc === words || regionName(cc, map).toLowerCase().includes(words) || map[cc].name.toLowerCase().includes(words);
    const visible = (cc) => matches(cc) && (!filter || shortStatus(cc).section === filter);
    const started = !!(controller || done);
    const nodes = [];
    if (!started) nodes.push(introNode());
    else {
      if (!controller && !left && g.none.length && counts.length === 1) nodes.push(notFound());
      const account = wrapperRegions.filter(visible);
      if (account.length) nodes.push(accountNode(account));
      const rest = groups(ccs.filter((cc) => !wrapperRegions.includes(cc) && visible(cc)));
      const shown = SECTIONS.filter((s) => rest[s].length);
      if (account.length && shown.length) nodes.push(el('h3', { className: 'rc-heading', textContent: t('rc.others') }));
      nodes.push(...shown.map((s) => sectionNode(s, rest[s], counts.length > 1)));
      if (words && !account.length && !shown.length) nodes.push(el('p', { className: 'rc-nomatch', textContent: t('rc.noMatch') }));
      if (!controller) nodes.push(el('p', { className: 'rc-meta', textContent: metaText() }));
    }
    body.replaceChildren(...nodes);

    // 按钮：没查过 → 开始；检测中 → 停止；还有没查的（换了范围、停止、限流或出错）→ 继续，另可重新检测；查完 → 重新检测
    const more = !controller && done > 0 && pending.length > 0;
    if (controller) runBtn.textContent = t('ac.stop');
    else if (more) runBtn.textContent = left ? t('rc.continue', { n: pending.length }) : t('rc.retry', { n: pending.length });
    else runBtn.textContent = done ? t('ac.rerun') : t('ac.start');
    const primary = !controller && (more || !done);
    runBtn.classList.toggle('dl-dialog-start', primary);
    runBtn.classList.toggle('dl-dialog-cancel', !primary);
    rerun.hidden = !more;
    mainInput.disabled = allInput.disabled = !!controller;
    copy.hidden = !done;
    shell.setLightDismiss(!controller);
    dialog.dataset.state = controller ? 'running' : done ? 'done' : 'idle';

    if (focused) {
      const next = dialog.querySelector(`[data-focus="${CSS.escape(focused)}"]`);
      if (next && next !== document.activeElement) next.focus({ preventScroll: true });
    }
  }

  /** 检测当前范围：默认只查还没有结论的地区（换范围、停止或限流后接着查），restart 时清空重来 */
  async function start({ restart = false } = {}) {
    controller = new AbortController();
    const { signal } = controller;
    if (restart || !state.run) {
      Object.assign(state, { results: new Map(), run: { elapsed: 0 } });
      toggled.clear();
      expanded.clear();
      filter = null;
      search.value = '';
    }
    const list = pendingOf(scope());
    for (const cc of list) state.results.delete(cc);
    const { run } = state;
    Object.assign(run, { started: Date.now(), finished: null, all });
    Object.assign(state, { stopped: null, retryAfter: 0 });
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
    // 已被 stop() 结束（之后可能又开始了新的一轮）时不再改状态
    if (!controller || controller.signal !== signal) return;
    controller = null;
    finish(run);
  }

  function finish(run) {
    run.finished = Date.now();
    run.elapsed += run.finished - run.started;
    render();
  }

  function stop() {
    if (!controller) return;
    controller.abort(new DOMException('region check stopped', 'AbortError'));
    controller = null;
    state.stopped = 'stopped';
    finish(state.run);
  }

  /** 纯文字报告：每组一行地区代码 */
  function report() {
    const m = meta();
    const g = groups(scope());
    const lines = [`${t('rc.title', { name: m.name || '' })}${m.artistName ? ` — ${m.artistName}` : ''}`, metaText()];
    if (wrapperRegions.length) lines.push(`${t('rc.wrapper')}: ${wrapperRegions.map((cc) => `${cc.toUpperCase()} ${shortStatus(cc).text}`).join(', ')}`);
    for (const s of SECTIONS) {
      for (const x of g[s]) {
        const missing = s === 'partial' ? missingOf(x.album) : null;
        const info = [noteOf(x), missing && missing.text].filter(Boolean).join(' · ');
        lines.push(`${t(`rc.section.${s}`)} (${x.ccs.length})${info ? ` ${info}` : ''}: ${x.ccs.map((cc) => cc.toUpperCase()).join(', ')}`);
      }
    }
    if (scope().some((cc) => !state.results.has(cc))) lines.push(summary.textContent);
    return lines.join('\n');
  }

  // 点地区跳到对应的专辑页：先立即关闭对话框，跳转交给 app.mjs 的链接处理
  body.addEventListener('click', (e) => { if (e.target instanceof Element && e.target.closest('a[href]') && !e.defaultPrevented) void shell.close({ immediate: true }); });
  runBtn.addEventListener('click', () => {
    if (controller) stop();
    else void start({ restart: !pendingOf(scope()).length });
  });
  rerun.addEventListener('click', () => { void start({ restart: true }); runBtn.focus(); });
  let copiedTimer = 0;
  copy.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(report());
      // 底部提示会被模态遮罩盖住，按钮上同时给出反馈
      copy.innerHTML = CHECK_ICON;
      clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => { copy.innerHTML = COPY_ICON; }, 1600);
      toast(t('ac.copied'));
    } catch (error) {
      toast(error.message || String(error));
    }
  });

  dialog.append(
    shell.grabber(),
    el('div', { className: 'dl-dialog-head' }, art,
      el('div', { className: 'dl-dialog-titles' }, el('h2', { className: 'dl-dialog-title', id: 'rc-dialog-title' }, title), sub),
      copy, shell.closeButton(t('ac.close'))),
    scopeBar,
    overview,
    body,
    el('div', { className: 'dl-dialog-foot' }, rerun, runBtn));
  document.body.append(dialog);
  renderNow();
  dialog.showModal();
  // 不自动开始（按「开始检测」）；本页会话内查过的直接显示上次的结果
  runBtn.focus();
  return dialog;
}
