//! Prometheus 文本 exposition 出口（计划 B 片⑤：「指标同时输出标准前缀」）。
//!
//! 为什么：三台机器各跑各的，「在 92 上看曲线」最省力的路，是让现成的
//! Prometheus / Grafana 直接来抓我们。本模块把 [`MetricsSnapshot`] 与缓存统计
//! 渲染成 Prometheus 文本格式（v0.0.4），指标名统一 `llm_switch_` 前缀、遵循
//! Prometheus 命名约定（counter 用 `_total`、比率用 `_ratio`、时长用 `_ms`、
//! 速率用 `_per_second`）。
//!
//! 口径（与 `/admin/metrics` 的 JSON 出口同源，只是换了 exposition 格式）：
//! - **只读、无新鉴权面**：挂在既有 `require_token` 门后（routes.rs 注册 `/metrics`），
//!   抓取方带令牌即可，不新增任何豁免。
//! - **`series`（逐秒原始点）不导出**：Prometheus 靠抓取自建时间序列，把逐秒桶
//!   再吐一遍既冗余又非惯例；曲线由抓取侧随时间累积。
//! - **无样本就省略**：TTFT 分位数没有样本时（None）不输出该行，不拿 0 冒充实测
//!   （法条：无数据一律 —，不造假数字）。
//! - **指标名用自有前缀 `llm_switch_`**：本仓是网关、不是 vLLM，指标语义与 vLLM
//!   对不上，硬套 `vllm:` 名会误导看板；「标准」体现在 exposition 格式与命名约定，
//!   现成 Prometheus/Grafana 零配置可抓。前缀取舍已记 `docs/plans/待用户确认.md`。
//! - HELP 文案用英文：这是被抓取侧（Prometheus/Grafana）消费的机器面元数据，
//!   随大流；代码注释与文档仍中文。

use super::metrics::MetricsSnapshot;
use serde_json::Value;

/// Prometheus 文本格式的 Content-Type（`version=0.0.4` 是现行规范版本）。
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// 指标名统一前缀（自有命名空间）。
const PREFIX: &str = "llm_switch";

/// 把快照 + 缓存统计渲染成 Prometheus 文本（v0.0.4）。
///
/// `cache` 是 `routes::cache_stats_json` 的输出（与 JSON 出口同一份数据）。
pub fn render(snap: &MetricsSnapshot, cache: &Value) -> String {
    let mut out = String::new();
    render_core(&mut out, snap);
    render_cache(&mut out, cache);
    render_media(&mut out, snap);
    out
}

/// 一个 gauge 指标族：HELP + TYPE + 单行样本。
fn gauge(out: &mut String, name: &str, help: &str, value: f64) {
    out.push_str(&format!("# HELP {PREFIX}_{name} {help}\n"));
    out.push_str(&format!("# TYPE {PREFIX}_{name} gauge\n"));
    out.push_str(&format!("{PREFIX}_{name} {}\n", fmt_num(value)));
}

/// 一个 counter 指标族：HELP + TYPE + 单行样本。
fn counter(out: &mut String, name: &str, help: &str, value: f64) {
    out.push_str(&format!("# HELP {PREFIX}_{name} {help}\n"));
    out.push_str(&format!("# TYPE {PREFIX}_{name} counter\n"));
    out.push_str(&format!("{PREFIX}_{name} {}\n", fmt_num(value)));
}

/// 数值格式化：整数值不带小数点，其余用最短可回读表示；避免科学计数法。
fn fmt_num(v: f64) -> String {
    if v.is_finite() && v == v.trunc() && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn render_core(out: &mut String, s: &MetricsSnapshot) {
    gauge(
        out,
        "requests_per_second",
        "Requests completed per second over the sliding window.",
        s.rps,
    );
    gauge(
        out,
        "errors_per_second",
        "Failed requests per second over the sliding window.",
        s.errors_per_s,
    );
    gauge(
        out,
        "tokens_per_second",
        "Output tokens generated per second over the sliding window.",
        s.tokens_per_s,
    );
    gauge(
        out,
        "error_ratio",
        "Fraction of failed requests over the sliding window (0..1).",
        s.error_rate,
    );
    gauge(
        out,
        "ewma_requests_per_second",
        "Exponentially weighted moving average of request rate.",
        s.ewma_rps,
    );
    gauge(
        out,
        "ewma_tokens_per_second",
        "Exponentially weighted moving average of output token rate.",
        s.ewma_tokens_per_s,
    );
    gauge(
        out,
        "active_streams",
        "Streams currently in flight (not yet completed).",
        s.active_streams as f64,
    );
    gauge(
        out,
        "window_seconds",
        "Length of the sliding rate window in seconds.",
        s.window_secs as f64,
    );
    if let Some(v) = s.ttft_p50_ms {
        gauge(
            out,
            "time_to_first_token_ms_p50",
            "Time to first token, P50, in milliseconds.",
            v as f64,
        );
    }
    if let Some(v) = s.ttft_p95_ms {
        gauge(
            out,
            "time_to_first_token_ms_p95",
            "Time to first token, P95, in milliseconds.",
            v as f64,
        );
    }
}

fn render_cache(out: &mut String, c: &Value) {
    if let Some(v) = c.get("hits").and_then(|x| x.as_u64()) {
        counter(
            out,
            "cache_hits_total",
            "Cache hits (cumulative).",
            v as f64,
        );
    }
    if let Some(v) = c.get("misses").and_then(|x| x.as_u64()) {
        counter(
            out,
            "cache_misses_total",
            "Cache misses (cumulative).",
            v as f64,
        );
    }
    if let Some(v) = c.get("hit_rate").and_then(|x| x.as_f64()) {
        gauge(out, "cache_hit_ratio", "Cache hit ratio (0..1).", v);
    }
    if let Some(v) = c.get("saved_input_tokens").and_then(|x| x.as_u64()) {
        counter(
            out,
            "cache_saved_input_tokens_total",
            "Input tokens saved by cache (cumulative).",
            v as f64,
        );
    }
    if let Some(v) = c.get("saved_output_tokens").and_then(|x| x.as_u64()) {
        counter(
            out,
            "cache_saved_output_tokens_total",
            "Output tokens saved by cache (cumulative).",
            v as f64,
        );
    }
    if let Some(v) = c.get("entries").and_then(|x| x.as_u64()) {
        gauge(
            out,
            "cache_entries",
            "Current number of cache entries.",
            v as f64,
        );
    }
    if let Some(v) = c.get("memory_bytes").and_then(|x| x.as_u64()) {
        gauge(
            out,
            "cache_memory_bytes",
            "Memory used by the cache in bytes.",
            v as f64,
        );
    }
}

fn render_media(out: &mut String, s: &MetricsSnapshot) {
    if s.media.is_empty() {
        return;
    }
    out.push_str(&format!(
        "# HELP {PREFIX}_media_requests_total Media requests by kind (cumulative).\n"
    ));
    out.push_str(&format!("# TYPE {PREFIX}_media_requests_total counter\n"));
    for m in &s.media {
        out.push_str(&format!(
            "{PREFIX}_media_requests_total{{kind=\"{}\"}} {}\n",
            escape_label(&m.kind),
            m.reqs
        ));
    }
    out.push_str(&format!(
        "# HELP {PREFIX}_media_errors_total Media errors by kind (cumulative).\n"
    ));
    out.push_str(&format!("# TYPE {PREFIX}_media_errors_total counter\n"));
    for m in &s.media {
        out.push_str(&format!(
            "{PREFIX}_media_errors_total{{kind=\"{}\"}} {}\n",
            escape_label(&m.kind),
            m.errs
        ));
    }
    let with_avg: Vec<_> = s
        .media
        .iter()
        .filter(|m| m.avg_duration_ms.is_some())
        .collect();
    if !with_avg.is_empty() {
        out.push_str(&format!("# HELP {PREFIX}_media_avg_duration_ms Average duration of successful media requests by kind, in milliseconds.\n"));
        out.push_str(&format!("# TYPE {PREFIX}_media_avg_duration_ms gauge\n"));
        for m in with_avg {
            out.push_str(&format!(
                "{PREFIX}_media_avg_duration_ms{{kind=\"{}\"}} {}\n",
                escape_label(&m.kind),
                m.avg_duration_ms.unwrap_or(0)
            ));
        }
    }
}

/// Prometheus 标签值转义：反斜杠、双引号、换行。
fn escape_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::metrics::{MediaMetrics, MetricsSnapshot};
    use serde_json::json;

    fn snap() -> MetricsSnapshot {
        MetricsSnapshot {
            window_secs: 300,
            rps: 2.5,
            errors_per_s: 0.0,
            tokens_per_s: 40.0,
            error_rate: 0.0,
            ttft_p50_ms: Some(120),
            ttft_p95_ms: None,
            ewma_rps: 2.0,
            ewma_tokens_per_s: 38.0,
            active_streams: 3,
            series: vec![],
            media: vec![
                MediaMetrics {
                    kind: "image".into(),
                    reqs: 5,
                    errs: 1,
                    avg_duration_ms: Some(800),
                },
                MediaMetrics {
                    kind: "tts".into(),
                    reqs: 2,
                    errs: 0,
                    avg_duration_ms: None,
                },
            ],
        }
    }

    #[test]
    fn renders_core_gauges_and_omits_missing_percentile() {
        let text = render(&snap(), &json!({}));
        assert!(text.contains("# TYPE llm_switch_requests_per_second gauge"));
        assert!(text.contains("llm_switch_requests_per_second 2.5"));
        assert!(text.contains("llm_switch_tokens_per_second 40"));
        assert!(text.contains("llm_switch_active_streams 3"));
        // P50 有样本 → 输出；P95 无样本 → 不输出（不拿 0 冒充实测）。
        assert!(text.contains("llm_switch_time_to_first_token_ms_p50 120"));
        assert!(!text.contains("time_to_first_token_ms_p95"));
    }

    #[test]
    fn renders_cache_and_media_with_labels() {
        let cache = json!({
            "hits": 10, "misses": 2, "hit_rate": 0.8333,
            "saved_input_tokens": 100, "saved_output_tokens": 50,
            "entries": 7, "memory_bytes": 4096
        });
        let text = render(&snap(), &cache);
        assert!(text.contains("# TYPE llm_switch_cache_hits_total counter"));
        assert!(text.contains("llm_switch_cache_hits_total 10"));
        assert!(text.contains("llm_switch_cache_hit_ratio"));
        assert!(text.contains("llm_switch_cache_memory_bytes 4096"));
        // media 带 kind 标签
        assert!(text.contains("llm_switch_media_requests_total{kind=\"image\"} 5"));
        assert!(text.contains("llm_switch_media_errors_total{kind=\"image\"} 1"));
        assert!(text.contains("llm_switch_media_avg_duration_ms{kind=\"image\"} 800"));
        // tts 无成功样本 → 不输出 avg_duration_ms 行
        assert!(!text.contains("llm_switch_media_avg_duration_ms{kind=\"tts\"}"));
    }

    #[test]
    fn empty_media_emits_no_media_family() {
        let mut s = snap();
        s.media.clear();
        let text = render(&s, &json!({}));
        assert!(!text.contains("media_requests_total"));
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(escape_label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
