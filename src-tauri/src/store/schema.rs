//! SQLite schema and forward-only migrations.
//!
//! Version 1 lays down every table later milestones need (routing, usage,
//! logs, cache, skills) so no milestone has to race a migration of someone
//! else's table.

use rusqlite::Connection;

/// Applied schema version. Bump by appending to [`MIGRATIONS`].
///
/// 直接取 `MIGRATIONS.len()`：写死数字迟早跟数组长度分叉（本文件曾长期写着 6
/// 而数组已有 8 段），而这个常量唯一的用处就是验数组没被漏加——让它自证比手抄强。
const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

const STATEMENTS_V1: &[&str] = &[
    r#"
    CREATE TABLE IF NOT EXISTS backends (
        id                   INTEGER PRIMARY KEY AUTOINCREMENT,
        name                 TEXT NOT NULL UNIQUE,
        base_url             TEXT NOT NULL,
        protocol             TEXT NOT NULL,
        api_key              TEXT,
        weight               INTEGER NOT NULL DEFAULT 1,
        enabled              INTEGER NOT NULL DEFAULT 1,
        engine               TEXT,
        webui_url            TEXT,
        health_path          TEXT,
        models               TEXT NOT NULL DEFAULT '[]',
        aliases              TEXT NOT NULL DEFAULT '{}',
        capabilities         TEXT NOT NULL DEFAULT '{}',
        params               TEXT NOT NULL DEFAULT '{}',
        health_state         TEXT NOT NULL DEFAULT 'unknown',
        consecutive_failures INTEGER NOT NULL DEFAULT 0,
        last_checked_at      INTEGER,
        last_error           TEXT,
        created_at           INTEGER NOT NULL,
        updated_at           INTEGER NOT NULL
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS backend_models (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        backend_id   INTEGER NOT NULL REFERENCES backends(id) ON DELETE CASCADE,
        public_name  TEXT NOT NULL,
        upstream_name TEXT NOT NULL,
        enabled      INTEGER NOT NULL DEFAULT 1,
        UNIQUE (backend_id, public_name)
    )
    "#,
    r#"
    -- Layered parameter overrides: global -> backend -> model (plan §5.3).
    CREATE TABLE IF NOT EXISTS param_overrides (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        scope      TEXT NOT NULL,
        ref_id     TEXT NOT NULL DEFAULT '',
        key        TEXT NOT NULL,
        value      TEXT NOT NULL,
        policy     TEXT NOT NULL DEFAULT 'fill',
        updated_at INTEGER NOT NULL,
        UNIQUE (scope, ref_id, key)
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS usage_records (
        id                   INTEGER PRIMARY KEY AUTOINCREMENT,
        request_id           TEXT NOT NULL,
        ts                   INTEGER NOT NULL,
        backend              TEXT,
        model                TEXT,
        entry_protocol       TEXT,
        client               TEXT,
        status               INTEGER NOT NULL DEFAULT 0,
        ok                   INTEGER NOT NULL DEFAULT 1,
        stream               INTEGER NOT NULL DEFAULT 0,
        ttft_ms              INTEGER,
        duration_ms          INTEGER,
        input_tokens         INTEGER NOT NULL DEFAULT 0,
        output_tokens        INTEGER NOT NULL DEFAULT 0,
        cache_read_tokens    INTEGER NOT NULL DEFAULT 0,
        cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
        decode_tps           REAL,
        estimated            INTEGER NOT NULL DEFAULT 0,
        cache_status         TEXT,
        retry_trace          TEXT,
        error                TEXT
    )
    "#,
    "CREATE INDEX IF NOT EXISTS idx_usage_ts ON usage_records (ts)",
    "CREATE INDEX IF NOT EXISTS idx_usage_model ON usage_records (model, ts)",
    r#"
    CREATE TABLE IF NOT EXISTS usage_daily (
        day          TEXT NOT NULL,
        backend      TEXT NOT NULL DEFAULT '',
        model        TEXT NOT NULL DEFAULT '',
        requests     INTEGER NOT NULL DEFAULT 0,
        input_tokens INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        cache_read_tokens INTEGER NOT NULL DEFAULT 0,
        ttft_sum     INTEGER NOT NULL DEFAULT 0,
        ttft_count   INTEGER NOT NULL DEFAULT 0,
        tps_sum      REAL NOT NULL DEFAULT 0,
        tps_count    INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (day, backend, model)
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS logs (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        ts         INTEGER NOT NULL,
        level      TEXT NOT NULL,
        code       TEXT,
        message    TEXT NOT NULL,
        request_id TEXT,
        backend    TEXT,
        model      TEXT,
        extra      TEXT NOT NULL DEFAULT '{}'
    )
    "#,
    "CREATE INDEX IF NOT EXISTS idx_logs_ts ON logs (ts)",
    "CREATE INDEX IF NOT EXISTS idx_logs_level_ts ON logs (level, ts)",
    r#"
    -- Cache policy layers: global -> backend -> model (plan §5.5.3).
    CREATE TABLE IF NOT EXISTS cache_policies (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        scope      TEXT NOT NULL,
        ref_id     TEXT NOT NULL DEFAULT '',
        settings   TEXT NOT NULL DEFAULT '{}',
        updated_at INTEGER NOT NULL,
        UNIQUE (scope, ref_id)
    )
    "#,
    r#"
    -- Index of the disk tier; the payload itself lives in the cache dir.
    CREATE TABLE IF NOT EXISTS cache_entries (
        key        TEXT PRIMARY KEY,
        model      TEXT,
        bytes      INTEGER NOT NULL DEFAULT 0,
        hits       INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        tier       TEXT NOT NULL DEFAULT 'disk'
    )
    "#,
    r#"
    -- prefix_hash -> which backend is believed to hold it warm (§5.5.7).
    CREATE TABLE IF NOT EXISTS cache_affinity (
        prefix_hash TEXT NOT NULL,
        backend_id  INTEGER NOT NULL,
        confidence  REAL NOT NULL DEFAULT 1.0,
        last_seen   INTEGER NOT NULL,
        PRIMARY KEY (prefix_hash, backend_id)
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS skills (
        dir         TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        description TEXT,
        repo        TEXT,
        branch      TEXT,
        version     TEXT,
        latest      TEXT,
        size        INTEGER NOT NULL DEFAULT 0,
        managed     INTEGER NOT NULL DEFAULT 1,
        updated_at  INTEGER NOT NULL
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS skill_apps (
        skill_dir TEXT NOT NULL,
        app_id    TEXT NOT NULL,
        enabled   INTEGER NOT NULL DEFAULT 1,
        sync_mode TEXT NOT NULL DEFAULT 'symlink',
        PRIMARY KEY (skill_dir, app_id)
    )
    "#,
    "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    r#"
    CREATE TABLE IF NOT EXISTS events (
        id      INTEGER PRIMARY KEY AUTOINCREMENT,
        ts      INTEGER NOT NULL,
        kind    TEXT NOT NULL,
        payload TEXT NOT NULL DEFAULT '{}'
    )
    "#,
];

/// Ordered migrations: index 0 is the migration to version 1, and so on.
const STATEMENTS_V2: &[&str] = &[
    // M4-B: 日聚合补上错误计数（错误率趋势用）。
    "ALTER TABLE usage_daily ADD COLUMN errors INTEGER NOT NULL DEFAULT 0",
];

const STATEMENTS_V3: &[&str] = &[
    // M6-B: Skills 仓库清单（发现与安装的来源登记表）。
    r#"
    CREATE TABLE IF NOT EXISTS skill_repos (
        id      INTEGER PRIMARY KEY AUTOINCREMENT,
        owner   TEXT NOT NULL,
        name    TEXT NOT NULL,
        branch  TEXT NOT NULL DEFAULT 'main',
        enabled INTEGER NOT NULL DEFAULT 1,
        UNIQUE(owner, name)
    )
    "#,
];

const STATEMENTS_V4: &[&str] = &[
    // M7: 后端控制台入口与免登录凭据（均可空；随 base_url/api_key 一同保存）。
    "ALTER TABLE backends ADD COLUMN webui_user TEXT",
    "ALTER TABLE backends ADD COLUMN webui_password TEXT",
];

const STATEMENTS_V5: &[&str] = &[
    // M12-A：每模型暴露开关升成一等公民。
    // 旧实现把「后端 enabled」顺手写进了 backend_models.enabled，两件事混在一列上；
    // 先归一成「全部暴露」，此后这一列只由模型自己的开关拥有。
    "UPDATE backend_models SET enabled = 1",
    // 改名后的过渡开关：是否同时接受上游原名。
    "ALTER TABLE backend_models ADD COLUMN accept_upstream INTEGER NOT NULL DEFAULT 0",
];

const STATEMENTS_V6: &[&str] = &[
    // 模型元数据声明（ctx/output）：0 = 自动（按后端设定值走），>0 = 人工强制覆盖。
    // 按对外暴露名全局唯一，跨后端共享（多后端同一模型只声明一次）。
    // 只有「人工写了非 0」才有行：0/缺省等价，删行即回到自动（决策「缺省设置为 0 值」）。
    r#"
    CREATE TABLE IF NOT EXISTS model_meta (
        public_name TEXT PRIMARY KEY,
        ctx         INTEGER NOT NULL DEFAULT 0,
        output      INTEGER NOT NULL DEFAULT 0,
        updated_at  INTEGER NOT NULL
    )
    "#,
    // 扫描探测到的上游真值，按「后端 × 模型」存：NULL = 上游没给，不猜。
    // 放 backend_models 而不是 model_meta：探测是后端侧事实，跟随行的改名/摘除自然迁移。
    "ALTER TABLE backend_models ADD COLUMN probe_ctx INTEGER",
    "ALTER TABLE backend_models ADD COLUMN probe_output INTEGER",
];

const STATEMENTS_V7: &[&str] = &[
    // 探测到的 reasoning/vlm 能力位（三态）：NULL = 上游没说，不猜；1/0 = 明说开/关。
    // 与 probe_ctx 同理放 backend_models：能力是后端侧事实（量化裁剪会丢视觉）。
    "ALTER TABLE backend_models ADD COLUMN probe_reasoning INTEGER",
    "ALTER TABLE backend_models ADD COLUMN probe_vlm INTEGER",
    // 人工三态声明：0 = 自动（跟随探测），1 = 强制开，2 = 强制关。
    // 与 ctx/output 的「0 = 自动」同族语义；行存在条件放宽为「任一字段非 0」。
    "ALTER TABLE model_meta ADD COLUMN reasoning INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE model_meta ADD COLUMN vlm INTEGER NOT NULL DEFAULT 0",
];

const STATEMENTS_V8: &[&str] = &[
    // 片4 · 手工单价（USD / 百万 token）：纯手工进 model_meta，NULL = 未设 = 不算；
    // 只对在线后端（engine: custom/未填）有意义，本地引擎按引擎自动判定不计费（D25）。
    "ALTER TABLE model_meta ADD COLUMN price_input REAL",
    "ALTER TABLE model_meta ADD COLUMN price_output REAL",
    "ALTER TABLE model_meta ADD COLUMN price_cache_read REAL",
    "ALTER TABLE model_meta ADD COLUMN price_cache_creation REAL",
];

const STATEMENTS_V9: &[&str] = &[
    // 控制台页「入口设置」卡的启停脚本（用户填的本机脚本路径，可空）。
    // 只存路径不存命令行——执行时直接 execve 该文件（见 services::script），
    // 不拼 shell 字符串，杜绝把配置变成注入面。
    "ALTER TABLE backends ADD COLUMN start_script TEXT",
    "ALTER TABLE backends ADD COLUMN stop_script TEXT",
];

const STATEMENTS_V10: &[&str] = &[
    // 互斥引擎配对（lan-qwen 这类「同一服务的两种引擎实现」）：alt_engine 记配对引擎名。
    // 当前生效引擎就是 engine 列本身——切换 = engine 与 alt_engine 互换（见 commands::halctl），
    // 能力表/协议/面板分流全部随 engine 自动派生，不再造第二份「当前态」真相。
    // 与 start_script 同口径：只存 DB 不进 yaml（BackendCfg 无此字段，播种/镜像都不碰它）。
    "ALTER TABLE backends ADD COLUMN alt_engine TEXT",
];

const STATEMENTS_V11: &[&str] = &[
    // 模型工种类（媒体端点透传代理 11a）：chat / image_gen / tts / asr / video_gen，
    // 与 chat 并列互斥归类。NULL/空 = 未声明（回落判定链：人工 > /health > 名字建议 > chat，
    // 见 gateway::model_kind）。工种只作用于被选入的模型——媒体工种永不进聊天择路与分配格子。
    "ALTER TABLE backend_models ADD COLUMN kind TEXT",
];

const STATEMENTS_V12: &[&str] = &[
    // 媒体计量（媒体端点透传代理 11c）：图像张数与音频秒数，挂在现有用量表上
    // （计划口径「用量记录复用现有落库」）。NULL = 取不到，UI 显示 —，不造假数字；
    // 有值的行即媒体行（token 列恒 0，entry_protocol 存媒体端点路径）。
    "ALTER TABLE usage_records ADD COLUMN media_images INTEGER",
    "ALTER TABLE usage_records ADD COLUMN media_seconds REAL",
];

const STATEMENTS_V13: &[&str] = &[
    // 已随遥控器面迁出清空（2026-12-26）：原为 prompt_items 建表（提示词速取面板）。
    // 版本槽位保留占位——迁移链按索引跳已应用版本，空数组安全；
    // 既有库里的旧表成孤儿数据，留脏不迁。
];
const STATEMENTS_V14: &[&str] = &[
    // 已随遥控器面迁出清空（2026-12-26）：原为 prompt_items 加 use_count/last_used_at 两列。
    // 槽位保留理由同 V13。
];
const STATEMENTS_V15: &[&str] = &[
    // 后端直连模式（计划 2026-11-18-backend-direct-mode）：三态「停用/网关/直连」里
    // 停用复用 enabled=0（不双轨），本列只区分 网关(0)/直连(1)。
    "ALTER TABLE backends ADD COLUMN direct INTEGER NOT NULL DEFAULT 0",
];

const STATEMENTS_V16: &[&str] = &[
    // 网关客户端钥匙（计划 docs/plans/2026-12-09-网关客户端自定义钥匙.md）：一把钥匙独立进门，
    // 与全局令牌并存。name/key 都唯一——名字重复会让日志按钥匙筛出歧义，钥匙重复会让
    // 进门归属说不清。enabled=0 为暂停（可恢复），删行才是永久吊销。
    // last_used_at 由进门校验（gateway::auth）回写，NULL = 从未用过。
    r#"CREATE TABLE IF NOT EXISTS gateway_keys (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        name         TEXT NOT NULL UNIQUE,
        key          TEXT NOT NULL UNIQUE,
        enabled      INTEGER NOT NULL DEFAULT 1,
        created_at   INTEGER NOT NULL,
        last_used_at INTEGER
    )"#,
];

const STATEMENTS_V17: &[&str] = &[
    // 互斥属性化（计划 2026-12-28-跨机代理接管与同步 D2）：互斥从引擎名硬名单升级为
    // 后端行属性。三态：-1=按引擎默认（halogen/gufo 恒互斥，其余非互斥）、
    // 0=强制非互斥、1=强制互斥（mlx-serve 这类「当前只加载一个模型」的引擎由用户开）。
    // 判据唯一入路 `engine::exclusive_of`；halctl 切档放行另按引擎族（两判据已拆）。
    "ALTER TABLE backends ADD COLUMN exclusive INTEGER NOT NULL DEFAULT -1",
];

const STATEMENTS_V18: &[&str] = &[
    // 跨机机器表（计划 2026-12-28-跨机代理接管与同步 D3）：用户在设置页登记的远端机器，
    // 配了 SSH 即授权 llm-switch 对其代理配置做检测与接管（拍板 1）。
    // ssh_host/ssh_user 是 SSH 目标；lan_ip 是「网关对外根」的主机位（拍板 3 手填，
    // DHCP 漂移只改这一处）。token_ref 存引用不存明文：'global' = 统一全局令牌，
    // 其余值按 gateway_keys.name 认领（复用既有钥匙体系，吊销即断）。
    // enabled=0 只停扫描/同步，不删记账；last_scan_at 由扫描器（片③）回写。
    r#"CREATE TABLE IF NOT EXISTS machines (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        name         TEXT NOT NULL UNIQUE,
        ssh_host     TEXT NOT NULL,
        ssh_user     TEXT NOT NULL,
        lan_ip       TEXT NOT NULL,
        token_ref    TEXT NOT NULL DEFAULT 'global',
        enabled      INTEGER NOT NULL DEFAULT 1,
        last_scan_at INTEGER,
        created_at   INTEGER NOT NULL
    )"#,
];

const STATEMENTS_V19: &[&str] = &[
    // 机器代理探测台账（计划 2026-12-28-跨机代理接管与同步 D4）：扫描器每轮对每台
    // 机器的每个客户端落一行现状，diff 出新增/消失/漂移记事件。
    // config_present / bin_present 分两列如实记（评审 P2-2：配置目录在 ≠ 代理已装，
    // 92 的 codex 就是配置在/二进制不在）。endpoint_found 是读回配置里看到的网关根，
    // 只作参考不作认领门槛（评审 P1-6：DHCP 漂移的远端按端点相等永远认不出）。
    // takeover_state 存接管态字符串（taken_over/pending/direct/foreign…，evaluate 的
    // managed 判定另存一列，界面不必解析 state）。config_hash 是读回配置的 sha256，
    // 漂移判定与片④ 写回前重读比对共用。first_seen_at 首次发现、last_seen_at 每轮刷新。
    // adopted = 用户显式「纳管」标记（评审 D4：92 手工配置本地无接管态，一键纳管后
    // 纳入同步广播）。它是跨轮保留的用户意图，evaluate 每轮覆写 managed 也不得冲掉它，
    // 故独立成列——远端记账归本表，不复用本地 takeover.state.<app>（那键是本机的，
    // 复用会和同端本地接管态撞车）。
    r#"CREATE TABLE IF NOT EXISTS machine_agents (
        machine_id      INTEGER NOT NULL,
        app             TEXT NOT NULL,
        config_present  INTEGER NOT NULL DEFAULT 0,
        bin_present     INTEGER NOT NULL DEFAULT 0,
        endpoint_found  TEXT,
        takeover_state  TEXT,
        managed         INTEGER NOT NULL DEFAULT 0,
        adopted         INTEGER NOT NULL DEFAULT 0,
        config_hash     TEXT,
        last_seen_at    INTEGER NOT NULL,
        first_seen_at   INTEGER NOT NULL,
        PRIMARY KEY (machine_id, app)
    )"#,
];

const STATEMENTS_V21: &[&str] = &[
    // 公钥推送记账（计划 2026-12-29-跨机发现与免密引导 功能 3 / 决策 5）：
    // 「推免密」是持久授权——把本机公钥装进目标机 `authorized_keys` 后，
    // 任何持对应私钥的人都能登进那台机器。授权持久就必须可收回，故从第一片
    // 就内建记账：推过哪些机器、推的哪把公钥、何时推的，撤销照账清理。
    //
    // 只存**公钥指纹**与路径，不存私钥、不存密码（密码仅内存、用完即弃，决策 2）。
    // `key_path` 记的是本机公钥来源（如 `~/.ssh/id_ed25519.pub`），撤销时据此
    // 知道该从远端摘哪一行；`fingerprint` 供界面显示与审计对账。
    // `pubkey` 存公钥**内容**而非只有路径：远端 authorized_keys 里存的是公钥行，
    // 撤销要按整行精确摘除就必须拿内容去匹配——只有路径的话永远删不掉（本片
    // 写码期自查出的设计缺陷，故在第一版就带上）。
    r#"CREATE TABLE IF NOT EXISTS machine_keys (
        machine_id    INTEGER NOT NULL,
        key_path      TEXT NOT NULL,
        pubkey        TEXT NOT NULL,
        fingerprint   TEXT NOT NULL,
        pushed_at     INTEGER NOT NULL,
        PRIMARY KEY (machine_id, key_path)
    )"#,
];

const STATEMENTS_V22: &[&str] = &[
    // 备用地址（2026-12-30 用户拍板）：同一服务的另一网络接口兕底——主地址
    // 连接级连不上时转发与探活自动改走它（如雷电直连断、局域网兕底）。
    // NULL = 无备用。只存地址不存秘密（Key 与主地址共用）。
    "ALTER TABLE backends ADD COLUMN backup_base_url TEXT",
];

const STATEMENTS_V23: &[&str] = &[
    // 跨机速率面板片③：速率面板部署记账。(机器, 端) → 我方部署文件在远端的现哈希。
    // 判据与 machine_skills 同款：无记账 + 远端有我方文件 = Foreign（拒动，配
    // 「纳管现有目录」动作）；有记账 = 可重同步覆盖。deployed_hash 只覆盖我方部署的
    // File 项（settings.json / jsonc 登记是补丁项，不入哈希——补丁可重放，文件才是
    // 归属判据）。删机器连带清（store::delete_machine）。
    r#"CREATE TABLE IF NOT EXISTS machine_exts (
        machine_id    INTEGER NOT NULL,
        app           TEXT NOT NULL,
        deployed_hash TEXT NOT NULL,
        installed_at  INTEGER NOT NULL,
        PRIMARY KEY (machine_id, app)
    )"#,
];

const STATEMENTS_V20: &[&str] = &[
    // 跨机技能部署记账（计划 2026-12-28-跨机代理接管与同步 D6）：本机 SSOT 技能目录
    // 投影到远端机器某客户端目录的归属台账。判据换口径——不再「指向 SSOT 软链 / 内容
    // 一致即我方」（远端是独立文件系统，软链与逐字节比对都不可靠），改为「记账哈希 vs
    // 远端现哈希」：相等 = 我方未漂移；不等 = 我方已变（可重同步覆盖）；无记账 = Foreign
    // （用户自有，拒动——评审 P2-4：首次向已有同名技能的机器部署必被拒，故配「纳管现有
    // 目录」动作把远端现哈希写入记账，此后按我方条目管理）。
    // method 恒 "copy"（D6 拍板：远端强制 Copy，不试软链——远端文件系统与本机不同构，
    // 软链没有可靠性保证）。ssot_hash 是部署时 SSOT 源的哈希，deployed_hash 是部署后
    // 远端目录的哈希（纳管动作写入远端现哈希）。
    r#"CREATE TABLE IF NOT EXISTS machine_skills (
        machine_id    INTEGER NOT NULL,
        skill_dir     TEXT NOT NULL,
        app           TEXT NOT NULL,
        ssot_hash     TEXT NOT NULL,
        deployed_hash TEXT NOT NULL,
        method        TEXT NOT NULL DEFAULT 'copy',
        deployed_at   INTEGER NOT NULL,
        PRIMARY KEY (machine_id, skill_dir, app)
    )"#,
];

const MIGRATIONS: &[&[&str]] = &[
    STATEMENTS_V1,
    STATEMENTS_V2,
    STATEMENTS_V3,
    STATEMENTS_V4,
    STATEMENTS_V5,
    STATEMENTS_V6,
    STATEMENTS_V7,
    STATEMENTS_V8,
    STATEMENTS_V9,
    STATEMENTS_V10,
    STATEMENTS_V11,
    STATEMENTS_V12,
    STATEMENTS_V13,
    STATEMENTS_V14,
    STATEMENTS_V15,
    STATEMENTS_V16,
    STATEMENTS_V17,
    STATEMENTS_V18,
    STATEMENTS_V19,
    STATEMENTS_V20,
    STATEMENTS_V21,
    STATEMENTS_V22,
    STATEMENTS_V23,
];

pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)",
    )?;
    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |r| r.get(0),
    )?;

    for (idx, statements) in MIGRATIONS.iter().enumerate() {
        let target = idx as i64 + 1;
        if current >= target {
            continue;
        }
        conn.execute_batch("BEGIN")?;
        let applied = (|| -> rusqlite::Result<()> {
            for sql in *statements {
                conn.execute_batch(sql)?;
            }
            conn.execute(
                "INSERT INTO schema_version (version, applied_at) VALUES (?1, ?2)",
                rusqlite::params![target, crate::types::now_ms()],
            )?;
            Ok(())
        })();
        match applied {
            Ok(()) => conn.execute_batch("COMMIT")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(err);
            }
        }
    }

    debug_assert!(SCHEMA_VERSION as usize <= MIGRATIONS.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_is_idempotent_and_creates_tables() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(count >= 13, "expected all tables, got {count}");
        let v: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as i64);

        // V9 的启停脚本两列必须真落到位（迁移跑完就该在，前端要读）。
        for col in ["start_script", "stop_script"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('backends') WHERE name = ?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "backends 缺列 {col}");
        }

        // V15 的直连列必须真落到位（三态取用要读它）。
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('backends') WHERE name = 'direct'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "backends 缺列 direct");

        // V17 的互斥属性列必须真落到位（判据唯一入路 engine::exclusive_of 读它）。
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('backends') WHERE name = 'exclusive'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "backends 缺列 exclusive");
    }

    /// **老库升级路径**：真用户手里的库是「建好就再没重建过」的，迁移只能往上加、不能丢行。
    ///
    /// 已有的那条只验了「新库连跑两遍」，那走的是 `CREATE TABLE IF NOT EXISTS` 的空路径 ——
    /// 16 个版本里真正会咬人的是 `ALTER TABLE … ADD COLUMN` 那 21 条：版本记错、语句顺序反了、
    /// 或者哪条依赖了更早版本才有的列，都会让**存量用户**的库当场升级失败（回滚后库停在旧版，
    /// 应用却按新版读列）。这里把库退回到 v1 的样子再升级，验三件事：版本追平、老行还在、
    /// 新列带着默认值回来。
    ///
    /// 退回去的办法：先把 V2 之后新增的列全 DROP 掉（SQLite 3.35+ 支持），再把 `schema_version`
    /// 里 >1 的记录删掉。下面这份清单是照着 `STATEMENTS_V2..V16` 抄的 —— 以后加了新迁移记得
    /// 同步补进来；漏补只会让这条测试弱一点（少退一列），不会假红。
    #[test]
    fn upgrades_an_existing_database_without_losing_rows() {
        const POST_V1_COLUMNS: &[(&str, &str)] = &[
            ("usage_daily", "errors"),
            ("backends", "webui_user"),
            ("backends", "webui_password"),
            ("backend_models", "accept_upstream"),
            ("backend_models", "probe_ctx"),
            ("backend_models", "probe_output"),
            ("backend_models", "probe_reasoning"),
            ("backend_models", "probe_vlm"),
            ("model_meta", "reasoning"),
            ("model_meta", "vlm"),
            ("model_meta", "price_input"),
            ("model_meta", "price_output"),
            ("model_meta", "price_cache_read"),
            ("model_meta", "price_cache_creation"),
            ("backends", "start_script"),
            ("backends", "stop_script"),
            ("backends", "alt_engine"),
            ("backend_models", "kind"),
            ("usage_records", "media_images"),
            ("usage_records", "media_seconds"),
            ("backends", "direct"),
            ("backends", "exclusive"),
            ("backends", "backup_base_url"),
        ];

        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();

        // 老库里先有数据（只写 v1 就存在的列），升级后必须原样在。
        conn.execute(
            "INSERT INTO backends (name, base_url, protocol, created_at, updated_at)
             VALUES ('old-lib', 'http://127.0.0.1:9/openai', 'openai_chat', 1000, 2000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO usage_records (request_id, ts, backend, model, input_tokens)
             VALUES ('req-old', 3000, 'old-lib', 'm1', 42)",
            [],
        )
        .unwrap();

        for (table, col) in POST_V1_COLUMNS {
            conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {col}"))
                .unwrap_or_else(|e| panic!("退回 v1 时删列失败 {table}.{col}：{e}"));
        }
        conn.execute("DELETE FROM schema_version WHERE version > 1", [])
            .unwrap();

        migrate(&conn).unwrap();

        let v: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as i64, "版本没追平");

        // 老行一行不少、字段不变。
        let (name, url, created): (String, String, i64) = conn
            .query_row(
                "SELECT name, base_url, created_at FROM backends WHERE name = 'old-lib'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (name.as_str(), url.as_str(), created),
            ("old-lib", "http://127.0.0.1:9/openai", 1000)
        );
        let tokens: i64 = conn
            .query_row(
                "SELECT input_tokens FROM usage_records WHERE request_id = 'req-old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tokens, 42, "用量行丢了或被改写");

        // 21 条 ADD COLUMN 必须条条落地。判「列在不在」只能查 pragma：
        // 用 SELECT 取值来判会把「空表」和「列不存在」混成同一个失败（上一版就是这么假绿的）。
        let col_def = |t: &str, c: &str| -> Option<(bool, Option<String>)> {
            conn.query_row(
                "SELECT \"notnull\", CAST(dflt_value AS TEXT) FROM pragma_table_info(?1) WHERE name = ?2",
                [t, c],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .ok()
        };
        for (table, c) in POST_V1_COLUMNS {
            assert!(col_def(table, c).is_some(), "升级后仍缺列 {table}.{c}");
        }

        // 声明 NOT NULL DEFAULT 0 的列：退回后必须带着 0 回来（漏默认值老库读列即失败）。
        for (table, c) in [
            ("usage_daily", "errors"),
            ("backend_models", "accept_upstream"),
            ("model_meta", "reasoning"),
            ("model_meta", "vlm"),
            ("backends", "direct"),
        ] {
            assert_eq!(
                col_def(table, c),
                Some((true, Some("0".to_string()))),
                "{table}.{c} 的 NOT NULL DEFAULT 0 没落位"
            );
        }

        // 可空列则是「可空 + 无默认」：老行读出来是 NULL，UI 显示 —，不许被塞假值。
        for (table, c) in [
            ("backends", "webui_user"),
            ("backends", "webui_password"),
            ("backends", "start_script"),
            ("backends", "stop_script"),
            ("backends", "alt_engine"),
            ("backend_models", "kind"),
            ("backend_models", "probe_ctx"),
            ("model_meta", "price_input"),
            ("usage_records", "media_seconds"),
        ] {
            assert_eq!(
                col_def(table, c),
                Some((false, None)),
                "{table}.{c} 应是可空无默认"
            );
        }

        // 既有行上的取值语义：NOT NULL 列被填成 0，可空列填 NULL（不是 0、不是空串）。
        let (direct, media_null): (i64, bool) = conn
            .query_row(
                "SELECT direct, media_seconds IS NULL FROM usage_records u JOIN backends b ON b.name = u.backend WHERE u.request_id = 'req-old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(direct, 0, "老后端行的 direct 应被填成 0");
        assert!(media_null, "老用量行的 media_seconds 应是 NULL");

        // V17 的互斥列默认是 -1（按引擎默认），不是 0——老行必须落回 -1，
        // 否则升级后 halogen 会被当成「用户强制非互斥」，切档机制静默失效。
        let excl: i64 = conn
            .query_row(
                "SELECT exclusive FROM backends WHERE name = 'old-lib'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(excl, -1, "老后端行的 exclusive 应被填成 -1（按引擎默认）");

        // V16 建的是表不是列，也得跟着升级长出来。
        let keys: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='gateway_keys'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(keys, 1, "gateway_keys 没建出来");

        // V18 的机器表（跨机计划 D3）同理：表不是列，pragma_table_info 查不到它。
        let machines: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='machines'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(machines, 1, "machines 没建出来");

        // V19 的机器代理台账表（跨机计划 D4）同理。
        let m_agents: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='machine_agents'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(m_agents, 1, "machine_agents 没建出来");

        // 再跑一遍必须是空操作（升级完的库不该被二次迁移改动）。
        migrate(&conn).unwrap();
        let v2: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v2, MIGRATIONS.len() as i64, "重复迁移多写了版本行");
    }
}
