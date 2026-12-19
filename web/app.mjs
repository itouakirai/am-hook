// 单页应用的前端路由（与 music.apple.com 相同）：文档只加载一次，播放条、音频与歌词界面常驻，
// 站内链接与搜索表单由这里接管，用 history.pushState 改地址并切换页面视图，跳转页面时播放不中断。
//
// 页面视图在 /assets/views/ 下：<name>.html 是页面内容，<name>.mjs 导出
//   bodyClass：页面对应的 body 类名（样式按它区分页面）；styles：页面额外需要的样式表（可省略）；
//   mount(ctx)：挂载页面，ctx 见 render()。页面注册到 window / document 上的监听都带 ctx.signal，
//   离开页面时 signal 中止，监听随之移除。

import * as library from '/assets/library.mjs';
import { newPlaylist, newFolder, playlistName, folderName, LIB_ICON } from '/assets/views/library-ui.mjs';
import { openMenu, createActions, nowPlayingTarget, songTarget } from '/assets/views/actions.mjs';
import { prefs, playbackFor, onNetworkChange, getRosellaPhrtf } from '/assets/prefs.mjs';
import { artworkTemplate } from '/assets/amp.mjs';

const { AmPlayer, useJocSettings, usePlaybackSettings } = window.AmHook;
const { AmI18n, AmWrapper } = window;
const { t } = AmI18n;
AmI18n.apply();

const $ = (id) => document.getElementById(id);
const viewRoot = $('view');

const styles = new Map();
/** 样式表按需加载并保留：页面视图与歌词界面、下载中心 / 对话框共用 */
function stylesheet(href) {
  if (!styles.has(href)) {
    const link = Object.assign(document.createElement('link'), { rel: 'stylesheet', href });
    styles.set(href, new Promise((resolve) => {
      link.onload = resolve;
      link.onerror = resolve;
    }));
    document.head.append(link);
  }
  return styles.get(href);
}

/* ---------- 路由：与服务端（src/links.rs 的 parse_*_link 与 is_editorial_link）识别的页面地址相同 ---------- */
const PAGES = [
  ['song', /^https:\/\/music\.apple\.com\/[a-z]{2}\/song\/[^/?#]+\/[0-9]+(?:[/?#]|$)/],
  ['mv', /^https:\/\/music\.apple\.com\/[a-z]{2}\/music-video\/[^/?#]+\/[0-9]+(?:[/?#]|$)/],
  // 艺人上传的视频（官网 post 页）与 MV 共用页面视图
  ['post', /^https:\/\/music\.apple\.com\/[a-z]{2}\/post\/(?:[^/?#]+\/)?[0-9]+(?:[/?#]|$)/],
  ['album', /^https:\/\/music\.apple\.com\/[a-z]{2}\/album\/(?:[^/?#]+\/)?[0-9]+(?:[/?#]|$)/],
  ['playlist', /^https:\/\/music\.apple\.com\/[a-z]{2}\/playlist\/(?:[^/?#]+\/)?pl\.[0-9A-Za-z_-]+(?:[/?#]|$)/],
  // 艺人页区块的「查看全部」（官网 ArtistDetailSeeAllPageIntent：…/{id}/see-all?section=<区块>，或 …/{id}/<区块>），排在艺人页之前
  ['artist-see-all', /^https:\/\/music\.apple\.com\/[a-z]{2}\/artist\/[^/?#]+\/[0-9]+\/(?:see-all|top-songs|featured-albums|full-albums|singles|live-albums|compilation-albums|appears-on-albums|featured-on-albums|playlists|music-videos|top-music-videos|more-to-see|similar-artists)\/?$/],
  ['artist', /^https:\/\/music\.apple\.com\/[a-z]{2}\/artist\/(?:[^/?#]+\/)?[0-9]+(?:[/?#]|$)/],
  // 编辑页（与 src/links.rs 的 is_editorial_link 相同）：新发现（官网 /{cc}/new）、room、multi-room、grouping 与 curator
  ['new', /^https:\/\/music\.apple\.com\/[a-z]{2}\/new\/?$/],
  // 排行榜（官网 /{cc}/new/top-charts）与各榜单的「查看全部」
  ['charts', /^https:\/\/music\.apple\.com\/[a-z]{2}\/new\/top-charts(?:\/(?:songs|playlists|albums|music-videos|city-charts|daily-global-top-charts))?\/?$/],
  ['editorial', /^https:\/\/music\.apple\.com\/[a-z]{2}\/(?:room|multi-room|grouping)\/[0-9]+(?:[/?#]|$)/],
  ['editorial', /^https:\/\/music\.apple\.com\/[a-z]{2}\/curator\/(?:[^/?#]+\/)?[0-9]+(?:[/?#]|$)/],
  // 广播（官网 /{cc}/radio）与电台（编辑 / 直播电台 ra.<数字>，个人电台 ra.u-<…>）
  ['radio', /^https:\/\/music\.apple\.com\/[a-z]{2}\/radio\/?(?:[?#]|$)/],
  // 为你推荐（官网 /{cc}/home，内容随 media-user-token 的账号而定）
  ['for-you', /^https:\/\/music\.apple\.com\/[a-z]{2}\/home\/?(?:[?#]|$)/],
  ['station', /^https:\/\/music\.apple\.com\/[a-z]{2}\/station\/(?:[^/?#]+\/)?ra\.[0-9A-Za-z._-]+?\/?(?:[?#]|$)/],
];

/** 页面名 → 视图文件（/assets/views/<file>.html / .mjs）：新发现与各编辑页共用 browse 视图，其余同名 */
const VIEW_FILES = { new: 'browse', charts: 'browse', editorial: 'browse', radio: 'browse', 'for-you': 'browse', 'artist-see-all': 'browse', post: 'mv' };
/**
 * 视图文件 → [页面内容地址, 加载页面脚本]。地址逐个写全，不用模板拼接：服务端与 build-static 会把
 * 资源地址换成带内容哈希的地址（见 src/assets.rs），只能替换完整的字面量。
 */
const VIEWS = {
  home: ['/assets/views/home.html', () => import('/assets/views/home.mjs')],
  song: ['/assets/views/song.html', () => import('/assets/views/song.mjs')],
  mv: ['/assets/views/mv.html', () => import('/assets/views/mv.mjs')],
  album: ['/assets/views/album.html', () => import('/assets/views/album.mjs')],
  playlist: ['/assets/views/playlist.html', () => import('/assets/views/playlist.mjs')],
  artist: ['/assets/views/artist.html', () => import('/assets/views/artist.mjs')],
  browse: ['/assets/views/browse.html', () => import('/assets/views/browse.mjs')],
  library: ['/assets/views/library.html', () => import('/assets/views/library.mjs')],
  'library-playlist': ['/assets/views/library-playlist.html', () => import('/assets/views/library-playlist.mjs')],
  settings: ['/assets/views/settings.html', () => import('/assets/views/settings.mjs')],
  station: ['/assets/views/station.html', () => import('/assets/views/station.mjs')],
};
/** 跟随主地区的排行榜路径（与 src/links.rs 的 is_charts_path 相同） */
const CHARTS_PATH = /^\/new\/top-charts(?:\/(?:songs|playlists|albums|music-videos|city-charts|daily-global-top-charts))?\/?$/;
/** 为你推荐与区块的「查看全部」（与 src/links.rs 的 is_for_you_path 相同） */
const FOR_YOU_PATH = /^\/home(?:\/see-all\/[0-9A-Za-z._-]{1,128})?\/?$/;
/** 资料库（与 src/links.rs 的 is_library_path 相同）：各分类与本地歌单，数据只在浏览器中 */
const LIBRARY_PATH = /^\/library(?:\/(?:recently-added|albums|songs|music-videos|all-playlists|artists(?:\/[^/?#]+)?|playlist-folder\/f\.[0-9A-Za-z_-]+))?\/?$/;
/** 本地歌单与「喜爱的歌曲」 */
const LIBRARY_PLAYLIST_PATH = /^\/library\/(?:playlist\/p\.[0-9A-Za-z_-]+|favorite-songs)\/?$/;

/** 地址对应的页面名；不是站内页面时为 null（交给浏览器正常跳转）。与服务端一样匹配未解码的路径 */
function route(url) {
  if (url.origin !== location.origin) return null;
  if (url.pathname === '/') return 'home';
  // 「新发现」（跟随主地区）
  if (url.pathname === '/new') return 'new';
  // 广播（跟随主地区，与 src/links.rs 的 is_radio_path 相同）
  if (/^\/radio\/?$/.test(url.pathname)) return 'radio';
  if (FOR_YOU_PATH.test(url.pathname)) return 'for-you';
  // 设置中心（与 src/links.rs 的 is_settings_path 相同）
  if (/^\/settings\/?$/.test(url.pathname)) return 'settings';
  if (CHARTS_PATH.test(url.pathname)) return 'charts';
  if (LIBRARY_PATH.test(url.pathname)) return 'library';
  if (LIBRARY_PLAYLIST_PATH.test(url.pathname)) return 'library-playlist';
  const path = url.pathname.slice(1);
  const hit = PAGES.find(([, re]) => re.test(path));
  return hit ? hit[0] : null;
}

/* ---------- 常驻的播放条、提示与歌词界面 ---------- */
let toastTimer = 0;
function toast(message) {
  const node = $('toast');
  node.textContent = message;
  node.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { node.hidden = true; }, 2600);
}

// JOC 对象渲染的设置（设置中心与音质详情共用 prefs.mjs 的 'joc' 分组）：先接上再创建播放器，改动（含其他标签页）立即生效
useJocSettings({ get: () => prefs.get('joc'), set: (patch) => prefs.set('joc', patch), rosellaPhrtf: getRosellaPhrtf });
// 播放音质与歌曲之间的过渡（设置中心「播放」）：按当前网络取 Wi-Fi 或移动数据的音质；实际生效的值变了才让播放器重新准备下一首。
// set 供待播清单里的 AutoMix 开关使用
usePlaybackSettings({ get: () => playbackFor(prefs.get('playback')), set: (patch) => prefs.set('playback', patch) });
const player = new AmPlayer($('player'));
// 「自动」时全景声是否优先取决于 JOC 渲染是否开启，所以也算上 JOC 的方式
const playbackState = () => JSON.stringify([playbackFor(prefs.get('playback')), prefs.get('joc').mode !== 'off']);
let playbackKey = playbackState();
const playbackMaybeChanged = () => {
  const key = playbackState();
  if (key === playbackKey) return;
  playbackKey = key;
  player.playbackChanged();
};
onNetworkChange(playbackMaybeChanged);
prefs.onChange((section) => {
  if (section === 'joc') player.jocChanged();
  if (section === 'joc' || section === 'playback') playbackMaybeChanged();
});
// 供调试、测试及按需模块使用
window.AmApp = {
  player,
  navigate: (href, options) => navigate(href, options),
  stylesheet,
  downloads: {
    open: () => ensureDownloadCenter().then((c) => c?.open()),
    ensure: ensureDownloadCenter,
  },
};

// 待播清单行内「…」与右键菜单（复用 actions.mjs 的歌曲操作与插播 / 最后播放）
const queueActions = createActions({
  signal: new AbortController().signal,
  player,
  toast,
  navigate: (href) => {
    if ($('lyrics-overlay') && !$('lyrics-overlay').hidden) {
      player.closeQueue();
      $('lyrics-overlay').querySelector('.lyrics-close')?.click();
    }
    navigate(href);
  },
});
player.setQueueMenuHandler((trigger, { entry, index, section }, at) => {
  const items = queueActions.queueRowMenuItems(entry, {
    section,
    onPlayNow: () => player.playAt(index),
    onRemove: () => player.removeQueueEntry(index),
  }, trigger);
  openMenu(trigger, items, at);
});

// 歌词界面按需加载：开始播放（或准备播放）时才加载 panel.mjs、amll-core.mjs 与 amll.css
let lyricsApi = null;
let lyricsLoading = null;
let syncLyricsTarget = () => {};

function ensureLyrics() {
  if (lyricsApi) return Promise.resolve(lyricsApi);
  if (lyricsLoading) return lyricsLoading;
  lyricsLoading = Promise.all([
    import('/assets/lyrics/panel.mjs'),
    stylesheet('/assets/lyrics/amll.css'),
  ])
    .then(([{ mountLyrics }]) => {
      const lyrics = mountLyrics({
        root: $('lyrics-overlay'),
        toggle: $('player').querySelector('.player-lyrics'),
        bar: $('player'),
        player, t, notify: toast,
        getMeta: () => ({ title: player.current?.title, artist: player.current?.artist, artists: player.current?.artists, artwork: player.current?.artwork }),
        navigate: (href) => navigate(href),
        onLangChange: AmI18n.onChange,
        onShow: resolveTarget,
        lyricsOptions: () => { const p = prefs.get('playback'); return { language: p.lyricsLang, script: p.lyricsScript }; },
      });
      // 设置中心「播放 › 歌词」的语言或发音文字变了：重新取正在显示的歌词
      const lyricsKey = () => { const p = prefs.get('playback'); return `${p.lyricsLang}|${p.lyricsScript}`; };
      let lyricsOptionsKey = lyricsKey();
      prefs.onChange((section) => {
        if (section !== 'playback' || lyricsKey() === lyricsOptionsKey) return;
        lyricsOptionsKey = lyricsKey();
        lyrics.lyricsOptionsChanged();
      });

      // 标题旁的喜爱与「更多」（同 music.apple.com 全屏播放界面）：条目为正在播放的歌曲，先用播放队列里的信息，
      // 界面展开时再取 amp-api 资源换成完整条目；菜单里跳转页面时先收起界面
      const actions = createActions({
        signal: new AbortController().signal, player, toast,
        navigate: (href) => { lyrics.close(); navigate(href); },
      });
      let target = null;
      let targetId = null;
      let resolved = null;
      // 喜爱图标取自 music.apple.com 的 favorite-button--platter（60×60，铺满 28px 的圆形按钮）：未喜爱为星形轮廓，已喜爱为镂空星形的圆盘
      const favorite = actions.favoriteButton(() => target, 'lyrics-action lyrics-fav', {
        star: '<svg viewBox="0 0 60 60"><path d="M19.337 44.944c.851.647 1.887.448 3.031-.393l7.444-5.465 7.445 5.465c1.145.84 2.181 1.04 3.033.393.832-.63 1.006-1.68.55-2.99l-2.941-8.742 7.508-5.386c1.144-.806 1.644-1.747 1.3-2.756-.337-.992-1.282-1.476-2.679-1.459l-9.201.07-2.8-8.804c-.43-1.342-1.16-2.083-2.215-2.083-1.044 0-1.775.741-2.212 2.083l-2.8 8.805-9.21-.071c-1.389-.017-2.327.467-2.67 1.45-.345 1.018.163 1.959 1.3 2.765l7.507 5.386-2.94 8.742c-.456 1.31-.283 2.36.55 2.99zm3.418-4.686c-.022-.03-.028-.051-.007-.123l2.575-7.008c.338-.969.296-1.407-.635-2.02l-6.197-4.162c-.053-.04-.075-.071-.064-.102.01-.03.042-.039.113-.039l7.46.262c1.03.026 1.439-.212 1.716-1.215l2.025-7.175c.02-.071.04-.095.071-.095.031 0 .051.024.073.095l2.026 7.175c.277 1.003.693 1.241 1.732 1.215l7.452-.262c.071 0 .103.009.113.04.01.03-.011.052-.064.101l-6.206 4.17c-.922.614-.973 1.043-.628 2.012l2.569 7.008c.02.072.015.094-.007.123-.022.029-.053 0-.105-.033l-5.873-4.615c-.827-.648-1.326-.648-2.162 0l-5.864 4.615c-.052.033-.083.062-.113.033z"/></svg>',
        starFilled: '<svg viewBox="0 0 60 60"><path d="M30 60c16.412 0 30-13.618 30-30C60 13.588 46.382 0 29.97 0 13.588 0 0 13.588 0 30c0 16.382 13.618 30 30 30Zm-8.706-14.324c-1.765 1.353-3.647-.029-2.941-2.117l3.412-10.265-8.794-6.265c-1.647-1.205-1.089-3.558 1.147-3.529l10.794.088 3.294-10.323c.647-2.03 2.94-2.03 3.588 0l3.294 10.323 10.794-.088c2.265-.03 2.765 2.353 1.147 3.5l-8.794 6.294 3.441 10.265c.677 2.088-1.176 3.47-2.97 2.117L30 39.324l-8.706 6.352Z"/></svg>',
      });
      const more = actions.moreButton(() => target, 'lyrics-action lyrics-more');
      $('lyrics-overlay').querySelector('.lyrics-actions').append(favorite.button, more);
      function syncTarget() {
        const id = (player.current && player.current.track) || null;
        if (id === targetId) return;
        targetId = id;
        target = nowPlayingTarget(player.current);
        resolved = null;
        favorite.refresh();
      }
      function resolveTarget() {
        syncTarget();
        const id = targetId;
        if (!id || resolved === id) return;
        resolved = id;
        songTarget(id, player.current.country || 'us')
          .then((full) => { if (id === targetId) { target = full; favorite.refresh(); } })
          .catch(() => { if (id === targetId) resolved = null; }); // 取不到时沿用播放队列里的信息，下次展开再试
      }
      AmI18n.onChange(() => {
        more.title = t('action.more');
        more.setAttribute('aria-label', more.title);
        favorite.refresh();
      });

      syncLyricsTarget = syncTarget;
      lyricsApi = lyrics;
      const cur = player.current;
      syncTarget();
      lyrics.setTrack(cur && cur.track, cur && cur.country);
      return lyricsApi;
    })
    .catch((err) => {
      lyricsLoading = null;
      console.warn('[am-hook] 歌词界面加载失败', err);
      return null;
    });
  return lyricsLoading;
}

const follow = (current) => {
  if (lyricsApi) {
    syncLyricsTarget();
    lyricsApi.setTrack(current && current.track, current && current.country);
  } else if (current || player.pendingTrack) {
    void ensureLyrics();
  }
};
follow(player.current);
player.onChange(follow);

/* ---------- 导航（官网 .navigation）：≥484px 为侧边栏，<484px 为顶栏，菜单按钮展开整屏菜单 ---------- */
const nav = $('nav');
const navToggle = $('nav-toggle');
const navContent = $('nav-content');
const mobileNav = matchMedia('(max-width: 483px)');

/** 展开 / 收起手机菜单；收起时菜单内容不可聚焦，展开时页面不随之滚动 */
function setNavExpanded(open) {
  const expanded = open && mobileNav.matches;
  nav.classList.toggle('is-expanded', expanded);
  navToggle.setAttribute('aria-expanded', String(expanded));
  document.body.classList.toggle('nav-open', expanded);
  navContent.inert = mobileNav.matches && !expanded;
}
navToggle.addEventListener('click', () => setNavExpanded(!nav.classList.contains('is-expanded')));
mobileNav.addEventListener('change', () => setNavExpanded(false));
addEventListener('keydown', (event) => {
  if (event.key !== 'Escape' || !nav.classList.contains('is-expanded')) return;
  setNavExpanded(false);
  navToggle.focus();
});
// 在菜单里跳转或返回后收起（切换语言时保持展开）
nav.addEventListener('click', (event) => {
  if (event.target instanceof Element && event.target.closest('a[href], [data-back]')) setNavExpanded(false);
});
setNavExpanded(false);

/**
 * 顶层页面（主页、新发现、排行榜首页、广播、资料库与本地歌单）不显示「返回」，导航中对应的一项标为当前页；
 * 各榜单的「查看全部」仍标为排行榜，电台页标为广播；资料库按分类（library:songs 等），歌单与文件夹按地址（所在文件夹自动展开）
 */
function syncNav(name, path) {
  nav.classList.toggle('is-home', name === 'home' || name === 'new' || path === '/new/top-charts' || /^\/radio\/?$/.test(path) || name === 'settings' || name === 'library' || name === 'library-playlist');
  // 电台页标为广播
  const key = name === 'library' || path.startsWith('/library/favorite-songs') ? `library:${path.split('/')[2] || 'recently-added'}` : name === 'station' ? 'radio' : name;
  for (const link of nav.querySelectorAll('[data-nav]')) {
    if (link.dataset.nav === key) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (revealInNav(path)) return; // 展开了上级文件夹：重绘后会再次调用
  for (const link of navPlaylists.querySelectorAll('a')) {
    if (link.getAttribute('href') === path) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
}

/* ---------- 导航中的歌单（官网侧边栏「播放列表」分组）：文件夹在前、可展开，其中与最上层的歌单按名称排列；
   歌单与文件夹可以拖到文件夹上（或拖到「歌单」标题上移到最上层） ---------- */
const navPlaylists = $('nav-playlists');
const EXPANDED_KEY = 'am-hook:nav-folders';
/** 展开的文件夹（记住，下次打开时保留） */
const expandedFolders = new Set((() => {
  try { return JSON.parse(localStorage.getItem(EXPANDED_KEY) || '[]'); } catch { return []; }
})());
function saveExpanded() {
  try { localStorage.setItem(EXPANDED_KEY, JSON.stringify([...expandedFolders])); } catch {}
}

/** 打开文件夹里的歌单或子文件夹时展开其上级文件夹；返回是否有变化（已重绘） */
function revealInNav(path) {
  let folderId = '';
  const m = path.match(/^\/library\/(playlist|playlist-folder)\/([^/]+)/);
  if (m && m[1] === 'playlist') folderId = (library.playlist(m[2]) || {}).folderId || '';
  else if (m) folderId = (library.folder(m[2]) || {}).parentId || '';
  else folderId = (library.libraryItems('playlist').find((item) => item.href === path) || {}).folderId || '';
  let changed = false;
  for (const dir of library.folderPath(folderId)) {
    if (!expandedFolders.has(dir.id)) { expandedFolders.add(dir.id); changed = true; }
  }
  if (changed) { saveExpanded(); renderNavPlaylists(); }
  return changed;
}

const CHEVRON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>';
const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter(Boolean));
  return node;
};

/** 一项歌单 / 文件夹的链接；drag 为拖动时移动的条目 { type, id } */
function navLink({ name, href, art, drag }) {
  const link = el('a', { className: 'nav-link', href, title: name }, art, el('span', { className: 'nav-label', textContent: name }));
  link.draggable = true;
  link.addEventListener('dragstart', (event) => {
    dragEntry = drag;
    event.dataTransfer.effectAllowed = 'move';
    event.dataTransfer.setData('text/plain', name);
  });
  link.addEventListener('dragend', endDrag);
  return link;
}

/** 文件夹 parentId 中的内容（递归，展开的文件夹列出其内容） */
function navTree(parentId, collator) {
  const children = library.folderChildren(parentId);
  const nodes = children.folders.map((dir) => {
    const open = expandedFolders.has(dir.id);
    const toggle = el('button', { className: 'nav-folder-toggle', type: 'button', innerHTML: CHEVRON });
    toggle.setAttribute('aria-expanded', String(open));
    toggle.setAttribute('aria-label', t(open ? 'library.collapseFolder' : 'library.expandFolder', { name: folderName(dir) }));
    toggle.addEventListener('click', () => {
      if (open) expandedFolders.delete(dir.id); else expandedFolders.add(dir.id);
      saveExpanded();
      renderNavPlaylists();
      navPlaylists.querySelector(`[data-drop-folder="${dir.id}"] .nav-folder-toggle`)?.focus();
    });
    const art = el('span', { className: 'nav-playlist-art nav-folder-art', innerHTML: LIB_ICON.folder });
    const row = el('div', { className: 'nav-folder-row' }, toggle, navLink({ name: folderName(dir), href: `/library/playlist-folder/${dir.id}`, art, drag: { type: 'folder', id: dir.id } }));
    const item = el('li', { className: 'nav-item nav-folder' }, row, open ? el('ul', { className: 'nav-playlists nav-folder-children' }, ...navTree(dir.id, collator)) : null);
    item.dataset.dropFolder = dir.id;
    return item;
  });
  const lists = [
    ...children.playlists.map((list) => ({
      name: playlistName(list), href: `/library/playlist/${list.id}`, artwork: (list.tracks.find((track) => track.artwork) || {}).artwork, drag: { type: 'playlist', id: list.id },
    })),
    ...children.catalog.filter((item) => item.href).map((item) => ({ name: item.name, href: item.href, artwork: item.artwork, drag: { type: 'catalog', id: item.id } })),
  ].sort((a, b) => collator.compare(a.name, b.name));
  for (const entry of lists) {
    const src = library.artUrl(entry.artwork, 64);
    const art = el('span', { className: 'nav-playlist-art' }, src ? el('img', { src, alt: '', loading: 'lazy', decoding: 'async' }) : null);
    nodes.push(el('li', { className: 'nav-item' }, navLink({ ...entry, art })));
  }
  return nodes;
}

function renderNavPlaylists() {
  const collator = new Intl.Collator(AmI18n.lang === 'zh' ? 'zh-CN' : 'en', { numeric: true, sensitivity: 'base' });
  // 删除的文件夹不再记着展开
  for (const id of expandedFolders) if (!library.folder(id)) expandedFolders.delete(id);
  navPlaylists.replaceChildren(...navTree('', collator));
  if (current) syncNav(current.name, current.path);
}
library.onChange(renderNavPlaylists);
AmI18n.onChange(renderNavPlaylists);

/* 拖放：拖动中的条目记在 dragEntry（dragover 时读不到 dataTransfer 的内容） */
let dragEntry = null;
function dropTarget(event) {
  const target = event.target instanceof Element && event.target.closest('[data-drop-folder]');
  if (!target || !dragEntry) return null;
  const folderId = target.dataset.dropFolder;
  if (dragEntry.type === 'folder' && (dragEntry.id === folderId || !library.canMoveFolder(dragEntry.id, folderId))) return null;
  return { target, folderId };
}
function clearDropHighlight() {
  for (const node of nav.querySelectorAll('.is-drop-target')) node.classList.remove('is-drop-target');
}
function endDrag() {
  dragEntry = null;
  clearDropHighlight();
}
nav.addEventListener('dragover', (event) => {
  const drop = dropTarget(event);
  if (!drop) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = 'move';
  if (!drop.target.classList.contains('is-drop-target')) {
    clearDropHighlight();
    drop.target.classList.add('is-drop-target');
  }
});
nav.addEventListener('dragleave', (event) => {
  if (!nav.contains(event.relatedTarget)) clearDropHighlight();
});
nav.addEventListener('drop', (event) => {
  const drop = dropTarget(event);
  if (!drop) return;
  event.preventDefault();
  const entry = dragEntry;
  endDrag();
  const dir = library.folder(drop.folderId);
  if (library.moveToFolder(entry, drop.folderId)) {
    toast(t('library.movedTo', { name: dir ? folderName(dir) : t('library.topLevel') }));
    if (dir && !expandedFolders.has(dir.id)) { expandedFolders.add(dir.id); saveExpanded(); renderNavPlaylists(); }
  }
});

/* 「歌单」标题旁的 +：新建歌单或文件夹 */
const newButton = nav.querySelector('[data-new-playlist]');
newButton.addEventListener('click', (event) => {
  event.stopPropagation();
  const go = (href) => { setNavExpanded(false); navigate(href); };
  openMenu(newButton, [
    { icon: LIB_ICON.add, label: t('library.newPlaylistEllipsis'), onSelect: () => newPlaylist({ open: true, navigate: go, toast }) },
    { icon: LIB_ICON.newFolder, label: t('library.newFolderEllipsis'), onSelect: () => newFolder({ open: true, navigate: go, toast }) },
  ]);
});

/* ---------- 下载中心：首次下载或打开时按需加载（download/center.mjs + downloads.css） ---------- */
let downloadCenter = null;
let downloadCenterLoading = null;
function ensureDownloadCenter() {
  if (downloadCenter) return Promise.resolve(downloadCenter);
  if (downloadCenterLoading) return downloadCenterLoading;
  downloadCenterLoading = Promise.all([
    import('/assets/download/center.mjs'),
    stylesheet('/assets/download/downloads.css'),
  ])
    .then(([{ mountDownloadCenter }]) => {
      downloadCenter = mountDownloadCenter({ root: $('downloads'), navigate: (href) => navigate(href) });
      return downloadCenter;
    })
    .catch((err) => {
      downloadCenterLoading = null;
      console.warn('[am-hook] 下载中心加载失败', err);
      return null;
    });
  return downloadCenterLoading;
}

/* ---------- 封面的右键 / 长按菜单：命中测试同步执行以便阻止系统菜单，菜单主体按需加载（views/artwork-menu.mjs） ---------- */
const ART_STOP = 'button, input, select, textarea, [contenteditable=""], [contenteditable="true"], .menu, dialog';
const ART_LONG_PRESS_MS = 500;
const ART_MOVE_TOLERANCE = 10;
let artworkSeq = 0;

const isArtImage = (node) => node instanceof HTMLImageElement && !!artworkTemplate(node.currentSrc || node.src);

function artworkAt(x, y, target) {
  let hit = null;
  const stack = Number.isFinite(x) && (x || y) ? document.elementsFromPoint(x, y) : [target];
  for (const node of stack.slice(0, 12)) {
    if (!(node instanceof Element)) continue;
    if (node.closest(ART_STOP)) return null;
    if (node.matches('video[data-motion-src]') || isArtImage(node)) { hit = node; break; }
    // 盖在封面上的文字（如艺人页头图上的名字）：保留浏览器的菜单（复制文字等）
    if ([...node.childNodes].some((c) => c.nodeType === Node.TEXT_NODE && c.data.trim())) return null;
  }
  // 键盘的菜单键：焦点在封面链接上
  if (!hit && target instanceof Element && !target.closest(ART_STOP)) {
    const inner = target.querySelector && target.querySelector('img, video[data-motion-src]');
    if (inner && (inner.matches('video[data-motion-src]') || isArtImage(inner))) hit = inner;
  }
  if (!hit) return null;
  const box = hit.closest('[data-motion]') || hit.parentElement || hit;
  const statics = [];
  const img = isArtImage(hit) ? hit : [...box.querySelectorAll('img')].find(isArtImage);
  if (img) statics.push(artworkTemplate(img.currentSrc || img.src));
  let motions = [];
  try { motions = JSON.parse(box.dataset.motion || '[]').filter((m) => m && m.src); } catch {}
  for (const video of box.querySelectorAll('video[data-motion-src]')) {
    if (video.dataset.motionSrc && !motions.some((m) => m.src === video.dataset.motionSrc)) motions.unshift({ kind: '', src: video.dataset.motionSrc });
  }
  if (!statics.length && !motions.length) return null;
  const named = hit.closest('[data-artwork-name]');
  const link = hit.closest('a');
  const name = (named && named.dataset.artworkName) || (img && img.alt) || (link && (link.getAttribute('aria-label') || link.textContent.trim().split('\n')[0])) || '';
  return { node: hit, statics, motions, name: name.trim().slice(0, 120) };
}

function swallowClick() {
  const stop = (e) => { e.preventDefault(); e.stopPropagation(); done(); };
  const done = () => {
    removeEventListener('click', stop, true);
    removeEventListener('pointerdown', done, true);
  };
  addEventListener('click', stop, true);
  addEventListener('pointerdown', done, true);
}

function installArtworkMenuTrigger({ toast }) {
  let press = null;
  let pressedAt = -Infinity;
  const show = (hit, x, y) => {
    const seq = ++artworkSeq;
    import('/assets/views/artwork-menu.mjs')
      .then(({ openArtworkMenu }) => {
        if (seq === artworkSeq && hit.node.isConnected) openArtworkMenu(hit, x, y, { toast });
      })
      .catch((err) => console.warn('[am-hook] 封面菜单加载失败', err));
    return true;
  };
  const cancel = () => { if (press) clearTimeout(press.timer); press = null; };

  document.addEventListener('contextmenu', (e) => {
    if (e.shiftKey || e.defaultPrevented) return;
    if (performance.now() - pressedAt < 1500) { e.preventDefault(); return; }
    const hit = artworkAt(e.clientX, e.clientY, e.target);
    if (!hit) return;
    cancel();
    if (show(hit, e.clientX, e.clientY)) {
      e.preventDefault();
      swallowClick();
    }
  });

  document.addEventListener('pointerdown', (e) => {
    cancel();
    if (e.pointerType !== 'touch' || !e.isPrimary) return;
    const hit = artworkAt(e.clientX, e.clientY, e.target);
    if (!hit) return;
    const { clientX: x, clientY: y } = e;
    press = {
      x, y,
      timer: setTimeout(() => {
        press = null;
        if (show(hit, x, y)) {
          pressedAt = performance.now();
          swallowClick();
          if (navigator.vibrate) navigator.vibrate(10);
        }
      }, ART_LONG_PRESS_MS),
    };
  }, { passive: true });
  document.addEventListener('pointermove', (e) => {
    if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > ART_MOVE_TOLERANCE) cancel();
  }, { passive: true });
  for (const type of ['pointerup', 'pointercancel']) document.addEventListener(type, cancel, { passive: true });
  addEventListener('scroll', cancel, { capture: true, passive: true });
}
installArtworkMenuTrigger({ toast });

/* ---------- 设置：主地区与曲库语言的显示值在本地更新，选择面板（pickers.mjs）点击时再加载 ---------- */
const displayNames = new Map();
/** 按界面语言显示的地区 / 语言名（Intl.DisplayNames），取不到时用 fallback */
function displayName(type, code, fallback) {
  const locale = AmI18n.lang === 'zh' ? 'zh-CN' : 'en';
  const key = `${locale}:${type}`;
  try {
    if (!displayNames.has(key)) displayNames.set(key, new Intl.DisplayNames([locale], { type, fallback: 'none' }));
    return displayNames.get(key).of(code) || fallback;
  } catch {
    return fallback;
  }
}
const statusRegionName = (cc) => displayName('region', cc.toUpperCase(), cc.toUpperCase());

let storefrontMap = null;
AmI18n.storefronts().then((loaded) => { storefrontMap = loaded; renderSettingValues(); });

async function renderSettingValues() {
  const cc = AmI18n.storefront;
  const outside = AmI18n.regions.length > 0 && !AmI18n.regions.includes(cc);
  for (const node of document.querySelectorAll('[data-setting-value="storefront"]')) {
    const name = displayName('region', cc.toUpperCase(), (storefrontMap && storefrontMap[cc] && storefrontMap[cc].name) || cc.toUpperCase());
    node.textContent = `${name} · ${cc.toUpperCase()}`;
    node.closest('[data-picker]')?.classList.toggle('is-outside', outside);
  }
  const wrapper = AmWrapper.settings;
  for (const node of document.querySelectorAll('[data-setting-value="wrapper"]')) {
    let host = wrapper.url;
    try { host = new URL(wrapper.url).host; } catch {}
    node.textContent = wrapper.local ? `${t('wrapper.local')} · ${host}` : t('wrapper.server');
  }
  const tag = await AmI18n.catalogLang(cc);
  if (cc !== AmI18n.storefront) return;
  for (const node of document.querySelectorAll('[data-setting-value="ampLang"]')) {
    node.textContent = tag ? displayName('language', tag, tag) : t('settings.default');
  }
}
AmI18n.onChange(renderSettingValues);
AmI18n.onSettingsChange(renderSettingValues);
renderSettingValues();

let pickerApi = null;
let pickerLoading = null;
let pickerSeq = 0;
function loadPicker() {
  if (pickerApi) return Promise.resolve(pickerApi);
  if (pickerLoading) return pickerLoading;
  pickerLoading = import('/assets/pickers.mjs')
    .then(({ mountSettings }) => {
      pickerApi = mountSettings({ picker: $('picker'), scrim: $('picker-scrim'), checkStatus: () => loadStatus(true) });
      return pickerApi;
    })
    .catch((err) => {
      pickerLoading = null;
      console.warn('[am-hook] 设置面板加载失败', err);
      return null;
    });
  return pickerLoading;
}
document.addEventListener('click', (event) => {
  if (pickerApi) return;
  const button = event.target instanceof Element && event.target.closest('[data-picker]');
  if (!button) return;
  const seq = ++pickerSeq;
  loadPicker().then((api) => {
    if (api && seq === pickerSeq && button.isConnected) api.open(button.dataset.picker, button);
  });
});
const settings = {
  refresh() { renderSettingValues(); pickerApi?.refresh(); },
  renderValues: renderSettingValues,
  close(focus) { pickerSeq++; pickerApi?.close(focus); },
};

/* ---------- wrapper-lite 状态：导航底部的状态块；账号所在地区为推荐的主地区（没有选择过时即为主地区） ----------
   上行为状态点、名称、地区数（或状态文字）与展开箭头；下行为地区代码，当前主地区排在最前并高亮。
   地区多时下行只保留一行放得下的部分，其余折叠为「+N」；展开后换行列出全部，超过几行时在块内滚动，不会把导航撑高。 */
/** null 表示检查中，否则为 { ok, regions } */
let wrapperStatus = null;
let statusPending = null;
let statusExpanded = false;

const statusBox = $('nav-status');
const statusHead = statusBox.querySelector('.wrapper-status-head');
const statusState = statusBox.querySelector('.wrapper-status-state');
const statusList = statusBox.querySelector('.wrapper-status-regions');

function renderStatus() {
  const ok = !!wrapperStatus && wrapperStatus.ok;
  const regions = ok ? [...new Set(wrapperStatus.regions.map((cc) => cc.toLowerCase()))] : [];
  statusBox.classList.toggle('ok', ok);
  statusBox.classList.toggle('bad', !!wrapperStatus && !ok);

  // 有地区时上行显示地区数（在线由绿点表示），否则显示状态文字
  const count = t(regions.length === 1 ? 'status.region' : 'status.regions', { count: regions.length });
  const down = wrapperStatus && wrapperStatus.lna === 'prompt' ? t('status.permission') : t('status.down');
  statusState.textContent = !wrapperStatus ? t('status.checking') : !ok ? down : regions.length ? count : t('status.online');
  const name = AmWrapper.settings.local ? `wrapper-lite (${t('wrapper.local')})` : 'wrapper-lite';
  statusBox.querySelector('.wrapper-status-name').textContent = name;
  statusHead.title = regions.length ? `${name} · ${t('status.online')} · ${count}` : `${name} · ${statusState.textContent}`;

  const current = AmI18n.storefront;
  const ordered = regions.includes(current) ? [current, ...regions.filter((cc) => cc !== current)] : regions;
  statusList.replaceChildren(...ordered.map((cc) => {
    const chip = document.createElement('li');
    chip.className = 'region-chip';
    chip.textContent = cc.toUpperCase();
    chip.title = cc === current ? `${statusRegionName(cc)} · ${t('status.current')}` : statusRegionName(cc);
    chip.classList.toggle('is-current', cc === current);
    return chip;
  }));
  if (ordered.length) {
    const more = document.createElement('li');
    const button = document.createElement('button');
    more.className = 'region-more';
    button.type = 'button';
    button.addEventListener('click', () => setStatusExpanded(true));
    more.append(button);
    statusList.append(more);
  } else {
    statusExpanded = false;
  }
  statusList.hidden = !ordered.length;
  fitStatusRegions();
}

/** 折叠时只保留一行放得下的地区，其余收进「+N」（至少保留一个）；展开时全部列出 */
function fitStatusRegions() {
  const chips = [...statusList.querySelectorAll('.region-chip')];
  const more = statusList.querySelector('.region-more');
  statusBox.classList.toggle('is-expanded', statusExpanded);
  statusHead.setAttribute('aria-expanded', String(statusExpanded));
  for (const chip of chips) chip.hidden = false;
  let overflow = false;
  if (more) {
    more.hidden = true;
    // 宽度为 0（手机菜单未展开）时不折叠，等 ResizeObserver 再算
    if (!statusExpanded && statusList.clientWidth > 0 && statusList.scrollWidth > statusList.clientWidth) {
      overflow = true;
      more.hidden = false;
      for (let i = chips.length - 1; i > 0; i--) {
        chips[i].hidden = true;
        const hidden = chips.length - i;
        more.firstChild.textContent = `+${hidden}`;
        more.firstChild.title = t('status.more', { count: hidden });
        more.firstChild.setAttribute('aria-label', more.firstChild.title);
        if (statusList.scrollWidth <= statusList.clientWidth) break;
      }
    }
  }
  // 只有放不下或已展开时上行才可点击（展开 / 收起）
  const expandable = overflow || statusExpanded;
  statusHead.disabled = !expandable;
  statusBox.classList.toggle('is-expandable', expandable);
  statusHead.setAttribute('aria-label', expandable ? `${statusHead.title} · ${t(statusExpanded ? 'status.collapse' : 'status.expand')}` : statusHead.title);
}

function setStatusExpanded(expanded) {
  if (statusExpanded === expanded) return;
  statusExpanded = expanded;
  statusList.scrollTop = 0;
  fitStatusRegions();
  if (expanded) statusHead.focus();
}

statusHead.addEventListener('click', () => setStatusExpanded(!statusExpanded));
// 侧边栏宽度随窗口变化（33.88vw），手机菜单展开前宽度为 0：尺寸变化后重新折叠
new ResizeObserver(() => fitStatusRegions()).observe(statusList);
AmI18n.onSettingsChange(({ kind }) => { if (kind === 'storefront') renderStatus(); });

/** 重新检查状态（进行中的检查直接复用；切换 wrapper-lite 后作废旧的检查），返回 { ok, regions } */
let statusSeq = 0;
function loadStatus(interactive = false) {
  const seq = statusSeq;
  // 用户发起的检查不复用自动检查的结果（后者可能因为还没有本地网络权限而没有请求）
  if (interactive) statusPending = null;
  statusPending ||= (async () => {
    let result;
    try {
      result = { ok: true, regions: (await AmWrapper.status({ interactive })).regions };
    } catch (error) {
      // 暂时连不上时保留上次的地区；lna：本地网络权限的状态（见 wrapper.js）
      result = { ok: false, regions: [], error: error.message, lna: error.lna };
    }
    if (seq !== statusSeq) return loadStatus(interactive);
    wrapperStatus = result;
    if (result.ok) AmI18n.setRegions(result.regions);
    statusPending = null;
    renderStatus();
    settings.refresh();
    return wrapperStatus;
  })();
  return statusPending;
}
AmI18n.onChange(renderStatus);
// 切换 wrapper-lite（服务端 / 本地）后重新检查
AmWrapper.onChange(() => {
  statusSeq++;
  statusPending = null;
  wrapperStatus = null;
  renderStatus();
  loadStatus();
});
renderStatus();
loadStatus();

/* ---------- 页面视图 ---------- */
/** 当前页面：{ name, path, controller, bodyClass } */
let current = null;
let renderSeq = 0;
const fragments = new Map();

function fragment(name) {
  if (!fragments.has(name)) {
    const pending = fetch(VIEWS[name][0]).then((res) => {
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return res.text();
    });
    // 失败不缓存，下次跳转时重试
    pending.catch(() => fragments.delete(name));
    fragments.set(name, pending);
  }
  return fragments.get(name);
}

/** 由播放条、歌词界面、导航菜单与桌面待播清单侧栏维护的 body 类名，切换页面时保留 */
const APP_CLASSES = new Set(['has-player', 'has-downloads', 'lyrics-open', 'nav-open', 'queue-drawer-open']);

function unmount() {
  artworkSeq++;
  if (!current) return;
  current.controller.abort();
  current = null;
  const { body } = document;
  for (const name of [...body.classList]) if (!APP_CLASSES.has(name)) body.classList.remove(name);
  // 页面在 body 上设置的样式变量（封面主色等）；播放条高度保留
  for (const prop of [...body.style]) if (prop !== '--player-height' && prop !== '--downloads-height') body.style.removeProperty(prop);
}

/**
 * 切换到 url 对应的页面视图。scroll 为进入后的滚动位置（前进 / 后退时恢复原位置）。
 * mount(ctx) 的 ctx：
 *   root：页面内容所在的元素（每次进入页面都是新的）；url：页面地址；signal：离开页面时中止；
 *   player：播放器（见 AmPlayer.scope）；navigate(href, { replace })：站内跳转；
 *   onLangChange(fn)：切换界面语言或曲库语言后回调（页面据此重绘文字、重新请求目录数据）；toast(message)：底部提示；restoring：是否在恢复前进 / 后退前的滚动位置；
 *   loadStatus()：重新检查 wrapper-lite 状态，返回 { ok, regions }。
 */
async function render(url, { scroll = 0, initial = false } = {}) {
  const name = route(url);
  const seq = ++renderSeq;
  if (!name) return;
  let view, html;
  try {
    const file = VIEW_FILES[name] || name;
    [view, html] = await Promise.all([VIEWS[file][1](), fragment(file)]);
    await Promise.all((view.styles || []).map(stylesheet));
  } catch (err) {
    // 站内跳转时页面资源加载失败（如服务已升级、网络中断）：整页加载该地址；首次加载失败时不再重试，避免反复刷新
    console.warn('[am-hook] 页面加载失败', err);
    if (seq === renderSeq && !initial) location.reload();
    return;
  }
  if (seq !== renderSeq) return; // 加载期间又跳转到了其他页面

  unmount();
  const controller = new AbortController();
  const { signal } = controller;
  current = { name, path: url.pathname, controller };
  syncNav(name, url.pathname);
  setNavExpanded(false);
  document.title = 'am-hook';
  if (view.bodyClass) document.body.classList.add(...view.bodyClass.split(/\s+/));
  // 每次进入页面都换一个新元素：离开后仍在进行的异步操作（如歌曲下载）只会改动已移除的旧元素
  const root = Object.assign(document.createElement('div'), { className: 'app-page', innerHTML: html });
  viewRoot.replaceChildren(root);
  AmI18n.apply(root);
  settings.close(false);
  settings.renderValues();
  player.layout();
  window.scrollTo(0, 0);
  try {
    view.mount({
      root,
      url,
      signal,
      player: player.scope(signal),
      navigate,
      onLangChange: (fn) => {
        if (signal.aborted) return;
        signal.addEventListener('abort', AmI18n.onChange(fn), { once: true });
        signal.addEventListener('abort', AmI18n.onSettingsChange(({ kind }) => { if (kind === 'ampLang') fn(); }), { once: true });
      },
      toast,
      restoring: scroll > 0,
      loadStatus,
    });
  } catch (err) {
    console.error('[am-hook] 页面脚本出错', err);
  }
  restoreScroll(scroll, signal);
}

/* ---------- 滚动位置：每条历史记录各自保存，前进 / 后退时恢复 ---------- */
history.scrollRestoration = 'manual';
const scrollPositions = new Map();
let entrySeq = 0;
const newKey = () => `${Date.now().toString(36)}-${++entrySeq}`;

/** 当前历史记录的标识；页面自己 pushState 的记录（如首页搜索 ?q=）没有时补上 */
function entryKey() {
  const state = history.state;
  if (state && state.amKey) return state.amKey;
  const amKey = newKey();
  history.replaceState({ ...(state && typeof state === 'object' ? state : {}), amKey }, '');
  return amKey;
}

let scrollTimer = 0;
addEventListener('scroll', () => {
  clearTimeout(scrollTimer);
  scrollTimer = setTimeout(() => scrollPositions.set(entryKey(), scrollY), 100);
}, { passive: true });

/** 页面内容大多异步加载：高度不够时等内容撑开再滚动，用户先动了滚动或超时就放弃 */
function restoreScroll(y, signal) {
  if (!y) return;
  const reached = () => {
    window.scrollTo(0, y);
    return Math.abs(scrollY - y) < 2;
  };
  if (reached()) return;
  const observer = new ResizeObserver(() => { if (reached()) stop(); });
  const timer = setTimeout(stop, 5000);
  const inputs = ['wheel', 'touchstart', 'keydown', 'pointerdown'];
  function stop() {
    observer.disconnect();
    clearTimeout(timer);
    for (const type of inputs) removeEventListener(type, stop, true);
  }
  observer.observe(viewRoot);
  for (const type of inputs) addEventListener(type, stop, { capture: true, passive: true });
  signal.addEventListener('abort', stop, { once: true });
}

/* ---------- 跳转 ---------- */
/** 站内跳转：href 不是站内页面时交给浏览器正常加载 */
function navigate(href, { replace = false } = {}) {
  const url = new URL(href, location.href);
  if (!route(url)) {
    if (replace) location.replace(url.href); else location.assign(url.href);
    return;
  }
  clearTimeout(scrollTimer);
  scrollPositions.set(entryKey(), scrollY);
  // amBack：上一条历史记录是站内页面，「返回」按钮可以直接 history.back()
  const amBack = replace ? !!(history.state && history.state.amBack) : true;
  const state = { amKey: newKey(), amBack };
  if (replace) history.replaceState(state, '', url.href);
  else history.pushState(state, '', url.href);
  render(url);
}

addEventListener('popstate', () => {
  const url = new URL(location.href);
  // 同一页面内的记录（如首页搜索的 ?q=）由页面自己处理
  if (current && url.pathname === current.path) return;
  if (!route(url)) { location.reload(); return; }
  render(url, { scroll: scrollPositions.get(history.state && history.state.amKey) || 0 });
});

/** 与浏览器处理链接的规则一致：修饰键、新窗口、下载链接与页内锚点不接管 */
document.addEventListener('click', (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const link = event.target instanceof Element && event.target.closest('a[href]');
  if (!link || (link.target && link.target !== '_self') || link.hasAttribute('download')) return;
  const url = new URL(link.href, location.href);
  if (!route(url)) return;
  if (url.hash && url.pathname === location.pathname && url.search === location.search) return;
  event.preventDefault();
  navigate(url.href);
});

/** 页面顶部的「返回」按钮：从站内页面进入时回到上一页（恢复其滚动位置），直接打开链接进入时回到首页 */
document.addEventListener('click', (event) => {
  const button = event.target instanceof Element && event.target.closest('[data-back]');
  if (!button) return;
  if (history.state && history.state.amBack) history.back();
  else navigate('/');
});

// Vercel 会把路径中连续的 `/` 合并（308 跳转到 /https:/music.apple.com/...），这里补回再路由
if (/^\/https:\/(?!\/)/.test(location.pathname)) {
  history.replaceState(history.state, '', location.pathname.replace(/^\/https:\//, '/https://') + location.search + location.hash);
}
entryKey();
render(new URL(location.href), { initial: true });
