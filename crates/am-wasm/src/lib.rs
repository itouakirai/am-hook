//! am-hook 浏览器端解密的 wasm 导出（C ABI），JS 调用方见 `web/decrypt/hook-worker.js`。
//!
//! 用法：`hook_alloc` 申请缓冲区 → 写入数据 → 调用处理函数（原地改写，长度不变）→ 读回 → `hook_free`。
//! 失败时返回值为 0 / null，错误信息通过 `hook_error_ptr` / `hook_error_len` 读取。

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;

use am_mp4::{decrypt_fragment_in_place, key_from_json, patch_init_in_place, prefetch_key, FairPlayKey};

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn set_error(msg: String) {
    LAST_ERROR.with(|e| *e.borrow_mut() = msg);
}

#[no_mangle]
pub extern "C" fn hook_error_ptr() -> *const u8 {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn hook_error_len() -> usize {
    LAST_ERROR.with(|e| e.borrow().len())
}

#[no_mangle]
pub extern "C" fn hook_alloc(len: usize) -> *mut u8 {
    // SAFETY: 尺寸至少为 1，对齐为 1
    unsafe { alloc(Layout::from_size_align_unchecked(len.max(1), 1)) }
}

/// # Safety
/// `ptr` / `len` 必须来自同一次 `hook_alloc`。
#[no_mangle]
pub unsafe extern "C" fn hook_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        dealloc(ptr, Layout::from_size_align_unchecked(len.max(1), 1));
    }
}

/// 内嵌的预取密钥（每条轨道开头的 fragment 使用），无需释放。
#[no_mangle]
pub extern "C" fn hook_prefetch_key() -> *const FairPlayKey {
    prefetch_key()
}

/// 解析 `/key` 返回的 `data` JSON（紧凑 `aes128cbc` 或 x86_64 白盒模板），返回密钥句柄，需用 `hook_key_free` 释放。
///
/// # Safety
/// `ptr` 必须指向 `len` 字节的可读内存。
#[no_mangle]
pub unsafe extern "C" fn hook_key_load(ptr: *const u8, len: usize) -> *mut FairPlayKey {
    let bytes = std::slice::from_raw_parts(ptr, len);
    let parsed = std::str::from_utf8(bytes)
        .map_err(|e| format!("key JSON is not UTF-8: {e}"))
        .and_then(key_from_json);
    match parsed {
        Ok(k) => Box::into_raw(Box::new(k)),
        Err(e) => {
            set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `key` 必须来自 `hook_key_load` 且未被释放过。
#[no_mangle]
pub unsafe extern "C" fn hook_key_free(key: *mut FairPlayKey) {
    if !key.is_null() {
        drop(Box::from_raw(key));
    }
}

/// 导出 FairPlay 密钥句柄对应的 16 字节 AES-128 密钥与 16 字节 IV（共 32 字节写入 `out`），成功返回 1，失败返回 0。
/// 支持 `hook_prefetch_key()` 与 `hook_key_load()` 返回的句柄。
///
/// # Safety
/// `key` 为有效密钥句柄，`out` 必须指向至少 32 字节的可写内存。
#[no_mangle]
pub unsafe extern "C" fn hook_key_bytes(key: *const FairPlayKey, out: *mut u8) -> u32 {
    if key.is_null() || out.is_null() {
        set_error("null key or output buffer".into());
        return 0;
    }
    let key = &*key;
    let dst = std::slice::from_raw_parts_mut(out, 32);
    dst[..16].copy_from_slice(key.key());
    dst[16..].copy_from_slice(key.iv());
    1
}

/// 原地改写 init segment（enca → 原始编码，sinf / pssh → free）。
///
/// # Safety
/// `ptr` 必须指向 `len` 字节的可写内存。
#[no_mangle]
pub unsafe extern "C" fn hook_patch_init(ptr: *mut u8, len: usize) {
    patch_init_in_place(std::slice::from_raw_parts_mut(ptr, len));
}

/// 原地解密一个 fragment (moof + mdat)，成功返回 1，失败返回 0。
///
/// # Safety
/// `key` 为有效密钥句柄，`ptr` 必须指向 `len` 字节的可写内存。
#[no_mangle]
pub unsafe extern "C" fn hook_decrypt_fragment(key: *const FairPlayKey, ptr: *mut u8, len: usize) -> u32 {
    if key.is_null() {
        set_error("null key".into());
        return 0;
    }
    match decrypt_fragment_in_place(std::slice::from_raw_parts_mut(ptr, len), &*key) {
        Ok(()) => 1,
        Err(e) => {
            set_error(e);
            0
        }
    }
}

/// 用 16 字节内容密钥原地解密 CENC/CBCS fragment（Widevine 的 AAC-LC 歌曲），长度不变：
/// 加密相关 box 改为等长 free。`init` 为未改写的原始 init segment（从中读取 tenc），成功返回 1。
///
/// # Safety
/// `init` 指向 `init_len` 字节、`key` 指向 16 字节的可读内存，`ptr` 指向 `len` 字节的可写内存，互不重叠。
#[no_mangle]
pub unsafe extern "C" fn hook_decrypt_cenc(init: *const u8, init_len: usize, key: *const u8, ptr: *mut u8, len: usize) -> u32 {
    let key: &[u8; 16] = &*(key as *const [u8; 16]);
    let result = am_media::cenc::init_info(std::slice::from_raw_parts(init, init_len))
        .and_then(|info| am_media::cenc::decrypt_fragment_in_place(std::slice::from_raw_parts_mut(ptr, len), &info, key));
    match result {
        Ok(()) => 1,
        Err(e) => {
            set_error(e.to_string());
            0
        }
    }
}

/// Repair an already decrypted fragment using its own track's init segment.
/// No instance-global codec state: worker pools can interleave different tracks.
/// # Safety
/// `ptr` points to `len` writable bytes and `init` to `init_len` readable bytes;
/// the two regions must not overlap.
#[no_mangle]
pub unsafe extern "C" fn hook_repair_alac(
    ptr: *mut u8,
    len: usize,
    init: *const u8,
    init_len: usize,
) -> u32 {
    if ptr.is_null() || init.is_null() {
        set_error("null ALAC repair input".into());
        return 0;
    }
    let Some(track) = am_mp4::alac_track(std::slice::from_raw_parts(init, init_len)) else {
        return 1;
    };
    match am_mp4::repair_alac_fragment(std::slice::from_raw_parts_mut(ptr, len), &track) {
        Ok(_) => 1,
        Err(e) => {
            set_error(e);
            0
        }
    }
}
