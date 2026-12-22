# Development

[中文](development.zh-CN.md) | English

See [architecture.md](architecture.md) for how the pieces fit together and where each part of the code lives.

## Building

```sh
cargo build --release
```

The binary is written to `target/release/am-hook` (`am-hook.exe` on Windows). All browser assets, including the prebuilt WASM modules, are committed under `web/` and embedded into the binary, so a normal build needs only Rust. Rebuild the generated assets only after changing their sources:

| Asset (under `web/`) | Source | Rebuild |
|---|---|---|
| `decrypt/hook.wasm`, `flac/flac.wasm`, `media/media.wasm`, `joc/joc.wasm`, `spatial/spatial.wasm` | `crates/am-wasm`, `crates/am-flac-wasm`, `crates/am-media-wasm`, `crates/joc-wasm`, `crates/spatial-wasm` (and the crates they use) | `node scripts/build-wasm.mjs`, see [Rebuilding the wasm](#rebuilding-the-wasm). `hook.wasm`, `media.wasm`, `joc.wasm` and `spatial.wasm` use the `wasm` profile in `Cargo.toml` (size-optimized; AES, joc-core and the spatial renderer stay at `opt-level` 3 because they are hot paths) |
| `mv/cea608.mjs` | `vendor/cea608` | `node scripts/build-cea608.cjs <path-to-typescript-package>` |
| `lyrics/amll-core.mjs`, `lyrics/amll.css` | `@applemusic-like-lyrics/core`, see [vendor/amll](../vendor/amll/README.md) | `node scripts/build-amll.cjs <node_modules>` |
| `joc/rosella/*.personalized_headphone` | Studio2F default + 20 SADIE II subjects converted to Rosella | Committed directly, see [joc/NOTICE.md](../web/joc/NOTICE.md) |
| `joc/apple/*.appleir`, `spatial/scotty.bin` | Apple Spatial `.ir` / `.aupreset` assets and the Scotty steering tables | `node scripts/pack-apple-ir.mjs <assets-dir>` |

The serverless build (`node scripts/build-static.mjs [dir] [--cloudflare]`) needs only Node and writes `dist/` from the same asset table.

### Rebuilding the wasm

```sh
rustup toolchain install 1.97.1 --profile minimal --target wasm32-unknown-unknown   # once
node scripts/build-wasm.mjs            # rebuild everything, or name modules, e.g. joc spatial
node scripts/build-wasm.mjs --check    # compare only, write nothing
```

Node is needed too (`npx` downloads a pinned `wasm-opt`). The same source gives byte-identical files in any directory: this is verified on Windows and Linux, and CI compares them with `--check` on Linux for every push (macOS is untested but should match by design), so you can build the files yourself to verify the ones in the repository. The script pins its Rust and binaryen versions independently of the toolchain you normally build with. After changing either of them, a relevant dependency in `Cargo.lock` or the sources under `crates/`, rebuild and commit the result together.

### Adding a front-end file

1. Put it under `web/<area>/` (see the [layout](architecture.md#source-layout)). Its URL is `/assets/<area>/<file>`: the path under `web/` and the URL are always the same.
2. Add one line `asset!("<area>/<file>")` to `ASSETS` in `src/assets.rs`. The `Content-Type` follows the extension, and the binary and `scripts/build-static.mjs` both read this table.
3. Reference it with a relative import (`'../mv/hls.mjs'`) or its absolute URL (`'/assets/mv/hls.mjs'`) as a plain string literal, never a template or concatenation: references are rewritten to content-hashed URLs at startup, and only literals can be found.

`cargo test` fails when a file under `web/` is not registered, when a relative import points at no asset, or when a reference is left unhashed.

## Testing

| Suite | Command | Needs | CI |
|---|---|---|---|
| Rust | `cargo test --workspace` | nothing | yes |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | nothing | yes (newer stable than you may have locally) |
| Node unit | `node tests/run.mjs unit` | Node | yes |
| Browser UI | `node tests/run.mjs ui [filter]` | Playwright + installed Chrome | no |
| Live | `node tests/run.mjs live [filter]` | a running am-hook, wrapper-lite, access to Apple | no |
| Rust live | `cargo test --test e2e_test -- --ignored` | wrapper-lite (`AM_HOOK_WRAPPER`, default `http://127.0.0.1:12340`) | no |

`tests/run.mjs` passes the Playwright package to each browser script: `$PLAYWRIGHT`, else `target/pw/node_modules/playwright-core` when present, else `playwright` from `node_modules`. Live scripts read the server from `AM_HOOK_URL` (default `http://127.0.0.1:8888`). A filter keeps the files whose name contains it, e.g. `node tests/run.mjs ui library`. Every script can also be run directly: `node tests/ui/library_ui.cjs <playwright>`.

Rust unit tests cover the browser media core (PlayReady and Widevine license decryption, CENC/CBCS including the length-preserving in-place path, caption repair, defragmentation), FairPlay white-box key extraction and AES-128-CBC sample decryption, URL parsing, m3u8 parsing, MP4 box patching, the asset table, cache deduplication and the MV endpoints. `crates/joc-core` checks the JOC renderer bit-exactly against am-hook-joc's reference digests on a fixture of real Atmos metadata (Speaker 2.0, binaural, reset, every HRTF field). Offline integration tests also check that Apple CDN URLs are not proxied.

<details>
<summary><b>tests/unit: offline, Node only</b></summary>

| File | Covers |
|---|---|
| `serverless.mjs` | The serverless backend (Vercel and Cloudflare entries) and the `dist/` layout |
| `alac_check.mjs` | ALAC check: escape-frame end verdicts (including the cases from issue #136), moof / init parsing, the prefetch key in multi-DRM playlists, bandwidth verdicts |
| `joc_wasm.mjs`, `apple_spatial.mjs` | `web/joc/joc.wasm` against the same reference digests as `crates/joc-core`, all 20 HRTF fields, Rosella, and Apple Spatial (`General / Movie` packs, pose, layers, scene, reset, real-time factor) |
| `spatial_stereo.mjs`, `player_spatial.cjs` | Spatialize Stereo: AAC encoder delay, fragments rendered out of order, track changes, bad input and real-time factor; when the player uses it, appending while rendering, the shared worker and cancelling |
| `automix.cjs` | AutoMix planning from Apple's audio analysis: loudness curves, beats and vocals → overlap, gain and rate |
| `agent_duet.mjs` | Duet sides of TTML lyrics (`duetSides`, matching AMLL line by line) |
| `download_core.mjs` | ZIP / ZIP64, iTunes tags, file name templates, album name suffix, quality choice |
| `motion_art.mjs` | Motion artwork HLS playlist parsing, codec / resolution selection, size estimation and artwork URL template recovery |
| `throttle.mjs` | Backing off on wrapper-lite rate limiting (429) in `wrapper.js` and the real download scheduler |
| `player_*.cjs` | Player: artwork, buffering windows, playback mode selection, PCM retries |
| `mv_hls.cjs`, `mv_captions.cjs` | MV playlists (links, variants, key rotation, byte ranges) and CEA-608 captions |
| `galaxy_buds.mjs` | Galaxy Buds head tracking: packet framing and CRC, split and corrupt packets, quaternion → yaw / pitch / roll, recentering, one Bluetooth service per model |

</details>

<details>
<summary><b>tests/ui: offline, Playwright + Chrome with local fixtures</b></summary>

These serve `web/` through `tests/support/web.cjs` (the same `/assets/<path>` = `web/<path>` layout as the binary) and fake every backend and Apple response.

| File | Covers |
|---|---|
| `ui_layout.cjs` | Page layout across viewports and languages: forms, overflow, menus, focus, player clearance |
| `lyrics_ui.cjs` | Lyrics view: loading, line tracking, seeking, translation, language, layout |
| `mv_ui.cjs` | MV page: viewports, languages, themes, keyboard selection, audio recommendation, loading errors, post pages |
| `library_ui.cjs` | Library and playlists: add, playlists, reorder, persistence, export / import and file validation, favorites, folders and drag-and-drop, database upgrade |
| `station_ui.cjs` | Radio and station pages: nav position, live shelf and Your Stations, the first media-user-token prompt, next songs and refills, episode and live layouts, Settings |
| `head_trackers.cjs` | Spatial scene head tracking (no earbuds needed): model picker and requested service, errors, recenter, other head inputs paused while tracking, poses go straight to the player when the scene is closed or the tab is hidden, reopening keeps the connection |
| `wrapper_local.cjs` | Local wrapper-lite mode: panel validation, direct requests with `Authorization`, limits, song master parsing, MV master via am-hook, local-only hosts |

</details>

<details>
<summary><b>tests/live: a running am-hook, wrapper-lite and Apple access</b></summary>

| File | Covers |
|---|---|
| `mv_live.cjs`, `mv_captions_live.cjs` | MV playback, download and captions |
| `alac_recovery.cjs`, `alac_source_recovery.cjs` | ALAC end-tag repair |
| `alac_check_ui.cjs` | Album page ALAC check: the two damaged frames of Shadows In The Night from issue #136, packaging date, first-15-seconds analysis, copied report, no `/key` request (wrapper-lite not needed) |
| `region_check_ui.cjs` | Album region check: no request before Start, default scope vs "All regions", F.T.W's (all regions) full / partial (6/12, cn 3/12) / unavailable groups and region links, the missing-tracks hint and cached result on the cn page, Hendrix's regional releases (us / jp / de), the load-failure hint and search link for a withdrawn album (only F.T.W checks all regions: ~170 requests one at a time, about a minute; wrapper-lite not needed) |
| `stereo_spatial_live.cjs` | Spatialize Stereo: ALAC and AAC-LC (FairPlay, Widevine) playback, seeking back and forth, preset switch, gapless seam, crossfade, turning it off |
| `aac_lc_live.cjs` | A song without a master: AAC-LC variant, Widevine license, playback and seeking in server and local modes, download to `target/` |
| `search_ui.cjs`, `album_ui.cjs`, `playlist_ui.cjs`, `artist_ui.cjs`, `browse_ui.cjs` | Search, album, playlist, artist and browse pages (need access to music.apple.com) |
| `app_ui.cjs` | Single-page app: playback across navigation, queue, Back / Forward, lyrics |
| `download_ui.cjs` | Batch downloads: settings, album ZIP tags / cover / lyrics, folder mode, playlists and .m3u8, music videos, cancel / retry; needs wrapper-lite with the cn region |
| `artwork_live.cjs` | Cover right-click / long-press menu and motion artwork downloads: still cover save, motion artwork variants as progressive MP4s, Shift+right-click native menu, touch long-press sheet, square / tall animated artwork inside album ZIPs (needs `ffprobe` and a cn-region wrapper-lite) |
| `csp_live.cjs` | The only live test that keeps the page's CSP in force (the others run with `bypassCSP` through `tests/support/playwright-bypass-csp.cjs`, because Playwright's `waitForFunction` evaluates strings): no violations on the main pages, the lyrics view, ALAC and E-AC-3 playback (Workers + WASM); security headers and compression; the manifest; the media-user-token cookie round trip |
| `for_you_live.cjs` | For You: needs a media-user-token (third argument, `AM_HOOK_MEDIA_USER_TOKEN`, `target/test-media-user-token.txt` or `target/my-media-user-token.txt`); the brick first in Browse Categories, the prompt and dialog without a token, the HttpOnly cookie, poster and cover shelves with local links, See All and Back, a pasted listen-now link, the phone layout, clearing the token |
| `radio_live.cjs` | Stations: needs a media-user-token from its third argument, `AM_HOOK_MEDIA_USER_TOKEN`, `target/my-media-user-token.txt` or `target/test-media-user-token.txt`; genre and personal stations, Widevine license / playback / seeking / M4A download of an episode, and live radio simulated over its segments |

</details>

## Releasing

See [release.zh-CN.md](release.zh-CN.md) (Chinese).
