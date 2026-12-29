//! 跨机机器管理 IPC（计划 2026-12-28-跨机代理接管与同步 D3）。
//!
//! CRUD 校验全在 `Store` 的机器方法里（与网关 HTTP 出口共用同一批方法，AGENTS 铁律 3）；
//! 连通测试在 `services::machines`。本文件只做参数搬运，错误统一 `to_string` 成中人话。

use crate::gateway::State;
use crate::services::machines::{self, MachineInput};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::State as TauriState;

#[tauri::command]
pub fn machines_list(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    let rows = st.store.list_machines().map_err(|e| e.to_string())?;
    Ok(json!({ "items": rows.iter().map(machines::view).collect::<Vec<_>>() }))
}

#[tauri::command]
pub fn machines_create(
    st: TauriState<'_, Arc<State>>,
    input: MachineInput,
) -> Result<Value, String> {
    let row = st
        .store
        .add_machine(
            &input.name,
            &input.ssh_host,
            &input.ssh_user,
            &input.lan_ip,
            input.token_ref.as_deref().unwrap_or(""),
        )
        .map_err(|e| e.to_string())?;
    Ok(json!({ "item": machines::view(&row) }))
}

#[tauri::command]
pub fn machines_update(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    input: MachineInput,
) -> Result<Value, String> {
    if !st
        .store
        .update_machine(
            id,
            &input.name,
            &input.ssh_host,
            &input.ssh_user,
            &input.lan_ip,
            input.token_ref.as_deref().unwrap_or(""),
        )
        .map_err(|e| e.to_string())?
    {
        return Err("机器不存在".into());
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub fn machines_set_enabled(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    enabled: bool,
) -> Result<Value, String> {
    if !st
        .store
        .set_machine_enabled(id, enabled)
        .map_err(|e| e.to_string())?
    {
        return Err("机器不存在".into());
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub fn machines_delete(st: TauriState<'_, Arc<State>>, id: i64) -> Result<Value, String> {
    if !st.store.delete_machine(id).map_err(|e| e.to_string())? {
        return Err("机器不存在".into());
    }
    Ok(json!({ "ok": true }))
}

/// SSH 连通测试。首连返回 `{status: "needs_confirmation", fingerprint}`，
/// UI 展示指纹让用户确认后带 `confirm: true` 重发（评审 P1-11：不静默信任）。
#[tauri::command]
pub async fn machines_test(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    confirm: Option<bool>,
) -> Result<Value, String> {
    let m = st
        .store
        .get_machine(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    machines::test_connection(&st, &m, confirm.unwrap_or(false)).await
}

/// 立即扫描一台机器（片③）：探测 + 读回评测 + 台账 diff，返回最新台账。
#[tauri::command]
pub async fn machines_scan(st: TauriState<'_, Arc<State>>, id: i64) -> Result<Value, String> {
    let items = crate::services::machine_scan::scan_machine(&st, id).await?;
    Ok(json!({ "items": items }))
}

// —— 跨机扫描设置（计划 2026-12-28-跨机 D4 / 片⑦）：扫描间隔 + 漂移自动修复开关 ——
// settings 表读写，与 `monitor.auto_float` 同模式；扫描任务每轮重读，改设置无需重启。

/// 读扫描间隔（秒；0=关定时扫描）。
#[tauri::command]
pub fn machines_scan_interval_get(st: TauriState<'_, Arc<State>>) -> Result<u64, String> {
    Ok(crate::services::machine_scan::scan_interval_secs(&st))
}

/// 写扫描间隔（秒；0=关）。非法值（负数/超上限）拒绝。
#[tauri::command]
pub fn machines_scan_interval_set(
    st: TauriState<'_, Arc<State>>,
    secs: u64,
) -> Result<u64, String> {
    const MAX: u64 = 86_400; // 24h 上限，防手滑写个天文数字
    if secs > MAX {
        return Err(format!("扫描间隔超上限（{MAX}s）"));
    }
    st.store
        .set_setting(
            crate::services::machine_scan::SCAN_INTERVAL_SETTING,
            &secs.to_string(),
        )
        .map_err(|e| e.to_string())?;
    Ok(secs)
}

/// 读漂移自动修复开关（默认开）。
#[tauri::command]
pub fn machines_auto_repair_get(st: TauriState<'_, Arc<State>>) -> Result<bool, String> {
    Ok(crate::services::machine_scan::auto_repair_enabled(&st))
}

/// 写漂移自动修复开关（即时生效，下一轮扫描读新值）。
#[tauri::command]
pub fn machines_auto_repair_set(st: TauriState<'_, Arc<State>>, on: bool) -> Result<bool, String> {
    st.store
        .set_setting(
            crate::services::machine_scan::AUTO_REPAIR_SETTING,
            if on { "true" } else { "false" },
        )
        .map_err(|e| e.to_string())?;
    Ok(on)
}

/// 读取一台机器的代理台账（最近一次扫描结果，不触发 SSH）。
#[tauri::command]
pub fn machines_agents(st: TauriState<'_, Arc<State>>, id: i64) -> Result<Value, String> {
    if st
        .store
        .get_machine(id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err("机器不存在".into());
    }
    let items = st
        .store
        .list_machine_agents(id)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "items": items }))
}

/// 显式「纳管」某台机器的某个代理端（片③）：记下纳管意图，后续同步广播据此纳入。
#[tauri::command]
pub fn machines_adopt(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    app: String,
) -> Result<Value, String> {
    crate::services::machine_scan::adopt(&st, id, &app)?;
    Ok(json!({ "ok": true }))
}

// —— 跨机远端接管写路径（计划 2026-12-28-跨机 D1 / 片④）：claude 单端先行 ——
// 六动作与网关 REST `/admin/machines/:id/takeover/claude/*` 转调同一批
// `services::machine_takeover` 函数（AGENTS 铁律 3：一条业务规则只写一处）。
// 每机串行锁、漂移守卫、远端备份语义都在服务层，这里只做参数搬运。

/// 远端 claude 接管（写远端 `~/.claude/settings.json`，立远端原件备份）。
#[tauri::command]
pub async fn machine_takeover_apply(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    crate::services::machine_takeover::claude_apply(&st, id).await
}

/// 远端 claude 切模型/分配（`selection` 同本地 `takeover_model_set` 的期望值形状）。
#[tauri::command]
pub async fn machine_takeover_set_model(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    selection: crate::takeover::Selection,
) -> Result<Value, String> {
    crate::services::machine_takeover::claude_set_model(&st, id, selection).await
}

/// 远端 claude 同步（按该机器端点重写受管端；未接管/已回滚的端自动跳过）。
#[tauri::command]
pub async fn machine_takeover_resync(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    let reports = crate::services::machine_takeover::machine_resync(&st, id).await?;
    Ok(json!({ "reports": reports }))
}

/// 远端 claude 回滚（还原接管前原件）。
#[tauri::command]
pub async fn machine_takeover_revert(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    crate::services::machine_takeover::claude_revert(&st, id).await
}

/// 远端 claude 备份列表（`takeover-backups` 在远端 home 下）。
#[tauri::command]
pub async fn machine_takeover_backups(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    let backups = crate::services::machine_takeover::claude_list_backups(&st, id).await?;
    Ok(json!({ "backups": backups }))
}

/// 还原远端某份备份。
#[tauri::command]
pub async fn machine_takeover_restore_backup(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    backup_id: String,
) -> Result<Value, String> {
    crate::services::machine_takeover::claude_restore_backup(&st, id, backup_id).await
}

// —— 跨机技能部署（计划 2026-12-28-跨机 D6 / 片⑥）：强制 Copy + 记账哈希鉴定 ——
// 四动作与网关 REST `/admin/machines/:id/skills*` 转调同一批
// `services::machine_skill` 函数（AGENTS 铁律 3：一条业务规则只写一处）。
// 每机串行锁、Foreign 守卫、纳管动作都在服务层，这里只做参数搬运。

/// 部署技能到远端某客户端（强制 Copy；无记账+远端有 = Foreign 拒动）。
#[tauri::command]
pub async fn machine_skill_deploy(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    dir: String,
    app: String,
) -> Result<Value, String> {
    crate::services::machine_skill::deploy(&st, id, &dir, &app).await
}

/// 纳管远端现有技能目录（评审 P2-4：把远端现哈希写入记账，此后按我方条目管理）。
#[tauri::command]
pub async fn machine_skill_adopt(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    dir: String,
    app: String,
) -> Result<Value, String> {
    crate::services::machine_skill::adopt_existing(&st, id, &dir, &app).await
}

/// 某机器的技能部署记账（矩阵机器维度数据源）。
#[tauri::command]
pub async fn machine_skill_ledger(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    let rows = crate::services::machine_skill::ledger(&st, id)?;
    Ok(json!({ "ledger": rows }))
}

/// 卸载远端某技能（仅移除有记账且哈希相符的我方部署；Foreign/已漂移拒动）。
#[tauri::command]
pub async fn machine_skill_uninstall(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    dir: String,
    app: String,
) -> Result<Value, String> {
    crate::services::machine_skill::uninstall_remote(&st, id, &dir, &app).await
}
