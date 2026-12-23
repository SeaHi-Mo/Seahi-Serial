//! CLI 独立控制通道（与 MCP 无关）。
//!
//! 每个 SeaHi Serial 实例在 127.0.0.1 的临时端口上起一个极小的换行 JSON 服务，
//! 并把端口 / token / pid 写到 `%APPDATA%\seahi-serial\instances\<pid>.json`。
//! `seahi` CLI 扫描这些文件来区分实例；MCP 的开关、只读模式、会话上限都不影响这里。
//!
//! 协议（一行一个 JSON）：
//!   -> {"token":"…","op":"ping"}
//!   <- {"ok":true,"result":{…}}
//!   <- {"ok":false,"code":"...","error":"..."}
//!
//! 当前最小面：ping / app.info / instance.focus / serial.ports。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::{Emitter, Manager};

const PROTO: u32 = 1;
const CLI_CONN_LIMIT: usize = 32;
const CLI_LINE_LIMIT: usize = 64 * 1024;
static CLI_ACTIVE_CONNS: AtomicUsize = AtomicUsize::new(0);

/// CLI 专属的前端桥：与 MCP 的 UiBridge（mcp-ui-cmd / mcp_ui_ack）完全分开。
/// 事件名是 `cli-ui-cmd`，回执命令是 `cli_ui_ack`；前端只复用通用 DOM-action 分派器。
static UI_NEXT_ID: AtomicU64 = AtomicU64::new(1);
static UI_PENDING: OnceLock<Mutex<HashMap<u64, mpsc::Sender<Value>>>> = OnceLock::new();

fn ui_pending() -> &'static Mutex<HashMap<u64, mpsc::Sender<Value>>> {
    UI_PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 给「CLI 接入提示词」显示的文本：可直接复制给 AI agent / 脚本作者。
/// exe 路径取当前主程序同目录的 seahi.exe（安装版与 debug dev 都成立）。
#[tauri::command]
pub fn cli_integration_prompt() -> String {
    let exe = std::env::current_exe().ok()
        .and_then(|p| p.parent().map(|d| d.join("seahi.exe")))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "seahi.exe".to_string());
    format!(
        "请用 SeaHi Serial 的独立命令行工具 seahi 来操作正在运行的窗口。它不依赖 MCP，也不需要连接地址/令牌（会自动发现本机实例）。\n\
         \n\
         可执行文件：{exe}\n\
         若 seahi 不在 PATH 里，请使用上面的完整路径。\n\
         \n\
         常用步骤：\n\
         1. `seahi instance list` 查看运行中的实例。\n\
         2. 给命令加 `--instance <id>` 指定实例；大多数命令支持 `--json`。\n\
         3. `seahi --instance <id> serial ports --json` 查串口；`serial open main --port COM1 --baud 115200` 打开；`serial send main \"AT\"` 发送；`serial read main --lines 50 --json` 读回；`serial close main` 关闭。\n\
         4. `seahi --instance <id> nodered open` 打开 Node-RED 画布；`nodered flow create <file>` 添加节点流程并连接，`nodered deploy` 部署。\n\
         5. 完整命令与退出码见仓库 doc/CLI.md；先跑 `seahi --help` 也能看主命令。\n\
         \n\
         注意：CLI 会直接操作可见窗口和真实设备；`workflow run … --yes`、配置写入等写操作会改变程序状态，请先确认目标和参数。",
    )
}

/// 前端回执入口：前端执行完 `cli-ui-cmd` 后 invoke 这个命令。
#[tauri::command]
pub fn cli_ui_ack(ack: Value) {
    if let Some(id) = ack.get("cmdId").and_then(|v| v.as_u64()) {
        let tx = ui_pending()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        if let Some(tx) = tx {
            let _ = tx.send(ack);
        }
    }
}

fn ui_call(
    app: &tauri::AppHandle,
    op: &str,
    payload: Value,
    timeout_ms: u64,
) -> Result<Value, (&'static str, String)> {
    let id = UI_NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<Value>();
    ui_pending()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, tx);
    if let Err(e) = app.emit("cli-ui-cmd", json!({ "cmdId": id, "op": op, "payload": payload })) {
        ui_pending()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        return Err(("ui_emit", format!("下发 CLI 界面命令失败: {e}")));
    }
    match rx.recv_timeout(Duration::from_millis(timeout_ms)) {
        Ok(ack) => {
            if ack.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                Ok(ack.get("value").cloned().unwrap_or(Value::Null))
            } else {
                let msg = ack.get("error").and_then(|v| v.as_str()).unwrap_or("界面命令失败").to_string();
                let code = if ack.get("notFound").and_then(|v| v.as_bool()) == Some(true) {
                    "not_found"
                } else if ack.get("invalidParams").and_then(|v| v.as_bool()) == Some(true) {
                    "invalid_params"
                } else {
                    "ui_error"
                };
                Err((code, msg))
            }
        }
        Err(_) => {
            ui_pending()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            Err(("ui_timeout", format!("界面在 {timeout_ms}ms 内没有回执（op={op}）")))
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn instances_dir() -> Option<PathBuf> {
    crate::dirs_config_path().map(|d| d.join("instances"))
}

fn instance_file(pid: u32) -> Option<PathBuf> {
    instances_dir().map(|d| d.join(format!("{pid}.json")))
}

/// 关闭主窗口时删掉本实例的发现文件。进程被强杀时文件会留下，
/// 但 CLI 每次都 ping；连不上的文件不会被当成存活实例。
pub fn stop() {
    if let Some(p) = instance_file(std::process::id()) {
        let _ = std::fs::remove_file(p);
    }
}

pub fn start(app: tauri::AppHandle) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("绑定 CLI 控制端口失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取 CLI 控制端口失败: {e}"))?
        .port();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let started_at = now_ms();
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let meta = json!({
        "proto": PROTO,
        "pid": std::process::id(),
        "startedAt": started_at,
        "port": port,
        "token": token,
        "version": env!("CARGO_PKG_VERSION"),
        "profile": profile,
        "exe": exe,
    });

    let path = instance_file(std::process::id()).ok_or_else(|| "找不到应用配置目录".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 instances 目录失败: {e}"))?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&meta).unwrap_or_default())
        .map_err(|e| format!("写实例文件失败: {e}"))?;
    harden_instance_file_acl(&path);

    let shared_token = Arc::new(token);
    std::thread::Builder::new()
        .name("seahi-cli-control".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let active = CLI_ACTIVE_CONNS.fetch_add(1, Ordering::AcqRel);
                if active >= CLI_CONN_LIMIT {
                    CLI_ACTIVE_CONNS.fetch_sub(1, Ordering::AcqRel);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    let _ = write_response(&mut stream, &json!({"ok": false, "code": "busy", "error": "CLI 控制通道连接数已满"}));
                    continue;
                }
                let app = app.clone();
                let token = shared_token.clone();
                std::thread::spawn(move || {
                    handle_client(stream, token.as_str(), &app, started_at);
                    CLI_ACTIVE_CONNS.fetch_sub(1, Ordering::AcqRel);
                });
            }
        })
        .map_err(|e| format!("启动 CLI 控制线程失败: {e}"))?;

    crate::dbg_log(&format!(
        "cli-control: listening on 127.0.0.1:{port} (pid {})",
        std::process::id()
    ));
    Ok(())
}

/// 实例文件含全权 bearer token：去掉继承 ACL，只授当前用户完全控制（其它普通账户不可读）。
/// 同用户的其它进程仍能读到 token —— 这是本机 CLI 通道的信任边界，不能在文件 ACL 层解决。
#[cfg(windows)]
fn harden_instance_file_acl(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let user = std::env::var("USERNAME").unwrap_or_default();
    if user.is_empty() { return; }
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let who = if domain.is_empty() { user } else { format!("{domain}\\{user}") };
    let r = std::process::Command::new("icacls").arg(path).arg("/inheritance:r")
        .arg("/grant:r").arg(format!("{who}:(F)")).creation_flags(0x08000000).output();
    match r {
        Ok(o) if o.status.success() => {}
        Ok(o) => crate::dbg_log(&format!("cli-control: icacls 实例文件失败: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) => crate::dbg_log(&format!("cli-control: 调用 icacls 失败: {e}")),
    }
}

#[cfg(not(windows))]
fn harden_instance_file_acl(_path: &std::path::Path) {}

fn handle_client(mut stream: TcpStream, token: &str, app: &tauri::AppHandle, started_at: u64) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    // 鉴权之前也必须先限帧：只读到上限 + 1 个字节，避免大行/慢速连接无界占用内存与线程。
    let mut raw = Vec::new();
    if (&mut reader).take((CLI_LINE_LIMIT + 1) as u64).read_until(b'\n', &mut raw).is_err() {
        return;
    }
    if raw.is_empty() { return; }
    if raw.len() > CLI_LINE_LIMIT {
        let _ = write_response(&mut stream, &json!({"ok": false, "code": "request_too_large", "error": "CLI 请求超过 64 KiB 上限"}));
        return;
    }
    let line = match String::from_utf8(raw) {
        Ok(s) => s,
        Err(_) => { let _ = write_response(&mut stream, &json!({"ok": false, "code": "bad_json", "error": "CLI 请求不是 UTF-8"})); return; }
    };
    let req: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(e) => {
            let _ = write_response(&mut stream, &json!({"ok": false, "code": "bad_json", "error": e.to_string()}));
            return;
        }
    };

    // token 比较：本机 CLI 通道有自己的 token，不读取/不依赖 MCP 的 token。
    let supplied = req.get("token").and_then(|v| v.as_str()).unwrap_or("");
    if supplied != token {
        let _ = write_response(&mut stream, &json!({"ok": false, "code": "unauthorized", "error": "实例 token 不匹配"}));
        return;
    }
    let op = req.get("op").and_then(|v| v.as_str()).unwrap_or("");
    let args = req.get("args").cloned().unwrap_or_else(|| json!({}));
    match dispatch(op, &args, app, started_at) {
        Ok(result) => {
            let _ = write_response(&mut stream, &json!({"ok": true, "result": result}));
        }
        Err((code, error)) => {
            let _ = write_response(&mut stream, &json!({"ok": false, "code": code, "error": error}));
        }
    }
}

fn write_response(stream: &mut TcpStream, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value).unwrap_or_default();
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn instance_info(started_at: u64) -> Value {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    json!({
        "id": std::process::id().to_string(),
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "startedAt": started_at,
        "uptimeMs": now_ms().saturating_sub(started_at),
        "exe": exe,
    })
}

fn dispatch(op: &str, args: &Value, app: &tauri::AppHandle, started_at: u64) -> Result<Value, (&'static str, String)> {
    match op {
        "ping" | "instance.info" => Ok(instance_info(started_at)),
        "app.info" => Ok({
            let mut v = instance_info(started_at);
            v["name"] = json!("SeaHi Serial");
            v["os"] = json!(std::env::consts::OS);
            v["arch"] = json!(std::env::consts::ARCH);
            v
        }),
        "instance.focus" => {
            let Some(win) = app.get_webview_window("main") else {
                return Err(("no_window", "找不到主窗口".to_string()));
            };
            if win.is_minimized().unwrap_or(false) {
                let _ = win.unminimize();
            }
            let _ = win.show();
            let _ = win.set_focus();
            Ok(json!({"focused": true}))
        }
        "serial.ports" => {
            #[cfg(windows)]
            {
                let ports = crate::enumerate_ports()
                    .into_iter()
                    .map(|p| {
                        json!({
                            "port": p.port_name,
                            "friendlyName": p.friendly_name,
                            "productName": p.product_name,
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(Value::Array(ports))
            }
            #[cfg(not(windows))]
            {
                Ok(Value::Array(vec![]))
            }
        }
        "serial.panes" => ui_call(app, "serial", json!({"action": "panes"}), 5000),
        "serial.state" => {
            let mut p = json!({"action": "state"});
            if let Some(pane) = args.get("pane").and_then(|v| v.as_str()) { p["pane"] = json!(pane); }
            ui_call(app, "serial", p, 5000)
        }
        "serial.clear" => {
            let mut p = json!({"action": "clear"});
            if let Some(pane) = args.get("pane").and_then(|v| v.as_str()) { p["pane"] = json!(pane); }
            ui_call(app, "serial", p, 5000)
        }
        "serial.history" => {
            let mut p = json!({"action": "history"});
            if let Some(pane) = args.get("pane").and_then(|v| v.as_str()) { p["pane"] = json!(pane); }
            if let Some(limit) = args.get("limit") { p["limit"] = limit.clone(); }
            ui_call(app, "serial", p, 5000)
        }
        "serial.send" => serial_send_via_ui(app, args),
        "serial.open" => serial_set_connected_via_ui(app, args, true),
        "serial.close" => serial_set_connected_via_ui(app, args, false),
        "serial.apply" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main");
            let items = args.get("items").cloned().unwrap_or(Value::Null);
            if !items.is_array() {
                return Err(("invalid_params", "items 必须是数组".to_string()));
            }
            ui_call(app, "serial", json!({"action": "apply", "pane": pane, "items": items}), 5000)
        }
        "serial.read" => serial_read_via_loghub(app, args),
        "serial.quick" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            const ALLOWED: &[&str] = &[
                "quickList", "quickRun", "quickLoop", "quickAdd", "quickUpdate", "quickRemove", "quickGroup",
                "wfList", "wfAdd", "wfUpdate", "wfRemove", "wfToggle",
            ];
            if !ALLOWED.contains(&action) {
                return Err(("invalid_params", format!("不支持的 CLI 快捷指令 action: {action}")));
            }
            if action == "wfToggle" && args.get("on").and_then(|v| v.as_bool()).unwrap_or(false)
                && !args.get("confirm").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(("needs_confirm", "启动工作流会命中条件后自动向设备发数据：请在控制层调用里显式 confirm:true（CLI 用 workflow run … --yes）".to_string()));
            }
            ui_call(app, "serial", args.clone(), if action == "quickLoop" { 8000 } else { 5000 })
        }
        "qcmd.mount" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main").to_string();
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if path.trim().is_empty() { return Err(("invalid_params", "缺少要挂载的文件路径".to_string())); }
            let res = crate::quick_cmd_read(std::path::Path::new(&path)).map_err(|e| ("qcmd_error", e))?;
            let hash = res.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_string();
            // CLI 用户显式给出路径，视同文件选择器选择：记入后端 allowlist，后续 reload / 写回才合法。
            crate::quick_cmd_file_remember(&path, Some(hash));
            let mut payload = res;
            payload["pane"] = json!(pane);
            ui_call(app, "qcmdApplyMount", payload, 5000)
        }
        "qcmd.reload" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main").to_string();
            ui_call(app, "qcmdReloadFileNow", json!({"pane": pane}), 5000)
        }
        "qcmd.unmount" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main").to_string();
            ui_call(app, "qcmdUnmount", json!({"pane": pane}), 5000)
        }
        "pane.add" => ui_call(app, "paneAdd", json!({}), 5000),
        "pane.remove" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("").to_string();
            ui_call(app, "paneRemove", json!({"pane": pane}), 5000)
        }
        "pane.rename" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            ui_call(app, "paneRename", json!({"pane": pane, "name": name}), 5000)
        }
        "wsl.usb_auto" => {
            ui_call(app, "wslUsbAuto", json!({
                "vidpid": args.get("vidpid").cloned().unwrap_or(Value::Null),
                "port": args.get("port").cloned().unwrap_or(Value::Null),
                "on": args.get("on").and_then(|v| v.as_bool()).unwrap_or(false),
            }), 5000)
        }
        "wsl.usb_attach" => {
            let busid = args.get("busid").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !crate::is_valid_busid(&busid) { return Err(("invalid_params", "busid 格式应为 数字-数字，如 1-4".to_string())); }
            let distro = args.get("distro").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
            let out = tauri::async_runtime::block_on(crate::attach_port_to_wsl(busid, distro, false))
                .map_err(|e| ("wsl_error", e))?;
            let v = serde_json::to_value(out).map_err(|e| ("internal", e.to_string()))?;
            if v.get("needsApproval").and_then(|x| x.as_bool()).unwrap_or(false) {
                return Err(("needs_approval", v.get("message").and_then(|x| x.as_str()).unwrap_or("该设备需要管理员授权；CLI 不再触发 UAC，请先在界面授权或先用 usbipd bind").to_string()));
            }
            Ok(v)
        }
        "wsl.usb_detach" => {
            let busid = args.get("busid").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !crate::is_valid_busid(&busid) { return Err(("invalid_params", "busid 格式应为 数字-数字，如 1-4".to_string())); }
            let msg = tauri::async_runtime::block_on(crate::detach_port_from_wsl(busid.clone())).map_err(|e| ("wsl_error", e))?;
            Ok(json!({"busid": busid, "message": msg}))
        }
        "workflow.events" => {
            let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main");
            // 读 LogHub 的 per-pane 追加式日志：只读，不碰前端每 tick 消费的 events 队列。
            let channel = format!("workflow:{pane}");
            let page = match crate::mcp::loghub::hub().tail_fmt(&channel, None, 200, crate::mcp::loghub::LogFormat::Json) {
                Ok(v) => v,
                Err(_) => json!({"lines": [], "returned": 0, "dropped": 0, "mayBeIncomplete": false}),
            };
            let events: Vec<String> = page.get("lines").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|l| l.get("text").and_then(|t| t.as_str()).map(|s| s.to_string())).collect())
                .unwrap_or_default();
            Ok(json!({"pane": pane, "count": events.len(), "events": events,
                "returned": page.get("returned"), "dropped": page.get("dropped"),
                "mayBeIncomplete": page.get("mayBeIncomplete")}))
        }
        "log.channels" => Ok(crate::mcp::loghub::hub().channels()),
        "log.stats" => Ok(crate::mcp::loghub::hub().stats()),
        "log.tail" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() { return Err(("invalid_params", "缺少日志通道名".to_string())); }
            let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 2000) as usize;
            let since = args.get("since").and_then(|v| v.as_u64());
            crate::mcp::loghub::hub()
                .tail_fmt(name, since, lines, crate::mcp::loghub::LogFormat::Json)
                .map_err(|e| ("invalid_params", e))
        }
        "log.search" => {
            let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if pattern.is_empty() { return Err(("invalid_params", "pattern 不能为空".to_string())); }
            if pattern.chars().count() > crate::mcp::loghub::MAX_SEARCH_PATTERN_CHARS {
                return Err(("invalid_params", "pattern 最长 512 字符".to_string()));
            }
            let mode = match args.get("mode").and_then(|v| v.as_str()).unwrap_or("lines") {
                "lines" => crate::mcp::loghub::SearchMode::Lines,
                "matches" => crate::mcp::loghub::SearchMode::Matches,
                "count" => crate::mcp::loghub::SearchMode::Count,
                _ => return Err(("invalid_params", "mode 只能是 lines / matches / count".to_string())),
            };
            let channel = args.get("channel").and_then(|v| v.as_str());
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 500) as usize;
            let context = args.get("context").and_then(|v| v.as_u64()).unwrap_or(0).min(5) as usize;
            let opts = crate::mcp::loghub::SearchOpts {
                channel,
                pattern: &pattern,
                use_regex: args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false),
                case_sensitive: args.get("caseSensitive").and_then(|v| v.as_bool()).unwrap_or(false),
                limit,
                mode,
                context,
            };
            crate::mcp::loghub::hub().search_with(opts).map_err(|e| ("invalid_params", e))
        }
        "log.clear" => {
            let channel = args.get("channel").and_then(|v| v.as_str());
            let n = crate::mcp::loghub::hub().clear(channel);
            if channel.is_some() && n == 0 {
                return Err(("invalid_params", format!("没有这个日志通道: {}", channel.unwrap_or(""))));
            }
            Ok(json!({"cleared": n, "channel": channel}))
        }
        "log.export" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() || path.is_empty() {
                return Err(("invalid_params", "需要 name 与 path".to_string()));
            }
            let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(2000).clamp(1, 2000) as usize;
            let v = crate::mcp::loghub::hub()
                .tail_fmt(name, None, lines, crate::mcp::loghub::LogFormat::Text)
                .map_err(|e| ("invalid_params", e))?;
            let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(parent) = std::path::Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| ("io_error", format!("创建目录失败: {e}")))?;
                }
            }
            let bytes = text.len();
            std::fs::write(path, text).map_err(|e| ("io_error", format!("写导出文件失败: {e}")))?;
            Ok(json!({
                "path": path, "bytes": bytes,
                "lines": v.get("returned"), "truncated": v.get("truncated"),
                "dropped": v.get("dropped"), "mayBeIncomplete": v.get("mayBeIncomplete"),
            }))
        }
        "log.cache.list" => {
            let items = crate::list_log_cache().map_err(|e| ("io_error", e))?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "log.cache.clear" => {
            let yes = args.get("yes").and_then(|v| v.as_bool()).unwrap_or(false);
            let items = crate::list_log_cache().map_err(|e| ("io_error", e))?;
            let total: u64 = items.iter().filter_map(|x| x.get("size").and_then(|v| v.as_u64())).sum();
            if !yes {
                return Err(("needs_confirm", format!(
                    "会删除 {} 个磁盘日志缓存文件（{} 字节）；确认请在命令后加 --yes", items.len(), total
                )));
            }
            let dir = crate::log_cache_dir();
            let mut removed = 0usize;
            let mut failed = Vec::new();
            for it in &items {
                let Some(name) = it.get("name").and_then(|v| v.as_str()) else { continue; };
                let path = dir.join(name);
                match std::fs::remove_file(&path) {
                    Ok(_) => removed += 1,
                    Err(e) => failed.push(json!({"name": name, "error": e.to_string()})),
                }
            }
            Ok(json!({"removed": removed, "failed": failed, "requested": items.len()}))
        }
        "ui.call" => {
            let op = args.get("op").and_then(|v| v.as_str()).unwrap_or("");
            const ALLOWED: &[&str] = &["list", "describe", "get", "getState", "set", "click", "revealPane", "setTheme", "qcmdExportText", "flushConfig", "reloadFrontend", "reloadProbe", "paneNames"];
            if !ALLOWED.contains(&op) {
                return Err(("invalid_params", format!("不支持的 UI op: {op}")));
            }
            ui_call(app, op, args.get("payload").cloned().unwrap_or_else(|| json!({})), 5000)
        }
        "config.read" => {
            let text = crate::load_config().map_err(|e| ("io_error", e))?;
            if text.trim().is_empty() {
                return Ok(json!({"exists": false}));
            }
            let cfg: Value = serde_json::from_str(&text)
                .map_err(|e| ("invalid_config", format!("config.json 不是合法 JSON: {e}")))?;
            if let Some(key) = args.get("key").and_then(|v| v.as_str()).filter(|k| !k.is_empty()) {
                let mut cur = &cfg;
                for part in key.split('.') {
                    let next = match cur {
                        Value::Object(m) => m.get(part),
                        Value::Array(a) => part.parse::<usize>().ok().and_then(|i| a.get(i)),
                        _ => None,
                    };
                    match next {
                        Some(n) => cur = n,
                        None => return Err(("not_found", format!("配置中没有键: {key}"))),
                    }
                }
                Ok(json!({"exists": true, "key": key, "value": cur}))
            } else {
                Ok(json!({"exists": true, "config": cfg}))
            }
        }
        "config.backup" => {
            let text = crate::load_config().map_err(|e| ("io_error", e))?;
            if text.trim().is_empty() {
                return Err(("not_found", "config.json 为空，无法备份".to_string()));
            }
            let path = crate::backup_config().map_err(|e| ("io_error", e))?;
            if path.is_empty() {
                return Err(("io_error", "没有配置可备份".to_string()));
            }
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Ok(json!({"path": path, "bytes": bytes}))
        }
        "instance.stop" => {
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let mut active = 0usize;
            if let Some(st) = app.try_state::<crate::PortState>() {
                active += st.readers.read().unwrap_or_else(|e| e.into_inner()).len();
            }
            if let Some(st) = app.try_state::<crate::WslSerialState>() {
                active += st.sessions.lock().unwrap_or_else(|e| e.into_inner()).len();
            }
            if let Some(st) = app.try_state::<crate::AdbPtyState>() {
                active += st.sessions.lock().unwrap_or_else(|e| e.into_inner()).len();
            }
            if let Some(st) = app.try_state::<crate::BleState>() {
                if st.connected.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    active += 1;
                }
            }
            if active > 0 && !force {
                return Err(("needs_force", format!("该实例仍有 {active} 个活动设备会话；确认关闭请在命令后加 --force")));
            }
            let Some(win) = app.get_webview_window("main") else {
                return Err(("no_window", "找不到主窗口".to_string()));
            };
            let pid = std::process::id();
            // 先让本次 RPC 的回执写回，再关窗，否则客户端可能只拿到 connection reset。
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                let _ = win.close();
            });
            Ok(json!({"closing": true, "pid": pid}))
        }
        "wsl.distros" => {
            crate::get_wsl_distributions_blocking()
                .map(Value::Array)
                .map_err(|e| ("wsl_error", e))
        }
        "wsl.serial_devices" => {
            crate::get_wsl_serial_devices_blocking()
                .map(Value::Array)
                .map_err(|e| ("wsl_error", e))
        }
        "wsl.usb_list" => {
            crate::list_wsl_devices_blocking()
                .map(Value::Array)
                .map_err(|e| ("wsl_error", e))
        }
        "adb.devices" => {
            tauri::async_runtime::block_on(crate::adb_devices())
                .map(Value::Array)
                .map_err(|e| ("adb_error", e))
        }
        "adb.tool_status" => {
            tauri::async_runtime::block_on(crate::adb_tool_status())
                .map_err(|e| ("adb_error", e))
        }
        "adb.exec" => {
            let cmd = args.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
            if cmd.is_empty() { return Err(("invalid_params", "缺少 adb 命令".to_string())); }
            let argv: Vec<String> = args.get("args").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let serial = args.get("serial").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
            tauri::async_runtime::block_on(crate::adb_exec(serial, cmd.to_string(), argv))
                .map(|out| json!({"output": out}))
                .map_err(|e| ("adb_error", e))
        }
        "adb.call" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            const ALLOWED: &[&str] = &["openShell", "shellWrite", "shellResize", "closeShell"];
            if !ALLOWED.contains(&action) {
                return Err(("invalid_params", format!("不支持的 ADB shell action: {action}")));
            }
            // mcpAdbOp 的 openShell 会等 PTY 建出来（最长约 10s），不能用默认 5s 桥超时。
            let timeout = if action == "openShell" { 20_000 } else { 10_000 };
            ui_call(app, "adb", args.clone(), timeout)
        }
        "ble.call" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            const ALLOWED: &[&str] = &[
                "state", "adapters", "mtu", "listDevices", "startScan", "stopScan", "getServices", "getOutput",
                "refreshRssi", "read", "subscribe", "connect", "disconnect", "write",
                "readDescriptor", "writeDescriptor", "pair",
            ];
            if !ALLOWED.contains(&action) {
                return Err(("invalid_params", format!("不支持的 BLE action: {action}")));
            }
            let timeout = match action {
                "connect" | "pair" => 130_000,
                "read" | "write" | "subscribe" | "refreshRssi" | "getServices" => 30_000,
                _ => 5_000,
            };
            ui_call(app, "ble", args.clone(), timeout)
        }
        "ble.cts" => {
            let raw = args.get("data").and_then(|v| v.as_str()).unwrap_or("");
            let cleaned: String = raw.chars().filter(|c| !c.is_whitespace() && *c != ',' && *c != '-' && *c != ':').collect();
            let cleaned = cleaned.trim_start_matches("0x").trim_start_matches("0X").to_string();
            if cleaned.is_empty() || cleaned.len() % 2 != 0 {
                return Err(("invalid_params", "CTS data 必须是偶数位 HEX 字符串（如 'EA 07 0C 11 0F 2D 3A 04 80 00'）".to_string()));
            }
            if !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(("invalid_params", "CTS data 只能包含 HEX 数字 0-9 A-F（可带空格/连字符/冒号/0x）".to_string()));
            }
            let mut bytes = Vec::new();
            for i in (0..cleaned.len()).step_by(2) {
                let b = u8::from_str_radix(&cleaned[i..i + 2], 16)
                    .map_err(|_| ("invalid_params", format!("CTS data 存在非法 HEX 字节: {}", &cleaned[i..i + 2])))?;
                bytes.push(b);
            }
            crate::ble_cts_decode(&bytes).map_err(|e| ("invalid_params", e))
        }
        "update.check" => {
            let info = tauri::async_runtime::block_on(crate::check_update())
                .map_err(|e| ("update_error", e))?;
            serde_json::to_value(info).map_err(|e| ("internal", e.to_string()))
        }
        "update.download" => {
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let info = tauri::async_runtime::block_on(crate::check_update())
                .map_err(|e| ("update_error", e))?;
            let mut forced = false;
            let (url, sha, size) = if info.has_update && !info.download_url.is_empty() {
                (info.download_url.clone(), info.sha256.clone(), info.size)
            } else if force {
                let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()
                    .map_err(|e| ("update_error", format!("创建 HTTP 客户端失败: {e}")))?;
                let rel: Value = tauri::async_runtime::block_on(async {
                    let r = client.get("https://api.github.com/repos/SeaHi-Mo/Seahi-Serial/releases/latest")
                        .header("User-Agent", "seahi-serial-updater").send().await
                        .map_err(|e| format!("无法连接 GitHub，请检查网络: {e}"))?;
                    if !r.status().is_success() { return Err(format!("GitHub API 返回错误状态码: {}", r.status())); }
                    r.json::<Value>().await.map_err(|e| format!("解析 GitHub 响应失败: {e}"))
                }).map_err(|e| ("update_error", e))?;
                let arch = info.arch.clone();
                let assets = rel.get("assets").and_then(|a| a.as_array()).cloned().unwrap_or_default();
                let asset = assets.iter().find(|a| {
                    let n = a.get("name").and_then(|x| x.as_str()).unwrap_or("").to_lowercase();
                    n.ends_with(&format!("-{}.exe", arch.to_lowercase())) && n.contains("setup")
                }).or_else(|| assets.iter().find(|a| {
                    let n = a.get("name").and_then(|x| x.as_str()).unwrap_or("").to_lowercase();
                    n.ends_with(&format!("-{}.msi", arch.to_lowercase()))
                })).cloned().ok_or(("update_error", format!("最新版没有找到 {arch} 架构的安装包")))?;
                let url = asset.get("browser_download_url").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let size = asset.get("size").and_then(|x| x.as_u64());
                let sha = asset.get("digest").and_then(|x| x.as_str()).and_then(|d| d.strip_prefix("sha256:").map(|s| s.to_lowercase()));
                let cache = crate::UPDATE_INFO_CACHE.get_or_init(|| std::sync::Mutex::new(None));
                if let Ok(mut c) = cache.lock() { *c = Some((url.clone(), sha.clone(), size)); }
                forced = true;
                (url, sha, size)
            } else if info.has_update && info.download_url.is_empty() {
                return Err(("update_error", format!("发现新版本 {}，但没有 {} 架构的安装包", info.latest_version, info.arch)));
            } else {
                return Err(("no_update", "已是最新版本；没有可下载的更新（可用 --force 重新下载当前最新安装包）".to_string()));
            };
            if url.is_empty() { return Err(("update_error", "更新包缺少下载地址".to_string())); }
            let path = tauri::async_runtime::block_on(crate::download_update(url, sha, size))
                .map_err(|e| ("update_error", e))?;
            Ok(json!({"path": path, "version": info.latest_version, "currentVersion": info.current_version,
                "arch": info.arch, "forced": forced, "hasUpdate": info.has_update}))
        }
        "update.install" => {
            let path = args.get("filePath").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if path.trim().is_empty() { return Err(("invalid_params", "缺少 filePath".to_string())); }
            let app2 = app.clone();
            let path2 = path.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                // 成功时 install_update 会 spawn 安装器、等 600ms、再 process::exit(0)，不会返回 Ok。
                // 先把可能的立即失败（路径/扩展名校验）传回来；300ms 内没回音视为安装器已启动。
                let r = crate::install_update(app2, path2);
                let _ = tx.send(r);
            });
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(Err(e)) => Err(("update_error", e)),
                Ok(Ok(())) => Ok(json!({"started": true, "path": path})),
                Err(_) => Ok(json!({"started": true, "path": path})),
            }
        }
        "nodered.status" => {
            let state = crate::nodered_window_state(app.clone());
            let url = crate::nodered_url();
            Ok(json!({
                "state": state,
                "docked": crate::nodered_docked(),
                "alive": url.is_some(),
                "url": url,
            }))
        }
        "nodered.open" => {
            let state = crate::nodered_window_state(app.clone());
            if state == "open" {
                return Ok(json!({"state": "open", "changed": false}));
            }
            let v = tauri::async_runtime::block_on(crate::nodered_open_window(app.clone(), None, None))
                .map_err(|e| ("nodered_error", e))?;
            // 没有 rect 时窗口先以隐藏态创建，等 ~1.5s 的兜底 show 才会真的可见。
            // 不能用 nodered_open_window 立即返回的 "open" 或立刻读 state（那时还是 hidden）来回复 CLI；
            // 等窗口真的可见再返回，后续 hide 才能在正确状态下切换。
            let deadline = Instant::now() + Duration::from_millis(3500);
            let mut state = crate::nodered_window_state(app.clone());
            while state != "open" && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
                state = crate::nodered_window_state(app.clone());
            }
            Ok(json!({"state": state, "changed": true, "result": v}))
        }
        "nodered.hide" => {
            let state = crate::nodered_window_state(app.clone());
            if state != "open" {
                return Ok(json!({"state": state, "changed": false}));
            }
            tauri::async_runtime::block_on(crate::nodered_open_window(app.clone(), None, None))
                .map_err(|e| ("nodered_error", e))?;
            Ok(json!({"state": crate::nodered_window_state(app.clone()), "changed": true}))
        }
        "nodered.dock" | "nodered.undock" => {
            let mode = if op == "nodered.dock" { "dock" } else { "undock" };
            ui_call(app, "noderedDockNow", json!({"mode": mode}), 5000)
        }
        "nodered.flows.export" => {
            let base = crate::nodered_url().ok_or(("nodered_error", "Node-RED 侧车没有运行".to_string()))?;
            tauri::async_runtime::block_on(async move {
                let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()
                    .map_err(|e| ("nodered_error", format!("创建 HTTP 客户端失败: {e}")))?;
                let r = client.get(format!("{base}flows"))
                    .header("Node-RED-API-Version", "v2").send().await
                    .map_err(|e| ("nodered_error", format!("读 Node-RED flows 失败: {e}")))?;
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if !status.is_success() { return Err(("nodered_error", format!("Node-RED /flows 返回 {status}: {text}"))); }
                serde_json::from_str::<Value>(&text).map_err(|e| ("nodered_error", format!("解析 Node-RED flows 失败: {e}")))
            })
        }
        "nodered.deploy" => {
            let base = crate::nodered_url().ok_or(("nodered_error", "Node-RED 侧车没有运行".to_string()))?;
            let incoming = args.get("flows").cloned();
            tauri::async_runtime::block_on(async move {
                let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()
                    .map_err(|e| ("nodered_error", format!("创建 HTTP 客户端失败: {e}")))?;
                let g = client.get(format!("{base}flows"))
                    .header("Node-RED-API-Version", "v2").send().await
                    .map_err(|e| ("nodered_error", format!("读当前 Node-RED flows 失败: {e}")))?;
                let gs = g.status();
                let gt = g.text().await.unwrap_or_default();
                if !gs.is_success() { return Err(("nodered_error", format!("Node-RED /flows 返回 {gs}: {gt}"))); }
                let gv: Value = serde_json::from_str(&gt).map_err(|e| ("nodered_error", format!("解析当前 flows 失败: {e}")))?;
                let rev = gv.get("rev").cloned().unwrap_or(Value::Null);
                let flows = incoming.filter(|v| v.is_array()).or_else(|| gv.get("flows").cloned()).unwrap_or(json!([]));
                let count = flows.as_array().map(|a| a.len()).unwrap_or(0);
                let body = json!({"flows": flows, "rev": rev});
                let r = client.post(format!("{base}flows"))
                    .header("Node-RED-API-Version", "v2")
                    .header("Node-RED-Deployment-Type", "full")
                    .json(&body).send().await
                    .map_err(|e| ("nodered_error", format!("部署 Node-RED flows 失败: {e}")))?;
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if !status.is_success() { return Err(("nodered_error", format!("Node-RED 部署返回 {status}: {text}"))); }
                let response: Value = serde_json::from_str(&text).unwrap_or(json!({}));
                Ok(json!({"deployed": true, "flowsCount": count, "status": status.as_u16(), "response": response}))
            })
        }
        "nodered.flow.get" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            flow_id_validate(&id)?;
            let (_, flow) = nodered_flow_api("GET", Some(&id), None)?;
            Ok(flow)
        }
        "nodered.flow.create" => {
            let flow = args.get("flow").cloned().ok_or(("invalid_params", "缺少 flow 对象".to_string()))?;
            let obj = flow.as_object().ok_or(("invalid_params", "flow 必须是 JSON 对象".to_string()))?;
            let nodes = obj.get("nodes").and_then(|v| v.as_array()).ok_or(("invalid_params", "flow 对象必须包含 nodes 数组".to_string()))?;
            for n in nodes {
                if !n.is_object() || n.get("id").and_then(|x| x.as_str()).map(|s| s.is_empty()).unwrap_or(true)
                    || n.get("type").and_then(|x| x.as_str()).map(|s| s.is_empty()).unwrap_or(true) {
                    return Err(("invalid_params", "nodes 每一项必须是带非空 id/type 的对象".to_string()));
                }
            }
            let (status, resp) = nodered_flow_api("POST", None, Some(flow.clone()))?;
            let id = resp.get("id").and_then(|x| x.as_str()).ok_or(("nodered_error", "Node-RED 创建 flow 未返回 id".to_string()))?.to_string();
            Ok(json!({"id": id, "created": true, "status": status, "nodeCount": nodes.len(), "label": flow.get("label").cloned().unwrap_or(Value::Null)}))
        }
        "nodered.flow.update" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            flow_id_validate(&id)?;
            let flow = args.get("flow").cloned().ok_or(("invalid_params", "缺少 flow 对象".to_string()))?;
            let obj = flow.as_object().ok_or(("invalid_params", "flow 必须是 JSON 对象".to_string()))?;
            if id != "global" {
                if let Some(fid) = obj.get("id").and_then(|v| v.as_str()) {
                    if fid != id { return Err(("invalid_params", format!("flow.id={fid} 与路径 id={id} 不一致"))); }
                }
                if !obj.get("nodes").map(|v| v.is_array()).unwrap_or(false) {
                    return Err(("invalid_params", "更新 flow 的对象必须包含 nodes 数组（空数组表示清空该 flow）".to_string()));
                }
            }
            let (status, _) = nodered_flow_api("PUT", Some(&id), Some(flow.clone()))?;
            let count = flow.get("nodes").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            Ok(json!({"id": id, "updated": true, "status": status, "nodeCount": count, "label": flow.get("label").cloned().unwrap_or(Value::Null)}))
        }
        "nodered.flow.delete" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            flow_id_validate(&id)?;
            if id == "global" { return Err(("invalid_params", "不能删除 global flow（仅支持 get/update）".to_string())); }
            let (status, _) = nodered_flow_api("DELETE", Some(&id), None)?;
            Ok(json!({"id": id, "deleted": true, "status": status}))
        }
        "wsl.start" => {
            let distro = args.get("distro").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if distro.trim().is_empty() { return Err(("invalid_params", "缺少 distro".to_string())); }
            let mut c = crate::hidden_command("wsl");
            c.args(["-d", &distro, "--", "true"]);
            let out = crate::run_output_timeout(&mut c, 30_000)
                .ok_or(("wsl_error", "启动 WSL 发行版超时（30秒）".to_string()))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(("wsl_error", if err.is_empty() { format!("启动 WSL 失败（退出码 {:?}）", out.status.code()) } else { err }));
            }
            Ok(json!({"distro": distro, "started": true}))
        }
        "wsl.stop" => {
            let distro = args.get("distro").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if distro.trim().is_empty() { return Err(("invalid_params", "缺少 distro".to_string())); }
            tauri::async_runtime::block_on(crate::shutdown_wsl(distro.clone()))
                .map_err(|e| ("wsl_error", e))?;
            Ok(json!({"distro": distro, "stopped": true}))
        }
        "wsl.terminal" => {
            let distro = args.get("distro").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if distro.trim().is_empty() { return Err(("invalid_params", "缺少 distro".to_string())); }
            crate::launch_wsl(Some(distro.clone())).map_err(|e| ("wsl_error", e))?;
            Ok(json!({"distro": distro, "launched": true}))
        }
        _ => Err(("unknown_op", format!("未知控制操作: {op}"))),
    }
}

/// Node-RED flow id 只允许其生成器产出的安全字符，避免把任意文本拼进 admin URL 路径。
fn flow_id_validate(id: &str) -> Result<(), (&'static str, String)> {
    if id == "global" { return Ok(()); }
    if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        return Err(("invalid_params", "flow id 格式不正确（只允许字母数字和 - _ .；global 仅支持 get/update）".to_string()));
    }
    Ok(())
}

/// 调 Node-RED 5 的 flow 级 REST API（POST/GET/PUT/DELETE /flow[/:id]）。
/// 返回 `(HTTP 状态码, 解析后的 JSON)`；204 无体时 JSON 为空对象。
fn nodered_flow_api(method: &str, id: Option<&str>, body: Option<Value>) -> Result<(u16, Value), (&'static str, String)> {
    let base = crate::nodered_url().ok_or(("nodered_error", "Node-RED 侧车没有运行".to_string()))?;
    let url = match id { Some(i) => format!("{base}flow/{i}"), None => format!("{base}flow") };
    tauri::async_runtime::block_on(async move {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()
            .map_err(|e| ("nodered_error", format!("创建 HTTP 客户端失败: {e}")))?;
        let req = match method {
            "GET" => client.get(&url),
            "POST" => client.post(&url),
            "PUT" => client.put(&url),
            "DELETE" => client.delete(&url),
            _ => return Err(("internal", format!("未知 HTTP 方法 {method}"))),
        };
        let req = match body { Some(v) => req.json(&v), None => req };
        let r = req.send().await
            .map_err(|e| ("nodered_error", format!("请求 Node-RED flow API 失败: {e}")))?;
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        if !status.is_success() {
            let code = if status.as_u16() == 404 { "nodered_not_found" } else { "nodered_error" };
            return Err((code, format!("Node-RED flow API 返回 {status}: {}", text.trim())));
        }
        let value: Value = if text.trim().is_empty() { json!({}) } else {
            serde_json::from_str::<Value>(&text).map_err(|e| ("nodered_error", format!("解析 Node-RED flow 响应失败: {e}")))?
        };
        Ok((status.as_u16(), value))
    })
}

/// 读分栏收发内容。通道名来自界面 state 的 `logChannels`（和 MCP 一样由前端统一命名）；
/// 日志本体来自共享的 LogHub。`sinceRx` / `sinceTx` 是两个方向各自的 seq 游标（互不相干）。
fn serial_read_via_loghub(
    app: &tauri::AppHandle,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main");
    let direction = args.get("direction").and_then(|v| v.as_str()).unwrap_or("both");
    if !matches!(direction, "rx" | "tx" | "both") {
        return Err(("invalid_params", "direction 只能是 rx / tx / both".to_string()));
    }
    let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 2000) as usize;
    let st = ui_call(app, "serial", json!({"action": "state", "pane": pane}), 5000)?;
    let chans = st.get("logChannels").cloned().unwrap_or_else(|| json!({}));
    let hub = crate::mcp::loghub::hub();
    let mut picked: Vec<Value> = Vec::new();
    let mut per = serde_json::Map::new();
    let mut total = 0usize;
    for dir in ["rx", "tx"] {
        if direction != "both" && direction != dir {
            continue;
        }
        let Some(name) = chans.get(dir).and_then(|v| v.as_str()) else {
            continue;
        };
        let since_arg = if dir == "rx" { "sinceRx" } else { "sinceTx" };
        let since = args.get(since_arg).and_then(|v| v.as_u64())
            .or_else(|| args.get("sinceSeq").and_then(|v| v.as_u64()));
        match hub.tail_fmt(name, since, lines, crate::mcp::loghub::LogFormat::Json) {
            Ok(v) => {
                if let Some(arr) = v.get("lines").and_then(|x| x.as_array()) {
                    total += arr.len();
                    picked.extend(arr.iter().cloned());
                }
                per.insert(dir.to_string(), json!({
                    "channel": name,
                    "returned": v.get("returned"),
                    "dropped": v.get("dropped"),
                    "mayBeIncomplete": v.get("mayBeIncomplete"),
                    "missed": v.get("missed"),
                    "truncated": v.get("truncated"),
                    "nextSinceSeq": v.get("nextSinceSeq"),
                }));
            }
            Err(_) => {
                per.insert(dir.to_string(), json!({
                    "channel": name,
                    "returned": 0,
                    "nextSinceSeq": since.unwrap_or(0),
                }));
            }
        }
    }
    picked.sort_by_key(|l| l.get("t").and_then(|v| v.as_i64()).unwrap_or(0));
    let truncated = total > lines;
    let before_trim = if truncated { picked.clone() } else { Vec::new() };
    if truncated {
        picked.drain(0..total - lines);
        // 合并两个方向后再截断时，不能把每通道的 nextSinceSeq 停在“尾里最后一条”上：
        // 那会让一部分被合并截掉的 RX/TX 行永久跳过。对有行被截掉的通道，把游标退到
        // 第一条被截掉的行之前，调用方可以按方向/更大的 lines 重新取回，不静默丢证据。
        fix_merged_read_cursors(&before_trim, &picked, &mut per, total - lines);
    }
    Ok(json!({
        "pane": st.get("pane").cloned().unwrap_or_else(|| json!(pane)),
        "direction": direction,
        "count": picked.len(),
        "truncated": truncated,
        "items": picked,
        "channels": Value::Object(per),
    }))
}

fn fix_merged_read_cursors(
    before_trim: &[Value], kept: &[Value], per: &mut serde_json::Map<String, Value>, dropped: usize,
) {
    for dir in ["rx", "tx"] {
        let first_dropped = before_trim.iter().take(dropped)
            .find(|l| l.get("dir").and_then(|v| v.as_str()) == Some(dir))
            .and_then(|l| l.get("seq").and_then(|v| v.as_u64()));
        let last_kept = kept.iter().rev()
            .find(|l| l.get("dir").and_then(|v| v.as_str()) == Some(dir))
            .and_then(|l| l.get("seq").and_then(|v| v.as_u64()));
        if let Some(ch) = per.get_mut(dir).and_then(|v| v.as_object_mut()) {
            if let Some(fd) = first_dropped {
                ch.insert("nextSinceSeq".into(), json!(fd.saturating_sub(1)));
                ch.insert("truncatedByMerge".into(), json!(true));
            } else if let Some(lk) = last_kept {
                ch.insert("nextSinceSeq".into(), json!(lk));
            }
        }
    }
}

fn serial_send_via_ui(app: &tauri::AppHandle, args: &Value) -> Result<Value, (&'static str, String)> {
    let data = args.get("data").and_then(|v| v.as_str()).unwrap_or("");
    if data.is_empty() {
        return Err(("invalid_params", "data 不能为空".to_string()));
    }
    let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main");
    let hex = args.get("hex").and_then(|v| v.as_bool()).unwrap_or(false);
    ui_call(
        app,
        "serial",
        json!({"action": "setSendAs", "mode": if hex { "hex" } else { "text" }, "pane": pane}),
        5000,
    )?;
    if let Some(le) = args.get("lineEnding").and_then(|v| v.as_str()) {
        if !le.is_empty() {
            ui_call(
                app,
                "serial",
                json!({"action": "apply", "pane": pane, "items": [{"name": "lineEnding", "value": le}]}),
                5000,
            )?;
        }
    }
    ui_call(app, "serial", json!({"action": "send", "pane": pane, "data": data}), 5000)
}

/// 与 MCP 的 serial_open/close 一样走界面按钮 + 轮询 state；不碰 MCP 的只读/会话层。
fn serial_set_connected_via_ui(
    app: &tauri::AppHandle,
    args: &Value,
    open: bool,
) -> Result<Value, (&'static str, String)> {
    let pane = args.get("pane").and_then(|v| v.as_str()).unwrap_or("main");
    let state = ui_call(app, "serial", json!({"action": "state", "pane": pane}), 5000)?;
    let current = state.get("isConnected").and_then(|v| v.as_bool()).unwrap_or(false);
    if current == open {
        if open {
            // 已连接时不能静默忽略新的 --port/--baud：那会让调用方以为已经切换成功。
            if let Some(req_port) = args.get("port").and_then(|v| v.as_str()) {
                let cur = state.get("port").and_then(|v| v.as_str()).unwrap_or("");
                if !cur.is_empty() && cur != req_port {
                    return Err(("invalid_params", format!("分栏 {pane} 已连接 {cur}；要切换端口请先 serial close（请求 {req_port} 未生效）")));
                }
            }
            if let Some(req_baud) = args.get("baud").and_then(|v| v.as_u64()) {
                let cur = state.get("baud").and_then(|v| v.as_u64()).unwrap_or(0);
                if cur != 0 && cur != req_baud {
                    return Err(("invalid_params", format!("分栏 {pane} 已连接波特率 {cur}；要改波特率请先 serial close（请求 {req_baud} 未生效）")));
                }
            }
        }
        return Ok(json!({"pane": pane, "connected": open, "changed": false}));
    }
    if open {
        let mut items: Vec<Value> = Vec::new();
        if let Some(p) = args.get("port") { items.push(json!({"name": "port", "value": p})); }
        if let Some(b) = args.get("baud") { items.push(json!({"name": "baud", "value": b})); }
        if !items.is_empty() {
            ui_call(app, "serial", json!({"action": "apply", "pane": pane, "items": items}), 5000)?;
        }
    }
    // 串口的开始/停止按钮同名（start），由当前状态决定语义。
    ui_call(app, "serial", json!({"action": "click", "pane": pane, "name": "start"}), 5000)?;
    let wait_ms = if open { 6000 } else { 4000 };
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let st = ui_call(app, "serial", json!({"action": "state", "pane": pane}), 5000)?;
        let now = st.get("isConnected").and_then(|v| v.as_bool()).unwrap_or(false);
        if now == open {
            return Ok(json!({"pane": pane, "connected": now, "changed": true}));
        }
        if Instant::now() >= deadline { break; }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err((
        "timeout",
        format!("{} 秒内未能{}监控（pane={pane}）", wait_ms / 1000, if open { "连接" } else { "断开" }),
    ))
}

#[cfg(test)]
mod merged_read_cursor_tests {
    use super::*;

    fn line(dir: &str, seq: u64, t: i64) -> Value {
        json!({"dir": dir, "seq": seq, "t": t, "text": format!("{dir}{seq}")})
    }

    #[test]
    fn truncated_direction_rewinds_to_before_first_dropped_line() {
        let all = vec![line("rx", 1, 10), line("tx", 1, 20), line("rx", 2, 30), line("tx", 2, 40)];
        let mut per = serde_json::Map::new();
        per.insert("rx".into(), json!({"nextSinceSeq": 2}));
        per.insert("tx".into(), json!({"nextSinceSeq": 2}));
        let kept = all[2..].to_vec();
        fix_merged_read_cursors(&all, &kept, &mut per, 2);
        assert_eq!(per["rx"]["nextSinceSeq"], json!(0));
        assert_eq!(per["tx"]["nextSinceSeq"], json!(0));
        assert_eq!(per["rx"]["truncatedByMerge"], json!(true));
        assert_eq!(per["tx"]["truncatedByMerge"], json!(true));
    }

    #[test]
    fn only_dropped_direction_rewinds_other_keeps_its_last_seq() {
        let all = vec![line("tx", 1, 10), line("rx", 1, 20)];
        let kept = vec![line("rx", 1, 20)];
        let mut per = serde_json::Map::new();
        per.insert("rx".into(), json!({"nextSinceSeq": 1}));
        per.insert("tx".into(), json!({"nextSinceSeq": 1}));
        fix_merged_read_cursors(&all, &kept, &mut per, 1);
        assert_eq!(per["tx"]["nextSinceSeq"], json!(0));
        assert_eq!(per["tx"]["truncatedByMerge"], json!(true));
        assert_eq!(per["rx"]["nextSinceSeq"], json!(1));
        assert!(per["rx"].get("truncatedByMerge").is_none());
    }

    #[test]
    fn cli_integration_prompt_is_ready_for_copy() {
        let p = cli_integration_prompt();
        assert!(p.contains("seahi.exe"), "提示词应给出可执行文件路径");
        assert!(p.contains("不依赖 MCP"));
        assert!(p.contains("seahi instance list"));
        assert!(p.contains("--json"));
        assert!(p.contains("nodered open"));
    }
}
