//! 推理引擎控制台的 IPC 薄壳：逻辑在 `services::halctl`，这里只做通道分派与序列化。
//! 命令只在 `--features gui` 下编译（commands 模块整体 gui 门控）。
//!
//! `ch` 参数选择控制面机位：halogen（缺省，老调用零破坏）或 gufo——同一台 102、
//! 同一套 SSH 故障转移，只是部署目录与脚本名不同（hal.sh/gufo.sh、hal-ver.sh/gu-ver.sh…）。
//! 通道未注册明报错，绝不静默兜底（乱串打到错误机位比报错更糟）。

use crate::gateway::State;
use crate::services::halctl;
use serde_json::Value;
use std::sync::Arc;
use tauri::State as TauriState;

/// 控制台快照：容器状态 + health + cache + metrics（一次 SSH 往返）。
#[tauri::command]
pub async fn halctl_status(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::status(&ctl, c).await
}

/// 启停控制：action ∈ start|stop|restart。start/restart 阻塞到就绪（数分钟）。
#[tauri::command]
pub async fn halctl_control(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    action: String,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::control(&ctl, c, &action).await
}

/// 日志尾读：level ∈ info|debug|trace|raw，复用远端中文渲染器（hal_log_cn.py /
/// gu_log_cn.py），两个引擎各用各的翻译器但同一接口。
#[tauri::command]
pub async fn halctl_logs(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    tail: u32,
    level: String,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::logs(&ctl, c, tail, &level).await
}

/// 版本信息：当前 tag + 本地镜像 + 备份槽 + 官方 tag 列表。
#[tauri::command]
pub async fn halctl_versions(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::versions(&ctl, c).await
}

/// 切到指定版本（更新/恢复共用）。tag 白名单校验在 service 层。
#[tauri::command]
pub async fn halctl_switch(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    tag: String,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::switch_version(&ctl, c, &tag).await
}

/// 把当前版本钉进永久备份槽。
#[tauri::command]
pub async fn halctl_backup(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::backup_set(&ctl, c).await
}

/// 从备份槽恢复（目标 tag 由 102 端读取，不信任前端）。
#[tauri::command]
pub async fn halctl_restore(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::restore(&ctl, c).await
}

/// 删除本地镜像（备份引擎版本）。当前版本与运行中镜像由 102 端拒绝。
#[tauri::command]
pub async fn halctl_image_del(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    tag: String,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::image_delete(&ctl, c, &tag).await
}

/// 参数面板快照：规格 + 当前值 + 命名预设列表。
#[tauri::command]
pub async fn halctl_env(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::env(&ctl, c).await
}

/// 保存参数（空值=移除键）；写 halogen.env / gufo.conf，重启后生效。
#[tauri::command]
pub async fn halctl_env_save(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    values: Value,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::env_save(&ctl, c, values).await
}

/// 把当前参数存成命名预设。
#[tauri::command]
pub async fn halctl_env_preset_save(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    name: String,
    values: Value,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::env_preset_save(&ctl, c, &name, values).await
}

/// 一键应用预设（写参数 + 若在跑则重启）。
///
/// 切档后必须把本仓自己的模型清单跟着拉齐：引擎换了档，`/v1/models` 报的就是
/// 另一套 id 与 ctx，不刷新的话后端页/观测页/已接管代理全停在上一档（实报 bug）。
/// 刷新一律走 `panel::refresh_one`（⟳ 同一条链：探活 → 发现 → 回写 → 接管重下发），
/// 失败不影响切档结果本身（参数已经写成功了），只在 output 里如实追加一行。
#[tauri::command]
pub async fn halctl_env_preset_apply(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    name: String,
) -> Result<Value, String> {
    let engine = ch.clone().unwrap_or_else(|| "halogen".into());
    let (ctl, c) = halctl::dispatch(&st, Some(engine.clone()))?;
    let mut r = halctl::env_preset_apply(&ctl, c, &name).await?;
    if r["ok"].as_bool() != Some(true) {
        return Ok(r);
    }
    let (warnings, resynced) = halctl::align_after_switch(&st, &engine).await;
    r["align_warnings"] = Value::Array(warnings);
    // 只有真发生过接管配置写入（或写入出错）才计 >0；一个都没有时前端不许宣称「已重写」。
    r["resynced"] = serde_json::json!(resynced);
    Ok(r)
}

/// 后端页模型开关切档（计划 2026-12-21）：公开名 → 档位预设 → 快照当前槽 → 套用目标槽 → 对齐。
///
/// 快照语义与退役前的控制台下拉一致（先把当前 env 存回当前档预设再切，防串参）；
/// 收尾与 `halctl_env_preset_apply` 共用同一条对齐链，回包形状一致（前端 afterModelSwitch 直接消费）。
#[tauri::command]
pub async fn hal_model_switch(
    st: TauriState<'_, Arc<State>>,
    backend: String,
    model: String,
) -> Result<Value, String> {
    halctl::hal_model_switch(&st, backend, model).await
}

/// 删除命名预设。
#[tauri::command]
pub async fn halctl_env_preset_del(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    name: String,
) -> Result<Value, String> {
    let (ctl, c) = halctl::dispatch(&st, ch)?;
    halctl::env_preset_del(&ctl, c, &name).await
}

/// 互斥引擎切换（一个后端两种引擎实现）：**显式**先停运行中的引擎再起目标引擎，
/// 成功后 DB 里 engine/alt_engine 互换 + capabilities 重写为目标预设（能力口径跟切）。
/// 中途失败回滚：目标起不来且原引擎切换前在跑 → 重新拉起原引擎恢复现场，错误如实报。
/// 与脚本侧互斥守卫（gufo.sh/hal.sh 谁起谁先停对方）是双保险：控制台走显式编排，
/// 不靠「顺手停」；守卫兜住 CLI 直连的场合。
#[tauri::command]
pub async fn halctl_use_engine(
    st: TauriState<'_, Arc<State>>,
    backend: String,
    engine: String,
) -> Result<Value, String> {
    halctl::use_engine(&st, backend, engine).await
}

/// 机位配置的**生效值** + 出厂默认，供设置界面回填。
/// 用户机器上的地址/内网/端口未必和出厂事实一致，所以必须能在界面里看到并改。
#[tauri::command]
pub async fn halctl_cfg_get(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<halctl::HalctlCfgView, String> {
    halctl::cfg_view(&st, ch.as_deref().unwrap_or("halogen"))
}

/// 改机位配置：校验 → 落 settings 覆盖层 → 更新内存热改层 → 记运行日志。
/// 不碰 config.yaml（那是用户手编的那层，界面改动走 settings，重启后依旧生效）。
#[tauri::command]
pub async fn halctl_cfg_set(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    hosts: Vec<String>,
    user: String,
    proj: String,
) -> Result<halctl::HalctlCfgView, String> {
    halctl::cfg_set(&st, ch, hosts, user, proj).await
}
