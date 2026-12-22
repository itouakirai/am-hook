// 设置中心（/settings），由 app.mjs 挂载，分通用、播放、下载三个标签页（地址的 hash 记住当前页，也可直接指向某个分组）。
// 宽屏下播放与下载页右侧附带吸顶分组目录与滚动高亮。
// 通用（主地区、曲库语言、界面语言、wrapper-lite、media-user-token）沿用导航底部的选择面板；
// 播放（按 Wi-Fi / 移动数据分别选的音质、过渡、空间音频、音量、歌词与字体）与下载（音质、MV、性能、保存、文件名、标签、封面、歌词）
// 保存在 prefs.mjs，修改立即生效（播放音质从下一首起，JOC 的方式正在播放的曲目随之切换，见 player.js；进行中的下载沿用开始时的设置）。
import { prefs, OPTIONS, CODEC_GROUPS, TAG_FIELDS, TAG_NAME, DEFAULTS, DEFAULT_FALLBACK, playbackFor, onNetworkChange, setRosellaPhrtf, clearRosellaPhrtf } from '../prefs.mjs';
import { formatPath, fitFolder, fitFile, templateIssues, TEMPLATE_VAR_GROUPS, TEMPLATE_SCOPES } from '../download/naming.mjs';
import { downloads, coverUrl } from '../download/downloads.mjs';
import { ttmlToLrc } from '../lyrics/lrc.mjs';
import { tokenTail, askToken, onTokenChange } from '../station.mjs';
import { fontSection } from './settings-fonts.mjs';

const { AmI18n, AmDecrypt } = window;
const { t } = AmI18n;

export const bodyClass = 'settings-page';
export const styles = ['/assets/views/settings.css'];

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

const ICON_WIFI = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.8 16a4.8 4.8 0 0 1 6.4 0"/><circle cx="12" cy="19.3" r="1" fill="currentColor"/></svg>';
const ICON_CELLULAR = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M4 20v-3M9.3 20v-6M14.6 20v-9.5M20 20V4"/></svg>';
const ICON_CHECK = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5.5 12.5 4.2 4.2L18.5 8"/></svg>';
const ICON_UP = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 15 6-6 6 6"/></svg>';
const ICON_DOWN = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>';
const ICON_CLOSE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M7 7l10 10M17 7 7 17"/></svg>';

/** 能否单独调节 <audio> 的音量（iOS Safari 不能，歌曲之间的过渡因此不可用，见 player.js 的 canControlVolume） */
function volumeControllable() {
  try {
    const probe = new Audio();
    probe.volume = 0.5;
    return Math.abs(probe.volume - 0.5) < 0.01;
  } catch {
    return false;
  }
}

/** 封面：常用尺寸挡位，与预览用的一个原图为 jpg 的 artwork 模板 */
const COVER_SIZES = [1400, 3000];
const SAMPLE_ARTWORK = 'https://is1-ssl.mzstatic.com/image/thumb/Music125/v4/33/fd/32/33fd32b1-0e43-9b4a-8ed6-19643f23544e/21UMGIM26092.rgb.jpg/{w}x{h}bb.{f}';
const ICON_COVER_EMBED = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V6l10-2v12"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="16.5" cy="16" r="2.5"/></svg>';
const ICON_COVER_SAVE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="3"/><circle cx="9" cy="9" r="1.6"/><path d="m20.5 15-4.5-4.5L5 20.5"/></svg>';

/** 歌词：嵌入（音符旁一段文字）与另存（文本文件）的图标，与预览用的两句示例（逐字，带罗马音；翻译为 i18n 键） */
const ICON_LYRICS_EMBED = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 17V5l7-1.5"/><circle cx="5.5" cy="17" r="2.5"/><path d="M13 10h8M13 14h8M13 18h5"/></svg>';
const ICON_LYRICS_SAVE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 3.5H7a2.5 2.5 0 0 0-2.5 2.5v12A2.5 2.5 0 0 0 7 20.5h10a2.5 2.5 0 0 0 2.5-2.5V9z"/><path d="M14 3.5V9h5.5M8.5 13h7M8.5 16.5h4.5"/></svg>';
// 发音按文字（script）给出：日语歌没有片假名的发音，与 Apple Music 一致
const SAMPLE_LYRICS = [
  { begin: 12.4, words: ['夜空に', '光る', '星'], roman: { Latn: ['yozora ni', 'hikaru', 'hoshi'], Hang: ['요조라니', '히카루', '호시'] }, tr: 'set.lyrics.sample1' },
  { begin: 15.8, words: ['君を', '探して'], roman: { Latn: ['kimi wo', 'sagashite'], Hang: ['키미오', '사가시테'] }, tr: 'set.lyrics.sample2' },
];
/**
 * 发音文字（wrapper-lite /lyrics 的 script）：取自 music.apple.com 的 MusicKit 歌词组件，它请求
 * syllable-lyrics 时带 l[script] = `${界面语言}-${文字}`，语言 → 文字的映射（其余语言为 Latn）每种文字取第一个语言。
 * 实测（2026-11）只有 Latn（罗马音 / 拼音 / 粤拼）、Hang（谚文）、Kana（片假名，只有韩语歌）返回发音，前缀的语言不影响结果；
 * 空为不传，即 wrapper-lite 默认的 en-Latn
 */
const LYRICS_SCRIPTS = ['ja-Kana', 'ko-Hang'];
const LYRICS_SCRIPTS_OTHER = ['ru-Cyrl', 'ar-Arab', 'ur-Aran', 'zh-Hans', 'hi-Deva', 'bn-Beng', 'pa-Guru', 'gu-Gujr', 'or-Orya', 'ta-Taml',
  'te-Telu', 'kn-Knda', 'ml-Mlym', 'si-Sinh', 'th-Thai', 'lo-Laoo', 'km-Khmr', 'my-Mymr', 'am-Ethi', 'ka-Geor', 'hy-Armn', 'he-Hebr', 'el-Grek', 'bo-Tibt'];

/** 发音文字下拉框里每种文字的示例字母（让人一眼看出写出来是什么样子） */
const SCRIPT_SAMPLES = {
  Latn: 'abc', Kana: 'アイウ', Hang: '가나다', Cyrl: 'абв', Arab: 'ابت', Aran: 'ابت', Hans: '汉字', Deva: 'कखग',
  Beng: 'কখগ', Guru: 'ਕਖਗ', Gujr: 'કખગ', Orya: 'କଖଗ', Taml: 'கஙச', Telu: 'కఖగ', Knda: 'ಕಖಗ', Mlym: 'കഖഗ',
  Sinh: 'කඛග', Thai: 'กขค', Laoo: 'ກຂຄ', Khmr: 'កខគ', Mymr: 'ကခဂ', Ethi: 'ሀለሐ', Geor: 'აბგ', Armn: 'աբգ',
  Hebr: 'אבג', Grek: 'αβγ', Tibt: 'ཀཁག',
};

/** 按界面语言显示的语言 / 地区名（Intl.DisplayNames），取不到时用代码本身 */
const displayNames = new Map();
function displayName(type, code) {
  const locale = AmI18n.lang === 'zh' ? 'zh-CN' : 'en';
  try {
    if (!displayNames.has(`${locale}:${type}`)) displayNames.set(`${locale}:${type}`, new Intl.DisplayNames([locale], { type, fallback: 'none' }));
    return displayNames.get(`${locale}:${type}`).of(code) || code;
  } catch {
    return code;
  }
}
const langName = (tag) => displayName('language', tag);
const regionName = (cc) => displayName('region', cc.toUpperCase());

/** 三个标签页 */
const TABS = ['general', 'playback', 'download'];

/** 文件名模板的预览：一首虚构的歌 */
const SAMPLE = {
  title: 'Blank Space', artist: 'Taylor Swift', album: "1989 (Taylor's Version)", album_artist: 'Taylor Swift',
  composer: 'Taylor Swift, Max Martin & Shellback', genre: 'Pop', tracknum: 2, tracktotal: 21, disk: 1, disktotal: 1,
  year: '2023', release_date: '2023-10-27', codec: 'ALAC', quality: 'ALAC 24bit 48kHz', bit_depth: 24, sample_rate: 48000,
  sample_rate_kHz: '48', explicit: '', song_id: '1713845737', album_id: '1713845538', artist_id: '159260351',
  isrc: 'USUG12306673', upc: '00602458807400', record_label: 'Taylor Swift', copyright: '℗ 2023 Taylor Swift',
  playlist: "Today's Hits", playlist_id: 'pl.f4d106fed2bd41149aaacabb233eb5eb', curator: 'Apple Music', index: 7,
};

/** 为自定义 role="radiogroup" 补齐方向键 / Home / End 键盘导航与 roving tabindex（WAI-ARIA Radio Group） */
function wireRadioGroup(group, entries, onPick) {
  group.addEventListener('keydown', (e) => {
    const enabled = entries.filter(([, b]) => !b.disabled);
    if (enabled.length < 2) return;
    const idx = enabled.findIndex(([, b]) => b === document.activeElement);
    if (idx === -1) return;
    const delta = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    let next = -1;
    if (delta !== undefined) next = (idx + delta + enabled.length) % enabled.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = enabled.length - 1;
    else return;
    e.preventDefault();
    const [val, btn] = enabled[next];
    btn.focus();
    onPick(val);
  });
  return (current) => {
    let any = false;
    for (const [val, b] of entries) {
      const on = val === current;
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on && !b.disabled ? 0 : -1;
      if (on && !b.disabled) any = true;
    }
    if (!any) {
      const first = entries.find(([, b]) => !b.disabled);
      if (first) first[1].tabIndex = 0;
    }
  };
}

/** 破坏性重置操作：第一次点击进入确认态并显示显式「取消」按钮，避免仅靠计时器取消（HIG accessibility.md › Cognitive） */
function resetAction(labelKey, onConfirm) {
  let armed = false;
  let timer = 0;
  const btn = el('button', { type: 'button', className: 'set-btn set-btn-danger', textContent: t(labelKey) });
  const cancel = el('button', { type: 'button', className: 'set-btn set-btn-subtle', textContent: t('set.resetCancel'), hidden: true });
  const disarm = () => {
    armed = false;
    clearTimeout(timer);
    btn.textContent = t(labelKey);
    btn.classList.remove('is-armed');
    cancel.hidden = true;
  };
  btn.addEventListener('click', () => {
    if (!armed) {
      armed = true;
      btn.textContent = t('set.resetConfirm');
      btn.classList.add('is-armed');
      cancel.hidden = false;
      clearTimeout(timer);
      timer = setTimeout(() => { if (btn.isConnected) disarm(); }, 8000);
      return;
    }
    disarm();
    onConfirm();
  });
  cancel.addEventListener('click', () => { disarm(); btn.focus(); });
  const box = el('div', { className: 'set-reset-pair' }, cancel, btn);
  box.addEventListener('keydown', (e) => { if (e.key === 'Escape' && armed) { e.stopPropagation(); disarm(); btn.focus(); } });
  return { box, disarm };
}

export function mount({ root, signal, onLangChange, toast }) {
  const host = root.querySelector('#download-body');
  const playbackHost = root.querySelector('#playback-body');
  const playbackToc = root.querySelector('#playback-toc');
  const downloadToc = root.querySelector('#toc');

  /** 控件：每项设置变化后刷新显示（正在输入的文本框除外） */
  const controls = [];
  let openVars = null;
  let activeTab = 'general';
  let spyObserver = null;

  // 电台的 media-user-token：显示是否已填写（只露出末尾几位），点击修改或清除
  const tokenValue = root.querySelector('#user-token-value');
  const tokenDot = root.querySelector('#user-token-dot');
  const renderToken = () => {
    const tail = tokenTail();
    tokenValue.textContent = tail ? t('set.tokenSet', { tail }) : t('set.tokenUnset');
    tokenDot.classList.toggle('is-set', !!tail);
  };
  root.querySelector('#user-token').addEventListener('click', () => askToken());
  signal.addEventListener('abort', onTokenChange(renderToken), { once: true });
  signal.addEventListener('abort', AmI18n.onChange(renderToken), { once: true });
  renderToken();

  const get = () => prefs.get('download');
  const set = (patch) => prefs.set('download', patch);

  // 元数据 / 歌词语言的下拉框用的地区表（/amp/v1/storefronts，i18n.js 缓存）；主地区变了重新分组
  let storefrontMap = null;
  AmI18n.storefronts().then((map) => { if (!signal.aborted && map) { storefrontMap = map; sync(); syncPlayback(); } });
  signal.addEventListener('abort', AmI18n.onSettingsChange(() => { sync(); syncPlayback(); }), { once: true });

  /* ---------- 控件 ---------- */
  function row(label, desc, control, { id, wide } = {}) {
    return el('div', { className: `set-row${wide ? ' set-row-wide' : ''}` },
      el('span', { className: 'set-label' },
        el('span', { textContent: label, id: id ? `${id}-label` : '' }),
        desc ? el('span', { className: 'set-desc', textContent: desc }) : null),
      el('div', { className: 'set-control' }, control));
  }

  /** options：[value, label]，或 [组名, [[value, label]…]] 表示一个 optgroup */
  function select(key, options) {
    const option = ([value, label]) => Array.isArray(label)
      ? el('optgroup', { label: value }, ...label.map(option))
      : el('option', { value: String(value), textContent: label });
    const node = el('select', { className: 'set-select' }, ...options.map(option));
    node.addEventListener('change', () => set({ [key]: typeof DEFAULTS.download[key] === 'number' ? Number(node.value) : node.value }));
    controls.push((v) => { node.value = String(v[key]); });
    return node;
  }

  function toggle(key, label) {
    const input = el('input', { type: 'checkbox', className: 'set-switch-input' });
    input.setAttribute('switch', '');
    input.setAttribute('role', 'switch');
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => set({ [key]: input.checked }));
    controls.push((v) => { input.checked = !!v[key]; });
    return el('label', { className: 'set-switch' }, input, el('span', { className: 'set-switch-track', ariaHidden: 'true' }));
  }

  function number(key, min, max, label) {
    const input = el('input', { type: 'number', className: 'set-input set-number', min, max, step: 1 });
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => {
      const n = Math.round(Number(input.value));
      if (Number.isFinite(n)) set({ [key]: Math.min(max, Math.max(min, n)) });
      input.value = String(get()[key]);
    });
    controls.push((v) => { if (document.activeElement !== input) input.value = String(v[key]); });
    return input;
  }

  function text(key, placeholder, label, pattern) {
    const input = el('input', { type: 'text', className: 'set-input', placeholder, spellcheck: false, autocomplete: 'off' });
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => {
      const value = input.value.trim();
      if (pattern && value && !pattern.test(value)) { toast(t('set.invalid')); input.value = get()[key]; return; }
      set({ [key]: value });
    });
    controls.push((v) => { if (document.activeElement !== input) input.value = v[key]; });
    return input;
  }

  function segmented(key, options, label) {
    const group = el('div', { className: 'set-segmented', role: 'radiogroup' });
    group.setAttribute('aria-label', label);
    const pick = (value) => set({ [key]: value });
    const buttons = options.map(([value, text, disabled]) => {
      const b = el('button', { type: 'button', className: 'set-segment', textContent: text, disabled: !!disabled });
      b.setAttribute('role', 'radio');
      b.addEventListener('click', () => pick(value));
      group.append(b);
      return [value, b];
    });
    const syncGroup = wireRadioGroup(group, buttons, pick);
    controls.push((v) => syncGroup(v[key]));
    return group;
  }

  /** 模板可用的变量：按组列出该模板适用的，点击插入到光标处；ID 一组默认收起 */
  function templateVars(key, input) {
    const scope = TEMPLATE_SCOPES[key];
    const chip = (name) => {
      const b = el('button', { type: 'button', className: 'set-var', textContent: `{${name}}`, title: t(`set.var.${name}`) });
      b.addEventListener('mousedown', (e) => e.preventDefault()); // 保留文本框的焦点与光标
      b.addEventListener('click', () => {
        const token = name === 'tracknum' || name === 'index' ? `{${name}:02d}` : `{${name}}`;
        const start = input.selectionStart ?? input.value.length;
        const end = input.selectionEnd ?? start;
        input.setRangeText(token, start, end, 'end');
        input.dispatchEvent(new Event('input'));
        input.dispatchEvent(new Event('change'));
        input.focus();
      });
      return b;
    };
    const groups = TEMPLATE_VAR_GROUPS.map(([id, names]) => [id, names.filter((name) => scope.includes(name))]).filter(([, names]) => names.length)
      .map(([id, names]) => {
        const chips = el('div', { className: 'set-vars' }, ...names.map(chip));
        if (id === 'id') return el('details', { className: 'set-var-group' }, el('summary', { className: 'set-var-label', textContent: t(`set.varGroup.${id}`) }), chips);
        return el('div', { className: 'set-var-group' }, el('span', { className: 'set-var-label', textContent: t(`set.varGroup.${id}`) }), chips);
      });
    return el('div', { className: 'set-var-panel', hidden: true }, ...groups, el('span', { className: 'set-desc', textContent: t('set.varsDesc') }));
  }

  // 预览与实际下载一致：按路径长度限制截断后的结果（文件名按其所在的专辑 / 歌单文件夹计算）；
  // .set-preview 的 textContent 保持纯粹路径（箭头由 CSS ::before 绘制，供测试与复制）
  function template(key, label, kind, folderKey) {
    const input = el('input', { type: 'text', className: 'set-input set-template', spellcheck: false, autocomplete: 'off' });
    input.setAttribute('aria-label', label);
    const preview = el('div', { className: 'set-preview' });
    const warn = el('div', { className: 'set-template-warn', hidden: true });
    const vars = templateVars(key, input);
    const reset = el('button', { type: 'button', className: 'set-mini', textContent: t('set.default'), title: DEFAULTS.download[key] });
    let saved = {};
    const update = () => {
      const value = input.value.trim() || DEFAULTS.download[key];
      const folder = () => fitFolder(formatPath(saved[folderKey] || DEFAULTS.download[folderKey], SAMPLE));
      const path = kind === 'file' ? fitFile(folder(), formatPath(value, SAMPLE)) : fitFolder(formatPath(value, SAMPLE));
      preview.textContent = kind === 'file' ? `${path.join('/')}.m4a` : kind === 'zip' ? `${path.join(' - ')}.zip  ·  ${path.join('/')}/` : path.join('/');
      reset.disabled = value === DEFAULTS.download[key];
      const { unknown, outside } = templateIssues(key, value);
      const names = (list) => list.map((name) => `{${name}}`).join(' ');
      warn.replaceChildren(...[
        unknown.length && t('set.varUnknown', { names: names(unknown) }),
        outside.length && t('set.varOutside', { names: names(outside) }),
      ].filter(Boolean).map((text) => el('div', { textContent: text })));
      warn.hidden = !warn.childElementCount;
    };
    // 同一时间只展开一个模板的变量：最近获得焦点的那个
    input.addEventListener('focus', () => {
      if (openVars && openVars !== vars) openVars.hidden = true;
      vars.hidden = false;
      openVars = vars;
    });
    input.addEventListener('input', update);
    input.addEventListener('change', () => { set({ [key]: input.value.trim() || DEFAULTS.download[key] }); });
    controls.push((v) => { saved = v; if (document.activeElement !== input) input.value = v[key]; update(); });
    reset.addEventListener('click', () => { input.value = DEFAULTS.download[key]; set({ [key]: DEFAULTS.download[key] }); });
    return el('div', { className: 'set-template-box' }, el('div', { className: 'set-template-line' }, input, reset), vars, preview, warn);
  }

  /** 降级顺序：当前首选音质之后依次尝试的音质，可上移、下移、移除、添加；按首选音质分别保存 */
  function fallbackOrder() {
    const list = el('ol', { className: 'set-chain' });
    const add = el('select', { className: 'set-select set-chain-add' });
    add.setAttribute('aria-label', t('set.fallbackAdd'));
    const reset = el('button', { type: 'button', className: 'set-mini', textContent: t('set.default') });
    const chain = (v) => (Array.isArray(v.fallbackOrder[v.codec]) ? v.fallbackOrder[v.codec] : DEFAULT_FALLBACK[v.codec] || []);
    const save = (next) => {
      const v = get();
      set({ fallbackOrder: { ...v.fallbackOrder, [v.codec]: next } });
    };
    const mini = (icon, label, disabled, fn, extraClass = '') => {
      const b = el('button', { type: 'button', className: `set-mini set-chain-btn${extraClass ? ` ${extraClass}` : ''}`, innerHTML: icon, title: label, disabled });
      b.setAttribute('aria-label', label);
      b.addEventListener('click', fn);
      return b;
    };
    add.addEventListener('change', () => { if (add.value) save([...chain(get()), add.value]); });
    reset.addEventListener('click', () => {
      const v = get();
      const { [v.codec]: _, ...rest } = v.fallbackOrder;
      set({ fallbackOrder: rest });
    });
    controls.push((v) => {
      const items = chain(v);
      const move = (i, d) => {
        const next = [...items];
        [next[i], next[i + d]] = [next[i + d], next[i]];
        save(next);
      };
      list.replaceChildren(
        el('li', { className: 'set-chain-item is-first' },
          el('span', { className: 'set-chain-tag', textContent: t('set.fallbackFirst') }),
          el('span', { className: 'set-chain-name', textContent: t(`set.codec.${v.codec}`) })),
        ...items.map((c, i) => el('li', { className: 'set-chain-item' },
          el('span', { className: 'set-chain-tag', textContent: String(i + 1) }),
          el('span', { className: 'set-chain-name', textContent: t(`set.codec.${c}`) }),
          el('span', { className: 'set-chain-ops' },
            mini(ICON_UP, t('set.fallbackUp'), i === 0, () => move(i, -1)),
            mini(ICON_DOWN, t('set.fallbackDown'), i === items.length - 1, () => move(i, 1)),
            mini(ICON_CLOSE, t('set.fallbackRemove'), false, () => save(items.filter((x) => x !== c)), 'is-remove')))),
        ...(items.length ? [] : [el('li', { className: 'set-chain-empty', textContent: t('set.fallbackEmpty') })]));
      // 添加：其余音质按首选音质下拉框的分组列出
      const rest = (c) => c !== v.codec && !items.includes(c);
      add.replaceChildren(el('option', { value: '', textContent: t('set.fallbackAdd') }),
        ...CODEC_GROUPS.filter(([, codecs]) => codecs.some(rest)).map(([group, codecs]) => el('optgroup', { label: t(`set.codecGroup.${group}`) },
          ...codecs.filter(rest).map((c) => el('option', { value: c, textContent: t(`set.codec.${c}`) })))));
      add.value = '';
      add.disabled = !OPTIONS.download.codec.some(rest);
      reset.disabled = !Array.isArray(v.fallbackOrder[v.codec]);
    });
    return el('div', { className: 'set-chain-box' }, list, el('div', { className: 'set-mini-row' }, add, reset));
  }

  /**
   * 功能卡片（封面、歌词共用）：标题行是图标 + 名称说明 + 开关，关闭时只剩标题行。
   * prefix：i18n 前缀（如 set.cover），kind 为 embed / save
   */
  function featurePanel({ prefix, kind, icon, on, setOn }, ...children) {
    const title = t(`${prefix}.${kind}`);
    const input = el('input', { type: 'checkbox', className: 'set-switch-input' });
    input.setAttribute('switch', '');
    input.setAttribute('role', 'switch');
    input.setAttribute('aria-label', title);
    input.addEventListener('change', () => setOn(input.checked));
    const head = el('label', { className: 'set-cover-head' },
      el('span', { className: 'set-cover-icon', innerHTML: icon, ariaHidden: 'true' }),
      el('span', { className: 'set-label' }, el('span', { textContent: title }), el('span', { className: 'set-desc', textContent: t(`${prefix}.${kind}Desc`) })),
      el('span', { className: 'set-switch' }, input, el('span', { className: 'set-switch-track', ariaHidden: 'true' })));
    const body = el('div', { className: 'set-cover-body' }, ...children);
    const panel = el('div', { className: `set-cover is-${kind}` }, head, body);
    controls.push((v) => {
      const enabled = on(v);
      input.checked = enabled;
      panel.classList.toggle('is-off', !enabled);
      body.hidden = !enabled;
    });
    return panel;
  }
  const coverField = (key, ...control) => el('div', { className: 'set-cover-field' },
    el('span', { className: 'set-cover-key', textContent: t(key) }), el('div', { className: 'set-cover-value' }, ...control));

  /** 封面卡片：格式与尺寸为分段按钮（尺寸含常用挡位、原图与自定义），底部预览请求的地址结尾 */
  function coverPanel({ kind, icon, on, setOn, format, size, original, warn }) {
    const formats = segmented(format, OPTIONS.download.coverFormat.map((f) => [f, t(`set.coverFormat.${f}`)]), t('set.cover.format'));

    // 尺寸：挡位 / 原图 / 自定义（选自定义或尺寸不是挡位时露出数字框）
    let custom = false;
    const pick = (value) => {
      custom = value === 'custom';
      if (value === 'original') set({ [original]: true });
      else if (custom) { set({ [original]: false }); requestAnimationFrame(() => { px.focus(); px.select(); }); }
      else set({ [original]: false, [size]: value });
    };
    const [sizes, syncSizes] = radios(t('set.cover.size'),
      [...COVER_SIZES.map((n) => [n, String(n)]), ['original', t('set.cover.original')], ['custom', t('set.cover.custom')]], pick);
    const px = number(size, 100, 10000, t('set.cover.size'));
    const pxBox = el('span', { className: 'set-unit-box set-cover-px' }, px, el('span', { className: 'set-unit', textContent: 'px' }));

    const url = el('code', { className: 'set-cover-url' });
    const spec = el('span', { className: 'set-cover-spec' });
    const note = warn ? el('span', { className: 'set-cover-warn', textContent: t('set.cover.embedWarn') }) : null;
    const panel = featurePanel({ prefix: 'set.cover', kind, icon, on, setOn },
      coverField('set.cover.format', formats),
      coverField('set.cover.size', sizes, pxBox),
      el('div', { className: 'set-cover-preview' }, url, spec),
      note);

    controls.push((v) => {
      if (!COVER_SIZES.includes(v[size])) custom = true;
      const current = v[original] ? 'original' : custom ? 'custom' : v[size];
      syncSizes(current);
      pxBox.hidden = current !== 'custom';
      url.textContent = coverUrl(SAMPLE_ARTWORK, v[format], v[original] ? 'original' : v[size]).split('/').pop();
      spec.textContent = `${v[original] ? t('set.cover.originalSize') : `${v[size]} × ${v[size]}`} · ${t(`set.cover.spec.${v[format]}`)}`;
      if (note) note.hidden = !warn(v);
    });
    return panel;
  }

  /**
   * 歌词：与封面相同的「嵌入到歌曲 / 另存为文件」两张卡片，下面是两者共用的 LRC 内容（时间轴、附加行，附实时预览）与歌词语言
   */
  function lyricsSection(o) {
    const embedFormats = segmented('lyricsEmbedFormat', o.lyricsFormat.map((f) => [f, f.toUpperCase()]), t('set.lyrics.format'));
    const tag = el('code', { className: 'set-cover-url is-tag' });
    const embedSpec = el('span', { className: 'set-cover-spec' });
    const embedWarn = el('span', { className: 'set-cover-warn', textContent: t('set.lyrics.embedWarn') });
    const embedPanel = featurePanel({
      prefix: 'set.lyrics', kind: 'embed', icon: ICON_LYRICS_EMBED,
      on: (v) => v.embed.includes('lyrics'),
      setOn: (on) => set({ embed: TAG_FIELDS.filter((f) => (f === 'lyrics' ? on : get().embed.includes(f))) }),
    }, coverField('set.lyrics.format', embedFormats), el('div', { className: 'set-cover-preview' }, tag, embedSpec), embedWarn);
    controls.push((v) => {
      tag.textContent = t('set.lyrics.embedTag', { format: v.lyricsEmbedFormat.toUpperCase() });
      embedSpec.textContent = t(`set.lyrics.embedSpec.${v.lyricsEmbedFormat}`);
      embedWarn.hidden = v.lyricsEmbedFormat !== 'ttml';
    });

    const formats = segmented('lyricsFormat', o.lyricsFormat.map((f) => [f, f.toUpperCase()]), t('set.lyrics.format'));
    const file = el('code', { className: 'set-cover-url is-file' });
    const spec = el('span', { className: 'set-cover-spec' });
    const savePanel = featurePanel({
      prefix: 'set.lyrics', kind: 'save', icon: ICON_LYRICS_SAVE,
      on: (v) => v.saveLyrics, setOn: (on) => set({ saveLyrics: on }),
    }, coverField('set.lyrics.format', formats), el('div', { className: 'set-cover-preview' }, file, spec));
    controls.push((v) => {
      const folder = fitFolder(formatPath(v.albumFolder || DEFAULTS.download.albumFolder, SAMPLE));
      file.textContent = `${fitFile(folder, formatPath(v.songFile || DEFAULTS.download.songFile, SAMPLE)).pop()}.${v.lyricsFormat}`;
      spec.textContent = t(`set.lyrics.spec.${v.lyricsFormat}`);
    });

    const [timing, syncTiming] = radios(t('set.lyrics.timing'),
      [['line', t('set.lyrics.timing.line')], ['word', t('set.lyrics.timing.word')]], (value) => set({ syllable: value === 'word' }));
    const timingDesc = el('span', { className: 'set-desc' });
    const chip = (key, label) => {
      const b = el('button', { type: 'button', className: 'set-chip' },
        el('span', { className: 'set-chip-mark', innerHTML: ICON_CHECK, ariaHidden: 'true' }), el('span', { textContent: label }));
      b.addEventListener('click', () => set({ [key]: !get()[key] }));
      controls.push((v) => b.setAttribute('aria-pressed', String(!!v[key])));
      return b;
    };
    const extras = el('div', { className: 'set-chips' },
      chip('lyricsTranslation', t('set.lyrics.extra.translation')),
      chip('lyricsPronunciation', t('set.lyrics.extra.pronunciation')));
    const preview = el('pre', { className: 'set-lrc', ariaLabel: t('set.lyrics.preview') });
    const lrcBox = el('div', { className: 'set-lyrics-lrc' },
      el('div', { className: 'set-lyrics-lrc-head' },
        el('span', { className: 'set-label' }, el('span', { textContent: t('set.lyrics.lrc') }), el('span', { className: 'set-desc', textContent: t('set.lyrics.lrcDesc') }))),
      el('div', { className: 'set-lyrics-grid' },
        el('div', { className: 'set-lyrics-opts' },
          el('div', { className: 'set-cover-field' }, el('span', { className: 'set-cover-key', textContent: t('set.lyrics.timing') }),
            el('div', { className: 'set-cover-value' }, timing), timingDesc),
          el('div', { className: 'set-cover-field' }, el('span', { className: 'set-cover-key', textContent: t('set.lyrics.extra') }),
            extras, el('span', { className: 'set-desc', textContent: t('set.lyrics.extraDesc') }))),
        preview));
    controls.push((v) => {
      syncTiming(v.syllable ? 'word' : 'line');
      timingDesc.textContent = t(`set.lyrics.timingDesc.${v.syllable ? 'word' : 'line'}`);
      let lrc = '';
      try { lrc = ttmlToLrc(sampleTtml((v.lyricsScript || 'en-Latn').split('-').pop()), { syllable: v.syllable, translation: v.lyricsTranslation, pronunciation: v.lyricsPronunciation }); } catch { /* 预览失败时留空 */ }
      preview.replaceChildren(...lrc.split('\n').map(lrcLine));
      lrcBox.hidden = !((v.embed.includes('lyrics') && v.lyricsEmbedFormat === 'lrc') || (v.saveLyrics && v.lyricsFormat === 'lrc'));
    });

    const langRow = row(t('set.lyricsLang'), t('set.lyricsLangDesc'), langSelect('lyricsLang', t('set.followMeta'), t('set.lyricsLang'), { all: true }));
    langRow.classList.add('set-lyrics-lang');
    const scriptLine = scriptRow(DOWNLOAD_BIND, 'set.lyricsScriptDesc');
    scriptLine.classList.add('set-lyrics-lang');
    controls.push((v) => { langRow.hidden = scriptLine.hidden = !(v.embed.includes('lyrics') || v.saveLyrics); });
    return [el('div', { className: 'set-covers' }, embedPanel, savePanel), lrcBox, langRow, scriptLine];
  }

  /** 语言、发音文字下拉框绑定的设置分组：默认为下载（controls / set），播放页传 PLAY_BIND */
  const DOWNLOAD_BIND = { push: (fn) => controls.push(fn), write: (patch) => set(patch) };

  /**
   * 发音文字一行：下拉框（每项带几个该文字的字母作示例），说明随选中的文字变化
   */
  function scriptRow(bind, introKey) {
    const node = row(t('set.lyricsScript'), ' ', scriptSelect(bind));
    const desc = node.querySelector('.set-desc');
    bind.push((v) => {
      const code = v.lyricsScript ? v.lyricsScript.split('-').pop() : 'Latn';
      const sample = SCRIPT_SAMPLES[code];
      const detail = ['Latn', 'Hang', 'Kana'].includes(code) ? t(`set.scriptDesc.${code}`)
        : sample ? t('set.scriptDesc.none', { sample }) : t('set.scriptDesc.unknown');
      desc.textContent = `${t(introKey)} ${detail}`;
    });
    return node;
  }

  /** 发音文字的下拉框：默认（拉丁字母）与实测有发音的文字在前，其余文字另成一组；已保存的未知值单独保留 */
  function scriptSelect(bind = DOWNLOAD_BIND) {
    const node = el('select', { className: 'set-select set-lang' });
    node.setAttribute('aria-label', t('set.lyricsScript'));
    const MORE = '__more__';
    let expanded = false;
    let saved = '';
    node.addEventListener('change', () => {
      if (node.value !== MORE) { bind.write({ lyricsScript: node.value }); return; }
      expanded = true;
      fill(saved);
      try { node.showPicker(); } catch { /* 忽略 */ }
    });
    const scriptName = (code) => (code === 'Hans' ? t('set.scriptHans') : displayName('script', code));
    const label = (code) => `${code === 'Latn' ? t('set.scriptLatn') : scriptName(code)} · ${SCRIPT_SAMPLES[code]}…`;
    const option = (tag, text = label(tag.split('-').pop())) => el('option', { value: tag, textContent: text });
    function fill(current) {
      saved = current;
      const known = [...LYRICS_SCRIPTS, ...LYRICS_SCRIPTS_OTHER];
      const showOther = expanded || LYRICS_SCRIPTS_OTHER.includes(current);
      node.replaceChildren(...[
        el('optgroup', { label: t('set.scriptWorks') },
          option('', `${label('Latn')} · ${t('settings.default')}`),
          ...LYRICS_SCRIPTS.map((tag) => option(tag))),
        current && !known.includes(current) ? option(current, current) : null,
        showOther
          ? el('optgroup', { label: t('set.scriptOther') }, ...LYRICS_SCRIPTS_OTHER.map((tag) => option(tag)))
          : el('option', { value: MORE, textContent: t('set.scriptMore') }),
      ].filter(Boolean));
      node.value = current;
    }
    bind.push((v) => fill(v.lyricsScript));
    return node;
  }

  /**
   * 语言下拉框（取代手填 BCP 47）：空 = 跟随…；当前主地区在 /amp/v1/storefronts 里支持的语言（默认语言在前）
   */
  function langSelect(key, emptyLabel, label, { all = false, bind = DOWNLOAD_BIND } = {}) {
    const node = el('select', { className: 'set-select set-lang' });
    node.setAttribute('aria-label', label);
    node.addEventListener('change', () => bind.write({ [key]: node.value }));
    const collator = new Intl.Collator(AmI18n.lang === 'zh' ? 'zh-CN' : 'en');
    const fill = (v) => {
      const cc = AmI18n.storefront;
      const sf = storefrontMap && storefrontMap[cc];
      const here = sf ? [sf.default, ...sf.tags.filter((tag) => tag !== sf.default)] : [];
      const others = all && storefrontMap
        ? [...new Set(Object.values(storefrontMap).flatMap((s) => s.tags))].filter((tag) => !here.includes(tag))
          .sort((a, b) => collator.compare(langName(a), langName(b)))
        : [];
      const option = (tag, suffix = '') => el('option', { value: tag, textContent: `${langName(tag)} · ${tag}${suffix}` });
      const saved = v[key];
      node.replaceChildren(...[
        el('option', { value: '', textContent: emptyLabel }),
        saved && !here.includes(saved) && !others.includes(saved) ? option(saved) : null,
        here.length ? el('optgroup', { label: t('set.langHere', { region: regionName(cc) }) },
          ...here.map((tag) => option(tag, tag === sf.default ? ` · ${t('settings.default')}` : ''))) : null,
        others.length ? el('optgroup', { label: t('set.langOther') }, ...others.map((tag) => option(tag))) : null,
      ].filter(Boolean));
      node.value = saved;
    };
    bind.push(fill);
    return node;
  }

  /** 预览的一行：行首时间、逐字时间分别着色；发音、翻译行（示例里的固定文字）整行变淡 */
  function lrcLine(line) {
    const words = line.replace(/\[[^\]]*\]|<[^>]*>/g, '');
    const kind = SAMPLE_LYRICS.some((l) => Object.values(l.roman).some((r) => r.join(' ') === words)) ? ' is-pr' : SAMPLE_LYRICS.some((l) => t(l.tr) === words) ? ' is-tr' : '';
    return el('div', { className: `set-lrc-line${kind}` }, ...line.split(/(\[[^\]]*\]|<[^>]*>)/).filter(Boolean).map((part) => (
      part.startsWith('[') ? el('span', { className: 'set-lrc-time', textContent: part })
        : part.startsWith('<') ? el('span', { className: 'set-lrc-word', textContent: part })
          : document.createTextNode(part))));
  }

  /** 示例歌词的 TTML（逐字时间，行内的翻译与发音），与 Apple Music 的结构一致 */
  function sampleTtml(script) {
    const xml = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
    const lines = SAMPLE_LYRICS.map(({ begin, words, roman: romans, tr }) => {
      const roman = romans[script];
      let at = begin;
      const spans = words.map((w, i) => {
        const end = at + w.length * 0.32;
        const span = [`<span begin="${at.toFixed(2)}" end="${end.toFixed(2)}">${xml(w)}</span>`, roman ? `<span begin="${at.toFixed(2)}" end="${end.toFixed(2)}">${xml(roman[i])}</span>` : ''];
        at = end;
        return span;
      });
      return `<p begin="${begin.toFixed(2)}" end="${at.toFixed(2)}">${spans.map((s) => s[0]).join('')}`
        + (roman ? `<span ttm:role="x-roman">${spans.map((s) => s[1]).join(' ')}</span>` : '')
        + `<span ttm:role="x-translation">${xml(t(tr))}</span></p>`;
    });
    return '<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word">'
      + `<body><div>${lines.join('')}</div></body></tt>`;
  }

  /** Apple 分组卡片；支持紧贴卡片下方的分组脚注（Apple Settings 风格的组外说明） */
  function section(id, titleKey, ...rows) {
    return el('section', { className: 'set-group', id },
      el('h2', { className: 'set-group-title', textContent: t(titleKey) }),
      el('div', { className: 'set-card' }, ...rows));
  }
  function withFooter(group, ...nodes) {
    group.append(el('div', { className: 'set-group-footer' }, ...nodes));
    return group;
  }

  /* ---------- 播放：prefs 的 playback 与 joc 分组，修改立即生效 ---------- */
  const playControls = [];
  const setPlay = (patch) => prefs.set('playback', patch);
  const setJoc = (patch) => prefs.set('joc', patch);
  const PLAY_BIND = { push: (fn) => playControls.push(({ play }) => fn(play)), write: (patch) => setPlay(patch) };

  /** 单选按钮组（分段样式）：options 为 [value, label]，onPick(value)；返回 [节点, 同步函数] */
  function radios(label, options, onPick) {
    const group = el('div', { className: 'set-segmented', role: 'radiogroup' });
    group.setAttribute('aria-label', label);
    const buttons = options.map(([value, text]) => {
      const b = el('button', { type: 'button', className: 'set-segment', textContent: text });
      b.setAttribute('role', 'radio');
      b.addEventListener('click', () => onPick(value));
      group.append(b);
      return [value, b];
    });
    return [group, wireRadioGroup(group, buttons, onPick)];
  }

  /** 音质卡片：四个挡位，带 4 格清晰度标尺与选中勾选徽标，每个写明格式与每分钟大约的流量 */
  function qualityPicker(key, label) {
    const group = el('div', { className: 'set-tiers', role: 'radiogroup' });
    group.setAttribute('aria-label', label);
    const pick = (tier) => setPlay({ [key]: tier });
    const cards = OPTIONS.playback.quality.map((tier) => {
      const bars = el('span', { className: 'set-tier-bars', ariaHidden: 'true' }, el('i'), el('i'), el('i'), el('i'));
      const check = el('span', { className: 'set-tier-check', innerHTML: ICON_CHECK, ariaHidden: 'true' });
      const b = el('button', { type: 'button', className: `set-tier is-${tier}` },
        el('span', { className: 'set-tier-top' }, bars, check),
        el('span', { className: 'set-tier-name', textContent: t(`set.tier.${tier}`) }),
        el('span', { className: 'set-tier-spec', textContent: t(`set.tier.${tier}Spec`) }),
        el('span', { className: 'set-tier-data', textContent: t(`set.tier.${tier}Data`) }));
      b.setAttribute('role', 'radio');
      b.addEventListener('click', () => pick(tier));
      group.append(b);
      return [tier, b];
    });
    const syncGroup = wireRadioGroup(group, cards, pick);
    playControls.push(({ play }) => syncGroup(play[key]));
    return group;
  }

  function dbInput(label, min, field) {
    const input = el('input', { type: 'number', className: 'set-input set-number', min, max: 0, step: 1 });
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => {
      const n = Math.round(Number(input.value));
      if (Number.isFinite(n)) setJoc({ [field]: Math.min(0, Math.max(min, n)) });
      input.value = String(prefs.get('joc')[field]);
    });
    playControls.push(({ joc }) => { if (document.activeElement !== input) input.value = String(joc[field]); });
    return el('div', { className: 'set-unit-box' }, input, el('span', { className: 'set-unit', textContent: 'dB' }));
  }

  /** 分组目录（用于播放与下载两个长标签页）：宽屏右侧吸顶，窄屏横向胶囊滚动条 */
  function renderToc(nav, tabName, groups) {
    nav.replaceChildren(
      el('span', { className: 'set-toc-heading', textContent: t('set.tocHeading'), ariaHidden: 'true' }),
      el('div', { className: 'set-toc-list' }, ...groups.map(([id, key], index) => {
        const a = el('a', { href: `#${id}`, className: 'set-toc-link', textContent: t(key) });
        a.dataset.tocFor = id;
        if (index === 0) a.setAttribute('aria-current', 'location');
        a.addEventListener('click', (e) => {
          e.preventDefault();
          showTab(tabName, id);
        });
        return a;
      })));
  }

  /** 仅横向滚动目录自身以露出当前项（避免 scrollIntoView 拉动外层页面；Safari / Firefox 尚不支持 container: 'nearest'） */
  function revealTocItem(list, item) {
    if (!list || list.scrollWidth <= list.clientWidth + 2) return;
    const style = getComputedStyle(list);
    const padStart = parseFloat(style.scrollPaddingLeft) || 0;
    const padEnd = parseFloat(style.scrollPaddingRight) || 0;
    const listRect = list.getBoundingClientRect();
    const itemRect = item.getBoundingClientRect();
    let delta = 0;
    if (itemRect.left < listRect.left + padStart) delta = itemRect.left - (listRect.left + padStart);
    else if (itemRect.right > listRect.right - padEnd) delta = itemRect.right - (listRect.right - padEnd);
    if (!delta) return;
    const maxLeft = list.scrollWidth - list.clientWidth;
    const target = Math.max(0, Math.min(maxLeft, list.scrollLeft + delta));
    if (Math.abs(target - list.scrollLeft) > 0.5) list.scrollTo({ left: target });
  }

  function markToc(nav, id, { onlyOnChange = false } = {}) {
    if (!nav) return;
    let active = null;
    let changed = false;
    for (const a of nav.querySelectorAll('.set-toc-link')) {
      if (a.dataset.tocFor === id) {
        active = a;
        if (a.getAttribute('aria-current') !== 'location') {
          a.setAttribute('aria-current', 'location');
          changed = true;
        }
      } else if (a.hasAttribute('aria-current')) {
        a.removeAttribute('aria-current');
      }
    }
    if (active && (!onlyOnChange || changed)) revealTocItem(nav.querySelector('.set-toc-list'), active);
  }

  /** 滚动监听：把当前位于视口上方的分组同步高亮到对应目录 */
  function attachScrollSpy() {
    spyObserver?.disconnect();
    spyObserver = null;
    if (typeof IntersectionObserver !== 'function') return;
    const panel = root.querySelector(`#${activeTab}`);
    const nav = activeTab === 'playback' ? playbackToc : activeTab === 'download' ? downloadToc : null;
    if (!panel || !nav || panel.hidden) return;
    const groups = [...panel.querySelectorAll('.set-group[id]')];
    if (!groups.length) return;
    const visible = new Set();
    spyObserver = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting) visible.add(entry.target);
        else visible.delete(entry.target);
      }
      const active = groups.find((g) => visible.has(g));
      if (active) markToc(nav, active.id, { onlyOnChange: true });
    }, { rootMargin: '-96px 0px -58% 0px', threshold: 0 });
    for (const g of groups) spyObserver.observe(g);
  }
  signal.addEventListener('abort', () => spyObserver?.disconnect(), { once: true });

  // 歌词字体分组（settings-fonts.mjs）的监听随每次重绘（切换界面语言）与离开设置页中止
  let fontsAbort = null;
  signal.addEventListener('abort', () => fontsAbort?.abort(), { once: true });

  function renderPlayback() {
    playControls.length = 0;
    fontsAbort?.abort();
    fontsAbort = new AbortController();

    // 音质：Wi-Fi 与移动数据分别设置，标出当前网络用的是哪一个
    const networkNote = el('p', { className: 'set-network' });
    const networkRow = (kind, icon) => {
      const badge = el('span', { className: 'set-badge', textContent: t('set.networkNow') });
      const node = row(t(`set.net.${kind}`), t(`set.net.${kind}Desc`), qualityPicker(kind, t(`set.net.${kind}`)), { wide: true });
      node.querySelector('.set-label > span').prepend(el('span', { className: 'set-net-icon', innerHTML: icon, ariaHidden: 'true' }));
      node.querySelector('.set-label > span').append(badge);
      playControls.push(({ live }) => { badge.hidden = (live.network === 'cellular' ? 'cellular' : 'wifi') !== kind; });
      return node;
    };
    playControls.push(({ live }) => {
      networkNote.textContent = t(live.network ? 'set.networkDetected' : 'set.networkUnknown', { name: t(`set.net.${live.network || 'wifi'}`) });
    });
    const quality = withFooter(
      section('play-quality', 'set.playQuality', networkRow('wifi', ICON_WIFI), networkRow('cellular', ICON_CELLULAR)),
      networkNote,
      el('p', { className: 'set-footer-note', textContent: t('set.playQualityNote') }));

    // 歌曲之间的过渡（player.js 的 Mixer）
    const [transition, syncTransition] = radios(t('set.transitionMode'),
      OPTIONS.playback.transition.map((v) => [v, t(`set.transition.${v}`)]), (v) => setPlay({ transition: v }));
    const transitionRow = row(t('set.transitionMode'), '', transition, { wide: true });
    const transitionDesc = transitionRow.querySelector('.set-label').appendChild(el('span', { className: 'set-desc' }));
    const seconds = el('input', { type: 'number', className: 'set-input set-number', min: 1, max: 12, step: 1 });
    seconds.setAttribute('aria-label', t('set.crossfade'));
    seconds.addEventListener('change', () => {
      const n = Math.round(Number(seconds.value));
      if (Number.isFinite(n)) setPlay({ crossfade: Math.min(12, Math.max(1, n)) });
      seconds.value = String(prefs.get('playback').crossfade);
    });
    const secondsRow = row(t('set.crossfade'), t('set.crossfadeDesc'),
      el('div', { className: 'set-unit-box' }, seconds, el('span', { className: 'set-unit', textContent: 's' })));
    playControls.push(({ play }) => {
      syncTransition(play.transition);
      transitionDesc.textContent = t(`set.transitionDesc.${play.transition}`);
      secondsRow.hidden = play.transition !== 'crossfade';
      if (document.activeElement !== seconds) seconds.value = String(play.crossfade);
    });
    const transitions = withFooter(
      section('transition', 'set.transition', transitionRow, secondsRow),
      el('p', { className: 'set-footer-note', textContent: volumeControllable() ? t('set.transitionAlbum') : t('set.transitionUnsupported') }));

    // 空间音频：全景声是否优先，以及 E-AC-3 的渲染方式（JOC）
    const [spatial, syncSpatial] = radios(t('set.spatial'), OPTIONS.playback.spatial.map((v) => [v, t(`set.spatial.${v}`)]), (v) => setPlay({ spatial: v }));
    const spatialRow = row(t('set.spatial'), '', spatial);
    const spatialDesc = spatialRow.querySelector('.set-label').appendChild(el('span', { className: 'set-desc' }));
    playControls.push(({ play, live, joc }) => {
      syncSpatial(play.spatial);
      const key = play.spatial === 'auto' ? (joc.mode !== 'off' ? 'autoOn' : 'autoOff') : play.spatial;
      spatialDesc.textContent = t(`set.spatialDesc.${key}`) + (live.quality === 'efficient' && play.spatial !== 'off' ? ` ${t('set.spatialEfficient')}` : '');
    });

    const [mode, syncMode] = radios(t('set.jocMode'), OPTIONS.joc.mode.map((v) => [v, t(`set.joc.${v}`)]), (v) => setJoc({ mode: v }));
    playControls.push(({ joc }) => syncMode(joc.mode));

    // Dolby Rosella：距离档位（Near / Mid / Far）与 .personalized_headphone 模型（内置 Studio2F、20 套 SADIE II 转换预设或用户导入的个性化 PHRTF）
    const [rosellaProfile, syncRosellaProfile] = radios(t('set.jocRosellaProfile'),
      OPTIONS.joc.rosellaProfile.map((v) => [v, t(`set.jocRosella.${v}`)]), (v) => setJoc({ rosellaProfile: v }));
    const rosellaProfileRow = row(t('set.jocRosellaProfile'), t('set.jocRosellaProfileDesc'), rosellaProfile);
    const rosellaCustomOpt = el('option', { value: '__custom__', hidden: true });
    const rosellaModel = el('select', { className: 'set-select' },
      rosellaCustomOpt,
      ...OPTIONS.joc.rosellaModel.map((name) => el('option', {
        value: name,
        textContent: name === 'builtin' ? t('set.jocRosellaBuiltinName') : `SADIE II · ${name}`,
      })));
    rosellaModel.setAttribute('aria-label', t('set.jocRosellaModel'));
    rosellaModel.addEventListener('change', () => {
      if (rosellaModel.value === '__custom__') return;
      setJoc({ rosellaModel: rosellaModel.value, rosellaCustomName: '' });
    });
    const rosellaFile = el('input', { type: 'file', accept: '.personalized_headphone,.json,application/json', hidden: true });
    const rosellaImport = el('button', { type: 'button', className: 'set-btn', textContent: t('set.jocRosellaImport') });
    const rosellaReset = el('button', { type: 'button', className: 'set-btn set-btn-plain', textContent: t('set.jocRosellaBuiltin') });
    rosellaImport.addEventListener('click', () => { rosellaFile.value = ''; rosellaFile.click(); });
    rosellaReset.addEventListener('click', () => { clearRosellaPhrtf(); toast(t('set.jocRosellaResetDone')); });
    rosellaFile.addEventListener('change', async () => {
      const file = rosellaFile.files && rosellaFile.files[0];
      if (!file) return;
      if (file.size > 4 * 1024 * 1024) { toast(t('set.jocRosellaTooLarge')); return; }
      rosellaImport.disabled = true;
      try {
        const text = await file.text();
        if (window.AmHook && typeof window.AmHook.validateRosella === 'function') {
          await window.AmHook.validateRosella(text);
        }
        let label = file.name.replace(/\.(personalized_headphone|json)$/i, '');
        try {
          const meta = JSON.parse(text)?.personalized_hrtf?.phrtf_capture_metadata;
          if (meta && typeof meta.name === 'string' && meta.name.trim()) label = meta.name.trim();
          else if (meta && typeof meta.label === 'string' && meta.label.trim()) label = meta.label.trim();
        } catch {}
        setRosellaPhrtf(label, text);
        toast(t('set.jocRosellaImported', { name: label }));
      } catch (err) {
        toast(t('set.jocRosellaInvalid', { msg: err && err.message ? err.message : String(err) }));
      } finally {
        rosellaImport.disabled = false;
      }
    });
    const rosellaModelRow = row(t('set.jocRosellaModel'), t('set.jocRosellaModelDesc'),
      el('div', { className: 'set-folder' }, rosellaModel, rosellaImport, rosellaReset, rosellaFile));
    rosellaModelRow.querySelector('.set-desc').append(' ', el('a', {
      href: 'https://www.york.ac.uk/sadie-project/database.html', target: '_blank', rel: 'noopener noreferrer', textContent: t('set.jocDatasetLink'),
    }));

    // 空间化立体声（ALAC / 立体声 AAC），与全景声的渲染方式无关
    const [stereo, syncStereo] = radios(t('set.stereoSpatial'), [['off', t('set.joc.off')], ['on', t('set.stereoSpatial.on')]], (v) => setJoc({ stereo: v === 'on' }));
    playControls.push(({ joc }) => syncStereo(joc.stereo ? 'on' : 'off'));

    // Apple 空间音频耳机预设（General / Movie，Apple 模式或开启空间化立体声时显示）
    const applePreset = el('select', { className: 'set-select' },
      ...OPTIONS.joc.applePreset.map((name) => el('option', { value: name, textContent: name })));
    applePreset.setAttribute('aria-label', t('set.jocApplePreset'));
    applePreset.addEventListener('change', () => setJoc({ applePreset: applePreset.value }));
    const applePresetRow = row(t('set.jocApplePreset'), t('set.jocApplePresetDesc'), applePreset);
    const gainRow = row(t('set.jocGain'), t('set.jocGainDesc'), dbInput(t('set.jocGain'), -60, 'gain'));
    playControls.push(({ joc }) => {
      syncRosellaProfile(joc.rosellaProfile || 'mid');
      rosellaCustomOpt.hidden = !joc.rosellaCustomName;
      if (joc.rosellaCustomName) rosellaCustomOpt.textContent = joc.rosellaCustomName;
      rosellaModel.value = joc.rosellaCustomName ? '__custom__' : (joc.rosellaModel || 'builtin');
      rosellaReset.hidden = !joc.rosellaCustomName;
      applePreset.value = joc.applePreset;
      rosellaProfileRow.hidden = joc.mode !== 'rosella';
      rosellaModelRow.hidden = joc.mode !== 'rosella';
      applePresetRow.hidden = joc.mode !== 'apple' && !joc.stereo;
      gainRow.hidden = joc.mode === 'off';
    });
    const spatialSection = section('spatial', 'set.spatialSection',
      spatialRow, row(t('set.joc'), t('set.jocModeDesc'), mode, { wide: true }),
      rosellaProfileRow, rosellaModelRow, row(t('set.stereoSpatial'), t('set.stereoSpatialDesc'), stereo), applePresetRow, gainRow);

    // 非空间音频（ALAC / 立体声 AAC）的音量补偿
    const volume = section('volume', 'set.volume',
      row(t('set.stereoGain'), t('set.stereoGainDesc'), dbInput(t('set.stereoGain'), -20, 'stereoGain')));

    // 歌词界面请求 Apple Music 歌词用的语言与发音文字
    const lyrics = section('play-lyrics', 'set.lyrics',
      row(t('set.lyricsLang'), t('set.lyricsLangDesc'), langSelect('lyricsLang', t('set.followCatalog'), t('set.lyricsLang'), { all: true, bind: PLAY_BIND })),
      scriptRow(PLAY_BIND, 'set.playLyricsScriptDesc'));

    const playReset = resetAction('set.playReset', () => {
      prefs.reset('playback');
      prefs.reset('joc');
      toast(t('set.playResetDone'));
    });

    // 歌词字体：字体库与添加字体，保存在浏览器的 IndexedDB 里，「恢复默认」不影响
    const fonts = fontSection({ section, toast, signal: fontsAbort.signal });

    playbackHost.replaceChildren(quality, transitions, spatialSection, volume, lyrics, fonts, el('div', { className: 'set-footer' }, playReset.box));
    renderToc(playbackToc, 'playback', [
      ['play-quality', 'set.playQuality'], ['transition', 'set.transition'], ['spatial', 'set.spatialSection'],
      ['volume', 'set.volume'], ['play-lyrics', 'set.lyrics'], ['lyrics-font', 'set.font.title'],
    ]);
    syncPlayback();
  }

  function syncPlayback() {
    const play = prefs.get('playback');
    const state = { play, joc: prefs.get('joc'), live: playbackFor(play) };
    for (const fn of playControls) fn(state);
  }
  signal.addEventListener('abort', onNetworkChange(syncPlayback), { once: true });

  /* ---------- 下载各分组 ---------- */
  function render() {
    controls.length = 0;
    const o = OPTIONS.download;
    const opfs = AmDecrypt.opfsSupported();

    const tagNameRow = row(t('set.alacCheckTagName'), t('set.alacCheckTagNameDesc'), text('alacCheckTagName', DEFAULTS.download.alacCheckTagName, t('set.alacCheckTagName'), TAG_NAME));
    const orderRow = row(t('set.fallbackOrder'), t('set.fallbackOrderDesc'), fallbackOrder(), { wide: true });
    controls.push((v) => { orderRow.hidden = !v.fallback; });
    const quality = section('quality', 'set.quality',
      row(t('set.codec'), t('set.codecDesc'), select('codec', CODEC_GROUPS.map(([group, list]) => [t(`set.codecGroup.${group}`), list.map((c) => [c, t(`set.codec.${c}`)])]))),
      row(t('set.alacMax'), t('set.alacMaxDesc'), select('alacMax', o.alacMax.map((n) => [n, `${n / 1000} kHz`]))),
      row(t('set.atmosMax'), t('set.atmosMaxDesc'), select('atmosMax', o.atmosMax.map((n) => [n, `${n} (${n % 1000} kbps)`]))),
      row(t('set.fallback'), t('set.fallbackDesc'), toggle('fallback', t('set.fallback'))),
      orderRow,
      row(t('set.alacRepair'), t('set.alacRepairDesc'), toggle('alacRepair', t('set.alacRepair'))),
      row(t('set.alacCheckTag'), t('set.alacCheckTagDesc'), toggle('alacCheckTag', t('set.alacCheckTag'))),
      tagNameRow);
    controls.push((v) => { tagNameRow.hidden = !v.alacCheckTag; });

    const mv = section('mv', 'set.mvSection',
      row(t('set.mv'), opfs ? t('set.mvDesc') : t('set.mvNoOpfs'), toggle('mv', t('set.mv'))),
      row(t('set.mvMax'), t('set.mvMaxDesc'), select('mvMax', o.mvMax.map((n) => [n, { 2160: '2160p (4K)', 1440: '1440p (2K)' }[n] || `${n}p`]))),
      row(t('set.mvAudio'), t('set.mvAudioDesc'), select('mvAudio', o.mvAudio.map((a) => [a, t(`set.mvAudio.${a}`)]))));

    const performance = section('performance', 'set.performance',
      row(t('set.concurrency'), t('set.concurrencyDesc'), number('concurrency', 1, 6, t('set.concurrency'))),
      row(t('set.retries'), t('set.retriesDesc'), number('retries', 0, 5, t('set.retries'))),
      row(t('set.opfs'), opfs ? t('set.opfsDesc') : t('set.opfsUnsupported'), toggle('opfs', t('set.opfs'))));

    // 保存方式
    const folderName = el('span', { className: 'set-folder-name' });
    const pick = el('button', { type: 'button', className: 'set-btn' });
    pick.addEventListener('click', async () => {
      try { await downloads.folder.pick(); syncFolder(); } catch (err) { if (err && err.name !== 'AbortError') toast(err.message); }
    });
    const forget = el('button', { type: 'button', className: 'set-btn set-btn-plain', textContent: t('set.folderForget') });
    forget.addEventListener('click', async () => { await downloads.folder.forget(); syncFolder(); });
    function syncFolder() {
      const name = downloads.folder.name();
      folderName.textContent = name || t('set.folderNone');
      folderName.classList.toggle('is-empty', !name);
      pick.textContent = t(name ? 'set.folderChange' : 'set.folderPick');
      forget.hidden = !name;
    }
    downloads.folder.ready.then(syncFolder);
    syncFolder();
    const folderRow = row(t('set.folder'), t('set.folderDesc'), el('div', { className: 'set-folder' }, folderName, pick, forget));
    const skipRow = row(t('set.skipExisting'), t('set.skipExistingDesc'), toggle('skipExisting', t('set.skipExisting')));
    const save = section('save', 'set.save',
      row(t('set.saveMode'), downloads.folder.supported ? t('set.saveModeDesc') : t('set.saveModeNoFolder'), segmented('saveMode', [
        ['zip', t('set.mode.zip')], ['folder', t('set.mode.folder'), !downloads.folder.supported], ['files', t('set.mode.files')],
      ], t('set.saveMode')), { wide: true }),
      folderRow, skipRow,
      row(t('set.m3u'), t('set.m3uDesc'), toggle('m3u', t('set.m3u'))));
    controls.push((v) => {
      const folder = v.saveMode === 'folder' && downloads.folder.supported;
      folderRow.hidden = !folder;
      skipRow.hidden = !folder;
    });

    // 文件名
    const naming = section('naming', 'set.naming',
      row(t('set.albumFolder'), t('set.albumFolderDesc'), template('albumFolder', t('set.albumFolder'), 'zip'), { wide: true }),
      row(t('set.songFile'), t('set.songFileDesc'), template('songFile', t('set.songFile'), 'file', 'albumFolder'), { wide: true }),
      row(t('set.playlistFolder'), '', template('playlistFolder', t('set.playlistFolder'), 'zip'), { wide: true }),
      row(t('set.playlistFile'), '', template('playlistFile', t('set.playlistFile'), 'file', 'playlistFolder'), { wide: true }),
      row(t('set.singleFile'), t('set.singleFileDesc'), template('singleFile', t('set.singleFile'), 'file', 'albumFolder'), { wide: true }));

    // 标签：嵌入字段（药丸式复选芯片 + 已选计数）
    const embedCount = el('span', { className: 'set-embed-count' });
    const checks = TAG_FIELDS.map((field) => {
      const input = el('input', { type: 'checkbox', className: 'set-check-input' });
      const label = el('label', { className: 'set-check' },
        input,
        el('span', { className: 'set-check-box', innerHTML: ICON_CHECK, ariaHidden: 'true' }),
        el('span', { className: 'set-check-text', textContent: t(`set.field.${field}`) }));
      input.addEventListener('change', () => {
        const embed = new Set(get().embed);
        if (input.checked) embed.add(field); else embed.delete(field);
        set({ embed: [...embed] });
      });
      controls.push((v) => {
        const checked = v.embed.includes(field);
        input.checked = checked;
        label.classList.toggle('is-checked', checked);
      });
      return label;
    });
    const all = el('button', { type: 'button', className: 'set-mini', textContent: t('set.all') });
    all.addEventListener('click', () => set({ embed: [...TAG_FIELDS] }));
    const none = el('button', { type: 'button', className: 'set-mini', textContent: t('set.none') });
    none.addEventListener('click', () => set({ embed: [] }));
    controls.push((v) => {
      embedCount.textContent = t('set.embedCount', { n: v.embed.length, total: TAG_FIELDS.length });
      all.disabled = v.embed.length === TAG_FIELDS.length;
      none.disabled = v.embed.length === 0;
    });
    const tags = section('tags', 'set.tags',
      el('div', { className: 'set-row set-row-wide' },
        el('div', { className: 'set-row-head' },
          el('span', { className: 'set-label' }, el('span', { textContent: t('set.embed') }), el('span', { className: 'set-desc', textContent: t('set.embedDesc') })),
          el('div', { className: 'set-mini-row set-checks-tools' }, embedCount, all, none)),
        el('div', { className: 'set-control set-checks-box' }, el('div', { className: 'set-checks' }, ...checks))),
      row(t('set.sortTags'), t('set.sortTagsDesc'), toggle('sortTags', t('set.sortTags'))),
      row(t('set.playlistAlbumInfo'), t('set.playlistAlbumInfoDesc'), toggle('playlistAlbumInfo', t('set.playlistAlbumInfo'))),
      row(t('set.stripAlbumSuffix'), t('set.stripAlbumSuffixDesc'), toggle('stripAlbumSuffix', t('set.stripAlbumSuffix'))),
      row(t('set.metaLang'), t('set.metaLangDesc'), langSelect('metaLang', t('set.followCatalog'), t('set.metaLang'))));

    // 封面
    const embedCover = coverPanel({
      kind: 'embed', icon: ICON_COVER_EMBED,
      on: (v) => v.embed.includes('cover'),
      setOn: (on) => set({ embed: TAG_FIELDS.filter((f) => (f === 'cover' ? on : get().embed.includes(f))) }),
      format: 'coverFormat', size: 'coverSize', original: 'coverOriginal',
      warn: (v) => v.coverOriginal || v.coverFormat !== 'jpg',
    });
    const saveCover = coverPanel({
      kind: 'save', icon: ICON_COVER_SAVE,
      on: (v) => v.saveCover, setOn: (on) => set({ saveCover: on }),
      format: 'saveCoverFormat', size: 'saveCoverSize', original: 'saveCoverOriginal',
    });
    const cover = section('cover', 'set.cover', el('div', { className: 'set-covers' }, embedCover, saveCover),
      row(t('set.motion'), t('set.motionDesc'), toggle('motion', t('set.motion'))),
      row(t('set.motionTall'), t('set.motionTallDesc'), toggle('motionTall', t('set.motionTall'))),
      row(t('set.motionCodec'), t('set.motionCodecDesc'), select('motionCodec', o.motionCodec.map((c) => [c, t(`set.motionCodec.${c}`)]))),
      row(t('set.motionMax'), t('set.motionMaxDesc'), select('motionMax', o.motionMax.map((n) => [n, `${n}p`]))));

    const lyrics = section('lyrics', 'set.lyrics', ...lyricsSection(o));

    const dlReset = resetAction('set.reset', () => {
      prefs.reset('download');
      toast(t('set.resetDone'));
      render();
    });
    const center = el('button', { type: 'button', className: 'set-btn', textContent: t('set.openCenter') });
    center.addEventListener('click', () => window.AmApp.downloads.open());
    center.hidden = !downloads.jobs.length;
    const footer = el('div', { className: 'set-footer' }, center, dlReset.box);

    host.replaceChildren(quality, mv, performance, save, naming, tags, cover, lyrics, footer);
    renderToc(downloadToc, 'download', [
      ['quality', 'set.quality'], ['mv', 'set.mvSection'], ['performance', 'set.performance'], ['save', 'set.save'],
      ['naming', 'set.naming'], ['tags', 'set.tags'], ['cover', 'set.cover'], ['lyrics', 'set.lyrics'],
    ]);
    sync();
    attachScrollSpy();
  }

  function sync() {
    const v = get();
    for (const fn of controls) fn(v);
  }

  /* ---------- 标签页：hash 为标签页或分组的 id；切换时只改 hash（replaceState，不进历史记录） ---------- */
  const tabs = [...root.querySelectorAll('[data-tab]')];
  function updateTitle(name) {
    document.title = `${t(`set.${name}`)} · ${t('set.title')} · am-hook`;
  }
  function showTab(name, focusId = null, { scroll = true } = {}) {
    activeTab = name;
    for (const tab of tabs) {
      const on = tab.dataset.tab === name;
      tab.setAttribute('aria-selected', String(on));
      tab.tabIndex = on ? 0 : -1;
      root.querySelector(`#${tab.dataset.tab}`).hidden = !on;
    }
    updateTitle(name);
    const hash = `#${focusId || name}`;
    if (location.hash !== hash) history.replaceState(history.state, '', location.pathname + location.search + hash);
    attachScrollSpy();
    if (focusId) markToc(name === 'playback' ? playbackToc : name === 'download' ? downloadToc : null, focusId);
    if (!scroll) return;
    const target = focusId && root.querySelector(`#${CSS.escape(focusId)}`);
    if (target) target.scrollIntoView({ behavior: 'smooth', block: 'start' });
    else window.scrollTo({ top: 0 });
  }
  /** hash 对应的 [标签页, 分组 id]；不认识的 hash 打开通用页 */
  function fromHash() {
    const id = decodeURIComponent(location.hash.slice(1));
    if (TABS.includes(id)) return [id, null];
    const target = id && /^[\w-]+$/.test(id) && root.querySelector(`#${id}`);
    const panel = target && target.closest('.set-panel');
    return panel ? [panel.id, id] : ['general', null];
  }
  for (const tab of tabs) {
    tab.addEventListener('click', () => showTab(tab.dataset.tab));
    // 方向键在标签之间移动（WAI-ARIA 标签页的键盘操作）
    tab.addEventListener('keydown', (e) => {
      const i = tabs.indexOf(tab);
      const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
      if (next === undefined) return;
      e.preventDefault();
      const target = tabs[(next + tabs.length) % tabs.length];
      target.focus();
      showTab(target.dataset.tab);
    });
  }
  addEventListener('hashchange', () => { const [tab, id] = fromHash(); showTab(tab, id); }, { signal });

  const off = prefs.onChange((section) => {
    if (section === 'download') sync();
    if (section === 'joc' || section === 'playback') syncPlayback();
  });
  signal.addEventListener('abort', off, { once: true });
  const offDl = downloads.onChange(() => {
    const center = host.querySelector('.set-footer > .set-btn');
    if (center) center.hidden = !downloads.jobs.length;
  });
  signal.addEventListener('abort', offDl, { once: true });
  onLangChange(() => {
    renderPlayback();
    render();
    updateTitle(activeTab);
  });
  renderPlayback();
  render();
  {
    const [tab, id] = fromHash();
    showTab(tab, id, { scroll: !!id });
  }
}
