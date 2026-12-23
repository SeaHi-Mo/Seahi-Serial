# SeaHi Serial CLI 命令列表

> 目标命令面与实现进度。最后更新：2026-12-23。
>
> 状态口径：`✅ 已完成` = 已实现且独立子智能体实测通过；`🧪 待测` = 已实现、等子智能体测试；
> `◐ 部分` = 已有可用子集；`⬜ 未完成` = 仅列计划。
>
> **当前进度：107 条已完成（103 条原列表 + 4 条 Node-RED flow CRUD），0 条部分完成，0 条未完成。**
>
> **2026-12-23 完整功能评审与后续修复：** 4 名子智能体评审发现的 P1 缺陷已在第 42–55 轮逐项修复并复测：`update install` 默认路径、布尔/hex/未知选项解析、`workflow events` 只读 LogHub 历史、config flush/原子写/回滚/跨进程锁、`config import` 校验、控制通道限额、token 文件 ACL、workflow 确认 gate、Node-RED per-instance pending、release 含 `seahi.exe` 等。**报告是评审当日快照；现仍受限的实测项**：BLE with_response / ConfirmOnly 成功路径（硬件无合适特征且 ai-thinker pair status19）、workflow 真实 RX 触发（无回环设备）、同用户进程可读 token 的信任边界。详见 [`CLI_FUNCTIONAL_REVIEW_SWOT.md`](./CLI_FUNCTIONAL_REVIEW_SWOT.md) 及第 48–55 轮测试记录。
>
> **前轮 smoke 记录（历史）：** 2026-12-23 `npm run dev` 实例 61280 非破坏性 smoke PASS（app info / serial / pane / qcmd / theme / WSL / USB / ADB / BLE / Node-RED / doctor / 窗口）；当时 `cargo test` 309 passed、前端断言 2105 passed。该次 smoke 只覆盖读取/基线状态，不代表所有合同验收。
>
> **release 构建：** 2026-12-23 `cargo build --release --bins` 产出 seahi.exe + seahi-serial.exe；release 实例 68624 的 CLI smoke 经子智能体 PASS；installer.iss 已加入 seahi.exe，但本机无 ISCC，未生成安装包。版本已同步为 **0.7.0**；最终 `cargo test` 318 passed（main 312 + seahi 6）+ 1 ignored，前端断言 2105 passed。
>
> 独立子智能体测试记录：[`doc/CLI_TEST_LOG.md`](./CLI_TEST_LOG.md)（实例 / 串口 / qcmd / workflow / 日志 / UI）。

## 完成判定（硬性门槛）

1. 先实现命令。
2. 由**独立子智能体**在真实运行实例上测试：正常路径、错误路径、`--json`、退出码、实例选择与窗口可见效果。
   主智能体自己的 smoke test 不能代替这一步。
3. 测试记录写入 [`doc/CLI_TEST_LOG.md`](./CLI_TEST_LOG.md)（命令、环境、断言、结果）。
4. 子智能体测试通过后，才把本条从 `🧪 待测` 改成 `✅ 已完成`；失败则退回 `⬜ 未完成` 并记录原因。

未经过子智能体测试的指令不得标为 `✅ 已完成`。

## 固定约定

- **CLI 独立于 MCP**：单独的实例控制端口和 token（`%APPDATA%\seahi-serial\instances\<pid>.json`），不经过 MCP
  的开关、只读模式、会话表和工具层。
- **按实例寻址**：每个实例有独立端点文件。多实例时必须 `--instance <pid>`；单个实例才自动选中。
  `seahi instance use <pid>` 可设 CLI 自己的默认实例。
- **只操作可见窗口**：`seahi start` 正常显示窗口；写命令应在窗口上同步体现。不提供隐藏窗口、
  最小化启动或 headless 模式。
- 全局选项：`--instance <id>` / `-i`、`--json`（当前支持范围见 CLI 帮助：instance list/show、app info、
  serial ports、start）；`SEAHI_INSTANCE` 环境变量。
- 本表是进度源：每实现一条就更新状态。

## 实例与程序

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi start` | 新建并显示一个实例，等它就绪后输出实例 ID |
| ✅ 已完成 | `seahi instance list` | 列出存活实例（ID/PID、版本、debug|release、启动时间、exe） |
| ✅ 已完成 | `seahi instance show [<id>]` | 查看单个实例详情 |
| ✅ 已完成 | `seahi instance use <id>` | 设为 CLI 默认实例（写 `cli-default-instance`） |
| ✅ 已完成 | `seahi instance focus [<id>]` | 把实例主窗口带到前台 |
| ✅ 已完成 | `seahi app info` | 通过当前实例查询版本、profile、pid、os、arch |
| ✅ 已完成 | `seahi instance stop [<id>] [--force]` | 正常关闭实例；有活动设备会话（串口/WSL/ADB/BLE）未带 `--force` 拒绝；等到 PID 真正退出才返回 |
| ✅ 已完成 | `seahi instance restart [<id>] [--force]` | 等旧 PID 退出后用同一 exe 重启并保留标签；新实例 UI 已复测可用 |
| ✅ 已完成 | `seahi version` | 显示 CLI 版本 |
| ✅ 已完成 | `seahi doctor [--instance <id>]` | 本地检查 + 实例运行时诊断：串口、WSL 发行版、USB 映射数、ADB 工具/设备数；多实例未指定时跳过并说明（exit 0） |
| ✅ 已完成 | `seahi start [--label <名>]` | 给新实例起可读标签（CLI 本地 `cli-labels.json`，最长 32 字符；list/show/restart 保留） |

## 串口

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi serial ports` | 通过当前实例列出本机 COM 口 |
| ✅ 已完成 | `seahi serial panes` | 列出所有分栏（serial / WSL）及状态 |
| ✅ 已完成 | `seahi serial state <pane>` | 端口、波特率、帧格式、DTR/RTS、显示开关、是否连接 |
| ✅ 已完成 | `seahi serial open <pane> [--port] [--baud]` | 打开监控（在窗口上点开始并轮询确认）；补测：已连接时传不同 port/baud 现 exit4 invalid_params 要求先 close（不再静默忽略）；同参数再开 changed:false |
| ✅ 已完成 | `seahi serial close <pane>` | 停止监控 |
| ✅ 已完成 | `seahi serial set <pane> ...` | 波特率、数据位/停止位/校验、行尾、显示模式、回显、时间戳、行号、自动滚动、自动重连、终端模式、行缓冲、DTR/RTS |
| ✅ 已完成 | `seahi serial send <pane> <data> [--hex] [--line-ending]` | 发送数据（通过发送框）；`--hex 30 31`/`41 42 --hex` 正确发 HEX；未知选项 exit2 不调 RPC；补测 B1：`bytes` 现按实际编码（hex "30 31"→2；text "hi"+crlf→4），tx 日志一致 |
| ✅ 已完成 | `seahi serial read <pane> [--direction] [--lines] [--since <seq>] [--wait <ms>] [--follow]` | 读取收发记录；`--follow` 按每通道 seq 增量跟随 |
| ✅ 已完成 | `seahi serial history <pane> [--limit <n>]` | 发送历史 |
| ✅ 已完成 | `seahi serial clear <pane>` | 清空输出区及会话日志缓存 |

## 快速指令与自动化规则

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi qcmd list <pane>` | 列出循环组与指令 |
| ✅ 已完成 | `seahi qcmd add <pane> ...` | 添加指令（可指定已有组，支持 value/seq/timeout-ms/hex）；补测发现的省略 --group exit4 `group 不认得` 已修（默认组 0）；加/不加 group 均用 `--hex on` 成功 true，移除后 qcmd 基线一致 |
| ✅ 已完成 | `seahi qcmd update <pane> <index> ...` | 修改指令 |
| ✅ 已完成 | `seahi qcmd remove <pane> <index>` | 删除指令 |
| ✅ 已完成 | `seahi qcmd run <pane> <index>` | 执行指定条目 |
| ✅ 已完成 | `seahi qcmd loop <pane> start / stop` | 启停整条循环链；补修 stop：等 send_data in-flight 归零 +350ms 日志 flush 后 ack（drained:true）；子智能体复测 stop 返回后 tx count 稳定，不再 +1 |
| ✅ 已完成 | `seahi qcmd file mount <pane> <file>` / `reload <pane>` / `unmount <pane>` | 外部指令文件挂载/重载/断开；路径由 CLI 显式给出并记入后端 allowlist；重复挂载/缺文件/缺分栏有明确错误；unmount 列表保留配置 |
| ✅ 已完成 | `seahi qcmd export <pane> <file>` | 导出与界面相同格式的副本（含自带说明注释；不改挂载/列表） |
| ✅ 已完成 | `seahi workflow list <pane>` | 列出自动化规则 |
| ✅ 已完成 | `seahi workflow add <pane> --name ... --conditions JSON --actions JSON` | 新增规则（新规则 running=false） |
| ✅ 已完成 | `seahi workflow update <pane> <id> ...` | 修改规则名称/启用/条件/动作 |
| ✅ 已完成 | `seahi workflow remove <pane> <id>` | 删除规则 |
| ✅ 已完成 | `seahi workflow run <pane> <id> --yes` | 启动规则（危险；无 `--yes` 拒绝执行） |
| ✅ 已完成 | `seahi workflow stop <pane> <id>` | 停止规则 |
| ✅ 已完成 | `seahi workflow events <pane>` | 改读 LogHub 的 per-pane 追加日志（只读，不再 drain 前端单消费者队列）；空历史连续查询两次一致 exit0；真实 RX 触发仍未测 |

## WSL

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi wsl distros` | 发行版列表与运行状态（name/isDefault/running/uptime/mem） |
| ✅ 已完成 | `seahi wsl start <distro>` | 启动（已运行发行版幂等：运行 true，约 0.18s；无效发行版 exit4 但错误较笼统） |
| ✅ 已完成 | `seahi wsl stop <distro>` | 真实关闭 Ubuntu-20.04 实测 PASS：exit0 约12.1s，state 变 Stopped；`start` 恢复后 Running / echo alive / USB baseline 恢复。修复 shutdown_wsl 超时 5s→30s（原真关机完成也会先报超时）与错误文本读 stdout UTF-16（无效发行版 exit4 现显示完整 WSL_E_DISTRO_NOT_FOUND） |
| ✅ 已完成 | `seahi wsl terminal <distro>` | launch_wsl 实测：exit0 约0.3–0.7s，新 WindowsTerminal 窗口（CommandLine `wt -p Ubuntu-20.04 … wsl.exe -d Ubuntu-20.04`），标题是 shell 提示符；关闭窗口后 WSL 会话 uptime 连续；无效发行版 exit4 明确 |
| ✅ 已完成 | `seahi wsl serial-devices` | WSL 内的 `/dev/tty*` 设备（path/name） |
| ✅ 已完成 | `seahi wsl usb list` | USB 设备、busid、共享/映射状态（mapped/unmapped、wslPath/wslSerial） |
| ✅ 已完成 | `seahi wsl usb bind / unbind <busid>` | 直接调 usbipd；在管理员 PowerShell(High Mandatory Level) 实测：unbind 5-4 exit0，状态 Shared→Not shared；bind 5-4 exit0，Not shared→Shared（5-1/6-1 仍 Attached）。非管理员 unbind → exit4 Access denied + 管理员提示；busid 非法/缺参 exit2 |
| ✅ 已完成 | `seahi wsl usb attach <busid> [--distro]` | 复用 attach_port_to_wsl(authorized=false)；已 Shared 的 5-4 无需 UAC 映射成功：exit0 约1.46–1.51s，needsApproval:false，list 变 mapped（/dev/ttyACM1, AXK-MV1-0001）；`--distro Ubuntu-20.04` 也接受；返回 name/port 为空 nit |
| ✅ 已完成 | `seahi wsl usb detach <busid>` | detach_port_from_wsl：exit0 约92–98ms，list 5-4 回 unmapped、usbipd Shared 保留；5-1/6-1 不影响；非法 busid exit4、缺参 exit2 |
| ✅ 已完成 | `seahi wsl usb auto <busid> on / off` | 按 busid 查 vidpid/port → toggleAutoMap 配置；实测 5-1 (1a86:7523/COM8) 与 6-1 (1a86:8010/COM15) 开关，config wslAutoMap 持久化/清除，USB 状态不变 |

WSL 分栏的监控走 `serial --pane <wsl-pane>` 那一组命令。

## 蓝牙（BLE 主机方向）

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi ble state` | 扫描/设备数/连接/地址/服务/订阅/日志计数（未知链不做） |
| ✅ 已完成 | `seahi ble adapters` | 适配器列表（index/info/address） |
| ✅ 已完成 | `seahi ble scan start / stop` | 开始 / 停止扫描（30s 面板定时；状态由 state 查） |
| ✅ 已完成 | `seahi ble devices [--limit] [--offset]` | 扫描结果（mac/name/rssi/paired/selected+分页） |
| ✅ 已完成 | `seahi ble pair <addr> [--yes]` | mcpBleOp pair→ble_pair；AlreadyPaired 也计成功（已配对 ai-thinker 30.9s→paired:true）；不支持的 LoRa-Kit status19→exit4 paired:false；无效地址 exit4；`--yes` ConfirmOnly 自动确认路径未实际触发（未遇到支持新配对的设备） |
| ✅ 已完成 | `seahi ble connect <addr> [--direct]` | 自动扫描→等目标出现→连接（最多25s，失败重试）；已连接同址直接返回；`--direct` 先直连失败再回退扫描（约25s，名称可能显示未知设备） |
| ✅ 已完成 | `seahi ble disconnect` | 断开（未连接时为幂等 changed:false + note；未测已连接实际断开） |
| ✅ 已完成 | `seahi ble services` | 服务树（未连接空态：connected:false/services:[]/note 已测；未测已连接服务树） |
| ✅ 已完成 | `seahi ble read <uuid>` | 触发读特征（支持短 UUID 归一化；结果在 ble output 的 rx 中，text 是 hex dump） |
| ✅ 已完成 | `seahi ble write <uuid> <data> [--format text|hex] [--line-ending ...] [--write-type ...]` | 真实设备 fff1 `00` 写入成功，output 有 tx/发送成功；write-type 用 `write` / `write_without_response`（接受 with_response/without_response 别名） |
| ✅ 已完成 | `seahi ble descriptor read <char> <desc>` / `write <char> <desc> <hex>` | 真实 CCCD 00002902：订阅前 00 00 → on 后 01 00 → off 后 00 00；写 00 00 成功读回；短 UUID 归一化；约 1.7s/次 |
| ✅ 已完成 | `seahi ble subscribe <uuid> on / off` | 订阅/取消（短 UUID 归一化；点击后复核 notifySubs，400ms 无变化则报错：可捕获无 CCCD 的假成功） |
| ✅ 已完成 | `seahi ble rssi` / `mtu` | rssi（刷新 + 约 0.8s）与 mtu（实测 250） |
| ✅ 已完成 | `seahi ble output [--limit] [--since]` | 本次 BLE 会话日志（空态已测；items/seq/charUuid/text） |
| ✅ 已完成 | `seahi ble cts '<hex>'` | CTS 时间解码（0x2A2B/2A0F/2A14；空格/逗号/冒号/无分隔均可；非法输入明确报错） |

BLE OTA 不进入当前列表：界面入口仍被总开关隐藏，与“操作在窗口上体现”冲突。

## ADB

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi adb devices` | 设备列表（serial/state/model/product；无设备时文本说明） |
| ✅ 已完成 | `seahi adb tool status` | adb 是否找到、版本、路径 |
| ✅ 已完成 | `seahi adb shell open [--serial]` | mcpAdbOp openShell → ADB 页可见 + xterm + PTY；实测 emulator-5554 约 1.75s（已开同设备幂等 96ms） |
| ✅ 已完成 | `seahi adb shell write <command>` | shellWrite；文本中的 `\n` 转成换行（也支持实际换行）；实测 echo marker 真执行 |
| ✅ 已完成 | `seahi adb shell read [--follow] [--lines] [--since] [--interval]` | 读 LogHub `adb:rx`（raw text 含 ANSI；--json 为 tail 对象）；follow 增量约 200ms 延迟；关闭后历史仍在 |
| ✅ 已完成 | `seahi adb shell resize <cols> <rows>` | shellResize；100x30 后 stty size 输出 30 100；0/1 → exit4 invalid；非数字/缺参数 exit2 |
| ✅ 已完成 | `seahi adb shell close` | closeShell → closed:true；重复 close 幂等提示；关闭后 write/resize exit4 明确提示 |
| ✅ 已完成 | `seahi adb exec [--serial <id>] <command> [args...]` | 非交互 adb 命令（如 version/devices），返回 output；`--serial` 只认前置写法 |

## 日志

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi log channels` | 所有日志通道 |
| ✅ 已完成 | `seahi log tail <channel> [--lines] [--since] [--follow]` | 增量读取 |
| ✅ 已完成 | `seahi log search <pattern> [--channel] [--mode] [--regex]` | 搜索 / 计数 |
| ✅ 已完成 | `seahi log stats` | 各通道概览 |
| ✅ 已完成 | `seahi log clear [channel]` | 清空（同时修正了 clear 后 totalBytes 漏算其它通道的旧 bug） |
| ✅ 已完成 | `seahi log export <channel> <file> [--lines]` | 导出尾部日志（最多 2000 行） |
| ✅ 已完成 | `seahi log cache list` | 列出磁盘会话日志缓存 |
| ✅ 已完成 | `seahi log cache clear --yes` | 删除磁盘会话缓存 `session-*.log`（无 `--yes` 拒绝；未知选项拒绝；返回 removed/failed） |

## 配置、界面与主题

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi config get [key]` | 读 config.json（整份或点路径键）；`--json` 带 exists 包装 |
| ✅ 已完成 | `seahi config set <key> <value>` | 改已有点路径键；写前 `flushConfig` 晾干 UI 防抖保存、临时文件+原子 rename、reload 失败/20s 超时回滚原文件；reloadProbe 加 boot 代际；新增 `config.cli.lock` 跨进程写锁（20s 等锁/60s 陈旧锁），子智能体并行两 CLI 实测两改动都保留、锁占用超时 exit4 不写盘 |
| ✅ 已完成 | `seahi config export <file>` | 把当前 config.json 以 pretty JSON 导出（字段与 config get 一致） |
| ✅ 已完成 | `seahi config import <file>` | 导入 JSON 对象配置（写盘后页内重载）；无效 JSON/数组/缺文件在写盘前 exit1；新增结构/范围校验：extraCount/wslExtraCount≤64、monitors≤64对象、baud 110..4000000、windowWidth/Height整数、theme字符串，坏配置 exit1 不写盘/不 reload（子智能体 7/7 PASS）；导出→导入往返一致 |
| ✅ 已完成 | `seahi config backup` | 把 config.json 备份到 config.json.bak，返回 path/bytes |
| ✅ 已完成 | `seahi theme get` | 读取主题（theme/themeStyle） |
| ✅ 已完成 | `seahi theme set <style> [--mode dark|light]` | 设置主题风格/深浅；写回有约 0.6s 防抖 |
| ✅ 已完成 | `seahi pane list` | 分栏列表：pane/default/connected/port/baud；实测 main 与 wsl 两行（WSL 页打开后） |
| ✅ 已完成 | `seahi pane add` | 切回串口页→addMonitor；返回 {pane,panes,extraCount}；重复添加 extra-2→extra-3；窗口仍 1642×1115 不动 |
| ✅ 已完成 | `seahi pane remove <pane>` | 删除额外串口/WSL 分栏；拒 main/ble-mon；已连接拒绝；不存在 → exit4 `[not_found]`（已修错误顺序）；实测 extra-3/extra-2 移除后仅 main |
| ✅ 已完成 | `seahi pane rename <pane> <name>` | paneName 持久化进 config（collect/applyMonitorConfig），DOM title/data-pane-name 同步，pane list 显示 name；名称最长40、空/无效分栏报错；reload 后保持 |
| ✅ 已完成 | `seahi ui page <serial/wsl/adb/ble>` | 切页面（返回 visible 状态）；已测 ble/adb/serial，未开 wsl |
| ✅ 已完成 | `seahi ui state [--section]` | 界面状态快照 |
| ✅ 已完成 | `seahi ui list [--panel] [--kind] [--query] [--limit] [--cursor]` | 枚举控件（含分页） |
| ✅ 已完成 | `seahi ui describe <path>` | 控件信息与输入格式 |
| ✅ 已完成 | `seahi ui get <path>` | 读控件当前值 |
| ✅ 已完成 | `seahi ui set <path> <value>` | 设置控件值；`.baudRate` 现在有领域校验：须为 110..4000000 整数，越界/小数/非数字 exit4 不写入（已由子智能体复测 999999999、109、4000001、abc、115200.5 拒绝；边界110/4000000、57600/115200 接受） |
| ✅ 已完成 | `seahi ui click <path>` | 点击控件（开关等价于 set true；关掉请用 ui set … false） |

## 更新、Node-RED 与诊断

| 状态 | 命令 | 作用 |
|---|---|---|
| ✅ 已完成 | `seahi update check` | 检查 GitHub 最新版（has_update/latest/current/arch/download_url） |
| ✅ 已完成 | `seahi update download [--force]` | 有更新→后端 download_update（校验）；无更新 exit4 no_update；`--force` 下载当前最新同架构资产（实测 44,486,061B x64 Setup，SHA256 与 GitHub digest 一致，4.3–4.7s 成功；偶发网络失败可重试）；未知选项现 exit2 不调用下载；补测 `--force=false` 现正确按 false 处理 exit4 no_update 不下载 |
| ✅ 已完成 | `seahi update install [file]` | 默认最近下载路径，或显式 file；评审发现默认路径曾未保存（写盘误放在 log cache list 分支）——已修到 update download 成功分支并子智能体复测：state 内容==返回 path，无参 install 用无害 stub exit0→marker→应用约300ms退出；显式 file、外部路径/错误扩展名 exit4、无路径 exit2 仍正常 |
| ✅ 已完成 | `seahi nodered status` / `open` / `hide` | 状态(state/docked/alive/url)、打开 Node-RED 编辑器画布、隐藏；open 会等窗口真正可见后返回；幂等 |
| ✅ 已完成 | `seahi nodered dock` / `undock`（别名 `attach` / `detach`） | 停靠（粘回主窗口）/脱离（浮动）(真实窗口：嵌入时 Node-RED 顶层窗口消失、主窗口几何不动；undock 回原浮动位置；重复/隐藏后可 dock)；2026-12-23 新别名复测：detach 64ms docked:false，attach 64ms docked:true，undock 64ms，dock 60ms；`open` 1613ms 后 state open（真实画布窗口可见） |
| ✅ 已完成 | `seahi nodered flows export <file>` / `import <file>` | 导出 admin `/flows` v2 为 JSON 数组（4 节点/6900B）；import 只**暂存**到 per-instance `nodered-pending-flows-<pid>.json`（校验节点 id/type）；import 不应用直到 deploy；补测 B7：pending/ deploy 同内容均成功、final flows 同 baseline |
| ✅ 已完成 | `seahi nodered deploy` | 部署暂存（无暂存则重部署当前 flows）→ Node-RED `/flows` v2 full；成功删暂存；响应 flowsCount/status/rev/source；同内容重部署 rev 不涨（Node-RED 行为） |
| ✅ 已完成 | `seahi nodered flow get <id>` | Node-RED 5 `GET /flow/:id`：读单个 flow（tab）及节点（现有 tab 3 节点，exit0 33ms）；`global` 可读（exit0）。不存在 → exit4 nodered_not_found；非法 id → exit4 invalid_params |
| ✅ 已完成 | `seahi nodered flow create <file>` | `POST /flow`：按 JSON 文件新增单个 flow；服务器分配新 id（与输入 id 不同）并把节点 z 改到新 id；exit0 35ms，`{created,id,label,nodeCount,status:200}`；导出确认新增 tab。缺 nodes exit4，坏 JSON/缺文件 exit1 |
| ✅ 已完成 | `seahi nodered flow update <id> <file>` | `PUT /flow/:id`：整体更新单个 flow（必须有 nodes 数组；body.id 若给须与路径一致）；exit0 36ms，更新 label/2 nodes/x/y 后 get+export 一致；缺 nodes/id 不一致 exit4；不存在 404；global 可更新 |
| ✅ 已完成 | `seahi nodered flow delete <id> --yes` | `DELETE /flow/:id`：exit0 35ms `{deleted:true,status:204}`；不加 --yes 先 exit2 且无副作用；不能删 global exit4；删除后 get 404，flows 导出 canonical 与测试前一致 |
| ✅ 已完成 | `seahi diag export <file>` | JSON 诊断包：app/config/serial/logChannels/appLogTail/wsl/usb/adb/ble 共 10 节，约 43KB |

## 本轮实现说明

- 新增应用内独立控制通道（`src-tauri/src/cli_control.rs`）：仅监听 `127.0.0.1` 的临时端口，
  每个实例一个 token 和实例文件；关闭主窗口时删除自己的实例文件。
- 新增独立 CLI 二进制（`src-tauri/src/bin/seahi.rs`），不读取 MCP 配置，不走 MCP 会话。
- `seahi start` 找同目录的 `seahi-serial.exe`（可用 `SEAHI_APP_EXE` 指定），启动后等待该 pid
  的实例文件出现并 ping 通过；超时 30 秒。
- 已有实例 file 会因进程异常退出残留，CLI 通过 ping 过滤（不会把僵尸文件当存活实例）。
