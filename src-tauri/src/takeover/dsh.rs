//! dsh（DeepSeek Harness）：`~/.dsh/profiles/<profile>/cordis.patch.yml` + `~/.dsh/.credentials.yaml`。
//!
//! dsh 的补丁条目按 id 匹配，**后写的整份 config 会整体替换先前的**（实测：追加裸条目
//! 会把用户同 id 条目的 config 顶掉，dump-config 复核）。所以接管在文件末尾追加的
//! 标记块不能只写我们自己的键：先把用户最后一个同 id 条目的 config 折进来当底，
//! 再盖我们的键——合成结果 = 用户全部内容 + llm-switch。用户条目的注释与格式原样保留。
//!
//! 密钥走 dsh 的凭证库 `~/.dsh/.credentials.yaml` 的 `refs.LLM_SWITCH_API_KEY`：
//! `llm-pi-ai` 的 provider 只接受 `apiKeyEnv` 凭证引用，不收字面 key。
//! 凭证文件是行级补丁，只动我们这一行，别人的凭证不碰。

use super::{read_raw, Edit, Endpoint, Evaluation, FileEval, Format, Selection, TakeoverEnv};
use serde_yaml::Value as Yaml;
use std::path::PathBuf;

/// dsh 凭证库里的引用名（provider 的 apiKeyEnv 指它）。
pub const CRED_REF: &str = "LLM_SWITCH_API_KEY";
/// provider 在 llm-pi-ai 里的路由键，也是 agent-default-model 的 provider 取值。
pub const PROVIDER_ROUTE: &str = "llm-switch";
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
    if let Ok(entries) = env.io.list(&profiles) {
        let mut names: Vec<String> = entries
            .into_iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(name, _)| name)
            .collect();
        names.sort();
        out = names
            .into_iter()
            .map(|n| profiles.join(n).join("cordis.patch.yml"))
            .filter(|p| env.io.read(p).ok().flatten().is_some())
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

/// 用户文本里最后一个同 id 条目的 config（运行时语义 = 后者整体替换前者，折底就取它）。
fn last_config(entries: &[Yaml], id: &str) -> Option<serde_yaml::Mapping> {
    entries
        .iter()
        .rev()
        .find(|e| e.get("id").and_then(Yaml::as_str) == Some(id))
        .and_then(|e| e.get("config"))
        .and_then(Yaml::as_mapping)
        .cloned()
}

fn set(map: &mut serde_yaml::Mapping, key: &str, val: Yaml) {
    map.insert(Yaml::String(key.into()), val);
}

/// llm-switch provider 的 config 值（清单 = 网关当前可服务模型 + ctx/output 真值）。
fn provider_value(ep: &Endpoint) -> Yaml {
    let mut p = serde_yaml::Mapping::new();
    set(&mut p, "displayName", Yaml::String(PROVIDER_ROUTE.into()));
    set(&mut p, "api", Yaml::String("openai-completions".into()));
    set(&mut p, "baseURL", Yaml::String(ep.api_root.clone()));
    set(&mut p, "apiKeyEnv", Yaml::String(CRED_REF.into()));
    let models: Vec<Yaml> = ep
        .models
        .iter()
        .map(|m| {
            let mut mm = serde_yaml::Mapping::new();
            set(&mut mm, "id", Yaml::String(m.clone()));
            set(&mut mm, "name", Yaml::String(m.clone()));
            if let Some(meta) = ep.meta.get(m) {
                if let Some(ctx) = meta.ctx {
                    set(&mut mm, "contextWindow", Yaml::from(ctx));
                }
                if let Some(r) = meta.reasoning {
                    set(&mut mm, "reasoning", Yaml::Bool(r));
                }
                // VLM → 输入模态（dsh 的 Model 支持 input[]，计划 2026-12-27 查实）。
                if let Some(v) = meta.vlm {
                    let mut mods = vec![Yaml::String("text".into())];
                    if v {
                        mods.push(Yaml::String("image".into()));
                    }
                    set(&mut mm, "input", Yaml::Sequence(mods));
                }
            }
            // 输出上限恒写（计划 2026-12-27 拍板 1）：已知 → min(64000, 真值)，未知 → 32768。
            let out = ep.meta.get(m).and_then(|x| x.output);
            set(&mut mm, "maxTokens", Yaml::from(super::output_target(out)));
            Yaml::Mapping(mm)
        })
        .collect();
    set(&mut p, "models", Yaml::Sequence(models));
    Yaml::Mapping(p)
}

/// 一条顶层补丁条目的 YAML（config 整体序列化后缩进两档）。
fn render_entry(id: &str, cfg: &serde_yaml::Mapping) -> Result<String, String> {
    let y = serde_yaml::to_string(&Yaml::Mapping(cfg.clone()))
        .map_err(|e| format!("dsh 补丁条目渲染失败: {e}"))?;
    let mut s = format!("- id: {id}\n  config:\n");
    for line in y.lines() {
        s.push_str("    ");
        s.push_str(line);
        s.push('\n');
    }
    Ok(s)
}

/// 我们追加的标记块：以用户最后一个同 id 条目的 config 折底，再盖我们的键。
/// 用户文件解析不动（如带 `!!js` 自定义标签）时**拒绝接管**——裸追加会整体顶掉
/// 用户同 id 条目的 config（实测 nv 等 provider 被抹），宁可停下也不能暗伤配置。
fn block(stripped: &str, ep: &Endpoint, sel: &Selection) -> Result<String, String> {
    let entries: Vec<Yaml> = if stripped.trim().is_empty() {
        Vec::new()
    } else {
        serde_yaml::from_str(stripped).map_err(|e| {
            format!("cordis.patch.yml 解析失败（可能含 !!js 自定义标签），无法安全合并，已拒绝接管: {e}")
        })?
    };
    let mut s = String::new();
    s.push_str(BEGIN);
    s.push('\n');
    // llm-pi-ai：providers 里盖我们的路由键，别家 provider 原样带上。
    let mut pi_cfg = last_config(&entries, "llm-pi-ai").unwrap_or_default();
    let providers = match pi_cfg
        .entry(Yaml::String("providers".into()))
        .or_insert(Yaml::Mapping(Default::default()))
    {
        Yaml::Mapping(m) => m,
        _ => return Err("cordis.patch.yml 的 llm-pi-ai.providers 不是映射，已拒绝接管".into()),
    };
    set(providers, PROVIDER_ROUTE, provider_value(ep));
    s.push_str(&render_entry("llm-pi-ai", &pi_cfg)?);
    // 默认模型：provider 键必须给（不给 dsh 不知道模型归属哪家，实报「找不到配置的模型」）。
    if let Some(d) = &sel.default {
        let mut dm_cfg = last_config(&entries, "agent-default-model").unwrap_or_default();
        set(&mut dm_cfg, "provider", Yaml::String(PROVIDER_ROUTE.into()));
        set(&mut dm_cfg, "model", Yaml::String(d.clone()));
        s.push_str(&render_entry("agent-default-model", &dm_cfg)?);
    }
    s.push_str(END);
    s.push('\n');
    Ok(s)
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

/// 目标全文 = 摘旧块后的干净文本 + 新块（末尾恰好一个空行分隔）。
fn render_patch(clean: &str, blk: &str) -> String {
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
        let Some(text) = read_raw(env, &path)? else {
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
    for path in profile_patches(env) {
        let raw = read_raw(env, &path)?;
        let (clean, _) = strip_block(raw.as_deref().unwrap_or(""));
        let blk = block(&clean, ep, sel)?;
        let rendered = render_patch(&clean, &blk);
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
    let craw = read_raw(env, &cpath)?;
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
            thinking_level: String::new(),
            direct: false,
            global_token: false,
            machine_endpoint: false,
            machine_id: None,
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
        assert!(edit.content.contains("provider: llm-switch"));
        assert!(edit.content.contains("model: m-one"));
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

    /// 输出上限恒写（计划 2026-12-27 拍板 1）+ reasoning/input 按真值补：
    /// ctx/output 未知也写 maxTokens=32768；reasoning 与输入模态真值已知才写。
    #[test]
    fn model_meta_follows_policy() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        let p = write_patch(&tmp, "- id: ui-theme\n");
        let mut with = ep(8899);
        with.meta.insert(
            "m-one".into(),
            crate::types::EffectiveMeta {
                reasoning: Some(true),
                vlm: Some(true),
                ..Default::default()
            },
        );
        let ev = evaluate(&e, &with, &sel("m-one")).unwrap();
        let c = &ev.edits.iter().find(|x| x.path == p).unwrap().content;
        assert!(c.contains("maxTokens: 32768"), "{c}");
        assert!(c.contains("reasoning: true"), "{c}");
        assert!(c.contains("- text") && c.contains("- image"), "{c}");
        // 没元数据的模型：maxTokens 兜底照写，reasoning/input 不猜。
        let ev2 = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        let c2 = &ev2.edits.iter().find(|x| x.path == p).unwrap().content;
        assert!(c2.contains("maxTokens: 32768"), "{c2}");
        assert!(!c2.contains("reasoning"), "{c2}");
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
        assert!(c.contains("model: m:two"), "{c}");
        assert!(!c.contains("model: m-one"));
    }

    /// 同 id 条目 config 是整体替换语义：块必须把用户 provider 折进来，别抹掉。
    #[test]
    fn block_folds_user_providers() {
        let tmp = TempDir::new().unwrap();
        let e = env(&tmp);
        write_patch(
            &tmp,
            "- id: llm-pi-ai\n  config:\n    providers:\n      nv:\n        baseURL: http://a:1/v1\n\
             \x20\x20\x20\x20\x20\x20\x20\x20models:\n        - id: nv-m\n- id: agent-default-model\n  config:\n    provider: nv\n    model: nv-m\n",
        );
        let ev = evaluate(&e, &ep(8899), &sel("m-one")).unwrap();
        let c = &ev
            .edits
            .iter()
            .find(|x| x.path.to_string_lossy().ends_with("cordis.patch.yml"))
            .unwrap()
            .content;
        // 只看我们的块（用户原文里的 nv-m 本来就该原样留着）
        let blk = c.split("llm-switch:begin").nth(1).unwrap();
        assert!(blk.contains("nv:"), "{blk}");
        assert!(blk.contains("nv-m"));
        assert!(blk.contains("llm-switch:"));
        // 默认模型的 provider 归我们（模型是网关的），model 换成网关档
        assert!(blk.contains("provider: llm-switch"));
        assert!(blk.contains("model: m-one"), "{blk}");
        assert!(!blk.contains("model: nv-m"), "{blk}");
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
