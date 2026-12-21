// 「下载命令」对话框：歌曲页每个音质行的「更多 → 复制为 n-m3u8dl-re 命令」按需加载打开。
// 解析该音质的 media m3u8 分片密钥边界并经 hook.wasm / license 提取 16 字节 AES 密钥后，
// 提供终端（PowerShell / Bash / CMD）、样式（n-m3u8dl-re 0.6+ / n-m3u8dl-re + ffmpeg / ffmpeg 直出）、
// 排版（多行 / 单行）、清理临时文件与输出文件名切换，以及密钥与分片详情折叠区。
// 不引入 actions.mjs，避免与 actions.mjs 的按需 import 形成资源依赖环。
import { artUrl } from '../amp.mjs';
import { prepareModal, CHEVRON_ICON } from './dialog-shell.mjs';
import {
  PREFETCH_KEY_HEX,
  SHELLS,
  LAYOUTS,
  bytesToHex,
  analyzePlaylist,
  availableModes,
  defaultSaveName,
  stripUrlHash,
  buildCommand,
} from '../download/cli-command.mjs';

const { AmDecrypt, AmI18n } = window;
const { t } = AmI18n;

const PREF_KEY = 'am-hook:cli-cmd';
const COPY_ICON = '<svg class="ic-copy" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
const CHECK_ICON = '<svg class="ic-check" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m4 12 5 5L20 6"/></svg>';

/** 同一页面会话内按 media m3u8 地址缓存解析出的分片与密钥 */
const resolvedCache = new Map();
const feedbackTimers = new WeakMap();
let lastAnnouncement = '';

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

function defaultShell() {
  return /\bWindows\b/i.test(navigator.userAgent || '') ? 'pwsh' : 'bash';
}

function loadPrefs() {
  const fallback = { shell: defaultShell(), fairplayMode: 're-merge', widevineMode: 're-single', layout: 'multi', cleanup: true };
  try {
    const raw = JSON.parse(localStorage.getItem(PREF_KEY) || '{}') || {};
    return {
      shell: SHELLS.includes(raw.shell) ? raw.shell : fallback.shell,
      fairplayMode: ['re-merge', 're-ffmpeg'].includes(raw.fairplayMode) ? raw.fairplayMode : fallback.fairplayMode,
      widevineMode: ['re-single', 'ffmpeg-direct'].includes(raw.widevineMode) ? raw.widevineMode : fallback.widevineMode,
      layout: LAYOUTS.includes(raw.layout) ? raw.layout : fallback.layout,
      cleanup: typeof raw.cleanup === 'boolean' ? raw.cleanup : fallback.cleanup,
    };
  } catch {
    return fallback;
  }
}

function savePrefs(p) {
  try { localStorage.setItem(PREF_KEY, JSON.stringify(p)); } catch {}
}

function legacyCopy(text, host = document.body) {
  const previousFocus = document.activeElement;
  const field = Object.assign(document.createElement('textarea'), { value: text });
  field.setAttribute('readonly', '');
  field.style.cssText = 'position:fixed;inset-block-start:0;opacity:0';
  // 模态 <dialog> 打开时 document.body 处于 inert 状态，临时 textarea 必须挂在对话框内才能被选中复制
  (host || document.body).append(field);
  field.focus({ preventScroll: true });
  field.select();
  try {
    return document.execCommand('copy');
  } finally {
    field.remove();
    previousFocus?.focus?.({ preventScroll: true });
  }
}

/** 写入剪贴板并同步更新按钮状态与外部 role="status" 区域（遵循重复播报去重与不禁用按钮原则） */
async function copyWithFeedback(text, button, statusEl, { toast, labelEl, idleLabel } = {}) {
  if (!text) return;
  let ok = false;
  const copyHost = button.closest('dialog[open]') || document.body;
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      ok = true;
    } else {
      ok = legacyCopy(text, copyHost);
    }
  } catch {
    try { ok = legacyCopy(text, copyHost); } catch { ok = false; }
  }

  clearTimeout(feedbackTimers.get(button));
  button.removeAttribute('data-copied');
  button.removeAttribute('data-failed');
  let msg = t(ok ? 'cli.copied' : 'cli.copyFailed');
  if (msg === lastAnnouncement) msg += '\u00A0';
  lastAnnouncement = msg;

  if (statusEl) {
    statusEl.classList.toggle('is-failed', !ok);
    statusEl.textContent = '';
  }
  void button.offsetWidth;
  button.setAttribute(ok ? 'data-copied' : 'data-failed', '');
  if (labelEl) labelEl.textContent = t(ok ? 'cli.copied' : 'cli.copyFailed');
  if (statusEl) requestAnimationFrame(() => { statusEl.textContent = msg; });
  if (ok && toast) toast(t('action.copied'));

  feedbackTimers.set(button, setTimeout(() => {
    button.removeAttribute('data-copied');
    button.removeAttribute('data-failed');
    if (labelEl && idleLabel) labelEl.textContent = idleLabel;
    if (statusEl) {
      statusEl.textContent = '';
      statusEl.classList.remove('is-failed');
    }
  }, 2000));
}

function makeSegmented(name, items, selected, onSelect) {
  const wrap = el('div', { className: 'cmd-seg' });
  const inputs = new Map();
  for (const [value, label] of items) {
    const input = el('input', { type: 'radio', name, value, checked: value === selected });
    input.addEventListener('change', () => {
      if (input.checked) onSelect(value);
    });
    inputs.set(value, input);
    wrap.append(el('label', { className: 'cmd-seg-item' }, input, el('span', { textContent: label })));
  }
  return {
    node: wrap,
    setValue(v) {
      for (const [k, input] of inputs) input.checked = k === v;
    },
  };
}

function formatRuns(runs) {
  return runs.map((r) => {
    const range = r.start === r.end ? String(r.start) : `${r.start}-${r.end}`;
    if (r.key === 'prefetch') return t('cli.kv.prefetchSeg', { range });
    if (r.key === 'track') return t('cli.kv.trackSeg', { range });
    return t('cli.kv.clearSeg', { range });
  }).join(' / ');
}

function encSummary(analysis) {
  const n = analysis.totalSegments;
  if (analysis.cenc) return t('cli.enc.widevine', { n });
  if (analysis.needsSplit) return t('cli.enc.fairplaySplit', { n });
  if (analysis.hasPrefetch || analysis.hasTrackKey) return t('cli.enc.fairplaySingle', { n });
  return t('cli.enc.clear', { n });
}

/** 打开「下载命令」对话框；adamId：歌曲 ID；song：amp-api 歌曲资源（可为 null）；variant：song.mjs 的音质对象；toast：底部提示 */
export function openCliCommandDialog({ adamId, song, variant, toast }) {
  const a = (song && song.attributes) || {};
  const songTitle = a.name || t('song.fallbackTitle', { id: adamId });
  const prefs = loadPrefs();
  let saveName = defaultSaveName(song, adamId);
  let resolved = resolvedCache.get(variant.m3u8Url) || null;
  let loadError = null;
  let loading = !resolved;
  let controller = null;
  let lastResult = null;
  let currentMode = variant.widevine ? prefs.widevineMode : prefs.fairplayMode;

  const dialog = el('dialog', { className: 'dl-dialog cmd-dialog' });
  dialog.setAttribute('aria-labelledby', 'cmd-dialog-title');
  const shell = prepareModal(dialog, { lightDismiss: true, onBeforeClose: () => controller?.abort() });

  const artSrc = artUrl(a.artwork, 112);
  const art = artSrc ? el('img', { className: 'dl-dialog-art', src: artSrc, alt: '' }) : null;
  const metaLine = el('p', { className: 'ac-head-meta', textContent: [variant.codecs, variant.group_id].filter(Boolean).join(' · ') });

  // 选项控件
  const shellSeg = makeSegmented(
    'cmd-shell',
    SHELLS.map((s) => [s, t(`cli.shell.${s}`)]),
    prefs.shell,
    (value) => { prefs.shell = value; savePrefs(prefs); render(); },
  );
  const modeWrap = el('div', { className: 'cmd-mode-host' });
  let modeSeg = null;
  const layoutSeg = makeSegmented(
    'cmd-layout',
    LAYOUTS.map((l) => [l, t(`cli.layout.${l}`)]),
    prefs.layout,
    (value) => { prefs.layout = value; savePrefs(prefs); render(); },
  );
  const cleanupBox = el('input', { type: 'checkbox', checked: prefs.cleanup });
  cleanupBox.addEventListener('change', () => { prefs.cleanup = cleanupBox.checked; savePrefs(prefs); render(); });
  const cleanupLabel = el('label', { className: 'cmd-check' }, cleanupBox, el('span', { textContent: t('cli.cleanup') }));

  const nameInput = el('input', {
    id: 'cmd-filename',
    type: 'text',
    className: 'cmd-name-input',
    value: saveName,
    spellcheck: false,
    autocomplete: 'off',
  });
  nameInput.addEventListener('input', () => {
    saveName = nameInput.value;
    render();
  });

  // 占位分析（加载期间先展示对应加密类型的样式按钮，避免加载完成后布局跳动）
  const initialModes = variant.widevine ? ['re-single', 'ffmpeg-direct'] : ['re-merge', 're-ffmpeg'];
  let mountedModeKey = '';
  function syncModes(modes) {
    const key = modes.join(',');
    if (key === mountedModeKey) {
      modeSeg?.setValue(currentMode);
      return;
    }
    mountedModeKey = key;
    if (!modes.includes(currentMode)) currentMode = modes[0];
    modeSeg = makeSegmented(
      'cmd-mode',
      modes.map((m) => [m, t(`cli.mode.${m}`)]),
      currentMode,
      (value) => {
        currentMode = value;
        if (resolved?.analysis?.cenc) prefs.widevineMode = value;
        else prefs.fairplayMode = value;
        savePrefs(prefs);
        render();
      },
    );
    modeWrap.replaceChildren(modeSeg.node);
  }

  // 代码框卡片
  const shellBadge = el('span', { className: 'cmd-badge is-accent' });
  const stepsBadge = el('span', { className: 'cmd-badge' });
  const extBadge = el('span', { className: 'cmd-badge', textContent: '.m4a' });
  const statusEl = el('span', { className: 'cmd-status' });
  statusEl.setAttribute('role', 'status');
  const copyBtnText = el('span', { textContent: t('cli.copy') });
  const copyBtn = el('button', { type: 'button', className: 'cmd-copy-btn', innerHTML: COPY_ICON + CHECK_ICON });
  copyBtn.append(copyBtnText);
  copyBtn.addEventListener('click', () => {
    if (!lastResult) return;
    void copyWithFeedback(lastResult.command, copyBtn, statusEl, { toast, labelEl: copyBtnText, idleLabel: t('cli.copy') });
  });

  const codeEl = el('code', { id: 'cmd-snippet' });
  const preEl = el('pre', { className: 'cmd-code', tabIndex: 0, hidden: true }, codeEl);
  const stateEl = el('div', { className: 'cmd-state' });
  const hintEl = el('p', { className: 'cmd-hint' });

  // 可折叠密钥与分片详情
  const kvBox = el('div', { className: 'cmd-kv' });
  const detailsEl = el('details', { className: 'cmd-details', hidden: true },
    el('summary', { className: 'cmd-details-head' },
      el('span', { textContent: t('cli.details') }),
      el('span', { className: 'cmd-chevron', innerHTML: CHEVRON_ICON })),
    kvBox);

  // 底部操作按钮
  const closeBtn = el('button', { type: 'button', className: 'dl-dialog-cancel', textContent: t('ac.close') });
  closeBtn.addEventListener('click', () => { void shell.close(); });
  const primaryBtn = el('button', { type: 'button', className: 'dl-dialog-start', textContent: t('cli.copyCmd') });
  primaryBtn.addEventListener('click', () => {
    if (loadError) {
      void load();
      return;
    }
    if (!lastResult) return;
    void copyWithFeedback(lastResult.command, copyBtn, statusEl, { toast, labelEl: copyBtnText, idleLabel: t('cli.copy') });
  });

  const layoutField = el('fieldset', { className: 'cmd-field' }, el('legend', { className: 'cmd-label', textContent: t('cli.layout') }), layoutSeg.node);
  const stackEl = el('div', { className: 'cmd-field-stack' }, layoutField, cleanupLabel);
  const secondRow = el('div', { className: 'cmd-row-2' },
    stackEl,
    el('div', { className: 'cmd-field' },
      el('label', { className: 'cmd-label', htmlFor: 'cmd-filename', textContent: t('cli.filename') }),
      el('div', { className: 'cmd-name-wrap' }, nameInput, el('span', { className: 'cmd-name-ext', textContent: '.m4a' }))));

  function renderDetails() {
    if (!resolved) {
      detailsEl.hidden = true;
      return;
    }
    const { analysis, keyHex, ivHex } = resolved;
    const rows = [
      [t('cli.kv.segments'), formatRuns(analysis.runs), null],
    ];
    if (analysis.kidHex) rows.push([t('cli.kv.kid'), analysis.kidHex, t('cli.kv.kid')]);
    if (keyHex) rows.push([t('cli.kv.trackKey'), keyHex, t('cli.kv.trackKey')]);
    if (analysis.hasPrefetch) rows.push([t('cli.kv.prefetchKey'), PREFETCH_KEY_HEX, t('cli.kv.prefetchKey')]);
    if (ivHex) rows.push([t('cli.kv.iv'), ivHex, t('cli.kv.iv')]);
    const cleanUrl = stripUrlHash(variant.m3u8Url);
    rows.push([t('cli.kv.m3u8'), cleanUrl, t('cli.kv.m3u8')]);

    kvBox.replaceChildren(...rows.map(([label, value, copyName]) => {
      const valueNode = el('span', { className: 'cmd-kv-v', textContent: value, title: value });
      if (!copyName) {
        return el('div', { className: 'cmd-kv-row' }, el('span', { className: 'cmd-kv-k', textContent: label }), valueNode);
      }
      const btn = el('button', { type: 'button', className: 'cmd-kv-copy', innerHTML: COPY_ICON + CHECK_ICON });
      btn.setAttribute('aria-label', t('cli.copyField', { name: copyName }));
      btn.title = t('cli.copyField', { name: copyName });
      btn.addEventListener('click', () => {
        void copyWithFeedback(value, btn, statusEl, { toast });
      });
      return el('div', { className: 'cmd-kv-row' }, el('span', { className: 'cmd-kv-k', textContent: label }), valueNode, btn);
    }));
    detailsEl.hidden = false;
  }

  function render() {
    const modes = resolved ? availableModes(resolved.analysis) : initialModes;
    syncModes(modes);
    shellBadge.textContent = t(`cli.shell.${prefs.shell}`);

    if (loading) {
      lastResult = null;
      preEl.hidden = true;
      stateEl.hidden = false;
      stateEl.className = 'cmd-state';
      stateEl.replaceChildren(el('span', { className: 'cmd-spinner', ariaHidden: 'true' }), t('cli.loading'));
      copyBtn.disabled = true;
      primaryBtn.disabled = true;
      primaryBtn.textContent = t('cli.copyCmd');
      stepsBadge.hidden = true;
      cleanupLabel.hidden = true;
      hintEl.hidden = true;
      detailsEl.hidden = true;
      return;
    }

    if (loadError) {
      lastResult = null;
      preEl.hidden = true;
      stateEl.hidden = false;
      stateEl.className = 'cmd-state is-error';
      stateEl.textContent = t('cli.failed', { msg: loadError });
      copyBtn.disabled = true;
      primaryBtn.disabled = false;
      primaryBtn.textContent = t('cli.retry');
      stepsBadge.hidden = true;
      cleanupLabel.hidden = true;
      hintEl.hidden = true;
      detailsEl.hidden = true;
      return;
    }

    const result = buildCommand(
      { adamId, m3u8Url: variant.m3u8Url, codecs: variant.codecs, ...resolved },
      { shell: prefs.shell, mode: currentMode, layout: prefs.layout, cleanup: prefs.cleanup, saveName },
    );
    lastResult = result;
    metaLine.textContent = [variant.codecs, variant.group_id, encSummary(resolved.analysis)].filter(Boolean).join(' · ');
    stateEl.hidden = true;
    preEl.hidden = false;
    codeEl.textContent = result.command;
    copyBtn.disabled = false;
    primaryBtn.disabled = false;
    primaryBtn.textContent = t('cli.copyCmd');
    stepsBadge.hidden = false;
    stepsBadge.textContent = result.steps.length === 1 ? t('cli.stepOne') : t('cli.steps', { n: result.steps.length });
    cleanupLabel.hidden = !result.hasTempFiles;
    layoutField.hidden = result.steps.length <= 1;
    stackEl.hidden = layoutField.hidden && cleanupLabel.hidden;
    secondRow.classList.toggle('is-single', stackEl.hidden);

    const hintKey = result.mode === 're-merge' ? (result.atmos ? 'cli.hint.reMergeAtmos' : 'cli.hint.reMerge')
      : result.mode === 're-ffmpeg' ? 'cli.hint.reFfmpeg'
        : result.mode === 're-single' ? 'cli.hint.reSingle'
          : 'cli.hint.ffmpegDirect';
    hintEl.textContent = t(hintKey);
    hintEl.hidden = false;
    renderDetails();
  }

  async function load() {
    controller?.abort();
    controller = new AbortController();
    const { signal } = controller;
    loading = true;
    loadError = null;
    render();
    try {
      const track = await AmDecrypt.openTrack(variant.m3u8Url, signal);
      if (signal.aborted || !dialog.isConnected) return;
      const analysis = analyzePlaylist(track);
      const keyData = await track.keyBytes();
      if (signal.aborted || !dialog.isConnected) return;
      const entry = {
        analysis,
        keyHex: keyData && keyData.key ? bytesToHex(keyData.key) : '',
        ivHex: keyData && keyData.iv ? bytesToHex(keyData.iv) : '',
      };
      resolvedCache.set(variant.m3u8Url, entry);
      resolved = entry;
      currentMode = analysis.cenc ? prefs.widevineMode : prefs.fairplayMode;
    } catch (err) {
      if (signal.aborted || !dialog.isConnected) return;
      loadError = (err && err.message) || String(err);
    } finally {
      if (!signal.aborted && dialog.isConnected) {
        loading = false;
        render();
        if (lastResult && document.activeElement === closeBtn) primaryBtn.focus();
      }
    }
  }

  const controls = el('div', { className: 'cmd-controls' },
    el('div', { className: 'cmd-row-2' },
      el('fieldset', { className: 'cmd-field' }, el('legend', { className: 'cmd-label', textContent: t('cli.shell') }), shellSeg.node),
      el('fieldset', { className: 'cmd-field' }, el('legend', { className: 'cmd-label', textContent: t('cli.mode') }), modeWrap)),
    secondRow);

  const codeCard = el('div', { className: 'cmd-code-card' },
    el('div', { className: 'cmd-code-bar' },
      el('div', { className: 'cmd-badges' }, shellBadge, stepsBadge, extBadge),
      statusEl,
      copyBtn),
    stateEl,
    preEl);

  dialog.append(
    shell.grabber(),
    el('div', { className: 'dl-dialog-head' },
      art,
      el('div', { className: 'dl-dialog-titles' },
        el('h2', { className: 'dl-dialog-title', id: 'cmd-dialog-title', textContent: t('cli.title') }),
        el('p', { className: 'dl-dialog-sub', textContent: `${songTitle} · ${variant.info.name}` }),
        metaLine),
      shell.closeButton(t('ac.close'))),
    el('div', { className: 'cmd-body' }, controls, codeCard, hintEl, detailsEl),
    el('div', { className: 'dl-dialog-foot' }, closeBtn, primaryBtn));

  document.body.append(dialog);
  render();
  dialog.showModal();
  if (lastResult) primaryBtn.focus();
  else closeBtn.focus();
  if (!resolved) void load();
  return dialog;
}
