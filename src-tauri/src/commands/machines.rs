//! 跨机机器管理 IPC（计划 2026-12-28-跨机代理接管与同步 D3）。
//!
//! CRUD 校验全在 `Store` 的机器方法里（与网关 HTTP 出口共用同一批方法，AGENTS 铁律 3）；
//! 连通测试在 `services::machines`。本文件只做参数搬运，错误统一 `to_string` 成中人话。

use crate::gateway::State;
use crate::services::machines::{self, MachineInput};
use crate::takeover::ClientApp;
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
    // 删机器 ⇒ 它的每机每端钥匙批量停用（跨机速率面板片②：吊销留痕、不自动删）。
    // 删除成功才停：删除失败时钥匙还属于活机器，不能停。
    crate::services::machines::disable_machine_keys(&st.store, id);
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

/// 远端接管（写远端客户端配置，立远端原件备份），八端通用；`app` 缺省 claude（向后兼容）。
#[tauri::command]
pub async fn machine_takeover_apply(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    app: Option<String>,
) -> Result<Value, String> {
    let app = parse_takeover_app(app.as_deref())?;
    crate::services::machine_takeover::machine_apply(&st, id, app).await
}

/// 远端切模型/分配（`selection` 同本地 `takeover_model_set` 的期望值形状），八端通用。
#[tauri::command]
pub async fn machine_takeover_set_model(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    selection: crate::takeover::Selection,
    app: Option<String>,
) -> Result<Value, String> {
    let app = parse_takeover_app(app.as_deref())?;
    crate::services::machine_takeover::machine_set_model(&st, id, app, selection).await
}

/// 远端全端同步（按该机器端点重写受管端；未接管/已回滚的端自动跳过）。
#[tauri::command]
pub async fn machine_takeover_resync(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    let reports = crate::services::machine_takeover::machine_resync(&st, id).await?;
    Ok(json!({ "reports": reports }))
}

/// 远端回滚（还原接管前原件），八端通用。
#[tauri::command]
pub async fn machine_takeover_revert(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    app: Option<String>,
) -> Result<Value, String> {
    let app = parse_takeover_app(app.as_deref())?;
    crate::services::machine_takeover::machine_revert(&st, id, app).await
}

/// 远端备份列表（`takeover-backups` 在远端 home 下；跨端，不按 app 分）。
#[tauri::command]
pub async fn machine_takeover_backups(
    st: TauriState<'_, Arc<State>>,
    id: i64,
) -> Result<Value, String> {
    let backups = crate::services::machine_takeover::machine_list_backups(&st, id).await?;
    Ok(json!({ "backups": backups }))
}

/// 还原远端某份备份（跨端：备份 id 自带客户端名）。
#[tauri::command]
pub async fn machine_takeover_restore_backup(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    backup_id: String,
) -> Result<Value, String> {
    crate::services::machine_takeover::machine_restore_backup(&st, id, backup_id).await
}

/// 接管端点解析：缺省 claude（老调用方不传 app，向后兼容）；非法端名中人话拒绝。
fn parse_takeover_app(app: Option<&str>) -> Result<crate::takeover::ClientApp, String> {
    crate::takeover::ClientApp::parse(app.unwrap_or("claude"))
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

/// 部署速率面板到远端机器（跨机速率面板片③）：面板数 = 本机网关真值（估算关）；
/// 远端缺 CLI 的端如实报、不硬装。与一键链尾同一服务（铁律 3）。
#[tauri::command]
pub async fn machine_ext_install(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    apps: Vec<String>,
) -> Result<Value, String> {
    if apps.is_empty() {
        return Err("请指定至少一个端".into());
    }
    let apps: Vec<ClientApp> = apps.iter().map(|a| ClientApp::parse(a)).collect::<Result<_, _>>()?;
    crate::services::machine_ext::install(&st, id, apps).await
}

/// 纳管远端现有速率面板文件（跨机速率面板片③：把远端现哈希写入记账，此后按我方条目管理）。
#[tauri::command]
pub async fn machine_ext_adopt(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    app: String,
) -> Result<Value, String> {
    crate::services::machine_ext::adopt_existing(&st, id, &app).await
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

// —— 局域网候选机发现（计划 2026-12-29-跨机发现与免密引导 片① / 功能 1）——
// 只读端口探测：列本子网内开 SSH 的主机供勾选预填。三道闸不绕（决策 2）：
// 发现只列候选，添机器仍走连通测试的首连指纹确认，纳管仍是显式动作。

/// 扫局域网候选机。返回本机 /24 段与开 SSH 的主机清单（已登记的标 `registered`）。
/// 转调 `services::machine_discover::discover`——与网关 REST 出口同源（铁律 3）。
#[tauri::command]
pub async fn machines_discover(st: TauriState<'_, Arc<State>>) -> Result<Value, String> {
    crate::services::machine_discover::discover(&st).await
}

// —— 一次性密码推公钥（计划 2026-12-29-跨机发现与免密引导 功能 2/3）——
// 密码仅内存、不落盘、不进日志（决策 2）；推完必须「只许密钥」回连验证才算成立。
// 公钥记账（V21 machine_keys）让这份持久授权可收回（决策 5）。

/// 本机可用公钥清单（只列 `.pub`，私钥一律不读不碰）。
/// 转调 `services::machine_key::local_pubkey_items`——与网关 REST 出口同源（铁律 3）。
#[tauri::command]
pub fn machine_keys_local() -> Result<Value, String> {
    Ok(json!({ "items": crate::services::machine_key::local_pubkey_items() }))
}

/// 推公钥到某机器：一次性密码经 askpass 传递（不进 argv、不落盘），
/// 装钥后用「只许密钥登录」回连验证；验证通过才记账。
#[tauri::command]
pub async fn machine_key_push(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    path: String,
    password: String,
) -> Result<Value, String> {
    let out =
        crate::services::machine_key::push_key(&st, id, std::path::Path::new(&path), password)
            .await?;
    Ok(json!({ "outcome": out }))
}

/// 某机器的公钥记账（撤销列表数据源；`present=false` 表示本机已无该文件）。
#[tauri::command]
pub fn machine_key_ledger(st: TauriState<'_, Arc<State>>, id: i64) -> Result<Value, String> {
    let items = crate::services::machine_key::ledger(&st, id)?;
    Ok(json!({ "items": items }))
}

/// 撤销：从远端 `authorized_keys` 摘掉记账里那把公钥并清记账（后悔药）。
#[tauri::command]
pub async fn machine_key_revoke(
    st: TauriState<'_, Arc<State>>,
    id: i64,
    path: String,
) -> Result<Value, String> {
    let ok = crate::services::machine_key::revoke_key(&st, id, &path).await?;
    Ok(json!({ "revoked": ok }))
}
