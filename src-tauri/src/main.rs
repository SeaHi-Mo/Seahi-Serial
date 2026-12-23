#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use regex::Regex;
use serialport::{ClearBuffer, DataBits, Parity, SerialPort, StopBits};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::sync::{Mutex, RwLock};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;
use tauri::{Emitter, Manager};
use serde_json::json;

/// MCP 服务器（进程内、只用 SSE）。设计见 doc/MCP_DESIGN.md；
/// 放在独立目录而不是继续堆进本文件：本文件已经 7000+ 行。
mod mcp;
mod cli_control;

use std::sync::atomic::{AtomicI64, Ordering};

/// 调试日志单文件上限：超过即轮转到 `.1`（旧的 `.1` 会被覆盖）
const DEBUG_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// 调试日志开关（`SEAHI_DEBUG_LOG=0/false/off` 时整体关闭），只读一次环境变量
static DEBUG_LOG_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
/// 当前文件已写字节数；-1 表示未知（下次写入前先 stat 一次，避免每次都做系统调用）
static DEBUG_LOG_BYTES: AtomicI64 = AtomicI64::new(-1);
/// 串行化"检查-轮转-写"，避免并发轮转互相踩（本来就有文件 I/O，加锁开销可忽略）
static DEBUG_LOG_LOCK: Mutex<()> = Mutex::new(());

fn debug_log_enabled() -> bool {
    *DEBUG_LOG_ENABLED.get_or_init(|| {
        !matches!(
            std::env::var("SEAHI_DEBUG_LOG").ok().as_deref(),
            Some("0") | Some("false") | Some("off") | Some("OFF")
        )
    })
}

/// 是否需要轮转（纯函数，便于单测）。
/// `current_size > 0` 这一条是为了避免对空文件/不存在的文件做无意义的 rename。
fn debug_log_needs_rotate(current_size: u64, line_len: u64, max_bytes: u64) -> bool {
    current_size > 0 && current_size + line_len > max_bytes
}

/// 轮转：先删掉旧的 `.1`，再把当前文件改名为 `.1`
fn debug_log_rotate(path: &std::path::Path) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "seahi-serial-debug.log".to_string());
    let backup = path.with_file_name(format!("{}.1", name));
    let _ = std::fs::remove_file(&backup); // 不存在则忽略
    std::fs::rename(path, &backup)
}

fn dbg_log(msg: &str) {
    // 旁路进 MCP 日志中心：**与文件开关无关**（用户可能关掉文件日志但仍要在 MCP 里看）。
    // 关闭时只是一次原子读；拿不到通道锁就丢一条并计数，绝不阻塞调用方（可能是串口读线程）。
    crate::mcp::loghub::hub().push(
        "app",
        crate::mcp::loghub::LEVEL_INFO,
        crate::mcp::loghub::DIR_NONE,
        msg,
        0,
    );
    if !debug_log_enabled() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let line = format!("[{}ms] {}\n", now, msg);
    let path = std::env::temp_dir().join("seahi-serial-debug.log");
    let _guard = DEBUG_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 已写字节数：未知时先用文件真实大小初始化
    let cur = match DEBUG_LOG_BYTES.load(Ordering::Relaxed) {
        n if n >= 0 => n as u64,
        _ => {
            let n = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            DEBUG_LOG_BYTES.store(n as i64, Ordering::Relaxed);
            n
        }
    };
    let base = if debug_log_needs_rotate(cur, line.len() as u64, DEBUG_LOG_MAX_BYTES) {
        let _ = debug_log_rotate(&path);
        0
    } else {
        cur
    };
    let ok = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(line.as_bytes()))
        .is_ok();
    // 写失败则置为未知，下次重新 stat（文件可能被外部删除/占用）
    DEBUG_LOG_BYTES.store(
        if ok { (base + line.len() as u64) as i64 } else { -1 },
        Ordering::Relaxed,
    );
}

/// 全局错误上报通道（单线程消费，避免每次 spawn 新线程）
static ERROR_SENDER: std::sync::OnceLock<std::sync::mpsc::Sender<(String, String)>> = std::sync::OnceLock::new();

/// 错误上报服务地址的**编译期默认值**：CI 用 `SEAHI_ERROR_SERVER_URL` 注入，没有就用内置地址。
/// 这是公开的写入端点（不是密钥）；运行时 `ERROR_SERVER_URL` 优先于它（自建服务/本机调试）。
const DEFAULT_ERROR_SERVER_URL: &str = match option_env!("SEAHI_ERROR_SERVER_URL") {
    Some(v) => v,
    None => "https://seahi-error-server.seahi-mo.workers.dev",
};

/// 上报接口的鉴权 Key：**编译期**从 `SEAHI_ERROR_API_KEY` 注入（CI secret）。
/// 源码里不写它 —— 仓库是公开的；运行时 `ERROR_API_KEY` 优先（本机自测）。
const DEFAULT_ERROR_API_KEY: &str = match option_env!("SEAHI_ERROR_API_KEY") {
    Some(v) => v,
    None => "",
};

/// 客户端去重窗口（秒）。服务端已按 `error+stack` 分组，但串口收发这类高频路径一分钟能打出
/// 几十条，会撞服务端「每 IP 60 次/分钟」的限速（429）把别的错误挤掉。
/// 与 `mcp/report.rs` 的 `DEDUP_WINDOW_SECS` 同口径（5 分钟）。
const REPORT_DEDUP_WINDOW_SECS: u64 = 300;
/// 去重表上限；到顶整体清空 —— 上报路径不能吃内存，也不能阻塞调用方。
const REPORT_DEDUP_MAX_ENTRIES: usize = 256;

/// 去重表：key = hash(context + 错误首行)，value = (上次放行时间, 被合并的条数)
static REPORT_DEDUP: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<u64, (std::time::Instant, u32)>>,
> = std::sync::OnceLock::new();

/// 显式关闭开关：`SEAHI_ERROR_REPORT=0/false/off`（给不想要联网上报的用户）。
fn error_report_enabled() -> bool {
    !matches!(
        std::env::var("SEAHI_ERROR_REPORT").ok().as_deref(),
        Some("0") | Some("false") | Some("off") | Some("OFF")
    )
}

/// 解析上报目标；`None` = 不上报。
///
/// 优先级：运行时 `ERROR_SERVER_URL` > 编译期默认值。
/// ⚠️ **Debug 构建不带编译期默认值**（开发时不能往生产库灌数据）：只有显式设了运行时
/// `ERROR_SERVER_URL` 才上报 —— 与此前既有行为一致。
fn error_report_target() -> Option<(String, String)> {
    if !error_report_enabled() {
        return None;
    }
    let runtime_url = std::env::var("ERROR_SERVER_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let url = match runtime_url {
        Some(u) => u,
        None if cfg!(debug_assertions) => return None,
        None => DEFAULT_ERROR_SERVER_URL.trim().to_string(),
    };
    if url.is_empty() {
        return None;
    }
    let key = std::env::var("ERROR_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ERROR_API_KEY.trim().to_string());
    Some((url, key))
}

/// 上报是否启用（给 `mcp_status.sinkConfigured` 用 —— 那里不能只盯环境变量，
/// 否则编译期烘进去的默认地址会被误判成"没配置"）。
pub(crate) fn error_report_active() -> bool {
    error_report_target().is_some()
}

/// 去重判定：同一 (context, 错误首行) 在窗口期内只放行一次。
fn report_dedup_allows(context: &str, error: &str) -> bool {
    let now = std::time::Instant::now();
    let key = report_dedup_key(context, error);
    let map = REPORT_DEDUP.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= REPORT_DEDUP_MAX_ENTRIES {
        map.clear();
    }
    match map.get_mut(&key) {
        Some((last, merged)) if now.duration_since(*last).as_secs() < REPORT_DEDUP_WINDOW_SECS => {
            *merged = merged.saturating_add(1);
            // 只记一次（同一错误在窗口里被合并 N 条时不再重复刷日志）
            if *merged == 1 {
                dbg_log(&format!(
                    "[report] 5 分钟内同类错误只上报一次，后续静默合并（{}）",
                    context
                ));
            }
            false
        }
        _ => {
            map.insert(key, (now, 0));
            true
        }
    }
}

/// 去重 key：只取 (context, 错误首行)，**不取堆栈** ——
/// 同一错误的堆栈里行号会随版本变化，带上堆栈等于让去重随版本失效。
fn report_dedup_key(context: &str, error: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    context.hash(&mut h);
    error.split('\n').next().unwrap_or("").hash(&mut h);
    h.finish()
}

/// 把「消息 + 堆栈」拆开：服务端有独立的 `stack` 字段，整段塞进 `error` 会先被 8K 截断
/// （最先丢的恰好是堆栈）。
fn split_error_stack(error: &str) -> (&str, &str) {
    match error.split_once('\n') {
        Some((head, rest)) => (head.trim_end(), rest.trim_start()),
        None => (error.trim(), ""),
    }
}

/// 最近一次检查更新得到的安装包信息缓存（download_url, sha256, size）。
/// 用于 download_update 校验，防止前端传入任意 URL / 任意大小值 → 任意代码下载。
static UPDATE_INFO_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(String, Option<String>, Option<u64>)>>> = std::sync::OnceLock::new();

/// 最近一次用户选择的日志保存目录（save_log 校验 path 必须等于它，防止任意路径写文件）
static LAST_LOG_DIR: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();

fn init_error_reporter() {
    let Some((server_url, api_key)) = error_report_target() else {
        dbg_log("[report] 未启用联网错误上报（未配置地址 / SEAHI_ERROR_REPORT 关闭 / Debug 构建未设 ERROR_SERVER_URL）");
        return;
    };
    dbg_log(&format!(
        "[report] 错误上报已启用：{}（鉴权 Key：{}）",
        server_url,
        if api_key.is_empty() {
            "缺失，服务端会 401"
        } else {
            "已配置"
        }
    ));
    let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
    std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .ok();
        let Some(client) = client else {
            return;
        };
        while let Ok((error, context)) = rx.recv() {
            if !report_dedup_allows(&context, &error) {
                continue;
            }
            let (message, stack) = split_error_stack(&error);
            let payload = serde_json::json!({
                "app_version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "error": message,
                "stack": stack,
                "context": context,
                "timestamp": chrono::Utc::now().to_rfc3339(),
            });
            let mut req = client.post(format!("{}/report", server_url.trim_end_matches('/'))).json(&payload);
            if !api_key.is_empty() {
                req = req.header("X-API-Key", &api_key);
            }
            // 网络失败 / 401 / 429 都只记本地日志：上报路径自己绝不能制造错误
            if req.send().map(|r| !r.status().is_success()).unwrap_or(true) {
                dbg_log(&format!("[report] 上报失败（{}）", context));
            }
        }
    });
    let _ = ERROR_SENDER.set(tx);
}

/// 上报错误到 Sentry（带上下文信息）
#[cfg(feature = "sentry")]
fn report_error_to_sentry(error: &str, context: &str) {
    sentry::with_scope(
        |scope| {
            scope.set_tag("component", "seahi-serial");
            scope.set_extra("context", context.into());
            scope.set_extra("app_version", env!("CARGO_PKG_VERSION").into());
            scope.set_extra("os", std::env::consts::OS.into());
        },
        || {
            sentry::capture_message(error, sentry::Level::Error);
        },
    );
}

/// 把错误投进上报线程的队列（是否真的联网上报，由 `init_error_reporter` 决定；
/// Debug 不往生产库灌数据的判断也已经在 `error_report_target` 里）。
fn report_to_self_hosted(error: &str, context: &str) {
    if let Some(tx) = ERROR_SENDER.get() {
        let _ = tx.send((error.to_string(), context.to_string()));
    }
}

#[cfg(test)]
mod error_report_tests {
    use super::*;

    #[test]
    fn split_error_stack_keeps_head_and_stack() {
        let (msg, stack) = split_error_stack("发送失败: e\n    at foo (main.rs:10)\n    at bar");
        assert_eq!(msg, "发送失败: e", "error 字段只留首行");
        assert!(stack.starts_with("at foo"), "堆栈进独立字段");
        // 单行错误：stack 为空串（不是不发这个字段）
        assert_eq!(split_error_stack("单行错误"), ("单行错误", ""));
        // 首行尾随空白要清掉（日志里常见 "xxx \n..."）
        let (m, _) = split_error_stack("末尾有空格 \n堆栈");
        assert_eq!(m, "末尾有空格");
    }

    #[test]
    fn dedup_key_ignores_stack_lines() {
        // 同一个错误首行、堆栈行号不同（版本升级后行号变了）→ 必须算同一条
        assert_eq!(
            report_dedup_key("send_data", "发送失败: x\nat a.rs:1"),
            report_dedup_key("send_data", "发送失败: x\nat a.rs:99"),
        );
        // 首行不同 → 不同 key
        assert_ne!(
            report_dedup_key("send_data", "发送失败: x"),
            report_dedup_key("send_data", "发送失败: y"),
        );
        // context 不同 → 不同 key（同一个错误文本出现在两条代码路径上要分开统计）
        assert_ne!(
            report_dedup_key("send_data", "同一句"),
            report_dedup_key("read_data", "同一句"),
        );
    }

    #[test]
    fn dedup_allows_first_then_merges_in_window() {
        // 用唯一 context，避免与其它用例共享全局去重表
        let ctx = "dedup_test_窗口内合并";
        assert!(report_dedup_allows(ctx, "错误 A"), "首次必须放行");
        assert!(!report_dedup_allows(ctx, "错误 A"), "窗口内同类错误应被合并");
        assert!(report_dedup_allows(ctx, "错误 B"), "换一条错误照常放行");
    }

    #[test]
    fn report_stays_off_without_target() {
        // 未设 ERROR_SERVER_URL 时：Debug 构建必须不上报（测试就是 Debug 构建）
        // 注意：不改环境变量 —— `error_report_target` 在 Debug 下只要 runtime env 为空就返回 None，
        // 这里只验证"没配就是 None"这一条，不依赖 DEFAULT_ERROR_SERVER_URL 的值。
        if std::env::var("ERROR_SERVER_URL").map(|s| s.trim().is_empty()).unwrap_or(true) {
            assert!(error_report_target().is_none(), "Debug 构建不得使用编译期默认地址");
        }
    }
}

/// 统一错误上报入口（根据配置选择上报方式）
fn report_error(error: &str, context: &str) {
    // 旁路进 MCP 日志中心（错误单独一个通道，便于 AI 只看错误）
    crate::mcp::loghub::hub().push(
        "error",
        crate::mcp::loghub::LEVEL_ERROR,
        crate::mcp::loghub::DIR_NONE,
        &format!("{}: {}", context, error),
        0,
    );
    // 始终写入本地日志
    dbg_log(&format!("[ERROR] {}: {}", context, error));
    
    // 上报到 Sentry（如果配置了 DSN 且启用了 sentry feature）
    #[cfg(feature = "sentry")]
    {
        if std::env::var("SENTRY_DSN").is_ok() {
            report_error_to_sentry(error, context);
        }
    }
    
    // 上报到自建服务（如果配置了服务器地址）
    report_to_self_hosted(error, context);
}

/// 捕获 panic 并上报
fn set_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "Box<dyn Any>".to_string()
        };
        
        let location = info.location().map(|l| {
            format!("{}:{}:{}", l.file(), l.line(), l.column())
        }).unwrap_or_default();
        
        let msg = format!("Panic in thread '{}': {} at {}", thread_name, payload, location);
        report_error(&msg, "panic_handler");
        
        // 调用原始 hook（输出到 stderr）
        default_hook(info);
    }));
}

#[cfg(windows)]
fn start_device_watcher(app: tauri::AppHandle) {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
        CM_NOTIFY_EVENT_DATA, CM_NOTIFY_ACTION,
    };

    unsafe extern "system" fn device_callback(
        _hnotify: *mut std::ffi::c_void,
        context: *const std::ffi::c_void,
        action: CM_NOTIFY_ACTION,
        _event_data: *const CM_NOTIFY_EVENT_DATA,
        _event_data_size: u32,
    ) -> u32 {
        if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
            || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
        {
            dbg_log(&format!("device_callback: action={}", action));
            let app = &*(context as *const tauri::AppHandle);
            let _ = app.emit("device-changed", ());
        }
        0
    }

    std::thread::spawn(move || unsafe {
        let guid_comport = winapi::shared::guiddef::GUID {
            Data1: 0x86E0D1E0,
            Data2: 0x8089,
            Data3: 0x11D0,
            Data4: [0x9C, 0xE4, 0x08, 0x00, 0x3E, 0x30, 0x1F, 0x73],
        };

        let mut filter: CM_NOTIFY_FILTER = std::mem::zeroed();
        filter.cbSize = std::mem::size_of::<CM_NOTIFY_FILTER>() as u32;
        filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
        std::ptr::write(&mut filter.u as *mut _ as *mut winapi::shared::guiddef::GUID, guid_comport);

        dbg_log(&format!("CM_NOTIFY_FILTER size={}", filter.cbSize));

        let mut notify_handle: *mut std::ffi::c_void = std::ptr::null_mut();
        let app_handle = Box::new(app);
        let context = Box::into_raw(app_handle) as *const std::ffi::c_void;

        let result = CM_Register_Notification(
            &filter,
            context,
            Some(device_callback),
            &mut notify_handle,
        );

        if result == 0 {
            dbg_log("CM_Register_Notification ok, waiting for events...");
        } else {
            dbg_log(&format!("CM_Register_Notification failed: {}", result));
        }

        while !DEVICE_WATCHER_STOP.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        dbg_log("device_watcher: stopped");

        // 先注销通知：注销后回调不会再被调用，此时才能安全回收 context。
        // （此前顺序相反：先 Box::from_raw 释放，再注销 —— 窗口内回调解引用已释放内存）
        if !notify_handle.is_null() {
            let _ = CM_Unregister_Notification(notify_handle);
        }
        // 回收 AppHandle Box，避免泄漏（此前用 Box::into_raw 换取回调内指针有效性）
        let _ = Box::from_raw(context as *mut tauri::AppHandle);
    });
}

/// 持久化 WSL shell：保持一个 WSL 进程存活，通过管道发送命令
/// 避免每次调用都 fork 新进程（WSL2 进程创建 ~300ms）
/// 用 Arc 持有：执行命令时克隆 Arc，超时/异常时可杀掉子进程，
/// 使被阻塞的读取线程因管道 EOF 退出，避免永久阻塞与线程泄漏。
struct WslShell {
    writer: std::sync::Mutex<std::io::BufWriter<std::process::ChildStdin>>,
    reader: std::sync::Arc<std::sync::Mutex<std::io::BufReader<std::process::ChildStdout>>>,
    child: std::sync::Arc<std::sync::Mutex<std::process::Child>>,
    /// 该 shell 绑定的 WSL 发行版（命中时校验，避免命令跑错发行版）
    distro: String,
}

static WSL_SHELL: Mutex<Option<std::sync::Arc<WslShell>>> = Mutex::new(None);
/// 标记 shell 需要重建（超时/进程退出后设置，get_wsl_shell 检查此标记）
static WSL_SHELL_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ===== node-red 侧车（应用内嵌的编辑器，不是自绘界面）=====
//
// 资源树由构建脚本准备、随安装包打进 `resources/node-red/`：
//     node.exe            Node 运行时（固定版本）
//     settings.js         离线固化配置（禁调色板安装 / 关遥测，见文件头注释）
//     package.json
//     node_modules/       node-red 运行时（纯 JS，无原生模块）
//
// 前端 `js/85-nodeflow.js` 调 `nodered_open` 拿地址，把 iframe 指过去。
// ⚠️ 这些都是**外部命令**：node.exe 是独立进程，崩溃不会带走主程序。
static NODERED_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);
static NODERED_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
/// 启动串行化：应用启动时的预热线程与用户点图标的 `nodered_open` 可能同时到达，
/// 没有这把锁就会起两个 node.exe（抢同一个用户目录，flows 互相覆盖）。
static NODERED_START_LOCK: Mutex<()> = Mutex::new(());

// ===== node-red ↔ 串口 桥（回环 TCP，换行分隔 JSON）=====
//
// 为什么需要它：串口由**本进程独占**（监视器、DTR/RTS、WSL 映射、BLE 都在用）。让 Node-RED 的节点
// 自己去 open COM 口会直接失败，或者把数据分走一半。所以节点不碰串口，只跟这里说话：
//
//   {"op":"hello","token":"<随机>"}                     握手（令牌由启动时的环境变量给）
//   {"op":"send","monitor":"main","hex":"41540d0a"}     往这个监视器的串口写字节
//   {"op":"read","monitor":"main"}                       取走自上次以来收到的数据（hex）
//
// 回流是 `{"ok":true,...}` / `{"ok":false,"error":"..."}`，一行一条。
// 走 TCP 而不是 HTTP：不用解析请求头，也不用和 MCP 服务器抢端口/开关状态。
static BRIDGE_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
static BRIDGE_TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// 每个监视器一份「已被桥取走」的接收队列。读线程往里复制一份，**不动前端那份**（各读各的）。
static BRIDGE_RX: std::sync::OnceLock<Mutex<HashMap<String, std::collections::VecDeque<u8>>>> =
    std::sync::OnceLock::new();
/// 单监视器的桥缓冲上限：Node-RED 侧的 `serial in` 是轮询的，卡住时不能把内存吃满
const BRIDGE_RX_CAP: usize = 64 * 1024;

fn bridge_rx_map() -> &'static Mutex<HashMap<String, std::collections::VecDeque<u8>>> {
    BRIDGE_RX.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bridge_push_rx(mid: &str, data: &[u8]) {
    let mut m = bridge_rx_map().lock().unwrap_or_else(|e| e.into_inner());
    let q = m.entry(mid.to_string()).or_default();
    q.extend(data.iter().copied());
    while q.len() > BRIDGE_RX_CAP {
        q.pop_front();
    }
}

fn bridge_take_rx(mid: &str) -> Vec<u8> {
    let mut m = bridge_rx_map().lock().unwrap_or_else(|e| e.into_inner());
    match m.get_mut(mid) {
        Some(q) => q.drain(..).collect(),
        None => Vec::new(),
    }
}

fn bridge_hex_encode(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

fn bridge_hex_decode(s: &str) -> Option<Vec<u8>> {
    let t: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if t.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(t.len() / 2);
    let mut i = 0;
    while i < t.len() {
        let hi = t[i].to_digit(16)? as u8;
        let lo = t[i + 1].to_digit(16)? as u8;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

/// 告诉前端"自动化刚发出去这段数据"（payload: `{monitor, hex}`）。
///
/// 只发事件、**不替前端决定显示**：显不显示取决于该分栏的「消息回显」开关
/// （`js/85-nodeflow.js` 的 `nfOnSent`），与手动发送同一条口径。
fn bridge_emit_sent(app: &tauri::AppHandle, mid: &str, data: &[u8]) {
    let _ = app.emit(
        "nodered-sent",
        serde_json::json!({ "monitor": mid, "hex": bridge_hex_encode(data) }),
    );
}

/// 把一段字节写到指定监视器的串口（与 `send_data` 同一条路，锁也带超时）。
///
/// 两类分栏都要认（2026-11）：串口分栏在本进程的 readers 表里，WSL 分栏的会话在
/// `WslSerialState` 里（读在 Python 侧，写走同一条 bridge 管道）。
fn bridge_write(app: &tauri::AppHandle, mid: &str, data: &[u8]) -> Result<usize, String> {
    use tauri::Manager;
    let port_arc = {
        let state = app.state::<PortState>();
        let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
        map.get(mid).map(|reader| reader.port.clone())
    };
    if let Some(port_arc) = port_arc {
        let mut port = lock_port_with_timeout(&port_arc, 500)?;
        port.write_all(data).map_err(|e| format!("写入失败: {e}"))?;
        port.flush().ok();
        /* 让串口监视窗口也能看见自动化发出去的数据（用户 2026-11 要求）。
           这里只发事件：**显不显示由前端按该分栏的「消息回显」开关决定**。
           事件带 hex 而不是文本：二进制帧不会被解码歧义吞掉。 */
        bridge_emit_sent(app, mid, data);
        return Ok(data.len());
    }
    /* WSL 分栏：**写可以走桥**（`{"cmd":"write"}`），所以自动化在 WSL 分栏上同样能发数据；
       读是另一回事（那要靠 `read_wsl_serial` 把字节复制进桥队列，见那里的注释）。 */
    let wsl_session = {
        let st = app.state::<WslSerialState>();
        let map = st.sessions.lock().unwrap_or_else(|e| e.into_inner());
        map.get(mid).cloned()
    };
    if let Some(session) = wsl_session {
        let n = wsl_session_write(&session, mid, data)?;
        bridge_emit_sent(app, mid, data);
        return Ok(n);
    }
    // 文案要给节点侧留出加工空间：节点知道"这个端口叫什么、有没有别的口开着"，
    // 由它决定显示「COM17 没有打开」还是「没有可用的串口」（用户 2026-11）。
    Err("没有打开的串口".to_string())
}

/// 起桥服务器（只起一次），返回端口。令牌写进 `BRIDGE_TOKEN`，子进程用环境变量取。
fn bridge_start(app: tauri::AppHandle) -> u16 {
    let existing = BRIDGE_PORT.load(Ordering::SeqCst);
    if existing != 0 {
        return existing;
    }
    // 令牌：时间 + pid，够本地用了（本来就只监听回环，且只有我们自己拉起的进程知道端口）
    let token = format!(
        "{:x}{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        std::process::id()
    );
    let _ = BRIDGE_TOKEN.set(token.clone());

    let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(l) => l,
        Err(e) => {
            dbg_log(&format!("node-red 桥：绑定端口失败 {e}"));
            return 0;
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    BRIDGE_PORT.store(port, Ordering::SeqCst);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(s) = stream else { continue };
            let app = app.clone();
            let token = token.clone();
            std::thread::spawn(move || bridge_serve(s, app, token));
        }
    });
    port
}

/// 单个连接：先握手校验令牌，然后逐行处理请求
fn bridge_serve(stream: std::net::TcpStream, app: tauri::AppHandle, token: String) {
    use std::io::{BufRead, BufReader, Write};
    let mut out = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    let mut authed = false;

    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(out, "{}", serde_json::json!({"ok": false, "error": format!("JSON 解析失败: {e}")}));
                continue;
            }
        };
        let op = v.get("op").and_then(|x| x.as_str()).unwrap_or("");

        if op == "hello" {
            if v.get("token").and_then(|x| x.as_str()) == Some(token.as_str()) {
                authed = true;
                let _ = writeln!(out, "{}", serde_json::json!({"ok": true}));
            } else {
                let _ = writeln!(out, "{}", serde_json::json!({"ok": false, "error": "令牌不对"}));
                break;
            }
            continue;
        }
        if !authed {
            let _ = writeln!(out, "{}", serde_json::json!({"ok": false, "error": "未握手"}));
            break;
        }

        let mid = v.get("monitor").and_then(|x| x.as_str()).unwrap_or("main");
        let reply = match op {
            // ⚠️ 每个分支返回的回执都要带请求里的 id（下面统一由 bridge_attach_id 补），
            //    否则 node 侧按 id 匹配不上 —— 握手能成、所有调用却都超时。

            "send" => {
                let hex = v.get("hex").and_then(|x| x.as_str()).unwrap_or("");
                match bridge_hex_decode(hex) {
                    Some(bytes) => match bridge_write(&app, mid, &bytes) {
                        Ok(n) => serde_json::json!({"ok": true, "written": n}),
                        Err(e) => serde_json::json!({"ok": false, "error": e}),
                    },
                    None => serde_json::json!({"ok": false, "error": "hex 不是合法的十六进制串"}),
                }
            }
            "read" => {
                let bytes = bridge_take_rx(mid);
                serde_json::json!({"ok": true, "rx": bridge_hex_encode(&bytes)})
            }
            /* node-red 编辑器的「监视器」下拉：列当前**真的打开的**串口分栏。
               只列 Rust 侧有 reader 的（串口分栏 main / extra-N）—— WSL 分栏的读在 Python 侧，
               桥本来也写不进去，列出来只会让用户选到一个必然失败的 id。 */
            "monitors" => serde_json::json!({
                "ok": true,
                "monitors": bridge_list_monitors(&app),
            }),
            /* cmd list 节点的下拉：宿主里「快捷指令」列表的快照（前端推上来的那份）。
               为什么不由这里自己去读文件：快捷指令的文件路径只认用户在原生框里选过的
               （见 AGENTS「快速指令的外部文件」），而且面板里可能有未写回内存改动 ——
               唯一权威是前端那份，这里只做缓存中转。 */
            "quickcmds" => serde_json::json!({
                "ok": true,
                "cmds": quickcmds_store().lock().map(|g| g.clone()).unwrap_or_default(),
            }),
            _ => serde_json::json!({"ok": false, "error": format!("未知 op: {op}")}),
        };
        let reply = bridge_attach_id(reply, v.get("id"));
        if writeln!(out, "{reply}").is_err() {
            break;
        }
    }
}

/// 给桥回执补上请求里的 `id`。
///
/// node 侧（`resources/node-red/local-nodes/seahi-serial.js` 的 `bridgeCall`）按 `id` 匹配回执：
/// 没有 id 的行被当成不相干的输出**直接丢弃**，于是每个请求都等到超时（send 3s / read 2s）。
/// 2026-11 真机验证第一坑：握手本身是通的（hello 回执没有 id，node 侧专门认 `ok && !ready`），
/// 所以现象不是"连不上"，而是"连上了、串口也开着，但所有调用都超时"。
///
/// 请求没带 id（人工用 nc 探桥）时不凭空造字段。
fn bridge_attach_id(
    mut reply: serde_json::Value,
    req_id: Option<&serde_json::Value>,
) -> serde_json::Value {
    if let (Some(obj), Some(id)) = (reply.as_object_mut(), req_id) {
        obj.insert("id".to_string(), id.clone());
    }
    reply
}

/// 生成一行监视器信息。端口名与波特率来自 `PortReader` 的打开时缓存，
/// 不碰 `port` 锁 —— 读线程持有它阻塞在 `read()` 上，`try_lock` 会失败。
fn bridge_monitor_row(mid: &str, port_name: &str, baud_rate: u32) -> serde_json::Value {
    serde_json::json!({
        "id": mid,
        "port": port_name,
        "baud": if baud_rate == 0 { serde_json::Value::Null } else { serde_json::json!(baud_rate) },
    })
}

/// 列出宿主里当前打开的监视器（node-red 编辑器的「监视器」下拉用）。
///
/// 两类都要列（2026-11）：串口分栏 `main` / `extra-N`（Rust 侧 reader），
/// 以及 WSL 分栏 `wsl` / `wsl-xN`（会话在 `WslSerialState`）。
/// 早先只列前者、理由是"WSL 的读在 Python 侧，桥写不进去"——桥现在两头都通了
/// （写走 `{"cmd":"write"}`，读由 `read_wsl_serial` 复制进队列），再把 WSL 藏起来
/// 只会让用户在 WSL 分栏上打开画布后选不到那个端口。
fn bridge_list_monitors(app: &tauri::AppHandle) -> Vec<serde_json::Value> {
    use tauri::Manager;
    let mut rows: Vec<serde_json::Value> = {
        let state = app.state::<PortState>();
        let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .map(|(mid, reader)| bridge_monitor_row(mid, &reader.port_name, reader.baud_rate))
            .collect()
    };
    {
        let st = app.state::<WslSerialState>();
        let map = st.sessions.lock().unwrap_or_else(|e| e.into_inner());
        rows.extend(
            map.iter()
                .map(|(mid, s)| bridge_monitor_row(mid, &s.device_path, s.baud_rate)),
        );
    }
    rows.sort_by_key(|v| {
        bridge_monitor_sort_key(v.get("id").and_then(|x| x.as_str()).unwrap_or(""))
    });
    rows
}

/// 下拉顺序：主监视器 → 额外分栏（按数字，`extra-2` 在 `extra-10` 前面）
/// → WSL 分栏（同样按数字）→ 其它。
fn bridge_monitor_sort_key(id: &str) -> (u8, u32, String) {
    if id == "main" {
        return (0, 0, String::new());
    }
    if let Some(rest) = id.strip_prefix("extra-") {
        if let Ok(n) = rest.parse::<u32>() {
            return (1, n, String::new());
        }
    }
    if let Some(n) = wsl_monitor_index(id) {
        return (2, n, id.to_string());
    }
    (3, 0, id.to_string())
}

/// WSL 分栏 id → 序号（`wsl` = 0、`wsl-xN` = N）；不是 WSL 分栏时 `None`。
/// 与前端 `monitorHostId()` 认的是同一套 id（`wsl` / `wsl-xN`）。
fn wsl_monitor_index(id: &str) -> Option<u32> {
    if id == "wsl" {
        return Some(0);
    }
    id.strip_prefix("wsl-x")?.parse::<u32>().ok()
}

#[cfg(test)]
mod bridge_tests {
    use super::*;

    #[test]
    fn bridge_reply_echoes_request_id() {
        // node 侧按 id 匹配回执；漏了这个字段时握手照旧成功，但每个调用都超时
        // （2026-11 真机验证报的「桥请求超时：send」就是这个）。
        let req = serde_json::json!({"op":"send","id":7,"monitor":"main","hex":"41"});
        let reply = bridge_attach_id(serde_json::json!({"ok":true,"written":1}), req.get("id"));
        assert_eq!(reply["id"], 7, "回执必须原样带回请求 id");
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["written"], 1);

        // 失败回执同样要有 id，否则 node 侧只能等到超时，看不到真正的原因
        let err = bridge_attach_id(
            serde_json::json!({"ok":false,"error":"没有打开的串口"}),
            req.get("id"),
        );
        assert_eq!(err["id"], 7);
        assert_eq!(err["error"], "没有打开的串口");

        // 请求本来没带 id（人工探桥）时不要凭空造一个
        let no_id = bridge_attach_id(serde_json::json!({"ok":true}), None);
        assert!(no_id.get("id").is_none());
    }

    #[test]
    fn bridge_monitor_order_puts_main_first_then_numeric_extras() {
        // 字符串排序会把 extra-10 排在 extra-2 前面 —— 下拉框里那样很怪
        let mut ids = vec!["extra-10", "extra-2", "main", "zzz", "extra-1"];
        ids.sort_by_key(|id| bridge_monitor_sort_key(id));
        assert_eq!(ids, vec!["main", "extra-1", "extra-2", "extra-10", "zzz"]);
    }

    #[test]
    fn bridge_monitor_order_puts_wsl_after_numeric_extras() {
        // WSL 分栏现在也会进「监视器」下拉（2026-11），顺序固定在额外分栏之后、
        // 按序号排（wsl → wsl-x1 → wsl-x2 → wsl-x10）
        let mut ids = vec!["wsl-x10", "wsl", "extra-2", "main", "wsl-x2", "wsl-x1", "zzz"];
        ids.sort_by_key(|id| bridge_monitor_sort_key(id));
        assert_eq!(
            ids,
            vec!["main", "extra-2", "wsl", "wsl-x1", "wsl-x2", "wsl-x10", "zzz"]
        );
    }

    #[test]
    fn wsl_monitor_index_recognizes_only_wsl_panes() {
        // 别把 `wsl-x`（后面没数字）或 `wslx1` 认成分栏 —— 那会排出一个不存在的身份
        assert_eq!(wsl_monitor_index("wsl"), Some(0));
        assert_eq!(wsl_monitor_index("wsl-x3"), Some(3));
        assert_eq!(wsl_monitor_index("wsl-x"), None);
        assert_eq!(wsl_monitor_index("wslx1"), None);
        assert_eq!(wsl_monitor_index("main"), None);
        assert_eq!(wsl_monitor_index("extra-1"), None);
    }

    #[test]
    fn bridge_monitor_row_uses_cached_port_metadata() {
        // 回归：曾经在 bridge_list_monitors 里 try_lock(port)，读线程正卡在
        // 10ms 的 read() 上时拿不到锁，端口名变成空串，属性面板显示「未打开」。
        let row = bridge_monitor_row("main", "COM7", 115200);
        assert_eq!(row["id"], "main");
        assert_eq!(row["port"], "COM7");
        assert_eq!(row["baud"], 115200);

        // 0 表示当时拿不到波特率；回 null，别让前端显示 “0 bps”。
        let row = bridge_monitor_row("extra-1", "", 0);
        assert_eq!(row["port"], "");
        assert!(row["baud"].is_null());
    }
}

// ===== 「快捷指令」快照（给 node-red 的 cmd list 节点用）=====
//
// 权威数据在前端（面板里的列表，可能还有没写回文件的改动），Rust 只是**中转缓存**：
// 前端每次改完调 `nodered_set_quickcmds` 推一份，桥的 `quickcmds` op 把它交给侧车，
// 编辑器靠管理路由 `/seahi-serial/quickcmds` 取。
//
// ⚠️ 别在这里改成"自己去读 quick-cmds 文件"：快捷指令的文件路径**只认用户在原生框里
//    亲手选过的**（后端 quick-cmds-files.json 那张表），这里凭空开文件就把那条纪律破了。
static NODERED_QUICKCMDS: std::sync::OnceLock<Mutex<Vec<serde_json::Value>>> =
    std::sync::OnceLock::new();
/// 快照上限：条数与单条文本都要有闸（前端可被 MCP 批量改，别把桥和编辑器一起撑爆）
const QUICKCMD_SYNC_MAX_ITEMS: usize = 2000;
const QUICKCMD_SYNC_MAX_TEXT: usize = 512;

fn quickcmds_store() -> &'static Mutex<Vec<serde_json::Value>> {
    NODERED_QUICKCMDS.get_or_init(|| Mutex::new(Vec::new()))
}

/// 前端推送当前「快捷指令」列表的快照（只用于 node-red 的下拉与运行期解析）。
/// 入参形状：`[{ key, monitor, group, index, value, seq, hex }]`，多出来的字段一律丢掉。
#[tauri::command]
fn nodered_set_quickcmds(items: Vec<serde_json::Value>) -> Result<usize, String> {
    if items.len() > QUICKCMD_SYNC_MAX_ITEMS {
        return Err(format!("快捷指令太多（上限 {} 条），未同步给自动化引擎", QUICKCMD_SYNC_MAX_ITEMS));
    }
    let mut out: Vec<serde_json::Value> = Vec::with_capacity(items.len());
    for it in items {
        let s = |k: &str| it.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let value = s("value");
        if value.is_empty() {
            continue;                       // 空条目没有可发送的内容，不占下拉位置
        }
        if value.chars().count() > QUICKCMD_SYNC_MAX_TEXT {
            return Err(format!("第 {} 条指令超长（上限 {} 字符）", out.len() + 1, QUICKCMD_SYNC_MAX_TEXT));
        }
        out.push(serde_json::json!({
            "key": s("key"),
            "monitor": s("monitor"),
            "group": s("group"),
            "index": it.get("index").and_then(|v| v.as_u64()).unwrap_or(0),
            "value": value,
            "seq": it.get("seq").and_then(|v| v.as_u64()).unwrap_or(0),
            "hex": it.get("hex").and_then(|v| v.as_bool()).unwrap_or(false),
        }));
    }
    let n = out.len();
    *quickcmds_store().lock().unwrap_or_else(|e| e.into_inner()) = out;
    Ok(n)
}

fn nodered_alive(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(300)).is_ok()
}

/// 停掉侧车。退出应用与关闭画布都走这里 —— 留着它会一直占端口和 ~80MB 内存。
fn nodered_kill() {
    let mut g = NODERED_CHILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut c) = g.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    NODERED_PORT.store(0, Ordering::SeqCst);
}

#[tauri::command]
fn nodered_stop() -> bool {
    nodered_kill();
    true
}

/// 拉起 node-red 并等端口就绪，返回编辑器地址。
///
/// ⚠️ 必须是 `async` + `spawn_blocking`：同步命令里 sleep 会占住 Tauri 的执行线程，
///    表现就是"点了图标整个窗口卡住"（用户 2026-11 实测）。这里把阻塞等待丢进
///    spawn_blocking，UI 线程始终空着，遮罩上的"正在启动…"才动得起来。
#[tauri::command]
async fn nodered_open(app: tauri::AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || nodered_spawn_and_wait(app))
        .await
        .map_err(|e| format!("node-red 启动线程异常：{e}"))?
}

fn nodered_spawn_and_wait(app: tauri::AppHandle) -> Result<String, String> {
    // 串行化：预热线程与用户点图标可能同时进来，否则会起两个实例抢同一个用户目录
    let _guard = NODERED_START_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // 拿到锁之后再检查一次：可能在排队等锁期间已经被另一个线程拉起来了
    let running = NODERED_PORT.load(Ordering::SeqCst);
    if nodered_alive(running) {
        return Ok(format!("http://127.0.0.1:{running}/"));
    }
    nodered_kill();

    let mut dir = nodered_plain_path(
        app.path()
            .resolve("resources/node-red", tauri::path::BaseDirectory::Resource)
            .map_err(|e| format!("定位 node-red 资源目录失败：{e}"))?,
    );

    // 开发态（`npm run dev`）：**优先用仓库里的 resources**，而不是 target\debug\resources。
    // 原因：Tauri 只在构建时把 resources 拷过去，**删掉的文件不会从 target 里消失** ——
    // 于是"源码里删了、运行时还在"（2026-11 实测：at-suite 删了，dev 里仍然出现）。
    // 指向仓库目录后，dev 始终看到当前代码的真实状态；打包走的是 installer / bundle.resources，不受影响。
    #[cfg(debug_assertions)]
    {
        let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("node-red");
        if dev.join("node.exe").exists() {
            dir = dev;
        }
    }

    let exe = dir.join("node.exe");
    let red = dir.join("node_modules").join("node-red").join("red.js");
    if !exe.exists() {
        return Err(format!(
            "缺少 node.exe：找过 {}。\n开发环境先跑 `npm run prep:nodered`，再重启 dev；\n打包时确认 installer / bundle.resources 把 resources/node-red 一起带上了。",
            dir.display()
        ));
    }
    if !red.exists() {
        return Err(format!(
            "缺少 node-red 运行时（{}）。先跑 `npm run prep:nodered` 装依赖。",
            red.display()
        ));
    }

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("找不到空闲端口：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读端口失败：{e}"))?
        .port();
    drop(listener);

    let userdir = nodered_plain_path(
        app.path()
            .app_data_dir()
            .map_err(|e| format!("拿不到用户数据目录：{e}"))?
            .join("node-red"),
    );
    std::fs::create_dir_all(&userdir)
        .map_err(|e| format!("创建 {} 失败：{e}", userdir.display()))?;

    // 自带节点（local-nodes/*）投递到 <userDir>/nodes/（见函数注释：nodesDir 不管用）
    nodered_install_local_nodes(&dir, &userdir);

    // 日志重定向到文件而不是 null：node-red 起不来时唯一的证据就是它的 stderr。
    // 文件放在用户目录下（可写、可让用户自己打开），路径会随错误信息一起返回。
    let log_path = userdir.join("node-red.log");
    let log_out = std::fs::File::create(&log_path)
        .map_err(|e| format!("创建日志文件 {} 失败：{e}", log_path.display()))?;
    let log_err = log_out
        .try_clone()
        .map_err(|e| format!("复制日志句柄失败：{e}"))?;

    // 桥：node-red 的节点通过它与本进程的串口说话（回环 TCP + 一次性令牌）。
    // 端口/令牌通过环境变量交给子进程 —— 不写进命令行（命令行在进程列表里可见）。
    let bridge_port = bridge_start(app.clone());

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(&red)
        .arg("-u")
        .arg(&userdir)
        .arg("-s")
        .arg(dir.join("settings.js"))
        .arg("--port")
        .arg(port.to_string())
        .current_dir(&dir)
        .env("SEAHI_BRIDGE_PORT", bridge_port.to_string())
        .env(
            "SEAHI_BRIDGE_TOKEN",
            BRIDGE_TOKEN.get().map(|s| s.as_str()).unwrap_or(""),
        )
        .stdout(std::process::Stdio::from(log_out))
        .stderr(std::process::Stdio::from(log_err));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| format!("启动 node-red 失败：{e}"))?;

    // 冷启动 2–5 秒（首次还要解包 flows 文件）。等待期间同时盯着子进程：
    // 它要是立刻退出（多半是 node.exe 与 node_modules 版本不匹配、settings.js 语法错），
    // 就马上把退出码报上去，而不是干等满 25 秒才说"没起来"。
    let t0 = std::time::Instant::now();
    while t0.elapsed() < std::time::Duration::from_secs(25) {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 进程刚退出时它的输出可能还没落到磁盘，等一下再读，否则拿到空日志
                std::thread::sleep(std::time::Duration::from_millis(250));
                let tail = nodered_log_tail(&log_path);
                return Err(format!(
                    "node-red 启动后立即退出（{status}）。\n日志：{}\n—— 末几行 ——\n{}",
                    log_path.display(),
                    tail
                ));
            }
            _ => {}
        }
        if nodered_alive(port) {
            *NODERED_CHILD.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
            NODERED_PORT.store(port, Ordering::SeqCst);
            return Ok(format!("http://127.0.0.1:{port}/"));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let _ = child.kill();
    let _ = child.wait();
    Err(format!(
        "node-red 25 秒内没起来（端口未就绪）。\n日志：{}\n—— 末几行 ——\n{}",
        log_path.display(),
        nodered_log_tail(&log_path)
    ))
}

// ===== Node-RED 编辑器窗口（2026-11：从"分栏内嵌画布"改成独立窗口）=====
//
// 为什么是独立窗口：Node-RED 是**全局**的工作台（一套流程服务所有分栏），把它塞进某个
// 分栏的正文区等于"编辑器跟着分栏走"——切个分栏就得重新找它，而且只能吃掉监视窗口那一块。
// 用户 2026-11 的原话："node red 属于一个全局的界面，不可能跟着分栏一次存在"，同时还要
// "编辑流程的同时还能查看窗口数据情况" —— 两个窗口并排/分屏正好满足，且能让它占满第二块屏。
//
// 三条纪律：
//   ① **直接加载 `http://127.0.0.1:<port>/`**，不再套 iframe（少一层，剪贴板/快捷键/DevTools 都正常）；
//   ② **关窗不杀引擎**：窗口只是编辑器的一张皮，流程由侧车继续跑（杀引擎只有两个时机：退出应用、`nodered_stop`）；
//   ③ 几何单独存 `nodered-window.json`，**不要**和主窗口的 `window.json` 抢同一个文件。
const NODERED_WINDOW_LABEL: &str = "nodered";
const NODERED_WINDOW_MIN_W: f64 = 900.0;
const NODERED_WINDOW_MIN_H: f64 = 600.0;
const NODERED_WINDOW_DEF_W: u32 = 1440;
const NODERED_WINDOW_DEF_H: u32 = 920;

fn nodered_window_state_file() -> Option<std::path::PathBuf> {
    dirs_config_path().map(|d| d.join("nodered-window.json"))
}

fn load_nodered_window_state() -> Option<SavedWindowState> {
    let f = nodered_window_state_file()?;
    std::fs::read_to_string(f).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn save_nodered_window_state(s: &SavedWindowState) {
    if let Some(f) = nodered_window_state_file() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(f, json);
        }
    }
}

/// 第一次打开时的落点：优先**并排放在主窗口右侧**，放不下就叠在主窗口上偏右下。
/// 宽度/高度都要夹进当前屏幕（换到小屏笔记本上还原时，别把窗口摆到屏幕外面去）。
fn nodered_default_state(app: &tauri::AppHandle) -> SavedWindowState {
    use tauri::Manager;
    let mut st = SavedWindowState {
        x: 160,
        y: 80,
        width: NODERED_WINDOW_DEF_W,
        height: NODERED_WINDOW_DEF_H,
        maximized: false,
    };
    let screen = app.primary_monitor().ok().flatten().map(|m| m.size().clone());
    let main = app
        .get_webview_window("main")
        .and_then(|w| Some((w.outer_position().ok()?, w.inner_size().ok()?)));
    if let Some(mon) = screen {
        let sw = mon.width as i32;
        let sh = mon.height as i32;
        st.width = NODERED_WINDOW_DEF_W.min((sw.max(400) as u32).saturating_sub(80)).max(NODERED_WINDOW_MIN_W as u32);
        st.height = NODERED_WINDOW_DEF_H.min((sh.max(300) as u32).saturating_sub(120)).max(NODERED_WINDOW_MIN_H as u32);
        if let Some((pos, size)) = main {
            let right = pos.x + size.width as i32;
            st.x = if right + 40 + (st.width as i32) <= sw { right + 40 } else { pos.x + 60 };
            st.y = pos.y.max(0);
        } else {
            st.x = (sw - st.width as i32) / 2;
            st.y = (sh - st.height as i32) / 2;
        }
        st.x = st.x.max(0).min((sw - st.width as i32).max(0));
        st.y = st.y.max(0).min((sh - st.height as i32).max(0));
    }
    st
}

/// 关闭/退出时记下几何。最小化、隐藏等异常态**不写**（系统会给 -32000 这类哨兵坐标，
/// 写进去下次就把窗口摆到屏幕外 —— 与主窗口 `persist_window_geometry` 同一条纪律）。
fn nodered_persist_geometry(win: &tauri::WebviewWindow) {
    /* ⚠️ 嵌入态（子窗口）下 `outer_position()` 是**相对父窗口客户区**的坐标（比如 0,116），
       写进文件下次就会把编辑器开到左上角、尺寸也变成分栏正文区那么大（实测踩到：
       nodered-window.json 被写成 {"x":0,"y":116,"width":1198,"height":873}）。
       所以嵌入态**不写几何**，文件里保留最后一次"独立窗口"的位置与大小。 */
    if NODERED_DOCKED.load(Ordering::SeqCst) {
        return;
    }
    if win.is_minimized().unwrap_or(false) {
        return;
    }
    let mut state = load_nodered_window_state().unwrap_or_else(|| nodered_default_state(win.app_handle()));
    if win.is_maximized().unwrap_or(false) {
        state.maximized = true;
    } else {
        state.maximized = false;
        if let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) {
            state.x = pos.x;
            state.y = pos.y;
            state.width = size.width;
            state.height = size.height;
        }
    }
    dbg_log(&format!(
        "nodered_persist_geometry: 写入 {}x{} @{},{} (max={})",
        state.width, state.height, state.x, state.y, state.maximized
    ));
    save_nodered_window_state(&state);
}

/// 打开（或抬到前面）Node-RED 编辑器窗口。
///
/// 已经开着就只 `show + set_focus`：**绝不能开第二个编辑器** —— 两个编辑器同时改同一份
/// flows 会互相覆盖（`flows.json` 没有冲突检测，后部署的赢）。
/// 编辑器窗口当前是否"贴"在主窗口里（嵌入态）。窗口销毁时要复位。
static NODERED_DOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 嵌入时记住的编辑器 HWND：**一旦 SetParent 成子窗口，EnumWindows 就再也找不到它了**
/// （那只枚举顶层窗口），所以脱离时必须靠这个记住的句柄，不能重新枚举。
static NODERED_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 取一个窗口的真实 HWND（`isize`）。**不依赖 Tauri 的 `hwnd()`**：
///
/// 实测（Tauri 2.11 + WebView2，本项目的编辑器窗口）`WebviewWindow::hwnd()` 会返回
/// `the underlying handle is not available`，而窗口明明就在屏幕上 —— 它走的是
/// `dispatcher.window_handle()`（要回主线程问一次），拿不到就报这个错。
/// 所以这里直接 **EnumWindows 枚举本进程的顶层窗口 + 按标题匹配**：纯 Win32、任何线程都能用。
#[cfg(windows)]
fn nodered_hwnd_of(win: &tauri::WebviewWindow) -> Option<isize> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId};

    struct Ctx {
        pid: u32,
        want: Vec<u16>,
        exact: isize,
        fuzzy: isize,
    }
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let ctx = &mut *(l as *mut Ctx);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(h, &mut pid);
        /* ⚠️ **不能过滤不可见窗口**：编辑器窗口是 hidden 创建的（避免"先闪一下再贴进来"），
           而"找句柄"正是贴之前那一步 —— 过滤掉就永远拿不到 HWND
           （实测日志：nodered_hwnd_of 枚举不到窗口（标题=""））。 */
        if pid != ctx.pid {
            return 1;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            return 1;
        }
        let title = &buf[..n as usize];
        if title == ctx.want.as_slice() {
            ctx.exact = h as isize;
            return 0; // 找到精确的，停
        }
        // 兜底：标题里带 "Node-RED"（比如以后改了标题格式）
        if title.windows(8).any(|w| w == "Node-RED".encode_utf16().collect::<Vec<_>>().as_slice()) {
            ctx.fuzzy = h as isize;
        }
        1
    }

    let want = win.title().unwrap_or_default();
    let mut ctx = Ctx {
        pid: std::process::id(),
        want: want.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>()[..want.encode_utf16().count()].to_vec(),
        exact: 0,
        fuzzy: 0,
    };
    unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM) };
    if ctx.exact != 0 {
        return Some(ctx.exact);
    }
    if ctx.fuzzy != 0 {
        return Some(ctx.fuzzy);
    }
    dbg_log(&format!("nodered_hwnd_of: 枚举不到窗口（标题={want:?}，pid={}）", std::process::id()));
    None
}

/// 上一次贴进去用的矩形（物理像素 x,y,w,h）。前端每 250ms 报一次，
/// **矩形没变就不再 MoveWindow** —— 否则每秒四次重设位置，画面会闪、日志也会被刷满。
static NODERED_RECT: std::sync::Mutex<Option<(i32, i32, i32, i32)>> = std::sync::Mutex::new(None);
/// **正文区满矩形**（物理像素，x / y / w / 满高），每次贴窗时按前端报的矩形更新，**不套用户高度**。
/// 存在的理由：`NODERED_RECT` 记的是"当前窗口矩形"（贴完后会被写成缩过的高度），而"最多能长多高、
/// 底边在哪"必须用满矩形算 —— 否则上边沿拖动只能变矮、不能变高（2026-11-25 实测踩到）。
static NODERED_BODY: std::sync::Mutex<Option<(i32, i32, i32, i32)>> = std::sync::Mutex::new(None);
/// 最近一次"用户主动脱离"的毫秒时间戳：2 秒内的 `nodered_dock_sync` 一律忽略（防"拖出去又被吸回来"）。
static NODERED_UNDOCK_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 贴进主窗口时**摘掉**的窗口样式（`WS_THICKFRAME` 等），脱离时按原样加回来。
/// 为什么不用 `set_resizable`：tao 对 `SetParent` 之后的子窗口改 resizable **不生效**（实测
/// `WS_THICKFRAME` 还在，边缘照样能拖），只有直接改窗口样式才拦得住。
static NODERED_STYLE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 贴进去时的 DPI 缩放（×100）。拖上边沿时前端报的是 CSS px，宿主自己换算成物理像素直接 MoveWindow，
/// 少一次"前端→宿主→前端"的往返 —— 拖起来跟手，也不会因为反复重排而闪。
static NODERED_SCALE100: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(100);
/// 正文区满高（物理像素）。拖上边沿按它夹上限，不能按"当前高度"夹。
static NODERED_MAX_H: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 用户拖上边沿改出来的高度（**外框**物理像素，0 = 没改过/用满高）。停靠态靠原生缩放拖，
/// 松开后由同步按这个高度 + 正文区宽度重新落位（左右拖出来的宽度会被收回）。
static NODERED_USER_H: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 最近一次"用户正在拖嵌入窗口边缘"的时刻：250ms 内的同步不许动窗口（否则和拖动抢）。
static NODERED_EDGE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 上次贴完后**实测**的客户区高度。判断"用户拖过吗"要和它比 —— 拿请求的外框高度比会差一圈边框，
/// 结果每轮同步都当成"又拖了一下"，高度一路缩（实测 250ms 缩 9px）。
static NODERED_INNER_H: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 外框高度 − 客户区高度（边框厚度）。拖出来的是外框，`inner_size()` 给的是客户区，必须换算。
static NODERED_FRAME_H: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 松开后由同步按"这个高度 + 正文区宽度"重新落位（左右拖出来的宽度会被收回去）。
/// 结果每次同步都被当成"用户又拖了一下"，高度一路缩或一路涨（实测 2 秒内抖了 5 种几何）。
/// 两者差一圈；不换算的话每轮同步都会把高度改小 9px（实测 250ms 缩一次，一直缩）。
/// 主窗口最近一次被缩放的时刻。拖拽缩放的过程中**一律不贴窗**（只松手后贴一次）——
/// 否则主窗口宽度每变一点，分栏工具栏换行、`.mon-body` 顶边跳动，编辑器会被拽着上下弹（2026-11 用户报的"闪烁"）。
static NODERED_MAIN_RESIZE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 浮动窗口的移动代次：拖动会连续发 Moved，用"代次没变"判断"已经停手"。
static NODERED_MOVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 这次浮动期间，窗口是否**到过主窗口外面**。只有到过外面再拖回来才自动归位 ——
/// 否则"刚从程序里拖出来"那一刻中心还在程序里，会被立刻吸回去（实测就是这样）。
static NODERED_WAS_OUTSIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 上一次告诉前端的"悬停在主窗口上方"状态（变了才发事件，拖动时 Moved 是连续发的）。
static NODERED_HOVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 浮动窗口的中心是否落在主窗口里（拿不到句柄/位置时返回 `None`）。
#[cfg(windows)]
fn nodered_center_over_app(app: &tauri::AppHandle) -> Option<bool> {
    use tauri::Manager;
    let ed = app.get_webview_window(NODERED_WINDOW_LABEL)?;
    let main = app.get_webview_window("main")?;
    let pos = ed.outer_position().ok()?;
    let size = ed.inner_size().ok()?;
    let mpos = main.outer_position().ok()?;
    let msize = main.inner_size().ok()?;
    let cx = pos.x + size.width as i32 / 2;
    let cy = pos.y + size.height as i32 / 2;
    Some(
        cx >= mpos.x
            && cx <= mpos.x + msize.width as i32
            && cy >= mpos.y
            && cy <= mpos.y + msize.height as i32,
    )
}

/// 鼠标左键此刻是不是还按着（拖动窗口时判断"用户还没松手"）。
#[cfg(windows)]
fn nodered_left_button_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    const VK_LBUTTON: i32 = 0x01;
    unsafe { (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0 }
}

/// 拖动中的"可以停靠"蒙版：状态变化时通知主窗口，由前端在分栏正文区画出虚线提示框。
///
/// 用户 2026-11："脱离后，拖回程序时，主程序的位置应该有相应的蒙版提示可以停靠。而不是什么都不显示。"
#[cfg(windows)]
fn nodered_update_hover_hint(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let over = !NODERED_DOCKED.load(Ordering::SeqCst)
        && NODERED_WAS_OUTSIDE.load(Ordering::SeqCst)
        && nodered_center_over_app(app).unwrap_or(false);
    if NODERED_HOVER.swap(over, Ordering::SeqCst) != over {
        let _ = app.emit_to("main", "nodered-drag-hover", over);
    }
}

/// 收起蒙版（嵌入成功 / 脱离 / 关闭窗口时都要收）。
#[cfg(windows)]
fn nodered_clear_hover_hint(app: &tauri::AppHandle) {
    use tauri::Emitter;
    if NODERED_HOVER.swap(false, Ordering::SeqCst) {
        let _ = app.emit_to("main", "nodered-drag-hover", false);
    }
}


/// 浮动窗口被拖到主窗口上方（中心落在主窗口里）→ 请前端把分栏矩形报过来，重新贴进去。
///
/// 这就是"拖出 / 拖回"的另一半（用户 2026-11："脱离之后也要拖动回归程序"）。
/// 两条判据，缺一个都会误吸：
///   ① 用**中心点**而不是"有重叠"—— 重叠一点就吸附会把"摆在旁边对照着看"也吸进去；
///   ② 必须**先在主窗口外待过**（`NODERED_WAS_OUTSIDE`）—— 刚拖出来时中心还在主窗口里。
#[cfg(windows)]
fn nodered_request_dock_if_over_app(app: &tauri::AppHandle) {
    use tauri::{Emitter, Manager};
    let (Some(ed), Some(main)) = (
        app.get_webview_window(NODERED_WINDOW_LABEL),
        app.get_webview_window("main"),
    ) else {
        return;
    };
    let (Ok(pos), Ok(size)) = (ed.outer_position(), ed.inner_size()) else { return };
    let (Ok(mpos), Ok(msize)) = (main.outer_position(), main.inner_size()) else { return };
    let cx = pos.x + size.width as i32 / 2;
    let cy = pos.y + size.height as i32 / 2;
    let inside = cx >= mpos.x
        && cx <= mpos.x + msize.width as i32
        && cy >= mpos.y
        && cy <= mpos.y + msize.height as i32;
    if !inside {
        NODERED_WAS_OUTSIDE.store(true, Ordering::SeqCst);
        return;
    }
    if !NODERED_WAS_OUTSIDE.load(Ordering::SeqCst) {
        return; // 还没离开过主窗口：这是"刚拖出来"，别吸回去
    }
    NODERED_WAS_OUTSIDE.store(false, Ordering::SeqCst);
    dbg_log("nodered_dock: 浮动窗口被拖回主窗口范围，请求重新嵌入");
    let _ = app.emit_to("main", "nodered-dock-request", ());
}



/// 编辑器窗口现在是不是嵌入态（外壳页据此决定显示"整条标题栏"还是"细拖条"）。
#[tauri::command]
fn nodered_docked() -> bool {
    NODERED_DOCKED.load(Ordering::SeqCst)
}

/// 把编辑器窗口**贴进主窗口**（`rect = None` 则脱开成独立窗口）。
///
/// 为什么用 Win32 父子窗口，而不是把编辑器搬进主窗口的 DOM（iframe）：
/// 编辑器始终只有**一个 WebView** —— 一旦把它在页面/窗口之间搬动，浏览器必须重建它，
/// 编辑器整页重载，**还没部署的修改就丢了**（这正是 2026-11 用户报过的"删掉的流程又回来"
/// 那一族的根因）。而 `SetParent` 挂的是同一个 HWND：视觉上等于内嵌，拖出时只解除父子关系，
/// 编辑器**一帧都不重载**。
///
/// `rect` 是相对**主窗口客户区**的逻辑像素（前端量 `.mon-body` 得到）：
/// 嵌入时外壳页会把自己的标题栏收成一条细拖条，所以这块区域正好等于"监视器正文区"。
#[tauri::command]
fn nodered_dock(app: tauri::AppHandle, rect: Option<serde_json::Value>, force: Option<bool>, max_h: Option<f64>) -> Result<bool, String> {
    #[cfg(not(windows))]
    {
        let _ = (app, rect, force);
        return Err("嵌入/脱离只在 Windows 上支持".to_string());
    }
    #[cfg(windows)]
    {
        use tauri::Manager;
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MoveWindow, SetWindowPos, SetParent, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SWP_NOMOVE, SWP_NOSIZE, SWP_FRAMECHANGED};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, GWL_STYLE, WS_MAXIMIZEBOX, WS_THICKFRAME,
        };

        /* ⚠️ 尺寸调整由**前端按比例**算好再传进来（`NF_MANUAL` 记住的是"占正文区的比例"）：
           宿主这边**不再锁死像素尺寸** —— 锁像素会出两个问题：切分栏时弹回原位、
           主窗口缩小时子窗口留原尺寸被父窗口裁掉（2026-11 实测）。 */
        if force.unwrap_or(false) {
            /* 显式停靠（拖回 / 点停靠 / 图标打开）= 恢复铺满，清掉残留的"用户高度" */
            NODERED_USER_H.store(0, Ordering::SeqCst);
            NODERED_EDGE_AT.store(0, Ordering::SeqCst);
        }
        if rect.is_some() {
            if let Some(mh) = max_h {
                let sc = (NODERED_SCALE100.load(Ordering::SeqCst) as f64) / 100.0;
                let s = if sc > 0.0 { sc } else { 1.0 };
                let phys = (mh * s).round() as i32;
                if phys > 0 {
                    NODERED_MAX_H.store(phys, Ordering::SeqCst);
                }
            }
        }
        /* 主窗口正在被拖拽缩放（150ms 内有过 Resized）→ 这一拍先不贴。
           拖拽时宽度连续变，分栏工具栏在阈值处换行、正文区顶边跳，跟着贴就是"上下弹"（闪烁）。
           松手后前端 250ms 的同步会再报一次，那时才真正落位。 */
        if rect.is_some() && {
            let last = NODERED_MAIN_RESIZE_AT.load(Ordering::SeqCst);
            last != 0 && now_ms().saturating_sub(last) < 150
        } {
            return Ok(true);
        }
        let ed = app.get_webview_window(NODERED_WINDOW_LABEL).ok_or("编辑器窗口没打开")?;
        let main = app.get_webview_window("main").ok_or("主窗口不在")?;
        /* 嵌入态下编辑器是子窗口，EnumWindows 找不到 —— 所以优先用记住的句柄 */
        let cached = NODERED_HWND.load(Ordering::SeqCst);
        let ed_raw = if cached != 0 { Some(cached) } else { nodered_hwnd_of(&ed) };
        let ed_hwnd = ed_raw.ok_or("拿不到编辑器窗口句柄")? as HWND;
        let main_hwnd = nodered_hwnd_of(&main).ok_or("拿不到主窗口句柄")? as HWND;
        NODERED_HWND.store(ed_hwnd as isize, Ordering::SeqCst);

        match rect {
            Some(r) => {
                let scale = main.scale_factor().unwrap_or(1.0);
                NODERED_SCALE100.store((scale * 100.0).round() as i32, Ordering::SeqCst);
                let num = |k: &str| r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let (x, y) = ((num("x") * scale).round() as i32, (num("y") * scale).round() as i32);
                let (w, h) = ((num("width") * scale).round() as i32, (num("height") * scale).round() as i32);
                /* **正文区满矩形**单独存一份（物理像素、未套用户高度）：`nodered_resize_height`
                   要拿它算"底边在哪、最多能长多高"。别指望 `NODERED_RECT` —— 那个是"当前窗口矩形"
                   （贴完之后会被写成缩过的），拿它当基准会把上限算成"当前高度"，于是**只能拖矮、不能拖高**
                   （2026-11-25 用户报的"只能放下拖动，不能往上拖动"就是这个）。 */
                {
                    let mut body = NODERED_BODY.lock().unwrap_or_else(|e| e.into_inner());
                    *body = Some((x, y, w, h));
                }
                /* 用户拖过边缘：把他改出来的高度套回来（底边固定、x/宽度一律按正文区重算 ——
                   左右拖出来的宽度会被收回，这正是用户要的"左右不可拖动"）。 */
                let (mut y, mut h) = (y, h);
                let user_h = NODERED_USER_H.load(Ordering::SeqCst);
                if user_h > 0 {
                    let cap = {
                        let mx = NODERED_MAX_H.load(Ordering::SeqCst);
                        if mx > 120 { mx } else { h }
                    };
                    let hh = user_h.min(cap).max(120).min(h);
                    y = y + h - hh;
                    h = hh;
                }
                /* 用户正在拖边缘 → 这一拍不动，别和拖动抢。 */
                let edge_at = NODERED_EDGE_AT.load(Ordering::SeqCst);
                if edge_at != 0 && now_ms().saturating_sub(edge_at) < 250 {
                    return Ok(true);
                }
                /* 用户拖过边缘：把"他改出来的高度"套回来（底边固定、x/宽度一律按正文区重算 ——
                   左右拖出来的宽度会被收回去，这正是用户要的"左右不可拖动"）。 */
                if w < 200 || h < 150 {
                    return Err(format!("嵌入区域太小（{w}×{h}），先把分栏拉大一点再嵌入"));
                }
                /* 矩形没变就什么都不做：前端每 250ms 报一次，重复 MoveWindow 会让画面抖。 */
                let changed = {
                    let mut guard = NODERED_RECT.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard == Some((x, y, w, h)) && NODERED_DOCKED.load(Ordering::SeqCst) {
                        false
                    } else {
                        *guard = Some((x, y, w, h));
                        true
                    }
                };
                if !changed {
                    return Ok(true);
                }
                /* ⚠️ **`SetParent` / 改样式 / 改任务栏只做一次**（第一次贴进来的那一下）。
                   每帧都 `SetParent` 会让 WebView 整页重绘 —— 拖上边沿时整个窗口狂闪（用户 2026-11 实测）。
                   拖拽期间这个函数每帧都会被调，所以"一次性的活"必须和"每帧的 MoveWindow"分开。 */
                let was = NODERED_DOCKED.load(Ordering::SeqCst);
                if !was {
                    /* ⚠️ 先摘掉 wry 的「无边框缩放边框」覆盖层（`TAURI_DRAG_RESIZE_BORDERS`）。
                       那是一个盖在客户区上的子窗口，按 `SM_CXFRAME/SM_CYFRAME` 把窗口四边各
                       几px 判成缩放边框；它**吞掉顶部那一条**，页面里的热区根本收不到 mousedown
                       （2026-11-25 实测：去掉它之前，y = 窗口顶 + 3px 的拖动毫无反应）。
                       `set_resizable(false)` 是这条覆盖层唯一的关法（tauri-runtime-wry 里
                       `SetResizable(false) → detach_resize_handler`）—— 顺手也把 thickframe 摘了，
                       正好符合"停靠态左右/下边不许拖"。 */
                    let _ = ed.set_resizable(false);
                    unsafe {
                        SetParent(ed_hwnd, main_hwnd);
                    }
                    // 子窗口不占任务栏；嵌入时也不该抢焦点盖不住主窗口（父子关系已经管了层级）
                    let _ = ed.set_skip_taskbar(true);
                    /* 停靠态**左右/下边不许拖**（用户 2026-11："停靠时 node red 的编辑区左右不可拖动，始终和主程序窗口保持一致"）。
                       tao 的 `set_resizable` 对 `SetParent` 之后的子窗口不生效（实测样式没变），只能直接改窗口样式；
                       脱离时按记住的原样式加回去。
                       ⚠️ **高度不走这套**：上边沿改高度由 `nodered_resize_height` 用 MoveWindow 落位。
                       别为了"能拖上边沿"把 `WS_THICKFRAME` 留着 —— 那会让顶部 6px 变成 NC 边框，
                       页面里的热区就再也收不到 mousedown（2026-11 两版实测的教训）。 */
                    unsafe {
                        let st = GetWindowLongW(ed_hwnd, GWL_STYLE);
                        NODERED_STYLE.store(st, Ordering::SeqCst);
                        SetWindowLongW(ed_hwnd, GWL_STYLE, st & !(WS_THICKFRAME as i32) & !(WS_MAXIMIZEBOX as i32));
                        /* ⚠️ 改完样式**必须让 Windows 重算非客户区**（`SWP_FRAMECHANGED`）。
                           不重算的话窗口还留着"边"：实测窗口 1115×744 而客户区只有 1099×735
                           —— 左右各 8px、顶部 1px 是**死区**，页面从窗口顶往下 1px 才开始。
                           用户抓"最上面那条边"正好落在死区里 → 看起来就是"上边沿拖动失效"
                           （2026-11-25 用户报的"脱离再停靠回来就失效"，实测就是这个 1px 死区；
                           第一次停靠时还碰巧留着 WS_THICKFRAME，系统原生缩放把那一带接住了，
                           所以只有"再停靠"之后才暴露）。 */
                        SetWindowPos(
                            ed_hwnd, std::ptr::null_mut(), 0, 0, 0, 0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                        );
                    }
                }
                unsafe {
                    MoveWindow(ed_hwnd, x, y, w, h, 1);
                }
                if let Ok(sz) = ed.inner_size() {
                    NODERED_INNER_H.store(sz.height as i32, Ordering::SeqCst);
                    NODERED_FRAME_H.store(h - sz.height as i32, Ordering::SeqCst);
                }
                if !was {
                    NODERED_DOCKED.store(true, Ordering::SeqCst);
                    dbg_log(&format!("nodered_dock: 已嵌入 {w}×{h} @{x},{y}"));
                    /* 窗口创建时是隐藏的（避免"先闪一下再贴进来"）—— 贴到位了**才**显示。
                       ⚠️ 显示后再把客户区尺寸"重设一次"：WebView2 在隐藏创建时不会收到尺寸通知，
                       光 show() 会让页面停在 0×0 的白板（实测：重开后台一片空白）。
                       用 `inner_size` 原值重设，窗口不会变大。 */
                    let _ = ed.show();
                    /* 真·1px 抖动：同尺寸 set_size 会被 wry 当作 no-op 跳过，WebView 就永远收不到
                       "你该按新尺寸重排"的通知 —— 表现是窗口出来了但一片空白（实测）。 */
                    if let Ok(sz) = ed.inner_size() {
                        let _ = ed.set_size(tauri::PhysicalSize::new(sz.width.saturating_sub(1).max(200), sz.height));
                        let _ = ed.set_size(sz);
                    }
                    let _ = app.emit_to(NODERED_WINDOW_LABEL, "nodered-dock", true);
                }
                Ok(true)
            }
            None => {
                /* 先记下"拆下来时该待在屏幕哪儿"：子窗口的坐标是相对父窗口客户区的，
                   直接 SetParent(null) 会让它跑到屏幕左上角去。 */
                let outer = ed.outer_position().unwrap_or(tauri::PhysicalPosition::new(200, 200));
                let size = ed.inner_size().unwrap_or(tauri::PhysicalSize::new(1200, 800));
                unsafe {
                    SetParent(ed_hwnd, std::ptr::null_mut());
                    MoveWindow(ed_hwnd, outer.x, outer.y, size.width as i32, size.height as i32, 1);
                    // 恢复成普通顶层窗口：可见 + 不激活地重设一次尺寸，确保样式刷新
                    windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        ed_hwnd, std::ptr::null_mut(), outer.x, outer.y,
                        size.width as i32, size.height as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                let _ = ed.set_skip_taskbar(false);
                /* 脱离：把"停靠态关掉的"缩放覆盖层与样式都还回去（`set_resizable(true)` 会重新
                   attach 那条边框覆盖层，独立态的窗口才拖得动）。 */
                let _ = ed.set_resizable(true);
                /* 脱离：把"停靠态摘掉的"两个样式位**加回去**（不是整份样式覆盖！）。
                   整份覆盖会把 tao 给无边框窗口设的其它位写脏 —— 实测后果是系统标题栏冒出来
                   + WebView 变黑（用户 2026-11 截图报的"拖动脱离出现这个 bug"）。 */
                unsafe {
                    let cur = GetWindowLongW(ed_hwnd, GWL_STYLE);
                    SetWindowLongW(ed_hwnd, GWL_STYLE, cur | (WS_THICKFRAME as i32) | (WS_MAXIMIZEBOX as i32));
                    /* 让 Windows 重算非客户区（不然新样式要等下一次尺寸变化才生效） */
                    windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        ed_hwnd, std::ptr::null_mut::<core::ffi::c_void>(), 0, 0, 0, 0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
                NODERED_STYLE.store(0, Ordering::SeqCst);
                NODERED_DOCKED.store(false, Ordering::SeqCst);
                NODERED_USER_H.store(0, Ordering::SeqCst);
                NODERED_EDGE_AT.store(0, Ordering::SeqCst);
                NODERED_HWND.store(0, Ordering::SeqCst);
                *NODERED_RECT.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *NODERED_BODY.lock().unwrap_or_else(|e| e.into_inner()) = None;
                dbg_log("nodered_dock: 已脱离");
                NODERED_UNDOCK_AT.store(now_ms(), Ordering::SeqCst);
                nodered_clear_hover_hint(&app);
                NODERED_WAS_OUTSIDE.store(false, Ordering::SeqCst);
                let _ = ed.show();
                let _ = ed.set_focus();
                Ok(false)
            }
        }
    }
}

/// 停靠态：**拖上边沿**改编辑器高度（用户 2026-11："停靠时，支持上边沿上下拖动"）。
///
/// `height` 是前端量的 CSS px。落位口径：**底边固定**（往上拖 = 变高，露出下面的分栏数据）、
/// **宽度不变**（永远等于正文区宽 —— 用户要的"左右不可拖"）。
///
/// 为什么不在页面里直接改窗口、也不走原生 NC 缩放：
///   ① 嵌入态是 `SetParent` 之后的**子窗口**，原生缩放手柄在子窗口上抓不稳
///      （2026-11 两版实测都撤回）；后来又发现更直接的一层：wry 给无边框窗口盖了
///      `TAURI_DRAG_RESIZE_BORDERS` 子窗口来模拟缩放边框，它压在客户区顶部，页面热区收不到事件
///      —— 所以停靠时用 `set_resizable(false)` 把它拆掉（见 `nodered_dock`）；
///   ② 只要保留 `WS_THICKFRAME`，窗口顶部就是 **NC 边框**，鼠标在那一带的按下不会进页面；
///      所以"样式锁死 + 页面量位移"只能二选一，这里选后者：停靠态摘掉 `WS_THICKFRAME`
///      （左右/下边本来就不许拖），高度只由这条命令改；
///   ③ 脱离/停靠都只动"父子关系 + 样式 + 覆盖层"，热区与 `user_h` 状态在页面/命令这一层，
///      所以**拖出去再停靠回来仍然能拖**（2026-11-25 用户报的正是"再停靠回来就失效"）。
///
/// 和 `nodered_dock` 的分工：那条命令算 x/宽度/满高并负责 SetParent，这条只覆盖高度 ——
/// 写入 `NODERED_USER_H` 之后，250ms 的 `nodered_dock_sync` 会一直按这个高度落位
/// （截断在 120 与正文区满高之间），主窗口再缩放也不会把它拉回铺满。
#[tauri::command]
fn nodered_resize_height(app: tauri::AppHandle, height: f64) -> Result<bool, String> {
    #[cfg(not(windows))]
    {
        let _ = (app, height);
        return Err("停靠态缩放只在 Windows 上支持".to_string());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::MoveWindow;

        if !NODERED_DOCKED.load(Ordering::SeqCst) {
            return Ok(false);       // 浮动态有自己的系统边框，别抢
        }
        let raw = NODERED_HWND.load(Ordering::SeqCst);
        if raw == 0 {
            return Ok(false);
        }
        let hwnd = raw as HWND;
        /* 基准是**正文区满矩形**（不是当前窗口矩形）：缩过之后 NODERED_RECT 里只有当前高度，
           拿它算上限就会"只能拖矮"（见 NODERED_BODY 的注释）。 */
        let (x, y, w, full_h) = {
            let body = NODERED_BODY.lock().unwrap_or_else(|e| e.into_inner());
            let from_body = *body;
            drop(body);
            let cur = *NODERED_RECT.lock().unwrap_or_else(|e| e.into_inner());
            from_body.or(cur).ok_or_else(|| "还没有嵌入区域，先停靠一次".to_string())?
        };
        let sc = (NODERED_SCALE100.load(Ordering::SeqCst) as f64) / 100.0;
        let s = if sc > 0.0 { sc } else { 1.0 };
        /* `height` 是页面量的**客户区**高度（`window.innerHeight` 只知道这个），而 MoveWindow 要的是
           **窗口**高度 —— 中间差一圈边框/阴影（实测 9px）。不补这一截，每拖一次就矮 9px
           （往上拖 120 只长 111、往下拖 120 反而掉 129，用户会觉得"拖不准"）。 */
        let frame = NODERED_FRAME_H.load(Ordering::SeqCst).max(0);
        let min_h = (120.0 * s).round() as i32 + frame;  // 与前端 NR_EDGE_MIN 一致（客户区 120）
        let max_h = {
            let mx = NODERED_MAX_H.load(Ordering::SeqCst);
            if mx > 120 { mx.min(full_h) } else { full_h }
        };
        let mut phys = (height * s).round() as i32 + frame;
        phys = if max_h <= min_h {
            max_h.max(1)
        } else {
            phys.clamp(min_h, max_h)
        };
        let ny = y + full_h - phys;                     // 底边固定
        NODERED_USER_H.store(phys, Ordering::SeqCst);
        /* 250ms 的同步看到这个时刻就这一拍不动 —— 否则拖动被"贴回原位"抢掉，手感是抖的 */
        NODERED_EDGE_AT.store(now_ms(), Ordering::SeqCst);
        unsafe {
            MoveWindow(hwnd, x, ny, w, phys, 1);
        }
        /* 把"我们刚设成的样子"记成基准：Resized 事件是异步回来的，不更新就会被当成"用户又改了" */
        {
            let mut guard = NODERED_RECT.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some((x, ny, w, phys));
        }
        if let Some(ed) = {
            use tauri::Manager;
            app.get_webview_window(NODERED_WINDOW_LABEL)
        } {
            if let Ok(sz) = ed.inner_size() {
                NODERED_INNER_H.store(sz.height as i32, Ordering::SeqCst);
                NODERED_FRAME_H.store(phys - sz.height as i32, Ordering::SeqCst);
            }
        }
        Ok(true)
    }
}

/// 主窗口尺寸/位置/分栏布局变化时，把嵌入中的编辑器重新贴一次（前端只负责报矩形）。
#[tauri::command]
fn nodered_dock_sync(app: tauri::AppHandle, rect: serde_json::Value, max_h: Option<f64>) -> Result<bool, String> {
    /* 刚被用户拖出/点「脱离」的 2 秒内**忽略同步**：前端 250ms 一次，若一次 dock 请求正好在
       脱离那一刻在路上，回来就会把窗口又贴回去（用户看到"拖出去了又被吸回来"）。 */
    let now = now_ms();
    if NODERED_UNDOCK_AT.load(Ordering::SeqCst) + 2000 > now {
        return Ok(false);
    }
    if !NODERED_DOCKED.load(Ordering::SeqCst) {
        return Ok(false);       // 没嵌入就什么都不做（别把浮动窗口拽回主窗口）
    }
    nodered_dock(app, Some(rect), Some(false), max_h)?;
    Ok(true)
}

/// 毫秒时间戳（用于"刚脱离"的抑制窗口）。
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn nodered_undock_before_destroy(app: &tauri::AppHandle) {
    use tauri::Manager;
    if !NODERED_DOCKED.load(Ordering::SeqCst) {
        return;
    }
    /* 嵌入态下它是子窗口，EnumWindows 查不到 —— 只能用记住的句柄（退回枚举只是兜底） */
    let cached = NODERED_HWND.load(Ordering::SeqCst);
    let raw = if cached != 0 {
        Some(cached)
    } else {
        app.get_webview_window(NODERED_WINDOW_LABEL).and_then(|ed| nodered_hwnd_of(&ed))
    };
    if let Some(h) = raw {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetParent(h as _, std::ptr::null_mut());
        }
    }
    NODERED_DOCKED.store(false, Ordering::SeqCst);
    NODERED_HWND.store(0, Ordering::SeqCst);
}


/// 当前编辑器地址（只读、**不负责拉起侧车**）：给窗口里的外壳页填 iframe 用。
///
/// 为什么单独一条命令：端口是启动时随机分配的，写死在页面里不现实；而 `nodered_open` 会在
/// 没起来时**拉起侧车**（几秒阻塞）—— 外壳页只需要"现在到底有没有、地址是多少"，不该有副作用。
#[tauri::command]
fn nodered_url() -> Option<String> {
    let port = NODERED_PORT.load(Ordering::SeqCst);
    if port != 0 && nodered_alive(port) {
        Some(format!("http://127.0.0.1:{port}/"))
    } else {
        None
    }
}

#[tauri::command]
async fn nodered_open_window(app: tauri::AppHandle, rect: Option<serde_json::Value>, max_h: Option<f64>) -> Result<serde_json::Value, String> {
    use tauri::{Emitter, Manager};
    /* 这是个**开关**（用户 2026-11）：点开 → 按钮亮起；再点 → 隐藏窗口（不是关闭，
       编辑器与未部署的修改都留着）；再点 → 原样回来。
       返回 `{ state: "open"|"hidden", shouldDock: bool }`：
         · 刚创建 → shouldDock=true（默认形态就是贴进分栏）；
         · 已开着且**嵌着** → shouldDock=true（按当前分栏重贴一次）；
         · 已开着且**浮着** → shouldDock=false（用户拖出去的，只抬到前面，别拽回分栏）；
         · 刚被隐藏 → shouldDock=false（先别动，等下次显示时再贴）。 */
    if let Some(win) = app.get_webview_window(NODERED_WINDOW_LABEL) {
        let visible = win.is_visible().unwrap_or(true);
        if visible {
            let _ = win.hide();
            let _ = app.emit("nodered-state", "hidden");
            /* 隐藏的是不是嵌入态都要说清楚：嵌入态被隐藏时前端要停掉 250ms 的贴窗循环 */
            return Ok(serde_json::json!({ "state": "hidden", "shouldDock": false }));
        }
        let _ = win.unminimize();
        let _ = win.show();
        if !NODERED_DOCKED.load(Ordering::SeqCst) {
            nodered_ensure_on_screen(&win);
        }
        let _ = win.set_focus();
        let _ = app.emit("nodered-state", "open");
        return Ok(serde_json::json!({
            "state": "open",
            "shouldDock": NODERED_DOCKED.load(Ordering::SeqCst)
        }));
    }
    let a = app.clone();
    let url = tauri::async_runtime::spawn_blocking(move || nodered_spawn_and_wait(a))
        .await
        .map_err(|e| format!("node-red 启动线程异常：{e}"))??;
    nodered_show_window(&app, &url, rect.clone())?;
    /* 建完**立刻**贴进正文区（不等前端那第二跳）：窗口第一次绘制就已经是子窗口，
       不会有一帧"可见的顶层窗口"（用户 2026-11 报的重开闪窗）。 */
    if let Some(r) = rect {
        let _ = nodered_dock(app.clone(), Some(r), Some(true), max_h);
    }
    /* 兜底：窗口创建时是隐藏的，正常路径由前端 `nodered_dock` 贴好后 show()。
       但"当前页面没有监视器正文区 / 前端没来得及 dock"时它会一直藏着 —— 1.5 秒后仍没嵌进去
       就当独立窗口显示出来（宁可闪，也不能点了没反应）。 */
    {
        let a = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if NODERED_DOCKED.load(Ordering::SeqCst) {
                return;
            }
            use tauri::Manager;
            if let Some(win) = a.get_webview_window(NODERED_WINDOW_LABEL) {
                if !win.is_visible().unwrap_or(false) {
                    nodered_ensure_on_screen(&win);
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
        });
    }
    let _ = app.emit("nodered-state", "open");
    Ok(serde_json::json!({ "state": "open", "shouldDock": true }))
}


/// 编辑器窗口现在是什么状态：`open`（看得见）/ `hidden`（被开关收起）/ `closed`（还没开或已关掉）。
/// 顶栏那颗按钮用它校正自己的高亮 —— 用户可能从编辑器自己的「✕」关掉，界面得跟上。

#[tauri::command]
fn nodered_window_state(app: tauri::AppHandle) -> String {
    use tauri::Manager;
    match app.get_webview_window(NODERED_WINDOW_LABEL) {
        None => "closed".to_string(),
        Some(w) => {
            if w.is_visible().unwrap_or(true) {
                "open".to_string()
            } else {
                "hidden".to_string()
            }
        }
    }
}

/// 把浮动窗口拉回可见区域（换过屏幕 / 被缩到边角 / 落在已拔掉的显示器上时）。
///
/// 只在"完全看不见或基本看不见"时动手：用户刻意摆在屏幕边缘（露着一条边）不该被挪走。
#[cfg(windows)]
fn nodered_ensure_on_screen(win: &tauri::WebviewWindow) {
    let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) else { return };
    if rect_on_screen(win.app_handle(), pos.x, pos.y, size.width, size.height) {
        return;
    }
    let state = load_nodered_window_state().unwrap_or_else(|| nodered_default_state(win.app_handle()));
    let _ = win.set_position(tauri::PhysicalPosition::new(state.x, state.y));
    let _ = win.set_size(tauri::PhysicalSize::new(state.width.max(400), state.height.max(300)));
    dbg_log("nodered: 浮动窗口不在可见区域，已拉回上次记住的位置");
}

fn nodered_show_window(app: &tauri::AppHandle, url: &str, rect: Option<serde_json::Value>) -> Result<(), String> {
    /* 地址在这里只做一次校验（真正加载发生在窗口里：外壳页向 `nodered_url` 要地址）。
       为什么外壳页而不是直接加载 Node-RED 的地址 —— 直接加载就没有标题栏、窗口也拖不动
       （`decorations:false`）。外壳页给的是**和主窗口同一套**的自绘标题栏
       （36px / 同底色 / 同按钮 / 同 hover），两个窗口才不会像两套软件（用户 2026-11 报的）。
       ⚠️ url 仍然要在这里验一次：侧车起来但地址拼错时，用户看到的是"窗口里一行英文错误"
       而不是"编辑器打不开"，很难判断是谁的问题。 */
    let _ = url.parse::<tauri::Url>().map_err(|e| format!("编辑器地址不合法（{url}）：{e}"))?;
    /* 窗口**一出生就落在正文区的位置/尺寸**（用户 2026-11 报的"关闭后重新打开有另外的
       窗口闪一下"：之前按保存的几何居中创建，用户先看到一个大窗口、再被贴进正文区）。
       矩形是前端算的 CSS px（相对主窗口客户区），这里换算成屏幕坐标给窗口。
       ⚠️ 不能走"隐藏创建再显示"那条路：WebView2 隐藏创建后**不渲染**，显示出来是一片空白（实测）。 */
    let docked = rect
        .as_ref()
        .and_then(|r| {
            let n = |k: &str| r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let (w, h) = (n("width"), n("height"));
            if w < 200.0 || h < 150.0 {
                return None;
            }
            let main = app.get_webview_window("main")?;
            let scale = main.scale_factor().unwrap_or(1.0);
            let origin = main.outer_position().ok()?;
            Some((
                origin.x as f64 + n("x") * scale,
                origin.y as f64 + n("y") * scale,
                w * scale,
                h * scale,
            ))
        });
    let state = load_nodered_window_state().unwrap_or_else(|| nodered_default_state(app));
    /* 有正文区矩形就**按它建窗**（一出生就在停靠位置，不会先闪一个大窗口在中间） */
    let (init_w, init_h, init_x, init_y) = match docked {
        Some((dx, dy, dw, dh)) => (dw, dh, dx, dy),
        None => (state.width as f64, state.height as f64, state.x as f64, state.y as f64),
    };
    let win = tauri::WebviewWindowBuilder::new(
        app,
        NODERED_WINDOW_LABEL,
        tauri::WebviewUrl::App("node-red-window.html".into()),
    )
    .title("Node-RED · 流程编辑器")
    /* 自绘标题栏：与主窗口一致（主窗口也是 decorations:false + #globalBar）。
       代价是"拖拽/最大化/关闭"都得自己实现 —— 见 src/js/86-node-red-window.js。 */
    .decorations(false)
    /* 先隐藏：贴进正文区后才 show，避免有一帧"可见的顶层窗口"（重开时闪一下）。
       ⚠️ 必须配下面的 1px 尺寸抖动：WebView2 在隐藏态收不到尺寸通知，直接 show 会白板。 */
    .visible(false)
    .inner_size(init_w, init_h)
    .min_inner_size(NODERED_WINDOW_MIN_W, NODERED_WINDOW_MIN_H)
    .position(init_x, init_y)
    .build()
    .map_err(|e| format!("打开 Node-RED 编辑器窗口失败：{e}"))?;
    /* 显式再设一次标题：`nodered_hwnd_of` 靠标题枚举窗口，标题没生效就拿不到句柄。 */
    let _ = win.set_title("Node-RED · 流程编辑器");
    if state.maximized && docked.is_none() {
        let _ = win.maximize();
    }
    let w = win.clone();
    win.on_window_event(move |ev| {
        match ev {
            tauri::WindowEvent::CloseRequested { .. } => nodered_persist_geometry(&w),
            /* 拖回来就"归位"（用户 2026-11："脱离之后也要拖动回归程序"）：
               浮动窗口移动停下 600ms 后，如果它的**中心落在主窗口里**，就请前端把分栏矩形报过来重新贴进去。
               为什么让前端算矩形：分栏是前端动态建的，只有它知道 `.mon-body` 在哪、多大。
               为什么要去抖：原生拖动会连续发 Moved，拖动过程中就贴进去会很突兀。 */
            /* 嵌入态被**手动**改了尺寸/位置（拖窗口边缘）→ 记下来，之后同步不再套分栏公式。
               判据用"和上次我们设置后实测的几何差多少"（`NODERED_EXPECT`），而不是拿请求的矩形比 ——
               子窗口的 inner_size 比设置值小一圈（边框/阴影），直接比会每次都判成"手动"。 */
            tauri::WindowEvent::Resized(_) => {
                /* 嵌入态用户拖了边缘：记下**他改出来的高度**（同步之后按它落位，宽度收回正文区）。
                   和我们自己 MoveWindow 引起的事件区分开：和上次贴完后**实测的客户区高度**比。 */
                if !NODERED_DOCKED.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(sz) = w.inner_size() {
                    let want = NODERED_INNER_H.load(Ordering::SeqCst);
                    if want <= 0 {
                        return;   // 第一次贴完的那次 Resized 不算用户操作
                    }
                    let same = (sz.height as i32 - want).abs() <= 4;
                    if !same {
                        let frame = NODERED_FRAME_H.load(Ordering::SeqCst);
                        NODERED_USER_H.store(sz.height as i32 + frame.max(0), Ordering::SeqCst);
                        NODERED_EDGE_AT.store(now_ms(), Ordering::SeqCst);
                    }
                }
            }
            tauri::WindowEvent::Moved(_) => {
                if NODERED_DOCKED.load(Ordering::SeqCst) {
                    nodered_clear_hover_hint(&w.app_handle().clone());
                    return;
                }
                /* 拖动中就更新"可停靠"蒙版（状态变了才发事件，Moved 是连续来的） */
                nodered_update_hover_hint(w.app_handle());
                let gen = NODERED_MOVE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                let app = w.app_handle().clone();
                std::thread::spawn(move || {
                    /* **松手才算数**：拖动期间只亮蒙版。否则用户把窗口按在主窗口上方停一下，
                       600ms 后就被"拽"进去了 —— 手还没松，窗口先跑了（实测踩到）。 */
                    let mut waited = 0u32;
                    while waited < 12000 && nodered_left_button_down() {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        waited += 100;
                    }
                    if waited >= 12000 {
                        return; // 按着超过 12 秒，当成异常情况，别乱归位
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    if NODERED_MOVE_GEN.load(Ordering::SeqCst) != gen {
                        return; // 松手后又动了（真的又拖了一次）
                    }
                    if NODERED_DOCKED.load(Ordering::SeqCst) {
                        return;
                    }
                    nodered_request_dock_if_over_app(&app);
                });
            }
            /* 窗口真的销毁了（不管是浮动态按关闭、还是嵌入态点「✕」）→ 把嵌入状态复位。
               不复位会留一堆后遗症：`nodered_dock_sync` 会一直去贴一个不存在的窗口、
               `nodered_docked()` 还回 true、蒙版状态也可能挂在 true 上。 */
            tauri::WindowEvent::Destroyed => {
                let _ = w.app_handle().emit("nodered-state", "closed");
                NODERED_DOCKED.store(false, Ordering::SeqCst);
                NODERED_USER_H.store(0, Ordering::SeqCst);
                NODERED_EDGE_AT.store(0, Ordering::SeqCst);
                NODERED_HWND.store(0, Ordering::SeqCst);
                NODERED_WAS_OUTSIDE.store(false, Ordering::SeqCst);
                *NODERED_RECT.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *NODERED_BODY.lock().unwrap_or_else(|e| e.into_inner()) = None;
                nodered_clear_hover_hint(w.app_handle());
            }
            _ => {}
        }
    });
    let _ = win.set_focus();
    Ok(())
}

/// Windows verbatim 路径（`\\?\D:\...`）不能直接喂给 node：/// 拿它当入口脚本会报 `EISDIR: illegal operation on a directory, lstat 'D:'`
/// （node 把 `\\?\D:` 拆歪了，最后拿 `D:` 去 lstat）。实测可复现。
/// Tauri 的 `BaseDirectory::Resource` / `app_data_dir()` 解析出来就带这个前缀，所以先剥掉。
fn nodered_plain_path(p: std::path::PathBuf) -> std::path::PathBuf {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return std::path::PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return std::path::PathBuf::from(rest);
    }
    p
}

/// 把自带的节点包投递到 `<userDir>/nodes/`。
///
/// 为什么不是 settings 里的 `nodesDir`：那个只用于"按模块名查找"，不参与启动时的调色板加载
/// （实测：配了 nodesDir，/nodes 里依然没有自定义节点）。Node-RED 启动时扫的是
/// coreNodesDir 和 `<userDir>/nodes` 这两个位置，后者正是"本地节点文件"的官方落点。
///
/// 每次启动都覆盖一次（两个文件、十几 KB）—— 这样升级安装包后节点定义也会跟着更新。
fn nodered_install_local_nodes(dir: &std::path::Path, userdir: &std::path::Path) {
    let src = dir.join("local-nodes");
    if !src.exists() {
        return;
    }
    let dst = userdir.join("nodes");
    if std::fs::create_dir_all(&dst).is_err() {
        return;
    }

    // 先清掉「上次投递过、这次包里已经没有了」的 .js/.html。
    // ⚠️ 只覆盖不清理的话，删掉的节点会**永远留在调色板里** —— 2026-11 就吃过一次：
    //    at-suite 从包里删了，用户那边的 nodes/ 还留着旧文件，Node-RED 照旧加载它。
    // 这个目录归我们管（只放投递过去的节点），清掉是安全的。
    if let Ok(old) = std::fs::read_dir(&dst) {
        for e in old.flatten() {
            let p = e.path();
            let is_node_file = matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("js") | Some("html")
            );
            if !is_node_file {
                continue;
            }
            if let Some(name) = p.file_name() {
                if !src.join(name).exists() {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }

    // 目录里所有 .js/.html 都投递过去（Node-RED 按同名配对加载）：
    //   · seahi-serial.js/.html —— 本仓库自带（serial in / serial out 桥接节点）

    let Ok(entries) = std::fs::read_dir(&src) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        match p.extension().and_then(|s| s.to_str()) {
            Some("js") | Some("html") => {
                if let Some(name) = p.file_name() {
                    let _ = std::fs::copy(&p, dst.join(name));
                }
            }
            _ => {}
        }
    }
}

/// 读日志的最后一段（喂给错误信息用）。日志可能很大，只取尾部，避免把整份塞进 IPC。
fn nodered_log_tail(path: &std::path::Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(s) => {
            let tail: String = s.chars().rev().take(1500).collect::<Vec<char>>().into_iter().rev().collect();
            if tail.trim().is_empty() {
                "（日志是空的：进程还没输出就退出了，可能是 node.exe 与依赖树不匹配）".to_string()
            } else {
                tail
            }
        }
        Err(e) => format!("（读不到日志：{e}）"),
    }
}
/// 串行化对持久化 WSL shell 的命令执行：shell 的读写是同一根管道，
/// 并发执行时会因一个个独立读线程各自截取 `___SEAHI_END___` 标记而串音
/// （A 命令拿到 B 命令的输出）。列表类命令改为 async 并发后必须靠这把锁串行。
static WSL_SHELL_CMD_LOCK: Mutex<()> = Mutex::new(());

/// 获取或创建持久化 WSL shell（返回 Arc，调用方不持有全局锁）
fn get_wsl_shell(distro: &str) -> Result<std::sync::Arc<WslShell>, String> {
    let mut slot = WSL_SHELL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = slot.as_ref() {
        let alive = !WSL_SHELL_DIRTY.load(std::sync::atomic::Ordering::Relaxed)
            && is_process_alive(s.child.lock().unwrap_or_else(|e| e.into_inner()).id());
        // 命中需同时满足 alive 且发行版一致，否则重建
        if alive && s.distro == distro {
            return Ok(s.clone());
        }
        *slot = None;
        WSL_SHELL_DIRTY.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    // 在锁内创建，避免 TOCTOU 竞态
    let mut child = hidden_command("wsl")
        .args(["-d", distro, "-e", "bash", "--norc", "--noprofile"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("创建 WSL shell 失败: {}", e))?;
    let stdout = child.stdout.take().ok_or("无法获取 stdout")?;
    let stdin = child.stdin.take().ok_or("无法获取 stdin")?;
    let shell = std::sync::Arc::new(WslShell {
        writer: std::sync::Mutex::new(std::io::BufWriter::new(stdin)),
        reader: std::sync::Arc::new(std::sync::Mutex::new(std::io::BufReader::new(stdout))),
        child: std::sync::Arc::new(std::sync::Mutex::new(child)),
        distro: distro.to_string(),
    });
    *slot = Some(shell.clone());
    Ok(shell)
}

/// 通过持久化 shell 执行命令并返回输出
/// 读取在独立线程中进行，主线程用 recv_timeout 等待；
/// 超时/进程退出时杀掉子进程，让阻塞的读取线程随管道 EOF 退出。
fn wsl_shell_exec(distro: &str, cmd: &str, timeout_ms: u64) -> Result<String, String> {
    use std::io::{BufRead, Write};
    use std::sync::mpsc;
    // 串行执行：同一持久化 shell 的读写必须互斥，否则并发命令会串音
    let _cmd_guard = WSL_SHELL_CMD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let shell = get_wsl_shell(distro)?;

    let marker_start = "___SEAHI_START___";
    let marker_end = "___SEAHI_END___";
    let full_cmd = format!("echo {}; {} 2>&1; echo {}", marker_start, cmd, marker_end);
    {
        let mut w = shell.writer.lock().map_err(|e| format!("锁失败: {}", e))?;
        w.write_all(full_cmd.as_bytes()).map_err(|e| format!("写入失败: {}", e))?;
        w.write_all(b"\n").map_err(|e| format!("写入换行失败: {}", e))?;
        w.flush().map_err(|e| format!("刷新失败: {}", e))?;
    }

    let reader = shell.reader.clone();
    let child = shell.child.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<String, String> {
            let mut r = reader.lock().map_err(|e| format!("锁失败: {}", e))?;
            let mut output = String::new();
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) => return Err("WSL shell 进程已退出".into()),
                    Ok(_) => {}
                    Err(e) => return Err(format!("读取失败: {}", e)),
                }
                if line.trim() == marker_end { break; }
                if line.trim() == marker_start { continue; }
                output.push_str(&line);
            }
            Ok(output)
        })();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => {
            WSL_SHELL_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
            Err(e)
        }
        Err(_) => {
            WSL_SHELL_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
            {
                let mut c = child.lock().unwrap_or_else(|e| e.into_inner());
                let _ = c.kill();
                let _ = c.wait();
            }
            dbg_log(&format!("wsl_shell_exec: timeout after {}ms", timeout_ms));
            Err("WSL shell 命令超时".into())
        }
    }
}

/// WSL 终端进程 PID（由 launch_wsl 设置，用于检测用户关闭窗口）
static WSL_TERMINAL_PID: Mutex<Option<u32>> = Mutex::new(None);

/* ===== 快速指令：等回话的状态机 =====
   循环发送现在是一条一条来：发一条 → 等设备的回话 → busy 继续等 / OK 发下一条 /
   ERROR 重发本条 / 等满超时终止整条链。**判定只在这里做一份**：
   - 普通串口：读线程收到数据顺手喂进来（本进程内，不复制不排队）；
   - WSL：数据只有前端拉得到（Rust 侧没有它的读线程）→ 前端把拉到的块喂给 `qcmd_hs_feed`。
   前端只负责"发、等、按结论决定下一步"，不在 JS 里另写一套匹配（两套必然漂移）。 */

/// 一条指令的等待状态。`Idle` = 没在等（也用于"被停掉了"）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HsState { Idle, Waiting, Ok, Err, Timeout }

impl HsState {
    fn as_str(self) -> &'static str {
        match self {
            HsState::Idle => "idle",
            HsState::Waiting => "waiting",
            HsState::Ok => "ok",
            HsState::Err => "err",
            HsState::Timeout => "timeout",
        }
    }
}

const HS_BUF_CAP: usize = 8192;      // 累积缓冲上限（没有换行的长数据不许把内存撑爆）
const HS_LAST_LINES: usize = 8;      // 排障用：留最近几行回应，供 MCP/界面查看
const HS_MAX_EXPECT: usize = 8;      // 自定义成功词最多几个
const HS_MAX_EXPECT_LEN: usize = 64; // 单个成功词的长度上限（与前端一致）
const HS_MAX_FEED: usize = 65536;    // 一次喂进来的数据上限（前端 WSL 路径传进来的）

/// 一条指令的等待状态（arm 重置；出结论后保留给前端取一次，前端下一次 arm 自然覆盖）
struct QcmdHs {
    state: HsState,
    expect: Vec<String>,
    armed_at: Option<std::time::Instant>,
    deadline: Option<std::time::Instant>,
    buf: Vec<u8>,          // 跨块的行拼装：`OK` 被切成两块也认得出
    busy: bool,            // 见到过 busy（只是展示用：它**不是**结论）
    last_lines: Vec<String>,
}

impl Default for QcmdHs {
    fn default() -> Self {
        QcmdHs { state: HsState::Idle, expect: Vec::new(), armed_at: None, deadline: None,
                 buf: Vec::new(), busy: false, last_lines: Vec::new() }
    }
}

impl QcmdHs {
    /// 开始等这一条：清空上一条的残留。`timeout_ms` 下限 1（0 由前端解释成"不等回话"，不会走到这里）
    fn arm(&mut self, expect: Vec<String>, timeout_ms: u64) {
        let now = std::time::Instant::now();
        self.state = HsState::Waiting;
        self.expect = expect.into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .take(HS_MAX_EXPECT)
            .collect();
        self.armed_at = Some(now);
        self.deadline = Some(now + std::time::Duration::from_millis(timeout_ms.max(1)));
        self.buf.clear();
        self.busy = false;
        self.last_lines.clear();
    }

    fn stop(&mut self) {
        self.state = HsState::Idle;
        self.armed_at = None;
        self.deadline = None;
        self.buf.clear();
        self.busy = false;
    }

    /// 结算：到点了还没结论就是超时。由前端轮询 state 时顺带调用 —— 不另起定时器，
    /// 也就没有"定时器忘了清"这种悬挂状态。
    fn poll(&mut self) -> HsState {
        if self.state == HsState::Waiting {
            if let Some(dl) = self.deadline {
                if std::time::Instant::now() >= dl {
                    self.state = HsState::Timeout;
                    self.deadline = None;
                }
            }
        }
        self.state
    }

    /// 喂一块新数据：按行切，逐行判定。跨块的行靠 `buf` 拼起来（这是最容易做错的一处：
    /// 设备回 `OK\r\n` 完全可能被拆成 `O` + `K\r\n` 两次读上来）
    fn feed(&mut self, data: &[u8]) {
        if self.state != HsState::Waiting { return; }
        self.buf.extend_from_slice(data);
        if self.buf.len() > HS_BUF_CAP {
            let drop = self.buf.len() - HS_BUF_CAP;
            self.buf.drain(..drop);
        }
        loop {
            let pos = self.buf.iter().position(|&b| b == b'\n' || b == b'\r');
            let Some(pos) = pos else { break };
            let line: Vec<u8> = self.buf.drain(..pos).collect();
            // ⚠️ **每轮必须至少吃掉一个字节**：行尾那个 `\r`/`\n` 无条件拿走，再看后面还有没有 `\n`。
            // 早先写成"只在 next 是 `\n` 时才 remove(0)"，于是遇到 buf 以孤立 `\r` 开头时
            // `drain(..0)` 什么也没吃掉 → 原地打转、CPU 打满（跨块拆开时极常见：上一块以 `\r` 收尾、
            // 下一块从 `\n` 开始；2026-09 写完单测当场实测到，测试进程把一整个核跑满）
            self.buf.remove(0);
            if self.buf.first() == Some(&b'\n') { self.buf.remove(0); }   // `\r\n` 的第二个字节
            if self.judge(&line) { break; }                                // 有结论了，剩下的不再看
        }
    }

    /// 单行判定。顺序是有讲究的：busy 只是"还在处理"，**绝不能**当成结论；
    /// ERROR 要排在 OK 前面（`+CME ERROR` 这类行里同时出现别的东西时不能判成成功）。
    fn judge(&mut self, line: &[u8]) -> bool {
        let text = String::from_utf8_lossy(line).trim().to_string();
        if text.is_empty() { return false; }
        if self.last_lines.len() >= HS_LAST_LINES { self.last_lines.remove(0); }
        self.last_lines.push(text.clone());
        let lower = text.to_lowercase();
        if lower.contains("busy") { self.busy = true; return false; }
        if lower.contains("error") { self.state = HsState::Err; self.deadline = None; return true; }
        // 内置成功词：整行 `OK`，以及 `SEND OK` / `CONNECT OK` 这类以 " OK" 收尾的行
        if lower == "ok" || lower.ends_with(" ok") { self.state = HsState::Ok; self.deadline = None; return true; }
        for w in &self.expect {
            if lower == w.to_lowercase() { self.state = HsState::Ok; self.deadline = None; return true; }
        }
        false
    }
}

/// 给某个监视器的等待状态喂数据（拿不到锁就丢这一块：判定是尽力而为，绝不阻塞读线程）
fn hs_feed(arc: &std::sync::Arc<std::sync::Mutex<QcmdHs>>, data: &[u8]) {
    if let Ok(mut hs) = arc.lock() { hs.feed(data); }
}

/// 取（或惰性创建）某个监视器的等待状态。串口与 WSL **共用这张表**：
/// 串口由读线程喂数据，WSL 由前端 `qcmd_hs_feed` 喂 —— 判定仍然是同一份代码。
fn hs_slot(map: &Mutex<HashMap<String, std::sync::Arc<std::sync::Mutex<QcmdHs>>>>, mid: &str)
    -> std::sync::Arc<std::sync::Mutex<QcmdHs>> {
    let mut m = map.lock().unwrap_or_else(|e| e.into_inner());
    m.entry(mid.to_string())
        .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(QcmdHs::default())))
        .clone()
}

/// 串口读取 + 工作流监控线程：后台持续读取数据，自动检查规则并执行动作
struct PortReader {
    buffer: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    events: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    /// 因接收缓冲超上限而被丢弃的字节数（累计；前端每次 read_data 取走并清零）
    dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    read_handle: Option<std::thread::JoinHandle<()>>,
    wf_handle: Option<std::thread::JoinHandle<()>>,
    act_handle: Option<std::thread::JoinHandle<()>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    disconnected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 断开后是否已上报过（避免 read_data 每次轮询都重复上报）
    disconnect_reported: std::sync::Arc<std::sync::atomic::AtomicBool>,
    port: std::sync::Arc<std::sync::Mutex<Box<dyn SerialPort>>>,
    /// 打开时缓存的端口名与波特率。
    ///
    /// 属性面板的 `monitors` 不能再去 `try_lock(port)`：读线程几乎一直持有这把锁，
    /// 阻塞在 10ms 的 `read()` 上；`try_lock` 失败后端口名变成空串，编辑器就会显示
    /// 「当前没有已打开的串口」。端口名与波特率在打开期间不变，缓存一份即可。
    port_name: String,
    baud_rate: u32,
    rules: std::sync::Arc<std::sync::Mutex<Vec<WorkflowRule>>>,
    log_dir: std::sync::Arc<std::sync::Mutex<String>>,
    line_ending: std::sync::Arc<std::sync::Mutex<String>>,
}

impl PortReader {
    /// `hs` 由读线程 clone 走（收到数据时喂进去）；PortReader 自己不留字段 ——
    /// 那份状态的生命周期归 `PortState::qcmd_hs` 那张表（WSL 也要用它，见 `hs_slot`）。
    fn new(port: Box<dyn SerialPort>, regex_cache: std::sync::Arc<RegexCache>,
           hs: std::sync::Arc<std::sync::Mutex<QcmdHs>>, mid: String) -> Self {
        let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::with_capacity(8192)));
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disconnected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disconnect_reported = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let rules = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log_dir = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let line_ending = std::sync::Arc::new(std::sync::Mutex::new(String::from("crlf")));
        let match_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let buf_clone = buffer.clone();
        let evt_clone = events.clone();
        let dropped_clone = dropped.clone();
        let stop_clone = stop.clone();
        let disconnected_clone = disconnected.clone();
        let port_name = port.name().unwrap_or_default();
        let baud_rate = port.baud_rate().unwrap_or(0);
        let port_arc = std::sync::Arc::new(std::sync::Mutex::new(port));
        let rules_clone = rules.clone();
        let log_dir_clone = log_dir.clone();
        let le_clone = line_ending.clone();
        let tail_clone = match_tail.clone();

        // channel：读取线程 → 工作流工作线程
        let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(2048);
        // channel：工作流线程 → 动作工作线程（有界，串行执行动作，避免每块数据 spawn 线程）
        let (act_tx, act_rx) =
            crossbeam_channel::bounded::<(Vec<Vec<WorkflowAction>>, Vec<u8>, Vec<u8>, String)>(32);

        // 读取线程：从串口读数据，存 buffer，发给工作流线程
        let tx_clone = tx.clone();
        let port_for_read = port_arc.clone();
        let hs_for_read = hs.clone();
        let mid_for_log = mid.clone();
        let mid_for_bridge = mid;
        let read_handle = std::thread::spawn(move || {
            let mut tmp = [0u8; 4096];
            loop {
                if stop_clone.load(std::sync::atomic::Ordering::Relaxed) { break; }
                let read_result = {
                    let mut p = port_for_read.lock().unwrap_or_else(|e| e.into_inner());
                    p.read(&mut tmp)
                };
                let should_break = matches!(&read_result, Err(e) if e.kind() != std::io::ErrorKind::TimedOut && e.kind() != std::io::ErrorKind::WouldBlock);
                match read_result {
                    Ok(n) if n > 0 => {
                        if let Ok(mut buf) = buf_clone.lock() {
                            buf.extend_from_slice(&tmp[..n]);
                            // 上限保护：监视器隐藏、或前端读取不及时时，设备持续吐数据不会把内存吃满。
                            // 超限丢弃最旧数据并记账 —— 前端下次 read_data 会看到 dropped 增量并提示一行，
                            // 否则用户会以为"日志就是这些"，看不出中间被丢过。
                            if buf.len() > 262144 {
                                let drain = buf.len() - 131072;
                                buf.drain(..drain);
                                let prev = dropped_clone.fetch_add(drain as u64, std::sync::atomic::Ordering::Relaxed);
                                if prev == 0 {
                                    dbg_log(&format!("serial reader: 接收缓冲超限，开始丢弃最旧数据（本次 {} 字节）", drain));
                                }
                            }
                        }
                        let _ = tx_clone.try_send(tmp[..n].to_vec()).is_ok();
                        // 快速指令的"等回话"：判定在 Rust，读线程把同一块数据顺手喂进去。
                        // 锁只在此刻短暂持有（判定就是几行字符串比较），拿不到就丢这一块 ——
                        // 绝不为了等回话把读取线程堵住（串口收发热路径优先）。
                        // ⚠️ DSL（等回话/期望/重试/跳转）2026-11 停用：这一喂也一起停，
                        //    否则状态机会被喂成"有回话"，而前端已经不再查它的结论。
                        // hs_feed(&hs_for_read, &tmp[..n]);
                        let _ = &hs_for_read;
                        // node-red 桥：把同一块数据**复制**一份进它的队列（前端那份照旧走 tx，
                        // 两边各读各的，谁也不会把对方的数据吃掉）。
                        bridge_push_rx(&mid_for_bridge, &tmp[..n]);
                    }
                    _ if should_break => break,
                    // 无数据时轻微退避（1ms→2ms），减少空转，对读取延迟影响可忽略
                    _ => std::thread::sleep(std::time::Duration::from_millis(2)),
                }
            }
            // 非正常停止（设备断开）时设置标志
            if !stop_clone.load(std::sync::atomic::Ordering::Relaxed) {
                disconnected_clone.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });

        // 动作工作线程：串行执行匹配到的动作（有界队列，天然带背压，线程数量恒定）
        let port_act = port_arc.clone();
        let evt_act = evt_clone.clone();
        let act_handle = std::thread::spawn(move || {
            while let Ok((matched_actions, pending, le_bytes, ld)) = act_rx.recv() {
                execute_workflow_actions_bg(&matched_actions, &pending, &le_bytes, &ld, &port_act, &evt_act, &mid_for_log);
            }
        });

        // 工作流工作线程：单线程消费 channel，检查规则，投递动作
        let rc_clone = regex_cache.clone();
        let act_tx_wf = act_tx;
        let tail_wf = tail_clone.clone();
        let wf_handle = std::thread::spawn(move || {
            while let Ok(data) = rx.recv() {
                Self::check_workflows(
                    &data, &rules_clone, &log_dir_clone,
                    &le_clone, &rc_clone, &tail_wf, &act_tx_wf,
                );
            }
        });

        PortReader {
            buffer, events, dropped, read_handle: Some(read_handle), wf_handle: Some(wf_handle),
            act_handle: Some(act_handle), stop, disconnected, disconnect_reported,
            port: port_arc, port_name, baud_rate, rules, log_dir, line_ending,
        }
    }

    fn check_workflows(
        pending: &[u8],
        rules: &std::sync::Arc<std::sync::Mutex<Vec<WorkflowRule>>>,
        log_dir: &std::sync::Arc<std::sync::Mutex<String>>,
        line_ending: &std::sync::Arc<std::sync::Mutex<String>>,
        regex_cache: &RegexCache,
        tail: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        act_tx: &crossbeam_channel::Sender<(Vec<Vec<WorkflowAction>>, Vec<u8>, Vec<u8>, String)>,
    ) {
        if pending.is_empty() { return; }

        // 阶段1：极短持锁，仅克隆规则快照
        let snapshot: Vec<WorkflowRule> = {
            rules.lock().unwrap_or_else(|e| e.into_inner()).clone()
        };
        let ld = log_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let le = line_ending.lock().unwrap_or_else(|e| e.into_inner()).clone();

        // 阶段2：无锁匹配（正则编译不阻塞任何共享状态）
        // 同时基于「上一块尾部 + 当前块」做跨块边界匹配（fresh_start 之后结束才算命中），
        // 既支持跨块的条件，又不会因窗口重叠对同一条件重复触发。
        let (tail_len, combined) = {
            let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
            let tl = t.len();
            let mut comb = Vec::with_capacity(tl + pending.len());
            comb.extend_from_slice(&t);
            comb.extend_from_slice(pending);
            // 更新 tail（保留最近 2048 字节）
            t.extend_from_slice(pending);
            const TAIL_CAP: usize = 2048;
            if t.len() > TAIL_CAP {
                let d = t.len() - TAIL_CAP;
                t.drain(..d);
            }
            (tl, comb)
        };

        let mut matched_actions: Vec<Vec<WorkflowAction>> = Vec::new();
        for rule in &snapshot {
            if !rule.running || rule.conditions.is_empty() { continue; }
            if rule.conditions.iter().all(|c| {
                match_condition(c, pending, regex_cache)
                    || (tail_len > 0 && match_condition_window(c, &combined, tail_len, regex_cache))
            }) {
                matched_actions.push(rule.actions.clone());
            }
        }

        if matched_actions.is_empty() { return; }

        let le_bytes: &[u8] = match le.as_str() {
            "crlf" => &[0x0D, 0x0A],
            "lf" => &[0x0A],
            "cr" => &[0x0D],
            _ => &[],
        };

        // 动作投递到有界队列由动作工作线程串行执行（不再每块数据 spawn 线程）
        let _ = act_tx.send((
            matched_actions,
            pending.to_vec(),
            le_bytes.to_vec(),
            ld,
        ));
    }

    fn read_all(&self) -> Vec<u8> {
        if let Ok(mut buf) = self.buffer.lock() {
            std::mem::take(&mut *buf)
        } else { vec![] }
    }

    /// 取走并清零「因缓冲超限被丢弃的字节数」：前端每次读数据时会拿到这个增量并提示用户
    fn take_dropped(&self) -> u64 {
        self.dropped.swap(0, std::sync::atomic::Ordering::Relaxed)
    }

    fn read_events(&self) -> Vec<String> {
        if let Ok(mut evts) = self.events.lock() {
            std::mem::take(&mut *evts)
        } else { vec![] }
    }

    fn update_rules(&self, new_rules: Vec<WorkflowRule>) {
        if let Ok(mut r) = self.rules.lock() { *r = new_rules; }
    }

    fn update_log_dir(&self, dir: String) {
        if let Ok(mut d) = self.log_dir.lock() { *d = dir; }
    }

    fn update_line_ending(&self, le: String) {
        if let Ok(mut v) = self.line_ending.lock() { *v = le; }
    }
}

impl Drop for PortReader {
    fn drop(&mut self) {
        use std::time::{Duration, Instant};
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        // 所有线程 join 都带超时，避免读线程卡死（部分 USB 转串口驱动不按超时返回）
        // 导致关闭/重连/关窗永久阻塞。超时后 forget 句柄，读线程作为后台线程自行退出。
        if let Some(h) = self.read_handle.take() {
            let deadline = Instant::now() + Duration::from_millis(200);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() { let _ = h.join(); } else { std::mem::forget(h); }
        }
        if let Some(h) = self.wf_handle.take() {
            let deadline = Instant::now() + Duration::from_millis(300);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() { let _ = h.join(); } else { std::mem::forget(h); }
        }
        if let Some(h) = self.act_handle.take() {
            let deadline = Instant::now() + Duration::from_millis(300);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() { let _ = h.join(); } else { std::mem::forget(h); }
        }
    }
}

/// 全局状态：多个独立串口连接（key = monitor_id）
struct PortState {
    readers: RwLock<HashMap<String, PortReader>>,
    /// 快速指令的"等回话"状态机（key = monitor_id）。
    /// ⚠️ 放在这里而不是 PortReader 里：**WSL 监视器在 Rust 侧根本没有 reader**，
    /// 而它的判定同样要走这一份代码（前端 `qcmd_hs_feed` 喂数据），所以两边共用这张表。
    qcmd_hs: Mutex<HashMap<String, std::sync::Arc<std::sync::Mutex<QcmdHs>>>>,
}

/// WSL 串口会话：通过管道与 bridge 脚本通信
/// 每个会话有且仅有一条常驻 stdout 读取线程（按序推送响应行），
/// 避免每次命令都新建线程；bridge 进程退出/被杀后读取线程随管道 EOF 自行退出。
struct WslSerialSession {
    child: std::sync::Arc<std::sync::Mutex<std::process::Child>>,
    writer: std::sync::Mutex<std::io::BufWriter<std::process::ChildStdin>>,
    /// 常驻读取线程推送的响应行：命令按发出顺序严格对应
    responses: crossbeam_channel::Receiver<String>,
    /// 会话已失效（超时被杀后置位，防止消费过期响应）
    dead: std::sync::atomic::AtomicBool,
    /// 命令互斥：`bridge_command` 是"写一行 → 从共享响应通道取一行"，
    /// 两个调用方并发时（前端 25ms 轮询 read + Node-RED 桥的 write）会互相取走对方的回执，
    /// 表现为"读回来的是上一次写的回执"这种最难查的错。这一对时序必须锁成整体。
    cmd: std::sync::Mutex<()>,
    /// 打开时的设备路径与波特率：Node-RED 桥的 `monitors` 下拉要如实报出 WSL 分栏
    /// （展示成 `/dev/ttyUSB0 · 115200`，与串口分栏的 `COM17 · 115200` 同构）
    device_path: String,
    baud_rate: u32,
}

/// 全局状态：WSL 串口连接（key = monitor_id）
/// sessions 用 Arc 持有，以便在 spawn_blocking 中克隆移出、且不跨 bridge 等待持锁。
struct WslSerialState {
    sessions: std::sync::Arc<Mutex<HashMap<String, std::sync::Arc<WslSerialSession>>>>,
}

// ===== 自动化工作流 =====

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct WorkflowCondition {
    #[serde(rename = "type")]
    cond_type: String,
    value: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct WorkflowAction {
    #[serde(rename = "type")]
    action_type: String,
    #[serde(default)]
    data: String,
    #[serde(default = "default_encoding")]
    encoding: String,
    #[serde(default)]
    signal: String,
    #[serde(default)]
    level: bool,
    // ⚠️ 前端（与 config.json 里存着的）用的名字是**驼峰 `delayBefore`**；早先这里只认
    // snake_case，serde 于是落到 `default` = 0 —— 面板上填的「延时(ms)」**从来没生效过**
    // （静默失效，2026-09 查工作流时发现）。两个名字都认：驼峰是既有数据，snake_case 是结构体自己的。
    #[serde(default, alias = "delayBefore")]
    delay_before: u64,
}

fn default_encoding() -> String { "text".to_string() }

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct WorkflowRule {
    id: String,
    name: String,
    enabled: bool,
    #[serde(default)]
    running: bool,
    conditions: Vec<WorkflowCondition>,
    actions: Vec<WorkflowAction>,
}

/// 正则表达式编译缓存
struct RegexCache {
    cache: std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Regex>>>,
}

impl RegexCache {
    fn new() -> Self {
        RegexCache { cache: std::sync::Mutex::new(std::collections::HashMap::new()) }
    }

    fn get_or_compile(&self, pattern: &str) -> Option<std::sync::Arc<Regex>> {
        // 先查缓存
        {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(re) = cache.get(pattern) {
                return Some(re.clone());
            }
        }
        // 缓存未命中，编译并存入
        match Regex::new(pattern) {
            Ok(re) => {
                let re = std::sync::Arc::new(re);
                let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                // 容量淘汰：超过 100 条时清空
                if cache.len() > 100 {
                    cache.clear();
                }
                cache.insert(pattern.to_string(), re.clone());
                Some(re)
            }
            Err(_) => None,
        }
    }
}

/// 全局正则缓存（随 WorkflowState 一起管理）
struct WorkflowState {
    rules: Mutex<HashMap<String, Vec<WorkflowRule>>>,
    log_dirs: Mutex<HashMap<String, String>>,
    regex_cache: std::sync::Arc<RegexCache>,
}

/// 解析 HEX 字符串为字节序列（支持空格分隔如 "FF 01 02" 或连续 "FF0102"）
fn parse_hex_bytes(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut result = Vec::with_capacity(bytes.len() / 2);
    let mut hi: Option<u8> = None;
    for &b in bytes {
        if b.is_ascii_whitespace() { continue; }
        let n = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return Vec::new(),
        };
        match hi {
            Some(h) => { result.push((h << 4) | n); hi = None; }
            None => { hi = Some(n); }
        }
    }
    if hi.is_some() { return Vec::new(); }
    result
}

/// 检查单个条件是否匹配
fn match_condition(cond: &WorkflowCondition, raw: &[u8], cache: &RegexCache) -> bool {
    match cond.cond_type.as_str() {
        "string_contains" => {
            // 直接在字节层面搜索，避免 String 分配
            let needle = cond.value.as_bytes();
            if needle.is_empty() { return true; }
            raw.windows(needle.len()).any(|w| w == needle)
        }
        "regex" => {
            // 先尝试零拷贝 UTF-8 解析
            if let Ok(text) = std::str::from_utf8(raw) {
                match cache.get_or_compile(&cond.value) {
                    Some(re) => re.is_match(text),
                    None => false,
                }
            } else {
                // fallback: 只在非 UTF-8 时才 lossy 转换
                let text = String::from_utf8_lossy(raw);
                match cache.get_or_compile(&cond.value) {
                    Some(re) => re.is_match(&text),
                    None => false,
                }
            }
        }
        "exact_bytes" => {
            let expected = parse_hex_bytes(&cond.value);
            if expected.is_empty() { return false; }
            raw.windows(expected.len()).any(|w| w == expected.as_slice())
        }
        _ => false,
    }
}

/// 在「上一块尾部 + 当前块」组合窗口上匹配条件；
/// 仅当匹配结束位置 > fresh_start（即匹配延伸到新到达的数据）时才判定命中，
/// 从而支持跨块边界匹配，同时避免窗口重叠导致同一条件重复触发。
fn match_condition_window(cond: &WorkflowCondition, window: &[u8], fresh_start: usize, cache: &RegexCache) -> bool {
    if window.len() <= fresh_start { return false; }
    match cond.cond_type.as_str() {
        "string_contains" => {
            let needle = cond.value.as_bytes();
            if needle.is_empty() { return false; }
            window
                .windows(needle.len())
                .position(|w| w == needle)
                .map(|pos| pos + needle.len() > fresh_start)
                .unwrap_or(false)
        }
        "regex" => {
            let text = String::from_utf8_lossy(window);
            match cache.get_or_compile(&cond.value) {
                Some(re) => re.find(&text).map(|m| m.end() > fresh_start).unwrap_or(false),
                None => false,
            }
        }
        "exact_bytes" => {
            let expected = parse_hex_bytes(&cond.value);
            if expected.is_empty() { return false; }
            window
                .windows(expected.len())
                .position(|w| w == expected.as_slice())
                .map(|pos| pos + expected.len() > fresh_start)
                .unwrap_or(false)
        }
        _ => false,
    }
}

/// 后台动作执行（由 PortReader 的单个动作工作线程串行调用）：
/// 遍历匹配规则的动作序列并执行，汇总 [Auto] 消息写入事件队列。
fn execute_workflow_actions_bg(
    matched_actions: &[Vec<WorkflowAction>],
    pending_clone: &[u8],
    le_bytes: &[u8],
    ld: &str,
    port_clone: &std::sync::Arc<std::sync::Mutex<Box<dyn SerialPort>>>,
    events_clone: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    monitor_id: &str,
) {
    let mut all_sent = Vec::new();
    for actions in matched_actions {
        let mut sent_parts = Vec::new();
        for action in actions {
            if action.delay_before > 0 {
                std::thread::sleep(std::time::Duration::from_millis(action.delay_before));
            }
            match action.action_type.as_str() {
                "send_data" => {
                    let mut bytes = if action.encoding == "hex" {
                        parse_hex_bytes(&action.data)
                    } else {
                        action.data.as_bytes().to_vec()
                    };
                    if bytes.is_empty() { continue; }
                    if action.encoding != "hex" && !le_bytes.is_empty() {
                        bytes.extend_from_slice(le_bytes);
                    }
                    sent_parts.push(action.data.clone());
                    // 与 send_data 保持一致：锁带超时。此前用无限期 lock()，
                    // 一旦设备不排空导致 write_all 阻塞，该串口就被永久占住，
                    // 读线程再也拿不到锁 → 该串口停止接收、后续写命令全部超时（假死）。
                    match lock_port_with_timeout(&port_clone, 500) {
                        Ok(mut p) => match p.write_all(&bytes) {
                            Ok(()) => { let _ = p.flush(); }
                            Err(e) => {
                                eprintln!("[Workflow] 写入串口失败: {}", e);
                                sent_parts.pop();
                            }
                        },
                        Err(e) => {
                            eprintln!("[Workflow] 取串口锁失败: {}", e);
                            sent_parts.pop();
                        }
                    }
                }
                "toggle_dtr_rts" => {
                    // 同上传送动作：锁带超时，避免占死串口
                    match lock_port_with_timeout(&port_clone, 500) {
                        Ok(mut p) => {
                            let ok = match action.signal.as_str() {
                                "dtr" => p.write_data_terminal_ready(action.level).is_ok(),
                                "rts" => p.write_request_to_send(action.level).is_ok(),
                                _ => false,
                            };
                            if ok { sent_parts.push(format!("[{} {}]", action.signal.to_uppercase(), if action.level { "ON" } else { "OFF" })); }
                        }
                        Err(e) => eprintln!("[Workflow] 取串口锁失败({}): {}", action.signal, e),
                    }
                }
                "save_log" => {
                    if !ld.is_empty() {
                        let filepath = std::path::Path::new(ld).join("workflow_log.txt");
                        if let Ok(mut f) = std::fs::OpenOptions::new()
                            .create(true).append(true).open(&filepath)
                        { let _ = f.write_all(pending_clone); }
                    }
                    sent_parts.push("[LOG]".to_string());
                }
                _ => {}
            }
        }
        all_sent.extend(sent_parts);
    }
    if !all_sent.is_empty() {
        let msg = format!("[Auto] {}", all_sent.join(" "));
        // 上限保护：这些事件由前端轮询取走；工作流高频触发时避免无限堆积
        const WF_EVENTS_MAX: usize = 200;
        if let Ok(mut evts) = events_clone.lock() {
            while evts.len() >= WF_EVENTS_MAX { evts.remove(0); }
            evts.push(msg.clone());
        }
        // 同一行也进日志中心（`workflow` 通道）—— 否则**只有界面看得到**规则触发过什么，
        // AI 那边 `log_tail` 里一片空白，连"规则到底跑没跑"都查不出来（2026-09 补）。
        // push 是非阻塞的（拿不到通道锁就丢一条并计数），动作线程不会被它拖住。
        crate::mcp::loghub::hub().push(
            "workflow",
            crate::mcp::loghub::LEVEL_INFO,
            crate::mcp::loghub::DIR_TX,
            &msg,
            msg.len() as u32,
        );
        // CLI `workflow events` 读这条 per-pane 日志（非破坏性历史）；
        // 原来的 events 队列只供前端读一次显示，CLI 不再 drain 它。
        let per_pane = format!("workflow:{monitor_id}");
        crate::mcp::loghub::hub().push(
            &per_pane,
            crate::mcp::loghub::LEVEL_INFO,
            crate::mcp::loghub::DIR_TX,
            &msg,
            msg.len() as u32,
        );
    }
}

/// 执行工作流动作序列，返回所有发送的数据文本
fn execute_workflow_actions(
    actions: &[WorkflowAction],
    monitor_id: &str,
    readers: &RwLock<HashMap<String, PortReader>>,
    log_dir: &str,
    received: &[u8],
) -> String {
    let mut sent_parts = Vec::new();
    for action in actions {
        if action.delay_before > 0 {
            std::thread::sleep(std::time::Duration::from_millis(action.delay_before));
        }
        match action.action_type.as_str() {
            "send_data" => {
                let bytes = if action.encoding == "hex" {
                    parse_hex_bytes(&action.data)
                } else {
                    action.data.as_bytes().to_vec()
                };
                if bytes.is_empty() { continue; }
                sent_parts.push(action.data.clone());
                if let Some(port_arc) = {
                    let map = readers.read().unwrap_or_else(|e| e.into_inner());
                    map.get(monitor_id).map(|r| r.port.clone())
                } {
                    let mut port = port_arc.lock().unwrap_or_else(|e| e.into_inner());
                    if let Err(e) = port.write_all(&bytes) {
                        eprintln!("[Workflow] 写入串口失败: {}", e);
                    }
                    port.flush().ok();
                }
            }
            "toggle_dtr_rts" => {
                if let Some(port_arc) = {
                    let map = readers.read().unwrap_or_else(|e| e.into_inner());
                    map.get(monitor_id).map(|r| r.port.clone())
                } {
                    let mut port = port_arc.lock().unwrap_or_else(|e| e.into_inner());
                    match action.signal.as_str() {
                        "dtr" => { if let Err(e) = port.write_data_terminal_ready(action.level) { eprintln!("[Workflow] DTR 设置失败: {}", e); } }
                        "rts" => { if let Err(e) = port.write_request_to_send(action.level) { eprintln!("[Workflow] RTS 设置失败: {}", e); } }
                        _ => {}
                    }
                }
                sent_parts.push(format!("[{} {}]", action.signal.to_uppercase(), if action.level { "ON" } else { "OFF" }));
            }
            "save_log" => {
                if !log_dir.is_empty() && !received.is_empty() {
                    let filepath = std::path::Path::new(log_dir).join("workflow_log.txt");
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true).append(true)
                        .open(&filepath)
                    {
                        let _ = f.write_all(received);
                    }
                }
                sent_parts.push("[LOG]".to_string());
            }
            _ => {}
        }
    }
    sent_parts.join(" ")
}

/// 创建不显示控制台窗口的 Command
fn hidden_command(program: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW); // CREATE_NO_WINDOW
    cmd
}

/// 子进程启动/执行失败的原因。
///
/// 评审 M3：以前 `spawn` 失败与超时都返回 `None`，上层只能统一说"超时"——
/// `usbipd` 没装会被误报成"超时需要提权"，甚至弹出 UAC 去提权（用户看到的是一次莫名其妙的授权框）。
#[derive(Debug, Clone)]
enum RunCmdError {
    /// 无法启动进程（程序不存在 / 权限不足 / 系统错误）
    Spawn(String),
    /// 超过 timeout_ms（已 kill 子进程）
    Timeout(u64),
}

impl RunCmdError {
    fn message(&self) -> String {
        match self {
            RunCmdError::Spawn(e) => format!("无法启动命令：{}", e),
            RunCmdError::Timeout(ms) => format!("命令执行超时（{} ms）", ms),
        }
    }
}

/// 运行命令并等待输出，超时则杀掉子进程。
///
/// ⚠️ **必须并发读取 stdout/stderr**（评审 M3）：Windows 管道缓冲约 64KB，子进程写满后
/// 会阻塞在写端；只 `try_wait` 不读，就会"死等到超时再杀掉、输出全丢"，而且现场看起来
/// 只是"命令超时"（`usbipd list` / `wsl --list` 的输出都可能超过 64KB）。
fn run_output_timeout_checked(
    cmd: &mut std::process::Command,
    timeout_ms: u64,
) -> Result<std::process::Output, RunCmdError> {
    use std::io::Read;
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| RunCmdError::Spawn(e.to_string()))?;

    // 两条读取线程把管道里的数据搬进内存；主线程只负责等退出/超时。
    let (tx, rx) = std::sync::mpsc::channel::<(u8, Vec<u8>)>();
    let mut readers = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let t = tx.clone();
        readers.push(std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            let _ = t.send((0u8, buf));
        }));
    }
    if let Some(mut err) = child.stderr.take() {
        let t = tx.clone();
        readers.push(std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            let _ = t.send((1u8, buf));
        }));
    }
    drop(tx);

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunCmdError::Timeout(timeout_ms));
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunCmdError::Spawn(e.to_string()));
            }
        }
    }
    let status = child.wait().map_err(|e| RunCmdError::Spawn(e.to_string()))?;

    // 子进程已退出，读取线程会在管道 EOF 后送数据过来；给一个短兜底，避免
    // 孙进程占着管道导致这里永久挂起（此时按已经读到的部分结果处理）。
    let collect_deadline = std::time::Instant::now() + std::time::Duration::from_millis(2000);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut got = 0usize;
    while got < readers.len() {
        let left = collect_deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok((0, buf)) => { stdout = buf; got += 1; }
            Ok((_, buf)) => { stderr = buf; got += 1; }
            Err(_) => break,
        }
    }
    // 只有两条线程都送回了数据才 join（此时它们已退出）；否则直接丢弃句柄 ——
    // 线程会在管道关闭后自行结束，在这里 join 反而可能被孙进程拖住。
    if got >= readers.len() {
        for h in readers {
            let _ = h.join();
        }
    }
    Ok(std::process::Output { status, stdout, stderr })
}

/// 运行命令并等待输出；超过 timeout_ms 毫秒则杀掉子进程并返回 None。
/// 避免 WSL 无响应时 `.output()` 永久阻塞（wsl 进程卡住时管道不会关闭）。
/// 需要区分"启动失败/超时"的调用方请用 `run_output_timeout_checked`。
fn run_output_timeout(cmd: &mut std::process::Command, timeout_ms: u64) -> Option<std::process::Output> {
    match run_output_timeout_checked(cmd, timeout_ms) {
        Ok(out) => Some(out),
        Err(e) => {
            dbg_log(&format!("[run_output_timeout] {}", e.message()));
            None
        }
    }
}

#[cfg(test)]
mod run_cmd_tests {
    use super::*;

    /// 评审 M3：大输出不能被管道背压卡死。
    /// 旧实现只 `try_wait` 不读管道，子进程写满 64KB 缓冲后阻塞，只能等到超时被 kill、输出全丢。
    #[test]
    fn run_output_timeout_drains_large_output() {
        #[cfg(windows)]
        {
            let mut cmd = hidden_command("cmd");
            cmd.args([
                "/C",
                "for /L %i in (1,1,4000) do @echo 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ]);
            let out = run_output_timeout_checked(&mut cmd, 15000).expect("大输出命令应能正常完成");
            assert!(out.status.success(), "命令应成功退出");
            assert!(
                out.stdout.len() > 64 * 1024,
                "stdout 应大于管道缓冲（实际 {} 字节）—— 小于这个数说明被背压卡死",
                out.stdout.len()
            );
        }
    }

    /// 评审 M3：超时与"启动失败"必须能分辨（以前都返回 None，上层只能统一说"超时"）。
    #[test]
    fn run_output_timeout_reports_timeout() {
        #[cfg(windows)]
        {
            let mut cmd = hidden_command("cmd");
            cmd.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            let started = std::time::Instant::now();
            let err = run_output_timeout_checked(&mut cmd, 300).expect_err("应当超时");
            assert!(matches!(err, RunCmdError::Timeout(300)), "错误应是 Timeout，实际 {:?}", err);
            assert!(started.elapsed() < std::time::Duration::from_secs(5), "超时后应立即返回");
        }
    }

    /// 评审 M3：启动失败（程序不存在）要能分辨出来，避免上层误弹 UAC。
    #[test]
    fn run_output_timeout_reports_spawn_failure() {
        let mut cmd = std::process::Command::new("seahi-serial-definitely-not-a-real-exe-xyz");
        let err = run_output_timeout_checked(&mut cmd, 1000).expect_err("应当启动失败");
        assert!(matches!(err, RunCmdError::Spawn(_)), "错误应是 Spawn，实际 {:?}", err);
    }
}

/// 嵌入的 bridge 脚本 base64
const BRIDGE_B64: &str = include_str!("../wsl-daemon/bridge_b64.txt");
const BRIDGE_SCRIPT_PATH: &str = "/tmp/seahi_serial_bridge.py";

/// 串口信息（发给前端）
#[derive(Debug, serde::Serialize, Clone)]
struct PortInfo {
    port_name: String,
    friendly_name: String,
    product_name: String,
}

/// Windows 下通过 SetupAPI 一次性遍历所有串口设备，返回 COM 口名 → (FriendlyName, ProductName, InstanceId) 的映射表。
/// FriendlyName 来自 SPDRP_FRIENDLYNAME（如 "USB 串行设备 (COM28)"）。
/// ProductName 来自 DEVPKEY_Device_BusReportedDeviceDesc（USB iProduct 字符串，如 "FlashKey"）。
/// InstanceId 来自 SetupDiGetDeviceInstanceIdW（usbipd state 里的 InstanceId 同源，用来拿回真实 COM 口）。
#[cfg(windows)]
fn build_friendly_name_map() -> HashMap<String, (String, String, String)> {
    use std::ptr;
    use winapi::shared::guiddef::GUID;
    use winapi::um::setupapi::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
        SetupDiGetDeviceRegistryPropertyW,
        HDEVINFO, SPDRP_FRIENDLYNAME, SP_DEVINFO_DATA,
        DIGCF_PRESENT,
    };

    let mut map = HashMap::new();

    let guid_ports = GUID {
        Data1: 0x4D36E978,
        Data2: 0xE325,
        Data3: 0x11CE,
        Data4: [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18],
    };

    unsafe {
        let h_dev_info: HDEVINFO = SetupDiGetClassDevsW(
            &guid_ports,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT,
        );

        if h_dev_info as usize == usize::MAX {
            return map;
        }

        let mut dev_info_data: SP_DEVINFO_DATA = std::mem::zeroed();
        dev_info_data.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;

        let mut index: u32 = 0;
        while SetupDiEnumDeviceInfo(h_dev_info, index, &mut dev_info_data) != 0 {
            index += 1;

            let mut friendly_name = String::new();
            let product_name = String::new();
            let mut instance_id = String::new();

            // 读取 FriendlyName
            {
                let mut required_size: u32 = 0;
                let _ = SetupDiGetDeviceRegistryPropertyW(
                    h_dev_info, &mut dev_info_data, SPDRP_FRIENDLYNAME,
                    ptr::null_mut(), ptr::null_mut(), 0, &mut required_size,
                );
                if required_size > 0 {
                    let mut buffer: Vec<u16> = vec![0; (required_size / 2 + 1) as usize];
                    let mut actual_size: u32 = 0;
                    let success = SetupDiGetDeviceRegistryPropertyW(
                        h_dev_info, &mut dev_info_data, SPDRP_FRIENDLYNAME,
                        ptr::null_mut(), buffer.as_mut_ptr() as *mut u8,
                        buffer.len() as u32 * 2, &mut actual_size,
                    );
                    if success != 0 {
                        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
                        friendly_name = String::from_utf16(&buffer[..len]).unwrap_or_default();
                    }
                }
            }

            // InstanceId：usbipd 5.3 的 Description 里 COM 后缀可能过期（例如 CH343 实际 COM16
            // 却显示 COM9）；用 InstanceId 对照 Windows 当前端口表拿回真实 COM 口。
            {
                let mut buf: Vec<u16> = vec![0; 512];
                let mut required: u32 = 0;
                let ok = SetupDiGetDeviceInstanceIdW(
                    h_dev_info, &mut dev_info_data,
                    buf.as_mut_ptr(), buf.len() as u32, &mut required,
                );
                if ok != 0 {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    instance_id = String::from_utf16_lossy(&buf[..len]).to_uppercase();
                }
            }

            if let Some(com_start) = friendly_name.find("COM") {
                let rest = &friendly_name[com_start..];
                let com_end = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
                let com_port = rest[..com_end].to_string();
                map.insert(com_port, (friendly_name, product_name, instance_id.clone()));
            }
        }

        SetupDiDestroyDeviceInfoList(h_dev_info);
    }

    map
}

/// InstanceId（大写）→ COM 口。usbipd 5.3 的 Description 里 COM 后缀可能过期（实机 CH343
/// 实际 COM16，usbipd list 却写 COM9）；用 Device Manager 的当前端口映射纠正它。
#[cfg(windows)]
fn build_instance_to_com_map() -> HashMap<String, String> {
    build_friendly_name_map()
        .into_iter()
        .filter_map(|(com, (_, _, instance))| {
            if instance.is_empty() { None } else { Some((instance, com)) }
        })
        .collect()
}

/// usbipd 5.3 新增 `usbipd state`（JSON），带 BusId → InstanceId 对照。
/// 旧版没有这个子命令 → 返回空表（调用方保留 `usbipd list` 里解析出的 COM 后缀）。
fn usbipd_state_busid_instances() -> HashMap<String, String> {
    let mut out = HashMap::new();
    let out_cmd = match run_output_timeout_checked(hidden_command("usbipd").args(["state"]), 3000) {
        Ok(o) => o,
        Err(_) => return out,
    };
    if !out_cmd.status.success() {
        return out;
    }
    let value: serde_json::Value = match serde_json::from_slice(&out_cmd.stdout) {
        Ok(v) => v,
        Err(_) => return out,
    };
    let Some(rows) = value.get("Devices").and_then(|v| v.as_array()) else {
        return out;
    };
    for row in rows {
        let busid = row.get("BusId").and_then(|v| v.as_str()).unwrap_or("").trim();
        let instance = row.get("InstanceId").and_then(|v| v.as_str()).unwrap_or("").trim();
        if !busid.is_empty() && !instance.is_empty() {
            out.insert(busid.to_string(), instance.to_uppercase());
        }
    }
    out
}

/// 只取 `usbipd list` 的 Connected 段（5.3+ 的 Persisted 段是历史 GUID 行，不能当设备/COM 匹配源）。
/// 旧版输出没有分段标题 → 原样保留全部行，行为不变。
fn usbipd_connected_lines(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut persisted = false;
    for line in list.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("Persisted:") {
            persisted = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("Connected:") {
            persisted = false;
            continue;
        }
        if persisted || trimmed.is_empty() {
            continue;
        }
        out.push(line);
    }
    out
}

/// 读注册表 `HKLM\HARDWARE\DEVICEMAP\SERIALCOMM`：系统认可的**所有** COM 口都在这里，
/// 包括 com0com / VSPD / 蓝牙链路 这类虚拟串口 —— 它们不一定出现在 Ports 设备类里，
/// 有的连 FriendlyName 都不设。
/// ⚠️ 别退回去只用 SetupAPI 的 FriendlyName 解析：那样虚拟串口会整条丢掉
///    （用户 2026-10-27 报的"没有识别虚拟串口"）。
/// 这里自己声明 advapi32 的三个注册表函数，不给 winapi 加 "winreg" feature ——
/// 本机 cargo 是离线环境，改 feature 会触发依赖重新解析（index 拉不到），反而编不过。
#[cfg(windows)]
fn list_serialcomm_ports() -> Vec<String> {
    use std::os::raw::c_void;

    type Hkey = *mut c_void;
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
    const KEY_READ: u32 = 0x0002_0019;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(hkey: Hkey, sub: *const u16, options: u32, sam: u32, out: *mut Hkey) -> i32;
        fn RegEnumValueW(
            hkey: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            ty: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }

    let mut out: Vec<String> = Vec::new();
    let sub: Vec<u16> = "HARDWARE\\DEVICEMAP\\SERIALCOMM\0".encode_utf16().collect();
    unsafe {
        let mut hkey: Hkey = std::ptr::null_mut();
        let hklm = HKEY_LOCAL_MACHINE as Hkey;
        if RegOpenKeyExW(hklm, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return out;
        }
        let mut index: u32 = 0;
        loop {
            let mut name_buf = [0u16; 512];
            let mut name_len: u32 = name_buf.len() as u32;
            let mut data_buf = [0u16; 256];              // 值数据是 REG_SZ（宽字符），用 u16 缓冲保证对齐
            let mut data_len: u32 = (data_buf.len() * 2) as u32;
            let mut ty: u32 = 0;
            let rc = RegEnumValueW(
                hkey,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                &mut ty,
                data_buf.as_mut_ptr() as *mut u8,
                &mut data_len,
            );
            // ⚠️ 234 = ERROR_MORE_DATA：这一条的值比 256 个宽字符还长。
            // 只跳过**这一条**（index 照常 +1 继续枚举）—— 旧写法把任何非 0 都当"枚举结束"，
            // 于是只要有不正常的值，它**后面**的端口会全部静默消失。
            if rc == 234 {
                index += 1;
                continue;
            }
            if rc != 0 {
                break;                                   // ERROR_NO_MORE_ITEMS 或出错：结束
            }
            index += 1;
            let chars = (data_len as usize / 2).min(data_buf.len());
            let mut name = String::from_utf16_lossy(&data_buf[..chars]);
            if let Some(z) = name.find('\0') {
                name.truncate(z);
            }
            let name = name.trim().to_string();
            // 只要 COMx（有的虚拟串口会把别的设备也塞进这个键）
            // ⚠️ 别写成 `name[..3]`：那是**按字节**切，非 ASCII 的值（注册表里可能被塞进任意垃圾）
            // 会落在非法字符边界上 panic —— 而这条路径是启动/刷新端口的必经之路。
            if matches!(name.get(..3), Some(head) if head.eq_ignore_ascii_case("COM")) {
                out.push(name);
            }
        }
        RegCloseKey(hkey);
    }
    out
}

/// 从友好名映射里取走某个端口（大小写不敏感：注册表与设备属性的大小写不一定一致）
#[cfg(windows)]
fn take_friendly(map: &mut HashMap<String, (String, String, String)>, port: &str) -> (String, String) {
    let key = map.keys().find(|k| k.eq_ignore_ascii_case(port)).cloned();
    match key {
        Some(k) => {
            let (friendly, product, _instance) = map.remove(&k).unwrap_or_default();
            (friendly, product)
        }
        None => (String::new(), String::new()),
    }
}

/// COM 口排序键：COM2 要排在 COM10 前面
#[cfg(windows)]
fn com_sort_key(name: &str) -> (u32, String) {
    let digits: String = name
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    (digits.parse::<u32>().unwrap_or(u32::MAX), name.to_uppercase())
}

/// 枚举所有 COM 端口：**端口集合以注册表 SERIALCOMM 为准**（虚拟串口也在里面），
/// SetupAPI 的 FriendlyName 只用来补显示名；两边取并集，避免任何一侧漏设备。
/// 端口集合不再依赖 FriendlyName 里能不能找到 "COM" —— 那正是虚拟串口被漏掉的原因。
#[cfg(windows)]
fn enumerate_ports() -> Vec<PortInfo> {
    let mut map = build_friendly_name_map();
    let mut out: Vec<PortInfo> = Vec::new();

    // 1) 注册表：系统认可的端口全集（含 com0com / VSPD / 蓝牙串口等虚拟串口）
    for name in list_serialcomm_ports() {
        let (friendly, product) = take_friendly(&mut map, &name);
        out.push(PortInfo {
            port_name: name.clone(),
            friendly_name: if friendly.is_empty() { name.clone() } else { friendly },
            product_name: product,
        });
    }

    // 2) SetupAPI 里有、注册表没报的（个别驱动只建了设备节点）——补上，双保险
    for (name, (friendly, product, _instance)) in map.into_iter() {
        if out.iter().any(|p| p.port_name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        out.push(PortInfo {
            port_name: name.clone(),
            friendly_name: if friendly.is_empty() { name.clone() } else { friendly },
            product_name: product,
        });
    }

    // 3) 按 COM 号排序，下拉里顺序稳定
    out.sort_by_key(|p| com_sort_key(&p.port_name));
    out
}

/// 获取所有可用串口列表
#[cfg(windows)]
#[tauri::command]
async fn list_ports() -> Vec<PortInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        let t0 = std::time::Instant::now();
        let ports = enumerate_ports();
        dbg_log(&format!("list_ports: {} ports, {:?}", ports.len(), t0.elapsed()));
        ports
    })
    .await
    .unwrap_or_default()
}

#[cfg(not(windows))]
#[tauri::command]
async fn list_ports() -> Vec<PortInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        use serialport::SerialPortType;
        serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let friendly = match &p.port_type {
                    SerialPortType::UsbPort(usb) => {
                        let dev_name = usb.product.as_deref()
                            .filter(|s| !s.is_empty())
                            .or_else(|| usb.manufacturer.as_deref().filter(|s| !s.is_empty()));
                        match dev_name {
                            Some(name) => format!("{} - {}", p.port_name, name),
                            None => p.port_name.clone(),
                        }
                    },
                    SerialPortType::BluetoothPort => format!("{} - 蓝牙", p.port_name),
                    _ => p.port_name.clone(),
                };
                PortInfo { port_name: p.port_name.clone(), friendly_name: friendly, product_name: String::new() }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// 打开串口（启动后台读取线程）
#[tauri::command]
fn open_port(
    state: tauri::State<'_, PortState>,
    wf_state: tauri::State<'_, WorkflowState>,
    monitor_id: String,
    port_name: String,
    baud_rate: u32,
    data_bits: u8,
    stop_bits: u8,
    parity: String,
    dtr: bool,
    rts: bool,
) -> Result<(), String> {
    // 关闭该监视器已有的连接（用 close_reader 避免旧读线程卡住阻塞重连）
    let old_reader = {
        let mut map = state.readers.write().unwrap_or_else(|e| e.into_inner());
        map.remove(&monitor_id)
    };
    if let Some(old) = old_reader {
        close_reader(old);
    }

    let mut port: Box<dyn SerialPort> = serialport::open(&port_name)
            .map_err(|e| format!("打开失败: {}", e))?;

    port.set_baud_rate(baud_rate).map_err(|e| {
        // Windows 对不支持的波特率回 ERROR_INVALID_PARAMETER(87)，serialport 只给出一句中文「参数错误」，
        // 用户看不出是「这个串口不吃这个波特率」（板载 / 虚拟 COM1 上填 2000000 就会撞上）。
        let raw = e.to_string();
        if raw.contains("参数错误") || raw.contains("Incorrect parameter") || raw.contains("Invalid argument") {
            format!(
                "设置波特率失败: 这个串口不接受 {} 波特率，请换 USB 转串口设备，或把波特率降到 115200 及以下（原始错误: {}）",
                baud_rate, raw
            )
        } else {
            format!("设置波特率失败: {}", raw)
        }
    })?;

    let db = match data_bits {
        5 => DataBits::Five, 6 => DataBits::Six, 7 => DataBits::Seven, _ => DataBits::Eight,
    };
    port.set_data_bits(db).map_err(|e| format!("设置数据位失败: {}", e))?;

    let sb = match stop_bits { 2 => StopBits::Two, _ => StopBits::One };
    port.set_stop_bits(sb).map_err(|e| format!("设置停止位失败: {}", e))?;

    let pr = match parity.as_str() {
        "even" => Parity::Even, "odd" => Parity::Odd, _ => Parity::None,
    };
    port.set_parity(pr).map_err(|e| format!("设置校验位失败: {}", e))?;

    port.set_timeout(std::time::Duration::from_millis(10))
        .map_err(|e| format!("设置超时失败: {}", e))?;

    port.write_data_terminal_ready(dtr).map_err(|e| format!("DTR 设置失败: {}", e))?;
    port.write_request_to_send(rts).map_err(|e| format!("RTS 设置失败: {}", e))?;

    // 创建读取线程，同步已有的工作流规则
    let hs = hs_slot(&state.qcmd_hs, &monitor_id);    // 快速指令的等待状态：读线程与前端共用这一份
    let reader = PortReader::new(port, wf_state.regex_cache.clone(), hs, monitor_id.clone());
    {
        let rules_map = wf_state.rules.lock().unwrap_or_else(|e| e.into_inner());
        let dirs_map = wf_state.log_dirs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rules) = rules_map.get(&monitor_id) {
            reader.update_rules(rules.clone());
        }
        if let Some(dir) = dirs_map.get(&monitor_id) {
            reader.update_log_dir(dir.clone());
        }
    }
    let mut guard = state.readers.write().unwrap_or_else(|e| e.into_inner());
    guard.insert(monitor_id, reader);

    Ok(())
}

/// 停止读线程并尝试快速释放串口（#15/#16/#18）
/// 之前 close_port 先 `port.lock()` 再 drop，若读线程正阻塞在 read 上
/// （部分 USB 转串口驱动不按超时返回），会永久卡住命令线程 → 端口不释放/发送无响应。
/// 这里改为：先置 stop → try_lock 快速清理 → 等待读线程退出（带 200ms 上限），
/// 超时则放弃等待，读线程作为后台线程自行退出。
fn close_reader(mut reader: PortReader) {
    use std::time::{Duration, Instant};
    reader.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    // 尝试快速清理（拿不到锁说明读线程正忙，跳过即可）
    if let Ok(mut port) = reader.port.try_lock() {
        let _ = port.flush();
        let _ = port.clear(ClearBuffer::All);
    }
    // 等待读线程退出，最多 200ms；超时不再阻塞（读线程最终自行退出并释放句柄）
    if let Some(h) = reader.read_handle.take() {
        let deadline = Instant::now() + Duration::from_millis(200);
        while !h.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if h.is_finished() {
            let _ = h.join();
        } else {
            std::mem::forget(h);
        }
    }
    // 其余工作线程（工作流/动作）消费 channel，读线程退出后自然结束
    drop(reader);
}

/// 关闭串口（停止读取线程）
#[tauri::command]
fn close_port(state: tauri::State<'_, PortState>, monitor_id: String) -> Result<(), String> {
    let reader = {
        let mut map = state.readers.write().unwrap_or_else(|e| e.into_inner());
        map.remove(&monitor_id)
    };
    if let Some(reader) = reader {
        close_reader(reader);
    }
    // 快速指令的"等回话"状态：断开就别留着（下一次 arm 会重建一份干净的）
    {
        let mut hsmap = state.qcmd_hs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hs) = hsmap.remove(&monitor_id) {
            if let Ok(mut g) = hs.lock() { g.stop(); }
        }
    }
    Ok(())
}

/* ===== 快速指令：等回话的四个命令 =====
   前端循环发送的节奏是：arm → send → 轮询 state → 按结论走下一步。
   ⚠️ **arm 必须排在 send 之前**：反过来的话，设备的回话可能赶在 arm 之前到达，
   被当成"上一条的迟到数据"丢掉 —— 那这一条就必然白等到超时。 */

/* ⚠️ DSL（等回话 / 期望 / 重试 / 跳转）2026-11 停用。
   用户要求把"等回话/期望/重试/跳转"这套机制注释掉，于是**四个 qcmd_hs_* 命令的实现整段注释**，
   只保留命令签名（前端 invoke 的白名单不必跟着改，恢复时取消注释即可）。
   停用期间：
     · qcmd_hs_arm 永远返回 armed=false —— 前端即便调了也不会进入"等回话"；
     · qcmd_hs_state 永远 idle；
     · feed / stop 是空操作。
   `QcmdHs` / `hs_slot` / `hs_feed` 三个定义**留着**（含它们的单测），将来放回来直接接上。 */

/// 开始等一条指令的回话。`expect` 是自定义成功词（`|` 分隔，与文件里的「期望」列同一套写法）
#[tauri::command]
fn qcmd_hs_arm(
    state: tauri::State<'_, PortState>,
    monitor_id: String,
    expect: String,
    timeout_ms: u64,
) -> Result<serde_json::Value, String> {
    // ---- 原实现（DSL 停用，注释保留）----
    // if expect.len() > HS_MAX_EXPECT * HS_MAX_EXPECT_LEN {
    //     return Err(format!("期望词太长（上限 {} 字符）", HS_MAX_EXPECT * HS_MAX_EXPECT_LEN));
    // }
    // let timeout_ms = timeout_ms.min(600_000);        // 与面板的上限一致
    // let hs = hs_slot(&state.qcmd_hs, &monitor_id);
    // let list: Vec<String> = expect.split('|').map(|s| s.to_string()).collect();
    // let mut g = hs.lock().map_err(|_| "等待状态锁不可用".to_string())?;
    // g.arm(list, timeout_ms);
    // Ok(serde_json::json!({ "armed": true, "timeoutMs": timeout_ms }))
    let _ = (state, monitor_id, expect, timeout_ms);
    Ok(serde_json::json!({ "armed": false, "disabled": true }))
}

/// 问一句"这条有结论了吗"。**超时也在这里结算** —— 不另起定时器，也就没有悬挂状态。
#[tauri::command]
fn qcmd_hs_state(state: tauri::State<'_, PortState>, monitor_id: String) -> serde_json::Value {
    // ---- 原实现（DSL 停用，注释保留）----
    // let hs = hs_slot(&state.qcmd_hs, &monitor_id);
    // let mut g = hs.lock().unwrap_or_else(|e| e.into_inner());
    // let st = g.poll();
    // let elapsed = g.armed_at.map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
    // serde_json::json!({ "state": st.as_str(), "busy": g.busy, "elapsedMs": elapsed, "lastLines": g.last_lines.clone() })
    let _ = (state, monitor_id);
    serde_json::json!({ "state": "idle", "busy": false, "elapsedMs": 0, "lastLines": [], "disabled": true })
}

/// 喂一块收到的数据（**WSL 路径用**：数据只有前端拉得到，而判定要留在 Rust 这一份）。
/// 串口路径**不走这里** —— 它的读线程直接喂，免得同一块数据被喂两遍、把一个 OK 算成两次。
#[tauri::command]
fn qcmd_hs_feed(state: tauri::State<'_, PortState>, monitor_id: String, data: Vec<u8>) -> Result<(), String> {
    // ---- 原实现（DSL 停用，注释保留）----
    // if data.len() > HS_MAX_FEED {
    //     return Err(format!("一次喂进来的数据太多（上限 {} 字节）", HS_MAX_FEED));
    // }
    // let hs = hs_slot(&state.qcmd_hs, &monitor_id);
    // hs_feed(&hs, &data);
    let _ = (state, monitor_id, data);
    Ok(())
}

/// 停掉等待（用户关循环 / 断开连接时清干净，不留"还在等"的悬挂状态）
#[tauri::command]
fn qcmd_hs_stop(state: tauri::State<'_, PortState>, monitor_id: String) {
    // ---- 原实现（DSL 停用，注释保留）----
    // let hs = hs_slot(&state.qcmd_hs, &monitor_id);
    // // 尾分号不是多余的：不写它，这一句就是尾表达式，临时 guard 会比 `hs` 晚析构（E0597）
    // if let Ok(mut g) = hs.lock() { g.stop(); };
    let _ = (state, monitor_id);
}

/// 从缓冲区读取数据（毫秒级，不阻塞）
/// read_data 的返回：字节 + 本次「因缓冲超限被丢弃」的字节数（正常恒为 0）
#[derive(serde::Serialize)]
struct ReadDataResult {
    bytes: Vec<u8>,
    dropped: u64,
}

#[tauri::command]
fn read_data(state: tauri::State<'_, PortState>, monitor_id: String) -> Result<ReadDataResult, String> {
    let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
    if let Some(reader) = map.get(&monitor_id) {
        if reader.disconnected.load(std::sync::atomic::Ordering::Relaxed) {
            // 断开上报只触发一次，避免轮询期间重复上报
            if !reader.disconnect_reported.swap(true, std::sync::atomic::Ordering::Relaxed) {
                report_error("设备已断开连接", "read_data");
            }
            return Err("设备已断开连接".into());
        }
        Ok(ReadDataResult { bytes: reader.read_all(), dropped: reader.take_dropped() })
    } else {
        // 未连接是前端高频轮询的常态（用户关闭连接后仍 poll），不触发错误上报，避免风暴
        Err("未连接串口".into())
    }
}

/// 读取工作流触发事件（前端轮询显示 [Auto] 消息）
#[tauri::command]
fn read_workflow_events(state: tauri::State<'_, PortState>, monitor_id: String) -> Vec<String> {
    let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
    if let Some(reader) = map.get(&monitor_id) {
        reader.read_events()
    } else {
        vec![]
    }
}

/// 带超时获取串口锁：读线程正常周期性持锁，若某驱动忽略读超时而长期持锁，
/// 写命令的 `lock()` 会无限卡死（E5）。改用 try_lock 轮询，超时返回明确错误，主线程不会被冻结。
fn lock_port_with_timeout(
    port_arc: &std::sync::Arc<std::sync::Mutex<Box<dyn SerialPort>>>,
    timeout_ms: u64,
) -> Result<std::sync::MutexGuard<'_, Box<dyn SerialPort>>, String> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match port_arc.try_lock() {
            Ok(g) => return Ok(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err("串口无响应（读线程占用或驱动卡顿）".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// 发送数据。写阻塞（设备不读时 WriteFile 可无限阻塞）移到 spawn_blocking，主线程不冻结；
/// 锁也带超时，避免读线程持锁时无限等待。
#[tauri::command]
async fn send_data(state: tauri::State<'_, PortState>, monitor_id: String, data: Vec<u8>) -> Result<usize, String> {
    let port_arc = {
        let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
        match map.get(&monitor_id) {
            Some(reader) => reader.port.clone(),
            None => {
                report_error("未连接串口", "send_data");
                return Err("未连接串口".into());
            }
        }
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut port = lock_port_with_timeout(&port_arc, 500)?;
        port.write_all(&data).map_err(|e| {
            report_error(&format!("发送失败: {}", e), "send_data");
            format!("发送失败: {}", e)
        })?;
        port.flush().ok();
        Ok(data.len())
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 实时设置 DTR 信号
#[tauri::command]
fn set_dtr(state: tauri::State<'_, PortState>, monitor_id: String, level: bool) -> Result<(), String> {
    let port_arc = {
        let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
        match map.get(&monitor_id) {
            Some(reader) => reader.port.clone(),
            None => {
                report_error("未连接串口", "set_dtr");
                return Err("未连接串口".into());
            }
        }
    };
    let mut port = lock_port_with_timeout(&port_arc, 500)?;
    port.write_data_terminal_ready(level).map_err(|e| {
        report_error(&format!("DTR 设置失败: {}", e), "set_dtr");
        format!("DTR 设置失败: {}", e)
    })
}

/// 实时设置 RTS 信号
#[tauri::command]
fn set_rts(state: tauri::State<'_, PortState>, monitor_id: String, level: bool) -> Result<(), String> {
    let port_arc = {
        let map = state.readers.read().unwrap_or_else(|e| e.into_inner());
        match map.get(&monitor_id) {
            Some(reader) => reader.port.clone(),
            None => {
                report_error("未连接串口", "set_rts");
                return Err("未连接串口".into());
            }
        }
    };
    let mut port = lock_port_with_timeout(&port_arc, 500)?;
    port.write_request_to_send(level).map_err(|e| {
        report_error(&format!("RTS 设置失败: {}", e), "set_rts");
        format!("RTS 设置失败: {}", e)
    })
}

// ===== 自动化工作流命令 =====

/// 检查收到的数据是否匹配工作流规则，匹配则执行动作
/// 匹配阶段短暂持锁，执行阶段单独加锁避免阻塞串口读取
#[tauri::command]
fn check_workflow_matches(
    wf_state: tauri::State<'_, WorkflowState>,
    port_state: tauri::State<'_, PortState>,
    monitor_id: String,
    data: Vec<u8>,
) -> Vec<serde_json::Value> {
    // 阶段1：短暂持锁，收集匹配的规则（克隆动作数据）
    let (log_dir, matched_rules) = {
        let rules = wf_state.rules.lock().unwrap_or_else(|e| e.into_inner());
        let log_dirs = wf_state.log_dirs.lock().unwrap_or_else(|e| e.into_inner());
        let log_dir = log_dirs.get(&monitor_id).cloned().unwrap_or_default();
        let Some(monitor_rules) = rules.get(&monitor_id) else {
            return vec![];
        };
        let mut matched = vec![];
        for rule in monitor_rules {
            if !rule.running || rule.conditions.is_empty() { continue; }
            if rule.conditions.iter().all(|c| match_condition(c, &data, &wf_state.regex_cache)) {
                matched.push((rule.id.clone(), rule.name.clone(), rule.actions.clone()));
            }
        }
        (log_dir, matched)
    }; // 锁在此释放

    // 阶段2：无锁执行动作，每个动作单独加锁
    let mut result = vec![];
    for (id, name, actions) in matched_rules {
        let sent = execute_workflow_actions(&actions, &monitor_id, &port_state.readers, &log_dir, &data);
        result.push(serde_json::json!({ "id": id, "name": name, "sent": sent }));
    }
    result
}

/// 保存工作流规则到内存（前端编辑后调用）
#[tauri::command]
fn save_workflows(
    state: tauri::State<'_, WorkflowState>,
    port_state: tauri::State<'_, PortState>,
    monitor_id: String,
    workflows_json: String,
) -> Result<(), String> {
    let rules: Vec<WorkflowRule> = serde_json::from_str(&workflows_json)
        .map_err(|e| format!("解析工作流数据失败: {}", e))?;
    // 更新 WorkflowState（供前端读取）
    {
        let mut map = state.rules.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(monitor_id.clone(), rules.clone());
    }
    // 同步更新 PortReader 中的规则（供后台线程使用）
    {
        let map = port_state.readers.read().unwrap_or_else(|e| e.into_inner());
        if let Some(reader) = map.get(&monitor_id) {
            reader.update_rules(rules);
        }
    }
    Ok(())
}

/// 加载工作流规则（返回 JSON 字符串）
#[tauri::command]
fn load_workflows(
    state: tauri::State<'_, WorkflowState>,
    monitor_id: String,
) -> String {
    let map = state.rules.lock().unwrap_or_else(|e| e.into_inner());
    let rules = map.get(&monitor_id).cloned().unwrap_or_default();
    serde_json::to_string(&rules).unwrap_or_else(|_| "[]".to_string())
}

/// 启动时从配置初始化所有监视器的工作流规则
#[tauri::command]
fn init_workflows(
    state: tauri::State<'_, WorkflowState>,
    port_state: tauri::State<'_, PortState>,
    config_json: String,
) -> Result<(), String> {
    let cfg: serde_json::Value = serde_json::from_str(&config_json)
        .map_err(|e| format!("解析配置失败: {}", e))?;
    let mut map = state.rules.lock().unwrap_or_else(|e| e.into_inner());
    let mut dirs = state.log_dirs.lock().unwrap_or_else(|e| e.into_inner());
    let readers = port_state.readers.read().unwrap_or_else(|e| e.into_inner());
    if let Some(monitors) = cfg.get("monitors").and_then(|m| m.as_object()) {
        for (mid, mc) in monitors {
            if let Some(wf_arr) = mc.get("workflows").and_then(|w| w.as_array()) {
                let rules: Vec<WorkflowRule> = wf_arr.iter()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect();
                // 同步到 PortReader
                if let Some(reader) = readers.get(mid) {
                    reader.update_rules(rules.clone());
                }
                map.insert(mid.clone(), rules);
            }
            if let Some(ld) = mc.get("logDir").and_then(|l| l.as_str()) {
                if !ld.is_empty() {
                    if let Some(reader) = readers.get(mid) {
                        reader.update_log_dir(ld.to_string());
                    }
                    dirs.insert(mid.clone(), ld.to_string());
                }
            }
        }
    }
    Ok(())
}

/// 更新监视器的日志目录
#[tauri::command]
fn update_workflow_log_dir(
    state: tauri::State<'_, WorkflowState>,
    port_state: tauri::State<'_, PortState>,
    monitor_id: String,
    log_dir: String,
) {
    {
        let mut dirs = state.log_dirs.lock().unwrap_or_else(|e| e.into_inner());
        dirs.insert(monitor_id.clone(), log_dir.clone());
    }
    let readers = port_state.readers.read().unwrap_or_else(|e| e.into_inner());
    if let Some(reader) = readers.get(&monitor_id) {
        reader.update_log_dir(log_dir);
    }
}

/// 更新监视器的行尾设置（供工作流使用）
#[tauri::command]
fn update_workflow_line_ending(
    port_state: tauri::State<'_, PortState>,
    monitor_id: String,
    line_ending: String,
) {
    let readers = port_state.readers.read().unwrap_or_else(|e| e.into_inner());
    if let Some(reader) = readers.get(&monitor_id) {
        reader.update_line_ending(line_ending);
    }
}

/// 选择日志文件目录（使用原生对话框）
#[tauri::command]
fn choose_log_directory() -> Result<Option<String>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择日志保存目录")
        .pick_folder()
        .map(|path| path.to_string_lossy().to_string());
    // 记录最近一次选择，供 save_log 校验（防止前端调用 save_log 写任意路径）
    if let Some(dir) = picked.clone() {
        let cache = LAST_LOG_DIR.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut c) = cache.lock() {
            *c = Some(dir);
        }
    }
    Ok(picked)
}

/// 将 PowerShell 脚本编码为 -EncodedCommand 需要的 UTF-16LE Base64
fn encode_ps_command(script: &str) -> String {
    use base64::Engine;
    let mut u16: Vec<u8> = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        u16.extend_from_slice(&u.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(&u16)
}

/// 生成不可预测的临时文件后缀（时间戳 + 进程 id 混合），
/// 用于提权结果文件命名，降低同用户进程预置/劫持临时文件的风险
fn temp_rand_suffix() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ (std::process::id() as u64).rotate_left(32) ^ (nanos.rotate_left(17))
}

/// 获取所有串口（包括已映射到WSL的）
#[tauri::command]
/// 通过 UAC 提权执行 usbipd list，返回 stdout 内容
fn run_usbipd_list_elevated() -> Option<String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LIST_COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique_id = LIST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_result = std::env::temp_dir().join(format!(
        "usbipd_list_{}_{}_{}.txt",
        std::process::id(),
        unique_id,
        temp_rand_suffix()
    ));
    let tmp_result_str = tmp_result.to_str().unwrap_or("C:\\Temp\\usbipd_list.txt");

    let ps_script = format!(
        "try {{ \
           $out = & usbipd.exe list 2>&1 | Out-String; \
           $out | Out-File -FilePath '{result}' -Encoding UTF8; \
         }} catch {{ \
           $_.Exception.Message | Out-File -FilePath '{result}' -Encoding UTF8; \
         }}",
        result = tmp_result_str
    );

    // 通过 -EncodedCommand 传脚本内容，避免写可预测的临时 .ps1 被同用户进程替换（TOCTOU）
    let _ = std::fs::remove_file(&tmp_result);
    let encoded = encode_ps_command(&ps_script);
    // 不再使用 -Wait：UAC 弹窗未被确认时 -Wait 会永久挂起，导致界面卡死
    // -WindowStyle Hidden：隐藏提权后 PowerShell 的控制台窗口，避免"授权终端一闪而过"
    // 捕获启动退出码：非零（UAC 可能被拒绝）用较短等待；零（UAC 已同意）给 usbipd 足够时间。
    let launch_status = hidden_command("powershell")
        .args(["-NonInteractive", "-Command"])
        .arg(format!("Start-Process -FilePath 'powershell' -ArgumentList '-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-NonInteractive','-EncodedCommand','{}' -Verb RunAs -WindowStyle Hidden", encoded))
        .status();
    let ok = launch_status.map(|s| s.success()).unwrap_or(false);
    let poll_secs: u64 = if ok { 10 } else { 8 };
    // 轮询结果文件直到超时（UAC 未确认也不会永久阻塞）
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(poll_secs);
    while !tmp_result.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::thread::sleep(std::time::Duration::from_millis(200)); // 等待文件写入完成

    let result = std::fs::read_to_string(&tmp_result).ok();
    let _ = std::fs::remove_file(&tmp_result);
    result
}

/// WSL 映射列表的**设备名过滤词**（全部小写、不含空格 —— 比较前设备名会被折叠成同样形式）。
///
/// 为什么要有这份表：`usbipd list` 会把**本机所有 USB 设备**都列出来，而状态判定把
/// `Not shared` 里的 "shared" 也算成 connected（见 `list_wsl_devices_blocking`），
/// 于是机内一堆固定外设都会挤进映射列表。串口/蓝牙/网卡走各自的面板，指纹与摄像头
/// 映射进 WSL 既没有用途、又会占着设备（指纹映射走会让 Windows Hello 登录失效）。
///
/// ⚠️ 加词只加**功能词**（这东西是什么设备），**别加厂商词**（`goodix`、`realtek` 这类）：
/// 同一家厂商既做指纹也做 BLE、既做网卡也做串口桥，按厂商过滤会连带隐藏用户真想映射的设备。
/// 2026-10 用户报的 "Goodix fingerprint" / "Integrated Camera" 就是下面这两组补的，
/// 它们靠 `fingerprint` / `camera` 命中，不需要写厂商名。
///
/// 折叠空格后再比，所以 `USB 输入设备` 这种带空格的词一律写成没有空格的形式。
const WSL_USB_NAME_FILTERS: &[&str] = &[
    // 串口（该在「串口」面板里选，不是拿来映射的）
    "通信端口", "通讯端口", "communicationsport",
    // 蓝牙（走 BLE 面板）
    "蓝牙", "bluetooth",
    // Windows 内置 HID / DSL 设备
    "usb输入设备", "usb-baseddslinstrument",
    // 网卡 —— **有线无线一律不映射**（2026-10 用户明确口径："网卡不进入映射"）。
    // 理由：映射进 WSL 会顶掉 WSL 自己的网络；而且 USB 网卡映射走后本机也少一块网卡。
    // ⚠️ 这组词是 2026-10 用户报「Realtek USB GbE Family Controller 还在待映射列表里」之后补全的：
    // 当时只有 `ethernet / 网络适配器 / networkadapter / lan`，而 Realtek 网卡的设备名里
    // **只有 `GbE`（Gigabit Ethernet）没有 `Ethernet`**，`lan` 也不是它的子串
    // （折叠成 `realtekusbgbefamilycontroller`，里面没有 lan），于是它从词表底下漏了过去。
    // 补的时候按**"这一类网卡会怎么自称"**成组补，不是只补那一个型号 —— 换个型号又漏一个最费事：
    //   · 速率写法：`gbe` / `gigabit`（还有 `2.5GbE` / `10GbE`）—— `ethernet` 已覆盖带全拼的
    //   · 系列写法：`familycontroller` 是 Windows 给 Realtek 网卡系列的命名（GbE / FE / 2.5GbE Family
    //     Controller 都落在它上面）。它不含厂商名，且**没有别的设备类别用这个写法**，所以不算厂商词；
    //     真有一天它误伤了谁，第一个该删的就是它。
    //   · 无线：`wireless` / `wifi` / `wi-fi` / `无线`（USB 无线网卡同样是网卡）
    //   · 中文：`网络适配器` / `以太网` / `网卡`（usbipd 报中文名时命中）
    // ⛔ 两条别加：`realtek` 这类**厂商词**（Realtek 也做蓝牙/读卡器，按厂商过滤会连带隐藏真想映射的
    // 设备，见本表开头的约定）；`fe` / `nic` 这类**两三个字母的词**（`fe` 会命中 Surface/… 一堆无关名字，
    // `nic` 会命中 electro**nic** / tech**nic** —— 宁可用 `familycontroller` 兜住 Realtek 那一家）。
    "ethernet", "网络适配器", "networkadapter", "lan", "gbe", "gigabit", "familycontroller",
    "wireless", "wifi", "wi-fi", "无线", "以太网", "网卡",
    // 指纹 / 生物识别（Windows Hello 专用；映射走 = 本机登录设备被 WSL 抢走）
    "fingerprint", "指纹", "biometric", "生物识别",
    // 摄像头 / 采集类（内置摄像头映射进 WSL 没有用途）
    "camera", "webcam", "摄像头", "摄像", "相机",
];

/// 设备名是否命中 [`WSL_USB_NAME_FILTERS`]（命中 = 不出现在 WSL 映射列表里）。
///
/// 比较前统一小写 + 去掉所有空格：usbipd 报出来的名字里有 `Integrated Camera` 这种
/// 带空格、大小写不定的形式，不折叠就会漏掉一半写法。
fn wsl_usb_name_is_filtered(name: &str) -> bool {
    let normalized = name.to_lowercase().replace(' ', "");
    WSL_USB_NAME_FILTERS.iter().any(|f| normalized.contains(f))
}

/// 阻塞式实现：在 spawn_blocking 中执行，避免同步命令占用主线程卡住整个 UI。
/// 取消映射后前端会密集重扫本命令（device-changed + 重试），并发时靠 WSL_SHELL_CMD_LOCK 串行。
fn list_wsl_devices_blocking() -> Result<Vec<serde_json::Value>, String> {
    // 检查 WSL 是否正在运行（取第一个运行中的发行版，用于解析 WSL 侧设备路径）
    let distro = check_wsl_running().and_then(|d| d.into_iter().next()).unwrap_or_default();
    let wsl_running = !distro.is_empty();

    // 用带 kill 的 run_output_timeout_checked：usbipd 卡死时杀掉子进程，避免泄漏孤儿线程/进程
    // 缩短超时：usbipd list 在无 WSL / 未授权环境下可能卡住，避免拖垮 WSL 面板加载
    let mut cmd = hidden_command("usbipd");
    cmd.args(["list"]);
    // 仅当 usbipd list 执行失败/超时才提权；成功（即使无已 attach 设备）直接使用输出，
    // 避免"无设备"时无谓触发 UAC 提权导致加载拖慢/超时。
    // ⚠️ 启动失败（多半是 usbipd 没装）**不提权**：提权也救不了，只会凭空弹一次 UAC（评审 M3）。
    let list_str = match run_output_timeout_checked(&mut cmd, 3000) {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_string(),
        Ok(_) => {
            dbg_log("usbipd list 非零退出，尝试提权执行");
            run_usbipd_list_elevated().unwrap_or_default()
        }
        Err(RunCmdError::Spawn(e)) => {
            dbg_log(&format!("无法启动 usbipd（多半未安装）：{}", e));
            String::new()
        }
        Err(e @ RunCmdError::Timeout(_)) => {
            dbg_log(&format!("usbipd list {}，尝试提权执行", e.message()));
            run_usbipd_list_elevated().unwrap_or_default()
        }
    };

    let mut devices: Vec<serde_json::Value> = Vec::new();

    if !list_str.is_empty() {
            for line in usbipd_connected_lines(&list_str) {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 3 && parts[0].contains('-') {
                    let busid = parts[0].to_string();
                    let line_upper = line.to_uppercase();

                    let status = if line_upper.contains("ATTACHED") {
                        "attached"
                    } else if line_upper.contains("CONNECTED") || line_upper.contains("SHARED") {
                        "connected"
                    } else {
                        "other"
                    };

                    if status == "other" {
                        continue;
                    }

                    // usbipd list 格式: BUSID VID:PID DEVICE... STATE
                    // STATE 可能是 "Shared" / "Attached" / "Connected" / "Not shared"
                    let vidpid = parts.get(1).unwrap_or(&"").to_string();
                    let name = {
                        let name_parts = &parts[2..];
                        let end = if name_parts.last().map(|s| s.to_lowercase()) == Some("shared".into()) {
                            let last2 = name_parts.len();
                            if last2 >= 2 && name_parts[last2-2].to_lowercase() == "not" {
                                last2 - 2
                            } else {
                                last2 - 1
                            }
                        } else if name_parts.last().map(|s| matches!(s.to_lowercase().as_str(), "attached" | "connected")) == Some(true) {
                            name_parts.len() - 1
                        } else {
                            name_parts.len()
                        };
                        if end > 0 {
                            name_parts[..end].join(" ")
                        } else {
                            format!("USB Device ({})", busid)
                        }
                    };
                    // 去掉 usbipd 名称末尾的 Windows 侧 COM 后缀，如 "USB 串行设备 (COM38)" -> "USB 串行设备"
                    let name = strip_windows_com_suffix(&name);

                    // 机内固定外设（指纹 / 摄像头 / 蓝牙 / 网卡 …）不进映射列表，见 WSL_USB_NAME_FILTERS
                    if wsl_usb_name_is_filtered(&name) {
                        continue;
                    }

                    let has_com = line.find("COM").is_some();
                    let port = if let Some(com_match) = line.find("COM") {
                        let rest = &line[com_match..];
                        if let Some(end) = rest.find(|c: char| !c.is_alphanumeric()) {
                            rest[..end].to_string()
                        } else {
                            rest.to_string()
                        }
                    } else {
                        String::from("-")
                    };

                    // usbipd 报告 "Attached" 且 WSL 正在运行时视为已映射
                    let is_mapped = status == "attached" && wsl_running;

                    devices.push(serde_json::json!({
                        "busid": busid,
                        "vidpid": vidpid,
                        "port": port,
                        "name": name,
                        "hasCom": has_com,
                        "status": if is_mapped { "mapped" } else { "unmapped" }
                    }));
                }
            }
    }

    // usbipd 5.3 的 Description 里 COM 后缀可能过期/撞号（实机 CH343 实际 COM16，list 却写
    // COM9，与另一台「USB 串行设备」同号）。用 InstanceId 对照 Windows 当前端口表改回真实
    // COM 口：界面显示、停掉旧监控、自动映射都靠这个 port；映射本身已经改用 busid 寻址。
    let instance_to_com = build_instance_to_com_map();
    if !instance_to_com.is_empty() {
        let busid_to_instance = usbipd_state_busid_instances();
        for d in devices.iter_mut() {
            let Some(busid) = d.get("busid").and_then(|v| v.as_str()) else { continue };
            let Some(instance) = busid_to_instance.get(busid) else { continue };
            if let Some(com) = instance_to_com.get(instance) {
                d["port"] = serde_json::Value::String(com.clone());
                d["hasCom"] = serde_json::Value::Bool(true);
            }
        }
    }

    // 为已映射设备解析 WSL 侧设备路径与序列号（按 sysfs 的 idVendor:idProduct 匹配 VID:PID）
    if wsl_running {
        let mut vid_to_path: HashMap<String, String> = HashMap::new();
        let mut vid_to_serial: HashMap<String, String> = HashMap::new();
        for (path, _name, vidpid, serial) in list_wsl_tty_details(&distro) {
            if !vidpid.is_empty() {
                if !serial.is_empty() {
                    vid_to_serial.insert(vidpid.clone(), serial);
                }
                vid_to_path.insert(vidpid, path);
            }
        }
        for d in devices.iter_mut() {
            let vidpid = d.get("vidpid").and_then(|v| v.as_str()).unwrap_or("").to_uppercase();
            if !vidpid.is_empty() {
                // 序列号用于区分同型号设备（仅已映射设备在 WSL 中可见，可解析到）
                if let Some(serial) = vid_to_serial.get(&vidpid) {
                    d["wslSerial"] = serde_json::Value::String(serial.clone());
                }
            }
            if d.get("status").and_then(|v| v.as_str()) == Some("mapped") {
                if let Some(path) = vid_to_path.get(&vidpid) {
                    d["wslPath"] = serde_json::Value::String(path.clone());
                }
            }
        }
    }

    Ok(devices)
}

#[tauri::command]
async fn list_wsl_devices() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(list_wsl_devices_blocking)
        .await
        .map_err(|e| format!("任务执行失败: {}", e))?
}

fn decode_utf32_lossy(raw: &[u8]) -> String {
    raw.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .filter_map(|cp| char::from_u32(cp))
        .collect()
}

fn decode_wsl_output(raw: &[u8]) -> String {
    if raw.len() >= 4 {
        // 检测 UTF-32LE BOM：FF FE 00 00（可靠）
        if raw[0] == 0xFF && raw[1] == 0xFE && raw[2] == 0x00 && raw[3] == 0x00 {
            return decode_utf32_lossy(&raw[4..]);
        }
        // 检测 UTF-32BE BOM：00 00 FE FF（可靠）
        if raw[0] == 0x00 && raw[1] == 0x00 && raw[2] == 0xFE && raw[3] == 0xFF {
            return raw[4..].chunks_exact(4)
                .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                .filter_map(|cp| char::from_u32(cp))
                .collect();
        }
    }
    if raw.len() >= 2 {
        // 检测 UTF-16LE BOM：FF FE（可靠）
        if raw[0] == 0xFF && raw[1] == 0xFE {
            let u16_vec: Vec<u16> = raw[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&u16_vec);
        }
        // 检测 UTF-16BE BOM：FE FF
        if raw[0] == 0xFE && raw[1] == 0xFF {
            let u16_vec: Vec<u16> = raw[2..]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&u16_vec);
        }
        // 无 BOM：默认按 UTF-16LE 处理（wsl --list 最常见编码）
        if raw.len() % 2 == 0 && raw.len() >= 4 {
            let null_count = raw.iter().enumerate().skip(1).step_by(2).filter(|(_, b)| **b == 0).count();
            if null_count > 0 {
                let u16_vec: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                return String::from_utf16_lossy(&u16_vec);
            }
        }
    }
    String::from_utf8_lossy(raw).to_string()
}

/// `wsl --list --verbose` 里的一行发行版（解析产物；**不猜、不补默认值**）
#[derive(Debug, Clone)]
struct WslDistroRow {
    name: String,
    is_default: bool,
    running: bool,
}

/// STATE 列是否表示"运行中"（英文 / 中文都认）
fn wsl_state_is_running(state: &str) -> bool {
    let s = state.to_lowercase();
    s.contains("running") || s.contains("运行")
}

/// STATE 列是否是 WSL 已知的状态词。
/// ⚠️ 必须按**整段 token** 判（前缀匹配），**不能用 `contains`**：
/// `适用于 Linux 的 Windows 子系统没有已**安装**的分发版。` 这种说明句里的「安装」二字
/// 一旦被 `contains` 命中，整句话就会被当成一条"状态是安装/名字是前半句"的发行版行。
fn wsl_state_is_known(state: &str) -> bool {
    let s = state.to_lowercase();
    const EN: [&str; 8] = ["running", "stopped", "installing", "uninstalling", "converting", "exporting", "starting", "stopping"];
    const ZH: [&str; 9] = ["运行", "停止", "安装", "卸载", "转换", "导出", "启动", "正在", "已"];
    EN.iter().any(|k| s.starts_with(k)) || ZH.iter().any(|k| s.starts_with(k))
}

/// 取 WSL 原始输出里最要紧的几行，用于报错文案（**只做展示，绝不拿来当发行版名**）
fn wsl_output_excerpt(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    lines.truncate(3);
    lines.join(" / ")
}

/// 解析 `wsl --list --verbose`。
///
/// ⚠️ **解析不出来时必须返回 Err，绝不能"挑一个 token 当发行版名"。**
/// 2026-10-14 的事故就出在这里：升级 WSL 3.0.3 之后 `wsl -l -v` 回了一段
/// `错误代码: 0 / 拒绝访问 Wsl/E_ACCESSDENIED / 请打开 https://github.com/microsoft/WSL/issues 反馈`，
/// 老解析把首行的 `错误代码:` 当成了发行版名 —— 界面上因此多出一张「错误代码:」卡片；
/// 点它的「启动」→ `wt -p 错误代码:` 找不到同名 profile → Windows Terminal **静默改用默认 profile**
/// （Windows PowerShell），用户看到的就是"打不开 WSL、打开的是 PowerShell"。
///
/// 判据（**以"整段状态词"为锚点**，两种切法都不会把名字切坏）：
/// ① 找到第一个**整段**就是已知状态词的 token → 名字在它左边（**含空格的名字照样完整**）、
///    VERSION 在它右边（有内容就必须是纯数字，否则不算这一列）；
/// ② 状态词一个都不认识时兜底：最右一段是纯数字（= 有 VERSION 列）且左边还有两段以上 →
///    仍按列表行收下、名字取第一段（老版本 / 异体措辞不该让发行版从面板上消失）。
/// 报错文本两条都进不来：`错误代码: 0` 只有两段、没有状态词；`请打开 <url> 反馈` 也一样；
/// `适用于 Linux 的 Windows 子系统没有已安装的分发版。` 的「安装」在整段里不是开头，命中不了。
/// 表头按 NAME/名称/VERSION/版本 跳过，且**不要求表头存在**（非中英文系统照样能用）。
fn parse_wsl_list_verbose(text: &str) -> Result<Vec<WslDistroRow>, String> {
    let mut rows: Vec<WslDistroRow> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() { continue; }
        let lower = line.to_lowercase();
        if lower.starts_with("name") || lower.starts_with("名称")
            || lower.starts_with("version") || lower.starts_with("版本") { continue; }
        if let Some(row) = wsl_distro_row_from_line(line) {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return Err(wsl_output_excerpt(text));
    }
    Ok(rows)
}

/// 把一行解析成发行版；不是列表行就 None（**绝不硬凑名字**）
fn wsl_distro_row_from_line(line: &str) -> Option<WslDistroRow> {
    let is_default = line.starts_with('*');
    let rest = if is_default { line[1..].trim_start() } else { line };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() < 2 { return None; }

    // ① 以整段状态词为锚点
    for i in 1..parts.len() {
        if !wsl_state_is_known(parts[i]) { continue; }
        // 状态词右边若还有内容，它只能是 VERSION（纯数字）；否则说明这个 token 是名字的一部分
        if let Some(v) = parts.get(i + 1) {
            if !(!v.is_empty() && v.chars().all(|c| c.is_ascii_digit())) { continue; }
        }
        return Some(WslDistroRow {
            name: parts[..i].join(" "),
            is_default,
            running: wsl_state_is_running(parts[i]),
        });
    }

    // ② 状态词不认识时的兜底：最右一段是纯数字 = 有 VERSION 列（老版本 / 别的措辞）
    let last = parts[parts.len() - 1];
    let last_is_version = !last.is_empty() && last.chars().all(|c| c.is_ascii_digit());
    if last_is_version && parts.len() >= 3 {
        return Some(WslDistroRow {
            name: parts[0].to_string(),
            is_default,
            running: wsl_state_is_running(parts[1]),
        });
    }
    None
}

/// 读一次 WSL 发行版列表；失败时带回 WSL 的原始报错摘要（供界面/日志如实显示）
fn wsl_distro_rows() -> Result<Vec<WslDistroRow>, String> {
    // 区分"无法启动 wsl.exe"与"超时"：前者通常是 WSL 没装，提示不能写成"超时"（评审 M3）
    let output = run_output_timeout_checked(hidden_command("wsl").args(["--list", "--verbose"]), 5000)
        .map_err(|e| match e {
            RunCmdError::Spawn(s) => format!("无法启动 wsl.exe：{}（WSL 没装或不在 PATH？）", s),
            RunCmdError::Timeout(ms) => format!("读取 WSL 发行版列表超时（wsl --list --verbose，{} ms）", ms),
        })?;
    let text = decode_wsl_output(&output.stdout);
    parse_wsl_list_verbose(&text).map_err(|detail| {
        if detail.is_empty() {
            "读取 WSL 发行版列表失败：wsl --list --verbose 没有任何输出".to_string()
        } else {
            format!("读取 WSL 发行版列表失败：{}", detail)
        }
    })
}

/// 这次「启动」到底该开哪个发行版（纯函数，便于单测）：
/// 调用方给了名字就**必须**在列表里找得到（挡住 2026-10-14 那种把报错文本传下来的情况），
/// 没给就取默认发行版、其次第一个。
fn resolve_launch_target(rows: &[WslDistroRow], requested: Option<&str>) -> Result<String, String> {
    let available = || rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join("、");
    match requested.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(name) => {
            if rows.iter().any(|r| r.name == name) {
                Ok(name.to_string())
            } else {
                Err(format!("WSL 里没有名为「{}」的发行版（当前可用：{}）", name, available()))
            }
        }
        // 以前这里硬编码兜底 "Ubuntu-20.04"：本机没这个发行版时就会开出一个莫名的窗口
        None => rows
            .iter()
            .find(|r| r.is_default)
            .or_else(|| rows.first())
            .map(|r| r.name.clone())
            .ok_or_else(|| "没有可用的 WSL 发行版".to_string()),
    }
}

/// 检查 WSL 运行状态，返回正在运行的发行版列表
#[tauri::command]
async fn check_wsl_status() -> Vec<String> {
    tauri::async_runtime::spawn_blocking(|| check_wsl_running().unwrap_or_default())
        .await
        .unwrap_or_default()
}

/// 去掉设备名末尾的 Windows 侧 COM 端口后缀（如 "USB 串行设备 (COM38)" -> "USB 串行设备"）
fn strip_windows_com_suffix(name: &str) -> String {
    let trimmed = name.trim_end();
    if let Some(pos) = trimmed.rfind(" (COM") {
        let tail = &trimmed[pos + 5..];
        if let Some(close) = tail.find(')') {
            let digits = &tail[..close];
            if !digits.is_empty()
                && digits.chars().all(|c| c.is_ascii_digit())
                && tail[close + 1..].trim().is_empty()
            {
                return trimmed[..pos].trim_end().to_string();
            }
        }
    }
    trimmed.to_string()
}

fn check_wsl_running() -> Option<Vec<String>> {
    let mut cmd = hidden_command("wsl");
    cmd.args(["--list", "--verbose"]);
    // 用带 kill 的 run_output_timeout：wsl 卡死时杀掉子进程，避免泄漏孤儿线程/进程
    // 缩短超时（3s），避免 WSL 面板加载被 `wsl --list --verbose` 卡住拖垮
    let output = run_output_timeout(&mut cmd, 3000)?;
    let text = decode_wsl_output(&output.stdout);
    // 解析不出来 = "状态未知"（None），既不当成空列表、更不猜发行版名
    // —— 猜名字的代价见 parse_wsl_list_verbose 的注释（2026-10-14 开成 PowerShell 那次）
    let rows = parse_wsl_list_verbose(&text).ok()?;
    Some(
        rows.into_iter()
            .filter(|r| r.running)
            .map(|r| r.name)
            .collect(),
    )
}

fn is_process_alive(pid: u32) -> bool {
    unsafe {
        use windows_sys::Win32::System::Threading::{OpenProcess, GetExitCodeProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() { return false; }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        windows_sys::Win32::Foundation::CloseHandle(handle);
        ok != 0 && code == 259
    }
}

fn start_wsl_watcher(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut last_running = false;
        while !WSL_WATCHER_STOP.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(2));

            let distros = check_wsl_running().unwrap_or_default();
            let wsl_running = !distros.is_empty();

            let terminal_alive = {
                let pid = WSL_TERMINAL_PID.lock().unwrap_or_else(|e| e.into_inner());
                match *pid {
                    Some(p) => is_process_alive(p),
                    None => true,
                }
            };

            if !terminal_alive && wsl_running {
                *CACHED_DISTRO.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }

            let running = wsl_running && terminal_alive;
            if running != last_running {
                last_running = running;
                dbg_log(&format!("wsl_watcher: status changed, running={}, terminal_alive={}, wsl_running={}", running, terminal_alive, wsl_running));
                let _ = app.emit("wsl-status-changed", running);
            }
        }
        dbg_log("wsl_watcher: stopped");
    });
}

/// 将 WSL 路径转换为 Windows 可识别的路径
/// 例如: /home/seahi -> \\wsl$\Ubuntu-20.04\home\seahi
///       /mnt/c/Users/seahi -> C:\Users\seahi
fn wsl_path_to_win(wsl_path: &str, dist_name: &str) -> Option<String> {
    if wsl_path.starts_with("/mnt/") && wsl_path.len() >= 6 {
        // /mnt/c/... -> C:\...
        let drive = wsl_path[5..6].to_uppercase();
        let rest = &wsl_path[6..];
        // 将正斜杠转换为反斜杠
        let win_rest: String = rest.replace('/', "\\");
        Some(format!("{}:{}", drive, win_rest))
    } else {
        // 其他路径使用 \\wsl$\格式
        let win_path: String = wsl_path.replace('/', "\\");
        Some(format!("\\\\wsl$\\{}{}", dist_name, win_path))
    }
}

/// 启动 WSL 终端（可指定分发版）
#[tauri::command]
fn launch_wsl(dist: Option<String>) -> Result<(), String> {
    dbg_log(&format!("launch_wsl: dist={:?}", dist));

    // ① **名字必须来自 WSL 自己报出来的发行版列表**。
    //    ⚠️ 绝不能把没核对过的字符串直接交给 `wt -p`：profile 名一旦对不上，
    //    Windows Terminal 会**静默改用别的 profile**（默认那个是 Windows PowerShell），
    //    于是"点启动"变成开一个 PowerShell —— 2026-10-14 事故（传进来的是把 WSL 报错文本
    //    当名字解析出来的 `错误代码:`）。宁可报错，也不开错窗口。
    let rows = wsl_distro_rows().map_err(|e| {
        dbg_log(&format!("launch_wsl: {}", e));
        e
    })?;
    let dist_name = resolve_launch_target(&rows, dist.as_deref()).map_err(|e| {
        dbg_log(&format!("launch_wsl: {}", e));
        e
    })?;

    // 通过 Windows Terminal (wt.exe) 启动，支持多标签。
    // 仅首次调用时检测 wt.exe 是否存在，后续复用缓存结果。
    static USE_WT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let use_wt = *USE_WT.get_or_init(|| {
        // 用 where 命令静默检测 wt.exe 是否存在，避免 --version 弹出对话框
        std::process::Command::new("cmd")
            .args(["/c", "where", "wt.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    });
    let mut cmd = if use_wt {
        // 获取 WSL 用户主目录，用于设置终端启动路径（带超时，避免 WSL 无响应时卡住）
        let home = run_output_timeout(
            std::process::Command::new("wsl.exe")
                .args(["-d", &dist_name, "--", "printenv", "HOME"])
                .creation_flags(CREATE_NO_WINDOW),
            5000,
        )
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout).ok().map(|s| s.trim().to_string())
            } else {
                None
            }
        });
        let mut c = std::process::Command::new("wt.exe");
        // 使用 Windows Terminal 的 WSL 配置文件（带图标和正确配色）
        c.args(["-p", &dist_name]);
        // 设置启动目录为 WSL 主目录（转换为 Windows 可识别的路径）
        if let Some(ref h) = home {
            if let Some(win_path) = wsl_path_to_win(h, &dist_name) {
                dbg_log(&format!("launch_wsl: converting {} -> {}", h, win_path));
                c.args(["--startingDirectory", &win_path]);
            } else {
                dbg_log(&format!("launch_wsl: failed to convert WSL path: {}", h));
            }
        }
        // ② **显式给出要跑的命令行**：`-p` 只决定"长什么样"（图标/配色），这一句决定"跑什么"。
        //    万一 profile 名还是对不上（用户改过 profile 名、profile 被删……），
        //    标签页里跑的依旧是这个发行版，不会再变成 PowerShell。
        c.arg("wsl.exe").args(["-d", &dist_name]);
        c
    } else {
        // conhost.exe 回退：确保控制台窗口正确初始化
        let mut c = std::process::Command::new("conhost.exe");
        c.args(["wsl.exe", "-d", &dist_name]);
        c
    };
    #[cfg(windows)]
    cmd.creation_flags(0x10);
    let child = cmd.spawn().map_err(|e| {
        let msg = format!("launch_wsl spawn failed: {}", e);
        dbg_log(&msg);
        msg
    })?;
    dbg_log(&format!("launch_wsl: spawned pid={}, use_wt={}", child.id(), use_wt));
    if use_wt {
        // wt.exe 会立即退出，不追踪其 PID，让 watcher 以 WSL 实际状态为准
        *WSL_TERMINAL_PID.lock().unwrap_or_else(|e| e.into_inner()) = None;
    } else {
        *WSL_TERMINAL_PID.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
    }
    Ok(())
}

/// 关闭指定 WSL 发行版（异步，不阻塞 UI）
#[tauri::command]
async fn shutdown_wsl(dist: String) -> Result<(), String> {
    *WSL_TERMINAL_PID.lock().unwrap_or_else(|e| e.into_inner()) = None;
    tauri::async_runtime::spawn_blocking(move || {
        // 用户实测：真实 WSL 的 -t 关闭可能需 6–11s（systemd/容器清理），5s 会在已开始关闭但尚未完成时
        // 先报超时；放宽到 30s，让命令等到真实结果（错误信息用 WSL 自己的 UTF-16 输出解码）。
        let out = run_output_timeout(hidden_command("wsl").args(["-t", &dist]), 30000)
            .ok_or_else(|| "关闭 WSL 发行版超时".to_string())?;
        if !out.status.success() {
            // wsl.exe 的错误文本有时写 stdout（如“不存在具有所提供名称的分发…”，UTF-16LE），
            // stderr 反而是空的；两边都解码，优先用非空的 stderr。
            let stderr = decode_wsl_output(&out.stderr);
            let stdout = decode_wsl_output(&out.stdout);
            let detail = if !stderr.trim().is_empty() { stderr.trim().to_string() } else { stdout.trim().to_string() };
            return Err(format!("关闭 WSL 发行版失败: {}", detail));
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 获取所有 WSL 分发版信息
fn get_wsl_distributions_blocking() -> Result<Vec<serde_json::Value>, String> {
    // 检查由 launch_wsl 启动的终端进程是否仍然存活
    let terminal_alive = {
        let pid = WSL_TERMINAL_PID.lock().unwrap_or_else(|e| e.into_inner());
        match *pid {
            Some(p) => is_process_alive(p),
            None => true, // 未跟踪终端进程时，以 WSL 实际状态为准
        }
    };

    // 所有 wsl 子进程调用都带超时，避免 WSL 无响应时永久阻塞
    // ⚠️ 解析失败必须报错返回：以前这里会把 WSL 的报错文本当成发行版，
    // 界面上就多出一张「错误代码:」卡片（点它的「启动」会开出 PowerShell，2026-10-14 事故）
    let rows = match wsl_distro_rows() {
        Ok(rows) => rows,
        Err(msg) => {
            report_error(&msg, "get_wsl_distributions");
            return Err(msg);
        }
    };

    let mut distros: Vec<serde_json::Value> = Vec::new();

    /* ⚠️ 探测预算（2026-11 修「get_wsl_distributions 执行超时」）。
       原来每个运行中的发行版各给 3s + 3s，两个发行版就能拖到 5+N×6 ≈ 17 秒，
       而前端只等 6 秒 → 界面必然报超时，可后端其实还在正常干活。
       现在：列表之外，**所有探测加起来**只给 PROBE_BUDGET_MS，超了就留空值。
       前端超时也同步抬到 12s（见 80-wsl.js / 82-adb.js），两个数字必须保持"前端 > 后端"。 */
    const PROBE_BUDGET_MS: u64 = 3000;
    let mut probe_spent_ms: u64 = 0;

    for row in rows {
        let name = row.name;
        let is_default = row.is_default;
        let wsl_says_running = row.running;
        // 终端窗口已关闭时，即使 WSL 发行版仍在后台运行，也视为未启动
        let running = wsl_says_running && terminal_alive;

        let (uptime, mem_used, mem_total) = if wsl_says_running {
            // 每次探测只花"预算里剩下的那点时间"，最少 300ms，剩不够就跳过（留空，界面显示"—"）
            let take_budget = |spent: &mut u64, want: u64| -> u64 {
                let left = PROBE_BUDGET_MS.saturating_sub(*spent);
                let got = left.min(want);
                *spent += got;
                got
            };
            let up_budget = take_budget(&mut probe_spent_ms, 1500);
            let uptime = if up_budget >= 300 {
                match run_output_timeout(
                    hidden_command("wsl").args(["-d", &name, "--", "cat", "/proc/uptime"]),
                    up_budget,
                ) {
                    Some(o) => parse_uptime_hms(&decode_wsl_output(&o.stdout)),
                    None => String::new(),
                }
            } else {
                String::new()
            };
            let free_budget = take_budget(&mut probe_spent_ms, 1500);
            let (total, used) = if free_budget >= 300 {
                match run_output_timeout(
                    hidden_command("wsl").args(["-d", &name, "--", "free", "-m"]),
                    free_budget,
                ) {
                    Some(o) => parse_free_output(&decode_wsl_output(&o.stdout)),
                    None => (0, 0),
                }
            } else {
                (0, 0)
            };
            (uptime, used, total)
        } else {
            (String::new(), 0u64, 0u64)
        };

        distros.push(serde_json::json!({
            "name": name,
            "isDefault": is_default,
            "running": running,
            "uptime": uptime,
            "memUsedMB": mem_used,
            "memTotalMB": mem_total,
        }));
    }

    Ok(distros)
}

/// wsl --list + 每个运行发行版的 uptime/free 子进程（可到 5+N×6s），移到 spawn_blocking，主线程不冻结。
#[tauri::command]
async fn get_wsl_distributions() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(get_wsl_distributions_blocking)
        .await
        .map_err(|e| format!("任务执行失败: {}", e))?
}

fn parse_free_output(text: &str) -> (u64, u64) {
    for line in text.lines() {
        if line.starts_with("Mem:") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                let total = parts[1].parse::<u64>().unwrap_or(0);
                let used = parts[2].parse::<u64>().unwrap_or(0);
                return (total, used);
            }
        }
    }
    (0, 0)
}

fn parse_uptime_hms(text: &str) -> String {
    // /proc/uptime 格式: "12345.67 56789.01"
    let secs = text.split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}

// ===== WSL 串口转发（通过子进程管道）=====

/// 验证 WSL 设备路径合法性（只允许 /dev/ttyXXX 格式）
fn validate_device_path(path: &str) -> Result<(), String> {
    if !path.starts_with("/dev/tty") {
        return Err("设备路径必须以 /dev/tty 开头".into());
    }
    if !path.chars().all(|c| c.is_alphanumeric() || c == '/' || c == '_') {
        return Err("设备路径包含非法字符".into());
    }
    if path.contains("..") || path.contains(' ') || path.contains(';') || path.contains('&') || path.contains('|') {
        return Err("设备路径包含非法字符".into());
    }
    Ok(())
}

/// 缓存已运行的发行版名（避免每次都检测）
static CACHED_DISTRO: Mutex<Option<String>> = Mutex::new(None);

/// 获取 WSL 发行版名称：优先已运行的，其次默认发行版
fn get_or_start_wsl_distro() -> Result<String, String> {
    // 先检查缓存
    {
        let cached = CACHED_DISTRO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref name) = *cached {
            return Ok(name.clone());
        }
    }
    // 优先选择已在运行的发行版
    // ⚠️ 这里以前是"逐行取第一个 token 当发行版"：`wsl -l -v` 一旦回的是报错文本，
    // `错误代码:` 就会被当成发行版名**缓存进 CACHED_DISTRO**，之后所有 WSL 串口操作都跟着错。
    let rows = wsl_distro_rows()?;
    if let Some(r) = rows.iter().find(|r| r.running) {
        *CACHED_DISTRO.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.name.clone());
        return Ok(r.name.clone());
    }
    // 没有运行中的，选择默认发行版（其次第一个）并启动
    let name = resolve_launch_target(&rows, None)?;
    let _ = run_output_timeout(hidden_command("wsl").args(["-d", &name, "-e", "echo", "ok"]), 5000);
    *CACHED_DISTRO.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.clone());
    Ok(name)
}

/// 将路径用 bash 单引号包裹并转义，避免路径含空格/特殊字符时被 shell 拆分或注入
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 部署 bridge 脚本到指定 WSL 发行版（通过 /mnt 路径直接写入）
/// 每次连接都强制覆盖部署，避免应用升级后 WSL /tmp 中残留旧版脚本导致协议不匹配
fn deploy_bridge(distro: &str) -> Result<(), String> {
    let b64 = BRIDGE_B64.trim();
    let tmp_b64 = std::env::temp_dir().join("seahi_bridge_b64.txt");
    std::fs::write(&tmp_b64, b64).map_err(|e| format!("写入临时文件失败: {}", e))?;
    let win_path = tmp_b64.to_string_lossy().to_string();
    let drive = win_path.chars().next().unwrap_or('c').to_lowercase();
    let rest = win_path[2..].replace('\\', "/");
    let mnt_path = format!("/mnt/{}{}", drive, rest);
    let decode_cmd = format!("base64 -d < {} > {}", sh_quote(&mnt_path), sh_quote(BRIDGE_SCRIPT_PATH));
    let out = run_output_timeout(
        hidden_command("wsl").args(["-d", distro, "-e", "bash", "-c", &decode_cmd]),
        5000,
    );
    let _ = std::fs::remove_file(&tmp_b64);
    match out {
        Some(o) if o.status.success() => Ok(()),
        Some(o) => {
            let msg = format!("部署 bridge 失败: {}", String::from_utf8_lossy(&o.stderr));
            report_error(&msg, "deploy_bridge");
            Err(msg)
        }
        None => {
            let msg = "部署 bridge 超时".to_string();
            report_error(&msg, "deploy_bridge");
            Err(msg)
        }
    }
}

/// 启动 bridge 进程用的参数（纯函数，便于单测）。
///
/// 为什么要分两种：`sg`（switch group，来自 `shadow` 包）是用来把进程补上 `dialout` 附加组的
/// —— 用户在 WSL 会话**启动之后**才被加进 `dialout` 时，本次会话的组集合是旧的，直接跑
/// `python3` 会以 EACCES 打不开 `/dev/ttyACM*`，`sg` 会重新读一遍组数据库补上。
///
/// ⚠️ 但 `sg` 有**两种**会让整条链路起不来的失败，都必须绕开：
///   ① **`sg` 根本不存在**（精简镜像、Alpine 等常没装 shadow）→ WSL relay 直接
///      `execvpe(sg) failed: No such file or directory`（2026-09-16 issue #21 就是这句）；
///   ② **`sg` 在、但当前用户不在 `dialout` 里** → `sg` 会**交互式要密码**，而它的 stdin
///      正是我们写 JSON 的管道 —— 表现是"bridge 启动超时（5 秒没等到 ready）"，
///      而且提示里看不出原因（那不是错误文本，是**卡住**）。
///
/// 两种的正确处置是同一条：**别用 `sg`，直接跑 `python3`**。真的缺权限时 bridge 自己会回
/// `无权访问 /dev/xxx，请在 WSL 终端执行: sudo chmod 666 /dev/xxx` —— 那句话可操作得多。
fn bridge_wsl_args(distro: &str, use_sg: bool) -> Vec<String> {
    let script = format!("python3 {}", BRIDGE_SCRIPT_PATH);
    let mut args = vec!["-d".to_string(), distro.to_string(), "-e".to_string()];
    if use_sg {
        args.extend(
            ["sg", "dialout", "-c"]
                .iter()
                .map(|s| s.to_string())
                .chain(std::iter::once(script)),
        );
    } else {
        args.push("python3".to_string());
        args.push(BRIDGE_SCRIPT_PATH.to_string());
    }
    args
}

/// 探测结果（`None` = 拿不准/超时）→ 用不用 `sg`。**纯函数**，把这条判断钉住。
///
/// 拿不准时**不用**：用错的代价是"整条链路起不来、提示还看不出原因"，
/// 不用的代价只是"缺权限时 bridge 回一句 sudo chmod 666"——后者可操作得多。
/// 这是**故意的不对称**，别为了"保守起见沿用旧行为"改成 `true`（旧行为就是 #21）。
fn bridge_use_sg(probe: Option<bool>) -> bool {
    probe.unwrap_or(false)
}

/// 试一次：**当前用户能不能非交互地** `sg dialout`。
///
/// 为什么是"真的试一次"而不是去查 `id -nG` / `/etc/group`：
/// `sg` 的判据是**组数据库**，而"本会话的组集合过期"恰恰是 `sg` 存在的理由 ——
/// 用 `id -nG`（反映本会话）去判断，会把**正该用 `sg`** 的场景误判成"别用"，等于把
/// 这个功能废掉。直接跑 `sg dialout -c true` 是把结论建立在**真正会发生的那件事**上，
/// 一次 WSL 往返同时覆盖上文 ① ② 两种失败（外加"串口组不叫 dialout"这种发行版差异）。
///
/// 两道保险：`stdin` 设成 **null**（万一它真要密码，读不到，也不会把我们写 JSON 的管道吃掉）、
/// 带 **4 秒超时**（真卡住就杀）。超时/失败统一算"不能"。
fn wsl_sg_can_switch(distro: &str) -> Option<bool> {
    let mut cmd = hidden_command("wsl");
    cmd.args(["-d", distro, "-e", "sg", "dialout", "-c", "true"])
        .stdin(std::process::Stdio::null());
    // 注意：run_output_timeout 只接管 stdout/stderr，上面设的 stdin 会保留。
    run_output_timeout(&mut cmd, 4000).map(|o| o.status.success())
}

/// 启动 bridge 进程（使用 hidden_command 隐藏窗口；能非交互切组时才用 `sg`）
fn spawn_bridge(distro: &str) -> Result<std::process::Child, String> {
    let child = hidden_command("wsl")
        .args(bridge_wsl_args(distro, bridge_use_sg(wsl_sg_can_switch(distro))))
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            report_error(&format!("启动 bridge 失败: {}", e), "spawn_bridge");
            format!("启动 bridge 失败: {}", e)
        })?;
    Ok(child)
}
fn bridge_command(session: &WslSerialSession, cmd: &serde_json::Value) -> Result<serde_json::Value, String> {
    use std::io::Write;
    /* 写管道 + 等回执是一段**不可分割**的时序：会话只有一条 stdout 响应通道，
       两个调用方同时进来就会各取走对方的那一行（前端轮询 read 与 Node-RED 的 write
       现在真的会并发，见 WslSerialSession::cmd）。 */
    let _cmd_guard = session.cmd.lock().unwrap_or_else(|e| e.into_inner());
    // 会话已失效（之前超时被杀）：直接失败，不再读写管道
    if session.dead.load(std::sync::atomic::Ordering::Relaxed) {
        let e = "bridge 进程已退出".to_string();
        report_error(&e, "bridge_command");
        return Err(e);
    }
    let mut msg = serde_json::to_string(cmd).map_err(|e| { let s = format!("序列化失败: {}", e); report_error(&s, "bridge_command"); s })?;
    msg.push('\n');
    {
        let mut w = session.writer.lock().map_err(|e| { let s = format!("锁失败: {}", e); report_error(&s, "bridge_command"); s })?;
        w.write_all(msg.as_bytes()).map_err(|e| { let s = format!("写入失败: {}", e); report_error(&s, "bridge_command"); s })?;
        w.flush().map_err(|e| { let s = format!("刷新失败: {}", e); report_error(&s, "bridge_command"); s })?;
    }
    // 从常驻读取线程的有序通道消费响应；超时则判定 bridge 挂起并杀进程
    match session.responses.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(resp_line) => serde_json::from_str(resp_line.trim()).map_err(|e| { let s = format!("解析响应失败: {}", e); report_error(&s, "bridge_command"); s }),
        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
            session.dead.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut c = session.child.lock().map_err(|e| format!("锁失败: {}", e))?;
            let _ = c.kill();
            let _ = c.wait();
            report_error("bridge 响应超时(5s)", "bridge_command");
            Err("bridge 响应超时(5s)".into())
        }
        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
            // 读取线程退出（bridge 进程已退出或被杀）
            session.dead.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut c = session.child.lock().map_err(|e| format!("锁失败: {}", e))?;
            let _ = c.kill();
            report_error("bridge 进程已退出（管道断开）", "bridge_command");
            Err("bridge 进程已退出".into())
        }
    }
}

/// 终止 WSL 会话：置失效标志、杀子进程、等待退出
fn kill_wsl_session(session: &WslSerialSession) {
    session.dead.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut c = session.child.lock().unwrap_or_else(|e| e.into_inner());
    let _ = c.kill();
    let _ = c.wait();
}

/// bridge 没就绪时的错误文案（纯函数，便于单测）。
///
/// 为什么必须把两种分开：`deploy_bridge` 成功之后，bridge 脚本**导入完就立刻**往 stderr 打一行
/// `ready`（正常在百毫秒级）。所以"5 秒没等到"其实是两类完全不同的事：
///   ① `exited = true`：进程**已经退出** —— `python3` 不在、`sg dialout` 切组失败、脚本没落地…
///      这时 stderr 的最后几行就是真正的原因，必须原样带给用户；
///   ② `exited = false`：进程还活着但没打 ready（真的卡住/极慢）—— 罕见。
/// 原先两者都只报一句"bridge 启动超时"，用户拿着这句话没有任何下手处（2026-09 真实反馈）。
fn bridge_startup_error(exited: bool, stderr_tail: &str) -> String {
    let head = if exited {
        "bridge 启动失败（进程已退出）"
    } else {
        "bridge 启动超时（5 秒内没等到 ready）"
    };
    let tail = stderr_tail.trim();
    let mut msg = if tail.is_empty() {
        head.to_string()
    } else {
        format!("{}: {}", head, tail)
    };
    if let Some(h) = bridge_stderr_hint(tail) {
        msg.push_str("【");
        msg.push_str(h);
        msg.push('】');
    }
    msg
}

/// stderr 里最常见的几种"起不来"给一句可执行的提示（纯函数）
///
/// ⚠️ **顺序有讲究**：`sg: not found` 同时含 `sg:`，所以"sg 不存在"必须排在"sg 切组失败"**前面**，
/// 否则后者会把它吞掉，用户拿到的提示就是"你不在 dialout 组里"——而真实原因是**根本没装 sg**
/// （2026-09-16 issue #21：截图里那句 `execvpe(sg) failed: No such file or directory` 一个分支都没命中，
/// 用户只能看到原始 WSL 报错）。现在 `spawn_bridge` 已经不会在缺 sg 时去调它，这一段是**兜底**
/// （探测与真正 spawn 之间可能出岔子）。
fn bridge_stderr_hint(tail: &str) -> Option<&'static str> {
    let t = tail.to_ascii_lowercase();
    if t.contains("python3: command not found") || t.contains("python3: not found") {
        Some("这个发行版里没有 python3：Debian/Ubuntu 上先 sudo apt install -y python3 python3-serial")
    } else if t.contains("can't open file") || t.contains("cannot open") {
        Some("脚本没落到 /tmp：重新连接会重新部署；也可以看 /tmp 是否可写、是否已满")
    } else if t.contains("execvpe(sg)") || t.contains("sg: not found") || t.contains("sg: command not found") {
        Some("这个发行版里没有 sg（shadow 包）：装上即可 —— Debian/Ubuntu `sudo apt install -y shadow`，\
              Alpine `apk add shadow`。装好后重连一次（本程序会自动改用它）")
    } else if t.contains("sg:") || (t.contains("dialout") && t.contains("group")) {
        Some("sg 切 dialout 组失败：有些发行版串口组叫 uucp/tty，或当前用户不在组里")
    } else {
        None
    }
}

/// 打开 WSL 串口（通过 bridge 管道）。整体移入 spawn_blocking：get_or_start_wsl_distro(可达13s)
/// + deploy_bridge(5s) + ready(5s) + bridge(5s) 均不阻塞主线程。
#[tauri::command]
async fn open_wsl_serial(
    state: tauri::State<'_, WslSerialState>,
    monitor_id: String,
    device_path: String,
    baud_rate: u32,
) -> Result<(), String> {
    validate_device_path(&device_path)?;
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        { let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner()); if let Some(old) = s.remove(&monitor_id) { kill_wsl_session(&old); } }
        let distro = get_or_start_wsl_distro().map_err(|e| {
            // 连接失败时清除缓存，下次重新检测
            *CACHED_DISTRO.lock().unwrap_or_else(|e| e.into_inner()) = None;
            e
        })?;
        deploy_bridge(&distro)?;
        let mut child = spawn_bridge(&distro)?;
        let stderr = child.stderr.take().ok_or("无法获取 stderr")?;
        // 等待 bridge 就绪（最多 5 秒）：用 channel + recv_timeout 替代无超时 join，避免永久阻塞。
        // 通道里带的是"为什么没就绪"：`Err(stderr 尾部)` = 进程已退出（那就是原因），
        // 超时（recv_timeout 到期）= 进程还活着但一直没打 ready。
        let not_ready = {
            use std::sync::mpsc;
            let (tx, rx) = mpsc::channel::<Result<(), String>>();
            std::thread::spawn(move || {
                use std::io::BufRead;
                // 留着 stderr 的最后几行：进程起不来时它就是唯一的原因说明
                let mut tail: Vec<String> = Vec::new();
                for line in std::io::BufReader::new(stderr).lines() {
                    match line {
                        Ok(l) if l.trim() == "ready" => { let _ = tx.send(Ok(())); return; }
                        Ok(l) => {
                            let t = l.trim();
                            if !t.is_empty() {
                                tail.push(t.to_string());
                                if tail.len() > 5 { tail.remove(0); }
                            }
                        }
                        Err(_) => break,   // stderr 断了：按"进程已退出"处理
                    }
                }
                let _ = tx.send(Err(tail.join(" | ")));
            });
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Ok(())) => None,
                Ok(Err(tail)) => Some(bridge_startup_error(true, &tail)),
                Err(_) => Some(bridge_startup_error(false, "")),
            }
        };
        if let Some(msg) = not_ready {
            let _ = child.kill();
            let _ = child.wait();
            report_error(&msg, "open_wsl_serial");
            return Err(msg);
        }
        let stdout = child.stdout.take().ok_or("无法获取 stdout")?;
        let stdin = child.stdin.take().ok_or("无法获取 stdin")?;
        let writer = std::sync::Mutex::new(std::io::BufWriter::new(stdin));
        // 常驻 stdout 读取线程：按序推送响应行（会话关闭/进程退出后随管道 EOF 自行结束）
        let (resp_tx, resp_rx) = crossbeam_channel::unbounded::<String>();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stdout);
            for line in reader.lines() {
                let line = match line {
                    Ok(l) => l,
                    Err(_) => break,
                };
                if resp_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let session = WslSerialSession {
            child: std::sync::Arc::new(std::sync::Mutex::new(child)),
            writer,
            responses: resp_rx,
            dead: std::sync::atomic::AtomicBool::new(false),
            cmd: std::sync::Mutex::new(()),
            device_path: device_path.clone(),
            baud_rate,
        };
        // 若 bridge 命令失败（超时/进程退出/序列化或写入错误），先杀子进程再返回，避免泄漏孤儿 python 进程
        let resp = match bridge_command(&session, &json!({"cmd":"open","id":&monitor_id,"path":&device_path,"baud":baud_rate})) {
            Ok(r) => r,
            Err(e) => {
                kill_wsl_session(&session);
                report_error(&format!("WSL串口打开失败: {}", e), "open_wsl_serial");
                return Err(e);
            }
        };
        if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(monitor_id, std::sync::Arc::new(session));
            Ok(())
        } else {
            let err = resp.get("error").and_then(|v| v.as_str()).unwrap_or("打开失败").to_string();
            report_error(&format!("WSL串口打开失败: {}", err), "open_wsl_serial");
            kill_wsl_session(&session);
            Err(err)
        }
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 关闭 WSL 串口连接（kill 子进程的 wait() 无超时，移入 spawn_blocking 防主线程卡死）
#[tauri::command]
async fn close_wsl_serial(state: tauri::State<'_, WslSerialState>, monitor_id: String) -> Result<(), String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut map = sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = map.remove(&monitor_id) {
            { use std::io::Write; if let Ok(mut w) = session.writer.lock() { let _ = w.write_all(b"{\"cmd\":\"close\"}\n"); let _ = w.flush(); } }
            kill_wsl_session(&session);
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 读取 WSL 串口数据。把会话 Arc 克隆出来、释放 sessions 锁后再与 bridge 通信，
/// 避免某个慢命令持全局锁导致其它 WSL 命令串行/阻塞；整体移入 spawn_blocking。
#[tauri::command]
async fn read_wsl_serial(state: tauri::State<'_, WslSerialState>, monitor_id: String) -> Result<Vec<u8>, String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = {
            let map = sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&monitor_id).ok_or("未连接 WSL 串口")?.clone()
        };
        let resp = bridge_command(&session, &json!({"cmd":"read","id":&monitor_id,"max":4096}))?;
        if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            let b64 = resp.get("data").and_then(|v| v.as_str()).unwrap_or("");
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap_or_default();
            /* Node-RED 桥的接收队列挂在这一跳上（2026-11）：
               WSL 的数据没有 Rust 侧读线程，唯一的产出点就是前端这次轮询。
               所以**把同一块字节复制一份**进桥队列（与串口读线程的 `bridge_push_rx` 同一个做法），
               前端那份照旧返回 —— 两边各读各的，谁也不会把对方的数据吃掉。
               反过来：这里不复制，`serial rxd` 在 WSL 分栏上就永远收不到数据。 */
            if !bytes.is_empty() {
                bridge_push_rx(&monitor_id, &bytes);
            }
            Ok(bytes)
        } else {
            let err = resp.get("error").and_then(|v| v.as_str()).unwrap_or("读取失败");
            if err.contains("port not open") || err.contains("Resource temporarily unavailable") { Ok(vec![]) } else { Err(err.to_string()) }
        }
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 往 WSL 分栏写一段字节。
///
/// 前端「发送」与 Node-RED 的桥（`bridge_write`）共用这一条路 —— 一份实现，两个入口，
/// 免得哪天一改只有一边生效。
fn wsl_session_write(session: &WslSerialSession, monitor_id: &str, data: &[u8]) -> Result<usize, String> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let resp = bridge_command(session, &json!({"cmd":"write","id":monitor_id,"data":b64}))?;
    if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        Ok(resp.get("n").and_then(|v| v.as_u64()).unwrap_or(data.len() as u64) as usize)
    } else {
        Err(resp.get("error").and_then(|v| v.as_str()).unwrap_or("写入失败").to_string())
    }
}

/// 向 WSL 串口发送数据
#[tauri::command]
async fn send_wsl_serial(state: tauri::State<'_, WslSerialState>, monitor_id: String, data: Vec<u8>) -> Result<usize, String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = {
            let map = sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&monitor_id).ok_or("未连接 WSL 串口")?.clone()
        };
        wsl_session_write(&session, &monitor_id, &data)
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 设置 WSL 串口信号
async fn set_wsl_signal_cmd(state: tauri::State<'_, WslSerialState>, monitor_id: String, level: bool, signal: String) -> Result<(), String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = {
            let map = sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&monitor_id).ok_or("未连接 WSL 串口")?.clone()
        };
        let resp = bridge_command(&session, &json!({"cmd":signal.to_lowercase(),"id":&monitor_id,"level":level}))?;
        if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) { Ok(()) } else { Err(resp.get("error").and_then(|v| v.as_str()).unwrap_or("设置信号失败").to_string()) }
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// 列出 WSL 内所有串口设备及其 USB 产品名 / VID:PID（单条命令批量获取，避免多次 shell 往返）
/// 通过向上遍历 sysfs 查找 product / idVendor / idProduct，兼容不同内核的符号链接深度
fn list_wsl_tty_details(distro: &str) -> Vec<(String, String, String, String)> {
    let cmd = "for d in /dev/ttyACM* /dev/ttyUSB* /dev/ttyS*; do [ -e \"$d\" ] || continue; b=${d#/dev/}; p=\"\"; v=\"\"; i=\"\"; s=\"\"; dir=$(readlink -f \"/sys/class/tty/$b/device\" 2>/dev/null); while [ -n \"$dir\" ] && [ \"$dir\" != \"/\" ]; do if [ -z \"$p\" ] && [ -f \"$dir/product\" ]; then p=$(cat \"$dir/product\" 2>/dev/null); fi; if [ -z \"$v\" ] && [ -f \"$dir/idVendor\" ]; then v=$(cat \"$dir/idVendor\" 2>/dev/null); fi; if [ -z \"$i\" ] && [ -f \"$dir/idProduct\" ]; then i=$(cat \"$dir/idProduct\" 2>/dev/null); fi; if [ -z \"$s\" ] && [ -f \"$dir/serial\" ]; then s=$(cat \"$dir/serial\" 2>/dev/null); fi; dir=${dir%/*}; done; vidpid=\"\"; if [ -n \"$v\" ] && [ -n \"$i\" ]; then vidpid=$(echo \"$v:$i\" | tr '[:lower:]' '[:upper:]'); fi; echo \"$d|$p|$vidpid|$s\"; done";
    match wsl_shell_exec(distro, cmd, 3000) {
        Ok(out) => out
            .lines()
            .map(|l| l.trim())
            .filter(|l| l.starts_with("/dev/tty"))
            .filter_map(|l| {
                let mut it = l.splitn(4, '|');
                let path = it.next()?.to_string();
                let name = it.next().unwrap_or("").to_string();
                let vidpid = it.next().unwrap_or("").to_string();
                let serial = it.next().unwrap_or("").to_string();
                Some((path, name, vidpid, serial))
            })
            .collect(),
        Err(_) => vec![],
    }
}

/// 获取 WSL 中可用的串口设备列表（路径 + 设备名，使用持久化 shell）
/// 阻塞式实现：在 spawn_blocking 中执行，避免同步命令占用主线程卡住整个 UI。
/// 取消映射后 `device-changed` 事件会触发刷新本命令，同为异步后可并发，靠 WSL_SHELL_CMD_LOCK 串行。
fn get_wsl_serial_devices_blocking() -> Result<Vec<serde_json::Value>, String> {
    let distros = check_wsl_running().unwrap_or_default();
    let distro = distros.first().cloned().unwrap_or_default();
    if distro.is_empty() {
        dbg_log("get_wsl_serial_devices: no running distro");
        return Ok(vec![]);
    }

    let details = list_wsl_tty_details(&distro);
    let devices: Vec<serde_json::Value> = details
        .into_iter()
        .map(|(path, name, _vidpid, _serial)| serde_json::json!({"path": path, "name": name}))
        .collect();
    dbg_log(&format!("get_wsl_serial_devices: distro={}, devices={:?}", distro, devices));
    Ok(devices)
}

#[tauri::command]
async fn get_wsl_serial_devices() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(get_wsl_serial_devices_blocking)
        .await
        .map_err(|e| format!("任务执行失败: {}", e))?
}

#[tauri::command]
async fn set_wsl_dtr(state: tauri::State<'_, WslSerialState>, monitor_id: String, level: bool) -> Result<(), String> {
    set_wsl_signal_cmd(state, monitor_id, level, "DTR".to_string()).await
}

#[tauri::command]
async fn set_wsl_rts(state: tauri::State<'_, WslSerialState>, monitor_id: String, level: bool) -> Result<(), String> {
    set_wsl_signal_cmd(state, monitor_id, level, "RTS".to_string()).await
}

/// 设备映射操作结果。当需要管理员权限且在授权确认之前（authorized=false），
/// 返回 needs_approval=true（不触发 UAC），由前端弹独立授权窗口让用户确认；
/// 用户确认后以 authorized=true 再次调用，后端才真正提权执行。
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MapWslOutcome {
    needs_approval: bool,
    message: String,
    #[serde(default)]
    busid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    port: String,
}

/// 解析 usbipd 行，返回 (设备名, COM口)，用于授权窗口的展示。
fn parse_usbipd_line(line: &str) -> (String, String) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let name = if parts.len() >= 3 {
        let name_parts = &parts[2..];
        let end = if name_parts.last().map(|s| s.to_lowercase()) == Some("shared".into()) {
            let last2 = name_parts.len();
            if last2 >= 2 && name_parts[last2 - 2].to_lowercase() == "not" {
                last2 - 2
            } else {
                last2 - 1
            }
        } else if name_parts.last().map(|s| matches!(s.to_lowercase().as_str(), "attached" | "connected")) == Some(true) {
            name_parts.len() - 1
        } else {
            name_parts.len()
        };
        if end > 0 {
            name_parts[..end].join(" ")
        } else {
            format!("USB Device ({})", parts[0])
        }
    } else {
        String::new()
    };
    let port = if let Some(com_match) = line.find("COM") {
        let rest = &line[com_match..];
        if let Some(ep) = rest.find(|c: char| !c.is_alphanumeric()) {
            rest[..ep].to_string()
        } else {
            rest.to_string()
        }
    } else {
        String::new()
    };
    (name, port)
}

/// 判断提权结果文件是否已写入"终态标记"（成功操作成功 / bind失败 / attach失败 / 异常）。
/// 用于避免在 usbipd 尚未执行完毕、结果还不完整时提前读取，导致"已成功却报失败"。
fn is_wsl_result_terminal(content: &str) -> bool {
    content.contains("操作成功")
        || content.contains("bind失败")
        || content.contains("attach失败")
        || content.contains("异常")
}

/// 将指定串口对应的 USB 设备映射到 WSL
/// 通过 usbipd 工具实现：
///   1. usbipd list 找到目标端口的 busid
///   2. 检查绑定状态，已绑定则直接 attach（无需管理员权限）
///   3. 未绑定则通过 PowerShell 提权执行 bind + attach
/// authorized=false 时仅在需要提权的情况下返回需授权标志（不触发 UAC），
/// 由前端弹独立授权窗口让用户确认；用户确认后以 authorized=true 再次调用，
/// 此时后端才真正提权执行（提权进程窗口隐藏，避免控制台一闪而过）。
#[tauri::command]
async fn attach_port_to_wsl(port_name: String, distro: Option<String>, authorized: bool) -> Result<MapWslOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || attach_port_to_wsl_blocking(port_name, distro, authorized))
        .await
        .map_err(|e| format!("任务执行失败: {}", e))?
}

fn attach_port_to_wsl_blocking(port_name: String, distro: Option<String>, authorized: bool) -> Result<MapWslOutcome, String> {
    // 旧版 usbipd 用 `--distribution` 选发行版；5.3 已改成 `--wsl <distro>` 的写法。
    let legacy_distribution_flag = usbipd_attach_help_has_distribution_flag();
    // 0. 检查是否有正在运行的 WSL 发行版（带超时）
    let wsl_check = run_output_timeout(hidden_command("wsl").args(["--list", "--running"]), 5000);
    match wsl_check {
        Some(out) => {
            let text = decode_wsl_output(&out.stdout);
            let has_running = text.lines()
                .any(|line| {
                    let l = line.trim();
                    !l.is_empty() && !l.contains("Distributions") && !l.contains("分发")
                });
            if !has_running {
                report_error("WSL 未运行", "attach_port_to_wsl");
                return Err("WSL 未运行，请先打开一个 WSL 终端窗口再进行映射".to_string());
            }
        }
        None => {
            report_error("检测 WSL 状态超时", "attach_port_to_wsl");
            return Err("检测 WSL 状态超时，请确认 WSL 已安装且未卡死".to_string());
        }
    }

    // 1. 获取设备列表（带 kill 的超时，避免 usbipd 卡死时泄漏孤儿线程/进程）
    let list_out = match run_output_timeout_checked(hidden_command("usbipd").args(["list"]), 3000) {
        Ok(out) => out,
        Err(RunCmdError::Spawn(e)) => {
            report_error(&format!("无法启动 usbipd：{}", e), "attach_port_to_wsl");
            return Err(format!("无法启动 usbipd（{}），请先安装 usbipd-win 并确认它在 PATH 里", e));
        }
        Err(e) => {
            report_error(&format!("usbipd list 失败：{}", e.message()), "attach_port_to_wsl");
            return Err(format!("{}，请确认 usbipd-win 已正确安装", e.message()));
        }
    };

    if !list_out.status.success() {
        return Err(String::from_utf8_lossy(&list_out.stderr).to_string());
    }

    let list_str = String::from_utf8_lossy(&list_out.stdout).to_string();

    // 2. 找到目标行：如果传入的是 busid 格式则按 busid 匹配，否则按 COM 口名匹配
    let is_busid = is_valid_busid(&port_name);

    // ⚠️ 只能从 Connected 段找：5.3 的 Persisted 段每行是 "GUID  DEVICE"，
    // GUID 里也带 '-'、历史设备名里也有 "(COM14)"，拿整份 list 做 COM 匹配会先命中它。
    let connected_lines = usbipd_connected_lines(&list_str);
    let target_line = if is_busid {
        connected_lines.iter().copied()
            .find(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                parts.first().map(|s| *s == port_name).unwrap_or(false)
            })
            .ok_or_else(|| format!("在 usbipd 设备列表中未找到 busid {}", port_name))?
    } else {
        connected_lines.iter().copied()
            .find(|line| line.to_uppercase().contains(&port_name.to_uppercase()))
            .ok_or_else(|| format!("在 usbipd 设备列表中未找到 {}，请确认设备已连接", port_name))?
    };

    let busid = if is_busid {
        port_name.clone()
    } else {
        target_line.split_whitespace()
            .find(|s| {
                let mut parts = s.splitn(2, '-');
                let a = parts.next().unwrap_or("");
                let b = parts.next().unwrap_or("");
                !a.is_empty() && a.chars().all(|c| c.is_ascii_digit())
                    && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit())
            })
            .ok_or_else(|| format!("无法解析 {} 的 busid（行: {}）", port_name, target_line.trim()))?
            .to_string()
    };

    let already_bound = {
        let line_upper = target_line.to_uppercase();
        line_upper.contains("SHARED") && !line_upper.contains("NOT SHARED")
    };
    dbg_log(&format!("Device {} bound status: {} (line: {})", busid, already_bound, target_line));

    // 已经映射到WSL，直接返回成功
    if target_line.to_uppercase().contains("ATTACHED") {
        return Ok(MapWslOutcome {
            needs_approval: false,
            message: format!("已将 {} (busid: {}) 映射到 WSL", port_name, busid),
            busid: busid.clone(),
            name: String::new(),
            port: String::new(),
        });
    }

    // 4. 如果已绑定，尝试直接 attach（无需管理员权限）
    if already_bound {
        dbg_log(&format!("Device {} already bound, trying direct attach", busid));
        let attach_args = usbipd_attach_args(&busid, distro.as_deref(), legacy_distribution_flag);
        let output = hidden_command("usbipd").args(&attach_args).output();

        match output {
            Ok(out) if out.status.success() => {
                dbg_log(&format!("Direct attach succeeded for {}", busid));
                return Ok(MapWslOutcome {
                    needs_approval: false,
                    message: format!("已将 {} (busid: {}) 映射到 WSL", port_name, busid),
                    busid: busid.clone(),
                    name: String::new(),
                    port: String::new(),
                });
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                dbg_log(&format!("Direct attach failed for {}: stderr={}, stdout={}", busid, stderr, stdout));
                // 直接attach失败，需要用管理员权限
            }
            Err(e) => {
                dbg_log(&format!("Direct attach command error for {}: {}", busid, e));
                report_error(&format!("执行 usbipd attach 失败: {}", e), "attach_port_to_wsl");
                return Err(format!("执行 usbipd attach 失败: {}", e));
            }
        }
    }

    // 5. 需要管理员权限。首次映射时先让用户在独立的授权窗口确认，不直接触发 UAC，
    //    避免控制台一闪而过与"可能用户取消"的误报。
    if !authorized {
        let (line_name, line_port) = parse_usbipd_line(&target_line);
        dbg_log(&format!("Device {} needs elevation, requesting user approval", busid));
        return Ok(MapWslOutcome {
            needs_approval: true,
            message: "映射该设备需要管理员权限授权，请在授权窗口中确认".to_string(),
            busid: busid.clone(),
            name: line_name,
            port: line_port,
        });
    }

    // 6. 未绑定 或 直接attach失败，需要管理员权限
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique_id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_result = std::env::temp_dir().join(format!(
        "usbipd_result_{}_{}_{}.txt",
        std::process::id(),
        unique_id,
        temp_rand_suffix()
    ));
    let tmp_result_str = tmp_result.to_str().unwrap_or("C:\\Temp\\usbipd_result.txt");
    let attach_args = usbipd_attach_args(&busid, distro.as_deref(), legacy_distribution_flag);
    let attach_args_ps = attach_args
        .iter()
        .map(|a| format!("'{}'", a.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(" ");

    let ps_script = if already_bound {
        // 已绑定但直接attach失败，用管理员权限attach
        dbg_log(&format!("Using admin to attach {}", busid));
        format!(
            "try {{ \
               $out = & usbipd.exe {attach_args_ps} 2>&1 | Out-String; \
               $out | Out-File -FilePath '{result}' -Encoding UTF8; \
               if ($LASTEXITCODE -ne 0) {{ 'attach失败，退出码: ' + $LASTEXITCODE | Out-File -FilePath '{result}' -Encoding UTF8 -Append; exit 1 }}; \
               '操作成功' | Out-File -FilePath '{result}' -Encoding UTF8 -Append \
             }} catch {{ \
               '异常: ' + $_.Exception.Message | Out-File -FilePath '{result}' -Encoding UTF8; \
               exit 1 \
             }}",
            attach_args_ps = attach_args_ps,
            result = tmp_result_str
        )
    } else {
        // 未绑定，用管理员权限bind + attach
        dbg_log(&format!("Using admin to bind and attach {}", busid));
        format!(
            "try {{ \
               '开始绑定设备 {busid}...' | Out-File -FilePath '{result}' -Encoding UTF8; \
               $bindOut = & usbipd.exe bind --busid {busid} 2>&1 | Out-String; \
               'bind输出: ' + $bindOut | Out-File -FilePath '{result}' -Encoding UTF8 -Append; \
               if ($LASTEXITCODE -ne 0) {{ \
                 'bind失败，退出码: ' + $LASTEXITCODE | Out-File -FilePath '{result}' -Encoding UTF8 -Append; \
                 exit 1 \
               }}; \
               'bind成功，开始附加到WSL...' | Out-File -FilePath '{result}' -Encoding UTF8 -Append; \
               $attachOut = & usbipd.exe {attach_args_ps} 2>&1 | Out-String; \
               'attach输出: ' + $attachOut | Out-File -FilePath '{result}' -Encoding UTF8 -Append; \
               if ($LASTEXITCODE -ne 0) {{ \
                 'attach失败，退出码: ' + $LASTEXITCODE | Out-File -FilePath '{result}' -Encoding UTF8 -Append; \
                 exit 1 \
               }}; \
               '操作成功' | Out-File -FilePath '{result}' -Encoding UTF8 -Append \
             }} catch {{ \
               '异常: ' + $_.Exception.Message | Out-File -FilePath '{result}' -Encoding UTF8; \
               exit 1 \
             }}",
            busid = busid,
            attach_args_ps = attach_args_ps,
            result = tmp_result_str
        )
    };

    // 6. 通过 -EncodedCommand 传脚本内容触发 UAC 提权（不写可预测临时 .ps1，消除 TOCTOU）
    let _ = std::fs::remove_file(&tmp_result);
    let encoded = encode_ps_command(&ps_script);

    dbg_log(&format!("PowerShell elevated attach: busid={}", busid));

    // 不再使用 -Wait：UAC 弹窗未被确认时 -Wait 会永久挂起，导致界面卡死
    // -WindowStyle Hidden：隐藏提权后 PowerShell 的控制台窗口，避免"授权终端一闪而过"
    // Start-Process -Verb RunAs 会阻塞等待 UAC 授权结果。启动退出码不用于立即判定成败
    // （有些环境下成功时退出码也可能非零），而是：启动非零用较短等待，零用较长等待；
    // 最终一律以结果文件内容判断成功/失败，避免误报"授权失败"。
    let launch_status = hidden_command("powershell")
        .args(["-NonInteractive", "-Command"])
        .arg(format!("Start-Process -FilePath 'powershell' -ArgumentList '-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-NonInteractive','-EncodedCommand','{}' -Verb RunAs -WindowStyle Hidden", encoded))
        .status()
        .map_err(|e| format!("提权启动失败: {}", e))?;
    dbg_log(&format!("Elevated attach launch: ok={}, code={:?}", launch_status.success(), launch_status.code()));

    // 启动成功给足时间（60s）完成；启动非零（可能被拒绝 UAC）用较短等待，但结果文件出现仍视为成功
    let poll_secs: u64 = if launch_status.success() { 60 } else { 15 };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(poll_secs);
    // 轮询直到结果文件写入完毕（出现终态标记），避免读取到 usbipd 执行中途的内容，
    // 否则会因尚未写入"操作成功"而误判失败（实际设备已成功映射）。
    let result_exists = loop {
        if std::time::Instant::now() >= deadline { break tmp_result.exists(); }
        if !tmp_result.exists() {
            std::thread::sleep(std::time::Duration::from_millis(150));
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&tmp_result) {
            if is_wsl_result_terminal(&content) { break true; }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    };
    std::thread::sleep(std::time::Duration::from_millis(150)); // 等待最后一次写入落盘

    // 7. 读取提权进程写入的结果文件
    dbg_log(&format!("Reading result file: {:?}", tmp_result));
    let result_content = std::fs::read_to_string(&tmp_result)
        .unwrap_or_else(|e| {
            dbg_log(&format!("Failed to read result file: {}", e));
            String::new()
        })
        .trim()
        .to_string();
    dbg_log(&format!("Result content: {}", result_content));
    let _ = std::fs::remove_file(&tmp_result);

    // 检查是否成功 - 通过结果内容判断
    if result_content.contains("操作成功") {
        Ok(MapWslOutcome {
            needs_approval: false,
            message: format!("已将 {} (busid: {}) 绑定并映射到 WSL", port_name, busid),
            busid: busid.clone(),
            name: String::new(),
            port: String::new(),
        })
    } else if result_exists && result_content.is_empty() {
        // 已绑定时 attach 成功不会写入 "操作成功"，但结果文件存在且无输出表示成功
        Ok(MapWslOutcome {
            needs_approval: false,
            message: format!("已将 {} (busid: {}) 绑定并映射到 WSL", port_name, busid),
            busid: busid.clone(),
            name: String::new(),
            port: String::new(),
        })
    } else if result_content.contains("bind失败") || result_content.contains("attach失败") || result_content.contains("异常") {
        report_error(&format!("WSL映射失败: {}", result_content), "wsl_attach");
        Err(format!("usbipd 映射失败: {}", result_content))
    } else if !launch_status.success() {
        report_error("WSL映射未完成，UAC 可能被拒绝", "wsl_attach");
        Err("未获得管理员授权，已取消映射（UAC 被拒绝）".to_string())
    } else {
        report_error("WSL映射操作未完成，可能超时", "wsl_attach");
        Err("未获得管理员授权（可能取消了 UAC 或操作超时），请重试".to_string())
    }
}

/// 断开WSL串口映射
#[tauri::command]
async fn detach_port_from_wsl(busid: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 先尝试普通权限
        let output = hidden_command("usbipd")
            .args(["detach", "--busid", &busid])
            .output()
            .map_err(|e| format!("执行 usbipd detach 失败: {}", e))?;

        if output.status.success() {
            return Ok(format!("已断开 {} 的WSL映射", busid));
        }

        // 普通权限失败，尝试管理员权限
        dbg_log(&format!("usbipd detach 失败，尝试提权: {}", String::from_utf8_lossy(&output.stderr)));
        let result = run_usbipd_detach_elevated(&busid);
        match result {
            Some(s) if s.contains("成功") || s.is_empty() => Ok(format!("已断开 {} 的WSL映射", busid)),
            Some(s) => {
                report_error(&format!("WSL断开映射失败: {}", s), "detach_port_from_wsl");
                Err(format!("断开失败: {}", s))
            }
            None => {
                report_error("WSL断开映射失败，用户可能取消了管理员权限请求", "detach_port_from_wsl");
                Err("断开失败，可能用户取消了管理员权限请求".to_string())
            }
        }
    })
    .await
    .map_err(|e| format!("任务执行失败: {}", e))?
}

/// busid 白名单：只接受 `数字-数字`（如 `1-4`）。
/// 这个值会被插进以**管理员权限**执行的 PowerShell 脚本（usbipd detach/attach），
/// 必须严格校验，否则 `1-1; <命令>` 就是一条提权命令执行路径。
fn is_valid_busid(s: &str) -> bool {
    let mut parts = s.splitn(2, '-');
    let a = parts.next().unwrap_or("");
    let b = parts.next().unwrap_or("");
    !a.is_empty() && a.chars().all(|c| c.is_ascii_digit())
        && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit())
}

/// usbipd 5.3 把 `--distribution <distro>` 改成了 `--wsl <distro>`（且说明选中发行版已不需要）。
/// 旧版（4.x）只有 `--distribution`。看 `usbipd attach --help` 里有没有 `--distribution`
/// 决定用哪套参数，不要按版本号猜（5.3 的版本串带 branch/sha 后缀）。
fn usbipd_attach_help_has_distribution_flag() -> bool {
    match hidden_command("usbipd").args(["attach", "--help"]).output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            text.contains("--distribution")
        }
        Err(_) => true, // 读不到 help 时按历史语法兜底
    }
}

/// 生成 `usbipd attach` 的参数（不含程序名）。`legacy_distribution_flag=true` 对应 5.3 之前
/// 的 `attach --wsl --busid X --distribution D`；false 对应 5.3+ 的
/// `attach --wsl D --busid X`（没有 distro 时两边都是 `attach --wsl --busid X`）。
fn usbipd_attach_args(busid: &str, distro: Option<&str>, legacy_distribution_flag: bool) -> Vec<String> {
    let distro = distro.map(str::trim).filter(|s| !s.is_empty());
    let mut args = vec!["attach".to_string(), "--wsl".to_string()];
    match (distro, legacy_distribution_flag) {
        (Some(d), true) => {
            args.push("--busid".to_string());
            args.push(busid.to_string());
            args.push("--distribution".to_string());
            args.push(d.to_string());
        }
        (Some(d), false) => {
            args.push(d.to_string());
            args.push("--busid".to_string());
            args.push(busid.to_string());
        }
        (None, _) => {
            args.push("--busid".to_string());
            args.push(busid.to_string());
        }
    }
    args
}

/// 通过 UAC 提权执行 usbipd detach
fn run_usbipd_detach_elevated(busid: &str) -> Option<String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static DETACH_COUNTER: AtomicU64 = AtomicU64::new(0);

    // busid 来自前端，会被直接插进下面那段**以管理员身份执行**的 PowerShell 脚本，
    // 必须严格白名单校验（busid="1-1; <任意命令>" 否则即为提权命令执行）。
    // 兄弟函数 attach_port_to_wsl_blocking 对同一语义参数有同样校验，这里此前漏了。
    if !is_valid_busid(busid) {
        #[cfg(debug_assertions)]
        dbg_log(&format!("run_usbipd_detach_elevated: busid 非法已拒绝: {busid}"));
        return None;
    }
    let unique_id = DETACH_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_result = std::env::temp_dir().join(format!(
        "usbipd_detach_{}_{}_{}.txt",
        std::process::id(),
        unique_id,
        temp_rand_suffix()
    ));
    let tmp_result_str = tmp_result.to_str().unwrap_or("C:\\Temp\\usbipd_detach.txt");

    let ps_script = format!(
        "try {{ \
           $out = & usbipd.exe detach --busid {busid} 2>&1 | Out-String; \
           $out | Out-File -FilePath '{result}' -Encoding UTF8; \
         }} catch {{ \
           $_.Exception.Message | Out-File -FilePath '{result}' -Encoding UTF8; \
         }}",
        busid = busid,
        result = tmp_result_str
    );

    // 通过 -EncodedCommand 传脚本内容，避免写可预测的临时 .ps1（TOCTOU）
    let _ = std::fs::remove_file(&tmp_result);
    let encoded = encode_ps_command(&ps_script);
    // 不再使用 -Wait：UAC 弹窗未被确认时 -Wait 会永久挂起，导致界面卡死
    // -WindowStyle Hidden：隐藏提权后 PowerShell 的控制台窗口，避免"授权终端一闪而过"
    // 捕获启动退出码：非零（UAC 可能被拒绝）用较短等待；零（UAC 已同意）给 usbipd 足够时间完成。
    let launch_status = hidden_command("powershell")
        .args(["-NonInteractive", "-Command"])
        .arg(format!("Start-Process -FilePath 'powershell' -ArgumentList '-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-NonInteractive','-EncodedCommand','{}' -Verb RunAs -WindowStyle Hidden", encoded))
        .status();
    let ok = launch_status.map(|s| s.success()).unwrap_or(false);
    dbg_log(&format!("Elevated detach launch ok={}", ok));
    let poll_secs: u64 = if ok { 20 } else { 8 };
    // 轮询结果文件直到超时（UAC 未确认也不会永久阻塞）
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(poll_secs);
    while !tmp_result.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::thread::sleep(std::time::Duration::from_millis(200)); // 等待文件写入完成

    let result = std::fs::read_to_string(&tmp_result).ok();
    let _ = std::fs::remove_file(&tmp_result);
    result
}

/// 保存用户配置到 AppData 目录
#[tauri::command]
fn save_config(config_json: String) -> Result<(), String> {
    use std::fs;

    let config_dir = dirs_config_path().ok_or("无法获取应用配置目录")?;
    fs::create_dir_all(&config_dir).map_err(|e| format!("创建配置目录失败: {}", e))?;
    let config_file = config_dir.join("config.json");
    fs::write(&config_file, &config_json).map_err(|e| format!("写入配置失败: {}", e))?;
    Ok(())
}

/// 读取用户配置（不存在时返回空字符串）
#[tauri::command]
fn load_config() -> Result<String, String> {
    use std::fs;

    let config_dir = match dirs_config_path() {
        Some(p) => p,
        None => return Ok(String::new()),
    };
    let config_file = config_dir.join("config.json");
    match fs::read_to_string(&config_file) {
        Ok(s) => Ok(s),
        Err(_) => Ok(String::new()),
    }
}

/// 备份用户配置（升级/迁移前兜底，防止旧配置被覆盖时丢失）
#[tauri::command]
fn backup_config() -> Result<String, String> {
    use std::fs;

    let config_dir = match dirs_config_path() {
        Some(p) => p,
        None => return Ok(String::new()),
    };
    let config_file = config_dir.join("config.json");
    let backup_file = config_dir.join("config.json.bak");
    // 已存在备份时覆盖；无配置文件则跳过（无配置可备份）
    if let Ok(s) = fs::read_to_string(&config_file) {
        fs::write(&backup_file, &s).map_err(|e| format!("备份配置失败: {}", e))?;
    }
    Ok(backup_file.to_string_lossy().into_owned())
}

/// 获取应用配置目录路径（跨平台）
fn dirs_config_path() -> Option<std::path::PathBuf> {
    // Windows: %APPDATA%\seahi-serial
    // macOS:   ~/Library/Application Support/seahi-serial
    // Linux:   ~/.config/seahi-serial
    #[cfg(windows)]
    {
        std::env::var("APPDATA").ok().map(|p| std::path::PathBuf::from(p).join("seahi-serial"))
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").ok().map(|p| std::path::PathBuf::from(p).join(".config").join("seahi-serial"))
    }
}

// ===== 快速指令外部文件（导入 / 导出 / 写回） =====
//
// 语义：**文件就是列表的存储** —— 导入一个文件后，面板里的增删改都写回它，不再有两份真相。
// 因此三件事必须做对：
//   ① 路径只认用户在原生文件框里亲手选过的（同 save_log / BLE 从机配置的纪律：
//      capabilities 只有 core:*、没有 fs 插件，绝不让前端传任意路径来读写文件）；
//   ② 写回前比对内容哈希 —— 文件被别的编辑器改过就报冲突，绝不静默覆盖别人的改动；
//   ③ 原子写（临时文件 + rename），并沿用读入时的编码（用户的 GBK 文件不会被偷偷变成 UTF-8）。

/// 单个指令文件大小上限：读之前先看 metadata（也拦得住手抖选了个几百 MB 的日志）
const QUICK_CMD_FILE_MAX_BYTES: u64 = 256 * 1024;
/// 允许表最多记多少条路径（超出按最久未用淘汰）
const QUICK_CMD_FILE_MAX_ALLOWED: usize = 50;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct QuickCmdFiles {
    /// 用户在原生文件框里选过的路径（读/写都只认这些）
    allowed: Vec<String>,
    /// 上次读/写后原始字节的 SHA-256（hex），用于"文件是否被外部改过"的冲突检测
    #[serde(default)]
    hashes: std::collections::HashMap<String, String>,
}

static QUICK_CMD_FILES: std::sync::OnceLock<std::sync::Mutex<QuickCmdFiles>> = std::sync::OnceLock::new();

fn quick_cmd_files_path() -> Option<std::path::PathBuf> {
    dirs_config_path().map(|d| d.join("quick-cmds-files.json"))
}

fn quick_cmd_files() -> &'static std::sync::Mutex<QuickCmdFiles> {
    QUICK_CMD_FILES.get_or_init(|| {
        let loaded = quick_cmd_files_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<QuickCmdFiles>(&s).ok())
            .unwrap_or_default();
        std::sync::Mutex::new(loaded)
    })
}

/// 原子落盘（临时文件 + rename）。这张表丢了顶多让用户重选一次文件，失败只记日志不报错。
fn quick_cmd_files_persist(files: &QuickCmdFiles) {
    let Some(path) = quick_cmd_files_path() else { return };
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let Ok(text) = serde_json::to_string_pretty(files) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text.as_bytes()).is_ok() { let _ = std::fs::rename(&tmp, &path); }
}

/// 允许表的插入逻辑（纯函数，便于无盘单测）：LRU 挪到末尾，超上限丢最旧的
fn quick_cmd_allow_push(files: &mut QuickCmdFiles, path: &str, hash: Option<String>) {
    if path.is_empty() { return; }
    if let Some(h) = hash { files.hashes.insert(path.to_string(), h); }
    if let Some(pos) = files.allowed.iter().position(|p| p == path) { files.allowed.remove(pos); }
    files.allowed.push(path.to_string());
    while files.allowed.len() > QUICK_CMD_FILE_MAX_ALLOWED {
        let old = files.allowed.remove(0);
        files.hashes.remove(&old);
    }
}

/// 记一条"用户亲手选过"的路径，并落盘
fn quick_cmd_file_remember(path: &str, hash: Option<String>) {
    if path.is_empty() { return; }
    let mut files = quick_cmd_files().lock().unwrap_or_else(|e| e.into_inner());
    quick_cmd_allow_push(&mut files, path, hash);
    quick_cmd_files_persist(&files);
}

fn quick_cmd_file_allowed(path: &str) -> bool {
    quick_cmd_files().lock().unwrap_or_else(|e| e.into_inner()).allowed.iter().any(|p| p == path)
}

/// 文本解码：UTF-8（含 BOM）优先 → 失败回退 GBK(936) → 再失败用有损 UTF-8。
/// 返回 (文本, 编码标记)；写回时按同一标记编码，不能把用户的 GBK 文件变成乱码。
fn decode_text_file(raw: &[u8]) -> (String, String) {
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(rest).to_string(), "utf-8-bom".to_string());
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return (s.to_string(), "utf-8".to_string());
    }
    if let Some(s) = decode_gbk(raw) {
        return (s, "gbk".to_string());
    }
    (String::from_utf8_lossy(raw).to_string(), "utf-8".to_string())
}

/// GBK(936) → Unicode。`MB_ERR_INVALID_CHARS`(8) 让非法字节直接失败，而不是变成 '?'。
#[cfg(windows)]
fn decode_gbk(raw: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    const CP_GBK: u32 = 936;
    const MB_ERR_INVALID_CHARS: u32 = 8;
    if raw.is_empty() { return Some(String::new()); }
    let need = unsafe {
        MultiByteToWideChar(CP_GBK, MB_ERR_INVALID_CHARS, raw.as_ptr(), raw.len() as i32, std::ptr::null_mut(), 0)
    };
    if need <= 0 { return None; }
    let mut buf = vec![0u16; need as usize];
    let got = unsafe {
        MultiByteToWideChar(CP_GBK, MB_ERR_INVALID_CHARS, raw.as_ptr(), raw.len() as i32, buf.as_mut_ptr(), need)
    };
    if got <= 0 { return None; }
    buf.truncate(got as usize);
    Some(String::from_utf16_lossy(&buf))
}

#[cfg(not(windows))]
fn decode_gbk(_raw: &[u8]) -> Option<String> { None }

/// 按读入时的编码写回；返回 (字节, 实际用的编码)。GBK 编不出来的字符会退到 UTF-8。
fn encode_text_file(text: &str, enc: &str) -> (Vec<u8>, String) {
    if enc == "gbk" {
        if let Some(v) = encode_gbk(text) { return (v, "gbk".to_string()); }
        return (text.as_bytes().to_vec(), "utf-8".to_string());
    }
    if enc == "utf-8-bom" {
        let mut v = vec![0xEF, 0xBB, 0xBF];
        v.extend_from_slice(text.as_bytes());
        return (v, "utf-8-bom".to_string());
    }
    (text.as_bytes().to_vec(), "utf-8".to_string())
}

#[cfg(windows)]
fn encode_gbk(text: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::Globalization::WideCharToMultiByte;
    const CP_GBK: u32 = 936;
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() { return Some(Vec::new()); }
    let mut used_default: i32 = 0;
    let need = unsafe {
        WideCharToMultiByte(CP_GBK, 0, wide.as_ptr(), wide.len() as i32,
                            std::ptr::null_mut(), 0, std::ptr::null(), &mut used_default)
    };
    if need <= 0 || used_default != 0 { return None; }   // 有编不出来的字符 → 交给调用方退 UTF-8
    let mut buf = vec![0u8; need as usize];
    let got = unsafe {
        WideCharToMultiByte(CP_GBK, 0, wide.as_ptr(), wide.len() as i32,
                            buf.as_mut_ptr(), need, std::ptr::null(), &mut used_default)
    };
    if got <= 0 || used_default != 0 { return None; }
    buf.truncate(got as usize);
    Some(buf)
}

#[cfg(not(windows))]
fn encode_gbk(_text: &str) -> Option<Vec<u8>> { None }

#[cfg(test)]
mod quick_cmd_file_tests {
    use super::*;

    #[test]
    fn decode_plain_utf8_and_bom() {
        assert_eq!(decode_text_file("AT+GMR".as_bytes()), ("AT+GMR".to_string(), "utf-8".to_string()));
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("查版本".as_bytes());
        assert_eq!(decode_text_file(&bom), ("查版本".to_string(), "utf-8-bom".to_string()));
    }

    #[test]
    fn decode_gbk_fallback_keeps_chinese() {
        // "指令" 的 GBK 编码：D6 B8 C1 EE
        let gbk = [0xD6u8, 0xB8, 0xC1, 0xEE];
        assert_eq!(decode_text_file(&gbk), ("指令".to_string(), "gbk".to_string()));
    }

    #[test]
    fn gbk_round_trip_and_unmappable_fallback() {
        // GBK 能编出来的：读回来必须一模一样（写回不会把用户的 GBK 文件变成乱码）
        let (bytes, enc) = encode_text_file("查版本 AT+GMR", "gbk");
        assert_eq!(enc, "gbk");
        assert_eq!(decode_text_file(&bytes), ("查版本 AT+GMR".to_string(), "gbk".to_string()));
        // GBK 编不出来的（emoji）→ 退回 UTF-8，而不是写成 '?' 把内容吃掉
        let (_, enc2) = encode_text_file("🚀", "gbk");
        assert_eq!(enc2, "utf-8");
        // 带 BOM 的 UTF-8 写回仍带 BOM
        let (b3, e3) = encode_text_file("x", "utf-8-bom");
        assert_eq!(e3, "utf-8-bom");
        assert_eq!(&b3[..3], &[0xEF, 0xBB, 0xBF]);
    }

    #[test]
    fn allow_list_is_lru_and_capped() {
        let mut files = QuickCmdFiles::default();
        for i in 0..(QUICK_CMD_FILE_MAX_ALLOWED + 5) {
            quick_cmd_allow_push(&mut files, &format!("C:\\cmds\\f{i}.md"), Some(format!("h{i}")));
        }
        assert_eq!(files.allowed.len(), QUICK_CMD_FILE_MAX_ALLOWED, "超出上限要淘汰");
        assert!(!files.allowed.contains(&"C:\\cmds\\f0.md".to_string()), "最旧的应被丢掉");
        assert!(files.allowed.contains(&format!("C:\\cmds\\f{}.md", QUICK_CMD_FILE_MAX_ALLOWED + 4)),
            "最新的必须在表里");
        // 重复选同一个文件：只挪位置，不重复登记
        let last = format!("C:\\cmds\\f{}.md", QUICK_CMD_FILE_MAX_ALLOWED + 4);
        quick_cmd_allow_push(&mut files, &last, None);
        assert_eq!(files.allowed.iter().filter(|p| **p == last).count(), 1);
        assert_eq!(files.allowed.last().unwrap(), &last);
        // 淘汰时对应的哈希也要清掉，别让表无限长
        assert!(files.hashes.len() <= QUICK_CMD_FILE_MAX_ALLOWED);
    }

    #[test]
    fn file_size_cap_is_256kb() {
        assert_eq!(QUICK_CMD_FILE_MAX_BYTES, 256 * 1024);
        // 读之前先看 metadata：超限的路径直接拒（这里只验证常量与错误文案的约定）
        let too_big = QUICK_CMD_FILE_MAX_BYTES + 1;
        assert!(too_big > QUICK_CMD_FILE_MAX_BYTES);
    }
}

/// 读一个指令文件：先看大小上限，再解码，返回 {path,text,encoding,hash}
fn quick_cmd_read(path: &std::path::Path) -> Result<serde_json::Value, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    if !meta.is_file() { return Err(format!("{} 不是普通文件", path.display())); }
    if meta.len() > QUICK_CMD_FILE_MAX_BYTES {
        return Err(format!("文件太大（{} KB），上限 {} KB", meta.len() / 1024, QUICK_CMD_FILE_MAX_BYTES / 1024));
    }
    let raw = std::fs::read(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let (text, encoding) = decode_text_file(&raw);
    Ok(serde_json::json!({
        "path": path.to_string_lossy(),
        "text": text,
        "encoding": encoding,
        "hash": sha256_hex(&raw),
    }))
}

/// 导入：弹原生文件框选一个指令文件。注意这里只收 md/txt/tsv/csv 做筛选，
/// 但**不按逗号切分**（AT 指令里逗号是常态，CSV 一路切下去必然切碎）——解析规则见前端。
#[tauri::command]
fn quick_cmds_pick_file() -> Result<Option<serde_json::Value>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择快速指令文件")
        .add_filter("指令文件（Markdown 表格 / TSV / 纯指令行）", &["md", "markdown", "txt", "tsv", "csv"])
        .add_filter("全部文件", &["*"])
        .pick_file();
    let Some(path) = picked else { return Ok(None) };
    let v = quick_cmd_read(&path)?;
    quick_cmd_file_remember(v["path"].as_str().unwrap_or_default(), v["hash"].as_str().map(|s| s.to_string()));
    Ok(Some(v))
}

/// 重载：按已挂载的路径重读（路径必须曾在原生框里选过）
#[tauri::command]
fn quick_cmds_read_file(path: String) -> Result<serde_json::Value, String> {
    if !quick_cmd_file_allowed(&path) {
        return Err("这个路径不是你在文件框里选过的，已拒绝读取".into());
    }
    let v = quick_cmd_read(std::path::Path::new(&path))?;
    quick_cmd_file_remember(&path, v["hash"].as_str().map(|s| s.to_string()));
    Ok(v)
}

/// 写回：面板里增/删/改后调用。expect_hash 与磁盘当前内容不一致 → 报冲突（让用户先重载或另存）
#[tauri::command]
fn quick_cmds_write_file(path: String, text: String, encoding: String, expect_hash: String) -> Result<serde_json::Value, String> {
    if !quick_cmd_file_allowed(&path) {
        return Err("这个路径不是你在文件框里选过的，已拒绝写入".into());
    }
    let p = std::path::PathBuf::from(&path);
    // 没有内容基线（前端没能成功读过一次）就直接拒 —— 那种情况下写回等于按内存列表重写用户的文件
    if expect_hash.is_empty() {
        return Err("拒绝写入：没有内容基线（请先成功读取一次该文件再改）".into());
    }
    if let Ok(raw) = std::fs::read(&p) {
        let cur = sha256_hex(&raw);
        if cur != expect_hash {
            return Err("冲突：文件已被其它程序修改（请先「重载」再改，或「另存」到新文件）".into());
        }
    }
    if text.len() as u64 > QUICK_CMD_FILE_MAX_BYTES {
        return Err(format!("内容超出上限 {} KB", QUICK_CMD_FILE_MAX_BYTES / 1024));
    }
    let (bytes, actual_enc) = encode_text_file(&text, &encoding);
    let tmp = std::path::PathBuf::from(format!("{}.seahi-tmp", path));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入失败: {e}"))?;
    std::fs::rename(&tmp, &p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换 {} 失败: {e}", p.display())
    })?;
    let hash = sha256_hex(&bytes);
    quick_cmd_file_remember(&path, Some(hash.clone()));
    Ok(serde_json::json!({ "path": path, "hash": hash, "encoding": actual_enc, "bytes": bytes.len() }))
}

/// 导出：弹保存框把当前列表另存一份（只给 Markdown/TSV/纯文本，不给 CSV —— 逗号会切碎 AT 指令）
#[tauri::command]
fn quick_cmds_export_file(text: String, encoding: String, default_name: String) -> Result<Option<serde_json::Value>, String> {
    let name = if default_name.trim().is_empty() { "quick-cmds.md".to_string() } else { default_name };
    let picked = rfd::FileDialog::new()
        .set_title("导出快速指令")
        .set_file_name(&name)
        .add_filter("Markdown 表格", &["md"])
        .add_filter("TSV 表格", &["tsv", "txt"])
        .save_file();
    let Some(path) = picked else { return Ok(None) };
    if text.len() as u64 > QUICK_CMD_FILE_MAX_BYTES {
        return Err(format!("内容超出上限 {} KB", QUICK_CMD_FILE_MAX_BYTES / 1024));
    }
    let (bytes, actual_enc) = encode_text_file(&text, &encoding);
    std::fs::write(&path, &bytes).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    let path_str = path.to_string_lossy().to_string();
    let hash = sha256_hex(&bytes);
    quick_cmd_file_remember(&path_str, Some(hash.clone()));
    Ok(Some(serde_json::json!({ "path": path_str, "hash": hash, "encoding": actual_enc })))
}

// ===== 窗口大小与位置记忆 =====
// 在退出时把主窗口的几何信息写入 %APPDATA%\seahi-serial\window.json，
// 下次启动时据此恢复窗口大小与位置（含最大化状态）。
// 注意：最大化时只翻转 maximized 标志并保留最近一次“非最大化”时的普通几何，
// 以免把最大化后的工作区尺寸误存为普通尺寸，导致还原时窗口异常。

/// 持久化的窗口状态（单位：物理像素）
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct SavedWindowState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

impl Default for SavedWindowState {
    fn default() -> Self {
        // 与 tauri.conf.json 中 main 窗口的默认几何保持一致
        SavedWindowState { x: 0, y: 0, width: 1047, height: 794, maximized: false }
    }
}

fn window_state_file() -> Option<std::path::PathBuf> {
    dirs_config_path().map(|d| d.join("window.json"))
}

fn load_window_state() -> Option<SavedWindowState> {
    let f = window_state_file()?;
    std::fs::read_to_string(f).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn save_window_state(s: &SavedWindowState) {
    if let Some(f) = window_state_file() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(f, json);
        }
    }
}

/// 捕获当前窗口几何并持久化。核心约定：窗口处于最大化时只更新标志、保留
/// 已存的普通几何；处于最小化/隐藏等异常态时不改写普通几何（此时系统会给
/// 出 (-32000,-32000) 之类的哨兵坐标，写入会污染记录）。
fn persist_window_geometry(window: &tauri::Window) {
    if window.label() != "main" {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let minimized = window.is_minimized().unwrap_or(false);
    let mut state = load_window_state().unwrap_or_default();
    if maximized {
        state.maximized = true;
    } else {
        state.maximized = false;
        if !minimized {
            // 位置必须用“外框”坐标(outer_position)：恢复时 set_position 设置的正是外框左上角，
            // 若这里保存“客户区”坐标(inner_position)，无边框窗口因外框比客户区外扩一圈 margin，
            // 每次恢复都会把窗口再向右/下推 margin，反复开关便持续漂移。
            // 尺寸仍取内尺寸(inner_size)，因为 set_size 设置的是客户区(内容)尺寸，二者一致。
            if let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) {
                state.x = pos.x;
                state.y = pos.y;
                state.width = size.width;
                state.height = size.height;
            }
        }
    }
    save_window_state(&state);
}

/// Moved / Resized 自动保存的去抖计时（只在窗口 label=main 时使用）
static WINDOW_SAVE_DEBOUNCE: std::sync::OnceLock<std::sync::Mutex<Option<std::time::Instant>>> =
    std::sync::OnceLock::new();

/// 事件触发的自动保存：force 用于 CloseRequested 强制写盘；否则按 ~400ms 去抖，
/// 避免拖动/缩放窗口时高频写文件。
fn window_auto_save(window: &tauri::Window, force: bool) {
    if window.label() != "main" {
        return;
    }
    // 启动时窗口先隐藏用于恢复几何，这段时间会触发 Moved/Resized，但那是程序自己摆放的
    // 瞬时态，写盘会污染记录（甚至存下 2068×2060 这类异常尺寸）。因此非强制的自动保存
    // 仅在窗口已可见(用户实际交互/显示后)才执行；CloseRequested(force)不受此限制。
    if !force && !window.is_visible().unwrap_or(false) {
        return;
    }
    let lock = WINDOW_SAVE_DEBOUNCE.get_or_init(|| std::sync::Mutex::new(None));
    if !force {
        let last = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = *last {
            if prev.elapsed() < std::time::Duration::from_millis(400) {
                return;
            }
        }
    }
    persist_window_geometry(window);
    if let Ok(mut last) = lock.lock() {
        *last = Some(std::time::Instant::now());
    }
}

/// 迁移兜底：0.5.1 之前窗口尺寸是存在 `config.json` 的 `windowWidth`/`windowHeight` 里的
/// （由前端 `collectConfig` 写入），没有位置、也没有最大化状态。刚升级上来的老用户
/// 一次都还没写过 `window.json`，若直接回退默认值，窗口尺寸会被重置一次（用户可感知）。
/// 所以读不到 `window.json` 时用它兜一次尺寸。
fn legacy_window_state_from_config() -> Option<SavedWindowState> {
    let cfg = dirs_config_path()?.join("config.json");
    let text = std::fs::read_to_string(cfg).ok()?;
    legacy_window_state_from_config_json(&text)
}

/// 从 `config.json` 的文本里取旧的窗口尺寸字段（纯函数，便于单测）。
fn legacy_window_state_from_config_json(text: &str) -> Option<SavedWindowState> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let width = v.get("windowWidth").and_then(|x| x.as_u64()).unwrap_or(0);
    let height = v.get("windowHeight").and_then(|x| x.as_u64()).unwrap_or(0);
    if width == 0 || height == 0 {
        return None;
    }
    Some(SavedWindowState {
        // 旧字段里没有位置：留 (0,0) 但由调用方决定**不恢复位置**（否则会把窗口顶到左上角，
        // 还不如保持 tauri.conf.json 的居中）。
        x: 0,
        y: 0,
        width: width.min(u32::MAX as u64) as u32,
        height: height.min(u32::MAX as u64) as u32,
        maximized: false,
    })
}

/// 恢复窗口几何：仅在启动时调用一次。位置需保证落在某块显示器可见区域内，
/// 避免用户拔掉外接显示器后窗口被“放”到不可见的虚拟屏上。
fn apply_window_state(window: &tauri::WebviewWindow) {
    // window.json 优先（含位置 + 最大化）；读不到时退回老配置里的尺寸。
    // `restore_pos` 只有前者为真 —— 旧字段没有位置，用 (0,0) 会把窗口挪到左上角。
    let (state, restore_pos) = match load_window_state() {
        Some(s) => (s, true),
        None => match legacy_window_state_from_config() {
            Some(s) => (s, false),
            None => return,
        },
    };
    let width = state.width.max(838);
    let height = state.height.max(650);
    if state.maximized {
        let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize { width, height }));
        let _ = window.maximize();
        return;
    }
    let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize { width, height }));
    // 仅当窗口矩形能与至少一块显示器重叠到可操作尺寸时才恢复位置，否则保持默认居中。
    if restore_pos && rect_on_screen(window.app_handle(), state.x, state.y, width, height) {
        let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition {
            x: state.x,
            y: state.y,
        }));
    }
}

/// 判断 (x,y,w,h)（物理像素）是否能与任一块显示器产生足够大的可见重叠。
fn rect_on_screen(app: &tauri::AppHandle, x: i32, y: i32, w: u32, h: u32) -> bool {
    let Ok(monitors) = app.available_monitors() else { return false };
    for m in monitors {
        let p = m.position();
        let s = m.size();
        let (mx, my) = (p.x, p.y);
        let (mw, mh) = (s.width as i32, s.height as i32);
        let ow = (x + w as i32).min(mx + mw) - x.max(mx);
        let oh = (y + h as i32).min(my + mh) - y.max(my);
        // 至少露出标题栏高度 + 一定宽度才算“可见”，否则视为在屏外
        if ow >= 60 && oh >= 40 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod window_state_tests {
    use super::*;

    #[test]
    fn legacy_config_size_is_used_as_fallback() {
        // 老用户的 config.json：只有尺寸、没有位置（位置与最大化状态是 window.json 才有的）
        let s = legacy_window_state_from_config_json(
            r#"{"version":2,"windowWidth":1400,"windowHeight":900,"theme":"dark"}"#,
        )
        .expect("旧配置里有尺寸就该回退，否则老用户升级后窗口尺寸被重置一次");
        assert_eq!((s.width, s.height), (1400, 900));
        assert!(!s.maximized, "旧字段没有最大化状态，不能凭空当成最大化");
    }

    #[test]
    fn legacy_config_without_size_yields_nothing() {
        // 没写过尺寸（或为 0、只写了一半）→ 不回退，保持 tauri.conf.json 的默认几何
        assert!(legacy_window_state_from_config_json(r#"{"version":2}"#).is_none());
        assert!(legacy_window_state_from_config_json(r#"{"windowWidth":0,"windowHeight":900}"#).is_none());
        assert!(legacy_window_state_from_config_json(r#"{"windowWidth":1400}"#).is_none());
        // 配置损坏也不能 panic —— 这是启动路径，panic 等于应用起不来
        assert!(legacy_window_state_from_config_json("not json").is_none());
        assert!(legacy_window_state_from_config_json("").is_none());
    }

    #[test]
    fn saved_window_state_round_trips_through_json() {
        // 副屏在主屏左侧时 x 为负，必须能存能读（否则多屏用户的窗口每次都被拉回主屏）
        let s = SavedWindowState { x: -1200, y: 40, width: 1500, height: 950, maximized: true };
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("-1200"));
        let back: SavedWindowState = serde_json::from_str(&text).unwrap();
        assert_eq!((back.x, back.y, back.width, back.height, back.maximized),
                   (-1200, 40, 1500, 950, true));
        // 默认值与 tauri.conf.json 里主窗口的几何（1047×794）一致
        let d = SavedWindowState::default();
        assert_eq!((d.width, d.height), (1047, 794));
        assert!(!d.maximized);
        // 位置哨兵：最小化时系统会给 (-32000,-32000)，只要求能存能读（是否写由 persist 决定）
        let m = SavedWindowState { x: -32000, y: -32000, width: 1047, height: 794, maximized: false };
        assert_eq!(serde_json::from_str::<SavedWindowState>(&serde_json::to_string(&m).unwrap()).unwrap().x, -32000);
    }
}

/// 保存日志内容到文件
#[tauri::command]
fn save_log(content: String, path: String) -> Result<(), String> {
    use std::fs;
    use std::path::Path;

    if path.is_empty() {
        return Err("未设置日志目录".into());
    }

    // 安全：path 必须规范化为最近一次通过 choose_log_directory 选择的目录，防止任意路径写文件
    let allowed_dir = {
        let cache = LAST_LOG_DIR.get_or_init(|| std::sync::Mutex::new(None));
        let lock = cache.lock().map_err(|_| "日志目录锁获取失败".to_string())?;
        lock.clone().unwrap_or_default()
    };
    if allowed_dir.is_empty() {
        return Err("日志目录不是最近一次选择的目录".into());
    }
    let allowed = Path::new(&allowed_dir)
        .canonicalize()
        .map_err(|e| format!("日志目录解析失败: {}", e))?;
    let target = Path::new(&path)
        .canonicalize()
        .map_err(|e| format!("日志目录路径无效: {}", e))?;
    if allowed != target {
        return Err("日志目录不是最近一次选择的目录，已拒绝写入".into());
    }

    let filename = {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::SystemInformation::GetLocalTime;
            use windows_sys::Win32::Foundation::SYSTEMTIME;
            let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
            unsafe { GetLocalTime(&mut st) };
            format!(
                "Serial Debug {:04}-{:02}-{:02} {:02}{:02}{:02}.txt",
                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
            )
        }
        #[cfg(not(windows))]
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            format!("Serial Debug {}.txt", now.as_secs())
        }
    };
    let filepath = Path::new(&path).join(&filename);

    fs::write(&filepath, content).map_err(|e| format!("写入日志失败: {}", e))?;
    Ok(())
}

// ===== 日志隐形缓存 =====
// 每次打开串口并产生收发内容的会话会自动缓存为一个日志文件（无需用户手动保存）。
// 缓存目录：%APPDATA%\seahi-serial\log-cache（Windows）
// 上限 LOG_CACHE_MAX_COUNT 个文件，新建文件时按 FIFO 删除最旧的。

/// 缓存文件前缀（含时间戳，可按键排序）
const LOG_CACHE_PREFIX: &str = "session-";
/// 缓存文件后缀
const LOG_CACHE_SUFFIX: &str = ".log";
/// 最多保留的缓存文件数
const LOG_CACHE_MAX_COUNT: usize = 10;
/// 单个缓存文件的大小上限（超过则停止写入并留一行终止标记）
const LOG_CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 缓存目录总字节上限（软目标：先保证单文件上限，再按总量从最旧删）
const LOG_CACHE_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// 单个监视器的会话缓存状态
struct LogCacheSession {
    /// 会话端口名（用于文件命名）
    port_name: String,
    /// 已打开的文件句柄；None 表示会话尚未写入任何内容（即未创建文件）
    file: Option<std::fs::File>,
    /// 文件完整路径（结束会话时用于清理空文件）
    path: std::path::PathBuf,
    /// 已写入字节数（用于单文件大小上限判断；只在新建文件时归零）
    bytes: u64,
    /// 是否已因超过单文件上限而停止写入
    capped: bool,
}

/// 全局日志隐形缓存状态（key = monitor_id）
struct LogCacheState {
    sessions: std::sync::Mutex<std::collections::HashMap<String, LogCacheSession>>,
}

/// 获取日志缓存目录
fn log_cache_dir() -> std::path::PathBuf {
    let base = dirs_config_path();
    match base {
        Some(p) => p.join("log-cache"),
        None => std::env::temp_dir().join("seahi-serial-log-cache"),
    }
}

/// 紧凑时间戳（用于文件名，Windows 用本地时间）
fn log_cache_time_stamp() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}{:03}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
        )
    }
    #[cfg(not(windows))]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        format!("{}", now.as_millis())
    }
}

/// 清洗端口名为合法的文件名片段
fn sanitize_for_filename(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
            out.push(c);
        } else if c == '/' || c == '\\' {
            out.push('-');
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("port");
    }
    out
}

/// 保证缓存目录不超预算：从最旧开始删（按文件名时间戳升序）。
/// `active` 里的文件正在被会话写入，不删 —— 否则会把日志从正在写的会话脚下抽走。
fn enforce_log_cache_limit_in(
    dir: &std::path::Path,
    max_count: usize,
    max_total_bytes: u64,
    active: &std::collections::HashSet<std::path::PathBuf>,
) {
    use std::fs;
    let mut files: Vec<(std::path::PathBuf, u64)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.starts_with(LOG_CACHE_PREFIX) && name.ends_with(LOG_CACHE_SUFFIX) {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    files.push((p, size));
                }
            }
        }
    }
    files.sort(); // 文件名前缀含可排序时间戳，字典序即时间序
    let removable: Vec<(std::path::PathBuf, u64)> = files
        .iter()
        .filter(|(p, _)| !active.contains(p))
        .cloned()
        .collect();
    let mut total: u64 = files.iter().map(|(_, s)| *s).sum();
    let mut count = files.len();
    for (p, size) in removable.iter() {
        if count <= max_count && total <= max_total_bytes {
            break;
        }
        if fs::remove_file(p).is_ok() {
            total = total.saturating_sub(*size);
            count = count.saturating_sub(1);
        }
    }
}

/// **创建新缓存文件之前**腾位：紧接着还要多出一个文件，所以目标数是 `LOG_CACHE_MAX_COUNT - 1`
/// —— 建完正好 ≤ `LOG_CACHE_MAX_COUNT`。
///
/// 为什么不在 `enforce_log_cache_limit_in` 里把比较符改成 `<`：那个函数的语义是
/// "这个目录里最多留 N 个"（单测直接按这个语义用它），把"马上还要再建一个"这层意图
/// 藏进比较符里，会让两个调用点的含义都变模糊。这里用一个名字把意图写明白。
///
/// 2026-09 审计发现的真实缺陷：原来在建文件**之前**直接调 `enforce_log_cache_limit`（目标 10），
/// 目录里恰好有 10 个时就 break 不删，紧接着建出第 11 个 —— 声明为硬上限的"最多 10 个"
/// 从来就没成立过（单测从 12 个文件起步，正好绕过了 `count == max_count` 这个边界）。
fn make_room_for_new_log_cache(
    dir: &std::path::Path,
    active: &std::collections::HashSet<std::path::PathBuf>,
) {
    enforce_log_cache_limit_in(
        dir,
        LOG_CACHE_MAX_COUNT.saturating_sub(1),
        LOG_CACHE_MAX_TOTAL_BYTES,
        active,
    );
}

/// 开一次会话缓存时对**已存在**会话的处理。
///
/// 正常情况下幂等：保留原文件，自动重连时日志连续。
/// 但**触顶（capped）的会话必须换一个新文件**（返回 `true`）—— 否则那个面板的日志缓存
/// 会永久失效且不再通知：`start_log_cache` 原来是 `or_insert_with`，把 `capped` 一起保住了，
/// 之后 `append_log_cache` 每次都静默 `return`，只有把整个监视器关掉才释放（2026-09 审计发现）。
fn restart_capped_log_cache_session(sess: &mut LogCacheSession) -> bool {
    if !sess.capped {
        return false;
    }
    sess.file = None;                       // → append 时会新建文件（并先腾位）
    sess.path = std::path::PathBuf::new();
    sess.bytes = 0;
    sess.capped = false;
    true
}

/// 标记一次串口会话开始（幂等：已存在则保留原文件，自动重连时日志连续）
#[tauri::command]
fn start_log_cache(state: tauri::State<'_, LogCacheState>, monitor_id: String, port_name: String) -> Result<(), String> {
    let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sess) = sessions.get_mut(&monitor_id) {
        restart_capped_log_cache_session(sess);
        return Ok(());
    }
    sessions.insert(monitor_id, LogCacheSession {
        port_name,
        file: None,
        path: std::path::PathBuf::new(),
        bytes: 0,
        capped: false,
    });
    Ok(())
}

/// 向当前会话缓存文件追加内容。首次写入时创建文件并清理旧缓存（≤10 个 / ≤64 MiB）。
/// 单文件超过 LOG_CACHE_MAX_BYTES 后停止写入并留一行终止标记，同时通知前端（不静默丢弃）。
#[tauri::command]
fn append_log_cache(
    app: tauri::AppHandle,
    state: tauri::State<'_, LogCacheState>,
    monitor_id: String,
    content: String,
) -> Result<(), String> {
    use std::io::Write;
    if content.is_empty() {
        return Ok(());
    }
    let mut capped_notice: Option<u64> = None;
    {
        let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());

        // 1) 确保会话存在
        if !sessions.contains_key(&monitor_id) {
            sessions.insert(
                monitor_id.clone(),
                LogCacheSession {
                    port_name: String::new(),
                    file: None,
                    path: std::path::PathBuf::new(),
                    bytes: 0,
                    capped: false,
                },
            );
        }

        // 2) 尚未建文件则先建（创建目录 → 清理旧缓存 → 新建）
        let need_create = sessions.get(&monitor_id).map(|s| s.file.is_none()).unwrap_or(false);
        if need_create {
            let dir = log_cache_dir();
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建日志缓存目录失败: {}", e))?;
            // 正在被其它会话写入的文件不能删（否则会把日志从其脚下抽走）
            let active: std::collections::HashSet<std::path::PathBuf> = sessions
                .values()
                .filter(|s| !s.path.as_os_str().is_empty())
                .map(|s| s.path.clone())
                .collect();
            // 建文件**之前**腾位（目标 = 上限 - 1，建完正好 ≤ 上限，见函数注释）
            make_room_for_new_log_cache(&dir, &active);
            let port_name = sessions
                .get(&monitor_id)
                .map(|s| s.port_name.clone())
                .unwrap_or_default();
            let filename = format!(
                "{}{}-{}{}",
                LOG_CACHE_PREFIX,
                log_cache_time_stamp(),
                sanitize_for_filename(&port_name),
                LOG_CACHE_SUFFIX
            );
            let path = dir.join(&filename);
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("创建日志缓存文件失败: {}", e))?;
            if let Some(sess) = sessions.get_mut(&monitor_id) {
                sess.path = path;
                sess.file = Some(file);
                sess.bytes = 0;
                sess.capped = false;
            }
        }

        // 3) 写入，或触顶后只补一行终止标记
        if let Some(sess) = sessions.get_mut(&monitor_id) {
            if sess.capped {
                return Ok(());
            }
            let add = content.len() as u64;
            if sess.bytes + add > LOG_CACHE_MAX_BYTES {
                if let Some(f) = sess.file.as_mut() {
                    let marker = format!(
                        "\n--- 日志缓存已达单文件上限 {} MiB，后续内容不再写入（完整内容请以实时输出或导出为准）---\n",
                        LOG_CACHE_MAX_BYTES / (1024 * 1024)
                    );
                    let _ = f.write_all(marker.as_bytes());
                    let _ = f.flush();
                }
                sess.capped = true;
                capped_notice = Some(LOG_CACHE_MAX_BYTES);
            } else {
                if let Some(f) = sess.file.as_mut() {
                    f.write_all(content.as_bytes())
                        .map_err(|e| format!("写入日志缓存失败: {}", e))?;
                    let _ = f.flush();
                }
                sess.bytes += add;
            }
        }
    }
    // 在释放锁之后再通知前端，避免持锁做跨进程通信
    if let Some(max_bytes) = capped_notice {
        dbg_log(&format!(
            "append_log_cache: 会话 {} 已达单文件上限 {} 字节，停止写入",
            monitor_id, max_bytes
        ));
        let _ = app.emit(
            "log-cache-capped",
            serde_json::json!({ "monitorId": monitor_id, "maxBytes": max_bytes }),
        );
    }
    Ok(())
}

/// 结束当前会话缓存：关闭文件句柄，若文件为空则删除，并清理会话状态
#[tauri::command]
fn end_log_cache(state: tauri::State<'_, LogCacheState>, monitor_id: String) -> Result<(), String> {
    let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sess) = sessions.remove(&monitor_id) {
        drop(sess.file);
        if sess.path.exists() {
            let size = std::fs::metadata(&sess.path).map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                let _ = std::fs::remove_file(&sess.path);
            }
        }
    }
    Ok(())
}

/// 清空某个监视器的**磁盘会话缓存**（「清除内容」时一起调，issue #22）。
///
/// 只截断、不删文件：句柄还开着，删掉会让后续写入落在一个已删除的 inode 上
/// （Windows 上也删不掉打开中的文件）。截断后 `bytes` 归零、`capped` 复位 ——
/// 已经触顶停写过的会话也能接着记。返回 false 表示这个会话还没写过任何内容（没有文件可清）。
///
/// ⚠️ **不能用 `sess.file.set_len(0)`**：写句柄是以 `append(true)` 打开的，Windows 上那只有
/// `FILE_APPEND_DATA`，`set_len` 会直接 `Access is denied (os error 5)`。这里另开一个带写权限的
/// 句柄去截断，原来那个 append 句柄继续用（append 每次都写到文件末尾，截断后自然落到 0）。
fn truncate_log_cache_session(sess: &mut LogCacheSession) -> Result<bool, String> {
    sess.bytes = 0;
    sess.capped = false;
    if sess.file.is_none() {
        return Ok(false);
    }
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(&sess.path)
        .map_err(|e| format!("清空日志缓存失败: {}", e))?;
    f.set_len(0).map_err(|e| format!("清空日志缓存失败: {}", e))?;
    Ok(true)
}

/// 界面点「清除内容」时，把该分栏的磁盘缓存也清掉（2026-10 issue #22：
/// 用户以为敏感日志已清除，实际 `%APPDATA%\seahi-serial\log-cache\session-*.log` 还在）。
#[tauri::command]
fn clear_log_cache(state: tauri::State<'_, LogCacheState>, monitor_id: String) -> Result<bool, String> {
    let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
    match sessions.get_mut(&monitor_id) {
        Some(sess) => truncate_log_cache_session(sess),
        None => Ok(false),
    }
}

/// 列出当前已缓存的日志文件（供界面展示/排查，返回文件名 + 大小 + 修改时间）
#[tauri::command]
fn list_log_cache() -> Result<Vec<serde_json::Value>, String> {
    use std::fs;
    let dir = log_cache_dir();
    let mut items: Vec<serde_json::Value> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with(LOG_CACHE_PREFIX) && name.ends_with(LOG_CACHE_SUFFIX) {
                        if let Ok(meta) = p.metadata() {
                            let modified = meta.modified()
                                .ok()
                                .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
                                .map(|d| d.as_millis())
                                .unwrap_or(0);
                            items.push(serde_json::json!({
                                "name": name,
                                "size": meta.len(),
                                "modified": modified,
                            }));
                        }
                    }
                }
            }
        }
    }
    items.sort_by(|a, b| {
        let am = a.get("modified").and_then(|v| v.as_u64()).unwrap_or(0);
        let bm = b.get("modified").and_then(|v| v.as_u64()).unwrap_or(0);
        bm.cmp(&am) // 新的在前
    });
    Ok(items)
}

// ===== 自动更新功能 =====

/// GitHub Releases API 响应结构体（简化版）
#[derive(Debug, serde::Deserialize)]
struct GitHubRelease {
    tag_name: String,
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, serde::Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    /// GitHub API 提供的 SHA-256 digest（格式 "sha256:<base64>"，可能缺失）
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

/// 返回给前端的更新信息
#[derive(Debug, serde::Serialize)]
struct UpdateInfo {
    has_update: bool,
    latest_version: String,
    current_version: String,
    /// 当前程序架构（x64 / x86 / arm64），前端据此解释"为什么没有可用更新包"
    arch: String,
    download_url: String,
    /// 安装包 SHA-256（hex 小写），用于下载后校验；GitHub 未提供 digest 时为 null
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    /// 安装包字节数（GitHub 提供时用于校验；digest 缺失时的兜底）
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

/// 纯 Rust SHA-256（用于更新包校验，避免引入额外依赖）
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{:08x}", v)).collect()
}

/// 将 GitHub digest（"sha256:<base64>"）转换为 hex 小写；解析失败返回 None
fn digest_to_hex(digest: &str) -> Option<String> {
    let b64 = digest.strip_prefix("sha256:").unwrap_or(digest);
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    Some(bytes.iter().map(|b| format!("{:02x}", b)).collect())
}

#[cfg(test)]
mod sha256_tests {
    #[test]
    fn known_vectors() {
        assert_eq!(
            super::sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            super::sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

#[cfg(test)]
mod util_tests {
    #[test]
    fn parse_hex_bytes_works() {
        assert_eq!(super::parse_hex_bytes("FF 01 02"), vec![0xFF, 0x01, 0x02]);
        assert_eq!(super::parse_hex_bytes("ff0102"), vec![0xFF, 0x01, 0x02]);
        assert_eq!(super::parse_hex_bytes("00 41 62"), vec![0x00, 0x41, 0x62]);
        // 奇数长度 → 非法，返回空
        assert_eq!(super::parse_hex_bytes("abc"), Vec::<u8>::new());
        // 非 hex 字符 → 非法
        assert_eq!(super::parse_hex_bytes("zz"), Vec::<u8>::new());
    }

    /// CTS（`0x2A2B`，10 字节）解码：**正常值**要把每个字段都翻对，且不许乱报可疑。
    /// 样本：2026-12-17（周四）15:45:58 + 128/256 秒，AdjustReason=0。
    #[test]
    fn cts_current_time_decodes_a_well_formed_value() {
        let raw = super::parse_hex_bytes("EA 07 0C 11 0F 2D 3A 04 80 00");
        let v = super::ble_cts_decode(&raw).expect("10 字节应能解");
        assert_eq!(v["field"], "currentTime");
        assert_eq!(v["charUuid"], "2a2b");
        assert_eq!(v["year"], 2026);
        assert_eq!(v["month"], 12);
        assert_eq!(v["day"], 17);
        assert_eq!(v["hour"], 15);
        assert_eq!(v["minute"], 45);
        assert_eq!(v["second"], 58);
        assert_eq!(v["dayOfWeek"], 4);
        assert_eq!(v["dayOfWeekName"], "周四");
        assert_eq!(v["fractions256"], 128);
        assert_eq!(v["fractionMillis"], 500, "128/256 秒 = 500ms");
        assert_eq!(v["adjustReason"], 0);
        assert_eq!(v["adjustReasons"].as_array().unwrap().len(), 0);
        assert!(v["utc"].as_str().unwrap().starts_with("2026-12-17T15:45:58.500Z"), "{}", v["utc"]);
        assert!(v["skewSecs"].is_i64(), "总要给出与本机的差值: {}", v);
        // 这份值**本身**没有任何毛病 —— 只允许出现"与本机时间差…"那一条
        //（差值随运行时钟变化，没法断言它的存在与否，所以只排除"字段可疑"那几类提示）
        let suspicious = v["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| {
                let s = n.as_str().unwrap_or("");
                s.contains("星期几") || s.contains("月份") || s.contains("日期")
                    || s.contains("时间 ") || s.contains("RTC") || s.contains("越界")
            })
            .count();
        assert_eq!(suspicious, 0, "字段本身没毛病，不许乱报: {}", v["notes"]);
    }

    /// 可疑值要**进 notes 而不是 panic** —— 这正是这个工具的价值：
    /// "年份像没初始化""星期几对不上""时钟偏了"都是能直接下结论的线索。
    #[test]
    fn cts_current_time_reports_suspicious_values() {
        // 星期几写错（实际是周四，字段说周一）
        let v = super::ble_cts_decode(&super::parse_hex_bytes("EA 07 0C 11 0F 2D 3A 01 00 00")).unwrap();
        let notes = v["notes"].as_array().unwrap();
        assert!(
            notes.iter().any(|n| n.as_str().unwrap_or("").contains("星期几与日期对不上")),
            "星期几不一致要说出来: {}",
            v["notes"]
        );

        // 年份 2000（RTC 没初始化的典型样子）
        let v = super::ble_cts_decode(&super::parse_hex_bytes("D0 07 01 01 00 00 00 06 00 00")).unwrap();
        assert!(
            v["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap_or("").contains("RTC")),
            "2000 年要提示像没初始化: {}",
            v["notes"]
        );

        // 月份越界 → 字段照回，但**不猜一个时间出来**
        let v = super::ble_cts_decode(&super::parse_hex_bytes("EA 07 0D 11 0F 2D 3A 04 00 00")).unwrap();
        assert!(v["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap_or("").contains("月份")));
        assert!(v["utc"].is_null(), "日期不合法时不许给出一个时间: {}", v);
        assert!(v["skewSecs"].is_null());
    }

    /// Adjust Reason 的位域（bit0 手动 / bit1 外部参考 / bit2 时区 / bit3 夏令时）
    #[test]
    fn cts_adjust_reason_bits_are_named() {
        assert_eq!(super::ble_cts_adjust_reasons(0).len(), 0);
        assert_eq!(super::ble_cts_adjust_reasons(0b0000_0001), vec!["手动更新时间"]);
        assert_eq!(super::ble_cts_adjust_reasons(0b0000_0010), vec!["外部参考时间"]);
        assert_eq!(
            super::ble_cts_adjust_reasons(0b0000_0101),
            vec!["手动更新时间", "时区变化"]
        );
        assert_eq!(
            super::ble_cts_adjust_reasons(0b0000_1111),
            vec!["手动更新时间", "外部参考时间", "时区变化", "夏令时变化"]
        );
        // 高 4 位是保留位，不该被当成人话报出来
        assert_eq!(super::ble_cts_adjust_reasons(0b1111_0000).len(), 0, "保留位不该报");
    }

    /// Local Time Information（`0x2A0F`，2 字节）：时区是 **int8 × 15 分钟**，
    /// DST 是 **0/2/4/8/255** —— 依据 GATT Specification Supplement 的
    /// `dst_offset`（值为 15 分钟单位：2=+0.5h、4=+1h、**8=+2h**）与 `time_zone`（-128=未给出）。
    #[test]
    fn cts_local_time_info_decodes_timezone_and_dst() {
        // +08:00（32 × 15 分）+ 半小时夏令时（2 × 15 分 = +30 分）
        let v = super::ble_cts_decode(&super::parse_hex_bytes("20 02")).unwrap();
        assert_eq!(v["field"], "localTimeInfo");
        assert_eq!(v["charUuid"], "2a0f");
        assert_eq!(v["timeZoneQuarterHours"], 32);
        assert_eq!(v["utcOffsetMinutes"], 480);
        assert_eq!(v["utcOffset"], "+08:00");
        assert_eq!(v["dstName"], "半小时夏令时");
        assert_eq!(v["dstOffsetMinutes"], 30);
        assert_eq!(v["notes"].as_array().unwrap().len(), 0, "{}", v["notes"]);

        // 五个合法 DST 取值各钉一个锚点。回归：这一档曾经整体错了一档
        // （2 当成 +1h、4 当成 +2h，还把合法的 8 说成"保留值"）——
        // 时区对、时间对，只有 DST 差半小时，肉眼看不出来。
        let dst_of = |hex: &str| {
            super::ble_cts_decode(&super::parse_hex_bytes(hex)).unwrap()["dstOffsetMinutes"].clone()
        };
        assert_eq!(dst_of("20 00").as_i64(), Some(0), "0 = 标准时间");
        assert_eq!(dst_of("20 02").as_i64(), Some(30), "2 = 半小时夏令时");
        assert_eq!(dst_of("20 04").as_i64(), Some(60), "4 = 夏令时");
        assert_eq!(dst_of("20 08").as_i64(), Some(120), "8 = 双倍夏令时（合法，不是保留值）");
        assert!(dst_of("20 FF").is_null(), "255 = 未给出 DST：不能回 0（0 是「标准时间」这个结论）");

        // 负数时区（-12:00 = -48）+ 未给出的 DST
        let v = super::ble_cts_decode(&super::parse_hex_bytes("D0 FF")).unwrap();
        assert_eq!(v["utcOffset"], "-12:00");
        assert_eq!(v["dstName"], "未知");

        // +14:00（56）是规范上界，合法
        assert_eq!(super::ble_cts_decode(&super::parse_hex_bytes("38 00")).unwrap()["utcOffset"], "+14:00");

        // -128 = 「时区未给出」：不给结论（以前会算出一个确定的 -32:00），原始值要留着
        let v = super::ble_cts_decode(&super::parse_hex_bytes("80 00")).unwrap();
        assert!(v["utcOffset"].is_null(), "{}", v);
        assert!(v["utcOffsetMinutes"].is_null(), "{}", v);
        assert_eq!(v["timeZoneQuarterHours"], -128, "原始值仍要留着: {}", v);
        assert!(v["notes"][0].as_str().unwrap_or("").contains("时区未知"), "{}", v["notes"]);

        // 越界（60 × 15 分 = +15:00）与保留 DST 值都要提示，且同样不给时区结论
        let v = super::ble_cts_decode(&super::parse_hex_bytes("3C 01")).unwrap();
        assert!(v["utcOffset"].is_null(), "{}", v);
        let notes = v["notes"].as_array().unwrap();
        assert!(notes.iter().any(|n| n.as_str().unwrap_or("").contains("超出规范")), "{}", v["notes"]);
        assert!(notes.iter().any(|n| n.as_str().unwrap_or("").contains("保留值")), "{}", v["notes"]);
    }

    /// 偏差要写成人话：RTC 没初始化的设备差的是**几年**，写成"131374 分"等于没给信息。
    /// 单位分档（分/小时/天），**幅度**给人话、方向由调用方加"快/慢"。
    #[test]
    fn cts_skew_text_picks_a_readable_unit() {
        assert_eq!(super::ble_cts_skew_text(90), "1 分 30 秒");
        assert_eq!(super::ble_cts_skew_text(-90), "1 分 30 秒", "幅度不带符号");
        assert_eq!(super::ble_cts_skew_text(3725), "1 小时 2 分");
        assert_eq!(super::ble_cts_skew_text(90000), "1 天 1 小时");
        // 26 年的偏差（RTC 没初始化）也要是可读的
        assert!(super::ble_cts_skew_text(8_2000_0000).contains("天"));
    }

    /// 摘要（**界面日志与 MCP 文本摘要共用这一份**）：正常值给"时间（星期） · 偏差"，
    /// 可疑值追加"注意：…"，而且**不把偏差抄两遍**。
    #[test]
    fn cts_summary_reads_like_a_sentence() {
        let v = super::ble_cts_decode(&super::parse_hex_bytes("EA 07 0C 11 0F 2D 3A 04 80 00")).unwrap();
        let s = super::ble_cts_summary(&v);
        assert!(s.starts_with("2026-12-17T15:45:58.500Z（周四）"), "{}", s);
        assert!(s.contains("设备时钟比本机"), "{}", s);
        assert_eq!(s.matches("设备时钟比本机").count(), 1, "偏差不许抄两遍: {}", s);

        // 可疑值：`注意：…` 要出来（偏差仍然只出现一次）
        let bad = super::ble_cts_decode(&super::parse_hex_bytes("D0 07 01 01 00 00 00 06 00 00")).unwrap();
        let s2 = super::ble_cts_summary(&bad);
        assert!(s2.contains("注意：年份 2000"), "{}", s2);
        assert_eq!(s2.matches("设备时钟比本机").count(), 1, "{}", s2);

        // 2 字节那档：时区 + DST，一行说完
        let tz = super::ble_cts_decode(&super::parse_hex_bytes("20 02")).unwrap();
        assert_eq!(
            super::ble_cts_summary(&tz),
            "时区 +08:00（32 个 1/4 小时） · DST 半小时夏令时"
        );
        // 时区未给出时，摘要也不能编一个（只把原始值说出来）
        let unk = super::ble_cts_decode(&super::parse_hex_bytes("80 FF")).unwrap();
        let s3 = super::ble_cts_summary(&unk);
        assert!(s3.contains("时区 未知（原始值 -128）"), "{}", s3);
        assert!(s3.contains("DST 未知"), "{}", s3);
    }

    /// Reference Time Information（`0x2A14`，4 字节）：时间源 / 精度（**1/8 秒**步长）/
    /// 距上次对时。依据 GATT Specification Supplement 的 `reference_time_information` +
    /// `time_source` + `time_accuracy` 三条定义。
    #[test]
    fn cts_reference_time_info_decodes_source_accuracy_and_age() {
        // ① 正常值：NTP（1）· 精度 8 × 125ms = 1 秒 · 距上次对时 3 天 12 小时
        let v = super::ble_cts_decode(&super::parse_hex_bytes("01 08 03 0C")).unwrap();
        assert_eq!(v["field"], "referenceTimeInfo");
        assert_eq!(v["charUuid"], "2a14");
        assert_eq!(v["timeSource"], 1);
        assert_eq!(v["timeSourceName"], "网络时间协议（NTP）");
        assert_eq!(v["accuracyMillis"], 1000);
        assert_eq!(v["accuracyName"], "±1 秒");
        assert_eq!(v["sinceUpdateHours"], 84);
        assert_eq!(v["sinceUpdateText"], "3 天 12 小时");
        assert_eq!(v["notes"].as_array().unwrap().len(), 0, "{}", v["notes"]);

        // ② 精度的单位是 **1/8 秒**（不是 1/4、也不是整秒）：1 → 125ms、4 → 500ms、253 → 31.625s
        let acc_of = |hex: &str| super::ble_cts_decode(&super::parse_hex_bytes(hex)).unwrap();
        assert_eq!(acc_of("01 01 00 00")["accuracyMillis"], 125);
        assert_eq!(acc_of("01 04 00 00")["accuracyMillis"], 500);
        assert_eq!(acc_of("01 04 00 00")["accuracyName"], "±500 毫秒");
        assert_eq!(acc_of("01 FD 00 00")["accuracyMillis"], 31625);
        // 0 是"完全准"，那是个**很强的结论**；它合法，照说
        assert_eq!(acc_of("01 00 00 00")["accuracyName"], "精确（0）");

        // ③ 254 = 比量程还差、255 = 未知：都不给具体数（null），并在 notes 里说清
        let far = acc_of("01 FE 00 00");
        assert!(far["accuracyMillis"].is_null(), "{}", far);
        assert_eq!(far["accuracyName"], "差于 31.625 秒");
        let unk = acc_of("01 FF 00 00");
        assert!(unk["accuracyMillis"].is_null(), "{}", unk);
        assert_eq!(unk["accuracyName"], "未知");

        // ④ 距上次对时：天/小时 255 都表示"≥255 天"（不给一个假的 255 天 255 小时）
        let old = acc_of("01 08 FF 0C");
        assert_eq!(old["sinceUpdateText"], "≥255 天");
        assert!(old["sinceUpdateHours"].is_null(), "{}", old);
        // 天数没超量程、小时却是 255：自相矛盾 → 指出来，但**不猜**哪个对
        let weird = acc_of("01 08 03 FF");
        assert!(weird["sinceUpdateHours"].is_null(), "{}", weird);
        assert!(
            weird["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap_or("").contains("自相矛盾")),
            "{}",
            weird["notes"]
        );
        // 0 天 0 小时 = 刚刚对过（不是"没有信息"）
        assert_eq!(acc_of("01 08 00 00")["sinceUpdateText"], "刚刚（0 天 0 小时）");

        // ⑤ 时间源：7 = 未同步（诊断价值最高的一条）、8+ = 保留值
        let bad = acc_of("07 08 00 00");
        assert_eq!(bad["timeSourceName"], "未同步");
        assert!(
            bad["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap_or("").contains("未同步")),
            "{}",
            bad["notes"]
        );
        let rsv = acc_of("63 08 00 00");
        assert_eq!(rsv["timeSourceName"], "保留值");
        assert_eq!(rsv["timeSource"], 0x63, "原始值仍要留着: {}", rsv);

        // ⑥ 摘要（界面日志与 MCP 共用那一份）
        assert_eq!(
            super::ble_cts_summary(&acc_of("01 08 03 0C")),
            "参考时间：网络时间协议（NTP） · 精度 ±1 秒 · 距上次对时 3 天 12 小时"
        );
    }

    /// 长度不对要**说清该读多少**，而不是硬解出一堆垃圾
    #[test]
    fn cts_rejects_unexpected_lengths_with_guidance() {
        for bad in [vec![], vec![0u8; 1], vec![0u8; 3], vec![0u8; 4 + 1], vec![0u8; 10 + 1]] {
            let e = super::ble_cts_decode(&bad).unwrap_err();
            assert!(
                e.contains("10 字节") && e.contains("2 字节") && e.contains("4 字节"),
                "{}",
                e
            );
        }
    }

    /// `ble_short_uuid` 是"这个特征是不是 CTS / 是不是某个标准特征"的唯一判据，
    /// 必须与前端 `shortUuid()` 同口径。三种真实写法都要归一：
    /// 后端通知给的是 128 位、手写配置里常见 16 位、有时还带 `0x`。
    #[test]
    fn ble_short_uuid_normalizes_the_three_real_world_spellings() {
        // ① 128 位（服务树/通知里就是这个形态）—— 直接 ends_with("2a2b") 会永远匹配不上
        assert_eq!(super::ble_short_uuid("00002A2B-0000-1000-8000-00805F9B34FB"), "2a2b");
        assert_eq!(super::ble_short_uuid("00002a0f-0000-1000-8000-00805f9b34fb"), "2a0f");
        // ② 16 位短号（大小写都认）
        assert_eq!(super::ble_short_uuid("2A2B"), "2a2b");
        assert_eq!(super::ble_short_uuid("2a0f"), "2a0f");
        // ③ 带 `0x` 前缀 + 前后空白
        assert_eq!(super::ble_short_uuid("  0x2A2B "), "2a2b");
        assert_eq!(super::ble_short_uuid("0X2a0f"), "2a0f");
        // ④ 自定义 128 位 UUID：不能截成后 4 位 —— 截了就会"碰巧"撞上 CTS 的短号，
        //    于是用户自定义特征的时间数据被当成 CTS 解读。
        assert_eq!(super::ble_short_uuid("12345678-1234-5678-1234-567812345678"), "12345678");
        assert_ne!(super::ble_short_uuid("12342a2b-1234-5678-1234-567812345678"), "2a2b");
        // ⑤ 全零 / 空串不许 panic（解析路径在 BLE 回调线程上，panic 会连累整个应用）
        assert_eq!(super::ble_short_uuid("0000"), "0");
        assert_eq!(super::ble_short_uuid(""), "0");
    }

    #[test]
    fn parse_version_handles_prefix_and_prerelease() {
        assert_eq!(super::parse_version("0.2.11"), (0, 2, 11));
        assert_eq!(super::parse_version("v0.2.10"), (0, 2, 10));
        assert_eq!(super::parse_version("0.2.11-beta"), (0, 2, 11));
        assert_eq!(super::parse_version("0.2.11-rc.1"), (0, 2, 11));
        // 预发布版本不高于正式版；is_newer_version(current, latest) 为 true 表示有更新
        assert!(!super::is_newer_version("0.2.11", "0.2.11-beta"));
        assert!(super::is_newer_version("0.2.10", "0.2.11"));
        assert!(!super::is_newer_version("0.2.11", "0.2.10"));
    }

    /// 架构判定：x86_64 必须算 x64，不能被其中的 "x86" 子串骗成 32 位
    #[test]
    fn asset_arch_distinguishes_x64_from_x86() {
        // 真实 Release 资产（v0.6.1）
        assert_eq!(super::asset_arch("Seahi.Serial_0.6.1_x64_en-US.msi"), Some("x64"));
        // 32 位 Inno 安装器没有架构标记 —— 不许当成"通用包"给 x64 用户兜底
        assert_eq!(super::asset_arch("Seahi-Serial-Setup-0.6.1.exe"), None);
        // 其他常见写法
        assert_eq!(super::asset_arch("app_1.0.0_x86_64_en-US.msi"), Some("x64"));
        assert_eq!(super::asset_arch("app-1.0.0-amd64.msi"), Some("x64"));
        assert_eq!(super::asset_arch("app-1.0.0-x64.exe"), Some("x64"));
        assert_eq!(super::asset_arch("app-1.0.0-x86.msi"), Some("x86"));
        assert_eq!(super::asset_arch("app_1.0.0_i686_setup.exe"), Some("x86"));
        assert_eq!(super::asset_arch("app_1.0.0_arm64.msi"), Some("arm64"));
    }

    /// 选包：x64 拿 x64 MSI，绝不碰无标记的 32 位 Inno exe；x86 包出现后也能正确选中
    #[test]
    fn pick_installer_asset_matches_current_arch() {
        let asset = |name: &str| super::GitHubAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.com/{}", name),
            digest: None,
            size: Some(1),
        };

        // 当前 Release 的真实组合
        let assets = vec![
            asset("Seahi-Serial-Setup-0.6.1.exe"),
            asset("Seahi.Serial_0.6.1_x64_en-US.msi"),
        ];
        assert_eq!(
            super::pick_installer_asset(&assets, "x64").map(|a| a.name.as_str()),
            Some("Seahi.Serial_0.6.1_x64_en-US.msi")
        );
        assert!(super::pick_installer_asset(&assets, "x86").is_none());

        // 同架构多个包：优先 Inno Setup exe（与官网下载给的安装器保持一致）
        let assets = vec![
            asset("Seahi-Serial-Setup-0.6.1-x64.exe"),
            asset("Seahi.Serial_0.6.1_x64_en-US.msi"),
        ];
        assert_eq!(
            super::pick_installer_asset(&assets, "x64").map(|a| a.name.as_str()),
            Some("Seahi-Serial-Setup-0.6.1-x64.exe")
        );

        // 将来真出了 32 位应用包：只给 x86 用，x64 不被串过去
        let assets = vec![
            asset("Seahi-Serial-Setup-0.6.1.exe"),
            asset("Seahi.Serial_0.6.1_x86_en-US.msi"),
        ];
        assert_eq!(
            super::pick_installer_asset(&assets, "x86").map(|a| a.name.as_str()),
            Some("Seahi.Serial_0.6.1_x86_en-US.msi")
        );
        assert!(super::pick_installer_asset(&assets, "x64").is_none());

        // 双架构发布后的完整资产组合（CI 产出四个包）：各自选到自己的 Inno 安装包，
        // 且与 MSI 并存时优先 Inno —— 与官网下载入口保持同一种安装器。
        let assets = vec![
            asset("Seahi-Serial-Setup-0.6.1-x64.exe"),
            asset("Seahi.Serial_0.6.1_x64_en-US.msi"),
            asset("Seahi-Serial-Setup-0.6.1-x86.exe"),
            asset("Seahi.Serial_0.6.1_x86_en-US.msi"),
        ];
        assert_eq!(
            super::pick_installer_asset(&assets, "x64").map(|a| a.name.as_str()),
            Some("Seahi-Serial-Setup-0.6.1-x64.exe")
        );
        assert_eq!(
            super::pick_installer_asset(&assets, "x86").map(|a| a.name.as_str()),
            Some("Seahi-Serial-Setup-0.6.1-x86.exe")
        );
    }

    #[test]
    fn strip_windows_com_suffix_works() {
        assert_eq!(super::strip_windows_com_suffix("USB 串行设备 (COM28)"), "USB 串行设备");
        assert_eq!(super::strip_windows_com_suffix("COM3"), "COM3");
        // 含 "(COM" + 数字 后缀会被剥离
        assert_eq!(super::strip_windows_com_suffix("COM xx (COM28)"), "COM xx");
    }

    #[test]
    fn wsl_usb_name_filter_hides_builtin_peripherals() {
        // 2026-10 用户报的两类：指纹与内置摄像头不该出现在 WSL 映射列表里
        assert!(super::wsl_usb_name_is_filtered("Goodix fingerprint"));
        assert!(super::wsl_usb_name_is_filtered("Goodix Fingerprint USB Device"));
        assert!(super::wsl_usb_name_is_filtered("Integrated Camera"));
        assert!(super::wsl_usb_name_is_filtered("Integrated Webcam"));
        assert!(super::wsl_usb_name_is_filtered("USB 摄像头"));
        // 大小写 / 空格不影响判定（usbipd 报出来的写法不固定）
        assert!(super::wsl_usb_name_is_filtered("integratedcamera"));
        assert!(super::wsl_usb_name_is_filtered("  Integrated   Camera  "));
        // 原有几类不能因为这次重写而失效
        assert!(super::wsl_usb_name_is_filtered("通信端口 (COM1)"));
        assert!(super::wsl_usb_name_is_filtered("Bluetooth Adapter"));
        assert!(super::wsl_usb_name_is_filtered("USB 输入设备"));
        assert!(super::wsl_usb_name_is_filtered("Realtek USB Ethernet Adapter"));
        // 2026-10 用户报：这张网卡的设备名里只有 GbE、没有 Ethernet，靠 "gbe" 才命中
        assert!(super::wsl_usb_name_is_filtered("Realtek USB GbE Family Controller"));
        assert!(super::wsl_usb_name_is_filtered("Realtek USB 2.5GbE Family Controller"));
        assert!(super::wsl_usb_name_is_filtered("Realtek USB GbE 系列网卡"));
        // 口径（用户 2026-10 确认）：**网卡一律不进映射列表**，换个型号／换种自称都得拦住。
        // 这一组是"网卡会怎么自称"的取样：速率写法 / 系列写法 / 无线 / 中文 —— 漏一个就是一次返工。
        assert!(super::wsl_usb_name_is_filtered("Realtek USB FE Family Controller")); // 靠 familycontroller
        assert!(super::wsl_usb_name_is_filtered("ASIX AX88179 USB 3.0 to Gigabit Ethernet Adapter"));
        assert!(super::wsl_usb_name_is_filtered("Realtek USB 10/100 LAN Adapter")); // 靠 lan
        assert!(super::wsl_usb_name_is_filtered("Realtek 8812AU Wireless LAN 802.11ac USB NIC"));
        assert!(super::wsl_usb_name_is_filtered("Intel(R) Wi-Fi 6 AX201 160MHz"));
        assert!(super::wsl_usb_name_is_filtered("USB 2.0 10/100M 网卡"));

        // 真要映射的串口设备一个都不许被误伤
        assert!(!super::wsl_usb_name_is_filtered("USB-SERIAL CH340 (COM3)"));
        assert!(!super::wsl_usb_name_is_filtered("Silicon Labs CP210x USB to UART Bridge"));
        assert!(!super::wsl_usb_name_is_filtered("USB 串行设备 (COM28)"));
        assert!(!super::wsl_usb_name_is_filtered("FTDI FT232R USB UART"));
        // ⚠️ 过滤词只认功能、不认厂商：Goodix 也做 BLE，按厂商过滤会连带隐藏真想映射的设备
        assert!(!super::wsl_usb_name_is_filtered("Goodix BLE Dongle"));
        // 同理 Realtek 也做读卡器/蓝牙：读卡器**不能**因为厂商是 Realtek 被隐藏（蓝牙则靠 bluetooth 拦）
        assert!(!super::wsl_usb_name_is_filtered("Realtek USB Card Reader"));
        assert!(super::wsl_usb_name_is_filtered("Realtek Bluetooth Adapter"));
        // ⛔ 别为了兜 Realtek 的百兆网卡去加 `fe` / `nic` 这种两三个字母的词：
        // `nic` 会命中 electronic / technic 这类无关名字（下面这条就是拿它当哨兵）
        assert!(!super::wsl_usb_name_is_filtered("Electronic Scale USB"));
    }

    #[test]
    fn decode_wsl_output_utf16le() {
        // "Ubuntu\n" 的 UTF-16LE 编码
        let mut raw = vec![0xFF, 0xFE];
        for u in "Ubuntu\n".encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(super::decode_wsl_output(&raw), "Ubuntu\n");
    }

    #[test]
    fn decode_wsl_output_ascii() {
        // 没有 BOM，当作 UTF-8 处理
        let raw = b"NAME          STATE";
        assert_eq!(super::decode_wsl_output(raw), "NAME          STATE");
    }

    #[test]
    fn parse_wsl_list_reads_real_output() {
        // 真机输出（WSL 3.0.3）：默认发行版带 `*`，两列/三列都要认
        let text = "  NAME            STATE           VERSION\n\
                    * Ubuntu-24.04    Stopped         2\n\
                    \x20 Ubuntu-20.04    Running         2\n";
        let rows = super::parse_wsl_list_verbose(text).expect("真机输出必须能解析");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Ubuntu-24.04");
        assert!(rows[0].is_default && !rows[0].running);
        assert_eq!(rows[1].name, "Ubuntu-20.04");
        assert!(!rows[1].is_default && rows[1].running);
    }

    #[test]
    fn parse_wsl_list_rejects_error_text() {
        // 2026-10-14 事故原文：升级 WSL 3.0.3 之后 `wsl -l -v` 回的就是这个。
        // 老解析把首行当成了发行版 `错误代码:` → 点「启动」开出了 Windows PowerShell。
        let text = "错误代码: 0 \n\
                    拒绝访问 Wsl/E_ACCESSDENIED\n\
                    请打开 https://github.com/microsoft/WSL/issues 反馈\n";
        let err = super::parse_wsl_list_verbose(text).expect_err("报错文本绝不能解析出发行版");
        assert!(err.contains("错误代码"), "报错原文要带回去显示，实际: {}", err);
        assert!(
            !err.contains("拒绝访问 Wsl/E_ACCESSDENIED\n"),
            "摘要只取头几行、按一行拼：{}", err
        );

        // "没有已安装的分发版"这类说明同样不许变成发行版
        assert!(super::parse_wsl_list_verbose("适用于 Linux 的 Windows 子系统没有已安装的分发版。").is_err());
        // 空输出也要报错，而不是当成"零个发行版"
        assert!(super::parse_wsl_list_verbose("").is_err());
        // 只有表头、没有任何数据行 → 报错（不是"列表为空"）
        assert!(super::parse_wsl_list_verbose("  NAME   STATE   VERSION\n").is_err());
    }

    #[test]
    fn parse_wsl_list_accepts_missing_version_and_localized_state() {
        // 正在安装时 VERSION 可能还空着 —— 靠"STATE 是已知状态词"兜住，别把发行版弄丢
        let rows = super::parse_wsl_list_verbose("  NAME      STATE        VERSION\n* Ubuntu    Installing\n")
            .expect("安装中的发行版也要在列表里");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Ubuntu");
        assert!(rows[0].is_default && !rows[0].running);

        // 中文表头 + 中文状态
        let zh = super::parse_wsl_list_verbose("  名称      状态        版本\n  Ubuntu    运行中      2\n")
            .expect("中文输出也要能解析");
        assert_eq!(zh[0].name, "Ubuntu");
        assert!(zh[0].running);
    }

    #[test]
    fn parse_wsl_list_keeps_names_with_spaces_and_unknown_states() {
        // 名字里带空格的发行版（`wsl --import "My Distro" ...`）：从左边切会切成 "My"（老实现就是这样），
        // 必须从右往左认列，名字整段保留
        let rows = super::parse_wsl_list_verbose("  NAME        STATE     VERSION\n* My Distro   Running   2\n")
            .expect("含空格的发行版名要能解析");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "My Distro");
        assert!(rows[0].is_default && rows[0].running);

        // 有 VERSION 列时，状态词我没登记也认（老版本 / 别的措辞不该让发行版从面板上消失）
        let odd = super::parse_wsl_list_verbose("  Ubuntu-20.04   Wird ausgeführt   2\n")
            .expect("有 VERSION 列就是列表行");
        assert_eq!(odd[0].name, "Ubuntu-20.04", "兜底分支也别把名字切坏");
        assert!(!odd[0].running, "状态词不认识时按「没在跑」处理，但行不能丢");

        // 名字里**恰好含状态词**时，锚点要选右边那个（`Running Test` 是名字、`Stopped` 才是状态）
        let tricky = super::parse_wsl_list_verbose("  Running Test   Stopped   2\n").expect("含状态词的名字");
        assert_eq!(tricky[0].name, "Running Test");

        // WSL 1 的发行版（VERSION=1）同样要认
        let wsl1 = super::parse_wsl_list_verbose("  Ubuntu-18.04   Stopped   1\n").expect("WSL1 发行版");
        assert_eq!(wsl1[0].name, "Ubuntu-18.04");
    }

    #[test]
    fn resolve_launch_target_only_accepts_known_distros() {
        let rows = vec![
            super::WslDistroRow { name: "Ubuntu-24.04".into(), is_default: true, running: false },
            super::WslDistroRow { name: "Ubuntu-20.04".into(), is_default: false, running: true },
        ];
        // 不给名字 → 默认发行版
        assert_eq!(super::resolve_launch_target(&rows, None).unwrap(), "Ubuntu-24.04");
        // 给的名字在列表里（大小写/前后空格不算错）→ 放行
        assert_eq!(super::resolve_launch_target(&rows, Some("Ubuntu-20.04")).unwrap(), "Ubuntu-20.04");
        assert_eq!(super::resolve_launch_target(&rows, Some("  Ubuntu-20.04  ")).unwrap(), "Ubuntu-20.04");
        // 空串当"没给"
        assert_eq!(super::resolve_launch_target(&rows, Some("   ")).unwrap(), "Ubuntu-24.04");
        // ⚠️ 事故名字：**必须拒绝**，而且要把可用列表说出来
        let err = super::resolve_launch_target(&rows, Some("错误代码:")).expect_err("不该放行");
        assert!(err.contains("错误代码:") && err.contains("Ubuntu-20.04"), "{}", err);
        // 列表为空 → 明确报"没有可用的 WSL 发行版"
        assert!(super::resolve_launch_target(&[], None).is_err());
    }

    #[test]
    fn ble_adv_has_type_scans_ad_sections() {
        // Flags(02 01 06) + Complete Local Name(06 09 "SeaHi") + Mesh Beacon(02 2B 00)
        let adv = [
            0x02, 0x01, 0x06,
            0x06, 0x09, b'S', b'e', b'a', b'H', b'i',
            0x02, 0x2B, 0x00,
        ];
        assert!(super::ble_adv_has_type(&adv, 0x01));   // Flags
        assert!(super::ble_adv_has_type(&adv, 0x09));   // Complete Local Name
        assert!(super::ble_adv_has_type(&adv, 0x2B));   // Mesh Beacon
        assert!(!super::ble_adv_has_type(&adv, 0x2A));  // 不含 Mesh Message
        assert!(!super::ble_adv_has_type(&adv, 0xFF));  // 不含厂商数据
        // 空数据不 panic
        assert!(!super::ble_adv_has_type(&[], 0x01));
        // 0x00 为广播结束段，其后不再解析
        assert!(!super::ble_adv_has_type(&[0x00, 0x01, 0x06], 0x01));
        // 段长度越界（数据被截断）不 panic，且不误判
        assert!(!super::ble_adv_has_type(&[0x09, 0x2B], 0x2B));
    }

    #[test]
    fn is_ibeacon_payload_only_matches_ibeacon_structure() {
        // 标准 iBeacon：02 15 + 16B Proximity UUID + 2B Major + 2B Minor + 1B TxPower = 23 字节
        let mut beacon = vec![0x02, 0x15];
        beacon.extend_from_slice(&[0x11; 16]);
        beacon.extend_from_slice(&[0x00, 0x01]);
        beacon.extend_from_slice(&[0x00, 0x02]);
        beacon.push(0xC5);
        assert_eq!(beacon.len(), 23);
        assert!(super::is_ibeacon_payload(&beacon));

        // iPhone/Mac 常见的 Nearby Info(0x10) 不能被当成 iBeacon（实机抓到的真实值）
        assert!(!super::is_ibeacon_payload(&[0x10, 0x85, 0x25, 0x1C, 0x31, 0xFD, 0xE4]));
        // Proximity Pairing(0x07) 同理
        assert!(!super::is_ibeacon_payload(&[0x07, 0x19, 0x01]));
        // 前缀对但长度不足（截断报文）不认
        assert!(!super::is_ibeacon_payload(&[0x02, 0x15, 0x00, 0x01]));
        // 空 / 过短不 panic
        assert!(!super::is_ibeacon_payload(&[]));
        assert!(!super::is_ibeacon_payload(&[0x02]));
    }

    #[test]
    fn busid_whitelist_rejects_shell_metacharacters() {
        // 合法：usbipd 的 busid 形如 1-4（数字-数字）
        assert!(super::is_valid_busid("1-4"));
        assert!(super::is_valid_busid("12-34"));
        // 非法：这条值会进提权 PowerShell 脚本，任何拼接/元字符都必须拒绝
        assert!(!super::is_valid_busid("1-1; Start-Process calc"));
        assert!(!super::is_valid_busid("1-1' ; whoami #"));
        assert!(!super::is_valid_busid("1-1 | Out-Null; calc"));
        assert!(!super::is_valid_busid("$(calc)"));
        assert!(!super::is_valid_busid("1-1 2-2"));      // 多段
        assert!(!super::is_valid_busid("1-"));           // 缺后半
        assert!(!super::is_valid_busid("-1"));           // 缺前半
        assert!(!super::is_valid_busid("1-a"));          // 非数字
        assert!(!super::is_valid_busid(""));             // 空
        assert!(!super::is_valid_busid("1-1-1"));        // 三段
    }

    /// usbipd 5.3 的 list 多出 Persisted 段（GUID + 历史设备名，含历史 COM 号）。
    /// 按 COM 名找 busid 时不能命中这些行 —— 实机 CH343 的 COM14 就撞到了 persisted GUID 行。
    #[test]
    fn usbipd_53_list_keeps_only_connected_rows() {
        let sample = concat!(
            "Connected:\n",
            "BUSID  VID:PID    DEVICE                                                        STATE\n",
            "4-2    ffff:0002  USB 串行设备 (COM9)                                               Shared\n",
            "4-3    1a86:55d3  USB-Enhanced-SERIAL CH343 (COM9)                              Shared\n",
            "\n",
            "Persisted:\n",
            "GUID                                  DEVICE\n",
            "97e0b424-d1c3-4b83-a64a-b973791ba986  USB-Enhanced-SERIAL CH343 (COM14)\n",
        );
        let rows = super::usbipd_connected_lines(sample);
        assert_eq!(rows.len(), 3); // 表头 + 两台 Connected 设备
        assert!(rows.iter().any(|l| l.contains("4-3")));
        assert!(!rows.iter().any(|l| l.contains("97e0b424")));
        // 旧版（无分段标题）保持原样：所有非空行都留下，由调用方按表头/格式过滤
        let old = "1-4    1a86:7523  USB-SERIAL CH340 (COM8)  Shared\n";
        assert_eq!(super::usbipd_connected_lines(old).len(), 1);
    }

    /// usbipd 5.3 把 --distribution 移进 --wsl 的可选参数；旧版命令仍要能用。
    #[test]
    fn usbipd_attach_args_support_53_and_legacy_syntax() {
        let joined = |args: Vec<String>| args.join(" ");
        assert_eq!(
            joined(super::usbipd_attach_args("4-3", Some("Ubuntu-20.04"), true)),
            "attach --wsl --busid 4-3 --distribution Ubuntu-20.04"
        );
        assert_eq!(
            joined(super::usbipd_attach_args("4-3", Some("Ubuntu-20.04"), false)),
            "attach --wsl Ubuntu-20.04 --busid 4-3"
        );
        for legacy in [true, false] {
            assert_eq!(
                joined(super::usbipd_attach_args("4-3", None, legacy)),
                "attach --wsl --busid 4-3"
            );
            assert_eq!(
                joined(super::usbipd_attach_args("4-3", Some("  "), legacy)),
                "attach --wsl --busid 4-3"
            );
        }
    }

    #[test]
    fn bt_addr_to_u64_parses_mac() {
        // 冒号分隔（本应用显示与前端回传的形式）
        assert_eq!(super::bt_addr_to_u64("A4:C1:38:11:14:2B"), Some(0xA4C13811142B));
        // 小写、无分隔符也应接受（大小写与分隔符都不影响）
        assert_eq!(super::bt_addr_to_u64("a4c13811142b"), Some(0xA4C13811142B));
        assert_eq!(super::bt_addr_to_u64("a4:c1:38:11:14:2b"), Some(0xA4C13811142B));
        // 非法输入：位数不对 / 空 / 非十六进制混入导致位数不足
        assert_eq!(super::bt_addr_to_u64("A4:C1:38:11:14"), None);   // 少一段
        assert_eq!(super::bt_addr_to_u64(""), None);
        assert_eq!(super::bt_addr_to_u64("ZZ:ZZ:ZZ:ZZ:ZZ:ZZ"), None);
        // 不能溢出：48 位地址须落在 u64 内且高位在前
        assert!(super::bt_addr_to_u64("FF:FF:FF:FF:FF:FF").unwrap() < u64::MAX);
    }

}

/// 解析版本号字符串，返回 (major, minor, patch) 元组
/// 支持 -beta / -rc 等预发布后缀（只取数字部分）与 v/V 前缀
fn parse_version(ver: &str) -> (u32, u32, u32) {
    let ver = ver.trim_start_matches('v').trim_start_matches('V');
    // 去掉 -beta / -rc / +build 等后缀，只保留数字主体
    let ver = ver.split(['-', '+']).next().unwrap_or(ver);
    let parts: Vec<&str> = ver.split('.').collect();
    let major = parts.get(0).and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}



/// 比较版本号：如果 latest > current，返回 true
fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_version(current) < parse_version(latest)
}

/// 获取当前程序版本号（从 Cargo.toml 的 version 字段编译时注入）
fn get_current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// 返回应用版本号和 commit hash（前6位），用于前端 tooltip 显示
#[derive(Debug, serde::Serialize)]
struct AppInfo {
    version: String,
    commit: String,
}

#[tauri::command]
fn get_app_info() -> AppInfo {
    let commit = option_env!("GIT_COMMIT_HASH")
        .unwrap_or("dev")
        .to_string();
    AppInfo {
        version: get_current_version(),
        commit,
    }
}

/// 当前程序的目标架构（编译期确定，与安装包架构一一对应）。
///
/// 事故背景（v0.6.1）：64 位用户点更新后总是运行 32 位的 Inno 安装包（被装进
/// Program Files (x86)），因为旧逻辑只按 "-setup.exe" 找包，完全没看架构。
fn current_arch() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        "x64"
    }
    #[cfg(target_arch = "x86")]
    {
        "x86"
    }
    #[cfg(target_arch = "aarch64")]
    {
        "arm64"
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64")))]
    {
        "unknown"
    }
}

/// 从安装包文件名推断其目标架构；没有明确标注时返回 None（不当成"通用包"）。
///
/// 注意："x86_64" / "x86-64" 必须判为 x64 —— 它们含有 "x86" 子串，
/// 先判 x86 会把 64 位 MSI 错误地归到 32 位那边。
fn asset_arch(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    // x64：Tauri MSI 的 _x64_、常见的 -x64- / x64. / amd64 / x86_64
    if n.contains("x86_64")
        || n.contains("x86-64")
        || n.contains("amd64")
        || n.contains("_x64")
        || n.contains("-x64")
        || n.contains("x64.")
        || n.starts_with("x64")
    {
        return Some("x64");
    }
    if n.contains("aarch64") || n.contains("arm64") {
        return Some("arm64");
    }
    // x86：纯 32 位标记；x86_64 已在上面先拦掉
    if n.contains("i686")
        || n.contains("ia32")
        || n.contains("win32")
        || n.contains("_x86")
        || n.contains("-x86")
        || n.contains("x86.")
        || n.starts_with("x86")
    {
        return Some("x86");
    }
    None
}

/// 安装包类型优先级：Inno Setup exe > 其他 exe > MSI。
/// 同架构下多个包并存时优先 Inno 安装包（官网下载给的也是它）；MSI 仅作兜底。
fn installer_priority(name: &str) -> u8 {
    let n = name.to_ascii_lowercase();
    if n.contains("-setup") && n.ends_with(".exe") {
        0
    } else if n.ends_with(".exe") {
        1
    } else if n.ends_with(".msi") {
        2
    } else {
        u8::MAX
    }
}

/// 按当前程序架构挑选安装包：只认**明确标注了同架构**的资产。
///
/// 未标注架构的 `Seahi-Serial-Setup-x.y.z.exe`（v0.6.2 及以前，以 32 位安装模式装进
/// Program Files (x86) 的旧 Inno 包）不再作为兜底 —— 那正是 64 位用户被"更新成 x86"
/// 的根因。宁可提示"暂不可用"，也不装错架构。
fn pick_installer_asset<'a>(assets: &'a [GitHubAsset], arch: &str) -> Option<&'a GitHubAsset> {
    let mut candidates: Vec<&'a GitHubAsset> = assets
        .iter()
        .filter(|a| asset_arch(&a.name) == Some(arch))
        .filter(|a| installer_priority(&a.name) != u8::MAX)
        .collect();
    candidates.sort_by_key(|a| installer_priority(&a.name));
    candidates.first().copied()
}

/// 检查 GitHub Releases 是否有新版本
#[tauri::command]
async fn check_update() -> Result<UpdateInfo, String> {
    let current = get_current_version();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;

    let api_url = "https://api.github.com/repos/SeaHi-Mo/Seahi-Serial/releases/latest";

    // 直连 GitHub API
    let resp = match client
        .get(api_url)
        .header("User-Agent", "seahi-serial-updater")
        .send()
        .await
    {
        Ok(r) => r,
        // 网络失败不上报错误（瞬态问题，前端已优雅处理）
        Err(_) => return Err("无法连接 GitHub，请检查网络".to_string()),
    };

    if !resp.status().is_success() {
        let msg = format!("GitHub API 返回错误状态码: {}", resp.status());
        report_error(&msg, "check_update");
        return Err(msg);
    }

    let release: GitHubRelease = resp
        .json()
        .await
        .map_err(|e| {
            report_error(&format!("解析 GitHub 响应失败: {}", e), "check_update");
            format!("解析 GitHub 响应失败: {}", e)
        })?;

    let has_update = is_newer_version(&current, &release.tag_name);
    dbg_log(&format!(
        "check_update: current={} latest={} has_update={}",
        current, release.tag_name, has_update
    ));

    // 按当前程序架构挑安装包：x64 只装 x64 包，x86 只装 x86 包。
    // 旧逻辑无脑优先 "-setup.exe"，64 位用户总拿到无架构标记、以 32 位模式装进
    // Program Files (x86) 的旧 Inno 包。
    let arch = current_arch();
    let (download_url, sha256, size) = if has_update {
        match pick_installer_asset(&release.assets, arch) {
            Some(a) => (
                a.browser_download_url.clone(),
                a.digest.as_deref().and_then(digest_to_hex),
                a.size,
            ),
            None => {
                dbg_log(&format!(
                    "check_update: 发现 {} 但没有 {} 架构的安装包（资产: {:?}）",
                    release.tag_name,
                    arch,
                    release.assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>()
                ));
                (String::new(), None, None)
            }
        }
    } else {
        (String::new(), None, None)
    };

    // 缓存本次检查结果，供 download_update 校验（防前端传入任意 URL / 大小值）
    {
        let cache = UPDATE_INFO_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut c) = cache.lock() {
            *c = Some((download_url.clone(), sha256.clone(), size));
        }
    }

    Ok(UpdateInfo {
        has_update,
        latest_version: release.tag_name,
        current_version: current,
        arch: arch.to_string(),
        download_url,
        sha256,
        size,
    })
}

/// 下载更新安装包到临时目录
/// 提供 sha256（hex 小写）时下载完成后做哈希校验，未提供时用 size 做兜底长度校验；
/// 校验不匹配则删除并报错，杜绝执行被篡改的安装包
#[tauri::command]
async fn download_update(download_url: String, _sha256: Option<String>, _size: Option<u64>) -> Result<String, String> {
    use std::fs;

    // 安全：从后端缓存取值校验，不信任前端传入的 download_url / sha256 / size
    let (cached_url, cached_sha256, cached_size) = {
        let cache = UPDATE_INFO_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        let lock = cache.lock().map_err(|_| "更新信息锁获取失败".to_string())?;
        lock.clone().unwrap_or_default()
    };

    // 校验下载 URL 必须等于最近一次检查更新得到的 URL
    if cached_url.is_empty() || download_url != cached_url {
        return Err("更新信息已过期，请重新检查更新后重试".to_string());
    }
    // 校验：SHA-256 或缓存大小值至少一个存在，杜绝零校验下载任意文件
    if cached_sha256.is_none() && cached_size.is_none() {
        return Err("更新包缺少校验信息，已拒绝下载".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;

    // 直连下载
    let resp = client
        .get(&download_url)
        .header("User-Agent", "seahi-serial-updater")
        .send()
        .await
        .map_err(|e| {
            report_error(&format!("下载更新包失败: {}", e), "download_update");
            format!("下载失败: {}", e)
        })?;

    if !resp.status().is_success() {
        let msg = format!("下载失败，HTTP 状态码: {}", resp.status());
        report_error(&msg, "download_update");
        return Err(msg);
    }

    // 获取文件名并净化：拒绝路径分隔符 / 反斜杠 / ".." / 盘符，防止路径穿越
    let filename = download_url
        .rsplit_once('/')
        .map(|(_, name)| name)
        .unwrap_or("update-setup.exe");
    let filename = if filename.is_empty()
        || filename.contains('\\')
        || filename.contains('/')
        || filename.contains(':')
        || filename.contains("..")
    {
        "update-setup.exe".to_string()
    } else {
        filename.to_string()
    };

    // 保存到临时目录
    let temp_dir = std::env::temp_dir().join("seahi-serial-update");
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建临时目录失败: {}", e))?;
    let file_path = temp_dir.join(&filename);

    let bytes = resp.bytes().await.map_err(|e| format!("读取下载内容失败: {}", e))?;

    // 校验安装包完整性：优先 SHA-256（来自后端缓存），缺失时用缓存的大小值兜底
    if let Some(expected) = &cached_sha256 {
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&file_path);
            let msg = format!("更新包校验失败（SHA-256 不匹配），已中止安装");
            report_error(&msg, "download_update");
            return Err(msg);
        }
        dbg_log(&format!("download_update: SHA-256 校验通过 {}", actual));
    } else if let Some(expected_size) = cached_size {
        if bytes.len() as u64 != expected_size {
            let _ = fs::remove_file(&file_path);
            let msg = format!(
                "更新包校验失败（大小 {} != 预期 {}），已中止安装",
                bytes.len(),
                expected_size
            );
            report_error(&msg, "download_update");
            return Err(msg);
        }
        dbg_log(&format!("download_update: 大小校验通过 {}", bytes.len()));
    }

    fs::write(&file_path, &bytes).map_err(|e| format!("写入安装包失败: {}", e))?;

    Ok(file_path.to_string_lossy().to_string())
}

/// 启动安装包并退出当前程序
/// 直接以独立进程启动安装包（.msi 走 msiexec），不再经过 cmd start，避免 cmd 元字符注入
#[tauri::command]
fn install_update(app: tauri::AppHandle, file_path: String) -> Result<(), String> {
    // 安全：只允许启动位于 %TEMP%\seahi-serial-update\ 下的 .exe / .msi 安装包，防止任意路径执行
    let temp_dir = std::env::temp_dir()
        .join("seahi-serial-update")
        .canonicalize()
        .map_err(|e| format!("解析临时目录失败: {}", e))?;
    let canonical = std::path::Path::new(&file_path)
        .canonicalize()
        .map_err(|e| format!("安装包路径无效: {}", e))?;
    if !canonical.starts_with(&temp_dir) {
        return Err("安装包路径不在受控目录内，已拒绝执行".to_string());
    }
    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if ext != "exe" && ext != "msi" {
        return Err("安装包扩展名不合法，已拒绝执行".to_string());
    }
    let installable = canonical.to_string_lossy().to_string();

    #[cfg(windows)]
    {
        // Windows: 启动安装包，不等待其完成
        let lower = installable.to_lowercase();
        if lower.ends_with(".msi") {
            hidden_command("msiexec")
                .args(["/i", &installable, "/passive", "/norestart"])
                .spawn()
                .map_err(|e| format!("启动安装程序失败: {}", e))?;
        } else {
            std::process::Command::new(&installable)
                .spawn()
                .map_err(|e| format!("启动安装程序失败: {}", e))?;
        }
    }

    #[cfg(not(windows))]
    {
        std::process::Command::new(&installable)
            .spawn()
            .map_err(|e| format!("启动安装程序失败: {}", e))?;
    }

    // 通知前端保存配置（beforeunload 可能被 process::exit 跳过）
    let _ = app.emit("save-before-exit", ());
    std::thread::sleep(std::time::Duration::from_millis(600));
    std::process::exit(0);
}

/// 获取窗口大小
#[tauri::command]
fn get_window_size(window: tauri::Window) -> Result<(u32, u32), String> {
    let size = window.inner_size().map_err(|e| format!("获取窗口大小失败: {}", e))?;
    Ok((size.width, size.height))
}

/// 设置窗口大小
#[tauri::command]
fn set_window_size(window: tauri::Window, width: u32, height: u32) -> Result<(), String> {
    let w = width.max(838);
    let h = height.max(650);
    window.set_size(tauri::Size::Physical(tauri::PhysicalSize { width: w, height: h }))
        .map_err(|e| format!("设置窗口大小失败: {}", e))
}

/// 前端页面就绪后调用：把启动时隐藏的主窗口在“最终几何位置”一次性显示出来。
/// 这样窗口第一次出现就落在上次退出时的位置，避免“先居中/先显示默认尺寸、再移动”的二次跳变。
#[tauri::command]
fn reveal_main_window(app: tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        if !win.is_visible().unwrap_or(true) {
            let _ = win.show();
        }
        let _ = win.set_focus();
    }
}

/// 用系统默认浏览器打开 URL
/// 安全：不再使用 `cmd /C start`（存在命令注入风险），改用 rundll32 url.dll,FileProtocolHandler，
/// 并校验 URL 必须为 http/https 协议、不含空白与命令元字符。
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let is_allowed = trimmed.starts_with("http://") || trimmed.starts_with("https://");
    let has_bad_chars = trimmed.chars().any(|c| {
        c.is_whitespace()
            || c == '"'
            || c == '\''
            || c == '&'
            || c == '|'
            || c == '^'
            || c == ';'
            || c == '\r'
            || c == '\n'
    });
    if !is_allowed || has_bad_chars {
        return Err(format!("非法 URL: {}", url));
    }

    let mut cmd = std::process::Command::new("rundll32.exe");
    cmd.args(["url.dll,FileProtocolHandler", trimmed]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map_err(|e| format!("打开 URL 失败: {}", e))?;
    Ok(())
}

/// 测试错误上报功能（仅用于开发测试）
#[cfg(debug_assertions)]
#[tauri::command]
fn test_error_report() -> Result<String, String> {
    let test_error = "Test error from Tauri application";
    let test_context = "test_error_report_function";
    
    report_error(test_error, test_context);
    
    Ok(format!("已上报测试错误: {}", test_error))
}

/// 接收前端 JS 错误并上报
#[tauri::command]
fn report_js_error(error: String, context: String) {
    report_error(&error, &context);
}

/// PTY 会话：通过伪终端让 adb shell 交互式运行（ls 多列 + ANSI 彩色 + 标准提示符）
struct AdbPtySession {
    /// 这个会话连的是哪台设备。存在的意义：MCP 的 `adb_shell_read` 读的是**所有会话共用**的
    /// `adb:rx` 日志通道，要如实告诉调用方"这段输出来自哪台设备"，就得记住它
    /// （后端自己的事实，不是把界面状态镜像一份）。
    serial: String,
    child: std::sync::Arc<std::sync::Mutex<Box<dyn portable_pty::Child + Send + Sync>>>,
    /// 写入端：portable-pty 的 master 通过 take_writer() 得到可写句柄
    writer: std::sync::Mutex<Box<dyn std::io::Write + Send>>,
    /// 常驻读取线程推送的原始输出块
    output: crossbeam_channel::Receiver<Vec<u8>>,
    /// 因通道积压而丢掉的**块数**（读线程累加，`adb_shell_read` 取增量回传前端）
    dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    dead: std::sync::atomic::AtomicBool,
    /// 保活：保存 PTY master/slave，避免 pair drop 导致 shell 退出
    _master: std::sync::Mutex<Option<Box<dyn portable_pty::MasterPty + Send>>>,
    _slave: std::sync::Mutex<Option<Box<dyn portable_pty::SlavePty + Send>>>,
}

/// 全局状态：ADB PTY 会话（key = session_id）
struct AdbPtyState {
    sessions: std::sync::Arc<Mutex<HashMap<String, std::sync::Arc<AdbPtySession>>>>,
}

/// 当前 ADB PTY 会话连接的是哪台设备（给 MCP 的 `adb_shell_read` 用）。
///
/// 单会话模型下最多一个；0 个、或切换设备那一瞬有多个时返回 `None` ——
/// 与其猜一台，不如如实说"不确定"（输出与设备对不上比没有设备名更糟）。
pub(crate) fn adb_active_serial(state: &AdbPtyState) -> Option<String> {
    let s = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
    if s.len() == 1 {
        s.values().next().map(|x| x.serial.clone())
    } else {
        None
    }
}

/// 查找 adb，打开一个交互式 shell 会话
#[tauri::command]
async fn adb_open_shell(
    state: tauri::State<'_, AdbPtyState>,
    serial: String,
) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "未找到 adb 可执行文件".to_string())?;
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        println!("[ADB-PTY] open_shell entered, serial={}", serial);
        let pty_system = portable_pty::native_pty_system();
        let mut cmd = portable_pty::CommandBuilder::new(&adb);
        cmd.arg("-s");
        cmd.arg(&serial);
        cmd.arg("shell");
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.cwd("C:\\");
        let pty_size = portable_pty::PtySize { rows: 40, cols: 120, pixel_width: 0, pixel_height: 0 };
        println!("[ADB-PTY] openpty size rows={} cols={}", pty_size.rows, pty_size.cols);
        let pair = pty_system
            .openpty(pty_size)
            .map_err(|e| format!("openpty 失败: {}", e))?;
        let child = pair.slave.spawn_command(cmd).map_err(|e| format!("spawn adb shell 失败: {}", e))?;
        println!("[ADB-PTY] shell spawned, waiting for ready...");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        // 读线程：读 PTY 输出并推送到 channel
        let mut reader = pair.master.try_clone_reader().map_err(|e| format!("克隆reader失败: {}", e))?;
        let (tx, rx) = crossbeam_channel::unbounded::<Vec<u8>>();
        // 丢弃计数放在**会话上**（而不是读取线程的局部变量）：前端每次 read 都要能拿到增量，
        // 否则"设备就输出了这么多"是假象（release 构建没有控制台，eprintln 谁也看不见）。
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dropped_thread = dropped.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            /// 通道积压上限：ADB 侧若刷得很快（logcat/top）而前端没及时取走，
            /// 无上限通道会让内存线性增长。超限丢弃本块并计数（计数由 adb_shell_read 回传前端）。
            const ADB_PTY_QUEUE_MAX: usize = 512;
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => { println!("[ADB-PTY] reader EOF"); let _ = tx.send(Vec::new()); break; }
                    Ok(n) => {
                        if tx.len() >= ADB_PTY_QUEUE_MAX {
                            dropped_thread.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        // 生产端旁路：这个 crossbeam 通道是"前端轮询取走的单消费者队列"，
                        // 所以 MCP 的 `adb_shell_read` 只能读**在产生处复制的这一份**，
                        // 绝不能去 drain 队列（那会把界面终端要显示的输出抢走，AGENTS #6）。
                        // push 拿不到锁就丢一条并计数，绝不阻塞这条读线程（AGENTS #6/#10）；
                        // MCP 没启用时它只是一次原子读，零成本。
                        crate::mcp::loghub::hub().push(
                            "adb:rx",
                            crate::mcp::loghub::LEVEL_INFO,
                            crate::mcp::loghub::DIR_RX,
                            &String::from_utf8_lossy(&buf[..n]),
                            n as u32,
                        );
                        if tx.send(buf[..n].to_vec()).is_err() { break; }
                    }
                    Err(e) => { println!("[ADB-PTY] reader err {}", e); break; }
                }
            }
        });
        let session_id = format!("adb-pty-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        // 用 take_writer() 拿写入句柄
        let writer = pair.master.take_writer().map_err(|e| format!("take_writer 失败: {}", e))?;
        let session = std::sync::Arc::new(AdbPtySession {
            serial,
            child: std::sync::Arc::new(std::sync::Mutex::new(child)),
            writer: std::sync::Mutex::new(writer),
            output: rx,
            dropped: dropped.clone(),
            dead: std::sync::atomic::AtomicBool::new(false),
            _master: std::sync::Mutex::new(Some(pair.master)),
            _slave: std::sync::Mutex::new(Some(pair.slave)),
        });
        { let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner()); s.insert(session_id.clone(), session); }

        Ok(session_id)
    }).await.map_err(|e| format!("任务错误: {}", e))?
}

/// 向会话写入命令/字符
#[tauri::command]
async fn adb_shell_write(
    state: tauri::State<'_, AdbPtyState>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = { let s = sessions.lock().unwrap_or_else(|e| e.into_inner()); s.get(&session_id).cloned() };
        let session = session.ok_or_else(|| "会话不存在".to_string())?;
        if session.dead.load(std::sync::atomic::Ordering::Relaxed) { return Err("会话已关闭".into()); }
        let mut w = session.writer.lock().map_err(|e| format!("锁失败: {}", e))?;
        use std::io::Write;
        w.write_all(data.as_bytes()).map_err(|e| format!("写入失败: {}", e))?;
        let _ = w.flush();
        Ok(())
    }).await.map_err(|e| format!("任务错误: {}", e))?
}

/// 读取会话输出（非阻塞：立即返回当前累积的数据）。
///
/// 回 `{ bytes, dropped }`：`dropped` 是"自上次 read 以来因积压被丢掉的**块数**"（取增量并清零）。
/// 形状与串口的 `ReadDataResult`、BLE 通知的 `{items, dropped}` 一致 —— 丢弃必须能传到界面上，
/// 否则用户会以为"设备就输出了这么多"（2026-09 审计发现：ADB 这一路原来只在 stderr 上打日志，
/// 而 release 构建没有控制台）。
#[tauri::command]
async fn adb_shell_read(
    state: tauri::State<'_, AdbPtyState>,
    session_id: String,
) -> Result<serde_json::Value, String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = { let s = sessions.lock().unwrap_or_else(|e| e.into_inner()); s.get(&session_id).cloned() };
        let session = session.ok_or_else(|| "会话不存在".to_string())?;
        let mut buf: Vec<u8> = Vec::new();
        while let Ok(chunk) = session.output.try_recv() {
            buf.extend_from_slice(&chunk);
        }
        let dropped = session.dropped.swap(0, std::sync::atomic::Ordering::Relaxed);
        Ok(serde_json::json!({ "bytes": buf, "dropped": dropped }))
    }).await.map_err(|e| format!("任务错误: {}", e))?
}

/// 关闭会话
#[tauri::command]
async fn adb_shell_close(
    state: tauri::State<'_, AdbPtyState>,
    session_id: String,
) -> Result<(), String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = { let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner()); s.remove(&session_id) };
        if let Some(session) = session {
            session.dead.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut child) = session.child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        Ok(())
    }).await.map_err(|e| format!("任务错误: {}", e))?
}

/// 通知 PTY 改变尺寸，使后端 shell 布局与前端 xterm 实际大小一致。
/// 根因修复：后端此前固定 40 行 x 120 列，前端容器尺寸不同且从未同步，
/// 导致 busybox 按 40x120 计算的光标寻址/多列布局在前端渲染错位。
#[tauri::command]
async fn adb_shell_resize(
    state: tauri::State<'_, AdbPtyState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let sessions = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let session = { let s = sessions.lock().unwrap_or_else(|e| e.into_inner()); s.get(&session_id).cloned() };
        let session = session.ok_or_else(|| "会话不存在".to_string())?;
        if cols == 0 || rows == 0 {
            return Err("尺寸必须大于 0".to_string());
        }
        // portable-pty 的 MasterPty::resize(&self) 接受 PtySize
        let mut master = session._master.lock().map_err(|e| format!("锁失败: {}", e))?;
        if let Some(m) = master.as_mut() {
            m.resize(portable_pty::PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
                .map_err(|e| format!("resize 失败: {}", e))?;
            println!("[ADB-PTY] resized -> {}x{}", cols, rows);
        }
        Ok(())
    }).await.map_err(|e| format!("任务错误: {}", e))?
}


/// ===== ADB 调试命令 =====

/// 查找 adb 可执行文件路径。
/// 优先项目内 platform-tools\adb.exe（安装包分发到 {app}\platform-tools），
/// 其次检查系统 PATH 中是否存在 adb.exe；都找不到返回 None。
fn find_adb() -> Option<String> {
    // 1) 应用安装目录下的 platform-tools\adb.exe
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("platform-tools").join("adb.exe");
            if candidate.exists() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    // 2) 从可执行文件目录向上回溯到项目根，逐级检查 platform-tools\adb.exe（dev 场景兜底）
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|d| d.to_path_buf());
        while let Some(cur) = dir {
            let cand = cur.join("platform-tools").join("adb.exe");
            if cand.exists() {
                return Some(cand.to_string_lossy().to_string());
            }
            dir = cur.parent().map(|d| d.to_path_buf());
        }
    }
    // 3) 遍历 PATH 找 adb.exe，存在才返回
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join("adb.exe");
            if cand.exists() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    // 4) 都找不到，返回 None
    None
}

/// 检查 adb 工具状态（是否存在、版本）
#[tauri::command]
async fn adb_tool_status() -> Result<serde_json::Value, String> {
    let adb = find_adb().ok_or_else(|| "未找到 adb 可执行文件".to_string())?;
    let mut cmd = hidden_command(&adb);
    cmd.args(["version"]);
    let output = run_output_timeout(&mut cmd, 5000);
    let (found, version) = match output {
        Some(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let first = text.lines().next().unwrap_or("").trim().to_string();
            (true, first)
        }
        _ => (false, String::new()),
    };
    Ok(serde_json::json!({ "found": found, "version": version, "path": adb }))
}

/// 获取 adb 设备列表（adb devices -l），返回序列号 + 状态 + 型号
#[tauri::command]
async fn adb_devices() -> Result<Vec<serde_json::Value>, String> {
    let adb = find_adb().ok_or_else(|| "未找到 adb 可执行文件".to_string())?;
    let mut cmd = hidden_command(&adb);
    cmd.args(["devices", "-l"]);
    let output = run_output_timeout(&mut cmd, 5000);
    let out = match output {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        Some(o) => String::from_utf8_lossy(&o.stderr).to_string(),
        None => return Err("adb devices 执行超时".to_string()),
    };
    let mut devices: Vec<serde_json::Value> = Vec::new();
    for line in out.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() { continue; }
        // 解析 "serial state product:... model:... device:..."
        let mut tokens = line.split_whitespace();
        let serial = tokens.next().unwrap_or("").to_string();
        let state = tokens.next().unwrap_or("").to_string();
        if serial.is_empty() || state.is_empty() { continue; }
        let mut model = String::new();
        let mut product = String::new();
        for t in tokens {
            if let Some(v) = t.strip_prefix("model:") { model = v.to_string(); }
            else if let Some(v) = t.strip_prefix("product:") { product = v.to_string(); }
        }
        devices.push(serde_json::json!({
            "serial": serial,
            "state": state,
            "model": model,
            "product": product,
        }));
    }
    Ok(devices)
}

/// 对指定设备执行 adb shell 命令，返回输出
#[tauri::command]
async fn adb_shell(serial: String, cmd: String) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "未找到 adb 可执行文件".to_string())?;
    let mut cmd_line = hidden_command(&adb);
    cmd_line
        .arg("-s")
        .arg(&serial)
        .arg("shell")
        .arg(&cmd);
    let output = run_output_timeout(&mut cmd_line, 10000);
    match output {
        Some(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Some(o) => Err(String::from_utf8_lossy(&o.stderr).to_string()),
        None => Err("adb shell 执行超时".to_string()),
    }
}

/// 对指定设备执行 adb 命令（非 shell，用于 push/pull/logcat 等），返回输出
#[tauri::command]
async fn adb_exec(serial: Option<String>, cmd: String, args: Vec<String>) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "未找到 adb 可执行文件".to_string())?;
    let mut cmd_line = hidden_command(&adb);
    if let Some(s) = serial {
        if !s.is_empty() { cmd_line.arg("-s").arg(&s); }
    }
    cmd_line.arg(&cmd);
    for a in &args { cmd_line.arg(a); }
    let output = run_output_timeout(&mut cmd_line, 15000);
    match output {
        Some(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Some(o) => Err(String::from_utf8_lossy(&o.stderr).to_string()),
        None => Err("adb 命令执行超时".to_string()),
    }
}


/// DWM 标题栏颜色是否支持（缓存，避免在不支持的系统上反复失败）
static DWM_CAPTION_COLOR_SUPPORTED: std::sync::atomic::AtomicI8 = std::sync::atomic::AtomicI8::new(0); // 0=未知, 1=支持, -1=不支持

/// 设置标题栏颜色 (R, G, B)
#[tauri::command]
fn set_title_bar_color(window: tauri::Window, r: u8, g: u8, b: u8) -> Result<(), String> {
    dbg_log(&format!("set_title_bar_color: r={} g={} b={}", r, g, b));
    #[cfg(windows)]
    {
        // 已知不支持，直接跳过
        if DWM_CAPTION_COLOR_SUPPORTED.load(std::sync::atomic::Ordering::Relaxed) == -1 {
            return Ok(());
        }

        use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};

        unsafe {
            let hwnd = window.hwnd().map_err(|e| format!("获取窗口句柄失败: {}", e))?;
            let hwnd_ptr: *mut std::ffi::c_void = std::mem::transmute(hwnd.0);

            // 关闭沉浸式暗色模式
            let dark_mode: u32 = 0;
            DwmSetWindowAttribute(
                hwnd_ptr,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark_mode as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            // 设置标题栏颜色 (COLORREF: 0x00BBGGRR)
            let color: u32 = (b as u32) << 16 | (g as u32) << 8 | (r as u32);
            let hr = DwmSetWindowAttribute(
                hwnd_ptr,
                DWMWA_CAPTION_COLOR as u32,
                &color as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
            dbg_log(&format!("DWMWA_CAPTION_COLOR hr={} color=0x{:06X}", hr, color));
            if hr != 0 {
                // 标记为不支持，后续调用直接跳过
                DWM_CAPTION_COLOR_SUPPORTED.store(-1, std::sync::atomic::Ordering::Relaxed);
                dbg_log("DWMWA_CAPTION_COLOR 不支持，已禁用后续调用");
                return Ok(());
            } else {
                DWM_CAPTION_COLOR_SUPPORTED.store(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    Ok(())
}

/// 后台线程停止标志
static DEVICE_WATCHER_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WSL_WATCHER_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 遍历广播 AD 结构（[len][type][payload...]）判断是否含指定 AD type
/// 置于 crate 根（不在 main 内部）以便单元测试直接覆盖
fn ble_adv_has_type(raw: &[u8], ad_type: u8) -> bool {
    let mut i = 0usize;
    while i < raw.len() {
        let len = raw[i] as usize;
        if len == 0 { break; }                    // 0x00：广播结束段
        if i + 1 + len > raw.len() { break; }     // 长度越界：数据不完整，停止解析
        if raw[i + 1] == ad_type { return true; }
        i += 1 + len;
    }
    false
}

/// iBeacon payload 判定：Apple 厂商数据（Company ID 之后的字节）为固定前缀
/// `02 15` + 16B Proximity UUID + 2B Major + 2B Minor + 1B TxPower，共 23 字节。
/// 置于 crate 根（不在 main 内部）以便单元测试直接覆盖
fn is_ibeacon_payload(d: &[u8]) -> bool {
    d.len() >= 23 && d[0] == 0x02 && d[1] == 0x15
}

/// 蓝牙地址字符串 → WinRT 配对接口需要的 u64（高位在前）：
/// "A4:C1:38:11:14:2B" → 0xA4C13811142B
/// 置于 crate 根（不在 main 内部）以便单元测试直接覆盖
fn bt_addr_to_u64(s: &str) -> Option<u64> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 { return None; }
    u64::from_str_radix(&hex, 16).ok()
}

fn ble_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ")
}

/// 把（可能是 128 位、16 位或带 `0x` 的）UUID 归一成 **SIG 短号**（小写），
/// 口径与前端 `shortUuid()` 一致：`00002a2b-0000-1000-8000-00805f9b34fb` → `2a2b`，
/// `2A2B` → `2a2b`，`0x2a2b` → `2a2b`。
///
/// 为什么需要它：判断"这个特征是不是 CTS 的 `2A2B`"时，来自后端通知的 UUID 是 **128 位**形式，
/// 直接用 `ends_with("2a2b")` 会永远匹配不上（那一串是以 `…-0000-1000-8000-00805f9b34fb` 结尾的）。
/// 自定义 128 位 UUID（如 `12345678-…`）会返回 8 位，调用方按 4 位短号比对自然匹配不上。
pub(crate) fn ble_short_uuid(u: &str) -> String {
    let s = u
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase();
    let first = s.split('-').next().unwrap_or("");
    let t = first.trim_start_matches('0');
    if t.is_empty() {
        "0".to_string()
    } else if t.len() <= 4 {
        // 补足 4 位，让 `0x2a2b` / `2A2B` 这类写法归一（SIG 短号就是 4 位）
        format!("{:0>4}", t)
    } else {
        t.to_string()
    }
}

/// Adjust Reason（`0x2A2B` 第 10 字节）的位域 → 人话。
///
/// 位序按 Bluetooth SIG Current Time Service（`0x1805`）规范：
/// bit0 手动更新 / bit1 外部参考 / bit2 时区变化 / bit3 夏令时变化（4~7 保留）。
fn ble_cts_adjust_reasons(bits: u8) -> Vec<&'static str> {
    let mut v = Vec::new();
    if bits & 0x01 != 0 { v.push("手动更新时间"); }
    if bits & 0x02 != 0 { v.push("外部参考时间"); }
    if bits & 0x04 != 0 { v.push("时区变化"); }
    if bits & 0x08 != 0 { v.push("夏令时变化"); }
    v
}

/// 星期几（规范 1=周一 … 7=周日）→ 中文；越界给空串
fn ble_cts_dow_name(dow: u8) -> &'static str {
    match dow {
        1 => "周一", 2 => "周二", 3 => "周三", 4 => "周四",
        5 => "周五", 6 => "周六", 7 => "周日", _ => "",
    }
}

/// 秒差 → 人话。**别写成"131374 分"**：RTC 没初始化的设备差的是几年，
/// 那种数字写成分钟等于没给信息（分/小时/天各取一档）。
fn ble_cts_skew_text(secs: i64) -> String {
    let a = secs.abs();
    if a >= 86400 {
        format!("{} 天 {} 小时", a / 86400, (a % 86400) / 3600)
    } else if a >= 3600 {
        format!("{} 小时 {} 分", a / 3600, (a % 3600) / 60)
    } else {
        format!("{} 分 {} 秒", a / 60, a % 60)
    }
}

/// CTS 解码结果的**一句话摘要**（没有长度上限，由调用方截）。
///
/// ⚠️ 放在 crate 根是**故意的**：它有两个消费者 —— 界面日志（`ble_cts_decode_value` 命令）
/// 与 MCP 的文本摘要（`summarize_cts_time`）。放在任一侧都会让另一侧拿不到、只能抄一份，
/// 而"同一份值两种说法"是迟早会漂移的那种 bug（AGENTS #11 的跨边界教训）。
pub(crate) fn ble_cts_summary(v: &serde_json::Value) -> String {
    let mut out = match v.get("field").and_then(|f| f.as_str()).unwrap_or("") {
        "currentTime" => {
            let utc = v["utc"].as_str().unwrap_or("(时间字段不合法)");
            let dow = v["dayOfWeekName"].as_str().unwrap_or("");
            let mut s = if dow.is_empty() {
                format!("{}（星期未知）", utc)
            } else {
                format!("{}（{}）", utc, dow)
            };
            if let Some(sk) = v["skewSecs"].as_i64() {
                s.push_str(&format!(
                    " · 设备时钟比本机{} {}",
                    if sk >= 0 { "快" } else { "慢" },
                    ble_cts_skew_text(sk)
                ));
            }
            s
        }
        "localTimeInfo" => {
            // 时区未给出（-128）或保留值时 `utcOffset` 是 null —— 摘要里也不能编一个，
            // 只把原始值说出来（原始值比"看着确定的错时区"有用）。
            let q = v["timeZoneQuarterHours"].as_i64().unwrap_or(0);
            let tz = match v["utcOffset"].as_str() {
                Some(s) => format!("{}（{} 个 1/4 小时）", s, q),
                None => format!("未知（原始值 {}）", q),
            };
            format!("时区 {} · DST {}", tz, v["dstName"].as_str().unwrap_or("?"))
        }
        "referenceTimeInfo" => format!(
            "参考时间：{} · 精度 {} · 距上次对时 {}",
            v["timeSourceName"].as_str().unwrap_or("?"),
            v["accuracyName"].as_str().unwrap_or("?"),
            v["sinceUpdateText"].as_str().unwrap_or("?")
        ),
        _ => String::new(),
    };
    if let Some(reasons) = v["adjustReasons"].as_array().filter(|a| !a.is_empty()) {
        let list: Vec<&str> = reasons.iter().filter_map(|x| x.as_str()).collect();
        out.push_str(&format!(" · 设备自报：{}", list.join("、")));
    }
    if let Some(notes) = v["notes"].as_array().filter(|a| !a.is_empty()) {
        // 前缀已经报了偏差，别把同一条又抄一遍
        let list: Vec<&str> = notes
            .iter()
            .filter_map(|x| x.as_str())
            .filter(|s| !s.starts_with("设备时钟比本机"))
            .collect();
        if !list.is_empty() {
            out.push_str(&format!(" · 注意：{}", list.join("；")));
        }
    }
    out
}

/// 把 CTS 的值翻成人话 —— 给**界面日志**用（MCP 侧是 `ble_cts_time` 工具）。
///
/// 与 MCP 的 `ble_cts_time` **共用** `ble_cts_decode` + `ble_cts_summary`：
/// 解码只有一份实现，所以"界面上看到的"和"AI 拿到的"不可能不一致。
/// 前端只在读到 `2A2B`（Current Time）/ `2A0F`（Local Time Information）/
/// `2A14`（Reference Time Information）时调它。
///
/// 返回 `{summary, decoded}`：`summary` 是给日志的那一行，`decoded` 是完整字段
/// （前端现在只用 summary，留着是为了将来要做悬浮详情时不必再改 Rust）。
#[tauri::command]
fn ble_cts_decode_value(data: Vec<u8>) -> Result<serde_json::Value, String> {
    let decoded = ble_cts_decode(&data)?;
    let summary = ble_cts_summary(&decoded);
    Ok(serde_json::json!({ "summary": summary, "decoded": decoded }))
}

/// BLE **CTS（Current Time Service, 0x1805）**的值解码 —— 纯函数，便于单测。
///
/// 为什么需要它：`ble_read{char:"0x2a2b"}` 读回来的是**10 字节原始值**，调用方得自己按规范解
/// （年 = uint16 **小端**、星期是 1..7、Fractions256 是 1/256 秒、Adjust Reason 是位域）——
/// 模型在这上面很容易出错，而错一个字段结论就全歪（"设备时间是 2000 年"这种真实 bug
/// 恰恰靠这几个字段看出来）。所以把"读"和"解"分开：读仍走面板那条路
/// （`ble_read` → 结果进 `ble_get_output`），解由 `ble_cts_time` 做。
///
/// 认三种长度（**按长度区分字段**，并把它写在返回的 `field` 里，不做静默猜测）：
/// - **10 字节** = Current Time（`0x2A2B`）：年(u16 LE) 月 日 时 分 秒 星期 Fractions256 AdjustReason；
/// - **2 字节** = Local Time Information（`0x2A0F`）：时区(int8, 1/4 小时) DST 偏移(u8)；
/// - **4 字节** = Reference Time Information（`0x2A14`）：时间源(u8) 精度(u8, 1/8 秒)
///   距上次对时-天(u8) 距上次对时-小时(u8)。
///
/// ⚠️ 字段顺序与位定义**以 SIG 规范为准**（实现时对着规范核过；本函数把每个字段的范围都检查了，
/// 越界**不 panic**、而是进 `notes` —— 那些"越界/年份像没初始化/星期几对不上"正是要报给调用方的结论）。
/// 三条"没给出"的纪律（2026-09 定的）：**`0` 也是结论，不能拿它冒充"不知道"** ——
/// 未知/超量程/保留值一律回 `null`，原始字节仍留在各自的原始字段里。
fn ble_cts_decode(data: &[u8]) -> Result<serde_json::Value, String> {
    match data.len() {
        10 => {
            let year = u16::from_le_bytes([data[0], data[1]]) as i32;
            let month = data[2] as u32;
            let day = data[3] as u32;
            let hour = data[4] as u32;
            let minute = data[5] as u32;
            let second = data[6] as u32;
            let dow = data[7];
            let frac = data[8];
            let reason = data[9];

            let mut notes: Vec<String> = Vec::new();
            let month_ok = (1..=12).contains(&month);
            let day_ok = (1..=31).contains(&day);
            let time_ok = hour < 24 && minute < 60 && second < 60;
            // `<= 2000`：**2000-01-01 正是"RTC 没初始化"的经典签名** —— 写成 `< 2000` 会正好漏掉它
            if year <= 2000 {
                notes.push(format!("年份 {year} 不像真实时间（RTC 很可能没初始化）"));
            }
            if !month_ok { notes.push(format!("月份 {month} 越界（1~12）")); }
            if !day_ok { notes.push(format!("日期 {day} 越界（1~31）")); }
            if !time_ok { notes.push(format!("时间 {hour:02}:{minute:02}:{second:02} 越界")); }
            let dow_name = ble_cts_dow_name(dow);
            if dow_name.is_empty() {
                notes.push(format!("星期几 {dow} 越界（规范是 1=周一 … 7=周日）"));
            }

            // 字段本身就是 **UTC**；拼不出来就只回字段、不猜一个时间出来
            let mut utc: Option<String> = None;
            let mut skew_secs: Option<i64> = None;
            if month_ok && day_ok && time_ok {
                use chrono::{Datelike, TimeZone, Utc};
                match Utc.with_ymd_and_hms(year, month, day, hour, minute, second).single() {
                    Some(dt) => {
                        let dt = dt + chrono::Duration::milliseconds((frac as i64) * 1000 / 256);
                        utc = Some(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                        skew_secs = Some((dt - Utc::now()).num_seconds());
                        let expect = dt.weekday().number_from_monday() as u8;
                        if !dow_name.is_empty() && expect != dow {
                            notes.push(format!(
                                "星期几与日期对不上：字段说 {}，按日期算应是 {}",
                                dow_name, ble_cts_dow_name(expect)
                            ));
                        }
                    }
                    None => notes.push(format!("{year}-{month:02}-{day:02} 不是合法日期")),
                }
            }
            if let Some(s) = skew_secs {
                // 差 5 分钟以上才值得说（秒级抖动是正常的）
                if s.abs() >= 300 {
                    notes.push(format!(
                        "设备时钟比本机{} {}",
                        if s >= 0 { "快" } else { "慢" },
                        ble_cts_skew_text(s)
                    ));
                }
            }
            let reasons = ble_cts_adjust_reasons(reason);
            if !reasons.is_empty() {
                notes.push(format!("设备自报的调整原因：{}", reasons.join("、")));
            }

            Ok(serde_json::json!({
                "field": "currentTime",
                "charUuid": "2a2b",
                "bytes": data.len(),
                "hex": ble_hex(data),
                "utc": utc,
                "skewSecs": skew_secs,
                "year": year, "month": month, "day": day,
                "hour": hour, "minute": minute, "second": second,
                "dayOfWeek": dow, "dayOfWeekName": dow_name,
                "fractions256": frac, "fractionMillis": (frac as u32) * 1000 / 256,
                "adjustReason": reason, "adjustReasons": reasons,
                "notes": notes,
            }))
        }
        2 => {
            let tz_raw = data[0] as i8;
            let dst = data[1];
            let mut notes: Vec<String> = Vec::new();
            let mins = (tz_raw as i32) * 15;
            // 规范（GATT Specification Supplement · Time Zone）：单位 15 分钟、
            // 有效范围 **-48~+56**（-12:00 ~ +14:00）、**-128 = 未给出时区**、其余保留。
            // ⚠️ "未给出"与"保留值"都**不给结论**：`utcOffset` 回 null，原始值仍留在
            // `timeZoneQuarterHours` 里。以前 -128 会被算成一个确定的 `-32:00` ——
            // 把"不知道"说成一个具体时区，比不说更糟。
            let tz_known = (-48..=56).contains(&(tz_raw as i32));
            if tz_raw == -128 {
                notes.push("时区未知（-128：设备没给出时区）".to_string());
            } else if !tz_known {
                notes.push(format!("时区 {tz_raw}（1/4 小时单位）超出规范的 -48~+56，属保留值，别当真实时区"));
            }
            // 规范（GSS · DST Offset）：0 标准时间 / 2 半小时夏令时 / 4 夏令时 /
            // **8 双倍夏令时** / 255 未给出 / 其余保留。**数值本身是 15 分钟单位**
            // （2 × 15 = 30 分、4 × 15 = 60 分、8 × 15 = 120 分）—— 这几个数以前整体错了一档
            // （2 当成 +1h、4 当成 +2h），还把合法的 8 当成保留值。这类错最像真的：
            // 时区对、时间对，只有 DST 差半小时，肉眼根本看不出来。
            let (dst_name, dst_minutes) = match dst {
                0 => ("标准时间", Some(0)),
                2 => ("半小时夏令时", Some(30)),
                4 => ("夏令时", Some(60)),
                8 => ("双倍夏令时", Some(120)),
                255 => ("未知", None),
                _ => ("保留值", None),
            };
            if !matches!(dst, 0 | 2 | 4 | 8 | 255) {
                notes.push(format!("DST 偏移 {dst} 是保留值（规范只定义 0/2/4/8/255）"));
            }
            let utc_offset = if tz_known {
                let sign = if mins < 0 { "-" } else { "+" };
                Some(format!("{}{:02}:{:02}", sign, mins.abs() / 60, mins.abs() % 60))
            } else {
                None
            };
            Ok(serde_json::json!({
                "field": "localTimeInfo",
                "charUuid": "2a0f",
                "bytes": data.len(),
                "hex": ble_hex(data),
                "timeZoneQuarterHours": tz_raw as i32,
                "utcOffsetMinutes": if tz_known { Some(mins) } else { None },
                "utcOffset": utc_offset,
                "dstOffset": dst,
                "dstName": dst_name,
                "dstOffsetMinutes": dst_minutes,
                "notes": notes,
            }))
        }
        4 => {
            // Reference Time Information（`0x2A14`）：时间源 / 精度 / 距上次对时。
            // 依据 GATT Specification Supplement 的三条定义
            // （reference_time_information + time_source + time_accuracy）：
            //   · Time Source：0 未知 / 1 NTP / 2 GPS / 3 无线电时间信号 / 4 手动设置 /
            //     5 原子钟 / 6 蜂窝网络 / **7 未同步** / 8~255 保留；
            //   · Time Accuracy：**步长 1/8 秒（125 ms）**，0~253 有效（0 ~ 31.625 秒）、
            //     **254 = 比 31.625 秒还差**、255 = 未知；
            //   · Days/Hours Since Update：天 0~254、小时 0~23，**255 = 距上次对时 ≥255 天**。
            // 与 2A0F 同一条纪律：精度未知/超量程回 `null`，**不给一个具体数冒充结论**
            // （`0` 也是结论 —— "精度 0" 的意思是"完全准"，那是个很强的说法）。
            let src = data[0];
            let acc = data[1];
            let days = data[2];
            let hours = data[3];
            let mut notes: Vec<String> = Vec::new();

            let src_name = match src {
                0 => "未知",
                1 => "网络时间协议（NTP）",
                2 => "GPS",
                3 => "无线电时间信号",
                4 => "手动设置",
                5 => "原子钟",
                6 => "蜂窝网络",
                7 => "未同步",
                _ => "保留值",
            };
            if src > 7 {
                notes.push(format!("时间源 {src} 是保留值（规范只定义 0~7）"));
            }
            if src == 7 {
                notes.push("设备自报未同步（Time Source=7）：这个参考时间可能不可信".to_string());
            }

            // 精度：0~253 × 125 ms；254/255 都不是一个具体数值
            let accuracy_millis = if acc <= 253 { Some(acc as u32 * 125) } else { None };
            let accuracy_name = match (acc, accuracy_millis) {
                (0, _) => "精确（0）".to_string(),
                (_, Some(ms)) if ms % 1000 == 0 => format!("±{} 秒", ms / 1000),
                (_, Some(ms)) => format!("±{ms} 毫秒"),
                (254, _) => "差于 31.625 秒".to_string(),
                _ => "未知".to_string(),
            };
            if acc == 254 {
                notes.push("参考时间精度差于 31.625 秒（规范用 254 表示超出量程）".to_string());
            } else if acc == 255 {
                notes.push("参考时间精度未知（255）".to_string());
            }

            // 距上次对时：255 = ≥255 天（规范对"天"和"小时"两个字段都这么定义）
            let too_old = days == 255;
            let hours_wild = !too_old && hours == 255;
            let since_text = if too_old {
                "≥255 天".to_string()
            } else if hours_wild {
                format!("{days} 天（小时字段无效）")
            } else if days == 0 && hours == 0 {
                "刚刚（0 天 0 小时）".to_string()
            } else if days == 0 {
                format!("{hours} 小时")
            } else {
                format!("{days} 天 {hours} 小时")
            };
            if too_old {
                notes.push("距上次对时 ≥255 天（规范用 255 表示超出量程）".to_string());
            } else if hours_wild {
                // 天数还在量程内、小时却写着"超量程"：自相矛盾的值，指出来但**不猜**是哪个对
                notes.push("天数字段没超量程，小时字段却是 255（≥255 天）—— 两个字段自相矛盾".to_string());
            }

            Ok(serde_json::json!({
                "field": "referenceTimeInfo",
                "charUuid": "2a14",
                "bytes": data.len(),
                "hex": ble_hex(data),
                "timeSource": src,
                "timeSourceName": src_name,
                "timeAccuracy": acc,
                "accuracyMillis": accuracy_millis,
                "accuracyName": accuracy_name,
                "daysSinceUpdate": days,
                "hoursSinceUpdate": hours,
                "sinceUpdateHours": if too_old || hours_wild { None } else { Some(days as u32 * 24 + hours as u32) },
                "sinceUpdateText": since_text,
                "notes": notes,
            }))
        }
        n => Err(format!(
            "只认 10 字节的 Current Time（0x2A2B）、2 字节的 Local Time Information（0x2A0F）\
             或 4 字节的 Reference Time Information（0x2A14），\
             收到 {n} 字节 —— 先把整条特征值读出来（别截断），或确认读的是不是 CTS 的特征"
        )),
    }
}

#[cfg(test)]
mod log_maintenance_tests {
    use super::*;

    // ===== WSL bridge 起不来时的报错文案 =====
    // 这两种情况原先都只报一句"bridge 启动超时"，用户完全没有下手处。

    #[test]
    fn bridge_startup_error_separates_exited_from_slow() {
        assert_eq!(
            bridge_startup_error(true, ""),
            "bridge 启动失败（进程已退出）",
            "进程已退出但 stderr 空着时也要说清是「退出」而不是「超时」"
        );
        assert_eq!(
            bridge_startup_error(false, "   "),
            "bridge 启动超时（5 秒内没等到 ready）",
            "还活着没打 ready 才是真的超时"
        );
    }

    #[test]
    fn bridge_startup_error_carries_stderr_and_hint() {
        let m = bridge_startup_error(true, "python3: command not found");
        assert!(m.contains("python3: command not found"), "原始 stderr 必须带上: {}", m);
        assert!(m.contains("apt install -y python3"), "缺 python3 时给可执行提示: {}", m);

        let m2 = bridge_startup_error(true, "sg: group 'dialout' does not exist");
        assert!(m2.contains("sg: group"), "{}", m2);
        assert!(m2.contains("uucp"), "dialout 组不存在时指出发行版差异: {}", m2);

        let m3 = bridge_startup_error(true, "python3: can't open file '/tmp/seahi_serial_bridge.py'");
        assert!(m3.contains("/tmp"), "脚本没落地时提示 /tmp: {}", m3);

        let m4 = bridge_startup_error(true, "some unexpected failure");
        assert!(!m4.contains("【"), "认不出的 stderr 不乱猜原因: {}", m4);
    }

    /// `sg` 不存在时**必须**给出"装 shadow"，而不是"你不在 dialout 组里"。
    ///
    /// 这条是 issue #21 的正身：用户在 WSL 分栏点「开始监控」拿到的是
    /// `<3>WSL (…) ERROR: CreateProcessCommon:818: execvpe(sg) failed: No such file or directory`
    /// —— 原文既没有 `sg:` 也没有 `dialout`，旧的分支链**一个都不命中**，
    /// 于是只把原始 WSL 报错丢给用户，没有任何下手处。
    #[test]
    fn bridge_stderr_hint_recognizes_missing_sg() {
        // WSL relay 的真实原文（issue #21 截图里那句）
        let relay = "<3>WSL (744341 - Relay) ERROR: CreateProcessCommon:818: execvpe(sg) failed: No such file or directory";
        let m = bridge_startup_error(true, relay);
        assert!(m.contains("execvpe(sg)"), "原始 stderr 要原样带上: {}", m);
        assert!(m.contains("shadow"), "缺 sg 要提示装 shadow 包: {}", m);
        assert!(!m.contains("uucp"), "别退化成'你不在 dialout 组里'（那不是这个原因）: {}", m);

        // shell 报的另外两种写法也要认
        for s in ["sg: not found", "bash: sg: command not found"] {
            let h = bridge_stderr_hint(s).unwrap_or("");
            assert!(h.contains("shadow"), "{} 应识别为缺 sg，实际: {}", s, h);
        }
        // 「sg 在，但组不对」仍走原来那条（顺序不能颠倒 —— `sg: not found` 也含 `sg:`）
        let g = bridge_stderr_hint("sg: group 'dialout' does not exist").unwrap_or("");
        assert!(g.contains("uucp"), "组不存在仍是原来那条提示: {}", g);
    }

    /// `sg` 有就带切组、没有就直接跑 python3 —— 这条是 #21 的修法本身。
    #[test]
    fn bridge_wsl_args_falls_back_when_sg_is_missing() {
        let with = bridge_wsl_args("Ubuntu", true);
        assert_eq!(
            with,
            vec!["-d", "Ubuntu", "-e", "sg", "dialout", "-c", "python3 /tmp/seahi_serial_bridge.py"],
            "有 sg：保持原来那条切组路径（组集合过期的用户就靠它）"
        );
        let without = bridge_wsl_args("Alpine", false);
        assert_eq!(
            without,
            vec!["-d", "Alpine", "-e", "python3", "/tmp/seahi_serial_bridge.py"],
            "没有 sg：**不能**再硬写 -e sg（WSL relay 会 execvpe 失败，监视器永远打不开）"
        );
        // 关键不变量：无论哪条路，`-d <distro>` 与"python3 + 脚本"都得在，且不能再出现裸 `sg`。
        // 注意两条路的形态不同 —— 有 sg 时"python3 <脚本>"是**一个** argv（交给 `sg -c` 解析），
        // 没有时是**两个** argv（直接 execvp）。所以这里 join 起来看。
        for (args, sg) in [(&with, true), (&without, false)] {
            assert_eq!(args[0], "-d");
            assert_eq!(args[1], if sg { "Ubuntu" } else { "Alpine" });
            let joined = args.join(" ");
            assert!(joined.contains("python3 /tmp/seahi_serial_bridge.py"), "{}", joined);
            assert_eq!(args.iter().filter(|a| *a == "sg").count(), if sg { 1 } else { 0 });
        }
    }

    /// "能不能非交互切组"的探测结果 → 用不用 `sg`。
    ///
    /// 重点是那条**故意的不对称**：**拿不准（超时）时不用**。
    /// 用错的代价是 issue #21 那两种死法（`execvpe(sg)` 起不来 / `sg` 卡在密码提示上，
    /// 两者都表现为"整条链路不可用、提示还看不出原因"），
    /// 不用的代价只是"权限不够时 bridge 回一句 `sudo chmod 666`"——可操作得多。
    /// 若有人为了"保守起见沿用旧行为"把它改成 `true`，这个测试会红。
    #[test]
    fn bridge_use_sg_prefers_plain_python3_when_unsure() {
        assert!(bridge_use_sg(Some(true)), "确认能非交互切组 → 用 sg（会话组集合过期的用户靠它）");
        assert!(!bridge_use_sg(Some(false)), "确认切不了（没装 sg / 不在组里 / 组名不同）→ 别用");
        assert!(!bridge_use_sg(None), "探测超时（可能正卡在密码提示上）→ 也不能用；别退回旧的硬写行为");
    }

    /// 每个测试用独立临时目录（带 tag + pid），避免并行执行时互相踩
    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("seahi-test-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("创建测试临时目录");
        d
    }

    // ===== L3a：调试日志轮转 =====

    #[test]
    fn debug_log_rotate_decision_respects_limit() {
        assert!(
            !debug_log_needs_rotate(0, 100, 1000),
            "空文件不该轮转（无意义的 rename）"
        );
        assert!(!debug_log_needs_rotate(900, 100, 1000), "正好等于上限时不轮转");
        assert!(debug_log_needs_rotate(901, 100, 1000), "超出上限必须轮转");
        assert!(
            debug_log_needs_rotate(DEBUG_LOG_MAX_BYTES, 1, DEBUG_LOG_MAX_BYTES),
            "已达上限后再写一行就要轮转"
        );
    }

    #[test]
    fn debug_log_rotate_replaces_old_backup() {
        let dir = tmp_dir("dbglog");
        let path = dir.join("seahi-serial-debug.log");
        let backup = dir.join("seahi-serial-debug.log.1");
        std::fs::write(&path, "old-content").unwrap();
        std::fs::write(&backup, "stale-backup").unwrap();

        debug_log_rotate(&path).expect("轮转应成功");

        assert!(!path.exists(), "原文件应已被改名");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            "old-content",
            "新的 .1 应是刚轮转的内容（旧 .1 被覆盖）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ===== M28：会话缓存上限 =====

    fn touch_cache_file(dir: &std::path::Path, i: u32, size: usize) -> std::path::PathBuf {
        let p = dir.join(format!("session-20260101-{:09}-COM1.log", i));
        std::fs::write(&p, vec![b'x'; size]).unwrap();
        p
    }

    fn cache_file_names(dir: &std::path::Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn log_cache_enforces_file_count() {
        let dir = tmp_dir("cache-count");
        for i in 0..12 {
            touch_cache_file(&dir, i, 1024);
        }
        let active = std::collections::HashSet::new();

        enforce_log_cache_limit_in(&dir, 10, u64::MAX, &active);

        let files = cache_file_names(&dir);
        assert_eq!(files.len(), 10, "超过个数上限应删到 10 个");
        assert!(
            files[0].contains("000000002"),
            "应删最旧的，剩下的从第 3 个开始，实际: {}",
            files[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 边界：目录里**恰好**等于上限时，建新文件之前必须先腾出一格 —— 否则建完就是 `上限 + 1` 个，
    /// 声明的硬上限根本不成立。老单测从 12 个文件起步，正好绕过了 `count == max_count` 这个点。
    #[test]
    fn log_cache_makes_room_before_creating() {
        let dir = tmp_dir("cache-make-room");
        for i in 0..LOG_CACHE_MAX_COUNT {
            touch_cache_file(&dir, i as u32, 1024);
        }
        assert_eq!(cache_file_names(&dir).len(), LOG_CACHE_MAX_COUNT);
        let active = std::collections::HashSet::new();

        // 这一步正是 `append_log_cache` 建新文件之前做的事
        make_room_for_new_log_cache(&dir, &active);

        let files = cache_file_names(&dir);
        assert_eq!(
            files.len(),
            LOG_CACHE_MAX_COUNT - 1,
            "必须腾出一格：建完新文件才正好 ≤ {} 个",
            LOG_CACHE_MAX_COUNT
        );
        assert!(
            !files.iter().any(|f| f.contains("000000000")),
            "腾位时删掉的应是最旧的那个，实际: {:?}",
            files
        );

        // 模拟"建新文件"：腾位 + 新建之后，总数仍不得超过声明的硬上限
        touch_cache_file(&dir, 999, 1024);
        assert!(
            cache_file_names(&dir).len() <= LOG_CACHE_MAX_COUNT,
            "腾位 + 新建之后不得超过声明的硬上限"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 触顶（capped）的会话在**重连**时必须换一个新文件：
    /// 老实现是 `or_insert_with`，把 `capped` 一起保住了 —— 于是那个面板的日志缓存
    /// 永久失效、而且再也不会通知（只有关掉整个监视器才释放）。2026-09 审计发现。
    #[test]
    fn capped_log_cache_session_starts_a_new_file_on_reconnect() {
        let mut s = LogCacheSession {
            port_name: "COM3".into(),
            file: None,
            path: std::path::PathBuf::from("C:\\logs\\session-1-COM3.log"),
            bytes: 7 * 1024 * 1024,
            capped: true,
        };
        assert!(
            restart_capped_log_cache_session(&mut s),
            "触顶过的会话必须换新文件（否则永久静默停写）"
        );
        assert!(s.path.as_os_str().is_empty() && s.file.is_none());
        assert_eq!(s.bytes, 0);
        assert!(!s.capped, "换新文件后要能继续写（下一轮触顶还会再通知一次）");
        assert_eq!(s.port_name, "COM3", "端口名不该被这次重置弄丢");

        // 没触顶的会话保持幂等：自动重连继续写同一个文件（日志连续，这是原设计要的）
        let mut n = LogCacheSession {
            port_name: "COM3".into(),
            file: None,
            path: std::path::PathBuf::from("C:\\logs\\session-2-COM3.log"),
            bytes: 1234,
            capped: false,
        };
        let before = n.path.clone();
        assert!(!restart_capped_log_cache_session(&mut n), "没触顶就该继续用原文件");
        assert_eq!(n.path, before);
        assert_eq!(n.bytes, 1234);
    }

    #[test]
    fn log_cache_enforces_total_bytes() {
        let dir = tmp_dir("cache-bytes");
        for i in 0..10 {
            touch_cache_file(&dir, i, 1024);
        }
        let active = std::collections::HashSet::new();

        // 个数上限放宽到 100，只靠 3 KiB 的总预算来限制
        enforce_log_cache_limit_in(&dir, 100, 3 * 1024, &active);

        let files = cache_file_names(&dir);
        assert_eq!(files.len(), 3, "总字节超预算应删到 3 个");
        assert!(
            files[0].contains("000000007"),
            "留下的应是最新的三个，实际: {}",
            files[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_cache_never_deletes_active_file() {
        let dir = tmp_dir("cache-active");
        for i in 0..3 {
            touch_cache_file(&dir, i, 1024);
        }
        // 最新的那个正被会话写入；上限设成 0 以确定性地证明"活跃文件被跳过"
        let mut active = std::collections::HashSet::new();
        let newest = dir.join("session-20260101-000000002-COM1.log");
        active.insert(newest.clone());

        enforce_log_cache_limit_in(&dir, 0, u64::MAX, &active);

        let files = cache_file_names(&dir);
        assert_eq!(files.len(), 1, "除活跃文件外都应被删掉");
        assert_eq!(
            files[0],
            "session-20260101-000000002-COM1.log",
            "正在写入的文件绝不能被删"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// issue #22：「清除内容」必须把**磁盘会话缓存**也清掉，否则用户以为敏感日志已清除、
    /// 实际 `log-cache\session-*.log` 还在（关闭应用后更没人会想起它）。
    #[test]
    fn clear_log_cache_truncates_file_and_resets_budget() {
        use std::io::Write;

        let dir = tmp_dir("cache-clear");
        let path = dir.join("session-20260101-000000000-COM1.log");
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(b"AT+GMR\r\nOK\r\n").unwrap();
        f.flush().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 12);

        // 故意把 bytes 记成一个触顶值：截断必须同时把「触顶停写」复位，
        // 否则清空之后的日志一条都写不进去（与 restart_capped 那次同源的坑）。
        let mut sess = LogCacheSession {
            port_name: "COM1".into(),
            file: Some(f),
            path: path.clone(),
            bytes: LOG_CACHE_MAX_BYTES,
            capped: true,
        };
        assert!(truncate_log_cache_session(&mut sess).unwrap());

        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0, "磁盘上的旧内容必须真的没了");
        assert_eq!(sess.bytes, 0, "写入预算要归零，否则下一次追加会被误判成超限");
        assert!(!sess.capped, "触顶标记要复位");

        // 截断后继续写：句柄是 append 模式，落在文件末尾（也就是 0）而不是旧偏移
        sess.file.as_mut().unwrap().write_all(b"NEW\r\n").unwrap();
        sess.file.as_mut().unwrap().flush().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "NEW\r\n");

        // 还没写过内容的会话（没有文件）：返回 false，不是错误
        let mut empty = LogCacheSession {
            port_name: "COM2".into(),
            file: None,
            path: dir.join("session-x.log"),
            bytes: 0,
            capped: false,
        };
        assert!(!truncate_log_cache_session(&mut empty).unwrap(), "没有文件可清不算失败");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod qcmd_hs_tests {
    use super::*;

    fn armed(expect: &str, timeout_ms: u64) -> QcmdHs {
        let mut hs = QcmdHs::default();
        hs.arm(expect.split('|').map(|s| s.to_string()).collect(), timeout_ms);
        hs
    }

    #[test]
    fn ok_split_across_two_chunks_is_recognized() {
        // 设备回 `OK\r\n` 完全可能被拆成两块读上来 —— 跨块的行拼装就是为它写的
        let mut hs = armed("", 3000);
        hs.feed(b"AT+GMR\r\nO");
        assert_eq!(hs.poll(), HsState::Waiting, "半个 OK 不算结论");
        hs.feed(b"K\r\n");
        assert_eq!(hs.poll(), HsState::Ok);
    }

    #[test]
    fn busy_keeps_waiting_and_is_flagged() {
        let mut hs = armed("", 3000);
        hs.feed(b"busy p...\r\n");
        assert_eq!(hs.poll(), HsState::Waiting, "busy 只是还在处理，绝不是结论");
        assert!(hs.busy, "busy 要记下来给界面看");
        hs.feed(b"OK\r\n");
        assert_eq!(hs.poll(), HsState::Ok);
    }

    #[test]
    fn error_wins_over_other_text() {
        let mut hs = armed("", 3000);
        hs.feed(b"+CME ERROR: 3\r\n");
        assert_eq!(hs.poll(), HsState::Err, "+CME ERROR 这类行也要判成失败");
    }

    #[test]
    fn send_ok_counts_as_ok() {
        let mut hs = armed("", 3000);
        hs.feed(b"SEND OK\r\n");
        assert_eq!(hs.poll(), HsState::Ok, "SEND OK / CONNECT OK 以 \" OK\" 收尾，算成功");
    }

    #[test]
    fn custom_expect_words_are_appended() {
        let mut hs = armed("WIFI GOT IP|ready", 3000);
        hs.feed(b"WIFI DISCONNECT\r\n");
        assert_eq!(hs.poll(), HsState::Waiting, "不在期望列表里的中间行不算结论");
        hs.feed(b"WIFI GOT IP\r\n");
        assert_eq!(hs.poll(), HsState::Ok);
    }

    #[test]
    fn timeout_is_settled_on_poll() {
        let mut hs = armed("", 1);
        std::thread::sleep(std::time::Duration::from_millis(15));
        assert_eq!(hs.poll(), HsState::Timeout, "到点没结论 = 超时（由 poll 结算，不另起定时器）");
        hs.feed(b"OK\r\n");
        assert_eq!(hs.poll(), HsState::Timeout, "结算之后来的 OK 属于下一条，不能改写结论");
    }

    #[test]
    fn arm_clears_previous_verdict_and_stop_resets() {
        let mut hs = armed("", 3000);
        hs.feed(b"OK\r\n");
        assert_eq!(hs.poll(), HsState::Ok);
        hs.arm(Vec::new(), 3000);
        assert_eq!(hs.poll(), HsState::Waiting, "arm 必须清掉上一条的结论（否则下一条会秒过）");
        hs.stop();
        assert_eq!(hs.poll(), HsState::Idle);
    }

    #[test]
    fn last_lines_are_capped() {
        let mut hs = armed("", 3000);
        for i in 0..20 { hs.feed(format!("line{}\r\n", i).as_bytes()); }
        assert!(hs.last_lines.len() <= HS_LAST_LINES, "排障用的最近行不许无限增长");
    }

    #[test]
    fn buffer_is_capped_without_newline() {
        let mut hs = armed("", 3000);
        let big = vec![b'x'; HS_BUF_CAP * 2];
        hs.feed(&big);
        assert!(hs.buf.len() <= HS_BUF_CAP, "没有换行的长数据不许把缓冲撑爆");
    }

    #[test]
    fn bare_cr_is_also_a_line_end() {
        let mut hs = armed("", 3000);
        hs.feed(b"AT\rOK\n");
        assert_eq!(hs.poll(), HsState::Ok, "\\r 单独也算行尾（有些设备就是只回 CR）");
    }

    /// 回归：**行尾字节必须被无条件吃掉**。
    /// 跨块拆开时（上一块以 `\r` 收尾、下一块从 `\n` 开始）缓冲里会出现"开头的孤立 `\r`"，
    /// 早先的实现 `drain(..0)` 什么都没吃掉 → 原地打转、把一个核跑满（写完这段单测当场踩到）。
    #[test]
    fn feed_never_spins_on_leading_line_ends() {
        let chunks: [&[u8]; 5] = [b"\r", b"\n", b"\r\n", b"\r\r\n", b"\r\n\r\n"];
        for chunk in chunks {
            let mut hs = armed("", 3000);
            hs.feed(chunk);                       // 只喂行尾：不许卡住、不许 panic
            hs.feed(b"OK\r\n");
            assert_eq!(hs.poll(), HsState::Ok, "前导行尾之后仍能认出 OK（chunk={:?}）", chunk);
        }
        // 一整条被拆成"三块 + 行尾"的极端情形
        let mut hs = armed("", 3000);
        hs.feed(b"OK\r");
        hs.feed(b"\n");
        assert_eq!(hs.poll(), HsState::Ok);
    }

    #[test]
    fn expect_list_is_capped() {
        let hs = armed(&vec!["w"; 20].join("|"), 3000);
        assert!(hs.expect.len() <= HS_MAX_EXPECT, "自定义成功词的数量有上限（外部输入必须有上限）");
    }

    #[test]
    fn slot_is_shared_by_key() {
        let map: Mutex<HashMap<String, std::sync::Arc<std::sync::Mutex<QcmdHs>>>> =
            Mutex::new(HashMap::new());
        let a = hs_slot(&map, "main");
        let b = hs_slot(&map, "main");
        let c = hs_slot(&map, "other");
        assert!(std::sync::Arc::ptr_eq(&a, &b), "同一个监视器必须拿到同一份状态（串口与 WSL 共用）");
        assert!(!std::sync::Arc::ptr_eq(&a, &c), "不同监视器各一份");
    }
}

/* ===== BLE OTA 固件（阶段 0：只选文件、只做校验，**一个字节都不写设备**） =====
   评估见 doc/BLE_OTA_EVALUATION.md §5「阶段 0」。这里只做「选固件 → 认包头 → 算校验」，
   传输引擎（分包 / 流控 / 重传 / 进度）属阶段 1，等设备侧私有协议确认后再做。

   ⚠️ 与快速指令同一套纪律：**固件路径只认用户在原生框里亲手选过的**。允许表在后端自己的
   文件里（`ota-firmwares.json`），前端既读不到也传不进任意路径 —— 否则等于给本机任意进程
   一个文件读取原语。

   ⚠️ 固件**不进内存做全量 IPC**：只在这里读一次算校验，前端拿到的是校验结果不是字节。
   （阶段 1 的分片传输也必须在 Rust 侧从磁盘流式读，别把固件塞进 invoke 参数。） */

/// 固件大小上限。BLE 的实际吞吐是 KB/s 量级（评估文档 §4），8 MB 已是小时级传输；
/// 再大的一律拒收 —— 同时也挡住"前端/AI 塞一个大文件把内存打爆"。
const OTA_FIRMWARE_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 允许表上限（超出按最久未用淘汰）
const OTA_FIRMWARE_MAX_ALLOWED: usize = 20;
/// 安信可 OTA 包头（ai_pack_head）：5 版本 + 4 芯片 + 32 MD5 + 128 URL = 169
const AI_PACK_HEAD_LEN: usize = 169;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct OtaFirmwares {
    /// 用户在原生文件框里选过的固件路径（只有这些能被重新解析）
    allowed: Vec<String>,
}

static OTA_FIRMWARES: std::sync::OnceLock<std::sync::Mutex<OtaFirmwares>> = std::sync::OnceLock::new();

fn ota_firmwares_path() -> Option<std::path::PathBuf> {
    dirs_config_path().map(|d| d.join("ota-firmwares.json"))
}

fn ota_firmwares() -> &'static std::sync::Mutex<OtaFirmwares> {
    OTA_FIRMWARES.get_or_init(|| {
        let loaded = ota_firmwares_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<OtaFirmwares>(&s).ok())
            .unwrap_or_default();
        std::sync::Mutex::new(loaded)
    })
}

/// 原子落盘（临时文件 + rename）。这张表丢了顶多重选一次固件，失败只记日志不报错。
fn ota_firmwares_persist(fw: &OtaFirmwares) {
    let Some(path) = ota_firmwares_path() else { return };
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let Ok(text) = serde_json::to_string_pretty(fw) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text.as_bytes()).is_ok() { let _ = std::fs::rename(&tmp, &path); }
}

/// 插入逻辑（纯函数，便于无盘单测）：LRU 挪到末尾，超上限丢最旧的
fn ota_firmware_allow_push(fw: &mut OtaFirmwares, path: &str) {
    if path.is_empty() { return; }
    if let Some(pos) = fw.allowed.iter().position(|p| p == path) { fw.allowed.remove(pos); }
    fw.allowed.push(path.to_string());
    while fw.allowed.len() > OTA_FIRMWARE_MAX_ALLOWED { fw.allowed.remove(0); }
}

fn ota_firmware_remember(path: &str) {
    if path.is_empty() { return; }
    let mut fw = ota_firmwares().lock().unwrap_or_else(|e| e.into_inner());
    ota_firmware_allow_push(&mut fw, path);
    ota_firmwares_persist(&fw);
}

/// 纯函数判据（便于单测）；带全局锁的查询见 `ota_firmware_allowed`
fn ota_allowed_in(fw: &OtaFirmwares, path: &str) -> bool {
    fw.allowed.iter().any(|p| p == path)
}

fn ota_firmware_allowed(path: &str) -> bool {
    ota_allowed_in(&ota_firmwares().lock().unwrap_or_else(|e| e.into_inner()), path)
}

/// 大小上限判据（纯函数）：**在读文件之前**判，别等读完才发现太大
fn ota_check_size(len: u64) -> Result<(), String> {
    if len == 0 { return Err("文件是空的".to_string()); }
    if len > OTA_FIRMWARE_MAX_BYTES {
        return Err(format!(
            "固件 {} 超过上限 {} MB",
            ota_fmt_size(len),
            OTA_FIRMWARE_MAX_BYTES / 1024 / 1024
        ));
    }
    Ok(())
}

fn ota_fmt_size(n: u64) -> String {
    if n < 1024 { return format!("{n} B"); }
    if n < 1024 * 1024 { return format!("{:.1} KB", n as f64 / 1024.0); }
    format!("{:.2} MB", n as f64 / 1024.0 / 1024.0)
}

/// 纯 Rust MD5（RFC 1321）。**用途只有一个**：核对安信可 OTA 包头里声明的固件体 MD5 ——
/// 不是安全用途（真要完整性/防篡改用上面的 `sha256_hex`）。
/// 为什么手写：本机 cargo 无法联网下载新 crate，不为一个校验再引依赖
/// （与 `sha256_hex` 同一个理由，见 Cargo.toml 里 MCP 那段的说明）。
/// 正确性由 RFC 1321 的官方向量钉住（见 ota_firmware_tests::md5_matches_rfc1321_vectors）。
fn md5_hex(data: &[u8]) -> String {
    /// 每轮的左移位数（RFC 1321）
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    /// K[i] = floor(2^32 × abs(sin(i+1)))（RFC 1321 附录）
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee,
        0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
        0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
        0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
        0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
        0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
        0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
        0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut h: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    // 填充：0x80 → 补 0 到 56 (mod 64) → 追加**小端**的原始比特长度
    // （SHA-256 那处是 big-endian，这里别照抄，抄错一字节向量就对不上）
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for chunk in msg.chunks(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (h[0], h[1], h[2], h[3]);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | ((!b) & d), i),
                1 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]).rotate_left(S[i]));
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for v in h {
        for byte in v.to_le_bytes() { out.push_str(&format!("{byte:02x}")); }
    }
    out
}

/// 从定长字段里取字符串：截到第一个 NUL、去掉首尾空白、非 UTF-8 字节按有损处理
/// （包头是定长字节段，不是 C 字符串，但生成工具习惯补 0）
fn ota_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// 解析固件（纯函数，便于无盘单测）。**只认已知包头，认不出就当裸固件**，不猜：
///  - `ai_pack_head`：安信可 169 字节包头（`V1.0\0` + 芯片 4B + MD5 32B + URL 128B）。
///    并用**包头声明的 MD5** 与固件体实测 MD5 对比 —— 这一条同时验证了
///    「头确实按这个布局切、固件体没被改」：布局猜错时它必然对不上，不会假通过。
///  - `raw`：未识别到已知包头（裸 .bin）。此时 `md5_match` 是 **null 而不是 false** ——
///    「没有这个字段可校」和「校验失败」是两件事，混成一个会让界面说谎。
fn ota_parse_firmware(raw: &[u8]) -> serde_json::Value {
    let mut warnings: Vec<String> = Vec::new();
    let packaged = raw.starts_with(b"V1.0\0") && raw.len() > AI_PACK_HEAD_LEN;
    if raw.starts_with(b"V1.0\0") && !packaged {
        warnings.push("以 V1.0 开头但缺固件体：按裸固件处理".to_string());
    }
    let (header_kind, header, body) = if packaged {
        let head = &raw[..AI_PACK_HEAD_LEN];
        let chip = ota_field(&head[5..9]);
        let declared = ota_field(&head[9..41]);
        if chip.is_empty() || chip.eq_ignore_ascii_case("UNKN") {
            warnings.push("芯片类型未写（UNKN）".to_string());
        }
        (
            "ai_pack_head",
            json!({
                // 0x00 起 5 字节（含 NUL）。是否是「固件版本」取决于生成工具，
                // 本项目**未在真机上核对**，所以只原样显示，不拿它判新旧。
                "head_version": ota_field(&head[0..5]),
                "chip": chip,
                "md5": declared.to_uppercase(),
                "url": ota_field(&head[41..169]),
                "md5_field_ok": declared.len() == 32 && declared.bytes().all(|b| b.is_ascii_hexdigit()),
            }),
            &raw[AI_PACK_HEAD_LEN..],
        )
    } else {
        ("raw", serde_json::Value::Null, raw)
    };
    let body_md5 = md5_hex(body);
    let md5_match = if packaged {
        let declared = header["md5"].as_str().unwrap_or("").to_string();
        if !header["md5_field_ok"].as_bool().unwrap_or(false) {
            warnings.push("MD5 字段不是 32 位十六进制".to_string());
            json!(false)
        } else if !body_md5.eq_ignore_ascii_case(&declared) {
            warnings.push("MD5 与固件体不符：文件损坏或被改过".to_string());
            json!(false)
        } else {
            json!(true)
        }
    } else {
        json!(null)
    };
    json!({
        "size": raw.len() as u64,
        "size_text": ota_fmt_size(raw.len() as u64),
        "file_sha256": sha256_hex(raw),
        "header_kind": header_kind,
        "header_size": if packaged { AI_PACK_HEAD_LEN } else { 0 },
        "body_size": body.len(),
        "body_md5": body_md5,
        "md5_match": md5_match,
        "header": header,
        "warnings": warnings,
    })
}

/// 读文件 + 解析。**上限在读之前判**（按 `metadata`），别等读完才发现太大。
fn ota_inspect_path(path: &str) -> Result<serde_json::Value, String> {
    let p = std::path::PathBuf::from(path);
    let meta = std::fs::metadata(&p).map_err(|e| format!("读不到文件信息: {e}"))?;
    if !meta.is_file() { return Err("这不是一个文件".to_string()); }
    ota_check_size(meta.len())?;
    let raw = std::fs::read(&p).map_err(|e| format!("读取失败: {e}"))?;
    let mut v = ota_parse_firmware(&raw);
    if let Some(o) = v.as_object_mut() {
        o.insert("path".to_string(), json!(path));
        o.insert(
            "name".to_string(),
            json!(p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()),
        );
    }
    Ok(v)
}

/// 选固件：弹原生框。选中的路径**记进后端自己的允许表**，之后只认这份记录。
#[tauri::command]
fn ota_pick_firmware() -> Result<Option<serde_json::Value>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择 OTA 固件")
        .add_filter("固件（.bin / .img）", &["bin", "img"])
        .add_filter("全部文件", &["*"])
        .pick_file();
    let Some(path) = picked else { return Ok(None) };
    let p = path.to_string_lossy().to_string();
    // 先解析、成功才记进允许表：选到一个打不开/超限的文件不该占位
    let v = ota_inspect_path(&p)?;
    ota_firmware_remember(&p);
    Ok(Some(v))
}

/// 重新解析已选过的固件（路径必须曾在原生框里选过）
#[tauri::command]
fn ota_inspect_firmware(path: String) -> Result<serde_json::Value, String> {
    if !ota_firmware_allowed(&path) {
        return Err("这个路径不是你在文件框里选过的，已拒绝读取".to_string());
    }
    ota_firmware_remember(&path);   // 用一次 = 刷新 LRU
    ota_inspect_path(&path)
}

/// 最近选过的固件（新的在前）。带 `exists`/`size`，文件被移走或改名时界面能一眼看出来。
#[tauri::command]
fn ota_list_firmwares() -> Result<Vec<serde_json::Value>, String> {
    let fw = ota_firmwares().lock().unwrap_or_else(|e| e.into_inner());
    Ok(fw.allowed.iter().rev().map(|p| {
        let pb = std::path::PathBuf::from(p);
        let meta = std::fs::metadata(&pb).ok();
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        json!({
            "path": p,
            "name": pb.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            "size": len,
            "size_text": ota_fmt_size(len),
            "exists": meta.map(|m| m.is_file()).unwrap_or(false),
        })
    }).collect())
}

#[cfg(test)]
mod ota_firmware_tests {
    use super::*;

    /// 手写的 MD5 必须拿 RFC 1321 的官方向量钉住 —— "能编译"完全不代表算得对，
    /// 而这里算错的后果是**把好固件判成坏的**（或反过来）。
    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(md5_hex(b"abcdefghijklmnopqrstuvwxyz"), "c3fcd3d76192e4007dfb496cca67e13b");
        // 跨块（>64 字节）也要对：填充与长度字段是最容易写错的地方
        assert_eq!(
            md5_hex(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
            "d174ab98d277d9f5a5611c2c9f419d9f"
        );
        assert_eq!(
            md5_hex(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    /// 造一个安信可格式的 OTA 固件：169 字节包头 + 固件体。
    /// md5_field 传 None 用正确 MD5，传 Some 用指定值（造"校验失败"）。
    fn ai_pack(body: &[u8], chip: &str, md5_field: Option<&str>) -> Vec<u8> {
        let mut fw = Vec::new();
        fw.extend_from_slice(b"V1.0\0");
        let mut chip_field = [b' '; 4];
        let cb = chip.as_bytes();
        let n = cb.len().min(4);
        chip_field[..n].copy_from_slice(&cb[..n]);
        fw.extend_from_slice(&chip_field);
        let md5 = md5_field.map(|s| s.to_string()).unwrap_or_else(|| md5_hex(body).to_uppercase());
        fw.extend_from_slice(md5.as_bytes());
        fw.extend_from_slice(&[0u8; 128]);
        fw.extend_from_slice(body);
        fw
    }

    #[test]
    fn ai_pack_head_is_recognized_and_md5_verified() {
        let body: Vec<u8> = (0..500u32).map(|i| (i % 251) as u8).collect();
        let fw = ai_pack(&body, "BL60", None);
        let v = ota_parse_firmware(&fw);
        assert_eq!(v["header_kind"], json!("ai_pack_head"));
        assert_eq!(v["header_size"], json!(AI_PACK_HEAD_LEN));
        assert_eq!(v["body_size"], json!(body.len()));
        assert_eq!(v["header"]["chip"], json!("BL60"));
        assert_eq!(v["header"]["head_version"], json!("V1.0"));
        assert_eq!(v["body_md5"], json!(md5_hex(&body)));
        assert_eq!(v["md5_match"], json!(true), "自洽的包头必须判为通过");
        assert_eq!(v["size"], json!(fw.len()));
        assert!(v["warnings"].as_array().unwrap().is_empty(), "{:?}", v["warnings"]);
    }

    #[test]
    fn md5_mismatch_is_reported_not_silently_ignored() {
        let body = vec![7u8; 300];
        let fw = ai_pack(&body, "BL60", Some("00000000000000000000000000000000"));
        let v = ota_parse_firmware(&fw);
        assert_eq!(v["md5_match"], json!(false));
        let w = v["warnings"].as_array().unwrap();
        assert!(
            w.iter().any(|x| x.as_str().unwrap_or("").contains("MD5")),
            "对不上必须留下可读理由：{w:?}"
        );
    }

    #[test]
    fn md5_field_that_is_not_hex_is_rejected() {
        let body = vec![1u8; 64];
        let fw = ai_pack(&body, "BL60", Some("not-a-hex-string-at-all-1234567"));
        let v = ota_parse_firmware(&fw);
        assert_eq!(v["header"]["md5_field_ok"], json!(false));
        assert_eq!(v["md5_match"], json!(false));
    }

    #[test]
    fn raw_binary_is_not_mistaken_for_a_packaged_firmware() {
        let raw = vec![0xAAu8; 1024];
        let v = ota_parse_firmware(&raw);
        assert_eq!(v["header_kind"], json!("raw"));
        assert_eq!(v["header_size"], json!(0));
        assert!(v["header"].is_null(), "认不出包头就不该编一个出来");
        assert!(
            v["md5_match"].is_null(),
            "裸固件的 md5_match 必须是 null：「没这个字段可校」≠「校验失败」"
        );
        assert_eq!(v["body_md5"], json!(md5_hex(&raw)));
        assert_eq!(v["body_size"], json!(1024));
    }

    #[test]
    fn unknown_chip_is_warned_but_still_verified() {
        let fw = ai_pack(b"firmware-bytes", "UNKN", None);
        let v = ota_parse_firmware(&fw);
        assert_eq!(v["md5_match"], json!(true));
        assert!(
            v["warnings"].as_array().unwrap().iter().any(|x| x.as_str().unwrap_or("").contains("芯片")),
            "UNKN 要提示（但校验结论不能因此变成失败）：{:?}",
            v["warnings"]
        );
    }

    /// 允许表：LRU 语义 + 有界。前端传任意路径必须落在表外（=拒读）。
    #[test]
    fn allow_list_is_lru_and_bounded() {
        let mut fw = OtaFirmwares::default();
        ota_firmware_allow_push(&mut fw, "a");
        ota_firmware_allow_push(&mut fw, "b");
        ota_firmware_allow_push(&mut fw, "a");   // 再选一次 a → 挪到末尾
        assert_eq!(fw.allowed, vec!["b", "a"]);
        for i in 0..OTA_FIRMWARE_MAX_ALLOWED + 5 {
            ota_firmware_allow_push(&mut fw, &format!("p{i}"));
        }
        assert_eq!(fw.allowed.len(), OTA_FIRMWARE_MAX_ALLOWED, "必须有上限");
        assert!(!ota_allowed_in(&fw, "a"), "最久未用的要被淘汰");
        assert!(ota_allowed_in(&fw, &format!("p{}", OTA_FIRMWARE_MAX_ALLOWED + 4)), "最新的还在");
        // 前端凭空传一个路径 → 不在表里 → 拒
        assert!(!ota_allowed_in(&fw, "C:\\Windows\\System32\\config\\SAM"));
    }

    #[test]
    fn size_limit_is_checked_before_reading() {
        assert!(ota_check_size(0).is_err(), "空文件不是固件");
        assert!(ota_check_size(OTA_FIRMWARE_MAX_BYTES).is_ok(), "正好到上限应放行");
        let e = ota_check_size(OTA_FIRMWARE_MAX_BYTES + 1).unwrap_err();
        assert!(e.contains("上限"), "{e}");
    }

    #[test]
    fn inspect_walks_a_real_file_and_rejects_oversize_before_reading() {
        let dir = std::env::temp_dir();
        let p = dir.join(format!("seahi-ota-test-{}.bin", std::process::id()));
        let body = vec![3u8; 128];
        std::fs::write(&p, ai_pack(&body, "BL60", None)).unwrap();
        let path = p.to_string_lossy().to_string();
        let v = ota_inspect_path(&path).unwrap();
        assert_eq!(v["name"], json!(p.file_name().unwrap().to_string_lossy().to_string()));
        assert_eq!(v["path"], json!(path.clone()));
        assert_eq!(v["md5_match"], json!(true));
        assert_eq!(v["body_size"], json!(128));
        let _ = std::fs::remove_file(&p);

        // 超限文件：稀疏文件即可（不必真占 8 MB），关键是**读之前**就拒
        let big = dir.join(format!("seahi-ota-big-{}.bin", std::process::id()));
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(OTA_FIRMWARE_MAX_BYTES + 1).unwrap();
        drop(f);
        let e = ota_inspect_path(&big.to_string_lossy()).unwrap_err();
        assert!(e.contains("上限"), "{e}");
        let _ = std::fs::remove_file(&big);
    }

    #[test]
    fn size_text_is_human_readable() {
        assert_eq!(ota_fmt_size(512), "512 B");
        assert_eq!(ota_fmt_size(2048), "2.0 KB");
        assert_eq!(ota_fmt_size(1024 * 1024), "1.00 MB");
    }
}

/* ===== BLE OTA 阶段 1：真传输引擎（分包 / 流控 / ACK / 重传 / 取消 / 进度） =====

   评估与分期见 `doc/BLE_OTA_EVALUATION.md` §5。五条硬纪律（都是踩过的，别改回去）：

   ① **协议参数一律由「协议档」给出，代码里不写死任何 UUID / 分包 / ACK 规则** ——
      目标设备是自研私有协议，包头长什么样、ACK 长什么样都还没给；猜错的后果是设备起不来。
      所以 `OtaProfile` 的每一项都来自界面，缺哪一项就**拒启动并说清缺哪一项**。
   ② **写入只发生在 Rust 侧**：前端只调 `ota_start` / `ota_status` / `ota_abort`，
      固件字节从不进 IPC —— 前端至今没有任何 `ble_write` 调用，`.walkthrough` 里那条
      「OTA 面板不许出现写入调用」的断言因此仍然成立（它守的是"谁在写"这件事）。
   ③ **不设整体超时**：OTA 是分钟级任务，整体超时会在快传完时把任务掐掉、白写一遍。
      只有**单片**的 ACK 超时（`ack_timeout_ms`），而且超时是重传、不是中止。
   ④ **ACK 走独立出口**（`OtaAckSink`），**绝不去 drain 前端轮询的 `notify_buf`** ——
      那条是单消费者队列，抢走就是"界面偶发丢通知"（评估文档 §4）。
   ⑤ **写之前先清过期的 ACK**：上一片多出来的通知若被当成这一片的 ACK，
      就会把"丢片"读成"成功"；清掉的条数记进 `ack_stale`（丢弃必须能被看出来）。
*/

/// ATT 头 3 字节：协议档给 0 时按 `MTU - 3` 自动算分包。
// btleplug 的类型别名原先只在 `fn main()` 里 `use` 过；阶段 1 的引擎放在模块级
// （纯净逻辑要能被无盘单测覆盖），所以这里再 use 一份 —— 不同作用域，不冲突。
use btleplug::api::{Characteristic as BtChar, Peripheral as PeripheralTrait, Service as BtService, WriteType};
use btleplug::platform::{Adapter as BtAdapter, Peripheral as BtPeripheral};

/// BLE 后端状态。**放在模块级**（原先在 `fn main()` 里）：OTA 引擎要在模块级拿到它，
/// 而且它本来就只是个数据容器，没有任何"必须先初始化什么"的顺序要求。
struct BleState {
    /// 系统里的**全部**蓝牙适配器（`ble_start_scan` 时刷新）。
    /// 以前只留第一个，导致"插在第二个适配器上的设备永远搜不到"。
    adapters: Mutex<Vec<BtAdapter>>,
    scanning: std::sync::atomic::AtomicBool,
    connected: Mutex<Option<BtPeripheral>>,
    /// 上次断开时保留的外设对象。
    /// btleplug 在 DeviceDisconnected 时会把它从适配器表里删掉，若直接丢弃，
    /// 重连就只能靠重新广播（要等设备恢复广播，常常 1~2 秒都扫不到）。
    /// WinRT 的 connect() 内部按地址重建连接、不依赖适配器表，所以留着它可秒连。
    last_peripheral: Mutex<Option<BtPeripheral>>,
    /// 已连接设备的地址（与 connected 同步维护）。
    /// 前端切换页面回来时靠它恢复连接态，关闭程序时靠它做主动断开。
    connected_addr: Mutex<Option<String>>,
    services: Mutex<Vec<BtService>>,
    notify_buf: std::sync::Arc<Mutex<std::collections::VecDeque<serde_json::Value>>>,
    /// 通知缓冲溢出被丢掉的条数。以前只是静默丢最旧的，用户完全不知道丢了数据。
    notify_dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// 通知循环是否在跑。用 Arc 是为了让循环结束时能自行复位 ——
    /// 断开会让通知流结束，若不复位则重连后再订阅不会起新循环（收不到通知）。
    notify_spawned: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// OTA 的 ACK 出口：**与 `notify_buf` 分开**（那条是前端轮询取走的单消费者队列，
    /// 抢走就是"界面偶发丢通知"）。通知循环会把原件同时投到这两处。
    ota_ack: OtaAckSink,
    /// 当前升级任务（同一时间只允许一个 —— 两条写入交错必然写坏固件）
    ota_run: Mutex<Option<OtaRun>>,
}

const OTA_ATT_HEADER_BYTES: u16 = 3;
/// 分包上限（协议档显式给值时也受它约束）
const OTA_CHUNK_MAX: u16 = 512;
/// 单片 ACK 等待上限
const OTA_ACK_TIMEOUT_MAX_MS: u64 = 60_000;
/// 片间延时上限
const OTA_DELAY_MAX_MS: u64 = 10_000;
/// 单片重传次数上限
const OTA_RETRY_MAX: u32 = 20;
/// 起始 / 结束帧长度上限（免得有人把整个固件粘进输入框）
const OTA_FRAME_MAX_BYTES: usize = 1024;
/// 等 ACK 的轮询间隔
const OTA_ACK_POLL_MS: u64 = 5;
/// ACK 队列上限（没人在取时的堆积上限；丢弃**记账**）
const OTA_ACK_QUEUE_MAX: usize = 256;

const OTA_ACK_MODE_WRITE_RESPONSE: &str = "write_response";
const OTA_ACK_MODE_NOTIFY: &str = "notify";
const OTA_ACK_MODE_NONE: &str = "none";

/// 协议档：设备侧私有协议的全部可变部分。**每一项都由用户在界面上填**，
/// 后端一个默认 UUID / 默认帧格式都不假设（只有"怎么写"的机制在这里）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct OtaProfile {
    /// 写入特征 UUID（4 位短号 / 128 位 / 带 `0x` 都认，比对前先归一化）
    write_uuid: String,
    /// 通知特征 UUID：`ack_mode = notify` 时必填
    notify_uuid: String,
    /// 分包大小（字节）。**0 = 自动 = MTU − 3**
    chunk_size: u16,
    /// 片间固定延时（ms）。ACK 模式为 `none` 时它就是唯一的节奏控制
    delay_ms: u64,
    /// `write_response`（默认，靠 GATT 写响应）/ `notify`（等设备通知）/ `none`
    ack_mode: String,
    /// 等一片 ACK 的上限（ms）。**这是单片超时，不是整体超时**
    ack_timeout_ms: u64,
    /// 单片重传次数（默认 3）。用完还失败 → 整个任务失败并保留现场
    retry: u32,
    /// 起始帧（HEX，可空 = 不发）。私有协议要"开始传输"命令时填这里
    start_hex: String,
    /// 结束帧（HEX，可空 = 未配置 → 传完不发任何东西，并在结果里说明）
    finish_hex: String,
}

impl Default for OtaProfile {
    fn default() -> Self {
        Self {
            write_uuid: String::new(),
            notify_uuid: String::new(),
            chunk_size: 0,
            delay_ms: 0,
            ack_mode: OTA_ACK_MODE_WRITE_RESPONSE.to_string(),
            ack_timeout_ms: 3000,
            retry: 3,
            start_hex: String::new(),
            finish_hex: String::new(),
        }
    }
}

/// UUID 相等判定：**两边都归一化**再比。理由见 AGENTS「BLE 主机方向」第 7 条 ⑤ ——
/// 阶段 0 真机事故就是拿完整 128 位字符串硬比，导致界面谎报"设备未提供 0x180A"。
fn ota_uuid_eq(a: &str, b: &str) -> bool {
    if a.trim().is_empty() || b.trim().is_empty() { return false; }
    ble_short_uuid(a) == ble_short_uuid(b)
}

/// 按 UUID 找特征（与真正写入时用的是**同一个**查找口径）。
/// 归一化比对由 `ota_uuid_eq` 负责 —— 别改回"完整 128 位字符串硬比"。
fn ota_find_char(services: &[BtService], uuid: &str) -> Option<BtChar> {
    if uuid.trim().is_empty() { return None; }
    for s in services {
        if let Some(c) = s.characteristics.iter().find(|c| ota_uuid_eq(&c.uuid.to_string(), uuid)) {
            return Some(c.clone());
        }
    }
    None
}

/// HEX 文本 → 字节。接受空格 / 冒号 / 连字符分隔（用户从别处粘过来常常带这些）。
/// **奇数长度一律拒**（宁可报错，也别把半字节猜成 0）。
fn ota_hex_bytes(s: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace() && *c != ':' && *c != '-' && *c != '_').collect();
    if cleaned.is_empty() { return Ok(Vec::new()); }
    if cleaned.len() % 2 != 0 {
        return Err(format!("HEX 长度为奇数（{} 个字符）：多半是少写了一位", cleaned.len()));
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).ok_or_else(|| format!("不是 HEX 字符：'{}'", bytes[i] as char))?;
        let lo = (bytes[i + 1] as char).to_digit(16).ok_or_else(|| format!("不是 HEX 字符：'{}'", bytes[i + 1] as char))?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Ok(out)
}

/// 校验协议档（纯函数，便于无盘单测）：**返回实际使用的分包大小**。
/// `has_char` 由调用方用真实服务树给（与真正写入时同一个查找函数 ——
/// 校验用一套、写的时候用另一套，迟早漂移）。
fn ota_profile_check(p: &OtaProfile, mtu: u16, has_char: &dyn Fn(&str) -> bool) -> Result<u16, String> {
    if p.write_uuid.trim().is_empty() {
        return Err("协议档里还没填「写入特征 UUID」".to_string());
    }
    if !has_char(&p.write_uuid) {
        return Err(format!("服务树里找不到写入特征 {}（先确认设备已连接，并核对 UUID）", p.write_uuid.trim()));
    }
    let mode = p.ack_mode.trim();
    if mode != OTA_ACK_MODE_WRITE_RESPONSE && mode != OTA_ACK_MODE_NOTIFY && mode != OTA_ACK_MODE_NONE {
        return Err(format!("ACK 方式只认 write_response / notify / none，收到的是「{mode}」"));
    }
    if mode == OTA_ACK_MODE_NOTIFY {
        if p.notify_uuid.trim().is_empty() {
            return Err("ACK 方式选了「等设备通知」，但没填通知特征 UUID".to_string());
        }
        if !has_char(&p.notify_uuid) {
            return Err(format!("服务树里找不到通知特征 {}（先确认设备已连接，并核对 UUID）", p.notify_uuid.trim()));
        }
        if p.ack_timeout_ms == 0 || p.ack_timeout_ms > OTA_ACK_TIMEOUT_MAX_MS {
            return Err(format!("单片 ACK 超时要落在 1 ~ {} ms", OTA_ACK_TIMEOUT_MAX_MS));
        }
    }
    if p.delay_ms > OTA_DELAY_MAX_MS {
        return Err(format!("片间延时不能超过 {} ms（OTA 是分钟级任务，别用延时当限速）", OTA_DELAY_MAX_MS));
    }
    if p.retry > OTA_RETRY_MAX {
        return Err(format!("单片重传次数不能超过 {}", OTA_RETRY_MAX));
    }
    let chunk = if p.chunk_size == 0 {
        if mtu == 0 {
            return Err("读不到本链路的 ATT MTU：分包大小请手工填（自动值 = MTU − 3）".to_string());
        }
        mtu.saturating_sub(OTA_ATT_HEADER_BYTES)
    } else {
        p.chunk_size
    };
    if chunk == 0 {
        return Err("分包大小算出来是 0：请手工填一个值".to_string());
    }
    if p.chunk_size > OTA_CHUNK_MAX {
        return Err(format!("分包 {} B 超过上限 {} B", p.chunk_size, OTA_CHUNK_MAX));
    }
    // MTU 读得到时，显式分包也要过一遍可写长度检查 —— 否则要写到第 1 片由设备报错才知道
    if p.chunk_size > 0 && mtu > 0 && chunk + OTA_ATT_HEADER_BYTES > mtu {
        return Err(format!(
            "分包 {} B 超过本链路可写长度（MTU {} − {} = {} B）",
            chunk, mtu, OTA_ATT_HEADER_BYTES, mtu.saturating_sub(OTA_ATT_HEADER_BYTES)
        ));
    }
    for (label, hex) in [("起始帧", &p.start_hex), ("结束帧", &p.finish_hex)] {
        let bytes = ota_hex_bytes(hex).map_err(|e| format!("{label}：{e}"))?;
        if bytes.len() > OTA_FRAME_MAX_BYTES {
            return Err(format!("{label} {} B 超过上限 {} B", bytes.len(), OTA_FRAME_MAX_BYTES));
        }
    }
    Ok(chunk)
}

/// 第 `i` 片在固件里的 (偏移, 长度)。纯函数 —— 整除 / 余数 / 末片 / 越界全靠单测钉住。
fn ota_chunk_span(i: usize, total: usize, chunk: usize) -> Option<(usize, usize)> {
    if chunk == 0 || total == 0 { return None; }
    let off = i.checked_mul(chunk)?;
    if off >= total { return None; }
    Some((off, std::cmp::min(chunk, total - off)))
}

fn ota_chunk_count(total: usize, chunk: usize) -> usize {
    if chunk == 0 || total == 0 { return 0; }
    total.div_ceil(chunk)
}

/// 等一片 ACK 的结果（纯枚举，便于把"重传还是放弃"抽成纯函数测）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum OtaAckOutcome { Got, Timeout, Cancelled }

/// 下一步动作
#[derive(Debug, PartialEq)]
enum OtaStep { Next, Retry, Fail }

/// 写失败之后：还有重传额度就重传，否则**失败**（不静默跳过 —— 跳一片 = 设备上少一段代码）
fn ota_step_write_err(attempt: u32, retry: u32) -> OtaStep {
    if attempt < retry { OtaStep::Retry } else { OtaStep::Fail }
}

/// 等 ACK 之后：Got → 下一片；Timeout → 重传/失败；Cancelled 交给外层判取消。
fn ota_step_ack(outcome: OtaAckOutcome, attempt: u32, retry: u32) -> OtaStep {
    match outcome {
        OtaAckOutcome::Got => OtaStep::Next,
        OtaAckOutcome::Cancelled => OtaStep::Fail,
        OtaAckOutcome::Timeout => if attempt < retry { OtaStep::Retry } else { OtaStep::Fail },
    }
}

/// 速率（字节/秒）。elapsed 为 0 时回 0，别除零。
fn ota_rate_bps(sent: u64, elapsed_ms: u64) -> u64 {
    if elapsed_ms == 0 { return 0; }
    sent.saturating_mul(1000) / elapsed_ms
}

fn ota_pct(sent: u64, total: u64) -> u32 {
    if total == 0 { return 0; }
    ((sent.min(total).saturating_mul(100)) / total) as u32
}

/// 预估剩余时间（ms）：还没开始发/已经发完时给 `None`（别拿 0 冒充"马上好"）。
fn ota_eta_ms(sent: u64, total: u64, elapsed_ms: u64) -> Option<u64> {
    if sent == 0 || total == 0 || sent >= total || elapsed_ms == 0 { return None; }
    let remain = total - sent;
    Some((remain.saturating_mul(elapsed_ms)) / sent)
}

/// OTA ACK 的**独立出口**。`active` 为假时不收（免得平时白堆一队列通知）。
#[derive(Clone, Default)]
struct OtaAckSink {
    buf: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    active: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl OtaAckSink {
    fn push(&self, v: Vec<u8>) {
        let mut b = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        while b.len() >= OTA_ACK_QUEUE_MAX {
            b.pop_front();
            self.dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        b.push_back(v);
    }
    /// 取一条（没有就 None）
    fn pop(&self) -> Option<Vec<u8>> {
        self.buf.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
    }
    fn clear(&self) {
        self.buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    /// 清掉过期 ACK 并返回条数（**记账**，见文件头 ⑤）
    fn drain_stale(&self) -> u64 {
        let mut b = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        let n = b.len() as u64;
        b.clear();
        n
    }
}

/// 传输进度快照（含给界面看的计数）。`started` 不参与序列化，只用来算速率。
#[derive(Clone)]
struct OtaStatus {
    state: String,
    sent_bytes: u64,
    total_bytes: u64,
    chunks_sent: u64,
    chunks_total: u64,
    offset: usize,
    chunk: u16,
    mtu: u16,
    retries: u64,
    acks: u64,
    ack_stale: u64,
    ack_timeouts: u64,
    /// 设备实际回的前 3 条 ACK 原文（协议未知时，这是最有用的线索）
    recent_acks: Vec<String>,
    start_frame_sent: bool,
    finish_frame_sent: bool,
    finish_configured: bool,
    note: Option<String>,
    error: Option<String>,
    started: Option<std::time::Instant>,
    finished_elapsed_ms: Option<u64>,
}

impl Default for OtaStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            sent_bytes: 0,
            total_bytes: 0,
            chunks_sent: 0,
            chunks_total: 0,
            offset: 0,
            chunk: 0,
            mtu: 0,
            retries: 0,
            acks: 0,
            ack_stale: 0,
            ack_timeouts: 0,
            recent_acks: Vec::new(),
            start_frame_sent: false,
            finish_frame_sent: false,
            finish_configured: false,
            note: None,
            error: None,
            started: None,
            finished_elapsed_ms: None,
        }
    }
}

/// 一次升级任务（已被 `ota_start` 起在后台）。字段都是 `Arc`，克隆便宜 ——
/// `ota_status` 读快照时不会持锁等整个任务。
#[derive(Clone)]
struct OtaRun {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    status: std::sync::Arc<std::sync::Mutex<OtaStatus>>,
}

impl OtaRun {
    fn new(chunk: u16, mtu: u16) -> Self {
        Self {
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            status: std::sync::Arc::new(std::sync::Mutex::new(OtaStatus { chunk, mtu, ..Default::default() })),
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn ota_update(run: &OtaRun, f: impl FnOnce(&mut OtaStatus)) {
    let mut s = run.status.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut s);
}

/// 落终态：state + 错误原因 + 耗时。**每条返回路径都要落一个终态**，
/// 让界面上的进度条永远有个结论（停在"传输中"就是撒谎）。
fn ota_finish(run: &OtaRun, state: &str, error: Option<String>) {
    ota_update(run, |s| {
        s.state = state.to_string();
        s.error = error;
        s.finished_elapsed_ms = s.started.map(|t| t.elapsed().as_millis() as u64);
    });
}

fn ota_elapsed_ms(s: &OtaStatus) -> u64 {
    if let Some(t) = s.started {
        if s.finished_elapsed_ms.is_none() { return t.elapsed().as_millis() as u64; }
    }
    s.finished_elapsed_ms.unwrap_or(0)
}

fn ota_status_json(run: &OtaRun, ack_dropped: u64) -> serde_json::Value {
    let s = { run.status.lock().unwrap_or_else(|e| e.into_inner()).clone() };
    let elapsed = ota_elapsed_ms(&s);
    json!({
        "state": s.state,
        "sentBytes": s.sent_bytes,
        "totalBytes": s.total_bytes,
        "pct": ota_pct(s.sent_bytes, s.total_bytes),
        "chunksSent": s.chunks_sent,
        "chunksTotal": s.chunks_total,
        "offset": s.offset,
        "chunk": s.chunk,
        "mtu": s.mtu,
        "retries": s.retries,
        "acks": s.acks,
        "ackStale": s.ack_stale,
        "ackTimeouts": s.ack_timeouts,
        "ackDropped": ack_dropped,
        "recentAcks": s.recent_acks,
        "startFrameSent": s.start_frame_sent,
        "finishFrameSent": s.finish_frame_sent,
        "finishConfigured": s.finish_configured,
        "elapsedMs": elapsed,
        "rateBps": ota_rate_bps(s.sent_bytes, elapsed),
        "etaMs": ota_eta_ms(s.sent_bytes, s.total_bytes, elapsed),
        "note": s.note,
        "error": s.error,
    })
}

/// 等一片 ACK：拿到 → Got(原文)；到点 → Timeout；中途被取消 → Cancelled。
/// ⚠️ **阶段 1 里"任何一条来自通知特征的数据"都算这一片的 ACK** ——
/// 设备侧的 ACK 报文格式还没给，所以**不编一个匹配规则**（编错会把丢片读成成功）。
/// 设备若会发无关通知，这里就可能误判；原文会记进 `recent_acks` 让它可见，
/// 协议到位后再补真正的匹配。这是本阶段已知的、写在文档里的取舍。
async fn ota_wait_ack(sink: &OtaAckSink, timeout_ms: u64, run: &OtaRun) -> (OtaAckOutcome, Option<Vec<u8>>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1));
    loop {
        if let Some(v) = sink.pop() { return (OtaAckOutcome::Got, Some(v)); }
        if run.cancelled() { return (OtaAckOutcome::Cancelled, None); }
        if std::time::Instant::now() >= deadline { return (OtaAckOutcome::Timeout, None); }
        tokio::time::sleep(std::time::Duration::from_millis(OTA_ACK_POLL_MS)).await;
    }
}

struct OtaTaskArgs {
    periph: BtPeripheral,
    write_char: BtChar,
    data: Vec<u8>,
    profile: OtaProfile,
    chunk: u16,
    start_frame: Vec<u8>,
    finish_frame: Vec<u8>,
    ack_sink: OtaAckSink,
    run: OtaRun,
}

async fn ota_run_task(args: OtaTaskArgs) {
    let sink = args.ack_sink.clone();
    let run = args.run.clone();
    ota_task_body(args).await;
    // 收尾：无论走哪条路径返回，都要把 ACK 出口关掉并清干净 ——
    // 留着 `active` 会让通知一直往没人取的队列里堆。
    sink.active.store(false, std::sync::atomic::Ordering::Relaxed);
    sink.clear();
    // 兜底：body 里每条路径都会落终态；万一漏了，就如实说"任务异常结束"，
    // 绝不把进度条永久停在"传输中"。
    let st = run.status.lock().unwrap_or_else(|e| e.into_inner()).state.clone();
    if st == "sending" || st == "finishing" {
        ota_finish(&run, "failed", Some("任务异常结束（没有落终态）".to_string()));
    }
}

async fn ota_task_body(args: OtaTaskArgs) {
    let OtaTaskArgs { periph, write_char, data, profile, chunk, start_frame, finish_frame, ack_sink, run } = args;
    let total = data.len();
    let chunk_us = chunk as usize;
    let chunks_total = ota_chunk_count(total, chunk_us);
    // 写响应模式靠 ATT 响应当确认；notify / none 只能用"无响应写"（否则每片都白等一次响应）
    let wt = if profile.ack_mode == OTA_ACK_MODE_WRITE_RESPONSE { WriteType::WithResponse } else { WriteType::WithoutResponse };
    ota_update(&run, |s| {
        s.state = "sending".to_string();
        s.total_bytes = total as u64;
        s.chunks_total = chunks_total as u64;
        s.finish_configured = !finish_frame.is_empty();
        s.started = Some(std::time::Instant::now());
    });

    if !start_frame.is_empty() {
        if let Err(e) = periph.write(&write_char, &start_frame, wt).await {
            ota_finish(&run, "failed", Some(format!("起始帧写入失败：{e}")));
            return;
        }
        ota_update(&run, |s| s.start_frame_sent = true);
    }

    for i in 0..chunks_total {
        if run.cancelled() { ota_finish(&run, "aborted", None); return; }
        let Some((off, len)) = ota_chunk_span(i, total, chunk_us) else {
            ota_finish(&run, "failed", Some(format!("分包计算异常：第 {} 片越界", i + 1)));
            return;
        };
        // 写之前清掉过期 ACK（见文件头 ⑤）：上一片多出来的通知若被当成这一片的 ACK，
        // 就会把"丢片"读成"成功"。
        let stale = ack_sink.drain_stale();
        if stale > 0 { ota_update(&run, |s| s.ack_stale += stale); }
        let mut attempt: u32 = 0;
        loop {
            match periph.write(&write_char, &data[off..off + len], wt).await {
                Ok(()) => {}
                Err(e) => {
                    let step = ota_step_write_err(attempt, profile.retry);
                    ota_update(&run, |s| s.retries += 1);
                    if step == OtaStep::Retry {
                        attempt += 1;
                        continue;
                    }
                    ota_finish(&run, "failed", Some(format!(
                        "第 {}/{} 片写入失败（已重传 {} 次）：{e}", i + 1, chunks_total, attempt
                    )));
                    return;
                }
            }
            if profile.ack_mode != OTA_ACK_MODE_NOTIFY { break; }
            let (outcome, payload) = ota_wait_ack(&ack_sink, profile.ack_timeout_ms, &run).await;
            if let Some(pl) = payload {
                let hex = ble_hex(&pl);
                ota_update(&run, |s| {
                    s.acks += 1;
                    if s.recent_acks.len() < 3 { s.recent_acks.push(hex); }
                });
            }
            if outcome == OtaAckOutcome::Cancelled || run.cancelled() {
                ota_finish(&run, "aborted", None);
                return;
            }
            match ota_step_ack(outcome, attempt, profile.retry) {
                OtaStep::Next => break,
                OtaStep::Retry => {
                    attempt += 1;
                    ota_update(&run, |s| { s.retries += 1; s.ack_timeouts += 1; });
                    continue;
                }
                OtaStep::Fail => {
                    ota_update(&run, |s| s.ack_timeouts += 1);
                    ota_finish(&run, "failed", Some(format!(
                        "第 {}/{} 片等 ACK 超时（{} ms，已重传 {} 次）", i + 1, chunks_total, profile.ack_timeout_ms, attempt
                    )));
                    return;
                }
            }
        }
        ota_update(&run, |s| {
            s.sent_bytes += len as u64;
            s.chunks_sent += 1;
            s.offset = off + len;
        });
        if profile.delay_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(profile.delay_ms)).await;
        }
    }

    if !finish_frame.is_empty() {
        ota_update(&run, |s| s.state = "finishing".to_string());
        if let Err(e) = periph.write(&write_char, &finish_frame, wt).await {
            ota_finish(&run, "failed", Some(format!("结束帧写入失败：{e}")));
            return;
        }
        ota_update(&run, |s| s.finish_frame_sent = true);
    }
    if finish_frame.is_empty() {
        ota_update(&run, |s| {
            s.note = Some("结束动作未配置：数据已全部发出，但没发任何结束帧 —— 设备多半不会自己生效".to_string());
        });
    }
    ota_finish(&run, "done", None);
}

async fn ble_notify_loop(
    peripheral: BtPeripheral,
    buf: std::sync::Arc<Mutex<std::collections::VecDeque<serde_json::Value>>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ack: OtaAckSink,
) {
    use futures::StreamExt;
    /// 通知缓冲上限：前端每 250ms 轮询取走（drain），正常远到不了这个量。
    /// 但前端若停止轮询（切到别的页面、或自身异常），通知会在这里无限堆积 ——
    /// 加上限后丢最旧的，内存不会随设备持续上报而线性增长。
    /// **丢弃要记账**：静默丢数据会让人以为"设备就没发那么多"。
    const NOTIFY_BUF_MAX: usize = 2000;
    if let Ok(mut stream) = peripheral.notifications().await {
        while let Some(n) = stream.next().await {
            let hex = ble_hex(&n.value);
            // 生产端旁路：BLE 通知是"前端轮询取走的单消费者队列"，所以只能在**产生处**复制一份，
            // 不能去 drain 队列（那会把界面要的数据抢走）。
            crate::mcp::loghub::hub().push(
                "ble:rx",
                crate::mcp::loghub::LEVEL_INFO,
                crate::mcp::loghub::DIR_RX,
                &format!("{} · {} = {}", n.service_uuid, n.uuid, hex),
                n.value.len() as u32,
            );
            let item = json!({
                "uuid": n.uuid.to_string(),
                "service_uuid": n.service_uuid.to_string(),
                "value_hex": hex,
            });
            // OTA 的 ACK 走**独立出口**（与上面那条前端轮询队列分开，见 OtaAckSink）：
            // 只有在真的有升级任务时才投，平时不多堆一份。
            if ack.active.load(std::sync::atomic::Ordering::Relaxed) {
                ack.push(n.value.clone());
            }
            {
                // 锁中毒也照常写（`unwrap_or_else(into_inner)`）：写成 `if let Ok(..)` 会把一次中毒
                // 变成"静默丢一条**且不计入 dropped**" —— 与"丢弃要记账"的纪律相悖
                // （2026-09 审计发现；同一函数的其它锁都用了 into_inner）。
                let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                while b.len() >= NOTIFY_BUF_MAX {
                    b.pop_front();
                    dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                b.push_back(item);
            }
        }
    }
}

/// 起通知循环（**只有一个出口**）。`ble_subscribe`（用户点订阅）与 OTA 的 notify 模式共用 ——
/// 两条路径各自 spawn 会变成两个消费者抢同一份通知流，那正是"偶发等不到 ACK"的成因之一。
/// 已经在跑就什么都不做（`notify_spawned` 由循环结束时自行复位）。
fn ble_spawn_notify_loop(peripheral: &BtPeripheral, state: &BleState) {
    let flag = state.notify_spawned.clone();
    if flag.swap(true, std::sync::atomic::Ordering::Relaxed) { return; }
    let p = peripheral.clone();
    let buf = state.notify_buf.clone();
    let dropped = state.notify_dropped.clone();
    let ack = state.ota_ack.clone();
    tauri::async_runtime::spawn(async move {
        ble_notify_loop(p, buf, dropped, ack).await;
        // 通知流结束（断开连接会走到这里）：复位标志，下次订阅才能重新起循环
        flag.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

/// 起升级。**这是本项目唯一的固件写入入口**，也是 MCP 侧将来唯一的危险动作。
///
/// 校验顺序是刻意的：路径白名单 → 连接 → 协议档 → 特征真的在服务树里 → 文件大小 → 读到内存。
/// 任何一步不过就**什么都不发**（半成品写入 = 变砖）。
#[tauri::command]
async fn ota_start(
    state: tauri::State<'_, BleState>,
    path: String,
    profile_json: String,
) -> Result<serde_json::Value, String> {
    if !ota_firmware_allowed(&path) {
        return Err("这个路径不是你在文件框里选过的，已拒绝读取".to_string());
    }
    let periph = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接设备")?;
    let profile: OtaProfile = serde_json::from_str(&profile_json).map_err(|e| format!("协议档解析失败：{e}"))?;
    let mtu = periph.mtu();
    // 校验用的查找口径必须与写入时一致（都用 ota_find_char）
    let (write_char, notify_char, svc_dump) = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        let wc = ota_find_char(&svcs, &profile.write_uuid);
        let nc = ota_find_char(&svcs, &profile.notify_uuid);
        let dump: Vec<String> = svcs.iter()
            .flat_map(|s| s.characteristics.iter().map(|c| ble_short_uuid(&c.uuid.to_string())))
            .collect();
        (wc, nc, dump)
    };
    let has = |u: &str| svc_dump.iter().any(|x| x == &ble_short_uuid(u));
    // 服务树是空的 → **别说"找不到这个特征"**：那是两件事（阶段 0 的三态纪律，
    // 见 AGENTS「BLE 主机方向」第 7 条 ⑤）。这时用户该做的是重连，不是去改 UUID。
    if svc_dump.is_empty() {
        return Err("还没拿到 GATT 服务树：先断开重连一次再试".to_string());
    }
    let chunk = ota_profile_check(&profile, mtu, &has)?;
    let write_char = write_char.ok_or_else(|| format!("服务树里找不到写入特征 {}", profile.write_uuid.trim()))?;
    if profile.ack_mode == OTA_ACK_MODE_NOTIFY && notify_char.is_none() {
        return Err(format!("服务树里找不到通知特征 {}", profile.notify_uuid.trim()));
    }

    // 同一时间只允许一个任务（两条写入交错 = 固件必然写坏）
    {
        let cur = state.ota_run.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(r) = cur {
            let st = r.status.lock().unwrap_or_else(|e| e.into_inner()).state.clone();
            if st == "sending" || st == "finishing" {
                return Err("已经有一个升级在进行中：先等它结束，或点「中止」".to_string());
            }
        }
    }

    // 大小在读之前判（阶段 0 的纪律照旧），然后才整块读进内存
    let meta = std::fs::metadata(&path).map_err(|e| format!("读不到文件信息：{e}"))?;
    ota_check_size(meta.len())?;
    let data = std::fs::read(&path).map_err(|e| format!("读文件失败：{e}"))?;
    if data.is_empty() { return Err("固件是空文件".to_string()); }

    let start_frame = ota_hex_bytes(&profile.start_hex)?;
    let finish_frame = ota_hex_bytes(&profile.finish_hex)?;
    let run = OtaRun::new(chunk, mtu);
    let ack_sink = state.ota_ack.clone();
    // 起任务前清干净：上一次升级残留的通知不能被当成这一片的 ACK
    ack_sink.clear();
    ack_sink.dropped.store(0, std::sync::atomic::Ordering::Relaxed);

    // notify 模式要先把通知订阅上，否则一片 ACK 都等不到（等满超时才发现，白费几分钟）
    if profile.ack_mode == OTA_ACK_MODE_NOTIFY {
        if let Some(nc) = notify_char.clone() {
            periph.subscribe(&nc).await.map_err(|e| format!("订阅通知特征失败：{e}"))?;
            ble_spawn_notify_loop(&periph, &state);
        }
    }
    ack_sink.active.store(true, std::sync::atomic::Ordering::Relaxed);
    *state.ota_run.lock().unwrap_or_else(|e| e.into_inner()) = Some(run.clone());

    let total = data.len();
    let chunks = ota_chunk_count(total, chunk as usize);
    tauri::async_runtime::spawn(ota_run_task(OtaTaskArgs {
        periph,
        write_char,
        data,
        profile,
        chunk,
        start_frame,
        finish_frame,
        ack_sink,
        run,
    }));
    Ok(json!({
        "state": "sending",
        "mtu": mtu,
        "chunk": chunk,
        "totalBytes": total,
        "chunksTotal": chunks,
    }))
}

/// 读进度快照。前端在升级期间每 250ms 调一次（与 BLE 通知轮询同一套节奏）。
#[tauri::command]
async fn ota_status(state: tauri::State<'_, BleState>) -> Result<serde_json::Value, String> {
    let dropped = state.ota_ack.dropped.load(std::sync::atomic::Ordering::Relaxed);
    let run = state.ota_run.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match run {
        Some(r) => Ok(ota_status_json(&r, dropped)),
        None => Ok(json!({
            "state": "idle",
            "sentBytes": 0, "totalBytes": 0, "pct": 0,
            "chunksSent": 0, "chunksTotal": 0,
            "ackDropped": dropped,
        })),
    }
}

/// 中止。**已写入设备的那部分无法撤回**（这是升级本身的语义，不是我们的实现问题），
/// 所以界面上的文案要写清"中止 ≠ 回滚"。
#[tauri::command]
async fn ota_abort(state: tauri::State<'_, BleState>) -> Result<serde_json::Value, String> {
    let run = state.ota_run.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(r) = run else {
        return Ok(json!({ "aborted": false, "reason": "没有正在进行的升级" }));
    };
    r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let st = r.status.lock().unwrap_or_else(|e| e.into_inner()).state.clone();
    Ok(json!({ "aborted": true, "state": st, "sentBytes": r.status.lock().unwrap_or_else(|e| e.into_inner()).sent_bytes }))
}

#[cfg(test)]
mod ota_engine_tests {
    use super::*;

    fn prof() -> OtaProfile {
        OtaProfile { write_uuid: "FFE1".to_string(), ..Default::default() }
    }

    // ---- 分包数学：边界全靠这里钉住（写错一片 = 设备上少一段代码）----
    #[test]
    fn chunk_span_covers_the_file_exactly() {
        // 整除：3 片，每片 4
        assert_eq!(ota_chunk_span(0, 12, 4), Some((0, 4)));
        assert_eq!(ota_chunk_span(2, 12, 4), Some((8, 4)));
        assert_eq!(ota_chunk_span(3, 12, 4), None, "越界不能再给片");
        // 余数：末片短一截
        assert_eq!(ota_chunk_count(13, 4), 4);
        assert_eq!(ota_chunk_span(3, 13, 4), Some((12, 1)));
        // 一片装得下
        assert_eq!(ota_chunk_count(3, 20), 1);
        assert_eq!(ota_chunk_span(0, 3, 20), Some((0, 3)));
        // 空固件 / 零分包：没有片，别返回 (0,0) 那种"看起来能写"的东西
        assert_eq!(ota_chunk_span(0, 0, 4), None);
        assert_eq!(ota_chunk_count(0, 4), 0);
        assert_eq!(ota_chunk_span(0, 12, 0), None);
        assert_eq!(ota_chunk_count(12, 0), 0);
    }

    #[test]
    fn walk_all_chunks_reconstructs_the_whole_file() {
        for (total, chunk) in [(1usize, 1usize), (100, 20), (101, 20), (999, 7), (8 * 1024 * 1024, 244)] {
            let n = ota_chunk_count(total, chunk);
            let mut seen = 0usize;
            for i in 0..n {
                let (off, len) = ota_chunk_span(i, total, chunk).expect("片必须都在范围内");
                assert_eq!(off, seen, "片必须首尾相接、不留缝（total={total} chunk={chunk}）");
                assert!(len > 0 && len <= chunk, "片长必须在 (0, chunk] 内");
                seen += len;
            }
            assert_eq!(seen, total, "所有片加起来必须正好是文件长度");
            assert_eq!(ota_chunk_span(n, total, chunk), None, "最后一片之后就没有了");
        }
    }

    // ---- 协议档校验：缺什么说什么，别让用户猜 ----
    #[test]
    fn profile_check_requires_a_real_write_characteristic() {
        let has = |u: &str| ota_uuid_eq(u, "FFE1");
        let e = ota_profile_check(&OtaProfile::default(), 23, &has).unwrap_err();
        assert!(e.contains("写入特征 UUID"), "{e}");
        let mut p = prof();
        p.write_uuid = "FFE2".to_string();
        let e = ota_profile_check(&p, 23, &has).unwrap_err();
        assert!(e.contains("找不到写入特征"), "{e}");
        // 短号 / 完整 128 位 / 带 0x 三种写法都要认（阶段 0 的老事故）
        for spelled in ["FFE1", "ffe1", "0xFFE1", "0000ffe1-0000-1000-8000-00805f9b34fb"] {
            let mut p2 = prof();
            p2.write_uuid = spelled.to_string();
            assert!(ota_profile_check(&p2, 23, &has).is_ok(), "{spelled} 应该认得出来");
        }
    }

    #[test]
    fn profile_check_resolves_auto_chunk_from_mtu() {
        let has = |u: &str| ota_uuid_eq(u, "FFE1");
        let p = prof();
        assert_eq!(ota_profile_check(&p, 23, &has).unwrap(), 20, "MTU 23 → 自动 20");
        assert_eq!(ota_profile_check(&p, 247, &has).unwrap(), 244, "MTU 247 → 自动 244");
        // 读不到 MTU 时不许"猜一个 20" —— 让用户手工填
        let e = ota_profile_check(&p, 0, &has).unwrap_err();
        assert!(e.contains("MTU"), "{e}");
        let mut p1 = prof();
        p1.chunk_size = 20;
        assert_eq!(ota_profile_check(&p1, 0, &has).unwrap(), 20, "显式分包在 MTU 未知时放行");
    }

    #[test]
    fn profile_check_rejects_oversized_chunk_and_params() {
        let has = |u: &str| ota_uuid_eq(u, "FFE1");
        let mut p = prof();
        p.chunk_size = 200;
        let e = ota_profile_check(&p, 23, &has).unwrap_err();
        assert!(e.contains("超过本链路可写长度"), "{e}");
        p.chunk_size = OTA_CHUNK_MAX + 1;
        assert!(ota_profile_check(&p, 2000, &has).unwrap_err().contains("超过上限"));
        p.chunk_size = 0;
        p.delay_ms = OTA_DELAY_MAX_MS + 1;
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("片间延时"));
        p.delay_ms = 0;
        p.retry = OTA_RETRY_MAX + 1;
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("重传"));
        p.retry = 3;
        p.ack_mode = "whatever".to_string();
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("ACK 方式"));
    }

    #[test]
    fn profile_check_notify_mode_needs_the_notify_characteristic() {
        let has = |u: &str| ota_uuid_eq(u, "FFE1");
        let mut p = prof();
        p.ack_mode = OTA_ACK_MODE_NOTIFY.to_string();
        let e = ota_profile_check(&p, 247, &has).unwrap_err();
        assert!(e.contains("通知特征 UUID"), "{e}");
        p.notify_uuid = "FFE2".to_string();
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("找不到通知特征"));
        p.notify_uuid = "FFE1".to_string();
        p.ack_timeout_ms = 0;
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("超时"));
        p.ack_timeout_ms = OTA_ACK_TIMEOUT_MAX_MS + 1;
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("超时"));
        p.ack_timeout_ms = 3000;
        assert!(ota_profile_check(&p, 247, &has).is_ok());
    }

    #[test]
    fn profile_frames_are_hex_checked_not_guessed() {
        assert_eq!(ota_hex_bytes("").unwrap(), Vec::<u8>::new());
        assert_eq!(ota_hex_bytes("AA BB").unwrap(), vec![0xAA, 0xBB]);
        assert_eq!(ota_hex_bytes("aa:bb-cc_dd").unwrap(), vec![0xAA, 0xBB, 0xCC, 0xDD]);
        // 奇数长度 / 非 HEX：**报错**，不静默丢半字节
        assert!(ota_hex_bytes("AAB").unwrap_err().contains("奇数"));
        assert!(ota_hex_bytes("ZZ").unwrap_err().contains("不是 HEX"));
        let has = |u: &str| ota_uuid_eq(u, "FFE1");
        let mut p = prof();
        p.finish_hex = "AAB".to_string();
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("结束帧"));
        p.finish_hex = "AA".repeat(OTA_FRAME_MAX_BYTES + 1);
        assert!(ota_profile_check(&p, 247, &has).unwrap_err().contains("超过上限"));
        p.finish_hex = "AA BB".to_string();
        assert!(ota_profile_check(&p, 247, &has).is_ok());
    }

    // ---- 重传 / 放弃：边界（retry=0 时第一次失败就得放弃）----
    #[test]
    fn retry_stops_exactly_at_the_budget() {
        assert_eq!(ota_step_write_err(0, 0), OtaStep::Fail, "没有重传额度：第一次失败就放弃");
        assert_eq!(ota_step_write_err(0, 1), OtaStep::Retry);
        assert_eq!(ota_step_write_err(1, 1), OtaStep::Fail, "用完额度必须放弃，不能无限重传");
        assert_eq!(ota_step_ack(OtaAckOutcome::Got, 0, 0), OtaStep::Next);
        assert_eq!(ota_step_ack(OtaAckOutcome::Timeout, 0, 2), OtaStep::Retry);
        assert_eq!(ota_step_ack(OtaAckOutcome::Timeout, 2, 2), OtaStep::Fail);
        assert_eq!(ota_step_ack(OtaAckOutcome::Cancelled, 0, 5), OtaStep::Fail, "取消不算重传理由");
    }

    #[test]
    fn rate_pct_and_eta_do_not_divide_by_zero() {
        assert_eq!(ota_rate_bps(1000, 1000), 1000);
        assert_eq!(ota_rate_bps(1000, 0), 0);
        assert_eq!(ota_pct(0, 100), 0);
        assert_eq!(ota_pct(50, 100), 50);
        assert_eq!(ota_pct(100, 100), 100);
        assert_eq!(ota_pct(5, 0), 0);
        assert_eq!(ota_pct(200, 100), 100, "超过总量也只显示 100%");
        assert_eq!(ota_eta_ms(0, 100, 500), None, "还没发就别给 ETA");
        assert_eq!(ota_eta_ms(100, 100, 500), None, "发完了没有 ETA");
        assert_eq!(ota_eta_ms(50, 100, 1000), Some(1000));
    }

    #[test]
    fn wait_ack_sees_the_separate_sink_only() {
        let sink = OtaAckSink::default();
        assert_eq!(sink.pop(), None);
        sink.push(vec![1, 2, 3]);
        assert_eq!(sink.pop(), Some(vec![1, 2, 3]));
        // 队列有界 + **丢弃记账**（静默丢会让人以为"设备就没回"）
        for i in 0..(OTA_ACK_QUEUE_MAX + 10) { sink.push(vec![i as u8]); }
        assert_eq!(sink.buf.lock().unwrap().len(), OTA_ACK_QUEUE_MAX);
        assert_eq!(sink.dropped.load(std::sync::atomic::Ordering::Relaxed), 10);
        // 清过期 ACK 要能被数出来（写之前那一步）
        assert_eq!(sink.drain_stale(), OTA_ACK_QUEUE_MAX as u64);
        assert_eq!(sink.drain_stale(), 0);
    }

    #[test]
    fn status_json_is_honest_about_counters_and_notes() {
        let run = OtaRun::new(244, 247);
        ota_update(&run, |s| {
            s.state = "sending".to_string();
            s.total_bytes = 1000;
            s.sent_bytes = 250;
            s.chunks_total = 5;
            s.chunks_sent = 2;
            s.retries = 1;
            s.ack_stale = 3;
            s.started = Some(std::time::Instant::now());
        });
        let v = ota_status_json(&run, 7);
        assert_eq!(v["state"], json!("sending"));
        assert_eq!(v["pct"], json!(25));
        assert_eq!(v["chunk"], json!(244));
        assert_eq!(v["mtu"], json!(247));
        assert_eq!(v["ackStale"], json!(3), "清掉多少过期 ACK 必须看得见");
        assert_eq!(v["ackDropped"], json!(7));
        assert_eq!(v["finishConfigured"], json!(false), "没配结束帧就要如实说没配");
        // 落终态后：错误原因与耗时都要在
        ota_finish(&run, "failed", Some("第 3/5 片写入失败：timeout".to_string()));
        let v2 = ota_status_json(&run, 0);
        assert_eq!(v2["state"], json!("failed"));
        assert!(v2["error"].as_str().unwrap().contains("第 3/5 片"));
        assert!(v2["elapsedMs"].is_u64());
    }

    /// 阶段 1 **不许**有整体超时：一旦有人加一个全局 deadline，这条会 fail，
    /// 逼他先想清"OTA 是分钟级任务"这件事（评估文档 §1.3）。
    #[test]
    fn there_is_no_overall_timeout_constant() {
        let src = include_str!("main.rs");
        let block = src.split("/* ===== BLE OTA 阶段 1").nth(1).unwrap_or("");
        let block = block.split("mod ota_engine_tests").next().unwrap_or("");
        assert!(!block.contains("OTA_TOTAL_TIMEOUT"), "OTA 不能有整体超时");
        assert!(!block.contains("timeout(Duration::from_secs(60)"), "别用 tokio::time::timeout 包整个任务");
        assert!(block.contains("ack_timeout_ms"), "只有单片 ACK 超时");
    }

    /// ACK 出口必须是**独立队列**：这条守着"绝不去 drain 前端轮询的 notify_buf"。
    /// ⚠️ 判据只覆盖**引擎那一段**（到 `ble_notify_loop` 为止）—— 通知循环本身当然要写
    /// `notify_buf`（它是生产端）。而且**只扫"怎么用它"的那两种写法**，不扫裸词：
    /// 本段的注释里就写着"绝不去 drain 前端轮询的 notify_buf"，扫裸词等于让断言自相矛盾。
    #[test]
    fn ack_outlet_is_separate_from_the_frontend_queue() {
        let src = include_str!("main.rs");
        let block = src.split("/* ===== BLE OTA 阶段 1").nth(1).unwrap_or("");
        assert!(block.contains("async fn ble_notify_loop"), "通知循环要在同一段里（扫得到才说明切分点没漂）");
        let engine = block.split("async fn ble_notify_loop").next().unwrap_or("");
        assert!(engine.contains("OtaAckSink"), "要有独立的 ACK 出口");
        // 引擎碰前端那条队列的两种写法，一个都不许出现
        assert!(!engine.contains("state.notify_buf"), "OTA 引擎不许访问前端轮询的通知队列");
        assert!(!engine.contains("notify_buf.lock"), "OTA 引擎不许锁前端那条队列");
        // 通知循环那一侧：只往独立出口**追加**一份，绝不从任何队列里抢条
        assert!(block.contains("ack.push(n.value.clone())"), "通知必须同时投进 ACK 出口");
        assert!(engine.contains("sink.pop()"), "引擎应从独立出口取 ACK");
        assert!(engine.contains("fn pop(&self)"), "出口要自带取条方法（别去动别人的队列）");
    }
}

fn main() {
    // 初始化错误上报通道
    init_error_reporter();

    // 设置 panic hook，捕获 panic 并上报（Debug/Release 均生效）
    set_panic_hook();

    // Sentry 初始化仅在 Release 模式且启用 sentry feature
    #[cfg(feature = "sentry")]
    let _sentry_guard = if cfg!(not(debug_assertions)) {
        let dsn = std::env::var("SENTRY_DSN").unwrap_or_default();
        if !dsn.is_empty() {
            Some(sentry::init((
                dsn.as_str(),
                sentry::ClientOptions {
                    release: sentry::release_name!(),
                    environment: Some("production".into()),
                    ..Default::default()
                },
            )))
        } else {
            None
        }
    } else {
        None
    };

/* ===== 蓝牙(BLE) 调试 - 后端（btleplug） ===== */
use btleplug::api::{Central, Peripheral as PeripheralTrait, ScanFilter, CharPropFlags, WriteType, Manager as ManagerTrait};
use btleplug::api::{Service as BtService, Characteristic as BtChar, PeripheralProperties, Descriptor as BtDescriptor};
use btleplug::api::bleuuid::BleUuid;
use btleplug::api::BDAddr;
use btleplug::platform::{Adapter as BtAdapter, Manager as BleManager, Peripheral as BtPeripheral, PeripheralId as BtPeripheralId};

/// 后端连接超时。比前端 `BLE_CONNECT_TIMEOUT_MS`(15s) 略短，
/// 这样超时时**后端先报错并清干净**，而不是前端单方面放弃、
/// 后端稍后才连上（那会造成"界面未连接、实际已连接"的长期错位）。
const BLE_CONNECT_TIMEOUT_MS: u64 = 10_000;

fn ble_addr_type(at: &Option<btleplug::api::AddressType>) -> &'static str {
    match at {
        Some(btleplug::api::AddressType::Public) => "Public",
        Some(btleplug::api::AddressType::Random) => "Random",
        None => "",
    }
}
// 构造一个 BLE AD section：[len][type][payload]
fn ble_adv_section(ad_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![(payload.len() as u8) + 1, ad_type];
    v.extend_from_slice(payload);
    v
}
// 从已解析字段重组标准广播字节（btleplug 不暴露原始 AD bytes，此为按 AD 规范重组）
fn ble_encode_adv(p: &PeripheralProperties) -> String {
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(&ble_adv_section(0x01, &[0x06])); // Flags
    if let Some(name) = &p.local_name {
        let nb = name.as_bytes();
        if nb.len() <= 29 && nb.iter().all(|b| *b < 0x80) {
            bytes.extend_from_slice(&ble_adv_section(0x09, nb)); // Complete Local Name
        }
    }
    let mut svc16: Vec<u8> = Vec::new();
    for u in &p.services {
        let v = u.as_u128();
        if v <= 0xFFFF {
            svc16.push((v & 0xFF) as u8);
            svc16.push(((v >> 8) & 0xFF) as u8);
        }
    }
    if !svc16.is_empty() {
        bytes.extend_from_slice(&ble_adv_section(0x03, &svc16)); // 16-bit services
    }
    if let Some(tx) = p.tx_power_level {
        bytes.extend_from_slice(&ble_adv_section(0x0A, &[tx as u8])); // Tx Power
    }
    if let Some(app) = p.appearance {
        bytes.extend_from_slice(&ble_adv_section(0x19, &app.to_le_bytes())); // Appearance
    }
    for (id, data) in &p.manufacturer_data {
        let mut payload = id.to_le_bytes().to_vec();
        payload.extend_from_slice(data);
        bytes.extend_from_slice(&ble_adv_section(0xFF, &payload)); // Manufacturer Data
    }
    for (u, data) in &p.service_data {
        let v = u.as_u128();
        let mut payload = Vec::new();
        if v <= 0xFFFF {
            payload.push((v & 0xFF) as u8);
            payload.push(((v >> 8) & 0xFF) as u8);
            bytes.extend_from_slice(&ble_adv_section(0x16, &payload));
        } else {
            payload.extend(u.as_bytes().iter().rev()); // 128-bit uuid LE
            payload.extend_from_slice(data);
            bytes.extend_from_slice(&ble_adv_section(0x18, &payload));
        }
    }
    ble_hex(&bytes)
}

/// 设备类型判定（依据 Bluetooth SIG Assigned Numbers）
/// - `mesh`：BLE Mesh —— AD type 0x2B(Mesh Beacon) / 0x2A(Mesh Message)，或服务 UUID 0x1827 / 0x1828
/// - `ibeacon`：Apple iBeacon —— 厂商数据 Company ID 0x004C 且 payload 为 `02 15 …` 结构
/// - `apple`：iPhone / iPad / Mac —— 厂商数据 Company ID 0x004C（非 iBeacon 结构）
/// - `pc`：个人电脑 —— 厂商数据 Company ID 0x0006(Microsoft)
/// - `ble`：标准 BLE 设备（默认）
fn ble_device_type(p: &PeripheralProperties) -> &'static str {
    // 1) BLE Mesh：先看专用 AD type，再看 Mesh Provisioning / Proxy 服务
    if let Some(raw) = &p.advertisement_data {
        if ble_adv_has_type(raw, 0x2B) || ble_adv_has_type(raw, 0x2A) {
            return "mesh";
        }
    }
    if p.services.iter().any(|u| matches!(u.to_ble_u16(), Some(0x1827) | Some(0x1828))) {
        return "mesh";
    }
    // 2) iBeacon：与 iPhone/Mac 同用 Company ID 0x004C，只能靠 payload 结构区分，
    //    因此必须先于 apple 分支判断，否则会被当成 iPhone
    if matches!(p.manufacturer_data.get(&0x004C), Some(d) if is_ibeacon_payload(d)) {
        return "ibeacon";
    }
    // 3) Apple：其余带 Company ID 0x004C 的（iPhone/iPad/Mac/AirPods 等）
    if p.manufacturer_data.contains_key(&0x004C) {
        return "apple";
    }
    // 4) PC：Windows（Swift Pair 等）带 Company ID 0x0006
    if p.manufacturer_data.contains_key(&0x0006) {
        return "pc";
    }
    // 5) 其余归为标准 BLE 设备
    "ble"
}
fn ble_props_json(p: &PeripheralProperties) -> serde_json::Value {
    // 优先用 btleplug 记录的原始广播字节（fork 暴露）；无则回退按字段重组
    let adv_raw = match &p.advertisement_data {
        Some(raw) => ble_hex(raw),
        None => ble_encode_adv(p),
    };
    json!({
        "address": p.address.to_string(),
        "address_type": ble_addr_type(&p.address_type),
        "device_type": ble_device_type(p),
        "local_name": p.local_name,
        "advertisement_name": p.advertisement_name,
        "rssi": p.rssi,
        "tx_power_level": p.tx_power_level,
        "appearance": p.appearance,
        "manufacturer_data": p.manufacturer_data.iter().map(|(id, v)| json!({"id": id, "hex": ble_hex(v)})).collect::<Vec<_>>(),
        "service_data": p.service_data.iter().map(|(u, v)| json!({"uuid": u.to_string(), "hex": ble_hex(v)})).collect::<Vec<_>>(),
        "services": p.services.iter().map(|u| u.to_string()).collect::<Vec<_>>(),
        "adv_raw": adv_raw,
    })
}
fn ble_char_props(p: CharPropFlags) -> Vec<&'static str> {
    let mut v = Vec::new();
    if p.contains(CharPropFlags::READ) { v.push("read"); }
    if p.contains(CharPropFlags::WRITE) { v.push("write"); }
    if p.contains(CharPropFlags::WRITE_WITHOUT_RESPONSE) { v.push("write_without_response"); }
    if p.contains(CharPropFlags::NOTIFY) { v.push("notify"); }
    if p.contains(CharPropFlags::INDICATE) { v.push("indicate"); }
    if p.contains(CharPropFlags::BROADCAST) { v.push("broadcast"); }
    v
}
fn ble_char_json(c: &BtChar) -> serde_json::Value {
    json!({
        "uuid": c.uuid.to_string(),
        "service_uuid": c.service_uuid.to_string(),
        "properties": ble_char_props(c.properties),
        "descriptors": c.descriptors.iter().map(|d| json!({"uuid": d.uuid.to_string()})).collect::<Vec<_>>(),
    })
}
fn ble_service_json(s: &BtService) -> serde_json::Value {
    json!({
        "uuid": s.uuid.to_string(),
        "primary": s.primary,
        "characteristics": s.characteristics.iter().map(ble_char_json).collect::<Vec<_>>(),
    })
}
fn ble_find_char(services: &[BtService], uuid: &str) -> Option<BtChar> {
    for s in services {
        if let Some(c) = s.characteristics.iter().find(|c| c.uuid.to_string() == uuid) {
            return Some(c.clone());
        }
    }
    None
}
/// 在已发现的服务树里按 (特征 UUID, 描述符 UUID) 定位描述符。
/// 描述符挂在特征下面（如 0x2902 CCCD、0x2901 User Description），
/// 与特征一样需要拿到对象主体才能发起读/写。
fn ble_find_descriptor(services: &[BtService], char_uuid: &str, desc_uuid: &str) -> Option<BtDescriptor> {
    for s in services {
        for c in &s.characteristics {
            if c.uuid.to_string() != char_uuid { continue; }
            if let Some(d) = c.descriptors.iter().find(|d| d.uuid.to_string() == desc_uuid) {
                return Some(d.clone());
            }
        }
    }
    None
}
/// 取系统里的全部蓝牙适配器，并记进 state 供后续命令（设备列表 / 连接 / RSSI）使用。
async fn ble_load_adapters(state: &BleState) -> Result<Vec<BtAdapter>, String> {
    let manager = BleManager::new().await.map_err(|e| format!("BLE manager: {e}"))?;
    let adapters = manager.adapters().await.map_err(|e| format!("BLE adapters: {e}"))?;
    if adapters.is_empty() {
        return Err("未找到蓝牙适配器".to_string());
    }
    *state.adapters.lock().unwrap_or_else(|e| e.into_inner()) = adapters.clone();
    Ok(adapters)
}

fn ble_cached_adapters(state: &BleState) -> Vec<BtAdapter> {
    state.adapters.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
async fn ble_get_adapters() -> Result<Vec<serde_json::Value>, String> {
    let manager = BleManager::new().await.map_err(|e| format!("BLE manager: {e}"))?;
    let adapters = manager.adapters().await.map_err(|e| format!("BLE adapters: {e}"))?;
    let mut out = Vec::new();
    for (i, a) in adapters.iter().enumerate() {
        let info = a.adapter_info().await.unwrap_or_default();
        let addr = a
            .adapter_address()
            .await
            .ok()
            .flatten()
            .map(|x| x.to_string())
            .unwrap_or_default();
        out.push(json!({"index": i, "info": info, "address": addr}));
    }
    Ok(out)
}

/// 开始扫描**全部**适配器；返回成功启动的适配器数量。
#[tauri::command]
async fn ble_start_scan(state: tauri::State<'_, BleState>) -> Result<usize, String> {
    let adapters = ble_load_adapters(&state).await?;
    let mut started = 0usize;
    let mut errs: Vec<String> = Vec::new();
    for a in &adapters {
        match a.start_scan(ScanFilter::default()).await {
            Ok(_) => started += 1,
            Err(e) => errs.push(e.to_string()),
        }
    }
    if started == 0 {
        return Err(format!("启动扫描失败: {}", errs.join("; ")));
    }
    state.scanning.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(started)
}

#[tauri::command]
async fn ble_stop_scan(state: tauri::State<'_, BleState>) -> Result<(), String> {
    for a in ble_cached_adapters(&state) {
        let _ = a.stop_scan().await;
    }
    state.scanning.store(false, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// 设备列表：把所有适配器扫到的设备合并，按 MAC 去重（同一台设备可能被两个适配器同时听到）。
#[tauri::command]
async fn ble_get_devices(state: tauri::State<'_, BleState>) -> Result<Vec<serde_json::Value>, String> {
    let adapters = ble_cached_adapters(&state);
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for a in &adapters {
        let periphs = match a.peripherals().await {
            Ok(p) => p,
            Err(_) => continue,
        };
        for p in periphs {
            if let Ok(Some(props)) = p.properties().await {
                if seen.insert(props.address.to_string().to_uppercase()) {
                    out.push(ble_props_json(&props));
                }
            }
        }
    }
    Ok(out)
}

/* ===== BLE 配对（WinRT；btleplug 不提供配对接口） =====
   背景：btleplug 的 WinRT 后端只做 BluetoothLEDevice + GattSession，完全不碰配对。
   于是遇到「需要输配对码 / 需要确认」的设备时，连接只会失败并抛出底层 HRESULT，
   用户看不到任何提示。这里补上：由应用主动发起 WinRT 自定义配对，
   把配对码通过 Tauri 事件交给前端弹窗，等用户确认后再继续连接。 */

/// 前端对配对请求的答复通道（同一时刻只允许一个配对在途）
struct BlePairState {
    responder: Mutex<Option<crossbeam_channel::Sender<(bool, String)>>>,
}

/// 把配对请求推给前端并等待答复；60 秒无响应视为取消。
/// kind：confirm=请在设备上确认 / display=把配对码显示给用户 / match=两端比对同一配对码
///       / provide=需要用户在应用里输入设备上显示的配对码
fn ble_ask_pair_confirm(app: &tauri::AppHandle, address: &str, kind: &str, pin: &str) -> Option<(bool, String)> {
    let state = app.state::<BlePairState>();
    let (tx, rx) = crossbeam_channel::bounded(1);
    *state.responder.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let _ = app.emit("ble-pair-request", json!({ "address": address, "kind": kind, "pin": pin }));
    rx.recv_timeout(std::time::Duration::from_secs(60)).ok()
}

/// 前端回传配对答复（确认/取消，provide 时带用户输入的配对码）
#[tauri::command]
fn ble_pair_respond(state: tauri::State<'_, BlePairState>, accept: bool, pin: Option<String>) -> Result<(), String> {
    let tx = state.responder.lock().unwrap_or_else(|e| e.into_inner()).take()
        .ok_or("当前没有待处理的配对请求")?;
    tx.send((accept, pin.unwrap_or_default())).map_err(|e| format!("回传配对答复失败: {e}"))
}

/// 发起 WinRT 配对（**全程同步阻塞**：WinRT 对象不是 Send，必须留在同一个线程上，
/// 所以这里用 windows-future 的阻塞 get()，由 ble_pair 丢到阻塞线程池执行）
fn ble_pair_inner(app: &tauri::AppHandle, address: &str, u64_addr: u64) -> Result<bool, String> {
    use windows::core::HSTRING;
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Enumeration::{
        DeviceInformation, DeviceInformationCustomPairing, DevicePairingKinds,
        DevicePairingRequestedEventArgs, DevicePairingResultStatus,
    };
    use windows::Foundation::TypedEventHandler;

    let selector = BluetoothLEDevice::GetDeviceSelectorFromBluetoothAddress(u64_addr)
        .map_err(|e| format!("构造设备选择器失败: {e}"))?;
    // windows-future 0.3 只提供 .await（无阻塞 get），这里在阻塞线程上用 futures 执行器驱动它。
    // 注意：IAsyncOperation 实现的是 IntoFuture（不是 Future），所以必须先放进 async 块里 await，
    // 不能直接把它喂给 block_on。该执行器不要求 Send，正好容纳 WinRT 的 !Send 对象。
    let found = {
        let op = DeviceInformation::FindAllAsyncAqsFilter(&selector)
            .map_err(|e| format!("枚举设备失败: {e}"))?;
        futures::executor::block_on(async { op.await }).map_err(|e| format!("枚举设备失败: {e}"))?
    };
    // DeviceInformationCollection 是 IVectorView：按索引取第一个（空集合时 GetAt 报错，正好给提示）
    let dev = found.GetAt(0).map_err(|_| "未找到该蓝牙设备（请确认设备在范围内）".to_string())?;
    let pairing = dev.Pairing().map_err(|e| format!("读取配对状态失败: {e}"))?;
    if pairing.IsPaired().unwrap_or(false) {
        dbg_log(&format!("ble_pair: {address} 已配对，无需重新配对"));
        return Ok(true);
    }
    let custom = pairing.Custom()
        .map_err(|_| "该设备不支持自定义配对（无法在应用内确认配对码）".to_string())?;

    let app2 = app.clone();
    let addr2 = address.to_string();
    let handler = TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(
        move |_, args| {
            let args = match args.as_ref() { Some(a) => a, None => return Ok(()) };
            let deferral = args.GetDeferral()?;
            let kind = args.PairingKind()?;
            let shown_pin = args.Pin().map(|h| h.to_string()).unwrap_or_default();
            let kind_str = if kind == DevicePairingKinds::DisplayPin { "display" }
                else if kind == DevicePairingKinds::ProvidePin || kind == DevicePairingKinds::ProvidePasswordCredential { "provide" }
                else if kind == DevicePairingKinds::ConfirmPinMatch { "match" }
                else { "confirm" };
            dbg_log(&format!("ble_pair: 收到配对请求 kind={kind_str} pin_len={}", shown_pin.len()));
            match ble_ask_pair_confirm(&app2, &addr2, kind_str, &shown_pin) {
                Some((true, user_pin)) => {
                    let r = if kind == DevicePairingKinds::ProvidePin
                             || kind == DevicePairingKinds::ProvidePasswordCredential {
                        args.AcceptWithPin(&HSTRING::from(user_pin.as_str()))
                    } else {
                        args.Accept()
                    };
                    if let Err(e) = r { dbg_log(&format!("ble_pair: 接受配对失败 {e}")); }
                }
                Some((false, _)) => dbg_log("ble_pair: 用户取消配对"),
                None => dbg_log("ble_pair: 等待用户确认超时，按取消处理"),
            }
            deferral.Complete()?;
            Ok(())
        },
    );
    custom.PairingRequested(&handler).map_err(|e| format!("注册配对事件失败: {e}"))?;
    let kinds = DevicePairingKinds::ConfirmOnly
        | DevicePairingKinds::DisplayPin
        | DevicePairingKinds::ProvidePin
        | DevicePairingKinds::ConfirmPinMatch;
    let result = {
        let op = custom.PairAsync(kinds).map_err(|e| format!("发起配对失败: {e}"))?;
        futures::executor::block_on(async { op.await }).map_err(|e| format!("配对过程出错: {e}"))?
    };
    let status = result.Status().map_err(|e| format!("读取配对结果失败: {e}"))?;
    dbg_log(&format!("ble_pair: {address} 配对结果 {status:?}"));
    Ok(matches!(status, DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired))
}

/// 发起配对：已配对直接返回 true；需要用户确认时经 ble-pair-request 事件询问前端
#[tauri::command]
async fn ble_pair(app: tauri::AppHandle, address: String) -> Result<bool, String> {
    let u64_addr = bt_addr_to_u64(&address).ok_or("蓝牙地址格式不正确")?;
    tauri::async_runtime::spawn_blocking(move || ble_pair_inner(&app, &address, u64_addr))
        .await
        .map_err(|e| format!("配对任务失败: {e}"))?
}

/// 建立链路（含显式超时）。已经连着的不重复 connect。
async fn ble_ensure_connected(target: &BtPeripheral, address: &str) -> Result<(), String> {
    // 已经连着就不要再 connect 一次：connect() 会换掉底层设备对象，
    // 旧对象随之关闭；若 GATT 缓存没跟着刷新，后续写入/订阅会用到已关闭的对象。
    // （前端状态一旦与后端不同步，用户就可能对同一台设备重复点「连接设备」）
    if target.is_connected().await.unwrap_or(false) {
        #[cfg(debug_assertions)]
        dbg_log(&format!("ble_ensure_connected: {address} 已处于连接状态，跳过重复连接"));
        return Ok(());
    }
    match tokio::time::timeout(
        std::time::Duration::from_millis(BLE_CONNECT_TIMEOUT_MS),
        target.connect(),
    )
    .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            let s = e.to_string();
            // WinRT 对「设备已离开范围」和「随机地址已轮换」都只报含糊的 Device not found，
            // 这里翻译成用户能理解的提示（随机地址设备过一段时间旧地址就失效）
            if s.contains("not found") || s.contains("Not found") {
                Err(format!("设备已离线或地址已变化（{s}）：随机地址设备会轮换地址，请重新扫描后再试"))
            } else {
                Err(format!("connect: {s}"))
            }
        }
        Err(_) => {
            // 超时后主动断开：把"到底连上没有"收敛掉，别留给下一次操作去猜
            let _ = target.disconnect().await;
            Err(format!(
                "连接超时（{BLE_CONNECT_TIMEOUT_MS}ms）：设备未响应。请确认设备在范围内、未被其它主机占用（地址 {address}）"
            ))
        }
    }
}

/// 连接成功后的收尾：发现服务、落状态。
/// 抽出来是为了让「扫描找到的设备」与「按 MAC 直连的设备」走**同一条**路径。
async fn ble_finalize_connection(
    state: &BleState,
    target: BtPeripheral,
) -> Result<(), String> {
    target.discover_services().await.map_err(|e| format!("discover: {e}"))?;
    let svcs: Vec<BtService> = target.services().iter().cloned().collect();
    let addr = target.address().to_string();
    // 新连接不继承上一台设备的残留通知，丢弃计数也清零
    state.notify_buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    state.notify_dropped.store(0, std::sync::atomic::Ordering::Relaxed);
    *state.services.lock().unwrap_or_else(|e| e.into_inner()) = svcs;
    *state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()) = Some(addr);
    *state.connected.lock().unwrap_or_else(|e| e.into_inner()) = Some(target);
    *state.last_peripheral.lock().unwrap_or_else(|e| e.into_inner()) = None;   // 已成为当前连接，槽位清空
    Ok(())
}

#[tauri::command]
async fn ble_connect(state: tauri::State<'_, BleState>, address: String) -> Result<(), String> {
    let adapters = ble_cached_adapters(&state);
    if adapters.is_empty() {
        return Err("请先扫描设备".to_string());
    }
    // 找设备，三条路依次兜底：
    // 1) 各适配器表（扫描时已在表内，最快）
    // 2) 上次断开保留的外设对象（按地址重连，不需要广播，断开后立刻重连走这条）
    // 3) 全适配器短扫描脉冲重试若干轮（设备不在表内、也没有保留对象时兜底）
    let mut target = ble_find_peripheral(&adapters, &address).await;
    if target.is_none() {
        let last = state.last_peripheral.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(p) = last {
            if p.address().to_string().eq_ignore_ascii_case(&address) {
                #[cfg(debug_assertions)]
                dbg_log(&format!("ble_connect: {address} 复用上次断开保留的外设对象"));
                target = Some(p);
            }
        }
    }
    if target.is_none() {
        #[cfg(debug_assertions)]
        dbg_log(&format!("ble_connect: {address} 不在适配器表内，补短扫描重试"));
        for _ in 0..3 {
            ble_scan_pulse(&adapters, &state.scanning, 1500).await;
            target = ble_find_peripheral(&adapters, &address).await;
            if target.is_some() { break; }
        }
    }
    let target = target.ok_or("未找到该设备（重新扫描后仍未发现，请确认设备在范围内）")?;
    ble_ensure_connected(&target, &address).await?;
    ble_finalize_connection(&state, target).await
}

/// 按 MAC 直连 —— **不要求设备出现在扫描列表里**。
///
/// 这是"从机搜不到、也连不上"的正解：从机一旦被 Windows 配对过、或被另一台主机连走，
/// 就常常不再广播，于是永远进不了扫描列表，用户也就永远选不中它。
/// btleplug 提供了 `add_peripheral`，注释原文：
/// "a device the OS already knows (bonded or connected to another central) can be
/// reached without waiting for an advertisement." —— 应用以前一处都没用它。
#[tauri::command]
async fn ble_connect_direct(state: tauri::State<'_, BleState>, address: String) -> Result<(), String> {
    let adapters = ble_cached_adapters(&state);
    let adapter = adapters
        .first()
        .ok_or("需要先初始化蓝牙适配器：请先在主机模式里点一次「开始扫描」")?;
    let parsed: BDAddr = address
        .trim()
        .parse()
        .map_err(|_| "蓝牙地址格式不正确（应形如 A4:C1:38:11:14:2B）".to_string())?;
    let pid: BtPeripheralId = parsed.into();
    let target = adapter
        .add_peripheral(&pid)
        .await
        .map_err(|e| format!("按地址取出设备失败: {e}"))?;
    ble_ensure_connected(&target, &address).await?;
    ble_finalize_connection(&state, target).await
}

#[tauri::command]
async fn ble_disconnect(state: tauri::State<'_, BleState>) -> Result<(), String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(p) = p {
        let _ = p.disconnect().await;
        // 保留对象：btleplug 已把它从适配器表里删掉，留着才能立刻重连（不必等重新广播）
        *state.last_peripheral.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    }
    state.services.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // 订阅随连接一起失效：清掉残留通知并复位通知循环标志，
    // 否则重连后「再次订阅」不会起新循环（前端也会一直显示启用状态）
    state.notify_buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    state.notify_spawned.store(false, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// 查询真实连接状态：返回已连接设备地址；未连接或链路已断返回 None。
/// 前端切换页面回来时据此恢复连接态，避免「后端仍连着却显示成未连接」。
#[tauri::command]
async fn ble_get_connection(state: tauri::State<'_, BleState>) -> Result<Option<String>, String> {
    let addr = match state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some(a) => a,
        None => return Ok(None),
    };
    // 先把外设克隆出来再 await，避免把 std Mutex 的 guard 跨 await 持有
    let periph = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match periph {
        Some(p) => match p.is_connected().await {
            Ok(true) => Ok(Some(addr)),
            Ok(false) => {
                // 链路已断（例如设备主动断开/系统空闲回收）：清理后端状态，保持前后端一致
                #[cfg(debug_assertions)]
                dbg_log(&format!("ble_get_connection: {addr} is_connected=false -> 清理连接状态"));
                // 注意：锁守卫必须在 await 之前释放（MutexGuard 非 Send，
                // 若在 if let 的条件里直接 take，守卫会跨过 .await 导致 future 不 Send）
                let dropped = state.connected.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(p) = dropped {
                    // 顺手 disconnect：它会清掉 GATT 服务缓存。
                    // 只把对象存起来的话，重连后缓存里还是已关闭的旧对象，
                    // 写入/订阅会报「该对象已经关闭」。
                    let _ = p.disconnect().await;
                    *state.last_peripheral.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);   // 保留以便快速重连
                }
                state.services.lock().unwrap_or_else(|e| e.into_inner()).clear();
                *state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()) = None;
                state.notify_buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
                state.notify_spawned.store(false, std::sync::atomic::Ordering::Relaxed);
                Ok(None)
            }
            Err(_) => Ok(Some(addr)),   // 查询失败不误报为断开
        },
        None => Ok(None),
    }
}

/// 短扫描脉冲：Windows 上「设备发现」与「RSSI」都只来自广播包，必须让扫描处于活动态。
/// 若用户已在扫描则只等待，不重复开关（避免抢走用户的扫描）；
/// 收尾前复查一次，防止脉冲期间用户点了「开始扫描」被误关。
async fn ble_scan_pulse(
    adapters: &[BtAdapter],
    scanning: &std::sync::atomic::AtomicBool,
    ms: u64,
) {
    let already = scanning.load(std::sync::atomic::Ordering::Relaxed);
    if !already {
        for a in adapters {
            let _ = a.start_scan(ScanFilter::default()).await;
        }
    }
    // 等广播到达；用 spawn_blocking 睡，避免为一次 sleep 引入 tokio 直接依赖
    let _ = tauri::async_runtime::spawn_blocking(
        move || std::thread::sleep(std::time::Duration::from_millis(ms))
    ).await;
    if !already && !scanning.load(std::sync::atomic::Ordering::Relaxed) {
        for a in adapters {
            let _ = a.stop_scan().await;
        }
    }
}

/// 在**全部**适配器的已知设备里按地址查找（忽略大小写）。
/// 单个适配器查不到不该让整体失败 —— 设备在另一个适配器上是很正常的。
async fn ble_find_peripheral(adapters: &[BtAdapter], address: &str) -> Option<BtPeripheral> {
    for a in adapters {
        if let Ok(periphs) = a.peripherals().await {
            if let Some(p) = periphs
                .into_iter()
                .find(|p| p.address().to_string().eq_ignore_ascii_case(address))
            {
                return Some(p);
            }
        }
    }
    None
}

/// 协商后的 ATT MTU。
/// 默认值是 23（有效载荷 20 字节），写长数据失败时"到底是 MTU 还是特征的问题"
/// 就靠这个数字来分辨，以前界面上完全看不到。
#[tauri::command]
async fn ble_get_mtu(state: tauri::State<'_, BleState>) -> Result<u16, String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(p.map(|p| p.mtu()).unwrap_or(0))
}

/// RSSI 轮询的返回：顺带报告链路是否还在。
/// 设备主动断开（关机/走远/另一台手机连走）时，光靠切页或刷新列表才发现，
/// 会让界面一直停在假的「已连接」上；这里每轮轮询都如实回报。
#[derive(serde::Serialize)]
struct BleRssiInfo {
    rssi: Option<i16>,
    connected: bool,
}

/// 刷新已连接设备的信号强度，返回最新 RSSI 与链路状态（未连接返回 connected=false）。
/// Windows 上 RSSI 只随广播包更新（btleplug 文档明确：需要扫描处于活动状态），
/// 因此这里做一次「短扫描脉冲」后再读缓存值。
#[tauri::command]
async fn ble_refresh_rssi(state: tauri::State<'_, BleState>) -> Result<BleRssiInfo, String> {
    let periph = match state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some(p) => p,
        None => return Ok(BleRssiInfo { rssi: None, connected: false }),
    };
    // 链路已断：顺手清理后端状态并如实告知前端（前端据此切回未连接）
    if !periph.is_connected().await.unwrap_or(true) {
        #[cfg(debug_assertions)]
        dbg_log("ble_refresh_rssi: 链路已断（设备侧断开）-> 清理连接状态");
        let dropped = state.connected.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(p) = dropped {
            let _ = p.disconnect().await;   // 顺带清 GATT 缓存
            *state.last_peripheral.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);   // 保留以便快速重连
        }
        state.services.lock().unwrap_or_else(|e| e.into_inner()).clear();
        *state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()) = None;
        state.notify_buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
        state.notify_spawned.store(false, std::sync::atomic::Ordering::Relaxed);
        return Ok(BleRssiInfo { rssi: None, connected: false });
    }
    let adapters = ble_cached_adapters(&state);
    if adapters.is_empty() {
        return Ok(BleRssiInfo { rssi: None, connected: true });
    }
    ble_scan_pulse(&adapters, &state.scanning, 800).await;
    // 广播回调会把设备（可能是一个新的外设对象）放进适配器表，
    // 优先用表里那个读 RSSI；表里没有再退回我们持有的连接对象（其 last_rssi 可能偏旧）
    let addr = periph.address().to_string();
    let mut rssi = None;
    if let Some(p) = ble_find_peripheral(&adapters, &addr).await {
        rssi = p.read_rssi().await.ok();
    }
    if rssi.is_none() {
        rssi = periph.read_rssi().await.ok();
    }
    #[cfg(debug_assertions)]
    dbg_log(&format!("ble_refresh_rssi: rssi={:?}", rssi));
    Ok(BleRssiInfo { rssi: rssi, connected: true })
}

#[tauri::command]
async fn ble_get_services(state: tauri::State<'_, BleState>) -> Result<Vec<serde_json::Value>, String> {
    let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
    Ok(svcs.iter().map(ble_service_json).collect())
}

#[tauri::command]
async fn ble_read(state: tauri::State<'_, BleState>, char_uuid: String) -> Result<Vec<u8>, String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let c = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_char(&svcs, &char_uuid).ok_or("未找到特征")?
    };
    p.read(&c).await.map_err(|e| format!("read: {e}"))
}

#[tauri::command]
async fn ble_write(state: tauri::State<'_, BleState>, char_uuid: String, data: Vec<u8>, write_type: Option<String>) -> Result<(), String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let c = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_char(&svcs, &char_uuid).ok_or("未找到特征")?
    };
    let wt = if write_type.as_deref() == Some("without_response") { WriteType::WithoutResponse } else { WriteType::WithResponse };
    p.write(&c, &data, wt).await.map_err(|e| format!("write: {e}"))
}

/// 读取描述符（0x2901 User Description、0x2902 CCCD 当前值等）
#[tauri::command]
async fn ble_read_descriptor(state: tauri::State<'_, BleState>, char_uuid: String, desc_uuid: String) -> Result<Vec<u8>, String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let d = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_descriptor(&svcs, &char_uuid, &desc_uuid).ok_or("未找到描述符")?
    };
    p.read_descriptor(&d).await.map_err(|e| format!("read_descriptor: {e}"))
}

/// 写描述符（典型用法：往 0x2902 CCCD 写 0x0001/0x0002 手动开关通知/指示）
#[tauri::command]
async fn ble_write_descriptor(state: tauri::State<'_, BleState>, char_uuid: String, desc_uuid: String, data: Vec<u8>) -> Result<(), String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let d = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_descriptor(&svcs, &char_uuid, &desc_uuid).ok_or("未找到描述符")?
    };
    p.write_descriptor(&d, &data).await.map_err(|e| format!("write_descriptor: {e}"))
}

#[tauri::command]
async fn ble_subscribe(state: tauri::State<'_, BleState>, char_uuid: String) -> Result<(), String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let c = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_char(&svcs, &char_uuid).ok_or("未找到特征")?
    };
    p.subscribe(&c).await.map_err(|e| format!("subscribe: {e}"))?;
    ble_spawn_notify_loop(&p, &state);
    Ok(())
}

#[tauri::command]
async fn ble_unsubscribe(state: tauri::State<'_, BleState>, char_uuid: String) -> Result<(), String> {
    let p = state.connected.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("未连接")?;
    let c = {
        let svcs = state.services.lock().unwrap_or_else(|e| e.into_inner());
        ble_find_char(&svcs, &char_uuid).ok_or("未找到特征")?
    };
    p.unsubscribe(&c).await.map_err(|e| format!("unsubscribe: {e}"))
}

#[tauri::command]
async fn ble_poll_notifications(state: tauri::State<'_, BleState>) -> Result<serde_json::Value, String> {
    let items: Vec<serde_json::Value> = {
        let mut b = state.notify_buf.lock().unwrap_or_else(|e| e.into_inner());
        b.drain(..).collect()
    };
    // 丢弃数一并取走并清零：静默丢数据会让人以为"设备就没发那么多"
    let dropped = state.notify_dropped.swap(0, std::sync::atomic::Ordering::Relaxed);
    Ok(json!({ "items": items, "dropped": dropped }))
}

    tauri::Builder::default()
        .manage(PortState {
            readers: RwLock::new(HashMap::new()),
            qcmd_hs: Mutex::new(HashMap::new()),
        })
        .manage(WslSerialState {
            sessions: std::sync::Arc::new(Mutex::new(HashMap::new())),
        })
        .manage(AdbPtyState {
            sessions: std::sync::Arc::new(Mutex::new(HashMap::new())),
        })
        .manage(WorkflowState {
            rules: Mutex::new(HashMap::new()),
            log_dirs: Mutex::new(HashMap::new()),
            regex_cache: std::sync::Arc::new(RegexCache::new()),
        })
        .manage(LogCacheState {
            sessions: std::sync::Mutex::new(HashMap::new()),
        })
        .manage(BleState {
            adapters: Mutex::new(Vec::new()),
            scanning: std::sync::atomic::AtomicBool::new(false),
            connected: Mutex::new(None),
            last_peripheral: Mutex::new(None),
            connected_addr: Mutex::new(None),
            services: Mutex::new(Vec::new()),
            notify_buf: std::sync::Arc::new(Mutex::new(std::collections::VecDeque::new())),
            notify_dropped: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            notify_spawned: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ota_ack: OtaAckSink::default(),
            ota_run: Mutex::new(None),
        })
        .manage(BlePairState { responder: Mutex::new(None) })
        // 这里原来还 manage 过 `BlePeripheralState`（BLE 从机）。该方向已于 2026-09 删除：
        // 本机适配器自报支持外设角色，但实测广播起不来（doc/BLE_PERIPHERAL.md 有结论）。
        .manage(mcp::McpState::default())
        .invoke_handler(tauri::generate_handler![
            nodered_open,
            nodered_open_window,
            nodered_url,
            nodered_window_state,
            nodered_dock,
            nodered_resize_height,
            nodered_dock_sync,
            nodered_docked,
            nodered_stop,
            nodered_set_quickcmds,
            list_ports,
            list_wsl_devices,
            open_port,
            close_port,
            send_data,
            read_data,
            read_workflow_events,
            set_dtr,
            set_rts,
            choose_log_directory,
            save_log,
            quick_cmds_pick_file,
            quick_cmds_read_file,
            quick_cmds_write_file,
            qcmd_hs_arm,
            qcmd_hs_state,
            qcmd_hs_feed,
            qcmd_hs_stop,
            quick_cmds_export_file,
            start_log_cache,
            append_log_cache,
            end_log_cache,
            clear_log_cache,
            list_log_cache,
            attach_port_to_wsl,
            detach_port_from_wsl,
            check_wsl_status,
            launch_wsl,
            shutdown_wsl,
            get_wsl_distributions,
            save_config,
            load_config,
            backup_config,
            check_update,
            download_update,
            install_update,
            get_window_size,
            set_window_size,
            reveal_main_window,
            open_wsl_serial,
            close_wsl_serial,
            read_wsl_serial,
            send_wsl_serial,
            get_wsl_serial_devices,
            set_wsl_dtr,
            set_wsl_rts,
            check_workflow_matches,
            save_workflows,
            load_workflows,
            init_workflows,
            update_workflow_log_dir,
            update_workflow_line_ending,
            open_url,
            set_title_bar_color,
            get_app_info,
            report_js_error,
            adb_tool_status,
            adb_devices,
            adb_shell,
            adb_exec,
            adb_open_shell,
            adb_shell_write,
            adb_shell_read,
            adb_shell_close,
            adb_shell_resize,
            ble_get_adapters,
            ble_start_scan,
            ble_stop_scan,
            ble_get_devices,
            ble_connect,
            ble_connect_direct,
            ble_get_mtu,
        ble_pair,
        ble_pair_respond,
            ble_disconnect,
            ble_get_connection,
            ble_refresh_rssi,
            ble_get_services,
            ble_read,
            ble_write,
            ble_read_descriptor,
        ble_write_descriptor,
        ble_subscribe,
            ble_unsubscribe,
            ble_poll_notifications,
            ota_pick_firmware,
            ota_inspect_firmware,
            ota_list_firmwares,
            // 阶段 1：真传输（分包 / ACK / 重传 / 取消）。写动作只在后端发生 ——
            // 前端只调这三个命令，本身没有任何 ble_write 调用。
            ota_start,
            ota_status,
            ota_abort,
            ble_cts_decode_value,
            mcp::mcp_status,
            mcp::mcp_set_enabled,
            mcp::mcp_set_read_only,
            mcp::mcp_set_transport,
            mcp::mcp_reset_token,
            mcp::mcp_client_config,
            mcp::mcp_ui_ack,
            cli_control::cli_ui_ack,
            cli_control::cli_integration_prompt,
            mcp::mcp_notify_state,
            mcp::log_push_batch,
            mcp::mcp_report_registry,
            #[cfg(debug_assertions)]
            test_error_report,
        ])
        .setup(|app| {
    // Node-RED 侧车随应用启动，而不是等用户点图标 —— 它是**自动化引擎**：
    // 定时触发、串口事件触发的流程在编辑器关掉后仍要继续跑。
    // 放在独立线程里预热，不拖慢窗口显示；起不来也不影响主程序（用户点图标时会重试并给出原因）。
    {
        let handle = app.handle().clone();
        std::thread::spawn(move || {
            match nodered_spawn_and_wait(handle) {
                Ok(url) => dbg_log(&format!("node-red 预热完成：{url}")),
                Err(e) => dbg_log(&format!("node-red 预热失败（打开画布时会重试）：{e}")),
            }
        });
    }

            // 恢复上次窗口大小与位置（须在窗口创建后、仍可取到 monitors 前完成，
            // 且要在设最小尺寸之后，避免恢复值小于最小尺寸）。
            // 主窗口在 tauri.conf.json 中设为 visible:false（避免先居中/默认尺寸闪现），
            // 几何恢复后由前端页面就绪时调用 reveal_main_window 一次性显示。
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_min_size(Some(tauri::LogicalSize::new(838.0, 650.0)));
                apply_window_state(&win);
                // 兜底：若前端迟迟未(或未能)主动显示，超时后强制显示，避免窗口一直隐藏
                let reveal_app = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(4000));
                    if let Some(w) = reveal_app.get_webview_window("main") {
                        if !w.is_visible().unwrap_or(true) {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                });
            }
            #[cfg(windows)]
            {
                start_device_watcher(app.handle().clone());
            }
            start_wsl_watcher(app.handle().clone());
            // MCP 服务器随程序启动（配置里 enabled=false 时自动跳过）。
            // 它是"寄生"在应用里的：起不来只写日志与 last_error，绝不影响主功能。
            mcp::autostart(app.handle());
            // CLI 独立控制通道（不依赖 MCP 开关/只读模式/会话表），每个实例一个临时端口。
            if let Err(e) = cli_control::start(app.handle().clone()) {
                dbg_log(&format!("cli-control: 启动失败：{e}"));
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                tauri::WindowEvent::Resized(_) => {
                    /* 主窗口正在被拖拽缩放：记下时刻，让编辑器**先别跟着挪**。
                       用户 2026-11："拖动窗口宽度时程序会闪烁" —— 拖拽时主窗口宽度连续变，
                       分栏工具栏会在阈值处换行（那排按钮宽窄切换），`.mon-body` 顶边跟着跳，
                       编辑器每 250ms 被拽着上下弹一次，看起来就是闪。改法：拖的时候一律不动，
                       松手后由 250ms 同步贴一次（只重排一次，不闪）。 */
                    if window.label() == "main" {
                        NODERED_MAIN_RESIZE_AT.store(now_ms(), Ordering::SeqCst);
                    }
                    // 拖动/缩放时去抖持久化窗口几何（含最大化标志切换）
                    window_auto_save(window, false);
                }
                tauri::WindowEvent::Moved(_) => {
                    // 拖动/缩放时去抖持久化窗口几何（含最大化标志切换）
                    window_auto_save(window, false);
                }
                tauri::WindowEvent::CloseRequested { .. } => {
                    /* ⚠️ 只有**主窗口**的关闭才是"退出应用"。
                       这个回调注册在应用上、对**每个**窗口都生效；2026-11 之前只有 main 一个窗口，
                       所以没人踩到。加了 Node-RED 编辑器窗口之后，关编辑器会把串口、BLE、侧车、
                       MCP 端点全拆掉，而主窗口还开着 —— 实测就是这样：关掉编辑器后
                       `mcp-endpoint.json` 被删、node-red 侧车被杀、应用变成空壳。
                       编辑器窗口自己的 `on_window_event` 负责存几何（见 nodered_persist_geometry）。 */
                    if window.label() != "main" {
                        return;
                    }
                    // 退出前强制保存最终窗口几何
                    window_auto_save(window, true);
                    dbg_log("CloseRequested: cleaning up resources");
                    // 通知前端保存配置
                    let _ = window.emit("save-before-exit", ());
                    std::thread::sleep(std::time::Duration::from_millis(200));

                    // 停止后台线程
                    DEVICE_WATCHER_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
                    WSL_WATCHER_STOP.store(true, std::sync::atomic::Ordering::Relaxed);

                    // 关闭所有串口
                    if let Some(state) = window.try_state::<PortState>() {
                        let mut map = state.readers.write().unwrap_or_else(|e| e.into_inner());
                        for (_, reader) in map.drain() {
                            drop(reader);
                        }
                    }

                    // 关闭所有 WSL 串口会话并杀掉子进程
                    if let Some(state) = window.try_state::<WslSerialState>() {
                        let mut sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
                        for (_, session) in sessions.drain() {
                            let _ = { use std::io::Write; if let Ok(mut w) = session.writer.lock() { let _ = w.write_all(b"{\"cmd\":\"close\"}\n"); let _ = w.flush(); } };
                            kill_wsl_session(&session);
                        }
                    }

                    // 杀掉 WSL shell 进程
                    {
                        let mut shell = WSL_SHELL.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(s) = shell.take() {
                            let mut c = s.child.lock().unwrap_or_else(|e| e.into_inner());
                            let _ = c.kill();
                            let _ = c.wait();
                        }
                    }

                    // 断开 BLE：主动 disconnect，让外设侧立刻感知断开，
                    // 否则对端要等监督超时才释放链路（表现为「App 关了但设备仍显示已连接」）
                    if let Some(state) = window.try_state::<BleState>() {
                        let periph = state.connected.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(p) = periph {
                            let _ = tauri::async_runtime::block_on(async { p.disconnect().await });
                            dbg_log("CloseRequested: BLE disconnected");
                        }
                        state.services.lock().unwrap_or_else(|e| e.into_inner()).clear();
                        *state.connected_addr.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    }

                    // node-red 侧车：跟着应用一起退出（否则它继续占端口 + ~80MB 内存，
                    // 下次启动会拿到新端口，两份实例还共用同一个用户目录）
                    // ⚠️ 先把编辑器窗口关掉：它是独立窗口，留着的话"关主窗口"不会退出应用，
                    //    用户会看到一个没有主界面的空壳（而且侧车刚被杀，编辑器已经是死的）。
                    //    用 `close()` 而不是 `destroy()`，让它自己的 CloseRequested 先存几何。
                    nodered_undock_before_destroy(window.app_handle());
                    if let Some(w) = window.app_handle().get_webview_window(NODERED_WINDOW_LABEL) {
                        let _ = w.close();
                    }
                    nodered_kill();

                    dbg_log("CloseRequested: cleanup done");

                    // MCP：广播收尾信号并释放监听端口/会话（放在最后，前面的清理不该被它拖慢）
                    cli_control::stop();
                    mcp::shutdown_on_exit(window.app_handle());
                }
                _ => {}
            }
        })
        .run(tauri::generate_context!())
        .expect("启动应用失败");
}
