# Vendored `alac` decoder

Vendored from [`alac` 0.5.0](https://github.com/ebarnard/alac.rs) (MIT / Apache-2.0,
last published in 2018; see `LICENSE-MIT` and `LICENSE-APACHE`), keeping only the
zero-dependency packet decoder (`lib.rs`, `bitcursor.rs`, `dec.rs`) used by
`crates/am-flac-wasm` (`web/flac/flac.wasm`).

## Patches vs upstream 0.5.0

1. **Rice history clamping after a zero run (`src/dec.rs`, `rice_decompress`)**:
   test the coded Rice symbol *before* adding `sign_modifier` (`coded > 0xffff`),
   instead of the restored value `coded + sign_modifier > 0xffff`. Upstream copied
   FFmpeg's `libavcodec/alac.c` bug (FFmpeg [#25727](https://code.ffmpeg.org/FFmpeg/FFmpeg/issues/25727) /
   PR [#25791](https://code.ffmpeg.org/FFmpeg/FFmpeg/pulls/25791)), which diverges from
   Apple's reference codec (`macosforge/alac` `codec/ag_enc.c:320-324` and
   `codec/ag_dec.c:325-329`) whenever a coded residual of `0xffff` immediately follows
   a zero run (e.g. cn song `6787837311`, packets 3100–3101).
2. **Max zero-run modifier (`src/dec.rs`, `rice_decompress`)**:
   set `sign_modifier = 1` only when `zero_block_len < 0xffff`, matching
   `macosforge/alac` `codec/ag_dec.c:349-350` (`if (n >= 65535) zmode = 0;`).
3. **LPC order 0 / 31 handling (`src/dec.rs`, `decode_audio_element` / `lpc_predict`)**:
   skip prediction when `lpc_order == 0` and dispatch `lpc_order == 31` to
   `lpc_predict_order_31` instead of panicking, matching `macosforge/alac`
   `codec/dp_dec.c:67-95`.
