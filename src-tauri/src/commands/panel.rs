//! 后端页重设计配套命令（docs/ui_pages/01-后端页.md）。
//!
//! 四组能力：
//! · `model_metrics` —— ②区模型行的数据源（数据流点、prefill/decode、实际ctx、其他指示灯）；
//! · `refresh_backend` —— ①区 ⟳ 按钮：探活 + 重扫上游 + diff 合并（二次确认在 UI 侧把关）；
//! · `check_port` / `set_listen_port` —— 顶部状态胶囊的双击改端口（试占探测 + 热重绑）；
//! · `copilot_get` / `copilot_set` —— copilot（Ollama 门面下游）的虚拟分配池：
//!   没有可写的客户端配置文件，清单存 settings 表，门面 `/api/tags` 按其过滤。

use crate::gateway::State;
use crate::services::backend;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

/// ②区模型指标：每个暴露模型一条，UI 每秒轮询（仅展开时）。
/// 口径（与规格一致）：空闲显历史均值，在飞切实时；拿不到一律 null（UI 显 `—`）。
/// 合成逻辑下沉 `services::backend::model_metrics_view`（与网页 REST 转调同一函数）。
#[tauri::command]
pub fn model_metrics(st: TauriState<Arc<State>>) -> Result<Value, String> {
    backend::model_metrics_view(&st)
}

/// ①区 ⟳：探活 + 重扫上游模型清单 + diff 合并。
/// 不健康时不扫描、不动清单（本地数据原样保留，恢复靠下次刷新）。
/// 移除项只从对外清单摘下、配置原地暂存（摘挂不销毁，见 `sync_backend_models`）。
#[tauri::command]
pub async fn refresh_backend(
    st: TauriState<'_, Arc<State>>,
    name: String,
) -> Result<Value, String> {
    backend::refresh_one(&st, &name, "ipc").await
}

/// 端口试占探测（不含自身正在监听的端口 —— 改成当前值等于没改，UI 侧拦）。
#[tauri::command]
pub fn check_port(st: TauriState<Arc<State>>, port: u16) -> Result<bool, String> {
    if port == 0 {
        return Err("端口需为 1–65535".into());
    }
    Ok(port_free(&st.config.server.host, port))
}

/// 更换统一转发端口：试占 → 持久化 settings → 广播 serve 循环重绑。
/// 返回新的 `host:port`。竞态抢占（试占后被人抢）由重绑失败的退避重试兜底。
#[tauri::command]
pub fn set_listen_port(st: TauriState<Arc<State>>, port: u16) -> Result<String, String> {
    if port == 0 {
        return Err("端口需为 1–65535".into());
    }
    if port != st.listen_port() && !port_free(&st.config.server.host, port) {
        return Err(format!("端口 {port} 已被占用"));
    }
    st.store
        .set_setting("server.port", &port.to_string())
        .map_err(|e| e.to_string())?;
    st.broadcast_port(port);
    // 代理侧速率扩展靠发现文件找网关，改端口必须同步重写（否则扩展集体取不到数）。
    if let Err(e) = crate::services::ext_install::write_endpoint_file_for_app(
        &st.config.data_dir(),
        &st.config.server.host,
        port,
        st.config.server.token(),
    ) {
        tracing::warn!(target: "llm_switch::ext", "速率端点发现文件重写失败：{e}");
    }
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Warn,
        code: "GW420 gateway.port_changed",
        message: "unified listen port changed; in-flight requests were cut over",
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "port": port, "via": "ipc" }),
    });
    // 接管联动（用户 2026-11-18）：接管写进各家配置的 base_url 带着旧端口，不重写
    // 客户端就一直往旧端口打。口径与启动 resync / 元数据 resync 完全一致
    // （resync_managed：接管过、未回滚、非直连的端一律按新端点重写）；失败只告警
    // 不阻断改端口本身（端口已经生效）。
    let mut new_cfg = st.config.as_ref().clone();
    new_cfg.server.port = port;
    let env = crate::takeover::TakeoverEnv::from_config(&st.config, &st.store);
    for r in crate::takeover::resync_managed(&env, &st.store, &new_cfg) {
        if r.get("error").is_some() {
            tracing::warn!(target: "llm_switch::takeover", report = %r, "改端口后重写接管配置失败");
            continue;
        }
        st.log.log(crate::gateway::log::Event {
            level: crate::gateway::log::Level::Info,
            code: "TK006 takeover.port_resynced",
            message: "taken-over client config rewritten after listen port change",
            request_id: None,
            backend: None,
            model: None,
            extra: r.clone(),
        });
    }
    // 远端同步投递（跨机计划片⑤ / D5）：改端口是「改端口/切档才投」的触发源之一
    // （启动链不投）。远端各端配置里的 base_url 带着旧端口，投递后异步拉回新根。
    crate::services::remote_sync::request(&st, "port-change");
    Ok(format!("{}:{}", st.config.server.host, port))
}

/// 用系统默认浏览器打开外链（用户 2026-11-18：发布仓库那两个链接点了要拉起浏览器）。
///
/// webview 里 `target="_blank"` 不会把链接交给系统浏览器，必须走进程入口。只放行
/// http/https：入口一旦开了就该自己把关，`file://` / `javascript:` 这类一律拒。
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err("只允许打开 http/https 链接".into());
    }
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(u)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 在**应用内**开一个 webview 窗口加载外链（用户 2026-11-19 拍板：全部外链统一
/// 走内置浏览器，系统浏览器 `open_url` 只作兜底）——控制台 iframe 证明过 web
/// 内容在本应用里能正常跑，外链同理，不必跳出到 Safari/Chrome。
///
/// 同一 URL 复用同一窗口：label 由 URL 哈希派生，窗口还开着就聚焦它，
/// 关了就重建；窗口自带原生标题栏（关闭 / 缩放 / 全屏都是系统标准件）。
#[tauri::command]
pub fn open_internal(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err("只允许打开 http/https 链接".into());
    }
    let parsed: url::Url = u.parse().map_err(|e| format!("地址无效：{e}"))?;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use tauri::Manager;
    let mut h = DefaultHasher::new();
    u.hash(&mut h);
    let label = format!("web-{:016x}", h.finish());
    if let Some(win) = app.get_webview_window(&label) {
        // 复用不等于活着：窗口可能被最小化或隐藏，只 set_focus 会「点了没反应」
        // （用户 2026-11-20：第二次点同一网址打不开）。三步齐做，全平台无害。
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    let title = parsed.host_str().unwrap_or("llm-switch").to_string();
    tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::External(parsed))
        .title(title)
        .inner_size(1100.0, 780.0)
        .center()
        .build()
        .map(|win| {
            let _ = win.set_focus();
        })
        .map_err(|e| e.to_string())
}

fn port_free(host: &str, port: u16) -> bool {
    std::net::TcpListener::bind((host, port)).is_ok()
}

// ── copilot 虚拟分配池 ─────────────────────────────────────────────

/// settings 里的 copilot 清单；`None` = 缺省全暴露（与矩阵其它端同规矩）。
/// 读入口径在 store（网关门面也要读，那里吃不到 gui 特性）。
#[tauri::command]
pub fn copilot_get(st: TauriState<Arc<State>>) -> Result<Value, String> {
    Ok(json!({ "allow": st.store.copilot_allow() }))
}

/// 分配/摘除 copilot 可见模型。缺省（allow=null）= 全部暴露可见。
/// 写逻辑与矩阵格子共用 `takeover::copilot_assign`（分配统一入口）。
#[tauri::command]
pub fn copilot_set(st: TauriState<Arc<State>>, model: String, add: bool) -> Result<Value, String> {
    crate::takeover::copilot_assign(&st.store, &model, add)
}
