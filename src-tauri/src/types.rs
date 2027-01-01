//! Shared domain types: protocols, backend records, usage and log rows.

use serde::{Deserialize, Serialize};

/// Wire protocol spoken by a client (entry) or an upstream backend (exit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// Anthropic Messages API (`POST /v1/messages`)
    Anthropic,
    /// OpenAI Chat Completions (`POST /v1/chat/completions`) — the common case,
    /// so it is also the default for a backend.
    #[default]
    OpenaiChat,
    /// OpenAI Responses API (`POST /v1/responses`)
    OpenaiResponses,
    /// Gemini native `generateContent` / `streamGenerateContent`
    Gemini,
    /// 云 ComfyUI worker（视频：`POST /prompt` → `/history/{job}` 轮询）。
    /// 无聊天适配（adapter_for 返回 None），只被视频任务代理消费（切片 B）。
    ComfyUI,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Anthropic => "anthropic",
            Protocol::OpenaiChat => "openai_chat",
            Protocol::OpenaiResponses => "openai_responses",
            Protocol::Gemini => "gemini",
            Protocol::ComfyUI => "comfyui",
        }
    }

    pub fn parse(s: &str) -> Option<Protocol> {
        match s {
            "anthropic" | "claude" => Some(Protocol::Anthropic),
            "openai_chat" | "openai" | "chat" => Some(Protocol::OpenaiChat),
            "openai_responses" | "responses" => Some(Protocol::OpenaiResponses),
            "gemini" | "google" => Some(Protocol::Gemini),
            "comfyui" | "comfy" => Some(Protocol::ComfyUI),
            _ => None,
        }
    }
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl BackendRow {
    /// 该暴露名是否对外可见（无 flag 记录 = 可见）。
    pub fn is_exposed(&self, public_name: &str) -> bool {
        match self
            .model_flags
            .iter()
            .find(|f| f.public_name == public_name)
        {
            Some(flag) => flag.exposed,
            None => true,
        }
    }

    /// 把客户端请求的模型名解析成上游模型名；不可见（未暴露或根本不存在）返回 None。
    ///
    /// 三条通路：①暴露名直接命中；②`aliases` 里的公开别名命中（等价于①，历史形态）；
    /// ③改名后的上游原名，仅当该模型打开了 `accept_upstream` 过渡开关。
    /// 非互斥引擎「隐藏 = 404」；互斥引擎（halogen/gufo）同样**没有兜底**——
    /// 一次只加载一个档的引擎，把旧档名兜到现档会让代理显示一个根本没在工作的模型。
    /// 「有开关行却不在 `models` 列」= 刷新摘下的游离配置（摘挂不销毁）：②③一律
    /// 不认，硬打仍是干净 404——游离只暂存配置，不服务流量；挂回列后走①照常。
    /// 老数据不变量是「行⊆列」（sync/upsert/rename 都同步两处），此判断轮不到
    /// 既有名字，只拦游离态。
    pub fn resolve_upstream(&self, requested: &str) -> Option<String> {
        if self.models.iter().any(|m| m == requested) {
            if !self.is_exposed(requested) {
                return None; // 关闭位/非当前档：干净 404，不冒充现档
            }
            let aliased = self
                .aliases
                .get(requested)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            return Some(aliased.unwrap_or_else(|| requested.to_string()));
        }
        let has_row = self.model_flags.iter().any(|f| f.public_name == requested);
        // ② 纯别名（历史形态：别名键没写进 models 列表，也没有开关行）。
        if !has_row {
            if let Some(upstream) = self
                .aliases
                .get(requested)
                .and_then(serde_json::Value::as_str)
            {
                return Some(upstream.to_string());
            }
        }
        // ③ 改名后的上游原名：仅当该模型开着过渡开关 `accept_upstream`，且还在列里。
        if self.model_flags.iter().any(|f| {
            f.exposed
                && f.accept_upstream
                && f.upstream_name == requested
                && f.public_name != requested
                && self.models.iter().any(|m| m.as_str() == f.public_name)
        }) {
            return Some(requested.to_string());
        }
        // 游离开关行（只暂存配置）一律不服务流量；互斥引擎尤其不能把旧档名
        // 兜到现档——代理会显示一个引擎根本没在工作的模型名。
        None
    }

    /// 对外可见的模型名清单（`/v1/models` 用）。
    pub fn exposed_models(&self) -> Vec<String> {
        self.models
            .iter()
            .filter(|m| self.is_exposed(m))
            .cloned()
            .collect()
    }
}

/// Health state of a backend as tracked by the prober (M3 wires the transitions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Unknown,
    Healthy,
    Degraded,
    Down,
}

impl HealthState {
    pub fn as_str(self) -> &'static str {
        match self {
            HealthState::Unknown => "unknown",
            HealthState::Healthy => "healthy",
            HealthState::Degraded => "degraded",
            HealthState::Down => "down",
        }
    }
}

/// 单个「后端 × 暴露名」的对外开关（`backend_models` 表的投影，M12-A）。
///
/// 为什么开关挂在「后端 × 模型」而不是全局模型名：同一个上游模型可能由两台后端
/// 各自提供，用户想关的往往只是其中一台的那份。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelFlag {
    /// 对外暴露的名字（缺省等于上游名）。
    pub public_name: String,
    /// 真正发给上游的名字。
    pub upstream_name: String,
    /// 关掉 = 对客户端彻底隐身：`/v1/models` 不列、路由不选、硬打 404。
    pub exposed: bool,
    /// 改名后是否**同时**接受上游原名（客户端配置一时改不过来的过渡期用）。
    #[serde(default)]
    pub accept_upstream: bool,
    /// 工种人工声明列（11a 遗留）：**用户 2026-11-23 拍板取消人工覆盖后不再参与判定**，
    /// 请求期一律走 `gateway::model_kind::request_kind` 的名字启发式；列保留只作历史数据。
    /// 媒体工种永不进聊天择路与分配格子的口径不变。
    #[serde(default)]
    pub kind: Option<String>,
}

/// 扫描得到的单个模型：上游顺带给出的 ctx/output/reasoning/vlm 真值
/// （None = 没给，不猜）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScannedModel {
    pub id: String,
    pub ctx: Option<i64>,
    pub output: Option<i64>,
    /// 是否思考模型（上游明说才有值；没给 = None）。
    #[serde(default)]
    pub reasoning: Option<bool>,
    /// 是否有视觉输入（VLM；上游明说才有值；没给 = None）。
    #[serde(default)]
    pub vlm: Option<bool>,
}

/// 模型元数据一个字段的来源（分级：人工声明 > 后端设定（参数/探测）> 未知不写）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaSource {
    /// `model_meta` 里的人工非 0 声明（超后端上限时已被钳到边界）。
    Manual,
    /// 自动：后端层参数 → 扫描探测值（跨后端取最小）。
    Backend,
    /// 两边都没有：未知，消费端不写这个字段。
    #[default]
    Unknown,
}

/// 一个模型的元数据解析结果（`/v1/models`、UI、接管写入共用一份口径）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct EffectiveMeta {
    /// 有效上下文（人工值已按后端允许范围钳过；None = 未知不写）。
    pub ctx: Option<i64>,
    pub output: Option<i64>,
    pub ctx_source: MetaSource,
    pub output_source: MetaSource,
    /// 是否思考模型（None = 未知不写）。
    pub reasoning: Option<bool>,
    pub reasoning_source: MetaSource,
    /// 是否有视觉输入（VLM；None = 未知不写，网关按 Unknown 放行）。
    pub vlm: Option<bool>,
    pub vlm_source: MetaSource,
    /// 人工声明的原始值（0 = 自动）。
    pub manual_ctx: i64,
    pub manual_output: i64,
    /// 人工三态声明：0 = 自动（跟随探测），1 = 强制开，2 = 强制关。
    pub manual_reasoning: i64,
    pub manual_vlm: i64,
    /// 后端允许范围上限（None = 后端侧无从得知，不拦）。
    pub cap_ctx: Option<i64>,
    pub cap_output: Option<i64>,
}

/// One row of the `backends` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendRow {
    pub id: i64,
    pub name: String,
    pub base_url: String,
    /// 备用地址（可空）：主地址连接级连不上时，转发与探活自动改走它
    /// （雷电直连断、局域网兕底）。只影响网关转发与探活；直连接管与媒体端点仍只用主地址。
    #[serde(default)]
    pub backup_base_url: Option<String>,
    pub protocol: String,
    #[serde(default)]
    pub api_key: Option<String>,
    pub weight: i64,
    pub enabled: bool,
    /// 直连模式（计划 2026-11-18-backend-direct-mode）：true = 已接管的代理直连本后端
    /// 真实地址，流量不经网关。与 enabled=false（停用）正交，三态 = 停用/网关/直连。
    #[serde(default)]
    pub direct: bool,
    /// 直连 Key 环境变量名（派生规则唯一入路 `takeover::Endpoint::direct_key_var`，
    /// 前端确认框/toast 只回显，不再各自拼字符串）。
    #[serde(default)]
    pub key_var: String,
    pub engine: Option<String>,
    /// 互斥配对引擎名（可空 = 无配对）。当前生效引擎就是 `engine` 本身，
    /// 切换 = 两列互换（见 `commands::halctl::halctl_use_engine`）。只存 DB 不进 yaml。
    #[serde(default)]
    pub alt_engine: Option<String>,
    /// 互斥属性（计划 2026-12-28-跨机代理接管与同步 D2）：
    /// -1 = 按引擎默认（halogen/gufo 恒互斥，其余非互斥）；0 = 强制非互斥；1 = 强制互斥。
    /// 判据唯一入路 `engine::exclusive_of`，不许散落判断。只存 DB 不进 yaml。
    #[serde(default)]
    pub exclusive: i64,
    pub webui_url: Option<String>,
    /// Console login (both optional): user+pass -> Basic, pass only -> Bearer.
    pub webui_user: Option<String>,
    pub webui_password: Option<String>,
    /// 本机启停脚本路径（可空 = 该后端不提供启停；执行见 `services::script`）。
    /// 与上面的控制台入口三元组同属控制台页「入口设置」卡。
    pub start_script: Option<String>,
    pub stop_script: Option<String>,
    pub health_path: Option<String>,
    /// JSON array of model names served by this backend.
    pub models: Vec<String>,
    /// JSON object mapping public alias -> upstream model name.
    pub aliases: serde_json::Value,
    /// 每个暴露名的开关；**没有记录 = 暴露且未改名**（老数据零迁移负担）。
    #[serde(default)]
    pub model_flags: Vec<ModelFlag>,
    /// Engine capability descriptor (see DEVELOPMENT-PLAN §5.1).
    pub capabilities: serde_json::Value,
    /// Per-backend parameter defaults (see DEVELOPMENT-PLAN §5.3).
    pub params: serde_json::Value,
    pub health_state: String,
    pub consecutive_failures: i64,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
}
/// 上游路由后缀字符（片②）。
///
/// 选 `‽` 是因为现网模型名可能含 `/`、`@`、`?` 等字符（见 `ipc.ts:46`），
/// 照抄 mlx-serve 的 `@` 会撞车。`‽` 在现网模型名中不会出现。
/// 路由解析时先按最长匹配剥离后缀，避免误伤。
pub const UPSTREAM_SUFFIX_CHAR: char = '‽';

/// 解析带后缀的模型名，拆出实际模型名与上游后端名。
///
/// 返回 `(实际模型名, Option<上游后端名>)`。
/// 若模型名不含后缀字符，返回 `(原名, None)`。
/// 若后缀为空或模型名为空，视为无后缀（容错）。
pub fn parse_upstream_suffix(model: &str) -> (String, Option<String>) {
    if let Some(pos) = model.rfind(UPSTREAM_SUFFIX_CHAR) {
        let actual = &model[..pos];
        let upstream = &model[pos + UPSTREAM_SUFFIX_CHAR.len_utf8()..];
        if !actual.is_empty() && !upstream.is_empty() {
            return (actual.to_string(), Some(upstream.to_string()));
        }
    }
    (model.to_string(), None)
}

/// 一份可用的 `BackendRow`，给单测构造既存行用（测试想覆盖哪列就覆哪列）。
#[cfg(test)]
pub fn backend_row_for_test(name: &str) -> BackendRow {
    BackendRow {
        id: 1,
        name: name.to_string(),
        base_url: "http://x".into(),
        backup_base_url: None,
        protocol: "openai_chat".into(),
        api_key: None,
        weight: 1,
        enabled: true,
        direct: false,
        key_var: String::new(),
        engine: None,
        alt_engine: None,
        exclusive: -1,
        webui_url: None,
        webui_user: None,
        webui_password: None,
        start_script: None,
        stop_script: None,
        health_path: None,
        models: vec![],
        aliases: serde_json::json!({}),
        model_flags: Vec::new(),
        capabilities: serde_json::Value::Null,
        params: serde_json::Value::Null,
        health_state: "unknown".into(),
        consecutive_failures: 0,
        last_checked_at: None,
        last_error: None,
    }
}

/// Input for creating/updating a backend (used by config seeding and IPC).
#[derive(Debug, Clone, Default)]
pub struct BackendUpsert {
    pub name: String,
    pub base_url: String,
    pub backup_base_url: Option<String>,
    pub protocol: Protocol,
    pub api_key: Option<String>,
    pub weight: i64,
    pub enabled: bool,
    pub engine: Option<String>,
    pub webui_url: Option<String>,
    pub webui_user: Option<String>,
    pub webui_password: Option<String>,
    pub health_path: Option<String>,
    pub models: Vec<String>,
    pub aliases: serde_json::Value,
    pub capabilities: serde_json::Value,
    pub params: serde_json::Value,
}

/// Token/latency accounting for a single proxied request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageRecord {
    pub request_id: String,
    pub ts: i64,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub entry_protocol: Option<String>,
    pub client: Option<String>,
    pub status: i64,
    pub ok: bool,
    pub stream: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    pub decode_tps: Option<f64>,
    /// Tokens came from an estimate rather than upstream usage.
    pub estimated: bool,
    /// `hit` | `miss` | `bypass:<reason>` | `affinity:<backend>`
    pub cache_status: Option<String>,
    pub retry_trace: Option<String>,
    pub error: Option<String>,
    /// 媒体计量（11c）：生成图像张数；None = 取不到（UI 显示 —，不造假数字）。
    pub media_images: Option<i64>,
    /// 媒体计量（11c）：音频秒数（转写 duration 等）；None = 取不到（—）。
    pub media_seconds: Option<f64>,
}

/// Aggregated numbers over a time window (UTC day granularity handled in SQL).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageSummary {
    pub requests: i64,
    pub ok_requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_decode_tps: Option<f64>,
}

/// 媒体计量聚合行（11d 用量页「媒体计量」卡）：张数/秒数 NULL = 取不到（显示 —）。
#[derive(Debug, Clone, Serialize)]
pub struct MediaUsageRow {
    pub model: Option<String>,
    pub backend: Option<String>,
    pub requests: i64,
    pub images: Option<i64>,
    pub seconds: Option<f64>,
}

/// Filter for querying the structured log table.
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub level: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub request_id: Option<String>,
    /// 准入日志（AU200）里记的钥匙名精确匹配（extra 的 `$.key`）；None = 不过滤。
    pub auth_key: Option<String>,
    /// 跨机事件（MC1xx–MC4xx）按机器筛（extra 的 `$.machine_id` 精确匹配）；
    /// None = 不过滤。**按 id 不按名字**——机器可以改名，id 不会变；名字筛会漏掉改名前的行。
    pub machine_id: Option<i64>,
    /// Substring match against message + code.
    pub text: Option<String>,
    pub only_errors: bool,
    pub limit: i64,
    pub offset: i64,
}

/// 用量明细过滤（M4-D）。
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct UsageRecordQuery {
    pub backend: Option<String>,
    pub model: Option<String>,
    pub entry_protocol: Option<String>,
    pub request_id: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    #[serde(default)]
    pub only_errors: bool,
    pub limit: i64,
    pub offset: i64,
}

/// 日粒度用量聚合（M4-B，usage_daily 跨 backend/model 汇总行）。
#[derive(Debug, Clone, Serialize)]
pub struct DailyRollup {
    pub day: String,
    pub requests: i64,
    pub errors: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub avg_ttft_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogRow {
    pub id: i64,
    pub ts: i64,
    pub level: String,
    pub code: Option<String>,
    pub message: String,
    pub request_id: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub extra: serde_json::Value,
}

/// 网关客户端钥匙一行（内部视图：含明文，只供进门校验与创建那一刻的一次性展示）。
/// IPC 列表接口一律先脱敏再回前端（见 `commands::gateway_keys`），明文不出后端。
#[derive(Debug, Clone, Serialize)]
pub struct GatewayKeyRow {
    pub id: i64,
    pub name: String,
    pub key: String,
    pub enabled: bool,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// 跨机机器一行（计划 2026-12-28-跨机代理接管与同步 D3）：用户登记的远端机器。
/// `token_ref` 存引用不存明文：`'global'` = 统一全局令牌，其余值按 gateway_keys.name
/// 认领（钥匙被删/停用 → 端点构造回退全局令牌并告警，见 services::machines）。
#[derive(Debug, Clone, Serialize)]
pub struct MachineRow {
    pub id: i64,
    pub name: String,
    pub ssh_host: String,
    pub ssh_user: String,
    pub lan_ip: String,
    pub token_ref: String,
    pub enabled: bool,
    pub last_scan_at: Option<i64>,
    pub created_at: i64,
}

/// 机器代理台账一行（计划 2026-12-28-跨机代理接管与同步 D4）：扫描器每轮对
/// (machine, app) 落一行现状。`config_present` / `bin_present` 分两列如实记
/// （评审 P2-2：配置目录在 ≠ 代理已装）；`endpoint_found` 是读回配置里看到的
/// 网关根，只作参考不作认领门槛（评审 P1-6）；`managed` = 本地 evaluate 判定
/// 我方键全部到位；`adopted` = 用户显式纳管标记（跨轮保留，evaluate 不得冲掉）；
/// `config_hash` = 读回配置的 sha256（漂移判定与片④ 写回前重读比对共用）。
#[derive(Debug, Clone, Serialize)]
pub struct MachineAgentRow {
    pub machine_id: i64,
    pub app: String,
    pub config_present: bool,
    pub bin_present: bool,
    pub endpoint_found: Option<String>,
    pub takeover_state: Option<String>,
    pub managed: bool,
    pub adopted: bool,
    pub config_hash: Option<String>,
    pub last_seen_at: i64,
    pub first_seen_at: i64,
}

/// 公钥推送记账一行（计划 2026-12-29-跨机发现与免密引导 功能 3 / V21 `machine_keys`）。
///
/// 推免密是**持久授权**：公钥进了目标机 `authorized_keys`，持对应私钥者即可登入。
/// 记账的作用是让这份授权可收回——撤销时照 `key_path` 知道该摘远端哪一行。
/// 只存公钥指纹与来源路径，**不存私钥、不存密码**（密码仅内存、用完即弃）。
#[derive(Debug, Clone, Serialize)]
pub struct MachineKeyRow {
    pub machine_id: i64,
    /// 本机公钥来源路径（如 `~/.ssh/id_ed25519.pub`），供界面显示与重推。
    pub key_path: String,
    /// 公钥内容（单行）。撤销要按整行从远端 `authorized_keys` 摘除，
    /// 只有路径是匹配不上的——故内容与路径都记。
    pub pubkey: String,
    /// 公钥指纹（`ssh-keygen -lf` 口径），供界面显示与审计对账。
    pub fingerprint: String,
    pub pushed_at: i64,
}

/// 跨机技能部署记账一行（计划 2026-12-28-跨机 D6 / V20 `machine_skills`）。
/// 判据是「记账哈希 vs 远端现哈希」：相等 = 我方未漂移；不等 = 我方已变（可重同步）；
/// 无记账 = Foreign（拒动，除非用户「纳管现有目录」把远端现哈希写入记账）。
#[derive(Debug, Clone, Serialize)]
pub struct MachineSkillRow {
    pub machine_id: i64,
    pub skill_dir: String,
    pub app: String,
    /// 部署时 SSOT 源目录的哈希。
    pub ssot_hash: String,
    /// 部署后远端目录的哈希（纳管动作写入远端现哈希）。
    pub deployed_hash: String,
    /// 恒 "copy"（D6：远端强制 Copy，不试软链）。
    pub method: String,
    pub deployed_at: i64,
}

/// 跨机速率面板部署记账一行（跨机速率面板片③ / V23 `machine_exts`）：
/// (机器, 端) → 我方部署文件在远端的现哈希。判据与 machine_skills 同款：
/// 无记账 + 远端有我方文件 = Foreign（拒动，配「纳管现有目录」动作）；
/// 有记账 = 可重同步覆盖。deployed_hash 只覆盖我方部署的 File 项
/// （settings.json / jsonc 登记是补丁项，不入哈希——补丁可重放，文件才是归属判据）。
#[derive(Debug, Clone, Serialize)]
pub struct MachineExtRow {
    pub machine_id: i64,
    pub app: String,
    /// 部署后远端现哈希（读回复算，与 machine_skills 同口径）。
    pub deployed_hash: String,
    pub installed_at: i64,
}

/// Unix time in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// One row of the layered parameter override table (M2 参数中心).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParamOverride {
    pub id: i64,
    /// `global` | `backend` | `model`
    pub scope: String,
    /// `''` for global, backend name for backend, `backend:model` for model.
    pub ref_id: String,
    pub key: String,
    pub value: serde_json::Value,
    /// `fill` | `override` | `clamp`
    pub policy: String,
}

/// One row of the `skills` table (M6：SSOT 目录名即主键）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRecord {
    pub dir: String,
    pub name: String,
    pub description: Option<String>,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    pub latest: Option<String>,
    pub size: i64,
    /// 1 = 经本工具安装；0 = 扫描到的本地/外部摆放目录。
    pub managed: bool,
    pub updated_at: i64,
}

/// One row of the `skill_apps` 启用开关表。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillAppRow {
    pub skill_dir: String,
    pub app_id: String,
    pub enabled: bool,
    /// 实际采用的分发方式："symlink" | "copy"。
    pub sync_mode: String,
}

/// One row of the `skill_repos` 仓库清单表（M6-B）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRepoRow {
    pub id: i64,
    pub owner: String,
    pub name: String,
    pub branch: String,
    pub enabled: bool,
}

#[cfg(test)]
mod suffix_routing_tests {
    use super::*;

    #[test]
    fn parse_suffix_extracts_backend_name() {
        let (model, backend) = parse_upstream_suffix("qwen‽machine79");
        assert_eq!(model, "qwen");
        assert_eq!(backend, Some("machine79".to_string()));
    }

    #[test]
    fn parse_suffix_no_suffix_returns_original() {
        let (model, backend) = parse_upstream_suffix("qwen");
        assert_eq!(model, "qwen");
        assert_eq!(backend, None);
    }

    #[test]
    fn parse_suffix_empty_backend_returns_original() {
        let (model, backend) = parse_upstream_suffix("qwen‽");
        assert_eq!(model, "qwen‽");
        assert_eq!(backend, None);
    }

    #[test]
    fn parse_suffix_empty_model_returns_original() {
        let (model, backend) = parse_upstream_suffix("‽machine79");
        assert_eq!(model, "‽machine79");
        assert_eq!(backend, None);
    }

    #[test]
    fn parse_suffix_multiple_suffixes_uses_last() {
        let (model, backend) = parse_upstream_suffix("qwen‽machine79‽machine168");
        assert_eq!(model, "qwen‽machine79");
        assert_eq!(backend, Some("machine168".to_string()));
    }

    #[test]
    fn parse_suffix_preserves_special_chars_in_model() {
        let (model, backend) = parse_upstream_suffix("local/qwen4-abliterated‽machine79");
        assert_eq!(model, "local/qwen4-abliterated");
        assert_eq!(backend, Some("machine79".to_string()));
    }
}
