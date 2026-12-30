//! Backend domain services shared by the CLI, the desktop IPC and the gateway.
//!
//! 探活（[`probe`]）之外，这里还沉淀了「后端管理」的共用逻辑——新增/更新后端、
//! 启用停用（含互斥引擎）、直连切换（含接管重写）、入参校验与掩码口径。
//! **桌面 IPC 与网关 HTTP 出口都转调这里的同一函数**（计划《网页版远程操控》
//! 片① 子件 f 立下的「同源同口径由结构成立」打法），因此本模块**不受 `gui`
//! 门控**——headless 构建（默认 `cargo test`、无头部署）也要编得到。

use crate::config::Config;
use crate::gateway::backends::{adapter, adapter_for};
use crate::gateway::State;
use crate::services::discover;
use crate::store::Store;
use crate::types::{now_ms, BackendUpsert, Protocol};
use http::HeaderMap;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProbeOutcome {
    pub name: String,
    pub healthy: bool,
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// 探活失败的报错口径（纯函数，便于单测）。
///
/// 以前这里是把 4 个候选端点的失败用「；」拼起来，每条再把 reqwest 原文截到
/// 60 字——截断点刚好落在 URL 中间，于是 UI 上看到的是
/// `/v1/models 连不上（error sending request for url (http://localhost:8000/v1/mode`。
/// 现在：连接级失败只报一条（站点根 + 人话原因）；有 HTTP 应答的失败按端点列，
/// 最多 3 条，其余折叠，避免把 `last_error` 撑爆。
fn failure_message(unreachable: Option<String>, attempts: Vec<String>) -> String {
    if let Some(one) = unreachable {
        return one;
    }
    if attempts.is_empty() {
        return "探活端点没有应答".to_string();
    }
    const MAX_LINES: usize = 3;
    if attempts.len() <= MAX_LINES {
        return attempts.join("；");
    }
    let total = attempts.len();
    let mut head: Vec<String> = attempts.into_iter().take(MAX_LINES).collect();
    head.push(format!("…等 {total} 个端点"));
    head.join("；")
}

/// 探活一个 base 地址：挨个候选端点，任一应答成功即该地址健康。
/// 返回：(健康、首个见过的 HTTP 状态码、逐端点失败清单、连接级失败原因)。
async fn probe_base(
    client: &reqwest::Client,
    headers: &HeaderMap,
    paths: &[String],
    base: &str,
) -> (bool, Option<u16>, Vec<String>, Option<String>) {
    let site = discover::origin(base).unwrap_or_else(|| base.to_string());
    let mut attempts: Vec<String> = Vec::new();
    let mut unreachable: Option<String> = None;
    let mut status: Option<u16> = None;
    for path in paths {
        let url = adapter::join_path(base, path);
        match client.get(&url).headers(headers.clone()).send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if status.is_none() {
                    status = Some(code);
                }
                if resp.status().is_success() {
                    return (true, status, attempts, unreachable);
                }
                attempts.push(format!("{path} → HTTP {code}"));
            }
            Err(e) if e.is_connect() || e.is_timeout() => {
                // 连接级失败：同一 origin 再试其余候选端点等于把同一条错误抄多遍，
                // 早止损，交由调用方决定要不要换备用地址。
                unreachable = Some(format!("连不上 {site}（{}）", discover::explain(&e)));
                break;
            }
            Err(e) => {
                attempts.push(format!("{path} 打不开（{}）", discover::explain(&e)));
            }
        }
    }
    (false, status, attempts, unreachable)
}

pub async fn probe(store: &Store, name: &str) -> Result<ProbeOutcome, String> {
    let row = store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("no backend named `{name}`"))?;

    // base_url 归一（去空白与结尾斜杠）：手敲出来的 ` http://127.0.0.1:8000/v1/ `
    // 以前会原样进 join_path，拼出带空格的 URL，报错还看不懂。
    let base = row.base_url.trim().trim_end_matches('/').to_string();

    // 没显式指定 health_path 就别死磕单一端点：跟「扫描模型」一样挨个试，
    // 否则 base_url 带 /v1、或引擎只认 /api/tags 的后端会被冤枉成 down。
    let paths: Vec<String> = match row.health_path.clone().filter(|p| !p.trim().is_empty()) {
        Some(p) => vec![p],
        None => discover::candidates()
            .iter()
            .map(|(_, p)| p.to_string())
            .collect(),
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let mut headers = HeaderMap::new();
    if let Some(adapter) = adapter_for(&row.protocol) {
        let pairs = adapter
            .auth_headers(row.api_key.as_deref())
            .map_err(|e| e.to_string())?;
        for (k, v) in pairs {
            headers.insert(k, v);
        }
    }

    let started = std::time::Instant::now();
    // 主地址在前、备用地址在后（配了才有）：主地址完全打不通再试备用
    // （雷电直连断、局域网兕底，2026-12-30 用户拍板）。健康灯口径：任一地址
    // 可达即健康；经备用健康时**不写 last_error**（UI 见 last_error 非空就挂
    // 红色错误行，健康灯配红线会像报错），切换留痕在日志里。
    let mut bases = vec![base.clone()];
    if let Some(b) = row
        .backup_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        bases.push(b.trim_end_matches('/').to_string());
    }
    let mut status: Option<u16> = None;
    let mut healthy = false;
    let mut failure = String::new();
    for (i, b) in bases.iter().enumerate() {
        let (h, s, attempts, unreachable) = probe_base(&client, &headers, &paths, b).await;
        if s.is_some() && status.is_none() {
            status = s;
        }
        if h {
            healthy = true;
            if i > 0 {
                tracing::warn!(
                    target: "llm_switch::routing",
                    backend = %row.name,
                    backup = %b,
                    "主地址不可达，备用地址可达"
                );
            }
            break;
        }
        let msg = failure_message(unreachable, attempts);
        failure = if i == 0 {
            msg
        } else {
            format!("{failure}；备用地址也失败：{msg}")
        };
    }
    let latency_ms = started.elapsed().as_millis() as u64;
    let error = if healthy { None } else { Some(failure) };

    let _ = store.record_health(name, healthy, error.as_deref());
    tracing::info!(
        target: "llm_switch::routing",
        backend = %name,
        healthy,
        ?status,
        latency_ms,
        "backend probed"
    );

    Ok(ProbeOutcome {
        name: name.to_string(),
        healthy,
        status,
        latency_ms,
        error,
    })
}

/// 托盘「快速切后端」的后端选择逻辑（也可被别处复用）：
/// `keep = Some(name)` → 只启用该后端；`keep = None` → 全部启用。
/// 返回本次真正改变启用态的后端名列表。
pub fn apply_backend_selection(store: &Store, keep: Option<&str>) -> Result<Vec<String>, String> {
    let rows = store.list_backends().map_err(|e| e.to_string())?;
    let mut changed = Vec::new();
    for b in rows {
        let want = match keep {
            Some(name) => b.name == name,
            None => true,
        };
        if b.enabled != want {
            store
                .set_backend_enabled(&b.name, want)
                .map_err(|e| e.to_string())?;
            changed.push(b.name);
        }
    }
    Ok(changed)
}

// ─────────────────────────────────────────────────────────────────────────────
// 后端管理共用件（桌面 IPC 与网关 HTTP 出口转调同一函数，片① 子件 f 打法）
// ─────────────────────────────────────────────────────────────────────────────

/// 后端新增/编辑表单入参（前端表单 → 落库）。
///
/// 从 `commands::backend` 下沉到这里：REST 端点与 IPC 命令吃**同一个结构**，
/// 字段名逐字一致，前端不必为传输层写第二套解析。`gui` 门控编不到 commands，
/// 所以共用件必须放在不受门控的 services。
#[derive(Debug, Deserialize)]
pub struct BackendInput {
    pub name: String,
    pub base_url: String,
    /// 备用地址（可空）：主地址连接级连不上时转发/探活自动改走它。
    #[serde(default)]
    pub backup_base_url: Option<String>,
    /// **编辑态才带**：被编辑那一行原来的名字。
    ///
    /// 这个字段是「新增」和「覆盖」的分水岭。`Store::upsert_backend` 按名字整行
    /// UPDATE，所以以前新增时随手填了个已存在的名字，结果是**静默覆盖**那条后端：
    /// 列表里不出现新后端、原名那条的 base_url 被换掉、模型清单被表单里的空表洗空
    /// （实报：用户以为「加不上后端」）。带上原来的名字才认作编辑，否则同名字即报错。
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub weight: i64,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    /// 「扫描模型」顺带带回的 ctx/output 真值：保存时一并落探测列，
    /// 新增后端不必再点一次 ⟳ 才看得到 ctx（只落值，不动清单）。
    #[serde(default)]
    pub probe: Vec<crate::types::ScannedModel>,
    #[serde(default)]
    pub aliases: Value,
    #[serde(default)]
    pub webui_url: Option<String>,
    #[serde(default)]
    pub webui_user: Option<String>,
    #[serde(default)]
    pub webui_password: Option<String>,
}

fn yes() -> bool {
    true
}

/// 控制面回显前的掩码：API Key 与控制台密码一律打码。
///
/// **IPC 与 REST 共用同一口径**——此前 REST `GET /admin/backends` 只掩了
/// `api_key`、漏掩 `webui_password`，网页版会把控制台密码明文发给浏览器
/// （片② 核实出的真实泄露，一并修掉）。掩码哨兵 `"***"` 原样送回 = 保持
/// 库里已有的秘密不动（见 [`crate::store::Store::upsert_backend`]）。
pub fn mask_keys(mut rows: Vec<crate::types::BackendRow>) -> Vec<crate::types::BackendRow> {
    for r in &mut rows {
        r.api_key = r.api_key.as_ref().map(|_| "***".to_string());
        r.webui_password = r.webui_password.as_ref().map(|_| "***".to_string());
    }
    rows
}

/// 「这次保存是新增还是编辑」的判据（纯函数）。
///
/// 名字是后端的主键语义（`Store::upsert_backend` 按名字整行 UPDATE），所以：
/// - 带了 `original_name` = 编辑既有行（UI 里编辑态名称锁死，正常等于 name）；
/// - 没带 = 新增，撞上已有名字就必须**当场拒绝**，否则会把那条后端静默覆盖：
///   新后端不出现、老后端的 base_url 被换、模型清单被表单里的空表洗空。
pub fn check_target(name: &str, original_name: Option<&str>, exists: bool) -> Result<(), String> {
    if let Some(orig) = original_name.map(str::trim).filter(|o| !o.is_empty()) {
        if orig != name {
            return Err(format!(
                "不支持改名（`{orig}` → `{name}`）：后端按名称定位，改名请先删除再新建"
            ));
        }
        return Ok(());
    }
    if exists {
        return Err(format!(
            "后端 `{name}` 已存在：要改它请点该行右侧的 ✎ 编辑，新增请换个名字"
        ));
    }
    Ok(())
}

/// 表单入参归一化 + 校验（纯函数，便于单测）。
///
/// 以前空名、`localhost:8000`（漏了 scheme）、带前后空白的 URL 都能直接落库：
/// 落进去就是一条**永远探不活**的死行，看起来就是「后端加了但不正常」。
/// 校验放在落库前，报错直接指着该改的那个字段说。
pub fn normalize_input(input: &BackendInput) -> Result<(String, String), String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("后端名不能为空".into());
    }
    if name.chars().any(char::is_control) {
        return Err(format!("后端名不能含换行/控制字符：`{name:?}`"));
    }
    let base = input.base_url.trim().to_string();
    if base.is_empty() {
        return Err("Base URL 不能为空".into());
    }
    let lower = base.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!(
            "Base URL 要带 http:// 或 https:// 前缀：`{base}`（例：http://127.0.0.1:8000 或 http://127.0.0.1:8000/v1）"
        ));
    }
    // 主机名不能空：`http://` / `http:///v1` 这类只写了 scheme 的也算无效。
    // 这一条必须排在去尾斜杠**之前**：`http://` 先被 trim_end_matches('/') 削成
    // `http:`，scheme 校验会先炸，报错指成「缺前缀」，把真正的原因盖掉了。
    let host = base
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
        .unwrap_or("");
    if host.is_empty() {
        return Err(format!("Base URL 缺主机名：`{base}`"));
    }
    // 备用地址同口径校验（可空；写了就必须是合法 http(s) 地址）。
    if let Some(bk) = input
        .backup_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let lower = bk.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err(format!(
                "备用 Base URL 要带 http:// 或 https:// 前缀：`{bk}`"
            ));
        }
        let bhost = bk
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
            .unwrap_or("");
        if bhost.is_empty() {
            return Err(format!("备用 Base URL 缺主机名：`{bk}`"));
        }
    }
    // 去尾斜杠留到所有校验之后：`http://127.0.0.1:8000/v1/` → `.../v1`。
    let base = base.trim_end_matches('/').to_string();
    Ok((name, base))
}

/// `BackendInput`（前端表单）→ `BackendUpsert`（整行 UPDATE 的入参）。
///
/// **保留列（P1）**：`Store::upsert_backend` 是整行 UPDATE，而 `health_path` /
/// `capabilities` / `params` 这三列只有探测、引擎预设与 yaml 种子会写——前端的
/// `BackendInput` 里根本没有它们。不从既有行回填就等于「保存一次后端就把健康检查
/// 路径与能力表清空」（json!({}) 也一样，那是拿空对象盖掉真值）。
pub fn build_upsert(input: BackendInput, prev: Option<&crate::types::BackendRow>) -> BackendUpsert {
    // 新增行没有旧值可继承：给**空对象**而不是 JSON `null`。
    // 库里的三列都是 `TEXT NOT NULL DEFAULT '{}'`，前端表单也没这三列——写 null 等于
    // 拿 "null" 这串字符串盖掉默认值，于是新增的后端能力表/参数/别名在 DB、在
    // config.yaml 里全是 null（后续读方按对象取用就拿到空，语义上等于「没有声明」，
    // 但落盘口径和 schema 不一致，导出/对比时一片 null）。语义上 {} 与 null 等价，
    // 落盘口径统一用 {}。
    let fresh = || json!({});
    BackendUpsert {
        name: input.name,
        base_url: input.base_url,
        // 备用地址：显式给非空值才覆盖，没给就继承旧值（health_path 同口径——
        // UI 表单没有这一栏，普通编辑不得把配好的兕底洗掉；清空目前直接改 DB）。
        backup_base_url: input
            .backup_base_url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| prev.and_then(|p| p.backup_base_url.clone())),
        protocol: Protocol::parse(&input.protocol).unwrap_or_default(),
        api_key: input.api_key.filter(|k| !k.is_empty()),
        weight: if input.weight <= 0 { 1 } else { input.weight },
        enabled: input.enabled,
        engine: input.engine,
        webui_url: input.webui_url.filter(|s| !s.trim().is_empty()),
        webui_user: input.webui_user.filter(|s| !s.trim().is_empty()),
        webui_password: input.webui_password.filter(|s| !s.is_empty()),
        health_path: prev.and_then(|p| p.health_path.clone()),
        models: input.models,
        aliases: if input.aliases.is_object() {
            input.aliases
        } else {
            fresh()
        },
        capabilities: prev.map(|p| p.capabilities.clone()).unwrap_or_else(fresh),
        params: prev.map(|p| p.params.clone()).unwrap_or_else(fresh),
    }
}

/// 元数据变化（探测落真值 / 人工改参）后的统一收尾：把受管端的接管配置
/// 自动重写（无差异不写盘），每次实际写入记一条 TK005。
///
/// 远端同步投递点（跨机计划片⑤ / D5）：本函数是「切档对齐 / 后端增删改 / 改参数」
/// 三条触发链的唯一汇聚点（`align_after_switch`→`refresh_one`→这里；`upsert`/
/// `model_meta_set` 也到这里），远端同步只在这一个尾投递，不双尾追加（评审 P1-5）。
/// 启动链与改端口不走这里（前者直接 `resync_managed` 不投，后者在 panel.rs 单独投）。
pub fn resync_takeovers(st: &State) -> Vec<Value> {
    let env = crate::takeover::TakeoverEnv::from_config(&st.config, &st.store);
    let reports = crate::takeover::resync_managed(&env, &st.store, &st.config);
    for r in &reports {
        if r.get("error").is_some() {
            tracing::warn!(target: "llm_switch::takeover", report = %r, "元数据变更后自动重写接管配置失败");
            continue;
        }
        st.log.log(crate::gateway::log::Event {
            level: crate::gateway::log::Level::Info,
            code: "TK005 takeover.resynced",
            message: "taken-over client config rewritten after model metadata change",
            request_id: None,
            backend: None,
            model: None,
            extra: r.clone(),
        });
    }
    // 本地 resync 跑完，投一条远端同步意图（异步消费，不阻塞本链）。
    crate::services::remote_sync::request(st, "backend-change");
    reports
}

/// 持久化：把 DB 后端镜像回 config.yaml（委托 `config::persist_backends_to_yaml`）。
/// 根因与口径见该函数注释。这里只是薄封装，让调用点保持短。
pub fn persist_config_yaml(config: &Arc<Config>, store: &Arc<Store>) -> Result<(), String> {
    crate::config::persist_backends_to_yaml(config, store)
}

/// 新增/整体更新后端的完整链（IPC 与 REST 转调同一函数）。
///
/// 归一化 → 新增/编辑判据 → 整行 UPSERT → 探测真值落列（有则）→ 接管重写（有探测）
/// → 回写 config.yaml。**返回后端 id**。
pub fn upsert_backend_core(st: &State, mut input: BackendInput) -> Result<i64, String> {
    // 先摘出来：下面 upsert 会把 input 逐字段搬走，而真值要落列还得用后端名。
    let probe = std::mem::take(&mut input.probe);
    let (name, base_url) = normalize_input(&input)?;
    let prev = st.store.backend_by_name(&name).map_err(|e| e.to_string())?;
    check_target(&name, input.original_name.as_deref(), prev.is_some())?;
    input.name = name;
    input.base_url = base_url;
    let upsert = build_upsert(input, prev.as_ref());
    let id = st
        .store
        .upsert_backend(&upsert)
        .map_err(|e| e.to_string())?;
    if !probe.is_empty() {
        // 落真值失败不回滚保存（清单已写好），⟳ 刷新还能再落一次。
        if let Err(e) = st.store.set_probe_values(&upsert.name, &probe) {
            tracing::warn!(target: "llm_switch::backend", backend = %upsert.name, "probe values persist failed: {e}");
        } else {
            resync_takeovers(st);
        }
    }
    // 持久化：改后端要回写 config.yaml，否则启动时 seed_backends 会复活/覆盖。
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::backend", backend = %upsert.name, "persist config.yaml failed: {e}");
    }
    Ok(id)
}

/// 启用/停用的完整链（IPC 与 REST 转调同一函数）。
///
/// halogen 与 gufo 同端口互斥（内存只够一家，共用 8731）：开一家就自动关另一家，
/// 返回 `(changed, also_disabled)` 让 UI 说清动了谁。不这么做的话两张卡会同时在
/// 监控页挂着，而流量全归到没在跑的那台名下。
pub fn set_enabled_core(
    st: &State,
    name: &str,
    enabled: bool,
) -> Result<(bool, Vec<String>), String> {
    let changed = st
        .store
        .set_backend_enabled(name, enabled)
        .map_err(|e| e.to_string())?;
    let mut also_disabled: Vec<String> = Vec::new();
    if enabled {
        let rows = st.store.list_backends().map_err(|e| e.to_string())?;
        let mine = rows.iter().find(|b| b.name == name);
        // 这里是「同端口引擎族互斥」（halogen/gufo 分占 8731，开一家必须关另一家），
        // **刻意不走行属性 `exclusive_of`**：行属性管的是「单模型暴露」
        // （mlx-serve 当前只加载一个模型），两台不同机器的互斥后端本可同时启用。
        if crate::engine::is_exclusive_engine(mine.and_then(|b| b.engine.as_deref())) {
            for b in &rows {
                if b.name == name || !b.enabled {
                    continue;
                }
                if crate::engine::is_exclusive_engine(b.engine.as_deref()) {
                    st.store
                        .set_backend_enabled(&b.name, false)
                        .map_err(|e| e.to_string())?;
                    also_disabled.push(b.name.clone());
                }
            }
        }
    }
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::commands", %name, persist = "enabled", "{e}");
    }
    Ok((changed, also_disabled))
}

/// 互斥属性写的完整链（IPC 与 REST 转调同一函数，同源同口径）。
///
/// 三态：-1=按引擎默认 / 0=强制非互斥 / 1=强制互斥（计划 2026-12-28-跨机 D2）。
/// halogen/gufo 锁死恒互斥（168 显存物理约束），改它直接拒——UI 应展示锁死态，
/// 这里再挡一道，防网页版/脚本绕过。列只存 DB 不进 yaml 种子（与 alt_engine 同款）：
/// `upsert_backend` 的 UPDATE 不碰本列，启动播种天然保留 DB 真值。
pub fn set_exclusive_core(st: &State, name: &str, exclusive: i64) -> Result<bool, String> {
    let row = st
        .store
        .backend_by_name(name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("后端 `{name}` 不存在"))?;

    if crate::engine::is_exclusive_engine(row.engine.as_deref()) && exclusive != 1 {
        return Err(
            "halogen/gufo 是同机同端口互斥引擎（显存只够一家），互斥属性锁死，不能改".into(),
        );
    }
    st.store
        .set_backend_exclusive(name, exclusive)
        .map_err(|e| e.to_string())
}

/// 直连开关的完整链（IPC 与 REST 转调同一函数）。
///
/// 三态「停用 / 网关 / 直连」里本函数只管后两档——停用复用 [`set_enabled_core`]，
/// 不双轨。置位后联动重写已接管代理配置：进入写后端真实地址 + Key 环境变量引用，
/// 离开写回网关地址。重写失败逐家记名进 `rewrite_failed` 返回给 UI（toast 列名单），
/// 同时留 TK007 日志可归因，不静默。
pub fn set_direct_core(st: &State, name: &str, direct: bool) -> Result<Value, String> {
    let rows = st.store.list_backends().map_err(|e| e.to_string())?;
    let backend = rows
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("后端 {name} 不存在"))?;
    let was_direct = backend.direct;
    st.store
        .set_backend_direct(name, direct)
        .map_err(|e| e.to_string())?;

    // 状态没变就不重复重写（重复重写会把写成的一遍遍重写，失败名单也会假报警）。
    let mut rewrite_failed: Vec<Value> = Vec::new();
    let mut rewritten = 0usize;
    if was_direct != direct {
        let env = crate::takeover::TakeoverEnv::from_config(&st.config, &st.store);
        let reports =
            crate::takeover::resync_for_direct_change(&env, &st.store, &st.config, backend, direct);
        for r in &reports {
            if r.get("error").is_some() {
                tracing::warn!(target: "llm_switch::takeover", report = %r, "直连切换后重写接管配置失败");
                rewrite_failed.push(r.clone());
                continue;
            }
            if r.get("changed") == Some(&Value::Bool(true)) {
                rewritten += 1;
            }
            st.log.log(crate::gateway::log::Event {
                level: crate::gateway::log::Level::Info,
                code: "TK007 takeover.direct_resynced",
                message: "taken-over client config rewritten after direct-mode change",
                request_id: None,
                backend: Some(name),
                model: None,
                extra: r.clone(),
            });
        }
    }
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::commands", %name, persist = "direct", "{e}");
    }
    // 环境变量存在性只查本进程视角（GUI 启动不继承 shell rc 的 export，查不到是常态，
    // 所以它只是提示信号，不是硬闸）；变量名与写入端同源，口径只留一处。
    let key_var = crate::takeover::Endpoint::direct_key_var(name);
    Ok(json!({
        "direct": direct,
        "rewritten": rewritten,
        "rewrite_failed": rewrite_failed,
        "key_var": key_var,
        "key_var_set": std::env::var(&key_var).is_ok(),
    }))
}

/// 写模型元数据声明的完整链（IPC 与 REST 转调同一函数）。
///
/// 某后端的生效能力（UI 灰显用）：预设 ⊕ 声明。桌面 IPC `get_backend_capabilities`
/// 与网关 REST `GET /admin/backends/:name/capabilities` **转调同一函数**（后端页接线片）。
pub fn capabilities_view(st: &State, backend: &str) -> Result<Value, String> {
    let row = st
        .store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.name == backend)
        .ok_or_else(|| format!("no backend named `{backend}`"))?;
    let caps = crate::gateway::capability::effective(row.engine.as_deref(), &row.capabilities);
    let caps_json = caps.to_json();
    let mut keys: Vec<&str> = caps_json
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    keys.sort_unstable();
    Ok(json!({ "engine": row.engine, "keys": keys }))
}

/// 参数目录（全局可用键清单）：桌面 IPC `get_param_catalog` 与网关 REST
/// `GET /admin/params/catalog` **转调同一函数**（后端页接线片）。纯函数，无状态。
pub fn param_catalog() -> Value {
    serde_json::to_value(
        crate::gateway::catalog::ENTRIES
            .iter()
            .map(|en| {
                json!({
                    "key": en.key,
                    "group": en.group,
                    "default_policy": en.default_policy,
                })
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or(Value::Null)
}

/// 模型元数据视图（生效声明 + 手工单价）：桌面 IPC `model_meta_get` 与网关 REST
/// `GET /admin/models/meta` **转调同一函数**（后端页接线片）。只读，无副作用。
pub fn model_meta_view(st: &State) -> Result<Value, String> {
    let map = st.store.effective_model_meta().map_err(|e| e.to_string())?;
    let prices = st.store.model_prices().map_err(|e| e.to_string())?;
    let rows: Vec<Value> = map
        .into_iter()
        .map(|(model, meta)| {
            let mut v = serde_json::to_value(meta).unwrap_or_else(|_| json!({}));
            if let Some(obj) = v.as_object_mut() {
                // 手工单价（片4）：null = 未设 = 在线也不计价。
                let p = prices.get(&model);
                obj.insert("model".into(), json!(model));
                obj.insert(
                    "price".into(),
                    match p {
                        Some(p) => json!({
                            "input": p.input,
                            "output": p.output,
                            "cache_read": p.cache_read,
                            "cache_creation": p.cache_creation,
                        }),
                        None => Value::Null,
                    },
                );
            }
            v
        })
        .collect();
    Ok(json!(rows))
}

/// 历史统计窗口：7 天（与桌面 IPC `model_metrics` 同口径）。
const STATS_WINDOW_MS: i64 = 7 * 86_400_000;

/// ②区模型指标合成（后端页接线收尾片）：每个暴露模型一条，桌面 IPC 与网页 REST
/// 转调同一函数（同源同口径由结构成立）。口径：空闲显历史均值、在飞切实时；
/// 拿不到一律 null（UI 显 `—`，不造假数字）。出七字段：
/// streaming / prefill_tps / decode_tps / ctx_used / ctx_max / other_active / vlm。
pub fn model_metrics_view(st: &State) -> Result<Value, String> {
    let rows = st.store.list_backends().map_err(|e| e.to_string())?;
    let mut models: BTreeSet<String> = Default::default();
    for b in &rows {
        models.extend(b.models.iter().cloned());
    }
    let snaps = st.monitor.snapshot();
    let agg = st.metrics.snapshot_models(&st.monitor.count_by_model());
    let since = now_ms() - STATS_WINDOW_MS;
    // 元数据有效值（人工声明 ⊕ 后端参数 ⊕ 探测，跨后端取最小；未知 = null 不瞎猜）。
    let meta = st.store.effective_model_meta().unwrap_or_default();

    let out: Vec<Value> = models
        .iter()
        .map(|m| {
            let live = snaps.iter().find(|s| &s.model == m);
            let mm = agg.iter().find(|x| &x.model == m);
            let (avg_pf, ctx_used, other) = st
                .store
                .model_usage_stats(m, since)
                .unwrap_or((None, None, false));
            let streaming = live.is_some() || mm.map(|x| x.active_streams > 0).unwrap_or(false);
            // 实时速率：与浮条同一公式、同一纠偏键（分模型分后端，rates.rs 统一出口）。
            let prefill = live
                .filter(|s| s.phase == "prefill" && s.prefill_ms > 0)
                .map(|s| {
                    let k = st.metrics.pre_coeff(&s.backend, &s.model);
                    crate::gateway::rates::prefill_rate(
                        s.req_bytes,
                        s.est_input_tokens,
                        s.prefill_ms,
                        k,
                    )
                })
                .or(avg_pf);
            let decode = live
                .map(|s| {
                    let k = st.metrics.dec_coeff(&s.backend, &s.model);
                    let gen = s
                        .ttft_ms
                        .map(|t| s.elapsed_ms.saturating_sub(t))
                        .unwrap_or(0);
                    crate::gateway::rates::dec_rate(s.bytes, s.data_events, gen, k)
                })
                .filter(|v| *v > 0.0)
                .or_else(|| mm.map(|x| x.tokens_per_s).filter(|v| *v > 0.0));
            json!({
                "model": m,
                "streaming": streaming,
                "prefill_tps": prefill.map(|v| v.round() as i64),
                "decode_tps": decode.map(|v| v.round() as i64),
                "ctx_used": ctx_used,
                // 支持 ctx：模型元数据解析（人工 > 后端参数/探测 > 未知 null，UI 显 —）。
                "ctx_max": meta.get(m).and_then(|e| e.ctx).map(Value::from).unwrap_or(Value::Null),
                "other_active": other,
                // VLM 三态（模型元数据 VLM 声明（人工>探测）> 已确认名单 > Unknown 放行）。
                "vlm": match crate::gateway::model_capabilities::resolve_image_input_capability(
                    m, meta.get(m).and_then(|e| e.vlm), true,
                ) {
                    crate::gateway::model_capabilities::ImageInputCapability::Supported => "sup",
                    crate::gateway::model_capabilities::ImageInputCapability::Unsupported => "uns",
                    crate::gateway::model_capabilities::ImageInputCapability::Unknown => "unk",
                },
            })
        })
        .collect();
    Ok(Value::Array(out))
}

/// ctx/output 非 0 = 强制覆盖（超后端允许范围钳到边界）；reasoning/vlm 三态：
/// 0 = 自动（跟随探测），1 = 强制开，2 = 强制关。落库后自动重写受管端的接管配置
/// （元数据变了，客户端里的真值不能留着旧的）。返回「落库值 + 钳界提示语 + 受管端
/// 自动重写报告」。
pub fn model_meta_set_core(
    st: &State,
    model: &str,
    ctx: i64,
    output: i64,
    reasoning: Option<i64>,
    vlm: Option<i64>,
) -> Result<Value, String> {
    let res = st
        .store
        .set_model_meta(model, ctx, output, reasoning.unwrap_or(0), vlm.unwrap_or(0))
        .map_err(|e| e.to_string())?;
    let resynced = resync_takeovers(st);
    let mut clamped = Vec::new();
    if res.clamped_ctx {
        clamped.push(format!(
            "ctx {ctx} → {}（后端当前服务上限 {}；抬高它要改后端参数 ctx、重启后端、再 ⟳ 重扫——不是模型能力上限）",
            res.ctx,
            res.cap_ctx.unwrap_or_default()
        ));
    }
    if res.clamped_output {
        clamped.push(format!(
            "output {output} → {}（后端当前服务上限 {}）",
            res.output,
            res.cap_output.unwrap_or_default()
        ));
    }
    let message = if !clamped.is_empty() {
        format!("超出后端允许范围，已钳到边界：{}", clamped.join("；"))
    } else if res.ctx == 0 && res.output == 0 && res.reasoning == 0 && res.vlm == 0 {
        "已恢复自动（取后端设定值）".to_string()
    } else {
        "已保存".to_string()
    };
    let mut v = serde_json::to_value(&res).map_err(|e| e.to_string())?;
    v["message"] = json!(message);
    v["resynced"] = json!(resynced);
    Ok(v)
}

/// 写/清模型手工单价的完整链（IPC 与 REST 转调同一函数，片4，USD / 百万 token）。
///
/// 四维全空 = 清除。单价只影响计价，不改接管配置，无需 resync。
pub fn model_price_set_core(
    st: &State,
    model: &str,
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
) -> Result<Value, String> {
    let all_none =
        input.is_none() && output.is_none() && cache_read.is_none() && cache_creation.is_none();
    let price = (!all_none).then_some(crate::services::pricing::Price {
        input: input.unwrap_or(0.0),
        output: output.unwrap_or(0.0),
        cache_read: cache_read.unwrap_or(0.0),
        cache_creation: cache_creation.unwrap_or(0.0),
    });
    let priced = st
        .store
        .set_model_price(model, price)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "priced": priced,
        "message": if priced { "单价已保存（仅在线后端计价）" } else { "单价已清除" },
    }))
}

/// ⟳ 背后的真操作，供其它写路径复用（桌面 IPC `refresh_backend`、halogen 切档对齐、
/// 网页版 REST 都走这一份）。**切档路径必须走这里，不得另写一套同步逻辑**——
/// 探活口径、掩码处理、「扫描失败≠后端挂了」的拆分、回写 yaml、接管重下发全在这一份里。
/// `via` 只进运行日志，用于分清是谁触发的。
pub async fn refresh_one(st: &State, name: &str, via: &str) -> Result<Value, String> {
    let store = st.store.clone();
    let row = store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("后端 `{name}` 不存在"))?;
    if !row.enabled {
        // 停用后端不探活：互斥引擎（halogen/gufo）共用地址，探活打到的是
        // 别家在应答，报「成功」纯属说谎（UI 侧 ⟳ 同步禁用，这里兜底）。
        return Err(format!("后端 `{name}` 已停用，启用后才能探活"));
    }
    let probe = probe(&store, name).await?;
    if !probe.healthy {
        return Ok(json!({
            "healthy": false,
            "scan_failed": false,
            "latency_ms": probe.latency_ms,
            "error": probe.error,
            "added": [], "removed": [], "kept": row.models.len(),
        }));
    }
    let input = discover::DiscoverInput {
        base_url: row.base_url.clone(),
        protocol: row.protocol.clone(),
        // 列表接口只回掩码；这里拿的是库内真值，防御性再过一遍掩码。
        api_key: row.api_key.filter(|k| !k.is_empty() && k != "***"),
    };
    // 探活过了、扫描却失败：这是「扫描失败」，不是「后端挂了」。以前这里直接 Err，
    // UI 弹「刷新失败：扫描上游失败：…」，读起来像后端连不上（实报：oMLX 那行）。
    // 拆开报：healthy=true + scan_failed=true，本地清单原样保留。
    let disc = match discover::discover(&input).await {
        Ok(d) => d,
        Err(e) => {
            return Ok(json!({
                "healthy": true,
                "scan_failed": true,
                "latency_ms": probe.latency_ms,
                "error": e,
                "added": [], "removed": [], "kept": row.models.len(),
            }));
        }
    };
    let mut found: Vec<crate::types::ScannedModel> = disc
        .models
        .into_iter()
        .map(|c| crate::types::ScannedModel {
            id: c.id,
            ctx: c.ctx,
            output: c.output,
            reasoning: c.reasoning,
            vlm: c.vlm,
        })
        .collect();
    // 互斥引擎（计划 2026-12-21；判据拆分见计划 2026-12-28-跨机 D2）：
    // · 引擎实况现档 = /v1/models 报的那一个真实 id（real_ids），刷新尾部据此对账暴露位；
    // · 扫机位「模型·*」参数槽预设注册档位条目（只增）；
    // · 库内现有上游名并入扫描结果——sync 的「移除」半边对这类后端天然不触发，
    //   未激活档名不再被摘成游离，代理槽位指向它永远有效（只增不删）。
    // 两个判据分开：`exclusive` = 行属性（单模型暴露，含用户手动开的 mlx-serve）；
    // `halctl_ok` = 引擎族（只有 halogen/gufo 有 halctl 机位可扫档位预设）。
    let exclusive = crate::engine::exclusive_of(row.exclusive, row.engine.as_deref());
    let halctl_ok = crate::engine::halctl_channel_ok(row.engine.as_deref());
    let real_ids: Vec<String> = found.iter().map(|s| s.id.clone()).collect();
    let scan_preset = |e: &Value| {
        let presets = crate::services::halctl::model_presets(e);
        if presets.is_empty() {
            tracing::warn!(target: "llm_switch::backend", backend = %name,
                "档位预设扫描为空（机位 hal_env.py 未回模型三键，或无机位预设）");
        }
        let map: std::collections::BTreeMap<String, crate::services::halctl::ModelPreset> = presets
            .iter()
            .map(|p| (p.model_id.clone(), p.clone()))
            .collect();
        if !map.is_empty() {
            if let Ok(text) = serde_json::to_string(&map) {
                let _ = st
                    .store
                    .set_setting(crate::services::halctl::MODEL_PRESETS_SETTING, &text);
            }
        }
        presets
    };
    if exclusive {
        // 档位预设扫描只有 halctl 机位（halogen/gufo）有；行属性开互斥的其它引擎
        // （mlx-serve）没有机位，跳过扫描、只并入库内上游名（评审 P1-3：dispatch
        // 按引擎族放行，否则 mlx 行必报「未知控制面通道」）。
        if halctl_ok {
            if let Ok((ctl, c)) = crate::services::halctl::dispatch(st, row.engine.clone()) {
                match crate::services::halctl::env(&ctl, c).await {
                    Ok(env) => {
                        for p in scan_preset(&env) {
                            if !found.iter().any(|s| s.id == p.model_id) {
                                found.push(crate::types::ScannedModel {
                                    id: p.model_id,
                                    ctx: None,
                                    output: None,
                                    reasoning: None,
                                    vlm: None,
                                });
                            }
                        }
                    }
                    Err(e) => tracing::warn!(target: "llm_switch::backend", backend = %name,
                        "档位预设扫描失败（本轮只增不删仍生效）：{e}"),
                }
            }
        }
        for m in &row.models {
            let up = row.aliases.get(m).and_then(|v| v.as_str()).unwrap_or(m);
            if !found.iter().any(|s| s.id == up) {
                found.push(crate::types::ScannedModel {
                    id: up.to_string(),
                    ctx: None,
                    output: None,
                    reasoning: None,
                    vlm: None,
                });
            }
        }
    }
    let sync = store
        .sync_backend_models(name, &found)
        .map_err(|e| e.to_string())?;
    // 持久化：⟳ 改了 DB 清单就必须镜像回 config.yaml，否则下次启动 seed_backends
    // 会拿陈旧 yaml 把新增模型洗掉（实报：刷新追加的模型重启后消失，再刷新才回来）。
    if let Err(e) = persist_config_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::backend", backend = %name, "persist config.yaml failed: {e}");
    }
    // 互斥引擎暴露位对账（计划 2026-12-21）：引擎实况现档开、其余档名关——开关即切档器。
    // 指向旧档的槽位自动改派到现档名，随后 resync_takeovers 把新名与新 ctx 下发到各端。
    // 现档认不出（扫描异常形态）就不动，不替用户猜。
    if exclusive && real_ids.len() == 1 {
        let cur_up = &real_ids[0];
        if let Ok(Some(row2)) = store.backend_by_name(name) {
            let upstream_of = |p: &String| -> String {
                row2.aliases
                    .get(p)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| p.clone())
            };
            if let Some(cur_public) = row2.models.iter().find(|p| upstream_of(p) == *cur_up) {
                let mut flipped_off: Vec<String> = Vec::new();
                for p in &row2.models {
                    let want = p == cur_public;
                    if row2.is_exposed(p) != want
                        && store.set_model_exposed_forced(name, p, want).is_ok()
                        && !want
                    {
                        flipped_off.push(p.clone());
                    }
                }
                if !flipped_off.is_empty() {
                    let remapped =
                        crate::takeover::remap_stale_slots(&store, name, &flipped_off, cur_public);
                    tracing::info!(target: "llm_switch::backend", backend = %name,
                        to = %cur_public, slots = ?remapped, "切档对账：暴露位归位，旧档槽位已改派");
                }
            }
        }
    }
    // 刷新顺带落了新的探测真值：受管端的接管配置跟着自动重写（无差异不写盘）。
    let resynced = resync_takeovers(st);
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "BE320 backend.refresh",
        message: "backend model list refreshed",
        request_id: None,
        backend: Some(name),
        model: None,
        extra: json!({
            "added": sync.added.len(), "removed": sync.removed.len(),
            "kept": sync.kept, "via": via,
        }),
    });
    Ok(json!({
        "healthy": true,
        "scan_failed": false,
        "latency_ms": probe.latency_ms,
        "error": Value::Null,
        "added": sync.added, "removed": sync.removed, "kept": sync.kept,
        // **只数写成功的**：`resync_takeovers` 的报告里「出错」也收一条
        // （`takeover/mod.rs` 的 `Err(e) => push({app, error})`），拿长度当「已重写」
        // 会在全部失败时继续说假话。出错项已在 `resync_takeovers` 内部 warn 落日志，不丢信息。
        "resynced": resynced_written(&resynced),
    }))
}

/// 接管重下发报告里**真正写成功**的条数。
/// 为什么不能直接拿报告长度：`resync_takeovers` 把出错的端也收成一条 `{app, error}`
/// （`takeover::resync_managed` 的 `Err(e)` 分支），用长度当「已重写」会在写入失败时
/// 继续对用户说假话——与本片刚修掉的那句 toast 同性质（AGENTS §六 不造假）。
/// 出错信息不丢：`resync_takeovers` 内部已按端 warn 落运行日志。
pub fn resynced_written(reports: &[Value]) -> usize {
    reports.iter().filter(|r| r.get("error").is_none()).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{BackendUpsert, Protocol};

    fn store_two() -> Store {
        let store = Store::in_memory().unwrap();
        for name in ["a", "b"] {
            store
                .upsert_backend(&BackendUpsert {
                    name: name.into(),
                    base_url: "http://127.0.0.1:9".into(),
                    backup_base_url: None,
                    protocol: Protocol::OpenaiChat,
                    api_key: None,
                    weight: 1,
                    enabled: true,
                    engine: None,
                    webui_url: None,
                    webui_user: None,
                    webui_password: None,
                    health_path: None,
                    models: vec![],
                    aliases: serde_json::json!({}),
                    capabilities: serde_json::json!({}),
                    params: serde_json::json!({}),
                })
                .unwrap();
        }
        store
    }

    #[test]
    fn solo_and_all_selection() {
        let store = store_two();
        // 只留 b：a 被关掉
        let changed = apply_backend_selection(&store, Some("b")).unwrap();
        assert_eq!(changed, vec!["a".to_string()]);
        let flags: Vec<(String, bool)> = store
            .list_backends()
            .unwrap()
            .into_iter()
            .map(|b| (b.name, b.enabled))
            .collect();
        assert_eq!(
            flags,
            vec![("a".to_string(), false), ("b".to_string(), true)]
        );

        // 再点一次 b：没有变化
        assert!(apply_backend_selection(&store, Some("b"))
            .unwrap()
            .is_empty());

        // 全部启用：a 回来
        assert_eq!(
            apply_backend_selection(&store, None).unwrap(),
            vec!["a".to_string()]
        );
        assert!(store.list_backends().unwrap().iter().all(|b| b.enabled));
    }

    /// 端到端：真起一个只答 `/v1/models` 的小服务，探活必须绿。
    /// （`curl` 通、探活不通这种差异以前真发生过，光靠单测纯函数钉不住。）
    #[tokio::test]
    async fn probe_against_a_real_models_endpoint() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"data":[{"id":"mock-a","max_model_len":8192}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "live".into(),
                base_url: format!("http://127.0.0.1:{port}"),
                protocol: Protocol::OpenaiChat,
                weight: 1,
                enabled: true,
                models: vec![],
                ..Default::default()
            })
            .unwrap();
        let out = probe(&store, "live").await.unwrap();
        assert!(out.healthy, "探活应当成功：{:?}", out.error);
        assert_eq!(out.status, Some(200));
    }

    /// 端口没开（oMLX 停了的现场）：一条能读懂的错误，不再四段半截 URL。
    #[tokio::test]
    async fn probe_on_closed_port_reports_the_site_once() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener); // 端口随即空出来 → 连接被拒
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "down".into(),
                base_url: format!("http://127.0.0.1:{port}/v1"),
                protocol: Protocol::OpenaiChat,
                weight: 1,
                enabled: true,
                models: vec![],
                ..Default::default()
            })
            .unwrap();
        let out = probe(&store, "down").await.unwrap();
        assert!(!out.healthy);
        let err = out.error.unwrap();
        assert!(
            err.starts_with(&format!("连不上 http://127.0.0.1:{port}")),
            "{err}"
        );
        assert_eq!(
            err.matches(&format!("127.0.0.1:{port}")).count(),
            1,
            "四个候选端点不许各抄一遍：{err}"
        );
        assert!(!err.contains("/v1/models"), "错误里别混端点路径：{err}");
    }

    /// 备用地址兕底（2026-12-30 用户拍板）：主地址完全连不上、备用可达 ⇒ 健康，
    /// 且不写 last_error（UI 见 last_error 非空就挂红色错误行，健康灯配红线像报错）。
    #[tokio::test]
    async fn probe_falls_back_to_backup_base_url() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"data":[{"id":"mock-a"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead); // 端口随即空出来 → 连接被拒（雷电拔线的活现场）。

        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "dual".into(),
                base_url: format!("http://127.0.0.1:{dead_port}"),
                backup_base_url: Some(format!("http://127.0.0.1:{port}")),
                protocol: Protocol::OpenaiChat,
                weight: 1,
                enabled: true,
                models: vec![],
                ..Default::default()
            })
            .unwrap();
        let out = probe(&store, "dual").await.unwrap();
        assert!(out.healthy, "备用可达就算健康：{:?}", out.error);
        assert!(
            out.error.is_none(),
            "经备用健康时不许留 last_error：{:?}",
            out.error
        );
    }

    /// 两地址都死：错误要把主、备都说明白——只说主地址连不上，
    /// 会把人支去重启其实在备用接口上活得好好的服务。
    #[tokio::test]
    async fn probe_reports_both_addresses_when_backup_also_down() {
        let d1 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p1 = d1.local_addr().unwrap().port();
        drop(d1);
        let d2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p2 = d2.local_addr().unwrap().port();
        drop(d2);
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "both-dead".into(),
                base_url: format!("http://127.0.0.1:{p1}"),
                backup_base_url: Some(format!("http://127.0.0.1:{p2}")),
                protocol: Protocol::OpenaiChat,
                weight: 1,
                enabled: true,
                models: vec![],
                ..Default::default()
            })
            .unwrap();
        let out = probe(&store, "both-dead").await.unwrap();
        assert!(!out.healthy);
        let err = out.error.unwrap();
        assert!(
            err.contains(&format!("127.0.0.1:{p1}")) && err.contains(&format!("127.0.0.1:{p2}")),
            "错误要把主、备两个地址都说明白：{err}"
        );
    }

    /// 端口没开时只报一条站点根结论 —— 不许把 4 个候选端点的同一句错误各抄一遍
    /// （实报：omlx 行的 last_error 是四段被截断的半截 URL，读不出「端口没开」）。
    #[test]
    fn connect_failure_collapses_to_one_line() {
        let msg = failure_message(
            Some("连不上 http://localhost:8000（TCP 连不上（端口没在监听 / 服务未启动））".into()),
            vec!["/v1/models → HTTP 502".into()],
        );
        assert!(msg.starts_with("连不上 http://localhost:8000"));
        assert_eq!(msg.matches("连不上 http://localhost:8000").count(), 1);
        assert!(!msg.contains("/v1/models"));
    }

    /// 有 HTTP 应答（401/404）时按端点逐条列，超过 3 条折叠，别撑爆 last_error。
    #[test]
    fn http_failures_are_listed_but_folded() {
        let msg = failure_message(None, vec![]);
        assert_eq!(msg, "探活端点没有应答");

        let msg = failure_message(
            None,
            vec![
                "/v1/models → HTTP 401".into(),
                "/models → HTTP 401".into(),
                "/api/tags → HTTP 404".into(),
                "/v1beta/models → HTTP 404".into(),
            ],
        );
        assert!(msg.contains("/v1/models → HTTP 401"));
        assert!(msg.contains("…等 4 个端点"));
        // 第 4 条被折叠，正文只留前三条。
        assert!(!msg.contains("/v1beta/models"));
    }

    // ── 后端管理共用件的纯逻辑测试（从 commands 随共用件一起搬来）──────────

    fn input(name: &str) -> BackendInput {
        BackendInput {
            name: name.into(),
            base_url: "http://new".into(),
            backup_base_url: None,
            original_name: None,
            protocol: "openai_chat".into(),
            api_key: None,
            weight: 0,
            enabled: true,
            engine: None,
            models: vec!["m".into()],
            probe: vec![],
            aliases: Value::Null,
            webui_url: None,
            webui_user: None,
            webui_password: None,
        }
    }

    /// P1 回归：前端表单没有的三列必须原样带回去，否则保存一次后端
    /// 就把探测写出来的健康检查路径与能力表清成 NULL。
    #[test]
    fn upsert_keeps_probe_written_columns() {
        let mut prev = crate::types::backend_row_for_test("lab");
        prev.health_path = Some("/healthz".into());
        prev.capabilities = serde_json::json!({"vlm": true});
        prev.params = serde_json::json!({"temperature": 0.2});

        let up = build_upsert(input("lab"), Some(&prev));
        assert_eq!(up.health_path.as_deref(), Some("/healthz"));
        assert_eq!(up.capabilities, serde_json::json!({"vlm": true}));
        assert_eq!(up.params, serde_json::json!({"temperature": 0.2}));
        // 表单里那一份仍然是真值，别被旧行盖掉。
        assert_eq!(up.base_url, "http://new");
        assert_eq!(up.models, vec!["m".to_string()]);
        // 权重 0 归一到 1（老毛病顺带钉住）。
        assert_eq!(up.weight, 1);
    }

    /// 新后端没有旧行：三列落 schema 默认值 `{}`（不是被 "null" 盖掉默认值）。
    #[test]
    fn upsert_of_new_backend_uses_schema_defaults() {
        let up = build_upsert(input("fresh"), None);
        assert_eq!(up.health_path, None);
        assert_eq!(up.capabilities, serde_json::json!({}));
        assert_eq!(up.params, serde_json::json!({}));
        // 表单里没带别名（JSON null）→ 落空对象，别把 "null" 写进 NOT NULL 列。
        assert_eq!(up.aliases, serde_json::json!({}));
    }

    /// 新增撞名必须拒 —— 这是「加不上后端」最常见的真因：用户以为在新增，
    /// 后端却把同名老后端整行覆盖了（列表里没新行、老行被洗）。
    #[test]
    fn duplicate_name_on_create_is_rejected() {
        let e = check_target("omlx", None, true).unwrap_err();
        assert!(e.contains("已存在"), "{e}");
        assert!(e.contains("编辑"), "{e}");
        // 没人占这个名字：放行。
        assert!(check_target("omlx2", None, false).is_ok());
        // 编辑态带了原名（UI 名称锁死，正常等于 name）：放行。
        assert!(check_target("omlx", Some("omlx"), true).is_ok());
        // 改名不走这条路（名称即定位键）。
        let e = check_target("omlx-b", Some("omlx"), true).unwrap_err();
        assert!(e.contains("不支持改名"), "{e}");
    }

    #[test]
    fn normalize_input_trims_and_requires_scheme() {
        let mut i = input("  lab  ");
        i.base_url = "  http://127.0.0.1:8000/v1/  ".into();
        let (name, base) = normalize_input(&i).unwrap();
        assert_eq!(name, "lab");
        assert_eq!(base, "http://127.0.0.1:8000/v1");

        // 漏 scheme 的老写法（用户就是会这么敲）以前能落库，落进去是一条永远
        // 探不活的死行 —— 现在在保存这一步就拦下，并指出该补什么。
        i.base_url = "localhost:8000".into();
        let e = normalize_input(&i).unwrap_err();
        assert!(e.contains("http://"), "{e}");

        i.base_url = "http://".into();
        assert!(normalize_input(&i).unwrap_err().contains("主机名"));
        // 去尾斜杠必须排在 scheme / 主机名校验之后，否则这两条会被扫成
        // `http:` 然报成「缺前缀」，把真正的原因盖掉。
        i.base_url = "http:///v1".into();
        assert!(normalize_input(&i).unwrap_err().contains("主机名"));

        i.base_url = "http://ok".into();
        i.name = "   ".into();
        assert!(normalize_input(&i).unwrap_err().contains("不能为空"));
    }

    /// 空串字段一律收敛成 None/空，别把 "" 存进库。
    #[test]
    fn upsert_normalises_blank_strings() {
        let mut i = input("lab");
        i.api_key = Some(String::new());
        i.webui_url = Some("   ".into());
        i.webui_user = Some(String::new());
        i.webui_password = Some(String::new());
        let up = build_upsert(i, None);
        assert_eq!(up.api_key, None);
        assert_eq!(up.webui_url, None);
        assert_eq!(up.webui_user, None);
        assert_eq!(up.webui_password, None);
    }

    /// 掩码口径：API Key 与控制台密码都打码（REST 曾漏掩密码，钉住别再漏）。
    #[test]
    fn mask_keys_covers_both_secrets() {
        let mut row = crate::types::backend_row_for_test("lab");
        row.api_key = Some("sk-real".into());
        row.webui_password = Some("pw-real".into());
        let masked = mask_keys(vec![row]);
        assert_eq!(masked[0].api_key.as_deref(), Some("***"));
        assert_eq!(masked[0].webui_password.as_deref(), Some("***"));
    }

    /// 「试过」不等于「写成了」：出错项一律不计入，否则前端会宣称没发生过的重写。
    #[test]
    fn resync_count_excludes_failed_reports() {
        assert_eq!(resynced_written(&[]), 0);
        assert_eq!(
            resynced_written(&[json!({"app": "codex", "changed": true})]),
            1
        );
        // 混合：只有成功的那条计入，出错项不冒充「已重写」。
        assert_eq!(
            resynced_written(&[
                json!({"app": "codex", "changed": true}),
                json!({"app": "pi", "error": "配置文件不可写"}),
            ]),
            1
        );
        // 全失败 → 0：这条才是「前端不许说已重写」的真正判据。
        assert_eq!(
            resynced_written(&[json!({"app": "pi", "error": "配置文件不可写"})]),
            0
        );
    }
}
