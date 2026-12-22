#!/usr/bin/env sh
# 兼容旧入口：实际步骤在 build-wasm.mjs（各系统通用，产物可逐字节复现）
exec node "$(dirname "$0")/build-wasm.mjs" "$@"
