# SeaHi Serial CLI 完整功能评审与 SWOT 分析

- **日期：** 2026-12-23
- **评审对象：** 独立 `seahi` CLI、每实例控制通道、相关前端桥与文档
- **基线：** 当前工作树（未提交改动）；[CLI 命令列表](./CLI.md) 的 103 个状态行此前全部标 ✅，[独立测试记录](./CLI_TEST_LOG.md) 共 40 轮
- **方法：** 4 名独立子智能体只读评审文档与源码；未在评审中启动实例、执行写命令或修改代码。主智能体负责去重、归并和优先级判定。文中“代码确认”指静态控制流/数据流可核对，不等于本轮已在真实例复现。

> **后续更新（2026-12-23 第四十一轮）：** 已按评审后的新需求接入 Node-RED 5 `/flow` 级 CRUD：`nodered flow get/create/update/delete`（另有 `attach`/`detach` 别名），由 `cli-tester-1` 在 dev 71704 实测 PASS，4 条新状态行 ✅；导出 flows 最终逐字节恢复基线。本报告是关于评审时工作树的快照：其中“只接 `/flows`、无 flow 级 CRUD”的缺口已部分变化，其余 P1/安全/测试问题仍未修。
>
> **补充测试后的已修项（第四十二至四十四轮）：** `update install` 默认路径状态写入位置已修并经子智能体实测 PASS；`--yes=false`/`--confirm=false`/`--force=false` 布尔语义已修，`--hex 30 31` 不再吞数据；`serial read --follow=false` 正常；`qcmd add` 省略 `--group` 现在默认组 0；`serial send` 未知选项（如 --dry-run）现在 exit2 在 RPC 前拒绝。仍有：`serial send.bytes` 为原文字符串长度（"30 31"=5）而非实际 2 字节；未知选项的全局统一拒绝仍未做（只修了 serial send 等）；其余安全/一致性/测试问题同本报告。
>
> **继续修复（第四十五至四十六轮，均有独立子智能体复测）：** `serial send.bytes` 改按实际编码算（hex 30 31→2，text hi+crlf→4）；`serial open` 已连接时新 port/baud 冲突 exit4（不再静默忽略）；`workflow.events` 改读 LogHub per-pane 只读历史（不 drain 前端队列，真实 RX 触发仍未测）；`config set/import` 加 flushConfig、原子写、reload 失败/超时回滚及 reloadProbe boot 代际；`ble cts` 仅允许 ASCII hex（emoji exit4 不 panic）；BLE pair auto-accept 改 per-address 一次性 ticket；陈旧 default 自动回退/清理；LogHub total 同锁会计；控制通道 64KiB 请求上限 + 32 连接上限；qcmd stop 等 in-flight 归零+350ms log flush（复测 tx count 稳定）；Node-RED pending 按实例分文件；installer 加 `seahi.exe`；serial send 未知选项拒绝。
>
> **后续补充（第四十八至四十九轮）：** 未知选项拒绝已扩到全部主要家族（serial/qcmd/workflow/log/ui/theme/config/instance/wsl/adb/ble/update/nodered），子智能体 D/D2 通过；parser 6 条单测；release 二进制与 release 实例 smoke PASS；`config import` 已加结构/范围校验（extraCount≤64、monitors≤64/对象、baud 110..4000000、window 整数、theme 字符串），7/7 坏配置 exit1 不改盘，回滚保护在一场 stale CLI 事故中实测生效。
>
> **仍待处理：** `serial read` 合并截断游标修复未真机测试；BLE `pair --yes` ConfirmOnly 与 write with_response 未实测；多实例 config writer 未完成；token 文件 DACL/明文、危险确认下沉、自动化测试补充等仍在。本报告是评审快照，以上仅列后续已改项。

## 一页结论

**功能覆盖广、真机实测多，工程执行力强；但当前不能把“103/103 ✅”当作“稳定、可发布、所有合同已验收”。**

- 103 是**状态表行数**，不是 103 个独立命令：多行合并了多个子命令（如 `qcmd file mount/reload/unmount`、`ble scan start/stop`、`wsl usb bind/unbind`），`start` 还有重复计行。
- 绝大多数主路径在 debug 实例和真实硬件上跑通（COM1、LoRa-Kit、Android emulator、WSL、usbipd 管理员实测）；但不能等同于“每条命令的正常/错误/--json/退出码/实例/窗口六个维度都验收”。
- **发布前先修：** `update install` 无参默认路径实际上永远读不到包；参数/确认门存在 fail-open（`--yes=false` 仍视为同意、`--flag` 吞位置参数、全局预扫吞数据）；`workflow events` 误读消费同一个单消费者队列；配置由 CLI 与页面双写且非原子；安装包/Release 不含 `seahi.exe`。此外控制通道资源无上限、危险操作确认只在表层、自动化测试覆盖薄。
- **评审结论：** 作为内部/dev dogfood 的**实验性 CLI 预览：可用且有价值**；作为对外稳定/可脚本化自动化接口：**不通过，先修 P1**。没有发现可直接远程利用的 P0，但有多项 P1 本机安全/数据安全/发布阻断项。

## 评审团队

| 角色 | 子智能体 | 重点 |
|---|---|---|
| 功能/规格 | `cli-func-reviewer` | 逐类核对 103 行、功能缺口、测试证据与过度声明 |
| 架构/安全/可靠性 | `cli-arch-reviewer` | 控制通道、token、并发上限、文件/权限面、状态一致性 |
| 体验/QA | `cli-ux-reviewer` | 帮助、参数、退出码、JSON、合同一致性、测试覆盖质量 |
| 产品/战略 SWOT | `cli-swot-reviewer` | 产品定位、差异化、交付成熟度、威胁与路线图 |

## 关键发现（按优先级）

### P1 — 发布前应处理

#### P1-1　`update install` 无参默认路径必然失败（已确认 + 文档过度声明）

- [CLI 文档](./CLI.md#L181) 与 `--help` 承诺“默认用最近下载的包”；
  `cmd_update install` 在 [seahi.rs](../src-tauri/src/bin/seahi.rs#L2405) 读 `%APPDATA%\seahi-serial\cli-update-last-path.txt`。
- 但 [写入代码](../src-tauri/src/bin/seahi.rs#L1340) 被错误放在 `log cache list` 分支里（它读取不存在的 `v.path`），
  `update download` 的成功分支 [L2386–2403](../src-tauri/src/bin/seahi.rs#L2386) **没有写该文件**。全仓写入点仅此一处。
- 影响：`seahi update download --force` 成功后运行 `seahi update install` 仍 exit2 “还没有更新安装包”。
  第 35 轮测试只用了显式 `<stub file>`，并注明默认状态路径没测；前一轮“最终验收 PASS”也因此不覆盖它。
- 建议：把保存路径放回 download 成功分支（按实例原子写），install 成功后清理；删除 `log cache list` 里错位代码；
  增加“download → 无参 install”回归。**在修复并复测前，该行应降为部分/未通过。**

#### P1-2　参数与确认门 fail-open（多个已确认代码路径）

- [split_opts](../src-tauri/src/bin/seahi.rs#L467) 把 `--key=value`、`--key value`、裸 `--key` 都装进同一个 map；
  调用方大量用 `opts.contains_key("...")` 判真，于是 `--yes=false`/`--force=false` 仍按 true 执行。
  例：`workflow run … --yes=false` 仍运行（[L1125](../src-tauri/src/bin/seahi.rs#L1125)）、`log cache clear --yes=false` 仍清缓存、
  `instance stop --force=false` 仍强停、`update download --force=false` 仍强制下载、`--follow=false`/`--regex=false` 反向生效。
- 同一个解析器把所有 `--flag` 都当“可能带值”：`--hex 30 31` 会把 `30` 当 hex 的值，剩余 data=`31`，
  服务端 `as_bool()` 得 false → **以文本只发 31 且 exit0**；`--direct <mac>`、`--regex <pattern>`、`--follow <pane>` 同样会吞下一 token。
- [全局预扫描](../src-tauri/src/bin/seahi.rs#L2941) 在 dispatch 前从任意位置剥走 `--json/-i/--instance/-h/--help` 且没有 `--` 终止符：
  无法发送字面量 `--json`；`adb exec … --json` 的 `--json` 实际被 CLI 吃掉；`adb shell write echo --help` 会打印帮助。
- 未知选项只有少数命令拒绝（`serial set`、`qcmd add/update`、`workflow add/update`、`log cache clear`、`update download`、`start` 等 7 处）。
  `serial send main AT --dry-run` 会真的发送；`ble write … --dry-run` 会真的写设备；`log clear --dry-run` 会真的清日志。
  全 CLI 没有 `--dry-run`，也没有统一风险/确认模型。
- 建议：按命令声明布尔/取值选项（或改用 clap）；`--` 透传；未知参数一律 RPC 前 exit2；
  `--yes`/`--force` 明确值语义；对设备写出提供 dry-run 或明确不支持。补表驱动单测。

#### P1-3　`workflow events` 读的是会清空的共享单消费者队列（已确认语义缺陷，且只测过空态）

- [cli_control.rs:364](../src-tauri/src/cli_control.rs#L364) 的 `workflow.events` 调 [read_workflow_events](../src-tauri/src/main.rs#L3791)，
  后者取当前 reader 的 `read_events()`；[read_events 实现](../src-tauri/src/main.rs#L2609) 是 `std::mem::take(&mut *evts)`。
- 同一队列正是前端每个读 tick 消费并用于 `[Auto]` 输出的队列（[10-monitor.js:1616](../src/js/10-monitor.js#L1616)）。
- 所以 `events` 不是“查看触发记录”：正常会被前端先消费而返回空；偶尔抢到几条会让界面永远看不到这些触发；
  串口断开/reader 移除后历史永远为空。测试只验证空态（测试日志第 177–184 行），未覆盖真实 RX 触发。
- 建议：Rust 侧追加式事件环或 LogHub 专用通道，只读不抢；覆“真实触发 → 自动动作 → events → 断开后仍可查”。

#### P1-4　配置由 CLI 与页面双写，非原子、无 schema，reload 还会丢未保存 UI 改动（代码确认）

- CLI 直接整份 `std::fs::write` config.json（[seahi.rs:1628–1646](../src-tauri/src/bin/seahi.rs#L1628)），与前端 500ms 防抖
  `save_config`（[70-config.js:405](../src/js/70-config.js#L405)）并存；不是注释声称的原子写。read-modify-write 与在途 save 会互相丢更新。
- `config import` 不验证 schema/类型/上限，任意 JSON 对象可整份替换；例如 `{"version":2,"extraCount":100000}`
  可能让加载器循环建大量 DOM（代码审阅，不建议真跑）。reload 失败只在 RPC 自身失败时回写原文，新页面起不来不恢复。
- `reloadFrontend` 清掉 `_saveConfigTimer` 并让 `beforeunload` 返回，也会跳过 quick-cmd 文件写回队列；
  先改 UI 再 `config set` 可能丢掉未落盘改动。多实例时仅目标实例 reload，其它实例仍旧值后可能覆盖。
- 建议：CLI 不再自己写文件，走应用内唯一 writer：锁/revision + 原子 replace + schema/上限 + 备份回滚；
  操作前 flush/保存，再 reload。

#### P1-5　发布交付不完整：安装器/Release 没有 CLI

- [installer.iss:119–140](../installer.iss#L119) 的 `[Files]` 只有 `seahi-serial.exe`、Node-RED、platform-tools，没有 `seahi.exe`；
  `src-tauri/target/release/seahi.exe` 不存在，现有 release 主程序也早于本轮改动。
- 所有 40 轮与最终验收都是 `target\debug\seahi.exe` + `npm run dev` debug 实例。用户安装后没有 CLI。
- 建议：构建双二进制、安装器复制 +（可选）PATH/补全；用 release/安装版做一轮 version/start/instance list/smoke；
  在未交付前把定位写成“开发版 CLI，不随安装包”。

#### P1-6　本机控制通道：无需 token 即可消耗资源，token 是全权 bearer（安全风险）

- [cli_control.rs:152–193](../src-tauri/src/cli_control.rs#L152)：每连接直接 `thread::spawn`、无连接/线程/请求数上限；
  鉴权前 `read_line` 无长度上限，5 秒只是单次 read 超时；可被同机进程用慢速/大行/大量连接耗线程与内存。
- token 用 UUID v4、仅监听 127.0.0.1、未发现写普通日志，是优点；但实例文件是普通 `fs::write` 明文（无显式 DACL/DPAPI/调用者校验），
  同用户进程（包括部分被降级沙箱）可读，拿到 token 即拥有全部能力。release 无条件启用（[main.rs:11871](../src-tauri/src/main.rs#L11871)），无 opt-out。
- MCP 的只读模式/开关完全不约束 CLI，文档虽有说明，但对信任模型来说这是明显的预期落差。
- 建议：鉴权前有界帧读取 + 连接 semaphore；端点文件收 ACL/DPAPI 或 named pipe 校验；release 可 opt-in/显著提示；
  token 分级/短周期轮换；控制层重新实施 items/字符串上限。

#### P1-7　token ≈ 任意文件读写/执行原语；危险确认只在 MCP/CLI 表层

- **文件原语：** `qcmd.mount` 直接接受任意路径并立刻 `quick_cmd_file_remember`（[cli_control.rs:309](../src-tauri/src/cli_control.rs#L309)），
  连 pane 验证/挂载失败也会污染 allowlist；成功后该任意路径可被 CLI 写回。原产品“只认原生框亲手选过”的纪律被绕开。
  `log.export` 接任意路径并可 create_dir_all、无覆盖确认。`update.install` 只信 `%TEMP%\seahi-serial-update\` 内任意 exe/msi 的扩展名
  （[main.rs:8035](../src-tauri/src/main.rs#L8035)），不验证是否刚下载/哈希匹配——stub 实测正是证明。
- **确认绕过：** MCP 在协议层要求 `confirm:true` 的 adb_shell_write/workflow_run，[cli_control `adb.call`/`serial.quick`](../src-tauri/src/cli_control.rs#L578) 直通；
  `wfToggle` 可在无 `--yes` 的情况下通过控制 API 启动，CLI 的 `workflow run --yes` 只是本地检查。wsl detach 失败后会尝试 UAC 提权。
- **BLE pair 自动确认**用单个全局 `window.__seahiCliPairAutoAccept` 布尔值（[30-mcp.js:1329](../src/js/30-mcp.js#L1329)、[81-ble.js:960](../src/js/81-ble.js#L960)）：
  两个并发配对/用户点击会共享，一个结束后还可能保留到超时；该 ConfirmOnly 路径本轮从未实际触发。
- 提权场景：`instance restart` 信端点文件返回的 `info.exe`（只需 `is_file`，[seahi.rs:2835](../src-tauri/src/bin/seahi.rs#L2835)）。
  普通用户在 `%APPDATA%\...\instances` 放伪端点+回环服务，再诱使管理员 CLI `instance restart` 即可以提升权限启动任意程序。
- 建议：能力分层/一次性授权/请求 ID；qcmd allowlist 只在成功后记；log.export 默认 stdout 或明确路径确认；
  更新必须校验记录的 SHA/签名；admin CLI 不信任用户可写端点；把危险确认下移到应用层。

### P2 — 重要但非立即发布阻断

1. **CLI/控制通道几乎零自动化测试。** `seahi.rs` 约 3054 行、`cli_control.rs` 约 932 行，`#[test]` 为 0；本轮 diff 唯一新 Rust 单测是 LogHub 的一条；
   `.walkthrough` 也无新增断言（2105 passed 是既有）。309/2105 不能锁住 CLI 合同，P1 的静态问题都漏过了手工测试。建议先加 parser/布尔/退出码表驱动单测，
   再 mock 控制端点的命令契约测试，最后少量真实 smoke。
2. **`serial open` 已连接时静默忽略新参数。** [cli_control.rs:896–913](../src-tauri/src/cli_control.rs#L896) 只判断 `current == open` 就返回 `changed:false`。
   已连 COM1 时 `serial open main --port COM9 --baud 9600` 仍 exit0 且没切（只测过同参数幂等再开）。应报冲突要求先 close，或切换并 `changed:true`。
3. **`serial read` 合并截断可能静默跳记录。** [cli_control.rs:803–866](../src-tauri/src/cli_control.rs#L803) 分别按通道取 `lines` 条合并后再丢弃最早的 `total-lines` 条，
   但每通道 `nextSinceSeq` 已越过被丢弃的行；`--follow` 不会再见。单通道 tail 失败被当 0 条和原游标也可能误读成没新数据。建议统一游标/暴露 truncated 原因并补回归。
4. **陈旧 default 实例阻断单实例自动选择。** 选实例优先 default，找不到直接报错不回退（[seahi.rs:302–325](../src-tauri/src/bin/seahi.rs#L302)）；`instance stop` 不清理 default。
   PID 唯一作身份（[seahi.rs:176–200](../src-tauri/src/bin/seahi.rs#L176)），Windows PID 复用可能让默认命令发到错误新实例，标签也会挂错。建议用 UUID+startedAt+exe 校验。
5. **CLI 发送被标成 `ai`。** 复用 `mcpSerialOp` 会设 `_mcpAiSend`，[30-mcp.js:2217–2234](../src/js/30-mcp.js#L2217) 记 `src='ai'`；日志无法区分 MCP AI、CLI 脚本和人工。应另设 `cli` 来源。
6. **`--json`/退出码/文本输出无稳定契约。** 帮助和 CLI.md 仍写“只支持 instance/app/serial 开头”，实际大多命令都支持 `--json`；部分命令（ble cts/ui state/log stats）两种模式都是 pretty JSON；
   follow 是连续多份 JSON 未写明；错误总是 stderr 文本而非 JSON 对象；同属参数错误 exit2 与 exit4 不一致；`doctor --instance 不存在` exit0。建议统一单行 JSON/envelope/NDJSON 文档与退出码表。
7. **确认/干跑体系不成体系。** `--yes` 既是危险确认又是 BLE 自动接受；多数写操作无确认；运行中的 workflow 动作可通过 `workflow update --actions` 改动且无保护；
   无 `--dry-run`，help 也未声明不支持。建议风险分级并统一。
8. **Node-RED 全局 pending 与任意 flow 执行。** `nodered-pending-flows.json` 是跨实例共享（[seahi.rs:2459–2510](../src-tauri/src/bin/seahi.rs#L2459)），A 导入 B 部署会跨实例；
   Node-RED 无 adminAuth 且未排除 core exec 节点，部署不可信 flows = 当前用户权限的任意命令执行。建议按实例/rev 绑定暂存、部署前明示确认、限制危险节点。
9. **LogHub 并发计数仍可能漂移。** `push_src` 在解锁后 `fetch_add(total_bytes)`，`clear` 用 removed 减总量（[loghub.rs:722–753](../src-tauri/src/mcp/loghub.rs#L722)、[1167–1191](../src-tauri/src/mcp/loghub.rs#L1167)）；
   交错可多加/少加，现有单测只顺序场景。建议 total 与通道在同一同步边界更新/受锁快照重算。
10. **`qcmd loop stop` 已发一拍仍未修。** 文档/测试记录两次复现：stop exit0 且 loop.on=false 后约 30ms 仍有一条 TX（测试日志 L154–157），仍标 ✅。
11. **测试证据弱项：** workflow 真实 RX 触发+自动发送+events 未测（仅空态）；BLE pair ConfirmOnly 未触发（仅 AlreadyPaired/不支持 status19）、with_response 写分支未测；
    `ui page wsl` 未测；`qcmd export` 只测默认 md 单组；Node-RED deploy 只同内容；update install 默认路径未测；config import 结构非法/中断未测。
    可能还有 reviewer 指出 `ble disconnect/services` 等行含“未测”小字却仍 ✅。建议覆盖矩阵把未测/已知缺陷/通过分列。
12. **测试执行独立性有边界：** 40 轮同一测试者、人工读结果；管理员 bind/unbind 由用户执行主代理脚本、测试者只复核结果文件。可接受但不如自动断言可重复。

### P3 / 较小但真实

- `ble cts` 输入按字节 `len()%2` 切片未验证 UTF-8 字符边界（[cli_control.rs:605–616](../src-tauri/src/cli_control.rs#L605)），emoji 等可能 panic（线程 unwind，非进程崩）；也未做 hex 校验。
- BLE pair 自动确认全局变量可能残留到超时；qcmd mount 失败仍写 allowlist（见 P1-7）。
- `update.install` 300ms timeout 视为 started，慢盘/杀软下可能已回成功但 installer 实际未起；HTTP 客户端 300s 长于 CLI socket 180s，慢下载可能 CLI 先假失败。
- `serial open` 忽略新参数、`qcmd loop stop`/`qcmd file unmount` 文本在 changed:false 时仍说已断开。
- `config import` 全量替换无备份，reload 超时不回滚；`--json` 错误没有结构；`--help` 仍留“pair 等尚未实现”旧尾句（[seahi.rs:2364](../src-tauri/src/bin/seahi.rs#L2364)）；`wsl start` 无效发行版错误仍只解 stderr UTF-8 lossy。
- CLI `ui set` 领域校验（本轮之前刚补 baud 110..4000000）只在 UI op 层，控制层 UI items 数量/字符串上限仍可能绕过 MCP 限制。

## 证据与覆盖度小结

| 维度 | 结论 |
|---|---|
| 功能覆盖 | 103 状态行均有代码，跨串口/qcmd/工作流/WSL+USB/BLE/ADB/日志/UI/config/更新/Node-RED/诊断；很多真实设备验证 |
| 真实 E2E | COM1 读写、BLE GATT、Android emulator、WSL start/stop、usbipd 管理员 bind/unbind 等有状态回读；不是纯 mock |
| 合同/边界 | parser、确认门、JSON/退出码、错误路径覆盖弱；多个已确认缺陷和过度声明 |
| 自动化 | CLI/控制通道无单测、无新增前端断言；人工日志是主证据 |
| 交付 | 缺少 release 构建与安装器集成；仅 debug 实例实测 |
| 安全 | loopback+UUID token 基础好；全权本地 token、无界资源、文件/执行能力过宽、MCP 确认绕过 |
| 文档 | 测试记录诚实详细，但“103/103 ✅=完整验收”不成立；多份 help/JSON 说明漂移 |

## SWOT 分析

### Strengths 优势

- **差异化路径明确**：不是裸串口终端，而是“在可见桌面窗口上执行、从真实 UI/LogHub 读取结果”的统一控制面；覆盖串口、BLE、ADB、WSL/USB、日志、配置、Node-RED、诊断。
- **实例寻址模型扎实**：每实例独立 loopback 端口/token/端点，多实例歧义时拒绝随机选；`instance stop` 等旧 PID 退出后才返回（多数实测）。
- **复用既有 UI/业务路径**：串口 open/close 点界面按钮后轮询真实 state，BLE 订阅后 400ms 复核 notifySubs，qcmd workflow 走同 handler；天然可见性高。
- **已有安全护栏意识**：本地 loopback、UUID v4 token 不入日志、活动会话 stop 需 --force、清缓存 --yes 双检、更新 SHA/大小校验、busid 白名单、限域路径校验、管理员 UAC 由用户确认。
- **实测文档是资产**：40 轮逐条环境/前置状态/命令/退出码/恢复，附带已发现缺陷、限制与多次“发现→修复→复测”；比纯文案可信。
- **广度不是空壳**：真实 COM1、LoRa-Kit、Android emulator、WSL 长会话、usbipd 管理员操作都跑过；不是 103 个 mock。

### Weaknesses 劣势

- **参数/确认门 fail-open + 手写解析器**：布尔值、选项位置、`--json/--help` 字面量、未知选项/无 dry-run 都有具体风险。
- **状态一致性与并发薄弱**：config 双写者非原子无 schema；workflow events 抢共享队列；日志 total 计数、pair 全局 flag、qcmd stop 在途、多实例全局状态（更新路径、Node-RED pending）等。
- **契约未稳定**：JSON 支持/形状、退出码、错误结构、命名（`--yes` 两义）、幂等 text 报告不一致；help/doc 与实现漂移。
- **测试证据质量不齐**：广度大但很多只测 happy path/空态/单分支；把未测/已知缺陷写进备注仍 ✅；新 CLI/控制层零自动化回归。
- **交付不完整**：安装器/release 不含 CLI，无 release/安装版 smoke；全部验证在 debug。
- **安全成熟度低**：token 全权、同用户可读明文；资源无上限；MCP 只读/确认/限制只设在一层；文件/执行权限放大。

### Opportunities 机会

- **定位为 Windows 硬件实验的监督式自动化控制面**：面向嵌入式实验室/教学/开发，脚本化的串口/BLE/ADB 冒烟 + 日志/诊断；与 MCP 并存（MCP 结构化、CLI shell/管道），不是替代。
- **单一命令 schema 做单一事实源**：生成 help、补全、文档、错误/退出码表与测试；从根上消灭漂移。
- **统一结果/退出码契约 + NDJSON/follow + dry-run**：让脚本/agent 可靠消费；暴露 qcmd expect/retry/jump、workflow 只读事件历史等已有能力。
- **交付产品化**：with app 捆绑 CLI + PATH + 补全 + `doctor` 引导 + winget/Scoop；用安装版做发布 smoke；可做受控的团队/教育治理层（只读/dry-run/审计）。
- **把手工日志变工程资产**：mock UI bridge 的 Rust 契约测试 + 前端断言 + 少量真实硬件的 smoke；用覆盖矩阵/可复现实验配方取代人工轮次。

### Threats 威胁

- **真实硬件误动作风险**：`--hex`/布尔值/选项吞值、未知选项仍执行、stop 后多一拍、截断跳过记录——exit0 却干了非预期的事会直接损害信任。
- **本机安全滥用/越权**：token 泄漏相当于全权文件/流程控制；MCP 只读/确认可能被 CLI 绕过；Node-RED flow 无 auth 可 exec；提权终端运行 CLI 时不能信可写端点的 exe。
- **数据丢失/可见性缺口**：config 旧页面覆盖新值/半截 JSON、reload 丢未保存 UI、`workflow events` 抢读导致界面漏 `[Auto]`。
- **维护债与漂移**：3054 行手写 argv/help/JSON + 多处白名单 + JS/Rust 双实现，无自动回归时加第 104 条会快速复制缺陷。
- **平台/外部依赖**：Windows-only、必须可见 GUI、WSL/usbipd/BLE/ADB/GitHub 网络/管理员/UAC 环境差异大；云端无头 CI 不适用（应守监督式定位，勿承诺 headless CI）。
- **竞争与定位风险**：adb/pyserial/PlatformIO/厂商工具成熟聚焦；SeaHi 的护城河只能是多协议统一 + 可见界面 + 日志/诊断/实例治理，不是命令数量。
- **错误的全绿信号**：把 103 行 ✅ 当“已发布/已全部验过”，会掩盖高风险缺陷并让后续回归继续漏。

## 优先路线图（建议）

1. **立即（P1，先冻结命令面）**
   - 修 `update install` 默认路径（保存/读取/清理）并真测 `download → 无参 install`；相关行从 ✅ 重标证据。
   - 重做参数解析：值/布尔/未知选项/`--` 终止/全局选项只在命令前；`--yes=false` 必须 false。
   - 修工作流 events：只读追加式历史；真 RX 触发验证；停止把空态当完成。
   - 配置写回单一 writer + 原子/schema/回滚；修 reload 丢未保存。
2. **发布化（P1）**：`seahi.exe` 纳入构建与安装器/PATH；release 安装版 smoke；把未交付状态如实标注。
3. **安全收口（P1→P2）**：有界读+连接上限、端点保护、token 分级/opt-in；qcmd allowlist 只成功后记、update 校验 SHA/签名、log.export 明确授权、提权 CLI 不信用户端点 exe；BLE pair 按请求。
4. **自动测试**：`split_opts`/解析/退出码表驱动单测 → mock 控制端点的命令契约测试 → `.walkthrough` 为新 UI op 补断言 → 真实实例 smoke / release CI。
5. **契约与体验**：统一 JSON envelope（成功/失败）、退出码表、NDJSON follow、dry-run/危险分级、幂等 changed 文本；帮助/文档从 schema 生成；对齐覆盖矩阵中未测/缺陷状态。
6. **定位**：对外称“实验性 CLI 预览”；主打监督式 Windows 硬件实验自动化，不面向云端 headless CI。优先修正确性/信任，不要继续扩命令数。

---

**报告生成：** 主智能体汇总 4 名独立子智能体（`cli-func-reviewer` / `cli-arch-reviewer` / `cli-ux-reviewer` / `cli-swot-reviewer`）的只读评审；原始完整意见可由主智能体追溯。评审后如需修复，建议按上述顺序逐项独立子智能体复测并更新本报告。
