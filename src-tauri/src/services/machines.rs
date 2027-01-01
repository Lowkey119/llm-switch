//! 跨机机器管理共用口径（计划 2026-12-28-跨机代理接管与同步 D3）：
//! SSH 连通测试（含 known_hosts 首连指纹确认）集中在这里，桌面 IPC 与网关 HTTP
//! 出口同源调用，两边各写一份迟早漂（AGENTS 铁律 3）。
//!
//! known_hosts 口径（评审 P1-11）：halctl 用 `StrictHostKeyChecking=accept-new`
//! 对「用户手填 host」意味着打错 IP 会被静默信任。机器连通测试**不沿用**该口径：
//! 指纹先落本仓自有的 known_hosts 文件（`<data_dir>/known_hosts_machines`，
//! 不碰用户 ~/.ssh/known_hosts），首连必须把指纹回显给用户确认后才落盘，
//! 之后一律 `StrictHostKeyChecking=yes`——指纹变了就是硬错误，不静默换键。

use crate::gateway::State;
use crate::store::Store;
use crate::types::MachineRow;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio::process::Command;

/// 机器 CRUD 入参（桌面 IPC 与网关 REST 共用同一形状；校验在 Store 的机器方法里）。
#[derive(Deserialize)]
pub struct MachineInput {
    pub name: String,
    pub ssh_host: String,
    pub ssh_user: String,
    pub lan_ip: String,
    /// 空/缺省/`global` = 统一全局令牌；其余值按 gateway_keys.name 认领。
    #[serde(default)]
    pub token_ref: Option<String>,
}

/// 连通测试的 known_hosts 文件（本仓自有，与用户 ~/.ssh 隔离）。
pub(crate) fn known_hosts_path(st: &State) -> PathBuf {
    st.config.data_dir().join("known_hosts_machines")
}

/// ssh 通用参数：BatchMode（绝不弹交互提示）、快速超时、known_hosts 走本仓文件、
/// 首连不静默信任（yes 而非 accept-new——信任动作已由指纹确认流程完成）。
/// known_hosts 文件由确认流程保证存在（append_known_host 会建父目录）。
pub(crate) fn ssh_base_args(kh: &Path) -> Vec<String> {
    vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=5".into(),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
        "-o".into(),
        format!("UserKnownHostsFile={}", kh.display()),
    ]
}

/// ssh-keyscan 取主机指纹（默认算法一条）。失败（超时/不可达）返回 Err。
async fn keyscan(host: &str) -> Result<String, String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        Command::new("ssh-keyscan")
            .arg("-T")
            .arg("6")
            .arg(host)
            .output(),
    )
    .await
    .map_err(|_| "ssh-keyscan 超时（主机不可达或 22 端口不通）".to_string())?
    .map_err(|e| format!("启动 ssh-keyscan 失败：{e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ssh-keyscan 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .ok_or_else(|| "ssh-keyscan 无输出（主机可能不是 OpenSSH 服务）".to_string())?;
    Ok(line)
}

/// known_hosts 里该主机已有的键行（可能多条算法）。
fn known_host_lines(kh: &Path, host: &str) -> Vec<String> {
    let Ok(content) = std::fs::read_to_string(kh) else {
        return Vec::new();
    };
    content
        .lines()
        .filter(|l| {
            !l.trim().is_empty() && !l.starts_with('#') && l.split_whitespace().next() == Some(host)
        })
        .map(str::to_string)
        .collect()
}

/// 指纹是否匹配：known_hosts 已有行里任一行的 base64 blob 与新扫的一致。
/// （ssh-keyscan 默认算法可能与已存行算法不同，按 blob 比对最稳。）
fn fingerprint_matches(existing: &[String], scanned: &str) -> bool {
    let blob = |l: &str| l.split_whitespace().nth(2).unwrap_or("").to_string();
    let want = blob(scanned);
    !want.is_empty() && existing.iter().any(|l| blob(l) == want)
}

/// 落盘一条 known_hosts 行（追加；调用方已确认过指纹）。
fn append_known_host(kh: &Path, line: &str) -> Result<(), String> {
    use std::io::Write;
    if let Some(dir) = kh.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(kh)
        .map_err(|e| format!("写 known_hosts 失败：{e}"))?;
    writeln!(f, "{line}").map_err(|e| format!("写 known_hosts 失败：{e}"))?;
    Ok(())
}

/// 连通测试结果形状（给 UI）：`connected` 带 echo 回显；`needs_confirmation`
/// 带扫到的指纹，等用户确认后带 confirm 重发。
fn connected_json(output: &str) -> Value {
    json!({ "status": "connected", "output": output })
}

fn needs_confirmation_json(fingerprint: &str) -> Value {
    json!({ "status": "needs_confirmation", "fingerprint": fingerprint })
}

/// SSH 连通测试：keyscan → known_hosts 比对 →（必要时待确认）→ `echo ok`。
///
/// `confirm` = 用户已确认首连指纹：此时把扫到的键行落盘再连。
/// known_hosts 已有该主机但指纹不符 → 硬错误（中间人或主机重装），绝不静默更新。
pub async fn test_connection(
    st: &State,
    machine: &MachineRow,
    confirm: bool,
) -> Result<Value, String> {
    let kh = known_hosts_path(st);
    let scanned = keyscan(&machine.ssh_host).await?;
    let existing = known_host_lines(&kh, &machine.ssh_host);
    if existing.is_empty() {
        if !confirm {
            return Ok(needs_confirmation_json(&scanned));
        }
        append_known_host(&kh, &scanned)?;
    } else if !fingerprint_matches(&existing, &scanned) {
        return Err(format!(
            "主机 {} 的指纹与 known_hosts 已记录的不一致——可能主机重装或存在中间人，拒绝连接",
            machine.ssh_host
        ));
    }
    let target = format!("{}@{}", machine.ssh_user, machine.ssh_host);
    let mut args = ssh_base_args(&kh);
    args.push(target);
    args.push("echo ok".into());
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        Command::new("ssh").args(&args).output(),
    )
    .await
    .map_err(|_| "SSH 连接超时（10s）".to_string())?
    .map_err(|e| format!("启动 ssh 失败：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let hint = if err.contains("Host key verification failed") {
            "（known_hosts 校验失败，请删除该机器重新确认指纹）"
        } else if err.contains("Permission denied") {
            "（认证失败：检查 SSH 密钥/密码是否可用，BatchMode 下不弹密码提示）"
        } else {
            ""
        };
        return Err(format!("SSH 失败：{}{}", err.trim(), hint));
    }
    Ok(connected_json(String::from_utf8_lossy(&out.stdout).trim()))
}

/// 在远端以 `sh -s` 读 stdin 执行一段 POSIX 脚本，返回 stdout 原始字节。
///
/// 脚本一律是编译期常量（片③扫描器用），不拼用户输入、不走 shell 引号；
/// ssh 纪律与连通测试同一套：接口/认证/主机指纹错误统一折叠成人话 Err。
pub(crate) async fn run_script(
    st: &State,
    machine: &MachineRow,
    script: &str,
    timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
    use std::process::Stdio;
    let kh = known_hosts_path(st);
    let target = format!("{}@{}", machine.ssh_user, machine.ssh_host);
    let mut args = ssh_base_args(&kh);
    args.push(target);
    args.push("sh -s".into());
    let fut = async {
        let mut child = Command::new("ssh")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动 ssh 失败：{e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(script.as_bytes())
                .await
                .map_err(|e| format!("写 ssh stdin 失败：{e}"))?;
        }
        child
            .wait_with_output()
            .await
            .map_err(|e| format!("等待 ssh 输出失败：{e}"))
    };
    let out = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("SSH 超时（{}s）", timeout.as_secs()))??;
    if !out.status.success() {
        return Err(ssh_failure(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out.stdout)
}

/// SSH 非零退出的统一人话错误（扫描器与远端接管 IO 共用）。
pub(crate) fn ssh_failure(stderr: &str) -> String {
    let hint = if stderr.contains("Host key verification failed") {
        "（主机指纹未确认或已变化：先在机器卡做连通测试确认指纹）"
    } else if stderr.contains("Permission denied") {
        "（认证失败：BatchMode 下不弹密码提示，检查 SSH 密钥）"
    } else {
        ""
    };
    format!("SSH 失败：{}{}", stderr.trim(), hint)
}

/// 列表视图（机器行没有秘密字段，直接序列化；token_ref 是引用不是明文）。
pub fn view(m: &MachineRow) -> Value {
    serde_json::to_value(m).unwrap_or(Value::Null)
}

/// 删机器 ⇒ 它的每机每端钥匙批量停用（跨机速率面板片②：吊销留痕、不自动删）。
///
/// 按归属解析器（gateway::origin::attribution_from_key_name）筛——不二次造名字
/// 规则；本机钥匙（`接管·<端>`，机器=None）与用户自建钥匙解析不出这台机器，不碰。
/// 调用方在 `delete_machine` **成功后**调：删除失败时钥匙还属于活机器，不能停。
/// 返回新停用的把数（已停用的再停不计）。桌面 IPC 与网关 REST 两个删除出口同源。
pub fn disable_machine_keys(store: &Store, machine_id: i64) -> usize {
    let Ok(keys) = store.list_gateway_keys() else {
        return 0;
    };
    let mut disabled = 0;
    for k in keys {
        let mine = crate::gateway::origin::attribution_from_key_name(&k.name)
            .is_some_and(|(m, _)| m == Some(machine_id));
        // 只停「还在用」的：已停用的不重复写也不计数（返回的是新停用把数；
        // set_gateway_key_enabled 对已停用的行也回 true，不能拿它的返回当转变判）。
        if mine && k.enabled && store.set_gateway_key_enabled(k.id, false).unwrap_or(false) {
            disabled += 1;
        }
    }
    if disabled > 0 {
        tracing::info!(
            target: "llm_switch::machines",
            machine_id,
            disabled,
            "机器删除：批量停用每机每端钥匙（吊销留痕、不自动删）"
        );
    }
    disabled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_match_compares_blob() {
        let scanned = "host ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIScanned";
        let same = "host ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIScanned";
        let other = "host ssh-rsa AAAAB3NzaC1yc2EAAAAother";
        assert!(fingerprint_matches(&[same.into()], scanned));
        assert!(!fingerprint_matches(&[other.into()], scanned));
        assert!(!fingerprint_matches(&[], scanned));
    }

    #[test]
    fn known_host_lines_filters_by_host_and_comments() {
        let dir = std::env::temp_dir().join(format!("llm-switch-kh-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let kh = dir.join("known_hosts_machines");
        std::fs::write(
            &kh,
            "# comment\n10.0.0.1 ssh-ed25519 AAAAone\n10.0.0.2 ssh-ed25519 AAAAtwo\n",
        )
        .unwrap();
        assert_eq!(known_host_lines(&kh, "10.0.0.1").len(), 1);
        assert_eq!(known_host_lines(&kh, "10.0.0.3").len(), 0);
        assert_eq!(
            known_host_lines(&PathBuf::from("/nonexistent/kh"), "10.0.0.1").len(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_known_host_creates_and_appends() {
        let dir = std::env::temp_dir().join(format!("llm-switch-kh2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let kh = dir.join("sub").join("known_hosts_machines");
        append_known_host(&kh, "10.0.0.9 ssh-ed25519 AAAAnine").unwrap();
        append_known_host(&kh, "10.0.0.10 ssh-ed25519 AAAAten").unwrap();
        let content = std::fs::read_to_string(&kh).unwrap();
        assert_eq!(content.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删机器 ⇒ 批量停用它的每机每端钥匙（跨机速率面板片②）：只停这台机器的，
    /// 本机钥匙 / 用户钥匙 / 别台机器的都不捎带；已停用的再停不计。
    #[test]
    fn disable_machine_keys_only_touches_that_machine() {
        use crate::takeover::{machine_agent_key_name, ClientApp, AGENT_KEY_PREFIX};
        let store = Store::in_memory().unwrap();
        let n77 = machine_agent_key_name(7, ClientApp::Claude);
        let n7c = machine_agent_key_name(7, ClientApp::Codex);
        let n8c = machine_agent_key_name(8, ClientApp::Claude);
        let n_local = format!("{AGENT_KEY_PREFIX}claude");
        store.add_gateway_key(&n77, "lsk-m7-claude-x").unwrap();
        store.add_gateway_key(&n7c, "lsk-m7-codex-x").unwrap();
        store.add_gateway_key(&n8c, "lsk-m8-claude-x").unwrap();
        store.add_gateway_key(&n_local, "lsk-local-claude").unwrap();
        store.add_gateway_key("我的钥匙", "lsk-user-key-x").unwrap();
        assert_eq!(disable_machine_keys(&store, 7), 2, "这台机器的两把都该停");
        let keys = store.list_gateway_keys().unwrap();
        let of = |name: &str| keys.iter().find(|k| k.name == name).unwrap().enabled;
        assert!(!of(&n77) && !of(&n7c), "本机钥匙已停");
        assert!(of(&n8c), "别台机器的钥匙不捎带");
        assert!(of(&n_local), "本机每端钥匙不捎带");
        assert!(of("我的钥匙"), "用户自建钥匙不捎带");
        assert_eq!(disable_machine_keys(&store, 7), 0, "已停用的再停不计");
    }
}
