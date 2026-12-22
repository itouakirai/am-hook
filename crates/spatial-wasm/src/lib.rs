//! 立体声空间音频的浏览器端 C ABI（`web/spatial/render-worker.js`）：
//! ALAC / AAC-LC 包 → 48 kHz → Scotty 5.1 上混 → Apple 耳机渲染 → FLAC 帧。MP4 解析与封装在 JavaScript 里。
//!
//! 缓冲区经 `spatial_alloc` 分配、`spatial_free` 释放；最近一次失败的原因见 `spatial_error_ptr` / `spatial_error_len`。

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;

pub mod engine;
pub mod resample;
pub mod source;

use engine::Engine;
use source::Source;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn fail<T>(message: String, value: T) -> T {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = message);
    value
}

#[no_mangle]
pub extern "C" fn spatial_error_ptr() -> *const u8 {
    LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn spatial_error_len() -> usize {
    LAST_ERROR.with(|slot| slot.borrow().len())
}

#[no_mangle]
pub extern "C" fn spatial_alloc(len: usize) -> *mut u8 {
    // SAFETY: 长度至少为 1，对齐为 1
    unsafe { alloc(Layout::from_size_align_unchecked(len.max(1), 1)) }
}

/// # Safety
/// `ptr` 必须来自同样 `len` 的 `spatial_alloc`。
#[no_mangle]
pub unsafe extern "C" fn spatial_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        dealloc(ptr, Layout::from_size_align_unchecked(len.max(1), 1));
    }
}

/// 建立引擎：`apple` 为 `.appleir` 包，`scotty` 为 `scotty.bin`，`preset` 0 = General、1 = Movie。失败返回空指针。
///
/// # Safety
/// 两个指针须分别指向相应长度的可读内存。
#[no_mangle]
pub unsafe extern "C" fn spatial_new(apple: *const u8, apple_len: usize, scotty: *const u8, scotty_len: usize, preset: u32) -> *mut Engine {
    let apple = std::slice::from_raw_parts(apple, apple_len);
    let scotty = std::slice::from_raw_parts(scotty, scotty_len);
    match Engine::new(apple, scotty, preset as usize) {
        Ok(engine) => Box::into_raw(Box::new(engine)),
        Err(error) => fail(error, std::ptr::null_mut()),
    }
}

/// # Safety
/// `engine` 必须来自 `spatial_new`，此后不能再使用。
#[no_mangle]
pub unsafe extern "C" fn spatial_delete(engine: *mut Engine) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// 打开一首歌，返回句柄（0 为失败）。`kind`：0 = ALAC（magic cookie），1 = AAC-LC（AudioSpecificConfig）；
/// `skip`：开头要裁掉的样本数（AAC 编码器的预热）；`previous`：无缝接续的上一首的句柄，没有为 0。
///
/// # Safety
/// `engine` 须有效，`config` 须指向 `len` 字节可读内存。
#[no_mangle]
pub unsafe extern "C" fn spatial_open(engine: *mut Engine, kind: u32, config: *const u8, len: usize, skip: u32, previous: u32) -> u32 {
    let config = std::slice::from_raw_parts(config, len);
    let source = if kind == 0 { Source::alac(config) } else { Source::aac(config) };
    match source {
        Ok(source) => (*engine).open(source, u64::from(skip), (previous != 0).then_some(previous)),
        Err(error) => fail(error, 0),
    }
}

/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_close(engine: *mut Engine, track: u32) {
    (*engine).close(track);
}

/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_rate(engine: *const Engine, track: u32) -> u32 {
    (*engine).rate(track).unwrap_or(0)
}

/// 开始一段（起点为源采样率的样本位置），返回输出起始位置（48 kHz），失败返回 -1。
///
/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_begin(engine: *mut Engine, track: u32, start: f64) -> f64 {
    match (*engine).begin(track, start as u64) {
        Ok(position) => position as f64,
        Err(error) => fail(error, -1.0),
    }
}

/// 渲染一个压缩包，返回包内的样本数，失败返回 -1（须重新 `spatial_begin`）。
///
/// # Safety
/// `engine` 须有效，`packet` 须指向 `len` 字节可读内存。
#[no_mangle]
pub unsafe extern "C" fn spatial_push(engine: *mut Engine, packet: *const u8, len: usize) -> i32 {
    match (*engine).push(std::slice::from_raw_parts(packet, len)) {
        Ok(samples) => samples as i32,
        Err(error) => fail(error, -1),
    }
}

/// 结束一段；`last` 非零表示曲目的最后一段。失败返回 -1。
///
/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_end(engine: *mut Engine, last: u32) -> i32 {
    match (*engine).end(last != 0) {
        Ok(()) => 0,
        Err(error) => fail(error, -1),
    }
}

/// 待取走的 FLAC 帧数；取完后调用 `spatial_clear`
///
/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_frames(engine: *const Engine) -> usize {
    (*engine).frames().len()
}

/// # Safety
/// `engine` 须有效，`index` 小于 `spatial_frames`；指针在下一次渲染或 `spatial_clear` 前有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_frame_ptr(engine: *const Engine, index: usize) -> *const u8 {
    (*engine).frames()[index].bytes.as_ptr()
}

/// # Safety
/// 同 `spatial_frame_ptr`。
#[no_mangle]
pub unsafe extern "C" fn spatial_frame_len(engine: *const Engine, index: usize) -> usize {
    (*engine).frames()[index].bytes.len()
}

/// # Safety
/// 同 `spatial_frame_ptr`。
#[no_mangle]
pub unsafe extern "C" fn spatial_frame_samples(engine: *const Engine, index: usize) -> usize {
    (*engine).frames()[index].samples
}

/// # Safety
/// `engine` 须有效。
#[no_mangle]
pub unsafe extern "C" fn spatial_clear(engine: *mut Engine) {
    (*engine).clear_frames();
}
