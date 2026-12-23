//! `seahi` —— SeaHi Serial 的独立 CLI（第一刀：实例与只读查询）。
//!
//! 它不经过 MCP：直连每个应用实例在 127.0.0.1 起的独立控制端口，
//! 端点文件在 `%APPDATA%\seahi-serial\instances\<pid>.json`。
//! 后续命令列表与进度见 `doc/CLI.md`。

use std::env;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
seahi — SeaHi Serial 命令行控制

用法:
  seahi [--instance <id>] [--json] <命令> [参数]

已实现:
  seahi start [--label <名>]          新建并显示一个实例，等待其就绪
  seahi instance list                 列出运行中的实例
  seahi instance show [<id>]          显示实例详情
  seahi instance focus [<id>]         把实例窗口带到前台
  seahi instance use <id>             设为当前默认实例
  seahi instance stop [<id>] [--force]    正常关闭实例（有活动设备会话需 --force）
  seahi instance restart [<id>] [--force] 关闭后以同一 exe 重启
  seahi app info                      查询当前实例信息
  seahi serial ports                  列出本机串口
  seahi serial panes                  列出当前实例的分栏
  seahi serial state [<pane>]         查看串口分栏状态
  seahi serial open [<pane>] [--port <COM>] [--baud <n>]
                                      打开监控（在窗口上点开始）
  seahi serial close [<pane>]         关闭监控
  seahi serial send <pane> <data> [--hex] [--line-ending <le>]
                                      通过发送框发送
  seahi serial history [<pane>] [--limit <n>]
  seahi serial clear [<pane>]         清空该分栏输出
  seahi serial set <pane> --baud 115200 [--parity none] [--line-ending crlf] [--dtr on|off] ...
  seahi serial read [<pane>] [--direction rx|tx|both] [--lines 50] [--since <seq>] [--wait <ms>] [--follow]
                                      读收发内容；--follow 持续增量
  seahi qcmd list [<pane>]            快速指令列表
  seahi qcmd add <pane> [--group <n|名>] [--value <text>] [--seq N] [--timeout-ms N] [--hex on|off]
  seahi qcmd update <pane> <index> [--value ...] [--seq N] [--timeout-ms N] [--hex on|off]
  seahi qcmd remove <pane> <index>
  seahi qcmd run <pane> <index>       执行该快速指令
  seahi qcmd loop <pane> start|stop   启停循环发送
  seahi qcmd export <pane> <file>     导出副本（与界面导出同格式）
  seahi qcmd file mount <pane> <file> 挂载外部快速指令文件
  seahi qcmd file reload <pane>
  seahi qcmd file unmount <pane>
  seahi workflow list [<pane>]
  seahi workflow add <pane> --name <名> --conditions <JSON> --actions <JSON> [--enabled on|off]
  seahi workflow update <pane> <rule-id> [...]
  seahi workflow remove <pane> <rule-id>
  seahi workflow run <pane> <rule-id> --yes    启动规则（危险，需确认）
  seahi workflow stop <pane> <rule-id>
  seahi workflow events [<pane>]
  seahi log channels
  seahi log tail <channel> [--lines 50] [--since <seq>] [--follow] [--interval 250]
  seahi log search <pattern> [--channel <name>] [--mode lines|matches|count] [--regex] [--case-sensitive] [--limit N] [--context N]
  seahi log stats
  seahi log clear [channel]
  seahi log export <channel> <file> [--lines 2000]
  seahi log cache list
  seahi log cache clear --yes         删除磁盘会话日志缓存
  seahi ui state [--section <name>] 界面状态快照
  seahi ui list [--panel <panel>] [--query <text>] [--kind <kind>] [--limit N] [--cursor C]
  seahi ui describe <path> / get <path>
  seahi ui set <path> <value>        设置控件（波特率 110..4000000 领域校验）
  seahi ui click <path>              等价 ui set true（不是取反；关闭开关用 ui set <path> false）
  seahi ui page <serial|wsl|adb|ble>   切换窗口页面
  seahi theme get
  seahi theme set <default|japanese|poetic|ink|peach|autumn> [--mode dark|light]
  seahi config get [key]              读 config.json 的快照（支持点路径）
  seahi config export <file>          导出 config.json
  seahi config backup                 备份 config.json 到 config.json.bak
  seahi config set <key> <value>      改现有键（点路径，值按 JSON 解析否则字符串）；写盘后页内重载生效
  seahi config import <file>          导入配置 JSON；写盘后页内重载生效（不重启进程）
  seahi wsl distros                   发行版列表与运行状态
  seahi wsl serial-devices            WSL 内的 /dev/tty* 设备
  seahi wsl start|stop <distro>       启动 / 关闭 WSL 发行版
  seahi wsl terminal <distro>         打开该发行版终端（Windows Terminal / conhost）
  seahi wsl usb list                  USB 设备、busid、共享/映射状态
  seahi wsl usb auto <busid> on|off   USB 设备自动映射开关（按 vidpid 记配置）
  seahi wsl usb attach <busid> [--distro <name>]  映射 USB 到 WSL（已共享的设备无需授权）
  seahi wsl usb detach <busid>        取消 USB 的 WSL 映射
  seahi wsl usb bind <busid>          共享 USB 设备（需管理员权限）
  seahi wsl usb unbind <busid>        取消共享（需管理员权限）
  seahi adb devices                   ADB 设备列表
  seahi adb tool status               adb 可执行文件与版本
  seahi adb exec [--serial <id>] <command> [args...]  执行 adb 命令（非 shell）
  seahi adb shell open [--serial <id>]                 打开 ADB 交互 shell（界面终端）
  seahi adb shell write <command>                     写入命令（文本里的 \n 会转成换行）
  seahi adb shell read [--follow] [--lines N] [--since <seq>]
  seahi adb shell resize <cols> <rows>
  seahi adb shell close
  seahi ble state
  seahi ble adapters
  seahi ble scan start|stop
  seahi ble devices [--limit N] [--offset N]
  seahi ble output [--limit N] [--since <seq>]
  seahi ble services
  seahi ble disconnect
  seahi ble cts '<hex bytes>'         CTS 时间解码（0x2A2B/2A0F/2A14）
  seahi ble connect <addr> [--direct] 连接设备（地址不在列表时自动直连）
  seahi ble pair <addr> [--yes]       发起 Windows 配对（--yes 自动确认 ConfirmOnly 请求）
  seahi ble read <uuid>
  seahi ble write <uuid> <data> [--format text|hex] [--line-ending none|cr|lf|crlf] [--write-type write|write_without_response]
  seahi ble subscribe <uuid> on|off
  seahi ble rssi
  seahi ble mtu
  seahi ble descriptor read <charUuid> <descUuid>
  seahi ble descriptor write <charUuid> <descUuid> <hex>
  seahi update check                  检查新版本
  seahi update download [--force]     下载更新包；--force 可重新下载当前最新安装包
  seahi update install [file]         启动安装程序并退出应用（默认用最近下载的包）
  seahi nodered status|open|hide              Node-RED 编辑器状态 / 打开画布 / 隐藏
  seahi nodered undock|detach                 画布脱离主窗口（浮动显示）
  seahi nodered dock|attach                   画布嵌回主窗口
  seahi nodered flows export <file>  导出当前 Node-RED 流程（JSON 数组）
  seahi nodered flows import <file>  暂存流程文件（下一步 deploy）
  seahi nodered deploy               部署暂存流程（无暂存则重部署当前流程）
  seahi nodered flow get <id>        读取单个 flow（tab）及其节点
  seahi nodered flow create <file>   新增单个 flow（POST /flow，服务器分配新 id）
  seahi nodered flow update <id> <file>  整体更新单个 flow（PUT /flow/:id）
  seahi nodered flow delete <id> --yes   删除单个 flow（DELETE /flow/:id）
  seahi diag export <file>            导出 JSON 诊断包
  seahi pane list                     列出串口/WSL 分栏（含默认、连接、端口、波特率）
  seahi pane add                      新增额外串口分栏（切回串口页后加）
  seahi pane remove <pane>            移除额外串口分栏/WSL 分栏（需先断开连接）
  seahi pane rename <pane> <name>     重命名分栏（持久化 paneName，DOM title 同步）
  seahi doctor                        环境与实例诊断
  seahi version                       显示 CLI 版本

全局选项:
  --instance <id>, -i <id>            目标实例 PID（多实例时必须指定）
  --json                              结构化输出（instance list/show、app info、serial ports/panes/state/open/close/send/history/clear/set/read、start）
  SEAHI_INSTANCE=<id>                 环境变量指定目标实例

完整命令列表与完成状态：doc/CLI.md
";

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointFile {
    #[serde(default)]
    proto: Option<u32>,
    pid: u32,
    port: u16,
    token: String,
    #[serde(default)]
    started_at: Option<u64>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    exe: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn app_dir() -> Option<PathBuf> {
    env::var_os("APPDATA").map(|p| PathBuf::from(p).join("seahi-serial"))
}

fn instances_dir() -> Option<PathBuf> {
    app_dir().map(|d| d.join("instances"))
}

fn default_instance_file() -> Option<PathBuf> {
    app_dir().map(|d| d.join("cli-default-instance"))
}

fn labels_file() -> Option<PathBuf> {
    app_dir().map(|d| d.join("cli-labels.json"))
}

fn read_labels() -> HashMap<String, String> {
    labels_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
        .unwrap_or_default()
}

fn label_for(pid: u32) -> Option<String> {
    read_labels().get(&pid.to_string()).cloned().filter(|s| !s.trim().is_empty())
}

fn set_label(pid: u32, label: &str) -> Result<(), String> {
    let Some(p) = labels_file() else { return Err("找不到应用配置目录".to_string()); };
    let mut m = read_labels();
    m.insert(pid.to_string(), label.to_string());
    if let Some(parent) = p.parent() { let _ = fs::create_dir_all(parent); }
    fs::write(&p, serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?)
        .map_err(|e| format!("写实例标签失败: {e}"))
}

fn endpoint_files() -> Vec<EndpointFile> {
    let Some(dir) = instances_dir() else { return Vec::new() };
    let Ok(rd) = fs::read_dir(&dir) else { return Vec::new() };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let path = ent.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if let Ok(ep) = serde_json::from_str::<EndpointFile>(&text) {
            out.push(ep);
        }
    }
    out
}

fn rpc(ep: &EndpointFile, op: &str, args: Value) -> Result<Value, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], ep.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
        .map_err(|e| format!("连接实例 {} 失败: {e}", ep.pid))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut line = serde_json::to_string(&json!({
        "token": ep.token,
        "op": op,
        "args": args,
    }))
    .unwrap_or_default();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("向实例 {} 发送请求失败: {e}", ep.pid))?;
    stream.flush().ok();

    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .map_err(|e| format!("读取实例 {} 的响应失败: {e}", ep.pid))?;
    let v: Value = serde_json::from_str(&response)
        .map_err(|e| format!("实例 {} 的响应不是合法 JSON: {e}", ep.pid))?;
    if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    } else {
        let code = v.get("code").and_then(|x| x.as_str()).unwrap_or("error");
        let msg = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误");
        Err(format!("[{code}] {msg}"))
    }
}

fn live_instances() -> Vec<(EndpointFile, Value)> {
    endpoint_files()
        .into_iter()
        .filter_map(|ep| match rpc(&ep, "ping", json!({})) {
            Ok(info) => Some((ep, info)),
            Err(_) => None,
        })
        .collect()
}

fn id_of(ep: &EndpointFile) -> String {
    ep.pid.to_string()
}

fn live_line(ep: &EndpointFile, info: &Value) -> String {
    let version = info.get("version").and_then(|v| v.as_str()).unwrap_or("?");
    let profile = info.get("profile").and_then(|v| v.as_str()).unwrap_or("?");
    let started = info.get("startedAt").and_then(|v| v.as_u64()).unwrap_or(0);
    let exe = info.get("exe").and_then(|v| v.as_str()).unwrap_or("");
    let label = label_for(ep.pid).unwrap_or_default();
    format!(
        "{:<8} {:<12} {:<9} {:<8} {:<20} {}",
        id_of(ep),
        label,
        version,
        profile,
        fmt_time(started),
        exe
    )
}

fn fmt_time(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn read_default_instance() -> Option<String> {
    let p = default_instance_file()?;
    let s = fs::read_to_string(p).ok()?;
    let t = s.trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

fn select_instance(flag: Option<&str>) -> Result<(EndpointFile, Value), String> {
    let live = live_instances();
    let explicit = flag
        .map(|s| s.to_string())
        .or_else(|| env::var("SEAHI_INSTANCE").ok().filter(|s| !s.trim().is_empty()));
    if let Some(id) = explicit {
        if let Some(hit) = live.iter().find(|(ep, _)| id_of(ep) == id.trim()) {
            return Ok(hit.clone());
        }
        return Err(format!(
            "未找到运行中的实例 {id}。当前存活实例：{}",
            list_ids_brief(&live)
        ));
    }
    // 默认实例只是"未显式指定时的提示"，陈旧 PID 不能阻断单实例自动选择；
    // 明确 --instance / SEAHI_INSTANCE 仍然严格不匹配就报错。
    if let Some(id) = read_default_instance() {
        if let Some(hit) = live.iter().find(|(ep, _)| id_of(ep) == id.trim()) {
            return Ok(hit.clone());
        }
        if let Some(p) = default_instance_file() { let _ = fs::remove_file(p); }
    }
    match live.len() {
        0 => Err("没有运行中的 SeaHi Serial 实例。可先运行 `seahi start`。".to_string()),
        1 => Ok(live.into_iter().next().unwrap()),
        _ => Err(format!(
            "发现 {} 个实例，必须用 --instance <id> 指定目标（或先 `seahi instance use <id>`）:\n{}",
            live.len(),
            live.iter().map(|(ep, info)| live_line(ep, info)).collect::<Vec<_>>().join("\n")
        )),
    }
}

fn list_ids_brief(live: &[(EndpointFile, Value)]) -> String {
    if live.is_empty() {
        "（无）".to_string()
    } else {
        live.iter().map(|(ep, _)| id_of(ep)).collect::<Vec<_>>().join(", ")
    }
}

fn cmd_instance_list(json_out: bool) -> i32 {
    let live = live_instances();
    if json_out {
        let arr: Vec<Value> = live.iter().map(|(ep, info)| {
            let mut v = info.clone();
            if let Some(l) = label_for(ep.pid) { v["label"] = json!(l); }
            v
        }).collect();
        println!("{}", serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_string()));
        return 0;
    }
    if live.is_empty() {
        println!("没有运行中的 SeaHi Serial 实例");
        return 0;
    }
    println!("{:<8} {:<12} {:<9} {:<8} {:<20} {}", "ID", "LABEL", "VERSION", "PROFILE", "STARTED", "EXE");
    for (ep, info) in &live {
        println!("{}", live_line(ep, info));
    }
    0
}

fn cmd_instance_show(instance: Option<&str>, json_out: bool) -> i32 {
    match select_instance(instance) {
        Ok((ep, info)) => {
            let label = label_for(ep.pid);
            if json_out {
                let mut v = info.clone();
                if let Some(l) = &label { v["label"] = json!(l); }
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                println!("实例 ID:     {}", info.get("id").and_then(|v| v.as_str()).unwrap_or("?"));
                if let Some(l) = &label { println!("标签:        {l}"); }
                println!("版本:        {} ({})", info.get("version").and_then(|v| v.as_str()).unwrap_or("?"),
                    info.get("profile").and_then(|v| v.as_str()).unwrap_or("?"));
                println!("启动时间:    {}", fmt_time(info.get("startedAt").and_then(|v| v.as_u64()).unwrap_or(0)));
                if let Some(up) = info.get("uptimeMs").and_then(|v| v.as_u64()) {
                    println!("运行时长:    {:.1} 秒", up as f64 / 1000.0);
                }
                println!("可执行文件:  {}", info.get("exe").and_then(|v| v.as_str()).unwrap_or("?"));
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 3 }
    }
}

fn cmd_instance_focus(instance: Option<&str>) -> i32 {
    let (ep, _) = match select_instance(instance) {
        Ok(v) => v,
        Err(e) => { eprintln!("{e}"); return 3; }
    };
    match rpc(&ep, "instance.focus", json!({})) {
        Ok(_) => { println!("已将实例 {} 的窗口带到前台", id_of(&ep)); 0 }
        Err(e) => { eprintln!("{e}"); 4 }
    }
}

fn cmd_instance_use(id: &str) -> i32 {
    let live = live_instances();
    if !live.iter().any(|(ep, _)| id_of(ep) == id) {
        eprintln!("未找到运行中的实例 {id}。当前存活实例：{}", list_ids_brief(&live));
        return 3;
    }
    let Some(p) = default_instance_file() else { eprintln!("找不到应用配置目录"); return 1 };
    if let Some(parent) = p.parent() { let _ = fs::create_dir_all(parent); }
    match fs::write(&p, format!("{id}\n")) {
        Ok(_) => { println!("默认实例已设为 {id}"); 0 }
        Err(e) => { eprintln!("写默认实例失败: {e}"); 1 }
    }
}

fn cmd_app_info(instance: Option<&str>, json_out: bool) -> i32 {
    let (ep, _) = match select_instance(instance) {
        Ok(v) => v,
        Err(e) => { eprintln!("{e}"); return 3; }
    };
    match rpc(&ep, "app.info", json!({})) {
        Ok(info) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&info).unwrap_or_default());
            } else {
                println!("SeaHi Serial {} ({})", info.get("version").and_then(|v| v.as_str()).unwrap_or("?"),
                    info.get("profile").and_then(|v| v.as_str()).unwrap_or("?"));
                println!("PID: {}  OS: {}  ARCH: {}",
                    info.get("pid").and_then(|v| v.as_u64()).unwrap_or(0),
                    info.get("os").and_then(|v| v.as_str()).unwrap_or("?"),
                    info.get("arch").and_then(|v| v.as_str()).unwrap_or("?"));
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 4 }
    }
}

fn cmd_serial_ports(instance: Option<&str>, json_out: bool) -> i32 {
    let (ep, _) = match select_instance(instance) {
        Ok(v) => v,
        Err(e) => { eprintln!("{e}"); return 3; }
    };
    match rpc(&ep, "serial.ports", json!({})) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                let Some(arr) = v.as_array() else { eprintln!("返回值不是数组"); return 4 };
                if arr.is_empty() {
                    println!("没有可用的串口");
                } else {
                    for p in arr {
                        println!("{:<8} {}", p.get("port").and_then(|x| x.as_str()).unwrap_or("?"),
                            p.get("friendlyName").and_then(|x| x.as_str()).unwrap_or(""));
                    }
                }
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 4 }
    }
}

fn selected_rpc(instance: Option<&str>, op: &str, args: Value) -> Result<Value, (i32, String)> {
    let (ep, _) = select_instance(instance).map_err(|e| (3, e))?;
    rpc(&ep, op, args).map_err(|e| (4, e))
}

fn print_rpc_error(e: (i32, String)) -> i32 {
    eprintln!("{}", e.1);
    e.0
}

fn split_opts(tokens: &[String]) -> (Vec<String>, HashMap<String, String>) {
    let mut pos = Vec::new();
    let mut opts = HashMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if let Some(k) = t.strip_prefix("--") {
            if let Some((k, v)) = k.split_once('=') {
                opts.insert(k.to_string(), v.to_string());
                i += 1;
            } else if i + 1 < tokens.len() && !tokens[i + 1].starts_with("--")
                && (!is_bool_flag(k) || parse_switch(&tokens[i + 1]).is_some()) {
                opts.insert(k.to_string(), tokens[i + 1].clone());
                i += 2;
            } else {
                opts.insert(k.to_string(), "true".to_string());
                i += 1;
            }
        } else {
            pos.push(t.clone());
            i += 1;
        }
    }
    (pos, opts)
}

/// 只用于开关的选项名。它们后面跟的若是位置参数（不是 true/false/on/off 等布尔字面量），
/// 不能被吞成值：`serial send main --hex 30 31` 的 30 是数据；`--follow pane` 的 pane 是分栏。
/// `--hex on|off` 这种显式布尔值仍会消费下一个 token。等号写法（--yes=false）在 split 的
/// 前一个分支已处理，flag() 再按布尔字面量判定，避免 contains_key("yes") 把 false 也当同意。
fn is_bool_flag(k: &str) -> bool {
    matches!(k, "yes" | "confirm" | "force" | "follow" | "regex" | "case-sensitive" | "direct" | "hex")
}

trait CliFlagMap {
    fn flag(&self, key: &str) -> bool;
}

impl CliFlagMap for HashMap<String, String> {
    fn flag(&self, key: &str) -> bool {
        self.get(key).map(|v| parse_switch(v).unwrap_or(false)).unwrap_or(false)
    }
}

/// 统一拒绝未声明的选项，避免拼错参数/--dry-run 等被静默忽略后仍真正执行 RPC。
fn reject_unknown_options(opts: &HashMap<String, String>, allowed: &[&str]) -> bool {
    if let Some(bad) = opts.keys().find(|k| !allowed.contains(&k.as_str())) {
        eprintln!("未知选项 --{bad}");
        return true;
    }
    false
}

fn cmd_serial_panes(instance: Option<&str>, json_out: bool) -> i32 {
    match selected_rpc(instance, "serial.panes", json!({})) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                let panes = v.get("panes").and_then(|x| x.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                println!("分栏: {panes}");
                if let Some(d) = v.get("defaultPane").and_then(|x| x.as_str()) {
                    println!("默认: {d}");
                }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_serial_state(instance: Option<&str>, json_out: bool, pane: &str) -> i32 {
    match selected_rpc(instance, "serial.state", json!({"pane": pane})) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                println!("分栏: {}", v.get("pane").and_then(|x| x.as_str()).unwrap_or(pane));
                println!("连接: {}", if v.get("isConnected").and_then(|x| x.as_bool()).unwrap_or(false) { "是" } else { "否" });
                println!("端口: {}", v.get("port").and_then(|x| x.as_str()).unwrap_or(""));
                println!("波特率: {}", v.get("baud").map(|x| x.to_string()).unwrap_or_default());
                println!("帧: {} / {} / {}", v.get("dataBits").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("stopBits").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("parity").and_then(|x| x.as_str()).unwrap_or("?"));
                println!("视图: {}  发送模式: {}  行尾: {}", v.get("viewMode").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("sendAs").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("lineEnding").and_then(|x| x.as_str()).unwrap_or("?"));
                println!("DTR={} RTS={}", v.get("dtr").map(|x| x.to_string()).unwrap_or_default(),
                    v.get("rts").map(|x| x.to_string()).unwrap_or_default());
                println!("输出行数: {}", v.get("outputLines").and_then(|x| x.as_u64()).unwrap_or(0));
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_serial_clear(instance: Option<&str>, json_out: bool, pane: &str) -> i32 {
    match selected_rpc(instance, "serial.clear", json!({"pane": pane})) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                println!("已清空分栏 {}", v.get("pane").and_then(|x| x.as_str()).unwrap_or(pane));
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_serial_history(instance: Option<&str>, json_out: bool, pane: &str, limit: Option<&str>) -> i32 {
    let mut args = json!({"pane": pane});
    if let Some(l) = limit {
        match l.parse::<u64>() {
            Ok(n) => args["limit"] = json!(n),
            Err(_) => { eprintln!("--limit 必须是整数"); return 2; }
        }
    }
    match selected_rpc(instance, "serial.history", args) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_serial_send(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if let Some(bad) = opts.keys().find(|k| !["hex", "line-ending"].contains(&k.as_str())) {
        eprintln!("未知选项 --{bad}（serial send 支持 --hex / --line-ending）");
        return 2;
    }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let data = if pos.len() > 1 { pos[1..].join(" ") } else { String::new() };
    if data.is_empty() {
        eprintln!("用法: seahi serial send <pane> <data> [--hex] [--line-ending crlf]");
        return 2;
    }
    let mut args = json!({"pane": pane, "data": data, "hex": opts.flag("hex")});
    if let Some(le) = opts.get("line-ending") {
        args["lineEnding"] = json!(le);
    }
    match selected_rpc(instance, "serial.send", args) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                println!("已发送（分栏 {}）", v.get("pane").and_then(|x| x.as_str()).unwrap_or(&pane));
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_serial_connected(instance: Option<&str>, json_out: bool, tokens: &[String], open: bool) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let allowed: &[&str] = if open { &["port", "baud"] } else { &[] };
    if reject_unknown_options(&opts, allowed) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let mut args = json!({"pane": pane});
    if open {
        if let Some(port) = opts.get("port") {
            args["port"] = json!(port);
        }
        if let Some(baud) = opts.get("baud") {
            match baud.parse::<u64>() {
                Ok(n) => args["baud"] = json!(n),
                Err(_) => { eprintln!("--baud 必须是整数"); return 2; }
            }
        }
    }
    match selected_rpc(instance, if open { "serial.open" } else { "serial.close" }, args) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                println!("分栏 {}：{}", v.get("pane").and_then(|x| x.as_str()).unwrap_or(&pane),
                    if v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false) { "已连接" } else { "未连接" });
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn parse_switch(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

fn cmd_serial_set(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let text_fields = [
        ("baud", "baud"), ("data-bits", "dataBits"), ("stop-bits", "stopBits"),
        ("parity", "parity"), ("view-mode", "viewMode"), ("line-ending", "lineEnding"),
        ("port", "port"),
    ];
    let bool_fields = [
        ("dtr", "dtr"), ("rts", "rts"), ("auto-scroll", "autoScroll"),
        ("auto-reconnect", "autoReconnect"), ("line-num", "lineNum"),
        ("timestamp", "timestamp"), ("echo", "echo"),
        ("terminal-mode", "terminalMode"), ("line-buf", "lineBuf"), ("adv-open", "advOpen"),
    ];
    let known = || text_fields.iter().map(|(a, _)| *a).chain(bool_fields.iter().map(|(a, _)| *a))
        .chain(std::iter::once("json"));
    if let Some(bad) = opts.keys().find(|k| !known().any(|x| x == k.as_str())) {
        eprintln!("未知选项 --{bad}");
        return 2;
    }
    let mut items: Vec<Value> = Vec::new();
    for (flag, key) in text_fields {
        if let Some(v) = opts.get(flag) {
            items.push(json!({"name": key, "value": v}));
        }
    }
    for (flag, key) in bool_fields {
        if let Some(v) = opts.get(flag) {
            let Some(b) = parse_switch(v) else {
                eprintln!("--{flag} 需要 on/off/true/false（收到 {v}）");
                return 2;
            };
            items.push(json!({"name": key, "value": b}));
        }
    }
    if items.is_empty() {
        eprintln!("用法: seahi serial set <pane> [--baud 115200] [--data-bits 8] [--stop-bits 1] [--parity none] [--line-ending crlf] [--view-mode text] [--dtr on|off] [--rts on|off] [--echo on|off] [--auto-scroll on|off] ...");
        return 2;
    }
    match selected_rpc(instance, "serial.apply", json!({"pane": pane, "items": items})) {
        Ok(v) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                if let Some(applied) = v.get("applied").and_then(|x| x.as_array()) {
                    for a in applied {
                        let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("?");
                        if a.get("skipped").and_then(|x| x.as_bool()) == Some(true) {
                            println!("{}: 已置灰，跳过", name);
                        } else {
                            println!("{}: {} → {}", name,
                                a.get("from").map(|x| x.to_string()).unwrap_or_default(),
                                a.get("to").map(|x| x.to_string()).unwrap_or_default());
                        }
                    }
                }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn print_serial_read(v: &Value, json_out: bool) {
    if json_out {
        println!("{}", serde_json::to_string(v).unwrap_or_default());
        return;
    }
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        return;
    };
    if items.is_empty() {
        println!("（无收发内容）");
        return;
    }
    for it in items {
        let ts = it.get("ts").and_then(|x| x.as_str()).unwrap_or("");
        let dir = it.get("dir").and_then(|x| x.as_str()).unwrap_or("?");
        let seq = it.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
        let src = it.get("src").and_then(|x| x.as_str()).unwrap_or("none");
        let text = it.get("text").and_then(|x| x.as_str()).unwrap_or("");
        if src != "none" && !src.is_empty() {
            println!("{ts} [{dir}] #{seq} ({src}) {text}");
        } else {
            println!("{ts} [{dir}] #{seq} {text}");
        }
    }
}

fn read_cursor(v: &Value, dir: &str) -> Option<u64> {
    v.get("channels").and_then(|c| c.get(dir)).and_then(|c| c.get("nextSinceSeq")).and_then(|x| x.as_u64())
}

fn cmd_serial_read(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &["direction", "lines", "wait", "interval", "since", "follow"]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let direction = opts.get("direction").cloned().unwrap_or_else(|| "both".to_string());
    let lines = match opts.get("lines").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) if (1..=2000).contains(&n) => n,
        Some(_) => { eprintln!("--lines 必须是 1..2000 的整数"); return 2; }
        None => 50,
    };
    let wait_ms = match opts.get("wait").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) => n,
        Some(Err(_)) => { eprintln!("--wait 必须是整数毫秒"); return 2; }
        None => 0,
    };
    let interval_ms = match opts.get("interval").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) if n >= 50 => n,
        Some(_) => { eprintln!("--interval 必须是 >=50 的整数毫秒"); return 2; }
        None => 250,
    };
    let since = match opts.get("since").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) => Some(n),
        Some(Err(_)) => { eprintln!("--since 必须是整数 seq"); return 2; }
        None => None,
    };
    let follow = opts.flag("follow");
    let mut args = json!({"pane": pane, "direction": direction, "lines": lines});
    if let Some(s) = since { args["sinceSeq"] = json!(s); }

    let mut v = match selected_rpc(instance, "serial.read", args.clone()) {
        Ok(v) => v,
        Err(e) => return print_rpc_error(e),
    };
    if wait_ms > 0 && v.get("count").and_then(|x| x.as_u64()).unwrap_or(0) == 0 {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(150));
            if let Ok(nv) = selected_rpc(instance, "serial.read", args.clone()) {
                v = nv;
                if v.get("count").and_then(|x| x.as_u64()).unwrap_or(0) > 0 { break; }
            }
        }
    }
    print_serial_read(&v, json_out);
    if !follow {
        return 0;
    }
    let mut since_rx = read_cursor(&v, "rx").or(since);
    let mut since_tx = read_cursor(&v, "tx").or(since);
    loop {
        std::thread::sleep(Duration::from_millis(interval_ms));
        let mut a = json!({"pane": pane, "direction": direction, "lines": lines});
        if let Some(s) = since_rx { a["sinceRx"] = json!(s); }
        if let Some(s) = since_tx { a["sinceTx"] = json!(s); }
        match selected_rpc(instance, "serial.read", a) {
            Ok(nv) => {
                if nv.get("count").and_then(|x| x.as_u64()).unwrap_or(0) > 0 {
                    print_serial_read(&nv, json_out);
                    // follow 使用每通道自己的游标
                    if let Some(s) = read_cursor(&nv, "rx") { since_rx = Some(s); }
                    if let Some(s) = read_cursor(&nv, "tx") { since_tx = Some(s); }
                }
                v = nv;
            }
            Err(e) => { return print_rpc_error(e); }
        }
    }
}

fn qcmd_item_patch(opts: &HashMap<String, String>) -> Result<Value, String> {
    let allowed = ["value", "seq", "timeout-ms", "hex", "group"];
    if let Some(bad) = opts.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("未知选项 --{bad}"));
    }
    let mut p = serde_json::Map::new();
    if let Some(v) = opts.get("value") { p.insert("value".into(), json!(v)); }
    if let Some(v) = opts.get("seq") {
        p.insert("seq".into(), json!(v.parse::<u64>().map_err(|_| "--seq 必须是非负整数".to_string())?));
    }
    if let Some(v) = opts.get("timeout-ms") {
        p.insert("timeoutMs".into(), json!(v.parse::<u64>().map_err(|_| "--timeout-ms 必须是非负整数".to_string())?));
    }
    if let Some(v) = opts.get("hex") {
        let b = parse_switch(v).ok_or_else(|| "--hex 需要 on/off/true/false".to_string())?;
        p.insert("hex".into(), json!(b));
    }
    Ok(Value::Object(p))
}

fn print_pretty(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn cmd_qcmd_list(instance: Option<&str>, json_out: bool, pane: &str) -> i32 {
    match selected_rpc(instance, "serial.quick", json!({"action": "quickList", "pane": pane})) {
        Ok(v) => {
            if json_out {
                print_pretty(&v);
            } else {
                let items = v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                println!("分栏 {}：{} 条，来源 {}，循环 {}{}",
                    pane, items.len(), v.get("source").and_then(|x| x.as_str()).unwrap_or("?"),
                    if v.pointer("/loop/on").and_then(|x| x.as_bool()).unwrap_or(false) { "开" } else { "关" },
                    v.get("file").and_then(|x| x.as_str()).map(|f| format!("，文件 {f}")).unwrap_or_default());
                for it in &items {
                    println!("  #{} [{}] seq={} timeout={}ms hex={} {}{}",
                        it.get("index").and_then(|x| x.as_u64()).unwrap_or(0),
                        it.get("group").and_then(|x| x.as_str()).unwrap_or(""),
                        it.get("seq").map(|x| x.to_string()).unwrap_or_default(),
                        it.get("timeoutMs").map(|x| x.to_string()).unwrap_or_default(),
                        it.get("hex").and_then(|x| x.as_bool()).unwrap_or(false),
                        it.get("value").and_then(|x| x.as_str()).unwrap_or(""),
                        "");
                }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_add(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let patch = match qcmd_item_patch(&opts) {
        Ok(v) => v,
        Err(e) => { eprintln!("{e}"); return 2; }
    };
    if let Some(bad) = opts.keys().find(|k| !["value", "seq", "timeout-ms", "hex", "group"].contains(&k.as_str())) {
        eprintln!("未知选项 --{bad}");
        return 2;
    }
    let mut payload = json!({"action": "quickAdd", "pane": pane});
    // 界面添加指令默认进第一个组；CLI 省略 --group 时也按组序号 0 处理。
    let group = opts.get("group").cloned().unwrap_or_else(|| "0".to_string());
    payload["group"] = match group.parse::<u64>() { Ok(n) => json!(n), Err(_) => json!(group) };
    if let Some(obj) = patch.as_object() {
        for (k, v) in obj { payload[k] = v.clone(); }
    }
    match selected_rpc(instance, "serial.quick", payload) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("已添加指令 #{}", v.get("index").map(|x| x.to_string()).unwrap_or_default()); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_update(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(idx) = pos.get(1).and_then(|s| s.parse::<u64>().ok()) else {
        eprintln!("用法: seahi qcmd update <pane> <index> [--value ...] [--seq N] [--timeout-ms N] [--hex on|off]");
        return 2;
    };
    let patch = match qcmd_item_patch(&opts) {
        Ok(v) => v,
        Err(e) => { eprintln!("{e}"); return 2; }
    };
    if patch.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        eprintln!("至少给一个要改的字段：--value / --seq / --timeout-ms / --hex");
        return 2;
    }
    let mut payload = json!({"action": "quickUpdate", "pane": pane, "index": idx});
    for (k, v) in patch.as_object().unwrap_or(&serde_json::Map::new()).iter() { payload[k] = v.clone(); }
    match selected_rpc(instance, "serial.quick", payload) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("已更新指令 #{}", idx); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_index_action(instance: Option<&str>, json_out: bool, tokens: &[String], action: &str) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(idx) = pos.get(1).and_then(|s| s.parse::<u64>().ok()) else {
        eprintln!("用法: seahi qcmd {action} <pane> <index>");
        return 2;
    };
    let _ = opts;
    let payload = json!({"action": if action == "run" { "quickRun" } else { "quickRemove" }, "pane": pane, "index": idx});
    match selected_rpc(instance, "serial.quick", payload) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("qcmd {action} #{} 成功", idx); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_loop(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(state) = pos.get(1) else {
        eprintln!("用法: seahi qcmd loop <pane> start|stop");
        return 2;
    };
    let on = match state.to_ascii_lowercase().as_str() {
        "start" | "on" | "true" => true,
        "stop" | "off" | "false" => false,
        _ => { eprintln!("循环状态只能是 start 或 stop"); return 2; }
    };
    match selected_rpc(instance, "serial.quick", json!({"action": "quickLoop", "pane": pane, "on": on})) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("分栏 {} 循环发送：{}", pane, if on { "启动" } else { "停止" }); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_export(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(file) = pos.get(1) else {
        eprintln!("用法: seahi qcmd export <pane> <file>");
        return 2;
    };
    match ui_call(instance, "qcmdExportText", json!({"pane": pane})) {
        Ok(v) => {
            let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
            match std::fs::write(file, text) {
                Ok(_) => {
                    let info = json!({
                        "path": file, "bytes": text.len(), "pane": v.get("pane"),
                        "style": v.get("style"), "groups": v.get("groups"),
                        "upgraded": v.get("upgraded"), "defaultName": v.get("defaultName"),
                        "encoding": v.get("encoding"),
                    });
                    if json_out { print_pretty(&info); }
                    else {
                        println!("已导出快速指令副本：{file}（{} 字节，{} 组，样式 {}）", text.len(),
                            v.get("groups").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("style").and_then(|x| x.as_str()).unwrap_or("?"));
                        if v.get("upgraded").and_then(|x| x.as_bool()) == Some(true) {
                            println!("纯指令行放不下分组/顺序号/超时/HEX，已升级为 Markdown 表格");
                        }
                    }
                    0
                }
                Err(e) => { eprintln!("写导出文件失败: {e}"); 1 }
            }
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd_file(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let action = pos.first().map(|s| s.as_str()).unwrap_or("");
    let pane = pos.get(1).cloned().unwrap_or_else(|| "main".to_string());
    let (op, args) = match action {
        "mount" => {
            let Some(file) = pos.get(2) else {
                eprintln!("用法: seahi qcmd file mount <pane> <file>");
                return 2;
            };
            ("qcmd.mount", json!({"pane": pane, "path": file}))
        }
        "reload" => ("qcmd.reload", json!({"pane": pane})),
        "unmount" => ("qcmd.unmount", json!({"pane": pane})),
        _ => {
            eprintln!("用法: seahi qcmd file mount <pane> <file> | reload <pane> | unmount <pane>");
            return 2;
        }
    };
    match selected_rpc(instance, op, args) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else if action == "mount" {
                println!("已挂载快速指令文件：{}（{} 组 / {} 项，编码 {}）",
                    v.get("file").and_then(|x| x.as_str()).unwrap_or(""),
                    v.get("groups").and_then(|x| x.as_u64()).unwrap_or(0),
                    v.get("items").and_then(|x| x.as_u64()).unwrap_or(0),
                    v.get("encoding").and_then(|x| x.as_str()).unwrap_or("?"));
            } else if action == "reload" {
                println!("已重载快速指令文件：{}（{} 组 / {} 项）",
                    v.get("file").and_then(|x| x.as_str()).unwrap_or(""),
                    v.get("groups").and_then(|x| x.as_u64()).unwrap_or(0),
                    v.get("items").and_then(|x| x.as_u64()).unwrap_or(0));
            } else {
                println!("已断开快速指令文件：{}（列表保留，{} 项）", pane,
                    v.get("items").and_then(|x| x.as_u64()).unwrap_or(0));
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_qcmd(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    match sub {
        "list" => cmd_qcmd_list(instance, json_out, tail.first().map(|s| s.as_str()).unwrap_or("main")),
        "add" => cmd_qcmd_add(instance, json_out, tail),
        "update" => cmd_qcmd_update(instance, json_out, tail),
        "remove" => cmd_qcmd_index_action(instance, json_out, tail, "remove"),
        "run" => cmd_qcmd_index_action(instance, json_out, tail, "run"),
        "loop" => cmd_qcmd_loop(instance, json_out, tail),
        "export" => cmd_qcmd_export(instance, json_out, tail),
        "file" => cmd_qcmd_file(instance, json_out, tail),
        _ => {
            eprintln!("用法: seahi qcmd <list|add|update|remove|run|loop|export|file> ...");
            2
        }
    }
}

fn wf_item_patch(opts: &HashMap<String, String>) -> Result<Value, String> {
    let allowed = ["name", "enabled", "conditions", "actions"];
    if let Some(bad) = opts.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("未知选项 --{bad}"));
    }
    let mut p = serde_json::Map::new();
    if let Some(v) = opts.get("name") { p.insert("name".into(), json!(v)); }
    if let Some(v) = opts.get("enabled") {
        let b = parse_switch(v).ok_or_else(|| "--enabled 需要 on/off/true/false".to_string())?;
        p.insert("enabled".into(), json!(b));
    }
    for (opt, key) in [("conditions", "conditions"), ("actions", "actions")] {
        if let Some(v) = opts.get(opt) {
            let parsed: Value = serde_json::from_str(v)
                .map_err(|e| format!("--{opt} 不是合法 JSON: {e}"))?;
            if !parsed.is_array() {
                return Err(format!("--{opt} 必须是 JSON 数组"));
            }
            p.insert(key.into(), parsed);
        }
    }
    Ok(Value::Object(p))
}

fn cmd_workflow_list(instance: Option<&str>, json_out: bool, pane: &str) -> i32 {
    match selected_rpc(instance, "serial.quick", json!({"action": "wfList", "pane": pane})) {
        Ok(v) => {
            if json_out {
                print_pretty(&v);
            } else {
                let rules = v.get("rules").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                println!("分栏 {}：{} 条规则，运行中 {} 条",
                    pane, v.get("count").and_then(|x| x.as_u64()).unwrap_or(0),
                    v.get("runningCount").and_then(|x| x.as_u64()).unwrap_or(0));
                for r in &rules {
                    println!("  {} [enabled={} running={}] {}",
                        r.get("id").and_then(|x| x.as_str()).unwrap_or("?"),
                        r.get("enabled").and_then(|x| x.as_bool()).unwrap_or(false),
                        r.get("running").and_then(|x| x.as_bool()).unwrap_or(false),
                        r.get("name").and_then(|x| x.as_str()).unwrap_or(""));
                }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow_add(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    if !opts.contains_key("conditions") || !opts.contains_key("actions") {
        eprintln!("用法: seahi workflow add <pane> --name <名> --conditions '<JSON数组>' --actions '<JSON数组>' [--enabled on|off]");
        return 2;
    }
    let patch = match wf_item_patch(&opts) { Ok(v) => v, Err(e) => { eprintln!("{e}"); return 2; } };
    let mut payload = json!({"action": "wfAdd", "pane": pane});
    for (k, v) in patch.as_object().unwrap_or(&serde_json::Map::new()).iter() { payload[k] = v.clone(); }
    match selected_rpc(instance, "serial.quick", payload) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else { println!("已添加规则 {}（{}）", v.get("rule").and_then(|x| x.as_str()).unwrap_or("?"), v.get("name").and_then(|x| x.as_str()).unwrap_or("")); }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow_update(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(id) = pos.get(1) else {
        eprintln!("用法: seahi workflow update <pane> <rule-id> [--name ...] [--enabled on|off] [--conditions JSON] [--actions JSON]");
        return 2;
    };
    let patch = match wf_item_patch(&opts) { Ok(v) => v, Err(e) => { eprintln!("{e}"); return 2; } };
    if patch.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        eprintln!("至少给一个要改的字段：--name / --enabled / --conditions / --actions");
        return 2;
    }
    let mut payload = json!({"action": "wfUpdate", "pane": pane, "rule": id});
    for (k, v) in patch.as_object().unwrap_or(&serde_json::Map::new()).iter() { payload[k] = v.clone(); }
    match selected_rpc(instance, "serial.quick", payload) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("已更新规则 {id}"); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow_remove(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(id) = pos.get(1) else { eprintln!("用法: seahi workflow remove <pane> <rule-id>"); return 2; };
    match selected_rpc(instance, "serial.quick", json!({"action": "wfRemove", "pane": pane, "rule": id})) {
        Ok(v) => { if json_out { print_pretty(&v); } else { println!("已删除规则 {id}"); } 0 }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow_run(instance: Option<&str>, json_out: bool, tokens: &[String], on: bool) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &["yes", "confirm"]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    let Some(id) = pos.get(1) else { eprintln!("用法: seahi workflow {} <pane> <rule-id>", if on { "run --yes" } else { "stop" }); return 2; };
    if on && !(opts.flag("yes") || opts.flag("confirm")) {
        eprintln!("运行工作流是危险动作：命中后会自动往设备发数据。确认请在命令后加 --yes。");
        return 2;
    }
    let confirmed = opts.flag("yes") || opts.flag("confirm");
    match selected_rpc(instance, "serial.quick", json!({"action": "wfToggle", "pane": pane, "rule": id, "on": on, "confirm": confirmed})) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else { println!("规则 {id}：{}", if v.get("running").and_then(|x| x.as_bool()).unwrap_or(false) { "运行中" } else { "已停止" }); }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow_events(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &[]) { return 2; }
    let pane = pos.first().cloned().unwrap_or_else(|| "main".to_string());
    match selected_rpc(instance, "workflow.events", json!({"pane": pane})) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else {
                let ev = v.get("events").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                if ev.is_empty() { println!("（无工作流事件）"); }
                for e in ev { println!("{}", e.as_str().unwrap_or("")); }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_workflow(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    match sub {
        "list" => cmd_workflow_list(instance, json_out, tail.first().map(|s| s.as_str()).unwrap_or("main")),
        "add" => cmd_workflow_add(instance, json_out, tail),
        "update" => cmd_workflow_update(instance, json_out, tail),
        "remove" => cmd_workflow_remove(instance, json_out, tail),
        "run" => cmd_workflow_run(instance, json_out, tail, true),
        "stop" => cmd_workflow_run(instance, json_out, tail, false),
        "events" => cmd_workflow_events(instance, json_out, tail),
        _ => { eprintln!("用法: seahi workflow <list|add|update|remove|run|stop|events> ..."); 2 }
    }
}

fn print_log_tail(v: &Value, json_out: bool) {
    if json_out {
        println!("{}", serde_json::to_string(v).unwrap_or_default());
        return;
    }
    let lines = v.get("lines").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    if lines.is_empty() {
        println!("（无日志）");
        return;
    }
    let channel = v.get("channel").and_then(|x| x.as_str()).unwrap_or("");
    for l in lines {
        println!("{} [{}] #{} [{}|{}|{}] {}",
            l.get("ts").and_then(|x| x.as_str()).unwrap_or(""),
            channel,
            l.get("seq").and_then(|x| x.as_u64()).unwrap_or(0),
            l.get("level").and_then(|x| x.as_str()).unwrap_or(""),
            l.get("dir").and_then(|x| x.as_str()).unwrap_or(""),
            l.get("src").and_then(|x| x.as_str()).unwrap_or(""),
            l.get("text").and_then(|x| x.as_str()).unwrap_or(""));
    }
}

fn cmd_log_channels(instance: Option<&str>, json_out: bool) -> i32 {
    match selected_rpc(instance, "log.channels", json!({})) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else {
                let chans = v.get("channels").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                println!("通道 {} 个，合计 {} 字节", chans.len(), v.get("totalBytes").and_then(|x| x.as_u64()).unwrap_or(0));
                for c in &chans {
                    println!("  {:<28} lines={:<5} bytes={:<7} dropped={}",
                        c.get("channel").and_then(|x| x.as_str()).unwrap_or(""),
                        c.get("lines").and_then(|x| x.as_u64()).unwrap_or(0),
                        c.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0),
                        c.get("dropped").and_then(|x| x.as_u64()).unwrap_or(0));
                }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_log_tail(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &["lines", "since", "follow", "interval"]) { return 2; }
    let Some(name) = pos.first().cloned() else {
        eprintln!("用法: seahi log tail <channel> [--lines 50] [--since <seq>] [--follow] [--interval 250]");
        return 2;
    };
    let lines = match opts.get("lines").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) if (1..=2000).contains(&n) => n,
        Some(_) => { eprintln!("--lines 必须是 1..2000 的整数"); return 2; }
        None => 50,
    };
    let since = match opts.get("since").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) => Some(n),
        Some(Err(_)) => { eprintln!("--since 必须是整数 seq"); return 2; }
        None => None,
    };
    let interval = match opts.get("interval").map(|s| s.parse::<u64>()) {
        Some(Ok(n)) if n >= 50 => n,
        Some(_) => { eprintln!("--interval 必须是 >=50 的整数毫秒"); return 2; }
        None => 250,
    };
    let follow = opts.flag("follow");
    let mut args = json!({"name": name, "lines": lines});
    if let Some(s) = since { args["since"] = json!(s); }
    let mut v = match selected_rpc(instance, "log.tail", args) {
        Ok(v) => v,
        Err(e) => return print_rpc_error(e),
    };
    print_log_tail(&v, json_out);
    if !follow { return 0; }
    let mut cursor = v.get("nextSinceSeq").and_then(|x| x.as_u64()).or(since);
    loop {
        std::thread::sleep(Duration::from_millis(interval));
        let mut a = json!({"name": name, "lines": lines});
        if let Some(s) = cursor { a["since"] = json!(s); }
        match selected_rpc(instance, "log.tail", a) {
            Ok(nv) => {
                if nv.get("returned").and_then(|x| x.as_u64()).unwrap_or(0) > 0 {
                    print_log_tail(&nv, json_out);
                    if let Some(s) = nv.get("nextSinceSeq").and_then(|x| x.as_u64()) { cursor = Some(s); }
                } else if let Some(s) = nv.get("nextSinceSeq").and_then(|x| x.as_u64()) {
                    // 空页时 tail 会回当前 seqTo；不要用它跳过尚未读取的行（保持原 cursor）
                    let _ = s;
                }
                v = nv;
            }
            Err(e) => return print_rpc_error(e),
        }
    }
}

fn cmd_log_search(instance: Option<&str>, json_out: bool, tokens: &[String]) -> i32 {
    let (pos, opts) = split_opts(tokens);
    if reject_unknown_options(&opts, &["channel", "mode", "regex", "case-sensitive", "limit", "context"]) { return 2; }
    let Some(pattern) = pos.first().cloned() else {
        eprintln!("用法: seahi log search <pattern> [--channel <name>] [--mode lines|matches|count] [--regex] [--case-sensitive] [--limit 50] [--context 0]");
        return 2;
    };
    let mut a = json!({"pattern": pattern});
    if let Some(c) = opts.get("channel") { a["channel"] = json!(c); }
    if let Some(m) = opts.get("mode") { a["mode"] = json!(m); }
    if opts.flag("regex") { a["regex"] = json!(true); }
    if opts.flag("case-sensitive") { a["caseSensitive"] = json!(true); }
    if let Some(v) = opts.get("limit") {
        match v.parse::<u64>() { Ok(n) => a["limit"] = json!(n), Err(_) => { eprintln!("--limit 必须是整数"); return 2; } }
    }
    if let Some(v) = opts.get("context") {
        match v.parse::<u64>() { Ok(n) => a["context"] = json!(n), Err(_) => { eprintln!("--context 必须是整数"); return 2; } }
    }
    match selected_rpc(instance, "log.search", a) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else {
                let mode = v.get("mode").and_then(|x| x.as_str()).unwrap_or("");
                if mode == "count" {
                    println!("命中行数 {}（处数 {}），扫描 {} 行/{} 通道",
                        v.get("total").and_then(|x| x.as_u64()).unwrap_or(0),
                        v.get("totalMatches").and_then(|x| x.as_u64()).unwrap_or(0),
                        v.get("scanned").and_then(|x| x.as_u64()).unwrap_or(0),
                        v.get("scannedChannels").and_then(|x| x.as_u64()).unwrap_or(0));
                } else if let Some(hits) = v.get("hits").and_then(|x| x.as_array()) {
                    if hits.is_empty() { println!("（无命中）"); }
                    for h in hits { println!("{}", serde_json::to_string(h).unwrap_or_default()); }
                } else { print_pretty(&v); }
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
}

fn cmd_log(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    match sub {
        "channels" => cmd_log_channels(instance, json_out),
        "tail" => cmd_log_tail(instance, json_out, tail),
        "search" => cmd_log_search(instance, json_out, tail),
        "stats" => match selected_rpc(instance, "log.stats", json!({})) {
            Ok(v) => { if json_out { print_pretty(&v); } else { print_pretty(&v); } 0 }
            Err(e) => print_rpc_error(e),
        },
        "clear" => {
            let (pos, opts) = split_opts(tail);
            if reject_unknown_options(&opts, &[]) { return 2; }
            let mut a = json!({});
            if let Some(c) = pos.first() { a["channel"] = json!(c); }
            match selected_rpc(instance, "log.clear", a) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已清空 {} 个通道", v.get("cleared").and_then(|x| x.as_u64()).unwrap_or(0)); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "export" => {
            let (pos, opts) = split_opts(tail);
            if reject_unknown_options(&opts, &["lines"]) { return 2; }
            let (Some(channel), Some(file)) = (pos.first(), pos.get(1)) else {
                eprintln!("用法: seahi log export <channel> <file> [--lines 2000]");
                return 2;
            };
            let mut a = json!({"name": channel, "path": file});
            if let Some(v) = opts.get("lines") {
                match v.parse::<u64>() { Ok(n) => a["lines"] = json!(n), Err(_) => { eprintln!("--lines 必须是整数"); return 2; } }
            }
            match selected_rpc(instance, "log.export", a) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已导出：{}（{} 字节，{} 行）", file, v.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0), v.get("lines").and_then(|x| x.as_u64()).unwrap_or(0)); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "cache" => match tail.first().map(|s| s.as_str()) {
            Some("list") => match selected_rpc(instance, "log.cache.list", json!({})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        let items = v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                        println!("日志缓存文件 {} 个", items.len());
                        for it in items { println!("  {}  {} bytes  modified={}", it.get("name").and_then(|x| x.as_str()).unwrap_or(""), it.get("size").and_then(|x| x.as_u64()).unwrap_or(0), it.get("modified").and_then(|x| x.as_u64()).unwrap_or(0)); }
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            },
            Some("clear") => {
                let (_, opts) = split_opts(&tail[1..]);
                if let Some(bad) = opts.keys().find(|k| k.as_str() != "yes") {
                    eprintln!("未知选项 --{bad}（删除缓存只接受 --yes）");
                    return 2;
                }
                let yes = opts.flag("yes");
                match selected_rpc(instance, "log.cache.clear", json!({"yes": yes})) {
                    Ok(v) => {
                        if json_out { print_pretty(&v); }
                        else { println!("已删除日志缓存文件 {} 个（失败 {} 个）",
                            v.get("removed").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("failed").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0)); }
                        0
                    }
                    Err(e) => print_rpc_error(e),
                }
            }
            _ => { eprintln!("用法: seahi log cache list | clear --yes"); 2 }
        },
        _ => { eprintln!("用法: seahi log <channels|tail|search|stats|clear|export|cache list|clear> ..."); 2 }
    }
}

fn ui_call(instance: Option<&str>, op: &str, payload: Value) -> Result<Value, (i32, String)> {
    selected_rpc(instance, "ui.call", json!({"op": op, "payload": payload}))
}

fn ui_json_scalar(s: &str) -> Value {
    match s {
        "true" => json!(true),
        "false" => json!(false),
        "null" => Value::Null,
        _ => {
            if let Ok(n) = s.parse::<i64>() { return json!(n); }
            if let Ok(n) = s.parse::<f64>() { return json!(n); }
            json!(s)
        }
    }
}

fn cmd_ui(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    let (pos, opts) = split_opts(tail);
    if reject_unknown_options(&opts, &["section", "panel", "kind", "query", "cursor", "limit"]) { return 2; }
    match sub {
        "state" => {
            let mut p = json!({});
            if let Some(sec) = opts.get("section") { p["section"] = json!(sec); }
            match ui_call(instance, "getState", p) {
                Ok(v) => { if json_out { print_pretty(&v); } else { print_pretty(&v); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "list" => {
            let mut p = json!({});
            if let Some(x) = opts.get("panel") { p["panel"] = json!(x); }
            if let Some(x) = opts.get("kind") { p["kind"] = json!(x); }
            if let Some(x) = opts.get("query") { p["query"] = json!(x); }
            if let Some(x) = opts.get("cursor") { p["cursor"] = json!(x); }
            if let Some(x) = opts.get("limit") {
                match x.parse::<u64>() { Ok(n) => p["limit"] = json!(n), Err(_) => { eprintln!("--limit 必须是整数"); return 2; } }
            }
            match ui_call(instance, "list", p) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        let cs = v.get("controls").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                        println!("控件 {} 个{}", v.get("total").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("nextCursor").and_then(|x| x.as_str()).map(|c| format!("，下一页 cursor={c}")).unwrap_or_default());
                        for c in &cs {
                            println!("  {:<45} {:<8} {:<12} {}",
                                c.get("path").and_then(|x| x.as_str()).unwrap_or(""),
                                c.get("kind").and_then(|x| x.as_str()).unwrap_or(""),
                                c.get("panel").and_then(|x| x.as_str()).unwrap_or(""),
                                c.get("label").and_then(|x| x.as_str()).unwrap_or(""));
                        }
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "describe" | "get" => {
            let Some(path) = pos.first() else { eprintln!("用法: seahi ui {sub} <path>"); return 2; };
            match ui_call(instance, if sub == "describe" { "describe" } else { "get" }, json!({"path": path})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { print_pretty(&v); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "set" => {
            let Some(path) = pos.first() else { eprintln!("用法: seahi ui set <path> <value>"); return 2; };
            if pos.len() < 2 { eprintln!("用法: seahi ui set <path> <value>"); return 2; }
            let value = ui_json_scalar(&pos[1..].join(" "));
            match ui_call(instance, "set", json!({"path": path, "value": value})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已设置 {path}"); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "click" => {
            let Some(path) = pos.first() else { eprintln!("用法: seahi ui click <path>"); return 2; };
            match ui_call(instance, "click", json!({"path": path})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已点击 {path}"); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "page" => {
            let Some(panel) = pos.first() else { eprintln!("用法: seahi ui page <serial|wsl|adb|ble>"); return 2; };
            if !["serial", "wsl", "adb", "ble"].contains(&panel.as_str()) {
                eprintln!("panel 只能是 serial / wsl / adb / ble");
                return 2;
            }
            match ui_call(instance, "revealPane", json!({"panel": panel})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已切换页面：{}", v.get("panel").and_then(|x| x.as_str()).unwrap_or(panel)); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        _ => { eprintln!("用法: seahi ui <state|list|describe|get|set|click|page> ..."); 2 }
    }
}

fn cmd_theme(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    match sub {
        "get" => match ui_call(instance, "getState", json!({"section": "theme"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    println!("主题: {}", v.get("theme").and_then(|x| x.as_str()).unwrap_or("?"));
                    println!("风格: {}", v.get("themeStyle").and_then(|x| x.as_str()).unwrap_or("?"));
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "set" => {
            let (pos, opts) = split_opts(tail);
            if reject_unknown_options(&opts, &["mode"]) { return 2; }
            let Some(style) = pos.first() else {
                eprintln!("用法: seahi theme set <default|japanese|poetic|ink|peach|autumn> [--mode dark|light]");
                return 2;
            };
            let styles = ["default", "japanese", "poetic", "ink", "peach", "autumn"];
            if !styles.contains(&style.as_str()) { eprintln!("style 只能是 {}", styles.join(" / ")); return 2; }
            let mut payload = json!({"style": style});
            if let Some(mode) = opts.get("mode") {
                if mode != "dark" && mode != "light" { eprintln!("--mode 只能是 dark 或 light"); return 2; }
                payload["mode"] = json!(mode);
            }
            match ui_call(instance, "setTheme", payload) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("主题: {} / 风格: {}", v.get("theme").and_then(|x| x.as_str()).unwrap_or("?"), v.get("themeStyle").and_then(|x| x.as_str()).unwrap_or("?")); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        _ => { eprintln!("用法: seahi theme <get|set> ..."); 2 }
    }
}

fn config_file_path() -> Option<PathBuf> {
    app_dir().map(|d| d.join("config.json"))
}

/// 跨进程 CLI 配置写锁：`config set/import` 的 flush→读→改→写→reload 期间独占。
/// 锁文件用 create_new 原子创建；drop 时删除。陈旧锁（>60s，如进程崩溃）自动清理。
struct ConfigCliLock { path: PathBuf }

impl Drop for ConfigCliLock {
    fn drop(&mut self) { let _ = fs::remove_file(&self.path); }
}

fn acquire_config_cli_lock(timeout: Duration) -> Result<ConfigCliLock, String> {
    let Some(path) = app_dir().map(|d| d.join("config.cli.lock")) else {
        return Err("找不到 APPDATA 配置目录".to_string());
    };
    let deadline = Instant::now() + timeout;
    loop {
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => { let _ = write!(f, "{}", std::process::id()); return Ok(ConfigCliLock { path }); }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(&path).and_then(|m| m.modified()).ok()
                    .and_then(|t| t.elapsed().ok()).map(|d| d > Duration::from_secs(60)).unwrap_or(false);
                if stale { let _ = fs::remove_file(&path); continue; }
                if Instant::now() >= deadline {
                    return Err(format!("另一个 CLI config set/import 正在执行（锁 {} 60 秒内未释放），本次未写入", path.display()));
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(format!("获取配置写锁失败: {e}")),
        }
    }
}

fn config_set_path(root: &mut Value, key: &str, value: Value) -> Result<(), String> {
    let parts: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() { return Err("键名不能为空".to_string()); }
    let mut cur = root;
    for (i, p) in parts.iter().enumerate() {
        if i == parts.len() - 1 {
            let Some(map) = cur.as_object_mut() else { return Err(format!("配置路径不是对象: {key}")); };
            if !map.contains_key(*p) { return Err(format!("配置中没有键: {key}")); }
            map.insert(p.to_string(), value);
            return Ok(());
        }
        let next = match cur {
            Value::Object(m) => m.get_mut(*p),
            Value::Array(a) => p.parse::<usize>().ok().and_then(|idx| a.get_mut(idx)),
            _ => None,
        };
        match next { Some(v) => cur = v, None => return Err(format!("配置中没有键: {key}")) }
    }
    unreachable!()
}

fn stop_for_config(instance: Option<&str>) -> Result<(u32, String, Option<String>), String> {
    let (ep, info) = select_instance(instance)?;
    let old = ep.pid;
    let old_label = label_for(old);
    if let Err(e) = rpc(&ep, "instance.stop", json!({})) { return Err(e); }
    if !wait_instance_gone(old, Duration::from_secs(20)) {
        return Err(format!("等待实例 {old} 退出超时，未修改配置"));
    }
    let exe = info.get("exe").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if exe.is_empty() || !std::path::Path::new(&exe).is_file() { return Err(format!("找不到原实例的可执行文件：{exe}")); }
    Ok((old, exe, old_label))
}

fn start_after_config(exe: &str, old_label: Option<String>) -> Result<(u32, Value), String> {
    let new_pid = spawn_app_detached(std::path::Path::new(exe))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(nep) = endpoint_files().into_iter().find(|e| e.pid == new_pid) {
            if let Ok(ninfo) = rpc(&nep, "ping", json!({})) {
                if let Some(l) = &old_label { let _ = set_label(new_pid, l); }
                return Ok((new_pid, ninfo));
            }
        }
        if Instant::now() >= deadline { return Err(format!("等待新实例 {new_pid} 就绪超时（30 秒）")); }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn config_write_json(path: &std::path::Path, v: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| format!("序列化配置失败: {e}"))?;
    atomic_write_text(path, &format!("{text}\n"))
}

/// `config import` 的最小结构/范围校验：能挡住 extraCount=100000 这类重启即卡死的坏配置，
/// 又不过度限制正常的手工/旧版字段。
fn validate_config_import(v: &Value) -> Result<(), String> {
    let obj = v.as_object().ok_or_else(|| "配置必须是一个 JSON 对象".to_string())?;
    for k in ["extraCount", "wslExtraCount"] {
        if let Some(x) = obj.get(k) {
            let n = x.as_u64().ok_or_else(|| format!("{k} 必须是非负整数"))?;
            if n > 64 { return Err(format!("{k}={n} 超过安全上限 64（拒绝导入）")); }
        }
    }
    if let Some(m) = obj.get("monitors") {
        let mo = m.as_object().ok_or_else(|| "monitors 必须是对象".to_string())?;
        if mo.len() > 64 { return Err(format!("monitors 有 {} 项，超过安全上限 64", mo.len())); }
        for (name, mv) in mo {
            let mo2 = mv.as_object().ok_or_else(|| format!("monitors.{name} 必须是对象"))?;
            if let Some(b) = mo2.get("baud") {
                let n = b.as_u64().or_else(|| b.as_str().and_then(|s| s.parse::<u64>().ok()))
                    .ok_or_else(|| format!("monitors.{name}.baud 必须是整数"))?;
                if !(110..=4_000_000).contains(&n) { return Err(format!("monitors.{name}.baud={n} 超出 110..4000000（拒绝导入）")); }
            }
        }
    }
    for k in ["windowWidth", "windowHeight"] {
        if let Some(x) = obj.get(k) {
            if x.as_i64().is_none() { return Err(format!("{k} 必须是整数")); }
        }
    }
    if let Some(t) = obj.get("theme") { if !t.is_string() { return Err("theme 必须是字符串".to_string()); } }
    Ok(())
}

fn atomic_write_text(path: &std::path::Path, text: &str) -> Result<(), String> {
    let tmp = path.with_file_name(format!("{}.tmp.{}", path.file_name().and_then(|s| s.to_str()).unwrap_or("config.json"), std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("写配置临时文件失败: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("替换配置文件失败: {e}"));
    }
    Ok(())
}

fn cmd_config(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    let (pos, opts) = split_opts(tail);
    if reject_unknown_options(&opts, &[]) { return 2; }
    match sub {
        "get" => {
            let mut a = json!({});
            let key = pos.first().cloned();
            if let Some(k) = &key { a["key"] = json!(k); }
            match selected_rpc(instance, "config.read", a) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else if let Some(k) = &key { print_pretty(v.get("value").unwrap_or(&Value::Null)); let _ = k; }
                    else if v.get("exists").and_then(|x| x.as_bool()) == Some(false) { println!("（配置为空）"); }
                    else { print_pretty(v.get("config").unwrap_or(&Value::Null)); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "export" => {
            let Some(file) = pos.first() else { eprintln!("用法: seahi config export <file>"); return 2; };
            match selected_rpc(instance, "config.read", json!({})) {
                Ok(v) => {
                    if v.get("exists").and_then(|x| x.as_bool()) != Some(true) {
                        eprintln!("当前配置为空（没有 config.json），无法导出");
                        return 1;
                    }
                    let text = serde_json::to_string_pretty(v.get("config").unwrap_or(&Value::Null)).unwrap_or_default();
                    match std::fs::write(file, format!("{text}\n")) {
                        Ok(_) => { println!("已导出配置：{file}"); 0 }
                        Err(e) => { eprintln!("写文件失败: {e}"); 1 }
                    }
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "backup" => match selected_rpc(instance, "config.backup", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else { println!("已备份配置：{}（{} 字节）", v.get("path").and_then(|x| x.as_str()).unwrap_or(""), v.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0)); }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "set" | "import" => {
            if sub == "set" {
                if pos.len() < 2 { eprintln!("用法: seahi config set <key> <value>"); return 2; }
            } else if pos.is_empty() {
                eprintln!("用法: seahi config import <file>");
                return 2;
            }
            let _cfg_lock = match acquire_config_cli_lock(Duration::from_secs(20)) {
                Ok(g) => g,
                Err(e) => { eprintln!("{e}"); return 4; }
            };
            // 先让目标实例的页面把防抖中的 save_config 落盘；否则 CLI 写完后，
            // 旧页面的一次待保存调用会拿旧内存值把新配置覆盖回去。
            if let Err(e) = selected_rpc(instance, "ui.call", json!({"op": "flushConfig", "payload": {}})) {
                eprintln!("无法先保存界面当前配置，已取消写入: {}", e.1);
                return 1;
            }
            let path = match config_file_path() { Some(p) => p, None => { eprintln!("找不到 APPDATA 配置目录"); return 1; } };
            let orig_text = match std::fs::read_to_string(&path) { Ok(t) => t, Err(e) => { eprintln!("读取配置失败: {e}"); return 1; } };
            let mut cfg: Value = match serde_json::from_str(&orig_text) { Ok(v) => v, Err(e) => { eprintln!("当前配置不是合法 JSON: {e}"); return 1; } };
            let mut affected = String::new();
            if sub == "set" {
                let key = pos[0].clone();
                let raw = pos[1..].join(" ");
                let value = serde_json::from_str::<Value>(&raw).unwrap_or(Value::String(raw));
                if let Err(e) = config_set_path(&mut cfg, &key, value.clone()) { eprintln!("{e}"); return 4; }
                affected = format!("{key}={value}");
            } else {
                let file = &pos[0];
                let text = match std::fs::read_to_string(file) { Ok(t) => t, Err(e) => { eprintln!("读取导入文件失败: {e}"); return 1; } };
                let v: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { eprintln!("导入文件不是合法 JSON: {e}"); return 1; } };
                if !v.is_object() { eprintln!("导入文件必须是一个 JSON 对象（config）"); return 1; }
                if let Err(e) = validate_config_import(&v) { eprintln!("导入配置校验失败: {e}"); return 1; }
                cfg = v;
                affected = format!("import {file}");
            }
            if let Err(e) = config_write_json(&path, &cfg) {
                eprintln!("配置写入失败: {e}");
                return 1;
            }
            // 不能杀实例重起：在 npm run dev 下 watcher 会随旧进程结束，detached 新进程拿不到 devUrl，
            // 前端永远空白。改为让同窗口页面 reload，从磁盘重新初始化（不需要 dev server 变化）。
            let (reload_token, old_boot) = match selected_rpc(instance, "ui.call", json!({"op": "reloadFrontend", "payload": {}})) {
                Ok(v) => (v.get("token").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                          v.get("boot").and_then(|x| x.as_str()).unwrap_or("").to_string()),
                Err(e) => {
                    eprintln!("配置已写入，但触发界面重新加载失败: {}", e.1);
                    let _ = atomic_write_text(&path, &orig_text);
                    return 1;
                }
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                // getState 在 150ms 延迟 reload 之前旧页面也会马上成功（假成功）。
                // 必须等新页面脚本读回 reloadFrontend 写入 sessionStorage 的 token 才算真正 reload 完成。
                let ready = if reload_token.is_empty() {
                    selected_rpc(instance, "ui.call", json!({"op": "getState", "payload": {}})).is_ok()
                } else {
                    selected_rpc(instance, "ui.call", json!({"op": "reloadProbe", "payload": {}})).ok()
                        .map(|v| {
                            let tok_ok = v.get("token").and_then(|x| x.as_str()).map(|s| s == reload_token).unwrap_or(false);
                            let boot_ok = old_boot.is_empty() || v.get("boot").and_then(|x| x.as_str()).map(|s| s != old_boot).unwrap_or(false);
                            tok_ok && boot_ok
                        }).unwrap_or(false)
                };
                if ready {
                    if json_out {
                        println!("{}", serde_json::to_string_pretty(&json!({
                            "reloaded": true, "affected": affected, "path": path
                        })).unwrap_or_default());
                    } else {
                        println!("配置已更新（{affected}），界面已重新加载生效");
                    }
                    return 0;
                }
                if Instant::now() >= deadline {
                    let _ = atomic_write_text(&path, &orig_text);
                    eprintln!("配置已写入，但界面在 20 秒内未恢复响应；已尝试恢复原配置（可重启应用重试）");
                    return 1;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        _ => { eprintln!("用法: seahi config <get [key]|export <file>|backup|set <key> <value>|import <file>>"); 2 }
    }
}

fn cmd_wsl(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    let wsl_opts = split_opts(tail).1;
    let wsl_allowed: &[&str] = if sub == "usb" && tail.first().map(|s| s.as_str()) == Some("attach") { &["distro"] } else { &[] };
    if reject_unknown_options(&wsl_opts, wsl_allowed) { return 2; }
    match sub {
        "distros" => match selected_rpc(instance, "wsl.distros", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    let rows = v.as_array().cloned().unwrap_or_default();
                    println!("{:<20} {:<5} {:<5} {:<14} {}", "NAME", "DEFAULT", "RUN", "UPTIME", "MEM(MB)");
                    for d in rows {
                        println!("{:<20} {:<5} {:<5} {:<14} {}/{}",
                            d.get("name").and_then(|x| x.as_str()).unwrap_or(""),
                            if d.get("isDefault").and_then(|x| x.as_bool()).unwrap_or(false) { "yes" } else { "" },
                            if d.get("running").and_then(|x| x.as_bool()).unwrap_or(false) { "yes" } else { "no" },
                            d.get("uptime").and_then(|x| x.as_str()).unwrap_or(""),
                            d.get("memUsedMB").and_then(|x| x.as_u64()).unwrap_or(0),
                            d.get("memTotalMB").and_then(|x| x.as_u64()).unwrap_or(0));
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "serial-devices" => match selected_rpc(instance, "wsl.serial_devices", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    for d in v.as_array().cloned().unwrap_or_default() {
                        println!("{}  {}", d.get("path").and_then(|x| x.as_str()).unwrap_or(""),
                            d.get("name").and_then(|x| x.as_str()).unwrap_or(""));
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "start" | "stop" | "terminal" => {
            let Some(distro) = tail.first() else { eprintln!("用法: seahi wsl {sub} <distro>"); return 2; };
            let op = match sub { "start" => "wsl.start", "stop" => "wsl.stop", _ => "wsl.terminal" };
            match selected_rpc(instance, op, json!({"distro": distro})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("{} WSL 发行版：{}", if sub == "stop" { "已关闭" } else if sub == "terminal" { "已为终端启动" } else { "已启动" }, distro); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "usb" => match tail.first().map(|s| s.as_str()) {
            Some("list") => match selected_rpc(instance, "wsl.usb_list", json!({})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        let rows = v.as_array().cloned().unwrap_or_default();
                        if rows.is_empty() { println!("（没有 USB 设备）"); }
                        for d in rows {
                            println!("{:<8} {:<12} {:<8} {:<10} {:<10} {}",
                                d.get("busid").and_then(|x| x.as_str()).unwrap_or(""),
                                d.get("vidpid").and_then(|x| x.as_str()).unwrap_or(""),
                                d.get("port").and_then(|x| x.as_str()).unwrap_or(""),
                                d.get("status").and_then(|x| x.as_str()).unwrap_or(""),
                                if d.get("hasCom").and_then(|x| x.as_bool()).unwrap_or(false) { "COM" } else { "" },
                                d.get("name").and_then(|x| x.as_str()).unwrap_or(""));
                        }
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            },
            Some("auto") => {
                let Some(busid) = tail.get(1) else { eprintln!("用法: seahi wsl usb auto <busid> on|off"); return 2; };
                let on = match tail.get(2).map(|s| s.as_str()) {
                    Some("on") | Some("true") | Some("1") => true,
                    Some("off") | Some("false") | Some("0") => false,
                    _ => { eprintln!("用法: seahi wsl usb auto <busid> on|off"); return 2; }
                };
                let list = match selected_rpc(instance, "wsl.usb_list", json!({})) { Ok(v) => v, Err(e) => return print_rpc_error(e) };
                let Some(dev) = list.as_array().and_then(|a| a.iter().find(|d| d.get("busid").and_then(|x| x.as_str()) == Some(busid.as_str())).cloned()) else {
                    eprintln!("没有找到 USB 设备 busid={busid}"); return 4;
                };
                let vidpid = dev.get("vidpid").and_then(|x| x.as_str()).unwrap_or("");
                if vidpid.is_empty() { eprintln!("设备 {busid} 没有 vidpid，无法设置自动映射"); return 4; }
                let port = dev.get("port").and_then(|x| x.as_str()).unwrap_or(vidpid);
                match selected_rpc(instance, "wsl.usb_auto", json!({"vidpid": vidpid, "port": port, "on": on})) {
                    Ok(v) => { if json_out { print_pretty(&v); } else { println!("USB {busid}（{vidpid} / {port}）自动映射：{}", if on { "开" } else { "关" }); } 0 }
                    Err(e) => print_rpc_error(e),
                }
            }
            Some("attach") => {
                let (apos, aopts) = split_opts(&tail[1..]);
                let Some(busid) = apos.first() else { eprintln!("用法: seahi wsl usb attach <busid> [--distro <name>]"); return 2; };
                let mut a = json!({"busid": busid});
                if let Some(d) = aopts.get("distro") { a["distro"] = json!(d); }
                match selected_rpc(instance, "wsl.usb_attach", a) {
                    Ok(v) => {
                        if json_out { print_pretty(&v); }
                        else { println!("{}", v.get("message").and_then(|x| x.as_str()).unwrap_or("已映射到 WSL")); }
                        0
                    }
                    Err(e) => print_rpc_error(e),
                }
            }
            Some("detach") => {
                let Some(busid) = tail.get(1) else { eprintln!("用法: seahi wsl usb detach <busid>"); return 2; };
                match selected_rpc(instance, "wsl.usb_detach", json!({"busid": busid})) {
                    Ok(v) => {
                        if json_out { print_pretty(&v); }
                        else { println!("{}", v.get("message").and_then(|x| x.as_str()).unwrap_or("已取消 WSL 映射")); }
                        0
                    }
                    Err(e) => print_rpc_error(e),
                }
            }
            Some(action @ ("bind" | "unbind")) => {
                let Some(busid) = tail.get(1) else { eprintln!("用法: seahi wsl usb {action} <busid>"); return 2; };
                let valid = busid.split_once('-').map(|(a, b)| {
                    !a.is_empty() && !b.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit())
                }).unwrap_or(false);
                if !valid { eprintln!("[invalid_params] busid 格式应为 数字-数字，如 1-4"); return 2; }
                let out = match std::process::Command::new("usbipd").args([action, "--busid", busid]).output() {
                    Ok(o) => o,
                    Err(e) => { eprintln!("启动 usbipd 失败: {e}"); return 1; }
                };
                let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !err.is_empty() { if !text.is_empty() { text.push('\n'); } text.push_str(&err); }
                if out.status.success() {
                    if json_out { print_pretty(&json!({"busid": busid, "action": action, "success": true, "output": text})); }
                    else if !text.is_empty() { println!("{text}"); }
                    else { println!("usbipd {action} {busid}：成功"); }
                    0
                } else {
                    eprintln!("usbipd {action} 失败（exit {:?}）: {}", out.status.code(), text);
                    if text.to_lowercase().contains("administrator") {
                        eprintln!("需要管理员权限：请在「以管理员身份运行」的终端中执行本命令");
                    }
                    4
                }
            }
            _ => { eprintln!("用法: seahi wsl usb list|auto <busid> on|off|attach <busid> [--distro]|detach <busid>|bind <busid>|unbind <busid>"); 2 }
        },
        _ => { eprintln!("用法: seahi wsl <distros|serial-devices|start|stop|terminal|usb list|usb auto|usb attach|usb detach|usb bind|usb unbind>"); 2 }
    }
}

fn cli_unescape_newlines(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => { out.push('\\'); out.push(other); }
                None => out.push('\\'),
            }
        } else { out.push(c); }
    }
    out
}

fn print_adb_output(v: &Value, json_out: bool) {
    if json_out { println!("{}", serde_json::to_string(v).unwrap_or_default()); return; }
    for l in v.get("lines").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
        print!("{}", l.get("text").and_then(|x| x.as_str()).unwrap_or(""));
    }
}

fn cmd_adb_shell(instance: Option<&str>, json_out: bool, tail: &[String]) -> i32 {
    let action = tail.first().map(|s| s.as_str()).unwrap_or("");
    let rest = if tail.len() > 1 { &tail[1..] } else { &[] };
    match action {
        "open" => {
            let (_pos, opts) = split_opts(rest);
            if reject_unknown_options(&opts, &["serial"]) { return 2; }
            let mut a = json!({"action": "openShell"});
            if let Some(s) = opts.get("serial") { a["serial"] = json!(s); }
            match selected_rpc(instance, "adb.call", a) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("ADB shell 已打开：{}（{}x{}）", v.get("serial").and_then(|x| x.as_str()).unwrap_or("?"),
                        v.get("cols").map(|x| x.to_string()).unwrap_or_default(), v.get("rows").map(|x| x.to_string()).unwrap_or_default()); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "write" => {
            let cmd = rest.join(" ");
            if cmd.trim().is_empty() { eprintln!("用法: seahi adb shell write <command>（文本里的 \\n 会转成换行）"); return 2; }
            let data = cli_unescape_newlines(&cmd);
            match selected_rpc(instance, "adb.call", json!({"action": "shellWrite", "data": data})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已写入 ADB shell {} 字节", v.get("bytes").map(|x| x.to_string()).unwrap_or_default()); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "resize" => {
            let cols = rest.first().and_then(|s| s.parse::<u64>().ok());
            let rows = rest.get(1).and_then(|s| s.parse::<u64>().ok());
            let (Some(cols), Some(rows)) = (cols, rows) else { eprintln!("用法: seahi adb shell resize <cols> <rows>"); return 2; };
            match selected_rpc(instance, "adb.call", json!({"action": "shellResize", "cols": cols, "rows": rows})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已调整 ADB PTY 尺寸：{cols}x{rows}"); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "close" => match selected_rpc(instance, "adb.call", json!({"action": "closeShell"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else if v.get("closed").and_then(|x| x.as_bool()).unwrap_or(false) { println!("ADB shell 已关闭：{}", v.get("serial").and_then(|x| x.as_str()).unwrap_or("?")); }
                else { println!("{}", v.get("note").and_then(|x| x.as_str()).unwrap_or("没有打开的 ADB shell 会话")); }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "read" => {
            let (_pos, opts) = split_opts(rest);
            if reject_unknown_options(&opts, &["lines", "since", "interval", "follow"]) { return 2; }
            let lines = match opts.get("lines").map(|s| s.parse::<u64>()) {
                Some(Ok(n)) if (1..=2000).contains(&n) => n,
                Some(_) => { eprintln!("--lines 必须是 1..2000 的整数"); return 2; }
                None => 200,
            };
            let since = match opts.get("since").map(|s| s.parse::<u64>()) {
                Some(Ok(n)) => Some(n),
                Some(Err(_)) => { eprintln!("--since 必须是整数 seq"); return 2; }
                None => None,
            };
            let interval = match opts.get("interval").map(|s| s.parse::<u64>()) {
                Some(Ok(n)) if n >= 50 => n,
                Some(_) => { eprintln!("--interval 必须是 >=50 的整数毫秒"); return 2; }
                None => 250,
            };
            let follow = opts.flag("follow");
            let mut a = json!({"name": "adb:rx", "lines": lines});
            if let Some(s) = since { a["since"] = json!(s); }
            let v = match selected_rpc(instance, "log.tail", a) { Ok(v) => v, Err(e) => return print_rpc_error(e) };
            print_adb_output(&v, json_out);
            if !follow { return 0; }
            let mut cursor = v.get("nextSinceSeq").and_then(|x| x.as_u64()).or(since);
            loop {
                std::thread::sleep(Duration::from_millis(interval));
                let mut a = json!({"name": "adb:rx", "lines": lines});
                if let Some(c) = cursor { a["since"] = json!(c); }
                match selected_rpc(instance, "log.tail", a) {
                    Ok(nv) => {
                        if nv.get("returned").and_then(|x| x.as_u64()).unwrap_or(0) > 0 {
                            print_adb_output(&nv, json_out);
                            if let Some(s) = nv.get("nextSinceSeq").and_then(|x| x.as_u64()) { cursor = Some(s); }
                        }
                    }
                    Err(e) => return print_rpc_error(e),
                }
            }
        }
        _ => { eprintln!("用法: seahi adb shell <open [--serial <id>]|write <command>|read [--follow]|resize <cols> <rows>|close>"); 2 }
    }
}

fn cmd_adb(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    if sub == "devices" || sub == "tool" {
        let opts = split_opts(tail).1;
        if reject_unknown_options(&opts, &[]) { return 2; }
    }
    match sub {
        "devices" => match selected_rpc(instance, "adb.devices", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    let rows = v.as_array().cloned().unwrap_or_default();
                    if rows.is_empty() { println!("（没有 ADB 设备）"); }
                    for d in rows {
                        println!("{:<24} {:<14} {:<20} {}",
                            d.get("serial").and_then(|x| x.as_str()).unwrap_or(""),
                            d.get("state").and_then(|x| x.as_str()).unwrap_or(""),
                            d.get("model").and_then(|x| x.as_str()).unwrap_or(""),
                            d.get("product").and_then(|x| x.as_str()).unwrap_or(""));
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "tool" => match tail.first().map(|s| s.as_str()) {
            Some("status") => match selected_rpc(instance, "adb.tool_status", json!({})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        println!("found: {}", v.get("found").and_then(|x| x.as_bool()).unwrap_or(false));
                        println!("version: {}", v.get("version").and_then(|x| x.as_str()).unwrap_or(""));
                        println!("path: {}", v.get("path").and_then(|x| x.as_str()).unwrap_or(""));
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            },
            _ => { eprintln!("用法: seahi adb tool status"); 2 }
        },
        "exec" => {
            let mut toks: Vec<String> = tail.to_vec();
            let mut serial: Option<String> = None;
            if toks.first().map(|s| s.as_str()) == Some("--serial") {
                if toks.len() < 2 { eprintln!("--serial 需要设备序列号"); return 2; }
                serial = Some(toks.remove(1));
                toks.remove(0);
            } else if let Some(v) = toks.first().and_then(|s| s.strip_prefix("--serial=").map(|x| x.to_string())) {
                serial = Some(v);
                toks.remove(0);
            }
            let Some(cmd) = toks.first().cloned() else {
                eprintln!("用法: seahi adb exec [--serial <id>] <command> [args...]");
                return 2;
            };
            let cmd_args: Vec<String> = toks[1..].to_vec();
            let mut a = json!({"cmd": cmd, "args": cmd_args});
            if let Some(s) = serial { a["serial"] = json!(s); }
            match selected_rpc(instance, "adb.exec", a) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { print!("{}", v.get("output").and_then(|x| x.as_str()).unwrap_or("")); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "shell" => cmd_adb_shell(instance, json_out, tail),
        _ => { eprintln!("用法: seahi adb <devices|tool status|exec ...|shell ...>"); 2 }
    }
}

fn ble_uuid_norm(s: &str) -> String {
    let t = s.trim();
    if t.len() == 4 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("0000{}-0000-1000-8000-00805f9b34fb", t.to_ascii_lowercase())
    } else {
        t.to_string()
    }
}

fn cmd_ble(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
    let (pos, opts) = split_opts(tail);
    if reject_unknown_options(&opts, &["limit", "offset", "since", "direct", "yes", "format", "line-ending", "write-type"]) { return 2; }
    match sub {
        "state" => match selected_rpc(instance, "ble.call", json!({"action": "state"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    println!("扫描: {}", v.get("scanning").and_then(|x| x.as_bool()).unwrap_or(false));
                    println!("设备数: {}", v.get("deviceCount").and_then(|x| x.as_u64()).unwrap_or(0));
                    println!("已连接: {}", v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false));
                    println!("地址: {}", v.get("addr").and_then(|x| x.as_str()).unwrap_or("-"));
                    println!("服务: {} 订阅: {} 日志: {}",
                        v.get("serviceCount").and_then(|x| x.as_u64()).unwrap_or(0),
                        v.get("notifySubs").and_then(|x| x.as_u64()).unwrap_or(0),
                        v.get("logCount").and_then(|x| x.as_u64()).unwrap_or(0));
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "adapters" => match selected_rpc(instance, "ble.call", json!({"action": "adapters"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    for a in v.as_array().cloned().unwrap_or_default() {
                        println!("[{}] {}  address={}",
                            a.get("index").map(|x| x.to_string()).unwrap_or_default(),
                            a.get("info").and_then(|x| x.as_str()).unwrap_or(""),
                            a.get("address").and_then(|x| x.as_str()).unwrap_or(""));
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "scan" => {
            let action = match pos.first().map(|s| s.as_str()) {
                Some("start") => "startScan",
                Some("stop") => "stopScan",
                _ => { eprintln!("用法: seahi ble scan start|stop"); return 2; }
            };
            match selected_rpc(instance, "ble.call", json!({"action": action})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("{}", serde_json::to_string(&v).unwrap_or_default()); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "devices" => {
            let mut a = json!({"action": "listDevices"});
            for k in ["limit", "offset"] {
                if let Some(v) = opts.get(k) {
                    match v.parse::<u64>() { Ok(n) => a[k] = json!(n), Err(_) => { eprintln!("--{k} 必须是整数"); return 2; } }
                }
            }
            match selected_rpc(instance, "ble.call", a) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        println!("设备 {} 台（返回 {}，扫描中={}）",
                            v.get("total").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("returned").and_then(|x| x.as_u64()).unwrap_or(0),
                            v.get("scanning").and_then(|x| x.as_bool()).unwrap_or(false));
                        for d in v.get("devices").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                            println!("{:<20} {:<28} RSSI={:<6} paired={} selected={}",
                                d.get("mac").and_then(|x| x.as_str()).unwrap_or(""),
                                d.get("name").and_then(|x| x.as_str()).unwrap_or(""),
                                d.get("rssi").map(|x| x.to_string()).unwrap_or_default(),
                                d.get("paired").and_then(|x| x.as_bool()).unwrap_or(false),
                                d.get("selected").and_then(|x| x.as_bool()).unwrap_or(false));
                        }
                        if let Some(n) = v.get("note").and_then(|x| x.as_str()) { println!("{n}"); }
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "output" => {
            let mut a = json!({"action": "getOutput"});
            if let Some(v) = opts.get("limit") { match v.parse::<u64>() { Ok(n) => a["limit"] = json!(n), Err(_) => { eprintln!("--limit 必须是整数"); return 2; } } }
            if let Some(v) = opts.get("since") { match v.parse::<u64>() { Ok(n) => a["sinceSeq"] = json!(n), Err(_) => { eprintln!("--since 必须是整数"); return 2; } } }
            match selected_rpc(instance, "ble.call", a) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        for it in v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                            println!("[{:<4}] {} {} {}",
                                it.get("kind").and_then(|x| x.as_str()).unwrap_or(""),
                                it.get("ts").and_then(|x| x.as_str()).unwrap_or(""),
                                it.get("charUuid").and_then(|x| x.as_str()).unwrap_or(""),
                                it.get("text").and_then(|x| x.as_str()).unwrap_or(""));
                        }
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "services" => match selected_rpc(instance, "ble.call", json!({"action": "getServices"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    println!("已连接: {}  服务: {}", v.get("connected").and_then(|x| x.as_bool()).unwrap_or(false),
                        v.get("serviceCount").and_then(|x| x.as_u64()).unwrap_or(0));
                    for s in v.get("services").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                        println!("{}  {} ({} chars)", s.get("uuid").and_then(|x| x.as_str()).unwrap_or(""),
                            s.get("name").and_then(|x| x.as_str()).unwrap_or(""), s.get("chars").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0));
                    }
                    if let Some(n) = v.get("note").and_then(|x| x.as_str()) { println!("{n}"); }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "disconnect" => match selected_rpc(instance, "ble.call", json!({"action": "disconnect"})) {
            Ok(v) => {
                if json_out { print_pretty(&v); } else { println!("BLE 已断开"); }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "cts" => {
            let data = pos.join(" ");
            if data.trim().is_empty() { eprintln!("用法: seahi ble cts '<hex bytes>'"); return 2; }
            match selected_rpc(instance, "ble.cts", json!({"data": data})) {
                Ok(v) => { print_pretty(&v); 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "connect" => {
            let Some(addr) = pos.first() else { eprintln!("用法: seahi ble connect <addr> [--direct]"); return 2; };
            let addr_up = addr.to_uppercase();
            if let Ok(st) = selected_rpc(instance, "ble.call", json!({"action": "state"})) {
                if st.get("connected").and_then(|x| x.as_bool()).unwrap_or(false)
                    && st.get("addr").and_then(|x| x.as_str()).map(|x| x.eq_ignore_ascii_case(&addr_up)).unwrap_or(false) {
                    println!("已经连接到 {addr}（无需重复连接）");
                    return 0;
                }
            }
            // 普通路径：仅当设备出现在扫描列表里时 mcpBleOp 的 connect 才能工作。
            // 单纯停止扫描后 connect 会 "Not connected"；所以先扫描，等目标出现在列表再 connect。
            // --direct 先尝试直连，失败再回退到扫描（直连在部分设备上同样会 Not connected）。
            let direct = opts.flag("direct");
            let mut connected_v: Option<Value> = None;
            let mut last_err: Option<(i32, String)> = None;
            if direct {
                match selected_rpc(instance, "ble.call", json!({"action": "connect", "addr": addr})) {
                    Ok(v) => connected_v = Some(v),
                    Err(e) => last_err = Some(e),
                }
            }
            if connected_v.is_none() {
                let deadline = Instant::now() + Duration::from_secs(25);
                let mut first_seen: Option<Instant> = None;
                let mut last_attempt: Option<Instant> = None;
                let mut scan_on = false;
                loop {
                    let now = Instant::now();
                    if now >= deadline { break; }
                    if !scan_on {
                        let _ = selected_rpc(instance, "ble.call", json!({"action": "startScan"}));
                        scan_on = true;
                    }
                    let mut found = false;
                    if let Ok(v) = selected_rpc(instance, "ble.call", json!({"action": "listDevices", "limit": 0})) {
                        found = v.get("devices").and_then(|x| x.as_array()).map(|devs| devs.iter().any(|d|
                            d.get("mac").and_then(|x| x.as_str()).map(|x| x.eq_ignore_ascii_case(&addr)).unwrap_or(false))).unwrap_or(false);
                    }
                    if found {
                        if first_seen.is_none() { first_seen = Some(now); }
                        let ready = now.duration_since(first_seen.unwrap()) >= Duration::from_millis(1500);
                        let retry_ok = last_attempt.map(|t| now.duration_since(t) >= Duration::from_millis(2000)).unwrap_or(true);
                        if ready && retry_ok {
                            last_attempt = Some(now);
                            match selected_rpc(instance, "ble.call", json!({"action": "connect", "addr": addr})) {
                                Ok(v) => { connected_v = Some(v); break; }
                                Err(e) => {
                                    // 首次 connect 失败后继续扫描并隔 2s 重试（设备可能还没广播稳）。
                                    last_err = Some(e);
                                    scan_on = false;
                                }
                            }
                        }
                    } else {
                        first_seen = None;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                if connected_v.is_none() {
                    let _ = selected_rpc(instance, "ble.call", json!({"action": "stopScan"}));
                    if let Some(e) = last_err { eprintln!("{}", e.1); }
                    eprintln!("25 秒内未能连接 {addr}（未扫描到或连接失败；设备可能不在广播）");
                    return 4;
                }
            }
            if let Some(v) = connected_v {
                if json_out { print_pretty(&v); }
                else { println!("BLE 已连接 {}（{}）", v.get("addr").and_then(|x| x.as_str()).unwrap_or(addr), v.get("name").and_then(|x| x.as_str()).unwrap_or("")); }
                0
            } else {
                4
            }
        }
        "pair" => {
            let Some(addr) = pos.first() else { eprintln!("用法: seahi ble pair <addr> [--yes]"); return 2; };
            let auto_confirm = opts.flag("yes");
            match selected_rpc(instance, "ble.call", json!({"action": "pair", "addr": addr, "autoConfirm": auto_confirm})) {
                Ok(v) => {
                    let paired = v.get("paired").and_then(|x| x.as_bool()).unwrap_or(false);
                    if json_out { print_pretty(&v); }
                    else if paired { println!("BLE 配对成功：{addr}"); }
                    else { println!("BLE 配对未完成：{addr}（被取消或失败）"); }
                    if paired { 0 } else { 4 }
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "read" => {
            let Some(ch) = pos.first() else { eprintln!("用法: seahi ble read <uuid>"); return 2; };
            let ch = ble_uuid_norm(ch);
            match selected_rpc(instance, "ble.call", json!({"action": "read", "char": ch})) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已触发读取 {}（结果看 ble output）", v.get("uuid").and_then(|x| x.as_str()).unwrap_or(ch.as_str())); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "write" => {
            let Some(ch) = pos.first() else {
                eprintln!("用法: seahi ble write <uuid> <data> [--format text|hex] [--line-ending none|cr|lf|crlf] [--write-type write|write_without_response]");
                return 2;
            };
            let data = pos[1..].join(" ");
            if data.is_empty() { eprintln!("缺少要写入的 data"); return 2; }
            let ch = ble_uuid_norm(ch);
            let mut a = json!({"action": "write", "char": ch, "data": data});
            if let Some(f) = opts.get("format") { a["format"] = json!(f); }
            if let Some(le) = opts.get("line-ending") { a["lineEnding"] = json!(le); }
            if let Some(wt) = opts.get("write-type") {
                let normalized = match wt.as_str() {
                    "with_response" => "write",
                    "without_response" => "write_without_response",
                    _ => wt.as_str(),
                };
                a["writeType"] = json!(normalized);
            }
            match selected_rpc(instance, "ble.call", a) {
                Ok(v) => { if json_out { print_pretty(&v); } else { println!("已写入 {}", v.get("uuid").and_then(|x| x.as_str()).unwrap_or(ch.as_str())); } 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "subscribe" => {
            let Some(ch) = pos.first() else { eprintln!("用法: seahi ble subscribe <uuid> on|off"); return 2; };
            let on = match pos.get(1).map(|s| s.as_str()) {
                Some("on") | Some("true") | Some("1") => true,
                Some("off") | Some("false") | Some("0") => false,
                _ => { eprintln!("用法: seahi ble subscribe <uuid> on|off"); return 2; }
            };
            let ch = ble_uuid_norm(ch);
            let before = selected_rpc(instance, "ble.call", json!({"action": "state"}))
                .ok().and_then(|s| s.get("notifySubs").and_then(|x| x.as_u64())).unwrap_or(0);
            match selected_rpc(instance, "ble.call", json!({"action": "subscribe", "char": ch, "on": on})) {
                Ok(v) => {
                    // mcpBleOp 的 subscribe 是点击式：changed:true 只代表发起了操作，还要等后端结果。
                    // 没有 CCCD 的特征会“先报成功、随后静默失败”，所以用 state.notifySubs 复核。
                    let changed = v.get("changed").and_then(|x| x.as_bool()).unwrap_or(false);
                    if changed {
                        std::thread::sleep(Duration::from_millis(400));
                        let after = selected_rpc(instance, "ble.call", json!({"action": "state"}))
                            .ok().and_then(|s| s.get("notifySubs").and_then(|x| x.as_u64())).unwrap_or(before);
                        if (on && after <= before) || (!on && after >= before) {
                            eprintln!("订阅状态没有变化（notifySubs {before} → {after}）：该特征可能没有 CCCD/无法订阅");
                            return 4;
                        }
                    }
                    if json_out { print_pretty(&v); } else { println!("{} {}", v.get("uuid").and_then(|x| x.as_str()).unwrap_or(&ch), if on { "已订阅" } else { "已取消订阅" }); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "rssi" => match selected_rpc(instance, "ble.call", json!({"action": "refreshRssi"})) {
            Ok(v) => { if json_out { print_pretty(&v); } else { println!("RSSI: {}", v.get("rssi").map(|x| x.to_string()).unwrap_or_default()); } 0 }
            Err(e) => print_rpc_error(e),
        },
        "mtu" => match selected_rpc(instance, "ble.call", json!({"action": "mtu"})) {
            Ok(v) => { if json_out { print_pretty(&v); } else { println!("MTU: {}", v.get("mtu").map(|x| x.to_string()).unwrap_or_default()); } 0 }
            Err(e) => print_rpc_error(e),
        },
        "descriptor" => {
            let sub = pos.first().map(|s| s.as_str()).unwrap_or("");
            match sub {
                "read" => {
                    let (Some(ch), Some(desc)) = (pos.get(1), pos.get(2)) else {
                        eprintln!("用法: seahi ble descriptor read <charUuid> <descUuid>");
                        return 2;
                    };
                    let ch = ble_uuid_norm(ch);
                    let desc = ble_uuid_norm(desc);
                    match selected_rpc(instance, "ble.call", json!({"action": "readDescriptor", "char": ch, "desc": desc})) {
                        Ok(v) => {
                            if json_out { print_pretty(&v); }
                            else {
                                let bytes = v.get("bytes").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                                let hex: Vec<String> = bytes.iter().map(|b| format!("{:02X}", b.as_u64().unwrap_or(0) as u8)).collect();
                                println!("{}  {} = {}", ch, desc, hex.join(" "));
                            }
                            0
                        }
                        Err(e) => print_rpc_error(e),
                    }
                }
                "write" => {
                    let (Some(ch), Some(desc)) = (pos.get(1), pos.get(2)) else {
                        eprintln!("用法: seahi ble descriptor write <charUuid> <descUuid> <hex>");
                        return 2;
                    };
                    let data = pos[3..].join(" ");
                    if data.trim().is_empty() { eprintln!("缺少要写入的 HEX data"); return 2; }
                    let ch = ble_uuid_norm(ch);
                    let desc = ble_uuid_norm(desc);
                    match selected_rpc(instance, "ble.call", json!({"action": "writeDescriptor", "char": ch, "desc": desc, "data": data})) {
                        Ok(v) => { if json_out { print_pretty(&v); } else { println!("已写入描述符 {} {}", ch, desc); } 0 }
                        Err(e) => print_rpc_error(e),
                    }
                }
                _ => { eprintln!("用法: seahi ble descriptor read <charUuid> <descUuid> | write <charUuid> <descUuid> <hex>"); 2 }
            }
        }
        _ => { eprintln!("用法: seahi ble <state|adapters|scan start|stop|devices|output|services|connect|disconnect|read|write|subscribe|rssi|mtu|descriptor|cts> ...（pair 等尚未实现）"); 2 }
    }
}

fn cmd_update(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let usub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    let uopts = split_opts(if rest.len() > 2 { &rest[2..] } else { &[] }).1;
    let uallowed: &[&str] = if usub == "download" { &["force"] } else { &[] };
    if reject_unknown_options(&uopts, uallowed) { return 2; }
    match rest.get(1).map(|s| s.as_str()) {
        Some("check") => match selected_rpc(instance, "update.check", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else {
                    println!("当前版本: {}", v.get("current_version").and_then(|x| x.as_str()).unwrap_or("?"));
                    println!("最新版本: {}", v.get("latest_version").and_then(|x| x.as_str()).unwrap_or("?"));
                    println!("有更新: {}", v.get("has_update").and_then(|x| x.as_bool()).unwrap_or(false));
                    if let Some(a) = v.get("arch").and_then(|x| x.as_str()) { println!("架构: {a}"); }
                    if let Some(u) = v.get("download_url").and_then(|x| x.as_str()) {
                        if !u.is_empty() { println!("下载: {u}"); }
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        Some("download") => {
            let (_, opts) = split_opts(if rest.len() > 2 { &rest[2..] } else { &[] });
            if let Some(bad) = opts.keys().find(|k| k.as_str() != "force") {
                eprintln!("未知选项 --{bad}（只支持 --force）");
                return 2;
            }
            match selected_rpc(instance, "update.download", json!({"force": opts.flag("force")})) {
                Ok(v) => {
                    // 这里才是真正的下载成功：记下安装包路径，供 `seahi update install`（无参）使用。
                    if let Some(p) = v.get("path").and_then(|x| x.as_str()) {
                        if let Some(dir) = app_dir() { let _ = std::fs::write(dir.join("cli-update-last-path.txt"), p); }
                    }
                    if json_out { print_pretty(&v); }
                    else {
                        println!("已下载更新安装包：{}（版本 {}，{}）", v.get("path").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("version").and_then(|x| x.as_str()).unwrap_or("?"),
                            if v.get("forced").and_then(|x| x.as_bool()).unwrap_or(false) { "强制重新下载当前最新" } else { "更新可用" });
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        Some("install") => {
            let arg = rest.get(2).filter(|s| !s.starts_with("--")).cloned();
            let from_state = app_dir().and_then(|d| std::fs::read_to_string(d.join("cli-update-last-path.txt")).ok())
                .map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let Some(path) = arg.or(from_state) else {
                eprintln!("还没有更新安装包：先 seahi update download，或 seahi update install <file>");
                return 2;
            };
            match selected_rpc(instance, "update.install", json!({"filePath": path})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("安装程序已启动，应用即将退出：{}", v.get("path").and_then(|x| x.as_str()).unwrap_or(&path)); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        None | Some(_) => {
            eprintln!("用法: seahi update check | download [--force] | install [file]");
            2
        }
    }
}

fn nodered_pending_path(instance: Option<&str>) -> Result<PathBuf, String> {
    let (ep, _) = select_instance(instance)?;
    let dir = app_dir().ok_or_else(|| "找不到 APPDATA 目录".to_string())?;
    Ok(dir.join(format!("nodered-pending-flows-{}.json", ep.pid)))
}

fn cmd_nodered(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    if sub != "flow" && sub != "flows" {
        let nopts = split_opts(if rest.len() > 2 { &rest[2..] } else { &[] }).1;
        if reject_unknown_options(&nopts, &[]) { return 2; }
    }
    if sub == "flow" {
        return cmd_nodered_flow(instance, json_out, rest);
    }
    if sub == "flows" {
        let action = rest.get(2).map(|s| s.as_str()).unwrap_or("");
        let Some(file) = rest.get(3) else {
            eprintln!("用法: seahi nodered flows export <file> | import <file>");
            return 2;
        };
        match action {
            "export" => match selected_rpc(instance, "nodered.flows.export", json!({})) {
                Ok(v) => {
                    let flows = v.get("flows").cloned().unwrap_or(json!([]));
                    let text = serde_json::to_string_pretty(&flows).unwrap_or_default();
                    match std::fs::write(file, format!("{text}\n")) {
                        Ok(_) => {
                            let count = flows.as_array().map(|a| a.len()).unwrap_or(0);
                            if json_out {
                                print_pretty(&json!({"file": file, "nodes": count, "bytes": text.len() + 1,
                                    "rev": v.get("rev").cloned().unwrap_or(Value::Null)}));
                            } else {
                                println!("已导出 Node-RED 流程：{file}（{count} 个节点，rev {}）",
                                    v.get("rev").and_then(|x| x.as_str()).unwrap_or("?"));
                            }
                            0
                        }
                        Err(e) => { eprintln!("写流程文件失败: {e}"); 1 }
                    }
                }
                Err(e) => print_rpc_error(e),
            },
            "import" => {
                let text = match std::fs::read_to_string(file) { Ok(t) => t, Err(e) => { eprintln!("读取流程文件失败: {e}"); return 1; } };
                let v: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { eprintln!("流程文件不是合法 JSON: {e}"); return 1; } };
                let flows = if v.is_array() {
                    v
                } else if let Some(f) = v.get("flows").filter(|f| f.is_array()) {
                    f.clone()
                } else {
                    eprintln!("流程文件必须是 JSON 数组（或含 flows 数组的对象）");
                    return 1;
                };
                if let Some(arr) = flows.as_array() {
                    if arr.iter().any(|n| {
                        !n.is_object()
                            || n.get("id").and_then(|x| x.as_str()).map(|s| s.is_empty()).unwrap_or(true)
                            || n.get("type").and_then(|x| x.as_str()).map(|s| s.is_empty()).unwrap_or(true)
                    }) {
                        eprintln!("流程文件格式不正确：数组元素应为带 id/type 的节点对象（未暂存）");
                        return 1;
                    }
                }
                let pending = match nodered_pending_path(instance) { Ok(p) => p, Err(e) => { eprintln!("{e}"); return 3; } };
                let ptext = serde_json::to_string_pretty(&flows).unwrap_or_default();
                match std::fs::write(&pending, format!("{ptext}\n")) {
                    Ok(_) => {
                        let count = flows.as_array().map(|a| a.len()).unwrap_or(0);
                        if json_out { print_pretty(&json!({"file": file, "pending": pending, "nodes": count, "imported": true})); }
                        else { println!("已导入流程到暂存（{count} 个节点）：{file}\n用 `seahi nodered deploy` 部署到 Node-RED"); }
                        0
                    }
                    Err(e) => { eprintln!("写暂存流程失败: {e}"); 1 }
                }
            }
            _ => { eprintln!("用法: seahi nodered flows export <file> | import <file>"); 2 }
        }
    } else if sub == "deploy" {
        let pending = match nodered_pending_path(instance) { Ok(p) => Some(p), Err(e) => { eprintln!("{e}"); return 3; } };
        let mut source = "current";
        let mut flows = Value::Null;
        if let Some(p) = &pending {
            if p.is_file() {
                let text = match std::fs::read_to_string(p) { Ok(t) => t, Err(e) => { eprintln!("读取暂存流程失败: {e}"); return 1; } };
                flows = match serde_json::from_str::<Value>(&text) { Ok(v) if v.is_array() => v, Ok(_) => { eprintln!("暂存流程不是 JSON 数组"); return 1; }, Err(e) => { eprintln!("暂存流程损坏: {e}"); return 1; } };
                source = "pending";
            }
        }
        match selected_rpc(instance, "nodered.deploy", json!({"flows": flows})) {
            Ok(mut v) => {
                v["source"] = json!(source);
                if let Some(p) = &pending { if source == "pending" { let _ = std::fs::remove_file(p); } }
                if json_out { print_pretty(&v); }
                else { println!("Node-RED 流程已部署（{} 个节点，来源 {}）", v.get("flowsCount").and_then(|x| x.as_u64()).unwrap_or(0), source); }
                0
            }
            Err(e) => print_rpc_error(e),
        }
    } else {
    let op = match sub {
        "status" => "nodered.status",
        "open" => "nodered.open",
        "hide" => "nodered.hide",
        "dock" | "attach" => "nodered.dock",
        "undock" | "detach" => "nodered.undock",
        _ => { eprintln!("用法: seahi nodered <status|open|hide|dock|attach|undock|detach|flows export <file>|flows import <file>|deploy|flow get <id>|flow create <file>|flow update <id> <file>|flow delete <id> --yes>"); return 2; }
    };
    match selected_rpc(instance, op, json!({})) {
        Ok(v) => {
            if json_out { print_pretty(&v); }
            else if sub == "status" {
                println!("状态: {}", v.get("state").and_then(|x| x.as_str()).unwrap_or("?"));
                println!("停靠: {}", v.get("docked").and_then(|x| x.as_bool()).unwrap_or(false));
                println!("侧车存活: {}", v.get("alive").and_then(|x| x.as_bool()).unwrap_or(false));
                println!("地址: {}", v.get("url").and_then(|x| x.as_str()).unwrap_or("-"));
            } else if sub == "dock" || sub == "attach" {
                println!("Node-RED 编辑器已停靠到监视器正文区");
            } else if sub == "undock" || sub == "detach" {
                println!("Node-RED 编辑器已脱离为浮动窗口");
            } else {
                println!("Node-RED 编辑器：{}", v.get("state").and_then(|x| x.as_str()).unwrap_or("?"));
            }
            0
        }
        Err(e) => print_rpc_error(e),
    }
    }
}

/// Node-RED 5 的 flow 级 CRUD（单个 tab，而不是整份 flows 的 import/deploy）。
fn cmd_nodered_flow(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let action = rest.get(2).map(|s| s.as_str()).unwrap_or("");
    let usage = "用法: seahi nodered flow get <flowId> | create <file> | update <flowId> <file> | delete <flowId> --yes";
    let read_flow = |file: &str| -> Result<Value, i32> {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) => { eprintln!("读取 flow 文件失败: {e}"); return Err(1); }
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => { eprintln!("flow 文件不是合法 JSON: {e}"); return Err(1); }
        };
        if !v.is_object() {
            eprintln!("flow 文件必须是一个 JSON 对象（含 nodes 数组，可选 label/configs/env）");
            return Err(1);
        }
        Ok(v)
    };
    match action {
        "get" => {
            let Some(id) = rest.get(3) else { eprintln!("{usage}"); return 2; };
            match selected_rpc(instance, "nodered.flow.get", json!({"id": id})) {
                Ok(v) => { print_pretty(&v); 0 }
                Err(e) => print_rpc_error(e),
            }
        }
        "create" => {
            let Some(file) = rest.get(3) else { eprintln!("{usage}"); return 2; };
            let flow = match read_flow(file) { Ok(v) => v, Err(c) => return c };
            match selected_rpc(instance, "nodered.flow.create", json!({"flow": flow})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else {
                        let label = v.get("label").and_then(|x| x.as_str()).unwrap_or("");
                        println!("已创建 Node-RED flow：{}（{} 个节点）{}", v.get("id").and_then(|x| x.as_str()).unwrap_or("?"),
                            v.get("nodeCount").and_then(|x| x.as_u64()).unwrap_or(0),
                            if label.is_empty() { String::new() } else { format!(" label={label}") });
                    }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "update" => {
            let (Some(id), Some(file)) = (rest.get(3), rest.get(4)) else { eprintln!("{usage}"); return 2; };
            let flow = match read_flow(file) { Ok(v) => v, Err(c) => return c };
            match selected_rpc(instance, "nodered.flow.update", json!({"id": id, "flow": flow})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已更新 Node-RED flow：{id}（{} 个节点）", v.get("nodeCount").and_then(|x| x.as_u64()).unwrap_or(0)); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "delete" => {
            let Some(id) = rest.get(3) else { eprintln!("{usage}"); return 2; };
            if !rest.iter().skip(4).any(|s| s == "--yes") {
                eprintln!("删除 Node-RED flow 会停止并移除该 tab 的全部节点：确认请加 --yes");
                return 2;
            }
            match selected_rpc(instance, "nodered.flow.delete", json!({"id": id})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已删除 Node-RED flow：{id}"); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        _ => { eprintln!("{usage}"); 2 }
    }
}

fn cmd_diag(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
    if sub != "export" {
        eprintln!("用法: seahi diag export <file>");
        return 2;
    }
    let Some(file) = rest.get(2) else {
        eprintln!("用法: seahi diag export <file>");
        return 2;
    };
    let mut report = json!({
        "generatedAt": chrono::Local::now().to_rfc3339(),
        "cliVersion": VERSION,
        "sections": {},
    });
    let mut sections = serde_json::Map::new();
    let mut add = |name: &str, op: &str, args: Value| {
        let v = match selected_rpc(instance, op, args) {
            Ok(v) => v,
            Err((_, e)) => json!({"error": e}),
        };
        sections.insert(name.to_string(), v);
    };
    add("app", "app.info", json!({}));
    add("config", "config.read", json!({}));
    add("serialMain", "serial.state", json!({"pane": "main"}));
    add("logChannels", "log.channels", json!({}));
    add("appLogTail", "log.tail", json!({"name": "app", "lines": 200}));
    add("wslDistros", "wsl.distros", json!({}));
    add("wslUsb", "wsl.usb_list", json!({}));
    add("adbTool", "adb.tool_status", json!({}));
    add("adbDevices", "adb.devices", json!({}));
    add("bleState", "ble.call", json!({"action": "state"}));
    report["sections"] = Value::Object(sections);
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    match std::fs::write(file, format!("{text}\n")) {
        Ok(_) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&json!({"path": file, "bytes": text.len() + 1})).unwrap_or_default());
            } else {
                println!("已导出诊断包：{file}（{} 字节）", text.len() + 1);
            }
            0
        }
        Err(e) => { eprintln!("写诊断包失败: {e}"); 1 }
    }
}

fn cmd_pane(instance: Option<&str>, json_out: bool, rest: &[String]) -> i32 {
    match rest.get(1).map(|s| s.as_str()).unwrap_or("") {
        "list" => match selected_rpc(instance, "serial.panes", json!({})) {
            Ok(v) => {
                let panes = v.get("panes").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                let def = v.get("defaultPane").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let names = ui_call(instance, "paneNames", json!({})).ok()
                    .and_then(|n| n.get("names").cloned()).unwrap_or(json!({}));
                let mut rows = Vec::new();
                for p in &panes {
                    let pid = p.as_str().unwrap_or("");
                    let st = selected_rpc(instance, "serial.state", json!({"pane": pid})).unwrap_or(Value::Null);
                    rows.push(json!({
                        "pane": pid,
                        "name": names.get(pid).and_then(|x| x.as_str()).unwrap_or(""),
                        "default": pid == def,
                        "connected": st.get("isConnected").and_then(|x| x.as_bool()).unwrap_or(false),
                        "port": st.get("port").cloned().unwrap_or(Value::Null),
                        "baud": st.get("baud").cloned().unwrap_or(Value::Null),
                    }));
                }
                if json_out { print_pretty(&Value::Array(rows.clone())); }
                else {
                    for r in &rows {
                        println!("{:<16} {:<8} {:<20} connected={} port={} baud={}",
                            r["pane"].as_str().unwrap_or(""),
                            if r["default"].as_bool().unwrap_or(false) { "default" } else { "" },
                            r["name"].as_str().unwrap_or(""),
                            r["connected"].as_bool().unwrap_or(false),
                            r["port"].as_str().unwrap_or("-"),
                            r["baud"].as_u64().map(|v| v.to_string()).unwrap_or_else(|| "-".to_string()));
                    }
                }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "add" => match selected_rpc(instance, "pane.add", json!({})) {
            Ok(v) => {
                if json_out { print_pretty(&v); }
                else { println!("已新增分栏：{}（当前分栏：{}）",
                    v.get("pane").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("panes").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()); }
                0
            }
            Err(e) => print_rpc_error(e),
        },
        "remove" => {
            let Some(pane) = rest.get(2) else { eprintln!("用法: seahi pane remove <pane>"); return 2; };
            match selected_rpc(instance, "pane.remove", json!({"pane": pane})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已移除分栏：{}（剩余：{}）", v.get("pane").and_then(|x| x.as_str()).unwrap_or(pane),
                        v.get("panes").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        "rename" => {
            let Some(pane) = rest.get(2) else { eprintln!("用法: seahi pane rename <pane> <name>"); return 2; };
            let name = rest[3..].join(" ");
            let name = name.trim();
            if name.is_empty() { eprintln!("用法: seahi pane rename <pane> <name>（name 不能为空）"); return 2; }
            match selected_rpc(instance, "pane.rename", json!({"pane": pane, "name": name})) {
                Ok(v) => {
                    if json_out { print_pretty(&v); }
                    else { println!("已重命名分栏：{} → {}", v.get("pane").and_then(|x| x.as_str()).unwrap_or(pane),
                        v.get("name").and_then(|x| x.as_str()).unwrap_or(name)); }
                    0
                }
                Err(e) => print_rpc_error(e),
            }
        }
        _ => { eprintln!("用法: seahi pane <list|add|remove <pane>|rename <pane> <name>>"); 2 }
    }
}

fn expected_app_exe() -> PathBuf {
    if let Some(p) = env::var_os("SEAHI_APP_EXE") {
        return PathBuf::from(p);
    }
    let cli = env::current_exe().unwrap_or_else(|_| PathBuf::from("seahi.exe"));
    cli.with_file_name("seahi-serial.exe")
}

/// 启动 GUI 实例，**不继承本 CLI 的任何句柄**。
///
/// `Command::spawn` 即使把 stdio 设成 Stdio::null，在 Windows 上仍是 bInheritHandles=TRUE：
/// 调用方用管道捕获输出时，GUI 进程会拿走同一根管道写端，调用方要等到 GUI 退出才见 EOF。
/// 直接用 CreateProcessW + bInheritHandles=FALSE 才干净。
#[cfg(windows)]
fn spawn_app_detached(exe: &std::path::Path) -> Result<u32, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, PROCESS_INFORMATION, STARTUPINFOW,
    };

    let exe_wide: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut cmdline: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().collect();
    cmdline.push(0);

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            exe_wide.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0, // bInheritHandles = FALSE —— 关键：不把 CLI 的 stdout/stderr 管道传给 GUI
            // debug 构建的 seahi-serial.exe 是 CUI 子系统；即使 bInheritHandles=FALSE，
            // 共享父控制台的 CUI 子进程仍会被隐式复制父进程的标准句柄（=调用方的管道）。
            // DETACHED_PROCESS 让它不碰父控制台 / 标准句柄，管道才能随 CLI 退出立刻关闭。
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(format!("CreateProcessW 失败: {}", std::io::Error::last_os_error()));
    }
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(pi.dwProcessId)
}

#[cfg(not(windows))]
fn spawn_app_detached(exe: &std::path::Path) -> Result<u32, String> {
    let child = std::process::Command::new(exe)
        .spawn()
        .map_err(|e| format!("启动失败: {e}"))?;
    Ok(child.id())
}

fn cmd_start(json_out: bool, label: Option<&str>) -> i32 {
    let exe = expected_app_exe();
    if !exe.is_file() {
        eprintln!("找不到应用可执行文件：{}\n可用环境变量 SEAHI_APP_EXE 指定。", exe.display());
        return 1;
    }
    let child_pid = match spawn_app_detached(&exe) {
        Ok(p) => p,
        Err(e) => { eprintln!("启动失败: {e}"); return 1; }
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(ep) = endpoint_files().into_iter().find(|ep| ep.pid == child_pid) {
            if let Ok(info) = rpc(&ep, "ping", json!({})) {
                if json_out {
                    let mut v = info.clone();
                    if let Some(l) = label { v["label"] = json!(l); }
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                } else {
                    println!("已启动实例 {}（{}）", child_pid,
                        info.get("version").and_then(|v| v.as_str()).unwrap_or("?"));
                    if let Some(l) = label { println!("标签: {l}"); }
                }
                if let Some(l) = label {
                    if let Err(e) = set_label(child_pid, l) {
                        eprintln!("实例已启动，但写标签失败: {e}");
                        return 1;
                    }
                }
                return 0;
            }
        }
        if Instant::now() >= deadline {
            eprintln!("等待实例 {child_pid} 就绪超时（30 秒）");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() { return false; }
    let mut code: u32 = 0;
    let ok = unsafe { GetExitCodeProcess(h, &mut code) };
    unsafe { CloseHandle(h); }
    // 进程已终止但其内核对象仍被父进程（如 cargo/tauri dev）持有句柄时，OpenProcess 仍会成功。
    // 必须看退出码是否 STILL_ACTIVE，不能拿 OpenProcess 是否成功当 "活着"。
    ok != 0 && code == STILL_ACTIVE as u32
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool { false }

fn wait_instance_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let live = endpoint_files().iter().find(|ep| ep.pid == pid)
            .map(|ep| rpc(ep, "ping", json!({})).is_ok())
            .unwrap_or(false);
        // 不能只看端点消失：close 清理后进程还会多活 ~300ms。如果立刻启动新实例，
        // 新旧 WebView2/清理阶段重叠会让新实例的界面不响应（restart 后 getState 超时）。
        // 所以必须等旧 PID 真的退出再返回。
        if !live && !process_alive(pid) { return true; }
        if Instant::now() >= deadline { return false; }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn cmd_instance_stop(instance: Option<&str>, json_out: bool, tail: &[String]) -> i32 {
    let (pos, opts) = split_opts(tail);
    if reject_unknown_options(&opts, &["force"]) { return 2; }
    let id = pos.first().cloned().or_else(|| instance.map(|s| s.to_string()));
    let (ep, _) = match select_instance(id.as_deref()) {
        Ok(v) => v, Err(e) => { eprintln!("{e}"); return 3; }
    };
    let force = opts.flag("force");
    match rpc(&ep, "instance.stop", json!({"force": force})) {
        Ok(_) => {
            if !wait_instance_gone(ep.pid, Duration::from_secs(20)) {
                eprintln!("已发送关闭请求，但实例 {} 20 秒内未退出", ep.pid);
                return 1;
            }
            if json_out { println!("{}", serde_json::to_string_pretty(&json!({"stopped": ep.pid, "forced": force})).unwrap_or_default()); }
            else { println!("已关闭实例 {}", ep.pid); }
            if read_default_instance() == Some(ep.pid.to_string()) {
                if let Some(p) = default_instance_file() { let _ = fs::remove_file(p); }
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 4 }
    }
}

fn cmd_instance_restart(instance: Option<&str>, json_out: bool, tail: &[String]) -> i32 {
    let (pos, opts) = split_opts(tail);
    if reject_unknown_options(&opts, &["force"]) { return 2; }
    let id = pos.first().cloned().or_else(|| instance.map(|s| s.to_string()));
    let (ep, info) = match select_instance(id.as_deref()) {
        Ok(v) => v, Err(e) => { eprintln!("{e}"); return 3; }
    };
    let old = ep.pid;
    let old_label = label_for(old);
    let force = opts.flag("force");
    if let Err(e) = rpc(&ep, "instance.stop", json!({"force": force})) { eprintln!("{e}"); return 4; }
    if !wait_instance_gone(old, Duration::from_secs(20)) {
        eprintln!("等待实例 {old} 退出超时，未重启");
        return 1;
    }
    let exe = info.get("exe").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if exe.is_empty() || !std::path::Path::new(&exe).is_file() {
        eprintln!("找不到原实例的可执行文件：{exe}");
        return 1;
    }
    let new_pid = match spawn_app_detached(std::path::Path::new(&exe)) {
        Ok(p) => p,
        Err(e) => { eprintln!("重启失败: {e}"); return 1; }
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(nep) = endpoint_files().into_iter().find(|e| e.pid == new_pid) {
            if let Ok(ninfo) = rpc(&nep, "ping", json!({})) {
                if let Some(l) = &old_label { let _ = set_label(new_pid, l); }
                if json_out {
                    let mut v = json!({"oldPid": old, "newPid": new_pid, "restarted": true, "info": ninfo});
                    if let Some(l) = &old_label { v["label"] = json!(l); }
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                } else {
                    println!("实例已重启：{old} → {new_pid}（{}）", ninfo.get("version").and_then(|v| v.as_str()).unwrap_or("?"));
                    if let Some(l) = &old_label { println!("标签: {l}"); }
                }
                return 0;
            }
        }
        if Instant::now() >= deadline {
            eprintln!("等待新实例 {new_pid} 就绪超时（30 秒）");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn cmd_doctor(instance: Option<&str>) -> i32 {
    println!("seahi {}", VERSION);
    println!("CLI 可执行文件: {}", env::current_exe().map(|p| p.display().to_string()).unwrap_or_default());
    let exe = expected_app_exe();
    println!("应用可执行文件: {} [{}]", exe.display(), if exe.is_file() { "存在" } else { "不存在" });
    let dir = instances_dir().unwrap_or_default();
    println!("实例目录: {} [{}]", dir.display(), if dir.is_dir() { "存在" } else { "不存在" });
    let live = live_instances();
    println!("存活实例: {} 个", live.len());
    for (ep, info) in &live {
        println!("  {}", live_line(ep, info));
    }
    println!("默认实例: {}", read_default_instance().unwrap_or_else(|| "未设置".to_string()));
    println!("APPDATA: {}", env::var("APPDATA").unwrap_or_else(|_| "未设置".to_string()));
    if !live.is_empty() {
        match select_instance(instance) {
            Ok((ep, _)) => {
                let id = id_of(&ep);
                println!("--- 运行时诊断（实例 {id}）---");
                match selected_rpc(Some(&id), "serial.ports", json!({})) {
                    Ok(v) => {
                        let ports: Vec<String> = v.as_array().map(|a| a.iter().filter_map(|x| x.get("port").and_then(|p| p.as_str()).map(|s| s.to_string())).collect()).unwrap_or_default();
                        println!("串口: {} 个 [{}]", ports.len(), ports.join(", "));
                    }
                    Err(e) => println!("串口: 查询失败 - {}", e.1),
                }
                match selected_rpc(Some(&id), "wsl.distros", json!({})) {
                    Ok(v) => {
                        let arr = v.as_array().cloned().unwrap_or_default();
                        let names: Vec<String> = arr.iter().map(|d| format!("{}{}",
                            d.get("name").and_then(|x| x.as_str()).unwrap_or("?"),
                            if d.get("running").and_then(|x| x.as_bool()).unwrap_or(false) { "(running)" } else { "(stopped)" })).collect();
                        println!("WSL: {} 个 [{}]", arr.len(), names.join(", "));
                    }
                    Err(e) => println!("WSL: 查询失败 - {}", e.1),
                }
                match selected_rpc(Some(&id), "wsl.usb_list", json!({})) {
                    Ok(v) => {
                        let arr = v.as_array().cloned().unwrap_or_default();
                        let mapped = arr.iter().filter(|d| d.get("status").and_then(|x| x.as_str()) == Some("mapped")).count();
                        println!("USB: {} 台，已映射 {} 台", arr.len(), mapped);
                    }
                    Err(e) => println!("USB(usbipd): 查询失败 - {}", e.1),
                }
                match selected_rpc(Some(&id), "adb.tool_status", json!({})) {
                    Ok(v) => println!("ADB: found={} version={}",
                        v.get("found").and_then(|x| x.as_bool()).unwrap_or(false),
                        v.get("version").and_then(|x| x.as_str()).unwrap_or("")),
                    Err(e) => println!("ADB 工具: 查询失败 - {}", e.1),
                }
                match selected_rpc(Some(&id), "adb.devices", json!({})) {
                    Ok(v) => println!("ADB 设备: {} 台", v.as_array().map(|a| a.len()).unwrap_or(0)),
                    Err(e) => println!("ADB 设备: 查询失败 - {}", e.1),
                }
            }
            Err(e) => println!("（实例运行时诊断跳过：{e}）"),
        }
    }
    0
}

fn run() -> i32 {
    let argv: Vec<String> = env::args().skip(1).collect();
    let mut rest: Vec<String> = Vec::new();
    let mut instance: Option<String> = None;
    let mut json_out = false;
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if a == "--json" {
            json_out = true;
        } else if a == "--instance" || a == "-i" {
            i += 1;
            let Some(v) = argv.get(i) else {
                eprintln!("{a} 需要一个实例 ID");
                return 2;
            };
            instance = Some(v.clone());
        } else if let Some(v) = a.strip_prefix("--instance=") {
            instance = Some(v.to_string());
        } else if a == "-h" || a == "--help" {
            print!("{USAGE}");
            return 0;
        } else {
            rest.push(a.clone());
        }
        i += 1;
    }
    let Some(cmd) = rest.first().map(|s| s.as_str()) else {
        print!("{USAGE}");
        return 0;
    };
    match cmd {
        "version" | "--version" => { println!("seahi {VERSION}"); 0 }
        "start" => {
            let tail: &[String] = if rest.len() > 1 { &rest[1..] } else { &[] };
            let (_, opts) = split_opts(tail);
            if let Some(bad) = opts.keys().find(|k| !["label"].contains(&k.as_str())) {
                eprintln!("未知选项 --{bad}");
                return 2;
            }
            let label = opts.get("label").map(|s| s.trim()).filter(|s| !s.is_empty());
            if label.map(|s| s.chars().count() > 32).unwrap_or(false) {
                eprintln!("--label 最长 32 字符");
                return 2;
            }
            cmd_start(json_out, label)
        }
        "doctor" => cmd_doctor(instance.as_deref()),
        "qcmd" => cmd_qcmd(instance.as_deref(), json_out, &rest),
        "workflow" => cmd_workflow(instance.as_deref(), json_out, &rest),
        "log" => cmd_log(instance.as_deref(), json_out, &rest),
        "ui" => cmd_ui(instance.as_deref(), json_out, &rest),
        "theme" => cmd_theme(instance.as_deref(), json_out, &rest),
        "config" => cmd_config(instance.as_deref(), json_out, &rest),
        "wsl" => cmd_wsl(instance.as_deref(), json_out, &rest),
        "adb" => cmd_adb(instance.as_deref(), json_out, &rest),
        "ble" => cmd_ble(instance.as_deref(), json_out, &rest),
        "update" => cmd_update(instance.as_deref(), json_out, &rest),
        "nodered" => cmd_nodered(instance.as_deref(), json_out, &rest),
        "diag" => cmd_diag(instance.as_deref(), json_out, &rest),
        "pane" => cmd_pane(instance.as_deref(), json_out, &rest),
        "app" => match rest.get(1).map(|s| s.as_str()) {
            Some("info") => cmd_app_info(instance.as_deref(), json_out),
            _ => { eprintln!("用法: seahi app info"); 2 }
        },
        "serial" => {
            let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("");
            let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
            let (pos, opts) = split_opts(tail);
            let pane = pos.first().map(|s| s.as_str()).unwrap_or("main");
            match sub {
                "ports" => cmd_serial_ports(instance.as_deref(), json_out),
                "panes" => cmd_serial_panes(instance.as_deref(), json_out),
                "state" => cmd_serial_state(instance.as_deref(), json_out, pane),
                "clear" => cmd_serial_clear(instance.as_deref(), json_out, pane),
                "history" => cmd_serial_history(instance.as_deref(), json_out, pane, opts.get("limit").map(|s| s.as_str())),
                "send" => cmd_serial_send(instance.as_deref(), json_out, tail),
                "open" => cmd_serial_connected(instance.as_deref(), json_out, tail, true),
                "close" => cmd_serial_connected(instance.as_deref(), json_out, tail, false),
                "set" => cmd_serial_set(instance.as_deref(), json_out, tail),
                "read" => cmd_serial_read(instance.as_deref(), json_out, tail),
                _ => {
                    eprintln!("用法: seahi serial <ports|panes|state|open|close|send|history|clear|set|read> ...\n");
                    eprint!("{USAGE}");
                    2
                }
            }
        }
        "instance" => {
            let sub = rest.get(1).map(|s| s.as_str()).unwrap_or("list");
            let tail: &[String] = if rest.len() > 2 { &rest[2..] } else { &[] };
            match sub {
                "list" => cmd_instance_list(json_out),
                "show" => cmd_instance_show(rest.get(2).map(|s| s.as_str()).or(instance.as_deref()), json_out),
                "focus" => cmd_instance_focus(rest.get(2).map(|s| s.as_str()).or(instance.as_deref())),
                "use" => match rest.get(2) {
                    Some(id) => cmd_instance_use(id),
                    None => { eprintln!("用法: seahi instance use <id>"); 2 }
                },
                "stop" => cmd_instance_stop(instance.as_deref(), json_out, tail),
                "restart" => cmd_instance_restart(instance.as_deref(), json_out, tail),
                _ => { eprintln!("未知 instance 子命令。完整列表见 doc/CLI.md\n"); eprint!("{USAGE}"); 2 }
            }
        },
        _ => {
            eprintln!("未知命令: {cmd}\n");
            eprint!("{USAGE}");
            2
        }
    }
}

fn main() {
    std::process::exit(run());
}

#[cfg(test)]
mod cli_parse_tests {
    use super::*;

    fn toks(items: &[&str]) -> Vec<String> { items.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn false_flag_values_are_not_treated_as_true() {
        let (_, opts) = split_opts(&toks(&["--yes=false", "--force=false"]));
        assert!(!opts.flag("yes"));
        assert!(!opts.flag("force"));
        assert!(opts.flag("yes") == false);
        let (_, opts2) = split_opts(&toks(&["--yes=true", "--force"]));
        assert!(opts2.flag("yes"));
        assert!(opts2.flag("force"));
        let (_, opts3) = split_opts(&toks(&["--yes", "false"]));
        assert!(!opts3.flag("yes"));
    }

    #[test]
    fn hex_flag_does_not_eat_hex_data() {
        let (pos, opts) = split_opts(&toks(&["main", "--hex", "30", "31"]));
        assert_eq!(pos, toks(&["main", "30", "31"]));
        assert!(opts.flag("hex"));
        assert_eq!(opts.get("hex").map(|s| s.as_str()), Some("true"));
    }

    #[test]
    fn hex_value_on_off_is_still_consumed() {
        let (pos, opts) = split_opts(&toks(&["main", "41", "42", "--hex", "off"]));
        assert_eq!(pos, toks(&["main", "41", "42"]));
        assert_eq!(opts.get("hex").map(|s| s.as_str()), Some("off"));
        assert!(!opts.flag("hex"));
    }

    #[test]
    fn boolean_flag_before_positional_does_not_consume_it() {
        let (pos, opts) = split_opts(&toks(&["--follow", "main"]));
        assert_eq!(pos, toks(&["main"]));
        assert!(opts.flag("follow"));
    }

    #[test]
    fn value_options_still_consume_the_next_token() {
        let (pos, opts) = split_opts(&toks(&["--lines", "20", "main"]));
        assert_eq!(pos, toks(&["main"]));
        assert_eq!(opts.get("lines").map(|s| s.as_str()), Some("20"));
    }

    #[test]
    fn config_import_rejects_absurd_extra_count() {
        let bad = json!({"version": 2, "extraCount": 100000});
        assert!(validate_config_import(&bad).is_err());
        assert!(validate_config_import(&json!({"extraCount": 2, "monitors": {"main": {"baud": "115200"}}})).is_ok());
        assert!(validate_config_import(&json!({"monitors": {"main": {"baud": 999999999}}})).is_err());
        assert!(validate_config_import(&json!({"monitors": {"main": {"baud": 115200}}, "windowWidth": 1626})).is_ok());
    }
}
