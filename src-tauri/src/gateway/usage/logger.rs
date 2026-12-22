//! Thin writer turning a finished (or failed) proxy exchange into a
//! `UsageRecord` row. Deliberately dumb: pricing/costs land in a later slice.

use super::parser::{EngineTimings, TokenUsage};
use crate::store::Store;
use crate::types::{now_ms, UsageRecord};
use uuid::Uuid;

/// Everything a completed exchange contributes to the usage ledger.
#[derive(Debug, Clone, Default)]
pub struct UsageContext {
    pub backend: String,
    pub model: String,
    pub entry_protocol: String,
    pub stream: bool,
    pub status: i64,
    pub ok: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    /// JSON array of prior failed attempts (retry trajectory).
    pub retry_trace: Option<String>,
    /// Measured decode speed (stream: out_tokens / (last−first content)).
    pub decode_tps: Option<f64>,
    /// 实测 decode 跨度毫秒（首字→末字，与 `decode_tps` 同源）；
    /// 「按模型 tok/s」的分母（None = 没锚点，不入成对样本）。
    pub decode_span_ms: Option<u64>,
    /// Tokens are estimates (upstream reported no usage).
    pub estimated: bool,
    /// Estimated output tokens when `usage` is absent (paired with `estimated`).
    pub estimated_output: Option<i64>,
    /// 本请求输入 token 的字节启发式估算（M12-C1；0 = 未知，也是 prefill 速率的兜底分子）。
    pub est_input_tokens: u64,
    /// 纠偏键：挂号槽看到的模型名（与浮窗行同源）；None = 无槽（如缓存回放），退回 `model`。
    pub rate_model: Option<String>,
    /// 请求块字节（prefill 纠偏样本的分母；0 = 没测量，不喂样）。
    pub req_bytes: u64,
    /// 响应流字节（decode 纠偏样本的分母；非流式恒 0 —— 封装不同不与流式混池）。
    pub resp_bytes: u64,
    /// 封口 prefill 毫秒（发送起始 → decode 首字）；None = 没锚点，不记速率样本。
    pub prefill_ms: Option<u64>,
    /// 响应缓存口径（M5.5）：`hit` | `miss` | `bypass:<reason>`；未启用时为 None。
    pub cache_status: Option<String>,
    /// 发起方代理名（`origin` 从 socket 反查）；认不出为 None。
    pub client: Option<String>,
    /// llama.cpp 引擎自测计时（timings 块）；None = 上游不是 llama.cpp 系或没带。
    /// 喂引擎真值速率环（并行参照系，不改用户敲定的线口径公式）。
    pub timings: Option<super::parser::EngineTimings>,
    /// 媒体计量（11c）：生成图像张数；None = 非媒体行或取不到（UI 显示 —）。
    pub media_images: Option<i64>,
    /// 媒体计量（11c）：音频秒数；None = 非媒体行或取不到（—）。
    pub media_seconds: Option<f64>,
}

/// Persist one exchange. `usage` may be `None` when the upstream never
/// reported tokens (failed calls, usage-less streams) — the row is still
/// written so request counts stay honest.
pub fn record(
    store: &Store,
    metrics: Option<&crate::gateway::metrics::Metrics>,
    ctx: &UsageContext,
    usage: Option<&TokenUsage>,
) {
    // 速率聚合与用量落库同一漏斗：一处喂数，两处口径天然一致。
    if let Some(m) = metrics {
        let out_tokens = usage.map(|u| u.output_tokens as u64).unwrap_or(0);
        m.on_completion(ctx.ok, ctx.ttft_ms, out_tokens);
        // 按模型的第二套桶（M12-B）：同一处喂数，两处口径天然一致。
        // decode 跨度随行：模型 tok/s 用 Σtoken ÷ Σ跨度算，除以桶数会把
        // 「刚起步只有 1 个桶」的第一次完成放大成整个请求的输出量。
        // 键必须用挂号别名（与在飞槽、纠偏键同源）：ctx.model 是上游回报的真实 id，
        // 用它记账会让同一模型在流量卡上裂成「在飞行=别名 + 完成行=上游id」两行。
        let key = ctx.rate_model.as_deref().unwrap_or(&ctx.model);
        m.on_model_completion(
            key,
            &ctx.backend,
            ctx.ok,
            ctx.ttft_ms,
            out_tokens,
            ctx.decode_span_ms,
        );
        // 纠偏样本（**分模型、分后端**）：真报 token 与实测字节成对喂样，
        // 离谱比值与零值由 note_* 内部丢弃，这里只管送对键、送对字节。
        if ctx.ok {
            // prefill：上游真报输入 ÷ 请求块字节。
            if ctx.req_bytes > 0 {
                if let Some(u) = usage.filter(|u| u.input_tokens > 0) {
                    m.note_pre_coeff(&ctx.backend, key, ctx.req_bytes, u.input_tokens as u64);
                }
            }
            // decode：上游真报输出 ÷ 响应流字节（只有流式才有响应流测量）。
            if ctx.resp_bytes > 0 {
                if let Some(u) = usage.filter(|u| u.output_tokens > 0) {
                    m.note_dec_coeff(&ctx.backend, key, ctx.resp_bytes, u.output_tokens as u64);
                }
            }
            // 封口 prefill 速率样本：**先要真值，再谈估算**
            // （fix:prefill-rate-counts-cached-tokens · 法条见 docs/观测口径.md）。
            // ① 引擎自测 timings——llama.cpp 的 `prompt_n` 天生不含缓存命中，就是前向口径；
            // ② usage 前向 token（`input_tokens − cache_read_tokens`）÷ 预填毫秒；
            // ③ 两者都拿不到时**故意什么都不喂**：上界估算（req_bytes × 系数 ÷ ms）的分子
            //    含缓存恢复的 token，现网 97.73% 的输入是缓存恢复，喂进基准会让「超 P99
            //    三倍」的离群标记自我印证、永远不响（旧口径正是如此，见 fix 文档）。
            //    宁可基准空着（界面不标离群），也不要一个被污染的基准。
            if let Some(ms) = ctx.prefill_ms.filter(|ms| *ms > 0) {
                if let Some(tps) = sealed_prefill_tps(ctx.timings.as_ref(), usage, ms) {
                    m.note_prefill_rate(&ctx.backend, key, tps);
                }
            }
            // 引擎真值速率（llama.cpp timings）：与系数派生速率并排的参照系，
            // 只喂环、不改上面任何线口径公式。
            if let Some(t) = ctx.timings {
                m.note_engine_rates(&ctx.backend, key, t.prefill_tps(), t.decode_tps());
            }
        }
    }
    let request_id = usage
        .and_then(|u| u.message_id.as_ref())
        .map(|mid| format!("session:{mid}"))
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let row = UsageRecord {
        request_id,
        ts: now_ms(),
        backend: Some(ctx.backend.clone()),
        model: Some(
            usage
                .and_then(|u| u.model.as_deref())
                .unwrap_or(&ctx.model)
                .to_string(),
        ),
        entry_protocol: Some(ctx.entry_protocol.clone()),
        client: ctx.client.clone(),
        status: ctx.status,
        ok: ctx.ok,
        stream: ctx.stream,
        ttft_ms: ctx.ttft_ms,
        duration_ms: ctx.duration_ms,
        input_tokens: usage.map(|u| u.input_tokens as i64).unwrap_or(0),
        output_tokens: usage
            .map(|u| u.output_tokens as i64)
            .or(ctx.estimated_output)
            .unwrap_or(0),
        cache_read_tokens: usage.map(|u| u.cache_read_tokens as i64).unwrap_or(0),
        cache_creation_tokens: usage.map(|u| u.cache_creation_tokens as i64).unwrap_or(0),
        decode_tps: ctx.decode_tps,
        estimated: ctx.estimated,
        cache_status: ctx.cache_status.clone(),
        retry_trace: ctx.retry_trace.clone(),
        error: ctx.error.clone(),
        media_images: ctx.media_images,
        media_seconds: ctx.media_seconds,
    };

    if let Err(e) = store.record_usage(&row) {
        tracing::warn!(target: "llm_switch::usage", error = %e, "failed to record usage row");
    }
}

/// 封口 prefill **真值**速率（tok/s）：引擎自测优先，其次 usage 前向 token；
/// 两者都拿不到 → `None`，调用方据此**不喂离群基准**（理由见 `record` 内注释）。
///
/// 抽成纯函数是为了能单测钉住优先级——这条口径是本仓吃过的亏：分子含缓存恢复的
/// token 时，速率会虚高一到两个数量级（现网 97.73% 的输入 token 是缓存恢复）。
pub fn sealed_prefill_tps(
    timings: Option<&EngineTimings>,
    usage: Option<&TokenUsage>,
    prefill_ms: u64,
) -> Option<f64> {
    timings.and_then(|t| t.prefill_tps()).or_else(|| {
        usage.and_then(|u| {
            crate::gateway::rates::prefill_rate_forwarded(
                u.input_tokens as u64,
                u.cache_read_tokens as u64,
                prefill_ms,
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::usage::parser::EngineTimings;

    fn usage(input: u32, cached: u32) -> TokenUsage {
        TokenUsage {
            input_tokens: input,
            output_tokens: 10,
            cache_read_tokens: cached,
            cache_creation_tokens: 0,
            model: None,
            message_id: None,
        }
    }

    fn timings(prompt_n: u64, cache_n: u64, prompt_ms: f64) -> EngineTimings {
        EngineTimings {
            cache_n,
            prompt_n,
            prompt_ms,
            predicted_n: 0,
            predicted_ms: 0.0,
        }
    }

    /// 优先级①：引擎自测 timings。llama.cpp 的 `prompt_n` 不含缓存命中，
    /// 所以 1000 前向 / 500ms = 2000 tok/s，**不是**把 cache_n 加回去算。
    #[test]
    fn engine_timings_win_and_exclude_cache() {
        let t = timings(1000, 90_000, 500.0);
        let tps = sealed_prefill_tps(Some(&t), Some(&usage(91_000, 90_000)), 500).unwrap();
        assert!(
            (tps - 2000.0).abs() < 1e-6,
            "引擎口径 = prompt_n ÷ prompt_ms"
        );
    }

    /// 优先级②：没有 timings 就用 usage 的前向 token（输入 − 缓存恢复）。
    #[test]
    fn falls_back_to_usage_forwarded_tokens() {
        let tps = sealed_prefill_tps(None, Some(&usage(100_000, 97_730)), 470).unwrap();
        assert!((tps - 2270.0 * 1000.0 / 470.0).abs() < 1e-6);
    }

    /// 全命中缓存 / 上游没回 usage → None（调用方不喂基准，界面不标离群）。
    /// 关键：**不许**退回上界估算把基准污染回去。
    #[test]
    fn no_truth_means_no_baseline_sample() {
        assert_eq!(
            sealed_prefill_tps(None, Some(&usage(1000, 1000)), 500),
            None
        );
        assert_eq!(
            sealed_prefill_tps(None, None, 500),
            None,
            "没 usage 也没 timings"
        );
        assert_eq!(sealed_prefill_tps(None, Some(&usage(0, 0)), 500), None);
    }

    /// timings 存在但预填侧数据不全（prompt_ms 为 0）→ 让位给 usage 真值，
    /// 而不是拿半成品算出一个 0 或 inf。
    #[test]
    fn incomplete_timings_yield_to_usage() {
        let t = timings(1000, 0, 0.0);
        let tps = sealed_prefill_tps(Some(&t), Some(&usage(2000, 1000)), 500).unwrap();
        assert!((tps - 2000.0).abs() < 1e-6, "usage 前向 1000 tok ÷ 500ms");
    }
}
