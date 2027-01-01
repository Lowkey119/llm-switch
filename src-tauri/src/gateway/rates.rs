//! 浮条/浮窗的统一出口（M12-C1）：把「此刻在飞的交换」翻译成能直接印的速率。
//!
//! 口径（用户敲定的新口径，**分模型、分后端**）：
//! - **prefill = 请求块内容长度 ÷（decode 首字送达 − 发送起始）× 纠偏系数**；
//! - **decode = 响应流总字节 ÷（块尾送达 − decode 首字）× 纠偏系数**；
//! - 纠偏系数按 (backend, model) 各算各的（[`crate::gateway::metrics::Metrics::pre_coeff`] /
//!   `dec_coeff`，样本 ≥3 才给）——同一模型多后端提供时 tokenizer 与封装都不同，混算不准；
//! - 没系数时 prefill 退回字节启发式估算、decode 退回 SSE 事件到达率（tokbar 旧口径），
//!   即「系数缺位时的先验」，公式形状不变；
//! - 实时流的「块尾」取此刻（与 tokbar 实时口径一致）；封口后由 usage 记录回放同一公式；
//! - 超过该 (backend, model) 历史 prefill P99 三倍 → `outlier=true`，浮条标 `?!` 不抹平；
//! - **已用上下文**在飞期间是估算（输入估算 + 输出估算），估到不可信（超窗口）就返回
//!   `null` 画 `—`，**绝不把窗口钳成已用**（法条：无数据一律 —，不造假数字）；
//!   封口后由 usage 真值接管。

use crate::gateway::State;
use serde_json::{json, Value};

/// 离群倍数：历史 P99 的三倍以内算正常波动。
const OUTLIER_FACTOR: f64 = 3.0;

/// prefill 实时速率（在飞口径）：`请求块字节 × 纠偏系数 ÷ prefill 毫秒`。
/// 没系数时分子退回估算输入（字节启发式，≈ 校准前的老口径）；0 毫秒防除零。
///
/// **这是上界估算，不是实测吞吐**：分子是整段请求（含从 KV 缓存恢复的 token），
/// 分母是客户端量到的相位跨度。缓存命中越高、相位越短，这个数就越虚——
/// 现网近 7 天 halogen 有 97.73% 的输入 token 是缓存恢复的，用它当「引擎多快」的读数
/// 会虚高一到两个数量级（详见 [`prefill_rate_forwarded`] 与 `docs/观测口径.md`）。
/// 在飞那一刻拿不到缓存命中数（要等封口 usage），所以本函数只能估；
/// **封口后一律走真值**，且离群基准只吃真值（基准被同一个虚高分子污染会自我印证）。
pub fn prefill_rate(req_bytes: u64, est_input: u64, prefill_ms: u64, coeff: Option<f64>) -> f64 {
    if prefill_ms == 0 {
        return 0.0;
    }
    let num = coeff
        .map(|k| req_bytes as f64 * k)
        .unwrap_or(est_input as f64);
    num * 1000.0 / prefill_ms as f64
}

/// 封口 prefill **真值**速率（tok/s）：只计真正前向的 token。
///
/// 为什么必须另有一条（`docs/fix/prefill-rate-counts-cached-tokens.md`）：
/// [`prefill_rate`] 的分子含从缓存恢复的 token，而分母是客户端相位跨度——参考实现
/// 明文记过同族坑（`.refs/mlx-serve/docs/reference.md`：「一个速率的分子分母必须量
/// 同一件事」，热前缀缓存下 `Δprompt_tokens / Δprefill_time` 夸大 `prompt/(prompt-cached)` 倍，
/// 实测 10.6×）。它的修法是**换分子**：只计 `prompt − cached`，并断言不变式
/// `前向 + 缓存恢复 == 账单 prompt`。本函数就是这条修法的本仓版本。
///
/// 数据来源优先级见 `usage::logger`：① 引擎自测 timings（llama.cpp 的 `prompt_n`
/// 天生不含缓存命中）；② 本函数（usage 的 `input_tokens − cache_read_tokens`）。
/// 两者都拿不到才允许用 [`prefill_rate`] 的上界估算，且**不喂离群基准**。
///
/// `cache_read` 大于 `input_tokens`（上游两个数不同源）时按「无前向工作」处理——
/// 宁可报 None 也不要负数或假速率。全是缓存恢复（`forwarded == 0`）同理返回 None：
/// 那一段没有前向工作可量，法条「无数据一律 —，不造假数字」。
pub fn prefill_rate_forwarded(input_tokens: u64, cache_read: u64, prefill_ms: u64) -> Option<f64> {
    if prefill_ms == 0 || input_tokens == 0 {
        return None;
    }
    let forwarded = input_tokens.saturating_sub(cache_read.min(input_tokens));
    (forwarded > 0).then(|| forwarded as f64 * 1000.0 / prefill_ms as f64)
}

/// decode 实时速率：`响应流字节 × 纠偏系数 ÷ 解码毫秒（块尾 − 首字）`。
/// 没系数时分子退回 SSE 事件数（tokbar 旧口径 ≈ 一事件一 token）；0 毫秒防除零。
pub fn dec_rate(bytes: u64, events: u64, gen_ms: u64, coeff: Option<f64>) -> f64 {
    if gen_ms == 0 {
        return 0.0;
    }
    let num = coeff.map(|k| bytes as f64 * k).unwrap_or(events as f64);
    num * 1000.0 / gen_ms as f64
}

/// decode 毫秒 = 此刻 − decode 首字（实时流的「块尾」= 此刻）。
fn gen_ms(elapsed_ms: u64, ttft_ms: Option<u64>) -> u64 {
    ttft_ms.map(|t| elapsed_ms.saturating_sub(t)).unwrap_or(0)
}

/// 已用上下文（在飞口径）：估算输入 + 已产出的估算输出。
///
/// 上游的 usage 要等流尾才到，在飞期间只能估，而**两段都优先吃纠偏系数**：
/// 输入 = 请求块字节 × pre 系数，输出 = 响应流字节 × dec 系数，与 prefill /
/// decode 速率的分子完全同源。只有系数没攒够时才退回先验（字节/4 的估算输入、
/// 「一个 SSE 事件约一个 token」的输出）——字节启发式对 JSON 重载荷能虚高两三成，
/// 直接拿去跟上下文窗口比就会画出「已用 > 总量」这种看着像 bug 的数。
/// 真值一到，封口那行的 usage 自然接管。
///
/// BUG-8（用户 2026-11-16）：系数估超窗口时（缓存重载荷下 pre 系数会系统性偏高），
/// 退回更保守的先验再比一次——两个都超才由 [`clamp_ctx`] 认怂返回 `None`（画 `—`）。
/// 否则浮条会常年画出 `262.1k/262.1k` 的「满窗」，看着就像已用=总量是 bug。
///
/// BUG-8 再修（用户 2026-11-16 复发截图）：先验不再只用字节启发式——
/// claude 系整会话重发的巨型 JSON 载荷下，`est_input`（字节/4）同样系统性虚高，
/// 先验也超窗，钳位只能画出假满窗。`real_in`（上一请求上游**真报**的输入
/// token，来自 metrics）是最可信的先验：相邻轮次输入几乎相同。
///
/// BUG-8 三修（用户 2026-11-19 复发截图）：`real_in` 是纯内存态，llm-switch 一重启
/// 就清零，冷启动头几个请求又只剩字节启发式——同一个假满窗原地复发。`db_in`
/// （`usage_records` 里该 (backend, model) 最近一次真报输入）是它的持久版：内存没有
/// 查库，两头都没有才退启发式。先验链：系数估 → 真报先验（内存 → 库）→ 字节启发式；
/// 全都超窗时由 [`clamp_ctx`] 返回 `None`，前端画 `—`，**绝不把窗口当已用**。
// 先验链要同时看请求字节、估算、真报先验（内存/库）与窗口，参数多是本行当的固有形状。
#[allow(clippy::too_many_arguments)]
pub fn used_ctx(
    req_bytes: u64,
    est_input: u64,
    bytes: u64,
    events: u64,
    pre: Option<f64>,
    dec: Option<f64>,
    window: i64,
    real_in: Option<u64>,
    db_in: Option<u64>,
) -> u64 {
    let input = pre
        .map(|k| (req_bytes as f64 * k) as u64)
        .unwrap_or(est_input);
    let out = dec.map(|k| (bytes as f64 * k) as u64).unwrap_or(events);
    let est = input + out;
    // 先验：真报优先（内存 = 上一请求，库 = 最近真报），两头都没有才退回字节启发式 + 事件数。
    let prior = real_in.or(db_in).unwrap_or(est_input) + events;
    // 系数估超窗时逐级退保守值：先验也超窗才交给 [`clamp_ctx`] 认怂（None → 画 —）。
    if window > 0 && est > window as u64 {
        prior.min(est)
    } else {
        est
    }
}

/// 已用上下文最终出口：窗口已知而估算仍超窗 → `None`（前端画 `—`）。
/// 「已用 > 窗口总量」这句话本身就不成立——真超了上游早拒了，轮不到我们显示。
/// 旧口径把它钳到窗口兜底，画出 `262.1k/262.1k` 的假满窗（BUG-8 三次复发根子都在这）；
/// 法条「无数据一律 —，不造假数字」——估不准就认，不许装知道。窗口未知（0）时
/// 「总量未知」不等于「已用未知」，估算值本身仍有参考价值，原样给。
pub fn clamp_ctx(used: u64, window: i64) -> Option<u64> {
    if window > 0 && used > window as u64 {
        None
    } else {
        Some(used)
    }
}

/// 千位缩写：`198200` → `198.2k`，`1234567` → `1.2M`。给浮窗单行用。
pub fn kfmt(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// 展示出口的归属命名：认得出的原样放行，认不出的（远程设备等）归集为
/// [`origin::UNKNOWN_APP`](crate::gateway::origin::UNKNOWN_APP)——单行速率线据此
/// 弹出 `rate-unknown` 聚合窗、多行面板明标「未知」。只动展示层：注册表与
/// 用量库照旧存 NULL，用量页 `COALESCE(client,'未知')` 口径不变。
fn display_app(app: &Option<String>) -> String {
    app.clone()
        .unwrap_or_else(|| crate::gateway::origin::UNKNOWN_APP.to_string())
}

/// 一条在飞交换的可打印视图。
pub fn inflight_json(st: &State) -> Vec<Value> {
    let snaps = st.monitor.snapshot();
    // 上下文窗口总量：模型元数据（人工值 > 探测值，已按后端上限钳过）。
    // 元数据自带 TTL 缓存，这里整批只取一次，别一行查一遍。
    let meta = st.store.effective_model_meta_cached().unwrap_or_default();
    snaps
        .iter()
        .map(|s| {
            // 纠偏系数分模型、分后端；样本没攒够时各自退回先验（见模块注释）。
            let pre = st.metrics.pre_coeff(&s.backend, &s.model);
            let dec = st.metrics.dec_coeff(&s.backend, &s.model);
            // 排队阶段还没交给上游，谈不上 prefill 速率。
            let prefill_tps = if s.phase == "prefill" {
                prefill_rate(s.req_bytes, s.est_input_tokens, s.prefill_ms, pre)
            } else {
                0.0
            };
            let dec_tps = if s.phase == "generating" {
                dec_rate(s.bytes, s.data_events, gen_ms(s.elapsed_ms, s.ttft_ms), dec)
            } else {
                0.0
            };
            let p99 = st.metrics.prefill_p99(&s.backend, &s.model);
            let ctx_window = meta.get(s.model.as_str()).and_then(|m| m.ctx).unwrap_or(0);
            // ctx 先验：该 (backend, model) 上一请求上游真报的输入（BUG-8 再修）；
            // 内存态重启即清零，没有就回落库内最近真报输入（BUG-8 三修，带 TTL 缓存）。
            let real_in = st.metrics.last_real_input(&s.backend, &s.model);
            let db_in = st.store.last_real_input_cached(&s.backend, &s.model);
            json!({
                "id": s.id,
                "backend": s.backend,
                "model": s.model,
                "entry": s.entry,
                // 发起方代理：认不出一律归集为 unknown（展示层标记，见 display_app）——
                // 单行速率线按它过滤，rate-unknown 是远程调用的归集出口。
                "app": display_app(&s.app),
                // 发起方进程（认不出为 null）：同代理多实例按 pid 链分流。
                "pid": s.pid,
                // 归属的远端机器（null = 本机）：跨机速率面板的机器维度，
                // 本机出口据此滤掉远端在飞，远端面板按它取数。
                "machine": s.machine,
                "phase": s.phase,
                "elapsed_ms": s.elapsed_ms,
                "queue_ms": s.queue_ms,
                "prefill_ms": s.prefill_ms,
                "ttft_ms": s.ttft_ms,
                "chunks": s.data_events,
                "bytes": s.bytes,
                "req_bytes": s.req_bytes,
                "dec_tps": (dec_tps * 10.0).round() / 10.0,
                "est_input_tokens": s.est_input_tokens,
                // 已用 / 总上下文（单行速率线的第三段）；总 0 = 未知，前端画「—」；
                // 已用 null = 估算超窗不可信，同样画「—」，绝不把窗口当已用（BUG-8 三修）。
                "used_ctx": clamp_ctx(
                    used_ctx(
                        s.req_bytes,
                        s.est_input_tokens,
                        s.bytes,
                        s.data_events,
                        pre,
                        dec,
                        ctx_window,
                        real_in,
                        db_in,
                    ),
                    ctx_window,
                ),
                "ctx_window": ctx_window,
                "prefill_tps": (prefill_tps.round() as u64),
                "calibrated": pre.is_some(),
                "outlier": p99.is_some_and(|p| prefill_tps > p * OUTLIER_FACTOR),
            })
        })
        .collect()
}

/// 本地口径视图：滤掉归属到远端机器的在飞行（machine 非 null）。
/// 浮条/监控卡/GUI 速率线喂数这些**本机出口**用它保持旧可见集——远端流量
/// 有自己的出口（`line_json?machine=<id>`，跨机速率面板），不串进本机同名代理的线。
pub fn local_rows(rows: Vec<Value>) -> Vec<Value> {
    rows.into_iter()
        .filter(|r| r["machine"].is_null())
        .collect()
}

/// 浮条一次拉取的全部数据：在飞明细 + 按模型速率 + (backend,model) 纠偏系数 + 全局摘要。
pub fn snapshot(st: &State) -> Value {
    let active = st.monitor.count_by_model();
    json!({
        "inflight": local_rows(inflight_json(st)),
        "models": st.metrics.snapshot_models(&active),
        "pairs": st.metrics.pair_snapshot(),
        "global": st.metrics.snapshot(st.monitor.snapshot().len()),
    })
}

/// 「按后端 × 模型」速率卡的唯一出口（切片 17 / 审查 P13(f)）：监控页每后端
/// 一卡、卡内模型行吃这份。桌面 IPC `get_backend_model_rates` 与网关
/// `GET /admin/rates/backend-models` **都转调这里**——「网页与桌面同源同口径」
/// 因此是结构上成立的（同一段代码），不是文档承诺。
///
/// BUG-2 口径统一：模型行的吞吐与下方活跃流表逐条速率**必须对得上**。
/// 历史桶值（Σtoken ÷ Σ跨度）把已完成的请求也摊进来，与「此刻在飞的这几条」
/// 天然不等——用户看到的就是「曲线 ≠ 下方之和」。有在飞流时，模型吞吐改为
/// 其在飞流瞬时 decode 之和（与流表逐行同源）；没有在飞流才退回历史桶值。
///
/// 形状刻意与 IPC 逐字一致（裸数组，不包 `{data: …}`）：网页侧接线不必适配
/// 两种形状，也不会长出「同名不同形」的第二份契约。
pub fn backend_model_cards(st: &State) -> Value {
    let rows = st
        .metrics
        .snapshot_backend_models(&st.monitor.count_by_backend_model());
    let mut live: std::collections::HashMap<(String, String), f64> = Default::default();
    for r in local_rows(inflight_json(st)) {
        if r["phase"].as_str() == Some("generating") {
            *live
                .entry((
                    r["backend"].as_str().unwrap_or_default().to_string(),
                    r["model"].as_str().unwrap_or_default().to_string(),
                ))
                .or_default() += r["dec_tps"].as_f64().unwrap_or(0.0);
        }
    }
    let mut out = serde_json::to_value(rows).unwrap_or(Value::Null);
    if let Some(arr) = out.as_array_mut() {
        for row in arr.iter_mut() {
            let key = (
                row["backend"].as_str().unwrap_or_default().to_string(),
                row["model"].as_str().unwrap_or_default().to_string(),
            );
            if let Some(sum) = live.get(&key) {
                row["tokens_per_s"] = json!((sum * 10.0).round() / 10.0);
            }
        }
    }
    out
}

// ── 单行速率线的对外出口（代理速率扩展唯一取数处）───────────────────────────

/// 相位排序：解码中 > prefill > 排队（与前端 `FloatRateLine` 的 `PHASE_RANK` 同口径）。
fn phase_rank(phase: &str) -> u8 {
    match phase {
        "generating" => 0,
        "prefill" => 1,
        "queued" => 2,
        _ => 9,
    }
}

/// 引擎原生速率的统一出口（切片 11 / 审查 P13(e)）：halogen 指标接口差分
/// + mlx 引擎 /metrics 差分，TTL 合流。监控页、浮窗、网页版观测页吃同一份。
///
/// 「关心哪些后端」由**此刻在飞**决定（在飞后端名去重排序）：mlx 那一支只探
/// 这批，不给没流量的引擎发 HTTP。这条规则原先长在 IPC 命令里
/// （`commands/metrics.rs::get_engine_rates`），现挪进共用件——桌面 IPC 与网关
/// `GET /admin/rates/engine` 因此调同一段代码，同源是结构事实而非口头保证。
pub async fn engine_rates_of_inflight(st: &State) -> Value {
    let mut want: Vec<String> = st
        .monitor
        .snapshot()
        .into_iter()
        .map(|s| s.backend)
        .collect();
    want.sort();
    want.dedup();
    native_snapshot(st, &want).await.0
}

/// 引擎原生速率（backend → 引擎名 → (prefill, decode)）。
///
/// 与前端 `lib/nativeRates.ts::makeNativeResolver` **同一份规则**，只是挪到服务端：
/// 各家代理的速率扩展若各自复刻一遍，口径必分叉（旧版四家脚本各算一套正是前车之鉴）。
/// 认不出引擎 / 引擎没报 → `None`，调用方退回网关校准值。
/// `want` = 调用方关心的后端名（在飞行里出现过的）：mlx 通道只探这批，不广撒网。
async fn native_snapshot(
    st: &State,
    want: &[String],
) -> (Value, std::collections::HashMap<String, String>) {
    let rows = st.store.list_backends().unwrap_or_default();
    let engines: std::collections::HashMap<String, String> = rows
        .iter()
        .filter_map(|b| {
            b.engine
                .clone()
                .filter(|e| !e.trim().is_empty())
                .map(|e| (b.name.clone(), e))
        })
        .collect();
    // mlx 引擎（11234 那台 mlx-serve，独立引擎非 omlx）：metrics URL 从 base_url 根推。
    let mlx: Vec<(String, String)> = rows
        .iter()
        .filter(|b| b.engine.as_deref() == Some("mlx") && want.contains(&b.name))
        .filter_map(|b| {
            crate::services::engine_rates::metrics_url(&b.base_url).map(|u| (b.name.clone(), u))
        })
        .collect();
    let ch = crate::services::halctl::channel_of("halogen").ok();
    let er = st.engine_rates.snapshot(&st.config.halctl, ch, &mlx).await;
    (er, engines)
}

/// 该 (backend) 此刻的原生 (prefill, decode)；没报的字段是 `None`。
fn native_of(
    er: &Value,
    engines: &std::collections::HashMap<String, String>,
    backend: &str,
) -> (Option<f64>, Option<f64>) {
    match engines.get(backend).map(|s| s.as_str()) {
        Some("halogen") => {
            let h = &er["halogen"];
            if h["ok"].as_bool().unwrap_or(false) {
                (h["prefill_tps"].as_f64(), h["decode_tps"].as_f64())
            } else {
                (None, None)
            }
        }
        Some("mlx") => {
            let m = &er["mlx"][backend];
            if m["ok"].as_bool().unwrap_or(false) {
                (m["prefill_tps"].as_f64(), m["decode_tps"].as_f64())
            } else {
                (None, None)
            }
        }
        _ => (None, None),
    }
}

/// 多实例过滤判定（BUG-1）：行是否属于调用方实例。
/// · 没传链（None/空）→ 全放行（旧扩展纯 app 过滤，行为不变）；
/// · 行 pid 在链上 → 本实例（或其子进程）发的，放行；
/// · 行 pid 认不出（None）→ 放行——归属失败不该让实例看不到自己的流量；
/// · 行 pid 有值但不在链上 → 别的实例，滤掉。
fn pid_owned(row_pid: Option<u64>, chain: Option<&[u32]>) -> bool {
    match chain {
        None | Some([]) => true,
        Some(chain) => match row_pid {
            Some(p) => chain.contains(&(p as u32)),
            None => true,
        },
    }
}

/// 单行速率线的对外视图：`{ ok, app, updated_ms, rows: [...] }`。
///
/// 这是**代理速率扩展唯一的取数出口**（`GET /admin/rates/line?app=<代理>`）：
/// 数值口径与浮窗单行速率线逐字一致——
/// · `decode_tps`：引擎原生优先；原生恒 0（llama.cpp 口径的请求收尾才累计）或没报
///   时退回网关校准值，并用 `source` 标明来源（`native` / `gateway` / `none`）；
/// · `prefill_tps`：同一套规则（引擎原生优先，没报时退回网关上界估算）；
///   另带 `prefill_source`（`native` / `gateway` / `none`）单独标这一个数的来源——
///   两个数同名不同源，扩展侧必须能分辨，否则就是把估算当实测印给用户
///   （网关上界的分子含从缓存恢复的 token，暖会话必然偏高，见 `docs/观测口径.md`）；
/// · `used_ctx` 为 `inflight_json` 先验链后的终值；估超窗口不可信时是 `null`，
///   扩展据此画 `—`（绝不把窗口当已用，BUG-8 三修）。
/// 代理名认不出时（远程设备等）网关的在飞行已归集为 `app: "unknown"`
/// （展示层标记，见 [`display_app`]）：具名代理的查询天然滤掉它们，不归集
/// 到任何一家；`app=unknown` 查询则正好取到这批流量。`pids` 传链时 unknown
/// 行的 pid 仍为 None → 放行，口径不变（归属失败不该让实例看不到自己的流量）。
///
/// `pids`（BUG-1，多实例分流）：扩展传来的**自身进程祖先链**（自己 → 父 → …）。
/// 同一家代理开多个实例时 `app` 分不出谁是谁，两个实例都看到全部行、各取第一条，
/// 于是"永远显示 1 号槽位的速率"。挂号时已把发起进程 pid 记进在飞流（`origin`
/// 反查），这里按 pid 链再过滤一层：行的 pid ∈ 调用方祖先链 → 是本实例（或它的
/// 子进程，如 Claude Code 的 hook/子代理）发的。没传 `pids` 的旧扩展退回纯 `app`
/// 过滤，行为不变；pid 认不出（None）的行在传了 `pids` 时保留——归属失败不该
/// 让实例看不到自己的流量，宁可多显不可漏显。
pub async fn line_json(
    st: &State,
    app: Option<&str>,
    pids: Option<&[u32]>,
    machine: Option<i64>,
) -> Value {
    let mut rows: Vec<Value> = inflight_json(st)
        .into_iter()
        .filter(|r| match machine {
            // 不带机器参数 = 只本机（未归属的远端流量也算本机——它同样认不出是
            // 远端，与旧行为同一可见集）；带参数 = 那台远端机器的在飞（跨机速率
            // 面板，计划 2027-01-01）——本机出口不传此参，可见集一字不变。
            Some(id) => r["machine"].as_i64() == Some(id),
            None => r["machine"].is_null(),
        })
        .filter(|r| match app {
            Some(a) => r["app"].as_str() == Some(a),
            None => true,
        })
        .filter(|r| pid_owned(r["pid"].as_u64(), pids))
        .collect();
    // 并发序号：同一家代理同时有几条在飞是常事（子代理、并行工具、compact…），而网关
    // **分不出**谁是主谁是子——同进程、同入口、同模型，没有任何可靠信号（`origin` 只到
    // 进程，`request_classifier` 那套 subagent 判定靠正文里的 `__SUBAGENT_MARKER__`，
    // pi 根本不发）。但「谁先挂号」是事实：id 单调递增，按它编号，渲染侧在多于一行时
    // 打 `#N`，让并发的几行彼此分得开。不宣称任何一行是子代理。
    {
        let mut order: Vec<(u64, usize)> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r["id"].as_u64().unwrap_or(0), i))
            .collect();
        order.sort_unstable();
        for (seq, (_, i)) in order.iter().enumerate() {
            rows[*i]["seq"] = json!(seq + 1);
        }
    }
    let want: Vec<String> = {
        let mut v: Vec<String> = rows
            .iter()
            .filter_map(|r| r["backend"].as_str().map(str::to_string))
            .collect();
        v.sort();
        v.dedup();
        v
    };
    let (er, engines) = native_snapshot(st, &want).await;
    for row in rows.iter_mut() {
        let backend = row["backend"].as_str().unwrap_or_default().to_string();
        let (pre, dec) = native_of(&er, &engines, &backend);
        // 生成中原生差分恒 0 是 llama.cpp 的计数口径，不是「没在生成」——退回校准值。
        let dec_final = dec.filter(|v| *v > 0.0).or_else(|| row["dec_tps"].as_f64());
        let pre_final = pre.or_else(|| row["prefill_tps"].as_f64());
        // prefill 的来源单独标一档（additive 字段，旧扩展忽略未知键、行为不变）：
        // 上面那个 `source` 只说 decode 的来历，两个数混用一个标记就是同名不同源。
        let prefill_source = if pre.is_some() {
            "native"
        } else if pre_final.is_some() {
            "gateway"
        } else {
            "none"
        };
        let source = if dec.filter(|v| *v > 0.0).is_some() {
            "native"
        } else if dec_final.is_some() {
            "gateway"
        } else {
            "none"
        };
        row["decode_tps"] = dec_final
            .map(|v| json!((v * 10.0).round() / 10.0))
            .unwrap_or(Value::Null);
        row["prefill_tps"] = pre_final
            .map(|v| json!((v * 10.0).round() / 10.0))
            .unwrap_or(Value::Null);
        row["prefill_source"] = json!(prefill_source);
        row["source"] = json!(source);
    }
    // 同相位按挂号先后排（序号在扩展里是稳定标签，别每次刷新换个位置）。
    rows.sort_by_key(|r| {
        (
            phase_rank(r["phase"].as_str().unwrap_or_default()),
            r["id"].as_u64().unwrap_or(0),
        )
    });
    json!({
        "ok": true,
        "app": app,
        "updated_ms": crate::types::now_ms(),
        "rows": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// machine 维度（跨机速率面板片①）：不带参数 = 只本机（旧出口可见集不变）；
    /// 带参数 = 那台远端机器的在飞。本机/远端同名代理互不串线。
    #[tokio::test]
    async fn line_json_machine_scope_separates_local_and_remote() {
        use crate::{config::Config, gateway::State, store::Store};
        use std::sync::Arc;
        let st = State::new(
            Arc::new(Store::in_memory().expect("store")),
            Arc::new(Config::default()),
        );
        let _local = st.monitor.slot(
            "be",
            "m",
            "openai_chat",
            0,
            10,
            Some("claude".into()),
            Some(100),
            None,
        );
        let _remote7 = st.monitor.slot(
            "be",
            "m",
            "openai_chat",
            0,
            10,
            Some("claude".into()),
            None,
            Some(7),
        );
        let _remote8 = st.monitor.slot(
            "be",
            "m",
            "openai_chat",
            0,
            10,
            Some("codex".into()),
            None,
            Some(8),
        );
        let rows = |v: Value| v["rows"].as_array().cloned().unwrap_or_default();
        // 不带机器参数 = 只本机：远端在飞不可见（旧出口可见集不变）。
        assert_eq!(
            rows(line_json(&st, Some("claude"), None, None).await).len(),
            1
        );
        // app 也不带 = 仍是只本机（不是「全部含远端」——远端有自己的出口）。
        assert_eq!(rows(line_json(&st, None, None, None).await).len(), 1);
        // machine=7 → 只那台远端机器，app=claude 带机器维度出来。
        let r = rows(line_json(&st, Some("claude"), None, Some(7)).await);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["app"], "claude");
        assert_eq!(r[0]["machine"], 7);
        // machine=8 → 另一台机器（那行是 codex）：同名代理不串，异名也不串。
        let r = rows(line_json(&st, None, None, Some(8)).await);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["app"], "codex");
        assert_eq!(r[0]["machine"], 8);
    }

    #[test]
    fn prefill_rate_prefers_coeff_then_heuristic() {
        // 1000B 请求块跑 100ms：无系数 → 用估算 250 tok；有系数 0.5 → 1000×0.5。
        assert!((prefill_rate(1000, 250, 100, None) - 2500.0).abs() < 1e-6);
        assert!((prefill_rate(1000, 250, 100, Some(0.5)) - 5000.0).abs() < 1e-6);
        assert_eq!(prefill_rate(1000, 250, 0, Some(0.5)), 0.0, "0 毫秒防除零");
    }

    /// 封口真值：分子只计前向 token。数字取自现网实测形状
    /// （近 7 天 halogen 每请求平均输入 ≈139.6k token、命中率 97.73%、平均 ttft 470ms）。
    #[test]
    fn prefill_forwarded_subtracts_cache_reads() {
        // 100000 输入里有 97730 是缓存恢复 → 真正前向 2270 token，470ms。
        let tps = prefill_rate_forwarded(100_000, 97_730, 470).unwrap();
        assert!((tps - 2270.0 * 1000.0 / 470.0).abs() < 1e-6);
        // 不变式（照参考实现的断言形状）：速率 × 毫秒 == 前向 token == 输入 − 缓存恢复。
        assert!((tps * 470.0 / 1000.0 - 2270.0).abs() < 1e-6);
        assert_eq!(
            prefill_rate_forwarded(1000, 0, 500),
            Some(2000.0),
            "无缓存时与输入同源"
        );
    }

    /// 全是缓存恢复 / 上游两个数不同源 / 没数据 → 一律 None（宁缺毋假，不编速率）。
    #[test]
    fn prefill_forwarded_refuses_to_invent() {
        assert_eq!(
            prefill_rate_forwarded(1000, 1000, 500),
            None,
            "全命中缓存=没有前向工作可量"
        );
        assert_eq!(
            prefill_rate_forwarded(1000, 1500, 500),
            None,
            "缓存数超过输入也不出负数"
        );
        assert_eq!(prefill_rate_forwarded(0, 0, 500), None, "没输入就没速率");
        assert_eq!(prefill_rate_forwarded(1000, 0, 0), None, "0 毫秒防除零");
    }

    /// 钉住本条缺陷本身：同一个请求，上界估算与真值差 40 多倍——
    /// 谁把上界当实测吞吐用，就是在显示假速率（fix:prefill-rate-counts-cached-tokens）。
    #[test]
    fn upper_bound_estimate_is_orders_of_magnitude_above_truth() {
        let input: u64 = 100_000;
        let cached: u64 = 97_730;
        let ms: u64 = 470;
        // 上界口径（分子=整段请求，无系数时吃估算输入）：100000 tok ÷ 470ms。
        let upper = prefill_rate(0, input, ms, None);
        let truth = prefill_rate_forwarded(input, cached, ms).unwrap();
        assert!(
            upper / truth > 40.0,
            "上界必须显著高于真值，否则这条回归没钉住东西"
        );
        // 真值与引擎自报口径同量级（现网 halogen 引擎侧 ≈3.3k tok/s）。
        assert!(truth < 10_000.0, "真值应回到引擎量级，而不是十万级");
    }

    #[test]
    fn dec_rate_prefers_coeff_then_event_arrival() {
        // 2000B / 20 事件跑 1000ms：无系数 → 事件到达率 20 t/s；有系数 0.05 → 100 t/s。
        assert!((dec_rate(2000, 20, 1000, None) - 20.0).abs() < 1e-6);
        assert!((dec_rate(2000, 20, 1000, Some(0.05)) - 100.0).abs() < 1e-6);
        assert_eq!(dec_rate(2000, 20, 0, Some(0.05)), 0.0, "0 毫秒防除零");
    }

    #[test]
    fn clamp_ctx_admits_defeat_instead_of_faking_full_window() {
        // BUG-8 三修：估超窗口不再钳成「已用=总量」的假满窗，返回 None 让前端画 —；
        // 没超原样给；窗口未知（0）时「总量未知」≠「已用未知」，估算值照给。
        assert_eq!(clamp_ctx(210_000, 200_000), None);
        assert_eq!(clamp_ctx(190_000, 200_000), Some(190_000), "没超就不动");
        assert_eq!(clamp_ctx(999, 0), Some(999), "窗口未知不钳");
    }

    #[test]
    fn used_ctx_prefers_coefficients_over_heuristics() {
        // 没系数：退回估算输入 + 事件数。
        assert_eq!(
            used_ctx(4000, 1000, 2000, 20, None, None, 0, None, None),
            1020
        );
        // 两个系数都在：两段都按字节×系数，估算输入根本不上场。
        assert_eq!(
            used_ctx(4000, 1000, 2000, 20, Some(0.25), Some(0.25), 0, None, None),
            1500
        );
        // 只有 pre 系数：输入用校准值，输出仍走事件先验。
        assert_eq!(
            used_ctx(4000, 1000, 2000, 20, Some(0.25), None, 0, None, None),
            1020
        );
    }

    #[test]
    fn used_ctx_falls_back_to_prior_when_coefficient_overshoots_window() {
        // BUG-8（用户 2026-11-16）：系数把已用估过窗口时退回先验，
        // 不再画出「已用=总量」的假满窗。
        // 系数估 = 4000*0.25 + 2000*0.25 = 1500 > 窗口 1200；先验 = 1000+20 = 1020 < 1500 → 用先验。
        assert_eq!(
            used_ctx(
                4000,
                1000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                None,
                None
            ),
            1020
        );
        // 先验也超窗时不硬拗（留给 clamp_ctx 认怂返回 None）。
        assert_eq!(
            used_ctx(
                4000,
                3000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                None,
                None
            ),
            1500
        );
        // 系数估没超窗：原样给，先验不掺和。
        assert_eq!(
            used_ctx(
                4000,
                1000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                2000,
                None,
                None
            ),
            1500
        );
    }

    #[test]
    fn used_ctx_prefers_real_reported_input_as_prior() {
        // BUG-8 再修（用户 2026-11-16 复发截图）：字节启发式先验对整会话重发的
        // JSON 载荷同样虚高（est_input=3000 也超窗）。上一请求上游**真报**输入
        // real_in=900 是最可信先验：900+20=920 < 窗口 → 画 920，不再假满窗。
        assert_eq!(
            used_ctx(
                4000,
                3000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                Some(900),
                None
            ),
            920
        );
        // 没超窗时真报先验不掺和（系数估照旧）。
        assert_eq!(
            used_ctx(
                4000,
                1000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                2000,
                Some(900),
                None
            ),
            1500
        );
        // 真报先验比系数估还大时不放大（min 退回系数估，超窗部分留给 clamp 认怂）。
        assert_eq!(
            used_ctx(
                4000,
                1000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                Some(5000),
                None
            ),
            1500
        );
    }

    #[test]
    fn used_ctx_db_prior_rescues_cold_start() {
        // BUG-8 三修（用户 2026-11-19 复发截图）：内存先验重启即清零，
        // 库内最近真报输入（db_in）把它顶回来，不再退到虚高的字节启发式。
        // 系数估 = 1500 > 窗口 1200；内存没有、库里有 900 → 900+20 = 920。
        assert_eq!(
            used_ctx(
                4000,
                3000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                None,
                Some(900)
            ),
            920
        );
        // 内存先验优先于库（更新的赢）。
        assert_eq!(
            used_ctx(
                4000,
                3000,
                2000,
                20,
                Some(0.25),
                Some(0.25),
                1200,
                Some(1000),
                Some(900)
            ),
            1020
        );
        // 两头先验都超窗：退回系数估 1500，由 clamp_ctx 判 None（画 —，不画假满窗）。
        assert_eq!(
            clamp_ctx(
                used_ctx(
                    4000,
                    3000,
                    2000,
                    20,
                    Some(0.25),
                    Some(0.25),
                    1200,
                    None,
                    Some(2500)
                ),
                1200,
            ),
            None
        );
    }

    #[test]
    fn kfmt_abbreviates_thousands() {
        assert_eq!(kfmt(999), "999");
        assert_eq!(kfmt(198_200), "198.2k");
        assert_eq!(kfmt(1_500_000), "1.5M");
    }

    /// 展示出口归属归集（fix:remote-caller-rateline-missing）：具名放行，
    /// 认不出归 unknown——rate-unknown 窗与多行面板「未知」标识都钉在这个契约上。
    #[test]
    fn display_app_marks_unidentified_as_unknown() {
        assert_eq!(display_app(&Some("pi".to_string())), "pi", "具名原样放行");
        assert_eq!(
            display_app(&None),
            crate::gateway::origin::UNKNOWN_APP,
            "认不出归集为 unknown"
        );
    }

    #[test]
    fn gen_span_is_now_minus_first_byte() {
        assert_eq!(gen_ms(5000, Some(2000)), 3000);
        assert_eq!(gen_ms(5000, None), 0);
        assert_eq!(gen_ms(1000, Some(2000)), 0, "时钟不倒挂");
    }

    #[test]
    fn pid_owned_splits_same_app_instances() {
        // 没传链 = 旧行为：全放行。
        assert!(pid_owned(Some(100), None));
        assert!(pid_owned(Some(100), Some(&[])));
        assert!(pid_owned(None, None));
        // 传了链：在链上（本实例或其子进程）放行，不在链上（别的实例）滤掉。
        assert!(pid_owned(Some(100), Some(&[100, 90, 80])));
        assert!(
            pid_owned(Some(90), Some(&[100, 90, 80])),
            "父进程也算本实例"
        );
        assert!(
            !pid_owned(Some(200), Some(&[100, 90, 80])),
            "别的实例要滤掉"
        );
        // 行 pid 认不出：宁可多显不可漏显，放行。
        assert!(pid_owned(None, Some(&[100, 90])));
    }
}
