//! dsh（DeepSeek Harness）：`~/.dsh/profiles/<profile>/cordis.patch.yml` + `~/.dsh/.credentials.yaml`。
//!
//! dsh 的 profile 是「按条目 id 覆盖、深合并」的分层（cordis 配置补丁语义），
//! 所以接管**不重写用户的任何条目**：在每个 profile 的 `cordis.patch.yml` 末尾
//! 追加一个标记块（`llm-switch` provider + 默认模型条目），重新接管先摘旧块
//! 再追新块——幂等，且用户条目的注释与格式原样保留。
//!
//! 密钥走 dsh 的凭证库 `~/.dsh/.credentials.yaml` 的 `refs.LLM_SWITCH_API_KEY`：
//! `llm-pi-ai` 的 provider 只接受 `apiKeyEnv` 凭证引用，不收字面 key。
//! 凭证文件是行级补丁，只动我们这一行，别人的凭证不碰。

use super::{read_raw, Edit, Endpoint, Evaluation, FileEval, Format, Selection, TakeoverEnv};
use std::path::PathBuf;

/// dsh 凭证库里的引用名（provider 的 apiKeyEnv 指它）。
pub const CRED_REF: &str = "LLM_SWITCH_API_KEY";
/// 标记块边界：块内全归我们，重接管整块替换。
const BEGIN: &str = "# llm-switch:begin（接管写入，重新接管会整块覆盖，请勿手改）";
const END: &str = "# llm-switch:end";

fn dsh_home(env: &TakeoverEnv) -> PathBuf {
    env.dir("DSH_HOME", ".dsh")
}

/// 要接管哪些 profile 的补丁文件：`profiles/*/cordis.patch.yml`（目录序）。
/// 一个都没有时给 default profile 兜底（接管时创建，与 gemini 同口径）。
fn profile_patches(env: &TakeoverEnv) -> Vec<PathBuf> {
    let profiles = dsh_home(env).join("profiles");
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&profiles) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        out = names
            .into_iter()
            .map(|n| profiles.join(n).join("cordis.patch.yml"))
            .filter(|p| p.is_file())
            .collect();
    }
    if out.is_empty() {
        out.push(profiles.join("default").join("cordis.patch.yml"));
    }
    out
}

fn cred_path(env: &TakeoverEnv) -> PathBuf {
    dsh_home(env).join(".credentials.yaml")
}

/// YAML 双引号标量（模型名可能带 `:` / 空格）。
fn yq(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 我们追加的标记块：llm-switch provider（清单 = 网关当前可服务模型）+ 默认模型。
fn block(ep: &Endpoint, sel: &Selection) -> String {
    let mut s = String::new();
    s.push_str(BEGIN);
    s.push('\n');
    s.push_str("- id: llm-pi-ai\n  config:\n    providers:\n      llm-switch:\n");
    s.push_str(&format!(
        "        displayName: llm-switch\n        api: openai-completions\n        baseURL: {}\n        apiKeyEnv: {CRED_REF}\n",
        ep.api_root
    ));
    if ep.models.is_empty() {
        s.push_str("        models: []\n");
    } else {
        s.push_str("        models:\n");
        for m in &ep.models {
            s.push_str(&format!(
                "        - id: {}\n          name: {}\n",
                yq(m),
                yq(m)
            ));
            if let Some(meta) = ep.meta.get(m) {
                if let Some(ctx) = meta.ctx {
                    s.push_str(&format!("          contextWindow: {ctx}\n"));
                }
                if let Some(out) = meta.output {
                    s.push_str(&format!("          maxTokens: {out}\n"));
                }
            }
        }
    }
    if let Some(d) = &sel.default {
        s.push_str(&format!(
            "- id: agent-default-model\n  config:\n    model: {}\n",
            yq(d)
        ));
    }
    s.push_str(END);
    s.push('\n');
    s
}

/// 摘掉旧标记块（begin..=end 整段；孤儿 begin 摘到文件尾）。返回 (干净文本, 是否有块)。
fn strip_block(text: &str) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let begin = lines.iter().position(|l| l.starts_with(BEGIN));
    let Some(b) = begin else {
        return (text.to_string(), false);
    };
    let e = lines
        .iter()
        .position(|l| l.starts_with(END))
        .filter(|i| *i >= b)
        .unwrap_or(lines.len() - 1);
    let mut kept: Vec<&str> = Vec::new();
    kept.extend(&lines[..b]);
    kept.extend(&lines[e + 1..]);
    (kept.join("\n"), true)
}

/// 目标全文 = 摘旧块后的原文 + 新块（末尾恰好一个空行分隔）。
fn render_patch(raw: &str, blk: &str) -> String {
    let (clean, _) = strip_block(raw);
    let clean = clean.trim_end();
    if clean.is_empty() {
        format!("{blk}\n")
    } else {
        format!("{clean}\n\n{blk}\n")
    }
}

/// 凭证行（refs 块内两空格缩进）。
fn cred_line(token: &str) -> String {
    format!("  {CRED_REF}: {}", yq(token))
}

/// 凭证是否已到位（解析读真值，比对 token）。
fn cred_has(raw: &str, token: &str) -> bool {
    serde_yaml::from_str::<serde_yaml::Value>(raw)
        .ok()
        .and_then(|v| {
            v.get("refs")?
                .get(CRED_REF)
                .and_then(|s| s.as_str())
                .map(|s| s == token)
        })
        .unwrap_or(false)
}

/// 行级凭证补丁：只动我们这一行，别人的凭证与注释不碰。
fn cred_patch(raw: &str, token: &str) -> String {
    let line = cred_line(token);
    let mut out: Vec<String> = Vec::new();
    let mut replaced = false;
    let mut in_refs = false;
    for l in raw.lines() {
        if l.starts_with("refs:") {
            in_refs = true;
            out.push(l.to_string());
            continue;
        }
        if in_refs && !l.starts_with(' ') && !l.is_empty() {
            in_refs = false;
        }
        if in_refs && !replaced && l.trim_start().starts_with(&format!("{CRED_REF}:")) {
            out.push(line.clone());
            replaced = true;
            continue;
        }
        out.push(l.to_string());
    }
    if !replaced {
        if let Some(i) = out.iter().position(|l| l.starts_with("refs:")) {
            out.insert(i + 1, line);
        } else {
            out.push("refs:".to_string());
            out.push(line);
        }
    }
    let mut s = out.join("\n");
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// 读 dsh 现在的默认模型：优先我们块里的（接管态真值），否则整文件深合并序里
/// 最后一条 `agent-default-model`。文件带 `!!js` 等自定义标签解析不动时
/// 如实给 None（未知），不拦接管。
pub fn read_selection(env: &TakeoverEnv) -> Result<Selection, String> {
    let mut default = None;
    for path in profile_patches(env) {
        let Some(text) = read_raw(&path)? else {
            continue;
        };
        let parse = |t: &str| -> Option<String> {
            let docs: Vec<serde_yaml::Value> = serde_yaml::from_str(t).ok()?;
            docs.iter().rev().find_map(|e| {
                (e.get("id")?.as_str()? == "agent-default-model")
                    .then(|| e.get("config")?.get("model")?.as_str().map(str::to_string))
                    .flatten()
            })
        };
        default = parse(&text).or_else(|| {
            // 整文件解析不动（如带 !!js 自定义标签）：只摘我们的标记块来读
            let lines: Vec<&str> = text.lines().collect();
            let b = lines.iter().position(|l| l.starts_with(BEGIN))?;
            let e = lines.iter().position(|l| l.starts_with(END))?;
            parse(&lines[b + 1..e].join("\n"))
        });
        break; // 第一个 profile 为准（多 profile 共用一份期望，别来回打架）
    }
    Ok(Selection {
        default,
        manage_tiers: false,
        ..Default::default()
    })
}

pub fn evaluate(env: &TakeoverEnv, ep: &Endpoint, sel: &Selection) -> Result<Evaluation, String> {
    let mut files = Vec::new();
    let mut edits = Vec::new();
    let blk = block(ep, sel);
    for path in profile_patches(env) {
        let raw = read_raw(&path)?;
        let rendered = render_patch(raw.as_deref().unwrap_or(""), &blk);
        let managed = raw.as_deref() == Some(rendered.as_str());
        files.push(FileEval {
            path: path.display().to_string(),
            format: Format::Text.as_str(),
            exists: raw.is_some(),
            managed,
            note: if raw.is_none() {
                "文件不存在，接管时会创建（回滚时删除）".to_string()
            } else {
                "追加/更新 llm-switch provider 与默认模型标记块（你的条目原样保留）".to_string()
            },
            ..Default::default()
        });
        if !managed {
            edits.push(Edit {
                path,
                content: rendered,
            });
        }
    }
    // --- 凭证库 ---
    let cpath = cred_path(env);
    let craw = read_raw(&cpath)?;
    let managed_c = craw.as_deref().is_some_and(|t| cred_has(t, &ep.token));
    let rendered_c = match &craw {
        Some(t) => cred_patch(t, &ep.token),
        None => format!("version: 1\nrefs:\n{}\n", cred_line(&ep.token)),
    };
    files.push(FileEval {
        path: cpath.display().to_string(),
        format: Format::Text.as_str(),
        exists: craw.is_some(),
        managed: managed_c,
        note: format!("写入 refs.{CRED_REF}（provider 的 apiKeyEnv 指它）"),
        ..Default::default()
    });
    if !managed_c {
        edits.push(Edit {
            path: cpath,
            content: rendered_c,
        });
    }
    Ok(Evaluation { files, edits })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::takeover::atomic_write_private;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn ep(port: u16) -> Endpoint {
        Endpoint {
            meta: BTreeMap::new(),
            base_root: format!("http://127.0.0.1:{port}"),
            api_root: format!("http://127.0.0.1:{port}/v1"),
            token: "tk".into(),
            models: vec!["m-one".into(), "m:two".into()],
            codex_wire_api: "chat".into(),
            direct: false,
        }
    }

    fn env(tmp: &TempDir) -> TakeoverEnv {
        TakeoverEnv::with_roots(tmp.path().to_path_buf(), tmp.path().join("backups"))
    }

    fn sel(model: &str) -> Selection {
        Selection {
            default: Some(model.into()),
            manage_tiers: false,
            ..Default::default()
        }
    }

    fn write_patch(tmp: &TempDir, content: &str) -> PathBuf {
        let p = tmp.path().join(".dsh/profiles/web/cordis.patch.yml");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn appends_block_and_keeps_user_entries() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        let p = write_patch(
            &tmp,
            "# 我的注释\n- id: ui-theme\n  config:\n    preference: dark\n",
        );
        let ev = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        let edit = ev.edits.iter().find(|x| x.path == p).unwrap();
        assert!(edit.content.contains("# 我的注释"));
        assert!(edit.content.contains("preference: dark"));
        assert!(edit.content.contains("baseURL: http://127.0.0.1:8899/v1"));
        assert!(edit.content.contains("apiKeyEnv: LLM_SWITCH_API_KEY"));
        assert!(edit.content.contains("model: \"m-one\""));
        // 写进去后再评估 = 接管态、零待写
        atomic_write_private(&edit.path, &edit.content).unwrap();
        let again = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        // profile 文件已接管态：不再有待写（凭证库还没写，允许它出现在 edits 里）
        assert!(again.edits.iter().all(|x| x.path != p), "{:?}", again.edits);
        assert!(
            again
                .files
                .iter()
                .find(|f| f.path == p.to_string_lossy())
                .unwrap()
                .managed
        );
    }

    #[test]
    fn re_takeover_replaces_block_once() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        let p = write_patch(&tmp, "- id: ui-theme\n");
        let ev = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        atomic_write_private(&p, &ev.edits.iter().find(|x| x.path == p).unwrap().content).unwrap();
        // 切档再接管：块只有一份，模型换了
        let ev2 = evaluate(&e, &ep(8899), &sel("m:two")).unwrap();
        let c = &ev2.edits.iter().find(|x| x.path == p).unwrap().content;
        assert_eq!(c.matches("llm-switch:begin").count(), 1);
        assert!(c.contains("model: \"m:two\""));
        assert!(!c.contains("model: \"m-one\""));
    }

    #[test]
    fn credentials_merge_keeps_other_refs() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        let c = tmp.path().join(".dsh/.credentials.yaml");
        std::fs::create_dir_all(c.parent().unwrap()).unwrap();
        std::fs::write(&c, "version: 1\nrefs:\n  OTHER_KEY: keep\n").unwrap();
        let ev = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        let edit = ev.edits.iter().find(|x| x.path == c).unwrap();
        assert!(edit.content.contains("OTHER_KEY: keep"));
        assert!(edit.content.contains("LLM_SWITCH_API_KEY: \"tk\""));
        atomic_write_private(&c, &edit.content).unwrap();
        assert!(cred_has(&std::fs::read_to_string(&c).unwrap(), "tk"));
        // 同 token 再评估：凭证已到位，不再有对凭证文件的待写
        assert!(evaluate(&e, &ep(8899), &sel("m-one"))
            .unwrap()
            .edits
            .iter()
            .all(|x| x.path != c));
        // 换 token 再评估：原位改写，不重复
        let mut ep2 = ep(8899);
        ep2.token = "tk2".into();
        let ev2 = evaluate(&e, &ep2, &sel("m-one")).unwrap();
        let e2 = ev2.edits.iter().find(|x| x.path == c).unwrap();
        assert_eq!(e2.content.matches("LLM_SWITCH_API_KEY").count(), 1);
        assert!(e2.content.contains("tk2"));
        assert!(e2.content.contains("OTHER_KEY: keep"));
    }

    #[test]
    fn read_selection_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        let p = write_patch(&tmp, "- id: ui-theme\n  config:\n    preference: dark\n");
        let ev = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        atomic_write_private(&p, &ev.edits.iter().find(|x| x.path == p).unwrap().content).unwrap();
        assert_eq!(
            read_selection(&e).unwrap().default.as_deref(),
            Some("m-one")
        );
    }

    #[test]
    fn read_selection_from_user_entry() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        write_patch(
            &tmp,
            "- id: agent-default-model\n  config:\n    model: user-model\n",
        );
        assert_eq!(
            read_selection(&e).unwrap().default.as_deref(),
            Some("user-model")
        );
    }
}
