//! 推理引擎控制台的 IPC 薄壳：逻辑在 `services::halctl`，这里只做通道分派与序列化。
//! 命令只在 `--features gui` 下编译（commands 模块整体 gui 门控）。
//!
//! `ch` 参数选择控制面机位：halogen（缺省，老调用零破坏）或 gufo——同一台 102、
//! 同一套 SSH 故障转移，只是部署目录与脚本名不同（hal.sh/gufo.sh、hal-ver.sh/gu-ver.sh…）。
//! 通道未注册明报错，绝不静默兜底（乱串打到错误机位比报错更糟）。

use crate::config::HalctlCfg;
use crate::gateway::State;
use crate::services::halctl::{self, Channel};
use serde_json::Value;
use std::sync::Arc;
use tauri::State as TauriState;

/// ch 参数 → (该机位的**生效**配置, 机位描述)。halogen 缺省。
///
/// 读的是 State 上的热改层（config.yaml 打底 + settings 覆盖），不是 `st.config`：
/// 用户的机器地址、内网与端口未必和出厂事实一致，必须能在运行时改而不用手编 YAML。
/// 返回所有权拷贝而非引用——RwLock 守卫不能外泄给 await。
pub(crate) fn dispatch(
    st: &State,
    ch: Option<String>,
) -> Result<(HalctlCfg, &'static Channel), String> {
    let c = halctl::channel_of(ch.as_deref().unwrap_or("halogen"))?;
    let guard = if std::ptr::eq(c, &halctl::HAL) {
        st.halctl.read().map_err(|e| e.to_string())?
    } else {
        st.guctl.read().map_err(|e| e.to_string())?
    };
    Ok((guard.clone(), c))
}

/// 控制台快照：容器状态 + health + cache + metrics（一次 SSH 往返）。
#[tauri::command]
pub async fn halctl_status(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::status(&ctl, c).await
}

/// 启停控制：action ∈ start|stop|restart。start/restart 阻塞到就绪（数分钟）。
#[tauri::command]
pub async fn halctl_control(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    action: String,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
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
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::logs(&ctl, c, tail, &level).await
}

/// 版本信息：当前 tag + 本地镜像 + 备份槽 + 官方 tag 列表。
#[tauri::command]
pub async fn halctl_versions(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::versions(&ctl, c).await
}

/// 切到指定版本（更新/恢复共用）。tag 白名单校验在 service 层。
#[tauri::command]
pub async fn halctl_switch(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    tag: String,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::switch_version(&ctl, c, &tag).await
}

/// 把当前版本钉进永久备份槽。
#[tauri::command]
pub async fn halctl_backup(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::backup_set(&ctl, c).await
}

/// 从备份槽恢复（目标 tag 由 102 端读取，不信任前端）。
#[tauri::command]
pub async fn halctl_restore(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::restore(&ctl, c).await
}

/// 删除本地镜像（备份引擎版本）。当前版本与运行中镜像由 102 端拒绝。
#[tauri::command]
pub async fn halctl_image_del(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    tag: String,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::image_delete(&ctl, c, &tag).await
}

/// 参数面板快照：规格 + 当前值 + 命名预设列表。
#[tauri::command]
pub async fn halctl_env(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::env(&ctl, c).await
}

/// 保存参数（空值=移除键）；写 halogen.env / gufo.conf，重启后生效。
#[tauri::command]
pub async fn halctl_env_save(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    values: Value,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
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
    let (ctl, c) = dispatch(&st, ch)?;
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
    let (ctl, c) = dispatch(&st, Some(engine.clone()))?;
    let mut r = halctl::env_preset_apply(&ctl, c, &name).await?;
    if r["ok"].as_bool() != Some(true) {
        return Ok(r);
    }
    let (warnings, resynced) = align_after_switch(&st, &engine).await;
    r["align_warnings"] = Value::Array(warnings);
    // 只有真发生过接管配置写入（或写入出错）才计 >0；一个都没有时前端不许宣称「已重写」。
    r["resynced"] = serde_json::json!(resynced);
    Ok(r)
}

/// settings 键：模型档位预设映射（上游模型 id → ModelPreset），refresh_one 扫描落库，
/// `hal_model_switch` 据此把「模型开关」翻成「预设套用」。
pub(crate) const MODEL_PRESETS_SETTING: &str = "hal.model_presets";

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
    let row = st
        .store
        .backend_by_name(&backend)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("后端 `{backend}` 不存在"))?;
    if !crate::engine::is_exclusive_engine(row.engine.as_deref()) {
        return Err("仅互斥引擎（halogen/gufo）后端支持模型开关切档".into());
    }
    let engine = row.engine.clone().unwrap_or_else(|| "halogen".into());
    let (ctl, c) = dispatch(&st, Some(engine.clone()))?;
    // 公开名 → 上游 id → 档位预设（映射由 refresh_one 扫描写入；没扫到就明说，不猜）。
    let presets: std::collections::BTreeMap<String, halctl::ModelPreset> = st
        .store
        .get_setting(MODEL_PRESETS_SETTING)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let up = row
        .aliases
        .get(&model)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| model.clone());
    let target = presets
        .get(&up)
        .ok_or_else(|| format!("模型 `{model}` 没有档位预设（先点后端行 ⟳ 重扫档位）"))?;
    // 快照当前槽：按 ck 对号当前档；ck 不对档时归到当前暴露位的预设
    // （实况对账保证暴露位 = 引擎现档；不对档形态见退役前 ModelSwitch 的 D4 注释）。
    let env = halctl::env(&ctl, c).await?;
    let mut values = env["values"].as_object().cloned().unwrap_or_default();
    let ck = values
        .get("HALOGEN_CHECKPOINT")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let current = presets
        .values()
        .find(|p| !ck.is_empty() && p.ck == ck)
        .or_else(|| {
            let exposed = row.exposed_models();
            let cur_up = exposed
                .first()
                .map(|p| row.aliases.get(p).and_then(|v| v.as_str()).unwrap_or(p));
            cur_up.and_then(|u| presets.get(u))
        })
        .cloned();
    if let Some(cur) = current {
        for (k, v) in [
            ("HALOGEN_CHECKPOINT", cur.ck),
            ("HALOGEN_MODEL_ID", cur.model_id),
            ("HALOGEN_TOKENIZER", cur.tokenizer),
        ] {
            values
                .entry(k.to_string())
                .or_insert_with(|| Value::String(v));
        }
        let w = halctl::env_preset_save(&ctl, c, &cur.preset, Value::Object(values)).await?;
        if w["ok"].as_bool() != Some(true) {
            return Err(format!(
                "当前档参数快照失败，放弃切档：{}",
                w["output"].as_str().unwrap_or("远端未给出原因")
            ));
        }
    }
    let mut r = halctl::env_preset_apply(&ctl, c, &target.preset).await?;
    if r["ok"].as_bool() != Some(true) {
        return Ok(r);
    }
    let (warnings, resynced) = align_after_switch(&st, &engine).await;
    r["align_warnings"] = Value::Array(warnings);
    r["resynced"] = serde_json::json!(resynced);
    Ok(r)
}

/// 切档成功后的对齐链（⟳ 同一条 `refresh_one`），preset_apply 与 hal_model_switch 共用。
/// 返回（未对齐告警，接管配置实际写入数）。
pub(crate) async fn align_after_switch(st: &State, engine: &str) -> (Vec<Value>, usize) {
    // 告警走结构化字段而不是塞 output：output 是远端日志，前端只在不 ok 时读它，
    // 塞进去用户永远看不见（AGENTS §六：错误不得长得像成功）。
    let mut warnings: Vec<Value> = Vec::new();
    let mut resynced = 0usize;
    for backend in engine_backends(st, engine) {
        match super::panel::refresh_one(st, &backend, "hal-switch").await {
            Ok(v) => {
                // 探活没过 / 扫描失败都不算「已对齐」——引擎停着时刷不到清单是真形态。
                if let Some(why) = unaligned(&v) {
                    tracing::warn!(target: "llm_switch::halctl", backend = %backend, why, "切档后模型清单未对齐");
                    warnings.push(serde_json::json!({ "backend": backend, "why": why }));
                } else {
                    resynced += v["resynced"].as_u64().unwrap_or(0) as usize;
                    tracing::info!(target: "llm_switch::halctl", backend = %backend, "切档后模型清单已对齐");
                }
            }
            Err(e) => {
                tracing::warn!(target: "llm_switch::halctl", backend = %backend, "切档后模型清单对齐失败：{e}");
                warnings.push(serde_json::json!({ "backend": backend, "why": e }));
            }
        }
    }
    (warnings, resynced)
}

/// 刷新回包里「这次没真对上清单」的原因；已对齐返回 None。
fn unaligned(v: &Value) -> Option<&'static str> {
    if v["healthy"].as_bool() != Some(true) {
        Some("引擎探活未过")
    } else if v["scan_failed"].as_bool() == Some(true) {
        Some("上游模型清单扫描失败")
    } else {
        None
    }
}

/// 该引擎位名下需要跟着刷新的后端行：**只认 `engine` / `alt_engine` 列**。
/// 不按 IP 猜——同机可能挂着指向别家的后端（实报：`zz_probe_lan` 指着同一台 102），
/// 按地址匹配会拿别家的 `/v1/models` 去摘本引擎的清单。
fn engine_backends(st: &State, engine: &str) -> Vec<String> {
    st.store
        .list_backends()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| {
            is_engine_row(
                b.enabled,
                b.engine.as_deref(),
                b.alt_engine.as_deref(),
                engine,
            )
        })
        .map(|b| b.name)
        .collect()
}

/// 判定一行后端是不是该引擎位名下的。**签名里根本没有地址参数**——
/// 这就是「不按 IP 猜」的结构性保障（按地址匹配会拿同机别家的 `/v1/models`
/// 去摘本引擎的清单）。停用行不刷：它不对外服务，探活打到的是别家在应答。
fn is_engine_row(enabled: bool, engine: Option<&str>, alt: Option<&str>, want: &str) -> bool {
    enabled && (engine == Some(want) || alt == Some(want))
}

#[cfg(test)]
mod tests {
    use super::{is_engine_row, unaligned};
    use serde_json::json;

    /// 三种回包形态得区分开：已对齐 / 探活没过 / 扫描失败。
    /// 后两种均不得静默（实报 bug：切完档界面还显上一档，用户无从得知）。
    #[test]
    fn switch_alignment_reports_every_unaligned_shape() {
        assert_eq!(
            unaligned(&json!({"healthy": true, "scan_failed": false})),
            None
        );
        assert_eq!(unaligned(&json!({"healthy": false})), Some("引擎探活未过"));
        assert_eq!(
            unaligned(&json!({"healthy": true, "scan_failed": true})),
            Some("上游模型清单扫描失败")
        );
        // 缺字段的回包当没对上（宁可多提醒不可静默）
        assert!(unaligned(&json!({})).is_some());
    }

    #[test]
    fn switch_alignment_only_touches_rows_belonging_to_the_engine() {
        // 生效引擎命中
        assert!(is_engine_row(true, Some("halogen"), None, "halogen"));
        // 互斥配对位也要刷（切 gufo 时 halogen 行也得跟着对齐）
        assert!(is_engine_row(true, Some("halogen"), Some("gufo"), "gufo"));
        // 停用行不刷
        assert!(!is_engine_row(false, Some("halogen"), None, "halogen"));
        // 无关后端（custom 引擎）不刷：实报的 zz_probe_lan 就属这类
        assert!(!is_engine_row(true, Some("custom"), None, "halogen"));
        assert!(!is_engine_row(true, None, None, "halogen"));
    }
}

/// 删除命名预设。
#[tauri::command]
pub async fn halctl_env_preset_del(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
    name: String,
) -> Result<Value, String> {
    let (ctl, c) = dispatch(&st, ch)?;
    halctl::env_preset_del(&ctl, c, &name).await
}

/// 输出尾部截断（错误信息里带远端输出，太长没法看也没法存）。
fn tail_snip(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= n {
        return s.to_string();
    }
    "…".to_string() + &chars[chars.len() - n..].iter().collect::<String>()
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
    let row = st
        .store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.name == backend)
        .ok_or_else(|| format!("后端不存在：{backend}"))?;
    let cur = row.engine.as_deref().unwrap_or("halogen").to_string();
    let alt = row
        .alt_engine
        .clone()
        .ok_or_else(|| format!("后端 {backend} 没有配对的互斥引擎（alt_engine 为空）"))?;
    if engine == cur {
        return Ok(serde_json::json!({ "ok": true, "engine": cur, "changed": false }));
    }
    if engine != alt {
        return Err(format!(
            "目标引擎 {engine} 不在配对内（当前 {cur} / 配对 {alt}）"
        ));
    }
    let cfg = st.config.as_ref();
    let (cfg_from, ch_from) = dispatch(&st, Some(cur.clone()))?;
    let (cfg_to, ch_to) = dispatch(&st, Some(engine.clone()))?;

    // 预检：链路不可达就原样退出——盲停盲起只会把在跑的引擎白白折掉。
    let was_running = halctl::status(&cfg_from, ch_from)
        .await
        .map(|s| s["running"].as_bool().unwrap_or(false))
        .map_err(|e| format!("查不到当前引擎状态，切换中止：{e}"))?;

    if was_running {
        let stop = halctl::control(&cfg_from, ch_from, "stop").await?;
        if stop["ok"].as_bool() != Some(true) {
            return Err(format!(
                "停止原引擎 {cur} 失败，切换中止（未动目标引擎）：{}",
                tail_snip(stop["output"].as_str().unwrap_or(""), 400)
            ));
        }
    }

    let start_res = halctl::control(&cfg_to, ch_to, "start").await;
    let start_ok = start_res
        .as_ref()
        .map(|v| v["ok"].as_bool() == Some(true))
        .unwrap_or(false);
    if !start_ok {
        let why = match &start_res {
            Ok(v) => tail_snip(v["output"].as_str().unwrap_or("启动失败"), 400),
            Err(e) => e.clone(),
        };
        // 回滚：切换前在跑才拉回原引擎（本来就没跑就别无中生有）。
        let mut rolled_back = false;
        if was_running {
            if let Ok(rb) = halctl::control(&cfg_from, ch_from, "start").await {
                rolled_back = rb["ok"].as_bool() == Some(true);
            }
        }
        let note = if !was_running {
            "（切换前原引擎本就未运行，保持停止）".to_string()
        } else if rolled_back {
            format!("；已回滚到原引擎 {cur}")
        } else {
            format!("；回滚 {cur} 也失败——两个引擎都没在跑，需手动处理").to_string()
        };
        return Err(format!("目标引擎 {engine} 启动失败：{why}{note}"));
    }

    // 能力表跟切：capabilities 列重写为目标引擎预设（swap_backend_engine 注释有口径）。
    let caps = crate::engine::Engine::parse(&engine)
        .map(|e| e.capabilities())
        .unwrap_or_else(|| row.capabilities.clone());
    st.store
        .swap_backend_engine(&backend, &engine, Some(&cur), &caps)
        .map_err(|e| format!("引擎已切换但落库失败（重启后会回到 {cur}）：{e}"))?;
    // DB 是真值，镜像回 yaml（与后端增删改同口径），否则重启被播种洗回旧引擎。
    crate::config::persist_backends_to_yaml(cfg, &st.store)
        .map_err(|e| format!("引擎已切到 {engine} 但 config.yaml 回写失败：{e}"))?;
    Ok(serde_json::json!({
        "ok": true, "engine": engine, "changed": true, "was_running": was_running,
    }))
}

/// 机位配置的**生效值** + 出厂默认，供设置界面回填。
/// 用户机器上的地址/内网/端口未必和出厂事实一致，所以必须能在界面里看到并改。
#[derive(serde::Serialize)]
pub struct HalctlCfgView {
    /// 通道名（halogen / gufo）。
    pub ch: String,
    /// 当前生效配置。
    pub effective: HalctlCfg,
    /// config.yaml 里的出厂事实（界面用来标「与默认不同」）。
    pub default: HalctlCfg,
    /// 是否已被用户改过（settings 覆盖层存在）。
    pub overridden: bool,
}

fn cfg_view(st: &State, ch: &str) -> Result<HalctlCfgView, String> {
    let c = halctl::channel_of(ch)?;
    let hal = std::ptr::eq(c, &halctl::HAL);
    let eff = (if hal {
        st.halctl.read()
    } else {
        st.guctl.read()
    })
    .map_err(|e| e.to_string())?
    .clone();
    let base = if hal {
        st.config.halctl.clone()
    } else {
        st.config.guctl.clone()
    };
    let key = if hal {
        "halctl.overlay"
    } else {
        "guctl.overlay"
    };
    Ok(HalctlCfgView {
        ch: c.container.to_string(),
        overridden: matches!(st.store.get_setting(key), Ok(Some(_))),
        effective: eff,
        default: base,
    })
}

#[tauri::command]
pub async fn halctl_cfg_get(
    st: TauriState<'_, Arc<State>>,
    ch: Option<String>,
) -> Result<HalctlCfgView, String> {
    cfg_view(&st, ch.as_deref().unwrap_or("halogen"))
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
) -> Result<HalctlCfgView, String> {
    let name = ch.as_deref().unwrap_or("halogen");
    let c = halctl::channel_of(name)?;
    let hal = std::ptr::eq(c, &halctl::HAL);
    let key = if hal {
        "halctl.overlay"
    } else {
        "guctl.overlay"
    };

    // 校验从严：地址空、含空白、用户名为空、目录非绝对路径，都是把链路配死的常见坑。
    let hosts: Vec<String> = hosts
        .iter()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect();
    if hosts.is_empty() {
        return Err("至少填一个 SSH 地址".into());
    }
    if hosts.iter().any(|h| h.split_whitespace().count() > 1) {
        return Err("SSH 地址不能含空格（填 host 或 IP，不要带 ssh 前缀）".into());
    }
    let user = user.trim().to_string();
    if user.is_empty() {
        return Err("SSH 用户名不能为空".into());
    }
    let proj = proj.trim().trim_end_matches('/').to_string();
    if !proj.starts_with('/') {
        return Err(format!("部署目录需为绝对路径：{proj}"));
    }
    let cfg = HalctlCfg { hosts, user, proj };
    st.store
        .set_setting(
            key,
            &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let msg = format!(
        "{} 机位改为 {}（用户 {}，目录 {}）",
        c.container,
        cfg.hosts.join(" → "),
        cfg.user,
        cfg.proj
    );
    let hosts_log = cfg.hosts.clone();
    {
        let mut guard = if hal {
            st.halctl.write()
        } else {
            st.guctl.write()
        }
        .map_err(|e| e.to_string())?;
        *guard = cfg;
    }
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Warn,
        code: "CTL410 halctl.cfg_changed",
        message: &msg,
        request_id: None,
        backend: None,
        model: None,
        extra: serde_json::json!({ "ch": c.container, "hosts": hosts_log }),
    });
    cfg_view(&st, name)
}
