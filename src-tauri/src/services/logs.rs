//! 日志管理共用核心（计划《网页版远程操控》观测页接线片）：
//! 桌面 IPC（`commands/logs.rs`）与网关 HTTP（`gateway/routes.rs`）**转调同一函数**，
//! 口径由结构成立而非文档承诺（片②⑤⑥ 同一打法）。
//!
//! 这里只放有共享价值的编排；纯查询（`store.query_logs`）两边本来就直吃 store，
//! 不必再包一层。导出序列化单独成纯函数：行由调用方按各自的 limit 口径取好送来。

use crate::gateway::State;
use crate::types::LogRow;
use serde_json::{json, Value};

/// 日志页三个过滤下拉的选项：日志真值里出现过的后端 / 模型 / 机器 id（DISTINCT）。
/// 机器从日志取而非 machines 表——删机/改名后历史行仍筛得出（与 backends/models 同口径）。
pub fn facets(st: &State) -> Result<Value, String> {
    let (backends, models, machines) = st.store.log_facets().map_err(|e| e.to_string())?;
    Ok(json!({ "backends": backends, "models": models, "machines": machines }))
}

/// NDJSON 序列化（一行一条 JSON，UTF-8）。查询与 limit 口径归调用方
/// （桌面与 REST 的历史默认不同：query 200/2000，export 10k/100k）。
pub fn export_ndjson(rows: &[LogRow]) -> Result<String, String> {
    let mut out = String::new();
    for r in rows {
        out.push_str(&serde_json::to_string(r).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    Ok(out)
}

/// 清理 before_ts 之前的日志行，返回删掉的行数。
pub fn purge(st: &State, before_ts: i64) -> Result<usize, String> {
    st.store
        .purge_logs_before(before_ts)
        .map_err(|e| e.to_string())
}

/// 当前生效级别：settings 覆盖 > config.logs.level（与 IPC 逐字一致）。
pub fn level_get(st: &State) -> Result<String, String> {
    Ok(st
        .store
        .get_setting("logs.level")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| st.config.logs.level.clone()))
}

/// 热改级别（EnvFilter 指令串）并持久化 + 留 LG300 痕（与 IPC 逐字一致）。
pub fn level_set(st: &State, level: &str) -> Result<(), String> {
    crate::gateway::loglevel::set_level(level)?;
    st.store
        .set_setting("logs.level", level)
        .map_err(|e| e.to_string())?;
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "LG300 log.level_changed",
        message: &format!("log level set to {level}"),
        request_id: None,
        backend: None,
        model: None,
        extra: serde_json::json!({ "level": level }),
    });
    Ok(())
}
