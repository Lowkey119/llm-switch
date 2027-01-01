//! 推理引擎远程控制通道（SSH 双地址连到 102 那台机器），halogen 与 gufo 双机位共用。
//!
//! 为什么全走 SSH：引擎绑 127.0.0.1（或容器端口映射），启停/日志/镜像操作本来就得
//! 在 102 上执行；一条通道统一「雷电 10.0.0.102 优先、局域网 192.168.31.168 兜底」
//! 的故障转移，控制台页的读（health/metrics/cache/logs）与写（启停/换版本）同构，
//! 零新增暴露面。
//!
//! 安全：进入远端 shell 的字符串要么是本文件的固定模板，要么先过白名单
//!（版本号 `^x.y.z$`、日志等级 info|debug|trace|raw、动作 start|stop|restart），
//! 杜绝注入。SSH 一律 BatchMode（绝不弹交互提示），ConnectTimeout 快速失败换轨。
//!
//! 编排留在服务旁边：版本切换的编排逻辑在 102 的 `hal-ver.sh` / `gu-ver.sh`
//!（CLI 同权可用），参数读写编排在 `hal_env.py` / `gu_env.py`，
//! 这里只负责把它们接进 IPC——与 hal.sh/gufo.sh 同一套部署自描述风格。
//!
//! 双机位：`Channel` 描述一个引擎位的脚本名 / 容器名 / ghcr 仓 / 备份键 / 端口推导。
//! halogen 与 gufo 同机互斥（分占 8731，内存只够一家）， morals 一致所以实现只有一份。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::Command;

use crate::config::HalctlCfg;

/// 上次连通的地址下标（0=雷电，1=局域网）；连不上自动换轨，连上后记住，
/// 避免雷电拔线后每次轮询都先白等一轮超时。halogen/gufo 共享（同一台机器）。
static LAST_OK: AtomicUsize = AtomicUsize::new(0);

/// 一个引擎机位的编排面：部署目录里的脚本名 / 容器名 / 官方 ghcr 仓 / 备份键。
pub struct Channel {
    /// podman 容器名。
    pub container: &'static str,
    /// 启停脚本（hal.sh / gufo.sh）。
    pub shell: &'static str,
    /// 启停参数：[start, stop, restart]；halogen 的 restart 就是裸调 `bash hal.sh`。
    pub shell_args: [&'static str; 3],
    /// 版本管理脚本（hal-ver.sh / gu-ver.sh）。
    pub ver: &'static str,
    /// 参数读写器（hal_env.py / gu_env.py）。
    pub env: &'static str,
    /// 中文日志翻译器（hal_log_cn.py / gu_log_cn.py）。
    pub log: &'static str,
    /// 参数文件里的端口键名 + 错价默认。halogen 读 halogen.env 的 HALOGEN_HOST_PORT，
    /// gufo 读 gufo.conf 的 API_PORT（写侧带引号，读侧剥引号）。
    pub port_key: &'static str,
    pub port_file: &'static str,
    /// ghcr 官方镜像仓库（remote tags 列表用）。
    pub repo: &'static str,
    /// .ver_backup.json 里的备份键（hal / gu 两键共存一个文件，互不覆盖）。
    pub backup_key: &'static str,
}

impl Channel {
    /// `bash {proj}/{shell}[ args]` 片段。
    fn shell_cmd(&self, proj: &str, args: &str) -> String {
        if args.is_empty() {
            format!("bash {}/{}", proj, self.shell)
        } else {
            format!("bash {}/{} {}", proj, self.shell, args)
        }
    }
}

/// halogen 机位（/mnt/haloen）。
///
/// **必须是 `static` 而非 `const`**：调用方拿 `std::ptr::eq(c, &HAL)` 判机位，
/// 而 `const` 在每个取引用的点内联出新副本，地址永不相等——那会让 halogen
/// 静默读到 gufo 的机位（读写 `guctl.overlay`、proj 用 gufo 的），日志与参数
/// 全打到错目录。`services::halctl::channel_of` 返回的就是这里的地址。
pub static HAL: Channel = Channel {
    container: "halogen",
    shell: "hal.sh",
    shell_args: ["start", "stop", ""],
    ver: "hal-ver.sh",
    env: "hal_env.py",
    log: "hal_log_cn.py",
    port_key: "HALOGEN_HOST_PORT",
    port_file: "halogen.env",
    repo: "peonist-ai/halogen-flash-server",
    backup_key: "hal",
};

/// gufo 机位（/mnt/data/gufo）。与 [`HAL`] 同理：`static` 保证地址可比。
pub static GU: Channel = Channel {
    container: "gufo",
    shell: "gufo.sh",
    shell_args: ["start", "stop", "restart"],
    ver: "gu-ver.sh",
    env: "gu_env.py",
    log: "gu_log_cn.py",
    port_key: "API_PORT",
    port_file: "gufo.conf",
    repo: "gufo-org/toolboxes/gufo-runtime",
    backup_key: "gu",
};

/// 通道名 → 机位（IPC 参数 ch：halogen→HAL、gufo→GU）。取值必须注册，拒绝静默兜底。
pub fn channel_of(ch: &str) -> Result<&'static Channel, String> {
    match ch.to_ascii_lowercase().as_str() {
        "halogen" | "hal" | "" => Ok(&HAL),
        "gufo" | "gu" => Ok(&GU),
        other => Err(format!("未知控制面通道：{other}（应为 halogen 或 gufo）")),
    }
}

/// 远端命令结果。
pub struct Remote {
    pub host: String,
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

impl Remote {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// stdout+stderr 合并的紧凑输出（给 UI 回显用）。
    pub fn out(&self) -> String {
        let s = format!("{}{}", self.stdout, self.stderr);
        let t = s.trim();
        if t.is_empty() {
            "(无输出)".to_string()
        } else {
            t.to_string()
        }
    }
}

async fn ssh_once(
    cfg: &HalctlCfg,
    host: &str,
    cmd: &str,
    timeout: Duration,
) -> Result<Remote, String> {
    let target = format!("{}@{}", cfg.user, host);
    let fut = async {
        let out = Command::new("ssh")
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("ConnectTimeout=5")
            .arg("-o")
            .arg("StrictHostKeyChecking=accept-new")
            .arg("-o")
            .arg("ServerAliveInterval=15")
            .arg("-o")
            .arg("ServerAliveCountMax=8")
            .arg(&target)
            .arg(cmd)
            .output()
            .await
            .map_err(|e| format!("启动 ssh 失败：{e}"))?;
        Ok::<Remote, String>(Remote {
            host: host.to_string(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code().unwrap_or(-1),
        })
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("SSH 超时（{}s）", timeout.as_secs()))?
}

/// 在 102 上执行一条命令：优先上次连通的地址，连不上（ssh 退出码 255 / 连接超时）
/// 自动换另一个地址；两个都失败才报错。远端命令自身的非零退出是真实结果，不换轨。
pub async fn run(cfg: &HalctlCfg, cmd: &str, timeout: Duration) -> Result<Remote, String> {
    if cfg.hosts.is_empty() {
        return Err("halctl.hosts 未配置".to_string());
    }
    let n = cfg.hosts.len();
    let start = LAST_OK.load(Ordering::Relaxed) % n;
    let mut last_err = String::new();
    for i in 0..n {
        let idx = (start + i) % n;
        let host = &cfg.hosts[idx];
        match ssh_once(cfg, host, cmd, timeout).await {
            // 255 = ssh 自身失败（连不上/认证失败），属于链路问题 → 换轨
            Ok(r) if r.code == 255 => last_err = format!("{host}: {}", r.stderr.trim()),
            Ok(r) => {
                LAST_OK.store(idx, Ordering::Relaxed);
                return Ok(r);
            }
            Err(e) => last_err = format!("{host}: {e}"),
        }
    }
    Err(format!("两个地址都连不上（{last_err}）"))
}

/// 版本号白名单：恰好三段、每段非空纯数字。tag 会进远端 shell，必须先过这道闸。
pub fn valid_tag(tag: &str) -> bool {
    let parts: Vec<&str> = tag.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// 端口跟引擎参数文件的端口键走（与 hal.sh / gufo.sh 同一套推导），缺省 8731。
/// gufo 写侧给端口值带引号（conf 会被 source），读侧 tr 剥掉。
fn port_prefix(ch: &Channel, proj: &str) -> String {
    format!(
        "P=$(grep -E '^{key}=' {proj}/{file} 2>/dev/null | tail -1 | cut -d= -f2- | tr -d '\\\"'); \
         P=${{P:-8731}}; ",
        key = ch.port_key,
        proj = proj,
        file = ch.port_file
    )
}

/// status 的远端命令：先取容器状态，**只有本引擎在跑才 curl 端口**。
/// 端口是两引擎共用的 8731——halogen 在跑时 curl 8731 拿到的是 halogen 的 health/metrics，
/// gufo 面板会把它当成自己的 KV 池/速率显示（实报串台）。停着就整段不输出——
/// section 缺标记返回空 → health/cache=null、metrics={}，面板如实显示 —。
fn status_cmd(ch: &Channel, proj: &str) -> String {
    format!(
        "{pre}S=$(podman ps --filter name={c} --format '{{{{.Status}}}}' | head -1); \
         echo __PS__; echo \"$S\"; \
         if [ -n \"$S\" ]; then \
         echo __HEALTH__; curl -s -m 4 http://127.0.0.1:$P/health || true; echo; \
         echo __CACHE__; curl -s -m 4 http://127.0.0.1:$P/cache || true; echo; \
         echo __METRICS__; curl -s -m 4 http://127.0.0.1:$P/metrics | grep -E '^(llamacpp|halogen):' || true; \
         fi",
        pre = port_prefix(ch, proj),
        c = ch.container
    )
}

/// 控制台快照：容器状态 +（仅当本引擎在跑）/health + /cache + /metrics，一次 SSH 往返全拿。
///
/// health/cache 原样透传（前端按需取字段，引擎加字段不用改这里）；
/// metrics 把 `llamacpp:` / `halogen:` 计数器解析成 name→f64 映射
///（gufo 全部走 llamacpp: 前缀，grep 同式命中）。
pub async fn status(cfg: &HalctlCfg, ch: &'static Channel) -> Result<Value, String> {
    let cmd = status_cmd(ch, &cfg.proj);
    let r = run(cfg, &cmd, Duration::from_secs(25)).await?;
    let ps = section(&r.stdout, "__PS__");
    let mut health = parse_json(section(&r.stdout, "__HEALTH__"));
    let cache = parse_json(section(&r.stdout, "__CACHE__"));
    let metrics = parse_prometheus(section(&r.stdout, "__METRICS__"));
    // 巨型目录字段对面板无意义，砍掉省得每次轮询搬运
    if let Some(h) = health.as_mut().and_then(|v| v.as_object_mut()) {
        h.remove("structured_output");
        h.remove("endpoints");
        h.remove("modes");
        h.remove("chat_template");
    }
    Ok(json!({
        "reachable": true,
        "host": r.host,
        "running": !ps.trim().is_empty(),
        "container": ps.trim(),
        "health": health,
        "cache": cache,
        "metrics": metrics,
    }))
}

/// 日志尾读：复用 102 上现成的中文翻译器（hal_log_cn.py / gu_log_cn.py，stdin→stdout），
/// 前端只负责展示——渲染逻辑只有一份，CLI（hal.sh log / gufo.sh log）与控制台永远同口径。
pub async fn logs(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    tail: u32,
    level: &str,
) -> Result<Value, String> {
    let tail = tail.clamp(10, 2000);
    let cmd = match level {
        "raw" => format!("podman logs -t --tail {tail} {}", ch.container),
        lv => {
            let lv = match lv {
                "debug" | "trace" => lv,
                _ => "info",
            };
            format!(
                "podman logs -t --tail {tail} {c} | python3 {proj}/{log} {lv}",
                c = ch.container,
                proj = cfg.proj,
                log = ch.log
            )
        }
    };
    let r = run(cfg, &cmd, Duration::from_secs(30)).await?;
    let lines: Vec<&str> = r.stdout.lines().collect();
    // 失败原因必须带回去：gufo 停止时容器会被删掉，`podman logs gufo` 直接报
    // 「no such container」，而错误走 stderr。只回 stdout 的话前端只能显示
    // 「该等级下暂无日志行」，把真实原因藏得干干净净（用户口径：gufo 日志不显示）。
    let error = if r.ok() {
        None
    } else {
        let t = r.out();
        let t = if t.trim().is_empty() {
            format!("读取 {} 日志失败（远端无输出）", ch.container)
        } else {
            t.trim().to_string()
        };
        Some(if t.contains("no such container") {
            format!(
                "{} 容器不存在——引擎停止时容器会被删除，日志只在容器存在时有；先启动引擎再看",
                ch.container
            )
        } else {
            t
        })
    };
    Ok(json!({ "lines": lines, "host": r.host, "error": error }))
}

/// 启停控制。start/restart 会阻塞到引擎就绪（冷启动约 1~5 分钟，各启动脚本内部
/// 等待上限 900s），所以超时给足；UI 期间禁用按钮并显示进度文案。
pub async fn control(cfg: &HalctlCfg, ch: &'static Channel, action: &str) -> Result<Value, String> {
    let (args, secs) = match action {
        "stop" => (ch.shell_args[1], 180u64),
        "start" => (ch.shell_args[0], 960),
        "restart" => (ch.shell_args[2], 960),
        _ => return Err("动作需为 start/stop/restart".to_string()),
    };
    let r = run(
        cfg,
        &ch.shell_cmd(&cfg.proj, args),
        Duration::from_secs(secs),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out(), "host": r.host }))
}

/// 版本信息：当前 tag + 本地镜像列表 + 永久备份槽（来自 102）+ 官方 tag 列表（Mac 直连 ghcr）。
pub async fn versions(cfg: &HalctlCfg, ch: &'static Channel) -> Result<Value, String> {
    let show_cmd = format!("bash {}/{} show", cfg.proj, ch.ver);
    let local_fut = run(cfg, &show_cmd, Duration::from_secs(30));
    let (local, remote) = tokio::join!(local_fut, remote_tags(ch.repo));
    let r = local?;
    let mut it = r.stdout.splitn(3, "__SEP__");
    let current = it.next().unwrap_or("").trim().to_string();
    let locals: Vec<String> = it
        .next()
        .unwrap_or("")
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let backup_raw = it.next().unwrap_or("").trim();
    let backup = parse_json(backup_raw).and_then(|b| b.get(ch.backup_key).cloned());
    let (remote_tags, remote_err) = match remote {
        Ok(t) => (t, None),
        Err(e) => (vec![], Some(e)),
    };
    Ok(json!({
        "current": current,
        "local": locals,
        "backup": backup,
        "remote": remote_tags,
        "remote_error": remote_err,
        "host": r.host,
    }))
}

/// 切到指定版本（更新与恢复共用；恢复=切回备份槽 tag）。缺镜像先 pull，可能数分钟。
pub async fn switch_version(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    tag: &str,
) -> Result<Value, String> {
    if !valid_tag(tag) {
        return Err("版本号格式不合法（需 x.y.z）".to_string());
    }
    let cmd = format!("bash {}/{} set {}", cfg.proj, ch.ver, tag);
    let r = run(cfg, &cmd, Duration::from_secs(2700)).await?;
    Ok(json!({ "ok": r.ok(), "output": r.out(), "host": r.host }))
}

/// 把当前版本钉进永久备份槽。
pub async fn backup_set(cfg: &HalctlCfg, ch: &'static Channel) -> Result<Value, String> {
    let r = run(
        cfg,
        &format!("bash {}/{} backup", cfg.proj, ch.ver),
        Duration::from_secs(30),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out() }))
}

/// 从备份槽恢复：目标 tag 由 102 端从文件读取，不信任前端传参。
pub async fn restore(cfg: &HalctlCfg, ch: &'static Channel) -> Result<Value, String> {
    let r = run(
        cfg,
        &format!("bash {}/{} restore", cfg.proj, ch.ver),
        Duration::from_secs(2700),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out() }))
}

/// 删除一个本地镜像（备份引擎版本，腾磁盘用）。
///
/// 这里只挡版本号格式；「启动脚本正指向的版本」与「运行中容器在用的镜像」由 102 端
/// 的 `del` 再挡一道——只有那边看得见 podman 现场。删的是 tag，同一镜像的其它 tag
/// 不受影响（`podman rmi` 对多 tag 镜像只解绑本 tag）。
pub async fn image_delete(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    tag: &str,
) -> Result<Value, String> {
    if !valid_tag(tag) {
        return Err("版本号格式不合法（需 x.y.z）".to_string());
    }
    let cmd = format!("bash {}/{} del {}", cfg.proj, ch.ver, tag);
    let r = run(cfg, &cmd, Duration::from_secs(180)).await?;
    Ok(json!({ "ok": r.ok(), "output": r.out(), "host": r.host }))
}

// ── 参数与环境变量（halogen.env / gufo.conf + 命名预设）─────────────────
//
// 编排逻辑在 102 的 hal_env.py / gu_env.py（白名单/校验/写盘/预设存储都在那，
// CLI 同权），这里只搬运：spec+show+preset-list 一次往返全拿；写路径经 heredoc 传 JSON。
// serde_json 紧凑输出保证单行，heredoc 定界符单独成行 → 值里带引号/换义都安全。

fn env_cmd(ch: &Channel, proj: &str, sub: &str, payload: &Value) -> String {
    format!(
        "python3 {}/{} {} <<'HALJSON'\n{}\nHALJSON",
        proj, ch.env, sub, payload
    )
}

/// 参数面板快照：规格（分组白名单）+ 当前值 + 预设列表，一次 SSH。
pub async fn env(cfg: &HalctlCfg, ch: &'static Channel) -> Result<Value, String> {
    let e = ch.env;
    let cmd = format!(
        "python3 {p}/{e} spec; echo __SEP__; python3 {p}/{e} show; echo __SEP__; python3 {p}/{e} preset-list",
        p = cfg.proj
    );
    let r = run(cfg, &cmd, Duration::from_secs(25)).await?;
    if !r.ok() {
        return Err(r.out());
    }
    let mut it = r.stdout.splitn(3, "__SEP__");
    let spec: Value = serde_json::from_str(it.next().unwrap_or("").trim()).unwrap_or(json!([]));
    let values: Value = serde_json::from_str(it.next().unwrap_or("").trim()).unwrap_or(json!({}));
    let presets: Value = serde_json::from_str(it.next().unwrap_or("").trim()).unwrap_or(json!([]));
    Ok(json!({ "spec": spec, "values": values, "presets": presets, "host": r.host }))
}

/// 「模型·*」参数槽预设里的模型三键（hal_env.py preset-list 随项回传）。
/// 预设名即档位切换落点：后端页模型开关 → 该预设 → preset-apply。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ModelPreset {
    /// 预设名（如「模型·Qwen4」）。
    pub preset: String,
    /// HALOGEN_CHECKPOINT（空 = 吃引擎默认，Flash-Next 档为空）。
    pub ck: String,
    /// HALOGEN_MODEL_ID = 引擎 `/v1/models` 报的上游模型 id。
    pub model_id: String,
    /// HALOGEN_TOKENIZER。
    pub tokenizer: String,
}

/// 从 [`env`] 回包提取模型档位预设。
/// 无 `model` 字段的预设（旧版 hal_env.py、非档位预设如「推荐参数」）一律跳过——不猜。
pub fn model_presets(env: &Value) -> Vec<ModelPreset> {
    env["presets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let m = p.get("model")?;
                    let model_id = m["modelId"].as_str().filter(|s| !s.is_empty())?;
                    Some(ModelPreset {
                        preset: p["name"].as_str()?.to_string(),
                        ck: m["ck"].as_str().unwrap_or("").to_string(),
                        model_id: model_id.to_string(),
                        tokenizer: m["tokenizer"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 保存参数编辑（空值=移除键跟随默认）；写 halogen.env / gufo.conf，重启后生效。
pub async fn env_save(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    values: Value,
) -> Result<Value, String> {
    let r = run(
        cfg,
        &env_cmd(ch, &cfg.proj, "write", &json!({ "values": values })),
        Duration::from_secs(30),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out() }))
}

/// 把当前编辑存成命名预设（预设不含 API 密钥）。
pub async fn env_preset_save(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    name: &str,
    values: Value,
) -> Result<Value, String> {
    let r = run(
        cfg,
        &env_cmd(
            ch,
            &cfg.proj,
            "preset-save",
            &json!({ "name": name, "values": values }),
        ),
        Duration::from_secs(30),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out() }))
}

/// 删除命名预设。
pub async fn env_preset_del(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    name: &str,
) -> Result<Value, String> {
    let r = run(
        cfg,
        &env_cmd(ch, &cfg.proj, "preset-del", &json!({ "name": name })),
        Duration::from_secs(30),
    )
    .await?;
    Ok(json!({ "ok": r.ok(), "output": r.out() }))
}

/// 一键应用预设：写参数后若在跑则重启（应用=立即生效的语义）；停止状态只写不启。
pub async fn env_preset_apply(
    cfg: &HalctlCfg,
    ch: &'static Channel,
    name: &str,
) -> Result<Value, String> {
    let r = run(
        cfg,
        &env_cmd(ch, &cfg.proj, "preset-apply", &json!({ "name": name })),
        Duration::from_secs(60),
    )
    .await?;
    if !r.ok() {
        return Err(r.out());
    }
    let mut log = r.out();
    let ps = run(
        cfg,
        &format!(
            "podman ps --filter name={c} --format '{{{{.Names}}}}' | grep -cx {c} || true",
            c = ch.container
        ),
        Duration::from_secs(20),
    )
    .await?;
    if ps.stdout.trim() == "1" {
        log.push_str("\n重启加载新参数…\n");
        let rs = run(
            cfg,
            &ch.shell_cmd(&cfg.proj, ch.shell_args[2]),
            Duration::from_secs(960),
        )
        .await?;
        log.push_str(&rs.out());
        if !rs.ok() {
            return Ok(json!({ "ok": false, "output": log }));
        }
    } else {
        log.push_str(&format!("\n{} 未运行，仅写入参数", ch.container));
    }
    Ok(json!({ "ok": true, "output": log }))
}

// ─────────────────────────────────────────────────────────────────────────────
// 编排层（计划《网页版远程操控》片⑤）：机位分派、切档对齐链、互斥切换、机位配置。
// 桌面 IPC 与网关 REST 转调同一函数（同源同口径由结构成立）；本层不受 gui 门控。
// ─────────────────────────────────────────────────────────────────────────────

/// settings 键：模型档位预设映射（上游模型 id → ModelPreset），refresh_one 扫描落库，
/// `hal_model_switch` 据此把「模型开关」翻成「预设套用」。
pub const MODEL_PRESETS_SETTING: &str = "hal.model_presets";

/// ch 参数 → (该机位的**生效**配置, 机位描述)。halogen 缺省。
///
/// 读的是 State 上的热改层（config.yaml 打底 + settings 覆盖），不是 `st.config`：
/// 用户的机器地址、内网与端口未必和出厂事实一致，必须能在运行时改而不用手编 YAML。
/// 返回所有权拷贝而非引用——RwLock 守卫不能外泄给 await。
pub fn dispatch(
    st: &crate::gateway::State,
    ch: Option<String>,
) -> Result<(HalctlCfg, &'static Channel), String> {
    let c = channel_of(ch.as_deref().unwrap_or("halogen"))?;
    let guard = if std::ptr::eq(c, &HAL) {
        st.halctl.read().map_err(|e| e.to_string())?
    } else {
        st.guctl.read().map_err(|e| e.to_string())?
    };
    Ok((guard.clone(), c))
}

/// 机位配置视图：生效值 + 出厂默认 + 是否被改过（设置界面回填用）。
#[derive(serde::Serialize)]
pub struct HalctlCfgView {
    /// 通道名（halogen / gufo）。
    pub ch: String,
    /// 当前生效配置。
    pub effective: HalctlCfg,
    /// config.yaml 里的出厂事实（界面用来标「与默认不同」）。
    pub default: HalctlCfg,
    /// 是否已被用户改过（settings 覆盖层存在）。
    pub overridden: bool,
}

pub fn cfg_view(st: &crate::gateway::State, ch: &str) -> Result<HalctlCfgView, String> {
    let c = channel_of(ch)?;
    let hal = std::ptr::eq(c, &HAL);
    let eff = (if hal {
        st.halctl.read()
    } else {
        st.guctl.read()
    })
    .map_err(|e| e.to_string())?
    .clone();
    let base = if hal {
        st.config.halctl.clone()
    } else {
        st.config.guctl.clone()
    };
    let key = if hal {
        "halctl.overlay"
    } else {
        "guctl.overlay"
    };
    Ok(HalctlCfgView {
        ch: c.container.to_string(),
        overridden: matches!(st.store.get_setting(key), Ok(Some(_))),
        effective: eff,
        default: base,
    })
}

/// 改机位配置：校验 → 落 settings 覆盖层 → 更新内存热改层 → 记运行日志。
/// 不碰 config.yaml（那是用户手编的那层，界面改动走 settings，重启后依旧生效）。
pub async fn cfg_set(
    st: &crate::gateway::State,
    ch: Option<String>,
    hosts: Vec<String>,
    user: String,
    proj: String,
) -> Result<HalctlCfgView, String> {
    let name = ch.as_deref().unwrap_or("halogen");
    let c = channel_of(name)?;
    let hal = std::ptr::eq(c, &HAL);
    let key = if hal {
        "halctl.overlay"
    } else {
        "guctl.overlay"
    };

    // 校验从严：地址空、含空白、用户名为空、目录非绝对路径，都是把链路配死的常见坑。
    let hosts: Vec<String> = hosts
        .iter()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect();
    if hosts.is_empty() {
        return Err("至少填一个 SSH 地址".into());
    }
    if hosts.iter().any(|h| h.split_whitespace().count() > 1) {
        return Err("SSH 地址不能含空格（填 host 或 IP，不要带 ssh 前缀）".into());
    }
    let user = user.trim().to_string();
    if user.is_empty() {
        return Err("SSH 用户名不能为空".into());
    }
    let proj = proj.trim().trim_end_matches('/').to_string();
    if !proj.starts_with('/') {
        return Err(format!("部署目录需为绝对路径：{proj}"));
    }
    let cfg = HalctlCfg { hosts, user, proj };
    st.store
        .set_setting(
            key,
            &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let msg = format!(
        "{} 机位改为 {}（用户 {}，目录 {}）",
        c.container,
        cfg.hosts.join(" → "),
        cfg.user,
        cfg.proj
    );
    let hosts_log = cfg.hosts.clone();
    {
        let mut guard = if hal {
            st.halctl.write()
        } else {
            st.guctl.write()
        }
        .map_err(|e| e.to_string())?;
        *guard = cfg;
    }
    st.log.log(crate::gateway::log::Event {
        level: crate::gateway::log::Level::Warn,
        code: "CTL410 halctl.cfg_changed",
        message: &msg,
        request_id: None,
        backend: None,
        model: None,
        extra: json!({ "ch": c.container, "hosts": hosts_log }),
    });
    cfg_view(st, name)
}

/// 输出尾部截断（错误信息里带远端输出，太长没法看也没法存）。
fn tail_snip(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= n {
        return s.to_string();
    }
    "…".to_string() + &chars[chars.len() - n..].iter().collect::<String>()
}

/// 互斥引擎切换（一个后端两种引擎实现）：**显式**先停运行中的引擎再起目标引擎，
/// 成功后 DB 里 engine/alt_engine 互换 + capabilities 重写为目标预设（能力口径跟切）。
/// 中途失败回滚：目标起不来且原引擎切换前在跑 → 重新拉起原引擎恢复现场，错误如实报。
/// 与脚本侧互斥守卫（gufo.sh/hal.sh 谁起谁先停对方）是双保险：控制台走显式编排，
/// 不靠「顺手停」；守卫兜住 CLI 直连的场合。
pub async fn use_engine(
    st: &crate::gateway::State,
    backend: String,
    engine: String,
) -> Result<Value, String> {
    let row = st
        .store
        .list_backends()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.name == backend)
        .ok_or_else(|| format!("后端不存在：{backend}"))?;
    let cur = row.engine.as_deref().unwrap_or("halogen").to_string();
    let alt = row
        .alt_engine
        .clone()
        .ok_or_else(|| format!("后端 {backend} 没有配对的互斥引擎（alt_engine 为空）"))?;
    if engine == cur {
        return Ok(json!({ "ok": true, "engine": cur, "changed": false }));
    }
    if engine != alt {
        return Err(format!(
            "目标引擎 {engine} 不在配对内（当前 {cur} / 配对 {alt}）"
        ));
    }
    let cfg = st.config.as_ref();
    let (cfg_from, ch_from) = dispatch(st, Some(cur.clone()))?;
    let (cfg_to, ch_to) = dispatch(st, Some(engine.clone()))?;

    // 预检：链路不可达就原样退出——盲停盲起只会把在跑的引擎白白折掉。
    let was_running = status(&cfg_from, ch_from)
        .await
        .map(|s| s["running"].as_bool().unwrap_or(false))
        .map_err(|e| format!("查不到当前引擎状态，切换中止：{e}"))?;

    if was_running {
        let stop = control(&cfg_from, ch_from, "stop").await?;
        if stop["ok"].as_bool() != Some(true) {
            return Err(format!(
                "停止原引擎 {cur} 失败，切换中止（未动目标引擎）：{}",
                tail_snip(stop["output"].as_str().unwrap_or(""), 400)
            ));
        }
    }

    let start_res = control(&cfg_to, ch_to, "start").await;
    let start_ok = start_res
        .as_ref()
        .map(|v| v["ok"].as_bool() == Some(true))
        .unwrap_or(false);
    if !start_ok {
        let why = match &start_res {
            Ok(v) => tail_snip(v["output"].as_str().unwrap_or("启动失败"), 400),
            Err(e) => e.clone(),
        };
        // 回滚：切换前在跑才拉回原引擎（本来就没跑就别无中生有）。
        let mut rolled_back = false;
        if was_running {
            if let Ok(rb) = control(&cfg_from, ch_from, "start").await {
                rolled_back = rb["ok"].as_bool() == Some(true);
            }
        }
        let note = if !was_running {
            "（切换前原引擎本就未运行，保持停止）".to_string()
        } else if rolled_back {
            format!("；已回滚到原引擎 {cur}")
        } else {
            format!("；回滚 {cur} 也失败——两个引擎都没在跑，需手动处理").to_string()
        };
        return Err(format!("目标引擎 {engine} 启动失败：{why}{note}"));
    }

    // 能力表跟切：capabilities 列重写为目标引擎预设（swap_backend_engine 注释有口径）。
    let caps = crate::engine::Engine::parse(&engine)
        .map(|e| e.capabilities())
        .unwrap_or_else(|| row.capabilities.clone());
    st.store
        .swap_backend_engine(&backend, &engine, Some(&cur), &caps)
        .map_err(|e| format!("引擎已切换但落库失败（重启后会回到 {cur}）：{e}"))?;
    // DB 是真值，镜像回 yaml（与后端增删改同口径），否则重启被播种洗回旧引擎。
    crate::config::persist_backends_to_yaml(cfg, &st.store)
        .map_err(|e| format!("引擎已切到 {engine} 但 config.yaml 回写失败：{e}"))?;
    Ok(json!({
        "ok": true, "engine": engine, "changed": true, "was_running": was_running,
    }))
}

/// 后端页模型开关切档（计划 2026-12-21）：公开名 → 档位预设 → 快照当前槽 → 套用目标槽 → 对齐。
///
/// 快照语义与退役前的控制台下拉一致（先把当前 env 存回当前档预设再切，防串参）；
/// 收尾与 `halctl_env_preset_apply` 共用同一条对齐链，回包形状一致（前端 afterModelSwitch 直接消费）。
pub async fn hal_model_switch(
    st: &crate::gateway::State,
    backend: String,
    model: String,
) -> Result<Value, String> {
    let row = st
        .store
        .backend_by_name(&backend)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("后端 `{backend}` 不存在"))?;
    // halctl 切档放行按**引擎族**（评审 P1-3）：dispatch/channel_of 只认 halogen/gufo，
    // 行属性开互斥的其它引擎（mlx-serve）走脚本切档路径，绝不进 halctl 机器。
    if !crate::engine::halctl_channel_ok(row.engine.as_deref()) {
        return Err("仅互斥引擎（halogen/gufo）后端支持模型开关切档".into());
    }
    let engine = row.engine.clone().unwrap_or_else(|| "halogen".into());
    let (ctl, c) = dispatch(st, Some(engine.clone()))?;
    // 公开名 → 上游 id → 档位预设（映射由 refresh_one 扫描写入；没扫到就明说，不猜）。
    let presets: std::collections::BTreeMap<String, ModelPreset> = st
        .store
        .get_setting(MODEL_PRESETS_SETTING)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let up = row
        .aliases
        .get(&model)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| model.clone());
    let target = presets
        .get(&up)
        .ok_or_else(|| format!("模型 `{model}` 没有档位预设（先点后端行 ⟳ 重扫档位）"))?;
    // 快照当前槽：按 ck 对号当前档；ck 不对档时归到当前暴露位的预设
    // （实况对账保证暴露位 = 引擎现档；不对档形态见退役前 ModelSwitch 的 D4 注释）。
    let env = env(&ctl, c).await?;
    let mut values = env["values"].as_object().cloned().unwrap_or_default();
    let ck = values
        .get("HALOGEN_CHECKPOINT")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let current = presets
        .values()
        .find(|p| !ck.is_empty() && p.ck == ck)
        .or_else(|| {
            let exposed = row.exposed_models();
            let cur_up = exposed
                .first()
                .map(|p| row.aliases.get(p).and_then(|v| v.as_str()).unwrap_or(p));
            cur_up.and_then(|u| presets.get(u))
        })
        .cloned();
    if let Some(cur) = current {
        for (k, v) in [
            ("HALOGEN_CHECKPOINT", cur.ck),
            ("HALOGEN_MODEL_ID", cur.model_id),
            ("HALOGEN_TOKENIZER", cur.tokenizer),
        ] {
            values
                .entry(k.to_string())
                .or_insert_with(|| Value::String(v));
        }
        let w = env_preset_save(&ctl, c, &cur.preset, Value::Object(values)).await?;
        if w["ok"].as_bool() != Some(true) {
            return Err(format!(
                "当前档参数快照失败，放弃切档：{}",
                w["output"].as_str().unwrap_or("远端未给出原因")
            ));
        }
    }
    let mut r = env_preset_apply(&ctl, c, &target.preset).await?;
    if r["ok"].as_bool() != Some(true) {
        return Ok(r);
    }
    let (warnings, resynced) = align_after_switch(st, &engine).await;
    r["align_warnings"] = Value::Array(warnings);
    r["resynced"] = json!(resynced);
    Ok(r)
}

/// 切档成功后的对齐链（⟳ 同一条 `refresh_one`），preset_apply 与 hal_model_switch 共用。
/// 返回（未对齐告警，接管配置实际写入数）。
pub async fn align_after_switch(st: &crate::gateway::State, engine: &str) -> (Vec<Value>, usize) {
    // 告警走结构化字段而不是塞 output：output 是远端日志，前端只在不 ok 时读它，
    // 塞进去用户永远看不见（AGENTS §六：错误不得长得像成功）。
    let mut warnings: Vec<Value> = Vec::new();
    let mut resynced = 0usize;
    for backend in engine_backends(st, engine) {
        match crate::services::backend::refresh_one(st, &backend, "hal-switch").await {
            Ok(v) => {
                // 探活没过 / 扫描失败都不算「已对齐」——引擎停着时刷不到清单是真形态。
                if let Some(why) = unaligned(&v) {
                    tracing::warn!(target: "llm_switch::halctl", backend = %backend, why, "切档后模型清单未对齐");
                    warnings.push(json!({ "backend": backend, "why": why }));
                } else {
                    resynced += v["resynced"].as_u64().unwrap_or(0) as usize;
                    tracing::info!(target: "llm_switch::halctl", backend = %backend, "切档后模型清单已对齐");
                }
            }
            Err(e) => {
                tracing::warn!(target: "llm_switch::halctl", backend = %backend, "切档后模型清单对齐失败：{e}");
                warnings.push(json!({ "backend": backend, "why": e }));
            }
        }
    }
    (warnings, resynced)
}

/// 刷新回包里「这次没真对上清单」的原因；已对齐返回 None。
fn unaligned(v: &Value) -> Option<&'static str> {
    if v["healthy"].as_bool() != Some(true) {
        Some("引擎探活未过")
    } else if v["scan_failed"].as_bool() == Some(true) {
        Some("上游模型清单扫描失败")
    } else {
        None
    }
}

/// 该引擎位名下需要跟着刷新的后端行：**只认 `engine` / `alt_engine` 列**。
/// 不按 IP 猜——同机可能挂着指向别家的后端（实报：`zz_probe_lan` 指着同一台 102），
/// 按地址匹配会拿别家的 `/v1/models` 去摘本引擎的清单。
fn engine_backends(st: &crate::gateway::State, engine: &str) -> Vec<String> {
    st.store
        .list_backends()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| {
            is_engine_row(
                b.enabled,
                b.engine.as_deref(),
                b.alt_engine.as_deref(),
                engine,
            )
        })
        .map(|b| b.name)
        .collect()
}

/// 判定一行后端是不是该引擎位名下的。**签名里根本没有地址参数**——
/// 这就是「不按 IP 猜」的结构性保障（按地址匹配会拿同机别家的 `/v1/models`
/// 去摘本引擎的清单）。停用行不刷：它不对外服务，探活打到的是别家在应答。
fn is_engine_row(enabled: bool, engine: Option<&str>, alt: Option<&str>, want: &str) -> bool {
    enabled && (engine == Some(want) || alt == Some(want))
}

/// ghcr 匿名取官方镜像 tags（semver 过滤 + 升序）。Mac 直连，不占 SSH 通道。
/// halogen = peonist-ai/halogen-flash-server；gufo = gufo-org/toolboxes/gufo-runtime。
/// **必须跟 `Link: rel="next"` 翻页**：ghcr 每页约 100 个 tag，只取首页时
/// 新 tag 全在后面的页里（实报：0.18.23 已发布却显示「线上最新 0.18.22」）。
async fn remote_tags(repo: &str) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let tok: Value = client
        .get("https://ghcr.io/token")
        .query(&[
            ("service", "ghcr.io"),
            ("scope", &format!("repository:{repo}:pull")),
        ])
        .send()
        .await
        .map_err(|e| format!("ghcr 令牌请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("ghcr 令牌解析失败：{e}"))?;
    let token = tok.get("token").and_then(|t| t.as_str()).unwrap_or("");
    if token.is_empty() {
        return Err("ghcr 匿名令牌为空".to_string());
    }
    let mut tags: Vec<String> = Vec::new();
    let mut url = format!("https://ghcr.io/v2/{repo}/tags/list");
    // 翻页保险上限：每页约 100，20 页 = 2000 个 tag，远超真实规模；
    // Link 链若异常成环也不会无限抓。
    for _ in 0..20 {
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| format!("ghcr tags 请求失败：{e}"))?;
        let next = next_link(resp.headers());
        let body: Value = resp
            .json()
            .await
            .map_err(|e| format!("ghcr tags 解析失败：{e}"))?;
        if let Some(arr) = body.get("tags").and_then(|t| t.as_array()) {
            for t in arr.iter().filter_map(|t| t.as_str()) {
                if valid_tag(t) && !tags.iter().any(|x| x == t) {
                    tags.push(t.to_string());
                }
            }
        }
        let Some(next) = next else { break };
        // Link 里是相对路径（`/v2/...`），防御性兼容绝对 URL。
        url = if next.starts_with("http") {
            next
        } else {
            format!("https://ghcr.io{next}")
        };
    }
    tags.sort_by_key(|t| semver_key(t));
    Ok(tags)
}

/// 从 Link 响应头取 `rel="next"` 的 URL：`</v2/repo/tags/list?last=…>; rel="next"`。
fn next_link(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let raw = headers.get(reqwest::header::LINK)?.to_str().ok()?;
    for part in raw.split(',') {
        let Some((url, rest)) = part.split_once(';') else {
            continue;
        };
        if rest.contains("rel=\"next\"") || rest.contains("rel=next") {
            let u = url.trim().trim_start_matches('<').trim_end_matches('>');
            if u.is_empty() {
                return None;
            }
            return Some(u.to_string());
        }
    }
    None
}

/// 版本号比较键：`0.2.55` → `(0,2,55)`，非数字段按 0 处理。
/// `pub(crate)` 是因为应用更新检测（services/update.rs）要比 semver，
/// 全仓只此一份比较器，不许再写第二套。
pub(crate) fn semver_key(tag: &str) -> (u64, u64, u64) {
    let mut it = tag.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
    )
}

/// 按标记切段：取 `__NAME__` 之后到下一个 `__` 标记行（或结尾）的内容。
fn section<'a>(text: &'a str, marker: &str) -> &'a str {
    let Some(i) = text.find(marker) else {
        return "";
    };
    let rest = &text[i + marker.len()..];
    let end = rest.find("\n__").unwrap_or(rest.len());
    rest[..end].trim()
}

fn parse_json(s: &str) -> Option<Value> {
    if s.is_empty() {
        return None;
    }
    serde_json::from_str(s).ok()
}

/// Prometheus 文本 → name→f64（只收 llamacpp:/halogen: 前缀，跳过注释与直方图桶）。
fn parse_prometheus(text: &str) -> Value {
    let mut map = serde_json::Map::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        if let (Some(k), Some(v)) = (it.next(), it.next()) {
            if let Ok(n) = v.parse::<f64>() {
                map.insert(k.to_string(), json!(n));
            }
        }
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三种回包形态得区分开：已对齐 / 探活没过 / 扫描失败。
    /// 后两种均不得静默（实报 bug：切完档界面还显上一档，用户无从得知）。
    #[test]
    fn switch_alignment_reports_every_unaligned_shape() {
        assert_eq!(
            unaligned(&json!({"healthy": true, "scan_failed": false})),
            None
        );
        assert_eq!(unaligned(&json!({"healthy": false})), Some("引擎探活未过"));
        assert_eq!(
            unaligned(&json!({"healthy": true, "scan_failed": true})),
            Some("上游模型清单扫描失败")
        );
        // 缺字段的回包当没对上（宁可多提醒不可静默）
        assert!(unaligned(&json!({})).is_some());
    }

    #[test]
    fn switch_alignment_only_touches_rows_belonging_to_the_engine() {
        // 生效引擎命中
        assert!(is_engine_row(true, Some("halogen"), None, "halogen"));
        // 互斥配对位也要刷（切 gufo 时 halogen 行也得跟着对齐）
        assert!(is_engine_row(true, Some("halogen"), Some("gufo"), "gufo"));
        // 停用行不刷
        assert!(!is_engine_row(false, Some("halogen"), None, "halogen"));
        // 无关后端（custom 引擎）不刷：实报的 zz_probe_lan 就属这类
        assert!(!is_engine_row(true, Some("custom"), None, "halogen"));
        assert!(!is_engine_row(true, None, None, "halogen"));
    }

    /// 档位预设解析：只有带 `model` 三键且 modelId 非空的预设算档位；
    /// 非档位预设（「推荐参数」）与旧版 hal_env.py（无 model 字段）一律跳过——不猜。
    #[test]
    fn model_presets_only_reads_items_with_model_keys() {
        let env = serde_json::json!({"presets": [
            {"name": "推荐参数", "when": "x", "n": 25},
            {"name": "模型·Qwen4", "when": "y", "n": 30,
             "model": {"ck": "/m/q4.hgn", "modelId": "halogen-qwen4", "tokenizer": "/t"}},
            {"name": "模型·空", "when": "z", "n": 1,
             "model": {"ck": "", "modelId": "", "tokenizer": ""}},
        ]});
        let ps = model_presets(&env);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].preset, "模型·Qwen4");
        assert_eq!(ps[0].model_id, "halogen-qwen4");
        assert_eq!(ps[0].ck, "/m/q4.hgn");
        assert!(model_presets(&serde_json::json!({})).is_empty());
    }

    /// 机位地址回归钉：调用方（`commands::halctl`）拿 `std::ptr::eq(c, &HAL)` 分机位，
    /// 一旦 `HAL`/`GU` 退回 `const`（取引用处内联新副本）或 `channel_of` 改成返回
    /// 拷贝，这个钉就红——后果是 halogen 静默读写 gufo 的机位（日志、参数、部署目录全错）。
    #[test]
    fn channel_of_returns_the_static_channels() {
        assert!(std::ptr::eq(channel_of("halogen").unwrap(), &HAL));
        assert!(std::ptr::eq(channel_of("hal").unwrap(), &HAL));
        assert!(std::ptr::eq(channel_of("gufo").unwrap(), &GU));
        assert!(!std::ptr::eq(channel_of("halogen").unwrap(), &GU));
    }

    /// 串台回归钉：status 的 health/cache/metrics 探测必须整体在「容器在跑」守卫之后，
    /// 否则 gufo 停着时会把共用 8731 上 halogen 的数据当成自己的（实报 bug）。
    #[test]
    fn status_cmd_guards_port_probes_behind_running() {
        for ch in [&HAL, &GU] {
            let cmd = status_cmd(ch, "/proj");
            let guard = cmd.find("if [ -n \"$S\" ]").expect("running guard present");
            for marker in ["__HEALTH__", "__CACHE__", "__METRICS__"] {
                let at = cmd.find(marker).unwrap();
                assert!(at > guard, "{marker} must sit inside the running guard");
            }
            assert!(cmd.contains(&format!("name={}", ch.container)));
        }
    }

    #[test]
    fn tag_whitelist_blocks_injection() {
        assert!(valid_tag("0.18.9"));
        assert!(valid_tag("1.2.3"));
        assert!(!valid_tag("0.18"));
        assert!(!valid_tag("0.18.9; rm -rf /"));
        assert!(!valid_tag("0.18.9\""));
        assert!(!valid_tag(""));
        assert!(!valid_tag("0..9"));
    }

    #[test]
    fn next_link_parses_ghcr_pagination() {
        use reqwest::header::{HeaderMap, HeaderValue, LINK};
        let mut h = HeaderMap::new();
        h.insert(
            LINK,
            HeaderValue::from_static(
                "</v2/peonist-ai/halogen-flash-server/tags/list?last=0.18.22&n=0>; rel=\"next\"",
            ),
        );
        assert_eq!(
            next_link(&h).as_deref(),
            Some("/v2/peonist-ai/halogen-flash-server/tags/list?last=0.18.22&n=0")
        );
        // 只有 rel=next 才算；preload/其它 rel 一律忽略。
        let mut other = HeaderMap::new();
        other.insert(LINK, HeaderValue::from_static("</x>; rel=\"preload\""));
        assert_eq!(next_link(&other), None);
        assert_eq!(next_link(&HeaderMap::new()), None);
    }

    /// 真机冒烟（手动跑）：钉死 ghcr 翻页——0.18.23 发布后首页（100 个原始 tag，
    /// 过滤掉带后缀的剩 98）里没有它，只取首页的旧实现永远报「线上最新 0.18.22」
    /// （用户实报）。断言用 semver 比较，不随后续发布过期。
    #[tokio::test]
    #[ignore = "需要联网访问 ghcr"]
    async fn live_remote_tags_follows_pagination() {
        let t = remote_tags("peonist-ai/halogen-flash-server")
            .await
            .expect("remote_tags 失败");
        println!(
            "tag 总数={} 尾部={:?}",
            t.len(),
            &t[t.len().saturating_sub(3)..]
        );
        let last = t.last().map(|s| s.as_str()).unwrap_or_default();
        assert!(
            semver_key(last) > semver_key("0.18.22"),
            "翻页未生效：线上最新仍停在 {last}（旧 bug 的病征）"
        );
    }

    #[test]
    fn semver_sorts_numerically() {
        assert!(semver_key("0.18.10") > semver_key("0.18.9"));
        assert!(semver_key("1.0.0") > semver_key("0.99.99"));
    }

    #[test]
    fn sections_split_on_markers() {
        let text = "junk\n__PS__\nUp 3 hours\n__HEALTH__\n{\"status\":\"ok\"}\n__CACHE__\n";
        assert_eq!(section(text, "__PS__"), "Up 3 hours");
        assert_eq!(section(text, "__HEALTH__"), "{\"status\":\"ok\"}");
        assert_eq!(section(text, "__CACHE__"), "");
        assert_eq!(section(text, "__NOPE__"), "");
    }

    #[test]
    fn prometheus_parses_counters() {
        let text = "# HELP x\n# TYPE x counter\nllamacpp:prompt_tokens_total 1186142\nhalogen:cache_hits_total 275\nbroken line x\n";
        let v = parse_prometheus(text);
        assert_eq!(v["llamacpp:prompt_tokens_total"], json!(1186142.0));
        assert_eq!(v["halogen:cache_hits_total"], json!(275.0));
        assert!(v.get("broken").is_none());
    }

    #[test]
    fn halogen_engine_parses() {
        assert_eq!(
            crate::engine::Engine::parse("halogen"),
            Some(crate::engine::Engine::Halogen)
        );
        assert_eq!(crate::engine::Engine::Halogen.as_str(), "halogen");
        assert!(crate::engine::Engine::Halogen.is_local());
    }

    #[test]
    fn gufo_engine_parses() {
        assert_eq!(
            crate::engine::Engine::parse("gufo"),
            Some(crate::engine::Engine::Gufo)
        );
        assert_eq!(crate::engine::Engine::Gufo.as_str(), "gufo");
        assert!(crate::engine::Engine::Gufo.is_local());
        assert_eq!(
            crate::engine::Engine::Gufo.default_protocol(),
            crate::types::Protocol::OpenaiChat
        );
        assert!(crate::engine::Engine::Gufo.default_webui_path().is_none());
        // 无裸串风险：未知 engine 字符串必须落 None，而不是静默 Custom（在线计费口径）
        assert_eq!(crate::engine::Engine::parse("guffo"), None);
    }

    #[test]
    fn channel_lookup_is_strict() {
        assert!(channel_of("halogen").is_ok());
        assert!(channel_of("").is_ok());
        assert!(channel_of("gufo").is_ok());
        // 未注册通道明报错，不静默兜底（乱串打到错误机位比报错更糟）
        assert!(channel_of("qwenox").is_err());
        assert!(channel_of("drop table").is_err());
        // 两个机位的关键事实各自独立：脚本名/容器/仓/备份键互不串
        let hal = channel_of("halogen").unwrap();
        let gu = channel_of("gufo").unwrap();
        assert_eq!(hal.container, "halogen");
        assert_eq!(gu.container, "gufo");
        assert_eq!(hal.ver, "hal-ver.sh");
        assert_eq!(gu.ver, "gu-ver.sh");
        assert_eq!(hal.backup_key, "hal");
        assert_eq!(gu.backup_key, "gu");
    }

    /// 真机冒烟（手动跑）：cargo test --features gui --lib halctl -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "需要能 SSH 到 102"]
    async fn live_status_and_logs() {
        let hal = HalctlCfg::default();
        let gu = crate::config::Config::default().guctl;
        let s = status(&hal, &HAL).await.expect("status 失败");
        println!(
            "host={} running={} model={}",
            s["host"], s["running"], s["health"]["model"]
        );
        let l = logs(&hal, &HAL, 500, "info").await.expect("logs 失败");
        let n = l["lines"].as_array().map(|a| a.len()).unwrap_or(0);
        println!("日志行数={n}");
        assert!(n > 0, "日志应有内容");
        let v = versions(&hal, &HAL).await.expect("versions 失败");
        println!(
            "current={} local={} remote={}",
            v["current"],
            v["local"].as_array().map(|a| a.len()).unwrap_or(0),
            v["remote"].as_array().map(|a| a.len()).unwrap_or(0)
        );
        // 版本只断言 x.y.z 格式（写死版本号会在每一次正常升级后过期——本机 0.18.9→0.18.21 即一例）
        assert!(valid_tag(v["current"].as_str().unwrap_or_default()));
        let e = env(&hal, &HAL).await.expect("env 失败");
        println!(
            "参数组={} 键={} 预设={}",
            e["spec"].as_array().map(|a| a.len()).unwrap_or(0),
            e["values"].as_object().map(|o| o.len()).unwrap_or(0),
            e["presets"].as_array().map(|a| a.len()).unwrap_or(0)
        );
        assert!(e["spec"].as_array().map(|a| !a.is_empty()).unwrap_or(false));

        // gufo 机位：当前未运行也应快照成功（不假走 halogen 的端口/日志脚本）
        let gs = status(&gu, &GU).await.expect("gufo status 失败");
        println!("gufo host={} running={}", gs["host"], gs["running"]);
        let gl = logs(&gu, &GU, 200, "info").await.expect("gufo logs 失败");
        println!(
            "gufo 日志行数={}",
            gl["lines"].as_array().map(|a| a.len()).unwrap_or(0)
        );
        let gv = versions(&gu, &GU).await.expect("gufo versions 失败");
        println!(
            "gufo current={} remote={}（首项 {}）",
            gv["current"],
            gv["remote"].as_array().map(|a| a.len()).unwrap_or(0),
            gv["remote"]
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or_default()
        );
        let ge = env(&gu, &GU).await.expect("gufo env 失败");
        println!(
            "gufo 参数键={}",
            ge["values"].as_object().map(|o| o.len()).unwrap_or(0)
        );
    }
}
