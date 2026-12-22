# 更新日志

## v0.8.0 (2026-12-22)

### 新功能
- ✨ **空间化立体声**（移植自 PR #18，感谢 @Yakov5776）：ALAC 与立体声 AAC 也能用 Apple 耳机空间音频收听。先由 Scotty 把立体声上混为 5.1，再经与全景声相同的 Apple 耳机渲染，共用 `General / Movie` 预设；默认关闭，在设置中心「空间音频」或音质详情里开启
  - 在 Worker 中提前渲染（Node 实测约 22–36 倍实时）并编码为 48 kHz FLAC 交给 MSE，边渲染边播放，无缝衔接、拖动、AutoMix / 交叉淡化与系统媒体控制照常
  - 因为是提前渲染，不支持头部跟踪与空间声场；输出固定 48 kHz，开启后优先选 48 kHz 及以下的无损；HE-AAC 与全景声的双耳 / 缩混版本不处理，下载不受影响
- ✨ 重新设计专辑「区域检测」弹窗：顶部给出结论、兼作进度的状态条与可筛选列表的图例，每个地区只列一次、账号地区在前；可在主要地区与所有地区间切换并只查询还没有结果的地区，停止或被限流后从中断处继续；手机上留出更多空间显示结果

### 变更
- 🔧 浏览器端 wasm 可在 Windows 与 Linux 上逐字节复现，不再包含编译机器的本地路径：新增 `node scripts/build-wasm.mjs`（固定 Rust 与 binaryen 版本，`--check` 只核对不写文件），CI 每次推送都重新编译并比对
- ⚡ ALAC 转 FLAC 改用新的共享编码器 `crates/am-flac`，仍为无损，输出更小（测试样本约小 14%）
- 📦 不再提供 macOS 预编译二进制，CI 也不再测试 macOS：请用 `cargo build --release` 自行编译。旧版 macOS 程序的 `--auto-update` 会提示下载失败，现有文件不受影响

## v0.7.9 (2026-12-21)

### 新功能
- ✨ 歌曲页音质行新增「复制为 n-m3u8dl-re 命令」对话框（按需加载，桌面居中卡片 / 手机贴底面板）：自动解析 media m3u8 分片边界并经 `hook.wasm`（新增 `hook_key_bytes` 导出）或 license 提取 16 字节 AES 密钥，支持在 **PowerShell / Bash / CMD**、**多行 / 单行**排版、清理临时文件与自定义文件名之间实时切换；FairPlay（双密钥 `cbcs`）提供 `n-m3u8dl-re 0.6+`（`merge` 合并非碎片 `.m4a`，Dolby Atmos 自动经 `.mp4` 中转保留 JOC 后改名）与 `n-m3u8dl-re + ffmpeg` 两种样式，Widevine AAC-LC（单密钥 `cenc`）提供 `n-m3u8dl-re` 与单条 `ffmpeg` 直出两种样式，并附可折叠的密钥与分片详情单项复制

### 变更
- ⚡ 移除 `crates/temari` 白盒执行依赖，改为标准 AES-128-CBC FairPlay 解密：在 `crates/am-mp4` 与 `serverless/core.mjs` 中支持解析紧凑 `aes128cbc`、附加 `aesKey`/`aesIv` 及旧版 `wrapper-lite` x86_64 白盒模板（GF(2) 线性映射 + Td 掩码 + K10 反推并 fail-closed 交叉校验 K0），用 32 字节预取密钥/IV 替换 40 KB 内嵌白盒表，`web/decrypt/hook.wasm` 体积由 213 KB 降至 101 KB；Rust 与 serverless 后端在 `/status` 通告支持 `aes128cbc` 时自动协商 `?format=aes128cbc`（400 自动回退）并将 `/key` 响应统一归一化为紧凑格式

## v0.7.8 (2026-12-20)

### 新功能
- ✨ 播放队列升级：新增「插播（Play Next）」与「最后播放（Play Last）」操作（覆盖歌曲、专辑、歌单、资料库歌单与队列行菜单），引入对齐 MusicKit v3 语义的 `PlaybackQueue`（保留尾部自动推荐曲目、切开关随机播放时保持有序同步、支持历史与待播视图）；重构「待播清单」界面为桌面右侧毛玻璃抽屉、移动端底部抽屉与全屏歌词内嵌队列，支持「待播 / 历史」切换、正在播放卡片、拖拽与键盘排序及 AutoMix 图标
- ✨ 电台与直播能力增强：通过检查媒体播放列表 `#EXT-X-ENDLIST` 识别标注为 `isLive` 的点播回放并支持下载为 MP4/M4A；支持未加密 ADTS / MPEG-TS 音频直播电台（ID3 剥离 + TS 解封装经 MSE `audio/aac` 播放）；新增 HLS WebVTT 字幕支持（电台与 MV，含 `X-TIMESTAMP-MAP` 时间轴对齐、提示去重、直播/点播 `<track>` 播放及 `.vtt` 下载）；补齐灾备 CDN 变体去重、跨轨密钥缓存共享、直播不连续段切换、`/nogeo/` 提示、精确放行 `/v1/hls/anonymous/streaming-key-delivery`（Rust 与 serverless）及首页粘贴电台链接识别

### 变更
- ⚡ E-AC-3、JOC QMF、Dolby Rosella 与 Apple 空间音频 WASM 全面 SIMD128 加速：启用 `opt-level=3` 与 `wasm32 +simd128`（`wasm-opt --enable-simd`），重写 Apple 空间音频 DSP（SoA SIMD128 FFT、零额外延迟分区静态卷积、CSR 球面三角网格、128 样本块管线、惰性 BRIR 缓存与增量淡入淡出、保持 8 样本子块精度的分块动态延迟及 SIMD128 动态处理），为 JOC QMF 与 Rosella 滤波器组加入逐位一致的 SIMD128 路径，并在解码 Worker / 3D 场景加入自适应延迟恢复与 DOM 更新节流
- ⚡ 首屏按需懒加载：首页冷加载由 42 个 HTML/CSS/JS/MJS 文件降至 20 个（解码体积约 1.46 MB → 942 KB），将歌词面板、`amll.css`、下载管理器与样式、封面右键菜单及底部选择器（`pickers.mjs`）改为首次使用时按需加载，同时保持封面右键 / 长按拦截同步生效
- 🎨 统一弹窗、底部抽屉与选择器视觉与交互：新增共享 `dialog-shell.mjs` 与统一明暗 `--ov-*` 遮罩样式，将地区 / 曲库语言 / wrapper-lite 选择器重构为桌面 Liquid Glass 浮层与可拖拽移动端底部抽屉（支持分组卡片、搜索栏、本地模式双栏网格与键盘导航），同步统一批量下载、ALAC 检测、专辑区域检测、下载中心、资料库弹窗与头部跟踪对话框（保持零自动请求与单并发边界）
- ⚙️ 默认设置调整：设置中心「修复 ALAC 的 END 标记」改为默认关闭（下载默认保留与 Apple 逐字节一致的原文件，浏览器播放仍默认修复）；底部 `wrapper-lite` 选择本地模式时的「每秒请求数上限」与「同时请求数上限」默认值由 `24` 调整为 `5`

### 修复
- 🐛 请求 Web App Manifest 时附加 `crossorigin="use-credentials"`，修复部署在 Cloudflare Managed Challenge、Cloudflare Access 或 HTTP Basic Auth 后时因不带同源 Cookie 导致 manifest 返回 403/401 的问题

## v0.7.7 (2026-12-15)

### 变更
- ⚡ 无 FFmpeg 纯 Rust E-AC-3 解码与 PR #18 JOC 对象重建管线完整落地，彻底移除 `ec3.wasm`（`@mediabunny/ac3` / FFmpeg）与 `ec3/runtime.mjs`：
  - 将 PR #18（感谢 @Yakov5776）的无 FFmpeg E-AC-3 解码器（5.1 独立 + 7.1 依赖配对子流、CRC、AHT、Coupling/ECPL/Rematrix/SPX、去相关、IMDCT 与误码隐藏）、受保护 EMDF HMAC-SHA256 校验与 JOC 64 带 QMF 16 对象重建及元数据丢失恢复状态机完整移植为纯 Rust（`crates/joc-core/src/{eac3_dec,joc_dec,emdf_v2.rs}`）
  - 统一 `web/joc/decode-worker.js` 与 `web/ec3/decode-worker.js` 共用单一纯 Rust `web/joc/joc.wasm`（同时承担 Atmos 对象解码渲染与纯 5.1/7.1 PCM 回退，独立 `ec3_decode` 实测可达 97x 实时）
  - 60 秒真实 Dolby Atmos 端到端比对 PR #18 `spatial.wasm`：输出帧数在 `lag = 0` 下完全一致，Apple General **SNR 136.61 dB**、Apple Movie 头部旋转 **SNR 146.45 dB**
- ⚡ 移除旧 SADIE II 双耳引擎（`sofa_binaural`、`jochrtf`、1 MB `tables_kernels` 及 20 个 `.jochrtf`），将全部 20 套 SADIE II 受试者头模（`D1`、`D2`、`H3`–`H20`）转换为标准 Dolby Rosella `.personalized_headphone` 预设（感谢 @TheM14）：
  - 全部 20 套头模统一接入 Dolby 官方 `Studio2F` 房间模型与 `Near / Mid / Far` 距离档位，左右耳分别做球面扩散场均衡并遵循 Rosella 双工模型（`≥ 2.8 kHz` 纯实数幅度消除高频复球谐相位混叠，`< 2.5 kHz` 保留平滑低频绕射 IPD，按受试者实测 ITD 拟合且正前方严格居中）
  - 设置中心、音质详情与 3D 空间声场精简为 **Speaker 2.0 / Dolby Rosella（内置 Studio2F + 20 套 SADIE II + 自定义 `.personalized_headphone` 导入）/ Apple 空间音频**；旧版本保存在本地的 `binaural` 与所选头模自动平滑迁移到 Dolby Rosella 对应头模
  - 单一 `web/joc/joc.wasm`（`wasm-opt -O3`）瘦身至 **703 KiB**（`719,777 B`，较 v0.7.6 的 `joc.wasm + ec3.wasm + runtime.mjs` 减少 **802 KiB / −52.7%**），20 套头模资产由 1.77 MiB 减至 1.12 MiB（再减 **677 KiB**）

## v0.7.6 (2026-12-14)

### 变更
- ⚡ Apple 空间音频（Atmos）渲染器纯 Rust 移植与预设包外置瘦身：将 PR #18 的 C++ 渲染管线（OAM 解析、Point/Size Panner、ISF、OAR 7.1.4 + 前瞻限幅、分块 FFT 耳机卷积与头部跟踪、48 kHz 响度归一化与真峰值限幅）完整移植到 `crates/joc-core/src/apple/` 并并入 `web/joc/joc.wasm`（与原版 C++ 逐样本比对 SNR > 137 dB），复用 `ec3.wasm` + `joc-core` 的 JOC 64 带 QMF 重建并移除 4.08 MB 的 Emscripten `spatial.wasm` / `spatial.mjs`
  - Apple 耳机脉冲响应与预设资产按 `General` / `Movie` 无损分拆为紧凑二进制包（`web/joc/apple/general.appleir` 828.6 KiB、`movie.appleir` 801.2 KiB，含逐位对称 L/R 镜像 HRIR 去重、u16 三角网格、deflate-9 与 SHA-256 校验，按需加载），二进制与仓库 JOC 相关资产总占用减少 **2.19 MiB（−47.1%）**，首次加载 Apple 通用预设传输量减少 **28.7%**（从其他 JOC 引擎切换时仅需 828.6 KiB，减少 **57.3%**）
  - 统一 `web/joc/decode-worker.js`：Speaker 2.0、SADIE II、Dolby Rosella 与 Apple 空间音频四种模式共用同一条 `ec3.wasm` + `joc.wasm` 路径与一致的输出时间轴

### 修复
- 🐛 设置中心（移动端）：修复「播放」与「下载」标签页向下滚动时，顶部横向章节索引的滚动联动调用 `scrollIntoView` 把整页拉回顶部的问题，改为仅在当前章节变化时横向滚动目录条并补充移动端回归测试
- 🐛 新版 Rust（1.100）在 `joc-core` Rosella 测试中的 clippy 报错

## v0.7.5 (2026-12-14)

### 新功能
- ✨ 杜比全景声三引擎耳机空间渲染（仅作用于 E-AC-3 Dolby Atmos 曲目，不影响 ALAC 与立体声 AAC；保留 Speaker 2.0 与原有 20 套 SADIE II HRTF）：
  - **Dolby Rosella 直接对象双耳渲染**（基于 [JustOneCacophony](https://github.com/TheM14/JustOneCacophony)，感谢 @TheM14）：纯 Rust 移植进 `crates/joc-core` / `joc.wasm`（仅增约 24 KB，WASM 实时倍率约 21x、滤波器组延迟 448 样本），直接逐 slot 运行递归 Studio2F 房间模型与 8-slot 平滑淡入淡出，支持 `Near / Mid / Far` 距离档位与完整 3D 交互控制（转头、漫步、聚焦、高度、15 对象独奏 / 静音、Galaxy Buds 头部跟踪）；内置默认 Studio2F 调校，并支持在「设置 → 播放 → 空间音频」本地导入个人 `.personalized_headphone`（JSON，导入前经 Rust 解析器校验魔数与校验和）
  - **Apple 空间音频（仅 Atmos）**（基于 [#18](https://github.com/itouakirai/am-hook/pull/18)，感谢 @Yakov5776）：集成原生 E-AC-3/JOC 7.1.4 + Apple 耳机脉冲响应 / 房间混响 / 动态处理管线（`spatial.wasm`，按需加载，不接管立体声上混），支持 `General / Movie` 预设与直达声+低频 / 早期反射 / 后期混响三层开关
  - **实时 A/B 对比切换**：3D 空间声场顶栏与全屏音质详情面板均新增 `SADIE / Rosella / Apple` 及对应 HRTF / 距离档位 / 预设的快捷切换，听同一首 Atmos 曲目时无需中断即可盲听对比三套渲染效果
- ✨ 主地区默认按浏览器语言自动匹配（[#17](https://github.com/itouakirai/am-hook/pull/17)，感谢 @Yakov5776）：尚未手动选择主地区时，优先选用浏览器首选语言（`navigator.languages`）中与 wrapper-lite 可用地区匹配的地区

## v0.7.4 (2026-12-13)

### 新功能
- ✨ 设置中心（`/settings`）界面改版：采用 Apple 浅色 / 深色分组卡片与吸顶 Liquid Glass 标签栏；「通用」列表统一图标徽章、内缩分隔线与 token 状态指示，说明文字移至分组页脚；「播放」与「下载」在宽屏右侧提供带滚动联动的章节索引（窄屏为横向滚动胶囊），并随当前标签更新页面标题。全面打磨控件与无障碍体验（系统绿开关、4 档音质卡片、带实时计数的标签胶囊、破坏性重置二次确认与取消按钮、方向键单选组，以及减少动态效果 / 降低透明度 / 高对比度 / 强制色彩支持；保留单列 7:1 歌词字体目录预览）
- ✨ MV、动态视频（Post）与电台页界面改版：MV 与 Post 页加入局部封面光晕、待播放封面上的 Liquid Glass 播放按钮与不透明 Apple 分组画质面板；MV 集成收藏、加入资料库与顶栏「更多」菜单，将零散元数据改为行内信息栏与结构化「信息」网格。纯音频直播电台与节目改为独立广播面板（方形封面、光晕、分组节目单、正在播放条）与紧凑 54px 音频控制条，不再显示空白 16:9 黑色视频框；曲目电台补充加载骨架、「接下来播放」队列头与「加载更多」按钮，小屏下优先展示播放控制

### 修复
- 🐛 浏览器端 ALAC 解码器（`flac.wasm`）：修复零游程之后编码残差恰好为 `0xffff` 时 Rice 历史值误截断的问题（内置修补 `vendor/alac`，与 Apple 官方参考解码器 `macosforge/alac` 及 FFmpeg [#25727](https://code.ffmpeg.org/FFmpeg/FFmpeg/issues/25727) / PR [#25791](https://code.ffmpeg.org/FFmpeg/FFmpeg/pulls/25791) 对齐），并同步修正最大零游程 `sign_modifier` 边界与 LPC 0 / 31 阶处理，解决个别含静音后满幅跳变的曲目在网页端 ALAC 播放或音质分析时解码失败的问题

## v0.7.3 (2026-12-04)

### 新功能
- ✨ 专辑区域检测：专辑页「更多」菜单里的「区域检测」逐个地区查询这张专辑能否播放——完整上架、只上架部分曲目（可展开缺少的曲目），或在某些地区以另一个 ID 的版本发行（如 Are You Experienced 在 us / jp / de）。情况相同的地区合在一行，wrapper-lite 账号所在地区的结论列在最上面，点地区打开该地区的专辑页，可复制文字报告。打开后按「开始检测」才开始；默认只查主要地区（wrapper-lite 账号地区、页面地区、主地区与收藏地区），勾选「所有地区」才查全部约 170 个；请求依次进行、不并发，遇到 429 立即停止。本地区只能播放部分曲目或专辑加载失败时，页面提示里也有「区域检测」；查过的地区都没有时给出按专辑名搜索的链接
- ✨ Galaxy Buds 头部跟踪（[#14](https://github.com/itouakirai/am-hook/pull/14)，感谢 @22cms）：经 Web Serial 读取 Galaxy Buds Pro / Buds2 及更新型号的空间音频传感器，双耳渲染跟随头部转动，关闭声场界面后仍然生效；「重置」改为回正

### 修复
- 🐛 Galaxy Buds 头部跟踪：俯仰与横滚不再取决于连接时面朝的方向（此前背对传感器的水平原点时两者反向，侧对时互换）；回正后点头不再被当成横滚，回正也会重新确定参考姿态，可以先连接再戴上耳机
- 🐛 Galaxy Buds 头部跟踪：数据包解析遇到错误的长度时逐字节重新同步，不再丢掉其中的有效数据包；标签页在后台时姿态照常送给播放器；跟踪时停用导览、鼠标视角与陀螺仪，不再与传感器抢方向

## v0.7.2 (2026-11-22)

### 新功能
- ✨ 为你推荐（`/home`，与 music.apple.com/{cc}/home 相同）：用电台的 media-user-token 获取账号的个性化推荐，按官网的样式显示海报、封面与歌曲区块，「查看全部」打开网格页；地区与曲库语言跟随 token 的账号。类别浏览第一块是它的入口，并显示是否已设置 token。服务端新增 `/station/recommendations` 与 `/station/recommendations/<id>/see-all`（serverless 部署同样支持）
- ✨ 艺人页区块的「查看全部」改为与官网相同的独立页面（`…/see-all?section=`，也支持官网的 `…/<id>/<section>` 链接），每页 100 项，「显示更多」继续加载
- ✨ Apple 返回 429 后暂停向该主机转发：冷却 1 分钟，之后每次 429 翻倍，上限 30 分钟（另加 0–25% 抖动），期间直接返回带 `Retry-After` 的 429，已缓存的响应照常返回；serverless 部署同样处理
- ✨ `--amp-client-rate` / `--amp-client-concurrency`：按客户端 IP 限制经 amp-api 代理（`/amp/*`、`/station/*`）的请求，免得一个访客刷爆让所有人都拿到 429
- ✨ `--amp-proxy <URL>`：发往 Apple 的 amp-api 请求（含抓取 developer token）经 HTTP / HTTPS / SOCKS5 代理
- ✨ `--amp-only` 与 `GET /amp/health`：只提供 amp-api 代理的节点（不加载前端资源，内存约为一半），可以在 nginx 后面组成 amp 代理集群，某个节点 429 时转到下一个（见部署文档）
- ✨ 请求日志每行末尾标明客户端 IP，带 media-user-token 的请求另有用户标签（token 的 6 位短哈希，不记录 token 本身）；补上设置 / 清除 token 等之前不显示的请求；429 冷却结束时输出恢复日志；每小时输出一行汇总（请求数与分类、客户端与用户数、错误、最慢的请求）

### 修复
- 🐛 amp-api 返回 401 / 403 时，只有 developer token 抓到超过 30 秒才重新抓取，不再每个请求都去抓 music.apple.com
- 🐛 新版 Rust（1.100）的 clippy 报错

## v0.7.1 (2026-11-15)

### 新功能
- ✨ 首页改版，布局与 music.apple.com/{cc}/search 相同：顶部是搜索框，下方是最近搜索与**类别浏览**——与官网搜索页相同的类别砖块（风格、心情、年代、排行榜、音乐视频、专题等），跟随主地区与曲库语言，标题旁可切换地区。砖块在站内打开策展人、分组、multi-room 与排行榜页，其余链接到 Apple Music。类别默认只显示第一行，「展开全部」查看其余，展开状态会被记住。服务端新增 `GET /amp/v1/recommendations/<cc>`（serverless 部署同样支持）
- ✨ 首页新页脚：显示当前 am-hook 版本（点击查看该版本的发布说明），以及 GitHub、Telegram 群组、反馈问题的链接与开源致谢。版本经 `host.js` 交给页面
- ✨ 动态封面下载：专辑与歌单可以在下载对话框里勾选保存方形 / 竖版动态封面（MP4），设置中心可选默认值、编码（HEVC / H.264）与最高分辨率
- ✨ 封面右键 / 长按菜单：任意封面（详情页头部、卡片、搜索结果、播放条、艺人头部）都可以保存静态封面（原图或指定尺寸，JPG / PNG）或任意档位的动态封面，并显示码率与预估大小；Shift + 右键保留浏览器菜单
- ✨ 可以安装为应用（PWA）：带有 manifest 与各尺寸图标，标题栏颜色跟随深浅色
- ✨ 电台的 media-user-token 改存在 HttpOnly 的 Cookie 里，页面只记住末 6 位；脚本仍可用 `X-Media-User-Token` 请求头
- ✨ 局域网 / 本机 wrapper-lite 支持 Chrome 的本地网络访问权限：权限待确认时页面加载不会主动连接，点「保存并检查」时才申请；拒绝时有单独的提示

### 修复
- 🐛 Android Chrome 在后台时 AutoMix 只放完一首就停下：浏览器会立即暂停后台页面中音量为 0 的媒体元素，过渡音量现在不低于 -60 dB
- 🐛 中文网字计划字体目录的预览图太小，并且一次全部请求导致 CDN 返回 429：改为单列完整预览，滚动到附近时才加载、最多同时 4 个，失败时整体退避重试
- 🐛 自定义字体很多时，歌词选项菜单在手机上超出屏幕顶部：限制高度并可滚动
- 🐛 歌词界面里点击弹出层（音质面板、更多菜单）外部关闭它时，同时跳转到了下面那一行歌词
- 🐛 无障碍与性能：播放器不再每秒重建 5 次打开的音质面板；进度条支持 Home / End / PageUp / PageDown 等按键；全屏歌词时背后的导航与页面不可聚焦；菜单关闭后焦点回到按钮；搜索结果标签页支持方向键；遵循「减少动态效果」；详情页封面优先加载，下载分片降低优先级；Worker 流式编译 wasm

### 变更
- 🎨 导航字标与官网同步为小写的「music」（苹果图标仍倒置）；应用图标改为与官网一致的白底黑色音符，音符倒置
- 🔒 所有响应带 CSP（`script-src 'self' 'wasm-unsafe-eval'`）、nosniff、X-Frame-Options、Referrer-Policy 与 COOP，二进制、serverless 与 Vercel / Cloudflare 配置保持一致
- ⚡ 静态资源按 Accept-Encoding 提供 brotli / gzip 压缩版本，启动时在后台压缩一次
- ♻️ 各页面重复的 amp-api 请求与封面地址函数合并为 `web/amp.mjs`（遇到 5xx 统一重试一次），链接解析合并为 `views/links.mjs`

## v0.7.0 (2026-11-12)

### 变更
- ♻️ 前端从 `src/ui/` 移到 `web/` 并按功能分目录（`player/`、`decrypt/`、`media/`、`flac/`、`ec3/`、`joc/`、`mv/`、`download/`、`lyrics/`、`views/`），`/assets/<路径>` 与 `web/<路径>` 一一对应，报错堆栈与网络面板里的地址可以直接对应到文件。页面地址与接口不变；静态资源的地址随之改变（页面加载的都是内容哈希地址，升级后自动更新）
- ♻️ 资源表（`src/assets.rs`）每个文件只写一行路径，类型按扩展名决定；`web/` 下有文件没登记或相对 import 指向不存在的文件时测试失败。`src/ui.rs` 改名为 `src/handlers.rs`，`browser/` 改名为 `vendor/`
- ✅ Node 测试按运行条件分为 `tests/unit`、`tests/ui`、`tests/live`，用 `node tests/run.mjs unit|ui|live` 运行；CI 运行全部单元测试。修好了资料库界面测试与单页应用测试中过时的断言
- 📝 README 精简为概览、快速开始与部署按钮，使用指南、部署、参考、架构（新增功能 → 文件对照与目录结构）与开发文档移到 `docs/`，中英文各一份

## v0.6.9 (2026-11-10)

### 新功能
- ✨ 自定义歌词字体（设置中心 → 播放 → 歌词字体，歌词界面的菜单里也能切换）：歌词界面使用选定的字体，缺字时由系统字体补上。字体只保存在这个浏览器的 IndexedDB 里，可以上传 ttf / otf / woff / woff2 / ttc（同一家族的多个字重合并为一项，自动读出名称、字重、斜体与可变字重范围）、填写字体文件或 @font-face CSS 地址（如 Google Fonts、中文网字计划的 result.css）、使用本机已安装的字体，或从内置的中文网字计划目录（67 个家族）中添加。分片的网络字体只下载歌词用到的分片并保存下来，排版前先等这些分片加载完，歌词不会闪动；「全部下载」后可离线使用。字体库与选择在多个标签页间同步
- ✨ 播放时的歌词语言与发音文字（设置中心 → 播放 → 歌词）：与下载选项分开设置，修改后歌词界面立即重新获取
- ✨ 下载的歌词设置改版：嵌入与另存歌词改为与封面相同的两张卡片，LRC 选项（逐行 / 逐字、翻译、发音）共用，并实时预览转换结果；嵌入的歌词可以选 TTML（多数播放器只读 LRC，会有提示）；歌词与元数据语言改为从店面支持的语言中选择；新增发音文字（目前只有拉丁字母、韩文与假名会返回发音）
- ✨ wrapper-lite 限流（429）时自动退避：按 Retry-After（没有时指数退避）暂停开始新的下载，之后先减半并发、连续成功 3 首后恢复；被限流的曲目重新排队，不占用重试次数，歌词请求等待而不是直接放弃。服务端原样转发 /parse/song 的 429 与 Retry-After，不再变成 500

### 修复
- 🐛 双耳渲染与立体声缩混 AAC 不再被「ALAC / AAC 音量」再衰减一次：它们由全景声混音渲染而来，响度与全景声相近。该选项改名为「非空间音频音量」

## v0.6.8 (2026-11-09)

### 新功能
- ✨ 去掉专辑名的 EP / Single 后缀（设置中心 → 下载 → 标签，默认关闭）：如「Wake Me Up - Single」写为「Wake Me Up」，专辑与排序标签、文件名模板中的 `{album}`、专辑文件夹与 ZIP 名一致；只去掉末尾以「 - 」分隔的 `EP` / `Single`，「夏のせい ep」这类名字本身的文字与歌单名保持不变
- ✨ 封面格式新增「跟随原图」（原图为 PNG / TIFF 时用 PNG，否则 JPEG），嵌入与另存的封面都可以选原始尺寸（0x0ss）；封面设置改为「嵌入到歌曲」「另存为文件」两张卡片，各自有开关、格式与尺寸，并预览实际请求的地址
- ✨ JPEG 封面按质量 100 请求（`bb-100.jpg`），不再是默认的约 85%

### 修复
- 🐛 选择 PNG 封面格式时，大多数歌曲与专辑仍下载为 JPEG（其封面地址模板把扩展名写死为 `.jpg`）：现在会把结尾的扩展名换成所选格式
- 🐛 Windows 资源管理器读不出下载的 ALAC 文件的标签与时长：解密后音频样本描述中残留的 `free` 盒子已去掉

## v0.6.7 (2026-11-05)

### 新功能
- ✨ AutoMix 歌曲过渡（设置中心 → 播放 →「歌曲之间的过渡」：关闭 / AutoMix（默认）/ 交叉淡化 1–12 秒，待播清单标题旁也有 AutoMix 开关）：按 Apple Music 的音频分析（响度曲线、节拍与小节、BPM、人声）为每两首歌单独规划过渡，去掉首尾的静音，在上一首的尾奏里接入下一首，人声不重叠；两首速度接近时对齐小节，`<audio>` 播放在重叠期间微调速度（保持音高）后慢慢回到原速。同一张专辑按顺序播放、没有分析的歌曲保持无缝衔接；MSE、FLAC、EC-3 与 JOC 都支持，iOS Safari 等不能单独调节音量的浏览器不可用

### 修复
- 🐛 空间音频（杜比全景声及其 AAC 双耳渲染、立体声缩混）播放时歌词不再比声音早：按 Apple TTML 里的 `<audio lyricOffset role="spatial"/>` 推迟歌词（如 Message In A Bottle (Taylor's Version) 晚 0.93 秒），点击歌词行跳到对应的位置；下载这些音质时嵌入与另存的 LRC 同样推迟，另存的 TTML 原样保留

## v0.6.6 (2026-11-04)

### 新功能
- ✨ 设置中心分成「通用 / 播放 / 下载」三个标签页（地址的 hash 记住所在标签，指向某一节的 hash 会打开它所在的标签）
- ✨ Wi-Fi 与蜂窝网络分别设置播放音质：高效（HE-AAC）、高品质（AAC 256）、无损（ALAC 最高 24/48 kHz）与高解析度无损（ALAC 最高 24/192 kHz），歌曲没有该档时往下退；杜比全景声另有选项（自动 / 总是 / 关闭）决定是否优先，自动与之前相同（开启 JOC 对象渲染时优先）。修改从下一首起生效，已准备好的无缝接续下一首会重新准备
- ✨ 「ALAC / AAC 音量」（设置中心 → JOC 对象渲染，-20–0 dB，默认 0）：全景声混音通常比立体声母带轻，从全景声歌曲切到 ALAC / AAC 时不再突然变响。只衰减非 EC-3 曲目的 `<audio>`，不会削波，音量滑块保持原值

### 修复
- 🐛 EC-3 与 JOC 对象渲染播放杜比全景声时，分段或 key 加载出错后会自动重试（之前停住，要手动点播放），节奏与其他播放方式相同：间隔从 3 秒起翻倍，5 次后停止，可点「立即重试」。分段或 key 出错时已缓冲的音频照常播放，播完才停下等待，恢复后自动继续；解码出错或 Seek 失败时从当前位置重新开始

### 变更
- ⚡ 歌曲 master m3u8、MV master 以及 MV 的 `/webplayback`、`/license` 请求的超时从 30 秒缩短为 15 秒，与 key、歌词请求一致，出错时更快提示

## v0.6.5 (2026-10-30)

### 新功能
- ✨ 全屏播放界面的背景可以随节拍律动（歌词选项 →「随节拍律动」，默认关闭）：从正在播放的声音里取底鼓、贝斯的起音，AMLL 流动背景随之放大、转动，封面动态背景的各层封面照 YouLyPlus 放大、扭转并加速环绕。各种播放方式都支持，且不改变播放的路径：EC-3 与 JOC 在音量调节之前取样，AAC / ALAC 截取 `<audio>` 的声音（Chromium 系浏览器；Safari、Firefox 下这两种格式没有律动）。律动幅度与音量无关，并按输出延迟推后，与听到的声音同步
- ✨ 下载的封面分成嵌入与保存两套设置：保存的封面文件有自己的格式与尺寸，例如磁盘上存高质量 PNG、每首歌里嵌入普通 JPEG；原有设置沿用为保存封面的设置

### 变更
- 💄 全屏播放界面的经典背景（扭曲的封面副本加颗粒）换成移植自 [YouLyPlus](https://github.com/ibratabian17/YouLyPlus) 的封面动态背景：三份旋转、环绕的封面经高斯模糊与 Apple Music 式调色，WebGL 渲染，浏览器支持时在 worker 中绘制；换歌时淡入淡出，「减少动态效果」时静止。之前选了经典背景的改用它
- 🗑️ 去掉「原图」封面格式：a5.mzstatic.com 的原图链接已经失效

## v0.6.4 (2026-10-29)

### 修复
- 🐛 全屏播放界面的对唱歌词左右侧照 AMLL 逐行判断：第一位开口的歌手在主侧（之前 v2 先唱的歌整首左右颠倒），同一位歌手不换侧、换人就换侧，合唱（v1000）不再被放到对唱侧，也不打断前后歌手的交替；TTML 头部的 `ttm:agent` 声明会被解析（#7）
- 🐛 JOC 对象渲染中移动对象的轨迹与参考实现对齐：OAMD 位置更新按 32 采样的处理块对齐，插值覆盖完整的过渡时长，移动对象不再比参考实现晚最多约 1.3 毫秒（双耳输出峰值误差从 -44 dB 降到参考测试要求的 -120 dB 以内）（#6）

## v0.6.3 (2026-10-26)

### 新功能
- ✨ 空间声场第一人称视角的鼠标视角（桌面端）：锁定鼠标后移动鼠标转头，像 FPS 游戏一样；锁定时顶栏与控制项淡出，Esc 只释放鼠标
- ✨ 空间声场第一人称视角的应援棒（桌面端）：双手各举一支随 LFE 电平呼吸发光的应援棒，颜色跟随准星对准的对象；点击从手肘向前挥动（按住持续挥动），带残影、火花和被挥到对象的光圈；右键独奏准星对准的对象

### 变更
- ⚡ 空间声场盖住全屏播放界面时，后面的歌词与背景（AMLL 流光背景或经典背景）暂停，关闭后从当前位置继续，网页进程的 CPU 占用降低约 30–40%
- ⚡ 空间声场的绘制更轻：最多每秒 60 帧（不再跟随高刷屏）、地面网格缓存到离屏画布、轨迹合并描边、电平条不再触发排版；160 Hz 屏上网页进程 CPU 降低约 2/3，GPU 进程降低约 60%。轨迹、残影与火花在高刷屏上的长度与 60 Hz 屏一致

## v0.6.2 (2026-10-25)

### 修复
- 🐛 Android Chrome 上空间声场的交互控制约 1 秒后才听到：低延迟 JOC 播放的 AudioContext 改用 `latencyHint: 'interactive'`，输出延迟从约 0.35 秒降到约 0.04 秒，也不再因输出端成块拉取而断粮、提前量一路加大，转头等控制约 0.17 秒后听到；其他播放方式仍用 `'playback'`

## v0.6.1 (2026-10-24)

### 新功能
- ✨ 杜比全景声对象渲染（JOC，来自 [am-hook-joc](https://github.com/TheM14/am-hook-joc)），默认关闭：在设置中心「JOC 对象渲染」选择 Speaker 2.0 或双耳后，E-AC-3（Dolby Atmos）歌曲在浏览器内用码流中的 JOC 与对象元数据重建 15 个对象与 LFE，渲染为立体声；双耳使用约克大学 SADIE II 数据库的 20 组 HRTF（默认 D2），带早期反射与房间混响。播放方式、HRTF 与输出衰减对正在播放的歌曲立即生效，全屏播放界面的音质详情里也可以切换；按当前音量削波时每首提示一次
- ✨ 空间声场（音质详情 →「空间声场」，双耳）：虚拟头部与 15 个对象的 3D 视图，对象按实时位置移动、光球大小随电平。拖动转头，各对象的 HRTF 与房间反射按新朝向重算，约 0.15 秒后听到；可在房间里走动（走近变响）、第一人称视角、点光球独奏 / 静音、「聚焦」面朝的对象、放大仰角、巡游，手机上可用陀螺仪转头
- ⚡ 有 AudioWorklet 时（HTTPS 或 localhost）JOC 按播放进度逐帧渲染，只提前约 0.1 秒，交互控制立刻生效；否则仍按分段提前渲染

## v0.6.0 (2026-10-24)

### 新功能
- ✨ 全屏播放界面按 AMLL react-full 重做：横向布局（左侧封面、标题与播放控件，右侧歌词，底部开关；隐藏歌词时左栏滑到中间）与竖向布局（歌词上方小封面，或大封面，封面按弹簧动画移动）；播放 / 暂停、上一首 / 下一首（箭头动画）、随机、重复、歌词与待播清单开关等改用 react-full 的图标与按下动画，进度条与音量条可拉伸回弹；打开时滑入、关闭时滑出，触屏上可下拉把手关闭；点总时长切换为剩余时间；桌面端待播清单也在歌词区域打开
- ✨ 全屏播放界面进度条下方显示音质标志，点击弹出音质详情：当前音质的规格与播放方式，以及这首歌的其他音质，可直接切换

### 变更
- 💄 页面底部的播放条改用全屏播放界面的同一套图标（播放控件、随机 / 重复、歌词、待播清单、音量），随机 / 重复开启时为实心圆角方块；音质标志不再显示在播放条上
- 💄 Dolby Atmos 音质图标换成「Dolby Atmos」一行字标，大小与其他音质图标协调

## v0.5.9 (2026-10-23)

### 新功能
- ✨ 设置中心「文件名」：可用变量改为跟随正在编辑的模板，只列出该模板适用的（如歌单文件夹只有歌单名、歌单作者、歌单 ID），按歌曲 / 专辑 / 音质 / 歌单 / ID 分组，ID 默认收起；预览下方提示不认识的变量与不适用于此项的变量
- ✨ 播放出错时显示重试倒计时与「立即重试」按钮

### 修复
- 🐛 分段或密钥加载失败后每 3 秒无限重试，缓冲中的音频仍在播放时还会绕过计时器反复请求：现在按 3 / 6 / 12 / 24 / 48 秒（带随机抖动）退避，最多 5 次

### 变更
- ♻️ 开头几个分段使用的 FairPlay 密钥（`P000000000/s1/e1`）改称「预取密钥」：它不一定只覆盖第一个分段（有的歌到第三个分段才换成歌曲密钥）。解密本来就按每个分段自己的 EXT-X-KEY，只是改了名称与说明文字（含 ALAC 检测选项）

## v0.5.8 (2026-10-22)

### 新功能
- ✨ 设置中心「没有时降级」下新增「降级顺序」：列出首选音质与之后依次尝试的音质，可上移、下移、移除或添加，「默认」恢复内置顺序；按首选音质分别保存，下载对话框中临时选的首选音质也用它自己的顺序；清空即不降级
- ✨ 下载中心完整显示 ALAC 检测结果（不再截断，窄屏时与音质一起换行到标题下方），专辑 / 歌单任务卡片显示检测汇总

### 修复
- 🐛 没有 master 的歌曲只有 `/webplayback` 的 Widevine AAC-LC 256（如 cn `1569279827`），之前无论设置如何都会按 AAC 256 下载：现在与其他音质走同一顺序，只在首选或降级顺序中有 AAC 256 时下载，否则跳过

### 变更
- ⚡ amp-api 标为 `hasLyrics: false` 的歌曲不再向 wrapper-lite 请求歌词；歌词获取失败（404 除外）最多尝试 3 次，间隔 1 秒、2 秒，取消下载时立即停止

## v0.5.7 (2026-10-21)

### 新功能
- ✨ 「检测 ALAC」可同时检测 wrapper-lite 给出的 master m3u8：它与网页版（amp-api `enhancedHls`）可能是不同的打包，有时音质更高（如 `1679278167`：网页版 24/48，wrapper-lite 另有 24/96）。两边最高音质 ALAC 相同时只检测一次，不同时分别列出并标明哪边更高
- ✨ 歌单页、歌曲页头部与歌曲「更多」菜单（专辑、歌单、搜索等处）也可以检测 ALAC
- ✨ 歌曲页同时取网页版的 master 与 wrapper-lite 的比较，只在 wrapper-lite 中有的音质标为「仅 wrapper-lite」，可复制网页版 master 地址
- ✨ 设置中心：可关闭下载时的 ALAC END 标记修复；可在下载 ALAC 时检测并把结果写入自定义标签（默认 `ALAC_CHECK`），结论同时显示在下载中心；检测直接使用下载到的数据，不另发请求

### 变更
- 💄 检测对话框打开后不再自动开始：可全选、全不选或勾选部分曲目；显示地区、专辑 / 歌单 / 歌曲 ID、歌曲 ID 与检测时间；选项改为一行短标签，说明收进「说明」，每个来源的结果显示为一张卡片

## v0.5.6 (2026-10-20)

### 新功能
- ✨ 专辑页「检测 ALAC」（播放、随机播放旁的波形按钮）：逐首检测最高音质 ALAC 中末尾被覆盖的原样帧（[AppleMusicDecrypt#136](https://github.com/WorldObservationLog/AppleMusicDecrypt/issues/136)），不经过 wrapper-lite，也不请求 `/key`
  - master m3u8 取自 amp-api 的 `extendedAssetUrls.enhancedHls`；每个分段只下载开头的 moof，长度超过一帧 PCM 的 sample 再只读末尾 4 字节（cbcs 不加密的尾部），16-bit / 44.1 kHz 的一首歌约 80 KB
  - 区分「缺 END 标记」（FFmpeg 等会丢弃该帧）与「隐藏缺陷」（END 标记恰好是 `111` 但填充位不为零：解码不报错，最后一个样本已损坏），列出帧号、时间与末尾 4 字节，可复制文字报告
  - 显示打包日期（init 段 `mvhd` 的创建时间）与打包软件版本（`swre`）
  - 可选：用固定密钥解密第一个分段（约 15 秒）并解码，分析实际位深（低位是否全为零）与频宽（高于量化噪声的最高频率，陡降时提示疑似升频或有损来源），并画出频谱

### 变更
- 📝 README 更正 ALAC 包尾修复的说明：恢复 END 标记只是让解码器不再丢弃该帧，被覆盖的最后一个样本无法还原

## v0.5.5 (2026-10-19)

### 变更
- 💄 播放栏仿照 music.apple.com 重做为悬浮的玻璃胶囊（高 56px，最宽 720px）：左侧播放控制、中间 LCD、右侧操作
  - LCD 带 34px 封面、两行滚动标题与 2px 进度线，悬停或拖动时展开为 7px 并显示时间
  - 音量改为喇叭按钮加滑出的滑块，点击静音
  - 播放提示（FLAC 转码、多声道 PCM）移入模式徽标后的弹出框，只在第一次自动显示；播放错误浮在播放栏上方
  - 760px 及以下改用紧凑的迷你播放器布局
- 💄 歌曲页仿照 music.apple.com 重做
  - 页头：208px 封面（1260px 以上 300px）带光晕，手机上居中；标题、可点击的艺人、专辑 · 年份 · 流派与音频特性徽标；页面按封面颜色着色，与专辑页一致
  - 播放按钮在歌曲播放时变为暂停；收藏按钮与「更多」菜单（资料库、播放列表、下载、复制链接、在 Apple Music 中打开）取代原来的一排按钮
  - 音质列表按格式分组为圆角卡片，行样式与专辑曲目行一致；每行有下载按钮，进度环点击即取消；「更多」菜单新增「复制 m3u8 链接」；加载时显示骨架行
  - 新增制作人员、信息、音乐视频与「更多作品」栏目

## v0.5.4 (2026-10-19)

### 新功能
- ✨ 首选音质新增 AAC 128 kbps、AAC 双耳 128 kbps、HE-AAC 双耳 64 kbps、AAC 缩混 128 kbps、HE-AAC 缩混 64 kbps（Apple 的 master 本来就有这些版本，之前同类中总是取最高码率），共 11 项；设置中心与下载对话框的下拉框按「无损与全景声 / AAC 立体声 / AAC 双耳 / AAC 缩混」分组，说明中给出每分钟的大致文件大小。新选项各有降级顺序，例如普通歌曲没有双耳 128 时依次改用 HE 双耳、立体声 128（#4）
- 📝 README 加入 Telegram 交流群 [@apple_music_alac](https://t.me/apple_music_alac)

### 修复
- 🐛 部分较早的 MV（如 1175186184）的 media playlist 没有 `EXT-X-KEY`，之前报错 “No PlayReady media found”，现在可以播放与下载

## v0.5.3 (2026-10-19)

### 新功能
- ✨ `--client-concurrency`：每个客户端 IP 同时转发 wrapper-lite 的请求上限（不含 `/status`），超出的排队等待而不是失败；与按分钟计的 `--client-rate` 配合，单个访客突发时不会占满 `--wrapper-concurrency` 的名额、堵住其他用户。排队的请求在日志中标出 `QUEUED … by client concurrency`

### 修复
- 🐛 `/status` 不计入 `--client-rate`，客户端却可以一直刷它、每次都请求 wrapper-lite，占用 `--wrapper-rate` 与并发名额：现在所有客户端共用同一结果 10 秒，同时到达的请求合并为一次，wrapper-lite 每 10 秒最多收到一次 `/status`；上游 `/status` 另设 10 秒超时

## v0.5.2 (2026-10-19)

### 新功能
- ✨ `--client-rate`：每个客户端 IP 任意 60 秒内转发 wrapper-lite 的请求上限（不含 `/status`），超出时返回 HTTP 429 与 `Retry-After`、不再发往 wrapper-lite，免得单个访客（如批量扒取整个艺人）用光共用的 wrapper-lite；被拒绝的请求在日志中标出 `client <ip> over N/min`
- ✨ `--client-ip-header`：从反向代理设置的请求头（如 `X-Real-IP`、`CF-Connecting-IP`）取客户端 IP，默认用 TCP 对端地址

### 修复
- 🐛 wrapper-lite 限并发：超时、读响应出错或被取消（客户端断开）的请求立即归还并发名额，而 wrapper-lite 上可能仍在处理，上游变慢时实际并发会超过 `--wrapper-concurrency`（公共 wrapper-lite 因此返回 `rate limited (concurrency)` 乃至 `banned`）：现在这类请求的名额再保留 30 秒才归还，正常结束或连接失败时仍立即归还；`wrapper-lite THROTTLED` 一行显示保留的数量

## v0.5.1 (2026-10-19)

### 新功能
- ✨ `--local-wrapper-only`：二进制不再转发 wrapper-lite，页面只用浏览器直连（与 serverless 部署没有设置 `AM_HOOK_WRAPPER_URL` 时相同）；`--wrapper-url` / `--wrapper-rate` / `--wrapper-concurrency` 改为页面本地模式的默认值
- ✨ `--wrapper-hint`（serverless 为 `AM_HOOK_WRAPPER_HINT`）：在本地 wrapper-lite 设置上方显示部署方的提示，其中的网址显示为链接
- ✨ 命令行显示 wrapper-lite 排队情况：排队期间每秒一行 `wrapper-lite THROTTLED`（最近 1 秒发出数 / 上限、进行中、排队数），队列清空时输出汇总；排队的请求在请求日志中标出 `QUEUED … by rate limit / concurrency limit`

### 修复
- 🐛 wrapper-lite 限速：排队等待中的请求被取消（浏览器中止、断开）时会多放行一个请求，这一秒内可能超过 `--wrapper-rate`

## v0.5.0 (2026-10-18)

### 新功能
- ✨ 广播（`/radio`，侧边栏与手机菜单中「排行榜」与「设置」之间）：与 music.apple.com/{cc}/radio 相同的编辑区块，直播电台货架显示「直播」标记与正在播出的节目；填过 media-user-token 时最上面另有「你的电台」（个人电台与最近播放）
- ✨ 电台页（`/https://music.apple.com/<cc>/station/<slug>/ra.<id>`），新发现、编辑页与广播中的电台链接都在站内打开：
  - 个人电台与编辑电台：与歌单页相同的曲目列表，内容是电台接下来的几首，可换一批、加载更多，播放到队尾前自动续取（`AmPlayer.playQueue` 新增 `more`）
  - 广播单集（音频或视频）：沿用 MV 页的布局，可播放、跳转并下载为 M4A / MP4（带标题、节目、播出日期与封面标签）
  - 直播电台：沿用 MV 页的布局，从直播窗口末尾附近播放，显示当前歌曲（分片 emsg 中的 ID3）与节目表
- ✨ 电台需要 Apple Music 账号的 media-user-token（wrapper-lite 暂不支持电台）：第一次打开电台页时提示填写（可粘贴整段 Cookie），检验后只保存在浏览器中；被拒绝时再次提示，设置中心可以修改或清除
- ✨ 服务端（二进制与 serverless）新增电台接口：`/station/next-tracks/<id>`、`/station/assets`、`/station/catalog/...`、`/station/recent`、`/station/storefront` 带上 media-user-token 请求 amp-api（不缓存），`/station/license` 按 MusicKit 的格式把 Widevine / PlayReady license 请求直接发给 Apple 的 license 服务器

### 变更
- MV 引擎的下载拆出通用的 `downloadStreams`（MV 与广播单集共用；只有一条流时保留原来的轨道）

## v0.4.9 (2026-10-18)

### 修复
- 🐛 保存至文件夹时名字以 `~` 开头或结尾会报错（如专辑「A COMPLETE ~ALL SINGLES~」：`Failed to execute 'getDirectoryHandle'`）：文件名清理按 Chrome 的规则补齐，首尾的 `~` 换成全角 `～`，并去掉首尾的点与空白（含全角空格）、C1 控制字符、格式字符（零宽空格、方向标记等）、非字符与落单的代理项；`.lnk` / `.local` / `.{…}` 扩展名与 `clock$`、`desktop.ini`、`thumbs.db`、`COM¹` 等保留名也会改名
- 🐛 名字过长时保存失败：单个名字限制在 240 字节（UTF-8，macOS / Linux 上限 255 字节，长日文标题此前会超出）；所选文件夹下的相对路径限制在 150 个字符、专辑 / 歌单文件夹限制在 90 个字符，避免超过 Windows 260 字符的路径上限（已计入 Chrome 写入时的 `.crswap` 临时后缀），超出时每次截短最长的一段
- 🐛 设置页的文件名预览按截断后的实际结果显示

## v0.4.8 (2026-10-18)

### 修复
- 🐛 下载的歌曲在 VLC 中播放到约 13 秒会跳到 15 秒：Apple Music 的前约 15 秒（prefetch key）与之后（正式 key）各有一个 sample description，解密后两者完全相同，但 chunk 在 15 秒处切换描述索引，VLC 会重建解码器并丢掉已缓冲的约 2 秒音频。defrag 现在合并内容相同的 `stsd` 条目，整首歌只用一个描述索引（AAC、ALAC 与 Atmos 均适用）

## v0.4.7 (2026-10-15)

### 修复
- 🐛 `type="replacement"` 的歌词本地化（如繁体原文配简体 zh-Hans-CN）不再当作翻译显示，而是替换主歌词；逐字歌词保留 replacement 自带的逐字时间，下载的逐字 LRC 也不再退化成逐行
- 🐛 没有时间轴的歌词（`timing="None"`）打开歌词界面时停在开头，而不是滚到最后

## v0.4.6 (2026-10-13)

### 修复
- 🐛 二进制的 404 也带上 `no-store`（与 serverless 部署一致）：经 CDN（如 Cloudflare 代理）访问时，不存在的内容哈希地址返回的 404 不会被缓存，回滚版本后页面不会因缓存的 404 而无法加载

## v0.4.5 (2026-10-13)

### 修复
- 🐛 serverless 部署中不存在的内容哈希地址（旧页面请求已不存在的版本）返回的 404 也带着 `immutable`，回滚到该版本后浏览器仍会用缓存的 404：现在这类请求交给函数，返回 `no-store` 的 404
- 🐛 Vercel 部署不再公开 `/_headers`：`build-static` 只在 `--cloudflare`（`wrangler.toml` 的构建命令）时生成它

## v0.4.4 (2026-10-13)

### 变更
- ⚡ 前端资源改用带内容哈希的地址（`/assets/h/app.<hash>.mjs`）并以 `immutable` 长期缓存，页面、模块、Worker 与 wasm 不再每次加载都向服务器确认（304）
  - 文本资源里对其他资源的引用（`/assets/...` 与 `./x.mjs` 相对路径）在服务端与 `build-static` 中换成哈希地址，哈希按换完后的内容计算，依赖更新时引用它的资源地址也随之改变
  - 页面外壳仍为 `no-cache`，升级后立即指向新地址；原地址继续以 `no-cache` + ETag 提供；serverless 部署由 `vercel.json` 与 `dist/_headers`（Cloudflare）设置缓存头
- ⚡ 批量下载与播放时复用 Worker：歌曲解碎片、OPFS 写入、MV 下载与 FLAC 转码的 Worker 用完后保留复用（空闲 30 秒终止），不再每首歌都重新请求并编译 `media.wasm` 等

### 修复
- 🐛 批量下载时 wrapper-lite `/m3u8` 临时出错（如 HTTP 500）会把歌曲降级成 AAC-LC 256：现在只有 `/m3u8` 给出 `.m4p` 时才改用 `/webplayback`，请求失败则报错并自动重试

## v0.4.3 (2026-10-12)

### 新功能
- ✨ 没有 master m3u8 的歌曲（wrapper-lite `/m3u8` 只给出 `.m4p`，例如 `1569279827`）可以播放和下载了：与参考实现 apple-music-downloader 相同，改用 `/webplayback` 的 AAC-LC 256（Widevine）
  - 歌曲页列出唯一的「AAC · 256 kbps」变体并标注「仅 AAC-LC」；批量下载不论音质设置都下载它（首选其他音质时标记为已降级）
  - Widevine license 请求在媒体 Worker 中生成（`am-media` 新增 `widevine`，移植自参考实现的 CDM 与内置设备，与 MV 的 PlayReady 共用 `media_challenge` / `media_license`），Widevine 失败时再试 PlayReady
  - 分片在原有 Worker 池中按 CENC 原地解密（长度不变），播放、跳转、下载、标签都沿用歌曲的流程

### 变更
- `/mv/license`（以及 serverless 的同名接口）也接受不带 `drm-type` 的 Widevine 请求
- `media_challenge` 多了第一个参数选择 DRM（0 PlayReady、1 Widevine）
- wasm 体积：`media.wasm` 465 → 306 KB、`hook.wasm` 242 → 213 KB、`flac.wasm` 45 → 33 KB
  - `hook.wasm` 与 `media.wasm` 改用新的 `wasm` profile（按体积优化，解密热点 temari 与 AES 保持 opt-level 3）：FairPlay / CENC 解密速度不变，`media.wasm` 的 MV 解密约慢 8%
  - `hook.wasm` 内嵌的固定解密模板改为二进制（`fixed_template.bin`，由 `fixed_template.json` 生成，测试保证一致），不再嵌入 56 KB 的 base64 JSON
  - `flac.wasm` 也经过 wasm-opt；`scripts/build-wasm.sh` 可用 `WASM_OPT` 指定 wasm-opt，找不到时给出警告

## v0.4.2 (2026-10-12)

### 新功能
- ✨ 专辑、歌单中的 MV 可以一起下载：下载对话框中列出 MV（默认勾选，可一键「不含 MV」），「更多」菜单里的单个 MV 也可下载，进度同样显示在下载中心
  - 同参考实现 apple-music-downloader：按设置中心新增的「MV」分组选视频（最高分辨率，默认 2160p）与音轨（全景声 → AC-3 → AAC / AC-3 → AAC / 只用 AAC），文件名沿用专辑 / 歌单曲目的模板，扩展名 `.mp4`
  - 标签同参考实现的 `writeMVMP4Tags`：标题、艺人、专辑（取自所在专辑或歌单）、碟号 / 曲目号、发行日期、ISRC、UPC、版权、厂牌、分级、`PERFORMER`、`RELEASETIME`，封面为 MV 缩略图；媒体类型写为音乐视频（`stik` 6）
- ✨ MV 页自己的下载也写入同样的标签与缩略图

### 变更
- MV 下载不再按时间交错：先下载视频轨、再下载音频轨，defrag 与参考实现的 `mv.Mux` 相同，每个 trun 一个 chunk、各轨道依次写入（`defrag::Options::mv` 只换 ftyp）
- MV 下载同时预取 4 个分段（解密与写入仍按顺序），不再逐段等待
- 打包为 ZIP 的 MV 在 defrag 写出时计算 CRC-32，不必再读一遍文件

## v0.4.1 (2026-10-12)

### 变更
- 专辑、歌单、艺人与资料库歌单页的头部只保留随机播放、播放与「更多」三个按钮：下载、喜爱、添加到资料库、编辑歌单、艺人简介等收进「更多」菜单
- 「更多」菜单改用官网 amp-contextual-menu 的样式：毛玻璃底、文字在左图标在右；手机上 270px 宽、居中贴底并加遮罩

### 修复
- 🐛 手机上专辑页、歌单页的随机播放按钮与下载按钮重叠

## v0.4.0 (2026-10-12)

### 新功能
- ✨ 设置中心（`/settings`，侧边栏与手机菜单「排行榜」下方）：通用设置与下载设置（音质、性能、保存方式、文件名模板、标签、封面、歌词），保存在浏览器中
- ✨ 专辑与歌单批量下载：专辑页、歌单页的下载按钮可选择音质与曲目；各处「更多」菜单中的歌曲、专辑与歌单也可下载
  - 写入完整的 iTunes 标签、封面与歌词（LRC，可逐字、附带翻译 / 发音），可另存 `cover.jpg` 与 `.lrc` / `.ttml`
  - 保存为 ZIP（含 ZIP64）、写入本地文件夹（File System Access API，可跳过已存在的文件）或逐个文件；歌单可附带 `.m3u8`
- ✨ 下载中心：与播放条一样常驻底部，显示总进度与速度，展开后可查看每首歌的进度，取消、重试、再次保存与移除

### 变更
- 歌曲页的「下载解密文件」改由下载管理器进行，同样写入标签、封面与歌词，进度也显示在下载中心
- `media.wasm` 的 defrag 可以在生成 `moov` 时写入 ilst 标签（`media_defrag` 增加 tags 参数），并在写出时计算 CRC-32

## v0.3.2 (2026-10-10)

### 新功能
- ✨ 可以部署到 serverless 平台（Vercel 或 Cloudflare Workers），不需要运行二进制，README 里有一键部署按钮
  - 静态资源由平台托管，后端只有一个函数（`serverless/core.mjs`）：amp-api 目录代理与 MV master 获取；amp-api 响应由平台缓存
  - 默认由浏览器直连你自己的 wrapper-lite（本地模式）；设置环境变量 `AM_HOOK_WRAPPER_URL`（可另设 `AM_HOOK_WRAPPER_AUTH`）后由函数转发，此时没有限速与限并发，请用平台的访问控制限制访问
  - `node scripts/build-static.mjs` 按 `src/assets.rs` 的资源表生成 `dist/`，构建只需要 Node

### 变更
- 新增 `/assets/host.js`，告诉页面服务端能否转发 wrapper-lite；不能时「wrapper-lite」设置里只有「本地」。二进制的行为不变

## v0.3.1 (2026-10-09)

### 变更
- 代码质量整理，无功能变化：`cargo clippy --workspace --all-targets -- -D warnings` 零警告，并加入 CI
  - 内嵌前端资源改由 `src/assets.rs` 的一张表统一注册路由；未知的 `/assets/views|lyrics|mv/*` 现在返回纯文本 404，MV 的 JS / CSS 响应带 `charset=utf-8`
  - `src/m3u8.rs` 改名为 `src/links.rs`（实际只做链接与页面路径判定），`links.rs` 与请求日志共用同一份路径正则片段
  - temari 的 FFI 导出函数标为 `unsafe extern "C"` 并补充 `# Safety` 文档（C ABI 不变）

### 修复
- 🐛 temari 解析 JSON 时，`\u` 转义后紧跟多字节字符会 panic（FFI 中表现为返回 NULL），现在按无效转义忽略

## v0.3.0 (2026-10-09)

### 新功能
- ✨ 网页可以改用自己本地的 wrapper-lite：导航底部的「wrapper-lite」设置切换为「本地」后，wrapper-lite 请求由浏览器直接发出
  - 可设置地址、每秒请求数上限、同时请求数上限与 `Authorization`，保存在浏览器中
  - 地址可以带用户信息（如 `https://<token>@host`），与 `--wrapper-url` 相同，转为 `Authorization: Basic …` 发送
  - wrapper-lite 需允许跨源请求，或在浏览器中安装解除跨域限制的插件
  - MV 的 master 播放列表仍由服务端以 `User-Agent: AM` 获取（新接口 `/parse/mv-master`），避免拿不到 4K

### 变更
- 歌曲 master m3u8 改由浏览器获取并解析，`/parse/song/<adamId>` 只返回 master 地址（`{"code":0,"data":{"masterUrl":…}}`），不再返回 `variants`

## v0.2.7 (2026-10-09)

### 移除
- 🗑️ 移除 `--hook` 服务端解密代理，解密只在浏览器中进行
  - 同时移除 `--hook`、`--cache-ttl`、`--lru-cache-mb`、`--prefetch`、`--template-timeout` 参数，启动脚本中仍带有这些参数时需要删除
  - 歌曲页不再提供外部播放器、复制地址与通过服务器下载；内置播放器不再使用原生 HLS / 直连播放

## v0.2.6 (2026-10-07)

### 修复
- 🐛 手机上轻点歌词界面后，上下歌词行的模糊效果不再恢复
- 🐛 经典歌词背景的渐变出现明显色带

## v0.2.5 (2026-10-07)

### 新功能
- ✨ 歌词选项菜单可以切换歌词界面的背景：AMLL 流动背景（默认），或引入 AMLL 前的经典背景（仿 Apple Music 网页版，由多份旋转的封面经扭曲、模糊生成）
  - 选择保存在浏览器中；浏览器不支持 WebGL 时自动使用经典背景
  - 手机竖屏上经典背景的流动速度略为加快，与桌面观感接近

## v0.2.4 (2026-10-07)

### 新功能
- ✨ 手机上的歌词界面在播放时自动隐藏底部的播放控件与歌词翻译按钮，歌词随之铺满到屏幕底部
  - 3 秒没有触摸或手指上滑时隐藏，下滑、轻点屏幕或暂停时显示
  - 控件隐藏时轻点歌词行只显示控件，再点一下才跳转到该行

### 修复
- 🐛 手机上歌词的左边缘与顶部封面没有对齐

## v0.2.3 (2026-10-06)

### 修复
- 🐛 ALAC 转 FLAC 播放 24bit/96kHz 等高码率歌曲时，进度条在 22 秒左右卡住，需拖动进度才能继续
  - 按实测码率缩小缓冲窗口，并在追加前主动移除已播放部分，避免浏览器因配额删掉尚未播放的音频
  - 播放位置没有缓冲而停住时自动从当前位置重新缓冲

## v0.2.2 (2026-10-06)

### 新功能
- ✨ 歌词界面的「歌词翻译」按钮扩展为歌词选项菜单
  - 调整歌词字号（70%–150%）与字重（细体到特粗）
  - 歌词来源可在 Apple Music 与 [AMLL 歌词库](https://amll.dev/reference/http-api/overview)之间切换：按 Apple Music 歌曲 ID 查询，未收录时仍用 Apple Music 歌词；只有选择它时才会请求
  - 下载当前显示的 TTML 歌词
  - 字号、字重与歌词来源保存在浏览器中
- ✨ 支持 AMLL 歌词库的 TTML 写法（行内翻译与音译、和声翻译），并显示歌词制作者

### 修复
- 🐛 「喜爱的歌曲」页面点击歌曲时播放的不是所点的那一首

## v0.2.1 (2026-10-06)

### 修复
- 🐛 版本号按数字比较，修复 v0.10.0 及以后版本会被误判为旧版本的问题
- 🐛 更新检查改为后台进行并设置超时，GitHub 不可达时不再拖慢服务启动
- 🐛 GitHub API 被限流等非 2xx 响应时给出明确的 HTTP 错误
- 🐛 不支持的平台使用 `--auto-update` 时报错，不再导致程序崩溃
- 🐛 Linux/macOS 上替换可执行文件改为原子操作，任一步失败时当前文件保持不变
- 🐛 Windows 手动更新提示使用实际的 exe 文件名

### 其他
- CI 运行整个 workspace 的测试；需要真实 CDN / wrapper-lite 的端到端测试默认忽略
- GitHub Actions 升级到新版本（Node.js 24）

## v0.2.0 (2026-10-05)

### 新功能
- ✨ 添加了自动更新功能
  - 使用 `--check-update` 在启动时检查是否有新版本
  - 使用 `--auto-update` 自动下载并安装最新版本
- 🚀 添加了 GitHub Actions 自动编译工作流
  - 推送 tag 自动编译多平台二进制文件
  - 支持 Windows (x86_64)、Linux (x86_64)、macOS (x86_64 和 aarch64)

### 使用方法

#### 检查更新
```sh
am-hook --check-update --listen 0.0.0.0:8888 --wrapper-url http://127.0.0.1:12340
```

#### 自动更新
```sh
am-hook --auto-update --listen 0.0.0.0:8888 --wrapper-url http://127.0.0.1:12340
```

### 发布新版本

1. 更新 `Cargo.toml` 中的版本号
2. 创建并推送 tag：
```sh
git tag v0.2.0
git push origin v0.2.0
```
3. GitHub Actions 会自动编译并创建 Release

### 注意事项

- Windows 系统由于无法替换正在运行的可执行文件，自动更新会下载新版本到 `am-hook-new.exe`，需要手动重启完成更新
- Linux 和 macOS 系统会自动替换可执行文件，并将旧版本备份为 `am-hook-backup`
