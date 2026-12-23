# SeaHi Serial CLI 子智能体测试记录

> 规则：每条 CLI 指令标成 `✅ 已完成` 前，必须有**独立子智能体**在真实运行实例上的实测记录。
> 主智能体自测只作为开发 smoke test，不能代替子智能体测试。

## 2026-12-23 · 首轮（实例管理 / 只读查询）

**测试者：** 独立子智能体 `cli-tester-1`（只跑命令与读文件，不改源码/文档）

**环境：** 仓库 `D:\Users\Seahi\Desktop\Seahi-Serial`；`npm run dev` 启动的 debug 实例
（测试过程中因重启先后为 81120 → 68480 → 81928 → 60116）；已安装的 release 实例 52088 保持运行。
CLI：`src-tauri\target\debug\seahi.exe`（0.6.5 dev）。

### 最终结果：9 条命令全部 PASS

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi version` | PASS | exit 0，stdout `seahi 0.6.5`，stderr 空 |
| `seahi instance list` | PASS | 列出 `81120 0.6.5 debug <启动时间> <debug exe>`；`--json` 解析为数组，含 id/pid/version/profile/exe/startedAt/uptimeMs |
| `seahi instance show [<id>]` | PASS | 文本与 `--json` 都显示 id 81120、版本 0.6.5 (debug)、启动时间、exe 路径 |
| `seahi instance use <id>` | PASS | 写 `cli-default-instance`，随后不带 `--instance` 的 `app info` 选中该实例；测试后恢复 |
| `seahi instance focus [<id>]` | PASS | exit 0；P/Invoke `GetForegroundWindow` → PID 81120，标题 `Seahi Serial` |
| `seahi app info` | PASS | `--instance 81120` 与 `--json` 均返回 PID 81120 / version 0.6.5 / profile debug / os windows / arch x86_64 |
| `seahi serial ports` | PASS | exit 0；文本 `COM1 通信端口 (COM1)` 等；`--json` 是数组（port/friendlyName/productName） |
| `seahi doctor`（部分） | PASS | exit 0；CLI 路径、应用 exe 存在、实例目录、存活实例数 1、默认实例/APPDATA；WSL/usbipd/ADB 诊断尚未实现（文档已写“部分”） |
| `seahi start` | PASS（修复后） | 见下；最终 `& seahi.exe start \| Out-String` 退出 0、用时约 2.2 秒、管道关闭、输出含 `已启动实例 <新 pid>（0.6.5）` |

**多实例/选择判据（子智能体实测）：**

- `seahi start` 新建 debug 实例 29900 / 60388 / 75480 等（每次测试后只停新实例并删其 json）；实例列表同时出现
  新 PID 与 dev 实例，`--instance <新 pid> app info` 返回新 pid，两个实例可分别寻址。
- 两个存活实例且没有 `--instance` / `SEAHI_INSTANCE` / 默认实例时，`app info`、`instance show` exit 3，
  stderr 列出两个实例 ID，不随机选一个。
- `instance use <id>` 设置的默认实例生效；显式 `--instance` 优先级高于默认；不存在的 ID exit 3 并列出存活实例。
- 新实例窗口可见：`MainWindowTitle=Seahi Serial`、`IsWindowVisible=True`、`IsIconic=False`、responding=True。

### 测试中发现并修复的问题

1. **`seahi start` 被管道捕获时会挂到 GUI 退出（已修复）**：最初用 `Command::spawn` 启动 debug GUI；调用方
   `& seahi start | Out-String` / .NET 重定向 `ReadToEndAsync` 一直等不到 EOF（虽然 seahi.exe 已 exit 0）。
   只设 `Stdio::null` 仍复现；再用 `CreateProcessW(bInheritHandles=FALSE)` 仍复现——debug 的 `seahi-serial.exe`
   是 CUI 子系统，共享父控制台的 CUI 子进程会被隐式复制标准句柄。
   最终改为 `CreateProcessW` + `bInheritHandles=FALSE` + `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`；
   子智能体复测：`& seahi start | Out-String` 退出 0（约 2.2 秒），stdout 捕获到新实例 ID，管道关闭；
   .NET 重定向版 exit 0 约 1.2 秒、streamsDone=True、stdout 干净。
2. **未知的 `instance` 子命令只打一行提示**（低）：已补充完整 usage，exit 2；子智能体复测 PASS。
3. **`--json` 不是所有命令都支持**（低）：usage 已明确列出支持范围（instance list/show、app info、serial ports、start）；`version` / `doctor` / `instance focus` / `instance use` 仍为纯文本（未改）。

### 复测轮次

- 第 1 轮：15 项 PASS / 0 FAIL；发现 `start` 捕获挂起（中）、未知子命令无 usage（低）、`--json` 范围夸大（低）。
- 第 2 轮（`Stdio::null`）：捕获挂起仍复现 → 失败。
- 第 3 轮（CreateProcessW bInheritHandles=FALSE）：捕获挂起仍复现（debug CUI 隐式标准句柄） → 失败。
- 第 4 轮（`Detached_process | CREATE_NEW_PROCESS_GROUP`）：捕获 `& seahi start | Out-String` PASS，退出 0，
  流立即关闭；可见窗口、独立寻址、两个存活实例要求选择、清理均 PASS。最终只留下 52088（已安装）与 60116（dev），
  `instance list` 只显示 60116。

### 残余说明

- `doctor` 仍是 partial，WSL/usbipd/ADB 检查未完成。
- 旧 debug 重启后残留的 `%APPDATA%\seahi-serial\instances\*.json`（63344/68480/81120/81928）会由 CLI 的 ping 过滤，
  不会被当存活实例；未清理它们。
- 已安装的 0.6.5 release（52088）没有此轮新增的 CLI 控制通道，因此不出现在 `instance list`；这是预期（需要重新构建/发布才有）。

## 2026-12-23 · 第二轮（串口语义层）

**测试者：** 独立子智能体 `cli-tester-1`

**环境：** `npm run dev` 的 debug 实例 **74776**（CLI 0.6.5 debug）；主窗口 `Seahi Serial` 可见、
responding=True、IsIconic=False。已安装实例 52088 保持运行。

**本轮新增 7 条，7/7 PASS；错误路径也 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi serial panes` | PASS | 文本 `分栏: main` / `默认: main`；`--json` 为 `{defaultPane:"main",panes:["main"]}` |
| `seahi serial state [main]` | PASS | 文本摘要 + `--json` 908B 对象：pane、isConnected、port、baud、dataBits/stopBits/parity、sendAs、lineEnding、各开关、outputLines/outputBytes/historyCount、portOptions、logChannels |
| `seahi serial open main --port COM1 --baud 115200` | PASS | exit 0，随后 state `isConnected=true`、`portName="COM1"`；`--json` 返回 `{changed:true,connected:true,pane:"main"}`；再开一次幂等 `changed:false`；窗口可见 |
| `seahi serial send main AT`（及 `--hex 30 31 --line-ending none`、`--json`） | PASS | exit 0，state sendAs 相应变为 text/hex，history 出现 AT / 30 31 / OK；回执是 `{sent,bytes,data,mode,pane}` |
| `seahi serial history main --limit 3` | PASS | exit 0，`{items:["OK","30 31","AT\r\n"],pane:"main",total:22}`；`--json` 同 |
| `seahi serial clear main` | PASS | exit 0；state `outputLines=0`、`outputBytes=0`，发送历史保留；`--json` 返回 `{cleared:true,outputLines:0,pane:"main"}`；重复清空成功 |
| `seahi serial close main` | PASS | exit 0；state `isConnected=false`、`portName=""`；重复关闭 exit 0（`changed:false`）；关闭后 `serial send` exit 4 且不发送 |

**错误路径：**

- `serial state nope`（含 `--json`）→ exit 4，stderr `[not_found] 没有这个分栏: nope；可用分栏: main`。
- `serial history main --limit abc` → exit 2，`--limit 必须是整数`。
- `serial send main`（缺 data）→ exit 2，打印用法；state 完全不变（没发送）。

**实现桥接（不是 MCP）：** 新增独立的前端回执通道（Rust `cli-ui-cmd` / JS `cli_ui_ack`），
与 MCP 的 `mcp-ui-cmd` / `mcp_ui_ack`、会话、只读模式、工具层都不共用；仅复用前端的通用 DOM-action 分派器，
所以打开/关闭/发送/清空仍然会改变用户看得见的界面。`serial open/close` 在 Rust 侧轮询 state 确认结果。

**测试后状态：** main 断开、端口 COM1、波特率 115200、sendAs text、lineEnding crlf、输出已清空；
history 因测试新增 3 条（原 20 → 23，属正常发送历史）；进程只剩 52088 + 74776；默认实例文件不存在。

**遗留小问题（不影响通过）：**

- `--help` 的 `--json` 支持范围还没列出本轮新增的 serial 子命令（待在下一批一并更新文案）。
- 关闭状态下发送的报错文本仍写内部名 `serial_open`（未替换为 CLI 写法）。
- `serial history` 默认就是 JSON；`--hex` / `--line-ending` 会留在分区状态里（符合“同一界面状态”的预期）。

## 2026-12-23 · 第三轮（serial set / serial read）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** `npm run dev` 的 debug 实例 **60912**（系统有 COM1）；窗口 `Seahi Serial` 可见、responding、
非最小化/非图标化。已安装实例 52088 保持运行。

**新增 2 条，2/2 PASS；正常/错误/增量/跟随路径全部实测：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi serial set <pane> ...` | PASS | 设置 baud/dataBits/stopBits/parity/lineEnding/echo/dtr/rts/autoScroll/lineNum/timestamp 等均 exit 0，state 逐项回读一致；`--json` 回执 `{pane,applied:[{name,from,to,ok}]}`；非法值 `--baud 999999999` exit 4 `[invalid_params] 波特率…`；未知选项 / 非 bool 值 exit 2 |
| `seahi serial read <pane> ...` | PASS | 一次读返回 `pane,direction,count,truncated,items[{seq,ts,t,dir,src,bytes,text}],channels`；`--direction tx` 只含 tx；`--since <seq>` 为排他游标（since 1 只回 seq 2）；`--wait 1500` 等新数据后退出 0；`--follow` 在 ~368ms 内增量打印新 tx 行；非法 lines/wait/since exit 2，非法 direction exit 4 |

**关键结果细节：**

- `serial set main --baud 115200 --parity none --stop-bits 1 --line-ending crlf --echo on --dtr on --rts off` → state 对应值全部变更；
  `--json` 一次设置 11 个字段 → `applied` 11 条均 `ok:true`，state 一致；测试后已恢复基线
  （baud 115200 / 8 / 1 / none / crlf / echo true / dtr false / rts false / autoScroll true / lineNum true / timestamp false）。
- `serial read main --lines 5` 文本行：`09:58:16.954 [tx] #1 (ai) AT`；`--json` 中 `channels.rx.nextSinceSeq=0`、
  `channels.tx.nextSinceSeq=1`，item 带 seq/ts/t/dir/src/bytes/text。
- `serial open main --port COM1 --baud 115200` → `serial send main AT` → `serial read main --direction tx --since 1 --json`
  **只返回 seq 2**（count 1）；`--wait 1500` 同时另一进程发送 → 读取在 ~1.0s 退出 0 且只含新 seq 3；
  `--follow` 启动后发送 → 约 0.37s 内出现 `#4 (ai) AT`，测试进程随后被杀、无残留。
- 结束状态：main **断开**、字段恢复基线、outputLines 4 / outputBytes 16 / historyCount 20；52088 + 60912 存活。

**小观察（非失败）：**

- `serial set --json` 的 from/to 对文本字段是字符串（如 `"baud": "115200" → "57600"`），state 里 baud 是数字；
  纯显示类型不一致。
- `nextSinceSeq` 等于本次最后返回的 seq（`--since` 为排他），命名略易误读；合同已在输出/文档说明。
- 连续相同 AT 发送的发送历史看起来有合并（historyCount 未逐条增加），不是 CLI 读通道问题。

## 2026-12-23 · 第四轮（qcmd 快速指令）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** `npm run dev` 的 debug 实例 **68244**；COM1；主窗口可见、responding、非最小化。

**新增 6 条，6/6 PASS（附一个循环停止竞态）：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi qcmd list <pane>` | PASS | 文本行 `#0 [循环 1] seq=1 timeout=200ms hex=false …`；`--json` 含 items/groups/loop/source/usable/file |
| `seahi qcmd add <pane> ...` | PASS | 加 `--group 0 --value CLI-QCMD-TEST --seq 0 --timeout-ms 1000` → exit 0 新 index=2；`--json` 返回 `{applied,group,index,itemIndex,pane}` |
| `seahi qcmd update <pane> <index> ...` | PASS | 改 value/seq/timeout-ms/hex → list 回读一致；`--hex off` 单独改也成功 |
| `seahi qcmd remove <pane> <index>` | PASS | exit 0；删除测试条目后 `qcmd list --json` 与测试前快照**逐字节一致**（原 2 条 / 1 组） |
| `seahi qcmd run <pane> <index>` | PASS | 打开 COM1 后 run 测试条目 → exit 0；`serial read --direction tx` 出现 `CLI-QCMD-TEST-JSON\r\n`（bytes 20，src none） |
| `seahi qcmd loop <pane> start / stop` | PASS | `--json` start → `{loop:true,changed:true,planLength:1}`；stop → `{loop:false,changed:true,...}`；list 的 `loop.on` 随之为 true/false |

**错误路径：** `qcmd update main 0` 无字段 → exit 2；`--seq abc` / `--timeout-ms abc` → exit 2 且
不部分生效；`qcmd run main 9999` → exit 4 `[invalid_params] index 越界`（没有发送）；未知子命令 → exit 2。

**发现的已有行为问题（非本轮 CLI 引入，待修）：** `qcmd loop main stop` 返回 exit 0 且 list `loop.on=false` 后，
已经排好队的一拍仍可能在约 30ms 后发出（两次复现：stop 返回后仍出现一条 tx）。之后不再继续发送；
停止后 1.2s 的 8 次轮询计数稳定。这来自现有前端快速指令循环的停止/在途发送边界（`51-quickcmd-ui.js`），
不是 CLI 桥的问题。已写入本条备注，待后续专门修复并补子智能体复测。

**测试后状态：** main 已断开，loop off，qcmd list 恢复原始 2 条 / 1 组（byte-identical 快照）；
dev 实例 68244 与安装版 52088 存活；序列化日志留下本轮测试发送的 tx（正常发送历史）。

## 2026-12-23 · 第五轮（workflow 工作流）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** `npm run dev` 的 debug 实例 **59300**；基线 main 0 条规则、events 为空、串口断开。

**新增 7 条，7/7 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi workflow list [<pane>]` | PASS | `--json` 含 rules/runningCount/limits；文本摘要退出 0；基线 count 0 → 加规则后 1/2 |
| `seahi workflow add <pane> ...` | PASS | `--name CLI-WF-TEST --conditions '[{"type":"string_contains","value":"CLI-WF-PROBE"}]' --actions '[{"type":"send_data","data":"CLI-WF-REPLY","encoding":"text"}]'` → exit 0，新规则 enabled=true running=false，条件/动作入库；`--json` 返回 rule/count/conditions/actions |
| `seahi workflow update <pane> <id> ...` | PASS | `--name`/`--enabled off` 生效；`--conditions`（2 条）/`--actions`（2 条）改后 list 逐条一致，未改规则保持不动 |
| `seahi workflow remove <pane> <id>` | PASS | exit 0；删完所有测试规则后 `workflow list --json` 与基线字符串一致（0 rules / 0 running） |
| `seahi workflow run <pane> <id> --yes` | PASS | **没有 `--yes` → exit 2 且规则仍 running=false**（提示这是危险动作）；带 `--yes` → exit 0，list running=true/runningCount=1 |
| `seahi workflow stop <pane> <id>` | PASS | exit 0（无需 --yes），list running=false / runningCount=0 |
| `seahi workflow events [<pane>]` | PASS（空态） | 文本 `（无工作流事件）`；`--json` `{pane:"main",count:0,events:[]}`；CRUD/run/stop 后仍正常返回 |

**错误路径：** add 传非法 JSON → exit 2；`--conditions` 非数组 → exit 2；update 无字段 → exit 2；
update/run/stop 不存在的 rule id → exit 4 `[invalid_params] 没有这条规则`；未知子命令 → exit 2；`--help` 列出 workflow 命令。

**触发说明：** 子智能体用 `serial open main --port COM1 --baud 115200` 后运行规则并发送 `CLI-WF-PROBE`，
没有 RX 回环，events 仍为空、没有自动回复（tx 只有手动发送的 `CLI-WF-PROBE\r\n`）。
所以 `workflow events` 只验证了空态及结构；真实“收到数据触发→发自动动作”受本机无 RX 回路限制，未实测。

**测试后状态：** 0 条规则、runningCount 0，list 与基线一致；main 已断开；串口输出已清空；
保留一条测试产生的 tx 日志（CLI-WF-PROBE）；52088 + 59300 存活，59300 窗口可见。

## 2026-12-23 · 第六轮（日志中心）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **80320**（随后修复后重启为 **77480**）；LogHub 通道 app/mcp/workflow 等；
磁盘 `%APPDATA%\seahi-serial\log-cache` 10 个文件。

**新增 7 条，7/7 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi log channels` | PASS | 文本通道列表；`--json` 含 channelCount/channels[{lines,bytes,capBytes,dropped,lastTs}]/totalBytes/enabled |
| `seahi log tail <channel>` | PASS | `--lines`、`--json` 字段完整；`--since <nextSinceSeq>` 只回新 seq（等待到 seq133）；`--follow` 生成日志后 ~0.2–0.5s 打印新行，测试后无残留 CLI |
| `seahi log search <pattern>` | PASS | lines / matches / count / regex 四模式；`list_ports` 在 app 命中 9 条，`scanned:133`；`--channel` 限定；`--json` 结构一致 |
| `seahi log stats` | PASS | 文本/JSON；每通道 lines/bytes/dropped/warnOrError/spanSecs/linesPerSec 与全局 total |
| `seahi log clear [channel]` | PASS | clear mcp → `cleared:1`；clear app → tail 空、channels 行/字节归零；磁盘日志缓存未受影响 |
| `seahi log export <channel> <file>` | PASS | 导出临时文件 8512B、139 条日志行 + 1 行头；`--json` 返回 path/bytes/lines/dropped…；测试文件已删 |
| `seahi log cache list` | PASS | 文本/JSON 均列出 10 个 `session-*.log`（name/size/modified），与实际目录一致；**未实现 clear**，行拆为待完成 |

**错误路径：** 不存在的 channel → exit 4 `[invalid_params] 没有这个通道`；无 search pattern → exit 2；
非法正则 → exit 4；未知 mode → exit 4；`--limit abc` → exit 2；未知子命令 → exit 2；`--help` 列出 log 命令。

### 测试发现并修复的两个问题

1. **`LogHub::clear` 把 totalBytes 清零（已有 bug，已修）**：只清 `mcp`/`app` 时其它通道（如 `serial:main:tx`）的字节
   仍存在但 totalBytes 变成 0，文本“合计”和 `stats.totalBytes` 都错。
   修法：`clear` 里按被清通道的实际字节数从 total 中减去（`fetch_sub`），而不是无条件 `store(0)`；
   新增单测 `clearing_one_channel_subtracts_only_its_bytes_from_total`。
   子智能体在重启后的 77480 上复测：clear mcp 后 totalBytes 12986 == sum；clear app 后为 0；
   app 重新增长后 totalBytes==sum==stats.totalBytes==91/184。**PASS**。
2. **搜索计数文案写“字节”实际是行数（已修）**：文本改为 `扫描 N 行/通道`；JSON `scanned` 口径未变；
   子智能体复测 `命中行数 2…扫描 126 行/1 通道` → 再次增长后 `扫描 2 行/1 通道`。**PASS**。

**小注：** `log stats` 文本仍是 pretty JSON（不会崩溃）；`log channels` 文本省略 enabled；
错误文案里提内部名 `log_channels` 而不是 `seahi log channels`；`--help` 的 `--json` 支持清单还没补 log 命令。
`log cache clear` 未实现，未测试。

**测试后状态：** 主页面 main 已断开；loghub app 会继续周期性生长；磁盘缓存目录快照未变（10 files）；
52088 + 77480 存活，77480 窗口可见；`instance list` 会忽略测试重启造成的 stale 80320.json。

## 2026-12-23 · 第七轮（通用 UI 桥）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **78012**；基线 getState 2524 chars；main 断开、主题 dark/default。

**新增 7 条，7/7 功能路径 PASS（有两个边界问题，见下）：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi ui state [--section]` | PASS | `--section theme` → `{theme:"dark",themeStyle:"default"}`；serial 1706B；完整 getState 含 monitors/ble/theme 等键 |
| `seahi ui list [--panel] [--kind] [--query] [--limit] [--cursor]` | PASS | `--panel serial --query baud` → 1 个控件 path=serial.conn.baudRate；`--kind button --limit 1` 分页 nextCursor 0→1→2，页内容不同；total/controls 结构正确 |
| `seahi ui describe <path>` | PASS | `serial.conn.baudRate` → 含 description/inputSchema/value/kind/label/panel/path；不存在路径 exit 4 `[not_found]` |
| `seahi ui get <path>` | PASS | path/value/enabled/disabledReason；值与 state 一致；不存在路径 exit 4 |
| `seahi ui set <path> <value>` | PASS（含边界 bug） | 设 baudRate 57600 → get/state 均变；`--json` 回 `effects/results`；恢复 115200；**越界 999999999 也 exit 0 并写入**（见下） |
| `seahi ui click <path>` | PASS（含语义说明） | `serial.toolbar.btnTs` click 后 false→true；**再次 click 仍是 true**（等价 set true，不是取反）；用 ui set false 恢复；未知 path exit 4 |
| `seahi ui page <panel>` | PASS | ble → `visible:{ble:true,serial:false,adb:false,wsl:false}`，serial 恢复；adb 切换；`--json` 返回 changed/visible；非法 panel exit 2；**wsl 页未实际打开**（避免懒建监视器） |

**错误路径：** 未知 ui 子命令/缺参 → exit 2；未知控件 → exit 4；非法 panel → exit 2；`--help` 列出 ui 命令。

### 发现的两个问题（记录，未在本轮修）

1. **`ui set` 仅做类型级校验，没有领域校验**：`ui set serial.conn.baudRate 999999999` 返回 exit 0 并真的把
   state baud 改成 999999999（`serial set --baud 999999999` 会正确拒绝 exit 4）。这是通用 `ui_set`/前端控件
   `write` 的既有行为，不是新写的校验；CLI 的 `serial set` 仍安全。建议后续在 `ui set` 对 baud 等已知
   字段复用领域校验，或文档提示用语义命令。已恢复 115200。
2. **`ui click` 语义是 set true 而不是取反**：toggle/checkbox 点两次仍为 true（与 MCP `ui_click` 的
   “等价 ui_set true” 一致）。CLI 帮助应提示：开关用 `ui click` 打开，关掉用 `ui set <path> false`。
   本轮用 `ui set ... false` 恢复 baseline。

**其他观察：** `ui list/get` 的 value 是字符串（例如 `"115200"`），`inputSchema` 却说 number；`ui state` 文本
仍输出 pretty JSON 与 `--json` 相同；`ui page` 只验证了 serial/ble/adb，未打开 wsl 页面。

**测试后状态：** getState 与基线逐字节一致（2524 chars），serial 基线（COM1/115200/disconnected），
page 已回 serial，78012 + 52088 存活，无多余进程；前端断言 2105 passed / 0 failed。

## 2026-12-23 · 第八轮（theme / config）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **37740**（由 tauri dev watcher 在上一轮改动后重启）；基线 theme=dark、
themeStyle=default；config.json 约 2532B。

**新增 4 条，4/4 PASS（无功能 bug）：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi theme get` | PASS | 文本 `主题: dark` / `风格: default`；`--json` → `{theme:"dark",themeStyle:"default"}`；与 ui state theme 一致 |
| `seahi theme set <style> [--mode dark|light]` | PASS | `--json theme set japanese --mode light` → `{changed:["theme","themeStyle"],theme:"light",themeStyle:"japanese"}`；只给 style（ink）保留当前 mode；恢复 default + dark。非法 style/mode/缺参 → exit 2，状态不变 |
| `seahi config get [key]` | PASS | 无 key → `{config:{…},exists:true}`（version/monitors/theme… 共 12 keys）；`theme` → value "dark"；点路径 `monitors.main.baud` → "115200"；不存在键 → exit 4 `[not_found] 配置中没有键` |
| `seahi config export <file>` | PASS | 临时文件 3938B，合法 JSON；与 config.get.config 语义一致（compact 2524 chars 相同）；theme dark/default、main.baud "115200"；临时文件已删除；缺参 exit 2 |

**错误与帮助：** 未知 theme/config 子命令 exit 2；`config set/import/backup` 明确输出“尚未实现”并 exit 2
（不会静默成功）；`--help` 列出 theme/config 命令。

**发现的行为细节（非 bug）：**

- **主题写回是防抖的（约 0.6s）**：`theme set` 后立刻 `config get theme` 可能仍是旧值（23ms/311ms 时旧）；
  594ms 后 config.json 与 config get 变为新值。状态/主题立即生效。脚本需等待或读 `theme get`。
- `config get <key>` 无 `--json` 时打印 value 的 pretty JSON（字符串带引号）；`--json` 打印 `{exists,key,value}` 包装；
  不带 key 时无 `--json` 直接打印配置对象，`--json` 打印 `{exists,config}`。
- `theme set` 文本是一行，`theme get` 文本是两行（cosmetic）。
- `--help` 的 `--json` 支持清单仍未补 theme/config（recurring doc nit）。

**测试后状态：** theme get/state/config 均 dark/default；config.json theme=dark themeStyle=default、
main.baud=115200（mtime 10:25:16.344）；serial 基线断开/COM1/115200；37740 + 52088 存活；无临时文件。

## 2026-12-23 · 第九轮（实例停止/重启/标签）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** fresh dev host → base **81292**（另一个受保护安装版 52088）；之前测试因频繁重启一度出现
WebView2 UI 超时，清理所有 debug 实例并重新 `npm run dev` 后恢复。

**新增 3 条 + 2 个修复，最终全部 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi start [--label <名>]` | PASS | `--label rt-verify` → 列表/`--json`/`instance show` 都显示标签；>32 字符或未知选项 exit 2 且不启动 |
| `seahi instance stop [<id>] [--force]` | PASS | 普通实例 stop exit 0，立即确认 PID 死、文件删；有 COM1 活动会话时无 `--force` → exit 4 `[needs_force]` 且实例仍活，带 `--force` → exit 0 并关闭 |
| `seahi instance restart [<id>] [--force]` | PASS | start 83448(label rt-verify2) → restart → 14448；旧 PID 立即 gone，**标签保留**，新实例 `ui state --section theme` 与 `serial state` exit 0（无超时），再 stop 正常 |

### 过程中发现并修复的两个问题

1. **restart 后新实例界面不响应 / `instance stop` 20s 超时**：第一版 `wait_instance_gone` 只看端点文件/连接失败就返回，
   此时旧进程清理还要 ~300ms 才退出；restart 立刻启动新实例，旧 WebView2/清理阶段与新实例重叠，导致新实例
   `ui state`/`serial state` 5s 超时，窗口 stop 20s 不退出，UI 桥也无法做 active-session guard 测试。
   修法：`wait_instance_gone` 用 Windows `OpenProcess` 轮询 PID，**等旧进程真的退出**后才返回/重启；
   重启后复制旧标签到新 PID。子智能体复测：重启后 `ui state` exit 0；stop 返回时 `alive=False`（0ms 额外等待）。
2. **restart 丢标签**：修复后 restart 输出/JSON 带 `label`，新 PID 在 list/--json 中有相同标签（子智能体 PASS）。

**其它：** stop 的 active guard 同时检查 PortState.readers、WslSerialState.sessions、AdbPtyState.sessions、
BleState.connected（都算“活动设备会话”）；只读/实例查询不需要 `--force`。测试后已清理临时实例，
基线 81292 + 52088 存活；labels 文件由子智能体清理测试 PID（仍有旧测试残留，对 live 无影响）。

## 2026-12-23 · 第十轮（WSL 只读：distros / serial-devices / usb list）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **65748**；WSL 已安装并在运行（Ubuntu-20.04，default/running）。

**新增 3 条，3/3 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi wsl distros` | PASS | 文本表 `NAME DEFAULT RUN UPTIME MEM(MB)`；`--json` 1 行 `{name,isDefault,running,uptime,memUsedMB,memTotalMB}`；与 `wsl -l -v` 一致；约 0.42s |
| `seahi wsl serial-devices` | PASS | 文本 `/dev/ttyACM0 WCH-Link`、`/dev/ttyUSB0 USB2.0 To Serial Port` + ttyS0–S7；`--json` 10 个 `{path,name}`；约 0.1s |
| `seahi wsl usb list` | PASS | 3 行：5-1 CH340 mapped→/dev/ttyUSB0 + serial、5-4 ffff:0002 COM9 unmapped、6-1 WCH-Link mapped→/dev/ttyACM0；与 `usbipd list` 一致；约 0.25s |

**错误路径：** `wsl` 裸命令 / `wsl usb` 缺 list / `wsl frobnicate` / 未实现的 `wsl start|stop|terminal|attach|bind`
都 exit 2 且无副作用；`--help` 列出三个只读 WSL 命令。`wsl distros extra` 等多余参数被容忍（同一结果）。

**无副作用校验：** 测试前后 `wsl serial-devices` 与 `wsl usb list --json` canonical 一致（uptime/mem 自然漂移），
WSL 仍 Running，USB 映射不变。**未实施** start/stop/terminal 以及 usb bind/unbind/attach/detach/auto，行保持未完成。

**小注：** `wsl usb list` 文本无表头；serial-devices 的 ttyS 空名行有尾随空格；`wsl usb attach/bind` 只打
`用法: seahi wsl usb list`（未明说尚未实现）；额外参数被忽略。

## 2026-12-23 · 第十一轮（ADB 只读 + adb exec）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **54408**；本机无 ADB 设备，platform-tools 存在（adb 1.0.41 / 37.0.3）。

**新增 3 条，3/3 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi adb devices` | PASS | 文本 `（没有 ADB 设备）`；`--json` 精确 `[]`；约 92–106ms |
| `seahi adb tool status` | PASS | found=true、version `Android Debug Bridge version 1.0.41`、path 指向 platform-tools\adb.exe；与真实 adb 输出一致 |
| `seahi adb exec [--serial <id>] <command> [args...]` | PASS | `adb exec version` 输出 adb 版本（166B）；`exec devices -l --json` → `{output:"List of devices attached\r\n\r\n"}`；`--serial NOPE get-state` → exit4 `[adb_error] error: device 'NOPE' not found`；约 93–123ms |

**错误路径：** 裸 `adb` / `adb tool` / `adb frobnicate` / 未实现的 `adb shell open|write|close` → exit 2 且无副作用；
`adb exec` 缺命令 / `--serial` 缺值 → exit 2；`--help` 列出 adb 命令。

**备注：** `--serial` 只支持前置（或 `--serial=id`）；尾部写会被当作 adb 参数传给 adb（实测返回 adb 自己的 no devices 错误）。
`adb tool status extra` 的多余参数被忽略。交互 ADB shell 的 open/write/read/resize/close 未实现，保持未完成。
测试后设备列表仍为空、adb 服务器未新增/遗留，54408 + 52088 存活且窗口可见。

**收尾修复（主智能体自测）：** 测试后关闭 dev 基实例时 `instance stop` 曾 20s 超时返回 1：`OpenProcess` 对
“已退出但父进程仍持有句柄”的进程也会成功。`process_alive` 改为 `GetExitCodeProcess == STILL_ACTIVE` 判定。
重新 `npm run dev` 后实测 `instance stop` 1.7s 返回 exit 0，进程已不存在，随后 dev job 正常结束。

## 2026-12-23 · 第十二轮（log cache clear / config backup）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **54516**（修未知选项后重启为 **74208**）；`%APPDATA%\seahi-serial\log-cache` 10 个文件 /
247141 B，config.json 2532 B。测试前将整个 log-cache 复制到临时目录并记录每文件 SHA-256，测后完整恢复。

**新增 2 条，2/2 PASS（一个可用性问题已修并复测）：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi log cache clear --yes` | PASS | 无 `--yes` → exit4 `[needs_confirm] 会删除 N 个…`，文件不变；`--yes --json` → `{removed:10,requested:10,failed:[]}`，list 变 0；再次 clear → 0；恢复后 10 文件/字节/全部 SHA-256/时间戳与原一致 |
| `seahi config backup` | PASS | exit0，文本与 JSON 返回 `path=…\config.json.bak`、bytes 2532；备份文件与 config.json 字节/JSON 一致 |

**发现并修复：** `log cache clear --bogus --yes` 最初静默忽略未知选项并照样删除（真删了 10 个，子智能体已恢复）。
已改为仅接受 `--yes`，其他选项 exit2 且不删。重启后 74208 复测：`--bogus --yes` / `--bogus` 均 exit2，
缓存 hash/大小不变；无 `--yes` 仍 exit4；`--yes` 仍删 10 并恢复成功。**PASS**。

**备注：** `config set` / `config import` 仍未实现（exit2 提示）。测试后 10 个缓存文件完整恢复、临时备份删除，
74208 + 52088 存活、可响应；窗口可见。

## 2026-12-23 · 第十三轮（BLE 初始：state/adapters/scan/devices/output）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **81852**；本机 Intel 蓝牙适配器（WinRT，DC:45:46:A5:EE:65）；有真实 BLE 广播设备。

**新增 5 条（拆为 state/adapters 两行），5/5 PASS：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi ble state` | PASS | scanning/deviceCount/connected/addr/serviceCount/notifySubs/logCount 等；text/--json |
| `seahi ble adapters` | PASS | `[{index:0, info:"WinRT", address:"DC:45:46:A5:EE:65"}]` |
| `seahi ble scan start / stop` | PASS | start → scanning true, 30s 面板定时；stop → scanning false（20–41ms）；start 会清空旧列表 |
| `seahi ble devices [--limit] [--offset]` | PASS | 实测 ~37–43 台；rows `{mac,name,rssi,paired,selected}`；limit10 分页 nextOffset/hasMore/truncated 正确，page1∩page2 无重复（扫描中 total 从 37→38 变化，文档已记） |
| `seahi ble output [--limit] [--since]` | PASS（空态） | `{pane:"ble",count:0,total:0,channels:{rx:"ble:rx",tx:"ble:tx"},items:[]}`；`--limit/--since` 接受；扫描无日志，未测真实通知项 |

**未实现（保持未完成）：** `ble pair`、`ble connect/disconnect`、`ble services`、`ble read/write`、
`descriptor read/write`、`ble subscribe`、`ble rssi`、`ble mtu`、`ble cts`。调用未识别子命令 exit2，无副作用。
**错误路径：** 缺子命令/未知命令/非法 limit、offset → exit2；`--help` 列出已实现 BLE 命令。
**测试后：** scanning=false、connected=false、无设备被选中/连接；81852 + 52088 存活、窗口可见。

## 2026-12-23 · 第十四轮（doctor 补齐运行时诊断）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **82536**（单实例）；WSL Ubuntu-20.04 running；USB 3 台/2 mapped；ADB 1.0.41、无设备；
串口 COM1/COM9。

**变更：** `seahi doctor` 保留原本地检查（CLI/应用 exe/实例目录/存活实例/默认实例/APPDATA），新增
`--- 运行时诊断（实例 <id>）---`：串口数/端口名、WSL 发行版及 running、USB 总数与已映射数、ADB found/version、
ADB 设备数。数据来自独立 CLI 控制通道（与对应命令同源）。

**结果：PASS（1 条由部分转完成）**

- `--instance 82536 doctor` exit0 约 787ms；与直接调用 `serial ports` / `wsl distros` / `wsl usb list` /
  `adb tool status` / `adb devices` 的结果逐项一致（串口 2 [COM1,COM9]、WSL 1 running、USB 3/2 mapped、
  ADB found true、ADB 0 台）。单实例时 `seahi doctor` 输出与带 --instance 完全相同（828ms）。
- **多实例**：开额外 temp 65892 后 `seahi doctor`（无 flag）exit0 24ms，本地显示 2 个实例，运行时诊断跳过并打印
  “必须用 --instance / instance use 指定”；`--instance 82536 doctor` 仍完整（804ms）；temp stop 干净。
- **错误/参数**：`--instance 999999 doctor` / `SEAHI_INSTANCE=999999` exit0，本地检查照常，运行时诊断跳过并说明；
  不崩溃。`doctor extra arg`/`--bogus` 被忽略仍做完整诊断（小 nit）。
- 副手/状态核对：测试前后 serial ports 2、WSL running、USB 3/2 mapped、ADB devices []、BLE disconnected；
  82536 窗口 visible、responding；无状态改变/残留实例。总耗时 787–896ms，skip 路径 19–33ms。

**已知小 nit（不阻断）：** doctor 后面的未知参数被忽略；显式不存在的实例仍 exit0 + skip 行（诊断命令语义；
脚本需看 skip 文本判断是否跑了运行时检查）。

## 2026-12-23 · 第十五轮（update check）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **75092**；GitHub API 可达；当前/最新版本均 0.6.5。

**新增 1 条（update 行拆分）：PASS**

- `seahi update check` 文本与 `--json` 均 exit 0，约 1.03–1.04s：
  `{"arch":"x64","current_version":"0.6.5","download_url":"","has_update":false,"latest_version":"v0.6.5"}`；
  GitHub releases/latest 实测 tag v0.6.5 → has_update=false 正确；重复调用输出一致。
- `update` 裸命令 / `download` / `install` / 未知子命令 → exit2，stderr 说明 `download/install 尚未实现`；
  `--help` 提到 `update check`。
- 文件/状态无副作用：appdata 快照一致、无下载文件、应用仍 0.6.5；窗口可见响应。
- 小 nit：latest_version 带 `v` 而 current_version 不带；arch `x64` 与 app info 的 `x86_64` 同义。
  `download_url` 在无更新时为空字符串（文本省略该行）。

**未实现：** `update download`、`update install` 保持未完成。

## 2026-12-23 · 第十六轮（Node-RED status/open/hide）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **75172**；Node-RED 侧车已自动拉起；编辑器窗口起始 hidden。

**新增 3 条（一行状态）：PASS**

- `nodered status` 文本/`--json`：`{state:"hidden", docked:false, alive:true, url:"http://127.0.0.1:58398/"}`；
  同时 HTTP GET URL → 200（隐藏时侧车仍存活）；约 830ms。
- `nodered open` 从 hidden → exit0 863ms，state=open（idempotent 再 open 返回 `{state:"open",changed:false}` 不隐藏）；
  `nodered hide` → state hidden，再 hide changed:false；再 open 从 hidden → open；测试结束隐藏。
- 未实现：`nodered dock/undock/flows/deploy` → exit2 且无副作用；`--help` 有 nodered 命令。

**实现修复：** 首版 `nodered open` 调 `nodered_open_window` 后立刻读 state，事件循环里窗口尚未 show，
返回了 `state:"hidden"`（随后 1.5s 兜底才可见），导致后续 hide 失灵。现在 `nodered.open` 轮询
`nodered_window_state` 最多 3.5s 等 state=="open" 才返回；子智能体复测 open 返回 state open 正常，再 hide 正常。

**计时：** 所有 nodered RPC CLI 调用约 825–863ms（status/open/hide 含各自 `nodered_window_state` 轮询/等待）；
错误路径 22–63ms。**最终状态：** 编辑器 hidden、侧车 alive URL 200，75172 主窗口/52088 正常，扫描/连接均未变。

## 2026-12-23 · 第十七轮（diag export）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **69924**（52088 照旧）。

**新增 1 条：PASS**

- `seahi diag export <temp>`：exit0，约 926ms，生成 43121B 合法 JSON；顶层 `generatedAt` / `cliVersion` /
  `sections`；10 节齐全：app、config、serialMain、logChannels、appLogTail、wslDistros、wslUsb、adbTool、
  adbDevices、bleState；无任何 section 的 `error` 属性。
- 内容核对：app.pid=69924、version 0.6.5 debug；serialMain isConnected=false、COM1/115200；logChannels 3 通道；
  appLogTail 130 行数组；WSL 1 running；USB 3/2 mapped；ADB found=true、0 设备；ble scanning=false/connected=false；
  config.exists=true。粗略敏感词扫描（token/secret/password/api_key/bearer 等）0 命中。
- `--json diag export` 返回 `{path,bytes}` 与实际文件字节一致（约 43KB，随 app 日志增长）。
- 不存在父目录的路径 → exit1 `写诊断包失败: 系统找不到指定的路径`，未创建父目录；
  `diag` bare/未知子命令/缺 file → exit2；`--help` 提到 diag export。
- 状态无副作用：appdata 快照不变、串口/BLE 未变、主窗口响应；temp 文件已删除。
- 备注：失败路径仍先收集约 1s 再报写入错误（可接受）。

## 2026-12-23 · 第十八轮（qcmd export）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **76880**；main qcmd 2 条 / 1 组 / source config / file null。

**新增 1 条：PASS**

- `seahi qcmd export main <temp.md>` exit0，约 37ms，4308B UTF-8 文本；首行 `# ══ 快速指令文件 · 自带说明…`；
  含 53 行说明注释 + `## 循环 1` + 表头 `| 顺序号 | 指令 | 超时(ms) | HEX | 期望 | 重试 | 成功跳转 | 失败跳转 |`
  + 两条真实数据行（值与 qcmd list 一致）。
- `--json qcmd export` 返回 path/bytes/pane/style/groups/upgraded/defaultName/encoding；`bytes=4308` 匹配文件，
  defaultName=`quick-cmds.md`，encoding=utf-8，groups=1，style=md；两次输出文件字节相同。
- 导出不改状态：前后 qcmd list JSON 完全一致（2 条 / source config / file null），appdata 无变化。
- 错误：缺 file exit2；无效 pane exit4 `[not_found] 没有这个分栏`；不存在父目录 exit1 `写导出文件失败`；
  未知子命令 exit2（usage 含 export）；`--help` 有 qcmd export。temp 文件已删。
- 备注：自带说明约 4.3KB 偏长（设计如此）；defaultName 仅在 --json 中。

## 2026-12-23 · 第十九轮（BLE services / disconnect / cts）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 **45000**；BLE 未连接、未扫描；未连接任何真实设备。

**新增 3 条，3/3 PASS（均为未连接/纯解码路径）：**

| 命令 | 结果 | 实测要点 |
|---|---|---|
| `seahi ble services` | PASS | 未连接：`{connected:false,addr:null,serviceCount:0,services:[],note:"还没连设备：先 ble_connect"}`；未尝试连接 |
| `seahi ble disconnect` | PASS | 未连接时 exit0：`{addr:null,changed:false,connected:false,note:"本来就没连设备",pane:"ble"}`；文本固定 `BLE 已断开`；状态不变 |
| `seahi ble cts '<hex>'` | PASS | 10B `EA 07 0C 11 0F 2D 3A 04 80 00` → currentTime 2026-12-17 15:45:58.500、周四、skewSecs、notes；2B `20 02` → 2A0F localTimeInfo、UTC+08:00；4B `01 08 03 0C` → 2A14 timeAccuracy 1000ms/时间源 NTP。支持无空格、逗号、冒号；非法 hex/错误长度 → exit4 明确解释；无参/空串 exit2 |

**错误/帮助：** 未知子命令 exit2（usage 已列 services/disconnect/cts）；`--help` 同样列出。测试后状态为未连接/未扫描，selected 不变；45000 + 52088 存活，窗口响应。

**未验证（保持未完成）：** BLE 实际连接/配对/读写特征/描述符/订阅/rssi/mtu；services/disconnect 的真实已连接路径也未能实测。
**小注：** 未连接时文本仍打印 `BLE 已断开`；`ble cts` 文本输出即完整 pretty JSON（与 --json 相同）。

## 2026-12-23 · 第二十轮（BLE 连接/读取/订阅/RSSI/MTU）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 实例 9384 → 修后 18160；设备 **LoRa-Kit-43151219** (`94:C9:60:D6:4F:5F`)；
不写任何特征，不连其它设备。

**新增（并拆出 read/write）：connect、read、subscribe、rssi、mtu 完成；write 仅错误路径，保持未完成。**

### 首轮问题与修复

1. **连接在扫描停止后失败**：`ble connect <addr>` 在 scan 停止状态下直接调 connect → `[ui_error] connect: Not connected`；
   只有扫描仍在进行且目标在列表时才第一次成功（2170ms，6 服务）。`--direct` 首轮被忽略（且实际直连同样 Not connected）。
   修复：CLI connect 无扫描状态时自动 `startScan`→轮询 listDevices 找目标→至少等 1.5s→connect，失败继续扫描每 2s
   重试直到 25s；已连接同址直接返回（无重复连接日志）；`--direct` 先试直连，失败回退扫描。
   复测（18160 fresh）：无手动扫描下 connect exit0，约 **18.3s**，name LoRa-Kit-43151219，scanning=false；
   已连接再 connect 立即返回“无需重复连接”且无新日志；`--direct` exit0 约 25.4s（首段直连失败后回退扫描成功，
   name 显示未知设备）。**PASS**。
2. **subscribe 假成功**：2a00 有 notify 属性但 descs=0（无 CCCD），mcpBleOp 立即返回 changed:true，实际异步失败；
   短 UUID `2a00` 也不被订阅接受。修复：CLI 归一化短 UUID 为 `0000xxxx-0000-1000-8000-00805f9b34fb`；
   订阅/取消后等待 400ms 调 state 复核 notifySubs，无变化则 exit4，报
   `订阅状态没有变化（notifySubs 0 → 0）…可能没有 CCCD`。复测：2a00 on → exit4（之前假成功）；fff1 on → exit0，
   notifySubs 1、log 增加；fff1 off → exit0，notifySubs 0。**PASS**。
3. **read/rssi/mtu 通过**：read 2a00 → rx hex 解出 `LoRa-Kit-43151219\0`（text 是 hex dump，无纯文本字段）；
   rssi -76；mtu 250（text/--json）。`ble write` 仅验证未连接/未知特征/非法 format/writeType 等错误路径（均 exit4/2
   且状态不变），**未做真实成功写入** → 拆分保持未完成。

**首轮其它观察：** 设备重新扫描后总数会变动（33→92→98），目标可能短暂不在列表；已连接状态的 services JSON 6 个，
`2a00 read|notify descs0`、`fff1 read|write_without_response|notify descs1`。测试期间该 session 的普通 RPC
基线延迟约 3.25s（所以 connect 18.3s、subscribe 三个 RPC+400ms ≈10s 看似偏慢；属环境，不是逻辑阻塞）。
**最终：** disconnected、scanning=false、notifySubs=0、logCount=0；18160 + 52088 存活窗口可见；未写设备。

**未完成：** BLE pair、write（真实成功）、descriptor read/write 仍待做。

## 2026-12-23 · 第二十一轮（BLE write 真机成功 + descriptor 读写）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 69196 → 修复后 17772；LoRa-Kit-43151219（94:C9:60:D6:4F:5F）；未写随机数据。

**新增 2 条（write 从错误路径补齐成功路径；descriptor read/write 新实现）：PASS**

- `ble descriptor read|write` 新增 mcpBleOp 动作（invoke `ble_read_descriptor` / `ble_write_descriptor`），
  短 UUID 归一化。首轮 CLI 参数索引错位（`pos` 已不含 descriptor）：文档写法 `descriptor read <char> <desc>`
  总是 exit2，必须塞 dummy token 才工作 → 修 pos 索引后文档写法直接 PASS。
- 真机：descriptor read fff1 CCCD 00002902 → `00 00`；`ble subscribe fff1 on` → notifySubs=1、CCCD 读回 `01 00`、
  logCount+；off → notifySubs=0、CCCD `00 00`；descriptor write `00 00`（同值 no-op）→ exit0，读回 `00 00`。
- `ble write`：先 read fff1 得 hex `00`（rx text `[读取] 0xFFF0 · 0xFFF1: 00`），再
  `ble write fff1 00 --format hex --write-type without_response` → exit0，output 新增 tx
  `[发送] 0xFFF1 ← 0x00（HEX · 无响应）` 与 `[发送成功] 0x00 · 1 字节`，state 仍 connected，logCount 8。
  首轮帮助写 `with_response|without_response`，但前端只认 `write` / `write_without_response` → 已把帮助改为这两个，
  并加别名 `without_response`→`write_without_response`、`with_response`→`write`；复测别名 PASS。
- 最终：`ble disconnect` exit0，disconnected / scanning=false / notifySubs=0 / logCount=0；17772+52088 存活，
  窗口 visible/responding。耗时：短 RPC 约 1.65s（环境延迟），connect 14.0s（自动扫描），subscribe 约 5.3s。

**备注：** connect 有时首次列表尝试失败后由扫描循环兜底连上，会丢设备显示名（显示“未知设备”），地址/服务正确；
`ble write` 的 with_response 分支未在 fff1（只支持无响应）上实测。剩余 BLE：pair。

## 2026-12-23 · 第二十二轮（WSL start 有限验证）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **60160**；Ubuntu-20.04 已连续运行 **186h**、约 3.1GB — 用户长期 WSL 会话。

**实现：** 新增 `wsl.start`（`wsl.exe -d <distro> -- true`，30s 超时）、`wsl.stop`（shutdown_wsl）、
`wsl.terminal`（launch_wsl）。CLI `wsl start|stop|terminal <distro>`。

**测试结果：**

- 安全只测 `wsl start`：文本 exit0 约 187ms；`--json` `{distro:"Ubuntu-20.04",started:true}` 约 177ms；
  同一 WSL 会话 uptime 186:00:13→…→186:00:25 连续没有重启，内存约 3GB；USB 映射 2 mapped 未变。
- 无效发行版 `wsl start NoSuchDistroXYZ` → exit4 `[wsl_error] 启动 WSL 失败（退出码 Some(-1)）`（较笼统，可改进）；
  缺 distro → exit2；`--help` 列出 start/stop/terminal；`wsl stop` 缺参数 → exit2 无动作。
- **明确未调用 `wsl stop` 与 `wsl terminal`**：停止会打断用户跑了 186h 的 WSL 会话，不应测试；terminal 会额外
  打开终端窗口，当前未测。两项保持未完成（实现已写好）。开始行拆分后：79 完成 / 21 未完成。
- 最终 WSL 仍 running、uptime 连续；60160+52088 存活，窗口响应；测试未改变 WSL 状态。

## 2026-12-23 · 第二十三轮（pane list）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **81028**；初始 `pane list` 只有 main。

**新增 1 条（pane 行拆成 list/add/remove/rename）：PASS**

- `seahi pane list`：exit0 约 25–35ms；文本 `main default connected=false port=COM1 baud=115200`；
  `--json` 行 `{pane:"main", default:true, connected:false, port:"COM1", baud:115200}`，与 `serial panes` /
  `serial state main` 一致。
- 打开 WSL 页（`ui page wsl` → 返回 serial）后 pane list 出现第二行
  `{pane:"wsl", default:false, connected:false, port:"/dev/ttyACM0", baud:1500000}`（与 serial.state wsl 一致）；
  强调 wsl 行的 port/baud 是当前设置，不代表已连接。测试后配置里 monitors 有 main+wsl（`.bak` 同样），
  没确认是否本测试造成的持久化，已保留现状（未连接任何设备）。
- 错误：bare/add/remove/rename/未知 → exit2 `用法: seahi pane list（add/remove/rename 尚未实现）`；`--help` 有 pane list。
- 81028+52088 存活，窗口响应。**未实现：pane add/remove/rename 保持未完成。**

## 2026-12-23 · 第二十四轮（qcmd file mount/reload/unmount）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 42224；测前备份 config.json / config.json.bak / quick-cmds-files.json。先导出 baseline 4308B (sha 46f4…)。

**实现：**

- `qcmd.mount`（Rust）：`quick_cmd_read` 读 CLI 显式给出的路径→`quick_cmd_file_remember` 记入 allowlist→`ui_call qcmdApplyMount`。
- `qcmd.reload` → JS `qcmdReloadFileNow`：invoke `quick_cmds_read_file`（allowlist 路径）→`qcmdApplyParsed`。
- `qcmd.unmount` → JS `qcmdUnmount`：`qcmdUnmountFile`（列表保留）。
- 修复一处 CLI tail 索引错位（`qcmd file <action>` 的 action 是 tail[0]，不是 tail[1]），修后文档写法直接通过。

**结果：PASS（整行完成，81/0/22）**

- `qcmd file mount main <导出.md>`: exit0 约 830ms；返回 `{pane:main,file,encoding:utf-8,hash,groups:1,items:2,verified:true}`；
  `qcmd list` 从 source=config 变 source=file、file 指向该路径、2 条值一致。
- 外部在导出文件追加一行 `AT+TEST` → `qcmd file reload main --json` exit0（840ms）→ items=3、hash 更新、list 出现 AT+TEST；
  还原原文件后 reload → items=2、hash 回到 46f4…、值完全一致。
- 重复挂载：main 已挂 temp 时 `qcmd file mount wsl <temp>` → exit4 `[ui_error] 这个文件已经被「main」挂载了…`；wsl 保持 config/file null/0 项 未动。
- `qcmd file unmount main`：exit0 约 830ms→ `file:null changed:true groups:1 items:2`（file 字段为 null）；
  list source=config、file null、2 条 baseline 值。unmount 后 reload → exit4 `该分栏没有挂载文件`。
- 错误：缺 file exit2；不存在路径 exit4 qcmd_error（读…失败 os error 2）；无效 pane exit4 not_found；
  未知 file action exit2；--help 列出 file mount/reload/unmount。
- **备注/nit：** 已 unmount 再 unmount 状态正确但返回 `changed:true`、文本总报“已断开”；re-mount/unmount 会重生成内部 group id（值/顺序/组名/数量相同）。
- 测试结束 main 为 source=config file null 2 条 baseline。测后停止 dev 并从备份恢复 config / quick-cmds-files，以免临时 allowlist 路径与组 id 残留。

## 2026-12-23 · 第二十五轮（Node-RED dock / undock）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **46632**；先前 smoke 已 open 并 undock（open/docked false）。

**实现：** UI op `noderedDockNow`（mode dock：`nfDockRect()`→若空 reveal serial→invoke `nodered_dock(rect,force:true,maxH)`→`nfStartDockSync()`；
undock：`nfStopDockSync()`→invoke `nodered_dock(rect:null)`）；server `nodered.dock|undock`；CLI 新增 `nodered dock|undock`。

**结果：PASS（1 行完成，82/0/21）**

- baseline open/undocked；`nodered dock` exit0 29–80ms，返回 `{docked:true,rect:{x:0,y:116,width:1626,height:954}}`；
  status `docked:true state:open`；顶层 Window 枚举 Node-RED 窗口消失（真正成为子窗口），主窗口几何 1642×1115 @(563,125) 未动。
- `nodered undock` exit0 66–73ms `{docked:false}`，status docked:false、state open；顶层 Node-RED 窗口回到原 571,242 1610×945。
- 幂等/重入：已停靠再 dock 返回相同 rect；已脱离再 undock 返回 false；再 dock→true、undock→false；
  hide 后 dock exit0 53ms 会显示并停靠（state 变 open）。
- 帮助 `--help` 含 dock|undock；`nodered flows/deploy/frobnicate` exit2 仍提示 flows/deploy 尚未实现。
  额外参数被忽略仍会执行（小 nit）。
- 最终 undock→hide：`{alive:true,docked:false,state:"hidden",url:...}`，Node-RED 窗口 hidden，主窗口 46632 visible/responding，
  52088 存活。耗时：dock 29–80ms、undock 66–73ms。

**备注：** dock/undock 的 JSON 只报 `{docked,rect?}`，需用 `nodered status` 看 state/alive。flow/deploy 仍未完成。

## 2026-12-23 · 第二十六轮（pane add / remove）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 66520；先备份 config/window/quick-cmd/nodered-window 到 `%TEMP%\seahi-r25-backup`。

**实现：** UI op `paneAdd`（必要时 `mcpRevealPaneFor('serial')`→`addMonitor()`，返回新 pane/panes/extraCount）与
`paneRemove`（main/ble-mon 拒绝、只允许 extra-*/wsl、已连接拒绝、closeMonitor 后确认已删除）；server
`pane.add`/`pane.remove`；CLI `pane add` / `pane remove <pane>`。

**结果：PASS（2 行完成，84/0/19）**

- `pane add` text exit0 约 27ms：`已新增分栏：extra-2（当前分栏：main, extra-2）`，extraCount=2，extra-2 default false、
  connected false、port COM1、baud 115200；再 add → extra-3/extraCount 3。pane list 分别 2→3 行。
  main 始终 default true，窗口 1642×1115 @(563,125) 不变（窗口已 1626 宽，无需自动扩宽）。
- `pane remove extra-3 --json` → exit0 ~20ms `{pane,panes:["main","extra-2"],removed:true}`；
  remove extra-2 text → `已移除分栏：extra-2（剩余：main）`；再 remove extra-2 → exit4 not_found。
- 错误路径：remove main/ble-mon → exit4 明确拒绝；remove nope 首轮因 type-gate 顺序给出“只能移除 extra/wsl”而不是 not_found
  → 已把存在性检查移到类型检查前，复测 → exit4 `[not_found] 没有这个分栏: nope`。缺少参数 exit2；pane rename/未知 exit2
  “rename 尚未实现”；`--help` 有 pane add/remove；`pane add extra-extra` 的额外参数被忽略且确实会加 pane（小 nit，已清理）。
- 测后最终 pane list 仅 main（default true、disconnected COM1 115200），monitors main,wsl，无残留 extra；窗口响应。
  停止 dev 后从备份恢复 config/window/quick-cmd/nodered-window，避免测试写入的计数/几何残留。

## 2026-12-23 · 第二十七轮（config set / config import）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 31316（最终方案），52088 照旧；测前备份 `%TEMP%\seahi-r26b-backup`。

**实现与关键修复：**

- `config set <key> <value>`：只改**已存在**的点路径键；值先 `serde_json` 解析，失败则当字符串；
  `config import <file>` 必须是 JSON 对象。写盘前先校验/读取，出错不碰实例。
- **首版错误**：做成“停实例→写配置→detach 重启”。在 npm run dev 下旧 app 一退 watcher 进程就结束，
  detached debug app 没有 devUrl → 窗口 “Responding” 但前端永远不回 getState（5s ui_timeout）；
  config 值虽改成功但 UI 不能确认，故未标完成。修复为 CLI 写盘 → 调 UI `reloadFrontend`（location.reload）→
  轮询 getState 直到响应，**同 PID 不重启**。
- 第一次页内 reload 仍被 config 覆盖回 dark：`beforeunload` 会用旧内存状态 save_config。新增
  `window.__seahiCliConfigReloading` 标志（reloadFrontend 置位；beforeunload 在此标志下跳过保存），并清
  `_saveConfigTimer`；复测 light 真正生效。

**最终结果（26b）PASS（2 行完成，86/0/17）：**

- baseline theme dark。`config set theme light` → exit0 约 1662ms，文本“配置已更新（theme="light"），界面已重新加载生效”；
  **PID still 31316**，instance list 不变；config get/theme get/ui state 全部 light；window visible/responding，无 UI timeout。
- `--json config set theme dark` → exit0 1659ms，`{affected:'theme="dark"', path, reloaded:true}`；同 pid；theme get/ui state dark。
- `config set windowWidth 1626`（同数值）→ exit0 1639ms，值仍 1626 数值型（Int64），theme dark。
- `config export <temp>` → 3938B（sha c781704a…）；`--json config import <temp>` → exit0 1645ms
  `{affected:'import …',path,reloaded:true}`；同 pid；默认 `config get` canonical 与 before 完全一致（theme dark、themeStyle default、
  windowWidth 1626、windowHeight 1106）；UI theme/getState 响应正常，无 timeout。
- 错误前置（不动实例）：invalid key `no.such.key` → exit4 `配置中没有键`，同 pid 仍活；缺 value → exit2；
  invalid JSON → exit1（key must be a string…）；import `[]` → exit1 `必须是一个 JSON 对象`；缺文件 → exit1；
  缺 arg → exit2。全部保持 pid 31316 不变、UI 响应。
- reload 后状态：serial pane main connected false COM1 115200；qcmd main 2 items source config file null；
  ui state 完整 4098 长度；window 1642×1115 @(563,125)；31316+52088 alive。耗时：short config get ~0.83s，
  config set/import ~1.64–1.66s。**修后帮助文本“并重启生效”也已改为“写盘后页内重载生效（不重启进程）”。**

**备注：** 页内 reload 会重置未持久化的界面临时状态（与用户手动刷新页面等价）；配置已写盘。首次失败的重启方案已废弃。

## 2026-12-23 · 第二十八轮（Node-RED flows export/import/deploy）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 38764 → 修后 65748；Node-RED 侧车（admin API 可免鉴权访问，GET `/flows` v2 返回 `{flows,rev}`）；
当前 4 个节点（tab,serial rxd,function,serial txd），6900B，rev 9dc06be0…7dc6。

**实现：**

- server `nodered.flows.export`：reqwest GET `{nodered_url}flows`，header Node-RED-API-Version v2 → 返回 `{flows,rev}`；
  CLI 写 `flows` 数组为 pretty JSON。
- `flows import <file>`：接受 JSON 数组或 `{flows:[…]}` 对象；**只暂存**到
  `%APPDATA%\seahi-serial\nodered-pending-flows.json`，不触碰运行中的 Node-RED。
- `nodered deploy`：若有暂存读暂存，否则用当前 flows；GET current rev → POST `/flows` v2 +
  `Node-RED-Deployment-Type: full` body `{flows,rev}`；成功后删暂存；返回 `{deployed,flowsCount,status,response,source}`。

**结果：PASS（2 行完成，88/0/15）；测后按缺陷修了一处严格校验并复测 27b PASS：**

- 导出：text/--json exit0 约 2.45s，6900B，4 节点，返回 `{bytes,file,nodes,rev}`；直接 HTTP GET v2 对比 canonical equal=True。
- import 数组：exit0 16–25ms，pending 6900B 与基线同 hash，节点4；import 后立即 export 仍与基线同（证明未应用）。
- deploy pending：exit0 约 2.47s，source pending，flowsCount4，status200，pending 删除；export after canonical 同基线。
  无 pending 时 deploy → source current，同样成功、pending 仍不存在。`{flows:[…]}` wrapper 导入也通过；之后 deploy 成功。
- 错误：不存在文件 exit1；invalid JSON exit1；`{}`/字符串 → exit1；pending 不变。缺 file / `flows` bare / unknown → exit2；
  `--help` 列出新命令。
- **缺陷/修复：** 首版 import 只查 `isArray`，`[1,2,3]` 也 exit0 并暂存为“3 节点” →
  已补节点结构校验（每项须为 object 且 id/type 非空字符串），复测 27b：`[1,2,3]` 与 `[{"id":"x"}]` → exit1
  `流程文件格式不正确：数组元素应为带 id/type 的节点对象（未暂存）`；合法 4 节点仍 export/import/deploy 成功。
- 备注：同一内容重部署时 response.rev/后续 export rev 不涨（一直 9dc0…）—— Node-RED setFlows 对同内容不 bump getFlows rev，content canonical 一致即视为成功；
  本轮只部署同一份 flows，没有改内容测 rev 变化。
- 最终：pending absent；flows 语义等于 baseline（4 节点、同 ids）；sidecar alive URL 51790；65748+52088 存活窗口响应。
  测试中 `ui state` ~2.48s 为当时环境延迟，功能正常。

## 2026-12-23 · 第二十九轮（WSL USB auto）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **76012**；测前备份 config.config/bak；基线 wslAutoMap `{}`，USB list：5-1 `1a86:7523` COM8 mapped、
5-4 `ffff:0002` COM9 unmapped、6-1 `1a86:8010` COM15 mapped。

**实现：** `wsl.usb_auto` server op → UI op `wslUsbAuto` → `toggleAutoMap(vidpid, port, on)`（与界面复选框同一条路，
配置走 _wslAutoMap + scheduleConfigSave 500ms + updateAutoMapPolling）；CLI 先 `wsl.usb_list` 按 busid 找 vidpid/port。

**结果：PASS（1 行完成，89/0/14）：**

- `wsl usb auto 5-1 on` text exit0 约 257ms → `USB 5-1（1a86:7523 / COM8）自动映射：开`；1s 后 config wslAutoMap
  = `{"1a86:7523":"COM8"}`；USB 状态保持 5-1 mapped、5-4 unmapped、6-1 mapped（5-4 未触碰，避免自动映射它）。
- off → exit0 251ms，自动映射关；1s 后 config `{}`；`--json` on/off 返回 `{autoMap,on,port,vidpid}` 匹配。
- 6-1 也验证通用性：on → `{"1a86:8010":"COM15"}`，off → `{}`；USB 状态不变。
- 错误：不存在 busid 99-99 → exit4 `没有找到 USB 设备 busid=99-99`；缺 busid/state 或非法 state → exit2 usage；
  `wsl usb` bare/unknown → exit2（usage 说 bind/attach/detach 尚未实现）；`--help` 有 auto。
- 最终 wslAutoMap `{}`（已等配置防抖）；完整 USB 列表 canonical 与 baseline 相同；76012+52088 存活，
  窗口 Responding=True。耗时：auto on/off 249–273ms，错误 19–272ms。

**未做：** WSL USB bind / unbind / attach / detach 仍需权限与改变真实设备映射，保持未完成。

## 2026-12-23 · 第三十轮（ADB shell open/write/read/resize/close）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **28044** + **Android 模拟器 Pixel_10a**（`emulator-5554` state=device）；52088 照旧。
（启动 emulator 可见窗口，未用 -no-window；测后关闭。）

**实现：**

- server `adb.call` 允许 `openShell/shellWrite/shellResize/closeShell` → `ui_call(app,"adb",…)` 复用 `mcpAdbOp`
  （openShell 会显示 ADB 页、建 xterm、开 PTY）；openShell 桥超时 20s，其余 10s。
- CLI `adb shell open|write|read|resize|close`：
  - open `--serial` 可选（不传由 mcpAdbOp 选第一台 ready）；
  - write 把文本中的字面 `\n`/`\r`/`\t` 转义（也接受真实换行）；空数据 exit2；
  - read 走 `log.tail name=adb:rx`（不是 mcp read；`--lines`1..2000 默认200、`--since`、`--follow`、`--interval`≥50 默认250）；
    text 原样输出各块 `text`，--json 每页紧凑 JSON；follow 按 nextSinceSeq 增量；
  - resize/close 调对应 mcpAdbOp。

**结果：PASS（5 行完成，94/0/9）：**

- open `--serial emulator-5554` → exit0 1747ms `ADB shell 已打开：emulator-5554（212x67）`；已开时无 serial re-open 96ms
  `{serial,opened:true,cols:212,rows:67,note:"本来就开着这个设备的 shell，没有重复打开"}`。
- write `'echo SEAHI_R29_A1\n'` → exit0 32ms，写入18字节；1s 后 `read --json --lines 30` 返回 returned13/nextSinceSeq13，
  输出含 `SEAHI_R29_A1`（rx 块。注：一个块中出现了命令尾部 `cho…`，但整条命令已执行；raw text 含 ANSI/CR/escape）。
  实际换行的命令也执行成功。`--lines`/`--since 13` 返回精确新 seq 14–15。
- `read --follow --lines5 --interval150` 后台运行，写第二条 marker 后 ~200ms 出现在输出；Stop-Job 后无残留 follow 进程。
- `resize --json 100 30` → exit0 33ms 返回 {serial,cols:100,rows:30,note}；之后写 `stty size` 输出 `30 100`（未观察到被 reset）。
  cols/rows 0/1 → exit4 invalid `cols / rows 都要是 >= 2 的整数`；非数字/缺参 exit2。
- close --json → `{closed:true,opened:false,serial:"emulator-5554"}`；再次 close exit0 文案“本来就没有打开的 ADB shell 会话”；
  close 后 write/resize → exit4 `还没开 ADB shell 会话：先 adb_open_shell`。
- 错 serial → exit4 `[invalid_params] 没有 no-such 这台可用设备（可选：emulator-5554）`；bare/unknown shell action → exit2 用法；
  `--lines 0` exit2、`--since abc` exit2、`--interval10` exit2；`--help` 列出全部。
- **注意：** close 后 `read` 仍能读 adb:rx 历史（LogHub 通道保留）— 消费者需自己确认会话是否还开；raw text 有终端控制序列，--json更干净；
  follow 无内置上限/停止（Ctrl+C/任务停止）。
- 最终 shell closed；模拟器 emulator-5554 仍 device（未关），28044+52088 存活窗口响应。之后已关闭 emulator。

## 2026-12-23 · 第三十一轮（WSL terminal）

**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **58932**；Ubuntu-20.04 已连续运行 186h，WSL 会话未重启；测前无 WindowsTerminal 进程。

**结果：PASS（1 行完成，95/0/8）**

- 我 smoke：`wsl terminal Ubuntu-20.04` exit0 727ms，新 WindowsTerminal PID 68220 出现（启动前没有 WT）。
  窗口实际标题是 shell 提示符 `seahi@DESKTOP-SS49V6F: ~`（初次检测时可能空白），不是字面发行版名；
  CommandLine 确认 `wt.exe -p Ubuntu-20.04 … wsl.exe -d Ubuntu-20.04`；子 OpenConsole 83528。
- 子智能体先关闭 68220，再独立运行 `wsl terminal Ubuntu-20.04` → exit0 329ms，新 WindowsTerminal PID 7008，
  100ms 内出现，700ms 后标题 `seahi@DESKTOP-SS49V6F: ~`，Responding=true，OpenConsole 76424；WSL uptime 连续 43:30→45。
- 关闭新窗口 7008 后 200ms WT=0/OpenConsole=0；WSL 仍 running（uptime 43:49/52，同 186h 会话），
  未调用过 `wsl stop`。
- `wsl terminal NoSuchDistroXYZ` → exit4 158ms `[wsl_error] WSL 里没有名为…的发行版（当前可用：Ubuntu-20.04）`，不弹窗口；
  `wsl terminal` 缺参数 → exit2 29ms；`--help` 有行。
- 最终无 WindowsTerminal/OpenConsole；58932+52088 存活、窗口响应。**剩余 wsl stop 仍未测（长期会话）。**

## 2026-12-23 · 第三十二轮（pane rename + reload race 修复）
**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 67976 → 修后 74320；测前备份 config 到 `%TEMP%\seahi-r31-backup`。

**实现：**
- UI op `paneRename`：校验 pane 有效 / name trim 非空 / ≤40 字符；写 monitors[mid].paneName，更新 pane DOM title 和 data-pane-name，scheduleConfigSave。
- 持久化：collectConfig（inline 循环）与 collectConfigForMonitor 都写 paneName；applyMonitorConfig 重载时恢复 paneName 与 DOM title。
- UI op paneNames 返回所有 mid→name；CLI pane list 行增加 `name` 字段/文本列；CLI pane rename <pane> <name>（name 支持空格，rest 余下 join）。
- **顺带修 reload race：** 首轮发现 `config set` 后立即 rename 会被 pending reload 覆盖（旧页面在150ms延迟内先答应 getState → CLI 假成功）。改为 reloadFrontend 生成 token 写 sessionStorage+window，页面脚本启动时读回；新增 reloadProbe；CLI config set/import 轮询到 reloadProbe token 等于新 token 才返回。验证后 config set/import 恢复 ~1.64–1.67s 且立即 rename 持久。

**结果：PASS（96/0/7）**
- `pane rename main "Main Port R31"` exit0 约30ms → 文本 `已重命名分栏：main → Main Port R31`；pane list json name 精确带空格，text 显示 name；等待后 config get monitors.main.paneName 一致。
- 触发 reload（`config set theme dark`）后 pane list name 仍保留；中英文名字都通过；重命名后 config 写入 paneName。
- 31b 复测：`config set theme dark` 1666ms（现在真的等重载）→ 立即 rename RaceFixed R31 → 1.2s/再1s 后均保持此名，config paneName 一致；windowWidth 与 config import 两种 reload 后同样不丢；无 race。
- 错误：空名/缺 name → exit2；41 字符 → exit4 `分栏名称最长 40 字符`；无效 pane → exit4 not_found；未知子命令 exit2；--help 有 rename。
- 最终 paneName 恢复 测试主串口2，theme dark；pane list main default true connected false COM1 115200；74320+52088 alive window responding。测试后已停止 dev 并计划恢复 config 预测试备份。

## 2026-12-23 · 第三十三轮（update download）
**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **63796**；当前/最新版本 0.6.5；%TEMP%\seahi-serial-update 已有旧 0.6.3/0.6.4 exe + 0.6.5 msi（未动）。

**实现：**
- server `update.download {force}`：先 `check_update`；有更新且 url → 走 `crate::download_update`（原来 UI 下载校验、临时目录、SHA/大小);
  没有更新且无 `--force` → `no_update` exit4；`--force` 时 GET GitHub releases/latest，选当前 arch 的 Setup exe
  （否则 msi），取 digest/size，写入 `UPDATE_INFO_CACHE` 后调用同一 `download_update`。返回 {path,version,currentVersion,arch,forced,hasUpdate}。
- CLI `update download [--force]`；update install 仍 exit2 尚未实现；help 更新。

**结果：PASS（97/0/6）：**
- `update check` has_update=false current 0.6.5 latest v0.6.5 arch x64；`update download` 无 force → exit4 270ms
  `[no_update] 已是最新版本；没有可下载的更新（可用 --force 重新下载当前最新安装包）`，目标文件 mtime/hash/目录/config 均未变。
- `update download --force`：前两次 exit4 34669ms/21549ms 网络 `下载失败: error sending request for url`（文件未改；HEAD 200/44,486,061）；
  第3次（--json）成功 exit0 4679ms，随后 text 再成功 4273ms。路径
  `%TEMP%\seahi-serial-update\Seahi-Serial-Setup-0.6.5-x64.exe`，大小 44,486,061B，
  SHA256 aebb5e03…e8d838 = GitHub asset digest（后端校验通过），覆盖重下正常，其它 3 个旧文件未动。
- `--json` 输出 `{arch,currentVersion:"0.6.5",forced:true,hasUpdate:false,path,version:"v0.6.5"}`；`--force` 文本成功提示。
- `update install` → exit2 126ms 用法（install 尚未实现）；`update` bare/unknown → exit2；`--help` 有 download。
  小 nit：`update download --bogus` 被忽略、仍按无 force 执行（exit4 no_update，文件未变）。
- Final：删除下载的 exe；config sha 与 baseline 同；63796+52088 alive window responding。
  网络偶发时下载会失败（reqwest 具体原因不显示），可重试；成功 4.3–4.7s，无进度输出。

## 2026-12-23 · 第三十四轮（BLE pair）
**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 68920 → 修后 80216；扫描到 LoRa-Kit，Windows PnP 已有已配对 ai-thinker。

**实现：**
- UI op mcpBleOp action `pair` → `invoke('ble_pair',{address})`；bridge 允许 pair、timeout 130s。
- CLI `ble pair <addr> [--yes]`；`--yes` 设置 `window.__seahiCliPairAutoAccept`；事件监听保持原样（满足前端断言正则），
  auto-confirm 放在 `showBlePairDialog` 顶部：ConfirmOnly(confirm) 自动 `ble_pair_respond accept:true`。
  首次把逻辑插在事件 listener 里导致前端断言 1 条 FAIL（正则要求 listener 首行 showBlePairDialog(ev&&ev.payload)），
  挪到 dialog 内后 `gen_ble_preview.js` 2105 passed。
- 后端修复：`ble_pair_inner` 原来只把 status==Paired 当成功；对已知已配对 ai-thinker，PairAsync 返回 status 3
  AlreadyPaired 却判 false。改为 `Paired | AlreadyPaired` 都成功。

**结果：PASS（98/0/5）**
- 未配对 LoRa-Kit 94:C9:60:D6:4F:5F `pair --yes` → exit4 约31.6s `{paired:false}`；app log `DevicePairingResultStatus(19)`
  （设备不支持配对）——非命令 bug，已记录。
- 已配对 ai-thinker A4:C1:38:7F:47:40 `pair --yes --json` 修前 log status 3 但返回 false；修后 dev 80216 → exit0 30896ms
  `{addr:"A4:C1:38:7F:47:40",paired:true}`，log `DevicePairingResultStatus(3)`；状态 scanning=false connected=false。
- 无效地址 `pair zzz --yes` → exit4 0.84s `[ui_error] BLE 配对失败: 蓝牙地址格式不正确`；缺地址 → exit2 22ms；
  `--help` 有 ble pair。
- **限制：** 本轮未能测试新的未配对设备成功配对（LoRa-Kit 不支持，其他未知未连）；`--yes` 的 ConfirmOnly 自动确认路径
  没有被实际触发（已配对设备直接 status3）。命令合同/AlreadyPaired 成功路径/错误路径已实测。
- 最终无连接、scanning=false；80216+52088 alive window responding。

## 2026-12-23 · 第三十五轮（WSL USB attach / detach）
**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev **31172**；WSL Ubuntu-20.04 连续运行 187h；USB 5-1 mapped、5-4 Shared/unmapped、6-1 mapped。

**实现：**
- server `wsl.usb_attach`：先校验 busid 格式；调用 `attach_port_to_wsl(busid, distro, authorized=false)`（与界面同一路），若 needsApproval → 返回 `needs_approval` 错误，不自行弹 UAC；成功序列化 MapWslOutcome。
- `wsl.usb_detach`：调用 `detach_port_from_wsl(busid)`（普通权限 usbipd detach 成功路径）。
- CLI `wsl usb attach <busid> [--distro <name>]` / `wsl usb detach <busid>`；非法 busid exit4、缺参 exit2、帮助补齐。

**结果：PASS（2 行完成，100/0/3）**
- 基线 5-4 Shared/unmapped。`wsl usb attach 5-4 --json` → exit0 1462ms `{needsApproval:false, busid:"5-4", message:"已将 5-4 (busid: 5-4) 映射到 WSL", name:"", port:""}`；
  list 500ms 后 5-4 mapped，wslPath `/dev/ttyACM1`、wslSerial `AXK-MV1-0001`；usbipd 5-4 Attached；WSL uptime 连续。
- `wsl usb detach 5-4` → exit0 98ms `已断开 5-4 的WSL映射`；list 5-4 unmapped 无 wslPath/wslSerial，5-1/6-1 仍 mapped；usbipd 5-4 回 Shared。
- 带 `--distro Ubuntu-20.04` 再 attach 成功（1510ms）→ mapped；detach 92ms → unmapped。
- 错误：`attach abc`/`detach abc` → exit4 `[invalid_params] busid 格式应为 数字-数字，如 1-4`；缺 busid → exit2；
  未知 usb action → exit2 usage（bind/unbind 尚未实现）；`--help` 有 attach/detach。
- 最终完整 USB JSON canonical 与 baseline 相同（5-1 mapped，5-4 unmapped，6-1 mapped），usbipd Shared 保持；WSL uptime 连续 187:06:42→…→187:07:10；
  31172+52088 alive window responding。nit：attach 返回的 name/port 空串（list 知道名/COM9）；其余 clean。
  attach 1.46–1.51s、detach 92–98ms。

## 2026-12-23 · 第三十六轮（update install）
**测试者：** 独立子智能体 `cli-tester-1`  
**环境：** dev 79976（测后应用按设计退出，52088 仍存活）。
**安全措施：** 未运行任何真实安装包；编译了一个无害 stub（C# exe，只写 marker+退出）放在受控目录 `%TEMP%\seahi-serial-update\seahi-cli-install-stub.exe`，测后删除。

**实现：**
- server `update.install {filePath}`：起线程调真实 `crate::install_update(app, path)`（校验 canonical 在 `%TEMP%\seahi-serial-update\` 内、扩展名 exe/msi；成功后 spawn 安装器、emit save、等600ms、process::exit(0)）。等待 300ms 若线程已返回 Err 则把错误回传；超时视为已启动 → `{started:true,path}`。
- CLI `update install [file]`：无 file 读 `%APPDATA%\seahi-serial\cli-update-last-path.txt`（update download 成功时写入）；无则 exit2；成功打印“安装程序已启动，应用即将退出…”。help 更新。

**结果：PASS（101/0/2）**
- 无参数（无 state）→ exit2 52ms `还没有更新安装包：先 seahi update download，或 seahi update install <file>`；实例仍活。
- 外部路径 `C:\Windows\notepad.exe` → exit4 1647ms `[update_error] 安装包路径不在受控目录内，已拒绝执行`；实例仍活。
- 受控目录内 `.txt` → exit4 1655ms `安装包扩展名不合法，已拒绝执行`；测试文件已删。
- `update frobnicate` → exit2 21ms 用法；`--help` 列 `seahi update install [file] 启动安装程序并退出应用（默认用最近下载的包）`。
- **成功路径**（stub）`update install <stub>` → exit0 1959ms stdout 提示；stub marker 新写入（时间戳 13:10:39），
  79976 在 CLI 返回后约 300ms 退出；随后 instance list `[]`，仅 52088 alive；stub sha 未变、真实 0.6.x 安装包未触碰。
- 说明：CLI 返回早于应用退出（正常）；默认 state-file 路径的成功路径未单独实测（测时无 last path、未想真下载；代码保存/读取已在同轮实现）；
  退出后 instance JSON 文件残留（原行为）。最终 dev 实例已退出（未清理残留文件由主智能体处理）。

## 2026-12-23 · 第三十七轮（WSL USB bind / unbind — 受管理员权限阻断）
**测试者：** 独立子智能体 `cli-tester-1`（无 dev 实例，只有 52088）

**实现：** `seahi wsl usb bind|unbind <busid>` 直接运行 `usbipd bind|unbind --busid <busid>`（busid digits-digits 校验）；
成功 exit0（text 输出或 --json `{busid,action,success,output}`），失败 exit4 并原样打印 usbipd 错误，含
administrator 时追加“需要管理员权限：请在以管理员身份运行的终端中执行本命令”。

**结果（可测路径 PASS；成功 unbind 未验证 → 行保持 ⬜，101/0/2）：**
- `wsl usb bind 5-4`（已 Shared）→ exit0 72ms `usbipd: info: Device with busid '5-4' was already shared.`；
  `--json` → `{action:"bind",busid:"5-4",success:true,output:"…already shared."}`；5-4 仍 Shared。只测了幂等 bind。
- `wsl usb unbind 5-4` → exit4 117ms stderr `usbipd unbind 失败（exit Some(3)）: usbipd: error: Access denied; this operation requires administrator privileges.`
  + 管理员提示；usbipd 状态仍 5-1 Attached / 5-4 Shared / 6-1 Attached，未尝试提权/UAC。
- `bind abc`/`unbind abc` → exit2 `[invalid_params] busid 格式应为 数字-数字，如 1-4`；缺 busid → exit2 用法；
  unknown usb action → exit2 用法（不再说尚未实现）；`--help` 列出 bind/unbind 并注明需管理员。
- 命令不需要 --instance/控制通道（纯 usbipd 调用）。无 dev 实例；52088 存活。

**仍阻断：** 真正 `unbind` 取消共享（以及 bind 一台未共享设备）需要管理员权限；本会话是 Medium/非提升，
不可自动批准 UAC。加上 `wsl stop` 会终止已运行 187h 且内含 dockerd/容器/httpd 的用户长期会话——
这两项在当前环境不可安全实测，故最终 101 完成 / 2 未完成。

## 2026-12-23 · 第三十八轮（非清单阻塞项的质量修补）
**测试者：** 独立子智能体 `cli-tester-1`；dev **37212**；52088 照旧。

用户问“除了这两，还有没有其他可以测试的”。清单 101 个已完成项之外，把之前记录但未修的边界问题补上：

- **`ui set` 领域校验**：对路径以 `.baudRate` 结尾的值要求有限整数 110..4000000，否则 item 失败且不调用写；
  单目标失败仍 `ok:false`，CLI exit4 `[ui_error] 波特率必须是 110..4000000 的整数（当前值未写入）`，当前值保留。
  复测：999999999、109、4000001、abc、115200.5 全 exit4（27–72ms），ui get/config/serial state 都仍 115200；
  边界 110、4000000 与普通 57600 成功，最终恢复 115200 且 config 同步。前端断言 2105 passed，cargo test 309 passed。
- **`ui click` 语义**：帮助现在明写“等价 ui set true（不是取反；关闭开关用 ui set <path> false）”。
  行为未改（与 MCP ui_click 一致的既有语义）。
- **`update download --bogus`**（含 `--bogus --force`）现在 exit2 `未知选项 --bogus（只支持 --force）`（22–52ms），
  不发起网络/下载调用，temp 目录不变；之前是静默忽略。`--help` 列出 download [--force]。
- 其他记录中的 nit 仍未改：`qcmd loop stop` 在途一拍（前端既有发送/停止异步边界）、部分命令额外参数被忽略、
  `doctor` 无效实例 exit0、`wsl usb attach` name/port 空等。这些是已记录的小行为，不影响 101 个清单项的通过证据。
- 最终：baud 115200（get/config/serial state 一致）、theme dark/default；37212+52088 alive，窗口 Responding。
  说明：这一轮没有改变 101/103 清单计数；两个环境阻断项（wsl stop / usb bind-unbind）仍在。

## 2026-12-23 · 第三十九轮（WSL 空闲：wsl stop 成功 + 修复超时/错误文本）
**用户告知 WSL 任务已空闲，授权可终止。测试者：** `cli-tester-1`。dev 65028 → 修后 76560 → 71352；52088 照旧。

**首测发现 bug：** `wsl stop Ubuntu-20.04` 真实停止成功，但 `shutdown_wsl` 里 `run_output_timeout(...,5000)` 太短：
两次均 exit4 `[wsl_error] 关闭 WSL 发行版超时`（~5.1s），状态在约 6.2s 后才显示 Stopped；之后 `wsl start` 已能恢复
（exit0 约4–8s，Running + echo alive，USB baseline 自动恢复）。另 `wsl stop NoSuchDistroXYZ` 错误文本空白：
WSL 的 UTF-16LE not-found 错误写 stdout（258B），stderr 为空，旧代码只读 stderr 且 UTF-8 解码。

**修复：**
- `shutdown_wsl` `-t` 超时 5000→30000ms（实测完整 stop ~12.1s）。
- 失败时 stderr/stdout 都用 `decode_wsl_output` 解码并取非空。

**复测（76560）PASS：**
- `--json wsl stop Ubuntu-20.04` exit0 **12105ms** `{distro:"Ubuntu-20.04",stopped:true}`；紧接 `wsl distros --json` running=false/uptime ""/mem0，`wsl -l -v` Stopped；
  USB 期间全 unmapped。`wsl start Ubuntu-20.04` exit0 4167ms → running true（poll ~1.3s），`wsl -d ... -- echo alive` → alive，USB canonical 回 baseline
  (5-1 mapped/5-4 unmapped/6-1 mapped)。
- text stop 12104ms `已关闭 WSL 发行版…`；text start 4121ms → running。两次停止/恢复都成功。
- 无效 distro：修前 exit4 `关闭 WSL 发行版失败:` 空；71352 上修复后 exit4 ~1.7s，文本/--json 均显示
  `关闭 WSL 发行版失败: 不存在具有所提供名称的分发。 错误代码： Wsl/Service/WSL_E_DISTRO_NOT_FOUND …`；WSL 仍 Running。
- 说明：WSL2 VM 的 uptime 在 stop/start 后没有归零（继续 188:23:47→…→188:26:29；是同一 VM 时钟，不是没停——`wsl -l -v` 确实 Stopped 后恢复 Running）。
- 最终：WSL Running、USB baseline、71352+52088 alive、窗口 Responding。**wsl stop 行完成：102/103；仅剩 wsl usb bind/unbind 需管理员成功路径。**

## 2026-12-23 · 第四十轮（管理员 PowerShell 实测 wsl usb unbind/bind — 103/103）
**用户：** 桌面打开了管理员 Windows PowerShell（High Mandatory Level）。**CUA 受权限边界限制只能截图、不能向提权窗口输入**，因此主智能体写了临时脚本 `%TEMP%\seahi-admin-usb-test.ps1`，由用户在管理员窗口执行；测试者 `cli-tester-1` 复核结果文件与独立状态。

**证据：** `%TEMP%\seahi-admin-usb-result.txt`：
- `ADMIN_GROUP: Mandatory Label\High Mandatory Level … S-1-16-12288`
- `BEFORE: 5-4 … Shared`
- `UNBIND exit=0`（`seahi wsl usb unbind 5-4` 成功文本；PowerShell 5.1 取管道中文有 mojibake，但 exit code 与状态明确）
- `AFTER_UNBIND: 5-4 … Not shared`
- `BIND exit=0`（`seahi wsl usb bind 5-4` 成功文本）
- `AFTER_BIND: 5-4 … Shared`；`DONE`
- 复核：独立 `usbipd list`：5-1 Attached，5-4 **Shared**，6-1 Attached。非管理员重试 `seahi wsl usb unbind 5-4` → exit4 87ms Access denied + 管理员提示，状态仍 Shared。无 dev 实例，仅 52088 alive。
- 结论：`wsl usb bind/unbind` 成功路径（unshare→re-share）实测 PASS✅。**清单 103/103 完成，0 未完成。** 后续只做最终 `npm run dev` 验收整理。

## 2026-12-23 · 最终验收（npm run dev 实例 61280，非破坏性 smoke）
**测试者：** `cli-tester-1`（独立）；**用户**结束了前一条管理员权限阻断。

- `npm run dev` 最终实例 **61280**；`instance list` 只列 61280；instances 目录仅 61280.json；窗口 `Seahi Serial` visible=True/iconic=False/responding=True；52088 alive。
- 全部 exit0 并对照：`app info --json`（0.6.5 debug x86_64 windows，36ms）→ `SeaHi Serial`；`serial ports --json` 2 个 (COM1,COM9)；`pane list --json` main only（default true/connected false/COM1/115200）；`qcmd list main --json` 2 items/source config；`ui state --section theme` dark/default；`wsl distros --json` Ubuntu running（188:34:31）；`wsl usb list --json` baseline 5-1 mapped/5-4 unmapped/6-1 mapped；`adb devices --json` `[]`；`ble state --json` disconnected/scanning false；`nodered status --json` alive true/docked false/state closed；`doctor` 743ms 与直接查询结果一致（串口2、WSL1 running、USB3/2 mapped、adb found1.0.41、ADB设备0、live1）。
- 文档核对：`doc/CLI.md` 进度 **103 条已完成 / 0 部分 / 0 未完成**；状态列统计 103 行全部 ✅（0 ⬜/0 ◐/0🧪）；最后 `wsl usb bind/unbind` 行✅；第四十轮管理员证据已入日志。
- 已知非阻断小 nit 仍见日志（qcmd loop stop 已发一拍、部分额外参数忽略、doctor 无效实例 exit0、attach 返回 name/port 空等）；不影响本清单完成判定。
- **最终验收 PASS**；`cargo test` 309 passed / 0 failed / 1 ignored，前端断言 2105 passed。测后停止 dev 实例并清理临时文件。
- **2026-12-23 后续：** 四名子智能体完成只读完整功能评审 + SWOT，发现多个 P1 缺陷与证据缺口（`update install` 默认路径未保存、参数/确认门 fail-open、`workflow events` 共享队列、config 双写、release 无 CLI 等）。详见 [`CLI_FUNCTIONAL_REVIEW_SWOT.md`](./CLI_FUNCTIONAL_REVIEW_SWOT.md)。上面的最终 smoke 只覆盖读取/基线状态，**不能作为发布验收或全部合同通过**。

## 2026-12-23 · 第四十一轮（Node-RED flow 级 CRUD + attach/detach 别名）
**测试者：** `cli-tester-1`；dev **71704**；安装版注意：原先 52088 已不在，现为 **80464**（未触碰）。Node-RED 5.0.10 `/flow` API 已接入。

**实现：** cli_control 新增 `nodered.flow.get/create/update/delete`，调用 Node-RED 5 admin API：
`GET /flow/:id`、`POST /flow`、`PUT /flow/:id`、`DELETE /flow/:id`（id 白名单 `[A-Za-z0-9_.-]`/global；body 必须对象，
create 需 nodes 数组且每项 id/type 非空，update(body.id 若给需等于路径、必须 nodes 数组)；删除必须 `--yes`，global 不可删）。
CLI 新增 `nodered flow get|create|update|delete`；另加 `nodered attach`=`dock` 与 `nodered detach`=`undock`。
帮助加画布说明：open 打开画布；undock/detach 脱离主窗口；dock/attach 嵌回。

**结果 PASS（新增 4 行 ✅，清单 107 行）：**
- `nodered status` 基线 closed/docked:false/alive:true。`nodered open --json` exit0 1613ms → state open（真实画布窗口可见）；
  `nodered detach` 64ms → docked:false；`attach` 64ms → `{docked:true,rect:{x:0,y:116,width:2560,height:1287}}`；
  `undock` 64ms → docked:false；`dock` 60ms → docked:true；`hide` 30ms → hidden/docked:true。
  （open 的旧 result 里 `shouldDock:true` 与 immediate status docked:false 有瞬态差异，未阻断；test 终态 hidden/docked true。）
- `flow get 9bdb63cf689c9277` exit0 33ms：label `manifest-fixture Node-RED`，3 nodes 全 `z=old tab`；`flow get global` exit0 40ms 返回 `{id:"global"}`。
- create（1 comment node；文件里给 id=`r41-supplied-id`）exit0 35ms → `{created:true,id:"7d3894f712f9651b",label:"CLI-NR-FLOW-TEST-R41",nodeCount:1,status:200}`：**服务器分配新 id**，节点 `z` 改为新 id，x140/y100；export 6 nodes 含新 tab。
- update 成 changed label、2 comment nodes/coords：exit0 36ms → `{id,label:"CLI-NR-FLOW-TEST-R41 UPDATED",nodeCount:2,status:200,updated:true}`；get/export 都反映 2 nodes z=newId x260/480 y120/180。export 7 nodes。
- 错误：坏 JSON exit1 55ms；缺文件 exit1 22ms；create 缺 nodes exit4 24ms；get/update 不存在 exit4 26/25ms `[nodered_not_found] …404`；
  invalid id `bad/id` exit4 23–30ms `[invalid_params] flow id 格式不正确…`；update body.id mismatch exit4 52ms；update 缺 nodes exit4 25ms；
  delete global exit4；delete 无 --yes exit2 20ms 且 flow 未改；缺 arg exit2 20–32ms；`--help` 列 flow get/create/update/delete、attach/detach。
- delete temp flow `--yes --json` exit0 35ms `{deleted:true,id:"7d3894f712f9651b",status:204}`；get deleted exit4 46ms 404；
- 最终 flows export 4 nodes 6900B sha `4c561a88…a8e3279` 与 baseline 逐字节/canonical identical（ids 同基线，rev 回 `9dc06be0…`）；pending 不存在，temp 清理。
  最终 Node-RED hidden/docked:true/alive:true；71704 可见 responding；安装版 80464 alive/Responding（旧 52088 已被用户换掉）。
- 说明：这 4 个 flow CRUD 只测 JSON/HTTP 层成功路径与错误路径；未检验更新画布上立即可视、未改 Node-RED UI 内部；此前功能评审的 P1（安全/确认/测试等）仍未修。

## 2026-12-23 · 第四十二轮（补充测试 A：update install 默认路径修复 + 复现评审参数缺陷）
**测试者：** `cli-tester-1`；dev 63536；安装版 80464/52088 均已被用户关闭（未触碰）。

**修：** 把 `cli-update-last-path.txt` 的写盘从误放的 `log cache list` 分支移到 `update download` 成功分支。

- 初测网络 403 rate limit（200ms exit4，remaining 0），等 reset 后重试 exit0 5274ms，下载 44,486,061B sha aebb…e8d838；state 文件出现且内容 == 返回 path（86B 路径）；63536 alive。
- **默认路径成功链 PASS：** 把 state 内容换成无害 stub 路径后 `seahi update install`（无 file）exit0 340ms → 启动提示，marker 新写入，63536 约 300ms 后退出；`instance list` 空；没运行真安装器。测后 state/stub/marker/installer/备份全部清理，52088/80464 不存在。
- **评审参数问题复现（当时 FAIL）：**
  - `update download --force=false --json` → exit0 3685ms、`forced:true`、installer mtime 改了：false 被当 true 并实际重下载。
  - `workflow run main 9999 --yes=false` → exit4 not_found（进 RPC）；无 flag → exit2 危险提示。说明 false 被当确认。
  - `serial send main AT --dry-run`（未连接）→ exit4 ui_error 未连接（进 RPC），不是 exit2 未知选项；未发送（tx 0）。
  - `serial open main` 后 `serial send main --hex 30 31 --json` → exit0 `data:"31"` bytes2，tx 仅 `HEX: 31`：`--hex` 吞了 30，只发 31。随后 close 恢复。
- 说明：这些 FAIL 与四角色评审的静态发现一致，已作为后续修复的测试依据。

## 2026-12-23 · 第四十三轮（补充测试 A2：boolean/hex 解析修复复测）
**测试者：** `cli-tester-1`；dev **29560**（`npm run dev`）。
**修：** `split_opts` 对布尔 flag（yes/confirm/force/follow/regex/case-sensitive/direct/hex）的后继 token 仅在它是布尔字面量（on/off/true/false/0/1/yes/no）时才当值；等号写法保留值。新增 `HashMap.flag()`（parse_switch）替换所有布尔 contains_key。
**结果：**
- `workflow run main 9999 --yes=false` → exit2 88ms 危险确认提示（修复）；`--confirm=false`/`--confirm false`/`--yes=0` 均 exit2；--yes=true/1 到 RPC → exit4 not_found（安全，9999 不存在）。✅
- `update download --force=false --json` → exit4 1894ms `[no_update]`；state 仍不存在、download dir 3 个原文件不变（不下载）。✅
- `serial open main` 后 `serial send main --hex 30 31 --json` exit0 → `data:"30 31"`, mode hex, tx `HEX: 30 31`；`serial send main 41 42 --hex --json` → tx seq2 `HEX: 41 42`；serial close 恢复 disconnected。**hex 修复 PASS。** nit：返回 `bytes:5` 是原文字符串长度（"30 31"），不是实际 2 字节（既有语义）。
- `serial read main --follow=false --lines 1` exit0 1651ms 立即返回（不再真 follow）。✅
- qcmd 回归：`qcmd add main --value "41 42" --hex on --seq 0 --timeout-ms 0` **不带 --group → exit4 `group 不认得`**（单独问题）；加 `--group 0` exit0 → 新 item hex=true；remove 后 qcmd 2 items raw 等于 baseline。结论：--hex on 修复有效，但 qcmd add 省略 group 的既有默认缺失仍待修。
- 旧 FAIL：`serial send main AT --dry-run` 仍 exit4 ui_error（进 RPC 未被拒；未发送），未知选项全局拒绝仍未修。
- final：29560 visible/responding，main disconnected 115200/COM1，qcmd 2 items restored，workflow 0 rules，update state 不存在，temp 干净。

## 2026-12-23 · 第四十四轮（补充测试 A3：qcmd 默认组 + serial send 未知选项）
**测试者：** `cli-tester-1`；dev **70864**（watcher 重启）。
**修：** `cmd_qcmd_add` 无 `--group` 默认 `group=0`；`cmd_serial_send` 仅允许 `--hex`/`--line-ending`，其它选项 exit2 在 RPC 前拒绝。
**结果 PASS：**
- 基线 qcmd 2 items。`qcmd add main --value "41 42" --hex on --seq 0 --timeout-ms 0`（不带 --group）→ exit0 3271ms `{group:"循环 1",groupIndex:0,index:2,itemIndex:2,applied:["value","seq","timeoutMs","hex"]}`；list 3 items，新 index2 hex=true seq0 timeout0。`qcmd remove main 2 --json` → exit0 3267ms，remaining 2，raw 同 baseline。✅
- `serial send main AT --dry-run` disconnected → exit2 69ms `未知选项 --dry-run（serial send 支持 --hex / --line-ending）`；前后 isConnected=false、outputBytes=0、tx0 无发送。✅
- 回归：`serial open main` (3422ms) → `serial send main --hex 30 31 --json` exit0 3269ms data"30 31" → tx `HEX: 30 31` → close 3443ms disconnected。✅
- 最终：only 70864 alive/responding；qcmd baseline 2 items；52088/80464 false；serial state COM1/115200 恢复，output 中留一条测试发送（正常）。`serial send.bytes` 仍 5（raw string 长）nit。

## 2026-12-23 · 第四十五轮（修一批“未修”后子智能体补充测试 B）
**测试者：** `cli-tester-1`；dev **79424**。
**本轮代码：** serial send.bytes 改按实际编码算；serial open 已连接新 port/baud 冲突报错；workflow.events 改读 LogHub per-pane 日志（不碰前端队列）；
config set/import 前 `flushConfig` + 临时文件原子替换 + reload 失败/超时尝试回滚；`ble cts` 只接受 ASCII hex（修 emoji 字节切片 panic）；
BLE pair 自动确认改 per-address 一次性 ticket 且按对象身份清理；陈旧 default 自动清除/回退；LogHub total 与 channel 同锁会计；
控制通道 64KiB 请求上限 + 32 连接上限；qcmd stop 等在途；Node-RED pending 改 per-instance 文件；installer 加 `seahi.exe`；serial send 未知选项拒绝。
**实测：**
- B1 PASS：`serial send main --hex 30 31 --json` → exit0 23ms 终于 `bytes:2`（之前5）data"30 31"、tx `HEX: 30 31`；text `hi` → bytes4（＋crlf），tx "hi\r\n"。close 复原。
- B2 PASS：已连 COM1/115200 时 `serial open main --port COM9 --baud 9600` → exit4 46ms invalid_params “…请先 serial close（请求 COM9 未生效）”，state 仍 COM1/115200；同参数 open → exit0 changed:false。
- B4 主流程 PASS：`ui set baud 57600` 后立刻 `config set windowWidth 2560` → 返回后 state/config baud 仍 57600，1.5s 后同。但**额外探针发现继发回归**：`config set` 仅 31ms 便 `reloaded:true`，马上 `ui set baud 57600` 1.3s 后又被旧页面 reload 回 115200；原因是 reloadProbe 在旧页面看到同一 reloadToken 就假成功（缺新页面代际）。
- B5 PASS：`ble cts "😀"` → exit4 76ms invalid_params，未崩；正常 CTS 样本 exit0 29ms 解码正确。
- B6 PASS（仅空历史）：`workflow events main --json` 连续两次 exit0 20/22ms，均 `{count:0,dropped:0,events:[],mayBeIncomplete:false}`，不再 drain 队列；真实 RX 触发仍未实测（workflow list count0）。
- B7 PASS：`nodered flows import` 写 `%APPDATA%\seahi-serial\nodered-pending-flows-79424.json`（6900B同sha），无全局 pending；deploy 同内容 exit0 49ms，pending 删除，flows 6900B sha 4c561a88… 复 baseline。per-instance pending 生效。
- B8 PASS：`ui page wsl --json` → visible.wsl true；`ui page serial` 恢复，无崩溃；最终 serial 页/main only。
- **B3 FAIL（按 loghub 计数标准）**：每轮 start→约40ms→stop；stop exit0 后读 tx count 立即 vs 300ms 后者多 +1（5/5）。但 `serial state` 的 outputBytes/outputLines 在 stop 返回时已增加，说明发送已完成、只是 LogHub 前端 batch flush 延迟约 200ms；不像是 stop 后还有第二拍。需要让 stop ack 等 LogHub flush 或修测试口径。
- 最终：79424 alive/responding；serial disconnected COM1/115200；qcmd 2 baseline/loop off；Node-RED flows baseline/pending none；temp clean。

## 2026-12-23 · 第四十六轮（B2：reload boot 代际 + qcmd stop 等日志 flush 复测）
**测试者：** `cli-tester-1`；dev **57164**（rebuild 后）。
**修：**
- 页面每次加载生成 `_seahiCliPageBoot`（不持久化），`reloadFrontend`/`reloadProbe` 带 `{token,boot}`；CLI 需 token==newReloadToken 且 boot != oldBoot 才算 reload 完成。
- quickLoop stop：等 `_qcmdLoopInflight` 归零后再多等 350ms（LogHub batch flush），server timeout quickLoop 8000ms；返回含 drained。
**结果 PASS：**
- `--json config set windowWidth 2560` → exit0 **2464ms**（不再30ms假成功）；立刻 `ui set baud 57600` 后等 1300ms → state/config baud 仍 57600；恢复 `ui set baud 115200` 后 1300ms → 115200，config windowWidth2560/theme dark，reload 无超时。✅
- qcmd stop：open main 1025ms；3 次标准（打 start 40ms）stop 834ms×3 无 drained，但 tx count stop 返回即稳定（0→4→4，4→8→8，8→11→11，过300ms delta0）。相移 100ms 命中在途 → `{changed:true,drained:true,loop:false}` stop1224ms；tx 26→31→31，delta0。证明修复有效。✅
- 最终：57164 alive/responding；serial disconnected COM1/115200，qcmd baseline 2/loop off，config baud115200/windowWidth2560/theme dark。

## 2026-12-23 · 第四十七轮（parser 回归单测 + release 构建 smoke）
**实现：** `seahi.rs` 加 `#[cfg(test)] mod cli_parse_tests` 5 条表驱动单测：`--yes=false`/`--force=false` 不是 true；`--hex 30 31` 不吞数据；`--hex off` 仍消费；`--follow main` 不吞 main；`--lines 20` 仍消费值。`cargo test` 合计 **314 passed（309 main + 5 seahi bin）/ 0 failed / 1 ignored**。前端断言 2105 passed。
**release：** `cargo build --release --bins` 完成，产出 `src-tauri\target\release\seahi.exe`（1,121,792B mtime 16:19:45）与 `seahi-serial.exe`（19,973,632B，16:20:16）；installer.iss 已加 Source seahi.exe（ISCC 未安装，未生成安装包）。release `seahi start --label release-smoke` 启动 release 实例 **68624**，`cli-tester-1` 实测 PASS：help/version exit0；instance list profile release；app info release/0.6.5/x86_64/windows；serial ports 2；doctor exit0/存活1；theme dark/default；nodered status alive/closed；nodered flow get baseline id exit0（17ms）；窗口 visible/responding；release seahi instance stop exit0 957ms，list []、无 seahi-serial 残留。未跑 `npm run build`/安装器（无 ISCC），未触碰无关 installed-app node-red 进程。

## 2026-12-23 · 第四十八轮（未知选项统一拒绝扩展 + 子智能体 D/D2）
**实现：** seahi.rs 加 `reject_unknown_options`；已在 serial open/read、qcmd loop/run/remove/export/file、workflow remove/run/events、log tail/search/clear/export、ui、theme set、config、instance stop/restart 生效（D PASS）；随后扩展到 wsl 顶层（usb attach 允许 --distro）、adb devices/tool/shell open(--serial)/read、ble 全域（limit/offset/since/direct/yes/format/line-ending/write-type）、update（download --force；其余无选项）、nodered 顶层（D2 PASS）。
**测试 D（dev 37096）成功：** 15 类 `--bogus` 全部 exit2 18–62ms、无 RPC/状态变化（含 log clear 未清、qcmd run 未发、serial open 未开、instance stop --bogus 未停）；合法 `log tail --lines 2`、`ui list --limit 1`、`serial read --lines 1`、`qcmd list`、`workflow list`、`instance list` exit0。无效风格名 `theme set dark --mode dark` exit2 style 错误（help 首位是 style；有效 `theme set default --mode dark` exit0）。当时 ble/wsl/adb/update/nodered 仍忽略 --bogus。
**测试 D2（dev 75040）成功：** `ble state/devices --bogus`、`wsl distros/usb list --bogus`、`adb devices --bogus`、`adb shell open/read --bogus`、`update check --bogus`、`nodered status/open --bogus` 均 exit2 18–61ms；无副作用（BLE 未扫、ADB shell 未开、Node-RED 仍 closed）。合法 `ble state --json`、`ble devices --limit 3`、`ble output --limit 1`、`wsl distros`、`wsl usb list`、`adb devices`、`adb tool status`、`adb shell read --lines 1`（合法解析但无 shell → exit4 invalid_params 缺 adb:rx 通道，预期）、`update check`、`nodered status` 全部解析正常。
**观察：** 第一次 `wsl usb list --json` 暂时漏 5-4（仅5-1/6-1，exit0），立即重查恢复 3 台并后续稳定；`usbipd list` 一直 5-4 Shared。记录为 USB provider 瞬时 one-off，不是选项问题。
**Final：** 75040 alive/responding；BLE disconnected/scan false、ADB shell closed、Node-RED closed、serial baseline；文档/代码改动未提交。

## 2026-12-23 · 第四十九轮（config import 结构与范围校验）
**实现：** seahi.rs 新增 `validate_config_import`（单测 1 条）：extraCount/wslExtraCount 必须非负整数且 ≤64；monitors 必须对象、≤64 项、每项对象、baud 110..4000000（数字/数字字符串）；windowWidth/Height 整数；theme 字符串。import 在解析后、flush/写盘前校验，失败 exit1 不写盘。
**过程事件：** 首测时 `target\debug\seahi.exe` 是 stale（源码 16:30:16，新编译后 CLI 才生效）；旧 CLI 放过 `{"version":2,"extraCount":100000}` 写盘并 reload，UI 进入 list_ports 卡顿，20s 超时后 CLI 自动回滚原配置（export hash 确认恢复）——回滚保护实测生效。重启得到的 84028 因为 npm run dev 已退、无 devUrl 而 UI 空白（Responder 仍 true）；停掉并重新 `npm run dev` → 77460 健康。
**E 复测（77460，重编译 CLI 16:34:12）PASS：**
- baseline config 3969B sha `24bdd8f5…4c6c96`，theme dark/baud115200/windowWidth2560/windowHeight1439/extraCount0/version2。
- 7 个坏配置全部 exit1 25–68ms，`导入配置校验失败: …`，不 flush/不 reload：extraCount=100000（>64）、extraCount=-1、monitors:"oops"、monitors.main.baud=999999999、baud:"abc"、windowWidth:"wide"、theme:123。之后 config export SHA 完全相同，ui state 19ms dark、serial state baud115200 disconnected。
- 合法 baseline import exit0 293ms `{reloaded:true}`，同 PID 77460，UI 20ms 正常，post export SHA 同 baseline。
- Final 77460 alive/responding；temp 清理。`cargo test`: seahi 6 passed + main 309 passed / 1 ignored。

## 2026-12-23 · 第五十轮（控制通道资源上限 + LogHub 并发计数）
**实现：** cli_control 鉴权前 `take(64KiB+1).read_until` 超限回 `request_too_large`；accept active 计数上限32回 `busy`；LogHub 加并发 push/clear 5000 次回归单测 total==channels bytes 之和。
**F 实测（dev 85804，cli-tester-1）PASS：**
- baseline app info/instance list 正常（port 56635 / tokenLen32，未输出 token）。
- 未鉴权 TcpClient 发 70,000B 无换行+shutdown → **4ms** 后 EOF 前读到 81B JSON `{"code":"request_too_large","error":"CLI 请求超过 64 KiB 上限","ok":false}`；之后 app info 27ms/instance list 17ms 正常，85804 未受影响。
- 打开 32 条空闲 TcpClient（12ms，0 early close），第33条 0ms 连接 → 5ms 读到 EOF/69B `{"code":"busy","error":"CLI 控制通道连接数已满","ok":false}`。关闭全部33条等1.5s → instance list/app info 正常，active计数已减。
- 合法 57B ping 正常 13ms（220B response，不含 token）；final theme dark、serial disconnected COM1/115200，85804 alive/responding。无临时文件。
**cargo test：** 新增 `concurrent_push_and_clear_keep_total_equal_to_channel_sum` PASS；全量合计 **6 passed（seahi）+ 310 passed（main）/ 0 failed / 1 ignored**。dev 85804 已关闭清理。

## 2026-12-23 · 第五十一轮（serial read 合并截断游标：抽纯函数 + 2 条回归单测）
**实现：** `serial_read_via_loghub` 里 inline 的 "合并后截断→有行被截掉的通道 nextSinceSeq 退到第一条被截掉前并标 truncatedByMerge" 逻辑抽为纯函数 `fix_merged_read_cursors(before_trim, kept, per, dropped)`，行为不变。
**单测（cargo test，非实测设备）：**
- `truncated_direction_rewinds_to_before_first_dropped_line`：rx1/tx1/rx2/tx2 取2丢2 → rx/tx nextSinceSeq=0（第一条被丢之前）、truncatedByMerge=true。
- `only_dropped_direction_rewinds_other_keeps_its_last_seq`：丢 tx1 留 rx1 → tx=0+flag，rx 保留1且无flag。
全量 `cargo test`：seahi 6 + main **312 passed** / 0 failed / 1 ignored。说明：仍无真机 RX/TX 同时入 LogHub 的 CLI 端到端验证（COM1 无回环）；此轮只补了函数级回归覆盖。本轮没有启动 dev，未做子智能体测试。

## 2026-12-23 · 第五十二轮（BLE with_response 实测尝试 + 新单测子智能体确认）
**测试者：** `cli-tester-1`，dev **82272**。
- `cargo test merged_read_cursor_tests`：2 passed（311 filtered）；全量：seahi 6 + main 312 passed + 1 ignored = 318 passed。✅
- BLE：scan → 找到 LoRa-Kit；普通 connect 25.4s 失败（设备短暂不在广播），`ble connect 94:C9:60:D6:4F:5F --direct --json` exit0 6846ms connected=true name LoRa-Kit-43151219 serviceCount6。`ble services --json` 60ms：6 services / 9 chars。
  - fff1 [read,write_without_response,notify]；0x2b12 [read,write_without_response]。
  - **存在 write-with-response 特征** `49535343-8841-43f4-a8d4-ecbe34729bb3`，属性 `write,write_without_response`，**但没有 read 属性**；`ble read` 它 exit4 85ms 无 read。无法读取现值做同值 no-op，**未执行 ble write**（避免写未知控制特征）。
  - 结论：with_response 分支仍未能安全真机验证；硬件限制，非 CLI 报错。BLE pair 无合适设备，未重试。
  - `ble disconnect --json` exit0 43ms；final scanning=false/connected=false，selected 变成 94…（scan-cache 副作用），no config change。
- Final 82272 alive/responding；UI theme dark，serial baseline。

## 2026-12-23 · 第五十三轮（多进程 CLI config.cli.lock 串行化）
**实现：** seahi.rs 加 `ConfigCliLock`（create_new 原子创建 `%APPDATA%\seahi-serial\config.cli.lock`，20s 等锁，>60s 陈旧锁清理，Drop 删除）；`config set/import` 的 flush→read→write→reload 全程持锁。
**H 实测（dev 75688，cli-tester-1）PASS：**
- baseline theme dark/baud115200/windowWidth2560，lock absent。
- 真并行两个 CLI：A `config set theme light` 起 16:49:10.567 → exit0 379ms；B `config set monitors.main.baud 57600` 起 .595 → exit0 663ms；并行期间 lock 文件存在（8次采样），两者都返回 reloaded:true。**最终 theme=light 与 baud=57600 同时保留**，ui state theme light、serial state baud57600，无 Lost update。证明 CLI 后写者不再用旧快照覆盖。
- 顺序恢复 theme dark / baud115200 各 exit0 ~295ms，UI serial baseline，same PID，lock gone。
- 锁占用：手工造新 lock 后 `config set theme light` → **exit4 20131ms** 提示“另一个 CLI config set/import 正在执行（锁 … 60 秒内未释放），本次未写入”；theme 仍 dark、config hash 不变、锁未被失败者删除；删锁后正常。
- final 75688 alive/responding，config baseline，lock absent，只 75688 实例。
说明：锁只串行化 CLI 写者；UI 的防抖写由 flushConfig 尽量前置，仍不是事务型单一 writer。

## 2026-12-23 · 用户授权后的追加（token ACL + Node-RED 画布 add/connect/deploy + BLE ai-thinker）
- **实例 token 文件 ACL**（新 `harden_instance_file_acl`）：写实例文件后 `icacls /inheritance:r /grant:r <user>:(F)`；dev 43944/54040 实测 `icacls` 仅 `DESKTOP-SS49V6F\Seahi:(F)`、无继承，Get-Acl AreAccessRulesProtected=True、owner=当前用户、同一 ACE IsInherited=False；`app info`/instance list 正常。同用户其它进程仍能读（bearer 信任边界文档化，未声称隔离同用户）。
- **Node-RED 画布**（dev 43944，子智能体）PASS：
  - 新建 flow JSON label `CLI-NR-CANVAS-R7`：inject `a7b1c2d3e4f50001` wires → debug `a7b1c2d3e4f50002`。`flow create` exit0 49ms → id `55368b8c19a348ba`；flow get 20ms 两节点 z=new id、inject.wires[0][0]==debug.id。
  - `nodered open --json` exit0 1608ms state open；Win32 窗口枚举出现 `Node-RED · 流程编辑器` visible=True（同时 Seahi Serial）。
  - `nodered deploy --json` exit0 36ms `{deployed:true,flowsCount:7,source:"current",status:200,rev:"62ceb732…"}`；export 后新 tab/inject/debug/wiring 保留；status 仍 open/alive。
  - `flow delete <id> --yes` exit0 34ms → export 4 entries rev 9dc06be0… 字节 equal baseline=true；hide exit0 → hidden。
  - import+deploy 路径也 PASS：baseline 数组加 tab b7c1d2e3f4a50000 + inject→debug → flows import 27ms（per-instance pending 7839B，无全局）→ deploy 27ms source pending status200 rev ee392cfb… → export 7 entries wiring 保留 → flow delete → export 4 entries sha 4c561a88… = baseline。
- **BLE ai-thinker**：用户指定 ai-thinker。旧 PnP 配对条目 A4:C1:38:7F:47:40 扫描不到（direct 32.9s Not connected）；`ble pair --yes` 仍 exit0 30.1s paired:true (AlreadyPaired status3)。扫描中另一台名为 **ai-thinker 的 MAC 89:46:51:03:15:64** 连接成功（regular list 路径 exit0 22663ms serviceCount5）：services 5；可写特征 `49535343-8841-43f4-a8d4-ecbe34729bb3` [write,write_without_response] 与 `5833ff02-9b8b-5191-6142-22a4536ef123` [write]，**都没有 read 属性**；`ble read` 二者 exit4 说明无 read。无可读可写特征，无法做同值 no-op，**未写设备**；with_response 仍未能安全真机验证。disconnect exit0 855ms，final disconnected/scanningfalse；selected 变 89… scan-cache 副作用。
- Node-RED final baseline 4 entries sha 4c561a88…，pending 无；54040 alive。temporary files cleaned。

## 2026-12-23 · 第 55 段（危险确认下沉：control wfToggle 需 confirm）
**实现：** cli_control `serial.quick` 对 `wfToggle on=true` 要求 args.confirm=true，否则 `needs_confirm`（ui_call 前拒）；CLI `workflow run` 将 `--yes/--confirm` 转成 args.confirm，bool 语义沿用。
**I 实测（dev 54040，子智能体）PASS：**
- raw TcpClient 无 confirm 的 wfToggle on rule9999 → 20ms `{ok:false,code:"needs_confirm",error:"启动工作流会命中条件后自动向设备发数据…CLI 用 workflow run … --yes"}`；未到 UI、workflow list 仍0。
- raw 带 confirm:true → 12ms `invalid_params 没有这条规则：9999`（已到 UI）。
- 初次 `--yes` CLI 因 stale seahi 二进制返回 needs_confirm；`cargo build --bin seahi`（17:11:34 / 1,807,360B）后：`workflow run main 9999 --yes` exit4 884ms 没有规则；`--confirm` 同；`--yes=false` exit2；`workflow stop main 9999` exit4 没有规则（未被 gate）。final workflow0、54040 alive、theme dark。
- 说明：这是控制层显式确认合同（token 持有者仍可带 confirm=true）；不是人类交互式 UAC 或权限隔离。

## 2026-12-23 · 追加：named ai-thinker 89:46:51:03:15:64 配对尝试（FAIL，硬件 status19）
- dev 75460，scan 找到 ai-thinker(rssi -52, paired:false)；`ble pair … --yes --json` → **exit4 30446ms `{paired:false}`**；app log `ble_pair: … DevicePairingResultStatus(19)`（设备不支持配对/无配对能力），**无 pair-request ConfirmOnly 事件证据**，自动确认分支仍未实际走到。
- final BLE disconnected/scanning false/selected 89…；75460 alive/responding、theme dark；temp 清理，dev 已关闭。结论：ai-thinker 无法用于 ConfirmOnly 成功路径测试；with_response 也无可读可写特征，BLE 两条成功路径仍受硬件限制。

## 2026-12-23 · 追加（CLI 接入提示词显示）
- 后端新增 Tauri command `cli_integration_prompt`（main.rs 注册）：文本包含实际 `current_exe().parent()/seahi.exe` 完整路径、不依赖 MCP、`instance list`、`--instance/--json`、串口/Node-RED 示例、doc/CLI.md 指引及危险写操作提示。
- 前端 `src/index.html` 的 MCP 服务器弹窗在 MCP 运行时框之外常驻 `#cliPromptField`/`#cliPrompt`（因此 MCP 关闭也显示），`30-mcp.js` 打开弹窗时 invoke 加载文本；新增复制按钮 `mcpCopy('cliPrompt')`。
- 实测 dev 39200（0.7.0）：`seahi --instance 39200 --json ui click global.ui.mcpBtn` → exit0 打开弹窗；`ui list --query mcp` 显示新按钮 `mcp.misc.button_34`，label “复制 CLI 接入提示词发给 AI，让它用 seahi 操作窗口”。点击该按钮 → exit0；PowerShell `Get-Clipboard -Raw` 得到 713 字提示词，含 `D:\...\target\debug\seahi.exe`、`seahi instance list`、`--json`、`nodered open` 等。复制成功证明加载/显示内容已渲染。未获取视觉截图（CUA APP_ACCESS_TIMED_OUT 无用户授权，遵守不重试）。
- 单测：`cli_control::merged_read_cursor_tests::cli_integration_prompt_is_ready_for_copy` PASS；`cargo test` 6 passed seahi + 313 passed main / 1 ignored；前端 `node .walkthrough/gen_ble_preview.js` **2106 passed / 0 failed**（更新 MCP+CLI 六块复制按钮计数并断言 CLI 显示位/加载/复制分支）。
- 文档：README、RELEASE_NOTES 0.7.0、英文版 0.7.0 release-notes 增补 CLI 接入提示词说明。dev 39200 已关闭清理。
