## v0.7.0

本版新增独立 **`seahi` 命令行工具**：不依赖 MCP，通过每个应用实例独立的本地控制通道，把串口、蓝牙、ADB、WSL、日志、界面、配置和 Node-RED 操作带到终端与脚本里。同时完成一轮功能评审与修复，补齐了参数校验、配置写入安全性、实例文件权限、流控限额和回归测试。

### ✨ 新增

**1. 独立 `seahi` CLI 与每实例控制通道**

- 新增 `seahi.exe`（与主程序同目录安装）和 `src-tauri/src/cli_control.rs` 独立控制通道：仅监听 `127.0.0.1`，每实例独立端口 + token + 端点文件；不读取 MCP 配置、不走 MCP 会话，MCP 关闭也能用。
- 支持 `--instance <id>` / `SEAHI_INSTANCE` / 默认实例；多实例有歧义时拒绝随机选择。
- 命令覆盖实例与程序、串口、快速指令、工作流、日志、UI 控件、主题、配置、分栏、WSL / USB、ADB、BLE、更新、Node-RED 和诊断（详见 `doc/CLI.md`）。
- MCP 服务器弹窗新增常驻的 **CLI 接入提示词**：显示当前 `seahi.exe` 路径、常用命令与注意事项，可一键复制给 AI 或脚本作者。

**2. Node-RED 画布与 flow 级操作**

- `nodered open / hide / dock / undock`（新增 `attach` / `detach` 别名）可打开画布、停靠回主窗口或脱离为浮动窗口。
- 新增 Node-RED 5 的 `/flow` 级 CRUD：`nodered flow get / create / update / delete`，可以按 JSON 新增或更新含节点 `x/y` 坐标和 `wires` 连接的流程，再 `nodered deploy` 部署。
- 实测覆盖：`inject → debug` 节点创建与连线、画布窗口打开、部署、`flows export/import`+部署、删除后恢复基线。

**3. 更新与配置**

- `seahi update download [--force]`：下载并校验 SHA-256/大小；`update install` 用最近下载的包或显式文件启动安装器并退出应用。
- `seahi config set/import` 写盘前先 `flushConfig`，临时文件原子替换，reload 增加 boot 代际等待，失败/超时回滚；新增跨进程 `config.cli.lock`，并发 `config set` 不会互相覆盖。
- `config import` 增加结构/范围校验（`extraCount ≤ 64`、`monitors ≤ 64`、`baud 110..4000000`、整数窗口尺寸、字符串主题）；坏配置在写盘前 exit1。

### 🔧 修复与加固

- 参数解析：布尔值正确区分 `--yes=false` / `--force=false`；`--hex 30 31` 不再吞数据；`serial send` 等布尔/值选项解析补回归单测。
- 未知选项在全部主要家族（serial、qcmd、workflow、log、ui、theme、config、instance、wsl、adb、ble、update、nodered）均在调用 RPC 前 exit2，不再静默执行。
- 实例 token 文件去掉继承 ACL，只授当前用户完全控制；控制通道增加鉴权前 64 KiB 请求上限与 32 连接上限。
- `workflow run` 的启用动作在控制层也要求显式 `confirm:true`（CLI `--yes/--confirm`）。
- `workflow.events` 改读 LogHub 的 per-pane 只追加历史，不再消费前端的单消费者队列。
- `qcmd loop stop` 会等待在途发送归零并等日志 flush 再返回；`serial open` 已连接时不同 port/baud 会报冲突而不是静默成功；`serial send` 的 `bytes` 按实际编码计算。
- `serial read` 合并 RX/TX 后截断时，被截掉的通道游标退回第一条被丢弃记录之前，不再静默跳过。
- Node-RED `flows import` 暂存改为 per-instance `nodered-pending-flows-<pid>.json`。
- `ble cts` 输入校验只接受 ASCII hex（不再因 emoji 触发切片 panic）；BLE pair 自动确认带 per-address 一次性 ticket；已配对设备 `DevicePairingResultStatus::AlreadyPaired` 视为成功。
- `update install` 默认路径已写入并可用；孤立/陈旧默认实例会被清理，单实例自动选择不再被它阻断。
- LogHub 的 `total_bytes` 与通道清空改为同锁会计，新增并发 5000 次 push/clear 回归测试。

### 🧪 验证

- `cargo test`：**318 passed / 1 ignored / 0 failed**（seahi bin 6 条 + main 312 条）。
- 前端断言集：**2105 passed**。
- 独立子智能体 `cli-tester-1` 多轮实测覆盖 100+ CLI 状态行；详细日志见 `doc/CLI_TEST_LOG.md`，完整功能评审与 SWOT 见 `doc/CLI_FUNCTIONAL_REVIEW_SWOT.md`。
- `cargo build --release --bins` 产出 `seahi.exe` 与 `seahi-serial.exe`；release 实例的 CLI smoke 已验证。

### ⚠️ 已知限制

- BLE `write_with_response` 与 ConfirmOnly 新配对成功路径未完成真机验证：现有 ai-thinker / LoRa-Kit 没有同时可读且支持写响应的特征，或设备不支持配对（DevicePairingResultStatus 19）。
- `workflow events` 的 LogHub 只读历史已验证空态；主机串口没有 RX 回环设备，真实 RX 触发→自动动作的端到端验证保留为后续硬件测试项。
- `config.cli.lock` 只串行化 CLI 写者；同用户其它进程仍可读取本机 CLI token（bearer 信任边界），控制通道的确认是协议字段而非人类 UAC。
- 安装包未做代码签名；Windows SmartScreen 可能提示“未知发布者”。本机无 Inno Setup `ISCC`，本轮只验证 release 二进制，安装包由 CI 构建。

### 📦 安装说明

- 安装包未做代码签名，Windows SmartScreen 可能提示「未知发布者」，属未签名程序的正常提示。
- 校验方式见 [代码签名与安装说明](https://github.com/SeaHi-Mo/Seahi-Serial/blob/main/doc/SIGNING.md)：Release 附带 `SHA256SUMS.txt` 与 cosign keyless 签名（`.sigstore.json`）。
