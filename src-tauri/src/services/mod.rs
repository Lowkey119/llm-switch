//! Domain services shared by the CLI, the desktop IPC and the gateway.

pub mod agents_scan;
pub mod backend;
/// 随包内嵌的预设配置归档（zip）一键还原。
pub mod config_archive;
pub mod discover;
/// 引擎原生速率（切片 11）：halogen 计数器差分，TTL 合流缓存。
pub mod engine_rates;
pub mod ext_install;
/// 网关钥匙共用口径（脱敏视图 / 列表形状 / 生成规则）：桌面 IPC 与网关 HTTP 出口同源。
pub mod gateway_keys;
pub mod halctl;
/// 日志管理共用核心（观测页接线片）：桌面 IPC 与网关 HTTP 转调同一函数。
pub mod logs;
/// 局域网候选机发现（计划 2026-12-29-跨机发现与免密引导 片①）：只读探 22 端口列候选。
pub mod machine_discover;
/// 跨机速率面板部署（计划 2027-01-01-跨机速率面板 片③）：远端机器装速率面板（网关真值口径，估算关）。
pub mod machine_ext;
/// 一次性密码推公钥（计划 2026-12-29-跨机发现与免密引导 功能 2/3）：askpass 传密码 + 记账撤销。
pub mod machine_key;
/// 跨机代理扫描器（计划 2026-12-28-跨机 D4 / 片③）：探测 + 读回评测 + 台账 diff。
pub mod machine_scan;
/// 跨机技能部署（计划 2026-12-28-跨机 D6 / 片⑥）：强制 Copy + 记账哈希鉴定 + 纳管。
pub mod machine_skill;
/// 跨机代理接管写路径（计划 2026-12-28-跨机 D1 / 片④）：每机锁 + SSH 远端 IO。
pub mod machine_takeover;
/// 跨机机器管理（计划 2026-12-28-跨机 D3）：SSH 连通测试（指纹确认）+ 远端端点构造。
pub mod machines;
/// 参数下发：参数中心的模型层键值 → 各家后端自己的模型配置。
pub mod param_push;
/// 第三方 ponytail 插件：托管检出、上游双源检测、逐端安装清单。
pub mod ponytail;
pub mod pricing;
/// 单一远端同步投递点（计划 2026-12-28-跨机 D5 / 片⑤）：触发源投意图，按机器去重合并。
pub mod remote_sync;
pub mod script;
pub mod skill;
/// 系统资源监控（切片 12）：本机 macOS + 102 SSH 硬件指标，TTL 缓存。
pub mod sysmon;
pub mod task_queue;
pub mod update;
