//! Tauri IPC surface. Logic lives in `services`/`store`; these are thin
//! serialization shells so the same behavior is testable without a window.

use crate::gateway::State;
use crate::services::backend::{self, ProbeOutcome};
use crate::services::script;
use crate::types::now_ms;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

#[tauri::command]
pub fn list_backends(st: TauriState<Arc<State>>) -> Result<Value, String> {
    let rows = mask_keys(st.store.list_backends().map_err(|e| e.to_string())?);
    serde_json::to_value(rows).map_err(|e| e.to_string())
}

/// 控制台左列用：每个后端此刻在飞的请求数。
///
/// 口径 = 网关 monitor 的活跃流注册表（`count_by_backend`），即「此刻正在处理的上游
/// 请求」，与历史用量无关。前端据此点亮/压暗左列条目：>0 点亮（有数据流），=0 压暗。
///
/// 返回 `{ "后端名": 在飞请求数, ... }`；无活跃流时为空对象 `{}`。
#[tauri::command]
pub fn console_flow(st: TauriState<Arc<State>>) -> Result<Value, String> {
    serde_json::to_value(st.monitor.count_by_backend()).map_err(|e| e.to_string())
}

// 后端管理共用件已下沉到 `services::backend`（不受 gui 门控，IPC 与 REST 转调同一函数）。
// 这里 re-export 表单结构与判据函数，保持本模块对外接口不变（ipc.ts 镜像、REST 端点共用）。
pub use crate::services::backend::{
    build_upsert, check_target, mask_keys, normalize_input, persist_config_yaml, resync_takeovers,
    BackendInput,
};

#[tauri::command]
pub fn upsert_backend(st: TauriState<Arc<State>>, input: BackendInput) -> Result<i64, String> {
    backend::upsert_backend_core(st.inner(), input)
}

/// 后端启用/停用。halogen 与 gufo 同端口互斥（内存只够一家，共用 8731）：
/// 开一家就自动关另一家，返回 `{ changed, also_disabled: [...] }` 让 UI 说清动了谁。
/// 不这么做的话两张卡会同时在监控页挂着，而流量全归到没在跑的那台名下。
#[tauri::command]
pub fn set_backend_enabled(
    st: TauriState<Arc<State>>,
    name: String,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    let (changed, also_disabled) = backend::set_enabled_core(st.inner(), &name, enabled)?;
    Ok(serde_json::json!({
        "changed": changed,
        "also_disabled": also_disabled,
    }))
}

/// 后端互斥属性（计划 2026-12-28-跨机 D2）：三态 -1=按引擎默认 / 0=强制非互斥 /
/// 1=强制互斥。halogen/gufo 锁死恒互斥（core 里挡）。开互斥的后端在模型行出现
/// 切档开关（暴露位即切档器），与 halogen 同机制。
#[tauri::command]
pub fn set_backend_exclusive(
    st: TauriState<Arc<State>>,
    name: String,
    exclusive: i64,
) -> Result<serde_json::Value, String> {
    let changed = backend::set_exclusive_core(st.inner(), &name, exclusive)?;
    Ok(serde_json::json!({ "changed": changed }))
}

/// 后端直连开关（计划 2026-11-18-backend-direct-mode 决策 2/4）。
///
/// 三态「停用 / 网关 / 直连」里本命令只管后两档——停用复用 `set_backend_enabled`，
/// 不双轨。置位后联动重写已接管代理配置：进入写后端真实地址 + Key 环境变量引用，
/// 离开写回网关地址。重写失败逐家记名进 `rewrite_failed` 返回给 UI（toast 列名单），
/// 同时留 TK007 日志可归因，不静默。
#[tauri::command]
pub fn set_backend_direct(
    st: TauriState<Arc<State>>,
    name: String,
    direct: bool,
) -> Result<serde_json::Value, String> {
    backend::set_direct_core(st.inner(), &name, direct)
}

/// 模型暴露开关（M12-A）：关掉即对客户端隐身。
#[tauri::command]
pub fn set_model_exposed(
    st: TauriState<Arc<State>>,
    name: String,
    model: String,
    exposed: bool,
) -> Result<bool, String> {
    let hit = st
        .store
        .set_model_exposed(&name, &model, exposed)
        .map_err(|e| e.to_string())?;
    // 与 REST 同一套日志码：GUI 里点的开关同样要在日志页留痕
    // （踩过：桌面端隐藏了一批模型后客户端集体 404，日志页却查无此事）。
    if hit {
        crate::gateway::routes::model_log(
            &st,
            if exposed {
                "MD200 model.exposed"
            } else {
                "MD200 model.hidden"
            },
            format!("模型 `{}` 暴露状态改为 {exposed}", model),
            &name,
            json!({ "model": model, "exposed": exposed, "via": "ipc" }),
        );
    }
    Ok(hit)
}

/// 改名后的过渡开关：是否同时接受上游原名。
#[tauri::command]
pub fn set_model_accept(
    st: TauriState<Arc<State>>,
    name: String,
    model: String,
    accept: bool,
) -> Result<bool, String> {
    st.store
        .set_model_accept_upstream(&name, &model, accept)
        .map_err(|e| e.to_string())
}

/// 工种人工声明（11a）：`kind` 取 `chat` / `image_gen` / `tts` / `asr` / `video_gen`，
/// `None` = 清除声明（回落判定链）。非法值在这里就拒，不进库。
#[tauri::command]
pub fn set_model_kind(
    st: TauriState<Arc<State>>,
    name: String,
    model: String,
    kind: Option<String>,
) -> Result<bool, String> {
    let kind = kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            crate::gateway::model_kind::ModelKind::parse(Some(s)).ok_or_else(|| {
                format!("未知工种 `{s}`（合法：chat / image_gen / tts / asr / video_gen）")
            })
        })
        .transpose()?;
    st.store
        .set_model_kind(&name, &model, kind.map(|k| k.as_str()))
        .map_err(|e| e.to_string())
}

/// 模型元数据全量（UI 就地声明入口的数据源）：有效值 + 人工声明 + 后端允许上限 + 手工单价。
#[tauri::command]
pub fn model_meta_get(st: TauriState<Arc<State>>) -> Result<serde_json::Value, String> {
    // 转调共用件：与网关 REST `GET /admin/models/meta` 同一函数（后端页接线片）。
    backend::model_meta_view(st.inner())
}

/// 写模型元数据声明：ctx/output 非 0 = 强制覆盖（超后端允许范围钳到边界）；
/// reasoning/vlm 三态：0 = 自动（跟随探测），1 = 强制开，2 = 强制关。
/// 落库后自动重写受管端的接管配置（元数据变了，客户端里的真值不能留着旧的）。
#[tauri::command]
pub fn model_meta_set(
    st: TauriState<Arc<State>>,
    model: String,
    ctx: i64,
    output: i64,
    reasoning: Option<i64>,
    vlm: Option<i64>,
) -> Result<serde_json::Value, String> {
    backend::model_meta_set_core(st.inner(), &model, ctx, output, reasoning, vlm)
}

/// 写/清模型手工单价（片4，USD / 百万 token）：四维全空 = 清除。
///
/// 单价只影响计价，不改接管配置，无需 resync。
#[tauri::command]
pub fn model_price_set(
    st: TauriState<Arc<State>>,
    model: String,
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
) -> Result<serde_json::Value, String> {
    backend::model_price_set_core(
        st.inner(),
        &model,
        input,
        output,
        cache_read,
        cache_creation,
    )
}

/// 全站「已暴露模型按后端分组」的唯一取数口（fix:model-lists-group-by-backend）。
///
/// 与接管页下拉同源（`takeover::option_groups`：独占模型归自家后端组，多后端
/// 共享的归 `a + b` 组合组，每个模型恰好出现一次），名字就是**暴露名**（没改名时
/// 与上游 id 同名）。只读字段，不改任何既有契约形状；缓存页、门面详情等
/// 列「网关暴露了哪些模型」的地方都从这里取，不许各自反推一遍。
#[tauri::command]
pub fn model_groups(st: TauriState<Arc<State>>) -> Vec<Value> {
    crate::takeover::option_groups_json(&st.store)
}

/// 换暴露名（缺省 = 上游 id）；参数覆盖与缓存策略同事务迁移。
#[tauri::command]
pub fn rename_model(
    st: TauriState<Arc<State>>,
    name: String,
    from: String,
    to: String,
) -> Result<crate::store::RenameOutcome, String> {
    let outcome = st
        .store
        .rename_model(&name, &from, &to)
        .map_err(|e| e.to_string())?;
    // 持久化：改名（暴露名）要回写 config.yaml，否则重启后旧名复活。
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::backend", backend = %name, "persist config.yaml failed: {e}");
    }
    Ok(outcome)
}

/// 从该后端摘掉一个模型（连带清掉它的参数覆盖与缓存策略）。
#[tauri::command]
pub fn remove_model(
    st: TauriState<Arc<State>>,
    name: String,
    model: String,
) -> Result<crate::store::RemoveOutcome, String> {
    let outcome = st
        .store
        .remove_model(&name, &model)
        .map_err(|e| e.to_string())?;
    // 持久化：摘模型要回写 config.yaml，否则重启后模型被 yaml 原样灌回。
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::backend", backend = %name, "persist config.yaml failed: {e}");
    }
    Ok(outcome)
}

#[tauri::command]
pub fn delete_backend(
    st: TauriState<Arc<State>>,
    name: String,
) -> Result<crate::store::DeleteOutcome, String> {
    // halogen 是速率标定与 halogen/gufo 控制台的锚点，删掉就把那两块打空——一律拒绝，
    // 想停走「停用」或切引擎（UI 那边同步换成锁图标 + 说明弹窗，不让人撞墙试）。
    let row = st
        .store
        .backend_by_name(&name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("没有名为 `{name}` 的后端"))?;
    let anchor_taken = crate::engine::halogen_anchor_taken(
        st.store
            .list_backends()
            .map_err(|e| e.to_string())?
            .iter()
            .map(|b| b.name.as_str()),
    );
    if crate::engine::is_protected_halogen(&row.name, row.engine.as_deref(), anchor_taken) {
        return Err(crate::engine::HALOGEN_PROTECTED.to_string());
    }
    let outcome = st
        .store
        .delete_backend(&name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("没有名为 `{name}` 的后端"))?;
    // 持久化：删后端要回写 config.yaml，否则下次启动 seed_backends 会复活它。
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::backend", backend = %name, "persist config.yaml failed: {e}");
    }
    Ok(outcome)
}

/// 控制台页「启动 / 停止」按钮：跑该后端配置的本机脚本（见 `services::script`）。
///
/// 只经 IPC 暴露、不给 REST：让远端触发本机脚本的暴露面，比现有的「改一条配置」
/// 大得多，而收益只是省一次点按钮。
#[tauri::command]
pub async fn run_backend_script(
    st: TauriState<'_, Arc<State>>,
    name: String,
    action: String,
) -> Result<serde_json::Value, String> {
    // 动作走白名单再取后端：它是分支键，别让任意字符串流进日志与输出。
    let row = st
        .store
        .backend_by_name(&name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("没有名为 `{name}` 的后端"))?;
    let out = match action.as_str() {
        "start" => script::start(&st.config.data_dir(), &row).await?,
        "stop" => script::stop(&row).await?,
        other => return Err(format!("未知动作 `{other}`（只认 start / stop）")),
    };
    st.log.log(crate::gateway::log::Event {
        level: if out.ok {
            crate::gateway::log::Level::Info
        } else {
            crate::gateway::log::Level::Warn
        },
        code: if action == "start" {
            "BE330 backend.script_started"
        } else {
            "BE331 backend.script_stopped"
        },
        message: if action == "start" {
            "backend start script run"
        } else {
            "backend stop script run"
        },
        request_id: None,
        backend: Some(name.as_str()),
        model: None,
        extra: serde_json::json!({
            "action": action,
            "ok": out.ok,
            "pid": out.pid,
            "exit_code": out.exit_code,
        }),
    });
    serde_json::to_value(out).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn probe_backend(
    st: TauriState<'_, Arc<State>>,
    name: String,
) -> Result<ProbeOutcome, String> {
    // Owned clone so the future does not borrow the tauri State guard.
    let store = st.store.clone();
    backend::probe(&store, &name).await
}

/// 批量探测控制台可用性（控制台页标签过滤，fix 片②）。纯读、零副作用：
/// 不写库、不改 `health_state`、不下发配置。`ids` 为空 = 全部待判定后端
/// （halogen/gufo 原生面板在 Rust 侧就排除，前端不会再拿它们当健康信号）。
///
/// 返回 `{ "<后端 id>": ConsoleVerdict }`（形状见 `gateway::console::ConsoleVerdict`，
/// 前端类型镜像在 `ui/src/lib/ipc.ts`）。
#[tauri::command]
pub async fn probe_consoles(
    st: TauriState<'_, Arc<State>>,
    ids: Vec<i64>,
) -> Result<serde_json::Value, String> {
    let out = crate::gateway::console::probe_batch(&st, &ids).await;
    let mut map = serde_json::Map::new();
    for (id, v) in out {
        let val = serde_json::to_value(v).map_err(|e| e.to_string())?;
        map.insert(id.to_string(), val);
    }
    Ok(serde_json::Value::Object(map))
}

/// 「扫描模型」按钮背后：只读探一把，不写库（勾选与保存由前端负责）。
#[tauri::command]
pub async fn probe_models(
    input: crate::services::discover::DiscoverInput,
) -> Result<serde_json::Value, String> {
    let found = crate::services::discover::discover(&input).await?;
    serde_json::to_value(found).map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
pub struct ShellStatus {
    pub version: String,
    pub listen: String,
    pub uptime_ms: u128,
    pub backends: usize,
    pub today_requests: i64,
    pub today_tokens: i64,
    /// 菜单栏快速启停的当前态（true = 暂停接单）。
    pub paused: bool,
    /// 网关访问令牌（未设 = null）：控制台 iframe 发不出自定义请求头，
    /// 只能把令牌拼进 `/console/:id?access_token=…` 的 URL（见 gateway/auth）。
    pub access_token: Option<String>,
}

#[tauri::command]
pub fn get_status(st: TauriState<Arc<State>>) -> Result<ShellStatus, String> {
    let day_start = now_ms() - (now_ms() % 86_400_000);
    let usage = st
        .store
        .usage_summary(day_start, now_ms())
        .unwrap_or_default();
    Ok(ShellStatus {
        version: crate::VERSION.to_string(),
        listen: format!("{}:{}", st.config.server.host, st.listen_port()),
        uptime_ms: st.uptime_ms(),
        backends: st.store.list_backends().map(|v| v.len()).unwrap_or(0),
        today_requests: usage.requests,
        today_tokens: usage.input_tokens + usage.output_tokens,
        paused: st.is_paused(),
        access_token: st.config.server.token().map(str::to_string),
    })
}

/// 暂停/恢复接单（与菜单栏同一个开关）。返回切换后的状态。
#[tauri::command]
pub fn set_paused(st: TauriState<'_, Arc<State>>, paused: bool) -> Result<bool, String> {
    let changed = st.set_paused(paused);
    if changed {
        let (code, message) = if paused {
            (
                "GW410 gateway.paused",
                "gateway stopped accepting inference traffic",
            )
        } else {
            (
                "GW411 gateway.resumed",
                "gateway resumed accepting inference traffic",
            )
        };
        st.log.log(crate::gateway::log::Event {
            level: crate::gateway::log::Level::Info,
            code,
            message,
            request_id: None,
            backend: None,
            model: None,
            extra: serde_json::json!({ "via": "ipc" }),
        });
    }
    Ok(st.is_paused())
}

/// 单独更新控制台「入口设置」卡：地址 / 凭据 / 启停脚本（空串=清除）。
#[tauri::command]
pub fn set_backend_console(
    st: TauriState<Arc<State>>,
    name: String,
    webui_url: Option<String>,
    webui_user: Option<String>,
    webui_password: Option<String>,
    start_script: Option<String>,
    stop_script: Option<String>,
) -> Result<bool, String> {
    st.store
        .set_backend_console(
            &name,
            webui_url.as_deref(),
            webui_user.as_deref(),
            webui_password.as_deref(),
            start_script.as_deref(),
            stop_script.as_deref(),
        )
        .map_err(|e| e.to_string())
}
