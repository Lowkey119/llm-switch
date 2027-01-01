use super::{ApiError, State};
use crate::gateway::model_kind;
use crate::store::Store;
use crate::types::{now_ms, LogQuery};
use axum::extract::{Path, Query, State as AxumState};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn router(state: Arc<State>) -> axum::Router {
    use axum::routing::{any, delete, get, post, put};
    // 控制面也要能收大 body（例如配置文件编辑器），统一用同一个上限；
    // 推理入口另有 `LimitedJson` 给出可读的 413。
    let body_limit = state.config.server.max_body_bytes();
    axum::Router::new()
        .route("/health", get(health))
        .route("/status", get(status))
        // Prometheus 文本 exposition（计划 B 片⑤）：现成看板直接来抓；只读、走既有鉴权门。
        .route("/metrics", get(metrics_prometheus))
        // Prometheus 文本 exposition（计划 B 片⑤）：现成看板直接来抓；只读、走既有鉴权门。
        .route("/v1/models", get(list_models))
        .route("/v1/models/:id", get(get_model))
        // M1/M2 inference entrypoints (Anthropic + OpenAI Chat + Responses + Gemini).
        .merge(super::handlers::routes(state.clone()))
        // 媒体端点透传（11b）：images/audio 四入口，按工种类择路。
        .merge(super::media_proxy::router(state.clone()))
        // 视频任务亲和代理（切片 B / 12）：建任务/轮询/取件全程回同后端。
        .merge(super::video_proxy::router(state.clone()))
        // Control plane consumed by the desktop UI.
        .route("/admin/backends", get(list_backends).post(upsert_backend))
        .route("/admin/backends/:name/enabled", post(set_enabled))
        .route("/admin/backends/:name/exclusive", post(set_exclusive))
        .route("/admin/backends/:name/direct", post(set_direct))
        .route("/admin/backends/:name", delete(delete_backend))
        .route("/admin/backends/:name/console", put(update_backend_console))
        // 后端页接线片：能力视图 + 单后端刷新（与 IPC 转调同一底层）。
        .route(
            "/admin/backends/:name/capabilities",
            get(backend_capabilities_route),
        )
        .route("/admin/backends/:name/refresh", post(refresh_backend_route))
        // 模型级开关（M12-A）。模型名一律走请求体：LM Studio 之类的上游会给出
        // `bartowski/xxx.gguf` 这种带斜杠的 id，塞进路径段会直接把路由切碎。
        .route(
            "/admin/backends/:name/model/exposed",
            put(model_set_exposed),
        )
        .route("/admin/backends/:name/model/accept", put(model_set_accept))
        .route("/admin/backends/:name/model/rename", put(model_rename))
        .route("/admin/backends/:name/model", delete(model_remove))
        // 模型元数据与单价按**暴露名**全局定位（与后端无关），不挂后端路径下；
        // 模型名可能含 `/`，一律走请求体（与模型级开关同口径，见上方注释）。
        .route(
            "/admin/models/meta",
            get(model_meta_get_route).put(model_meta_set),
        )
        .route("/admin/models/price", put(model_price_set))
        .route("/admin/models/metrics", get(model_metrics_route))
        .route("/admin/backends/probe-models", post(probe_models))
        .route("/admin/backends/probe-consoles", post(probe_consoles))
        // 模型分组（与 IPC `model_groups` 转调同一 `takeover::option_groups_json`）。
        .route("/admin/model-groups", get(model_groups_route))
        .route("/admin/logs", get(query_logs))
        // 观测域补口（计划《网页版远程操控》·观测页界面接线片）：日志筛选项 / 导出 /
        // 清理 / 级别热改 + 系统资源快照。全部转调与桌面 IPC 同一底层
        // （services::logs / services::sysmon），口径逐字一致（LG300）。
        .route("/admin/logs/facets", get(log_facets))
        .route("/admin/logs/export", get(log_export))
        .route("/admin/logs/purge", post(log_purge))
        .route("/admin/logs/level", get(log_level_get).put(log_level_put))
        .route("/admin/sys-stats", get(sys_stats))
        // M7 · 后端控制台反向代理：目标取自 backends 表登记的 webui_url/base_url，
        // 请求方只贡献 path/query——但这道「白名单」由登记方可写，所以它依赖
        // 访问令牌（见下方 auth 层）；凭据注入还额外受 console.rs 的同主机约束。
        // 入口统一用无尾斜杠 /console/:id：matchit 对 "/console/:id/" 空尾路径不匹配（实测 404），
        // 根页面注入 <base> 后，子资源自然落到 /console/:id/*path 被代理。
        .route("/console/:id", any(super::console::root))
        .route("/console/:id/*path", any(super::console::proxied))
        .route("/admin/params", get(list_params).put(put_param))
        // 参数目录（与 IPC `get_param_catalog` 转调同一 `backend::param_catalog`）。
        .route("/admin/params/catalog", get(param_catalog_route))
        .route("/admin/params/:id", delete(delete_param))
        .route("/admin/usage/summary", get(usage_summary))
        .route("/admin/usage/daily", get(usage_daily))
        .route("/admin/usage/records", get(usage_records))
        .route("/admin/usage/cost", get(usage_cost_route))
        .route("/admin/usage/stats", get(usage_stats_route))
        .route("/admin/usage/media", get(usage_media_route))
        .route("/admin/metrics", get(metrics_snapshot))
        .route("/admin/metrics/models", get(metrics_by_model))
        .route("/admin/rates", get(rates_outlet))
        .route("/admin/rates/line", get(rates_line))
        // 网页版观测页要与桌面同源同口径（计划《网页版远程操控》片① 子件 f，审查
        // P13(e)/(f)）：这两条与桌面 IPC `get_engine_rates` / `get_backend_model_rates`
        // 转调**同一个函数**（`rates::engine_rates_of_inflight` /
        // `rates::backend_model_cards`），不是另算一套。
        .route("/admin/rates/engine", get(rates_engine))
        .route("/admin/rates/backend-models", get(rates_backend_models))
        .route("/admin/telemetry", get(telemetry_snapshot))
        .route("/admin/cache/stats", get(cache_stats))
        .route("/admin/cache/purge", post(cache_purge))
        .route(
            "/admin/cache/policies",
            get(list_cache_policies).put(put_cache_policy),
        )
        .route("/admin/cache/policies/:scope", delete(delete_cache_policy))
        // Skills（M6-A）：列表/扫描/开关/卸载/备份/全局分发方式。
        .route("/admin/skills", get(list_skills))
        .route("/admin/skills/scan", post(scan_skills))
        .route("/admin/skills/resync", post(resync_skills))
        .route(
            "/admin/skills/settings",
            get(get_skill_settings).put(put_skill_settings),
        )
        .route(
            "/admin/skills/backups",
            get(list_skill_backups).post(backup_skills_now),
        )
        .route("/admin/skills/backups/:id", delete(delete_skill_backup))
        .route(
            "/admin/skills/backups/:id/restore",
            post(restore_skill_backup),
        )
        // Skills 安装/导入/未纳管/仓库（M6-B）。
        .route("/admin/skills/install", post(install_skill))
        .route("/admin/skills/import-zip", post(import_skills_zip))
        .route("/admin/skills/unmanaged", get(list_unmanaged_skills))
        .route("/admin/skills/claim", post(claim_skill))
        .route(
            "/admin/skills/repos",
            get(list_skill_repos).post(add_skill_repo),
        )
        .route("/admin/skills/repos/:id", delete(delete_skill_repo))
        // 技能仓库启停（技能页接线片）：与 IPC `set_skill_repo_enabled` 转调同一
        // `skill::set_repo_enabled`。映射表 §3.3 原表漏了这条命令，就地补上。
        .route(
            "/admin/skills/repos/:id/enabled",
            put(set_skill_repo_enabled),
        )
        // Skills 发现与更新（M6-C）。
        .route("/admin/skills/discover", post(discover_skills))
        .route("/admin/skills/search", get(search_skills_endpoint))
        .route("/admin/skills/check-updates", post(check_skill_updates))
        .route("/admin/skills/update", post(update_skill_endpoint))
        .route("/admin/skills/:dir/doc", get(read_skill_doc))
        .route("/admin/skills/:dir/apps/:app", put(set_skill_app_enabled))
        .route("/admin/skills/:dir", delete(uninstall_skill))
        // 客户端接管（M9-A）：状态 / 接管 / 回滚 / 备份 / 设置。
        .route("/admin/takeover", get(takeover_status))
        .route("/admin/matrix", get(matrix_get))
        .route("/admin/matrix/cell", post(matrix_cell))
        // 预设配置一键还原：现状 + 还原（app 可选，缺省全量）。
        .route("/admin/preset", get(preset_status))
        .route("/admin/preset/restore", post(preset_restore))
        .route(
            "/admin/takeover/claude/switches",
            get(claude_switches_get).put(claude_switches_put),
        )
        .route(
            "/admin/takeover/settings",
            get(get_takeover_settings).put(put_takeover_settings),
        )
        .route("/admin/takeover/backups", get(list_takeover_backups))
        .route(
            "/admin/takeover/backups/:id",
            delete(delete_takeover_backup),
        )
        .route(
            "/admin/takeover/backups/:id/restore",
            post(restore_takeover_backup),
        )
        // 网关钥匙管理（计划《网页版远程操控》§三.5(a)）：网页版发/改名/停用/吊销
        // 钥匙的唯一通道——鸡生蛋：网页要管钥匙，先得有网页能调的钥匙接口。
        // 形状照抄仓内惯例（`/admin/backends/:name/enabled` 同族），字段名与桌面 IPC
        // 逐字一致（共用 `services::gateway_keys::view`），前端不必为传输层写第二套解析。
        // **明文只在创建响应出现一次，没有明文重取端点**（桌面 IPC 的剪贴板通道保留）。
        .route(
            "/admin/keys",
            get(list_gateway_keys).post(create_gateway_key),
        )
        .route("/admin/keys/:id/rename", post(rename_gateway_key))
        .route("/admin/keys/:id/enabled", post(set_gateway_key_enabled))
        .route("/admin/keys/:id", delete(delete_gateway_key))
        // 跨机机器管理（计划 2026-12-28-跨机 D3）：与桌面 IPC 共用同一批 Store 机器
        // 方法与 services::machines 连通测试，形状字段逐字一致。
        .route("/admin/machines", get(list_machines).post(create_machine))
        // 局域网候选机发现（计划 2026-12-29-跨机 片①）：静态段，必须排在 `:id` 之前
        // ——否则 axum 会把 `discover` 当成机器 id 吃掉（与 scan-interval 同款纪律）。
        .route("/admin/machines/discover", get(discover_machines))
        // 一次性密码推公钥（计划 2026-12-29-跨机 功能 2/3）：本机公钥清单是静态段，
        // 必须排在 `:id` 之前；其余三条带机器 id。
        .route("/admin/machines/pubkeys", get(list_local_pubkeys))
        .route("/admin/machines/:id/keys/push", post(push_machine_key))
        .route("/admin/machines/:id/keys", get(list_machine_keys))
        .route("/admin/machines/:id/keys/revoke", post(revoke_machine_key))
        .route(
            "/admin/machines/:id",
            put(update_machine).delete(delete_machine),
        )
        .route("/admin/machines/:id/enabled", post(set_machine_enabled))
        .route("/admin/machines/:id/test", post(test_machine))
        // 跨机扫描器（跨机计划片③）：立即扫描 / 读台账 / 显式纳管，与桌面 IPC 同源。
        .route("/admin/machines/:id/scan", post(scan_machine_now))
        .route("/admin/machines/:id/agents", get(list_machine_agents))
        .route(
            "/admin/machines/:id/agents/:app/adopt",
            post(adopt_machine_agent),
        )
        // 跨机扫描设置（跨机计划片⑦ / D4）：扫描间隔 + 漂移自动修复开关，与桌面 IPC 同源。
        .route(
            "/admin/machines/scan-interval",
            get(get_scan_interval).put(put_scan_interval),
        )
        .route(
            "/admin/machines/auto-repair",
            get(get_auto_repair).put(put_auto_repair),
        )
        // 跨机远端接管写路径（跨机计划片④ / D1；2026-12-30 一键接管片①：`claude` 单端 → `:app` 八端通用）：
        // 六动作与桌面 IPC `machine_takeover_*` 转调同一批 `services::machine_takeover` 函数。
        // apply/model/revert 按 `:app` 分发；resync/backups/restore 是跨端动作，`:app` 仅为
        // URL 形状统一（老 `/claude/` URL 照旧命中，向后兼容）。
        .route(
            "/admin/machines/:id/takeover/:app/apply",
            post(machine_takeover_apply),
        )
        .route(
            "/admin/machines/:id/takeover/:app/model",
            post(machine_takeover_set_model),
        )
        .route(
            "/admin/machines/:id/takeover/:app/resync",
            post(machine_takeover_resync),
        )
        .route(
            "/admin/machines/:id/takeover/:app/revert",
            post(machine_takeover_revert),
        )
        .route(
            "/admin/machines/:id/takeover/:app/backups",
            get(machine_takeover_backups),
        )
        .route(
            "/admin/machines/:id/takeover/:app/backups/:backup_id/restore",
            post(machine_takeover_restore_backup),
        )
        // 跨机技能部署（跨机计划片⑥ / D6）：强制 Copy + 记账哈希鉴定 + 纳管，
        // 与桌面 IPC `machine_skill_*` 转调同一批 `services::machine_skill` 函数。
        .route(
            "/admin/machines/:id/skills/deploy",
            post(machine_skill_deploy),
        )
        .route(
            "/admin/machines/:id/skills/adopt",
            post(machine_skill_adopt),
        )
        .route(
            "/admin/machines/:id/skills/ledger",
            get(machine_skill_ledger),
        )
        .route(
            "/admin/machines/:id/skills/uninstall",
            post(machine_skill_uninstall),
        )
        // 跨机速率面板部署（跨机速率面板片③）：远端机器装速率面板（网关真值口径、
        // 估算关），与桌面 IPC `machine_ext_*` 转调同一批 `services::machine_ext` 函数。
        .route(
            "/admin/machines/:id/ext/install",
            post(machine_ext_install),
        )
        .route(
            "/admin/machines/:id/ext/adopt",
            post(machine_ext_adopt),
        )
        // 快速启停（M9-C）：暂停/恢复接单，与菜单栏同一开关。
        .route("/admin/gateway/pause", post(pause_gateway))
        .route("/admin/gateway/resume", post(resume_gateway))
        // 设置域补口（计划《网页版远程操控》片⑥）：路由策略 / 日志保留 / 配置归档。
        // 全部转调与桌面 IPC 同一底层（st.routing 热改层 / settings 覆盖 / config_archive
        // 服务层），日志口径与 IPC 逐字一致（RT300 / LG301）。
        .route("/admin/settings/routing", get(get_routing).put(put_routing))
        .route(
            "/admin/settings/logs-retention",
            get(get_logs_retention).put(put_logs_retention),
        )
        .route("/admin/settings/archive/info", get(config_archive_info))
        .route(
            "/admin/settings/archive/backup",
            post(config_archive_backup_to),
        )
        .route(
            "/admin/settings/archive/restore",
            post(config_archive_restore_from),
        )
        // 配置文件编辑器（M12-D）：路径一律由接管清单决定，接口不吃任意路径。
        .route("/admin/takeover/:app/files", get(takeover_files))
        .route(
            "/admin/takeover/:app/file",
            get(takeover_file_read).put(takeover_file_write),
        )
        .route(
            "/admin/takeover/:app/model",
            get(takeover_model_get).put(takeover_model_put),
        )
        .route("/admin/takeover/:app/apply", post(apply_takeover))
        .route("/admin/takeover/:app/revert", post(revert_takeover))
        // 客户端接管补口（计划《网页版远程操控》片③）：配置文件路径自定义与恢复、
        // 代理启停。全部转调 `takeover`/`store` 的同一底层（与桌面 IPC 同源），
        // 日志口径与 IPC 逐字一致（TK008 / TK009）。
        .route("/admin/takeover/:app/path", put(takeover_path_set))
        .route("/admin/takeover/:app/enabled", post(agents_set_enabled))
        // 代理安装扫描（片③ 子件 b）：与桌面 IPC `agents_scan` 转调同一快照函数
        // （`services::agents_scan::snapshot`）。网页侧无 `agents://scan` 事件通道，
        // 刷新完成靠轮询本端点读 `scanning` 标志（映射表 §3.5 定档）。
        .route("/admin/agents/scan", get(agents_scan))
        // 客户端列清单（代理页接线片）：与桌面 IPC `client_list` 转调同一函数
        // （`takeover::client_columns`，D24 共用列）。只读，风险低（映射表 §3.6 定档）。
        .route("/admin/clients", get(client_columns_route))
        // 引擎档位（计划《网页版远程操控》片⑤）：halogen/gufo 双机位的控制台 + 参数 +
        // 版本 + 互斥切换。全部转调 `services::halctl` 的同一底层（与桌面 IPC 同源），
        // 沿用现有远程登录路径（SSH 双地址），不新造控制通道（映射表 §3.2 定档）。
        .route("/admin/engines/:ch/status", get(engine_status))
        .route("/admin/engines/:ch/control", post(engine_control))
        .route("/admin/engines/:ch/logs", get(engine_logs))
        .route("/admin/engines/:ch/versions", get(engine_versions))
        .route("/admin/engines/:ch/switch", post(engine_switch))
        .route("/admin/engines/:ch/backup", post(engine_backup))
        .route("/admin/engines/:ch/restore", post(engine_restore))
        .route("/admin/engines/:ch/image", delete(engine_image_del))
        .route(
            "/admin/engines/:ch/env",
            get(engine_env).put(engine_env_save),
        )
        .route(
            "/admin/engines/:ch/env/presets",
            get(engine_preset_list).post(engine_preset_save),
        )
        .route(
            "/admin/engines/:ch/env/presets/:name",
            delete(engine_preset_del),
        )
        .route("/admin/engines/:ch/env/apply", post(engine_preset_apply))
        .route(
            "/admin/engines/:ch/config",
            get(engine_cfg_get).put(engine_cfg_set),
        )
        .route("/admin/engines/use", post(engine_use))
        .route("/admin/engines/model-switch", post(engine_model_switch))
        // 网页版静态承载（计划《网页版远程操控》片① 子件 c）：挂在 **fallback** 上，
        // 只在上面任何路由都没命中时才轮到我们 —— 既有 API、协议入口、/console/* 反代
        // 全不受影响。保留前缀（/admin /v1 /console /health /status）由 web::classify
        // 判死回 404 JSON，免得 API 打错字拿到一页 HTML（见 gateway/web.rs 模块头）。
        .fallback(axum::routing::any(crate::gateway::web::serve_any))
        .layer(axum::extract::DefaultBodyLimit::max(body_limit))
        // 访问令牌（P0）：最后加的一层 = 最外层，先于 body limit 与任何 handler
        // 拦下未授权请求。`server.access_token` 未设时这里全放行（开放回环代理），
        // 但那时监听地址必须是回环，见 Config::validate。
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            super::auth::require_token,
        ))
        .with_state(state)
}

async fn health(
    AxumState(st): AxumState<Arc<State>>,
    headers: HeaderMap,
) -> (HeaderMap, Json<Value>) {
    // 环回自检：若请求带探针头，原样写回响应头，自检据此判断请求是否回到了本地路由。
    let mut out = HeaderMap::new();
    if let Some(nonce) = headers.get(super::loopback_probe::PROBE_HEADER) {
        if let Ok(v) = HeaderValue::from_str(nonce.to_str().unwrap_or("")) {
            out.insert(super::loopback_probe::PROBE_HEADER, v);
        }
    }
    (
        out,
        Json(json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_ms": st.uptime_ms(),
        })),
    )
}

#[derive(Serialize)]
struct StatusBackend {
    name: String,
    protocol: String,
    engine: Option<String>,
    enabled: bool,
    health_state: String,
    models: Vec<String>,
    webui_url: Option<String>,
}

async fn status(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let backends: Vec<StatusBackend> = st
        .store
        .list_backends()?
        .into_iter()
        .map(|b| StatusBackend {
            name: b.name,
            protocol: b.protocol,
            engine: b.engine,
            enabled: b.enabled,
            health_state: b.health_state,
            models: b.models,
            webui_url: b.webui_url,
        })
        .collect();

    // Rolling window for the header pill: last 24h.
    let day_ago = now_ms() - 24 * 3600 * 1000;
    let usage = st.store.usage_summary(day_ago, now_ms())?;
    // 今日计数（与桌面 IPC `get_status` 同口径：UTC 日界）——顶栏胶囊的「今日 N tokens」
    // 网页版也要有；缺了它浏览器侧只能显示 —，等于把桌面已有的信息藏起来。
    let day_start = now_ms() - (now_ms() % 86_400_000);
    let day_usage = st
        .store
        .usage_summary(day_start, now_ms())
        .unwrap_or_default();

    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_ms": st.uptime_ms(),
        // 实际监听端口（settings 覆盖 + 胶囊热切换都在 `listen_port` 里），
        // 不能用 config.server.port——端口被改过之后这两个值是不一样的。
        "listen": format!("{}:{}", st.config.server.host, st.listen_port()),
        "routing_policy": st.routing.read().expect("routing lock poisoned").policy,
        "paused": st.is_paused(),
        "cache": {
            "response_enabled": st.config.cache.response.enabled,
            "disk_gb": st.config.cache.response.disk_gb,
            "affinity": st.config.cache.affinity.enabled,
        },
        "backends": backends,
        "usage_24h": usage,
        "today_requests": day_usage.requests,
        "today_tokens": day_usage.input_tokens + day_usage.output_tokens,
    })))
}

#[derive(Serialize)]
struct ModelCard {
    id: String,
    object: &'static str,
    owned_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_length: Option<u32>,
}

/// Union of every enabled backend's models, de-duplicated by public name.
async fn list_models(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let mut seen: std::collections::BTreeMap<String, String> = Default::default();
    for b in st.store.list_backends()? {
        if !b.enabled {
            continue;
        }
        // 只列暴露的模型名（M12-A 开关）：被关掉的对外等于不存在。
        // 工种类互斥（11b）：媒体模型不进聊天客户端的模型清单——
        // 列出来只会诱导聊天客户端拿它发聊天请求然后撞墙。
        for m in b.exposed_models() {
            if model_kind::request_kind(&b.model_flags, &m) != model_kind::ModelKind::Chat {
                continue;
            }
            seen.entry(m).or_insert_with(|| b.name.clone());
        }
    }
    // ctx 真值：人工声明 ⊕ 后端参数/探测（跨后端取最小）；未知的模型不带该字段。
    let meta = st.store.effective_model_meta().unwrap_or_default();
    let data: Vec<ModelCard> = seen
        .into_iter()
        .map(|(id, owner)| ModelCard {
            context_length: meta
                .get(&id)
                .and_then(|m| m.ctx)
                .and_then(|c| u32::try_from(c).ok()),
            id,
            object: "model",
            owned_by: owner,
        })
        .collect();
    Ok(Json(json!({ "object": "list", "data": data })))
}

async fn get_model(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let owner = st
        .store
        .list_backends()?
        .iter()
        .find(|b| b.enabled && b.resolve_upstream(&id).is_some())
        .map(|b| b.name.clone())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "model_not_found",
                format!("unknown model `{id}`"),
            )
        })?;
    Ok(Json(json!({
        "id": id, "object": "model", "owned_by": owner, "created": 0
    })))
}

// ------------------------------------------------------------ admin surface

async fn list_backends(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    // 掩码口径与桌面 IPC 共用同一函数（`services::backend::mask_keys`）：
    // API Key 与控制台密码都打码。此前这里只掩了 api_key、漏掩 webui_password，
    // 网页版会把控制台密码明文发给浏览器（片② 核实出的真实泄露）。
    let rows = crate::services::backend::mask_keys(st.store.list_backends()?);
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|b| serde_json::to_value(b).unwrap_or(Value::Null))
        .collect();
    Ok(Json(json!({ "data": rows })))
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

#[derive(Deserialize)]
struct ExclusiveBody {
    exclusive: i64,
}

async fn set_exclusive(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ExclusiveBody>,
) -> Result<Json<Value>, ApiError> {
    // 转调与桌面 IPC 同一函数（同源同口径）：halogen/gufo 锁死、三态校验都在共用件里。
    let changed = crate::services::backend::set_exclusive_core(&st, &name, body.exclusive)
        .map_err(ApiError::internal)?;
    if !changed {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "backend_not_found",
            format!("no backend named `{name}`"),
        ));
    }
    tracing::info!(target: "llm_switch::routing", backend = %name, exclusive = body.exclusive, "backend exclusivity set");
    Ok(Json(json!({ "changed": changed })))
}

async fn set_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<EnabledBody>,
) -> Result<Json<Value>, ApiError> {
    // 转调与桌面 IPC 同一函数：halogen/gufo 同端口互斥（开一家自动关另一家）的
    // 处理在共用件里，REST 侧不再各写一套。此前这里只调 store 单点写、漏了互斥，
    // 网页版启用 halogen 时 gufo 不会被停用（两张卡同挂、流量归错）。
    let (changed, also_disabled) =
        crate::services::backend::set_enabled_core(&st, &name, body.enabled)
            .map_err(ApiError::internal)?;
    if !changed {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "backend_not_found",
            format!("no backend named `{name}`"),
        ));
    }
    tracing::info!(target: "llm_switch::routing", backend = %name, enabled = body.enabled, "backend toggled");
    Ok(Json(json!({
        "changed": changed,
        "also_disabled": also_disabled,
    })))
}

#[derive(Deserialize)]
struct ModelExposedBody {
    model: String,
    exposed: bool,
}

#[derive(Deserialize)]
struct ModelAcceptBody {
    model: String,
    accept: bool,
}

#[derive(Deserialize)]
struct ModelRenameBody {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct ModelRemoveBody {
    model: String,
}

/// 模型级校验失败（后端/模型不存在、暴露名撞车）一律 400，别混进 500。
fn model_err(e: crate::store::StoreError) -> ApiError {
    match e {
        crate::store::StoreError::Invalid(msg) => {
            ApiError::new(StatusCode::BAD_REQUEST, "model_error", msg)
        }
        other => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store",
            other.to_string(),
        ),
    }
}

pub(crate) fn model_log(
    st: &State,
    code: &'static str,
    message: String,
    backend: &str,
    extra: Value,
) {
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code,
        message: &message,
        request_id: None,
        backend: Some(backend),
        model: None,
        extra,
    });
}

/// 暴露开关：关掉 = 对客户端彻底隐身（`/v1/models` 不列、路由不选、硬打 404）。
async fn model_set_exposed(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ModelExposedBody>,
) -> Result<Json<Value>, ApiError> {
    let hit = st
        .store
        .set_model_exposed(&name, &body.model, body.exposed)
        .map_err(model_err)?;
    if !hit {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "model_not_found",
            format!("后端 `{name}` 上没有模型 `{}`", body.model),
        ));
    }
    model_log(
        &st,
        if body.exposed {
            "MD200 model.exposed"
        } else {
            "MD200 model.hidden"
        },
        format!("模型 `{}` 暴露状态改为 {}", body.model, body.exposed),
        &name,
        json!({ "model": body.model, "exposed": body.exposed }),
    );
    Ok(Json(
        json!({ "backend": name, "model": body.model, "exposed": body.exposed }),
    ))
}

/// 改名后的过渡开关：是否同时接受上游原名。
async fn model_set_accept(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ModelAcceptBody>,
) -> Result<Json<Value>, ApiError> {
    let hit = st
        .store
        .set_model_accept_upstream(&name, &body.model, body.accept)
        .map_err(model_err)?;
    if !hit {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "model_not_found",
            format!("后端 `{name}` 上没有模型 `{}`", body.model),
        ));
    }
    model_log(
        &st,
        "MD201 model.accept_upstream",
        format!("模型 `{}` 的上游原名过渡开关 = {}", body.model, body.accept),
        &name,
        json!({ "model": body.model, "accept": body.accept }),
    );
    Ok(Json(
        json!({ "backend": name, "model": body.model, "accept": body.accept }),
    ))
}

/// 换暴露名（缺省 = 上游 id）。参数覆盖与缓存策略的 ref_id 在同事务里跟着搬。
async fn model_rename(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ModelRenameBody>,
) -> Result<Json<Value>, ApiError> {
    let out = st
        .store
        .rename_model(&name, &body.from, &body.to)
        .map_err(model_err)?;
    // 持久化：改名（暴露名）要回写 config.yaml，否则重启后旧名复活。
    if let Err(e) = crate::config::persist_backends_to_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::routes", backend = %name, "persist config.yaml failed: {e}");
    }
    model_log(
        &st,
        "MD202 model.renamed",
        format!("模型 `{}` 的暴露名改为 `{}`", body.from, out.public_name),
        &name,
        json!({
            "from": body.from,
            "to": out.public_name,
            "upstream": out.upstream_name,
            "migrated_params": out.migrated_params,
            "migrated_cache_policies": out.migrated_cache_policies,
        }),
    );
    Ok(Json(serde_json::to_value(out).unwrap_or(Value::Null)))
}

/// 从该后端摘掉一个模型，连带清掉它的参数覆盖与缓存策略。
async fn model_remove(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ModelRemoveBody>,
) -> Result<Json<Value>, ApiError> {
    let out = st
        .store
        .remove_model(&name, &body.model)
        .map_err(model_err)?;
    // 持久化：摘模型要回写 config.yaml，否则重启后模型被 yaml 原样灌回。
    if let Err(e) = crate::config::persist_backends_to_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::routes", backend = %name, "persist config.yaml failed: {e}");
    }
    model_log(
        &st,
        "MD203 model.removed",
        format!("从后端摘掉模型 `{}`", body.model),
        &name,
        json!({
            "model": body.model,
            "dropped_params": out.dropped_params,
            "dropped_cache_policies": out.dropped_cache_policies,
        }),
    );
    Ok(Json(serde_json::to_value(out).unwrap_or(Value::Null)))
}

async fn delete_backend(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    // 与 IPC 同一道闸：halogen 后端不许删（REST 侧也要有，别留后门）。
    if let Some(row) = st.store.backend_by_name(&name)? {
        let anchor_taken = crate::engine::halogen_anchor_taken(
            st.store
                .list_backends()
                .map_err(|e| ApiError::internal(e.to_string()))?
                .iter()
                .map(|b| b.name.as_str()),
        );
        if crate::engine::is_protected_halogen(&row.name, row.engine.as_deref(), anchor_taken) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "halogen_backend_protected",
                crate::engine::HALOGEN_PROTECTED,
            ));
        }
    }
    let Some(out) = st.store.delete_backend(&name)? else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "backend_not_found",
            format!("no backend named `{name}`"),
        ));
    };
    // 持久化：删后端要回写 config.yaml，否则下次启动 seed_backends 会复活它。
    if let Err(e) = crate::config::persist_backends_to_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::routes", backend = %name, "persist config.yaml failed: {e}");
    }
    Ok(Json(
        json!({ "deleted": name, "dropped_params": out.dropped_params,
                    "dropped_meta": out.dropped_meta }),
    ))
}

#[derive(Deserialize)]
struct LogQueryParams {
    level: Option<String>,
    backend: Option<String>,
    model: Option<String>,
    request_id: Option<String>,
    /// 准入日志按钥匙名筛（与 IPC 侧 `key_name` 同口径）。
    key_name: Option<String>,
    /// 跨机事件按机器筛（与 IPC 侧 `machine_id` 同口径，按 id 不按名字）。
    machine_id: Option<i64>,
    text: Option<String>,
    #[serde(default)]
    errors_only: bool,
    from: Option<i64>,
    to: Option<i64>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(serde::Deserialize)]
struct DailyParams {
    days: Option<i64>,
}

/// 媒体计量聚合（11d）：与 IPC `usage_media` 同一 store 口径。
async fn usage_media_route(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<RecordsParams>,
) -> Result<Json<Value>, ApiError> {
    let to = q.to.unwrap_or_else(crate::types::now_ms);
    let from = q.from.unwrap_or(to - 7 * 24 * 3600 * 1000);
    let rows = st.store.usage_media(from, to)?;
    Ok(Json(serde_json::to_value(rows).unwrap_or(Value::Null)))
}

async fn usage_daily(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<DailyParams>,
) -> Result<Json<Value>, ApiError> {
    // 查询前先做一次增量 rollup，保证页面看到的聚合不滞后于维护周期。
    let _ = st.store.rollup_usage_daily();
    let rows = st
        .store
        .usage_daily_list(q.days.unwrap_or(30).clamp(1, 365))?;
    Ok(Json(serde_json::to_value(rows).unwrap_or(Value::Null)))
}

#[derive(serde::Deserialize)]
struct RecordsParams {
    backend: Option<String>,
    model: Option<String>,
    entry: Option<String>,
    request_id: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    only_errors: Option<bool>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn usage_records(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<RecordsParams>,
) -> Result<Json<Value>, ApiError> {
    let rows = st
        .store
        .usage_records_query(&crate::types::UsageRecordQuery {
            backend: q.backend,
            model: q.model,
            entry_protocol: q.entry,
            request_id: q.request_id,
            from: q.from,
            to: q.to,
            only_errors: q.only_errors.unwrap_or(false),
            limit: q.limit.unwrap_or(100),
            offset: q.offset.unwrap_or(0),
        })?;
    Ok(Json(serde_json::to_value(rows).unwrap_or(Value::Null)))
}

async fn metrics_snapshot(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    let snap = st.metrics.snapshot(st.monitor.snapshot().len());
    let mut v = serde_json::to_value(snap).unwrap_or(Value::Null);
    // 缓存命中指标并进速率快照（M5.5-E，§5.5.5）。
    if let Some(obj) = v.as_object_mut() {
        obj.insert("cache".into(), cache_stats_json(&st));
    }
    Json(v)
}

/// Prometheus 文本 exposition 出口（计划 B 片⑤）：与 `/admin/metrics` 同源（同一份
/// 快照 + 缓存统计），换成 Prometheus 抓取格式，现成 Grafana/Prometheus 零配置可抓。
/// 只读、走既有 `require_token` 鉴权门，不新增豁免面。
async fn metrics_prometheus(AxumState(st): AxumState<Arc<State>>) -> Response {
    let snap = st.metrics.snapshot(st.monitor.snapshot().len());
    let cache = cache_stats_json(&st);
    let body = super::prometheus::render(&snap, &cache);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, super::prometheus::CONTENT_TYPE)],
        body,
    )
        .into_response()
}

/// 浮条/浮窗的统一出口（M12-C1）：在飞明细 + 按模型速率 + 全局摘要。
async fn rates_outlet(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(super::rates::snapshot(&st))
}

#[derive(Deserialize)]
struct LineParams {
    /// 发起方代理（pi / claude / codex / …）；缺省 = 不过滤（与浮窗同一口径）。
    app: Option<String>,
    /// 调用方进程祖先链（逗号分隔，自己在前）；同代理多实例分流用（BUG-1）。
    /// 缺省 = 不按 pid 过滤，旧扩展行为不变。
    pids: Option<String>,
    /// 机器维度（跨机速率面板，计划 2027-01-01）：缺省 = 只本机（旧口径，
    /// 现有浮窗/速率线/网页出口零改动）；`machine=<登记机器 id>` = 那台远端
    /// 机器的在飞——远端代理的速率面板取数用。
    machine: Option<i64>,
}

/// 单行速率线的出口：各家代理的速率扩展**只**从这里取数（口径见 `rates::line_json`）。
async fn rates_line(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<LineParams>,
) -> Json<Value> {
    let chain: Vec<u32> = q
        .pids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<u32>().ok())
        .collect();
    Json(super::rates::line_json(&st, q.app.as_deref(), Some(&chain), q.machine).await)
}

/// 引擎原生速率的统一出口（审查 P13(e)）：与桌面 IPC `get_engine_rates` 同源。
///
/// 与隔壁 `/admin/rates`（浮条口径：字节 ÷ 相位毫秒 × 纠偏系数）**不是同一种数**，
/// 别混用：这里是引擎自报计数器的差分真值，halogen 走 SSH、mlx 走后端 /metrics，
/// 合流 TTL 2s；引擎没报就如实 null，不拿估算冒充实测。
async fn rates_engine(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(super::rates::engine_rates_of_inflight(&st).await)
}

/// 「按后端 × 模型」速率卡的出口（审查 P13(f)）：与桌面 IPC
/// `get_backend_model_rates` 同源同形（裸数组，含在飞 decode 合并）。
async fn rates_backend_models(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(super::rates::backend_model_cards(&st))
}

/// 按模型的速率（M12-B）：监控页「按模型」面板与浮条共用这一个出口。
async fn metrics_by_model(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    let rows = st.metrics.snapshot_models(&st.monitor.count_by_model());
    Json(json!({ "data": rows }))
}

async fn telemetry_snapshot(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(Value::Array(super::telemetry::snapshot_json(&st)))
}

async fn query_logs(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<LogQueryParams>,
) -> Result<Json<Value>, ApiError> {
    let rows = st.store.query_logs(&LogQuery {
        from: q.from,
        to: q.to,
        level: q.level,
        backend: q.backend,
        model: q.model,
        request_id: q.request_id,
        auth_key: q.key_name,
        machine_id: q.machine_id,
        text: q.text,
        only_errors: q.errors_only,
        limit: q.limit.unwrap_or(200).min(2000),
        offset: q.offset.unwrap_or(0),
    })?;
    Ok(Json(json!({ "data": rows })))
}

// —— 观测域补口 handler（观测页界面接线片）——————————————————————————
// 全部转调与桌面 IPC 同一底层（`services::logs` / `services::sysmon`），
// 日志口径与 IPC 逐字一致（LG300）。网页侧没有 `logs://tail` 推送，
// 页面改轮询这组端点（映射表 §3.1 定档）。

async fn log_facets(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::services::logs::facets(&st).map_err(ApiError::internal)?,
    ))
}

/// NDJSON 导出：过滤器与 limit 口径同 IPC `logs_export`（默认 1 万、上限 10 万），
/// 响应带 attachment 头，浏览器直接落盘。
async fn log_export(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<LogQueryParams>,
) -> Result<Response, ApiError> {
    let rows = st.store.query_logs(&LogQuery {
        from: q.from,
        to: q.to,
        level: q.level,
        backend: q.backend,
        model: q.model,
        request_id: q.request_id,
        auth_key: q.key_name,
        machine_id: q.machine_id,
        text: q.text,
        only_errors: q.errors_only,
        limit: q.limit.unwrap_or(10_000).min(100_000),
        offset: q.offset.unwrap_or(0),
    })?;
    let nd = crate::services::logs::export_ndjson(&rows).map_err(ApiError::internal)?;
    let mut res = (StatusCode::OK, nd).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    res.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"llm-switch-logs.ndjson\""),
    );
    Ok(res)
}

#[derive(Deserialize)]
struct LogPurgeBody {
    before_ts: i64,
}

async fn log_purge(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<LogPurgeBody>,
) -> Result<Json<Value>, ApiError> {
    let deleted = crate::services::logs::purge(&st, body.before_ts).map_err(ApiError::internal)?;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn log_level_get(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    // 响应是裸 JSON 字符串（与 IPC `get_log_level` 的返回形状一致）。
    let level = crate::services::logs::level_get(&st).map_err(ApiError::internal)?;
    Ok(Json(Value::String(level)))
}

#[derive(Deserialize)]
struct LogLevelBody {
    level: String,
}

async fn log_level_put(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<LogLevelBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::logs::level_set(&st, &body.level).map_err(ApiError::internal)?;
    Ok(Json(json!({ "ok": true })))
}

/// 系统资源快照：与桌面 IPC `get_sys_stats` 转调同一个 `st.sysmon.snapshot`
/// （TTL 缓存合流；拿不到的指标如实 null，不编数）。
async fn sys_stats(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        st.sysmon
            .snapshot(&st.config.halctl, &st.config.data_dir())
            .await,
    ))
}

#[derive(Deserialize)]
struct WindowParams {
    from: Option<i64>,
    to: Option<i64>,
}

async fn usage_summary(
    AxumState(st): AxumState<Arc<State>>,
    Query(w): Query<WindowParams>,
) -> Result<Json<Value>, ApiError> {
    let to = w.to.unwrap_or_else(now_ms);
    let from = w.from.unwrap_or(to - 24 * 3600 * 1000);
    let summary = st.store.usage_summary(from, to)?;
    let by_model = st.store.usage_by_model(from, to)?;
    Ok(Json(json!({
        "from": from,
        "to": to,
        "summary": summary,
        "by_model": by_model.iter().map(|(m, reqs, toks)| json!({
            "model": m, "requests": reqs, "tokens": toks
        })).collect::<Vec<_>>(),
    })))
}

/// Seed the database from the config file so a fresh install is usable at once.
pub fn seed_backends(store: &Store, cfg: &crate::config::Config) -> Result<usize, String> {
    // config.yaml 只是种子，DB 才是真值（见 commands/config_io.rs 头注）：
    // `enabled` 没写进 yaml（None）时不覆盖 DB 里的运行态——UI 启用开关只写 DB、
    // 不回写 yaml，若按默认 true 整行洗回去，用户关掉的后端每次启动都会复活
    // （实报：关掉 lmstudio，下次进来又是开的）。显式写了 true/false 才覆盖。
    // 控制台三元组（webui_url/user/password）同理：webui 地址是用户在控制台页
    // 手工输入、独立于 base_url 的持久化配置（实报：每次启动都被 yaml 播种洗掉，
    // 推导值/NULL 洗回去，内嵌 iframe 就打不开真实控制台）。yaml 没显式写（或空串）
    // 就保留 DB 现值；写了非空值才以 yaml 为准——播种没有清除语义，清空走控制台页。
    // **api_key 同病且更隐蔽**：DB→yaml 镜像（row_to_cfg）刻意把密钥写成 None
    // （秘密不进 yaml），于是镜像跑过一次后 yaml 永远无 key，下次启动播种就把
    // 用户填的 API Key 洗成 NULL（实报：Unsloth 密钥被 headless 实例播种清空，
    // 下发全 401）。同 enabled/webui 三元组口径：yaml 没写就保留 DB 现值。
    struct Prev {
        enabled: bool,
        api_key: Option<String>,
        webui_url: Option<String>,
        webui_user: Option<String>,
        webui_password: Option<String>,
        backup_base_url: Option<String>,
    }
    let specified = |s: &Option<String>| s.as_deref().is_some_and(|v| !v.trim().is_empty());
    let existing: std::collections::HashMap<String, Prev> = store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|b| {
            (
                b.name.clone(),
                Prev {
                    enabled: b.enabled,
                    api_key: b.api_key,
                    webui_url: b.webui_url,
                    webui_user: b.webui_user,
                    webui_password: b.webui_password,
                    backup_base_url: b.backup_base_url,
                },
            )
        })
        .collect();
    let mut n = 0;
    for b in &cfg.backends {
        let mut upsert = b.to_upsert()?;
        if let Some(p) = existing.get(&b.name) {
            if b.enabled.is_none() {
                upsert.enabled = p.enabled;
            }
            if !specified(&b.api_key) {
                upsert.api_key = p.api_key.clone();
            }
            if !specified(&b.webui_url) {
                upsert.webui_url = p.webui_url.clone();
            }
            if !specified(&b.webui_user) {
                upsert.webui_user = p.webui_user.clone();
            }
            if !specified(&b.webui_password) {
                upsert.webui_password = p.webui_password.clone();
            }
            if !specified(&b.backup_base_url) {
                upsert.backup_base_url = p.backup_base_url.clone();
            }
        }
        store.upsert_backend(&upsert).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// 启用开关持久化（用户实报：关掉 lmstudio，下次进来又是开的）：
    /// config.yaml 只是种子——没显式写 `enabled` 的后端，播种不许把 DB 运行态洗掉。
    #[test]
    fn seed_backends_preserves_runtime_enabled_unless_configured() {
        use crate::types::BackendUpsert;
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "be".into(),
                base_url: "http://127.0.0.1:9".into(),
                protocol: crate::types::Protocol::OpenaiChat,
                enabled: false,
                models: vec![],
                weight: 1,
                ..Default::default()
            })
            .unwrap();

        let mut cfg = Config::default();
        cfg.backends.push(crate::config::BackendCfg {
            name: "be".into(),
            base_url: "http://127.0.0.1:9".into(),
            protocol: "openai_chat".into(),
            ..Default::default()
        });

        // ① yaml 没写 enabled（None）→ 播种必须保留 DB 里的关闭态，不许复活。
        seed_backends(&store, &cfg).unwrap();
        assert!(
            !store.list_backends().unwrap()[0].enabled,
            "yaml 未指定 enabled 时，用户关掉的后端不能被启动播种洗活"
        );

        // ② yaml 显式 `enabled: false` → 以 yaml 为准（headless 管理口径）。
        store.set_backend_enabled("be", true).unwrap();
        cfg.backends[0].enabled = Some(false);
        seed_backends(&store, &cfg).unwrap();
        assert!(
            !store.list_backends().unwrap()[0].enabled,
            "显式写死的 enabled 应每次启动覆盖 DB"
        );
    }

    /// 控制台三元组持久化（用户实报：控制台页填的 webui 地址每次重启都被洗掉，
    /// 内嵌 iframe 打不开真实控制台）：config.yaml 只是种子——没显式写 webui_* 的
    /// 后端，播种不许覆盖 DB 里用户手填的地址/账号/密码；写了非空值才以 yaml 为准。
    #[test]
    fn seed_backends_preserves_webui_triple_unless_configured() {
        use crate::types::BackendUpsert;
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "be".into(),
                base_url: "http://127.0.0.1:9".into(),
                protocol: crate::types::Protocol::OpenaiChat,
                enabled: true,
                models: vec![],
                weight: 1,
                webui_url: Some("http://10.0.0.2:9999/".into()),
                webui_user: Some("u".into()),
                webui_password: Some("p".into()),
                ..Default::default()
            })
            .unwrap();

        let mut cfg = Config::default();
        cfg.backends.push(crate::config::BackendCfg {
            name: "be".into(),
            base_url: "http://127.0.0.1:9".into(),
            protocol: "openai_chat".into(),
            ..Default::default()
        });

        // ① yaml 没写 webui_* → 播种必须原样保留 DB 里的手工输入（不许洗成 NULL/推导值）。
        seed_backends(&store, &cfg).unwrap();
        let row = &store.list_backends().unwrap()[0];
        assert_eq!(row.webui_url.as_deref(), Some("http://10.0.0.2:9999/"));
        assert_eq!(row.webui_user.as_deref(), Some("u"));
        assert_eq!(row.webui_password.as_deref(), Some("p"));

        // ② yaml 显式写非空 URL → 以 yaml 为准（headless 管理口径）。
        cfg.backends[0].webui_url = Some("http://10.0.0.2:8888/".into());
        seed_backends(&store, &cfg).unwrap();
        let row = &store.list_backends().unwrap()[0];
        assert_eq!(row.webui_url.as_deref(), Some("http://10.0.0.2:8888/"));
        assert_eq!(
            row.webui_user.as_deref(),
            Some("u"),
            "yaml 未写的两项仍保留"
        );

        // ③ 空串视为没写 → 仍保留 DB（播种没有清除语义，清空走控制台页）。
        cfg.backends[0].webui_url = Some(String::new());
        seed_backends(&store, &cfg).unwrap();
        let row = &store.list_backends().unwrap()[0];
        assert_eq!(row.webui_url.as_deref(), Some("http://10.0.0.2:8888/"));
    }

    /// API Key 持久化（实报：Unsloth 密钥被 headless 实例播种清空、下发全 401）：
    /// DB→yaml 镜像刻意不把密钥写进 yaml（row_to_cfg 恒 None），若播种不保留
    /// DB 现值，镜像跑过一次后每次启动都会把用户填的 key 洗成 NULL。
    #[test]
    fn seed_backends_preserves_api_key_unless_configured() {
        use crate::types::BackendUpsert;
        let store = Store::in_memory().unwrap();
        store
            .upsert_backend(&BackendUpsert {
                name: "be".into(),
                base_url: "http://127.0.0.1:9".into(),
                protocol: crate::types::Protocol::OpenaiChat,
                enabled: true,
                models: vec![],
                weight: 1,
                api_key: Some("sk-real".into()),
                ..Default::default()
            })
            .unwrap();

        let mut cfg = Config::default();
        cfg.backends.push(crate::config::BackendCfg {
            name: "be".into(),
            base_url: "http://127.0.0.1:9".into(),
            protocol: "openai_chat".into(),
            ..Default::default()
        });

        // ① yaml 没写 api_key（镜像回写的常态）→ 播种必须保住 DB 里的密钥。
        seed_backends(&store, &cfg).unwrap();
        assert_eq!(
            store.list_backends().unwrap()[0].api_key.as_deref(),
            Some("sk-real"),
            "yaml 无 key 时播种不许把 DB 密钥洗成 NULL"
        );

        // ② yaml 显式写非空 key → 以 yaml 为准（headless 管理口径）。
        cfg.backends[0].api_key = Some("sk-yaml".into());
        seed_backends(&store, &cfg).unwrap();
        assert_eq!(
            store.list_backends().unwrap()[0].api_key.as_deref(),
            Some("sk-yaml")
        );
    }

    #[tokio::test]
    async fn models_endpoint_unions_enabled_backends() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::util::ServiceExt;

        let store = Arc::new(Store::in_memory().unwrap());
        let mut cfg = Config::default();
        cfg.server.host = "127.0.0.1".into(); // 钉回环（默认 0.0.0.0 无凭证 = 401；AGENTS.md 铁律 16）
        let st = State::new(store.clone(), Arc::new(cfg));

        let mut on = crate::types::BackendUpsert {
            name: "on".into(),
            base_url: "http://x".into(),
            protocol: crate::types::Protocol::OpenaiChat,
            enabled: true,
            models: vec!["shared".into(), "only-on".into()],
            weight: 1,
            ..Default::default()
        };
        on.capabilities = json!({});
        store.upsert_backend(&on).unwrap();
        let off = crate::types::BackendUpsert {
            name: "off".into(),
            base_url: "http://y".into(),
            protocol: crate::types::Protocol::Anthropic,
            enabled: false,
            models: vec!["shared".into(), "hidden".into()],
            weight: 1,
            ..Default::default()
        };
        store.upsert_backend(&off).unwrap();

        let app = router(st);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/v1/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let ids: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["only-on", "shared"]);
    }
}

// ------------------------------------------------------------- param center

#[derive(Deserialize)]
struct ParamPut {
    scope: String,
    #[serde(default)]
    ref_id: String,
    key: String,
    value: Value,
    #[serde(default = "default_policy")]
    policy: String,
}

fn default_policy() -> String {
    "fill".into()
}

/// 某后端生效能力：与 IPC `get_backend_capabilities` 转调同一 `backend::capabilities_view`。
async fn backend_capabilities_route(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::services::backend::capabilities_view(&st, &name).map_err(ApiError::internal)?,
    ))
}

/// 单后端刷新（重探模型）：与 IPC `refresh_backend` 转调同一 `backend::refresh_one`（via="http"）。
async fn refresh_backend_route(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::services::backend::refresh_one(&st, &name, "http")
            .await
            .map_err(ApiError::internal)?,
    ))
}

/// 参数目录：与 IPC `get_param_catalog` 转调同一 `backend::param_catalog`（纯函数）。
async fn param_catalog_route() -> Result<Json<Value>, ApiError> {
    Ok(Json(crate::services::backend::param_catalog()))
}

/// 模型分组：与 IPC `model_groups` 转调同一 `takeover::option_groups_json`（裸数组）。
async fn model_groups_route(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(Value::Array(crate::takeover::option_groups_json(
        &st.store,
    ))))
}

async fn list_params(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let rows = st
        .store
        .list_param_overrides()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "overrides": rows })))
}

async fn put_param(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<ParamPut>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(req.scope.as_str(), "global" | "backend" | "model") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_scope",
            "scope must be global|backend|model",
        ));
    }
    if !matches!(req.policy.as_str(), "fill" | "override" | "clamp") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_policy",
            "policy must be fill|override|clamp",
        ));
    }
    // 值形状校验（与 IPC 保存口/注入口同口径）：空值拒收、数值键纠偏。
    let value = crate::gateway::params::normalize_value(&req.key, &req.policy, &req.value)
        .map_err(|m| ApiError::new(StatusCode::BAD_REQUEST, "invalid_value", m))?;
    let row = crate::types::ParamOverride {
        id: 0,
        scope: req.scope,
        ref_id: req.ref_id,
        key: req.key,
        value,
        policy: req.policy,
    };
    st.store
        .upsert_param_override(&row)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    super::on_params_changed(&st);
    // 与 IPC 保存口同口径：模型层顺手下发到后端本体，战报随响应带回（非模型层为 null）。
    let push = crate::services::param_push::push_override(
        &st,
        &row.scope,
        &row.ref_id,
        &row.key,
        Some(row.value.clone()),
    )
    .await;
    Ok(Json(json!({ "ok": true, "push": push })))
}

async fn delete_param(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    // 先取行再删：模型层删除要把后端里的值清回默认，删了才知道该清哪家的哪个键。
    let gone = st
        .store
        .list_param_overrides()
        .map_err(|e| ApiError::internal(e.to_string()))?
        .into_iter()
        .find(|r| r.id == id);
    st.store
        .delete_param_override(id)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    super::on_params_changed(&st);
    let push = match &gone {
        Some(r) => {
            crate::services::param_push::push_override(&st, &r.scope, &r.ref_id, &r.key, None).await
        }
        None => None,
    };
    Ok(Json(json!({ "ok": true, "push": push })))
}

// ------------------------------------------------------------------- cache
// M5.5-C：响应缓存的可观测与控制入口（Cache 页消费）。

use std::sync::atomic::Ordering as AtomicOrdering;

async fn cache_stats(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(cache_stats_json(&st))
}

/// 缓存统计 JSON（/admin/cache/stats 与 /admin/metrics 融合层共用）。
fn cache_stats_json(st: &Arc<State>) -> Value {
    let c = &st.cache;
    let s = &c.stats;
    let hits = s.hits.load(AtomicOrdering::Relaxed);
    let misses = s.misses.load(AtomicOrdering::Relaxed);
    json!({
        "hits": hits,
        "misses": misses,
        "hit_rate": if hits + misses > 0 { hits as f64 / (hits + misses) as f64 } else { 0.0 },
        "bypass": s.bypass.load(AtomicOrdering::Relaxed),
        "saved_input_tokens": s.saved_input_tokens.load(AtomicOrdering::Relaxed),
        "saved_output_tokens": s.saved_output_tokens.load(AtomicOrdering::Relaxed),
        "entries": c.len(),
        "memory_bytes": c.bytes(),
        "memory_budget_bytes": c.budget_bytes(),
        "disk_bytes": c.disk_bytes(),
        "disk_budget_bytes": c.disk_budget_bytes(),
        "enabled_globally": st.config.cache.response.enabled,
    })
}

#[derive(Deserialize)]
struct PurgeReq {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    backend: Option<String>,
    #[serde(default)]
    all: bool,
}

async fn cache_purge(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<PurgeReq>,
) -> Result<Json<Value>, ApiError> {
    let cleared = if req.all || (req.model.is_none() && req.backend.is_none()) {
        st.cache.clear()
    } else {
        let m = req.model.as_deref();
        let b = req.backend.as_deref();
        st.cache.purge_where(move |model, producer| {
            m.is_some_and(|mm| model == mm) || b.is_some_and(|bb| producer == bb)
        })
    };
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code: "CA104 cache.purged",
        message: "response cache purged",
        request_id: None,
        backend: req.backend.as_deref(),
        model: req.model.as_deref(),
        extra: json!({ "cleared": cleared }),
    });
    Ok(Json(json!({ "cleared": cleared })))
}

async fn list_cache_policies(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let rows = st.store.list_cache_policies()?;
    Ok(Json(
        rows.into_iter()
            .map(|(scope, policy)| json!({ "scope": scope, "policy": policy }))
            .collect(),
    ))
}

#[derive(Deserialize)]
struct PolicyReq {
    /// "global" | "model:<名>"
    scope: String,
    policy: Value,
}

async fn put_cache_policy(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<PolicyReq>,
) -> Result<Json<Value>, ApiError> {
    if req.scope != "global" && !req.scope.starts_with("model:") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_scope",
            "scope must be `global` or `model:<name>`",
        ));
    }
    if !req.policy.is_object() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_policy",
            "policy must be a JSON object",
        ));
    }
    st.store.upsert_cache_policy(&req.scope, &req.policy)?;
    super::reload_cache_policies(&st);
    Ok(Json(json!({ "ok": true })))
}

async fn delete_cache_policy(
    AxumState(st): AxumState<Arc<State>>,
    Path(scope): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let removed = st.store.delete_cache_policy(&scope)?;
    super::reload_cache_policies(&st);
    Ok(Json(json!({ "removed": removed })))
}

// ------------------------------------------------------------------- skills (M6-A)

/// 技能服务错误 → 400（均为面向用户的操作拒绝：非法名/归属存疑/已存在等）。
fn skill_err(err: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "skill_error", err)
}

fn skill_env(st: &State) -> crate::services::skill::SkillEnv {
    crate::services::skill::SkillEnv::from_config(&st.config)
}

async fn list_skills(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let skills = crate::services::skill::list(&env, &st.store).map_err(skill_err)?;
    Ok(Json(json!({ "skills": skills })))
}

async fn scan_skills(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let report = crate::services::skill::scan(&env, &st.store).map_err(skill_err)?;
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code: "SK001 skills.scan",
        message: "skills SSOT scan completed",
        request_id: None,
        backend: None,
        model: None,
        extra: report.clone(),
    });
    Ok(Json(report))
}

async fn resync_skills(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let outcomes = crate::services::skill::resync(&env, &st.store).map_err(skill_err)?;
    Ok(Json(json!({ "outcomes": outcomes })))
}

#[derive(Deserialize)]
struct SkillAppReq {
    enabled: bool,
}

async fn set_skill_app_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path((dir, app)): Path<(String, String)>,
    Json(req): Json<SkillAppReq>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::services::skill::SkillApp::parse(&app).map_err(skill_err)?;
    let env = skill_env(&st);
    let state = crate::services::skill::set_enabled(&env, &st.store, &dir, app, req.enabled)
        .map_err(skill_err)?;
    Ok(Json(json!({ "app_state": state })))
}

async fn uninstall_skill(
    AxumState(st): AxumState<Arc<State>>,
    Path(dir): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let backup = crate::services::skill::uninstall(&env, &st.store, &dir).map_err(skill_err)?;
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code: "SK003 skills.uninstalled",
        message: "skill uninstalled (backup retained)",
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "dir": dir, "backup": backup }),
    });
    Ok(Json(json!({ "backup": backup })))
}

async fn list_skill_backups(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let backups = crate::services::skill::list_backups(&env).map_err(skill_err)?;
    Ok(Json(json!({ "backups": backups })))
}

/// 立即备份全部技能（计划《网页版远程操控》片④）：与桌面 IPC `backup_skills_now`
/// 转调同一服务函数 `skill::backup_now`，返回形状逐字一致 `{backed_up: n}`。
async fn backup_skills_now(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let done = crate::services::skill::backup_now(&env, &st.store).map_err(skill_err)?;
    Ok(Json(json!({ "backed_up": done })))
}

async fn delete_skill_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    crate::services::skill::delete_backup(&env, &id).map_err(skill_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn restore_skill_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let view = crate::services::skill::restore_backup(&env, &st.store, &id).map_err(skill_err)?;
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code: "SK004 skills.restored",
        message: "skill restored from backup",
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "dir": view.dir, "backup": id }),
    });
    Ok(Json(json!({ "skill": view })))
}

async fn get_skill_settings(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(json!({
        "sync_method": crate::services::skill::get_sync_method(&st.store),
        "download_proxy": crate::services::skill::get_download_proxy(&st.store),
    }))
}

#[derive(Deserialize)]
struct SkillSettingsReq {
    sync_method: Option<String>,
    download_proxy: Option<String>,
}

async fn put_skill_settings(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<SkillSettingsReq>,
) -> Result<Json<Value>, ApiError> {
    if let Some(m) = req.sync_method.as_deref() {
        crate::services::skill::set_sync_method(&st.store, m).map_err(skill_err)?;
    }
    if let Some(p) = req.download_proxy.as_deref() {
        crate::services::skill::set_download_proxy(&st.store, p).map_err(skill_err)?;
    }
    Ok(Json(json!({
        "sync_method": crate::services::skill::get_sync_method(&st.store),
        "download_proxy": crate::services::skill::get_download_proxy(&st.store),
    })))
}

#[derive(Deserialize)]
struct InstallReq {
    owner: String,
    name: String,
    #[serde(default)]
    branch: Option<String>,
    /// 仓库内技能子目录（多技能仓库必填）。
    #[serde(default)]
    path: Option<String>,
}

async fn install_skill(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<InstallReq>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let view = crate::services::skill::install_from_repo(
        &env,
        &st.store,
        &req.owner,
        &req.name,
        req.branch.as_deref().unwrap_or("main"),
        req.path.as_deref(),
    )
    .await
    .map_err(skill_err)?;
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code: "SK002 skills.installed",
        message: "skill installed from repo",
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "dir": view.dir, "repo": format!("{}/{}", req.owner, req.name) }),
    });
    Ok(Json(json!({ "skill": view })))
}

#[derive(Deserialize)]
struct ImportZipReq {
    path: String,
}

async fn import_skills_zip(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<ImportZipReq>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let report =
        crate::services::skill::import_zip(&env, &st.store, std::path::Path::new(&req.path))
            .map_err(skill_err)?;
    Ok(Json(report))
}

async fn list_unmanaged_skills(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let items = crate::services::skill::scan_unmanaged(&env, &st.store).map_err(skill_err)?;
    Ok(Json(json!({ "unmanaged": items })))
}

#[derive(Deserialize)]
struct ClaimReq {
    dir: String,
    #[serde(default)]
    apps: Vec<String>,
}

async fn claim_skill(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<ClaimReq>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let view =
        crate::services::skill::claim(&env, &st.store, &req.dir, &req.apps).map_err(skill_err)?;
    Ok(Json(json!({ "skill": view })))
}

async fn list_skill_repos(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let repos = crate::services::skill::list_repos(&st.store).map_err(skill_err)?;
    Ok(Json(json!({ "repos": repos })))
}

#[derive(Deserialize)]
struct RepoReq {
    owner: String,
    name: String,
    #[serde(default)]
    branch: Option<String>,
}

async fn add_skill_repo(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<RepoReq>,
) -> Result<Json<Value>, ApiError> {
    crate::services::skill::add_repo(
        &st.store,
        &req.owner,
        &req.name,
        req.branch.as_deref().unwrap_or("main"),
    )
    .map_err(skill_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_skill_repo(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let removed = crate::services::skill::delete_repo(&st.store, id).map_err(skill_err)?;
    Ok(Json(json!({ "removed": removed })))
}

#[derive(Deserialize)]
struct RepoEnabledBody {
    enabled: bool,
}

/// 技能仓库启停：与 IPC 同一 `skill::set_repo_enabled`（技能页接线片）。
async fn set_skill_repo_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<RepoEnabledBody>,
) -> Result<Json<Value>, ApiError> {
    let changed =
        crate::services::skill::set_repo_enabled(&st.store, id, body.enabled).map_err(skill_err)?;
    Ok(Json(json!({ "changed": changed })))
}

#[derive(Deserialize)]
struct DiscoverReq {
    #[serde(default)]
    force: bool,
}

async fn discover_skills(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<DiscoverReq>,
) -> Result<Json<Value>, ApiError> {
    let out = crate::services::skill::discover(&st.store, req.force)
        .await
        .map_err(skill_err)?;
    Ok(Json(out))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn search_skills_endpoint(
    Query(params): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let out = crate::services::skill::search_skills_sh(
        &params.q,
        params.limit.unwrap_or(20),
        params.offset.unwrap_or(0),
    )
    .await
    .map_err(skill_err)?;
    Ok(Json(out))
}

async fn check_skill_updates(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let out = crate::services::skill::check_updates(&env, &st.store)
        .await
        .map_err(skill_err)?;
    Ok(Json(out))
}

#[derive(Deserialize)]
struct UpdateReq {
    /// 省略时对全部「可更新」技能逐个更新。
    #[serde(default)]
    dir: Option<String>,
}

async fn update_skill_endpoint(
    AxumState(st): AxumState<Arc<State>>,
    Json(req): Json<UpdateReq>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let out = match req.dir.as_deref() {
        Some(dir) => {
            let view = crate::services::skill::update_skill(&env, &st.store, dir)
                .await
                .map_err(skill_err)?;
            json!({ "skill": view })
        }
        None => crate::services::skill::update_all(&env, &st.store)
            .await
            .map_err(skill_err)?,
    };
    Ok(Json(out))
}

async fn read_skill_doc(
    AxumState(st): AxumState<Arc<State>>,
    Path(dir): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let env = skill_env(&st);
    let content = crate::services::skill::read_doc(&env, &dir).map_err(skill_err)?;
    Ok(Json(json!({ "content": content })))
}

#[derive(Deserialize)]
struct ConsoleBody {
    #[serde(default)]
    webui_url: Option<String>,
    #[serde(default)]
    webui_user: Option<String>,
    #[serde(default)]
    webui_password: Option<String>,
    /// 启停脚本路径（与地址/凭据同属控制台「入口设置」卡）。
    #[serde(default)]
    start_script: Option<String>,
    #[serde(default)]
    stop_script: Option<String>,
}

async fn update_backend_console(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<ConsoleBody>,
) -> Result<Json<Value>, ApiError> {
    let ok = st.store.set_backend_console(
        &name,
        body.webui_url.as_deref(),
        body.webui_user.as_deref(),
        body.webui_password.as_deref(),
        body.start_script.as_deref(),
        body.stop_script.as_deref(),
    )?;
    if !ok {
        return Err(ApiError::new(
            axum::http::StatusCode::NOT_FOUND,
            "not_found",
            "后端不存在",
        ));
    }
    // 持久化：控制台入口（webui/凭据/脚本）改动要回写 yaml，否则清空后被旧值复活。
    if let Err(e) = crate::config::persist_backends_to_yaml(&st.config, &st.store) {
        tracing::warn!(target: "llm_switch::routes", backend = %name, "persist config.yaml failed: {e}");
    }
    Ok(Json(json!({ "ok": true })))
}

async fn usage_cost_route(
    AxumState(st): AxumState<Arc<State>>,
    Query(w): Query<WindowParams>,
) -> Result<Json<Value>, ApiError> {
    let to = w.to.unwrap_or_else(now_ms);
    let from = w.from.unwrap_or(to - 24 * 3600 * 1000);
    crate::services::pricing::usage_cost(&st.store, from, to)
        .map(Json)
        .map_err(Into::into)
}

/// M8-B：一页聚合（百分位/缓存/客户端/三维日序列），Usage 页一次拉齐。
async fn usage_stats_route(
    AxumState(st): AxumState<Arc<State>>,
    Query(w): Query<WindowParams>,
) -> Result<Json<Value>, ApiError> {
    let to = w.to.unwrap_or_else(now_ms);
    let from = w.from.unwrap_or(to - 7 * 24 * 3600 * 1000);
    let (p50, p95) = st.store.usage_ttft_percentiles(from, to)?;
    let cache = st.store.usage_cache_counts(from, to)?;
    let clients = st.store.usage_by_client(from, to)?;
    let series = |dim: &str| -> Result<Value, ApiError> {
        let rows = st.store.usage_series(from, to, dim)?;
        Ok(Value::Array(
            rows.into_iter()
                .map(|(day, key, reqs, toks)| json!({"day": day, "key": key, "requests": reqs, "tokens": toks}))
                .collect(),
        ))
    };
    let hit = cache.get("hit").copied().unwrap_or(0);
    let miss = cache.get("miss").copied().unwrap_or(0);
    let denom = hit + miss;
    Ok(Json(json!({
        "from": from,
        "to": to,
        "ttft_p50_ms": p50,
        "ttft_p95_ms": p95,
        "cache": {
            "hit": hit, "miss": miss,
            "bypass": cache.get("bypass").copied().unwrap_or(0),
            "hit_rate": if denom > 0 { hit as f64 / denom as f64 } else { 0.0 },
        },
        "by_client": clients.iter().map(|c| json!({
            "client": c.client, "requests": c.requests,
            "input_tokens": c.input, "output_tokens": c.output,
        })).collect::<Vec<_>>(),
        "series": {
            "backend": series("backend")?,
            "model": series("model")?,
            "client": series("client")?,
        },
    })))
}

// ============================ 客户端接管（M9-A） ============================

async fn probe_models(
    Json(input): Json<crate::services::discover::DiscoverInput>,
) -> Result<Json<Value>, ApiError> {
    let found = crate::services::discover::discover(&input)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "discover_error", e))?;
    serde_json::to_value(found).map(Json).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "serialize",
            e.to_string(),
        )
    })
}

// ── 后端管理写入口（计划《网页版远程操控》片②）──────────────────────────────
// 全部转调 `services::backend` 的共用件（与桌面 IPC 同一函数），「同源同口径」
// 由结构成立；请求/响应形状与 IPC 逐字一致，前端不必为传输层写第二套解析。

/// 新增/整体更新后端。body 与桌面 IPC `upsert_backend` 的 `BackendInput` 同形。
async fn upsert_backend(
    AxumState(st): AxumState<Arc<State>>,
    Json(input): Json<crate::services::backend::BackendInput>,
) -> Result<Json<Value>, ApiError> {
    let id =
        crate::services::backend::upsert_backend_core(&st, input).map_err(ApiError::internal)?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct DirectBody {
    direct: bool,
}

/// 直连开关（三态里的网关/直连两档；停用走 enabled 端点）。
async fn set_direct(
    AxumState(st): AxumState<Arc<State>>,
    Path(name): Path<String>,
    Json(body): Json<DirectBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::backend::set_direct_core(&st, &name, body.direct)
        .map(Json)
        .map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct ModelMetaBody {
    /// 模型暴露名（可能含 `/`，所以走请求体不走路径段）。
    model: String,
    ctx: i64,
    output: i64,
    #[serde(default)]
    reasoning: Option<i64>,
    #[serde(default)]
    vlm: Option<i64>,
}

/// 写模型元数据声明（ctx/output 强制覆盖、reasoning/vlm 三态）。
/// 模型元数据视图：与 IPC `model_meta_get` 转调同一 `backend::model_meta_view`
///（后端页接线片；只读，裸数组不包 `{data:…}`）。
async fn model_meta_get_route(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::services::backend::model_meta_view(&st).map_err(ApiError::internal)?,
    ))
}

/// ②区模型指标合成（后端页接线收尾片）：与 IPC `model_metrics` 转调同一
/// `backend::model_metrics_view`（裸数组，每条带 streaming/prefill_tps/decode_tps/
/// ctx_used/ctx_max/other_active/vlm 七字段）。区别于 `/admin/metrics/models`
///（那是监控页「按模型」速率，形状 `{data:[…]}`）。
async fn model_metrics_route(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::services::backend::model_metrics_view(&st).map_err(ApiError::internal)?,
    ))
}

/// 按**暴露名**全局定位，与后端无关（与 IPC `model_meta_set` 同口径）。
async fn model_meta_set(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ModelMetaBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::backend::model_meta_set_core(
        &st,
        &body.model,
        body.ctx,
        body.output,
        body.reasoning,
        body.vlm,
    )
    .map(Json)
    .map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct ModelPriceBody {
    /// 模型暴露名（可能含 `/`，所以走请求体不走路径段）。
    model: String,
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
}

/// 写/清模型手工单价（四维全空 = 清除）。按**暴露名**全局定位。
async fn model_price_set(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ModelPriceBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::backend::model_price_set_core(
        &st,
        &body.model,
        body.input,
        body.output,
        body.cache_read,
        body.cache_creation,
    )
    .map(Json)
    .map_err(ApiError::internal)
}

/// 批量探测控制台可用性（纯读、零副作用）。body 空对象或 `{ids:[...]}`。
#[derive(Deserialize, Default)]
struct ProbeConsolesBody {
    #[serde(default)]
    ids: Vec<i64>,
}

async fn probe_consoles(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ProbeConsolesBody>,
) -> Result<Json<Value>, ApiError> {
    let out = crate::gateway::console::probe_batch(&st, &body.ids).await;
    let mut map = serde_json::Map::new();
    for (id, v) in out {
        let val = serde_json::to_value(v).map_err(|e| ApiError::internal(e.to_string()))?;
        map.insert(id.to_string(), val);
    }
    Ok(Json(Value::Object(map)))
}

fn takeover_err(err: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "takeover_error", err)
}

fn takeover_ctx(st: &State) -> (crate::takeover::TakeoverEnv, crate::takeover::Endpoint) {
    (
        crate::takeover::TakeoverEnv::from_config(&st.config, &st.store),
        crate::takeover::Endpoint::build(&st.config, &st.store),
    )
}

fn takeover_log(st: &State, code: &'static str, message: &'static str, extra: Value) {
    st.log.log(super::log::Event {
        level: super::log::Level::Info,
        code,
        message,
        request_id: None,
        backend: None,
        model: None,
        extra,
    });
}

async fn takeover_status(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let (env, ep) = takeover_ctx(&st);
    let rows = crate::takeover::status(&env, &st.store, &ep).map_err(takeover_err)?;
    Ok(Json(json!({
        "endpoint": { "base_root": ep.base_root, "api_root": ep.api_root, "models": ep.models },
        "clients": rows,
    })))
}

#[derive(Debug, serde::Deserialize)]
struct FileReadQuery {
    index: usize,
    #[serde(default)]
    reveal: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
struct FileWriteBody {
    index: usize,
    content: String,
    base_sha: String,
}

/// 编辑器的手势错误：并发冲突与格式错误要能被前端分辨（一个是 409，一个是 422）。
fn editor_err(err: String) -> ApiError {
    if err.starts_with("文件在你打开之后被改过") {
        ApiError::new(StatusCode::CONFLICT, "takeover_conflict", err)
    } else if err.contains("解析失败") {
        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_format", err)
    } else {
        takeover_err(err)
    }
}

async fn takeover_files(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let files = crate::takeover::editor::list(&st, app).map_err(editor_err)?;
    Ok(Json(json!({ "files": files })))
}

async fn takeover_file_read(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
    Query(q): Query<FileReadQuery>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let doc = crate::takeover::editor::read(&st, app, q.index, q.reveal.unwrap_or(false))
        .map_err(editor_err)?;
    serde_json::to_value(doc).map(Json).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "serialize",
            e.to_string(),
        )
    })
}

async fn takeover_file_write(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
    Json(body): Json<FileWriteBody>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let out = crate::takeover::editor::write(&st, app, body.index, &body.content, &body.base_sha)
        .map_err(editor_err)?;
    Ok(Json(out))
}

async fn apply_takeover(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let (env, ep) = takeover_ctx(&st);
    let report = crate::takeover::apply(&env, &st.store, &ep, app).map_err(takeover_err)?;
    if report["changed"] == json!(true) {
        takeover_log(
            &st,
            "TK001 takeover.applied",
            "client configuration taken over by local gateway",
            report.clone(),
        );
    }
    Ok(Json(report))
}

// ── 客户端接管补口（计划《网页版远程操控》片③）──────────────────────────────
// 配置文件路径自定义与恢复、代理启停。全部转调 `takeover`/`store` 的同一底层
// （与桌面 IPC 同源），日志口径与 IPC 逐字一致（TK008 / TK009）。

#[derive(Deserialize)]
struct PathBody {
    /// 身份键（白名单校验）：该端哪一份配置文件。
    default: String,
    /// 新位置（绝对路径或 `~/…`）。**缺省 / null = 恢复内置默认路径**。
    #[serde(default)]
    path: Option<String>,
}

/// 某端配置文件路径自定义；`path` 缺省 = 恢复默认（与 IPC `takeover_path_reset` 同语义）。
async fn takeover_path_set(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
    Json(body): Json<PathBody>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let (env, ep) = takeover_ctx(&st);
    let report = crate::takeover::set_path_override(
        &st.store,
        &env,
        &ep,
        app,
        &body.default,
        body.path.as_deref(),
    )
    .map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK008 takeover.path_override_changed",
        if body.path.is_some() {
            "config file path override changed"
        } else {
            "config file path override reset to default"
        },
        report.clone(),
    );
    Ok(Json(report))
}

#[derive(Deserialize)]
struct AgentEnabledBody {
    enabled: bool,
}

/// 代理安装扫描（片③ 子件 b）：转调与桌面 IPC 同一快照函数。
/// 网页侧无事件通道，`on_done` 传空闭包——后台刷新照跑，前端轮询读 `scanning`。
#[derive(Deserialize)]
struct AgentsScanQuery {
    #[serde(default)]
    force: Option<bool>,
    #[serde(default)]
    only: Option<String>,
}

async fn agents_scan(
    AxumState(st): AxumState<Arc<State>>,
    Query(q): Query<AgentsScanQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::services::agents_scan::snapshot(&st, q.force, q.only.as_deref(), || {})
        .map(Json)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "agents_scan_error", e))
}

/// 客户端列清单：与 IPC 同一 `takeover::client_columns`（裸数组，不包 `{data:…}`）。
async fn client_columns_route(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        crate::takeover::client_columns(&st.store).map_err(takeover_err)?,
    ))
}

/// 代理启停（只动清单——不碰配置文件、不清分配，启用即无损恢复）。
async fn agents_set_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
    Json(body): Json<AgentEnabledBody>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    st.store
        .set_agent_enabled(app.as_str(), body.enabled)
        .map_err(|e| takeover_err(e.to_string()))?;
    let report = json!({ "app": app.as_str(), "enabled": body.enabled });
    takeover_log(
        &st,
        "TK009 takeover.agent_toggled",
        "agent enabled/disabled (display only, no file changes)",
        report.clone(),
    );
    Ok(Json(report))
}

// ── 引擎档位（计划《网页版远程操控》片⑤）──────────────────────────────────────
// halogen/gufo 双机位的控制台 + 参数 + 版本 + 互斥切换。全部转调
// `services::halctl` 的同一底层（与桌面 IPC 同源），沿用现有远程登录路径
//（SSH 双地址），不新造控制通道。机位未注册明报错，绝不静默兜底。

/// 控制面动作白名单（与 IPC `halctl_control` 同口径）。
fn engine_control_body(err: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "engine_error", err)
}

#[derive(Deserialize)]
struct EngineControlBody {
    action: String,
}

async fn engine_status(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::status(&cfg, c)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_control(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EngineControlBody>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::control(&cfg, c, &body.action)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineLogsQuery {
    #[serde(default = "default_tail")]
    tail: u32,
    #[serde(default = "default_level")]
    level: String,
}
fn default_tail() -> u32 {
    200
}
fn default_level() -> String {
    "info".into()
}

async fn engine_logs(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Query(q): Query<EngineLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::logs(&cfg, c, q.tail, &q.level)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_versions(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::versions(&cfg, c)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineSwitchBody {
    tag: String,
}

async fn engine_switch(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EngineSwitchBody>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::switch_version(&cfg, c, &body.tag)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::backup_set(&cfg, c)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_restore(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::restore(&cfg, c)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineImageBody {
    tag: String,
}

async fn engine_image_del(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EngineImageBody>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::image_delete(&cfg, c, &body.tag)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_env(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::env(&cfg, c)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_env_save(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(values): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::env_save(&cfg, c, values)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EnginePresetSaveBody {
    name: String,
    values: Value,
}

async fn engine_preset_list(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    // 预设列表 = 参数面板快照里的 presets 字段（与 IPC `halctl_env` 同源）。
    engine_env(AxumState(st), Path(ch)).await
}

async fn engine_preset_save(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EnginePresetSaveBody>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::env_preset_save(&cfg, c, &body.name, body.values)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EnginePresetApplyBody {
    name: String,
}

async fn engine_preset_apply(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EnginePresetApplyBody>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) =
        crate::services::halctl::dispatch(&st, Some(ch.clone())).map_err(engine_control_body)?;
    let mut r = crate::services::halctl::env_preset_apply(&cfg, c, &body.name)
        .await
        .map_err(engine_control_body)?;
    // 切档后对齐链与 IPC `halctl_env_preset_apply` 同口径（回包含 align_warnings/resynced）。
    if r["ok"].as_bool() == Some(true) {
        let (warnings, resynced) = crate::services::halctl::align_after_switch(&st, &ch).await;
        r["align_warnings"] = Value::Array(warnings);
        r["resynced"] = json!(resynced);
    }
    Ok(Json(r))
}

async fn engine_preset_del(
    AxumState(st): AxumState<Arc<State>>,
    Path((ch, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (cfg, c) = crate::services::halctl::dispatch(&st, Some(ch)).map_err(engine_control_body)?;
    crate::services::halctl::env_preset_del(&cfg, c, &name)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

async fn engine_cfg_get(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
) -> Result<Json<Value>, ApiError> {
    crate::services::halctl::cfg_view(&st, &ch)
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineCfgSetBody {
    hosts: Vec<String>,
    user: String,
    proj: String,
}

async fn engine_cfg_set(
    AxumState(st): AxumState<Arc<State>>,
    Path(ch): Path<String>,
    Json(body): Json<EngineCfgSetBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::halctl::cfg_set(&st, Some(ch), body.hosts, body.user, body.proj)
        .await
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineUseBody {
    backend: String,
    engine: String,
}

async fn engine_use(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<EngineUseBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::halctl::use_engine(&st, body.backend, body.engine)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

#[derive(Deserialize)]
struct EngineModelSwitchBody {
    backend: String,
    model: String,
}

async fn engine_model_switch(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<EngineModelSwitchBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::halctl::hal_model_switch(&st, body.backend, body.model)
        .await
        .map(Json)
        .map_err(engine_control_body)
}

/// claude 语义开关（P0-a）：读现状 / 改一个。真值在 settings.json，写前留快照。
async fn claude_switches_get(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    let (env, _) = takeover_ctx(&st);
    crate::takeover::claude_switches::read_switches(&env)
        .map(Json)
        .map_err(takeover_err)
}

async fn claude_switches_put(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "takeover_error", "缺少 key"))?;
    let value = body.get("value").cloned().unwrap_or(Value::Null);
    let (env, ep) = takeover_ctx(&st);
    crate::takeover::claude_switches::set_switch(&env, &st.store, &ep, key, &value)
        .map(Json)
        .map_err(takeover_err)
}

/// 模型矩阵（M12-G）：行 = 暴露清单，列 = 客户端，格子 = 该端用不用它。
async fn matrix_get(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let (env, ep) = takeover_ctx(&st);
    crate::takeover::matrix::matrix(&env, &st.store, &ep)
        .map(Json)
        .map_err(takeover_err)
}

/// 改一个格子（加入 / 移出 / 设为默认），立刻落盘。
async fn matrix_cell(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let app =
        crate::takeover::ClientApp::parse(body.get("app").and_then(Value::as_str).unwrap_or(""))
            .map_err(takeover_err)?;
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", "缺 model"))?;
    let op = crate::takeover::matrix::CellOp::parse(
        body.get("op").and_then(Value::as_str).unwrap_or(""),
    )
    .map_err(takeover_err)?;
    let slot = body
        .get("slot")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let op = match op {
        crate::takeover::matrix::CellOp::Add { .. } => {
            crate::takeover::matrix::CellOp::Add { slot }
        }
        other => other,
    };
    let (env, ep) = takeover_ctx(&st);
    let report = crate::takeover::matrix::apply_cell(&env, &st.store, &ep, app, model, op)
        .map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK007 takeover.matrix_cell",
        "model assignment changed through the matrix",
        report.clone(),
    );
    Ok(Json(report))
}

/// 预设配置现状（一键还原面板）。
async fn preset_status(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let (env, _) = takeover_ctx(&st);
    crate::takeover::preset::status(&env)
        .map(Json)
        .map_err(takeover_err)
}

/// 一键还原预设配置：body 里带 `app` 只还原该代理，缺省全量还原。
async fn preset_restore(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let app = body
        .get("app")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let (env, _) = takeover_ctx(&st);
    let report = crate::takeover::preset::restore(&env, app.as_deref()).map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK008 takeover.preset_restore",
        "agent configs restored from preset directory",
        report.clone(),
    );
    Ok(Json(report))
}

/// 某端的模型现状：文件里的真值 + 我们的期望 + 可选清单。
async fn takeover_model_get(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let (env, ep) = takeover_ctx(&st);
    crate::takeover::model_view(&env, &st.store, &ep, app)
        .map(Json)
        .map_err(takeover_err)
}

/// 切模型：存期望 + 立刻落盘（走接管的快照与原子写），未接管一律拒绝。
async fn takeover_model_put(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let sel: crate::takeover::Selection = serde_json::from_value(body)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", e.to_string()))?;
    let (env, ep) = takeover_ctx(&st);
    let report =
        crate::takeover::set_model(&env, &st.store, &ep, app, sel).map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK006 takeover.model_set",
        "client default model switched through gateway",
        report.clone(),
    );
    Ok(Json(report))
}

async fn revert_takeover(
    AxumState(st): AxumState<Arc<State>>,
    Path(app): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let app = crate::takeover::ClientApp::parse(&app).map_err(takeover_err)?;
    let (env, _) = takeover_ctx(&st);
    let report = crate::takeover::revert(&env, &st.store, app).map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK002 takeover.reverted",
        "client configuration restored from takeover backup",
        report.clone(),
    );
    Ok(Json(report))
}

async fn list_takeover_backups(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    let (env, _) = takeover_ctx(&st);
    let backups = crate::takeover::list_backups(&env).map_err(takeover_err)?;
    Ok(Json(json!({ "backups": backups })))
}

async fn restore_takeover_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (env, _) = takeover_ctx(&st);
    let report = crate::takeover::restore_backup(&env, &st.store, &id).map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK003 takeover.restored",
        "takeover backup restored",
        report.clone(),
    );
    Ok(Json(report))
}

async fn delete_takeover_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (env, _) = takeover_ctx(&st);
    crate::takeover::delete_backup(&env, &id).map_err(takeover_err)?;
    takeover_log(
        &st,
        "TK004 takeover.backup_deleted",
        "takeover backup deleted",
        json!({ "backup_id": id }),
    );
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Deserialize)]
struct TakeoverSettings {
    /// Codex 的 wire_api：`chat` | `responses`；缺省 = 不改这项。
    codex_wire_api: Option<String>,
    /// 思考档位（词表见 `THINKING_LEVELS`）；空串 = 清除选择；缺省 = 不改这项。
    thinking_level: Option<String>,
}

async fn get_takeover_settings(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    let (_, ep) = takeover_ctx(&st);
    Ok(Json(json!({
        "codex_wire_api": ep.codex_wire_api,
        "thinking_level": ep.thinking_level,
    })))
}

async fn put_takeover_settings(
    AxumState(st): AxumState<Arc<State>>,
    Json(input): Json<TakeoverSettings>,
) -> Result<Json<Value>, ApiError> {
    let mut changed = json!({});
    if let Some(value) = input.codex_wire_api {
        let value = value.trim().to_ascii_lowercase();
        if value != "chat" && value != "responses" {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_input",
                "codex_wire_api 只能是 chat 或 responses",
            ));
        }
        st.store
            .set_setting(crate::takeover::CODEX_WIRE_API_SETTING, &value)
            .map_err(|e| takeover_err(e.to_string()))?;
        changed["codex_wire_api"] = json!(value);
    }
    if let Some(level) = input.thinking_level {
        let level = level.trim().to_ascii_lowercase();
        if !level.is_empty() && !crate::takeover::THINKING_LEVELS.contains(&level.as_str()) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_input",
                "thinking_level 不在档位词表里",
            ));
        }
        st.store
            .set_setting(crate::takeover::THINKING_LEVEL_SETTING, &level)
            .map_err(|e| takeover_err(e.to_string()))?;
        changed["thinking_level"] = json!(level);
    }
    if changed.as_object().is_some_and(|m| !m.is_empty()) {
        takeover_log(
            &st,
            "TK005 takeover.settings_changed",
            "takeover settings updated",
            changed,
        );
    }
    let (_, ep) = takeover_ctx(&st);
    Ok(Json(json!({
        "codex_wire_api": ep.codex_wire_api,
        "thinking_level": ep.thinking_level,
    })))
}

// ============================ 快速启停（M9-C） ============================

fn set_paused(st: &State, paused: bool) -> Json<Value> {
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
        takeover_log(st, code, message, json!({ "paused": paused }));
    }
    Json(json!({ "paused": st.is_paused() }))
}

async fn pause_gateway(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    set_paused(&st, true)
}

async fn resume_gateway(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    set_paused(&st, false)
}

// ── 设置域补口（计划《网页版远程操控》片⑥）──────────────────────────────────
// 路由策略 / 日志保留 / 配置归档。全部转调与桌面 IPC 同一底层
// （st.routing 热改层 / settings 覆盖 / config_archive 服务层），
// 日志口径与 IPC 逐字一致（RT300 / LG301）。

/// 路由策略读：`st.routing` 是运行态热改层（config.yaml 打底 + settings 覆盖）。
async fn get_routing(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let rc = st.routing.read().map_err(|e| takeover_err(e.to_string()))?;
    serde_json::to_value(&*rc)
        .map(Json)
        .map_err(|e| takeover_err(e.to_string()))
}

/// 路由策略写：整份 RoutingCfg 形状（缺字段回落默认），热更 + 持久化 + 熔断器热更。
/// 与 IPC `set_routing` 同口径：白名单校验由枚举 serde 保证，非法 policy 直接拒。
async fn put_routing(
    AxumState(st): AxumState<Arc<State>>,
    Json(routing): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let incoming: crate::config::RoutingCfg = serde_json::from_value(routing)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "invalid_routing", e.to_string()))?;
    *st.routing
        .write()
        .map_err(|e| takeover_err(e.to_string()))? = incoming.clone();
    st.store
        .set_setting(
            "routing.overlay",
            &serde_json::to_string(&incoming).map_err(|e| takeover_err(e.to_string()))?,
        )
        .map_err(|e| takeover_err(e.to_string()))?;
    // 已存在的熔断器实例热更配置（不重置状态）。
    let cfg =
        crate::gateway::circuit_breaker::CircuitBreakerConfig::from(&incoming.circuit_breaker);
    let breakers: Vec<_> = st
        .breakers
        .read()
        .map_err(|e| takeover_err(e.to_string()))?
        .values()
        .cloned()
        .collect();
    for b in breakers {
        b.update_config(cfg.clone()).await;
    }
    takeover_log(
        &st,
        "RT300 routing.changed",
        "routing configuration updated",
        json!({ "policy": incoming.policy.to_string() }),
    );
    Ok(Json(json!({ "ok": true })))
}

/// 日志保留策略读：生效值 = settings 覆盖，未覆盖回落配置文件。
async fn get_logs_retention(AxumState(st): AxumState<Arc<State>>) -> Json<Value> {
    Json(json!({
        "retention_days": crate::gateway::maintenance::log_retention_days(&st),
        "max_mb": crate::gateway::maintenance::log_max_mb(&st),
    }))
}

#[derive(Deserialize)]
struct LogsRetentionBody {
    retention_days: i64,
    max_mb: i64,
}

/// 日志保留策略写：校验 → settings 覆盖持久化（维护 tick 每轮现读，保存即下一轮生效）。
/// 校验口径与 IPC `set_logs_retention` 逐字一致。
async fn put_logs_retention(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<LogsRetentionBody>,
) -> Result<Json<Value>, ApiError> {
    if !(1..=3650).contains(&body.retention_days) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_retention",
            "保留天数需在 1~3650 之间",
        ));
    }
    if !(1..=1024).contains(&body.max_mb) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_retention",
            "体积预算需在 1~1024 MB 之间",
        ));
    }
    st.store
        .set_setting("logs.retention_days", &body.retention_days.to_string())
        .map_err(|e| takeover_err(e.to_string()))?;
    st.store
        .set_setting("logs.max_mb", &body.max_mb.to_string())
        .map_err(|e| takeover_err(e.to_string()))?;
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "LG301 logs.retention_changed",
        message: &format!(
            "log retention set to {}d / {}MB",
            body.retention_days, body.max_mb
        ),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "retention_days": body.retention_days, "max_mb": body.max_mb }),
    });
    Ok(Json(json!({ "ok": true })))
}

/// 归档概览（大小 / 条目数 / 白名单 / 来源），设置页展示用。
async fn config_archive_info(
    AxumState(st): AxumState<Arc<State>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(crate::services::config_archive::info(
        &st.config.data_dir(),
    )))
}

#[derive(Deserialize)]
struct ArchiveTargetBody {
    target: String,
}

/// 全量备份到用户指定的任意路径（zip 文件）。与 IPC `config_archive_backup_to` 同口径。
async fn config_archive_backup_to(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ArchiveTargetBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::config_archive::backup_with(
        &st.config.data_dir(),
        Some(st.store.as_ref()),
        Some(std::path::Path::new(&body.target)),
    )
    .map(Json)
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "archive_error", e))
}

/// 从用户指定的任意 zip 路径还原（不再局限于默认备份位置）。高危写，按全开口径
/// （用户拍板：靠钥匙即时吊销 + 进门留痕 + 既有备份还原兜底，不额外加二次确认）。
async fn config_archive_restore_from(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ArchiveTargetBody>,
) -> Result<Json<Value>, ApiError> {
    crate::services::config_archive::restore_with(
        &st.config.data_dir(),
        Some(st.store.as_ref()),
        Some(std::path::Path::new(&body.target)),
    )
    .map(Json)
    .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "archive_error", e))
}

// ── 网关钥匙管理（/admin/keys*）────────────────────────────────────────────
//
// 计划《网页版远程操控》§三.5(a) 点名的缺口：五条 IPC 俱在、零路由，网页版因此
// 没法自己发钥匙（鸡生蛋）。这里补的是**同一批 store CRUD 的 HTTP 出口**，
// 不新写任何存储或校验逻辑：名字口径、长度下限、上限 20、重名/重钥匙拒绝
// 全在 `Store::add_gateway_key` / `rename_gateway_key` 里，与桌面端共用。
//
// 安全立场两条写死：
// ① 明文只在创建响应出现一次，**没有** `GET /admin/keys/:id/secret` 这类重取端点
//    （要完整钥匙只能回桌面端走剪贴板通道）——「控制面不漏钥匙」不外借到网络；
// ② 启停与删除是安全事件，一律 `tracing::info!` 留痕，且**只记 id 与结果、绝不记钥匙内容**
//    （进门留痕那套只记钥匙名的口径不放宽）。

/// 钥匙存储层的「中人话」错误 → 400。重名 / 名字太长 / 长度不合规 / 超上限
/// 都是客户端能自己修正的输入问题，报 500 会让人以为是服务器坏了。
/// 全局 `From<StoreError>` 一律映射 500，这里只在本组路由内细化，不改全局语义。
fn key_store_error(e: crate::store::StoreError) -> ApiError {
    match e {
        crate::store::StoreError::Invalid(msg) => {
            ApiError::new(StatusCode::BAD_REQUEST, "invalid_key", msg)
        }
        other => ApiError::internal(other.to_string()),
    }
}

fn key_not_found(id: i64) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "key_not_found",
        format!("no gateway key with id {id}"),
    )
}

#[derive(Deserialize)]
struct GatewayKeyCreateBody {
    name: String,
    /// 空/缺省 = 服务端生成强钥匙（与桌面 IPC 同一个 `services::gateway_keys::generate`）。
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
struct GatewayKeyRenameBody {
    name: String,
}

#[derive(Deserialize)]
struct GatewayKeyEnabledBody {
    enabled: bool,
}

/// 列表：恒脱敏（头 4 尾 4），**永不含明文**；附带上限供前端提示「最多几把」。
async fn list_gateway_keys(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let rows = st.store.list_gateway_keys().map_err(key_store_error)?;
    Ok(Json(json!({
        "items": rows.iter().map(crate::services::gateway_keys::view).collect::<Vec<_>>(),
        "max": Store::MAX_GATEWAY_KEYS,
    })))
}

/// 新建：明文只在这个响应里出现一次（`secret` 字段），此后调用方手里只有脱敏值。
async fn create_gateway_key(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<GatewayKeyCreateBody>,
) -> Result<Json<Value>, ApiError> {
    let key = match body.key.filter(|k| !k.trim().is_empty()) {
        Some(k) => k.trim().to_string(),
        None => crate::services::gateway_keys::generate(),
    };
    let row = st
        .store
        .add_gateway_key(&body.name, &key)
        .map_err(key_store_error)?;
    tracing::info!(
        target: "llm_switch::routes",
        key_id = row.id,
        name = %row.name,
        "gateway key created via http"
    );
    Ok(Json(json!({
        "item": crate::services::gateway_keys::view(&row),
        "secret": row.key,
    })))
}

/// 改名：只动显示名，不动钥匙本体（钥匙内容没有改名接口，也不该有）。
async fn rename_gateway_key(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<GatewayKeyRenameBody>,
) -> Result<Json<Value>, ApiError> {
    if !st
        .store
        .rename_gateway_key(id, &body.name)
        .map_err(key_store_error)?
    {
        return Err(key_not_found(id));
    }
    tracing::info!(target: "llm_switch::routes", key_id = id, "gateway key renamed via http");
    Ok(Json(json!({ "ok": true })))
}

/// 停用 / 恢复：停用即刻拒入（鉴权每次请求都查库，没有缓存窗口）。
async fn set_gateway_key_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<GatewayKeyEnabledBody>,
) -> Result<Json<Value>, ApiError> {
    if !st
        .store
        .set_gateway_key_enabled(id, body.enabled)
        .map_err(key_store_error)?
    {
        return Err(key_not_found(id));
    }
    tracing::info!(
        target: "llm_switch::routes",
        key_id = id,
        enabled = body.enabled,
        "gateway key enabled flag changed via http"
    );
    Ok(Json(json!({ "id": id, "enabled": body.enabled })))
}

/// 吊销（删除）：删掉即拒入，且不牵连别家钥匙。
async fn delete_gateway_key(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if !st.store.delete_gateway_key(id).map_err(key_store_error)? {
        return Err(key_not_found(id));
    }
    tracing::info!(target: "llm_switch::routes", key_id = id, "gateway key deleted via http");
    Ok(Json(json!({ "ok": true })))
}

// ── 跨机机器管理（计划 2026-12-28-跨机 D3）──────────────────────────────────
//
// 与桌面 IPC（commands/machines.rs）共用同一批 Store 机器方法与 services::machines
// 连通测试，响应形状逐字对齐 IPC（AGENTS 铁律 3：一条业务规则只写一处）。
// 校验全在 Store（入库前拒畸形 host/user/lan_ip，防命令行注入面），这里只做错误细化。

/// 机器存储层的「中人话」错误 → 400（与 key_store_error 同口径：客户端可自修的输入
/// 问题不报 500）。
fn machine_store_error(e: crate::store::StoreError) -> ApiError {
    match e {
        crate::store::StoreError::Invalid(msg) => {
            ApiError::new(StatusCode::BAD_REQUEST, "invalid_machine", msg)
        }
        other => ApiError::internal(other.to_string()),
    }
}

fn machine_not_found(id: i64) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "machine_not_found",
        format!("no machine with id {id}"),
    )
}

// 入参形状与桌面 IPC 共用 services::machines::MachineInput（两出口同源，少一处漂移面）。
use crate::services::machines::MachineInput;

#[derive(Deserialize)]
struct MachineTestBody {
    /// 首连指纹确认位：true = 用户已确认 keyscan 出的指纹，允许落 known_hosts 再连。
    #[serde(default)]
    confirm: bool,
}

async fn list_machines(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    let rows = st.store.list_machines().map_err(machine_store_error)?;
    Ok(Json(json!({
        "items": rows.iter().map(crate::services::machines::view).collect::<Vec<_>>(),
    })))
}

async fn create_machine(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<MachineInput>,
) -> Result<Json<Value>, ApiError> {
    let row = st
        .store
        .add_machine(
            &body.name,
            &body.ssh_host,
            &body.ssh_user,
            &body.lan_ip,
            body.token_ref.as_deref().unwrap_or(""),
        )
        .map_err(machine_store_error)?;
    tracing::info!(
        target: "llm_switch::routes",
        machine_id = row.id,
        name = %row.name,
        "machine created via http"
    );
    Ok(Json(
        json!({ "item": crate::services::machines::view(&row) }),
    ))
}

async fn update_machine(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineInput>,
) -> Result<Json<Value>, ApiError> {
    if !st
        .store
        .update_machine(
            id,
            &body.name,
            &body.ssh_host,
            &body.ssh_user,
            &body.lan_ip,
            body.token_ref.as_deref().unwrap_or(""),
        )
        .map_err(machine_store_error)?
    {
        return Err(machine_not_found(id));
    }
    tracing::info!(target: "llm_switch::routes", machine_id = id, "machine updated via http");
    Ok(Json(json!({ "ok": true })))
}

async fn delete_machine(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if !st.store.delete_machine(id).map_err(machine_store_error)? {
        return Err(machine_not_found(id));
    }
    // 删机器 ⇒ 它的每机每端钥匙批量停用（与桌面 IPC `machines_delete` 同源——
    // 跨机速率面板片②；吊销留痕、不自动删）。
    crate::services::machines::disable_machine_keys(&st.store, id);
    tracing::info!(target: "llm_switch::routes", machine_id = id, "machine deleted via http");
    Ok(Json(json!({ "ok": true })))
}

async fn set_machine_enabled(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<EnabledBody>,
) -> Result<Json<Value>, ApiError> {
    if !st
        .store
        .set_machine_enabled(id, body.enabled)
        .map_err(machine_store_error)?
    {
        return Err(machine_not_found(id));
    }
    tracing::info!(
        target: "llm_switch::routes",
        machine_id = id,
        enabled = body.enabled,
        "machine enabled flag changed via http"
    );
    Ok(Json(json!({ "ok": true })))
}

/// SSH 连通测试（含首连指纹确认，评审 P1-11）：首连回
/// `{status:"needs_confirmation", fingerprint}`，UI 展示指纹、用户确认后带 `confirm:true` 重发。
async fn test_machine(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineTestBody>,
) -> Result<Json<Value>, ApiError> {
    let m = st
        .store
        .get_machine(id)
        .map_err(machine_store_error)?
        .ok_or_else(|| machine_not_found(id))?;
    crate::services::machines::test_connection(&st, &m, body.confirm)
        .await
        .map(Json)
        .map_err(|msg| ApiError::new(StatusCode::BAD_GATEWAY, "machine_test_failed", msg))
}

/// 立即扫描一台机器（跨机计划片③）：SSH 探测 + 读回评测 + 台账 diff，返回最新台账。
async fn scan_machine_now(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if st
        .store
        .get_machine(id)
        .map_err(machine_store_error)?
        .is_none()
    {
        return Err(machine_not_found(id));
    }
    let items = crate::services::machine_scan::scan_machine(&st, id)
        .await
        .map_err(|msg| ApiError::new(StatusCode::BAD_GATEWAY, "machine_scan_failed", msg))?;
    Ok(Json(json!({ "items": items })))
}

/// 读一台机器的代理台账（不触发 SSH）。
async fn list_machine_agents(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if st
        .store
        .get_machine(id)
        .map_err(machine_store_error)?
        .is_none()
    {
        return Err(machine_not_found(id));
    }
    let items = st
        .store
        .list_machine_agents(id)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "items": items })))
}

/// 显式「纳管」（跨机计划片③）：记下纳管意图，后续同步广播据此纳入。
async fn adopt_machine_agent(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiError> {
    if st
        .store
        .get_machine(id)
        .map_err(machine_store_error)?
        .is_none()
    {
        return Err(machine_not_found(id));
    }
    crate::services::machine_scan::adopt(&st, id, &app)
        .map_err(|msg| ApiError::new(StatusCode::BAD_REQUEST, "machine_adopt_failed", msg))?;
    Ok(Json(json!({ "ok": true })))
}

// ── 跨机扫描设置（跨机计划片⑦ / D4）：扫描间隔 + 漂移自动修复开关 ──────────
// 与桌面 IPC `machines_scan_interval_*` / `machines_auto_repair_*` 转调同一
// settings 读写（扫描任务每轮重读，改设置无需重启）。

/// 本机可用公钥清单（与桌面 IPC `machine_keys_local` 同源，转调同一
/// `services::machine_key::local_pubkey_items`，形状逐字一致——铁律 3）。
async fn list_local_pubkeys() -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "items": crate::services::machine_key::local_pubkey_items() }),
    ))
}

#[derive(Deserialize)]
struct PushKeyBody {
    path: String,
    /// 一次性密码：只在本请求内存活，不落盘、不入日志（决策 2）。
    password: String,
}

/// 推公钥（与桌面 IPC `machine_key_push` 同源）。
async fn push_machine_key(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<PushKeyBody>,
) -> Result<Json<Value>, ApiError> {
    let out = crate::services::machine_key::push_key(
        &st,
        id,
        std::path::Path::new(&body.path),
        body.password,
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({ "outcome": out })))
}

/// 公钥记账（与桌面 IPC `machine_key_ledger` 同源）。
async fn list_machine_keys(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let items = crate::services::machine_key::ledger(&st, id).map_err(ApiError::internal)?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
struct RevokeKeyBody {
    path: String,
}

/// 撤销公钥（与桌面 IPC `machine_key_revoke` 同源）。
async fn revoke_machine_key(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<RevokeKeyBody>,
) -> Result<Json<Value>, ApiError> {
    let ok = crate::services::machine_key::revoke_key(&st, id, &body.path)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "revoked": ok })))
}

/// 局域网候选机发现（计划 2026-12-29-跨机 片①）：与桌面 IPC `machines_discover`
/// 转调同一 `services::machine_discover::discover`，形状字段逐字一致（铁律 3）。
async fn discover_machines(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    crate::services::machine_discover::discover(&st)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

async fn get_scan_interval(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "secs": crate::services::machine_scan::scan_interval_secs(&st) }),
    ))
}

#[derive(Deserialize)]
struct ScanIntervalBody {
    secs: u64,
}

async fn put_scan_interval(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<ScanIntervalBody>,
) -> Result<Json<Value>, ApiError> {
    const MAX: u64 = 86_400;
    if body.secs > MAX {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "scan_interval_too_large",
            format!("扫描间隔超上限（{MAX}s）"),
        ));
    }
    st.store
        .set_setting(
            crate::services::machine_scan::SCAN_INTERVAL_SETTING,
            &body.secs.to_string(),
        )
        .map_err(machine_store_error)?;
    Ok(Json(json!({ "secs": body.secs })))
}

async fn get_auto_repair(AxumState(st): AxumState<Arc<State>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "on": crate::services::machine_scan::auto_repair_enabled(&st) }),
    ))
}

#[derive(Deserialize)]
struct AutoRepairBody {
    on: bool,
}

async fn put_auto_repair(
    AxumState(st): AxumState<Arc<State>>,
    Json(body): Json<AutoRepairBody>,
) -> Result<Json<Value>, ApiError> {
    st.store
        .set_setting(
            crate::services::machine_scan::AUTO_REPAIR_SETTING,
            if body.on { "true" } else { "false" },
        )
        .map_err(machine_store_error)?;
    Ok(Json(json!({ "on": body.on })))
}

// ── 跨机远端接管写路径（跨机计划片④ / D1；一键接管片① 八端泛化）──────────────
// 六动作与桌面 IPC `machine_takeover_*` 转调同一批 `services::machine_takeover`
// 函数（AGENTS 铁律 3）。机器不存在 404；非法端名 400 machine_takeover_bad_app；
// SSH 不通 / 远端写失败 502 machine_takeover_failed（中人话，不是 500）。

/// 远端机器存在性预检（六动作共用）：不存在直接 404，不让服务层再查一遍。
async fn machine_takeover_guard(st: &State, id: i64) -> Result<(), ApiError> {
    if st
        .store
        .get_machine(id)
        .map_err(machine_store_error)?
        .is_none()
    {
        return Err(machine_not_found(id));
    }
    Ok(())
}

fn machine_takeover_err(msg: String) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "machine_takeover_failed", msg)
}

/// `:app` 段解析：非法端名 400（解析在 SSH 之前，不跑远端就拒）。
fn parse_takeover_app(raw: &str) -> Result<crate::takeover::ClientApp, ApiError> {
    crate::takeover::ClientApp::parse(raw)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "machine_takeover_bad_app", e))
}

#[derive(Deserialize)]
struct MachineSelectionBody {
    selection: crate::takeover::Selection,
}

async fn machine_takeover_apply(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    let app = parse_takeover_app(&app)?;
    crate::services::machine_takeover::machine_apply(&st, id, app)
        .await
        .map(Json)
        .map_err(machine_takeover_err)
}

async fn machine_takeover_set_model(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
    Json(body): Json<MachineSelectionBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    let app = parse_takeover_app(&app)?;
    crate::services::machine_takeover::machine_set_model(&st, id, app, body.selection)
        .await
        .map(Json)
        .map_err(machine_takeover_err)
}

async fn machine_takeover_resync(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    parse_takeover_app(&app)?; // 跨端动作，`:app` 仅为 URL 形状统一；非法端名同拒（口径一致）。
    let reports = crate::services::machine_takeover::machine_resync(&st, id)
        .await
        .map_err(machine_takeover_err)?;
    Ok(Json(json!({ "reports": reports })))
}

async fn machine_takeover_revert(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    let app = parse_takeover_app(&app)?;
    crate::services::machine_takeover::machine_revert(&st, id, app)
        .await
        .map(Json)
        .map_err(machine_takeover_err)
}

async fn machine_takeover_backups(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    parse_takeover_app(&app)?; // 跨端动作，同上。
    let backups = crate::services::machine_takeover::machine_list_backups(&st, id)
        .await
        .map_err(machine_takeover_err)?;
    Ok(Json(json!({ "backups": backups })))
}

async fn machine_takeover_restore_backup(
    AxumState(st): AxumState<Arc<State>>,
    Path((id, app, backup_id)): Path<(i64, String, String)>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    parse_takeover_app(&app)?; // 跨端动作，同上。
    crate::services::machine_takeover::machine_restore_backup(&st, id, backup_id)
        .await
        .map(Json)
        .map_err(machine_takeover_err)
}

// —— 跨机技能部署（跨机计划片⑥ / D6）handler ——

#[derive(Deserialize)]
struct MachineSkillBody {
    dir: String,
    app: String,
}

fn machine_skill_err(msg: String) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "machine_skill_failed", msg)
}

async fn machine_skill_deploy(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineSkillBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    crate::services::machine_skill::deploy(&st, id, &body.dir, &body.app)
        .await
        .map(Json)
        .map_err(machine_skill_err)
}

async fn machine_skill_adopt(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineSkillBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    crate::services::machine_skill::adopt_existing(&st, id, &body.dir, &body.app)
        .await
        .map(Json)
        .map_err(machine_skill_err)
}

async fn machine_skill_ledger(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    let rows = crate::services::machine_skill::ledger(&st, id).map_err(machine_skill_err)?;
    Ok(Json(json!({ "ledger": rows })))
}

async fn machine_skill_uninstall(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineSkillBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    crate::services::machine_skill::uninstall_remote(&st, id, &body.dir, &body.app)
        .await
        .map(Json)
        .map_err(machine_skill_err)
}

#[derive(Deserialize)]
struct MachineExtInstallBody {
    apps: Vec<String>,
}

#[derive(Deserialize)]
struct MachineExtAdoptBody {
    app: String,
}

fn machine_ext_err(msg: String) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "machine_ext_failed", msg)
}

async fn machine_ext_install(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineExtInstallBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    if body.apps.is_empty() {
        return Err(machine_ext_err("请指定至少一个端".to_string()));
    }
    let apps: Vec<crate::takeover::ClientApp> = body
        .apps
        .iter()
        .map(|a| crate::takeover::ClientApp::parse(a))
        .collect::<Result<Vec<_>, _>>()
        .map_err(machine_ext_err)?;
    crate::services::machine_ext::install(&st, id, apps)
        .await
        .map(Json)
        .map_err(machine_ext_err)
}

async fn machine_ext_adopt(
    AxumState(st): AxumState<Arc<State>>,
    Path(id): Path<i64>,
    Json(body): Json<MachineExtAdoptBody>,
) -> Result<Json<Value>, ApiError> {
    machine_takeover_guard(&st, id).await?;
    crate::services::machine_ext::adopt_existing(&st, id, &body.app)
        .await
        .map(Json)
        .map_err(machine_ext_err)
}
