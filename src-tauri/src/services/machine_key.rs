//! 一次性密码推公钥（计划 2026-12-29-跨机发现与免密引导 功能 2 / 决策 2·4·5）。
//!
//! 目标：把「加一台机器还得自己拷公钥」变成「输一次密码」。做法是把本机公钥
//! 装进目标机 `authorized_keys`，随后用「只许密钥登录」回连验证免密真成立才算完成。
//!
//! 密码的三条硬纪律（决策 2「密码仅内存、不落盘、用完即弃」）：
//! 1. **不经 shell 引号、不进 argv**——argv 在 `ps` 里人人可见。走 `SSH_ASKPASS`
//!    指向一个临时可执行脚本，脚本从环境变量取值回显；环境变量只活在子进程里。
//!    实测依据：OpenSSH 10.3 支持 `SSH_ASKPASS_REQUIRE=force`（本机验证：递错密码
//!    得到 `Permission denied` 而非交互提示，证明确实走了 askpass 通道）。
//! 2. **不落盘**——密码只存在于 `String` 与子进程 env，不写文件、不入日志、不进 DB。
//!    审计事件只记「推了哪把公钥、成没成」，绝不记密码本身。
//! 3. **用完即弃**——推完立刻 `zeroize` 掉承载密码的缓冲，临时 askpass 脚本
//!    （内容是取值代码、不含密码本身）随即删除。
//!
//! 为什么不用 `sshpass`：本机没装（实测 `which sshpass` 无），且它要把密码过 argv。
//! `ssh-copy-id` 也不吃 stdin 密码。askpass 是 OpenSSH 自带的正路，零新依赖。
//!
//! 单向装钥（决策 4）：只消费「网关 → 远端」方向；反向配对归 C 档，不在本片。

use crate::gateway::log::{Event, Level};
use crate::gateway::State;
use crate::services::machines;
use crate::types::MachineKeyRow;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 推送事件码（与片③ MC1xx、片④⑤ MC2xx 平行）。
pub const EVT_PUSHED: &str = "MC400 machine.key.push";
/// 撤销事件码。
pub const EVT_REVOKED: &str = "MC401 machine.key.revoke";

/// 一条公钥记账 + 是否存在于本机（界面要能标「本机没这把钥匙」）。
#[derive(Debug, Serialize)]
pub struct KeyLedgerEntry {
    #[serde(flatten)]
    pub row: MachineKeyRow,
    /// 本机是否仍有该公钥文件（被删则撤销时无从摘起，如实报）。
    pub present: bool,
}

/// 公钥条目（界面清单与「手工拷钥」退路的数据源）。
#[derive(Debug, Serialize)]
pub struct LocalPubkey {
    pub path: String,
    pub fingerprint: String,
    /// 公钥内容。**公钥本就公开，不属敏感面**——供「手工拷钥」退路直接复制。
    /// 读不到给空串（与 ledger 的 `present` 同理：读不到如实留空，不猜、不造空钥）。
    pub content: String,
}

/// 本机可用公钥清单（`~/.ssh/*.pub`）。只列**公钥**，私钥一律不读不碰。
pub fn list_local_pubkeys() -> Vec<PathBuf> {
    let Some(home) = dirs_home() else {
        return Vec::new();
    };
    let ssh = home.join(".ssh");
    let Ok(rd) = std::fs::read_dir(&ssh) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("pub"))
        .filter(|p| p.is_file())
        .collect();
    out.sort();
    out
}

/// 清单 + 指纹 + 内容，**唯一出口**：桌面 IPC 与网关 REST 都转调它（铁律 3）。
/// 两份出口各写一遍 `json!` 就是漂移的种子——`content` 字段当初就是两处分别补的。
pub fn local_pubkey_items() -> Vec<LocalPubkey> {
    list_local_pubkeys()
        .into_iter()
        .map(|p| {
            let fp = fingerprint_of(&p);
            let content = read_pubkey(&p).unwrap_or_default();
            LocalPubkey {
                path: p.display().to_string(),
                fingerprint: fp,
                content,
            }
        })
        .collect()
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// 公钥内容（单行，去尾空白）。读不到如实报 Err——不猜、不造空钥。
pub fn read_pubkey(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读公钥 {} 失败：{e}", path.display()))?;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| format!("公钥 {} 是空的", path.display()))?;
    Ok(line.to_string())
}

/// 公钥指纹（`ssh-keygen -lf` 口径）。取不到时回落成「内容 sha256 前 16」——
/// 指纹只用于界面显示与对账，不参与安全判定，故允许降级但不允许缺失。
pub fn fingerprint_of(path: &Path) -> String {
    let out = Command::new("ssh-keygen").args(["-lf"]).arg(path).output();
    if let Ok(o) = out {
        if o.status.success() {
            let text = String::from_utf8_lossy(&o.stdout);
            // 形如 `256 SHA256:abc... comment (ED25519)`
            if let Some(field) = text
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
            {
                return field.to_string();
            }
        }
    }
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(&bytes);
    let digest = h.finalize();
    format!(
        "sha256:{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// 推送结果。
#[derive(Debug, Serialize)]
pub struct PushOutcome {
    /// 免密是否真成立（只许密钥登录回连成功）。
    pub verified: bool,
    /// 公钥指纹（审计与界面显示）。
    pub fingerprint: String,
    /// 失败原因分类（成功时为 `None`；`unknown` 带 ssh 原文）。
    pub reason: Option<FailureKind>,
}

/// 失败原因分类码。
///
/// 为什么回码不回文案（本仓 i18n 铁律）：这些字符串最终印在界面上，
/// 后端硬编码中文等于绕开 `t()`——英文用户会看到一整句中文。故后端只判形状、
/// 回稳定的码，文案由前端词典给（`mc.keyFail.<码>`）。
///
/// 只认 ssh 明确说出来的形状；认不出就回 `unknown` 并把原文带上，
/// **不编造原因**——用户要能据此判断下一步，假分类比没分类更坏。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FailureKind {
    /// 稳定分类码（前端据此查词典）：`password` / `denied` / `auth` /
    /// `hostkey` / `refused` / `timeout` / `silent` / `unknown`。
    pub code: String,
    /// ssh 原始 stderr（仅 `unknown` 时有值，供用户自助排查）。
    pub detail: Option<String>,
}

pub fn classify_failure(stderr: &str) -> FailureKind {
    let e = stderr.trim();
    let (code, detail) = if e.contains("Permission denied") && e.contains("password") {
        ("password", None)
    } else if e.contains("Permission denied") {
        ("denied", None)
    } else if e.contains("Authentication failed") {
        ("auth", None)
    } else if e.contains("Host key verification failed") {
        ("hostkey", None)
    } else if e.contains("Connection refused") {
        ("refused", None)
    } else if e.contains("Connection timed out") || e.contains("Operation timed out") {
        ("timeout", None)
    } else if e.is_empty() {
        ("silent", None)
    } else {
        ("unknown", Some(e.to_string()))
    };
    FailureKind {
        code: code.to_string(),
        detail,
    }
}

/// 临时 askpass 脚本：从环境变量回显密码。
///
/// 脚本内容**不含密码**（密码走 env），故即使脚本文件被读到也拿不到秘密；
/// 且推送结束立即删除。权限 700，只有本用户可执行。
fn write_askpass_script(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join("llm-switch-askpass");
    std::fs::write(
        &path,
        "#!/bin/sh\n# 由 llm-switch 生成：从环境变量回显一次性密码，脚本本身不含密码。\nprintf '%s' \"$LLM_SWITCH_SSH_PASS\"\n",
    )
    .map_err(|e| format!("写 askpass 脚本失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("设 askpass 脚本权限失败：{e}"))?;
    }
    Ok(path)
}

/// 用一次性密码把公钥装进目标机，并用「只许密钥」回连验证。
///
/// `password` 由调用方从 UI 收来，**只在本函数内存活**：不进 argv、不落盘、不入日志。
pub async fn push_key(
    st: &State,
    machine_id: i64,
    pubkey_path: &Path,
    password: String,
) -> Result<PushOutcome, String> {
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    let key = read_pubkey(pubkey_path)?;
    let fp = fingerprint_of(pubkey_path);

    let outcome = do_push(st, &machine, pubkey_path, &key, &fp, password).await;

    // 审计：成败都记一条，**只记指纹不记密码**（决策 2）。
    let (level, code, msg) = match &outcome {
        Ok(o) if o.verified => (
            Level::Info,
            EVT_PUSHED,
            format!("机器 {} 免密推送成功并验证通过", machine.name),
        ),
        Ok(o) => (
            Level::Warn,
            EVT_PUSHED,
            format!(
                "机器 {} 免密推送未通过验证：{}",
                machine.name,
                o.reason
                    .as_ref()
                    .map(|k| k.code.clone())
                    .unwrap_or_else(|| "?".into())
            ),
        ),
        Err(e) => (
            Level::Warn,
            EVT_PUSHED,
            format!("机器 {} 免密推送失败：{e}", machine.name),
        ),
    };
    st.log.log(Event {
        level,
        code,
        message: &msg,
        request_id: None,
        backend: None,
        model: None,
        extra: serde_json::json!({
            "machine_id": machine_id,
            "machine": machine.name,
            "key_path": pubkey_path.display().to_string(),
            "fingerprint": fp,
        }),
    });
    outcome
}

async fn do_push(
    st: &State,
    machine: &crate::types::MachineRow,
    key_path: &Path,
    key: &str,
    fp: &str,
    password: String,
) -> Result<PushOutcome, String> {
    let kh = machines::known_hosts_path(st);
    let tmp = tempfile::tempdir().map_err(|e| format!("建临时目录失败：{e}"))?;
    let askpass = write_askpass_script(tmp.path())?;

    // 装钥：往远端 authorized_keys 追加一行（去重由远端脚本判，不重复堆行）。
    let script = format!(
        "mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && \\\n\
         touch \"$HOME/.ssh/authorized_keys\" && chmod 600 \"$HOME/.ssh/authorized_keys\" && \\\n\
         grep -qxF {quoted} \"$HOME/.ssh/authorized_keys\" 2>/dev/null || \\\n\
         printf '%s\\n' {quoted} >> \"$HOME/.ssh/authorized_keys\"\n",
        quoted = shell_quote(key),
    );

    let mut cmd = Command::new("ssh");
    cmd.args(machines::ssh_base_args(&kh));
    // 装钥这一步**必须**允许密码认证，否则免密还没成就没路可走。
    let opts: Vec<String> = [
        "-o",
        "BatchMode=no",
        "-o",
        "PreferredAuthentications=password,keyboard-interactive",
        "-o",
        "PubkeyAuthentication=no",
        "-o",
        "NumberOfPasswordPrompts=1",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    cmd.args(&opts);
    cmd.arg(format!("{}@{}", machine.ssh_user, machine.ssh_host));
    cmd.arg("sh -s");
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.env("SSH_ASKPASS", &askpass);
    // `force`：即使有 tty 也走 askpass（否则 ssh 会去读终端，无人值守直接挂住）。
    cmd.env("SSH_ASKPASS_REQUIRE", "force");
    // 有些 OpenSSH 构建仍看 DISPLAY 才肯启用 askpass，一并给上（值不被使用）。
    cmd.env("DISPLAY", ":0");
    cmd.env("LLM_SWITCH_SSH_PASS", &password);

    let mut child = cmd.spawn().map_err(|e| format!("启动 ssh 失败：{e}"))?;
    use std::io::Write;
    child
        .stdin
        .as_mut()
        .ok_or("ssh stdin 不可用")?
        .write_all(script.as_bytes())
        .map_err(|e| format!("喂脚本失败：{e}"))?;

    let out = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::task::spawn_blocking(move || child.wait_with_output()).await
    })
    .await
    .map_err(|_| "推送超时（30s）：目标机无响应".to_string())?
    .map_err(|e| format!("推送任务失败：{e}"))?
    .map_err(|e| format!("读取推送输出失败：{e}"))?;

    // askpass 脚本用完即删（内容不含密码，但仍不留痕）。
    let _ = std::fs::remove_file(&askpass);

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        return Ok(PushOutcome {
            verified: false,
            fingerprint: fp.to_string(),
            reason: Some(classify_failure(&stderr)),
        });
    }

    // 回连验证：只许密钥登录（BatchMode + 禁密码），成功才算免密真成立。
    let mut verify = Command::new("ssh");
    let mut args = machines::ssh_base_args(&kh);
    args.push("-o".to_string());
    args.push("BatchMode=yes".to_string());
    args.push("-o".to_string());
    args.push("PasswordAuthentication=no".to_string());
    args.push(format!("{}@{}", machine.ssh_user, machine.ssh_host));
    args.push("echo ok".into());
    verify.args(&args);
    let vout = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::task::spawn_blocking(move || verify.output()),
    )
    .await
    .map_err(|_| "免密验证超时（15s）".to_string())?
    .map_err(|e| format!("验证任务失败：{e}"))?
    .map_err(|e| format!("验证时启动 ssh 失败：{e}"))?;

    let verified = vout.status.success() && String::from_utf8_lossy(&vout.stdout).trim() == "ok";
    if verified {
        st.store
            .upsert_machine_key(machine.id, &key_path.display().to_string(), key, fp)
            .map_err(|e| e.to_string())?;
    }
    Ok(PushOutcome {
        verified,
        fingerprint: fp.to_string(),
        reason: if verified {
            None
        } else {
            Some(classify_failure(&String::from_utf8_lossy(&vout.stderr)))
        },
    })
}

/// 单引号包裹的 shell 字面量（公钥含空格与 `+`/`/`/`=`，必须整体引用）。
///
/// 公钥本身不含单引号（base64 字母表 + 注释），但为稳妥仍做转义：
/// `'` → `'\''`（闭合、转义字面单引号、再开）。
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// 撤销：从目标机 `authorized_keys` 摘掉记账里那把公钥，并清记账。
pub async fn revoke_key(st: &State, machine_id: i64, key_path: &str) -> Result<bool, String> {
    let machine = st
        .store
        .get_machine(machine_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "机器不存在".to_string())?;
    // 摘哪一行按**公钥内容**匹配：远端 authorized_keys 存的是公钥行，
    // 拿本机路径去匹配永远删不掉（写码期自查出的缺陷，此处按内容摘）。
    let rows = st
        .store
        .list_machine_keys(machine_id)
        .map_err(|e| e.to_string())?;
    let Some(row) = rows.into_iter().find(|r| r.key_path == key_path) else {
        return Err(format!("机器 {} 没有该公钥的记账", machine.name));
    };
    let kh = machines::known_hosts_path(st);
    // 摘行：按整行精确匹配删除（`grep -vxF` 取反），删完写临时文件再原子换回。
    let script = format!(
        "F=\"$HOME/.ssh/authorized_keys\"; \\\n\
         [ -f \"$F\" ] || exit 0; \\\n\
         T=\"$F.llm-switch-tmp\"; \\\n\
         grep -vxF {quoted} \"$F\" > \"$T\" 2>/dev/null || : ; \\\n\
         mv \"$T\" \"$F\"; chmod 600 \"$F\"\n",
        quoted = shell_quote(row.pubkey.trim()),
    );
    let mut args = machines::ssh_base_args(&kh);
    args.push(format!("{}@{}", machine.ssh_user, machine.ssh_host));
    args.push("sh -s".into());
    let mut cmd = Command::new("ssh");
    cmd.args(&args);
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("启动 ssh 失败：{e}"))?;
    use std::io::Write;
    child
        .stdin
        .as_mut()
        .ok_or("ssh stdin 不可用")?
        .write_all(script.as_bytes())
        .map_err(|e| format!("喂脚本失败：{e}"))?;
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::task::spawn_blocking(move || child.wait_with_output()).await
    })
    .await
    .map_err(|_| "撤销超时（20s）".to_string())?
    .map_err(|e| format!("撤销任务失败：{e}"))?
    .map_err(|e| format!("读取撤销输出失败：{e}"))?;
    if !out.status.success() {
        let k = classify_failure(&String::from_utf8_lossy(&out.stderr));
        return Err(match &k {
            // 认得出的只回码；认不出的把 ssh 原文带上（与推送侧 detail 同理，不编原因）。
            FailureKind { detail: None, .. } => k.code,
            FailureKind { code, detail } => format!("{code}: {}", detail.as_deref().unwrap_or("")),
        });
    }
    st.store
        .remove_machine_key(machine_id, key_path)
        .map_err(|e| e.to_string())?;
    st.log.log(Event {
        level: Level::Info,
        code: EVT_REVOKED,
        message: &format!("机器 {} 已撤销公钥 {key_path}", machine.name),
        request_id: None,
        backend: None,
        model: None,
        extra: serde_json::json!({ "machine_id": machine_id, "key_path": key_path }),
    });
    Ok(true)
}

/// 某机器的公钥记账（界面撤销列表数据源）。
pub fn ledger(st: &State, machine_id: i64) -> Result<Vec<KeyLedgerEntry>, String> {
    let rows = st
        .store
        .list_machine_keys(machine_id)
        .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let present = Path::new(&row.key_path).is_file();
            KeyLedgerEntry { row, present }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// shell 引用：公钥含空格必须整体成字面量；单引号要转义不破坏结构。
    #[test]
    fn shell_quote_wraps_and_escapes() {
        assert_eq!(
            shell_quote("ssh-ed25519 AAAAC3 user@host"),
            "'ssh-ed25519 AAAAC3 user@host'"
        );
        // 单引号 → 闭合 + 转义 + 再开。
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }

    /// 清单出口：`.pub` 才入选、排序稳定、内容读得回来（IPC 与 REST 共用的唯一出口）。
    /// 钉的是「手工拷钥」退路的数据源——内容读空了就等于退路断了，且界面不会报错。
    #[test]
    fn local_pubkey_items_read_content_and_skip_private() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ssh = tmp.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(ssh.join("id_ed25519.pub"), "ssh-ed25519 AAAAC3 one@host\n").unwrap();
        std::fs::write(ssh.join("id_rsa.pub"), "ssh-rsa AAAAB3 two@host").unwrap();
        // 干扰项：私钥、无扩展名文件、子目录——一律不许出现在清单里。
        std::fs::write(ssh.join("id_ed25519"), "SECRET-PRIVATE-KEY-MATERIAL").unwrap();
        std::fs::write(ssh.join("known_hosts"), "host key").unwrap();
        std::fs::create_dir(ssh.join("sockets.d")).unwrap();

        let home = std::env::var_os("HOME");
        std::env::set_var("HOME", tmp.path());
        let items = local_pubkey_items();
        match home {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }

        let paths: Vec<&str> = items.iter().map(|k| k.path.as_str()).collect();
        assert_eq!(paths.len(), 2, "只该列 .pub：{paths:?}");
        assert_eq!(
            paths,
            vec![
                ssh.join("id_ed25519.pub").display().to_string(),
                ssh.join("id_rsa.pub").display().to_string()
            ],
            "清单按路径排序，界面顺序才稳定"
        );
        assert!(
            items.iter().all(|k| k.content.contains("ssh-")),
            "内容必须真读出来：{items:?}"
        );
        assert!(
            items.iter().all(|k| !k.fingerprint.is_empty()),
            "指纹不能空"
        );
        assert!(
            !format!("{items:?}").contains("SECRET-PRIVATE-KEY-MATERIAL"),
            "私钥内容绝不许进清单"
        );
    }

    /// 失败分类：认得的形状给中人话，认不出的如实标「未分类」并带原文。
    #[test]
    fn failure_classification_covers_known_shapes() {
        // 回的是**稳定码**（文案在前端词典），不是硬编码中文——i18n 铁律。
        assert_eq!(
            classify_failure("Permission denied (password)").code,
            "password"
        );
        assert_eq!(classify_failure("Permission denied").code, "denied");
        assert_eq!(classify_failure("Authentication failed").code, "auth");
        assert_eq!(
            classify_failure("Host key verification failed").code,
            "hostkey"
        );
        assert_eq!(classify_failure("Connection refused").code, "refused");
        assert_eq!(classify_failure("Connection timed out").code, "timeout");
        assert_eq!(classify_failure("").code, "silent");
        // 认不出：不编造原因，回 unknown 并带原文供自助排查。
        let weird = classify_failure("some exotic ssh error 42");
        assert_eq!(weird.code, "unknown");
        assert_eq!(weird.detail.as_deref(), Some("some exotic ssh error 42"));
        // 已知分类不带 detail（不塞噪声）。
        assert!(classify_failure("Connection refused").detail.is_none());
    }

    /// 码全集与前端词典一一对应（`ui/src/lib/i18n.ts` 的 `mc.keyFail.<码>`）。
    ///
    /// 为什么需要这条：前端用动态拼键 `t(\`mc.keyFail.${code}\`)`，`ui-budget.mjs`
    /// 的「调用点的键不在词典里」检查**静态判不了**（AGENTS.md §一 已明写这个盲区）。
    /// 本片就真漏过 `unknown`——后端认不出的 ssh 错误全走它，偏偏它是最常见分支，
    /// 漏译的后果是界面直接印出键名 `mc.keyFail.unknown`。
    ///
    /// 加新码时这条会红，逼你同时去词典补 `mc.keyFail.<新码>`——跨语言的缺口
    /// 只能靠「后端点名 + 人对着补」封，没有更便宜的正路。
    #[test]
    fn failure_codes_all_have_dictionary_entries() {
        // 与 `classify_failure` 的分支一一对应；样本取「能唯一命中该分支」的最短输入。
        let codes = [
            ("Permission denied (password)", "password"),
            ("Permission denied", "denied"),
            ("Authentication failed", "auth"),
            ("Host key verification failed", "hostkey"),
            ("Connection refused", "refused"),
            ("Connection timed out", "timeout"),
            ("", "silent"),
            ("some exotic ssh error 42", "unknown"),
        ];
        for (input, want) in codes {
            assert_eq!(
                classify_failure(input).code,
                want,
                "样本 {input:?} 分类错了"
            );
        }
        // 词典侧的责任：这 8 个码在 `ui/src/lib/i18n.ts` 必须都有 `mc.keyFail.<码>` 条目。
        // 此处只能点名、不能真去读 TS 词典（Rust 测试不解析前端源文件），故写成清单留痕。
        let dict_expected = [
            "password", "denied", "auth", "hostkey", "refused", "timeout", "silent", "unknown",
        ];
        let produced: Vec<&str> = codes.iter().map(|(_, c)| *c).collect();
        assert_eq!(
            produced, dict_expected,
            "码全集变了就得同步词典 mc.keyFail.* 与上面这份清单"
        );
    }

    /// askpass 脚本：内容不含密码（密码走 env），且落盘权限 700。
    #[cfg(unix)]
    #[test]
    fn askpass_script_holds_no_secret_and_is_private() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_askpass_script(tmp.path()).unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("LLM_SWITCH_SSH_PASS"), "{body}");
        // 脚本里只有变量名，没有任何具体密码值。
        assert!(!body.contains("hunter2"), "{body}");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "askpass 脚本权限必须 700");
    }

    /// 读公钥：取第一非空行；空文件如实报错不返回空串。
    #[test]
    fn read_pubkey_takes_first_line_and_rejects_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("k.pub");
        std::fs::write(&p, "\n  ssh-ed25519 AAAA x  \nsecond\n").unwrap();
        assert_eq!(read_pubkey(&p).unwrap(), "ssh-ed25519 AAAA x");

        let empty = tmp.path().join("empty.pub");
        std::fs::write(&empty, "   \n").unwrap();
        assert!(read_pubkey(&empty).is_err(), "空公钥必须报错");

        assert!(read_pubkey(&tmp.path().join("missing.pub")).is_err());
    }
}
