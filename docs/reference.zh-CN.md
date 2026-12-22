# 参考

中文 | [English](reference.md)

## 命令行参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| `-l, --listen <ADDR>` | `0.0.0.0:8888` | 监听地址 |
| `-p, --port <PORT>` | 可选 | 设置时覆盖 `--listen` 中的端口 |
| `-w, --wrapper-url <URL>` | `http://127.0.0.1:12340` | wrapper-lite 密钥服务地址 |
| `--wrapper-rate <N>` | `24` | 每秒发往 wrapper-lite 的最大请求数（任意 1 秒内，超出的请求按顺序排队）。0 不限 |
| `--wrapper-concurrency <N>` | `24` | 同时进行的 wrapper-lite 请求上限。0 不限。wrapper-lite 运行在 QEMU 中、负载高时请求超时的话可调低（如 `8`） |
| `--wrapper-auth <VALUE>` | 不发送 | wrapper-lite 请求的 `Authorization` 头。只填 token 时自动加 `Bearer ` 前缀；已带认证方案（`Bearer …`、`Basic …`）则原样发送。也可用环境变量 `AM_HOOK_WRAPPER_AUTH` 设置（不会出现在进程列表中）。以上三项只作用于服务端转发；页面切换为本地 wrapper-lite 时在页面中另行设置 |
| `--client-rate <N>` | `0` | 每个客户端 IP 任意 60 秒内转发 wrapper-lite 的请求上限（不含 `/status`：它由所有客户端共用，每 10 秒最多请求一次 wrapper-lite），免得单个访客用光共用的 wrapper-lite；超出时返回 HTTP 429 与 `Retry-After`。播放一首歌约 3 个请求（master、key、歌词）。0 不限 |
| `--client-concurrency <N>` | `0` | 每个客户端 IP 同时转发 wrapper-lite 的请求上限（不含 `/status`）；超出的请求排队等待而不是失败，免得单个访客突发时占满 `--wrapper-concurrency` 的名额、堵住其他用户。播放一首歌同时需要 3 个（master、key、歌词）。0 不限 |
| `--amp-proxy <URL>` | 直连 | `/amp` 与 `/station` 发往 Apple 的请求（以及抓取 developer token）都经此代理：`http://`、`https://`、`socks5://` 或 `socks5h://`（由代理解析域名），可带 `user:pass@`。Apple 按 IP 限流，用它把这些请求换到另一个 IP。也可用环境变量 `AM_HOOK_AMP_PROXY` |
| `--amp-only` | 关闭 | 只提供 amp-api 代理（`/amp/*`、`/station/*`、`/amp/health`）：不提供页面与静态资源、不转发 wrapper-lite，其他路径 404。用作 [amp 代理集群](deployment.zh-CN.md#amp-代理集群)的节点；不加载、不压缩前端资源，内存约为一半 |
| `--amp-client-rate <N>` | `0` | 每个客户端 IP 任意 60 秒内经 amp-api 代理的请求上限（`/amp/*` 与除 `/station/token` 外的 `/station/*`，缓存命中也计入）；超出时返回 HTTP 429 与 `Retry-After`。Apple 按本服务器的 IP 整体限流，不限的话一个访客刷爆会让所有人都拿到 429。0 不限 |
| `--amp-client-concurrency <N>` | `0` | 每个客户端 IP 同时经 amp-api 代理的请求上限；超出的排队等待。0 不限 |
| `--client-ip-header <NAME>` | TCP 对端地址 | 存放客户端 IP 的请求头，由前面的反向代理设置（如 `X-Real-IP`、`CF-Connecting-IP`；是列表时取第一个）。在反向代理后面时需要设置，否则所有请求的对端都是代理。只有所有请求都经过该代理时才能设置，否则客户端可以伪造 |
| `--local-wrapper-only` | 关闭 | 不转发 wrapper-lite 请求：页面只有本地模式（与 serverless 部署没有设置 `AM_HOOK_WRAPPER_URL` 时相同），转发接口一律返回 501。`--wrapper-url`、`--wrapper-rate`、`--wrapper-concurrency` 改为页面的默认值（只作用于没有保存过设置的访客）；不使用 `--wrapper-auth`，也不会把它交给页面 |
| `--wrapper-hint <TEXT>` | 无 | 显示在本地 wrapper-lite 设置上方的提示，如去哪里申请公共 wrapper-lite 的 token，其中的网址显示为链接。也可用环境变量 `AM_HOOK_WRAPPER_HINT` 设置 |
| `--amp-keepalive <SECONDS>` | `30` | amp-api 连接保活：空闲达到该时长时发送一个轻量请求（0 关闭）。无论是否开启，启动时都会先获取 token 并建立连接 |
| `--amp-cache-mb <MB>` | `32` | amp-api 响应缓存（目录 5 分钟、地区表 24 小时；0 关闭）。相同的并发请求始终只请求一次上游。Apple 返回 HTTP 429 时，对该主机暂停转发一段冷却时间（amp-api 的 429 不带 `Retry-After`：1 分钟，之后每次 429 翻倍，上限 30 分钟，另加 0–25% 抖动），期间由代理自己返回带 `Retry-After` 的 429，已缓存的响应照常返回。amp-api 拒绝 token（401/403）时，只有 token 抓到超过 30 秒才重新抓取 |
| `--check-update` | 关闭 | 启动时检查 GitHub Releases 上是否有新版本，并写入日志 |
| `--auto-update` | 关闭 | 同 `--check-update`，并下载当前平台的新版二进制替换当前文件（旧文件保留为备份），之后需重启 am-hook。Windows 无法替换正在运行的 exe，日志会列出手动替换的步骤。没有预编译文件的平台（如 macOS）只提示有新版本，需自行编译 |

## 请求日志

每个请求在响应后输出一行：`状态码 方法 分类 要点 · 备注 · 耗时 · 来源`，例如

```text
200 GET  search    US "lover" · 723 ms · 203.0.113.7
403 GET  station   storefront · Invalid authentication · 485 ms · 203.0.113.7 user afc0b7
204 POST station   token · set user afc0b7 · 0.1 ms · 2001:db8::5
```

- 来源是客户端 IP（与限流相同：`--client-ip-header` 指定的请求头，否则为 TCP 对端地址；本机回环地址省略）。
  带 media-user-token 的请求另有 `user <标签>`：token 的 6 位短哈希，同一 token 始终相同，用来区分不同用户；不记录 token 本身或其片段。
  `POST /station/token` 的备注写明设置的是哪个标签，可据此把之后的请求对应到这次设置。
- 5xx 与 404 以外的 4xx 为 WARN；静态资源、`/status`、输入联想与 `/amp/health` 只在 `RUST_LOG=am_hook=debug` 时输出。
- 每小时一行汇总（该小时没有请求时不输出）：请求数与各分类数量、客户端与用户数、错误数（其中 429 的数量）与最慢的请求。
- Apple 返回 429 进入冷却时输出 WARN，冷却结束后上游恢复正常时输出一行 INFO。

## 服务端接口

页面地址（见[页面一览](guide.zh-CN.md#页面一览)）都返回单页应用 `app.html`。API 接口如下：

| 接口 | 说明 |
|---|---|
| `GET /status` | wrapper-lite 状态与可用地区（所有客户端共用同一结果 10 秒） |
| `GET /parse/song/<adamId>` | 通过 wrapper-lite `/m3u8` 获取歌曲 master m3u8 的地址（`{"code":0,"data":{"masterUrl":…}}`），master 由浏览器获取并解析 |
| `GET /key?adamId=<adamId>&uri=<skd-uri>` | 获取歌曲轨道解密密钥并转为紧凑 AES-128-CBC JSON（`{"arch":"aes128cbc","key":"…","iv":"…"}`），兼容紧凑密钥与传统 wrapper-lite x86_64 白盒模板 |
| `GET /lyrics/<adamId>?language=<语言>` | 通过 wrapper-lite `/lyrics` 获取 TTML 歌词，原样返回 XML；没有歌词时返回 404。`language` 可选，为歌曲所在地区的曲库语言（选定的语言，否则为地区默认语言，如 `zh-Hans-CN`） |
| `GET /parse/mv/<adamId>` | MV master 播放列表文本与最终 CDN 地址 |
| `GET /parse/mv-master?url=<master 地址>` | 同上，master 地址由页面从本地 wrapper-lite 取得；只接受 `apple.com` 的 HTTPS 地址 |
| `GET /amp/v1/catalog/<path>?<query>` | 代理 Apple Music 目录接口（`amp-api-edge.music.apple.com/v1/catalog/...`，首页搜索使用），自动附带 music.apple.com 网页版 developer token，查询参数原样转发。使用启动时预热的专用 HTTP/2 连接，缓存成功响应，合并相同的并发请求，并通过 `Server-Timing` 标明缓存命中（`cache;desc=hit/miss/shared`）与上游耗时 |
| `GET /amp/v1/editorial/<path>?<query>` | 代理编辑内容接口（`amp-api-edge.music.apple.com/v1/editorial/...`：groupings、rooms、multirooms，新发现与编辑页使用），方式与 `/amp/v1/catalog` 相同，共用连接与缓存 |
| `GET /amp/v1/recommendations/<cc>?<query>` | 代理地区级推荐接口（`amp-api-edge.music.apple.com/v1/recommendations/<cc>`），首页「类别浏览」使用（`name=search-landing`，与 music.apple.com/{cc}/search 相同）；只带 developer token，与 `/amp/v1/catalog` 一样缓存。只转发地区根路径（`<cc>` 须为两位小写字母） |
| `GET /amp/v1/storefronts` | amp-api 全部地区信息（查询参数原样转发，以便跟随分页 `next`）；页面只拉取一次并保存在 localStorage（超过 30 天后在后台刷新），用于主地区列表与曲库语言的可选项（各地区的 `supportedLanguageTags`）（地区不支持的 `l` 会被静默回退到默认语言，如 `cn` 只支持 `zh-Hans-CN` / `en-GB`） |
| `GET /mv/webplayback/<adamId>`、`POST /mv/license` | 转发到 wrapper-lite `/webplayback` 与 `/license`：MV（PlayReady，`drm-type: pr`）与没有 master m3u8 的歌曲（AAC-LC 的 media m3u8，Widevine，不带 `drm-type`） |
| `POST /station/next-tracks/ra.<id>`、`GET /station/assets?<playParams>`、`GET /station/catalog/<path>`、`GET /station/recent`、`GET /station/storefront` | 电台接口：带上用户的 media-user-token（取自 `POST /station/token` 设置的 HttpOnly cookie；脚本直接调用时也可用 `X-Media-User-Token` 请求头）与 developer token 请求 `amp-api.music.apple.com`（`/v1/me/stations/next-tracks`、`/v1/play/assets`、`/v1/catalog`、`/v1/me/recent/radio-stations`、`/v1/me/storefront`），原样返回、不缓存；没有 token 时返回 401 |
| `GET /station/recommendations?<query>`、`GET /station/recommendations/<id>/see-all?<query>` | 为你推荐：`amp-api.music.apple.com/v1/me/recommendations` 与 `/v1/me/recommendations/<id>/view/see-all`，token 与规则同电台接口（查询参数原样转发，Apple 要求带 `timezone` 与 `platform`） |
| `POST /station/token`、`DELETE /station/token` | `{ token }`：把 media-user-token 存进 HttpOnly、`SameSite=Strict` 的 cookie（HTTPS 下为带 `Secure` 的 `__Host-am-mut`，HTTP 下为 `am-mut`），保存 180 天；`DELETE` 清除。跨站请求（`Sec-Fetch-Site` 不是 `same-origin`）返回 403。服务端不保存 |
| `GET /amp/health` | 负载均衡的健康检查：developer token 已就绪且目录主机不在 429 冷却中时 200，否则 503（冷却中带 `Retry-After`）。响应体 `{ok, token, cooldown, proxy}`（`cooldown` 为秒）。只读本地状态，不请求 Apple；不计入 `--amp-client-rate` |
| `POST /station/license` | `{ url, body, renewal }`：把 `body` 连同两个 token POST 给电台的 license 服务器（`url` 须为 Apple 的 HTTPS 地址，且是 MusicKit 认识的 license 路径），原样返回响应 |
| `/assets/...` | 内嵌在二进制中的前端路由、页面视图（`/assets/views/`）、脚本、样式与按需加载的 WASM。页面通过 `/assets/h/` 下带内容哈希的地址加载（`immutable` 长期缓存），原地址以 `no-cache` + ETag 提供。文本与 WASM 按 `Accept-Encoding` 以 brotli 或 gzip 压缩提供（启动后在后台压缩一次）。`/assets/host.js` 告诉页面服务端能否转发 wrapper-lite（serverless 部署由函数生成） |

所有响应（页面外壳、静态资源与接口）都带同一组安全响应头（`src/security.rs`；serverless 部署为 `serverless/core.mjs`、`vercel.json` 与 Cloudflare 的 `_headers`）：`Content-Security-Policy: script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`（脚本、Worker 与 WASM 只能来自本站；图片、媒体、字体与网络请求不限）、`X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: strict-origin-when-cross-origin` 与 `Cross-Origin-Opener-Policy: same-origin-allow-popups`。
