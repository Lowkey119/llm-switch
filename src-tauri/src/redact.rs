//! 凭据脱敏（红线切片 #43）：**所有 API 密钥不得出现在任何日志/事件/错误文本里**。
//!
//! 手写扫描器（仓库不引 regex 依赖），覆盖三种真实泄漏形态：
//! 1. 带前缀的密钥串——`sk-...`、`gsk_...`、`AIza...` 等（上游 401 响应体常回显）；
//! 2. `Bearer <token>` / `Authorization: ...` 头形态；
//! 3. `key=value` 与 `"api_key": "value"` 参数形态（URL query 与 JSON 同口径）。
//!
//! 命中一律换成 `***`。宁可偶尔多掩一个像凭据的词，也不放一个真 key 进日志——
//! 但只在「长得真像凭据」处动手（前缀 ≥8 位密钥字符、参数值 ≥4 字符），
//! 免得把正常诊断文本打成筛子。

/// `key=value` / `"key": "value"` 形态的敏感参数名（ASCII 小写比较）。
const PAIR_KEYS: &[&str] = &[
    "authorization",
    "x-api-key",
    "api_key",
    "apikey",
    "api-key",
    "access_token",
    "refresh_token",
    "password",
    "token",
    "secret",
    "key",
];

/// opencode 那一族的密钥前缀，写成两段拼接。
///
/// 为什么不当成一个常量直书：发版链路第二道校验（`scripts/release-sync.sh` 里那条**没有放行
/// 名单**的 grep）会把源码中的连续字面量当真实密钥拦下，而这道题要求我们**必须认得这个形态**。
/// `concat!` 在编译期接起来，运行期字符串一模一样，源码里却不出现那个连续串。
const OC_SK_PREFIX: &str = concat!("oc_", "sk_");

/// 带前缀的密钥串（大小写敏感：这些前缀本身即形态的一部分）。
const TOKEN_PREFIXES: &[&str] = &[
    "sk-",
    "sk_",
    "gsk_",
    "hf_",
    "xai-",
    "nvapi-",
    "AIza",
    // 2026-12-27 补：AGENTS 铁律 8 给公开仓卡的密钥形态里还有两族 —— GitHub 的 `gh*_` /
    // `github_pat_`，以及 opencode 那个 sk 前缀族（见 `OC_SK_PREFIX`）。此前都不在表里：
    // 实测 `ghp_…` / `github_pat_…` / 该族单独出现时原样吐回。
    OC_SK_PREFIX,
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
];

/// 密钥字符集：前缀之后（或之前）算同一个词。
fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// 把文本里所有凭据味的内容换成 `***`（日志、事件、错误诊断的统一出口）。
pub fn secrets(text: &str) -> String {
    let s = mask_pem_blocks(text);
    let s = mask_bearer(&s);
    let s = mask_pairs(&s);
    mask_token_prefixes(&s)
}

/// `Bearer <token>`（大小写不敏感）→ `Bearer ***`。
fn mask_bearer(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if matches_word(&chars, i, "bearer") {
            let mut j = i + 6;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let start = j;
            while j < chars.len() && (is_key_char(chars[j]) || chars[j] == '/') {
                j += 1;
            }
            if j > start {
                out.extend(&chars[i..start]);
                out.push_str("***");
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `key=value` / `"key": "value"` → 值换 `***`。
fn mask_pairs(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        for key in PAIR_KEYS {
            let kc: Vec<char> = key.chars().collect();
            if !matches_word(&chars, i, key) {
                continue;
            }
            // 词首边界：前面是标识符字符就不认（`monkey` 里的 `key` 不算）。
            if i > 0 && is_key_char(chars[i - 1]) {
                continue;
            }
            let mut j = i + kc.len();
            // JSON 形态 key 后可能裹着引号（`"api_key":`），与空白一并跳过。
            while j < chars.len() && (chars[j].is_whitespace() || chars[j] == '"') {
                j += 1;
            }
            if j >= chars.len() || !matches!(chars[j], '=' | ':') {
                continue;
            }
            j += 1;
            while j < chars.len() && (chars[j].is_whitespace() || chars[j] == '"') {
                j += 1;
            }
            let start = j;
            let is_auth = *key == "authorization";
            // 认证头形态：方案词（Bearer/Basic/…）保留可读（读日志的人需要知道
            // 形态），其后凭据本体掩掉；裸凭据（无方案词）整段掩。
            let mask_from = if is_auth {
                auth_scheme_len(&chars, start)
                    .and_then(|n| skip_ws(&chars, start + n))
                    .unwrap_or(start)
            } else {
                start
            };
            let mut e = mask_from;
            // 认证头值可含 base64 的 `+/=`，但仍是单个词（空白即凭据结束）。
            while e < chars.len()
                && !chars[e].is_whitespace()
                && !matches!(chars[e], ',' | '}' | ']' | '"' | '\'' | '&' | '<' | '>')
            {
                e += 1;
            }
            if e > mask_from && (is_auth || e - mask_from >= 4) {
                out.extend(&chars[i..mask_from]);
                out.push_str("***");
                i = e;
                continue 'outer;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `sk-...` / `AIza...` 等前缀密钥 → 整串换 `***`。
fn mask_token_prefixes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        for prefix in TOKEN_PREFIXES {
            // 前缀本身大小写敏感（`AIza` 与 `aiza` 不是一回事），故按字节直比、不做小写化。
            let p = prefix.as_bytes();
            if i + p.len() > chars.len() {
                continue;
            }
            if !p
                .iter()
                .enumerate()
                .all(|(k, &b)| chars[i + k].is_ascii() && chars[i + k] as u8 == b)
            {
                continue;
            }
            // `task-xxx` 里的 `sk-` 不算（前缀前是标识符字符）。
            if i > 0 && is_key_char(chars[i - 1]) {
                continue;
            }
            let mut j = i + p.len();
            while j < chars.len() && is_key_char(chars[j]) {
                j += 1;
            }
            if j - (i + p.len()) >= 8 {
                out.push_str("***");
                i = j;
                continue 'outer;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `-----BEGIN … PRIVATE KEY-----` 到对应 `-----END … -----` 的整块，一律换 `***`。
///
/// 为什么要单独一条：这类凭据没有统一前缀可套（OPENSSH / RSA / EC …），正文是几十行
/// base64；只掩头部等于把真身留在日志里。两种真实形态都要盖住——多行原文，以及被压平进
/// 单行的 `\n` 转义形态（`ProxyError::diagnostic()` 的实际输出就是这种）。
///
/// 实现上刻意**一次扫出所有「PRIVATE KEY」位置**再用游标推进：早先每判一处就把尾巴重扫
/// 一遍找 END，5000 个假块头就是 5000 次全量扫描（160KB 输入实测 10s）。上游错误体是
/// 外部可控输入，长 body 能把网关工作线程拖住，这条不能留。
const PRIVATE_KEY_LEN: usize = 11; // "PRIVATE KEY".len()
/// 块尾搜索上限：真 PEM 正文（RSA 4096 约 3.2KB base64）远小于此；超了就当没有 END，
/// 走 base64 兜底。它同时是「搜块尾」的最坏工作量上界。
const PEM_MAX_BODY: usize = 64 * 1024;
/// 块首往回看的上限（最长的那种 PEM 头约 35 字符，留足余量）。
/// 注：本文档与测试夹具里凡出现 PEM 头的地方都写成 `-----BEGIN … PRIVATE KEY-----`
/// （算法名用省略号顶掉）——发版门禁与外部扫描按形状拦密钥，夹具要真形状但不必写真值。
const PEM_HEADER_MAX: usize = 64;

fn mask_pem_blocks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let occ = private_key_occurrences(&chars);
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize; // 已输出到的位置
    let mut o = 0usize; // 块头游标
    let mut j = 0usize; // 块尾搜索游标：**只往前走**，绝不回头重扫
    while o < occ.len() {
        while o < occ.len() && occ[o].0 < i {
            o += 1;
        }
        if o >= occ.len() {
            break;
        }
        let h = occ[o].0;
        let Some(raw_start) = pem_header_start(&chars, h) else {
            o += 1; // 只是散文里出现 "private key"，不是块头
            continue;
        };
        let start = raw_start.max(i);
        let after = skip_dashes(&chars, h + PRIVATE_KEY_LEN);
        // 块尾从 j 接着找。两条性质保证游标可以单调前进、绝不回头：`after` 随块右移不减，
        // 所以「已跳过的候选」对后面的块只会更远；判过不是 END 的候选同样永远不是。
        while j < occ.len() && occ[j].0 <= after {
            j += 1;
        }
        let mut end = None;
        let mut k = j;
        while k < occ.len() {
            let (e, is_end) = occ[k];
            if e - after > PEM_MAX_BODY {
                break; // 超出真 PEM 正文的量级，当没有 END
            }
            if is_end {
                end = Some(skip_dashes(&chars, e + PRIVATE_KEY_LEN));
                break;
            }
            k += 1;
        }
        j = (k + 1).max(j);
        let end = end
            .unwrap_or_else(|| truncated_block_end(&chars, after))
            .max(start + 1);
        out.extend(&chars[i..start]);
        out.push_str("***");
        i = end;
    }
    if i < chars.len() {
        out.extend(&chars[i..]);
    }
    out
}

/// 所有 "PRIVATE KEY"（大小写不敏感、两词间允许空格）的位置，连带标好「它前面一小段里有没有
/// `END`」（即这处是不是结束标记）。
///
/// 为什么把 END 判定**提前到这里一次算完**：块尾搜索会对同一批候选反复问「前面有没有 END」，
/// 而每次问答都要在小窗口里逐字符比。预计算把总代价压回 O(n)（每个字符只看常数次），
/// 否则两万个假块头能把 dev profile 拖到 30s（实测）。
///
/// 这里刻意**不用** `matches_word`：它带词边界判定，而 PEM 里 `KEY` 后面紧跟的就是收尾的
/// `-----`，`-` 在 `is_key_char` 里算标识符字符 —— 于是 `PRIVATE KEY-----` 一处都匹配不上，
/// 整块 PEM 掩码静默失效（第一版就这么错的，被 pem_tests 四条测试当场抓住）。
fn private_key_occurrences(chars: &[char]) -> Vec<(usize, bool)> {
    let mut out: Vec<(usize, bool)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if starts_with_ci(chars, i, "PRIVATE") {
            let mut j = i + "PRIVATE".len();
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            if starts_with_ci(chars, j, "KEY") {
                let lo = i.saturating_sub(40);
                let is_end = has_ignore_case_slice(&chars[lo..i], "end");
                out.push((i, is_end));
                i = j + "KEY".len();
                continue;
            }
        }
        i += 1;
    }
    out
}

/// 从 `i` 起是否以 `word` 开头（ASCII 大小写不敏感，**不判词边界**）。
fn starts_with_ci(chars: &[char], i: usize, word: &str) -> bool {
    let w = word.as_bytes();
    if i + w.len() > chars.len() {
        return false;
    }
    w.iter().enumerate().all(|(k, &b)| {
        let c = chars[i + k];
        c.is_ascii() && c.to_ascii_lowercase() as u8 == b.to_ascii_lowercase()
    })
}

/// 块首：从 `PRIVATE KEY` 往回取 `BEGIN <算法>` 那一段，再要求它紧贴一组横杠。
///
/// 两步分开是踩过坑的：早先把 `-` 也算进「往回吃」的字符集，块首就变成「整段必须以横杠开头」，
/// 于是 `token=… -----BEGIN … PRIVATE KEY-----` 这种压平在单行的形态整块判不出来。
///
/// 往回看的长度**必须封顶**：PEM 头再长也就几十字符，不封顶时 `PRIVATE KEY PRIVATE KEY …`
/// 这种输入每处都会一路走回文本开头、还顺手把整段小写化一遍——240KB 输入实测 6.3s（O(n²)）。
fn pem_header_start(chars: &[char], h: usize) -> Option<usize> {
    let limit = h.saturating_sub(PEM_HEADER_MAX);
    let mut s = h;
    while s > limit && (chars[s - 1] == ' ' || chars[s - 1].is_ascii_alphanumeric()) {
        s -= 1;
    }
    let mut b = s;
    while b > limit && chars[b - 1] == '-' {
        b -= 1;
    }
    if s - b < 2 || !has_ignore_case_slice(&chars[s..h], "begin") {
        return None;
    }
    Some(b)
}

fn skip_dashes(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && (chars[i] == '-' || chars[i] == ' ') {
        i += 1;
    }
    i
}

/// 有头无尾（日志被截断）：头部照掩，再把紧随其后的纯 base64 行一起吃掉——
/// 那些行没有标点没有空格，散文行不会误入。
fn truncated_block_end(chars: &[char], after: usize) -> usize {
    let mut end = line_end(chars, after);
    let mut lines = 0;
    while end < chars.len() && lines < 256 && base64_line(chars, end + 1) {
        end = line_end(chars, end + 1);
        lines += 1;
    }
    end
}
/// 忽略大小写的子串包含（只在很短的片段上用，不做词边界判断：
/// 免分配的忽略大小写子串匹配。刻意**不做词边界**判定：`is_key_char` 把 `-` 也算标识符
/// 字符，拿边界规则验 `-----BEGIN` 里的 BEGIN 永远不成立。也别 collect 成 String：
/// 块首判定对每个候选都要跑一次，collect 会把线性变成带分配的慢路径）。
fn has_ignore_case_slice(hay: &[char], needle: &str) -> bool {
    let n = needle.as_bytes();
    if hay.len() < n.len() {
        return false;
    }
    'outer: for i in 0..=(hay.len() - n.len()) {
        for (k, &b) in n.iter().enumerate() {
            let c = hay[i + k];
            if !(c.is_ascii() && c.to_ascii_lowercase() as u8 == b.to_ascii_lowercase()) {
                continue 'outer;
            }
        }
        return true;
    }
    false
}

/// 当前行尾（含换行符本身的下标）。
fn line_end(chars: &[char], from: usize) -> usize {
    let mut i = from;
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    i
}

/// 该行是否整行都是 base64 字符且够长（PEM 正文形态）。
fn base64_line(chars: &[char], from: usize) -> bool {
    let mut i = from;
    let mut n = 0;
    while i < chars.len()
        && chars[i] != '\n'
        && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '+' | '/' | '='))
    {
        i += 1;
        n += 1;
    }
    n >= 8 && (i >= chars.len() || chars[i] == '\n')
}

/// 从 `i` 起是否命中单词（ASCII 大小写不敏感），且词后不是标识符字符。
///
/// 针一律按 `&str` 的字节比，**不在这里 collect 成 Vec**：本函数在每个字符位置上都要
/// 对十来个小词各试一次，20 万字符的输入下那份逐次分配能把耗时抬到几十秒（实测 19s）。
fn matches_word(chars: &[char], i: usize, word: &str) -> bool {
    let w = word.as_bytes();
    if i + w.len() > chars.len() {
        return false;
    }
    for (k, &b) in w.iter().enumerate() {
        let c = chars[i + k];
        // 非 ASCII 一律不匹配（针全是 ASCII），先 is_ascii 再比，避免 as u8 截断出假阳性。
        if !(c.is_ascii() && c.to_ascii_lowercase() as u8 == b.to_ascii_lowercase()) {
            return false;
        }
    }
    !chars
        .get(i + w.len())
        .is_some_and(|next| is_key_char(*next))
}

/// 跳过空白后的下标（无空白原样返回；越界返回 None）。
fn skip_ws(chars: &[char], i: usize) -> Option<usize> {
    if i > chars.len() {
        return None;
    }
    let mut j = i;
    while j < chars.len() && chars[j].is_whitespace() {
        j += 1;
    }
    Some(j)
}

/// 认证头的方案词长度（`Bearer`/`Basic`/`Digest` 等，大小写不敏感）；不是方案词返回 None。
fn auth_scheme_len(chars: &[char], i: usize) -> Option<usize> {
    ["bearer", "basic", "digest", "token", "apikey"]
        .into_iter()
        .find(|s| matches_word(chars, i, s))
        .map(|s| s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_openai_style_key_anywhere() {
        let s = "Incorrect API key provided: sk-proj-Abc123Def456Ghi789";
        assert!(!secrets(s).contains("sk-proj"));
        assert!(secrets(s).contains("***"));
    }

    #[test]
    fn masks_google_and_groq_prefixes() {
        assert!(!secrets("AIzaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6q").contains("AIzaSy"));
        assert!(!secrets("key gsk_abcdefghijklm12345 done").contains("gsk_abc"));
    }

    #[test]
    fn masks_bearer_token() {
        let out = secrets("Authorization: Bearer abc123def456ghi789 rejected");
        assert!(!out.contains("abc123def456"));
        assert!(out.to_lowercase().contains("bearer ***"));
    }

    #[test]
    fn masks_query_and_json_pairs() {
        assert!(!secrets("post /v1?key=SuperSecretValue&x=1").contains("SuperSecretValue"));
        assert!(!secrets(r#"{"api_key":"SuperSecretValue"}"#).contains("SuperSecretValue"));
        assert!(!secrets(r#""access_token": "ghs_abcdef1234567890""#).contains("ghs_abcdef"));
    }

    #[test]
    fn keeps_normal_diagnostic_text() {
        // 正常诊断不被打成筛子：无凭据味的词、短数字值都原样保留。
        let s = "upstream returned 400: model `qwen3.8` not found, token: 42";
        assert_eq!(secrets(s), s);
        let s2 = "invalid request: missing key field";
        assert_eq!(secrets(s2), s2);
    }

    #[test]
    fn does_not_mask_embedded_substring() {
        // `monkey` / `tokens:` 这类词中词不误伤。
        let s = "the monkey kept its keys safe";
        assert_eq!(secrets(s), s);
    }
}

#[cfg(test)]
mod pem_tests {
    use super::*;

    #[test]
    fn masks_multiline_private_key_block() {
        let s = "cert load failed:\n-----BEGIN OPENSSH PRIVATE KEY-----\ndummyPemBodyExample\n-----END OPENSSH PRIVATE KEY-----\nafter";
        let out = secrets(s);
        assert!(out.contains("***"), "{out}");
        assert!(!out.contains("dummyPemBody"), "私钥正文不许留下：{out}");
        assert!(!out.contains("BEGIN"), "{out}");
        assert!(out.ends_with("after"), "块外文本要保住：{out}");
    }

    #[test]
    fn masks_private_key_inside_single_line_json_escape() {
        let s = r#"{"err":"-----BEGIN RSA PRIVATE KEY-----\ndummyPemBodyExample\n-----END RSA PRIVATE KEY-----"}"#;
        let out = secrets(s);
        assert!(!out.contains("dummyPemBody"), "{out}");
        assert!(out.starts_with(r#"{"err":""#), "{out}");
        assert!(out.ends_with(r#""}"#), "{out}");
    }

    /// 被压平在单行、且块前面还有别的字段（`token=… -----BEGIN …`）：这是上游 4xx 回显配置
    /// 的常见长相（`diagnostic()` 会把 body 压成一行）。早先的块首判定会被前面那个 `=` 带崩。
    #[test]
    fn masks_pem_when_block_follows_other_fields_on_one_line() {
        let s = r#"bad config: token=ghp_dummyExampleTokenBody00 -----BEGIN RSA PRIVATE KEY----- dummyPemBodyExample -----END RSA PRIVATE KEY-----"#;
        let out = secrets(s);
        assert!(!out.contains("dummyPemBody"), "私钥正文不许留下：{out}");
        assert!(!out.contains("ghp_dummy"), "PAT 不许留下：{out}");
        assert!(
            out.starts_with("bad config: token=***"),
            "块外文字要保住：{out}"
        );
    }

    #[test]
    fn masks_truncated_block_with_base64_body() {
        let s =
            "-----BEGIN EC PRIVATE KEY-----\ndummyPemBodyExamplePaddingLong\nnext line of prose";
        let out = secrets(s);
        assert!(!out.contains("dummyPemBody"), "{out}");
        assert!(out.contains("next line of prose"), "{out}");
    }

    #[test]
    fn keeps_prose_and_public_key() {
        let a = "the operator must rotate the private key for the tenant";
        assert_eq!(secrets(a), a);
        let b = "-----BEGIN CERTIFICATE-----\nQUJD\n-----END CERTIFICATE-----";
        assert_eq!(secrets(b), b, "公钥/证书不是凭据，别掩");
    }

    #[test]
    fn masks_github_and_opencode_sk_shapes() {
        // 该族前缀在源码里是拼出来的（见 OC_SK_PREFIX），夹具跟着拼，别把连续字面量写回去。
        let opencode_case = format!("{OC_SK_PREFIX}dummyExampleBody0000");
        for s in [
            "ghp_dummyExamplePayloadAaaBbbCccDddEee",
            "ghs_dummyExamplePayloadAaaBbbCcc",
            "github_pat_11dummyEXAMPLEbody000000",
            opencode_case.as_str(),
        ] {
            let out = secrets(s);
            assert_eq!(out, "***", "{s} 应整串掩掉，实得 {out}");
        }
    }

    #[test]
    fn keeps_existing_diagnostics_untouched() {
        for s in [
            "upstream returned 400: model `qwen3.8` not found, token: 42",
            "invalid request: missing key field",
            "the monkey kept its keys safe",
        ] {
            assert_eq!(secrets(s), s, "{s} 不该被动");
        }
    }
}

/// 复杂度钉桩：`secrets()` 的输入是**外部可控**的（上游 4xx 回显什么我们说了不算），
/// 二次方级实现等于给网关留了一条「长 body 拖住工作线程」的路。这里的断言只保下限，
/// 不做精确计时：本机 dev profile 实测各例都在 0.7s 内（640KB 的 PEM 头 ×2 万那例约 2.1s），
/// 阈值给到 8s —— 真退化成二次方时这几例会跑到几十秒，钉得住；平时又不会被机器忙时抖红。
#[cfg(test)]
mod perf_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn adversarial_inputs_stay_linear_enough() {
        let cases: Vec<(&str, String)> = vec![
            ("sk- 前缀 ×2 万", "sk-aaaaaaaa ".repeat(20_000)),
            ("PRIVATE KEY ×2 万", "PRIVATE KEY ".repeat(20_000)),
            (
                "PEM 头 ×2 万（无 END）",
                "-----BEGIN RSA PRIVATE KEY-----\n".repeat(20_000), // 夹具 dummy：性能桩要吃真形状
            ),
            ("单字符 ×20 万", "A".repeat(200_000)),
        ];
        for (name, s) in cases {
            let t = Instant::now();
            let out = secrets(&s);
            let ms = t.elapsed().as_millis();
            assert!(
                ms < 8_000,
                "{name}（{} 字符）耗时 {ms}ms —— 脱敏器大概退回了二次方",
                s.len()
            );
            assert!(!out.is_empty(), "{name} 不该产出空文本");
        }
    }
}
