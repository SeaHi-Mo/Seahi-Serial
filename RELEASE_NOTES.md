## v0.7.1

本版补齐 `seahi` 命令行工具的文档站使用说明，并调整 WSL 端口映射设备表：第一列由 BUSID 改为显示映射前的 Windows 端口（WIN 端口），便于按 COM 口识别设备。

### ✨ 新增

- 文档站新增「命令行（seahi）」使用指南与「CLI 命令参考」中英文页面：安装与 PATH、实例选择、全局选项、JSON 输出与退出码、串口收发完整示例、BLE / ADB / Node-RED / 日志、危险操作确认、故障排查与全部命令参数。
- 侧边栏新增「CLI 命令行」分组；快速开始与 README 补充入口。

### 🔄 改进

- WSL 端口映射设备表第一列由 `BUSID` 改为 `WIN 端口`（映射前的 Windows COM 口，例如 `COM9`），第二列改为 `WSL 端口`。
- 已映射设备的 WIN 端口标注为 `COM9（映射前）`，与未映射设备的当前 COM 口区分；映射后刷新拿不到 Windows 端口时继续显示映射前记住的值，取消映射后更新为重新分配的当前端口；没有 COM 口的 USB 设备显示 `—`。
- 网站依赖 js-yaml 5.6.1、highlight.js 11.13.0（dependabot）。

### 🧪 验证

- `cargo test`：**319 passed / 1 ignored / 0 failed**（main 313 条 + seahi bin 6 条）。
- 前端断言集：**2118 passed**；npm 安装器自测：**94 passed**。
- 文档站 `npm run docs:build` 构建通过；`npx tauri build --no-bundle` 重新构建 release 二进制并实测。

### ⚠️ 已知限制

- 安装包未做代码签名；Windows SmartScreen 可能提示「未知发布者」，属未签名程序的正常提示。本轮本地只验证 release 二进制，x64 / x86 安装包由 CI 构建。
- 映射后 Windows 可能把原 COM 号重新分配给其它设备，因此已映射行的历史端口以「映射前」标注区分；已映射设备的端口来自 usbipd 描述或当前会话记录。

### 📦 安装说明

- 安装包未做代码签名，Windows SmartScreen 可能提示「未知发布者」，属未签名程序的正常提示。
- 校验方式见 [代码签名与安装说明](https://github.com/SeaHi-Mo/Seahi-Serial/blob/main/doc/SIGNING.md)：Release 附带 `SHA256SUMS.txt` 与 cosign keyless 签名（`.sigstore.json`）。
