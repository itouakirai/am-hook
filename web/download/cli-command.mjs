// 歌曲页「下载命令」对话框的纯函数命令生成器（不访问浏览器全局对象，供 Node 单元测试直接引用）。
//
// 依据 media m3u8 的分片密钥分布生成可直接执行的命令行：
//   - FairPlay（cbcs，通常含开头预取段 + 后续轨道段双密钥）：
//       re-merge   拆段下载并用 n-m3u8dl-re 0.6+ merge 合并为非碎片 .m4a（Dolby Atmos 经 .mp4 中转保留 JOC 后改名）；
//       re-ffmpeg  拆段下载并用 ffmpeg concat 合并输出非碎片 .m4a。
//   - Widevine（cenc，单密钥）：
//       re-single      单条 n-m3u8dl-re 命令直出 .m4a（fMP4）；
//       ffmpeg-direct  仅用 ffmpeg -decryption_key 直出非碎片 .m4a。
import { sanitize } from './naming.mjs';

/** 固定的 Apple 预取 AES-128-CBC 密钥（同 crates/am-mp4/src/fairplay.rs 的 PREFETCH_KEY） */
export const PREFETCH_KEY_HEX = '32b8ade1769e26b1ffb8986352793fc6';
export const SHELLS = ['pwsh', 'bash', 'cmd'];
export const LAYOUTS = ['multi', 'single'];

/** 字节数组转小写十六进制字符串 */
export function bytesToHex(bytes) {
  const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
  let out = '';
  for (let i = 0; i < view.length; i++) out += view[i].toString(16).padStart(2, '0');
  return out;
}

/** 从 data:...;base64,<b64> 中解码出小写十六进制 KID，格式无效时返回空字符串 */
export function decodeDataUriHex(uri) {
  const match = /^data:[^,]*;base64,([A-Za-z0-9+/=_-]+)$/i.exec(String(uri || '').trim());
  if (!match) return '';
  const b64 = match[1].replace(/-/g, '+').replace(/_/g, '/');
  try {
    if (typeof Buffer !== 'undefined') return Buffer.from(b64, 'base64').toString('hex');
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytesToHex(bytes);
  } catch {
    return '';
  }
}

/** 是否为 E-AC-3 / Dolby Atmos 编码（FFmpeg 的 ipod .m4a 封装器拒绝 ec-3，需要指定 -f mp4 或经 .mp4 改名） */
export function isAtmosCodec(codecs) {
  return /^ec-3\b/i.test(String(codecs || '').trim());
}

/** 去掉站内用于传递提示信息的 #adamId= 等片段标识符 */
export function stripUrlHash(url) {
  return String(url || '').replace(/#.*$/, '');
}

/** 合并连续使用相同密钥（'prefetch' / 'track' / null）的分片区间 */
export function analyzePlaylist(playlist) {
  const segments = (playlist && playlist.segments) || [];
  const total = segments.length;
  const runs = [];
  for (let i = 0; i < total; i++) {
    const key = segments[i].key || null;
    const last = runs[runs.length - 1];
    if (last && last.key === key) {
      last.end = i;
      last.toEnd = i === total - 1;
    } else {
      runs.push({ key, start: i, end: i, toEnd: i === total - 1 });
    }
  }
  const cenc = Boolean(playlist && playlist.cenc);
  return {
    cenc,
    kidHex: cenc ? decodeDataUriHex(playlist.keyUri) : '',
    mp4Url: stripUrlHash((playlist && playlist.url) || ''),
    totalSegments: total,
    runs,
    needsSplit: !cenc && runs.length > 1,
    hasPrefetch: runs.some((r) => r.key === 'prefetch'),
    hasTrackKey: runs.some((r) => r.key === 'track'),
  };
}

/** 清理用户输入的输出文件主名：去掉手写的 .m4a/.mp4 后缀与开头的 -（避免被 CLI 当作选项） */
export function cleanSaveName(raw, fallback = 'audio') {
  const stripped = String(raw ?? '').trim().replace(/\.(?:m4a|mp4)$/i, '').replace(/^-+/, '');
  const fb = String(fallback ?? 'audio').trim().replace(/\.(?:m4a|mp4)$/i, '').replace(/^-+/, '');
  if (stripped) return sanitize(stripped);
  return sanitize(fb || 'audio');
}

/** 根据歌曲元数据生成默认文件主名（不含 .m4a 扩展名） */
export function defaultSaveName(song, adamId) {
  const a = (song && song.attributes) || {};
  const artist = String(a.artistName || '').trim();
  const title = String(a.name || '').trim();
  if (artist && title) return cleanSaveName(`${artist} - ${title}`, adamId);
  if (title) return cleanSaveName(title, adamId);
  return cleanSaveName(String(adamId || 'audio'));
}

/** 纯 ASCII 临时文件前缀，避免 Windows CMD / ffmpeg concat 列表受特殊字符与编码影响 */
export function tempPrefix(adamId) {
  const id = String(adamId || 'track').replace(/[^A-Za-z0-9]/g, '') || 'track';
  return `_am_${id}`;
}

/** 按目标终端规则转义单个参数 */
export function quoteArg(value, shell) {
  const s = String(value ?? '').replace(/[\r\n]+/g, ' ');
  if (shell === 'pwsh') return `'${s.replace(/'/g, "''")}'`;
  if (shell === 'bash') return `'${s.replace(/'/g, "'\\''")}'`;
  return `"${s.replace(/"/g, '')}"`;
}

/** 当前加密类型可用的命令样式 */
export function availableModes(analysis) {
  return analysis && analysis.cenc ? ['re-single', 'ffmpeg-direct'] : ['re-merge', 're-ffmpeg'];
}

/**
 * 生成完整命令及元信息。
 * spec：{ adamId, m3u8Url, codecs, analysis, keyHex, ivHex }
 * options：{ shell, mode, layout, cleanup, saveName }
 */
export function buildCommand(spec, options = {}) {
  const analysis = spec.analysis || { cenc: false, kidHex: '', mp4Url: '', totalSegments: 0, runs: [], needsSplit: false };
  const shell = SHELLS.includes(options.shell) ? options.shell : 'pwsh';
  const layout = LAYOUTS.includes(options.layout) ? options.layout : 'multi';
  const modes = availableModes(analysis);
  const mode = modes.includes(options.mode) ? options.mode : modes[0];
  const cleanup = options.cleanup !== false;

  const base = cleanSaveName(options.saveName, String(spec.adamId || 'audio'));
  const outFile = `${base}.m4a`;
  const url = stripUrlHash(spec.m3u8Url);
  const prefix = tempPrefix(spec.adamId);
  const atmos = isAtmosCodec(spec.codecs);
  const keyHex = String(spec.keyHex || '').trim().toLowerCase();
  const q = (v) => quoteArg(v, shell);

  const rmCmd = (files) => {
    if (shell === 'pwsh') return `Remove-Item -Force ${files.map(q).join(', ')}`;
    if (shell === 'bash') return `rm -f ${files.map(q).join(' ')}`;
    return `del /f /q ${files.map(q).join(' ')}`;
  };
  const mvCmd = (from, to) => {
    if (shell === 'pwsh') return `Move-Item -Force ${q(from)} ${q(to)}`;
    if (shell === 'bash') return `mv -f ${q(from)} ${q(to)}`;
    return `move /y ${q(from)} ${q(to)}`;
  };
  const writeConcatCmd = (listFile, partFiles) => {
    if (shell === 'pwsh') {
      return `Set-Content -Encoding Ascii ${q(listFile)} ${partFiles.map((f) => `"file '${f}'"`).join(', ')}`;
    }
    if (shell === 'bash') {
      return `printf "file '%s'\\n" ${partFiles.map(q).join(' ')} > ${q(listFile)}`;
    }
    return `(${partFiles.map((f) => `echo file '${f}'`).join('& ')}) > ${q(listFile)}`;
  };
  const keyForRun = (run) => {
    if (!run || !run.key) return '';
    if (run.key === 'prefetch') return PREFETCH_KEY_HEX;
    if (run.key === 'track') return keyHex;
    return '';
  };

  const steps = [];
  let hasTempFiles = false;

  if (mode === 're-single') {
    const keyArg = analysis.kidHex ? (keyHex ? `${analysis.kidHex}:${keyHex}` : '') : keyHex;
    steps.push(`n-m3u8dl-re ${q(url)} --auto-select${keyArg ? ` --key ${keyArg}` : ''} --save-name ${q(base)}`);
  } else if (mode === 'ffmpeg-direct') {
    steps.push(`ffmpeg -y${keyHex ? ` -decryption_key ${keyHex}` : ''} -i ${q(analysis.mp4Url || url)} -c copy -movflags +faststart -f mp4 ${q(outFile)}`);
  } else if (mode === 're-merge') {
    hasTempFiles = true;
    const tempFiles = [];
    if (analysis.runs.length > 1) {
      const partFiles = [];
      for (let i = 0; i < analysis.runs.length; i++) {
        const run = analysis.runs[i];
        const range = run.toEnd ? `${run.start}-` : `${run.start}-${run.end}`;
        const runKey = keyForRun(run);
        const partBase = `${prefix}_p${i}`;
        steps.push(`n-m3u8dl-re ${q(url)} --auto-select --custom-range ${range}${runKey ? ` --key 1:${runKey}` : ''} --save-name ${q(partBase)}`);
        partFiles.push(`${partBase}.m4a`);
      }
      tempFiles.push(...partFiles);
      const inputs = partFiles.map((f) => `-i ${q(f)}`).join(' ');
      if (atmos) {
        const tmpMp4 = `${prefix}.mp4`;
        steps.push(`n-m3u8dl-re merge ${inputs} -o ${q(tmpMp4)} --overwrite`);
        steps.push(mvCmd(tmpMp4, outFile));
      } else {
        steps.push(`n-m3u8dl-re merge ${inputs} -o ${q(outFile)} --overwrite`);
      }
    } else {
      const runKey = keyForRun(analysis.runs[0]);
      const rawBase = `${prefix}_raw`;
      const rawFile = `${rawBase}.m4a`;
      tempFiles.push(rawFile);
      steps.push(`n-m3u8dl-re ${q(url)} --auto-select${runKey ? ` --key 1:${runKey}` : ''} --save-name ${q(rawBase)}`);
      if (atmos) {
        const tmpMp4 = `${prefix}.mp4`;
        steps.push(`n-m3u8dl-re merge -i ${q(rawFile)} -o ${q(tmpMp4)} --overwrite`);
        steps.push(mvCmd(tmpMp4, outFile));
      } else {
        steps.push(`n-m3u8dl-re merge -i ${q(rawFile)} -o ${q(outFile)} --overwrite`);
      }
    }
    if (cleanup) steps.push(rmCmd(tempFiles));
  } else if (mode === 're-ffmpeg') {
    hasTempFiles = true;
    const tempFiles = [];
    if (analysis.runs.length > 1) {
      const partFiles = [];
      for (let i = 0; i < analysis.runs.length; i++) {
        const run = analysis.runs[i];
        const range = run.toEnd ? `${run.start}-` : `${run.start}-${run.end}`;
        const runKey = keyForRun(run);
        const partBase = `${prefix}_p${i}`;
        steps.push(`n-m3u8dl-re ${q(url)} --auto-select --custom-range ${range}${runKey ? ` --key 1:${runKey}` : ''} --save-name ${q(partBase)}`);
        partFiles.push(`${partBase}.m4a`);
      }
      const listFile = `${prefix}.txt`;
      tempFiles.push(...partFiles, listFile);
      steps.push(writeConcatCmd(listFile, partFiles));
      steps.push(`ffmpeg -y -f concat -safe 0 -i ${q(listFile)} -c copy -movflags +faststart -f mp4 ${q(outFile)}`);
    } else {
      const runKey = keyForRun(analysis.runs[0]);
      const rawBase = `${prefix}_raw`;
      const rawFile = `${rawBase}.m4a`;
      tempFiles.push(rawFile);
      steps.push(`n-m3u8dl-re ${q(url)} --auto-select${runKey ? ` --key 1:${runKey}` : ''} --save-name ${q(rawBase)}`);
      steps.push(`ffmpeg -y -i ${q(rawFile)} -c copy -movflags +faststart -f mp4 ${q(outFile)}`);
    }
    if (cleanup) steps.push(rmCmd(tempFiles));
  }

  let command;
  if (steps.length === 1) command = steps[0];
  else if (layout === 'single') command = shell === 'pwsh' ? steps.join('; ') : steps.join(' && ');
  else command = shell === 'bash' ? steps.join(' && \\\n') : steps.join('\n');

  return {
    command,
    steps,
    mode,
    shell,
    layout,
    cleanup,
    hasTempFiles,
    outFile,
    base,
    atmos,
    availableModes: modes,
  };
}
