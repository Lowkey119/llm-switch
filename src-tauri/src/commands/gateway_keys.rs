//! 网关钥匙管理卡 IPC（计划 docs/plans/archive/2026-12-09-网关客户端自定义钥匙.md）。
//!
//! 安全口径：界面上完整明文只在**创建成功那一刻**出现一次（随后只留脱敏值，
//! 列表接口恒脱敏、头 4 尾 4）；此后要再用完整钥匙只有一条受控通道——
//! [`gateway_keys_secret`] 按需取出、**直达剪贴板，不在屏幕渲染**（本机 IPC 与
//! 创建响应同一信任域）。钥匙只用于开自家网关的门——转发给上游时凭据味的
//! query 早被剥掉（gateway::auth 的 `sanitize_forwarded_query`），请求头由
//! forwarder 按后端登记的密钥重建，不带客户端凭据。
//!
//! 脱敏视图 / 列表形状 / 生成规则**不在本文件重复实现**，一律走
//! [`crate::services::gateway_keys`]——网页版（网关 `/admin/keys*`）与桌面端读到的
//! 字段名与脱敏规则必须逐字一致，两处各写一份迟早漂（AGENTS 铁律 3）。

use crate::gateway::State;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

#[tauri::command]
pub fn gateway_keys_list(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    let rows = st.store.list_gateway_keys().map_err(|e| e.to_string())?;
    Ok(json!({
        "items": rows.iter().map(crate::services::gateway_keys::view).collect::<Vec<_>>(),
        "max": crate::store::Store::MAX_GATEWAY_KEYS,
    }))
}

#[derive(serde::Deserialize)]
pub struct GatewayKeyCreateInput {
    pub name: String,
    /// 空 = 系统生成随机强钥匙（`lsk-` 前缀 + 32 位 hex，约 122 bit 熵）。
    #[serde(default)]
    pub key: Option<String>,
}

#[tauri::command]
pub fn gateway_keys_create(
    st: TauriState<'_, Arc<State>>,
    input: GatewayKeyCreateInput,
) -> Result<Value, String> {
    let key = match input.key.filter(|k| !k.trim().is_empty()) {
        Some(k) => k.trim().to_string(),
        None => crate::services::gateway_keys::generate(),
    };
    let row = st
        .store
        .add_gateway_key(&input.name, &key)
        .map_err(|e| e.to_string())?;
    // secret 仅此一次；此后前端手里只有脱敏值。
    Ok(json!({
        "item": crate::services::gateway_keys::view(&row),
        "secret": row.key,
    }))
}

#[tauri::command]
pub fn gateway_keys_rename(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    name: String,
) -> Result<Value, String> {
    if !st
        .store
        .rename_gateway_key(id, &name)
        .map_err(|e| e.to_string())?
    {
        return Err("钥匙不存在".into());
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub fn gateway_keys_set_enabled(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    enabled: bool,
) -> Result<Value, String> {
    if !st
        .store
        .set_gateway_key_enabled(id, enabled)
        .map_err(|e| e.to_string())?
    {
        return Err("钥匙不存在".into());
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub fn gateway_keys_delete(st: TauriState<'_, Arc<State>>, id: i64) -> Result<Value, String> {
    if !st.store.delete_gateway_key(id).map_err(|e| e.to_string())? {
        return Err("钥匙不存在".into());
    }
    Ok(json!({ "ok": true }))
}

/// 按需取完整钥匙：前端拿到后**直接写剪贴板**，不在界面渲染明文
/// （决策口径「明文只在创建那一刻显示、之后不再明文回显」的配套复制通道）。
///
/// **这条通道只在桌面 IPC**：网关 HTTP 侧刻意没有对应的明文重取端点
/// （见 `services/gateway_keys.rs` 模块头与 `/admin/keys*` 的注释）。
#[tauri::command]
pub fn gateway_keys_secret(st: TauriState<'_, Arc<State>>, id: i64) -> Result<String, String> {
    let rows = st.store.list_gateway_keys().map_err(|e| e.to_string())?;
    rows.into_iter()
        .find(|k| k.id == id)
        .map(|k| k.key)
        .ok_or_else(|| "钥匙不存在".to_string())
}
