//! 跨机代理扫描器（计划 2026-12-28-跨机代理接管与同步 D4 / 片③）。
//!
//! 每台机器一轮 SSH（常量脚本，stdin 喂给远端 `sh -s`）：
//! ① 探测八端配置目录存在性 + PATH 上可执行名（`config_present` / `bin_present`
//!    两列分开记：配置目录在 ≠ 代理已装）；
//! ② 读回各端配置文件（base64）→ 镜像进临时 home → 本地现成 `evaluate_one` 评测
//!    （铁律 3：不重写一套远端评测）；92 这类手工配置端点指向本网关且键齐全即
//!    `managed`，键未齐或格式不对如实报 `pending` / `error`；
//! ③ 写入 `machine_agents` 台账并 diff：新增 / 消失 / 漂移各记一条运行日志。
//!
//! 扫描是独立 tokio 任务（不挂 maintenance::tick：一次卡住的 SSH 会拖慢健康灯），
//! 间隔读 settings `machines.scan_interval_secs`（默认 300，0=关）。
//! 「纳管」是显式意图标记（`adopted` 列，跨轮保留），真写回远端在片④⑤。

use crate::gateway::log::{Event, Level};
use crate::gateway::State;
use crate::takeover::{self, ClientApp, Endpoint, Selection, TakeoverEnv};
use crate::types::MachineAgentRow;
use base64::Engine as _;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// 扫描间隔（秒）：0 = 关闭定时扫描。手动扫描不受它限制。
pub const SCAN_INTERVAL_SETTING: &str = "machines.scan_interval_secs";
pub const DEFAULT_SCAN_INTERVAL_SECS: u64 = 300;
/// 漂移自动修复（计划 2026-12-28-跨机 D4/片⑦）：扫描发现受管端漂移（MC103）后，
/// 是否自动投一条远端同步意图拉回。默认开（拍板 1「直接放开修改权限」）；
/// 关 = 只记漂移事件不拉回。Foreign 守卫（非我方部署的配置改动）跨机照旧生效，
/// 自动修复只拉回受管端，不碰用户手改的非接管端。
pub const AUTO_REPAIR_SETTING: &str = "machines.auto_repair";
const SSH_TIMEOUT: Duration = Duration::from_secs(40);

/// 整轮扫描串行（读回→评测→台账落盘全程持锁），手动与定时扫描不交错。
static SCAN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 远端探测脚本（编译期常量，零插值）。输出协议逐行三列 TSV：
/// `D\t<app>\t<0|1>` 配置目录；`B\t<app>\t<0|1>` PATH 可执行；`F\t<镜像相对路径>\t<base64>`。
/// 镜像路径一律按本地评测器认的规范布局（`$HOME` 下的默认目录），远端环境变量覆盖
/// 只影响去哪儿读，不影响写到临时 home 的哪儿（否则本地 evaluate 找不到）。
const PROBE_SCRIPT: &str = r#"H="$HOME"
emit_d() { if [ -d "$2" ]; then printf 'D\t%s\t1\n' "$1"; else printf 'D\t%s\t0\n' "$1"; fi; }
emit_b() { if command -v "$2" >/dev/null 2>&1; then printf 'B\t%s\t1\n' "$1"; else printf 'B\t%s\t0\n' "$1"; fi; }
emit_f() {
  if [ -f "$2" ]; then
    printf 'F\t%s\t' "$1"
    base64 < "$2" 2>/dev/null | tr -d '\n'
    printf '\n'
  fi
}
CL="${CLAUDE_CONFIG_DIR:-$H/.claude}"
CX="${CODEX_HOME:-$H/.codex}"
XD="${XDG_CONFIG_HOME:-$H/.config}"
PI="${PI_CODING_AGENT_DIR:-$H/.pi/agent}"
CB="${CODEBUDDY_CONFIG_DIR:-$H/.codebuddy}"
DS="${DSH_HOME:-$H/.dsh}"
emit_d claude "$CL"; emit_b claude claude; emit_f .claude/settings.json "$CL/settings.json"
emit_d codex "$CX"; emit_b codex codex; emit_f .codex/config.toml "$CX/config.toml"
emit_d opencode "$XD/opencode"; emit_b opencode opencode; emit_f .config/opencode/opencode.json "$XD/opencode/opencode.json"
emit_d deveco "$XD/deveco"; emit_b deveco deveco; emit_f .config/deveco/deveco.jsonc "$XD/deveco/deveco.jsonc"
emit_d gemini "$H/.gemini"; emit_b gemini gemini; emit_f .gemini/.env "$H/.gemini/.env"; emit_f .gemini/settings.json "$H/.gemini/settings.json"
emit_d pi "$PI"; emit_b pi pi; emit_f .pi/agent/models.json "$PI/models.json"
emit_d codebuddy "$CB"; emit_b codebuddy codebuddy; emit_f .codebuddy/models.json "$CB/models.json"; emit_f .codebuddy/settings.json "$CB/settings.json"
emit_d dsh "$DS"; emit_b dsh dsh; emit_f .dsh/.credentials.yaml "$DS/.credentials.yaml"
if [ -d "$DS/profiles" ]; then
  for p in "$DS"/profiles/*/cordis.patch.yml; do
    [ -f "$p" ] || continue
    n=$(basename "$(dirname "$p")")
    printf 'F\t.dsh/profiles/%s/cordis.patch.yml\t' "$n"
    base64 < "$p" 2>/dev/null | tr -d '\n'
    printf '\n'
  done
fi
"#;

/// 远端一轮探测的解析结果。
#[derive(Debug, Default)]
struct Probe {
    dirs: BTreeMap<String, bool>,
    bins: BTreeMap<String, bool>,
    /// 规范镜像相对路径 → 文件字节（只含远端确实存在的文件）。
    files: BTreeMap<String, Vec<u8>>,
}

/// 每端在镜像里的路径前缀（也用来按端切出各自的文件做哈希与端点提取）。
fn app_prefix(app: ClientApp) -> &'static str {
    match app {
        ClientApp::Claude => ".claude/",
        ClientApp::Codex => ".codex/",
        ClientApp::OpenCode => ".config/opencode/",
        ClientApp::DevEco => ".config/deveco/",
        ClientApp::Gemini => ".gemini/",
        ClientApp::Pi => ".pi/agent/",
        ClientApp::CodeBuddy => ".codebuddy/",
        ClientApp::Dsh => ".dsh/",
        ClientApp::Copilot => "",
    }
}

fn parse_probe(stdout: &str) -> Result<Probe, String> {
    let mut p = Probe::default();
    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        let mut cols = line.splitn(3, '\t');
        let kind = cols.next().unwrap_or("");
        let key = cols.next().unwrap_or("").to_string();
        let val = cols.next().unwrap_or("");
        match kind {
            "D" => {
                p.dirs.insert(key, val.trim() == "1");
            }
            "B" => {
                p.bins.insert(key, val.trim() == "1");
            }
            "F" => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(val.trim())
                    .map_err(|e| format!("扫描输出 base64 非法（{}）：{e}", key))?;
                p.files.insert(key, bytes);
            }
            _ => {
                return Err(format!(
                    "扫描输出无法识别：{}",
                    line.chars().take(80).collect::<String>()
                ))
            }
        }
    }
    Ok(p)
}

/// 把远端读回的文件铺进临时 home（只写文件，不碰真实目录），供本地评测器使用。
fn mirror_home(p: &Probe) -> Result<tempfile::TempDir, String> {
    let tmp = tempfile::tempdir().map_err(|e| format!("建临时目录失败：{e}"))?;
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).map_err(|e| format!("建临时 home 失败：{e}"))?;
    for (rel, bytes) in &p.files {
        let path = home.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("建临时目录 {} 失败：{e}", parent.display()))?;
        }
        std::fs::write(&path, bytes)
            .map_err(|e| format!("写临时文件 {} 失败：{e}", path.display()))?;
    }
    Ok(tmp)
}

/// 该端读回文件的 SHA256（按相对路径排序，路径与内容都进哈希）。无文件 = None。
fn hash_files(files: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut buf = Vec::new();
    for (rel, bytes) in files {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(0);
        buf.extend_from_slice(bytes);
        buf.push(0);
    }
    Some(takeover::sha256_hex(&buf))
}

/// 从读回内容里找当前配置的端点，只作参考（评审 P1-6：不作认领门槛）。
/// 优先认期望的网关根（base_root / api_root 任一出现即算指向本网关）；
/// 没有就退而取文本里第一个 http(s) 链接。
fn extract_endpoint(files: &BTreeMap<String, Vec<u8>>, expected: &[&str]) -> Option<String> {
    let texts: Vec<String> = files
        .values()
        .filter_map(|b| std::str::from_utf8(b).ok().map(str::to_string))
        .collect();
    for root in expected {
        if !root.is_empty() && texts.iter().any(|t| t.contains(root)) {
            return Some(root.trim_end_matches("/v1").to_string());
        }
    }
    texts.iter().find_map(|t| first_url(t))
}

fn first_url(text: &str) -> Option<String> {
    let pos = ["https://", "http://"]
        .iter()
        .filter_map(|s| text.find(s))
        .min()?;
    let rest = &text[pos..];
    let end = rest
        .find(|c: char| {
            c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ',' | ';' | '\\')
        })
        .unwrap_or(rest.len());
    let raw = &rest[..end];
    let trimmed = raw
        .trim_end_matches('/')
        .strip_suffix("/chat/completions")
        .or_else(|| raw.trim_end_matches('/').strip_suffix("/v1"))
        .unwrap_or(raw.trim_end_matches('/'));
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 单端评测结果（落表前）。
struct AgentAnalysis {
    config_present: bool,
    bin_present: bool,
    endpoint_found: Option<String>,
    takeover_state: &'static str,
    managed: bool,
    config_hash: Option<String>,
}

fn analyze_app(
    env: &TakeoverEnv,
    ep: &Endpoint,
    store: &crate::store::Store,
    app: ClientApp,
    probe: &Probe,
) -> AgentAnalysis {
    let prefix = app_prefix(app);
    let files: BTreeMap<String, Vec<u8>> = probe
        .files
        .iter()
        .filter(|(k, _)| k.starts_with(prefix))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let config_present = probe.dirs.get(app.as_str()).copied().unwrap_or(false);
    let bin_present = probe.bins.get(app.as_str()).copied().unwrap_or(false);
    let endpoint_found = extract_endpoint(&files, &[&ep.base_root, &ep.api_root]);
    let config_hash = hash_files(&files);
    let (managed, takeover_state) = if !config_present && files.is_empty() {
        (false, "absent")
    } else {
        let sel = Selection::load_in(store, env.machine, app);
        match takeover::evaluate_one(env, &ep.for_app(store, app), app, &sel) {
            Ok(ev) => {
                let managed = !ev.files.is_empty() && ev.managed();
                (managed, if managed { "taken_over" } else { "pending" })
            }
            Err(_) => (false, "error"),
        }
    };
    AgentAnalysis {
        config_present,
        bin_present,
        endpoint_found,
        takeover_state,
        managed,
        config_hash,
    }
}

fn log(st: &State, level: Level, code: &str, message: &str, extra: serde_json::Value) {
    st.log.log(Event {
        level,
        code,
        message,
        request_id: None,
        backend: None,
        model: None,
        extra,
    });
}

/// 扫描一台机器：SSH 探测 → 读回评测 → 台账落盘 → 变化记运行日志。
/// 失败（机器不存在 / SSH 不通 / 输出坏了）返回 Err 且**不动台账**；成功返回最新台账。
pub async fn scan_machine(st: &State, id: i64) -> Result<Vec<MachineAgentRow>, String> {
    let _guard = SCAN_LOCK.lock().await;
    let machine = st
        .store
        .get_machine(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let stdout =
        crate::services::machines::run_script(st, &machine, PROBE_SCRIPT, SSH_TIMEOUT).await?;
    let probe = parse_probe(&String::from_utf8_lossy(&stdout))?;
    let tmp = mirror_home(&probe)?;
    let env = TakeoverEnv::with_roots(tmp.path().join("home"), tmp.path().join("backups"))
        .with_machine(id);
    let ep = Endpoint::for_machine(&st.store, &st.config, &machine);
    let prev: BTreeMap<String, MachineAgentRow> = st
        .store
        .list_machine_agents(id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|r| (r.app.clone(), r))
        .collect();

    let mut seen: Vec<&str> = Vec::new();
    // 漂移自动修复（片⑦）：本轮是否发生受管端漂移（MC103），轮尾据此投拉回意图。
    let mut drifted_managed = false;
    for app in ClientApp::FILE_CLIENTS {
        let a = analyze_app(&env, &ep, &st.store, app, &probe);
        if !a.config_present && !a.bin_present && a.config_hash.is_none() {
            continue;
        }
        seen.push(app.as_str());
        st.store
            .upsert_machine_agent(
                id,
                app.as_str(),
                a.config_present,
                a.bin_present,
                a.endpoint_found.as_deref(),
                Some(a.takeover_state),
                a.managed,
                a.config_hash.as_deref(),
            )
            .map_err(|e| e.to_string())?;
        match prev.get(app.as_str()) {
            None => log(
                st,
                Level::Info,
                "MC101 machine.agent_new",
                &format!("机器 {} 发现代理 {}", machine.name, app.as_str()),
                json!({
                    "machine_id": id,
                    "machine": machine.name,
                    "app": app.as_str(),
                    "config_present": a.config_present,
                    "bin_present": a.bin_present,
                    "managed": a.managed,
                    "endpoint_found": a.endpoint_found,
                }),
            ),
            // 配置没了但二进制还在时行不会删（bin_present 仍要如实上报），
            // 这里补一条消失事件，验收「拔掉一端配置再扫 → 消失事件」不落空。
            Some(old) if old.config_present && !a.config_present => log(
                st,
                Level::Warn,
                "MC102 machine.agent_gone",
                &format!("机器 {} 代理 {} 配置已不见", machine.name, app.as_str()),
                json!({
                    "machine_id": id,
                    "machine": machine.name,
                    "app": app.as_str(),
                    "config_present": old.config_present,
                    "bin_present": a.bin_present,
                    "managed": old.managed,
                }),
            ),
            Some(old)
                if old.config_hash != a.config_hash
                    || old.managed != a.managed
                    || old.config_present != a.config_present
                    || old.bin_present != a.bin_present =>
            {
                // 漂移自动修复判据：受管端（本地接管态 managed 或用户显式纳管 adopted）
                // 才拉回；用户手改的非接管端（foreign）不碰——Foreign 守卫跨机照旧生效。
                if a.managed || old.managed || old.adopted {
                    drifted_managed = true;
                }
                log(
                    st,
                    Level::Warn,
                    "MC103 machine.agent_drifted",
                    &format!("机器 {} 代理 {} 扫描结果变化", machine.name, app.as_str()),
                    json!({
                        "machine_id": id,
                        "machine": machine.name,
                        "app": app.as_str(),
                        "old": {
                            "config_present": old.config_present,
                            "bin_present": old.bin_present,
                            "managed": old.managed,
                            "config_hash": old.config_hash,
                            "endpoint_found": old.endpoint_found,
                        },
                        "new": {
                            "config_present": a.config_present,
                            "bin_present": a.bin_present,
                            "managed": a.managed,
                            "config_hash": a.config_hash,
                            "endpoint_found": a.endpoint_found,
                        },
                    }),
                );
            }
            _ => {}
        }
    }

    let gone = st
        .store
        .remove_machine_agents_not_in(id, &seen)
        .map_err(|e| e.to_string())?;
    for old in &gone {
        log(
            st,
            Level::Warn,
            "MC102 machine.agent_gone",
            &format!("机器 {} 代理 {} 扫描已不见", machine.name, old.app),
            json!({
                "machine_id": id,
                "machine": machine.name,
                "app": old.app,
                "config_present": old.config_present,
                "bin_present": old.bin_present,
                "managed": old.managed,
            }),
        );
    }
    // 漂移自动修复（片⑦ / D4「自动修复默认开」）：受管端漂移 + 开关开 → 投一条
    // 远端同步意图拉回（remote_sync 按机器去重合并，异步消费，不阻塞本轮扫描返回）。
    // 启动链不投、手动扫描也走这里（手动扫描就是一次显式「对一次表」，漂移即修）。
    if drifted_managed && auto_repair_enabled(st) {
        crate::services::remote_sync::request(st, "drift-repair");
        log(
            st,
            Level::Info,
            "MC105 machine.auto_repair_queued",
            &format!("机器 {} 受管端漂移，已投递远端同步拉回", machine.name),
            json!({ "machine_id": id, "machine": machine.name }),
        );
    }
    st.store.touch_machine_last_scan(id);
    st.store.list_machine_agents(id).map_err(|e| e.to_string())
}

/// 后台定时扫描：每台已启用的机器各扫一轮（一台失败不拖垮其余）。
pub async fn scan_enabled(st: &State) {
    let machines = st.store.list_machines().unwrap_or_default();
    for m in machines.into_iter().filter(|m| m.enabled) {
        if let Err(e) = scan_machine(st, m.id).await {
            log(
                st,
                Level::Warn,
                "MC100 machine.scan_failed",
                &format!("机器 {} 扫描失败", m.name),
                json!({ "machine_id": m.id, "machine": m.name, "error": e }),
            );
        }
    }
}

/// 扫描间隔（秒）：settings 读不到/非法回落 300；0 = 关。
pub fn scan_interval_secs(st: &State) -> u64 {
    st.store
        .get_setting(SCAN_INTERVAL_SETTING)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_SCAN_INTERVAL_SECS)
}

/// 漂移自动修复开关（默认开；settings 读不到/非法回落开）。
pub fn auto_repair_enabled(st: &State) -> bool {
    !matches!(
        st.store
            .get_setting(AUTO_REPAIR_SETTING)
            .ok()
            .flatten()
            .and_then(|v| v.trim().parse::<bool>().ok()),
        Some(false)
    )
}

/// 独立扫描任务（不进 maintenance::tick）。每轮重读间隔：改设置无需重启，0 时休眠待命。
pub fn spawn(st: Arc<State>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let interval = scan_interval_secs(&st);
            if interval == 0 {
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
            tokio::time::sleep(Duration::from_secs(interval)).await;
            scan_enabled(&st).await;
        }
    })
}

/// 显式「纳管」：把台账里该端标为已纳管（前置：台账行在且 config_present）。
/// 纳管是纯意图标记（跨轮保留），真写回远端在片④⑤。
pub fn adopt(st: &State, id: i64, app: &str) -> Result<(), String> {
    let app = ClientApp::parse(app)?;
    if app == ClientApp::Copilot {
        return Err("copilot 是网关门面，没有可接管的配置文件".into());
    }
    let machine = st
        .store
        .get_machine(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    if !st
        .store
        .adopt_machine_agent(id, app.as_str())
        .map_err(|e| e.to_string())?
    {
        return Err("该端尚无已扫描到的配置，先扫描后再纳管".into());
    }
    log(
        st,
        Level::Info,
        "MC104 machine.agent_adopted",
        &format!("机器 {} 代理 {} 已纳管", machine.name, app.as_str()),
        json!({ "machine_id": id, "machine": machine.name, "app": app.as_str() }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;

    #[test]
    fn parse_probe_reads_dirs_bins_files_and_rejects_garbage() {
        let p = parse_probe("D\tclaude\t1\nB\tcodex\t0\nF\t.claude/settings.json\te30=\nF\t.codex/config.toml\t\nF\t.claude/empty.json\t\n").unwrap();
        assert_eq!(p.dirs.get("claude"), Some(&true));
        assert_eq!(p.bins.get("codex"), Some(&false));
        assert_eq!(p.files.get(".claude/settings.json").unwrap(), b"{}");
        assert_eq!(p.files.get(".claude/empty.json").unwrap().len(), 0);
        assert!(parse_probe("X\tclaude\t1\n").is_err());
    }

    #[test]
    fn extract_endpoint_prefers_expected_root_then_first_url() {
        let mut files = BTreeMap::new();
        files.insert(
            ".claude/settings.json".to_string(),
            br#"{"env":{"ANTHROPIC_BASE_URL":"http://10.0.0.9:8787"}}"#.to_vec(),
        );
        assert_eq!(
            extract_endpoint(&files, &["http://192.168.31.79:8787/v1"]).as_deref(),
            Some("http://10.0.0.9:8787")
        );
        files.insert(
            ".codex/config.toml".to_string(),
            b"base_url = \"http://192.168.31.79:8787/v1\"\n".to_vec(),
        );
        assert_eq!(
            extract_endpoint(&files, &["http://192.168.31.79:8787/v1"]).as_deref(),
            Some("http://192.168.31.79:8787")
        );
    }

    #[test]
    fn analyze_app_mirrors_remote_config_and_evaluates_managed() {
        let store = Store::in_memory().unwrap();
        let mut cfg = Config::default();
        cfg.server.access_token = Some("tok-92".into());
        let m = store
            .add_machine(
                "mac92",
                "192.168.31.92",
                "lowkey",
                "192.168.31.79",
                "global",
            )
            .unwrap();
        let ep = Endpoint::for_machine(&store, &cfg, &m);
        let claude_cfg = format!(
            "{{\"env\":{{\"ANTHROPIC_BASE_URL\":\"{}\",\"ANTHROPIC_AUTH_TOKEN\":\"tok-92\",\"CLAUDE_CODE_MAX_OUTPUT_TOKENS\":\"32768\"}}}}",
            ep.base_root
        );
        let probe = parse_probe(&format!(
            "D\tclaude\t1\nB\tclaude\t1\nF\t.claude/settings.json\t{}\n",
            base64::engine::general_purpose::STANDARD.encode(claude_cfg.as_bytes())
        ))
        .unwrap();
        let tmp = mirror_home(&probe).unwrap();
        let env = TakeoverEnv::with_roots(tmp.path().join("home"), tmp.path().join("backups"))
            .with_machine(m.id);
        let a = analyze_app(&env, &ep, &store, ClientApp::Claude, &probe);
        assert!(a.config_present && a.bin_present);
        assert!(a.managed, "端点与令牌都对上且键齐全应判 managed");
        assert_eq!(a.takeover_state, "taken_over");
        assert_eq!(a.endpoint_found.as_deref(), Some(ep.base_root.as_str()));
        assert!(a.config_hash.is_some());

        // 没配置目录也没文件的端如实判 absent。
        let absent = analyze_app(&env, &ep, &store, ClientApp::Codex, &probe);
        assert!(!absent.config_present && !absent.managed);
        assert_eq!(absent.takeover_state, "absent");
        assert!(absent.config_hash.is_none());
    }

    #[test]
    fn scan_interval_reads_setting_with_default_and_zero() {
        let store = Arc::new(Store::in_memory().unwrap());
        let state = State::new(store.clone(), Arc::new(Config::default()));
        assert_eq!(scan_interval_secs(&state), DEFAULT_SCAN_INTERVAL_SECS);
        store.set_setting(SCAN_INTERVAL_SETTING, "0").unwrap();
        assert_eq!(scan_interval_secs(&state), 0);
        store.set_setting(SCAN_INTERVAL_SETTING, "120").unwrap();
        assert_eq!(scan_interval_secs(&state), 120);
    }

    /// 漂移自动修复开关（片⑦）：默认开；显式 false 才关；非法值回落开。
    #[test]
    fn auto_repair_defaults_on_and_respects_explicit_off() {
        let store = Arc::new(Store::in_memory().unwrap());
        let state = State::new(store.clone(), Arc::new(Config::default()));
        assert!(auto_repair_enabled(&state));
        store.set_setting(AUTO_REPAIR_SETTING, "true").unwrap();
        assert!(auto_repair_enabled(&state));
        store.set_setting(AUTO_REPAIR_SETTING, "false").unwrap();
        assert!(!auto_repair_enabled(&state));
        store.set_setting(AUTO_REPAIR_SETTING, "garbage").unwrap();
        assert!(auto_repair_enabled(&state));
    }
}
