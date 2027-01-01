//! 访问令牌中间件（P0）。
//!
//! 背景：`server.access_token` 过去只在「客户端接管」时被写进各家客户端配置，
//! **网关侧从未校验**——FAQ 里「非回环监听必须设 token」的承诺形同虚设，
//! `/admin/*`（后端密钥、接管文件读写）、`/console/*`（注入凭据的反代）、
//! `/v1/*` 全部裸奔；配合 `CorsLayer::permissive()`，任意网页都能跨源调用。
//!
//! 口径（2026-10-12 拍板）：
//! * **未设 token**：全开，= 文档里的「open loopback proxy」；但此时必须监听
//!   回环地址，否则 `Config::validate()` 直接拒绝启动。
//! * **设了 token**：除 `GET /health` 与 CORS 预检（浏览器预检不带
//!   Authorization，见 `routes.rs`）外，全路由校验。
//! * **客户端钥匙叠加**（2026-12-09，计划 `docs/plans/archive/2026-12-09-网关客户端自定义钥匙.md`）：
//!   全局令牌与网关客户端钥匙两级凭证，任何一把**启用中**的钥匙与全局 Token 等价进门；
//!   靠钥匙进门的请求留一条 AU200 痕（extra 记钥匙名与**来源 IP**，日志页可按钥匙名筛），
//!   暂停/删除的钥匙即刻拒入。钥匙内容一个字节不落日志，只落名字；
//!   IP 只记地址不记端口（端口每条连接都变，记了会把同一台设备拆成多行），
//!   拿不到对端地址就是 `null`、界面显 `—`，不拿别的凑（法条：无数据一律 —）。
//!
//! 令牌的携带方式——前三种是各客户端 SDK 的习惯，后三种是浏览器侧的通道
//! （`<iframe>` 发不出自定义请求头）：
//! 1. `Authorization: Bearer <token>`（OpenAI / Anthropic / Codex / OpenCode）
//! 2. `x-api-key: <token>`（Anthropic SDK 用 `ANTHROPIC_API_KEY` 时）
//! 3. `x-goog-api-key: <token>`（Gemini 系客户端）
//! 4. `?access_token=`（仅 `/console/*`：控制台 iframe / 新窗口的入口 URL）
//! 5. `Referer` 里的同一份 query（仅 `/console/*`：iframe 内的同源子资源带不出
//!    自定义头，浏览器会把文档 URL 当 Referer 发回来）
//! 6. `llm_switch_console` Cookie（仅 `/console/*`：根页面响应时下发的 HttpOnly
//!    会话，兜底覆盖「SPA pushState 之后 Referer 丢令牌」；第三方 Cookie 被
//!    浏览器拦掉时自动退化到 5）
//! 7. **静态资源免令牌**（仅 `/console/*` 的 GET/HEAD + 静态后缀）：跨站 iframe
//!    里三条浏览器通道全断——第三方 Cookie 被 ITP 拦、WKWebView 对 ES module
//!    取源不发 Referer、子资源又发不出自定义头；而 module 图内部的
//!    `import "./x.js"` 相对说明符带不进 query 令牌（JS 正文改写太危险）。
//!    内容哈希 chunk / 字体 / 图片是惰性 UI 代码（Unsloth Studio 本身 AGPL
//!    开源），放行不泄漏任何凭据与数据；所有数据接口（/api、/admin、协议入口）
//!    照旧严格校验，且请求若带了令牌但不对，依旧拒。
//!
//! 网页版挂载（计划《网页版远程操控》片① 子件 d，审查定案 P11）把上面第 4/5/6 条
//! 浏览器通道从「只在 `/console/*` 生效」扩到网页版自己那一亩三分地，并多发一张
//! **网页会话票** `llm_switch_web`：
//! * 入口沿用现成做法——`/?access_token=<凭证>` 进来一次（与控制台 `buildConsoleUrl`
//!   同一种写法，用户只需记一套）。**不新造登录**：计划 §五 明写「新造登录页等于
//!   重造且两套并存易打结」。
//! * 进门后在**页面响应**上挂一张 `Path=/; HttpOnly; SameSite=Lax` 的票，此后导航、
//!   静态子资源、以及页面对 `/admin/*` 的同源 fetch 都自动带上，钥匙只输这一次。
//! * **CSRF 立场（为什么非 Lax 不可）**：跨站的 fetch/XHR/表单 POST 一律带不上这张票，
//!   只有顶级导航（用户点链接）才带；而本仓所有改状态的动作都是 POST/PUT/DELETE
//!   （routes.rs 的路由表逐条核过：GET 全是只读），于是「别人网页偷着改我配置」
//!   这条路被 Cookie 属性直接堵死。`HttpOnly` 则保证页面脚本读不到票面，
//!   钥匙不因一处 XSS 就外泄。
//! * **豁免范围**：网页挂载**不开**任何静态件免令牌豁免——与控制台通道 7 不同！
//!   那边有硬理由（跨站 iframe 里三条浏览器通道全断，不放行连面板都渲染不出来），
//!   网页版是同源顶层导航、票带得上，没有那个困境；平白开口子只会让未认证请求
//!   摸到静态件版本与能力面（P11 的验收原话）。将来若真要加登录页，它是唯一候选
//!   例外，且要先拍板。

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::sync::Arc;

use super::State as GatewayState;
use crate::types::GatewayKeyRow;

/// 控制台会话 Cookie 名（值就是令牌本身，HttpOnly 挡住页面 JS 读取）。
pub const CONSOLE_COOKIE: &str = "llm_switch_console";
/// 网页版会话 Cookie 名（值同样是「让它进门的那张凭证」）。
///
/// 与控制台那张**分开命名**：两张票的适用范围不同（控制台票只跟 `/console/*` 走，
/// 网页票铺满同源站点），同名会让「哪张票能去哪儿」变成靠约定而不是靠名字，
/// 出问题时只能靠猜。
pub const WEB_COOKIE: &str = "llm_switch_web";

/// 凭据味的 query 键：一律不转发给上游（客户端的 key 只该拿来找我们，
/// 不能被我们带给别人，见 `sanitize_forwarded_query`）。
const CREDENTIAL_QUERY_KEYS: &[&str] = &[
    "key",
    "apikey",
    "api_key",
    "access_token",
    "token",
    "auth",
    "authorization",
    "google_api_key",
    "signature",
    "sig",
];

/// 对端地址 → 只取 IP 字符串（P2 拍板：AU200 留痕加记来源 IP，
/// 「看清哪台设备进过门」靠它；对端地址本就在请求扩展里，只差没记）。
///
/// `ConnectInfo` 由 [`super::server::with_peer`] 注入（`into_make_service_with_connect_info`）。
/// 拿不到就如实回 `None`——例如直接用 `axum::serve` 挂 Router 而没过那层包装的
/// 测试路径，或将来换了服务方式。**不猜、不编、不从 `X-Forwarded-For` 之类头部取**：
/// 自家局域网直连，伪造头只会把归因弄脏。
fn peer_ip(req: &Request) -> Option<String> {
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip().to_string())
}

pub async fn require_token(
    State(st): State<Arc<GatewayState>>,
    mut req: Request,
    next: Next,
) -> Response {
    // 凭证两级：全局令牌 + 网关客户端钥匙（计划 2026-12-09-网关客户端自定义钥匙）。
    // 启用中的钥匙每请求从库读一次：≤20 行本地 SQLite 微秒级，与每请求的 usage
    // 落库同量级；读失败按「无钥匙」处理（fail-closed）——宁可错拒真钥匙，不可漏门。
    let global = st.config.server.token();
    let keys = st.store.enabled_gateway_keys().unwrap_or_default();
    if global.is_none() && keys.is_empty() {
        // 「什么凭证都没设」只在**本机回环**上等于开放代理（文档口径原话就是
        // 「开放回环代理」）。判据必须同时看监听地址，否则有个要命的翻转：
        // 对外监听的网关被人把最后一把钥匙一停，这里就从「拒入」变成「全开」——
        // 守门最该守住的一刻反而把门卸了。启动期 `validate_listen_policy` 早就
        // 拒绝对外监听无凭证启动，运行期没道理比启动期松。
        // 非回环且一把凭证都不剩：落到下面走 401 + AU401 留痕（fail-closed）。
        if crate::config::is_loopback_host(&st.config.server.host) {
            return next.run(req).await;
        }
    }
    // CORS 预检（OPTIONS）不会携带 Authorization，拦了就把浏览器调用全废掉；
    // 预检本身不进业务，真正的请求还会再来一次并被校验。
    if req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    let path = req.uri().path().to_string();
    // /health 是探活端点，只回版本号与 uptime（load balancer、容器健康检查
    // 都靠它，且它不碰任何后端数据）。
    if path == "/health" {
        return next.run(req).await;
    }

    let presented = presented_tokens(&req);
    // 先全局令牌、再逐把钥匙（都按常量时间比对）。记下的不仅是过不过，还有
    // 「拿哪张凭证进来的」：控制台会话 Cookie 要带它，子资源才能自动续上。
    let matched = match_credential(&presented, global, &keys);
    let Some((secret, key_hit)) = matched else {
        // 通道 7：跨站 iframe 的 module 图取源三条凭据通道全断（见模块头），
        // 惰性静态资源在无凭证时放行；带了凭证但不对的不享受此豁免。
        if presented.is_empty() && is_static_console_asset(&req, &path) {
            return next.run(req).await;
        }
        // 401 必须留痕：此前只回 JSON、日志无痕，内嵌页排障时无从分辨
        // 「补丁没跑（打到根路由）」还是「鉴权没过（补丁跑了但没带够凭据）」。
        // 只记方法与路径（不含 query）——凭证一个字节都不落。
        let msg = format!("401 {} {}（凭证缺失或不匹配）", req.method(), path);
        st.log.log(crate::gateway::log::Event {
            level: crate::gateway::log::Level::Warn,
            code: "AU401 auth.reject",
            message: &msg,
            request_id: None,
            backend: None,
            model: None,
            extra: json!({ "method": req.method().as_str(), "path": path }),
        });
        return unauthorized();
    };

    // 进门留痕（可按钥匙筛，计划决策「用量只查不分账」）：靠具名钥匙进门的请求
    // 落一条 Info 日志，extra 记 {"key": 钥匙名}；全局令牌进门的不落——那是主人
    // 自己的总凭证，落了只添噪音不添信息。钥匙内容一个字节不落，只落名字。
    if let Some((kid, kname)) = &key_hit {
        st.store.touch_gateway_key_last_used(*kid);
        let msg = format!("准入 {} {}（钥匙：{kname}）", req.method(), path);
        st.log.log(crate::gateway::log::Event {
            level: crate::gateway::log::Level::Info,
            code: "AU200 auth.key",
            message: &msg,
            request_id: None,
            backend: None,
            model: None,
            // `ip` 拿不到时序列化成 null（Option 的天然行为），界面显 `—`；
            // 钥匙明文照旧一个字节不落，这里只多一个地址。
            extra: json!({ "key": kname, "ip": peer_ip(&req) }),
        });
    }

    // 归属兜底（跨机速率面板片①）：靠具名钥匙进门时，从钥匙名解析 (机器, 代理)
    // 挂一份兜底 Origin。内层 identify_client 的 socket 反查命中会用更准的归属覆写；
    // 落空（远程设备必然落空：lsof 只看得到网关自己那一端）就由这份兜底接手——
    // 远程流量从此不再一律 unknown，远端机器上的速率面板才取得到网关真值。
    // is_none 守卫：已有归属绝不覆写（无论本层在 identify_client 内外，语义一致）。
    if req.extensions().get::<super::origin::Origin>().is_none() {
        if let Some((machine, app)) = key_hit
            .as_ref()
            .and_then(|(_, kname)| super::origin::attribution_from_key_name(kname))
        {
            req.extensions_mut().insert(super::origin::Origin {
                app,
                pid: None,
                tty: String::new(),
                machine,
            });
        }
    }

    // 方法先取出来：`req` 一交给 `next.run` 就被移走，后面判「是不是网页文档」还要用它。
    let method = req.method().clone();
    let mut resp = next.run(req).await;
    if is_console_document(&path) {
        // 控制台根文档请求：下发会话 Cookie（带的是「让它进门的那张凭证」），
        // 子资源后续自动带上（浏览器允许第三方 Cookie 时生效；被拦则靠 Referer 兜底）。
        append_session_cookie(&mut resp, CONSOLE_COOKIE, &secret, "/console");
    } else if is_web_document(&method, &path, &resp) {
        // 网页版：真给出去一张页面（HTML 且 2xx）才发票。此后导航与对 /admin/* 的
        // 同源 fetch 自动带票，钥匙只在进门那一刻输一次。
        append_session_cookie(&mut resp, WEB_COOKIE, &secret, "/");
    }
    resp
}

/// 匹配结果：进门的凭证串 +（若靠客户端钥匙进门）其 (id, 名字)。
type Matched = (String, Option<(i64, String)>);

/// 纯函数比对（好单测）：先全局令牌、再启用中的钥匙逐个试；每项都常量时间
/// 比对——凭证是可枚举的短字符串，按位短路会把正确前缀泄漏给攻击者。
fn match_credential(
    presented: &[String],
    global: Option<&str>,
    keys: &[GatewayKeyRow],
) -> Option<Matched> {
    if let Some(g) = global {
        if let Some(hit) = presented.iter().find(|t| ct_eq(t, g)) {
            return Some((hit.clone(), None));
        }
    }
    presented.iter().find_map(|t| {
        keys.iter()
            .find(|k| ct_eq(t, &k.key))
            .map(|k| (t.clone(), Some((k.id, k.name.clone()))))
    })
}

/// 本次请求上出现过的所有令牌候选（都按不可信处理，逐个做常量时间比对）。
fn presented_tokens(req: &Request) -> Vec<String> {
    let headers = req.headers();
    let mut out: Vec<String> = Vec::new();
    for name in ["authorization", "x-api-key", "x-goog-api-key"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok()) {
            out.push(strip_bearer(v));
        }
    }
    let path = req.uri().path();
    if let Some(q) = req.uri().query() {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            let hit = match &*k {
                // 控制台入口（iframe / 新窗口）与网页版入口（`/?access_token=`）：URL 直达。
                // 两边共用同一个键名是刻意的——用户只需要记一种进门写法。
                "access_token" if is_console_path(path) || is_web_mount(path) => true,
                // Gemini 原生协议自己的凭据位置。
                "key" if path.starts_with("/v1beta/") => true,
                _ => false,
            };
            if hit {
                out.push(v.into_owned());
            }
        }
    }
    if is_console_path(path) {
        if let Some(t) = token_from_referer(req) {
            out.push(t);
        }
        if let Some(t) = cookie_token(headers, CONSOLE_COOKIE) {
            out.push(t);
        }
    }
    // 网页挂载的会话票：**不按路径设限**。票面就是凭证本身，拿到票等于拿到令牌；
    // 再按前缀挑刺只会让前端在某个页面上莫名 401（SPA 的 fetch 是同源请求，
    // 浏览器自动带票，票到不了 /admin/* 就等于没发）。防 CSRF 靠 SameSite=Lax
    // （见模块头），不是靠路径白名单。
    if let Some(t) = cookie_token(headers, WEB_COOKIE) {
        out.push(t);
    }
    // 网页版的同源子资源也能靠 Referer 续上（与控制台通道 5 同理：module 图取源
    // 带不出自定义头，浏览器会把带令牌的文档 URL 当 Referer 发回来）。
    if is_web_mount(path) {
        if let Some(t) = token_from_referer(req) {
            out.push(t);
        }
    }
    out
}

/// 网页挂载面：保留前缀之外的全部路径（网关自己的前端与其静态件）。
///
/// 名单与静态承载**共用** `web::is_reserved_prefix`——各抄一份的话，将来加一个前缀
/// 只改一边，就会出现「鉴权当它是网页、静态承载当它是 API」的裂缝。
fn is_web_mount(path: &str) -> bool {
    !super::web::is_reserved_prefix(path)
}

/// `Bearer xxx` / `xxx` 两种形态（Anthropic 的 `x-api-key` 不带前缀）。
fn strip_bearer(v: &str) -> String {
    let v = v.trim();
    v.strip_prefix("Bearer ")
        .or_else(|| v.strip_prefix("bearer "))
        .unwrap_or(v)
        .trim()
        .to_string()
}

/// iframe / SPA 内的同源子资源：浏览器把文档 URL（带着 `?access_token=`）当
/// Referer 发回来。只认与本次请求同源的 Referer——跨源页面的 query 不算凭据。
fn token_from_referer(req: &Request) -> Option<String> {
    let referer = req.headers().get(header::REFERER)?.to_str().ok()?;
    let url = reqwest::Url::parse(referer).ok()?;
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    if format!("{host}:{port}") != self_authority(req)? {
        return None;
    }
    url.query_pairs()
        .find(|(k, _)| k == "access_token")
        .map(|(_, v)| v.into_owned())
}

/// 请求自己的 authority：HTTP/1.1 在 `Host` 头，HTTP/2 在 `:authority`（即 URI）。
fn self_authority(req: &Request) -> Option<String> {
    if let Some(a) = req.uri().authority() {
        return Some(a.as_str().to_string());
    }
    req.headers()
        .get(header::HOST)?
        .to_str()
        .ok()
        .map(str::to_string)
}

/// 按名字从 Cookie 头里取票。同名出现多份时只认第一份——「挑一个对的」会把
/// 凭证比对变成猜谜，多份同名本身就该当成异常而不是机会。
fn cookie_token(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for value in headers.get_all(header::COOKIE) {
        // 单个头解析失败就跳到下一个头，别让一个坏头拖掉整串票。
        let Ok(text) = value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some(v) = pair.trim().strip_prefix(prefix.as_str()) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// `/console/…` 路径族（含根页面与全部子资源）。
fn is_console_path(path: &str) -> bool {
    path == "/console" || path.starts_with("/console/")
}

/// 惰性静态资源后缀（通道 7 豁免范围）：只收 UI 代码与媒体，**不含** `.json`
/// /`.html`——那两类可能承载运行时数据，必须走令牌。
const STATIC_CONSOLE_EXTS: &[&str] = &[
    ".js",
    ".mjs",
    ".css",
    ".map",
    ".woff",
    ".woff2",
    ".ttf",
    ".otf",
    ".eot",
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".svg",
    ".webp",
    ".ico",
    ".avif",
    ".webmanifest",
];

/// 通道 7 判定：GET/HEAD + `/console/<id>/<子路径>` + 静态后缀。
/// 根文档（`/console/<id>`）与数据接口不在豁免之列。
fn is_static_console_asset(req: &Request, path: &str) -> bool {
    if !matches!(req.method(), &Method::GET | &Method::HEAD) {
        return false;
    }
    let Some(rest) = path.strip_prefix("/console/") else {
        return false;
    };
    // 必须带子路径段（`<id>/assets/x.js`），`/console/<id>` 根文档不算。
    let Some(sub) = rest.split_once('/').map(|(_, s)| s) else {
        return false;
    };
    let lower = sub.rsplit('/').next().unwrap_or(sub).to_ascii_lowercase();
    STATIC_CONSOLE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// `/console/<id>` 根文档（没有后续斜杠段）——只有这里需要下发会话 Cookie。
/// 顺带说明：尾斜杠版本 `matchit` 不匹配（见 `routes.rs` M7 注释），故无须考虑。
fn is_console_document(path: &str) -> bool {
    let rest = match path.strip_prefix("/console/") {
        Some(r) => r,
        None => return false,
    };
    !rest.is_empty() && !rest.contains('/')
}

/// 下发一张会话票。每个属性都是**立场**，不是装饰（审查 P11 ①）：
/// * `HttpOnly`——页面脚本读不到票面，一处 XSS 偷不走钥匙；
/// * `SameSite=Lax`——跨站的 fetch/XHR/表单 POST 一律带不上票（CSRF 的主要防线）；
/// * 不写 `Max-Age`——**会话票**：关掉浏览器即失效，密钥不在磁盘上过夜。
///   要做「记住我」得另拍板（那是把长期凭证落到一台可能共用的机器上）；
/// * `Path`——控制台票限 `/console`（它只服务那条反代），网页票铺满 `/`
///   （SPA 要对 `/admin/*` 发同源 fetch，票到不了那儿就等于没发）。
///
/// 同一响应上已有同名票就不重复下发（幂等：不堆一串 Set-Cookie）。
fn append_session_cookie(resp: &mut Response, name: &str, token: &str, path: &str) {
    let Ok(value) = HeaderValue::from_str(&format!(
        "{name}={token}; Path={path}; HttpOnly; SameSite=Lax"
    )) else {
        return; // 票面含非法头字节：宁可不发，也不发一个坏头出去。
    };
    let prefix = format!("{name}=");
    let already = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|s| s.starts_with(&prefix));
    if !already {
        resp.headers_mut().append(header::SET_COOKIE, value);
    }
}

/// 这一趟是不是「网页版的文档响应」——只有真给出去一张页面时才发票。
///
/// 判据用**响应的 Content-Type** 而不是请求路径：路径判不出静态承载最终给了什么
/// （深链吃壳、缺件 404、未构建 503 全走同一条 fallback），响应类型才是既成事实。
/// 未构建那页是 503，不发票——那一刻没有任何界面可用，发票只会让人以为已经进来了。
fn is_web_document(method: &Method, path: &str, resp: &Response) -> bool {
    if !matches!(method, &Method::GET | &Method::HEAD) || !is_web_mount(path) {
        return false;
    }
    if !resp.status().is_success() {
        return false;
    }
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"))
}

/// 常量时间比较：令牌是可枚举的短字符串，按位短路比较会把正确前缀泄漏给
/// 攻击者（时序侧信道）。
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer realm=\"llm-switch\"")],
        Json(json!({
            "type": "error",
            "error": {
                "type": "authentication_error",
                "message": "缺少或错误的凭证：请带全局访问令牌或任意一把有效的网关钥匙 \
                            （`Authorization: Bearer <凭证>`；Anthropic 也可用 `x-api-key`，\
                            Gemini 可用 `x-goog-api-key`）。已接管的客户端走全局令牌——\
                            刚改动凭证的话，请在设置页重新执行一次客户端接管。"
            }
        })),
    )
        .into_response()
}

/// 剥掉凭据味的 query 再转发给上游：客户端带来的 Gemini `?key=` 是它来找我们
/// 用的凭据，不是给上游的（上游一律用我们登记的 api_key，见 `backends/gemini.rs`）。
/// 返回值带前导 `?` 或为空串，跟原实现的拼接口径一致。
pub fn sanitize_forwarded_query(query: Option<&str>) -> String {
    let Some(q) = query.filter(|q| !q.is_empty()) else {
        return String::new();
    };
    let kept: Vec<(String, String)> = url::form_urlencoded::parse(q.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .filter(|(k, _)| !is_credential_query_key(k))
        .collect();
    if kept.is_empty() {
        return String::new();
    }
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in kept {
        ser.append_pair(&k, &v);
    }
    format!("?{}", ser.finish())
}

fn is_credential_query_key(k: &str) -> bool {
    CREDENTIAL_QUERY_KEYS
        .iter()
        .any(|c| c.eq_ignore_ascii_case(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with_token(token: Option<&str>) -> crate::config::Config {
        let mut cfg = crate::config::Config::default();
        cfg.server.access_token = token.map(str::to_string);
        cfg
    }

    fn request(method: &str, uri: &str, headers: &[(&str, &str)]) -> Request {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        builder.body(axum::body::Body::empty()).unwrap()
    }

    #[test]
    fn constant_time_compare_works() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a"));
    }

    #[test]
    fn bearer_prefix_is_optional_and_case_insensitive() {
        assert_eq!(strip_bearer("Bearer  t1 "), "t1");
        assert_eq!(strip_bearer("bearer t2"), "t2");
        assert_eq!(strip_bearer("t3"), "t3");
    }

    #[test]
    fn token_helper_treats_blank_as_unset() {
        let mut cfg = cfg_with_token(Some("  "));
        assert_eq!(cfg.server.token(), None);
        cfg.server.access_token = Some("s3cret".into());
        assert_eq!(cfg.server.token(), Some("s3cret"));
    }

    #[test]
    fn presented_tokens_covers_the_three_headers() {
        let req = request(
            "POST",
            "/v1/messages",
            &[("authorization", "Bearer t1"), ("x-goog-api-key", "t2")],
        );
        assert_eq!(
            presented_tokens(&req),
            vec!["t1".to_string(), "t2".to_string()]
        );
        // x-api-key 不带 Bearer 前缀。
        let req = request("POST", "/v1/messages", &[("x-api-key", "t3")]);
        assert_eq!(presented_tokens(&req), vec!["t3".to_string()]);
    }

    #[test]
    fn query_token_only_counts_on_its_own_routes() {
        // 控制台：认。
        let req = request("GET", "/console/1?access_token=t1", &[]);
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        // 其它路由：不认（否则任何一处 URL 转发都会把令牌洗进日志）。
        let req = request("GET", "/status?access_token=t1", &[]);
        assert!(presented_tokens(&req).is_empty());
        // Gemini 原生入口的 ?key= 是该协议自己的凭据位置，认。
        let req = request("POST", "/v1beta/models/m:generateContent?key=k1", &[]);
        assert_eq!(presented_tokens(&req), vec!["k1".to_string()]);
    }

    #[test]
    fn static_console_assets_are_exempt_without_token() {
        // 通道 7：跨站 iframe 的 module 图取源（无 Cookie/Referer/头）——惰性静态件放行。
        let req = request("GET", "/console/23/assets/react-WmG6g5jw.js", &[]);
        assert!(is_static_console_asset(
            &req,
            "/console/23/assets/react-WmG6g5jw.js"
        ));
        let req = request("GET", "/console/23/assets/x.woff2", &[]);
        assert!(is_static_console_asset(&req, "/console/23/assets/x.woff2"));
        // 数据面不豁免：API、JSON、根文档、非 GET。
        let req = request("GET", "/console/23/api/status", &[]);
        assert!(!is_static_console_asset(&req, "/console/23/api/status"));
        let req = request("GET", "/console/23/config.json", &[]);
        assert!(!is_static_console_asset(&req, "/console/23/config.json"));
        let req = request("GET", "/console/23", &[]);
        assert!(!is_static_console_asset(&req, "/console/23"));
        let req = request("POST", "/console/23/assets/x.js", &[]);
        assert!(!is_static_console_asset(&req, "/console/23/assets/x.js"));
        // 非控制台路由永不豁免。
        let req = request("GET", "/v1/assets/x.js", &[]);
        assert!(!is_static_console_asset(&req, "/v1/assets/x.js"));
    }

    #[test]
    fn console_subresources_may_authenticate_via_referer() {
        // 同源 Referer：iframe 内的子资源请求（文档 URL 带令牌）。真实请求里
        // HTTP/1.1 必带 Host、HTTP/2 走 :authority，这里按前者摆。
        let req = request(
            "GET",
            "/console/1/assets/app.js",
            &[
                ("referer", "http://127.0.0.1:8787/console/1?access_token=t1"),
                ("host", "127.0.0.1:8787"),
            ],
        );
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        // 跨源 Referer：不认。
        let req = request(
            "GET",
            "/console/1/assets/app.js",
            &[
                ("referer", "http://evil.example/console/1?access_token=t1"),
                ("host", "127.0.0.1:8787"),
            ],
        );
        assert!(presented_tokens(&req).is_empty());
    }

    #[test]
    fn console_cookie_channel() {
        let req = request(
            "GET",
            "/console/1/assets/app.js",
            &[("cookie", "foo=1; llm_switch_console=t1; bar=2")],
        );
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
    }

    #[test]
    fn console_document_detection() {
        assert!(is_console_document("/console/1"));
        assert!(!is_console_document("/console/1/"));
        assert!(!is_console_document("/console/1/assets/app.js"));
        assert!(!is_console_document("/console"));
        assert!(!is_console_document("/status"));
    }

    #[test]
    fn credential_query_params_are_stripped_before_forwarding() {
        // 客户端带来的 key 被剥掉，正常参数按原序保留。
        assert_eq!(
            sanitize_forwarded_query(Some("alt=sse&key=SECRET&prettyPrint=false")),
            "?alt=sse&prettyPrint=false"
        );
        // 全是凭据 → 空串（不带问号）。
        assert_eq!(sanitize_forwarded_query(Some("key=SECRET")), "");
        assert_eq!(sanitize_forwarded_query(None), "");
        assert_eq!(sanitize_forwarded_query(Some("")), "");
        // 大小写与百分号编码都拦得住（%6bey 解码回来就是 key）。
        assert_eq!(sanitize_forwarded_query(Some("KeY=1&%6bey=2")), "");
    }

    /// 监听面硬约束的测试随规则挪到了 `config.rs::listen_policy_requires_credential_off_loopback`
    /// （判定需要知道库里钥匙数，不再住在 auth 里）。这里补两级凭证匹配的单测。
    fn row_key(id: i64, name: &str, key: &str) -> GatewayKeyRow {
        GatewayKeyRow {
            id,
            name: name.into(),
            key: key.into(),
            enabled: true,
            created_at: 0,
            last_used_at: None,
        }
    }

    #[test]
    fn match_credential_prefers_global_then_keys() {
        let keys = vec![
            row_key(7, "书房笔记本", "key-one-abcdefghijkl"),
            row_key(9, "家人手机", "key-two-mnopqrstuv"),
        ];
        // 全局令牌命中：不带钥匙身份
        let m = match_credential(&["s3cret".to_string()], Some("s3cret"), &keys).unwrap();
        assert_eq!(m, ("s3cret".to_string(), None));
        // 客户端钥匙命中：带 (id, 名字)；候选里混着错的也找得到
        let m = match_credential(
            &["junk".to_string(), "key-two-mnopqrstuv".into()],
            Some("s3cret"),
            &keys,
        )
        .unwrap();
        assert_eq!(
            m,
            (
                "key-two-mnopqrstuv".to_string(),
                Some((9, "家人手机".to_string()))
            )
        );
        // 都不中：拒
        assert!(match_credential(&["wrong".to_string()], Some("s3cret"), &keys).is_none());
        // 空候选 / 无凭证
        assert!(match_credential(&[], Some("s3cret"), &keys).is_none());
        assert!(match_credential(&["k".into()], None, &[]).is_none());
        // 只设了钥匙、没设全局令牌：钥匙照样进门
        let m = match_credential(&["key-one-abcdefghijkl".into()], None, &keys).unwrap();
        assert_eq!(
            m,
            (
                "key-one-abcdefghijkl".to_string(),
                Some((7, "书房笔记本".to_string()))
            )
        );
    }

    // ------------------------------------------------- 网页版挂载（子件 d，审查 P11）

    /// 网页挂载面 = 保留前缀的**补集**，且与静态承载共用同一份名单。
    /// 这条钉的是「两处名单不许分叉」：分叉就会出现鉴权当它是网页、静态承载当它是 API。
    #[test]
    fn web_mount_is_exactly_the_complement_of_reserved_prefixes() {
        for p in [
            "/",
            "/observe",
            "/observe/backends",
            "/assets/main-abc123.js",
            "/index.html",
        ] {
            assert!(is_web_mount(p), "{p} 应属网页挂载");
            assert_ne!(
                super::super::web::classify(p),
                super::super::web::Target::Reserved,
                "{p} 在静态承载那边也算保留前缀，两边名单分叉了"
            );
        }
        for p in [
            "/admin",
            "/admin/keys",
            "/v1/models",
            "/v1/chat/completions",
            "/console/1",
            "/health",
            "/status",
        ] {
            assert!(!is_web_mount(p), "{p} 是保留前缀，不该被当成网页挂载");
            assert_eq!(
                super::super::web::classify(p),
                super::super::web::Target::Reserved,
                "{p} 在静态承载那边居然不算保留前缀"
            );
        }
    }

    /// query 通道扩到网页挂载：入口 `/?access_token=` 与深链都认；保留前缀仍不认
    /// （否则任何一处 URL 转发都会把令牌洗进日志，这条是既有口径，不许被新通道冲掉）。
    #[test]
    fn web_entry_via_query_token() {
        let req = request("GET", "/?access_token=t1", &[]);
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        let req = request("GET", "/observe?access_token=t1", &[]);
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        // 保留前缀：不认。
        for p in [
            "/admin/keys?access_token=t1",
            "/status?access_token=t1",
            "/health?access_token=t1",
        ] {
            let req = request("GET", p, &[]);
            assert!(presented_tokens(&req).is_empty(), "{p} 不该认 query 令牌");
        }
    }

    /// 网页会话票**不按路径设限**：SPA 要对 /admin/* 发同源 fetch，票到不了那儿等于没发。
    #[test]
    fn web_ticket_is_not_path_limited() {
        for p in ["/", "/observe", "/admin/backends", "/admin/keys"] {
            let req = request("GET", p, &[("cookie", "llm_switch_web=t1")]);
            assert_eq!(
                presented_tokens(&req),
                vec!["t1".to_string()],
                "{p} 上票没被认"
            );
        }
    }

    /// 两张票各管一段，不许互相串门：控制台票只跟 /console/* 走。
    /// 串门的话，「哪张票能去哪儿」就变成靠约定而不是靠名字了。
    #[test]
    fn the_two_tickets_do_not_cross() {
        // 控制台票 → 网页挂载：不认。
        let req = request("GET", "/observe", &[("cookie", "llm_switch_console=t1")]);
        assert!(presented_tokens(&req).is_empty(), "控制台票漏到网页挂载了");
        // 网页票 → 控制台：认（票面就是凭证本身，等价于出示令牌）。
        let req = request("GET", "/console/1", &[("cookie", "llm_switch_web=t1")]);
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        // 同名多份只认第一份，别把凭证比对变成猜谜。
        let req = request(
            "GET",
            "/",
            &[("cookie", "llm_switch_web=bad; llm_switch_web=t1")],
        );
        assert_eq!(presented_tokens(&req), vec!["bad".to_string()]);
    }

    /// 网页版的同源子资源也能靠 Referer 续上；跨源 Referer 一律不认。
    #[test]
    fn web_subresources_may_authenticate_via_referer() {
        let req = request(
            "GET",
            "/assets/app.js",
            &[
                ("referer", "http://127.0.0.1:8787/?access_token=t1"),
                ("host", "127.0.0.1:8787"),
            ],
        );
        assert_eq!(presented_tokens(&req), vec!["t1".to_string()]);
        let req = request(
            "GET",
            "/assets/app.js",
            &[
                ("referer", "http://evil.example/?access_token=t1"),
                ("host", "127.0.0.1:8787"),
            ],
        );
        assert!(presented_tokens(&req).is_empty(), "跨源 Referer 不算凭据");
    }

    /// 票面属性是立场不是装饰：HttpOnly（XSS 读不到）+ SameSite=Lax（跨站改不了状态）。
    #[test]
    fn session_cookie_attributes_carry_the_stated_stance() {
        let mut resp = axum::http::Response::new(axum::body::Body::empty());
        append_session_cookie(&mut resp, WEB_COOKIE, "t1", "/");
        let set = resp
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(set.len(), 1, "{set:?}");
        for attr in ["llm_switch_web=t1", "Path=/", "HttpOnly", "SameSite=Lax"] {
            assert!(set[0].contains(attr), "票面缺 `{attr}`：{}", set[0]);
        }
        // 幂等：同一响应上已有同名票就不再堆第二张。
        append_session_cookie(&mut resp, WEB_COOKIE, "t1", "/");
        assert_eq!(
            resp.headers()
                .get_all(axum::http::header::SET_COOKIE)
                .iter()
                .count(),
            1,
            "重复下发堆出了多张票"
        );
        // 控制台那张仍限 /console（它的适用范围没变）。
        let mut cresp = axum::http::Response::new(axum::body::Body::empty());
        append_session_cookie(&mut cresp, CONSOLE_COOKIE, "t1", "/console");
        let cset = cresp
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(cset.contains("Path=/console"), "{cset}");
    }

    /// 只有「真给出去一张页面」才发票：HTML + 2xx + GET/HEAD + 非保留前缀。
    /// 未构建那页是 503，不发票——那一刻没有界面可用，发票只会让人以为已经进来了。
    #[test]
    fn web_ticket_is_only_issued_for_real_pages() {
        let html = |code: u16| {
            (
                axum::http::StatusCode::from_u16(code).unwrap(),
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "x",
            )
                .into_response()
        };
        let json = (
            axum::http::StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            "{}",
        )
            .into_response();

        assert!(is_web_document(&Method::GET, "/", &html(200)));
        assert!(is_web_document(&Method::HEAD, "/observe", &html(200)));
        // 非文档响应不发票。
        assert!(!is_web_document(&Method::GET, "/admin/metrics", &json));
        // 非 2xx 不发票（未构建的 503 说明页、缺件 404）。
        assert!(!is_web_document(&Method::GET, "/", &html(503)));
        assert!(!is_web_document(&Method::GET, "/nope.png", &html(404)));
        // 保留前缀不发票（那是 API / 反代的命名空间）。
        assert!(!is_web_document(&Method::GET, "/admin/x", &html(200)));
        assert!(!is_web_document(&Method::GET, "/console/1", &html(200)));
        // 变更类方法不发票。
        assert!(!is_web_document(&Method::POST, "/", &html(200)));
    }
}
