# autoloop.config.sh — llm-switch 项目根配置
# 由 bin/autoloop.sh 用 source 载入。这里把"抽象角色"映射到"本项目的具体路径/命令"。
# 2026-12-28 myinit 实探生成：门禁/版本文件/远程均来自本仓实际（AGENTS.md §二 与实探核实）。

# ---- 必填 ----
# 状态交接文档（当前 HEAD / 验证结果 / 下一步）
AUTOLOOP_STATE="handoff.md"

# 待办队列文件（自主循环的唯一真相：排好序的待做切片清单）
AUTOLOOP_QUEUE="docs/plans/queue.md"

# 如何起一个"跑一片"的全新 agent 会话。约定：路径不含空格。
AUTOLOOP_AGENT_CMD="pi --print --approve"
# 观看模式：auto=有 tmux 且非 --auto 时每片在 tmux 里跑交互式 pi
AUTOLOOP_VIEW="auto"
AUTOLOOP_TMUX_SESSION="autoloop"

# ---- 选填（有默认值）----
AUTOLOOP_PLAN_DIR="docs/plans"
AUTOLOOP_LEDGER="docs/plans/skip-ledger.md"
AUTOLOOP_QUESTIONS="docs/plans/questions.md"
AUTOLOOP_FIX_DIR="docs/fix"
AUTOLOOP_FIX_SKIPLOG="docs/fix/skip-log.md"
AUTOLOOP_FIX_RETRIES=3
AUTOLOOP_AUTO_DECIDE="conservative"

# 提交前门禁（本仓实探：gates.sh 已含 fmt/clippy×2/cargo test×2/ui build/lint/ui-budget；
# 对比度是独立门禁，AGENTS.md §二 要求单独跑）
AUTOLOOP_GATES="bash scripts/gates.sh && node scripts/check-contrast.mjs（细则见 AGENTS.md §二 门禁）"

# 额外自检命令（本仓无 handoff 归档自检脚本，留空）
AUTOLOOP_SELFCHECK=""

# 是否允许【循环】在每片测试全绿后自动 bump 版本 + 打 tag + 推远程。
# no：只本地提交。本仓发布走 scripts/release-sync.sh 三仓同步（AGENTS.md 铁律 14 / 多仓发版规范），
# 且队列头拍板（2026-12-26）：迁出期只做本地提交、不推任何远端。
AUTOLOOP_ALLOW_PUSH="no"
AUTOLOOP_RELEASE_CMD="scripts/release-sync.sh"
AUTOLOOP_REMOTE="origin"

# 版本真相三处同步 + Cargo.lock（当前 0.2.167）：
#   src-tauri/tauri.conf.json（真值）/ ui/package.json / src-tauri/Cargo.toml
AUTOLOOP_VERSION_FILES="src-tauri/tauri.conf.json ui/package.json src-tauri/Cargo.toml"

# ---- 循环安全阀 ----
AUTOLOOP_MAX_ITERS=0
AUTOLOOP_MAX_FAILS=3
AUTOLOOP_COOLDOWN=3
AUTOLOOP_TIMEOUT=0
AUTOLOOP_LOG_DIR=".autoloop/logs"

# 推送排除开关：docs/fix、handoff、plans、archive 本地专属不推远程（本仓单人仓，保持 no）
PUSH_SHARED_DOCS=no
