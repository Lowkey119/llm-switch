//! 远端接管的字节通道（计划 2026-12-28-跨机 D1 / 片④）：
//! 编译期常量 POSIX 脚本 + base64 过 SSH stdin/stdout，读写都是 `Vec<u8>` 不经
//! lossy 转换；`RemoteIo` 把同步接管代码的 `TakeoverIo` 调用映射到 SSH，
//! 并用预取缓存（基线）在写回前重读比对，漂移则放弃本轮。

use super::TakeoverIo;
use crate::gateway::State;
use crate::types::MachineRow;
use base64::Engine as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const B64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

/// 跑一段 stdin 脚本的通道（本地测试用 `sh -s`，线上用 `ssh ... sh -s`）。
pub trait ScriptRunner: std::fmt::Debug + Send + Sync {
    fn run(&self, script: &str, timeout: Duration) -> Result<Vec<u8>, String>;
}

/// 本地 `sh -s`：测试用，与远端协议完全同构。
#[derive(Debug, Default)]
pub struct LocalShRunner;

impl ScriptRunner for LocalShRunner {
    fn run(&self, script: &str, timeout: Duration) -> Result<Vec<u8>, String> {
        let mut cmd = Command::new("sh");
        cmd.arg("-s");
        run_stdin_script(cmd, script, timeout, "本地 sh", |stderr| {
            format!("sh 脚本失败：{}", stderr.trim())
        })
    }
}

/// 远端 `ssh`（known_hosts 严格校验，复用机器管理的 ssh 参数口径）。
#[derive(Debug, Clone)]
pub struct SshRunner {
    args: Vec<String>,
}

impl SshRunner {
    pub fn new(st: &State, machine: &MachineRow) -> Self {
        use crate::services::machines::{known_hosts_path, ssh_base_args};
        let kh = known_hosts_path(st);
        let target = format!("{}@{}", machine.ssh_user, machine.ssh_host);
        let mut args = ssh_base_args(&kh);
        args.push(target);
        Self { args }
    }
}

impl ScriptRunner for SshRunner {
    fn run(&self, script: &str, timeout: Duration) -> Result<Vec<u8>, String> {
        let mut cmd = Command::new("ssh");
        cmd.args(&self.args);
        cmd.arg("sh -s");
        run_stdin_script(cmd, script, timeout, "SSH", |stderr| {
            crate::services::machines::ssh_failure(stderr)
        })
    }
}

/// 统一跑「stdin 喂脚本 → 收 stdout 原始字节」并带超时（线程读管道防死锁）。
fn run_stdin_script(
    mut cmd: Command,
    script: &str,
    timeout: Duration,
    label: &str,
    fail_msg: impl Fn(&str) -> String,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("启动{label}失败：{e}"))?;
    let stdin = child.stdin.take();
    let input = script.as_bytes().to_vec();
    let writer = std::thread::spawn(move || {
        if let Some(mut s) = stdin {
            let _ = s.write_all(&input);
        }
    });
    let stdout = child.stdout.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut o) = stdout {
            let _ = o.read_to_end(&mut buf);
        }
        buf
    });
    let stderr = child.stderr.take();
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{label}超时（{}s）", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待{label}失败：{e}"));
            }
        }
    };
    let _ = writer.join();
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(fail_msg(&String::from_utf8_lossy(&stderr)))
    }
}

fn b64(s: &str) -> String {
    B64.encode(s.as_bytes())
}

fn path_preamble(path: &Path) -> String {
    // 路径经 base64 进脚本，不拼 shell 引号（路径可含空格/单引号）。
    format!(
        "p=$(printf '%s' '{}' | base64 -d) || exit 1\n",
        b64(&path.display().to_string())
    )
}

pub fn read_script(path: &Path) -> String {
    format!(
        "{}if [ ! -e \"$p\" ]; then\n  printf 'N\\n'\nelif [ -f \"$p\" ]; then\n  printf 'F\\n'\n  base64 < \"$p\" | tr -d '\\n'\n  printf '\\n'\nelse\n  printf 'E\\n'\nfi\n",
        path_preamble(path)
    )
}

pub fn parse_read_output(path: &Path, out: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let text = String::from_utf8_lossy(out);
    if text.trim() == "N" {
        return Ok(None);
    }
    if text.trim() == "E" {
        return Err(format!("远端 {} 存在但不是常规文件", path.display()));
    }
    let Some(rest) = text.strip_prefix("F\n") else {
        return Err(format!(
            "远端读取输出无法识别：{}",
            text.chars().take(80).collect::<String>()
        ));
    };
    let payload: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
    B64.decode(payload)
        .map(Some)
        .map_err(|e| format!("远端读回内容 base64 解码失败：{e}"))
}

pub fn write_script(path: &Path, data: &[u8]) -> String {
    format!(
        "{}mkdir -p \"$(dirname \"$p\")\" || exit 1\nt=\"$p.tmp-$$\"\nbase64 -d > \"$t\" <<'LLMSW_B64_EOF'\n{}\nLLMSW_B64_EOF\nrc=$?\nif [ $rc -ne 0 ]; then rm -f \"$t\"; exit $rc; fi\nchmod 600 \"$t\" 2>/dev/null || true\nmv -f \"$t\" \"$p\" || {{ rm -f \"$t\"; exit 1; }}\n",
        path_preamble(path),
        B64.encode(data)
    )
}

pub fn delete_script(path: &Path) -> String {
    format!("{}rm -f \"$p\"\n", path_preamble(path))
}

pub fn list_script(path: &Path) -> String {
    format!(
        "{}if [ ! -d \"$p\" ]; then\n  printf 'N\\n'\n  exit 0\nfi\nprintf 'L\\n'\nfor d in \"$p\"/* \"$p\"/.[!.]* \"$p\"/..?*; do\n  [ -e \"$d\" ] || [ -L \"$d\" ] || continue\n  n=${{d##*/}}\n  if [ -d \"$d\" ]; then\n    printf 'D\\t%s\\n' \"$(printf '%s' \"$n\" | base64 | tr -d '\\n')\"\n  else\n    printf 'F\\t%s\\n' \"$(printf '%s' \"$n\" | base64 | tr -d '\\n')\"\n  fi\ndone\n",
        path_preamble(path)
    )
}

pub fn parse_list_output(out: &[u8]) -> Result<Vec<(String, bool)>, String> {
    let text = String::from_utf8_lossy(out);
    if text.trim() == "N" {
        return Ok(Vec::new());
    }
    let mut lines = text.lines();
    match lines.next().map(str::trim) {
        Some("L") => {}
        other => return Err(format!("远端目录输出无法识别：{}", other.unwrap_or(""))),
    }
    let mut entries = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let Some((kind, name_b64)) = line.split_once('\t') else {
            return Err("远端目录行格式错误".into());
        };
        let is_dir = match kind {
            "D" => true,
            "F" => false,
            _ => return Err("远端目录行类型错误".into()),
        };
        let name = B64
            .decode(name_b64.trim())
            .map_err(|e| format!("远端文件名 base64 解码失败：{e}"))?;
        entries.push((String::from_utf8_lossy(&name).to_string(), is_dir));
    }
    Ok(entries)
}

pub fn mkdir_script(path: &Path) -> String {
    format!(
        "{}mkdir -p \"$p\" || exit 1\nchmod 700 \"$p\" 2>/dev/null || true\n",
        path_preamble(path)
    )
}

pub fn remove_dir_script(path: &Path) -> String {
    format!(
        "{}if [ ! -e \"$p\" ] && [ ! -L \"$p\" ]; then\n  printf 'N\\n'\n  exit 0\nfi\nrm -rf \"$p\" || exit 1\nprintf 'O\\n'\n",
        path_preamble(path)
    )
}

/// 远端 `TakeoverIo`：脚本全走注入的 `ScriptRunner`；`prefetch` 兼作基线缓存。
#[derive(Debug)]
pub struct RemoteIo {
    runner: Arc<dyn ScriptRunner>,
    timeout: Duration,
    prefetch: Mutex<HashMap<PathBuf, Option<Vec<u8>>>>,
}

impl RemoteIo {
    pub fn new(runner: Arc<dyn ScriptRunner>, timeout: Duration) -> Self {
        Self {
            runner,
            timeout,
            prefetch: Mutex::new(HashMap::new()),
        }
    }

    pub fn seed_prefetch(&self, path: PathBuf, data: Option<Vec<u8>>) {
        self.lock().insert(path, data);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Option<Vec<u8>>>> {
        self.prefetch.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read_remote(&self, path: &Path) -> Result<Option<Vec<u8>>, String> {
        let out = self.runner.run(&read_script(path), self.timeout)?;
        parse_read_output(path, &out)
    }
}

impl TakeoverIo for RemoteIo {
    fn is_remote(&self) -> bool {
        true
    }

    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>, String> {
        if let Some(hit) = self.lock().get(path).cloned() {
            return Ok(hit);
        }
        let data = self.read_remote(path)?;
        self.lock().insert(path.to_path_buf(), data.clone());
        Ok(data)
    }

    fn write(&self, path: &Path, data: Option<&[u8]>) -> Result<(), String> {
        let baseline = self.lock().get(path).cloned();
        if let Some(base) = baseline {
            let current = self.read_remote(path)?;
            if current != base {
                return Err(format!(
                    "远端 {} 在写入前已被其他改动修改，放弃本轮写回",
                    path.display()
                ));
            }
        }
        let script = match data {
            Some(bytes) => write_script(path, bytes),
            None => delete_script(path),
        };
        self.runner.run(&script, self.timeout)?;
        self.lock()
            .insert(path.to_path_buf(), data.map(|b| b.to_vec()));
        Ok(())
    }

    fn list(&self, path: &Path) -> Result<Vec<(String, bool)>, String> {
        let out = self.runner.run(&list_script(path), self.timeout)?;
        parse_list_output(&out)
    }

    fn mkdir_private(&self, path: &Path) -> Result<(), String> {
        self.runner
            .run(&mkdir_script(path), self.timeout)
            .map(|_| ())
    }

    fn remove_dir_all(&self, path: &Path) -> Result<(), String> {
        let out = self.runner.run(&remove_dir_script(path), self.timeout)?;
        match String::from_utf8_lossy(&out).trim() {
            "O" => Ok(()),
            "N" => Err("备份不存在".into()),
            other => Err(format!("远端删除目录输出无法识别：{other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io() -> RemoteIo {
        RemoteIo::new(Arc::new(LocalShRunner), Duration::from_secs(10))
    }

    #[test]
    fn read_write_delete_roundtrip_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().to_path_buf();
        let io = io();

        // 缺席
        assert_eq!(io.read(&base.join("nope")).unwrap(), None);
        // 非 UTF-8 字节原样往返（含 0x00 / 0xff），不 lossy
        let path = base.join("sub dir/配置.json");
        let bytes: Vec<u8> = vec![
            0x00, 0xff, 0xfe, b'{', b'"', 0xe4, 0xbd, 0xa0, b'"', b'}', 0x0a,
        ];
        io.write(&path, Some(&bytes)).unwrap();
        assert_eq!(io.read(&path.clone()).unwrap(), Some(bytes.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // 覆盖写
        let next = b"second\n".to_vec();
        io.write(&path, Some(&next)).unwrap();
        assert_eq!(io.read(&path).unwrap(), Some(next));
        // 删除幂等
        io.write(&path, None).unwrap();
        assert_eq!(io.read(&path).unwrap(), None);
        io.write(&path, None).unwrap();
    }

    #[test]
    fn list_and_dirs_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().to_path_buf();
        let io = io();
        // 目录不存在 → 空
        assert!(io.list(&base.join("missing")).unwrap().is_empty());
        let dir = base.join("d");
        io.mkdir_private(&dir).unwrap();
        assert!(dir.is_dir());
        io.write(&dir.join("a.txt"), Some(b"a")).unwrap();
        io.write(&dir.join(".hidden"), Some(b"h")).unwrap();
        io.mkdir_private(&dir.join("sub")).unwrap();
        let mut entries = io.list(&dir).unwrap();
        entries.sort();
        assert_eq!(
            entries,
            vec![
                (".hidden".to_string(), false),
                ("a.txt".to_string(), false),
                ("sub".to_string(), true),
            ]
        );
        io.remove_dir_all(&dir.join("sub")).unwrap();
        assert!(!dir.join("sub").exists());
        assert_eq!(
            io.remove_dir_all(&dir.join("missing")).unwrap_err(),
            "备份不存在"
        );
        io.remove_dir_all(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn prefetch_baseline_drift_rejects_write() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let io = io();
        // 预取基线（文件不存在）
        io.seed_prefetch(path.clone(), None);
        // 远端被别人改了
        std::fs::write(&path, "external").unwrap();
        let err = io.write(&path, Some(b"ours")).unwrap_err();
        assert!(err.contains("放弃本轮"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
        // 重新预取对齐基线后可写
        io.seed_prefetch(path.clone(), Some(b"external".to_vec()));
        io.write(&path, Some(b"ours")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ours");
    }

    #[test]
    fn read_dir_path_is_e() {
        let tmp = tempfile::tempdir().unwrap();
        let io = io();
        let err = io.read(tmp.path()).unwrap_err();
        assert!(err.contains("不是常规文件"), "{err}");
    }
}
