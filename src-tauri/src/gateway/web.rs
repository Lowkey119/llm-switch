//! 网页版静态承载（计划《网页版远程操控》片① 子件 c，2026-12-22）。
//!
//! 资源来自 `build.rs` 内嵌的 `ui/dist` 清单（已排除 `float.html`），
//! 三条写死的设计约束（审查 P10/P11 定案）落在这里：
//!
//! 1. **查表，不拼路径**：命中与否全靠与内嵌清单精确比对，运行期不存在任何
//!    「把用户给的路径接到文件系统上」的代码 —— 目录穿越在构造上不可能。
//!    `classify` 里仍留了一道 `..` 判死，防的是将来有人把查表改成拼接。
//! 2. **保留前缀一律 404 JSON**（`/admin` `/v1` `/console` `/health` `/status`）：
//!    API 打错字必须拿到机器能读的错误，不能拿到一页 HTML；这也是加 fallback
//!    之后唯一的行为红线（原本未命中路由就是 404，语义不许被静态承载改掉）。
//! 3. **dist 缺失如实报 503 + 「网页未构建」**：干净克隆、只装后端的机器都会走到
//!    这里。不假装正常、不回空 200（法条：无数据一律 —，不造假数字）。
//!
//! 挂载方式是 router 的 **fallback**：只在没有任何路由命中时才轮到我们，
//! 因此既有 API、协议入口、`/console/*` 反代全部不受影响。
//!
//! 鉴权口径（本子件**不改**）：静态承载仍在 `auth::require_token` 之后，
//! 所以设了全局令牌/钥匙的部署上，浏览器打首页会先撞 401 —— 那是子件 d
//! （`auth.rs` 网页挂载扩权 + 登录页豁免 + Cookie SameSite=Lax/HttpOnly）的活。
//! 本子件只保证「未设凭证时打得开、设了凭证时如实拒」。

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use super::ApiError;

// build.rs 生成的清单：`WEB_NOT_BUILT` + `WEB_FILES`（rel 路径, 字节）。
// （用 `//` 不用 `///`：宏展开不产文档，doc 注释会吃一条 unused_doc_comments 警告。）
include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

/// 保留前缀：这些命名空间归 API / 协议入口 / 控制台反代，静态承载一律不碰。
const RESERVED: &[&str] = &["/admin", "/v1", "/console", "/health", "/status"];

/// 保留前缀判定（**单一真相**）：`gateway::auth` 判「这条路径是不是网页挂载」也用它。
/// 两处必须共用同一份名单——各写一份的话，将来加一个前缀只改一边，
/// 就会同时踩两个坑：新前缀既能被静态承载吃掉，又被鉴权当成「网页」发会话票。
pub fn is_reserved_prefix(raw: &str) -> bool {
    let normalized = format!("/{}", raw.trim_start_matches('/'));
    RESERVED
        .iter()
        .any(|p| normalized == *p || normalized.starts_with(&format!("{p}/")))
}

/// 一条内嵌资源（`WEB_FILES` 的引用是 `'static`，故可 Copy 出表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    pub rel: &'static str,
    pub mime: &'static str,
    pub bytes: &'static [u8],
}

/// 前端没建成时给浏览器看的那一页。**双语写死在这里而不是走 i18n 词典**：
/// 这页存在的意义就是「前端资源不可用」，此刻没有任何 JS/词典可加载，
/// 只能由后端直出；故中英各一句，不许只留中文（AGENTS §六 的法条精神）。
const NOT_BUILT_HTML: &str = "<!doctype html>\n\
<html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
<title>llm-switch · 网页未构建 / Web UI not built</title></head>\n\
<body style=\"font:16px/1.7 system-ui,sans-serif;margin:3rem auto;max-width:40rem\">\n\
<h1>网页未构建</h1>\n\
<p>这个网关二进制里没有内嵌前端资源，所以打不开界面。这不是服务故障：\n\
接口照常可用（<code>/health</code>、<code>/admin/*</code>、<code>/v1/*</code>）。</p>\n\
<p>要网页版，在源码目录跑：<code>npm --prefix ui run build</code>，然后重新 <code>cargo build</code>。</p>\n\
<hr>\n\
<h2>Web UI not built</h2>\n\
<p>This gateway binary contains no embedded frontend assets, so there is no UI to show.\n\
The API itself is fine (<code>/health</code>, <code>/admin/*</code>, <code>/v1/*</code>).</p>\n\
<p>To build it: <code>npm --prefix ui run build</code>, then <code>cargo build</code> again.</p>\n\
</body></html>\n";

/// 前端资源是否已内嵌（供测试与排障自报状态；不是接口）。
pub fn built() -> bool {
    !WEB_NOT_BUILT
}

/// 内嵌文件数（排障用：0 而 `built()` 为真属不自洽，正常不会出现）。
pub fn asset_count() -> usize {
    WEB_FILES.len()
}

/// 清单里的相对路径（排障与 e2e 用：要验真实资源就得知道真实名字，
/// 哈希名在测试里重算一遍等于把实现抄第二份）。
pub fn rel_paths() -> Vec<&'static str> {
    WEB_FILES.iter().map(|(p, _)| *p).collect()
}

fn lookup(rel: &str) -> Option<Asset> {
    WEB_FILES
        .iter()
        .find(|(p, _)| *p == rel)
        .map(|(p, bytes)| Asset {
            rel: p,
            mime: mime_of(p),
            bytes,
        })
}

/// 后缀 → Content-Type。只覆盖 vite 真会产出的那几类，其余一律 octet-stream
/// （宁可浏览器下载也不猜错类型；猜错会让 `<script type=module>` 被 MIME 检查拦死）。
fn mime_of(rel: &str) -> &'static str {
    let lower = rel.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 缓存口径：`assets/` 下的文件名带内容哈希（改内容必换名）→ 可永久缓存；
/// 其余（尤其 `index.html`）必须 `no-cache`，否则升级后浏览器一直吃旧壳，
/// 用户会看到「更新了却没生效」——那是真会发生的事故，不是假想。
fn cache_control(rel: &str) -> &'static str {
    if rel.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// 一条请求该走哪条路（纯函数，便于单测钉死；不碰 IO、不碰状态）。
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// 保留前缀 → 404 JSON（API 语义不许被静态承载改掉）。
    Reserved,
    /// dist 缺失 → 503 + 如实说明页。
    NotBuilt,
    /// 命中内嵌资源。
    Found(Asset),
    /// 像文件请求（末段带扩展名）却不存在 → 404 JSON，别塞 HTML 壳。
    Missing,
    /// 前端路由深链（末段无扩展名）→ 回 `index.html` 壳，交客户端路由接管。
    Spa,
}

pub fn classify(raw: &str) -> Target {
    classify_with(built(), raw)
}

/// 判定抽成可注入「前端是否已内嵌」的纯函数：`WEB_NOT_BUILT` 是编译期常量，
/// 本机 dist 在就永远测不到未构建分支——而那条分支恰恰藏着最容易被写反的次序
/// （保留前缀必须赢过 NotBuilt）。可注入之后两种状态都能钉死。
fn classify_with(available: bool, raw: &str) -> Target {
    let trimmed = raw.trim_start_matches('/');
    // 目录穿越双保险：查表本就是精确比对（没有「往上走」这条路），
    // 这里再把含 `..` 段的路径直接判死，防的是将来有人改成拼接实现。
    if trimmed.split('/').any(|seg| seg == "..") {
        return Target::Missing;
    }
    if is_reserved_prefix(trimmed) {
        return Target::Reserved;
    }
    // 保留前缀与穿越判定**必须排在「未构建」之前**：前端没建成时，
    // `/admin/打错字` 也必须是机器能读的 404 JSON，而不是给人看的一页 503。
    // 次序写反过一次（写 e2e 时才发现），这条注释就是防止再写反。
    if !available {
        return Target::NotBuilt;
    }
    if let Some(a) = lookup(trimmed) {
        return Target::Found(a);
    }
    if trimmed.is_empty() || trimmed.ends_with('/') {
        if let Some(a) = lookup(&format!("{trimmed}index.html")) {
            return Target::Found(a);
        }
    }
    let last = trimmed.rsplit('/').next().unwrap_or("");
    if last.contains('.') {
        return Target::Missing;
    }
    Target::Spa
}

/// fallback 入口：任何未被路由命中的请求都到这里。
pub async fn serve_any(req: Request) -> Response {
    // 只服务读取语义。其余方法保持加 fallback 之前的行为（未命中 = 404），
    // 别让「POST 一个打错的 API 路径」变成 405 误导排障。
    if !matches!(req.method(), &Method::GET | &Method::HEAD) {
        return not_found(&format!(
            "no route for {} {}",
            req.method(),
            req.uri().path()
        ));
    }
    let path = req.uri().path().to_string();
    let head_only = req.method() == Method::HEAD;

    match classify(&path) {
        Target::Reserved | Target::Missing => not_found(&format!("no route for {path}")),
        Target::NotBuilt => not_built_response(head_only),
        Target::Found(a) => {
            let headers = [
                (header::CONTENT_TYPE, a.mime),
                (header::CACHE_CONTROL, cache_control(a.rel)),
            ];
            if head_only {
                (StatusCode::OK, headers).into_response()
            } else {
                (StatusCode::OK, headers, Body::from(a.bytes)).into_response()
            }
        }
        Target::Spa => match lookup("index.html") {
            Some(a) => (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, a.mime),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                if head_only {
                    Body::empty()
                } else {
                    Body::from(a.bytes)
                },
            )
                .into_response(),
            // 壳都不在（构建清单残缺）：如实 503，不编一个空 200。
            None => not_built_response(head_only),
        },
    }
}

/// 「网页未构建」的 503 响应（HEAD 只回头不出体）。
fn not_built_response(head_only: bool) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        if head_only {
            Body::empty()
        } else {
            Body::from(NOT_BUILT_HTML)
        },
    )
        .into_response()
}

/// 与全仓一致的 JSON 错误形状（`{"error":{"type":…,"message":…}}`）。
fn not_found(msg: &str) -> Response {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", msg).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_covers_what_vite_actually_emits() {
        assert_eq!(mime_of("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            mime_of("assets/index-abc123.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(mime_of("assets/app-def456.css"), "text/css; charset=utf-8");
        assert_eq!(mime_of("a.webp"), "image/webp");
        // 猜不出来的一律 octet-stream：猜错类型会被浏览器 MIME 检查拦死脚本。
        assert_eq!(mime_of("mystery.bin"), "application/octet-stream");
    }

    #[test]
    fn hashed_assets_cache_forever_but_shell_never_caches() {
        assert_eq!(
            cache_control("assets/index-abc123.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control("index.html"), "no-cache");
    }

    #[test]
    fn reserved_prefixes_never_fall_through_to_html() {
        for p in [
            "/admin",
            "/admin/",
            "/admin/backends",
            "/admin/keys/1/rename",
            "/v1/models",
            "/v1/chat/completions",
            "/console",
            "/console/abc",
            "/health",
            "/health/deep",
            "/status",
            "/status/x",
        ] {
            assert_eq!(classify(p), Target::Reserved, "保留前缀漏判: {p}");
        }
    }

    #[test]
    fn traversal_is_dead_on_arrival() {
        // 查表是精确比对，本就不可能往上走；这两条钉的是「将来别改成拼接」。
        for p in ["/../ui/dist/index.html", "/assets/../../etc/passwd", "/.."] {
            assert_eq!(classify(p), Target::Missing, "穿越路径判死失效: {p}");
        }
    }

    #[test]
    fn float_entry_is_not_served_even_if_someone_asks() {
        // build.rs 已把 float.html 排除出清单；这里钉住「网页版摸不到桌面浮窗入口」。
        assert!(
            !WEB_FILES.iter().any(|(p, _)| *p == "float.html"),
            "float.html 不该进网页构建清单"
        );
    }

    /// 次序回归钉（用可注入版本，两种状态都测）：
    /// ① 前端没建成时，保留前缀**仍**必须是 Reserved（404 JSON），不能被 NotBuilt
    ///    抢走 —— 否则 `/admin/打错字` 会给人看一页 503 HTML，排障时既读不懂也
    ///    不像 API 错误；② 穿越判定排在最前，未构建时也判死。
    #[test]
    fn reserved_and_traversal_win_over_not_built() {
        for p in [
            "/admin/keys",
            "/admin/",
            "/v1/models",
            "/console",
            "/health",
            "/status",
        ] {
            assert_eq!(
                classify_with(false, p),
                Target::Reserved,
                "未构建时保留前缀漏判: {p}"
            );
        }
        assert_eq!(
            classify_with(false, "/../etc/passwd"),
            Target::Missing,
            "未构建时穿越也要判死"
        );
        // 未构建 + 非保留路径 → 如实 NotBuilt。
        assert_eq!(classify_with(false, "/"), Target::NotBuilt);
        assert_eq!(classify_with(false, "/observe"), Target::NotBuilt);
        assert_eq!(classify_with(false, "/nope.png"), Target::NotBuilt);
    }

    #[test]
    fn not_built_page_is_honest_and_bilingual() {
        assert!(NOT_BUILT_HTML.contains("网页未构建"));
        assert!(NOT_BUILT_HTML.contains("Web UI not built"));
        assert!(
            NOT_BUILT_HTML.contains("npm --prefix ui run build"),
            "要给出可执行的修法"
        );
    }

    #[test]
    fn built_state_is_self_consistent() {
        if built() {
            assert!(asset_count() > 0, "报建成却一个文件都没内嵌");
            assert!(lookup("index.html").is_some(), "建成时必须有 index.html 壳");
        } else {
            assert_eq!(asset_count(), 0);
            assert_eq!(classify("/"), Target::NotBuilt);
        }
    }

    #[test]
    fn deep_links_get_the_shell_but_missing_files_do_not() {
        if !built() {
            return; // dist 不在（干净克隆 / 门禁先于 ui build）：整站都是 NotBuilt
        }
        // 前端路由深链（末段无扩展名）→ 回壳，刷新不 404。
        assert_eq!(classify("/observe"), Target::Spa);
        assert_eq!(classify("/backends/deep/link"), Target::Spa);
        // 末段带扩展名却不存在的资源 → 404，别把 HTML 塞给要图片的人。
        assert_eq!(classify("/nope.png"), Target::Missing);
        assert_eq!(classify("/favicon.ico"), Target::Missing);
        // 根路径与带尾斜杠都吃壳。
        assert!(matches!(classify("/"), Target::Found(_)), "根路径必须吃壳");
        // 目录形态（尾斜杠、末段为空）也归深链处理：回壳比 404 更好解释。
        assert_eq!(classify("/assets/"), Target::Spa);
    }
}
