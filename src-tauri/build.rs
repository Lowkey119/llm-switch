//! 构建脚本：把 `ui/dist` 内嵌进二进制，供网关在浏览器里吐网页版
//! （计划《网页版远程操控》片① 子件 c，2026-12-22 定案 P10）。
//!
//! 为什么在编译期内嵌而不是运行期读目录：无头部署要单文件可搬，且
//! 「无头不付前端构建代价」的含义是 **cargo 侧不必跑 npm**，不是「产物永远没有前端」。
//! 于是分两种情形：
//! - `ui/dist/index.html` 在（本机开发、CI 出包都先跑 `npm --prefix ui run build`）
//!   → 逐文件 `include_bytes!` 内嵌，网页版即真实前端；
//! - 不在（干净克隆、只装后端的机器）→ 产**空清单**，运行期由 `gateway::web`
//!   如实回 503 + 「网页未构建」说明页，**不假装正常**（法条：无数据一律 —）。
//!
//! `float.html` 明确排除：浮窗是桌面壳形态，网页版不承担（计划 §二），
//! 也不该能在浏览器里被摸到。
//!
//! 重跑监听的一个坑（2026-12-22 用最小 crate 实测钉死）：`rerun-if-changed`
//! 指向**不存在**的目录时，cargo 认为指纹一直在变、每次构建都重跑本脚本——
//! 这正好是我们要的：前端一建好，下一次 `cargo build` 就能带上真资源，
//! 不会卡在占位页；dist 存在后则退化为逐文件精确监听。

use std::path::{Path, PathBuf};

fn main() {
    #[cfg(feature = "gui")]
    tauri_build::build();
    #[cfg(not(feature = "gui"))]
    println!("cargo:rerun-if-changed=src");

    println!("cargo:rerun-if-changed=build.rs");
    emit_web_assets();
}

/// 收集 dist 下所有文件（递归），排除浮窗入口。
fn collect(dist: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let path = e.path();
        if path.is_dir() {
            collect(dist, &path, out);
        } else if let Ok(rel) = path.strip_prefix(dist) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel == "float.html" {
                continue; // 桌面浮窗入口，不进网页构建
            }
            out.push((rel, path));
        }
    }
}

fn emit_web_assets() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest.join("../ui/dist");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));

    let mut files = Vec::new();
    if dist.join("index.html").is_file() {
        collect(&dist, &dist, &mut files);
    }

    let mut src = String::new();
    src.push_str(
        "// 由 build.rs 生成，勿手改：网页版静态资源清单（源 = ui/dist，已排除 float.html）。\n",
    );
    src.push_str(&format!(
        "// 构建时 dist {} → 内嵌 {} 个文件。\n",
        if dist.join("index.html").is_file() {
            "存在".to_string()
        } else {
            "缺失（产空清单，运行期如实报「网页未构建」）".to_string()
        },
        files.len()
    ));
    if files.is_empty() {
        src.push_str("pub const WEB_NOT_BUILT: bool = true;\n");
        src.push_str("pub static WEB_FILES: &[(&str, &[u8])] = &[];\n");
    } else {
        src.push_str("pub const WEB_NOT_BUILT: bool = false;\n");
        src.push_str("pub static WEB_FILES: &[(&str, &[u8])] = &[\n");
        for (rel, abs) in &files {
            // `{:?}` 产出带引号与转义的 Rust 字面量；include_bytes! 吃绝对路径。
            src.push_str(&format!(
                "    ({:?}, include_bytes!({:?})),\n",
                rel,
                abs.display().to_string()
            ));
            println!("cargo:rerun-if-changed={}", abs.display());
        }
        src.push_str("];\n");
        // 目录级监听：新增/删除文件时（dist 目录 mtime 变化）也要重跑。
        println!("cargo:rerun-if-changed={}", dist.display());
    }

    std::fs::write(out_dir.join("web_assets.rs"), src)
        .unwrap_or_else(|e| panic!("写 web_assets.rs 失败: {e}"));
}
