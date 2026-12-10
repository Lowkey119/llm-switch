//! 网关钥匙管理卡 IPC（计划 docs/plans/2026-12-09-网关客户端自定义钥匙.md）。
//!
//! 安全口径：界面上完整明文只在**创建成功那一刻**出现一次（随后只留脱敏值，
//! 列表接口恒脱敏、头 4 尾 4）；此后要再用完整钥匙只有一条受控通道——
//! [`gateway_keys_secret`] 按需取出、**直达剪贴板，不在屏幕渲染**（本机 IPC 与
//! 创建响应同一信任域）。钥匙只用于开自家网关的门——转发给上游时凭据味的
//! query 早被剥掉（gateway::auth 的 `sanitize_forwarded_query`），请求头由
//! forwarder 按后端登记的密钥重建，不带客户端凭据。

use crate::gateway::State;
use crate::types::GatewayKeyRow;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

/// 脱敏：头 4 尾 4 中间省略号（钥匙至少 12 位，头尾不会重叠）；过短的全遮。
fn mask_key(key: &str) -> String {
    let n = key.chars().count();
    if n <= 8 {
        return "•".repeat(n);
    }
    let head: String = key.chars().take(4).collect();
    let tail: String = key.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

/// 列表视图：绝不带明文 `key` 字段。
fn view(row: &GatewayKeyRow) -> Value {
    json!({
        "id": row.id,
        "name": row.name,
        "key_masked": mask_key(&row.key),
        "enabled": row.enabled,
        "created_at": row.created_at,
        "last_used_at": row.last_used_at,
    })
}

#[tauri::command]
pub fn gateway_keys_list(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    let rows = st.store.list_gateway_keys().map_err(|e| e.to_string())?;
    Ok(json!({
        "items": rows.iter().map(view).collect::<Vec<_>>(),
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
        None => format!("lsk-{}", uuid::Uuid::new_v4().simple()),
    };
    let row = st
        .store
        .add_gateway_key(&input.name, &key)
        .map_err(|e| e.to_string())?;
    // secret 仅此一次；此后前端手里只有脱敏值。
    Ok(json!({ "item": view(&row), "secret": row.key }))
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
#[tauri::command]
pub fn gateway_keys_secret(st: TauriState<'_, Arc<State>>, id: i64) -> Result<String, String> {
    let rows = st.store.list_gateway_keys().map_err(|e| e.to_string())?;
    rows.into_iter()
        .find(|k| k.id == id)
        .map(|k| k.key)
        .ok_or_else(|| "钥匙不存在".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_head_and_tail_only() {
        // 常规长度钥匙：头 4 + … + 尾 4（测试值刻意避开任何密钥形态字面量，
        // 公开仓推送门禁会扫 sk-* 一类形状——真钥匙永远不该以字面量出现在源码里）
        assert_eq!(mask_key("test-key-value-1234chars"), "test…hars");
        // 12 位下限：头尾不重叠
        assert_eq!(mask_key("abcdefghijkl"), "abcd…ijkl");
        // 过短全遮，不透任何真实字符
        assert_eq!(mask_key("abc"), "•••");
        assert_eq!(mask_key(""), "");
    }

    #[test]
    fn view_never_contains_plaintext() {
        let row = GatewayKeyRow {
            id: 1,
            name: "书房笔记本".into(),
            key: "secret-value-123456".into(),
            enabled: true,
            created_at: 0,
            last_used_at: None,
        };
        let v = view(&row);
        assert!(v.get("key").is_none(), "列表视图不得带明文 key 字段");
        assert_eq!(v["key_masked"], "secr…3456");
        assert_eq!(v["name"], "书房笔记本");
    }
}
