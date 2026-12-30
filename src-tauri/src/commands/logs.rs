//! 日志页 IPC：运行日志查询与清理（访问日志走 usage 接口）。

use crate::gateway::State;
use crate::types::LogQuery;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

#[derive(Debug, serde::Deserialize)]
pub struct LogQueryInput {
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub only_errors: bool,
    /// 准入日志按钥匙名筛（AU200 的 extra $.key 精确匹配）。
    #[serde(default)]
    pub key_name: Option<String>,
    /// 跨机事件按机器筛（MC1xx–MC4xx 的 extra $.machine_id 精确匹配）。
    /// 按 id 不按名字——机器改名后名字筛会漏掉改名前的行。
    #[serde(default)]
    pub machine_id: Option<i64>,
    /// 时间窗（毫秒时间戳）；None = 不限。**IPC 侧此前硬传 None**，
    /// 而 store 与 REST 都支持——片④ 把它接通，否则「按时间过滤」只在网页版能用。
    #[serde(default)]
    pub from: Option<i64>,
    #[serde(default)]
    pub to: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[tauri::command]
pub fn logs_query(st: TauriState<Arc<State>>, input: LogQueryInput) -> Result<Value, String> {
    let rows = st
        .store
        .query_logs(&LogQuery {
            from: input.from,
            to: input.to,
            level: input.level,
            backend: input.backend,
            model: input.model,
            request_id: input.request_id,
            auth_key: input.key_name,
            machine_id: input.machine_id,
            text: input.text,
            only_errors: input.only_errors,
            limit: input.limit.unwrap_or(200).min(2000),
            offset: input.offset.unwrap_or(0),
        })
        .map_err(|e| e.to_string())?;
    serde_json::to_value(rows).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn logs_purge(st: TauriState<Arc<State>>, before_ts: i64) -> Result<usize, String> {
    // 转调共用件：与网关 REST `POST /admin/logs/purge` 同一函数（观测页接线片）。
    crate::services::logs::purge(&st, before_ts)
}

/// 日志页两个过滤下拉的选项：日志真值里出现过的后端 / 模型名（DISTINCT）。
#[tauri::command]
pub fn logs_facets(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    // 转调共用件：与网关 REST `GET /admin/logs/facets` 同一函数。
    crate::services::logs::facets(&st)
}

/// 导出 NDJSON（一行一条 JSON，UTF-8）；沿用查询过滤器。
#[tauri::command]
pub fn logs_export(st: TauriState<'_, Arc<State>>, input: LogQueryInput) -> Result<String, String> {
    let rows = st
        .store
        .query_logs(&LogQuery {
            from: input.from,
            to: input.to,
            level: input.level,
            backend: input.backend,
            model: input.model,
            request_id: input.request_id,
            auth_key: input.key_name,
            machine_id: input.machine_id,
            text: input.text,
            only_errors: input.only_errors,
            limit: input.limit.unwrap_or(10_000).min(100_000),
            offset: input.offset.unwrap_or(0),
        })
        .map_err(|e| e.to_string())?;
    // 序列化转调共用件：与网关 REST `GET /admin/logs/export` 同一函数。
    crate::services::logs::export_ndjson(&rows)
}

/// 网关日志保留策略：生效值 = settings 覆盖，未覆盖回落配置文件。
#[tauri::command]
pub fn logs_retention(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    Ok(json!({
        "retention_days": crate::gateway::maintenance::log_retention_days(&st),
        "max_mb": crate::gateway::maintenance::log_max_mb(&st),
    }))
}

/// 保存保留策略（settings 覆盖持久化）：维护 tick 每轮现读，保存即下一轮生效。
#[tauri::command]
pub fn set_logs_retention(
    st: TauriState<'_, Arc<State>>,
    retention_days: i64,
    max_mb: i64,
) -> Result<bool, String> {
    if !(1..=3650).contains(&retention_days) {
        return Err("保留天数需在 1~3650 之间".into());
    }
    if !(1..=1024).contains(&max_mb) {
        return Err("体积预算需在 1~1024 MB 之间".into());
    }
    st.store
        .set_setting("logs.retention_days", &retention_days.to_string())
        .map_err(|e| e.to_string())?;
    st.store
        .set_setting("logs.max_mb", &max_mb.to_string())
        .map_err(|e| e.to_string())?;
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "LG301 logs.retention_changed",
        message: &format!("log retention set to {retention_days}d / {max_mb}MB"),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "retention_days": retention_days, "max_mb": max_mb }),
    });
    Ok(true)
}

#[tauri::command]
pub fn get_log_level(st: TauriState<'_, Arc<State>>) -> Result<String, String> {
    // 转调共用件：与网关 REST `GET /admin/logs/level` 同一函数。
    crate::services::logs::level_get(&st)
}

/// 热改级别（EnvFilter 指令串，如 "info" / "llm_switch=debug"），并持久化。
#[tauri::command]
pub fn set_log_level(st: TauriState<'_, Arc<State>>, level: String) -> Result<(), String> {
    // 转调共用件：与网关 REST `PUT /admin/logs/level` 同一函数（LG300 痕同文）。
    crate::services::logs::level_set(&st, &level)
}
