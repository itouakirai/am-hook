# am-hook 维护手册

> 给所有 AI 编码助手（Codex、Claude Code、Cursor、GitHub Copilot、Gemini CLI、Antigravity 等）与人类维护者的项目说明，遵循
> [AGENTS.md](https://agents.md) 约定。`CLAUDE.md` 与 `.github/copilot-instructions.md` 均只指向本文件；改规则只改这里。

Apple Music 网页播放器与下载器：Rust 小服务端（或一个 serverless 函数）+ 大浏览器应用。服务端只转发 wrapper-lite 与代理 amp-api，
媒体由浏览器直接从 Apple CDN 获取并在 Worker 里用 wasm 解密。完整说明在 `docs/`：功能 → 文件的对照见
[docs/architecture.zh-CN.md](docs/architecture.zh-CN.md#功能地图)，测试与构建见 [docs/development.zh-CN.md](docs/development.zh-CN.md)。

## 布局速查

| 目录 | 内容 |
|---|---|
| `src/` | 服务端：`lib.rs` 路由 → `handlers.rs`（页面外壳、wrapper-lite 转发）/ `amp.rs`（曲库代理、电台）/ `assets.rs`（内嵌前端） |
| `web/` | 浏览器应用，按功能分目录：`player/` `decrypt/` `media/` `flac/` `spatial/` `ec3/` `joc/` `mv/` `download/` `lyrics/` `views/`，根目录是外壳与全局服务 |
| `crates/` | wasm 与媒体核心：`am-mp4`/`am-wasm`（FairPlay AES-128-CBC 解密与白盒密钥提取）、`am-media`(-wasm)（PlayReady/Widevine/CENC/defrag）、`am-alac`、`am-flac`（FLAC 编码）、`am-flac-wasm`、`joc-core`/`joc-wasm`、`spatial-wasm`（空间化立体声） |
| `serverless/` `api/` | serverless 后端，`core.mjs` 是 `amp.rs` + `handlers.rs` 的 JS 对应实现 |
| `tests/` | `*.rs`（cargo）、`unit/`（Node，CI）、`ui/`（Playwright 离线）、`live/`（需真实环境）、`support/`、`run.mjs` |
| `vendor/` `scripts/` | 生成 `web/` 文件的第三方源码与构建脚本 |

**地址 = 路径**：`/assets/<p>` 就是 `web/<p>`；页面实际加载的是 `/assets/h/<p 去扩展名>.<16 位 hash>.<扩展名>`。
报错堆栈或网络面板里的地址去掉 `h/` 与 hash 就是源文件。

## 按症状定位

| 症状 | 先看 |
|---|---|
| 资源 404、模块加载失败、改了前端不生效 | `src/assets.rs` 的 `ASSETS`（文件要登记）；前端改动要**重新编译并重启**二进制（`include_bytes!`），`cargo test -p am-hook --lib assets` |
| 服务端日志看不懂 / 想看静态资源请求 | `src/log.rs`（`describe` 分类）；`RUST_LOG=am_hook=debug` |
| 选错音质 / 播放模式 | `web/player/player.js` 顶部：`detectModes`、`pickPlayable`、`rankVariant`；用户设置在 `prefs.mjs` 的 `playback` |
| 播放卡顿、缓冲、跳转 | `player.js` 的 `MseEngine`（`AHEAD_SECONDS` 等常量在文件头）；PCM 路径 `PcmEngine`；重试 `scheduleRetry` |
| 歌曲解密失败 / 杂音 | `web/decrypt/decrypt.js`（m3u8、预取密钥 vs `/key` 模板）→ `handlers.rs::key_handler` → `wrapper.rs`；解密本体 `crates/am-mp4` |
| 拿不到 master / wrapper-lite 报错、429 | `web/wrapper.js`（`songMaster`、`throttle`）；服务端 `handlers.rs`、`wrapper.rs`、`limit.rs` |
| 没有 master 的歌（AAC-LC） | `wrapper.js` 的 `songMaster` → `media/` → `crates/am-media/src/widevine.rs` |
| ALAC 帧尾、ALAC 检测 | `crates/am-alac`、`web/alac-check.mjs`、`views/alac-check-dialog.mjs`、`crates/am-flac-wasm/src/analysis.rs` |
| 全景声 / JOC / 双耳 | `web/joc/`、`player.js` 的 `JocEngine`/`JocLiveEngine`；DSP 在 `crates/joc-core`；头部跟踪 `joc/galaxy-buds.mjs`（协议、回正）与 `joc/scene.mjs` 的 `trackingSession` |
| 空间化立体声（ALAC / AAC-LC 的耳机空间音频，播放方式 `spatial`） | 何时启用 `player.js` 的 `canSpatialize`/`itemModes`；Worker `web/spatial/render-worker.js`；分段衔接、拖动、跨曲目 `crates/spatial-wasm/src/engine.rs`；上混 `crates/joc-core/src/apple/scotty.rs` |
| AutoMix / 交叉淡化 | 规划 `web/player/automix.js`（纯函数，`tests/unit/automix.cjs`），执行 `player.js` 的 `Mixer`/`Voice` |
| MV 播放 / 下载 / 字幕 | `web/mv/engine.mjs`、`mv/hls.mjs`、`mv/captions.mjs`；Worker `media/`；Rust `crates/am-media`；服务端 `/parse/mv*` |
| 电台 / 广播 | `web/station.mjs`（token、license 格式）、`mv/radio.mjs`（HLS）、`views/station.mjs`；服务端 `amp.rs` 的 `station_*` |
| 为你推荐（`/home`，官网主页）空白 / 一直提示 token | `web/views/browse.mjs` 的 `for-you`（`renderReco`、`posterCard`、`needToken`）、`station.mjs` 的 `recommendations`；入口砖块 `views/categories.mjs` 的 `forYouBrick`；服务端 `amp.rs::station_recommendations_handler` |
| 曲库页面空白、搜索无结果 | `amp.rs`（developer token 抓取、缓存）或 `serverless/core.mjs`；页面 `web/views/<页面>.mjs`；公共请求 `web/amp.mjs` |
| 首页类别浏览空白 / 砖块链接不对 | `web/views/categories.mjs`（`recommendations/{cc}?name=search-landing`）、`views/links.mjs` 的 `resolveLink`；服务端 `amp.rs::recommendations_handler` |
| 专辑区域检测（各地区是否上架、缺曲、地区版本） | `web/views/region-check-dialog.mjs`（每地区一个 `albums?filter[equivalents]=` 请求，依次不并发，默认只查主要地区，429 即停）；入口 `views/album.mjs` 的 `checkRegions`（「更多」菜单与页面提示） |
| 歌词 | `web/lyrics/panel.mjs`（接播放器）、`ttml.mjs`、`fonts.mjs`；服务端 `handlers.rs::lyrics_handler` |
| 下载文件名、标签、ZIP | `web/download/`（`naming.mjs`、`mp4-tags.mjs`、`zip.mjs`）；调度 `downloads.mjs`；下载中心 `center.mjs` |
| 动态封面下载、封面右键 / 长按菜单 | `web/download/motion.mjs`（选档、分片 → MP4）、`views/artwork-menu.mjs`；页面经 `data-motion` / `data-artwork-name` 提供片源与文件名（`detail-header.mjs`、`artist.mjs`） |
| 资料库 / 歌单 | `web/library.mjs`（IndexedDB 与导入导出）、`views/library*.mjs` |
| 设置项与默认值 | `web/prefs.mjs` 的 `DEFAULTS` / `OPTIONS`；设置页 `views/settings.mjs`；导航选择面板 `pickers.mjs` |
| 界面文字 | `web/i18n.js`（中英文两份，键名相同） |
| serverless 部署行为不同 | `serverless/core.mjs`、`vercel.json` 的 rewrites、`scripts/build-static.mjs` |

`player.js` 是一个 IIFE（约 3900 行），按 `^  class ` 搜索 `web/player/player.js` 看结构：
`FlacTranscoder` `SpatialTranscoder` `Ec3Decoder` `JocDecoder`（解码 Worker 的包装）→ `PcmEngine` → `JocEngine` → `JocLiveEngine`，
`MseEngine`，`AudioClock` `Voice` `Mixer`（过渡），`AmPlayer`（队列、播放条界面，约占后一半）。

## 必须遵守

- **不要运行 `cargo fmt`**：仓库不是 rustfmt 风格，会改写所有文件。
- 新前端文件：放进 `web/<区域>/`，在 `ASSETS` 加 `asset!("<区域>/<文件>")`；引用只用字符串字面量（相对路径或 `/assets/...`），
  不用模板或拼接，否则换不成哈希地址。测试会抓漏登记、断掉的相对 import 与未哈希的引用。
- 经典脚本（`app.html` 按顺序加载 `i18n.js` `host.js` `wrapper.js` `decrypt/decrypt.js` `player/automix.js` `player/player.js`）
  挂全局：`AmI18n` `AM_HOOK_HOST` `AmWrapper` `AmDecrypt` `AmAutomix` `AmHook`；ES 模块从 `window` 取。
  同一模块经两个地址（哈希与原地址）加载会得到两个实例：页面里的测试要 import 哈希地址。
- 改了 `crates/` 中 wasm 相关 crate：运行 `node scripts/build-wasm.mjs`，提交 `web/` 下更新的 `.wasm`。产物必须能在任何系统上逐字节复现（CI 在 Linux 上用 `--check` 与 Windows 上生成的产物比对）：不要手工调用 `cargo` / `wasm-opt` 生成，内嵌的文本文件要在 `.gitattributes` 固定为 LF。
- `crates/joc-core` 与 `tests/unit/joc_wasm.mjs` 按参考实现**逐位**比对 SHA-256：不要改变浮点运算顺序。
- 空间化立体声必须超前渲染后交给 MSE（不要改成 AudioWorklet 实时处理）：后台播放、无缝衔接与 AutoMix 都依赖 `<audio>`。
- 服务端接口改动要同时改 `src/`（`handlers.rs`/`amp.rs`）与 `serverless/core.mjs`，`tests/unit/serverless.mjs` 覆盖后者。
- 所有响应带 CSP（`src/security.rs`：`script-src 'self' 'wasm-unsafe-eval'`）：不能用内联脚本、`on*=` 属性、`eval`/`new Function`
  或外站脚本。改响应头要同时改 `security.rs`、`serverless/core.mjs` 的 `SECURITY_HEADERS` 与 `vercel.json`（测试比对三处）。
  live 测试经 `tests/support/playwright-bypass-csp.cjs` 绕过 CSP，只有 `csp_live.cjs` 在 CSP 下检查。
- `web/views/home.html` 不能包含 `/assets/...` 引用（`tests/unit/serverless.mjs` 断言其原样一致，图标用内联 SVG）；
  被 Node 单元测试 import 的 `web/` 模块顶层不要访问 `matchMedia` 等浏览器全局对象。
- 浏览器与 API 已知约束：保留 `player.js` 的 `ELEMENT_MIX_FLOOR`（Android Chrome 后台 `<audio>` 音量 0 会立即暂停）；
  `JocLiveEngine` 保持 `latencyHint: 'interactive'`；`<audio>.captureStream()` 切源后取最后一个 `live` track；
  `/v1/me/recommendations?name=listen-now` 必填 `timezone` 与 `platform=web`；`amp-api` CN 区搜索常为空，测 CN 曲目先搜 `us` 再查 `/amp/v1/catalog/cn/songs?ids=`。
- `src/log.rs::user_tag`（FNV-1a 64 高 24 位，单测锁定 `user_tag("") == "cbf29c"`）保持算法稳定，日志不记录明文 token 片段。
- 前端改动优先查阅 Modern Web Guidance（优先用当前助手的 `modern-web-guidance` skill，否则可用 `npx.cmd -y modern-web-guidance@latest search|retrieve`，不要安装为插件）。
- **不要提交私有信息**：`target/*media-user-token*.txt`、私有测试 wrapper 地址或本机绝对路径绝不入库。
- 界面文字中英文都要有；README 与 `docs/` 中英文两份同步更新（`release.zh-CN.md` 只有中文）。
- 代码注释用中文；提交信息用英文 conventional 格式（`feat(lyrics): …`、`fix(player): …`），功能提交不改 CHANGELOG，
  发布时统一写（见 [docs/release.zh-CN.md](docs/release.zh-CN.md)）。

## 验证

```sh
cargo test --workspace                                   # 含资源表、serverless 产物一致性
cargo clippy --workspace --all-targets -- -D warnings    # CI 的 stable 可能更新
node tests/run.mjs unit                                  # CI 同款
node tests/run.mjs ui [过滤]                             # Playwright + Chrome，离线 fixture
node tests/run.mjs live [过滤]                           # AM_HOOK_URL 指向运行中的 am-hook
```

前端改动至少跑 `cargo test -p am-hook --lib assets` 与相关的 `ui` 测试；行为改动在真实页面上验证（启动二进制、用 Playwright 打开页面）。

- 运行中的 `am-hook` 二进制会锁住文件（Windows）：`cargo build` / `cargo test` 前先停掉服务端，否则报 os error 5。
- Playwright 用 `playwright-core`，装在 `target/pw`（`npm install --prefix target/pw playwright-core`，`target/` 可能被清掉）；
  `tests/run.mjs` 会自动找到它。live 测试需要系统 Chrome（`channel: 'chrome'`）。
- `node scripts/build-wasm.mjs` 固定用 Rust 1.97.1 与 binaryen 123.0.0（缺工具链时会提示安装命令），与本机默认工具链无关。
- CI 的 Rust 比本地新，`clippy -D warnings` 可能出现本地没有的 lint；发布前用 CI 同版本工具链另跑一次（见发布文档）。

## 协作约定

- 维护者已把日常维护交给 AI 助手：工作中发现过时的测试、文档或小故障，直接修好并验证，不要只列出来。
- **提交、推送、打 tag、发布前先征得维护者同意。**
- 不要主动重提已否决方案或破坏已确认的产品边界：
  - MV 下载保留 fMP4 回退（不重提 `moof` pre-scan 流式重写）；`--amp-proxy` 只支持单个代理（不做进程内轮换）；
  - 歌词目录预览保持单列、中英文两行完整展示、`aspect-ratio: 7/1` + `object-fit: contain`（不做依赖源图布局的裁切）；
  - ALAC 检测与专辑区域检测弹窗打开后绝不自动发请求；区域检测并发锁死为 1、默认仅查主要地区且「所有地区」不记忆勾选；
  - 节拍律动禁止对 `<audio>` 用 `createMediaElementSource`（经 `AmPlayer.pulseSource()`）；艺人「查看全部」保持 100/页 + 手动点击「显示更多」（不改无限滚动）。
- 临时脚本、截图、下载产物放 `target/`（已 gitignore），不要散落在仓库里。

## Windows 环境

**通用注意事项**：

- 优先用 `npx.cmd` / `npm.cmd`（部分外壳直接 `npx` 报 os error 193）；`timeout` 不是 coreutils，等待用 `node -e "setTimeout(()=>{},N)"`。
- 临时文件一律用项目相对路径（`target/`），避免使用 `/tmp`（编辑工具与部分外壳看到的 `/tmp` 不一致）。

**使用 brush / Git Bash 时**（PowerShell 不适用以下 bash 语法，按 PowerShell 原生语法执行即可）：

- **不要用 heredoc**（`<<'EOF'`、`<<<`），也不要把内容管道给读 stdin 的命令（`python3 -`、`cat > file`）：会卡到超时。
  多行内容用编辑工具写成 `target/` 下的文件再运行；`python3 -c` 只用于很短的命令并加 `</dev/null`。
  提交信息写进 `target/commit-msg.txt` 再 `git commit -F target/commit-msg.txt`。
- `python3 -c "..."` 里的 `${x}`、`>` 会被外壳展开；稍复杂的脚本一律写文件。
- `curl -o /dev/null` 即使 HTTP 200 也退出 23，不要在后面接 `&&`。

本地可选的维护者经验笔记与私有环境配置位于 `.ai-memory/`（已 gitignore，可能不存在；入口见 `.ai-memory/MEMORY.md`）或 `AGENTS.local.md`。
其中的 `archive/` 历史记录为写下时的快照，引用的文件、函数或提交要先核对。
