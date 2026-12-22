## 新功能 / New Features

- 

## 改进 / Improvements

- 

## 修复 / Bug Fixes

- 

## 说明 / Notes

### 下载 / Download

根据你的操作系统选择对应的文件：

- **Windows**: `am-hook-windows-x86_64.exe`
- **Linux**: `am-hook-linux-x86_64`
- **macOS**: 不提供预编译文件，请从源码编译 / no prebuilt binary, build from source: `cargo build --release`

### 自动更新 / Auto Update

如果你已经在使用 am-hook v0.2.0 或更高版本，可以使用自动更新：

```sh
am-hook --auto-update
```

### 使用方法 / Usage

```sh
# 基本用法 / Basic usage
am-hook --listen 0.0.0.0:8888 --wrapper-url http://127.0.0.1:12340
```

完整文档请查看 [README](https://github.com/itouakirai/am-hook#readme) / [中文 README](https://github.com/itouakirai/am-hook/blob/main/README.zh-CN.md)
