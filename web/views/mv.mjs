// MV 页（/https://music.apple.com/{cc}/music-video/{slug}/{id}），由 app.mjs 挂载。
// 艺人上传的视频（官网 post 页 /https://music.apple.com/{cc}/post/{id}，amp-api 的 uploaded-videos）共用本页：
// 与官网相同，assetTokens 中的各个未加密 MP4 由 <video> 直接播放，下载时原样保存，没有音频轨道可选
import { parseMaster, recommendedAudio } from '/assets/mv/hls.mjs';
import { fetchMaster, Playback, DirectPlayback, downloadMV, downloadDirect, mime, collectGarbage, probeMvBasePts } from '/assets/mv/engine.mjs';
import { downloadWebVttSubtitle } from '/assets/mv/webvtt.mjs';
import { mvTags } from '/assets/download/downloads.mjs';
import { createActions, targetOf, pagePath, albumPathOf, ICON as ACTION_ICON } from './actions.mjs';
import { artUrl } from '../amp.mjs';

const { formatTime } = window.AmHook;
const { t } = AmI18n;

export const bodyClass = 'mv-body';
export const styles = ['/assets/mv/style.css'];

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c !== null && c !== undefined && c !== false && c !== ''));
  return node;
}

function plainText(html) {
  return html ? new DOMParser().parseFromString(html, 'text/html').body.textContent.trim() : '';
}

function formatDate(raw) {
  if (!raw) return '';
  const date = new Date(raw.includes('T') ? raw : `${raw}T00:00:00`);
  if (Number.isNaN(date.getTime())) return raw;
  return new Intl.DateTimeFormat(AmI18n.lang === 'zh' ? 'zh-CN' : 'en-US', { dateStyle: 'long' }).format(date);
}

export function mount({ root, url, signal, player: music, navigate, toast, onLangChange }) {
  document.title = 'am-hook · MV';
  const $ = id => root.querySelector(`#${id}`);
  // 与 song 页一致：/https://music.apple.com/{cc}/music-video/{slug}/{id}
  // post 页：/https://music.apple.com/{cc}/post/{id}（slug 可省略）
  const postMatch = url.pathname.match(/^\/https:\/\/music\.apple\.com\/([a-z]{2})\/post\/(?:[^/]+\/)?(\d+)\/?$/);
  const post = !!postMatch;
  const [, country = 'us', id] = postMatch || url.pathname.match(/^\/https:\/\/music\.apple\.com\/([a-z]{2})\/music-video\/[^/]+\/(\d+)\/?$/) || [];
  let master, selectedVideo, selectedAudio, selectedSubtitle = null, playback, downloadController, subtitleController = null, result, resultUrl, subtitleResultUrl = null, resource;
  let statusKey = 'mv.loading', statusVars, title = `MV ${id || ''}`, artist = '', busy = false, subtitleBusy = false;

  // 状态指示：载入 / 忙碌为蓝色旋转环，就绪为中性灰点，播放 / 完成为绿色，失败为红色
  const STATES = { 'mv.loading': 'loading', 'mv.license': 'busy', 'mv.buffering': 'busy', 'mv.downloading': 'busy', 'mv.defrag': 'busy',
    'mv.downloadingVtt': 'busy', 'mv.completeVtt': 'ok',
    'mv.ready': 'idle', 'mv.playing': 'ok', 'mv.pressPlay': 'ok', 'mv.complete': 'ok', 'mv.failed': 'error' };
  const subtitlesFor = (video, list) => {
    if (!list || !list.length) return [];
    if (video && video.SUBTITLES) {
      const matched = list.filter(s => s['GROUP-ID'] === video.SUBTITLES);
      if (matched.length) return matched;
    }
    return list;
  };
  const defaultSubtitle = (list) => list.find(s => s.DEFAULT === 'YES') || list.find(s => s.FORCED !== 'YES') || list[0] || null;
  function status(key, vars) {
    statusKey = key; statusVars = vars; $('status').textContent = t(key, vars);
    $('feedback').dataset.state = STATES[key] || 'idle';
  }
  function error(e) { $('error').textContent = e.message; $('error').hidden = false; $('feedback').dataset.state = 'error'; }
  function controls() {
    $('play').disabled = !master || busy;
    $('download').disabled = !master || busy;
    $('screen-play').disabled = !master || busy; $('screen-play').hidden = !!playback;
    $('screen').classList.toggle('is-playing', !!playback);
    $('video-tracks').disabled = busy; $('audio-tracks').disabled = busy;
    const subs = master && !post ? subtitlesFor(selectedVideo, master.subtitles) : [];
    $('subtitle-tracks').disabled = subtitleBusy || subs.length < 2;
    $('download-subtitle').disabled = subtitleBusy || !selectedSubtitle || post;
    if (busy) setOpen(null, false);
    $('cancel').hidden = !busy && !subtitleBusy;
  }
  function stopPlayback() {
    playback?.stop(); playback = null;
    $('screen-play').hidden = false;
    $('screen').classList.remove('is-playing');
  }
  function badge(text, kind = '') {
    const node = document.createElement('span'); node.className = `badge ${kind}`.trim(); node.textContent = text; return node;
  }

  /* ---------- 头部操作：MV 支持喜爱、资料库与「更多」（歌单 / 复制链接），Post 支持「更多」 ---------- */
  const actions = createActions({ signal, player: music, navigate, toast });
  const appleHref = () => (resource?.attributes?.url) || (post ? `https://music.apple.com/${country}/post/${id}` : `https://music.apple.com/${country}/music-video/_/${id}`);
  const mvTarget = () => {
    if (post) return id ? { kind: 'post', href: location.pathname, apple: appleHref(), name: title, country } : null;
    return resource ? targetOf(resource, country, { albumHref: albumPathOf(resource), noPlay: true }) : null;
  };
  let favoriteToggle = null;
  let libraryToggle = null;
  if (!post) {
    favoriteToggle = actions.favoriteButton(mvTarget);
    libraryToggle = actions.libraryButton(mvTarget);
  }
  const moreBtn = actions.headerMenu(() => {
    const target = mvTarget();
    if (!target && !id) return null;
    return {
      target: target || { kind: 'music-video', href: location.pathname, apple: appleHref(), name: title, country },
      tail: [{ icon: ACTION_ICON.apple, label: t('song.openApple'), onSelect: () => window.open(appleHref(), '_blank', 'noopener') }],
    };
  });
  const headerActions = $('header-actions');
  if (favoriteToggle && libraryToggle) headerActions.prepend(favoriteToggle.button, libraryToggle.button);
  headerActions.append(moreBtn);
  const labelApple = () => {
    const link = $('apple-link');
    link.title = t('song.openApple');
    link.setAttribute('aria-label', t('song.openApple'));
  };
  labelApple();

  function videoTag(track) {
    const height = Number(track.RESOLUTION.split('x')[1]) || 0;
    return height >= 2160 ? '4K' : height >= 1440 ? '2K' : height ? `${height}p` : '—';
  }
  function videoRange(track) {
    if (/^dv(h1|he)/.test(track.CODECS)) return 'Dolby Vision';
    return { PQ: 'HDR10', HLG: 'HLG' }[track['VIDEO-RANGE']] || '';
  }
  function audioTag(track) {
    const [channels, joc] = String(track.CHANNELS || '').split('/');
    return joc === 'JOC' ? 'Atmos' : { 1: '1.0', 2: '2.0', 6: '5.1', 8: '7.1' }[channels] || channels || '—';
  }
  function audioCodec(codec) {
    return /^mp4a/.test(codec) ? 'AAC' : /^ec-3/.test(codec) ? 'E-AC-3' : /^ac-3/.test(codec) ? 'AC-3' : /^ac-4/.test(codec) ? 'AC-4' : codec || '—';
  }
  // 同名音轨（Apple 常见多条 "English"）用 GROUP-ID 末尾的码率区分
  function audioName(track) {
    const name = track.NAME || track.LANGUAGE || 'Audio', kbps = track['GROUP-ID']?.match(/-(\d+)$/)?.[1];
    return kbps && master.audios.filter(a => (a.NAME || a.LANGUAGE || 'Audio') === name).length > 1 ? `${name} · ${kbps} kbps` : name;
  }
  function isSdh(track) {
    return /describes-music-and-sound|transcribes-spoken-dialog/.test(track.CHARACTERISTICS || '');
  }
  // 一条轨道的展示内容：左侧规格标签 + 标题/参数/徽标；下拉触发按钮与选项共用
  function describe(track, mode) {
    const tag = document.createElement('span'); tag.className = 'mv-tag';
    const text = document.createElement('span'), heading = document.createElement('strong'), detail = document.createElement('small');
    text.className = 'mv-option-body';
    if (mode === 'subtitle') {
      tag.textContent = (track.LANGUAGE || 'VTT').toUpperCase().slice(0, 6);
      heading.textContent = track.NAME || track.LANGUAGE || t('mv.subtitles');
      detail.textContent = ['WebVTT', track.LANGUAGE || ''].filter(Boolean).join(' · ');
      if (track.FORCED === 'YES') text.append(badge(t('mv.vttForced'), 'warn'));
      if (isSdh(track)) text.append(badge(t('mv.vttSdh')));
    } else if (track.direct) {
      // post 的 MP4：分辨率取自资源键名（1080pHdVideo）与文件名（.1920w. / .640x480.），码率与大小在 HEAD 请求后补上
      tag.textContent = track.height ? `${track.height}p` : 'SD';
      const size = track.width && track.height ? `${track.width}×${track.height}` : track.key;
      heading.textContent = track.bytes && track.seconds ? `${size} · ${(track.bytes * 8 / track.seconds / 1e6).toFixed(2)} Mbps` : size;
      detail.textContent = [track.codec, 'AAC', track.bytes ? `${Math.round(track.bytes / 1048576)} MB` : '', track.key].filter(Boolean).join(' · ');
    } else if (mode === true || mode === 'video') {
      tag.textContent = videoTag(track);
      heading.textContent = `${track.RESOLUTION.replace('x', '×')} · ${(Number(track.BANDWIDTH) / 1e6).toFixed(2)} Mbps`;
      const supported = globalThis.MediaSource?.isTypeSupported(mime(track, true));
      detail.textContent = `${track.CODECS.split(',')[0]} · ${track['FRAME-RATE'] ? `${Math.round(Number(track['FRAME-RATE']) * 100) / 100} fps` : '— fps'}`;
      const range = videoRange(track);
      if (range) text.append(badge(range, 'ok'));
      if (!supported) text.append(badge(t('mv.downloadOnly'), 'warn'));
    } else {
      tag.textContent = audioTag(track);
      heading.textContent = audioName(track);
      detail.textContent = `${audioCodec(track.codec)} · ${track.CHANNELS || '—'} ${t('mv.channels')} · ${track['GROUP-ID']}`;
      if (track === recommendedAudio(selectedVideo, master.audios)) text.append(badge(t('mv.recommended'), 'accent'));
    }
    text.prepend(heading, detail); return [tag, text];
  }
  function option(track, mode) {
    const kind = mode === true ? 'video' : mode === false ? 'audio' : mode;
    const label = document.createElement('label'); label.className = 'mv-option';
    const input = document.createElement('input'); input.type = 'radio'; input.name = kind;
    input.checked = track === (kind === 'video' ? selectedVideo : kind === 'audio' ? selectedAudio : selectedSubtitle);
    // 鼠标/触摸点选后收起；方向键切换（detail 为 0）保持展开，便于连续浏览
    label.addEventListener('click', e => { if (e.detail > 0) setOpen(kind, false); });
    input.addEventListener('change', () => {
      if (kind === 'subtitle') {
        selectedSubtitle = track;
        if (subtitleResultUrl) { URL.revokeObjectURL(subtitleResultUrl); subtitleResultUrl = null; }
        $('save-subtitle').hidden = true;
        playback?.selectSubtitle(selectedSubtitle);
        renderTracks();
        if ($(`${kind}s`).hidden) $(`${kind}-trigger`).focus();
        else $(`${kind}s`).querySelector('input:checked')?.focus();
        return;
      }
      stopPlayback();
      if (post) selectedVideo = track;
      else if (kind === 'video') {
        selectedVideo = track; selectedAudio = recommendedAudio(track, master.audios);
        const subs = subtitlesFor(track, master.subtitles);
        if (!subs.includes(selectedSubtitle)) selectedSubtitle = defaultSubtitle(subs);
      } else selectedAudio = track;
      renderTracks();
      if ($(`${kind}s`).hidden) $(`${kind}-trigger`).focus();
      else $(`${kind}s`).querySelector('input:checked')?.focus();
      status('mv.ready');
    });
    label.append(...describe(track, kind), input); return label;
  }
  // 三个轨道下拉：同一时间只展开一个
  function setOpen(kind, open) {
    for (const k of ['video', 'audio', 'subtitle']) {
      const on = k === kind && open;
      $(`${k}-trigger`).setAttribute('aria-expanded', String(on)); $(`${k}s`).hidden = !on;
    }
    if (open) {
      const list = $(`${kind}s`), checked = list.querySelector('input:checked');
      checked?.focus({ preventScroll: true });
      list.scrollIntoView({ block: 'nearest' }); checked?.closest('.mv-option')?.scrollIntoView({ block: 'nearest' });
    }
  }
  for (const kind of ['video', 'audio', 'subtitle']) {
    $(`${kind}-trigger`).addEventListener('click', () => setOpen(kind, $(`${kind}s`).hidden));
    $(`${kind}s`).addEventListener('keydown', e => {
      if (e.key !== 'Escape' && e.key !== 'Enter') return;
      e.preventDefault(); setOpen(kind, false); $(`${kind}-trigger`).focus();
    });
  }
  document.addEventListener('pointerdown', e => { if (!e.target.closest?.('.mv-select')) setOpen(null, false); }, { signal });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') setOpen(null, false); }, { signal });
  function renderTracks() {
    if (!master) return;
    $('videos').replaceChildren(...master.videos.map(v => option(v, 'video')));
    $('video-value').replaceChildren(...describe(selectedVideo, 'video'));
    $('video-count').textContent = master.videos.length;
    if (post) {
      const v = selectedVideo;
      $('selection').textContent = [v.width && v.height ? `${v.width}×${v.height}` : v.key, v.codec, 'AAC'].filter(Boolean).join(' · ');
      return;
    }
    $('audios').replaceChildren(...master.audios.map(a => option(a, 'audio')));
    $('audio-value').replaceChildren(...describe(selectedAudio, 'audio'));
    $('audio-count').textContent = master.audios.length;
    const subs = subtitlesFor(selectedVideo, master.subtitles);
    $('subtitle-group').hidden = !subs.length;
    if (subs.length) {
      $('subtitles').replaceChildren(...subs.map(s => option(s, 'subtitle')));
      $('subtitle-count').textContent = subs.length;
      if (selectedSubtitle) $('subtitle-value').replaceChildren(...describe(selectedSubtitle, 'subtitle'));
    }
    $('selection').textContent = [selectedVideo.RESOLUTION, videoRange(selectedVideo) || 'SDR', audioName(selectedAudio) || selectedAudio.codec].filter(Boolean).join(' · ');
    controls();
  }
  /** 艺人资源 → 本站艺人页链接 */
  function artistLink(resource, label = resource.attributes.name) {
    const m = (resource.attributes.url || '').match(/^https:\/\/music\.apple\.com\/([a-z]{2})\/artist\/([^/?#]+)\/(\d+)/i);
    const a = document.createElement('a');
    a.href = m ? `/https://music.apple.com/${m[1].toLowerCase()}/artist/${m[2]}/${m[3]}` : `/https://music.apple.com/${country}/artist/_/${resource.id}`;
    a.textContent = label;
    return a;
  }
  /**
   * 艺人行（如「A, B & C」）中每位艺人的名字链接到其艺人页，分隔符保持原样（与 song 页相同）；
   * 名字对不上而只有一位艺人时，整行链接到该艺人。
   */
  function artistNodes(text, artists) {
    const named = artists.slice().sort((a, b) => b.attributes.name.length - a.attributes.name.length);
    const word = /[\p{L}\p{N}]/u;
    const nodes = [];
    let plain = '', linked = false;
    for (let i = 0; i < text.length;) {
      // 名字前后不能紧挨字母或数字，避免把长名字里的一段当成另一位艺人
      const hit = (i === 0 || !word.test(text[i - 1])) && named.find(a => text.startsWith(a.attributes.name, i)
        && !word.test(text[i + a.attributes.name.length] || ''));
      if (hit) {
        if (plain) nodes.push(plain);
        plain = ''; nodes.push(artistLink(hit)); i += hit.attributes.name.length; linked = true;
      } else plain += text[i++];
    }
    if (plain) nodes.push(plain);
    if (!linked && named.length === 1) return [artistLink(named[0], text)];
    return nodes;
  }

  /** 渲染标题下方的简洁信息行、编辑说明与底部「信息」卡片 */
  function renderInfo() {
    const item = resource?.attributes;
    if (!item) {
      $('meta').replaceChildren();
      $('notes').hidden = true;
      if (id) {
        $('facts').replaceChildren(el('div', { className: 'media-fact' },
          el('dt', { textContent: 'Apple Music ID' }), el('dd', { className: 'mono', textContent: id })));
        $('info').hidden = false;
      }
      return;
    }
    const album = resource.relationships?.albums?.data?.find(r => r.attributes?.name);
    const albumHref = album ? pagePath(album, country) : '';
    const seconds = Math.floor(Number(item.durationInMillis ?? item.durationInMilliseconds) / 1000);
    const duration = seconds > 0 ? formatTime(seconds) : '';
    const year = post ? (item.uploadDate || '').slice(0, 4) : (item.releaseDate || '').slice(0, 4);
    const parts = [
      album && (albumHref ? el('a', { href: albumHref, textContent: album.attributes.name }) : album.attributes.name),
      year,
      item.genreNames?.[0],
      duration,
    ].filter(Boolean);
    $('meta').replaceChildren(...parts.flatMap((part, i) => (i ? [el('span', { className: 'mv-meta-sep', ariaHidden: 'true', textContent: '·' }), part] : [part])));

    const notesObj = item.plainEditorialNotes || item.editorialNotes || {};
    const notesText = plainText(notesObj.standard || notesObj.short || '');
    $('notes').textContent = notesText;
    $('notes').hidden = !notesText;

    const facts = [];
    if (post && item.uploadDate) facts.push([t('mv.uploaded'), formatDate(item.uploadDate)]);
    else if (item.releaseDate) facts.push([t('song.released'), formatDate(item.releaseDate)]);
    if (duration) facts.push([t('song.duration'), duration]);
    if (item.genreNames?.[0]) facts.push([t('song.genre'), item.genreNames[0]]);
    if (album) facts.push([t('song.album'), albumHref ? el('a', { href: albumHref, textContent: album.attributes.name }) : album.attributes.name]);
    if (post && item.uploadingBrandName) facts.push([t('mv.uploader'), item.uploadingBrandName]);
    if (item.isrc) facts.push(['ISRC', item.isrc, true]);
    if (id) facts.push(['Apple Music ID', id, true]);
    $('facts').replaceChildren(...facts.map(([label, value, mono]) => el('div', { className: 'media-fact' },
      el('dt', { textContent: label }),
      el('dd', { className: mono ? 'mono' : '' }, value))));
    $('info').hidden = !facts.length;
  }

  let metadataSeq = 0;
  /** 显示标题、艺人、封面等；post 页返回资源属性（其中 assetTokens 即可播放的 MP4），取不到时为 undefined */
  async function metadata() {
    // 快速切换语言时只采用最后一次请求的结果
    const seq = ++metadataSeq;
    try {
      // 经服务端 /amp 代理请求 amp-api 的 music-videos / uploaded-videos 资源，名称按曲库语言返回（l 见 AmI18n.catalogLang）
      const url = new URL(`/amp/v1/catalog/${country}/${post ? 'uploaded-videos' : 'music-videos'}/${id}`, location.origin);
      if (!post) url.searchParams.set('include', 'albums,artists');
      const l = await AmI18n.catalogLang(country);
      if (l) url.searchParams.set('l', l);
      let res = await fetch(url, { signal });
      // 语言参数被拒绝时去掉 l，改用地区默认语言
      if (res.status === 400 && url.searchParams.has('l')) { url.searchParams.delete('l'); res = await fetch(url, { signal }); }
      if (!res.ok) return;
      const data = (await res.json()).data?.[0];
      const item = data?.attributes;
      if (!item || seq !== metadataSeq) return;
      resource = data;
      // post 没有艺人，副标题为上传方（官网 subtitleLinks，如 Apple Music Presents）
      title = item.name || title; artist = (post ? item.uploadingBrandName : item.artistName) || '';
      if (signal.aborted) return;
      $('title').replaceChildren(title, item.contentRating === 'explicit' ? el('span', { className: 'explicit', textContent: 'E', title: t('search.explicit') }) : '');
      document.title = `${title} · am-hook ${post ? 'Video' : 'MV'}`;
      if (post) $('artist').textContent = artist;
      else $('artist').replaceChildren(...artistNodes(artist, (resource.relationships?.artists?.data || []).filter(r => r.attributes?.name)));
      $('apple-link').href = appleHref();
      renderInfo();
      favoriteToggle?.refresh();
      libraryToggle?.refresh();
      // 封面（16:9 高清图，支持右键 / 长按保存封面）与视频框后的柔光
      const art = artUrl(item.artwork, 1280, 720, 'sr') || artUrl(item.artwork, 600);
      if (art) {
        $('artwork').src = art; $('artwork').hidden = false; $('video').poster = art;
        $('poster-wrap').dataset.artworkName = title;
        $('artwork').onload = () => { $('ambient').style.setProperty('--art', `url("${art}")`); $('ambient').classList.add('on'); };
        $('artwork').onerror = () => { $('artwork').hidden = true; };
      }
      return item;
    } catch (e) { if (e.name !== 'AbortError') console.info('MV metadata unavailable'); }
  }
  /** post 的 assetTokens（{ 1080pHdVideo: url, sdVideo: url, … }）→ 视频选项，分辨率高的在前 */
  function directTracks(item) {
    const seconds = Number(item.durationInMilliseconds) / 1000 || 0;
    return Object.entries(item.assetTokens || {}).filter(([, href]) => /^https:\/\//.test(href)).map(([key, href]) => {
      const file = new URL(href).pathname.split('/').pop();
      // 文件名形如 mzvf_….1920w.h264lc.U.f.m4v 或 ….640x480.h264lc.U.f.m4v
      const [, width, height] = file.match(/\.(\d+)(?:w|x(\d+))\./) || [];
      return { direct: true, key, url: href, seconds, width: Number(width) || 0, height: Number(key.match(/(\d+)p/)?.[1] || height) || 0,
        codec: /\.h264/.test(file) ? 'H.264' : /\.(hevc|hvc1)/.test(file) ? 'HEVC' : '' };
    }).sort((a, b) => b.height - a.height || b.width - a.width);
  }
  /** 各 MP4 的大小（HEAD 的 Content-Length），用于显示码率与文件大小 */
  function probeSizes(tracks) {
    for (const track of tracks) {
      fetch(track.url, { method: 'HEAD', signal }).then(res => {
        const bytes = res.ok && Number(res.headers.get('Content-Length'));
        if (bytes > 0) { track.bytes = bytes; if (master?.videos.includes(track)) renderTracks(); }
      }).catch(() => {});
    }
  }
  $('play').onclick = async () => {
    if (post) {
      stopPlayback(); $('error').hidden = true;
      const session = new DirectPlayback($('video'), key => { if (!downloadController) status(`mv.${key}`); },
        e => { if (playback === session) playback = null; error(e); controls(); });
      playback = session; controls(); session.start(selectedVideo.url);
      return;
    }
    stopPlayback(); $('error').hidden = true; busy = true; controls(); status('mv.license');
    const session = new Playback($('video'), key => { if (!downloadController && !subtitleController) status(`mv.${key}`); }, error);
    playback = session;
    try { await session.start(id, selectedVideo, selectedAudio, master.captions, subtitlesFor(selectedVideo, master.subtitles), selectedSubtitle); }
    catch (e) { session.stop(); if (playback === session) playback = null; if (e.name !== 'AbortError') error(e); }
    finally { busy = false; controls(); }
  };
  $('download').onclick = async () => {
    stopPlayback(); $('error').hidden = true; busy = true; controls(); status('mv.license');
    downloadController = new AbortController();
    if (resultUrl) URL.revokeObjectURL(resultUrl); await result?.dispose(); result = null; $('save').hidden = true;
    $('progress').value = 0; $('progress').hidden = false;
    try {
      const onProgress = (value, bytes) => {
        $('progress').value = value; status('mv.downloading', { percent: Math.round(value * 100), size: (bytes / 1048576).toFixed(1) });
      };
      // post 的 MP4 未加密且已是标准 MP4（moov 在前），原样保存
      result = post ? await downloadDirect(selectedVideo.url, { signal: downloadController.signal, onProgress })
        : await downloadMV(id, selectedVideo, selectedAudio, { signal: downloadController.signal, onProgress,
          // 标签与批量下载的 MV 相同（设置中心的嵌入字段与封面设置）；取不到元数据时不写
          tags: resource ? () => mvTags(resource, downloadController.signal).catch(e => { console.warn('MV tags unavailable', e); return null; }) : null,
          onDefrag: () => { $('progress').removeAttribute('value'); status('mv.defrag'); } });
      resultUrl = URL.createObjectURL(result.file); $('save').href = resultUrl;
      $('save').download = `${title} (${id}).mp4`.replace(/[<>:"/\\|?*\x00-\x1f]/g, '_');
      $('save').hidden = false; $('save').click(); status('mv.complete');
    } catch (e) { if (e.name === 'AbortError') status('mv.cancelled'); else error(e); }
    finally { downloadController = null; busy = false; $('progress').hidden = true; controls(); }
  };
  $('download-subtitle').onclick = async () => {
    if (!selectedSubtitle || subtitleBusy) return;
    $('error').hidden = true; subtitleBusy = true; controls();
    subtitleController = new AbortController();
    if (subtitleResultUrl) { URL.revokeObjectURL(subtitleResultUrl); subtitleResultUrl = null; }
    $('save-subtitle').hidden = true;
    $('progress').value = 0; $('progress').hidden = false;
    status('mv.downloadingVtt', { percent: 0 });
    try {
      const basePts = await probeMvBasePts(selectedVideo, { signal: subtitleController.signal }).catch(e => {
        if (e.name === 'AbortError') throw e;
        return null;
      });
      const downloaded = await downloadWebVttSubtitle(selectedSubtitle, {
        mediaBasePts90k: basePts, signal: subtitleController.signal,
        onProgress: value => { $('progress').value = value; status('mv.downloadingVtt', { percent: Math.round(value * 100) }); },
      });
      const subs = subtitlesFor(selectedVideo, master.subtitles);
      const langSuffix = subs.length > 1 && selectedSubtitle.LANGUAGE ? `.${selectedSubtitle.LANGUAGE}` : '';
      subtitleResultUrl = URL.createObjectURL(new Blob([downloaded.text], { type: 'text/vtt;charset=utf-8' }));
      $('save-subtitle').href = subtitleResultUrl;
      $('save-subtitle').download = `${title} (${id})${langSuffix}.vtt`.replace(/[<>:"/\\|?*\x00-\x1f]/g, '_');
      $('save-subtitle').hidden = false; $('save-subtitle').click();
      status('mv.completeVtt', { n: downloaded.cues });
    } catch (e) { if (e.name === 'AbortError') status('mv.cancelled'); else error(e); }
    finally { subtitleController = null; subtitleBusy = false; if (!downloadController) $('progress').hidden = true; controls(); }
  };
  // MV 与常驻播放条上的音乐同时只播放一个
  $('video').addEventListener('play', () => music.pause());
  music.onChange((current, playing) => { if (playing) $('video').pause(); });
  $('screen-play').onclick = () => $('play').click();
  $('cancel').onclick = () => { downloadController?.abort(); subtitleController?.abort(); stopPlayback(); status('mv.cancelled'); };
  // 离开页面或关闭标签页：停止播放、取消下载并清理临时文件
  function cleanup() {
    downloadController?.abort(); subtitleController?.abort(); stopPlayback();
    if (resultUrl) URL.revokeObjectURL(resultUrl);
    if (subtitleResultUrl) URL.revokeObjectURL(subtitleResultUrl);
    result?.dispose(); result = null; resultUrl = null; subtitleResultUrl = null;
  }
  signal.addEventListener('abort', cleanup, { once: true });
  addEventListener('pagehide', cleanup, { signal });
  // 切换语言：标题等由 amp-api 按语言返回，重新获取
  onLangChange(() => {
    renderTracks();
    renderInfo();
    labelApple();
    favoriteToggle?.refresh();
    libraryToggle?.refresh();
    status(statusKey, statusVars);
    if (id) void metadata();
  });
  status(statusKey);
  if (post) {
    // post 页：只有一组带音频的 MP4，隐藏音频轨道与「自由组合」，文字换成 post 的说明
    title = `Video ${id || ''}`;
    root.querySelector('.mv-page').classList.add('is-post');
    $('audio-tracks').hidden = true;
    root.querySelector('.mv-panel-head .badge').hidden = true;
    for (const [selector, key] of [['.mv-info .eyebrow', 'mv.postKind'], ['#quality-title', 'mv.postQuality'], ['.mv-dock .hint', 'mv.postHint']]) {
      root.querySelector(selector).dataset.i18n = key;
    }
    AmI18n.apply(root);
  }
  async function load() {
    void collectGarbage();
    if (!id) throw new Error(post ? 'Invalid post ID' : 'Invalid music video ID');
    $('title').textContent = title;
    renderInfo();
    $('apple-link').href = appleHref();
    $('apple-link').hidden = false;
    if (post) {
      const item = await metadata();
      const videos = item ? directTracks(item) : [];
      if (!videos.length) throw new Error(t('mv.postUnavailable'));
      master = { videos, audios: [] }; selectedVideo = videos[0];
      renderTracks(); controls(); status('mv.ready'); probeSizes(videos);
      return;
    }
    void metadata();
    const { masterUrl, masterBody } = await fetchMaster(id, signal);
    master = parseMaster(masterBody, masterUrl); selectedVideo = master.videos[0]; selectedAudio = recommendedAudio(selectedVideo, master.audios);
    selectedSubtitle = defaultSubtitle(subtitlesFor(selectedVideo, master.subtitles));
    renderTracks(); controls(); status('mv.ready');
  }
  load().catch(e => {
    error(e); status('mv.failed');
    for (const name of ['videos', 'audios']) {
      const message = document.createElement('p'); message.className = 'mv-empty';
      message.dataset.i18n = 'mv.unavailable'; message.textContent = t('mv.unavailable');
      $(name).replaceChildren(message);
      const empty = document.createElement('span'); empty.className = 'mv-trigger-empty';
      empty.dataset.i18n = 'mv.unavailable'; empty.textContent = t('mv.unavailable');
      $(`${name.slice(0, -1)}-value`).replaceChildren(empty);
    }
  });
}
