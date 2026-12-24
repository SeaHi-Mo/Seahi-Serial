# 命令行（seahi）

`seahi` 是随 SeaHi Serial 安装的独立命令行工具，用于操作正在运行的窗口实例。CLI 通过每个实例独立的本地控制通道通信，不读取 MCP 配置，也不经过 MCP 服务器的开关、只读模式或会话表；MCP 服务器关闭时仍可使用。命令走界面同一套逻辑，串口收发、分栏、主题与配置的改动会在窗口上同步出现。

CLI 不提供隐藏窗口或 headless 模式。`seahi start` 会打开一个可见的程序窗口，其它命令需要已有运行中的 SeaHi Serial 实例。完整的参数列表见 [CLI 命令参考](/guide/cli-reference)。

## 安装与调用

安装程序把 `seahi.exe` 放在主程序同目录，默认路径为 `C:\Program Files\Seahi Serial\seahi.exe`。自定义安装目录后，路径随安装位置变化。安装程序不修改 PATH，可在 PowerShell 中使用完整路径，或把安装目录加入 PATH：

```powershell
# 直接使用完整路径
& "C:\Program Files\Seahi Serial\seahi.exe" instance list

# 仅在当前 PowerShell 会话中加入 PATH
$env:Path += ";C:\Program Files\Seahi Serial"
seahi instance list
```

界面「MCP 服务器」窗口底部有「CLI 接入提示词」，其中显示当前 `seahi.exe` 的完整路径与常用命令。下文示例假定 `seahi` 已在 PATH 中，安装目录不同时先替换示例中的命令路径。

## 实例

每个运行中的 SeaHi Serial 进程是一个实例，实例 ID 即进程 PID。一个实例可同时运行多个串口或 WSL 分栏，命令通过实例 ID 选择操作目标。实例的选择顺序如下：

1. 命令行选项 `--instance <id>` 或 `-i <id>`。
2. 环境变量 `SEAHI_INSTANCE`。
3. 由 `seahi instance use <id>` 记录的默认实例。
4. 没有显式指定或默认实例时，仅在恰好有一个存活实例的情况下自动选择它。

多个实例同时运行且未指定目标时，命令返回退出码 3 并列出存活 ID。先执行 `seahi instance list`，再带上 `--instance`，或通过 `instance use` 设置默认实例。

## 启动与停止

```powershell
seahi start --label debug          # 启动新的可见实例并输出 PID
seahi instance list                # 列出存活实例
seahi app info                     # 当前实例的版本、PID、系统与架构
seahi instance focus 24680         # 把主窗口带到前台
seahi instance restart 24680       # 用同一 exe 重启，保留标签
seahi instance stop 24680          # 正常关闭
```

`seahi start` 最多等待 30 秒，直到新实例的控制通道就绪。`--label` 设置的标签最长 32 字符，`instance list`、`instance show` 与 `instance restart` 都会保留它。存在活动的串口、WSL、ADB 或 BLE 会话时，`instance stop` 与 `instance restart` 默认拒绝执行；确认关闭并断开设备时加 `--force`。关闭命令会等到进程真正退出后返回。

## 全局选项与输出

| 选项 | 说明 |
|---|---|
| `--instance <id>`、`-i <id>` | 指定目标实例，也接受 `--instance=<id>` |
| `--json` | 以 JSON 输出结构化结果 |
| `-h`、`--help` | 打印命令总览 |
| `version`、`--version` | 显示 CLI 版本 |

`--json` 将结果写到标准输出。带 `--follow` 的命令（`serial read`、`log tail`、`adb shell read`）在每个批次到达时输出一行 JSON，可按行解析。错误信息始终写到标准错误，不随 `--json` 变成结构化对象。`ui state`、`ui describe`、`ui get`、`serial history`、`log stats`、`ble cts` 与 `nodered flow get` 即使不加 `--json` 也输出 JSON 文本。

命令行结果通过退出码判断：

| 退出码 | 含义 |
|---|---|
| `0` | 成功 |
| `1` | 本地操作失败，例如文件读写、配置写入、启动超时 |
| `2` | 命令行用法错误，例如未知选项、缺少必需参数、取值不合法 |
| `3` | 实例选择失败，例如没有运行中的实例、指定的实例不存在 |
| `4` | 实例执行失败，例如后端拒绝、设备或分栏状态不满足、端口被占用 |

## 一次串口收发

以下示例中的实例 ID `24680` 与端口 `COM3` 需要换成实际值。端口列表以 `serial ports` 的返回结果为准，分栏名称以 `serial panes` 为准。

```powershell
seahi --instance 24680 serial ports
seahi --instance 24680 serial open main --port COM3 --baud 115200
seahi --instance 24680 serial send main "AT" --line-ending crlf
seahi --instance 24680 serial read main --lines 20 --wait 1000
seahi --instance 24680 serial close main
```

`serial open` 只操作当前实例的分栏，不创建新窗口。分栏已经连接时，请求不同的端口或波特率会失败并要求先执行 `serial close`。`serial send` 会先应用 `--hex` 与 `--line-ending` 指定的发送模式和行尾，再通过发送框发送；这两项设置保留在该分栏。`serial read --wait` 在当前没有内容时最多等待指定的毫秒数，`--follow` 持续按增量读取，直到按下 Ctrl+C。

WSL 分栏的监视与收发同样使用 `serial` 命令，把分栏名换成 `serial panes` 返回的 WSL 分栏名称即可。

## 设备与自动化

同一套命令结构覆盖其它面板：

- 蓝牙：`ble scan start`、`ble devices`、`ble connect <addr>`、`ble services`、`ble subscribe <uuid> on`、`ble output`。读取的特征值从 `ble output` 取回。
- ADB：`adb devices`、`adb shell open`、`adb shell write "<命令>\n"`、`adb shell read`、`adb shell close`。`write` 的内容要自带换行，字面量 `\n` 会被 CLI 转换成换行符。
- Node-RED：`nodered status`、`nodered open`、`nodered flows export <file>`、`nodered flows import <file>`、`nodered deploy`。`import` 只写入暂存文件，执行 `deploy` 后才部署到 Node-RED。
- 日志：`log channels` 查看通道，`log tail <channel>` 读取，`log search <pattern>` 搜索，`log export <channel> <file>` 保存。

## 需要确认的操作

以下命令带有安全确认，缺少确认选项时不会执行：

- `seahi workflow run <pane> <rule-id> --yes`：规则命中后会自动向设备发送数据。
- `seahi log cache clear --yes`：删除磁盘上的会话日志缓存。
- `seahi nodered flow delete <flowId> --yes`：删除单个 flow 及其节点。

`qcmd run`、`qcmd loop ... start`、`serial send`、`ble write` 等写命令会直接执行，没有额外的确认参数。执行前应确认目标分栏、端口与设备会话。

## 故障排查

先执行 `seahi doctor`。它检查 CLI 与主程序路径、实例目录、存活实例与默认实例，并在能选中实例时读取串口、WSL、USB 与 ADB 状态。多实例且未指定目标时，运行时诊断会跳过并在输出中说明。

常见情况与处理方式：

| 现象 | 处理 |
|---|---|
| `没有运行中的 SeaHi Serial 实例` | 执行 `seahi start`，或确认程序正在运行 |
| `发现 N 个实例，必须用 --instance <id> 指定目标` | 从 `seahi instance list` 取 ID，加 `--instance` 或先执行 `instance use` |
| `找不到应用可执行文件` | 确认 `seahi.exe` 与 `seahi-serial.exe` 在同一目录；开发构建可用 `SEAHI_APP_EXE` 指定主程序路径 |
| `--label 最长 32 字符` 等用法错误 | 命令返回退出码 2，按提示修正参数后重试 |

## 下一步

- [CLI 命令参考](/guide/cli-reference)：全部命令与参数
- [快速指令](/guide/quick-cmds)：循环组、超时、期望与重试的文件格式
- [串口调试](/guide/serial)：分栏、日志与工作流
- [MCP 接入](/guide/mcp)：AI 客户端的接入方式
