#!/usr/bin/env bash
# 一条命令跑完本仓库的全部门禁（每条切片收尾都必须全绿才能提交）。
# 为什么要有这个脚本：命令散在文档里，跑到第三条漏一条是常事；浮窗那种
# 只在 `--features gui` 下编译的代码，跑默认 `cargo test` 根本不会被编到。
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# 更新日志登记校验（放在最前面：便宜、且要最早红）。
# 为什么要有这条：发布正文由 scripts/release-notes.sh 从 CHANGELOG 取本版小节，
# 取不到就打「（本版本无更新日志条目）」占位——**占位不会让出包流程变红**，
# 只会让用户在两仓下载页看到一片空白。2026-12-22 就这么断了 12 版（148~159），
# 所以这条不能靠记性，得让门禁替人记。
# 判据：tauri.conf.json 里的当前版本必须在 CHANGELOG.md 里有 `## v<版本>` 小节。
ver="$(node -p "require('$root/src-tauri/tauri.conf.json').version" 2>/dev/null   || sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"\]*\)".*/\1/p' "$root/src-tauri/tauri.conf.json" | head -1)"
if [ -n "$ver" ] && [ ! -f "$root/CHANGELOG.md" ]; then
  echo "── 更新日志登记：缺 CHANGELOG.md（版本 $ver）"
  echo "   发版规范 §二.9：每版必须在 CHANGELOG.md 登记条目，且在打 tag 之前。"
  exit 1
fi
if [ -n "$ver" ] && ! grep -qx "## v$ver" "$root/CHANGELOG.md"; then
  echo "── 更新日志登记：CHANGELOG.md 里没有 v$ver 的小节"
  echo "   发布正文取自这一小节，缺了用户下载页就是「（本版本无更新日志条目）」占位。"
  echo "   写法照既有体例：中文摘要 + 英文斜体 + 「新增 / 修复 / 变更」分节，只写用户看得见的变化。"
  exit 1
fi
echo "── 更新日志登记：v$ver 已登记"

# 版本号四处同步（AGENTS §一）：tauri.conf.json 是真值（顶栏 getVersion() 与包名都读它），
# ui/package.json、src-tauri/Cargo.toml、根 Cargo.lock 的 llm-switch 条目跟着它。
# 为什么要有这条：conf 曾长期滞留 0.2.22，装机版顶栏一直显示旧号，直到 11-15 才查明——
# 那段时间**没有任何门禁会红**，漂移只能靠人肉发现。Cargo.lock 那条由 cargo 自动维护，
# 它落后就说明改了 Cargo.toml 没重新 build（发版按 git archive HEAD 导出，锁文件也要一致）。
if [ -z "$ver" ]; then
  echo "── 版本号同步：读不到 src-tauri/tauri.conf.json 里的 version"
  exit 1
fi
ver_pkg="$(node -p "require('$root/ui/package.json').version" 2>/dev/null)"
ver_cargo="$(awk '/^\[package\]/{p=1;next} /^\[/{p=0} p&&/^version[[:space:]]*=[[:space:]]*"/{print;exit}' "$root/src-tauri/Cargo.toml" | sed 's/.*"\([^"]*\)".*/\1/')"
ver_lock="$(awk '/^name = "llm-switch"$/{f=1;next} f&&/^version[[:space:]]*=[[:space:]]*"/{print;exit}' "$root/Cargo.lock" | sed 's/.*"\([^"]*\)".*/\1/')"
ver_bad=""
[ "$ver_pkg" = "$ver" ] || ver_bad="$ver_bad ui/package.json($ver_pkg)"
[ "$ver_cargo" = "$ver" ] || ver_bad="$ver_bad src-tauri/Cargo.toml($ver_cargo)"
[ "$ver_lock" = "$ver" ] || ver_bad="$ver_bad Cargo.lock($ver_lock)"
if [ -n "$ver_bad" ]; then
  echo "── 版本号同步：真值 v$ver 之外还有不一致$ver_bad"
  echo "   四处必须一致：src-tauri/tauri.conf.json（真值）+ ui/package.json + src-tauri/Cargo.toml + Cargo.lock 的 llm-switch 条目。"
  echo "   改完重新 build 一次让 Cargo.lock 跟上，再跑本门禁。"
  exit 1
fi
echo "── 版本号同步：四处一致 v$ver"

cd "$root/src-tauri"

echo "── rustfmt"
cargo fmt --all -- --check

echo "── clippy (默认特性)"
cargo clippy --all-targets -- -D warnings

echo "── clippy (--features gui)"
cargo clippy --all-targets --features gui -- -D warnings


echo "── cargo test"
cargo test

echo "── cargo test --features gui --lib（浮窗等桌面壳专属代码）"
cargo test --features gui --lib

echo "── ui build"
(cd "$root/ui" && npm run build)

echo "── ui lint"
(cd "$root/ui" && npm run lint)

echo "── ui 债务预算"
node "$root/scripts/ui-budget.mjs"

echo "✓ 全部门禁通过"
