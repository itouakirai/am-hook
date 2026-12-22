// 编译浏览器端的 wasm（产物随仓库内嵌进二进制）：
//   node scripts/build-wasm.mjs [名称…]          重新生成 web/ 下的产物，默认全部；名称为 hook flac media joc spatial
//   node scripts/build-wasm.mjs --check [名称…]  只编译并与 web/ 下的文件比较，不一致时退出码为 1（CI 在 Linux 上运行）
// 修改 crates/ 下任一相关 crate 后需重新运行并提交产物。
//
// 产物可复现：同一份源码在任何系统、任何目录下编译都逐字节相同。为此固定了下面这些，改动任何一项都要重新生成全部产物：
//   - Rust 与 binaryen 的版本、Cargo.lock（--locked）；
//   - 编译参数：不受 RUSTFLAGS、CARGO_PROFILE_* 等环境变量影响；
//   - panic 不带源码位置（-Zlocation-detail=none）：位置里有本机的 cargo 目录，路径分隔符也因系统而异；
//     wasm 里没有 panic hook，这些位置本来就无处显示。该参数在稳定版上需要 RUSTC_BOOTSTRAP；
//   - 符号哈希与编译所在的系统无关（scripts/stable-metadata.rs 改写 cargo 的 -C metadata）；
//   - 以 include_str! 内嵌的文本用 LF 换行（.gitattributes）。
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const RUST = '1.97.1';
const RUST_COMMIT = '8bab26f4f68e0e26f0bb7960be334d5b520ea452';
const BINARYEN = '123.0.0';
const TARGET = 'wasm32-unknown-unknown';
const root = fileURLToPath(new URL('..', import.meta.url));
const windows = process.platform === 'win32';

// hook、media、joc、spatial 用 Cargo.toml 的 wasm profile（按体积优化，AES 与渲染的 DSP 保持 opt-level 3）；
// flac 的转码在播放路径上，保持 release（opt-level 3）。joc 与 spatial 的 DSP 使用 SIMD
const MODULES = {
  hook: { crate: 'am-wasm', profile: 'wasm', out: 'web/decrypt/hook.wasm', opt: ['-Oz'] }, // 歌曲解密
  flac: { crate: 'am-flac-wasm', profile: 'release', out: 'web/flac/flac.wasm', opt: ['-O3'] }, // ALAC 转 FLAC、ALAC 检测
  media: { crate: 'am-media-wasm', profile: 'wasm', out: 'web/media/media.wasm', opt: ['-Oz'] }, // MV 与 AAC-LC 的解密、合并、defrag
  joc: { crate: 'joc-wasm', profile: 'wasm', out: 'web/joc/joc.wasm', opt: ['-O3'], simd: true }, // E-AC-3 解码与全景声对象渲染
  spatial: { crate: 'spatial-wasm', profile: 'wasm', out: 'web/spatial/spatial.wasm', opt: ['-O3'], simd: true }, // 空间化立体声
};

function fail(message) {
  console.error(message);
  process.exit(1);
}

const args = process.argv.slice(2);
const check = args.includes('--check');
const names = args.filter((arg) => arg !== '--check');
for (const name of names) if (!MODULES[name]) fail(`unknown module "${name}" (expected: ${Object.keys(MODULES).join(' ')})`);
const selected = Object.entries(MODULES).filter(([name]) => !names.length || names.includes(name));

/** 去掉会改变产物的环境变量，固定工具链 */
const env = Object.fromEntries(Object.entries(process.env)
  .filter(([key]) => !/^(RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_BUILD_.*|CARGO_PROFILE_.*|CARGO_TARGET_.*|RUSTC|RUSTC_.*)$/i.test(key)));
Object.assign(env, { RUSTUP_TOOLCHAIN: RUST, RUSTC_BOOTSTRAP: '1', CARGO_INCREMENTAL: '0' });

const rustc = spawnSync('rustc', ['-vV'], { env, encoding: 'utf8' });
if (rustc.status !== 0 || !rustc.stdout.includes(`commit-hash: ${RUST_COMMIT}`)) {
  fail(`Rust ${RUST} is required for reproducible output (found: ${(rustc.stdout || rustc.stderr || 'no rustc on PATH').split('\n')[0]}).\n`
    + `  rustup toolchain install ${RUST} --profile minimal --target ${TARGET}`);
}

/** 独立的目标目录：编译参数与平常的构建不同，免得互相触发重新编译。改了 stable-metadata.rs 后要删掉它（cargo 不跟踪包装程序） */
const target = join(root, 'target', 'wasm');
mkdirSync(target, { recursive: true });
const wrapper = join(target, windows ? 'stable-metadata.exe' : 'stable-metadata');
if (spawnSync('rustc', ['--edition', '2021', '-O', '-o', wrapper, join(root, 'scripts', 'stable-metadata.rs')], { env, stdio: ['ignore', 'inherit', 'inherit'] }).status !== 0) {
  fail('scripts/stable-metadata.rs: build failed');
}
env.RUSTC_WRAPPER = wrapper;

for (const [, module] of selected) {
  const flags = ['-Zlocation-detail=none', ...(module.simd ? ['-Ctarget-feature=+simd128'] : [])];
  const { status } = spawnSync('cargo', ['build', '--locked', '-p', module.crate, '--profile', module.profile, '--target', TARGET, '--target-dir', target], {
    cwd: root, stdio: ['ignore', 'inherit', 'inherit'], env: { ...env, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f') },
  });
  if (status !== 0) fail(`${module.crate}: build failed (missing target? rustup target add ${TARGET} --toolchain ${RUST})`);
}

const optimized = join(target, 'optimized');
mkdirSync(optimized, { recursive: true });

/** npm 上的 binaryen 本身是 wasm，各系统行为一致 */
function optimize(name, module) {
  const input = `target/wasm/${TARGET}/${module.profile}/${module.crate.replaceAll('-', '_')}.wasm`;
  const output = `target/wasm/optimized/${name}.wasm`;
  const argv = ['-y', '-p', `binaryen@${BINARYEN}`, 'wasm-opt', ...module.opt, '--enable-bulk-memory', ...(module.simd ? ['--enable-simd'] : []), input, '-o', output];
  return new Promise((resolve, reject) => {
    // Windows 的 npx 是 .cmd，要经外壳启动；参数都是上面的固定值，没有空格与特殊字符
    const child = windows ? spawn(['npx.cmd', ...argv].join(' '), { cwd: root, shell: true, stdio: ['ignore', 'inherit', 'inherit'] })
      : spawn('npx', argv, { cwd: root, stdio: ['ignore', 'inherit', 'inherit'] });
    child.on('error', reject);
    child.on('exit', (code) => (code ? reject(new Error(`${name}: wasm-opt failed`)) : resolve(readFileSync(join(root, output)))));
  });
}

// 第一个先单独跑，npx 只下载一次；其余并行
const [first, ...rest] = selected;
const results = [await optimize(...first)];
results.push(...await Promise.all(rest.map((entry) => optimize(...entry))));

let stale = 0;
for (const [i, [, module]] of selected.entries()) {
  const built = results[i];
  // 依赖或工具链更新后若又带上了源码路径，产物就会因机器而异（标准库自己的 /rustc/<hash>/ 除外）
  const path = built.toString('latin1').match(/[\w.:\\/-]*(?:crates|registry|vendor)[\\/][\w.\\/-]+\.rs/);
  if (path) fail(`${module.out}: contains a source path (${path[0]})`);
  let current = null;
  try { current = readFileSync(join(root, module.out)); } catch { /* 新产物 */ }
  const same = !!current && built.equals(current);
  if (!same && check) stale++;
  if (!same && !check) writeFileSync(join(root, module.out), built);
  console.log(`${module.out}  ${built.length} bytes  ${same ? 'unchanged' : check ? `DIFFERS from the committed ${current ? current.length : 0} bytes` : 'updated'}`);
}
if (stale) fail('web/ is out of date: run "node scripts/build-wasm.mjs" and commit the result');
