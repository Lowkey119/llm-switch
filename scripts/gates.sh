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

cd "$root/src-tauri"

echo "── rustfmt"
cargo fmt --all -- --check

echo "── clippy (默认特性)"
cargo clippy --all-targets -- -D warnings

echo "── clippy (--features gui)"
cargo clippy --all-targets --features gui -- -D warnings

# 跨平台移植 S-X1：遥控器平台层要能编到 Win/Linux。本机没有交叉 C 工具链与
# webkit/alsa 系统库，那种失败属「环境不具备」，提示后跳过；本仓代码本身编不过必须红。
cross_check() {
  target="$1"
  if command -v rustup >/dev/null 2>&1 && ! rustup target list --installed 2>/dev/null | grep -qx "$target"; then
    echo "   跳过  $target 未安装（rustup target add $target）"
    return 0
  fi
  log="$(mktemp)"
  if cargo check --target "$target" --features gui --lib >"$log" 2>&1; then
    echo "   ok    $target"
    rm -f "$log"
    return 0
  fi
  if grep -qE "pkg-config has not been configured|could not find .pkg-config|error occurred in cc-rs|error linking|linker .* not found|could not find system library" "$log"; then
    echo "   跳过  $target 缺交叉 C 工具链/系统库（CI 上会真编）"
    rm -f "$log"
    return 0
  fi
  echo "   失败  $target"
  tail -40 "$log"
  rm -f "$log"
  return 1
}

echo "── 跨编译（遥控器平台层）"
cross_check x86_64-pc-windows-msvc
cross_check x86_64-unknown-linux-gnu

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
