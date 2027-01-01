//! 跨机代理接管写路径（计划 2026-12-28-跨机 D1 / 片④；2026-12-30 一键接管片① 八端泛化）：
//! 每机串行锁 → SSH 取远端 `$HOME` → 构造 `remote::SshRunner`/`RemoteIo` →
//! 异步预取八端主配置文件（基线）→ `spawn_blocking` 跑本地现成 takeover。
//!
//! 网络 IO 期间不持本机 `TAKEOVER_LOCK`（远端 env 的 `is_remote()` 让 takeover 跳过），
//! 同机并发由本模块的每机 async 锁串行。

use crate::gateway::State;
use crate::takeover::remote::{self, RemoteIo, SshRunner};
use crate::takeover::BackupEntry;
use crate::takeover::{self, ClientApp, Endpoint, Selection, TakeoverEnv};
use crate::types::MachineRow;
use base64::Engine as _;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

const HOME_TIMEOUT: Duration = Duration::from_secs(15);
const SSH_TIMEOUT: Duration = Duration::from_secs(40);
/// 远端 `$HOME`（base64 输出，避免路径含空白/特殊字符）。
const HOME_SCRIPT: &str = r#"printf '%s' "$HOME" | base64 | tr -d '\n'"#;

/// 每机一把 async 锁：「读回 → 算 → 写回」全程串行，防扫描/广播交错覆盖。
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

/// 远端接管的前置打包：机器行 + 远端 home + `TakeoverEnv`（RemoteIo）+ 端点。
/// 每次操作现取 `$HOME`，不缓存。machine_ext（跨机速率面板片③）也走这里取远端
/// 环境（铁律 3：不另造一份）。
pub(crate) async fn prepare(
    st: &State,
    machine_id: i64,
) -> Result<(MachineRow, TakeoverEnv, Endpoint, Arc<RemoteIo>), String> {
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let out =
        crate::services::machines::run_script(st, &machine, HOME_SCRIPT, HOME_TIMEOUT).await?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(String::from_utf8_lossy(&out).trim())
        .map_err(|e| format!("解析远端 HOME 失败：{e}"))?;
    let home = PathBuf::from(
        String::from_utf8(decoded).map_err(|_| "远端 HOME 不是有效 UTF-8".to_string())?,
    );
    if !home.is_absolute() {
        return Err(format!("远端 HOME 异常：{}", home.display()));
    }
    let runner = Arc::new(SshRunner::new(st, &machine));
    let io = Arc::new(RemoteIo::new(runner, SSH_TIMEOUT));
    let backups = home.join(".llm-switch").join("takeover-backups");
    let env = TakeoverEnv::remote(home, backups, machine_id, io.clone());
    let ep = Endpoint::for_machine(&st.store, &st.config, &machine);
    Ok((machine, env, ep, io))
}

/// 异步预取该端接管涉及的**主配置文件**字节作为远端 IO 基线（失败即中止，不盲写）。
///
/// 八端主配置文件一次取齐（片⑤ 8 端全量远端化）：基线钉死后，evaluate 读文件
/// 命中 `RemoteIo` 缓存（不再跑 SSH），写回前重读比对的是这份基线——evaluate 期间
/// 外部改动会被漂移守卫拦下。次级文件（codex catalog / dsh profiles / 用户自引
/// catalog）路径动态或不定，不预取，靠 `RemoteIo::read` 读到即缓存兜底。
async fn prefetch_files(
    st: &State,
    machine: &MachineRow,
    env: &TakeoverEnv,
    io: &RemoteIo,
) -> Result<(), String> {
    for path in primary_files(env) {
        let out = crate::services::machines::run_script(
            st,
            machine,
            &remote::read_script(&path),
            SSH_TIMEOUT,
        )
        .await?;
        let data = remote::parse_read_output(&path, &out)?;
        io.seed_prefetch(path, data);
    }
    Ok(())
}

/// 八端接管涉及的主配置文件（写回的核心面）。与 [`takeover::takeover_files`] 同源，
/// 但只取「已知静态路径」的主文件；动态枚举（dsh profiles）与不定路径（codex 用户
/// 自引 catalog）不在此列——那些靠 `RemoteIo::read` 缓存兜底。
fn primary_files(env: &TakeoverEnv) -> Vec<PathBuf> {
    vec![
        takeover::claude::settings_path(env),
        takeover::codex::config_path(env),
        takeover::opencode::config_path(env),
        takeover::opencode::config_path_in(env, &takeover::opencode::DEV_ECO),
        takeover::gemini::dot_env_path(env),
        takeover::gemini::settings_path(env),
        takeover::pi::models_path(env),
        takeover::codebuddy::models_path(env),
        takeover::codebuddy::settings_path(env),
    ]
}

async fn machine_op<T, F>(
    st: &State,
    machine_id: i64,
    action: &'static str,
    app_label: &'static str,
    need_prefetch: bool,
    f: F,
) -> Result<T, String>
where
    T: Send + 'static + serde::Serialize,
    F: FnOnce(&TakeoverEnv, &crate::store::Store, &Endpoint) -> Result<T, String> + Send + 'static,
{
    let lock = machine_lock(machine_id);
    let _guard = lock.lock().await;
    let (machine, env, ep, io) = prepare(st, machine_id).await?;
    if need_prefetch {
        prefetch_files(st, &machine, &env, &io).await?;
    }
    let store = st.store.clone();
    let result: Result<T, String> = tokio::task::spawn_blocking(move || f(&env, &store, &ep))
        .await
        .map_err(|e| format!("远端接管任务失败：{e}"))
        .and_then(|r| r);
    // 远端写路径是高风险动作：成功/失败都留一条运行日志（MC2xx，与片③ MC1xx 平行）。
    // 失败不抛日志错——日志只尽力记，不改变调用方看到的错误。
    let (outcome, detail) = match &result {
        Ok(v) => ("ok", serde_json::to_string(v).unwrap_or_default()),
        Err(e) => ("failed", e.clone()),
    };
    st.log.log(crate::gateway::log::Event {
        level: if outcome == "ok" {
            crate::gateway::log::Level::Info
        } else {
            crate::gateway::log::Level::Warn
        },
        code: "MC200 machine.takeover",
        message: &format!(
            "机器 {} {} 远端接管动作 {action} {outcome}",
            machine.name, app_label
        ),
        request_id: None,
        backend: None,
        model: None,
        extra: serde_json::json!({
            "machine_id": machine_id,
            "machine": machine.name,
            "app": app_label,
            "action": action,
            "outcome": outcome,
            "detail": detail,
        }),
    });
    result
}

/// 远端接管（同 `takeover::apply` 报告），八端通用（一键接管片①：按 `ClientApp` 分发）。
pub async fn machine_apply(st: &State, machine_id: i64, app: ClientApp) -> Result<Value, String> {
    // 远端每机每端钥匙播种（跨机速率面板片②）：按名幂等认领，随后 for_app 认领到
    // 这把钥匙写进远端配置——网关从钥匙名认出 (机器, 端)，速率面板才有归属可取。
    takeover::seed_machine_agent_keys(&st.config, &st.store, machine_id, &[app]);
    machine_op(
        st,
        machine_id,
        "apply",
        app.as_str(),
        true,
        move |env, store, ep| takeover::apply(env, store, ep, app),
    )
    .await
}

/// 远端切模型/分配（同 `takeover::set_model` 报告），八端通用。
pub async fn machine_set_model(
    st: &State,
    machine_id: i64,
    app: ClientApp,
    selection: Selection,
) -> Result<Value, String> {
    // 与 apply 同款播种（写凭证的入口都保钥匙在位）：认领不到时 for_app 落回机器级凭证。
    takeover::seed_machine_agent_keys(&st.config, &st.store, machine_id, &[app]);
    machine_op(
        st,
        machine_id,
        "set_model",
        app.as_str(),
        true,
        move |env, store, ep| takeover::set_model(env, store, ep, app, selection),
    )
    .await
}

/// 远端全端 resync：本机按该机器端点重写**全部受管端**（遍历八端，其他端无该机
/// state 自动跳过）。片④叫 `claude_resync` 是命名误导——`resync_managed_with_endpoint`
/// 本就遍历八端，片⑤正名为 `machine_resync`（remote_sync 投递点的消费入口）。
/// resync **不播种**：遍历到的端可能含本机未接管的端，播了会污染钥匙表；原 apply
/// 时认领的钥匙还在（for_app 认领到就写），被删时落回机器级凭证（归属退 unknown，
/// 诚实降级）——重建钥匙是显式 apply 的事，不在 resync 里静默发生。
pub async fn machine_resync(st: &State, machine_id: i64) -> Result<Vec<Value>, String> {
    machine_op(st, machine_id, "resync", "all", true, |env, store, ep| {
        Ok(takeover::resync_managed_with_endpoint(env, store, ep))
    })
    .await
}

/// 远端回滚（同 `takeover::revert`），八端通用。
pub async fn machine_revert(st: &State, machine_id: i64, app: ClientApp) -> Result<Value, String> {
    machine_op(
        st,
        machine_id,
        "revert",
        app.as_str(),
        true,
        move |env, store, _| takeover::revert(env, store, app),
    )
    .await
}

/// 远端备份列表（`takeover-backups` 在远端 home 下；**跨端**——备份目录名自带客户端名，不按 app 分）。
pub async fn machine_list_backups(st: &State, machine_id: i64) -> Result<Vec<BackupEntry>, String> {
    machine_op(st, machine_id, "list_backups", "all", false, |env, _, _| {
        takeover::list_backups(env)
    })
    .await
}

/// 还原远端某份备份（同 `takeover::restore_backup`；跨端：备份 id 自带客户端名）。
pub async fn machine_restore_backup(
    st: &State,
    machine_id: i64,
    backup_id: String,
) -> Result<Value, String> {
    machine_op(
        st,
        machine_id,
        "restore_backup",
        "all",
        true,
        move |env, store, _| takeover::restore_backup(env, store, &backup_id),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;
    use crate::takeover::remote::{LocalShRunner, ScriptRunner};
    use crate::takeover::TakeoverIo;
    use serde_json::json;
    use tempfile::TempDir;

    struct Fix {
        _tmp: TempDir,
        // 「远端」根目录：LocalShRunner 直接操作它（无需 SSH）。
        home: PathBuf,
        env: TakeoverEnv,
        store: Arc<crate::store::Store>,
        ep: Endpoint,
        io: Arc<RemoteIo>,
    }

    fn fix() -> Fix {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("remote-home");
        std::fs::create_dir_all(&home).unwrap();
        let io = Arc::new(RemoteIo::new(
            Arc::new(LocalShRunner),
            Duration::from_secs(10),
        ));
        let store = Arc::new(crate::store::Store::in_memory().unwrap());
        store
            .upsert_backend(&crate::types::BackendUpsert {
                name: "lab".into(),
                base_url: "http://127.0.0.1:8000".into(),
                backup_base_url: None,
                protocol: crate::types::Protocol::OpenaiChat,
                api_key: None,
                weight: 1,
                enabled: true,
                engine: Some("vllm".into()),
                webui_url: None,
                webui_user: None,
                webui_password: None,
                health_path: None,
                models: vec!["qwen3-30b".into()],
                aliases: json!({}),
                capabilities: json!({}),
                params: json!({}),
            })
            .unwrap();
        let m = store
            .add_machine(
                "mac92",
                "192.168.31.92",
                "lowkey",
                "192.168.31.79",
                "global",
            )
            .unwrap();
        let backups = home.join(".llm-switch").join("takeover-backups");
        let env = TakeoverEnv::remote(home.clone(), backups, m.id, io.clone());
        let cfg = Arc::new(crate::config::Config::default());
        let ep = Endpoint::for_machine(&store, &cfg, &m);
        Fix {
            _tmp: tmp,
            home,
            env,
            store,
            ep,
            io,
        }
    }

    fn settings_path(f: &Fix) -> PathBuf {
        f.home.join(".claude").join("settings.json")
    }

    #[test]
    fn remote_claude_apply_set_model_revert_is_byte_exact() {
        let f = fix();
        let target = settings_path(&f);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let original =
            b"{\n  \"env\": {\"ANTHROPIC_BASE_URL\": \"http://elsewhere\"},\n  \"keep\": 1\n}\n";
        std::fs::write(&target, original).unwrap();
        f.io.seed_prefetch(target.clone(), Some(original.to_vec()));

        let report = takeover::apply(&f.env, &f.store, &f.ep, ClientApp::Claude).unwrap();
        assert_eq!(report["changed"], json!(true));
        assert_eq!(
            report["written"][0].as_str().unwrap(),
            target.display().to_string()
        );
        let after = std::fs::read(&target).unwrap();
        assert!(String::from_utf8_lossy(&after).contains("192.168.31.79:8787"));
        // 远端 rack 记账在 92 维度，本机 local 维度不受影响。
        let local_state = f.store.get_setting("takeover.state.local.claude").unwrap();
        assert!(local_state.is_none());
        let machine_key = format!("takeover.state.{}.claude", f.env.machine.unwrap());
        assert!(f.store.get_setting(&machine_key).unwrap().is_some());

        // 切模型：接管态内不新增备份，写回落在远端文件。
        f.io.seed_prefetch(target.clone(), Some(after.clone()));
        takeover::set_model(
            &f.env,
            &f.store,
            &f.ep,
            ClientApp::Claude,
            Selection {
                default: Some("qwen3-30b".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let mid = std::fs::read_to_string(&target).unwrap();
        assert!(mid.contains("qwen3-30b"), "{mid}");
        let backups = takeover::list_backups(&f.env).unwrap();
        assert_eq!(backups.len(), 1, "接管态内切模型不新增备份");

        // 回滚逐字节还原原件。
        let current = std::fs::read(&target).unwrap();
        f.io.seed_prefetch(target.clone(), Some(current));
        takeover::revert(&f.env, &f.store, ClientApp::Claude).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), original);
        assert!(f.home.join(".claude").join("settings.json").exists());
    }

    #[test]
    fn remote_backup_list_restore_delete() {
        let f = fix();
        let target = settings_path(&f);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let original = b"{\"env\":{}}\n";
        std::fs::write(&target, original).unwrap();
        f.io.seed_prefetch(target.clone(), Some(original.to_vec()));

        let report = takeover::apply(&f.env, &f.store, &f.ep, ClientApp::Claude).unwrap();
        let backup_id = report["backup_id"].as_str().unwrap().to_string();
        let entries = takeover::list_backups(&f.env).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].backup_id, backup_id);
        assert!(f
            .home
            .join(".llm-switch")
            .join("takeover-backups")
            .join(&backup_id)
            .is_dir());

        // 改坏后从远端备份还原。
        std::fs::write(&target, b"{\"env\":{\"BROKEN\":true}}\n").unwrap();
        f.io.seed_prefetch(target.clone(), Some(std::fs::read(&target).unwrap()));
        let restored = takeover::restore_backup(&f.env, &f.store, &backup_id).unwrap();
        assert_eq!(
            restored["restored"][0].as_str().unwrap(),
            target.display().to_string()
        );
        assert_eq!(std::fs::read(&target).unwrap(), original);

        takeover::delete_backup(&f.env, &backup_id).unwrap();
        assert!(takeover::list_backups(&f.env).unwrap().is_empty());
        assert_eq!(
            takeover::delete_backup(&f.env, &backup_id).unwrap_err(),
            "备份不存在"
        );
    }

    #[test]
    fn remote_foreign_guard_leaves_invalid_file_untouched() {
        let f = fix();
        let target = settings_path(&f);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let broken = b"{not json at all";
        std::fs::write(&target, broken).unwrap();
        f.io.seed_prefetch(target.clone(), Some(broken.to_vec()));

        let err = takeover::apply(&f.env, &f.store, &f.ep, ClientApp::Claude).unwrap_err();
        assert!(err.contains("不是合法 JSON"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), broken);
        // 没写盘也不该留下接管态/备份。
        let machine_key = format!("takeover.state.{}.claude", f.env.machine.unwrap());
        assert!(f.store.get_setting(&machine_key).unwrap().is_none());
        assert!(takeover::list_backups(&f.env).unwrap().is_empty());
    }

    #[test]
    fn remote_env_skips_global_takeover_lock() {
        let f = fix();
        let original = b"{\"env\":{}}\n";
        let target = settings_path(&f);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, original).unwrap();
        f.io.seed_prefetch(target.clone(), Some(original.to_vec()));

        // 主线程先拿住本机全局 TAKEOVER_LOCK：远端 apply 必须不被它阻塞。
        let _held = crate::takeover::hold_takeover_lock();
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let env = f.env.clone();
            let store = f.store.clone();
            let ep = f.ep.clone();
            std::thread::spawn(move || {
                let r = takeover::apply(&env, &store, &ep, ClientApp::Claude);
                let _ = tx.send(r.is_ok());
            });
        }
        let done = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("远端 apply 不应被本机全局锁卡住");
        assert!(done);
    }

    #[test]
    fn machine_and_local_keys_are_isolated() {
        let f = fix();
        // 机器维度 Selection 与本地互不覆盖；本地读旧键兜底。
        let remote_sel = Selection {
            default: Some("remote-only".into()),
            ..Default::default()
        };
        remote_sel
            .save_in(&f.store, f.env.machine, ClientApp::Claude)
            .unwrap();
        assert_eq!(
            Selection::load_in(&f.store, f.env.machine, ClientApp::Claude)
                .default
                .as_deref(),
            Some("remote-only")
        );
        assert!(Selection::load_in(&f.store, None, ClientApp::Claude).is_empty());

        // 旧版本机 Selection 键：新键缺失时本地回退读到。
        let legacy = Selection {
            default: Some("legacy-model".into()),
            ..Default::default()
        };
        f.store
            .set_setting(
                "takeover.model.claude",
                &serde_json::to_string(&legacy).unwrap(),
            )
            .unwrap();
        assert_eq!(
            Selection::load_in(&f.store, None, ClientApp::Claude)
                .default
                .as_deref(),
            Some("legacy-model")
        );
        // 远端不回退旧本机键。
        assert!(Selection::load_in(&f.store, Some(93), ClientApp::Claude).is_empty());

        // 写一次本地新键后以新键为准。
        let local_sel = Selection {
            default: Some("local-model".into()),
            ..Default::default()
        };
        local_sel
            .save_in(&f.store, None, ClientApp::Claude)
            .unwrap();
        assert_eq!(
            Selection::load_in(&f.store, None, ClientApp::Claude)
                .default
                .as_deref(),
            Some("local-model")
        );
    }

    /// 八端主配置文件预取面（片⑤）：`primary_files` 列出的路径必须覆盖各端
    /// evaluate 会写回的核心文件，且全部落在 home 之下（远端靶语义）。
    #[test]
    fn primary_files_cover_eight_client_main_configs() {
        let tmp = TempDir::new().unwrap();
        let env = TakeoverEnv::with_roots(tmp.path().to_path_buf(), tmp.path().join("backups"));
        let files = primary_files(&env);
        // 八端主配置文件：claude/codex/opencode/deveco/gemini(×2)/pi/codebuddy(×2)。
        // dsh 的 profiles 是动态枚举、cred 是次级文件，不在此列（read 缓存兜底）。
        assert_eq!(files.len(), 9, "主配置文件应为 9 份：{}", files.len());
        let home = tmp.path().to_path_buf();
        for f in &files {
            assert!(
                f.starts_with(&home),
                "主配置文件必须在 home 之下：{}",
                f.display()
            );
        }
        // 逐端点名（防哪天路径函数改了名而预取面漏跟）。
        let names: Vec<String> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        for want in [
            "settings.json", // claude / codebuddy / gemini 共用名，按端各一份
            "config.toml",   // codex
            "opencode.json", // opencode
            "deveco.jsonc",  // deveco
            ".env",          // gemini dot_env
            "models.json",   // pi / codebuddy
        ] {
            assert!(
                names.iter().any(|n| n == want),
                "预取面应含 {want}：{names:?}"
            );
        }
    }

    /// 92 一次性 HOME 靶验收（计划 2026-12-28-跨机 D1 / 片④「先在 92 一次性 HOME 靶上验」）：
    /// 真 SSH 到 92 的 `~/llm-switch-test-home`（远端版 `with_roots`，**不碰真实代理配置**），
    /// 钉死四件事：接管→改模型→回滚逐字节一致；远端备份可还原；Foreign 守卫（非我方
    /// 部署的改动拒写）；网络期不持本机 `TAKEOVER_LOCK`（远端 env 跳过全局锁）。
    ///
    /// 默认 `#[ignore]`（真 SSH + 碰 92 测试目录，门禁不跑）；实跑（用户在场）：
    /// ```sh
    /// LLM_SWITCH_LIVE_92_USER=lowkey LLM_SWITCH_LIVE_92_HOST=192.168.31.92 \
    ///   cargo test --features gui --lib machine_takeover_92 -- --ignored --nocapture
    /// ```
    /// 指纹确认：首连会打印 92 的 keyscan 指纹，用户过目无误后测试自动落 known_hosts
    /// （`test_connection(confirm=true)`），之后 `StrictHostKeyChecking=yes` 硬校验。
    #[tokio::test]
    #[ignore]
    async fn machine_takeover_92_live_roundtrip() {
        let user = std::env::var("LLM_SWITCH_LIVE_92_USER").expect("设 LLM_SWITCH_LIVE_92_USER");
        let host = std::env::var("LLM_SWITCH_LIVE_92_HOST").expect("设 LLM_SWITCH_LIVE_92_HOST");

        // 一次性 HOME 靶：known_hosts 落临时目录，不碰用户 ~/.ssh 与真实 data_dir。
        let tmp = TempDir::new().unwrap();
        let mut cfg = Config {
            data_dir: Some(tmp.path().to_path_buf()),
            ..Default::default()
        };
        cfg.server.access_token = Some("live-92-token".into());
        let store = Arc::new(Store::in_memory().unwrap());
        // 暴露一个模型，供 Endpoint 的 models/meta 与切模型目标。
        store
            .upsert_backend(&crate::types::BackendUpsert {
                name: "lab".into(),
                base_url: "http://127.0.0.1:8000".into(),
                backup_base_url: None,
                protocol: crate::types::Protocol::OpenaiChat,
                api_key: None,
                weight: 1,
                enabled: true,
                engine: Some("vllm".into()),
                webui_url: None,
                webui_user: None,
                webui_password: None,
                health_path: None,
                models: vec!["qwen3-30b".into()],
                aliases: serde_json::json!({}),
                capabilities: serde_json::json!({}),
                params: serde_json::json!({}),
            })
            .unwrap();
        let machine = store
            .add_machine("mac92-live", &host, &user, "192.168.31.79", "global")
            .unwrap();
        let state = State::new(store.clone(), Arc::new(cfg));

        // ① 连通测试 + 首连指纹确认（打印指纹供用户过目；confirm=true 落 known_hosts）。
        let conn = crate::services::machines::test_connection(&state, &machine, false)
            .await
            .expect("keyscan 失败：92 不可达？");
        if conn["status"] == serde_json::json!("needs_confirmation") {
            let fp = conn["fingerprint"].as_str().unwrap_or("?");
            println!("[live-92] 首连指纹（请过目是否为 92 的真实指纹）：{fp}");
            crate::services::machines::test_connection(&state, &machine, true)
                .await
                .expect("确认后连通测试仍失败");
        }
        println!("[live-92] 连通 OK，known_hosts 已落盘");

        // ② 构造远端环境：home 指 92 的一次性靶目录，真 SshRunner。
        let remote_home = PathBuf::from("/Users/lowkey/llm-switch-test-home");
        let backups = remote_home.join(".llm-switch").join("takeover-backups");
        // 靶目录必须存在且是绝对路径（prepare 的等价校验）。
        assert!(remote_home.is_absolute());
        let runner = Arc::new(SshRunner::new(&state, &machine));
        let io = Arc::new(RemoteIo::new(runner.clone(), Duration::from_secs(40)));
        let env = TakeoverEnv::remote(remote_home.clone(), backups.clone(), machine.id, io.clone());
        let ep = Endpoint::for_machine(&store, &state.config, &machine);

        // ③ 靶目录清场：先删历史接管痕迹（备份目录），再确保 settings.json 是已知原件。
        let settings = crate::takeover::claude::settings_path(&env);
        let _ = io.remove_dir_all(&backups);
        let original =
            b"{\n  \"env\": {\"ANTHROPIC_BASE_URL\": \"http://elsewhere\"},\n  \"keep\": 1\n}\n";
        io.write(&settings, Some(original)).unwrap();
        io.seed_prefetch(settings.clone(), Some(original.to_vec()));

        // ④ 接管 → 改模型 → 回滚，逐字节一致。
        let report = takeover::apply(&env, &store, &ep, ClientApp::Claude).unwrap();
        assert_eq!(report["changed"], serde_json::json!(true));
        // 远端文件读不回本地（SshRunner 不落地），用 io.read 验内容。
        let content = io.read(&settings).unwrap().unwrap();
        let text = String::from_utf8_lossy(&content);
        assert!(
            text.contains("192.168.31.79:8787"),
            "接管后端点应指向网关 LAN 根：{text}"
        );
        assert!(text.contains("live-92-token"), "接管后应写全局令牌：{text}");

        io.seed_prefetch(settings.clone(), Some(content.clone()));
        takeover::set_model(
            &env,
            &store,
            &ep,
            ClientApp::Claude,
            Selection {
                default: Some("qwen3-30b".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let mid = io.read(&settings).unwrap().unwrap();
        assert!(
            String::from_utf8_lossy(&mid).contains("qwen3-30b"),
            "切模型后应写新模型"
        );
        // 接管态内切模型不新增备份（沿用接管时那份原件）。
        assert_eq!(takeover::list_backups(&env).unwrap().len(), 1);

        io.seed_prefetch(settings.clone(), Some(mid));
        takeover::revert(&env, &store, ClientApp::Claude).unwrap();
        let restored = io.read(&settings).unwrap().unwrap();
        assert_eq!(restored, original, "回滚应逐字节还原接管前原件");
        println!("[live-92] 接管→改模型→回滚 逐字节一致 ✓");

        // ⑤ 远端备份可还原：再立一份接管，还原它，验内容回到那份备份的点。
        io.write(&settings, Some(original)).unwrap();
        io.seed_prefetch(settings.clone(), Some(original.to_vec()));
        let report2 = takeover::apply(&env, &store, &ep, ClientApp::Claude).unwrap();
        let backup_id = report2["backup_id"].as_str().unwrap().to_string();
        // 接管后再改一次，然后还原备份——应回到接管前原件。
        let now = io.read(&settings).unwrap().unwrap();
        io.seed_prefetch(settings.clone(), Some(now));
        takeover::set_model(
            &env,
            &store,
            &ep,
            ClientApp::Claude,
            Selection {
                default: Some("qwen3-30b".into()),
                ..Default::default()
            },
        )
        .unwrap();
        takeover::restore_backup(&env, &store, &backup_id).unwrap();
        let after_restore = io.read(&settings).unwrap().unwrap();
        assert_eq!(after_restore, original, "还原备份应回到备份时的原件内容");
        println!("[live-92] 远端备份可还原 ✓");

        // ⑥ Foreign 守卫：远端配置被「非我方」改动后，写入应被漂移守卫拒绝。
        //    模拟外部改动必须**不经 io.write**（否则基线缓存跟着更新，比对恒过）：
        //    用独立 SSH 命令直接把远端文件改成 foreign，再 io.write 应拒。
        let foreign = b"{\"env\":{\"ANTHROPIC_BASE_URL\":\"http://foreign\"}}\n";
        let foreign_b64 = base64::engine::general_purpose::STANDARD.encode(foreign);
        let external_write = format!(
            "printf '%s' '{}' | base64 -d > '{}' 2>/dev/null || {{ mkdir -p '{}'; printf '%s' '{}' | base64 -d > '{}'; }}\n",
            foreign_b64,
            settings.display(),
            settings.parent().unwrap().display(),
            foreign_b64,
            settings.display(),
        );
        runner
            .run(&external_write, Duration::from_secs(20))
            .unwrap();
        // 基线仍是上一步 seed 的那份（与 foreign 不一致）→ 写回应拒。
        let err = io.write(&settings, Some(b"{\"env\":{}}\n")).unwrap_err();
        assert!(err.contains("放弃本轮"), "Foreign 改动后写回应拒：{err}");
        println!("[live-92] Foreign 守卫（漂移拒写）✓");

        // ⑦ 靶目录清场：删掉测试产生的接管痕迹，不留半成品。
        //    绕开 io 的基线守卫（⑥ 段之后基线与远端实际内容已不一致，io.write/delete
        //    会被漂移守卫拒），直接用独立 SSH 命令删——清场是测试自身的收尾，不该被守卫拦。
        let cleanup = format!(
            "rm -f '{}' ; rm -rf '{}'\n",
            settings.display(),
            backups.display(),
        );
        runner.run(&cleanup, Duration::from_secs(20)).unwrap();
        println!("[live-92] 靶目录已清场");
    }
}
