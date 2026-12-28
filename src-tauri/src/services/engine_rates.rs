//! 引擎原生速率（主计划 §9 / 切片 11）：速率显示的数据源改为引擎自己的上报，
//! 网关侧的字节估算展示退役（校准机制本身保留——用量页还吃它）。
//!
//! - **halogen**：`halctl::status` 带回的 `/metrics` Prometheus 计数器（与 halogen
//!   面板同源）。`llamacpp:*_total` 是累计量，两次采样差分才得瞬时速率；计数器
//!   回退（引擎重启）时如实报 null，不拿假速率糊脸。
//! - **mlx**（11234 那台 mlx-serve，独立引擎，与 omlx 无关）：直接 HTTP 拉后端
//!   `base_url` 根上的 `/metrics`，`mlx_serve`/`vllm` 计数器差分。分母**优先引擎自报的
//!   相位耗时累计**（`request_prefill_time_seconds_sum` / `request_decode_time_seconds_sum`，
//!   2026-12-22 在 79:11234 实测都在），该侧没结算才退墙钟——一个速率的分子分母必须
//!   量同一件事，恒用墙钟会把 decode 与空闲时间算进预填分母（见 fix 文档同条）。
//!   「累计 + live」两段相加保证单调（请求收尾时 live 并入 total，单看 live 会回退）。
//! - **TTL 缓存**：监控页（3s）与浮窗/速率线（1s）共享同一份快照，halogen 的
//!   SSH 往返每个 TTL 至多一次；mlx 按后端各自 TTL。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::HalctlCfg;
use crate::services::halctl::{self, Channel};

/// 快照共享 TTL（多消费者合流，见模块头）。
const TTL: Duration = Duration::from_millis(2000);

/// halogen 计数器采样点（差分基线）。全 f64，Prometheus 原样。
/// `at` 是采样时刻：引擎秒数计数器不推进但 token 在动时拿墙钟兜底（见 hal_rates）。
#[derive(Clone, Copy, Debug)]
struct HalSample {
    prompt_tokens: f64,
    prompt_secs: f64,
    pred_tokens: f64,
    pred_secs: f64,
    at: Instant,
}

impl HalSample {
    fn from_metrics(m: &HashMap<String, f64>) -> Self {
        let g = |k: &str| m.get(k).copied().unwrap_or(0.0);
        Self {
            prompt_tokens: g("llamacpp:prompt_tokens_total"),
            prompt_secs: g("llamacpp:prompt_seconds_total"),
            pred_tokens: g("llamacpp:tokens_predicted_total"),
            pred_secs: g("llamacpp:tokens_predicted_seconds_total"),
            at: Instant::now(),
        }
    }
}

/// 两次采样差分 →（prefill, decode）瞬时 tok/s。
/// 计数器回退（引擎重启）→ 两个都 null；没出新 token → 0（不是没数）。
/// 引擎秒数不推进但 token 在动（有的引擎只在请求收尾才累计时间）→ 拿墙钟兜底：
/// Δtoken/墙钟 是真实平均速率，模型在输出却报 0.0 比这更误导。
fn hal_rates(prev: &HalSample, cur: &HalSample) -> (Option<f64>, Option<f64>) {
    let wall = cur.at.duration_since(prev.at).as_secs_f64().max(0.001);
    let one = |dt: f64, dsec: f64| -> Option<f64> {
        if dt < 0.0 || dsec < 0.0 {
            return None; // 计数器回退：基线作废
        }
        if dt <= 0.0 {
            return Some(0.0); // 没出新 token 就是 0，不是没数
        }
        let denom = if dsec > 0.0 { dsec } else { wall };
        Some(dt / denom)
    };
    (
        one(
            cur.prompt_tokens - prev.prompt_tokens,
            cur.prompt_secs - prev.prompt_secs,
        ),
        one(
            cur.pred_tokens - prev.pred_tokens,
            cur.pred_secs - prev.pred_secs,
        ),
    )
}

/// 由 halctl::status 结果构造 halogen 视图；`prev` 是上轮采样（差分基线）。
fn halogen_view(status: &Value, prev: Option<HalSample>) -> (Value, HalSample) {
    let m: HashMap<String, f64> = status["metrics"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
                .collect()
        })
        .unwrap_or_default();
    let cur = HalSample::from_metrics(&m);
    let (pf, dec) = match prev {
        Some(p) => hal_rates(&p, &cur),
        None => (None, None), // 首轮没有基线：如实 null
    };
    let g = |k: &str| m.get(k).copied();
    (
        json!({
            "ok": true,
            "running": status["running"].as_bool().unwrap_or(false),
            "prefill_tps": pf,
            "decode_tps": dec,
            "processing": g("llamacpp:requests_processing"),
            "deferred": g("llamacpp:requests_deferred"),
            "kv_ratio": g("llamacpp:kv_cache_usage_ratio"),
            "kv_tokens": g("llamacpp:kv_cache_tokens"),
        }),
        cur,
    )
}

/// mlx-serve 计数器采样点（差分基线）。
///
/// 分母有两个来源，**优先引擎自报的本相位耗时**（`pre_secs`/`gen_secs`）：一个速率的
/// 分子分母必须量同一件事，而 token 计数与相位耗时直方图同侧同锚（都在请求收尾累加）。
/// 墙钟只是直方图缺位或该侧尚未结算时的退路——它会把非本相位的时间也算进分母，
/// 速率被稀释（旧实现恒用墙钟，见 fix:prefill-rate-counts-cached-tokens）。
/// `prefill`/`gen` 都是「累计 + live」两段和：live 是未结算的在飞部分，
/// 收尾并入 total，和值单调；单看任一段都会在请求边界回退。
#[derive(Clone, Copy, Debug)]
struct MlxSample {
    prefill: f64,
    gen: f64,
    /// 引擎自报的预填耗时累计秒（`request_prefill_time_seconds_sum`）。
    pre_secs: f64,
    /// 引擎自报的解码耗时累计秒（`request_decode_time_seconds_sum`）。
    gen_secs: f64,
    at: Instant,
}

/// Prometheus 文本里取一个裸指标值（`name value` 行，忽略带标签行）。
fn prom_f64(text: &str, name: &str) -> Option<f64> {
    text.lines().find_map(|l| {
        l.strip_prefix(name)
            .filter(|r| r.starts_with(' '))
            .and_then(|r| r.trim().parse::<f64>().ok())
    })
}

/// 按给定名字依次试（不同引擎前缀不同名，语义同一个量），一个都没有 → None。
fn prom_any(text: &str, names: &[&str]) -> Option<f64> {
    names.iter().find_map(|n| prom_f64(text, n))
}

/// mlx-serve `/metrics` 文本 → 采样点；没有 `mlx_serve` 计数器族 → None（不是这号引擎）。
fn mlx_sample(text: &str) -> Option<MlxSample> {
    // 分子只取 `mlx_serve:prefill_tokens_total`（**只计真正前向的 token**，即 prompt − cached）。
    // 绝不换成 `vllm:prompt_tokens_total`——那个把每个提示词 token 都记账，含从缓存恢复的部分，
    // 现网 79 的实测：prompt 151734442 = 前向 1443201 + 缓存恢复 150291241（差 100 倍）。
    let pf = prom_f64(text, "mlx_serve:prefill_tokens_total")?;
    let pf_live = prom_f64(text, "mlx_serve:prefill_tokens_live").unwrap_or(0.0);
    let gen = prom_f64(text, "vllm:generation_tokens_total")?;
    let gen_live = prom_f64(text, "mlx_serve:generation_tokens_live").unwrap_or(0.0);
    // 分母：引擎自报的相位耗时累计（2026-12-22 在 79:11234 实测两族都在，vllm: 前缀）。
    // 缺失不算「不是这号引擎」——那时 mlx_rates 退回墙钟并在该处标明口径退化。
    let pre_secs = prom_any(
        text,
        &[
            "vllm:request_prefill_time_seconds_sum",
            "mlx_serve:prefill_time_seconds_sum",
        ],
    )
    .unwrap_or(0.0);
    let gen_secs = prom_any(
        text,
        &[
            "vllm:request_decode_time_seconds_sum",
            "mlx_serve:decode_time_seconds_sum",
        ],
    )
    .unwrap_or(0.0);
    Some(MlxSample {
        prefill: pf + pf_live,
        gen: gen + gen_live,
        pre_secs,
        gen_secs,
        at: Instant::now(),
    })
}

/// 两次采样差分 →（prefill, decode）瞬时 tok/s。
/// 分母优先引擎自报的本相位耗时累计；该侧没推进（工作还没结算）才退墙钟。
/// 任一侧计数器回退（引擎重启）→ 两条都 null；没出新 token → 0（不是没数）。
fn mlx_rates(prev: &MlxSample, cur: &MlxSample) -> (Option<f64>, Option<f64>) {
    let wall = cur.at.duration_since(prev.at).as_secs_f64().max(0.001);
    // 四个单调量任一倒退都作废整对基线：只作废一侧会让另一侧留着半新半旧的参照系。
    let rewound = |now: f64, was: f64| now < was;
    if rewound(cur.prefill, prev.prefill)
        || rewound(cur.gen, prev.gen)
        || rewound(cur.pre_secs, prev.pre_secs)
        || rewound(cur.gen_secs, prev.gen_secs)
    {
        return (None, None);
    }
    let one = |dt: f64, dsec: f64| -> Option<f64> {
        if dt <= 0.0 {
            return Some(0.0); // 没出新 token 就是 0，不是没数
        }
        // 引擎秒数推进了就用它（分子分母同源）；没推进说明这段工作的时间尚未结算，
        // 退墙钟——会被非本相位时间稀释，但比报 0 或 null 更有参考性（沿用旧口径的动机）。
        let denom = if dsec > 0.0 { dsec } else { wall };
        Some(dt / denom.max(0.001))
    };
    (
        one(cur.prefill - prev.prefill, cur.pre_secs - prev.pre_secs),
        one(cur.gen - prev.gen, cur.gen_secs - prev.gen_secs),
    )
}

/// 后端 `base_url`（常带 `/v1` 路径）→ 引擎 `/metrics` 根地址。
pub fn metrics_url(base_url: &str) -> Option<String> {
    let b = base_url.trim();
    let scheme = if b.starts_with("https://") {
        "https"
    } else if b.starts_with("http://") {
        "http"
    } else {
        return None;
    };
    let host = b[scheme.len() + 3..]
        .split('/')
        .next()
        .filter(|h| !h.is_empty())?;
    Some(format!("{scheme}://{host}/metrics"))
}

/// 单例状态（挂在 `State.engine_rates`）：halogen 差分基线 + TTL 快照缓存。
#[derive(Default)]
pub struct EngineRates {
    inner: Mutex<Inner>,
    /// 刷新串行锁：两个消费者（监控页 3s / 浮窗 1s）同时撞 TTL 过期时，
    /// 并发 SSH 会互相把差分基线切成半秒小窗口，dt=0 的噪声 0.0 被缓存糊屏。
    /// 拿锁后双检缓存，后来者直接吃现成快照。
    refresh_lock: tokio::sync::Mutex<()>,
}

/// mlx 每后端一份：差分基线 + 各自的 TTL 快照。
#[derive(Default)]
struct MlxSlot {
    prev: Option<MlxSample>,
    snap: Option<(Instant, Value)>,
}

#[derive(Default)]
struct Inner {
    hal_prev: Option<HalSample>,
    hal_cached: Option<(Instant, Value)>,
    mlx: HashMap<String, MlxSlot>,
}

impl EngineRates {
    pub fn new() -> Self {
        Self::default()
    }

    /// 聚合快照 `{ halogen: {...}, mlx: { <后端名>: {...} } }`；TTL 内直接回缓存。
    /// `ch` 为 None 表示本机没配 halogen 通道（halogen 视图如实 ok:false）；
    /// `mlx` 是 (后端名, metrics URL) 候选清单——只探调用方关心的后端，不广撒网。
    pub async fn snapshot(
        &self,
        ctl: &HalctlCfg,
        ch: Option<&'static Channel>,
        mlx: &[(String, String)],
    ) -> Value {
        let hal = self.halogen_snapshot(ctl, ch).await;
        let mlx_v = self.mlx_snapshot(mlx).await;
        json!({ "halogen": hal, "mlx": mlx_v })
    }

    async fn halogen_snapshot(&self, ctl: &HalctlCfg, ch: Option<&'static Channel>) -> Value {
        if let Some((at, v)) = self
            .inner
            .lock()
            .expect("engine_rates lock")
            .hal_cached
            .as_ref()
        {
            if at.elapsed() < TTL {
                return v.clone();
            }
        }
        // 刷新串行化：拿锁后双检——排队期间别人已经刷新的直接吃现成快照，
        // 否则两次刷新会互相把差分基线切成半秒窗口，dt=0 的假 0 被缓存糊屏。
        let _refresh = self.refresh_lock.lock().await;
        if let Some((at, v)) = self
            .inner
            .lock()
            .expect("engine_rates lock")
            .hal_cached
            .as_ref()
        {
            if at.elapsed() < TTL {
                return v.clone();
            }
        }
        let hal = match ch {
            Some(ch) => match halctl::status(ctl, ch).await {
                Ok(s) => {
                    let mut g = self.inner.lock().expect("engine_rates lock");
                    let (v, cur) = halogen_view(&s, g.hal_prev);
                    g.hal_prev = Some(cur);
                    v
                }
                Err(e) => json!({ "ok": false, "error": e }),
            },
            None => json!({ "ok": false, "error": "halogen 通道未配置" }),
        };
        self.inner.lock().expect("engine_rates lock").hal_cached =
            Some((Instant::now(), hal.clone()));
        hal
    }

    /// mlx 各后端独立 TTL；拉取失败/没计数器 → ok:false（调用方退回校准值）。
    async fn mlx_snapshot(&self, mlx: &[(String, String)]) -> Value {
        let mut out = serde_json::Map::new();
        for (name, url) in mlx {
            let fresh = self
                .inner
                .lock()
                .expect("engine_rates lock")
                .mlx
                .get(name)
                .and_then(|s| s.snap.as_ref())
                .filter(|(at, _)| at.elapsed() < TTL)
                .map(|(_, v)| v.clone());
            if let Some(v) = fresh {
                out.insert(name.clone(), v);
                continue;
            }
            let v = match reqwest::Client::new()
                .get(url)
                .timeout(Duration::from_millis(1500))
                .send()
                .await
            {
                Ok(r) => match r.text().await {
                    Ok(text) => match mlx_sample(&text) {
                        Some(cur) => {
                            let mut g = self.inner.lock().expect("engine_rates lock");
                            let slot = g.mlx.entry(name.clone()).or_default();
                            let (pf, dec) = match slot.prev {
                                Some(p) => mlx_rates(&p, &cur),
                                None => (None, None), // 首轮没基线：如实 null
                            };
                            slot.prev = Some(cur);
                            json!({
                                "ok": true,
                                "running": true,
                                "prefill_tps": pf,
                                "decode_tps": dec,
                                "processing": prom_f64(&text, "vllm:num_requests_running"),
                                "deferred": prom_f64(&text, "vllm:num_requests_waiting"),
                            })
                        }
                        None => {
                            json!({ "ok": false, "error": "metrics 里没有 mlx_serve 计数器族" })
                        }
                    },
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                },
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            };
            self.inner
                .lock()
                .expect("engine_rates lock")
                .mlx
                .entry(name.clone())
                .or_default()
                .snap = Some((Instant::now(), v.clone()));
            out.insert(name.clone(), v);
        }
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(pf_t: f64, pf_s: f64, dec_t: f64, dec_s: f64) -> Value {
        json!({
            "running": true,
            "metrics": {
                "llamacpp:prompt_tokens_total": pf_t,
                "llamacpp:prompt_seconds_total": pf_s,
                "llamacpp:tokens_predicted_total": dec_t,
                "llamacpp:tokens_predicted_seconds_total": dec_s,
                "llamacpp:requests_processing": 2.0,
                "llamacpp:kv_cache_usage_ratio": 0.4,
            }
        })
    }

    #[test]
    fn hal_rates_diffs_counters() {
        let prev = HalSample {
            prompt_tokens: 1000.0,
            prompt_secs: 1.0,
            pred_tokens: 50.0,
            pred_secs: 2.0,
            at: Instant::now(),
        };
        let cur = HalSample {
            prompt_tokens: 3000.0,
            prompt_secs: 2.0,
            pred_tokens: 70.0,
            pred_secs: 4.0,
            at: Instant::now(),
        };
        let (pf, dec) = hal_rates(&prev, &cur);
        assert_eq!(pf, Some(2000.0)); // Δ2000 tok / Δ1s
        assert_eq!(dec, Some(10.0)); // Δ20 tok / Δ2s
    }

    #[test]
    fn hal_rates_idle_is_zero_and_reset_is_null() {
        let prev = HalSample {
            prompt_tokens: 100.0,
            prompt_secs: 1.0,
            pred_tokens: 10.0,
            pred_secs: 1.0,
            at: Instant::now(),
        };
        // 空闲：计数没动 → 0（不是没数）。
        let (pf, dec) = hal_rates(&prev, &prev);
        assert_eq!(pf, Some(0.0));
        assert_eq!(dec, Some(0.0));
        // 引擎重启（计数器回退）→ 基线作废。
        let after_restart = HalSample {
            prompt_tokens: 5.0,
            prompt_secs: 0.1,
            pred_tokens: 1.0,
            pred_secs: 0.1,
            at: Instant::now(),
        };
        let (pf, dec) = hal_rates(&prev, &after_restart);
        assert_eq!(pf, None);
        assert_eq!(dec, None);
    }

    /// 用户实报「模型在输出但速率线 0.0」：引擎秒数计数器只在请求收尾才累计时，
    /// 解码中 Δtoken>0 而 Δsec=0——旧口径直接报 0，现在拿墙钟兜底出真实平均速率。
    #[test]
    fn hal_rates_wall_clock_fallback_when_engine_secs_frozen() {
        let prev = HalSample {
            prompt_tokens: 0.0,
            prompt_secs: 0.0,
            pred_tokens: 100.0,
            pred_secs: 0.0,
            at: Instant::now(),
        };
        let cur = HalSample {
            pred_tokens: 160.0,
            ..prev
        };
        // 同一瞬间（duration≈0 → 钳到 1ms）：60 tok / ≥0.001s，必须 > 0 而不是 0。
        let (_, dec) = hal_rates(&prev, &cur);
        assert!(dec.unwrap() > 0.0, "token 在动就不许报 0：{dec:?}");
    }

    #[test]
    fn halogen_view_first_round_has_no_rates() {
        let (v, cur) = halogen_view(&metrics(100.0, 1.0, 10.0, 1.0), None);
        assert_eq!(v["ok"], true);
        assert_eq!(v["running"], true);
        assert!(
            v["prefill_tps"].is_null(),
            "首轮没基线必须报 null，不许编速率"
        );
        assert_eq!(v["processing"], 2.0);
        assert_eq!(cur.prompt_tokens, 100.0);
        // 第二轮差分。
        let (v2, _) = halogen_view(&metrics(300.0, 2.0, 30.0, 3.0), Some(cur));
        assert_eq!(v2["prefill_tps"], 200.0);
        assert_eq!(v2["decode_tps"], 10.0);
    }

    #[test]
    fn mlx_sample_requires_mlx_counters_and_sums_live() {
        let text = "mlx_serve:prefill_tokens_total 100\n\
                    mlx_serve:prefill_tokens_live 20\n\
                    vllm:generation_tokens_total 5\n\
                    mlx_serve:generation_tokens_live 3\n\
                    vllm:prompt_tokens_total 999999\n";
        let s = mlx_sample(text).unwrap();
        assert_eq!(s.prefill, 120.0);
        assert_eq!(s.gen, 8.0);
        // 没有 mlx_serve 族 → 不是这号引擎。
        assert!(mlx_sample("vllm:generation_tokens_total 1\n").is_none());
    }

    #[test]
    fn mlx_rates_wall_diff_zero_and_reset() {
        let prev = MlxSample {
            prefill: 100.0,
            gen: 50.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now(),
        };
        // 空闲 → 0（不是没数）；重启回退 → null。
        let (pf, dec) = mlx_rates(&prev, &prev);
        assert_eq!(pf, Some(0.0));
        assert_eq!(dec, Some(0.0));
        let back = MlxSample {
            prefill: 1.0,
            gen: 1.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now(),
        };
        let (pf, dec) = mlx_rates(&prev, &back);
        assert_eq!(pf, None);
        assert_eq!(dec, None);
        // 出 token 必有正速率（墙钟下限 1ms）。
        let cur = MlxSample {
            prefill: 160.0,
            gen: 70.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now(),
        };
        assert!(mlx_rates(&prev, &cur).1.unwrap() > 0.0);
    }

    /// 现网 79:11234 的 `/metrics` 实测形状（2026-12-22 只读抓取，逐行照抄关键项）：
    /// 分子用的是 `mlx_serve:prefill_tokens_total`（只计前向），而 `vllm:prompt_tokens_total`
    /// 把缓存恢复也记进去——两者差 100 倍，取错分子就是参考实现踩过的 10.6× 超报同族坑。
    #[test]
    fn mlx_numerator_is_forwarded_tokens_not_billed_prompt() {
        let text = "mlx_serve:prefill_tokens_total 1443201\n\
                    mlx_serve:prefix_cache_tokens_total 150291241\n\
                    vllm:prompt_tokens_total 151734442\n\
                    vllm:generation_tokens_total 937158\n\
                    mlx_serve:prefill_tokens_live 0\n\
                    mlx_serve:generation_tokens_live 937158\n";
        let s = mlx_sample(text).unwrap();
        assert_eq!(
            s.prefill, 1443201.0,
            "分子必须是前向 token，不是账单 prompt"
        );
        assert_eq!(s.gen, 1874316.0, "gen = 累计 + live 两段和");
        // 不变式（参考实现同时在单测与集成测试里断言）：前向 + 缓存恢复 == 账单 prompt。
        assert_eq!(1443201.0 + 150291241.0, 151734442.0);
    }

    /// 分母同源：引擎秒数推进时用 Δtoken/Δ秒，**不是** Δtoken/墙钟。
    /// 60 秒的窗口里只花了 2 秒预填——用墙钟会把 1000 tok/s 读成 16.7 tok/s（稀释 60 倍）。
    #[test]
    fn mlx_prefill_denominator_is_engine_phase_seconds() {
        let prev = MlxSample {
            prefill: 0.0,
            gen: 0.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now() - Duration::from_secs(60),
        };
        let cur = MlxSample {
            prefill: 1000.0,
            gen: 500.0,
            pre_secs: 2.0,
            gen_secs: 10.0,
            at: Instant::now(),
        };
        let (pf, dec) = mlx_rates(&prev, &cur);
        assert!((pf.unwrap() - 500.0).abs() < 1e-6, "预填 = 1000 tok ÷ 2 秒");
        assert!((dec.unwrap() - 50.0).abs() < 1e-6, "解码 = 500 tok ÷ 10 秒");
    }

    /// 引擎相位耗时缺位（老版本引擎 / 直方图被关掉）→ 退墙钟，行为与旧实现一致，
    /// 不许因为拿不到秒数就报 null 或 0（那会让看板在长预填期间一片死寂）。
    #[test]
    fn mlx_falls_back_to_wall_clock_without_engine_phase_seconds() {
        let text = "mlx_serve:prefill_tokens_total 100\n\
                    vllm:generation_tokens_total 10\n";
        let base = mlx_sample(text).unwrap();
        assert_eq!(base.pre_secs, 0.0);
        assert_eq!(base.gen_secs, 0.0);
        let prev = MlxSample {
            prefill: 0.0,
            gen: 0.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now() - Duration::from_millis(500),
        };
        let cur = MlxSample {
            prefill: 100.0,
            gen: 10.0,
            pre_secs: 0.0,
            gen_secs: 0.0,
            at: Instant::now(),
        };
        let (pf, dec) = mlx_rates(&prev, &cur);
        assert!(
            pf.unwrap() > 0.0 && dec.unwrap() > 0.0,
            "墙钟兜底仍出正速率"
        );
    }

    /// 相位耗时计数器倒退（引擎重启/换模型）也要整对作废——只作废 token 侧会留下
    /// 半新半旧的时间参照系，算出来的速率既不是旧的也不是新的。
    #[test]
    fn mlx_phase_seconds_rewind_invalidates_both_rates() {
        let prev = MlxSample {
            prefill: 100.0,
            gen: 50.0,
            pre_secs: 10.0,
            gen_secs: 20.0,
            at: Instant::now(),
        };
        let cur = MlxSample {
            prefill: 200.0,
            gen: 80.0,
            pre_secs: 4.0,
            gen_secs: 30.0,
            at: Instant::now(),
        };
        let (pf, dec) = mlx_rates(&prev, &cur);
        assert_eq!(pf, None);
        assert_eq!(dec, None);
    }

    /// 直方图的 `_sum` 行必须能被 `prom_f64` 取到（裸值行、名字后跟空格）；
    /// 带 `{le=...}` 标签的桶行不能被误当成总量。
    #[test]
    fn mlx_reads_histogram_sum_not_bucket_lines() {
        let text = "vllm:request_prefill_time_seconds_bucket{le=\"0.5\"} 348\n\
                    vllm:request_prefill_time_seconds_sum 4170.309280082\n\
                    vllm:request_decode_time_seconds_sum 16556.117424223\n";
        assert_eq!(
            prom_f64(text, "vllm:request_prefill_time_seconds_sum"),
            Some(4170.309280082)
        );
        assert_eq!(
            prom_any(
                text,
                &[
                    "vllm:nonexistent_sum",
                    "vllm:request_prefill_time_seconds_sum"
                ]
            ),
            Some(4170.309280082)
        );
        assert_eq!(
            prom_f64(text, "vllm:request_prefill_time_seconds_bucket"),
            None
        );
    }

    #[test]
    fn metrics_url_strips_path() {
        assert_eq!(
            metrics_url("http://192.168.31.79:11234/v1").as_deref(),
            Some("http://192.168.31.79:11234/metrics")
        );
        assert_eq!(
            metrics_url("https://a.b/multi/path").as_deref(),
            Some("https://a.b/metrics")
        );
        assert_eq!(metrics_url("ftp://x/y"), None);
        assert_eq!(metrics_url("http://"), None);
    }
}
