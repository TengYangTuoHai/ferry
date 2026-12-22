# 打包、签名与 CI

Ferry 使用 NSH 自带打包器：

```sh
nsh package --target macos -o dist/macos --name Ferry --id com.zh.ferry --app-version 0.1.0 --build 1
```

`scripts/package.sh` 封装了常用平台，并读取签名相关环境变量。

## 平台命令

| 目标 | 命令 | 说明 |
| --- | --- | --- |
| macOS | `scripts/package.sh macos` | 默认 ad hoc 签名；设置 `FERRY_MACOS_SIGN` 使用 Developer ID |
| iOS 模拟器 | `scripts/package.sh ios-simulator` | 已在本机 iPhone 18 Pro 模拟器构建、安装并启动验证 |
| iOS 设备 | `FERRY_IOS_SIGN=... FERRY_IOS_PROFILE=... scripts/package.sh ios` | 需要 Apple 开发者证书与 provisioning profile |
| Android | `FERRY_ANDROID_KEYSTORE=... scripts/package.sh android` | 需要 Android SDK / NDK 与 release keystore；当前 ghostty-vt-sys 无 `aarch64-linux-android` Zig 目标，Android 构建被阻塞 |
| Windows | `FERRY_WINDOWS_CERT=... scripts/package.sh windows` | 交叉编译需 `cargo-xwin`、`x86_64-pc-windows-msvc`、`llvm-ar`、NASM；`.pfx` 密码放 `NSH_WINDOWS_CERT_PASSWORD` |
| Linux | `scripts/package.sh linux` | GTK runner；可加 `--format deb/rpm/appimage` |
| Web | `scripts/package.sh web` | 静态站点 |

## 签名与公证

- macOS Developer ID：`FERRY_MACOS_SIGN="Developer ID Application: …"`
- 公证：用 `xcrun notarytool submit` 提交 NSH 生成的 `.app` / 更新归档；需要 Apple ID / App Store Connect API key。
- iOS：`FERRY_IOS_SIGN` + `FERRY_IOS_PROFILE`；App Store 上传用 Xcode / Transporter。
- Android：release keystore 与密码；`nsh package` 输出签名 APK。
- Windows：Authenticode `.pfx`；MSIX 需证书。

这些步骤依赖真实证书与平台主机，当前仓库未附带密钥，也未在本机完成签名 / 公证。

## 自动更新

NSH 提供 `nsh update-manifest` 与 `nsh-updater`。发布流程：

1. 用 `scripts/package.sh` 为每个平台生成归档。
2. `nsh update-manifest --key <private key> ...` 生成签名的 `latest.json`。
3. 把归档与 `latest.json` 上传到静态托管。
4. app 集成 `nsh-updater` 检查并下载。

当前 Ferry 尚未接入 updater UI 与密钥，auto-update 未实现。

## CI

`.github/workflows/ci.yml` 在 macOS runner 上运行 `nsh check` 与 `nsh test`。runner 镜像必须预装 NSH（`nsh --version` 应输出 0.10.x）；本仓库没有把 NSH 安装脚本写进 CI，因为不同组织的 runner 安装方式不同。

建议矩阵：

- macOS：check + test + `scripts/package.sh macos`
- Linux：check + `scripts/package.sh linux`（GTK 依赖）
- Windows：check + `scripts/package.sh windows`
- iOS / Android：单独的自托管签名 job

已完成：

- macOS 实机：`nsh check` / `nsh test`，AppKit 运行与截图。
- iOS 模拟器：`nsh package --target ios-simulator` 构建、安装、启动成功。
- Linux：`nsh package --target linux` 生成 runner 目录与 `Ferry.tar.gz`（未在 Linux 主机运行）。
- Windows：交叉编译已配置 `cargo-xwin`、MSVC target、`llvm-ar`、NASM，但 ghostty-vt-sys 的 Zig 交叉编译在 macOS 上找不到 MSVC C/C++ 头文件（stdlib.h 等），构建失败；需要在 Windows 主机或带 MSVC SDK 的环境构建。
- Android：SDK/NDK 已找到，但 `ghostty-vt-sys` 当前没有 Android Zig 目标，构建被阻塞；需要先实现 Android 终端的 fallback 或等待上游支持。

商店签名、公证、真实设备测试仍需要对应证书与主机。
