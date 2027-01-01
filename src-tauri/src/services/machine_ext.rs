//! 跨机速率面板部署（计划 2027-01-01-跨机速率面板 片③）：接管链在远端机器上装
//! 速率面板——面板上的数就是本机网关算的真值（与本机浮窗同源，同一份
//! `gateway/rates.rs`），估算关闭（用户拍板 2027-01-01：估算不算数，取不到显 —）。
//!
//! 归属判据承 `machine_skill`（记账哈希 vs 远端现哈希）：无记账 + 远端有我方文件 =
//! Foreign（拒动，配「纳管现有目录」动作）；有记账 = 可重同步覆盖。记账只覆盖我方
//! File 项（settings.json / jsonc 登记是补丁项，不入哈希——补丁可重放，文件才是归属判据）。
//!
//! 装件内容复用 `ext_install::items(app, Pack::Rate)`（文件清单/安装步骤同源，铁律 3）：
//! - File → 远端直写（`TakeoverIo::write`，0600 原子写建父目录）；
//! - StatusLine / Register → 读远端文件 → 纯函数核（`statusline_apply` /
//!   `plugin_patch_text`，与本机同一核）→ 写回；
//! - Cli（gemini / copilot）→ 暂存远端临时目录 → `sh -lc` 登录 shell 跑装命令
//!   （远端非登录 sh 没有 nvm/homebrew 的 PATH）；远端缺 CLI 的端如实报错、不硬装；
//! - dsh 等空清单端 → 如实跳过（不是错误）。
//!
//! 远端 `~/.llm-switch/rate-ep.json`：`Endpoint::for_machine` 的 base_root（LAN 地址，
//! 刻意不做 0.0.0.0→127.0.0.1 折回）+ 机器级凭证（token_ref 解析）+ `machine` 字段——
//! 脚本端见「有 machine = 远端面板」：取数挂 machine 参数（片①）、本地估算关闭
//! （见 `ext_install::remote_endpoint_file_text`）。本机版发现文件绝不带 machine。
//!
//! 每机串行锁 + SSH 全进 spawn_blocking（与 machine_skill / machine_takeover 同一纪律：
//! 网络期不持 tokio 工作线程）。

use crate::gateway::State;
use crate::services::ext_install::{self, Kind, Pack};
use crate::takeover::remote::{self, ScriptRunner, SshRunner};
use crate::takeover::{ClientApp, Endpoint, TakeoverEnv, TakeoverIo};
use crate::types::MachineRow;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

const SSH_TIMEOUT: Duration = Duration::from_secs(60);
/// Cli 类探测超时（Node CLI 冷启动几秒，与 ext_install PROBE_TIMEOUT 同值）。
const PROBE_TIMEOUT: Duration = Duration::from_secs(45);
/// Cli 类装/卸超时（装扩展要拉依赖跑钩子，与 ext_install CLI_TIMEOUT 同值）。
const CLI_TIMEOUT: Duration = Duration::from_secs(240);

/// 每机一把 async 锁：同一机器的部署/纳管串行（与 machine_skill / machine_takeover
/// 同一模式——跨模块不共享锁实例，但语义一致：同机写操作不并发）。
static MACHINE_LOCKS: LazyLock<Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn machine_lock(id: i64) -> Arc<AsyncMutex<()>> {
    MACHINE_LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(id)
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

/// 该端的 File 项清单（(相对路径, 内嵌源码)）：归属判据与部署内容共用这一份——
/// 记账哈希只算这些文件，Foreign 判定也只认这些文件的存在。
fn file_items(app: ClientApp) -> Vec<(&'static str, &'static str)> {
    ext_install::items(app, Pack::Rate)
        .iter()
        .filter_map(|it| match it.kind {
            Kind::File { rel, source } => Some((rel, source)),
            _ => None,
        })
        .collect()
}

/// 哈希口径：与 `machine_skill` / `skill::compute_dir_hash` 同一纪律——相对路径排序、
/// 路径 + `\0` + 内容 + `\0` 各喂一次（尾随 `\0` 不能漏，漏了哈希对不上）。
/// 只覆盖我方 File 项（补丁项不入哈希，见模块头）。
fn items_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest as _;
    for (rel, data) in sorted {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(data);
        hasher.update(b"\0");
    }
    format!("{:x}", hasher.finalize())
}

/// 远端读回我方 File 项 → (相对路径, 内容)。任一文件读不回 = 部署后消失，如实报错
/// （不静默少算——哈希要完整口径）。
fn read_back_files(
    io: &dyn TakeoverIo,
    dir: &Path,
    app: ClientApp,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for (rel, _) in file_items(app) {
        match io.read(&dir.join(rel)) {
            Ok(Some(data)) => out.push((rel.to_string(), data)),
            Ok(None) => return Err(format!("远端文件消失（部署后读不回）：{rel}")),
            Err(e) => return Err(format!("读回远端文件失败 {rel}：{e}")),
        }
    }
    Ok(out)
}

/// 登录 shell 包装：远端非登录 `sh` 没有 nvm/homebrew 的 PATH，装/探命令要在登录
/// shell 里跑。单引号按 `'\''` 转义（命令模板里有 `printf 'y\n'` 这类单引号）。
fn login_sh(cmd: &str) -> String {
    format!("sh -lc '{}'\n", cmd.replace('\'', "'\\''"))
}

/// 探测：跑不通/命令不存在都算「没有」（与本机 `run_login_shell(..).unwrap_or_default()`
/// 同口径——探测失败不是错误，是「这端还没装/装不了」的信号）。
fn login_probe(runner: &dyn ScriptRunner, probe: &str) -> String {
    runner
        .run(&login_sh(probe), PROBE_TIMEOUT)
        .map(|o| String::from_utf8_lossy(&o).to_string())
        .unwrap_or_default()
}

/// Cli 类（gemini / copilot）远端装：暂存文件到远端临时目录 → 登录 shell 跑装命令 →
/// 探测前后对比（装没装上如实说）→ 清暂存。远端缺 CLI = 装命令跑不通，如实报错。
fn sync_cli_install(
    runner: &dyn ScriptRunner,
    env: &TakeoverEnv,
    io: &dyn TakeoverIo,
    app: ClientApp,
    stage: &'static [(&'static str, &'static str)],
    install: &'static str,
    probe: &str,
) -> Result<&'static str, String> {
    let pkg = Pack::Rate.pkg();
    let stage_dir = env
        .home
        .join(".llm-switch")
        .join("stage-rate")
        .join(app.as_str());
    for (rel, content) in stage {
        io.write(&stage_dir.join(rel), Some(content.as_bytes()))
            .map_err(|e| format!("远端暂存写入失败 {rel}：{e}"))?;
    }
    let quoted = format!("\"{}\"", stage_dir.display());
    let cmd = install.replace("{dir}", &quoted).replace("{pkg}", pkg);
    let already = login_probe(runner, probe).contains(pkg);
    runner
        .run(&login_sh(&cmd), CLI_TIMEOUT)
        .map_err(|e| format!("该端远端装不上（CLI 缺失或安装命令失败）：{e}"))?;
    // 暂存目录用完即清（best-effort：装命令已把插件收进各家自己的目录）。
    let _ = runner.run(&remote::remove_dir_script(&stage_dir), SSH_TIMEOUT);
    let now = login_probe(runner, probe).contains(pkg);
    if !now && !already {
        return Err(format!("{pkg} 安装命令跑完仍未在列表里，看远端运行日志"));
    }
    Ok(if already { "unchanged" } else { "installed" })
}

/// 同步：部署一个端的速率面板到远端。鉴定与传输全在闭包里跑完（spawn_blocking）。
fn sync_install_app(
    store: &Arc<crate::store::Store>,
    machine_id: i64,
    env: &TakeoverEnv,
    io: &dyn TakeoverIo,
    runner: &dyn ScriptRunner,
    app: ClientApp,
) -> Result<Value, String> {
    let dir = ext_install::config_dir(app, env);
    let items = ext_install::items(app, Pack::Rate);
    let app_str = app.as_str();

    // 空清单端（dsh：速率扩展暂未适配）：如实跳过，不算错误也不硬装。
    if items.is_empty() {
        return Ok(json!({
            "app": app_str, "ok": true, "action": "skipped",
            "note": "该端暂无速率扩展面",
        }));
    }

    // CLI 可用性前置：带 Cli 类项的端先探测——探测命令跑不通（CLI 缺失）直接报错，
    // **一个文件都不写**。避免「写了一半 + 无记账」把端打成 Foreign 陷阱态
    // （重试反而被拒、还得先纳管）；CLI 在不在，探测一跑便知（跑不通 = 不在）。
    for it in items {
        if let Kind::Cli { probe, .. } = it.kind {
            if runner.run(&login_sh(probe), PROBE_TIMEOUT).is_err() {
                return Err(format!(
                    "{app_str} 该端远端装不上：探测命令跑不通（CLI 缺失？），未写任何文件"
                ));
            }
        }
    }

    // Foreign 判据（承 machine_skill）：无记账 + 远端有我方文件 = 拒动；有记账 = 放行
    // （哈希不符即重同步覆盖）。
    let ledger = store
        .list_machine_exts(machine_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| r.app == app_str);
    let present: Vec<(String, Vec<u8>)> = file_items(app)
        .iter()
        .filter_map(|(rel, _)| {
            io.read(&dir.join(rel))
                .ok()
                .flatten()
                .map(|d| (rel.to_string(), d))
        })
        .collect();
    if ledger.is_none() && !present.is_empty() {
        return Err(format!(
            "{app_str} 远端已有我方速率面板文件但无部署记账（可能用户自放或旧版无记账装的），拒绝覆盖；如确认归本工具管理请「纳管现有目录」"
        ));
    }
    if let (Some(row), true) = (&ledger, !present.is_empty()) {
        let remote_hash = items_hash(&present);
        if remote_hash != row.deployed_hash {
            tracing::info!(
                target: "llm_switch::machine_ext",
                machine = machine_id, app = app_str,
                "远端速率面板内容与记账不符，按重同步覆盖"
            );
        }
    }

    // 逐项部署。动作词与本机 install_item 同口径（installed / updated / unchanged）。
    let mut actions = Vec::new();
    for it in items {
        let action = match it.kind {
            Kind::File { rel, source } => {
                let path = dir.join(rel);
                let cur = io
                    .read(&path)
                    .map_err(|e| format!("读远端文件失败 {}：{e}", path.display()))?;
                if cur.as_deref() == Some(source.as_bytes()) {
                    "unchanged"
                } else {
                    io.write(&path, Some(source.as_bytes()))
                        .map_err(|e| format!("写远端文件失败 {}：{e}", path.display()))?;
                    if cur.is_some() {
                        "updated"
                    } else {
                        "installed"
                    }
                }
            }
            Kind::StatusLine => {
                let path = dir.join("settings.json");
                let mut root: Value = match io.read(&path).map_err(|e| e.to_string())? {
                    Some(t) => serde_json::from_str(&String::from_utf8_lossy(&t))
                        .map_err(|e| format!("远端 settings.json 不是合法 JSON：{e}"))?,
                    None => json!({}),
                };
                let a = ext_install::statusline_apply(&mut root, app, &dir, true)?;
                if a != "unchanged" {
                    let text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
                    io.write(&path, Some(format!("{text}\n").as_bytes()))
                        .map_err(|e| format!("写远端 settings.json 失败：{e}"))?;
                }
                a
            }
            Kind::Register { file, plugin, uri } => {
                let path = dir.join(file);
                let entry = ext_install::register_entry(&dir, plugin, uri);
                let text = io
                    .read(&path)
                    .map_err(|e| format!("读远端文件失败 {}：{e}", path.display()))?
                    .map(|t| String::from_utf8_lossy(&t).to_string())
                    .unwrap_or_default();
                match ext_install::plugin_patch_text(&text, &entry, true) {
                    Some(next) => {
                        io.write(&path, Some(next.as_bytes()))
                            .map_err(|e| format!("写远端文件失败 {}：{e}", path.display()))?;
                        "installed"
                    }
                    None => "unchanged",
                }
            }
            Kind::Cli {
                stage,
                install,
                probe,
                ..
            } => sync_cli_install(runner, env, io, app, stage, install, probe)?,
            Kind::Repo { .. } => {
                // Rate 包没有 Repo 项（ponytail 专用）；真出现 = 清单变了，如实报。
                return Err(format!("{} 的 Repo 类扩展暂不支持远端安装", app_str));
            }
        };
        actions.push(json!({ "name": it.name, "action": action }));
    }

    // 记账：部署后读回 File 项复算现哈希落账（与 machine_skill 的 deployed_hash 同口径）。
    let deployed_hash = items_hash(&read_back_files(io, &dir, app)?);
    store
        .upsert_machine_ext(machine_id, app_str, &deployed_hash)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "app": app_str, "ok": true, "actions": actions, "deployed_hash": deployed_hash,
    }))
}

/// 同步：整台机器的部署——先写远端端点发现文件（机器级凭证 + machine 字段），
/// 再逐端部署（单端失败不拖垮其余，报告如实逐端给）。
#[allow(clippy::too_many_arguments)]
fn sync_install(
    store: &Arc<crate::store::Store>,
    config: &Arc<crate::config::Config>,
    machine: &MachineRow,
    env: &TakeoverEnv,
    ep: &Endpoint,
    io: &dyn TakeoverIo,
    runner: &dyn ScriptRunner,
    apps: &[ClientApp],
) -> Result<Value, String> {
    // 远端速率发现文件：base 用 for_machine 的 LAN 根（刻意不折回 127.0.0.1）、
    // 凭证用机器级 token_ref 解析结果、machine 字段标「远端面板」（脚本据此挂
    // machine 参数 + 关估算）。每装一次写一次（端口/令牌/钥匙变了下次覆盖）。
    let port = crate::gateway::effective_listen_port(store, config);
    let ep_text =
        ext_install::remote_endpoint_file_text(&ep.base_root, port, Some(&ep.token), machine.id);
    let ep_path = env
        .home
        .join(".llm-switch")
        .join(ext_install::ENDPOINT_FILE);
    io.write(&ep_path, Some(ep_text.as_bytes()))
        .map_err(|e| format!("写远端速率发现文件失败：{e}"))?;

    let mut reports = Vec::with_capacity(apps.len());
    let mut ok_count = 0usize;
    for app in apps {
        match sync_install_app(store, machine.id, env, io, runner, *app) {
            Ok(v) => {
                if v["ok"] == json!(true) {
                    ok_count += 1;
                }
                reports.push(v);
            }
            Err(e) => {
                tracing::warn!(
                    target: "llm_switch::machine_ext",
                    machine = machine.id, app = app.as_str(), "远端速率面板部署失败：{e}"
                );
                reports.push(json!({ "app": app.as_str(), "ok": false, "error": e }));
            }
        }
    }
    Ok(json!({
        "machine_id": machine.id,
        "ok": ok_count > 0,
        "endpoint_file": ep_path.display().to_string(),
        "apps": reports,
    }))
}

/// 部署速率面板到某机器的若干端（IPC/REST/一键链共用入口；每机锁串行，SSH 全在
/// spawn_blocking）。面板上的数 = 本机网关真值（估算关闭）；单端失败不拖垮其余。
pub async fn install(st: &State, machine_id: i64, apps: Vec<ClientApp>) -> Result<Value, String> {
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let (machine, env, ep, io) = crate::services::machine_takeover::prepare(st, machine_id).await?;
    let runner = SshRunner::new(st, &machine);
    let store = st.store.clone();
    let config = st.config.clone();
    let apps_for_task = apps.clone();
    let report = {
        tokio::task::spawn_blocking(move || {
            sync_install(
                &store,
                &config,
                &machine,
                &env,
                &ep,
                &*io,
                &runner,
                &apps_for_task,
            )
        })
        .await
        .map_err(|e| format!("部署任务失败：{e}"))??
    };
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "MC310 machine.ext_installed",
        message: &format!(
            "机器 {} 部署速率面板（{} 端）",
            machine_id,
            apps.iter()
                .map(|a| a.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "machine_id": machine_id, "report": report }),
    });
    Ok(report)
}

/// 同步：纳管现有目录（承 machine_skill P2-4）——把远端我方文件的现哈希写入记账，
/// 此后按我方条目管理（重同步覆盖放行）。远端没有我方文件 = 无可纳管，如实报错。
fn sync_adopt(
    store: &Arc<crate::store::Store>,
    machine_id: i64,
    env: &TakeoverEnv,
    io: &dyn TakeoverIo,
    app: ClientApp,
) -> Result<Value, String> {
    let dir = ext_install::config_dir(app, env);
    let files: Vec<(String, Vec<u8>)> = file_items(app)
        .iter()
        .filter_map(|(rel, _)| {
            io.read(&dir.join(rel))
                .ok()
                .flatten()
                .map(|d| (rel.to_string(), d))
        })
        .collect();
    if files.is_empty() {
        return Err(format!(
            "{} 远端没有我方速率面板文件，无可纳管",
            app.as_str()
        ));
    }
    let deployed_hash = items_hash(&files);
    store
        .upsert_machine_ext(machine_id, app.as_str(), &deployed_hash)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "app": app.as_str(), "deployed_hash": deployed_hash, "adopted": true,
    }))
}

/// 纳管现有目录（IPC/REST 共用入口）：用户确认远端那几份文件归本工具管理后调用。
pub async fn adopt_existing(st: &State, machine_id: i64, app: &str) -> Result<Value, String> {
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let (_machine, env, _ep, io) =
        crate::services::machine_takeover::prepare(st, machine_id).await?;
    let app = ClientApp::parse(app)?;
    let store = st.store.clone();
    let report = {
        tokio::task::spawn_blocking(move || sync_adopt(&store, machine_id, &env, &*io, app))
            .await
            .map_err(|e| format!("纳管任务失败：{e}"))??
    };
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "MC311 machine.ext_adopted",
        message: &format!("机器 {} 纳管现有速率面板（{:?}）", machine_id, app),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "machine_id": machine_id, "app": app.as_str(), "report": report }),
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;
    use crate::takeover::remote::{LocalShRunner, RemoteIo};

    /// 构造带机器与远端 home（本地临时目录同构，LocalShRunner 走同一批脚本）的测试环境。
    /// lan_ip 用 10.0.0.5：钉「base 用 LAN 地址、不做 0.0.0.0 折回」。
    fn setup() -> (Arc<crate::store::Store>, tempfile::TempDir) {
        let store = Arc::new(Store::in_memory().unwrap());
        store
            .add_machine("m1", "127.0.0.1", "u", "10.0.0.5", "")
            .unwrap();
        let data = tempfile::tempdir().unwrap();
        (store, data)
    }

    /// 测试用远端环境：home = 临时目录，io/runner = LocalShRunner（sh 本地跑，同构验）。
    fn remote_env(home: &Path, machine_id: i64) -> (TakeoverEnv, Arc<RemoteIo>) {
        let io = Arc::new(RemoteIo::new(Arc::new(LocalShRunner), SSH_TIMEOUT));
        let env = TakeoverEnv::remote(
            home.to_path_buf(),
            home.join(".llm-switch").join("takeover-backups"),
            machine_id,
            io.clone(),
        );
        (env, io)
    }

    fn test_ep(lan_ip: &str) -> Endpoint {
        Endpoint {
            api_root: format!("http://{lan_ip}:8787/v1"),
            base_root: format!("http://{lan_ip}:8787"),
            token: "tk-machine".to_string(),
            models: vec![],
            meta: Default::default(),
            codex_wire_api: String::new(),
            thinking_level: String::new(),
            direct: false,
            global_token: true,
            machine_endpoint: true,
            machine_id: Some(1),
        }
    }

    /// 首装（claude）：无记账 + 远端无 → File 落盘 + statusLine 登记 + 记账 + 发现文件。
    #[tokio::test]
    async fn fresh_install_deploys_files_ledger_and_endpoint_file() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let (env, io) = remote_env(&home, machine.id);
        let runner = LocalShRunner;
        let ep = test_ep("10.0.0.5");

        let report = sync_install(
            &store,
            &Arc::new(Config::default()),
            &machine,
            &env,
            &ep,
            &*io,
            &runner,
            &[ClientApp::Claude],
        )
        .unwrap();
        assert_eq!(report["ok"], json!(true));
        let apps = report["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0]["app"], json!("claude"));
        assert_eq!(apps[0]["ok"], json!(true));

        // File 项真落盘（强制写，内容 = 内嵌源码）。
        let py = home.join(".claude").join("llm-switch-rate.py");
        assert!(py.is_file(), "速率脚本应落远端 home");
        // statusLine 登记进 settings.json。
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join(".claude").join("settings.json")).unwrap(),
        )
        .unwrap();
        let cmd = settings["statusLine"]["command"].as_str().unwrap();
        assert!(cmd.contains("llm-switch-rate.py"), "{cmd}");
        assert!(cmd.contains("--app claude"), "{cmd}");

        // 记账落表。
        let ledger = store.list_machine_exts(machine.id).unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].app, "claude");

        // 远端发现文件：base = LAN 根（不折回）、带 machine 字段、机器级凭证。
        let ep_file: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join(".llm-switch").join("rate-ep.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ep_file["base"], json!("http://10.0.0.5:8787"));
        assert_eq!(ep_file["token"], json!("tk-machine"));
        assert_eq!(
            ep_file["machine"],
            json!(machine.id),
            "machine 字段 = 远端面板标志"
        );
    }

    /// Foreign 判据：无记账 + 远端已有我方文件（用户自放/旧版无记账）→ 拒动、内容不动。
    #[tokio::test]
    async fn foreign_files_refuse_and_stay_untouched() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let (env, io) = remote_env(&home, machine.id);
        let runner = LocalShRunner;

        // 远端先有「用户自有」的速率脚本（无记账）。
        let py = home.join(".claude").join("llm-switch-rate.py");
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        std::fs::write(&py, "user-owned-old-version\n").unwrap();

        let err = sync_install_app(&store, machine.id, &env, &*io, &runner, ClientApp::Claude)
            .unwrap_err();
        assert!(err.contains("拒绝覆盖"), "{err}");
        assert!(err.contains("纳管现有目录"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&py).unwrap(),
            "user-owned-old-version\n",
            "拒动后用户内容一个字不动"
        );
        // 无记账行（拒动不落账）。
        assert!(store.list_machine_exts(machine.id).unwrap().is_empty());
    }

    /// 纳管后放行：adopt 写记账 → 重同步覆盖（内容换成我方的）。
    #[tokio::test]
    async fn adopt_then_resync_overwrites() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let (env, io) = remote_env(&home, machine.id);
        let runner = LocalShRunner;

        let py = home.join(".claude").join("llm-switch-rate.py");
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        std::fs::write(&py, "user-owned-old-version\n").unwrap();

        // 直接部署被拒。
        assert!(
            sync_install_app(&store, machine.id, &env, &*io, &runner, ClientApp::Claude).is_err()
        );

        // 纳管：写记账（远端现哈希）。
        let adopted = sync_adopt(&store, machine.id, &env, &*io, ClientApp::Claude).unwrap();
        assert_eq!(adopted["adopted"], json!(true));

        // 纳管后部署：有记账 → 放行，内容换成我方的。
        let report =
            sync_install_app(&store, machine.id, &env, &*io, &runner, ClientApp::Claude).unwrap();
        assert_eq!(report["ok"], json!(true));
        let content = std::fs::read_to_string(&py).unwrap();
        assert!(content.contains("admin/rates/line"), "覆盖后应是我方源码");
        assert!(!content.contains("user-owned"));
    }

    /// 重同步：有记账 + 远端内容漂移 → 覆盖回我方（哈希不符只告警不拒动）。
    /// 第二次装用**新 env+io**（与生产同构：每次 install 经 prepare 新建 RemoteIo，
    /// 读缓存不跨安装存活——复用旧 io 会读到陈旧缓存、盖不住漂移）。
    #[tokio::test]
    async fn resync_overwrites_drifted_files() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let py = home.join(".claude").join("llm-switch-rate.py");

        // 第一次装（落记账）。
        let (env1, io1) = remote_env(&home, machine.id);
        sync_install_app(
            &store,
            machine.id,
            &env1,
            &*io1,
            &LocalShRunner,
            ClientApp::Claude,
        )
        .unwrap();
        // 远端被改（漂移，io 外直接落盘）。
        std::fs::write(&py, "drifted\n").unwrap();
        // 再装（新 io）：覆盖回我方。
        let (env2, io2) = remote_env(&home, machine.id);
        sync_install_app(
            &store,
            machine.id,
            &env2,
            &*io2,
            &LocalShRunner,
            ClientApp::Claude,
        )
        .unwrap();
        assert!(std::fs::read_to_string(&py)
            .unwrap()
            .contains("admin/rates/line"));
    }

    /// dsh 等空清单端：如实跳过（ok + skipped），不算错误。
    #[tokio::test]
    async fn empty_item_app_is_skipped_honestly() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let (env, io) = remote_env(&home, machine.id);
        let runner = LocalShRunner;
        let report =
            sync_install_app(&store, machine.id, &env, &*io, &runner, ClientApp::Dsh).unwrap();
        assert_eq!(report["ok"], json!(true));
        assert_eq!(report["action"], json!("skipped"));
    }

    /// 发现文件文本：带 machine 字段、base 原样（不折回）——与本机版（无 machine、
    /// 折回 127.0.0.1）刻意不同。
    #[test]
    fn remote_endpoint_file_text_carries_machine_and_raw_base() {
        let text =
            ext_install::remote_endpoint_file_text("http://10.0.0.5:8787", 8787, Some("tk"), 7);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["base"], json!("http://10.0.0.5:8787"));
        assert_eq!(v["machine"], json!(7));
        assert_eq!(v["token"], json!("tk"));
        // 本机版对照：通配地址折回 127.0.0.1、无 machine 字段。
        let local = ext_install::endpoint_file_text("0.0.0.0", 8787, Some("tk"));
        let lv: Value = serde_json::from_str(&local).unwrap();
        assert_eq!(lv["base"], json!("http://127.0.0.1:8787"));
        assert!(lv.get("machine").is_none(), "本机版绝不带 machine");
    }

    /// 永远跑不通的 runner：模拟远端 CLI 缺失（探测命令跑不通）——密封测前置探测，
    /// 不依赖宿主装没装 gemini/copilot。
    #[derive(Debug)]
    struct FailRunner;
    impl ScriptRunner for FailRunner {
        fn run(&self, _script: &str, _timeout: Duration) -> Result<Vec<u8>, String> {
            Err("模拟远端 CLI 缺失：command not found".to_string())
        }
    }

    /// Cli 前置探测：远端缺 CLI（探测跑不通）→ 直接报错且**一个文件都不写**、不落记账
    /// （不进 Foreign 陷阱态：重试不会反而被拒）。用 FailRunner 密封，不赌宿主 CLI。
    #[tokio::test]
    async fn cli_missing_refuses_before_writing_anything() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let io = Arc::new(RemoteIo::new(Arc::new(FailRunner), SSH_TIMEOUT));
        let env = TakeoverEnv::remote(
            home.clone(),
            home.join(".llm-switch").join("takeover-backups"),
            machine.id,
            io.clone(),
        );
        let err = sync_install_app(
            &store,
            machine.id,
            &env,
            &*io,
            &FailRunner,
            ClientApp::Gemini,
        )
        .unwrap_err();
        assert!(err.contains("未写任何文件"), "{err}");
        assert!(
            store.list_machine_exts(machine.id).unwrap().is_empty(),
            "拒动不落账"
        );
    }

    /// 单端失败不拖垮其余：claude 远端有用户自有文件（无记账）→ Foreign 拒动如实报；
    /// 同批的 codex（纯 File 项）照常装好；有端装成 = 整台 ok。全程密封（不碰宿主 CLI）。
    #[tokio::test]
    async fn one_app_failure_does_not_block_others() {
        let (store, _data) = setup();
        let machine = store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let (env, io) = remote_env(&home, machine.id);
        let runner = LocalShRunner;
        // claude 远端先有「用户自有」文件（无记账）→ Foreign。
        let py = home.join(".claude").join("llm-switch-rate.py");
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        std::fs::write(&py, "user-owned\n").unwrap();

        let ep = test_ep("10.0.0.5");
        let report = sync_install(
            &store,
            &Arc::new(Config::default()),
            &machine,
            &env,
            &ep,
            &*io,
            &runner,
            &[ClientApp::Claude, ClientApp::Codex],
        )
        .unwrap();
        let apps = report["apps"].as_array().unwrap();
        let claude = apps.iter().find(|a| a["app"] == json!("claude")).unwrap();
        let codex = apps.iter().find(|a| a["app"] == json!("codex")).unwrap();
        assert_eq!(claude["ok"], json!(false), "claude Foreign 拒动如实报");
        assert!(claude["error"].as_str().unwrap().contains("拒绝覆盖"));
        assert_eq!(codex["ok"], json!(true), "codex 照常装好");
        assert!(home.join(".codex").join("llm-switch-rate.py").is_file());
        assert_eq!(report["ok"], json!(true), "有端装成 = 整台 ok");
        // Foreign 拒动的端内容不动。
        assert_eq!(std::fs::read_to_string(&py).unwrap(), "user-owned\n");
    }
}
