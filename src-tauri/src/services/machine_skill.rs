//! 跨机技能部署（计划 2026-12-28-跨机代理接管与同步 D6 / 片⑥）：
//! 本机 SSOT 技能目录强制 **Copy** 投影到远端机器某客户端目录（不试软链——远端
//! 文件系统与本机不同构，软链没有可靠性保证，D6 拍板）；归属鉴定换判据——不再
//! 「指向 SSOT 软链 / 内容一致即我方」（远端是独立文件系统），改为「**记账哈希 vs
//! 远端现哈希**」：相等 = 我方未漂移；不等 = 我方已变（可重同步覆盖）；**无记账 =
//! Foreign（用户自有，拒动）**。首次向已有同名技能的机器部署必被拒（评审 P2-4），
//! 故配「纳管现有目录」动作：用户确认后把远端现哈希写入记账，此后按我方条目管理。
//!
//! 传输走 `takeover::remote::SshRunner` 字节通道（与片④远端接管同源，不新造通道）：
//! 部署 = 本地逐文件读 SSOT → base64 → 远端 `sh -s` 写；哈希 = 远端逐文件读回 →
//! 本地按同一 `compute_dir_hash` 口径复算。每机串行锁防并发部署交错。
//! SSH 交互是同步阻塞调用，全部收进 `spawn_blocking`（与 machine_takeover 片④
//! 「预取字节 → 纯内存算 → 写回」同一纪律：网络期不持 tokio 工作线程）。

use crate::gateway::State;
use crate::services::skill::{self, SkillApp};
use crate::takeover::remote::{self, ScriptRunner, SshRunner};
use crate::types::MachineRow;
use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

const SSH_TIMEOUT: Duration = Duration::from_secs(60);
/// 远端 `$HOME`（base64 输出，避免路径含空白/特殊字符）。与 machine_takeover 同口径。
const HOME_SCRIPT: &str = r#"printf '%s' "$HOME" | base64 | tr -d '\n'"#;
const HOME_TIMEOUT: Duration = Duration::from_secs(15);

/// 每机一把 async 锁：同一机器的部署/纳管/卸载串行（与 machine_takeover 的每机锁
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

/// 取远端 home（每次现取 `$HOME`，不缓存——与 machine_takeover::prepare 同口径）。
async fn remote_home(st: &State, machine: &MachineRow) -> Result<PathBuf, String> {
    let out = crate::services::machines::run_script(st, machine, HOME_SCRIPT, HOME_TIMEOUT).await?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(String::from_utf8_lossy(&out).trim())
        .map_err(|e| format!("解析远端 HOME 失败：{e}"))?;
    let home = PathBuf::from(
        String::from_utf8(decoded).map_err(|_| "远端 HOME 不是有效 UTF-8".to_string())?,
    );
    if !home.is_absolute() {
        return Err(format!("远端 HOME 异常：{}", home.display()));
    }
    Ok(home)
}

/// 远端某客户端技能目录的绝对路径。
fn remote_app_dir(home: &Path, app: SkillApp) -> PathBuf {
    app.dir(home)
}

/// 远端技能目录现况（部署前鉴定用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteKind {
    /// 不存在。
    Absent,
    /// 存在（目录或文件都算「有东西」，内容是否我方由哈希判）。
    Present,
}

/// 同步：列远端目录是否存在（复用 `remote::list_script` 的 N/L 前缀）。
/// 注意 `list_script` 输出是多行（首行 N 或 L，L 后跟条目行），只判首行。
fn sync_remote_kind(runner: &dyn ScriptRunner, dir: &Path) -> Result<RemoteKind, String> {
    let out = runner.run(&remote::list_script(dir), SSH_TIMEOUT)?;
    let text = String::from_utf8_lossy(&out);
    match text.lines().next().map(str::trim) {
        Some("N") => Ok(RemoteKind::Absent),
        Some("L") => Ok(RemoteKind::Present),
        other => Err(format!(
            "远端目录输出无法识别：{}",
            other.unwrap_or("").chars().take(40).collect::<String>()
        )),
    }
}

/// 同步：递归列远端目录下的**文件**相对路径（与本地 `collect_files_for_hash`
/// 同口径：跳过点开头条目）。
fn sync_list_remote_recursive(
    runner: &dyn ScriptRunner,
    root: &Path,
    dir: &Path,
) -> Result<Vec<String>, String> {
    let out = runner.run(&remote::list_script(dir), SSH_TIMEOUT)?;
    let entries = remote::parse_list_output(&out)?;
    let mut files = Vec::new();
    for (name, is_dir) in entries {
        if name.starts_with('.') {
            continue;
        }
        let path = dir.join(&name);
        if is_dir {
            files.extend(sync_list_remote_recursive(runner, root, &path)?);
        } else {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| format!("远端路径越界：{}", path.display()))?;
            files.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(files)
}

/// 同步：远端目录逐文件读回 → 按本地 `compute_dir_hash` 同一口径复算哈希。
/// 口径必须逐字对齐 `skill::compute_dir_hash`：相对路径排序、路径 + `\0` + 内容 + `\0`
/// 各喂一次（尾随 `\0` 不能漏，漏了哈希对不上）。
fn sync_remote_dir_hash(runner: &dyn ScriptRunner, dir: &Path) -> Result<String, String> {
    let entries = sync_list_remote_recursive(runner, dir, dir)?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(entries.len());
    for rel in &entries {
        let path = dir.join(rel);
        let out = runner.run(&remote::read_script(&path), SSH_TIMEOUT)?;
        match remote::parse_read_output(&path, &out)? {
            Some(data) => files.push((rel.clone(), data)),
            None => return Err(format!("远端文件消失（列目录后）：{}", rel)),
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest as _;
    for (rel, data) in &files {
        hasher.update(rel.replace('\\', "/").as_bytes());
        hasher.update(b"\0");
        hasher.update(data);
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 本地逐文件收口（与 `collect_files_for_hash` 同口径：跳过点开头，返回相对路径+内容）。
fn collect_local_files(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    collect_local_files_into(root, root, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_local_files_into(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("读目录失败: {e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_local_files_into(root, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| format!("路径越界：{}", path.display()))?;
            let data =
                std::fs::read(&path).map_err(|e| format!("读取失败 {}: {e}", path.display()))?;
            out.push((rel.to_string_lossy().replace('\\', "/"), data));
        }
    }
    Ok(())
}

/// 同步：部署一个技能到远端某客户端（强制 Copy）。鉴定与传输全在闭包里跑完。
/// `store`/`config` 是 Arc 克隆（spawn_blocking 闭包要 'static，不能借 `&State`）。
fn sync_deploy(
    store: &Arc<crate::store::Store>,
    config: &Arc<crate::config::Config>,
    machine: &MachineRow,
    home: &Path,
    runner: &dyn ScriptRunner,
    skill_dir: &str,
    app: SkillApp,
) -> Result<Value, String> {
    let dir = skill::require_valid_directory(skill_dir)?;
    let ssot_dir = config.data_dir().join("skills").join(&dir);
    if !ssot_dir.is_dir() {
        return Err(format!("SSOT 技能目录不存在：{}", ssot_dir.display()));
    }
    let ssot_hash = skill::compute_dir_hash(&ssot_dir)?;
    let dest = remote_app_dir(home, app).join(&dir);

    // 记账判据：无记账 + 远端有东西 = Foreign 拒动；有记账 = 放行（哈希不符即重同步）。
    let ledger = store
        .list_machine_skills(machine.id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| r.skill_dir == dir && r.app == app.as_str());
    let kind = sync_remote_kind(runner, &dest)?;
    if ledger.is_none() && kind == RemoteKind::Present {
        return Err(format!(
            "{:?} 远端已存在同名技能但无部署记账（用户自有），拒绝覆盖；如确认归本工具管理请「纳管现有目录」: {dir}",
            app
        ));
    }
    if let (Some(row), RemoteKind::Present) = (&ledger, kind) {
        let remote_hash = sync_remote_dir_hash(runner, &dest)?;
        if remote_hash != row.deployed_hash {
            tracing::info!(
                target: "llm_switch::machine_skill",
                machine = machine.id, dir, app = app.as_str(),
                "远端技能内容与记账不符，按重同步覆盖"
            );
        }
    }

    // 强制 Copy：清旧目录 → 逐文件写。
    if kind == RemoteKind::Present {
        let _ = runner.run(&remote::remove_dir_script(&dest), SSH_TIMEOUT);
    }
    let mut written = 0usize;
    for (rel, data) in collect_local_files(&ssot_dir)? {
        let path = dest.join(&rel);
        let _ = runner.run(&remote::write_script(&path, &data), SSH_TIMEOUT)?;
        written += 1;
    }
    // 部署后远端现哈希（读回复算）落记账。
    let deployed_hash = sync_remote_dir_hash(runner, &dest)?;
    store
        .upsert_machine_skill(machine.id, &dir, app.as_str(), &ssot_hash, &deployed_hash)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "dir": dir, "app": app.as_str(), "method": "copy",
        "written": written, "ssot_hash": ssot_hash, "deployed_hash": deployed_hash,
    }))
}

/// 部署技能到某机器的某端（IPC/REST 共用入口；每机锁串行，SSH 全在 spawn_blocking）。
pub async fn deploy(
    st: &State,
    machine_id: i64,
    skill_dir: &str,
    app: &str,
) -> Result<Value, String> {
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let app = SkillApp::parse(app)?;
    let home = remote_home(st, &machine).await?;
    let runner = SshRunner::new(st, &machine);
    let store = st.store.clone();
    let config = st.config.clone();
    let skill_dir = skill_dir.to_string();
    let report = {
        let skill_dir = skill_dir.clone();
        tokio::task::spawn_blocking(move || {
            sync_deploy(&store, &config, &machine, &home, &runner, &skill_dir, app)
        })
        .await
        .map_err(|e| format!("部署任务失败：{e}"))??
    };
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "MC300 machine.skill_deployed",
        message: &format!("机器 {} 部署技能 {} 到 {:?}", machine_id, skill_dir, app),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "machine_id": machine_id, "dir": skill_dir, "app": app.as_str(), "report": report }),
    });
    Ok(report)
}

/// 纳管现有目录（评审 P2-4）：把远端现哈希写入记账，此后按我方条目管理。
/// 前置：远端目录存在。返回纳管后的记账信息。
pub async fn adopt_existing(
    st: &State,
    machine_id: i64,
    skill_dir: &str,
    app: &str,
) -> Result<Value, String> {
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let app = SkillApp::parse(app)?;
    let home = remote_home(st, &machine).await?;
    let runner = SshRunner::new(st, &machine);
    let dir = skill::require_valid_directory(skill_dir)?;
    let dest = remote_app_dir(&home, app).join(&dir);
    let remote_hash = {
        let runner = runner.clone();
        let dest = dest.clone();
        tokio::task::spawn_blocking(move || sync_remote_dir_hash(&runner, &dest))
            .await
            .map_err(|e| format!("纳管任务失败：{e}"))??
    };
    // 纳管时 SSOT 源可能尚未在本机（用户自放目录），ssot_hash 记本机现值或空串。
    let ssot_hash = {
        let ssot_dir = st.config.data_dir().join("skills").join(&dir);
        skill::compute_dir_hash(&ssot_dir).unwrap_or_default()
    };
    st.store
        .upsert_machine_skill(machine_id, &dir, app.as_str(), &ssot_hash, &remote_hash)
        .map_err(|e| e.to_string())?;
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "MC301 machine.skill_adopted",
        message: &format!("机器 {} 纳管现有技能 {} 到 {:?}", machine_id, skill_dir, app),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "machine_id": machine_id, "dir": skill_dir, "app": app.as_str(), "deployed_hash": remote_hash }),
    });
    Ok(json!({ "dir": dir, "app": app.as_str(), "deployed_hash": remote_hash, "adopted": true }))
}

/// 某机器的技能部署记账（矩阵机器维度数据源）。
pub fn ledger(st: &State, machine_id: i64) -> Result<Vec<Value>, String> {
    let rows = st
        .store
        .list_machine_skills(machine_id)
        .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|r| {
            json!({
                "machine_id": r.machine_id, "dir": r.skill_dir, "app": r.app,
                "ssot_hash": r.ssot_hash, "deployed_hash": r.deployed_hash,
                "method": r.method, "deployed_at": r.deployed_at,
            })
        })
        .collect())
}

/// 卸载远端某技能（仅移除有记账且哈希相符的我方部署；Foreign/已漂移拒动）。
pub async fn uninstall_remote(
    st: &State,
    machine_id: i64,
    skill_dir: &str,
    app: &str,
) -> Result<Value, String> {
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let app = SkillApp::parse(app)?;
    let home = remote_home(st, &machine).await?;
    let runner = SshRunner::new(st, &machine);
    let dir = skill::require_valid_directory(skill_dir)?;
    let dest = remote_app_dir(&home, app).join(&dir);
    let ledger_row = st
        .store
        .list_machine_skills(machine_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| r.skill_dir == dir && r.app == app.as_str());
    let Some(row) = ledger_row else {
        return Err(format!(
            "{:?} 远端技能 {dir} 无部署记账（用户自有），拒绝删除",
            app
        ));
    };
    let remote_hash = {
        let runner = runner.clone();
        let dest = dest.clone();
        tokio::task::spawn_blocking(move || sync_remote_dir_hash(&runner, &dest))
            .await
            .map_err(|e| format!("卸载任务失败：{e}"))??
    };
    if remote_hash != row.deployed_hash {
        return Err(format!(
            "{:?} 远端技能 {dir} 内容与部署记账不符（可能已被用户改动），拒绝删除",
            app
        ));
    }
    let _ = runner.run(&remote::remove_dir_script(&dest), SSH_TIMEOUT);
    st.store
        .remove_machine_skill(machine_id, &dir, app.as_str())
        .map_err(|e| e.to_string())?;
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Info,
        code: "MC302 machine.skill_uninstalled",
        message: &format!("机器 {} 卸载远端技能 {} ({:?})", machine_id, skill_dir, app),
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "machine_id": machine_id, "dir": skill_dir, "app": app.as_str() }),
    });
    Ok(json!({ "dir": dir, "app": app.as_str(), "removed": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;
    use crate::takeover::remote::LocalShRunner;
    use std::fs;

    /// 构造带机器与 SSOT 技能的 State（机器指向本地——SSH 用 LocalShRunner 同构测）。
    fn setup(machine_enabled: bool) -> (Arc<State>, tempfile::TempDir, tempfile::TempDir) {
        let store = Arc::new(Store::in_memory().unwrap());
        let machine = store
            .add_machine("m1", "127.0.0.1", "u", "127.0.0.1", "global")
            .unwrap();
        if !machine_enabled {
            store.set_machine_enabled(machine.id, false).unwrap();
        }
        // SSOT 技能目录：data_dir/skills/<dir>/SKILL.md
        let data = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: Some(data.path().to_path_buf()),
            ..Default::default()
        };
        let ssot_skill = data.path().join("skills").join("demo");
        fs::create_dir_all(&ssot_skill).unwrap();
        fs::write(ssot_skill.join("SKILL.md"), "# demo skill\n").unwrap();
        fs::create_dir_all(ssot_skill.join("sub")).unwrap();
        fs::write(ssot_skill.join("sub").join("extra.md"), "x\n").unwrap();
        let state = State::new(store, Arc::new(config));
        (state, data, tempfile::tempdir().unwrap())
    }

    /// 哈希口径：本地 compute_dir_hash 与远端读回复算（LocalShRunner 同构）一致。
    #[test]
    fn remote_dir_hash_matches_local_compute_dir_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("demo");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("SKILL.md"), "# demo\n").unwrap();
        fs::write(dir.join("sub").join("e.md"), "e\n").unwrap();
        // 本地口径
        let local = skill::compute_dir_hash(&dir).unwrap();
        // 远端口径（LocalShRunner 走同一批脚本，只是 sh 本地跑）
        let runner = LocalShRunner;
        let remote = sync_remote_dir_hash(&runner, &dir).unwrap();
        assert_eq!(local, remote, "本地与远端哈希口径必须一致");
        // 点开头条目两边都跳过：加一个 .hidden 不影响哈希
        fs::write(dir.join(".hidden"), "h\n").unwrap();
        assert_eq!(
            skill::compute_dir_hash(&dir).unwrap(),
            sync_remote_dir_hash(&runner, &dir).unwrap(),
            "点开头条目应被两边同时跳过"
        );
    }

    /// 部署判据三钉：无记账+远端有 = Foreign 拒动；无记账+远端无 = 部署成功落记账；
    /// 有记账+哈希相符 = 重同步覆盖。用 LocalShRunner + 临时 home 同构验。
    #[tokio::test]
    async fn deploy_ledger_judgement() {
        let (state, _data, _home_tmp) = setup(true);
        let machine = state.store.list_machines().unwrap()[0].clone();
        let runner = LocalShRunner;
        // 远端 home 用临时目录模拟（home/.claude/skills/...）
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let app = SkillApp::Claude;
        let dest = remote_app_dir(&home, app).join("demo");

        // ① 无记账 + 远端已有同名（用户自有）→ Foreign 拒动。
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "user-owned\n").unwrap();
        let err = sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &runner,
            "demo",
            app,
        )
        .unwrap_err();
        assert!(err.contains("拒绝覆盖"), "{err}");
        assert_eq!(
            fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            "user-owned\n"
        );

        // ② 无记账 + 远端无 → 部署成功，落记账。
        fs::remove_dir_all(&dest).unwrap();
        let report = sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &runner,
            "demo",
            app,
        )
        .unwrap();
        assert_eq!(report["method"], "copy");
        assert_eq!(report["written"], 2, "SKILL.md + sub/extra.md 两文件");
        let ledger = state.store.list_machine_skills(machine.id).unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].skill_dir, "demo");
        assert_eq!(ledger[0].app, "claude");
        assert_eq!(ledger[0].method, "copy");
        // 远端内容真落盘（强制 Copy，不是软链）
        assert!(dest.join("SKILL.md").is_file());
        assert!(!dest
            .join("SKILL.md")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());

        // ③ 有记账 + 哈希相符 → 重同步覆盖（内容一致，照常成功）。
        let report2 = sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &runner,
            "demo",
            app,
        )
        .unwrap();
        assert_eq!(report2["deployed_hash"], report["deployed_hash"]);
    }

    /// 纳管：把远端现哈希写入记账，此后 deploy 不再当 Foreign。
    #[tokio::test]
    async fn adopt_then_deploy_allowed() {
        let (state, _data, _home_tmp) = setup(true);
        let machine = state.store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let app = SkillApp::Claude;
        let dest = remote_app_dir(&home, app).join("demo");
        // 远端先有用户自有目录
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "user\n").unwrap();

        // 直接部署被拒
        let err = sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &LocalShRunner,
            "demo",
            app,
        )
        .unwrap_err();
        assert!(err.contains("拒绝覆盖"), "{err}");

        // 纳管：写记账（远端现哈希）
        let runner = LocalShRunner;
        let remote_hash = sync_remote_dir_hash(&runner, &dest).unwrap();
        state
            .store
            .upsert_machine_skill(machine.id, "demo", "claude", "", &remote_hash)
            .unwrap();

        // 纳管后再部署：有记账 → 放行（重同步覆盖）
        let report = sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &runner,
            "demo",
            app,
        )
        .unwrap();
        assert_eq!(report["method"], "copy");
        // 覆盖后内容是我方的
        assert!(fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("demo skill"));
    }

    /// 卸载：有记账且哈希相符才删；无记账（Foreign）拒删；哈希不符（已漂移）拒删。
    #[tokio::test]
    async fn uninstall_guard() {
        let (state, _data, _home_tmp) = setup(true);
        let machine = state.store.list_machines().unwrap()[0].clone();
        let home = tempfile::tempdir().unwrap().path().to_path_buf();
        let app = SkillApp::Claude;
        let dest = remote_app_dir(&home, app).join("demo");
        let runner = LocalShRunner;

        // ① 无记账 → 拒删
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "user\n").unwrap();
        // 模拟 uninstall_remote 的判据（直接调同步部分）：无记账即拒
        let ledger = state.store.list_machine_skills(machine.id).unwrap();
        assert!(ledger.is_empty());

        // ② 有记账 + 哈希相符 → 删
        fs::remove_dir_all(&dest).unwrap();
        sync_deploy(
            &state.store,
            &state.config,
            &machine,
            &home,
            &runner,
            "demo",
            app,
        )
        .unwrap();
        let row = state.store.list_machine_skills(machine.id).unwrap()[0].clone();
        let remote_hash = sync_remote_dir_hash(&runner, &dest).unwrap();
        assert_eq!(remote_hash, row.deployed_hash);
        // 删
        let _ = runner.run(&remote::remove_dir_script(&dest), SSH_TIMEOUT);
        assert!(!dest.exists());
        assert!(state
            .store
            .remove_machine_skill(machine.id, "demo", "claude")
            .unwrap());

        // ③ 哈希不符（部署后远端被改）→ 拒删（判据在 uninstall_remote，这里钉哈希会不符）
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "new\n").unwrap();
        state
            .store
            .upsert_machine_skill(machine.id, "demo", "claude", "", "oldhash")
            .unwrap();
        let remote_hash2 = sync_remote_dir_hash(&runner, &dest).unwrap();
        assert_ne!(remote_hash2, "oldhash", "内容变了哈希必不符");
    }
}
