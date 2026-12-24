# CLI 命令参考

本页列出 `seahi` 的全部命令与参数。安装、实例选择、全局选项与退出码见[命令行（seahi）](/guide/cli)。

多数命令的 `<pane>` 缺省为 `main`。分栏名称与默认分栏以 `serial panes` 或 `pane list` 的返回结果为准。布尔选项可写 `--hex` 或 `--hex on|off`，也接受 `true`/`false` 与 `1`/`0`。未知选项会被拒绝并返回退出码 2。

## 实例与程序

| 命令 | 说明 |
|---|---|
| `seahi start [--label <名>]` | 启动新的可见实例并等待就绪，输出实例 ID。标签最长 32 字符，重启后保留 |
| `seahi instance list` | 列出存活实例的 ID、标签、版本、profile、启动时间与可执行文件 |
| `seahi instance show [<id>]` | 查看单个实例详情 |
| `seahi instance focus [<id>]` | 把实例主窗口带到前台 |
| `seahi instance use <id>` | 把存活的实例设为 CLI 默认实例 |
| `seahi instance stop [<id>] [--force]` | 正常关闭实例；有活动设备会话时需要 `--force`，等待进程退出后返回 |
| `seahi instance restart [<id>] [--force]` | 等旧进程退出后用同一可执行文件重启，并保留标签 |
| `seahi app info` | 查询当前实例的版本、profile、PID、系统与架构 |
| `seahi version` | 显示 CLI 版本 |
| `seahi doctor [--instance <id>]` | 检查本地安装与选中实例的串口、WSL、USB、ADB 状态 |

`seahi start` 默认查找与 CLI 同目录的 `seahi-serial.exe`。开发构建可通过环境变量 `SEAHI_APP_EXE` 指定主程序路径。

## 串口

| 命令 | 说明 |
|---|---|
| `seahi serial ports` | 通过当前实例列出本机 COM 口与友好名称 |
| `seahi serial panes` | 列出当前实例的分栏与默认分栏 |
| `seahi serial state [<pane>]` | 查看端口、波特率、帧格式、发送模式、行尾、DTR/RTS、连接状态与输出行数 |
| `seahi serial open [<pane>] [--port <COM>] [--baud <n>]` | 应用端口与波特率后点击「开始监控」，并轮询确认连接结果 |
| `seahi serial close [<pane>]` | 点击「停止监控」并确认断开 |
| `seahi serial set <pane> ...` | 修改分栏设置，至少给出一项，见下表 |
| `seahi serial send <pane> <data> [--hex] [--line-ending <le>]` | 通过发送框发送数据；`--hex` 使 `data` 按十六进制解析，`--line-ending` 取 `none`/`cr`/`lf`/`crlf` |
| `seahi serial read [<pane>] [--direction rx\|tx\|both] [--lines <n>] [--since <seq>] [--wait <ms>] [--interval <ms>] [--follow]` | 读取收发记录。`--lines` 取 1 到 2000，默认 50；`--wait` 在没有内容时最多等待指定毫秒；`--follow` 按每通道 seq 增量跟随，`--interval` 最小 50，默认 250 |
| `seahi serial history [<pane>] [--limit <n>]` | 查看发送历史，默认 20 条，最多 200 条 |
| `seahi serial clear [<pane>]` | 清空输出区与该分栏的会话日志缓存 |

`serial set` 接受以下选项：

| 选项 | 说明 |
|---|---|
| `--port <COM>`、`--baud <n>` | 端口与波特率，波特率范围 110 到 4000000 |
| `--data-bits <n>`、`--stop-bits <n>`、`--parity none\|odd\|even` | 数据位、停止位与校验位 |
| `--view-mode text\|hex`、`--line-ending <le>` | 显示模式与行尾 |
| `--dtr on\|off`、`--rts on\|off` | DTR 与 RTS 电平 |
| `--auto-scroll`、`--auto-reconnect`、`--line-num`、`--timestamp`、`--echo`、`--terminal-mode`、`--line-buf`、`--adv-open` | 接受 `on`/`off` 的界面开关；界面当前置灰的项会跳过并在结果中标出 |

`serial send` 的 `--hex` 与 `--line-ending` 会先改写该分栏的发送设置并保留，效果与在侧栏切换发送模式、选择行尾相同。分栏已连接时，`serial open` 请求不同的端口或波特率会被拒绝，需先执行 `serial close`。

## 快速指令

| 命令 | 说明 |
|---|---|
| `seahi qcmd list [<pane>]` | 列出循环组与指令，包含每条指令的 index、顺序号、超时与 HEX 标记 |
| `seahi qcmd add <pane> [--group <n\|名>] [--value <text>] [--seq <n>] [--timeout-ms <n>] [--hex on\|off]` | 添加指令；省略 `--group` 时加入第 0 组 |
| `seahi qcmd update <pane> <index> [--value <text>] [--seq <n>] [--timeout-ms <n>] [--hex on\|off]` | 修改指令，至少给出一项 |
| `seahi qcmd remove <pane> <index>` | 删除指令 |
| `seahi qcmd run <pane> <index>` | 执行一条指令 |
| `seahi qcmd loop <pane> start\|stop` | 启动或停止整条循环发送链 |
| `seahi qcmd export <pane> <file>` | 导出与界面相同格式的副本，不改变现有挂载 |
| `seahi qcmd file mount <pane> <file>` | 挂载外部快速指令文件 |
| `seahi qcmd file reload <pane>` | 重新读取已挂载的文件 |
| `seahi qcmd file unmount <pane>` | 断开文件挂载，列表保留当前内容 |

`index` 是 `qcmd list` 跨组摊平后的下标，从 0 开始。`--timeout-ms` 在配置了期望词时是等待回话的超时，没有期望词时是下一条指令的发送间隔；期望词、重试与跳转通过界面或挂载文件配置。`qcmd run` 与 `qcmd loop ... start` 会真实向设备发送数据，命令本身没有确认参数。指令文件的列与写回规则见[快速指令](/guide/quick-cmds)。

## 工作流

| 命令 | 说明 |
|---|---|
| `seahi workflow list [<pane>]` | 列出规则及 enabled、running 状态 |
| `seahi workflow add <pane> [--name <名>] --conditions <JSON数组> --actions <JSON数组> [--enabled on\|off]` | 新增规则；默认启用但不运行（`running=false`） |
| `seahi workflow update <pane> <rule-id> [--name <名>] [--enabled on\|off] [--conditions <JSON数组>] [--actions <JSON数组>]` | 修改规则，至少给出一项 |
| `seahi workflow remove <pane> <rule-id>` | 删除规则 |
| `seahi workflow run <pane> <rule-id> --yes` | 启动规则；缺少 `--yes`（或 `--confirm`）时拒绝执行 |
| `seahi workflow stop <pane> <rule-id>` | 停止规则 |
| `seahi workflow events [<pane>]` | 读取该分栏的工作流事件历史 |

条件数组的元素形如 `{"type":"string_contains|regex|exact_bytes","value":"..."}`，全部满足才触发。动作数组按顺序执行，元素形如 `{"type":"send_data|toggle_dtr_rts|save_log", ...}`，字段与界面的规则编辑一致。条件与动作都由 JSON 数组传入，命令行只解析语法，不校验具体规则；规则含义见[工作流](/guide/serial#工作流)。

```powershell
seahi workflow add main --name "收到 OK 后回复" --conditions '[{"type":"string_contains","value":"OK"}]' --actions '[{"type":"send_data","data":"AT+RST","encoding":"text"}]'
seahi workflow run main <rule-id> --yes
```

## 日志

| 命令 | 说明 |
|---|---|
| `seahi log channels` | 列出全部日志通道及条数、字节数、丢弃数 |
| `seahi log tail <channel> [--lines <n>] [--since <seq>] [--follow] [--interval <ms>]` | 读取通道尾部。`--lines` 取 1 到 2000，默认 50；`--follow` 按 `since` 游标增量读取 |
| `seahi log search <pattern> [--channel <name>] [--mode lines\|matches\|count] [--regex] [--case-sensitive] [--limit <n>] [--context <n>]` | 按子串或正则搜索；`count` 只返回数量 |
| `seahi log stats` | 各通道概览 |
| `seahi log clear [channel]` | 清空一个或全部内存通道 |
| `seahi log export <channel> <file> [--lines <n>]` | 导出通道尾部日志，最多 2000 行 |
| `seahi log cache list` | 列出磁盘上的会话日志缓存文件 |
| `seahi log cache clear --yes` | 删除磁盘会话缓存 `session-*.log`；缺少 `--yes` 时拒绝执行 |

`log clear` 清空日志中心的通道内容，`log cache clear` 删除磁盘上的会话缓存，两者作用范围不同。串口通道名形如 `serial:<pane>:rx`、`serial:<pane>:tx`，ADB 输出在 `adb:rx`，应用日志在 `app`。

## 界面控件

| 命令 | 说明 |
|---|---|
| `seahi ui state [--section <name>]` | 读取界面状态快照，可用 section 包括 `serial`、`wsl`、`ble`、`theme`、`window`、`monitors` 等 |
| `seahi ui list [--panel <panel>] [--kind <kind>] [--query <text>] [--limit <n>] [--cursor <c>]` | 枚举控件，输出 path、kind、panel 与 label |
| `seahi ui describe <path>` | 查看控件信息与输入格式 |
| `seahi ui get <path>` | 读取控件当前值 |
| `seahi ui set <path> <value>` | 设置控件值；值按 JSON 解析，无法解析时作为字符串 |
| `seahi ui click <path>` | 点击控件，等价于 `ui set <path> true`，不会取反；关闭开关用 `ui set <path> false` |
| `seahi ui page <serial\|wsl\|adb\|ble>` | 切换窗口页面 |

控件路径来自 `ui list` 的输出。写控件走与界面点击相同的路径，界面会同步变化。

## 主题与配置

| 命令 | 说明 |
|---|---|
| `seahi theme get` | 读取当前主题与主题风格 |
| `seahi theme set <default\|japanese\|poetic\|ink\|peach\|autumn> [--mode dark\|light]` | 设置主题风格，可选同时设置深色或浅色模式 |
| `seahi config get [key]` | 读取配置快照；`key` 为点路径，`--json` 返回带 `exists` 包装的结构 |
| `seahi config export <file>` | 将当前配置以格式化 JSON 导出到文件 |
| `seahi config import <file>` | 导入 JSON 对象配置，校验通过后写盘并重新加载界面 |
| `seahi config backup` | 备份为 `config.json.bak` |
| `seahi config set <key> <value>` | 修改已存在的点路径键；值按 JSON 解析，否则作为字符串 |

`config set` 不接受新键，路径不存在时返回退出码 4。`config set` 与 `config import` 会先让界面把待保存的配置落盘，再用跨进程锁串行化写入，以原子替换写回，并触发界面重新加载而不重启进程。写入或重新加载失败时恢复原配置。`config import` 在写盘前校验配置结构，要求 `extraCount`、`wslExtraCount` 不超过 64，`monitors` 不超过 64 项，波特率在 110 到 4000000 之间。

## 分栏

| 命令 | 说明 |
|---|---|
| `seahi pane list` | 列出串口与 WSL 分栏的名称、默认标记、连接状态、端口与波特率 |
| `seahi pane add` | 新增一个额外串口分栏并切回串口页面 |
| `seahi pane remove <pane>` | 移除额外串口或 WSL 分栏；主分栏与已连接分栏会被拒绝 |
| `seahi pane rename <pane> <name>` | 重命名分栏，名称写入配置并在重启后保留 |

## WSL 与 USB

| 命令 | 说明 |
|---|---|
| `seahi wsl distros` | 列出发行版及运行状态 |
| `seahi wsl serial-devices` | 列出 WSL 内的 `/dev/tty*` 设备 |
| `seahi wsl start <distro>`、`seahi wsl stop <distro>` | 启动或关闭 WSL 发行版 |
| `seahi wsl terminal <distro>` | 为发行版打开 Windows Terminal 或 conhost 窗口 |
| `seahi wsl usb list` | 列出 USB 设备、busid、共享状态、映射状态与 WSL 串口 |
| `seahi wsl usb bind <busid>`、`seahi wsl usb unbind <busid>` | 通过 usbipd 共享或取消共享，需要管理员权限 |
| `seahi wsl usb attach <busid> [--distro <name>]` | 把 USB 设备映射到 WSL |
| `seahi wsl usb detach <busid>` | 取消 USB 设备的 WSL 映射 |
| `seahi wsl usb auto <busid> on\|off` | 按设备的 vidpid 打开或关闭自动映射 |

`bind` 与 `unbind` 直接调用 `usbipd`，需要在管理员 PowerShell 中执行；`attach` 与 `detach` 操作当前实例的映射。WSL 串口的监视与收发使用 `serial` 命令，分栏名取 `serial panes` 中的 WSL 分栏。USB 映射流程见 [WSL 端口映射](/guide/wsl)。

`usb` 子命令的 `<busid>` 从 `seahi wsl usb list` 获取。界面设备表第一列「WIN 端口」显示的是映射前的 Windows 端口（COM 名），与 CLI 使用的 busid 不同。

## ADB

| 命令 | 说明 |
|---|---|
| `seahi adb devices` | 列出设备序列号、状态、型号与产品 |
| `seahi adb tool status` | 查看 adb 是否可用、版本与路径 |
| `seahi adb exec [--serial <id>] <command> [args...]` | 执行非交互 adb 命令，输出原样写到标准输出 |
| `seahi adb shell open [--serial <id>]` | 打开 ADB 交互 shell，在界面显示 xterm 终端与 PTY |
| `seahi adb shell write <command>` | 向已打开的 shell 写入内容；内容中的 `\n`、`\r`、`\t` 与 `\\` 转义会展开，命令必须自带换行 |
| `seahi adb shell read [--follow] [--lines <n>] [--since <seq>] [--interval <ms>]` | 读取 `adb:rx` 通道；`--lines` 最大 2000，默认 200；`--follow` 持续增量读取 |
| `seahi adb shell resize <cols> <rows>` | 调整 PTY 尺寸，两个值都不小于 2 |
| `seahi adb shell close` | 关闭 shell 会话；重复关闭会提示当前没有会话 |

`adb shell write` 不会自动追加换行。例如 `seahi adb shell write "echo hello\n"` 才会让命令执行并回车；不带换行的内容只停留在命令行上。`--serial` 是 `exec` 与 `shell open` 的选项。

## 蓝牙

| 命令 | 说明 |
|---|---|
| `seahi ble state` | 查看扫描、设备数、连接地址、服务、订阅与日志计数 |
| `seahi ble adapters` | 列出蓝牙适配器、序号与地址 |
| `seahi ble scan start\|stop` | 开始或停止扫描，扫描时长由界面设置决定；连接成功后扫描自动停止 |
| `seahi ble devices [--limit <n>] [--offset <n>]` | 查看扫描结果，含 MAC、名称、RSSI、配对与选中状态 |
| `seahi ble connect <addr> [--direct]` | 连接设备。默认自动扫描并等待目标出现，最多 25 秒；`--direct` 先尝试直连，失败后回退扫描 |
| `seahi ble disconnect` | 断开当前设备 |
| `seahi ble pair <addr> [--yes]` | 发起 Windows 配对；`--yes` 自动确认 ConfirmOnly 类型的配对请求 |
| `seahi ble services` | 查看已连接设备的 GATT 服务树 |
| `seahi ble read <uuid>` | 触发特征读取，结果从 `ble output` 获取 |
| `seahi ble write <uuid> <data> [--format text\|hex] [--line-ending none\|cr\|lf\|crlf] [--write-type write\|write_without_response]` | 写入特征；`--write-type` 也接受 `with_response` 与 `without_response` |
| `seahi ble subscribe <uuid> on\|off` | 订阅或取消通知；操作后会复核订阅数，没有变化时报告失败 |
| `seahi ble rssi` | 刷新并读取已连接设备的 RSSI |
| `seahi ble mtu` | 读取已连接设备的 MTU |
| `seahi ble output [--limit <n>] [--since <seq>]` | 读取本次 BLE 会话的数据日志 |
| `seahi ble descriptor read <charUuid> <descUuid>` | 读取描述符，结果按十六进制字节显示 |
| `seahi ble descriptor write <charUuid> <descUuid> <hex>` | 以十六进制字节写入描述符 |
| `seahi ble cts '<hex>'` | 解码 CTS 时间特征 `0x2A2B`、`0x2A0F` 或 `0x2A14` 的原始值，输出结构化结果 |

4 位短 UUID 会被归一化为 128 位形式，例如 `fff1` 展开为 `0000fff1-0000-1000-8000-00805f9b34fb`。BLE 命令操作的是当前选中并连接的设备，连接前需要确认目标地址。

## Node-RED

| 命令 | 说明 |
|---|---|
| `seahi nodered status` | 查看编辑器状态、停靠状态、侧车进程与地址 |
| `seahi nodered open`、`seahi nodered hide` | 打开或隐藏编辑器画布 |
| `seahi nodered dock`、`seahi nodered attach` | 把画布停靠回主窗口 |
| `seahi nodered undock`、`seahi nodered detach` | 把画布脱离为浮动窗口 |
| `seahi nodered flows export <file>` | 导出全部流程为 JSON 数组 |
| `seahi nodered flows import <file>` | 校验流程文件并写入当前实例的暂存文件，执行 `deploy` 后生效 |
| `seahi nodered deploy` | 部署暂存流程；没有暂存时重新部署当前流程 |
| `seahi nodered flow get <id>` | 读取单个 flow（tab）及其节点 |
| `seahi nodered flow create <file>` | 从 JSON 对象文件新建单个 flow，服务器分配新 id |
| `seahi nodered flow update <id> <file>` | 整体更新单个 flow，文件中必须包含 `nodes` 数组 |
| `seahi nodered flow delete <id> --yes` | 删除单个 flow 及其节点；缺少 `--yes` 时拒绝执行，`global` 不可删除 |

`flows import` 只接受节点对象数组，或带 `flows` 数组的对象，数组元素需要包含非空的 `id` 与 `type`。流程文件使用 Node-RED 的节点 JSON 结构。

## 更新与诊断

| 命令 | 说明 |
|---|---|
| `seahi update check` | 检查 GitHub 最新版本，显示当前版本、最新版本、是否有更新与下载地址 |
| `seahi update download [--force]` | 下载更新安装包并记录路径；`--force` 在已是最新版本时也重新下载当前最新安装包 |
| `seahi update install [file]` | 启动安装程序并退出应用；省略文件时使用最近一次 `update download` 记录的路径 |
| `seahi diag export <file>` | 导出 JSON 诊断包，包含应用、配置、串口、日志、WSL、USB、ADB 与 BLE 状态，共 10 节内容 |

`update install` 会退出当前实例并运行安装程序，安装期间设备会话会中断。`diag export` 包含配置快照与日志尾部，分享前应检查是否含有设备名、路径等本机信息。
