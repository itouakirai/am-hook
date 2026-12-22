// 渲染器的部分状态是定长数组，构造时会经过栈；wasm 默认 1 MB 的栈不够宽裕（同 crates/joc-wasm）。
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg=-zstack-size=4194304");
    }
}
