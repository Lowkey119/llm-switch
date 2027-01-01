//! Inference engine presets.
//!
//! A backend's `engine` decides three things the rest of the app relies on:
//! - which parameter knobs exist (capability descriptor, DEVELOPMENT-PLAN §5.1)
//! - where its own dashboard lives (Console page, M7)
//! - where its KV-cache telemetry lives (cache-aware routing, §5.5.7)
//!
//! Everything is overridable per backend in the config file / UI.

use crate::types::Protocol;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Vllm,
    Sglang,
    LlamaCpp,
    Ollama,
    /// oMLX — MLX server with tiered (memory + SSD) KV cache. First-class per D8.
    Omlx,
    /// halogen — ROCm 推理引擎（102 那台机器）。控制台原生接管（SSH 控制面），
    /// 不走 iframe：状态/指标/日志/启停/版本切换由 `services::halctl` 直连。
    Halogen,
    /// gufo — ROCm 10.1 容器化引擎（与 halogen 同机同端口互斥）。控制台同 halogen
    /// 形态原生接管：SSH 控制面走 guctl 机位（/mnt/data/gufo 的 gufo.sh/gu-ver.sh）。
    /// gufo — ROCm 10.1 容器化引擎（与 halogen 同机同端口互斥）。控制台同 halogen
    /// 形态原生接管：SSH 控制面走 guctl 机位（/mnt/data/gufo 的 gufo.sh/gu-ver.sh）。
    Gufo,
    /// Unsloth Studio（llama-server 内核）——自带 Studio API，含**模型级采样默认值**
    /// 端点（`/api/settings/model-sampling-defaults`），参数中心的下发走它
    /// （`services::param_push`）。
    Unsloth,
    LmStudio,
    /// mlx-serve（mlx_serve:* 指标族）——独立引擎，别和 omlx 混。
    /// 原生速率通道见 `services::engine_rates`（/metrics 计数器差分）。
    Mlx,
    Custom,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Vllm => "vllm",
            Engine::Sglang => "sglang",
            Engine::LlamaCpp => "llama.cpp",
            Engine::Ollama => "ollama",
            Engine::Omlx => "omlx",
            Engine::Halogen => "halogen",
            Engine::Gufo => "gufo",
            Engine::Unsloth => "unsloth",
            Engine::LmStudio => "lmstudio",
            Engine::Mlx => "mlx",
            Engine::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Engine> {
        match s.to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
            "vllm" => Some(Engine::Vllm),
            "sglang" => Some(Engine::Sglang),
            "llamacpp" | "llamacppserver" => Some(Engine::LlamaCpp),
            "ollama" => Some(Engine::Ollama),
            "omlx" => Some(Engine::Omlx),
            "halogen" => Some(Engine::Halogen),
            "gufo" => Some(Engine::Gufo),
            "unsloth" | "unslothstudio" => Some(Engine::Unsloth),
            "lmstudio" => Some(Engine::LmStudio),
            "mlx" => Some(Engine::Mlx),
            "custom" | "" => Some(Engine::Custom),
            _ => None,
        }
    }

    /// 本地自托管推理引擎（D25 费用分档）：本地不计费；`custom` = 在线 API（才计费）。
    pub fn is_local(self) -> bool {
        !matches!(self, Engine::Custom)
    }

    /// Default upstream protocol for this engine (still user-overridable).
    pub fn default_protocol(self) -> Protocol {
        match self {
            Engine::Vllm | Engine::Sglang | Engine::LlamaCpp | Engine::Ollama | Engine::Omlx => {
                Protocol::OpenaiChat
            }
            Engine::LmStudio
            | Engine::Custom
            | Engine::Mlx
            | Engine::Halogen
            | Engine::Gufo
            | Engine::Unsloth => Protocol::OpenaiChat,
        }
    }

    /// Path of the engine's own web UI, appended to `base_url` when not set.
    pub fn default_webui_path(self) -> Option<&'static str> {
        match self {
            Engine::Vllm => Some("/docs"),
            Engine::Sglang => Some("/server_info"),
            Engine::LlamaCpp => Some("/"),
            Engine::Ollama => Some("/"),
            Engine::Omlx => Some("/"),
            // Unsloth Studio 的 WebUI 就在 API 同端口根路径（8888）。
            Engine::Unsloth => Some("/"),
            Engine::LmStudio => Some("/"),
            // halogen 控制台原生接管（SSH 控制面），不走 iframe，故无默认入口路径。
            Engine::Halogen | Engine::Gufo | Engine::Custom | Engine::Mlx => None,
        }
    }

    /// Metrics endpoint used by the cache-aware router (§5.5.7).
    pub fn telemetry_path(self) -> Option<&'static str> {
        match self {
            Engine::Vllm | Engine::Sglang | Engine::LlamaCpp => Some("/metrics"),
            Engine::Ollama => Some("/api/ps"),
            Engine::Omlx => Some("/api/admin/cache/stats"),
            // halogen 的 /metrics 是 llamacpp 格式，但控制台面板自己经 SSH 读取展示；
            // 这里保持 None，与原先 engine=custom 的路由行为一致，不擅自开启 cache-aware 遥测。
            Engine::LmStudio | Engine::Custom | Engine::Halogen | Engine::Gufo | Engine::Mlx => {
                None
            }
            // Unsloth Studio 没有 vLLM 那套 /metrics，cache-aware 遥测不擅自接管
            // （与 halogen 同口径）；它的推理状态走 Studio 自己的端点。
            Engine::Unsloth => None,
        }
    }

    /// Whether the engine keeps KV resident beyond GPU memory. Feeds the
    /// "residency depth" bonus in the routing score (§5.5.7).
    pub fn has_disk_kv_tier(self) -> bool {
        matches!(self, Engine::Omlx)
    }

    /// Baseline capability descriptor. Probing may widen it at runtime.
    pub fn capabilities(self) -> Value {
        let common_penalties = json!([
            "repetition_penalty",
            "frequency_penalty",
            "presence_penalty"
        ]);
        match self {
            Engine::Vllm => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","logprobs"],
                "penalties": common_penalties,
                "length": ["max_tokens","min_tokens","ctx","truncate_prompt_tokens"],
                "structured": ["json_schema","regex","choice"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["eagle","eagle3","medusa","ngram"], "max_tokens": 8 },
                "runtime": ["gpu_memory_utilization","enable_prefix_caching","chunked_prefill","kv_cache_dtype","enforce_eager"],
                "restart_required": ["ctx","gpu_memory_utilization","tensor_parallel","enforce_eager"]
            }),
            Engine::Sglang => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop"],
                "penalties": common_penalties,
                "length": ["max_tokens","min_tokens","ctx"],
                "structured": ["json_schema","regex","choice"],
                "vlm": { "supported": true, "image": 4, "video": 1 },
                "speculative": { "algorithm": ["eagle3","nextn","standalone"], "max_tokens": 4 },
                "runtime": ["mem_fraction_static","enable_radix_cache","chunked_prefill_size"],
                "restart_required": ["ctx","mem_fraction_static"]
            }),
            Engine::LlamaCpp => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","dry"],
                "penalties": json!(["repeat_penalty","frequency_penalty","presence_penalty","dry_multiplier"]),
                "length": ["max_tokens","ctx","n_keep"],
                "structured": ["json_schema","regex","choice"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["draft_model","lookahead"], "max_tokens": 16 },
                "runtime": ["n_gpu_layers","parallel","cache_type_k","cache_type_v"],
                "restart_required": ["ctx","n_gpu_layers","parallel"]
            }),
            Engine::Ollama => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","num_predict"],
                "penalties": json!(["repeat_penalty","presence_penalty","frequency_penalty"]),
                "length": ["num_ctx","num_predict"],
                "structured": ["json_schema","json"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": [], "max_tokens": 0 },
                "runtime": ["keep_alive","num_gpu","use_mmap"],
                "restart_required": ["num_ctx"]
            }),
            Engine::Omlx => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop"],
                "penalties": json!(["repetition_penalty","frequency_penalty","presence_penalty"]),
                "length": ["max_tokens","ctx"],
                "structured": ["json_schema"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["mtp"], "max_tokens": 4 },
                "runtime": ["pin_to_memory","ssd_cache","ssd_cache_size","max_context"],
                // oMLX owns its KV/SSD tier: surfaced read-only, edited in oMLX.
                "restart_required": ["ctx","ssd_cache","ssd_cache_size"],
                "kv_tier": { "memory": true, "ssd": true }
            }),
            // halogen 能力表：取自 /health 实测（sampling/structured/vlm/speculative）。
            // runtime/restart_required 留空——halogen 的旋钮在 halogen.env（控制台外管理），
            // 不在参数中心暴露，免得出现改了不生效的假旋钮。
            Engine::Halogen => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","logit_bias","logprobs","top_logprobs"],
                "penalties": common_penalties,
                "length": ["max_tokens","ctx"],
                "structured": ["json_schema","json_object"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["ngram","mtp"], "max_tokens": 16 },
                "runtime": [],
                "restart_required": []
            }),
            // gufo 能力表：与 halogen 同源推导——参数旋钮在 gufo.conf（控制台外管理），
            // runtime/restart_required 留空不在参数中心暴露假旋钮；投机只走 MTP
            // （草稿深度即 --draft-tokens 1~7，官方口径；prompt-lookup 由引擎自适应不暴露）。
            Engine::Gufo => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","logit_bias","logprobs","top_logprobs"],
                "penalties": common_penalties,
                "length": ["max_tokens","ctx"],
                "structured": ["json_schema","json_object"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["mtp"], "max_tokens": 7 },
                "runtime": [],
                "restart_required": []
            }),
            // Unsloth Studio（llama-server 内核）能力表：采样/惩罚取 Studio 实测口径
            // （`GET /api/inference/sampling-defaults?model=` 返回 temperature/top_p/top_k/
            // min_p/repetition_penalty/presence_penalty 六键，请求侧另支持 frequency_penalty）。
            // runtime/restart_required 只留 ctx——上下文在加载时定，改了要重载。
            Engine::Unsloth => json!({
                "sampling": ["temperature","top_p","top_k","min_p","seed","stop","logprobs"],
                "penalties": common_penalties,
                "length": ["max_tokens","ctx"],
                "structured": ["json_schema","json_object"],
                "vlm": { "supported": true, "image": 1, "video": 0 },
                "speculative": { "algorithm": ["mtp"], "max_tokens": 4 },
                "runtime": [],
                "restart_required": ["ctx"]
            }),
            Engine::LmStudio | Engine::Custom | Engine::Mlx => json!({
                "sampling": ["temperature","top_p","top_k","seed","stop"],
                "penalties": json!(["frequency_penalty","presence_penalty"]),
                "length": ["max_tokens"],
                "structured": [],
                "vlm": { "supported": false },
                "speculative": { "algorithm": [], "max_tokens": 0 },
                "runtime": [],
                "restart_required": []
            }),
        }
    }
}

/// halogen 后端是不是「不许删」的那台。
///
/// 删掉它等于把两块功能打空：速率标定（`gateway::rates` 按 halogen 机位取原生速率）
/// 与 halogen/gufo 控制台（`services::halctl` 的机位名就是 halogen/hal）都以它为锚点。
/// 判据以引擎为主、名字兜底——引擎可能被清空，而 `halogen`/`hal` 是 halctl 认的机位别名。
pub fn is_protected_halogen(name: &str, engine: Option<&str>, named_anchor_exists: bool) -> bool {
    let norm = |s: &str| s.trim().to_ascii_lowercase();
    let by_name = matches!(norm(name).as_str(), "halogen" | "hal");
    match engine.map(norm).as_deref() {
        // 引擎列标着 halogen/hal：正常就是锚点；但命名锚点已在位时，名字对不上的
        // 是旧按档拆行（实报：删不掉），放行。
        Some("halogen") | Some("hal") => by_name || !named_anchor_exists,
        // 明确标了别的引擎 = 普通后端，名字撞车也不算锚点（custom 行叫「Halogen」）。
        Some(_) => false,
        // 引擎列没标的存量行才按名认亲。
        None => by_name,
    }
}

/// 名为 halogen/hal 的行是否在位（锚点已按名认领，见 [`is_protected_halogen`]）。
pub fn halogen_anchor_taken<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    names
        .map(|n| n.trim().to_ascii_lowercase())
        .any(|n| n == "halogen" || n == "hal")
}

/// 不许删时给用户的说法（IPC 与 REST 同一句，别两处各写一遍跑偏）。
/// halogen 与 gufo 是同机同端口（8731）的互斥引擎：内存只够一家，
/// 两边同时「启用」只会让流量归到没在跑的那台名下（监控页因此同时挂出两张卡）。
/// 启用开关据此互斥；与后端 `set_backend_enabled` 同一口径。
pub fn is_exclusive_engine(engine: Option<&str>) -> bool {
    matches!(
        engine.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("halogen") | Some("gufo")
    )
}

/// 互斥判据的**唯一入路**（计划 2026-12-28-跨机代理接管与同步 D2）：
/// 行属性优先，-1 回退引擎名默认。散落判断一律改走这里。
///
/// 三态语义：`1` = 用户强制互斥（mlx-serve 这类「当前只加载一个模型」的引擎），
/// `0` = 用户强制非互斥，`-1` = 按引擎默认（halogen/gufo 互斥，其余非互斥）。
/// 注意本判据只管「同时只暴露一个模型」（暴露位对账、非当前档 404、UI 切档开关显隐）；
/// **halctl 切档放行是另一判据**（引擎族 halogen/gufo，见 `halctl_channel_ok`），
/// 两者已拆开——行属性开互斥的非 halogen 引擎走脚本切档，绝不进 halctl 机器。
pub fn exclusive_of(exclusive: i64, engine: Option<&str>) -> bool {
    match exclusive {
        1 => true,
        0 => false,
        _ => is_exclusive_engine(engine),
    }
}

/// halctl 切档放行判据（与 [`exclusive_of`] 拆开，评审 P1-3）：
/// 只有引擎族 halogen/gufo 有 halctl 机位（`channel_of` 只认这两家），
/// 行属性开互斥的其它引擎（mlx-serve）走脚本切档路径，不进 halctl。
pub fn halctl_channel_ok(engine: Option<&str>) -> bool {
    is_exclusive_engine(engine)
}

pub const HALOGEN_PROTECTED: &str = "halogen 后端不能删除：速率标定与 halogen/gufo 控制台都以它为锚点。要停用它请用行上的「停用」，或把引擎切到 gufo。";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halogen_backend_is_protected_by_engine_or_name() {
        // 命名锚点在位：它自己（含引擎列被清空的存量形态）保护。
        assert!(is_protected_halogen("halogen", Some("halogen"), true));
        assert!(is_protected_halogen("halogen", None, true));
        // 命名锚点在位时，engine=halogen 的旧按档拆行不再是锚点，允许删。
        assert!(!is_protected_halogen(
            "halogen-flash-next",
            Some("halogen"),
            true
        ));
        // 锚点被改名（没有名为 halogen 的行）→ 引擎列的行整体当锚点护住。
        assert!(is_protected_halogen("102 那台", Some("halogen"), false));
        // 明确标了别的引擎 = 普通后端，名字撞车也允许删（实报：custom「Halogen」）。
        assert!(!is_protected_halogen("Halogen", Some("custom"), true));
        // gufo 是同机互斥的另一台，但它不是锚点，允许删。
        assert!(!is_protected_halogen("gufo", Some("gufo"), false));
        assert!(!is_protected_halogen("Unsloth", Some("unsloth"), false));
        assert!(halogen_anchor_taken(["amd", "halogen"].into_iter()));
        assert!(!halogen_anchor_taken(["amd", "halogen-x"].into_iter()));
    }
    #[test]
    fn halogen_and_gufo_are_one_exclusive_family() {
        // 同端口互斥的只有这一家；别的引擎（omlx/unsloth/ollama…）各自独立，
        // 启用一个不许顺手关掉别人。
        assert!(is_exclusive_engine(Some("halogen")));
        assert!(is_exclusive_engine(Some("GUFO")));
        assert!(is_exclusive_engine(Some(" gufo ")));
        assert!(!is_exclusive_engine(Some("omlx")));
        assert!(!is_exclusive_engine(Some("ollama")));
        assert!(!is_exclusive_engine(None));
    }

    #[test]
    fn exclusive_of_three_states() {
        // 三态（计划 2026-12-28-跨机 D2）：1=强制互斥、0=强制非互斥、-1=按引擎默认。
        // 强制位必须压过引擎默认——用户开了 mlx-serve 互斥，引擎名说了不算。
        assert!(exclusive_of(1, Some("custom")));
        assert!(exclusive_of(1, None));
        assert!(!exclusive_of(0, Some("halogen")));
        assert!(!exclusive_of(0, Some("gufo")));
        // -1 回退引擎名默认；未知值（脏数据）也走回退，不 panic 不静默成 0。
        assert!(exclusive_of(-1, Some("halogen")));
        assert!(exclusive_of(-1, Some("gufo")));
        assert!(!exclusive_of(-1, Some("mlx")));
        assert!(!exclusive_of(-1, None));
        assert!(exclusive_of(7, Some("halogen")));
        assert!(!exclusive_of(7, Some("mlx")));
    }

    #[test]
    fn halogen_stays_exclusive_even_if_row_says_otherwise() {
        // halogen/gufo 的锁死在 core 层拒写（set_exclusive_core），判据层不重复锁——
        // 但这里钉住「万一写进 0」的兜底行为：exclusive_of 会如实返回 false，
        // 由 core 的锁死校验保证这种行写不进去（services::backend 测试钉）。
        assert!(!exclusive_of(0, Some("halogen")));
    }

    #[test]
    fn halctl_channel_only_recognizes_engine_family() {
        // 评审 P1-3：halctl 切档放行按引擎族，行属性开互斥的 mlx 绝不放行——
        // 否则 dispatch/channel_of 必报「未知控制面通道」。
        assert!(halctl_channel_ok(Some("halogen")));
        assert!(halctl_channel_ok(Some("gufo")));
        assert!(!halctl_channel_ok(Some("mlx")));
        assert!(!halctl_channel_ok(None));
    }
}
