//! rustc 的包装程序（RUSTC_WRAPPER），由 scripts/build-wasm.mjs 编译和使用。
//!
//! cargo 传给 rustc 的 `-C metadata` 掺进了编译所在的系统（`rustc -vV` 的 host），它决定符号的哈希，
//! 进而决定函数与数据的排列顺序：同一份源码在 Windows 与 Linux 上编出的 wasm 因此相差几个字节。
//! 编译 wasm 目标时把它换成只由包名、版本、crate 与 features 决定的值；编译宿主程序（build.rs、过程宏）时原样转交。

use std::env;
use std::process::{exit, Command};

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let rustc = args.remove(0);
    if args.iter().any(|arg| arg.starts_with('@')) {
        eprintln!("stable-metadata: argument files are not supported");
        exit(1);
    }
    let after = |flag: &str| args.iter().position(|arg| arg == flag).and_then(|i| args.get(i + 1)).cloned();
    if after("--target").is_some_and(|target| target.starts_with("wasm32")) {
        let mut parts: Vec<String> = ["CARGO_PKG_NAME", "CARGO_PKG_VERSION"].iter().map(|key| env::var(key).unwrap_or_default()).collect();
        parts.extend(after("--crate-name"));
        let mut features: Vec<String> = args.iter().filter(|arg| arg.starts_with("feature=")).map(|arg| arg.replace('"', "")).collect();
        features.sort();
        parts.extend(features);
        let stable = format!("metadata={}", parts.join("/"));
        for arg in args.iter_mut().filter(|arg| arg.starts_with("metadata=")) {
            arg.clone_from(&stable);
        }
    }
    match Command::new(&rustc).args(&args).status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(err) => {
            eprintln!("stable-metadata: {rustc}: {err}");
            exit(1);
        }
    }
}
