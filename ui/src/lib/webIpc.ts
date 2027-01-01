// 网页传输层（计划《网页版远程操控》§五「界面来源」）：浏览器里 `ipc()` 改走这里，
// 按《网页版 · 命令 REST 映射表》把命令名映射到同源 `/admin/*` 端点。
//
// 只做传输三件事：参数改名、响应形状还原（REST 有的包 `{data:…}`、IPC 是裸数组）、
// 错误翻译成人话。**不藏业务逻辑**（计划 §五「界面落地位置」的写死约束）——
// 每个映射的底层与桌面 IPC 转调同一函数，同源由结构成立，这里不再各算一套。
//
// 鉴权：同源 fetch 自动带会话 Cookie（子件 d 的 `llm_switch_web` 票），
// 401 时给「钥匙失效」的看得懂提示，不白屏不假装正常（计划 §四.1）。
import { t, ts } from "./i18n";

/**
 * 路径段转义（2026-12-27 修）。
 *
 * 为什么必须有：映射表里的段值大半是**用户手输的自由文本**——后端名、技能目录名、
 * 预设名、钥匙名。裸插值遇到 `/` 会把一条路由劈成两段（实测
 * `GET /admin/backends/probe/slash/capabilities` → 404「no route」，而同一后端
 * 用 `%2F` 编码访问是 200），空格 / `#` / `?` / `%` / `@` / `+` 也各有说法。
 * 桌面侧走 Tauri invoke 不经 URL，所以这个坑只在网页版存在，且**只有名字里带
 * 这些字符的后端才踩**——平时全绿，换个名字就全线打不开，属最难归因的那类。
 *
 * 用 `encodeURIComponent` 而非 `encodeURI`：前者连 `/ ? # & =` 一起转义，
 * 正是「一个段」该有的样子；后者会放行这些保留字符，等于没转。
 */
const seg = (v: unknown): string => encodeURIComponent(String(v ?? ""));

type Args = Record<string, unknown>;
type Q = Record<string, string | number | boolean | null | undefined>;

type Method = "GET" | "POST" | "PUT" | "DELETE";

interface SpecCommon {
  /** 静态路径，或按 args 拼（接管域的 `:app` / `:id` 段）。 */
  path: string | ((a: Args) => string);
  /** args → query 参数（null/undefined/空串不上 URL）。 */
  query?: (a: Args) => Q;
  method?: Method;
  /** args → JSON 请求体（是否必填由下面的联合按方法卡死）。 */
  body?: (a: Args) => unknown;
  /** 该端点只吃路径/query、不吃体（逐条实测过，见下方说明）。 */
  noBody?: boolean;
  /** REST 响应 → 与桌面 IPC 返回同形（拆包或改形）。缺省原样透传。 */
  adapt?: (d: unknown, a: Args) => unknown;
  /** 响应按文本取（NDJSON 导出），不走 JSON 解析。 */
  text?: boolean;
  /** 网页版够不着这条能力：不发请求，直接如实报「尚未接入」。 */
  unavailable?: boolean;
}

/**
 * 2026-12-27 收紧：`body` 从「可选」改成「非 GET 必须表态」。
 *
 * 为什么：原先 `body` 可省，漏写就是**静默发空体**——handler 那边 `Json<T>` 提取器
 * 直接 415「Expected request with Content-Type: application/json」，实测有 10 条写命令
 * 在网页版一直打不通（矩阵格子、claude 开关、模型元数据/单价、日志保留、技能安装、
 * 加仓库、预设还原、归档备份）。这种缺陷 tsc/eslint/build 全绿也照旧漏，只有真点一次
 * 才现形，所以改成编译期拦截：非 GET 要么给 `body`，要么显式 `noBody: true`
 * （表示该端点只吃路径/query，逐条实测过），两者都没有就编译不过。
 */
type Spec =
  | (SpecCommon & { method?: "GET"; noBody?: never })
  | (SpecCommon & {
      method: Exclude<Method, "GET">;
      body: (a: Args) => unknown;
      noBody?: never;
    })
  | (SpecCommon & {
      method: Exclude<Method, "GET">;
      noBody: true;
      body?: never;
    })
  /** 降级项：后端契约未对齐等，网页版不发这条请求（原因写在条目注释里）。 */
  | (SpecCommon & { unavailable: true })

/** 日志过滤器的两侧命名差：IPC 用 `only_errors`，REST 用 `errors_only`（映射表 §3.1 订正入档）。 */
const logFilterQ = (a: Args): Q => ({
  level: (a.level as string) || null,
  backend: (a.backend as string) || null,
  model: (a.model as string) || null,
  key_name: (a.key_name as string) || null,
  // 片④ 两维：机器按 id 筛、时间窗起点。**不透传就会静默丢维度**——
  // 网页版用户选了机器，回来的却是全部机器的行，且界面不会报错。
  // 载荷那边已归一成 `number | null`（0 与空串都在那一层判掉），此处直传不再 `|| null`。
  machine_id: (a.machine_id as number | null) ?? null,
  from: (a.from as number | null) ?? null,
  text: (a.text as string) || null,
  errors_only: a.only_errors === true,
  limit: (a.limit as number) ?? null,
  offset: (a.offset as number) ?? null,
});

const winQ = (a: Args): Q => ({ from: a.from as number, to: a.to as number });

/**
 * 观测域 + 壳层映射（观测页界面接线片）。其余命令不在表里——
 * 调用会拿到「网页版尚未接入」的如实报错，不做假成功（片⑦ 收口隐藏入口）。
 */
const SPECS: Record<string, Spec> = {
  // —— 壳 / 全局 ——
  get_status: {
    path: "/status",
    // REST 的 backends 是明细数组、IPC 是计数；今日计数已随本片补进 REST（同 UTC 日界口径）。
    adapt: (d) => {
      const s = d as Record<string, unknown>;
      return {
        version: s.version,
        listen: s.listen,
        uptime_ms: s.uptime_ms,
        paused: s.paused,
        backends: Array.isArray(s.backends) ? s.backends.length : s.backends,
        today_requests: s.today_requests,
        today_tokens: s.today_tokens,
      };
    },
  },
  set_paused: {
    noBody: true,
    // 一个开关两条路由（与菜单栏同一开关）：true→pause、false→resume（路径在 resolvePath 里选）。
    method: "POST",
    path: "/admin/gateway/pause",
    adapt: (d) => (d as Record<string, unknown>)?.paused,
  },
  // —— 观测域 ——
  get_backend_telemetry: { path: "/admin/telemetry" },
  get_rates: { path: "/admin/rates" },
  get_engine_rates: { path: "/admin/rates/engine" },
  get_backend_model_rates: { path: "/admin/rates/backend-models" },
  list_backends: { path: "/admin/backends", adapt: (d) => (d as Record<string, unknown>)?.data ?? [] },
  get_sys_stats: { path: "/admin/sys-stats" },
  usage_stats: { path: "/admin/usage/stats", query: winQ },
  usage_daily: { path: "/admin/usage/daily", query: (a) => ({ days: a.days as number }) },
  usage_cost: { path: "/admin/usage/cost", query: winQ },
  usage_media: { path: "/admin/usage/media", query: winQ },
  logs_query: { path: "/admin/logs", query: logFilterQ, adapt: (d) => (d as Record<string, unknown>)?.data ?? [] },
  logs_facets: { path: "/admin/logs/facets" },
  logs_export: { path: "/admin/logs/export", query: logFilterQ, text: true },
  // 形状还原：IPC `logs_purge` 回删除条数（usize），REST 包 {"deleted":…}——2026-12-27 实测对齐。
  logs_purge: {
    path: "/admin/logs/purge",
    method: "POST",
    body: (a) => ({ before_ts: a.beforeTs }),
    adapt: (d) => (d as { deleted?: number })?.deleted,
  },
  get_log_level: { path: "/admin/logs/level" },
  // IPC `set_log_level` 的返回是 `()`，Tauri 序列化成 null；REST 回 {"ok":true}。
  // 这里还原成 null 而不是留对象，免得网页侧拿到「看着像成功值」的对象。
  set_log_level: {
    path: "/admin/logs/level",
    method: "PUT",
    body: (a) => ({ level: a.level }),
    adapt: () => null,
  },
  gateway_keys_list: { path: "/admin/keys" },
  // —— 代理接管域（代理页接线片）：全部转调与桌面 IPC 同一底层（片②③ 已钉同源）——
  takeover_status: { path: "/admin/takeover" },
  matrix_get: { path: "/admin/matrix" },
  // handler 从体里取 app/model/op/slot（`Json<Value>`）。2026-12-27 修：原先没声明 body，
  // 浏览器发的是空体 → axum 直接 415「Expected request with Content-Type: application/json」，
  // 矩阵 every 格子操作在网页版全打不通。形状逐字对 `routes.rs` 的 matrix_cell。
  matrix_cell: {
    path: "/admin/matrix/cell",
    method: "POST",
    body: (a) => ({ app: a.app, model: a.model, op: a.op, slot: (a.slot as string) ?? null }),
  },
  client_list: { path: "/admin/clients" },
  agents_scan: {
    path: "/admin/agents/scan",
    query: (a) => ({ force: (a.force as boolean) ?? null, only: (a.only as string) ?? null }),
  },
  agents_set_enabled: {
    path: (a) => `/admin/takeover/${seg(a.app)}/enabled`,
    method: "POST",
    body: (a) => ({ enabled: a.enabled }),
  },
  get_takeover_settings: { path: "/admin/takeover/settings" },
  // IPC 入参 `value`/`thinkingLevel`，REST 体叫 `codex_wire_api`/`thinking_level`
  // （命名差在此改名，页面不动）。未传的键 stringify 后消失 = REST 侧"不改这项"。
  set_takeover_settings: {
    path: "/admin/takeover/settings",
    method: "PUT",
    body: (a) => ({ codex_wire_api: a.value, thinking_level: a.thinkingLevel }),
  },
  claude_switches_get: { path: "/admin/takeover/claude/switches" },
  // handler 读 body 的 key/value（`Json<Value>`）。同上：漏声明 body 即 415。
  claude_switch_set: {
    path: "/admin/takeover/claude/switches",
    method: "PUT",
    body: (a) => ({ key: a.key, value: a.value }),
  },
  takeover_backups: { path: "/admin/takeover/backups" },
  takeover_restore_backup: {
    noBody: true,
    path: (a) => `/admin/takeover/backups/${seg(a.id)}/restore`,
    method: "POST",
  },
  takeover_delete_backup: {
    noBody: true,
    path: (a) => `/admin/takeover/backups/${seg(a.id)}`,
    method: "DELETE",
  },
  takeover_files: { path: (a) => `/admin/takeover/${seg(a.app)}/files` },
  takeover_read_file: {
    path: (a) => `/admin/takeover/${seg(a.app)}/file`,
    query: (a) => ({ index: a.index as number, reveal: (a.reveal as boolean) ?? null }),
  },
  takeover_write_file: {
    path: (a) => `/admin/takeover/${seg(a.app)}/file`,
    method: "PUT",
    body: (a) => ({ index: a.index, content: a.content, base_sha: a.base_sha }),
  },
  takeover_model_get: { path: (a) => `/admin/takeover/${seg(a.app)}/model` },
  // 2026-12-27：这条**刻意不发请求**。两侧的入参形状不同构，不是改个名就能接上的——
  //   · 桌面 IPC `takeover_model_set(default, tiers, slots)`：`slots` 是「槽名→模型」映射，
  //     后端按 app 分派到 pi_main/pi_small/codex_sub，并置 manage_* 标志、再拿文件真值
  //     回填没动过的槽（`commands/takeover.rs`）。
  //   · REST `PUT /admin/takeover/:app/model`：体直接反序列化成 `Selection`，**没有 slots 这个
  //     字段**，manage_* 也得调用方自己给。
  // 于是若在这里把 slots 折算成 pi_main/pi_small/codex_sub，等于把后端那套分派+回填规则抄进
  // 传输层（本文件开头写死「不藏业务逻辑」，且属铁律 3 的平行实现）；不折算则 pi/codex 的
  // 专属槽改动会被静默丢弃（manage_* 为假 → 后端用真值洗回），那是**假成功**，比报错更坏。
  // 原先的表现是无体 415（吵但没有假成功），现按片⑦ 降级口径改成如实的「尚未接入」，
  // 并把契约缺口的修法冒泡进 `docs/plans/待用户确认.md`（后端下沉一份共用写入函数，两侧都过它）。
  takeover_model_set: {
    path: (a) => `/admin/takeover/${seg(a.app)}/model`,
    method: "PUT",
    unavailable: true,
  },
  takeover_apply: { path: (a) => `/admin/takeover/${seg(a.app)}/apply`, method: "POST", noBody: true },
  takeover_revert: { path: (a) => `/admin/takeover/${seg(a.app)}/revert`, method: "POST", noBody: true },
  takeover_path_set: {
    path: (a) => `/admin/takeover/${seg(a.app)}/path`,
    method: "PUT",
    body: (a) => ({ default: a.default, path: (a.path as string) ?? null }),
  },
  // 恢复默认 = path 缺省（与 IPC `takeover_path_reset` 同语义，片③ 子件 a 定档）。
  takeover_path_reset: {
    path: (a) => `/admin/takeover/${seg(a.app)}/path`,
    method: "PUT",
    body: (a) => ({ default: a.default }),
  },
  // —— 技能域（技能页接线片）：映射表 §3.3 定档「复用」为主，全部转调同一服务层 ——
  get_skills: { path: "/admin/skills", adapt: (d) => (d as Record<string, unknown>)?.skills ?? [] },
  scan_skills: { path: "/admin/skills/scan", method: "POST", noBody: true },
  discover_skills: { path: "/admin/skills/discover", method: "POST", body: (a) => ({ force: a.force === true }) },
  search_skills: {
    path: "/admin/skills/search",
    query: (a) => ({ q: a.q as string, limit: (a.limit as number) ?? null }),
  },
  // handler 吃 `Json<InstallReq>{owner,name,branch?,path?}`，与 IPC 入参同名，原样送。
  install_skill: {
    path: "/admin/skills/install",
    method: "POST",
    body: (a) => ({ owner: a.owner, name: a.name, branch: (a.branch as string) ?? null, path: (a.path as string) ?? null }),
  },
  import_skills_zip: { path: "/admin/skills/import-zip", method: "POST", body: (a) => ({ path: a.path }) },
  claim_skill: { path: "/admin/skills/claim", method: "POST", body: (a) => ({ dir: a.dir, apps: a.apps }) },
  uninstall_skill: { path: (a) => `/admin/skills/${seg(a.dir)}`, method: "DELETE", noBody: true },
  check_skill_updates: { path: "/admin/skills/check-updates", method: "POST", noBody: true },
  // dir 缺省 = 全量更新（与 IPC 同语义）；体里省略该键。
  update_skill: {
    path: "/admin/skills/update",
    method: "POST",
    body: (a) => (a.dir ? { dir: a.dir } : {}),
  },
  read_skill_doc: {
    path: (a) => `/admin/skills/${seg(a.dir)}/doc`,
    adapt: (d) => (d as Record<string, unknown>)?.content,
  },
  set_skill_app_enabled: {
    path: (a) => `/admin/skills/${seg(a.dir)}/apps/${seg(a.app)}`,
    method: "PUT",
    body: (a) => ({ enabled: a.enabled }),
  },
  get_skill_settings: { path: "/admin/skills/settings" },
  // IPC 入参叫 `method`，REST 体叫 `sync_method`（命名差在此改名）。
  set_skill_sync_method: {
    path: "/admin/skills/settings",
    method: "PUT",
    body: (a) => ({ sync_method: a.method }),
  },
  list_skill_backups: { path: "/admin/skills/backups", adapt: (d) => (d as Record<string, unknown>)?.backups ?? [] },
  backup_skills_now: { path: "/admin/skills/backups", method: "POST", noBody: true },
  delete_skill_backup: { path: (a) => `/admin/skills/backups/${seg(a.id)}`, method: "DELETE", noBody: true },
  restore_skill_backup: { path: (a) => `/admin/skills/backups/${seg(a.id)}/restore`, method: "POST", noBody: true },
  list_skill_repos: { path: "/admin/skills/repos", adapt: (d) => (d as Record<string, unknown>)?.repos ?? [] },
  // 两侧语义同为「成功即成立」：IPC 命令 `Ok(true)`，REST 回 {"ok":true}（handler 丢弃了
  // 服务层的 () 返回值，两端都不区分「新增/已存在」——照实还原，不编更细的值）。
  add_skill_repo: {
    path: "/admin/skills/repos",
    method: "POST",
    // handler 吃 `Json<RepoReq>{owner,name,branch?}`（漏 body 即 415）。
    body: (a) => ({ owner: a.owner, name: a.name, branch: (a.branch as string) ?? null }),
    adapt: (d) => Boolean((d as { ok?: boolean })?.ok),
  },
  delete_skill_repo: { path: (a) => `/admin/skills/repos/${seg(a.id)}`, method: "DELETE", noBody: true },
  set_skill_repo_enabled: {
    path: (a) => `/admin/skills/repos/${seg(a.id)}/enabled`,
    method: "PUT",
    body: (a) => ({ enabled: a.enabled }),
  },
  // 桌面是扫描动作、网关是 GET（映射表 §3.3：接线按网关侧走）。
  scan_unmanaged_skills: { path: "/admin/skills/unmanaged", adapt: (d) => (d as Record<string, unknown>)?.unmanaged ?? [] },
  // —— 后端管理页（后端页接线片）：端点片② 已落，全部转调同一底层 ——
  // IPC 入参包一层 {input}，REST 体就是 BackendInput 本身（拆包在此）。
  // IPC `upsert_backend` 回裸 id（i64），REST 回 {"id":…}。今天两处调用点都忽略返回值，
  // 但形状不同就是坑：谁将来用了它，网页侧会拿到对象。按桥的既有职责还原成 id。
  upsert_backend: {
    path: "/admin/backends",
    method: "POST",
    body: (a) => a.input,
    adapt: (d) => (d as { id?: number })?.id,
  },
  delete_backend: { path: (a) => `/admin/backends/${seg(a.name)}`, method: "DELETE", noBody: true },
  set_backend_enabled: {
    path: (a) => `/admin/backends/${seg(a.name)}/enabled`,
    method: "POST",
    body: (a) => ({ enabled: a.enabled }),
  },
  set_backend_exclusive: {
    path: (a) => `/admin/backends/${seg(a.name)}/exclusive`,
    method: "POST",
    body: (a) => ({ exclusive: a.exclusive }),
  },
  list_param_overrides: { path: "/admin/params", adapt: (d) => (d as Record<string, unknown>)?.overrides ?? [] },
  model_meta_get: { path: "/admin/models/meta" },
  // ②区模型指标合成（后端页接线收尾片）：与 IPC `model_metrics` 转调同一
  // `backend::model_metrics_view`，裸数组直传（无 {data} 包层）。
  model_metrics: { path: "/admin/models/metrics" },
  // —— 引擎档位（引擎页接线片）：端点片⑤ 已落，全部转调 services::halctl 同一底层 ——
  halctl_status: { path: (a) => `/admin/engines/${seg(a.ch)}/status` },
  halctl_control: {
    path: (a) => `/admin/engines/${seg(a.ch)}/control`,
    method: "POST",
    body: (a) => ({ action: a.action }),
  },
  halctl_logs: {
    path: (a) => `/admin/engines/${seg(a.ch)}/logs`,
    query: (a) => ({ tail: (a.tail as number) ?? null, level: (a.level as string) ?? null }),
  },
  halctl_versions: { path: (a) => `/admin/engines/${seg(a.ch)}/versions` },
  halctl_switch: {
    path: (a) => `/admin/engines/${seg(a.ch)}/switch`,
    method: "POST",
    body: (a) => ({ tag: a.tag }),
  },
  halctl_backup: { path: (a) => `/admin/engines/${seg(a.ch)}/backup`, method: "POST", noBody: true },
  halctl_restore: { path: (a) => `/admin/engines/${seg(a.ch)}/restore`, method: "POST", noBody: true },
  // DELETE 带 JSON 体（handler 吃 Json<EngineImageBody>）；fetch 支持。
  halctl_image_del: {
    path: (a) => `/admin/engines/${seg(a.ch)}/image`,
    method: "DELETE",
    body: (a) => ({ tag: a.tag }),
  },
  halctl_env: { path: (a) => `/admin/engines/${seg(a.ch)}/env` },
  // REST 体就是 values 映射本身（handler 吃 Json<Value>），不包 {values}。
  halctl_env_save: {
    path: (a) => `/admin/engines/${seg(a.ch)}/env`,
    method: "PUT",
    body: (a) => a.values,
  },
  halctl_env_preset_save: {
    path: (a) => `/admin/engines/${seg(a.ch)}/env/presets`,
    method: "POST",
    body: (a) => ({ name: a.name, values: a.values }),
  },
  halctl_env_preset_del: {
    noBody: true,
    path: (a) => `/admin/engines/${seg(a.ch)}/env/presets/${seg(a.name)}`,
    method: "DELETE",
  },
  halctl_env_preset_apply: {
    path: (a) => `/admin/engines/${seg(a.ch)}/env/apply`,
    method: "POST",
    body: (a) => ({ name: a.name }),
  },
  halctl_cfg_get: { path: (a) => `/admin/engines/${seg(a.ch)}/config` },
  halctl_cfg_set: {
    path: (a) => `/admin/engines/${seg(a.ch)}/config`,
    method: "PUT",
    body: (a) => ({ hosts: a.hosts, user: a.user, proj: a.proj }),
  },
  halctl_use_engine: {
    path: "/admin/engines/use",
    method: "POST",
    body: (a) => ({ backend: a.backend, engine: a.engine }),
  },
  hal_model_switch: {
    path: "/admin/engines/model-switch",
    method: "POST",
    body: (a) => ({ backend: a.backend, model: a.model }),
  },
  // —— 设置域（设置页接线片）：端点片⑥ + 钥匙 v0.2.156 已落，全部转调同一底层 ——
  get_routing: { path: "/admin/settings/routing" },
  // IPC 入参包一层 {routing}，REST 体就是 RoutingCfg 本身（拆包在此）。
  set_routing: { path: "/admin/settings/routing", method: "PUT", body: (a) => a.routing },
  logs_retention: { path: "/admin/settings/logs-retention" },
  // 同 add_skill_repo：IPC `Ok(true)` vs REST {"ok":true}，语义一致才还原。
  set_logs_retention: {
    path: "/admin/settings/logs-retention",
    method: "PUT",
    // handler 吃 `Json<LogsRetentionBody>{retention_days,max_mb}`，与 IPC 入参同名。
    body: (a) => ({ retention_days: a.retention_days, max_mb: a.max_mb }),
    adapt: (d) => Boolean((d as { ok?: boolean })?.ok),
  },
  config_archive_info: { path: "/admin/settings/archive/info" },
  // handler 吃 `Json<ArchiveTargetBody>{target}`（漏 body 即 415）。
  config_archive_backup_to: {
    path: "/admin/settings/archive/backup",
    method: "POST",
    body: (a) => ({ target: a.target }),
  },
  // 命名差：IPC 入参叫 `source`，REST 体叫 `target`（与 backup 同形）——在此改名。
  config_archive_restore_from: {
    path: "/admin/settings/archive/restore",
    method: "POST",
    body: (a) => ({ target: a.source }),
  },
  preset_status: { path: "/admin/preset" },
  // handler 从体里取可选 app（`Json<Value>`）；空 app = 全量还原（与 IPC 同语义）。
  preset_restore: {
    path: "/admin/preset/restore",
    method: "POST",
    body: (a) => ({ app: (a.app as string) ?? null }),
  },
  // IPC 入参包一层 {input}，REST 体就是 {name, key?}（拆包在此）。
  gateway_keys_create: { path: "/admin/keys", method: "POST", body: (a) => a.input },
  gateway_keys_rename: {
    path: (a) => `/admin/keys/${seg(a.id)}/rename`,
    method: "POST",
    body: (a) => ({ name: a.name }),
  },
  gateway_keys_set_enabled: {
    path: (a) => `/admin/keys/${seg(a.id)}/enabled`,
    method: "POST",
    body: (a) => ({ enabled: a.enabled }),
  },
  gateway_keys_delete: { path: (a) => `/admin/keys/${seg(a.id)}`, method: "DELETE", noBody: true },
  // gateway_keys_secret 刻意无路由（明文重取只走桌面剪贴板，安全立场）——网页隐藏入口。
  // —— 跨机机器管理（计划 2026-12-28-跨机 D3）：与桌面 IPC 共用 Store 方法与连通测试 ——
  machines_list: { path: "/admin/machines" },
  // 局域网候选机发现（计划 2026-12-29-跨机 片①）：只读端口探测，无入参。
  machines_discover: { path: "/admin/machines/discover" },
  // IPC 入参包一层 {input}，REST 体就是 MachineBody 本身（拆包在此）。
  machines_create: { path: "/admin/machines", method: "POST", body: (a) => a.input },
  machines_update: {
    path: (a) => `/admin/machines/${seg(a.id)}`,
    method: "PUT",
    body: (a) => a.input,
  },
  machines_set_enabled: {
    path: (a) => `/admin/machines/${seg(a.id)}/enabled`,
    method: "POST",
    body: (a) => ({ enabled: a.enabled }),
  },
  machines_delete: { path: (a) => `/admin/machines/${seg(a.id)}`, method: "DELETE", noBody: true },
  machines_test: {
    path: (a) => `/admin/machines/${seg(a.id)}/test`,
    method: "POST",
    body: (a) => ({ confirm: a.confirm ?? false }),
  },
  // 跨机扫描器（跨机计划片③）：立即扫描 / 读台账 / 显式纳管。
  machines_scan: {
    path: (a) => `/admin/machines/${seg(a.id)}/scan`,
    method: "POST",
    noBody: true,
  },
  machines_agents: { path: (a) => `/admin/machines/${seg(a.id)}/agents` },
  machines_adopt: {
    path: (a) => `/admin/machines/${seg(a.id)}/agents/${seg(a.app)}/adopt`,
    method: "POST",
    noBody: true,
  },
  // —— 跨机远端接管写路径（跨机计划片④ / D1；一键接管片①：八端通用）——
  // IPC 入参 app 可选（缺省 claude，向后兼容）；REST 路径段同形。
  machine_takeover_apply: {
    path: (a) => `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/apply`,
    method: "POST",
    noBody: true,
  },
  // IPC 入参 selection 是 Selection 本体；REST 体包一层 {selection}。
  machine_takeover_set_model: {
    path: (a) => `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/model`,
    method: "POST",
    body: (a) => ({ selection: a.selection }),
  },
  machine_takeover_resync: {
    path: (a) => `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/resync`,
    method: "POST",
    noBody: true,
  },
  machine_takeover_revert: {
    path: (a) => `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/revert`,
    method: "POST",
    noBody: true,
  },
  machine_takeover_backups: {
    path: (a) => `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/backups`,
  },
  machine_takeover_restore_backup: {
    path: (a) =>
      `/admin/machines/${seg(a.id)}/takeover/${seg(a.app ?? "claude")}/backups/${seg(a.backup_id)}/restore`,
    method: "POST",
    noBody: true,
  },
  // —— 跨机技能部署（跨机计划片⑥ / D6）：强制 Copy + 记账哈希鉴定 + 纳管，与桌面 IPC 同源 ——
  // IPC 入参 {id, dir, app}；REST 体 {dir, app}（id 在路径）。
  machine_skill_deploy: {
    path: (a) => `/admin/machines/${seg(a.id)}/skills/deploy`,
    method: "POST",
    body: (a) => ({ dir: a.dir, app: a.app }),
  },
  machine_skill_adopt: {
    path: (a) => `/admin/machines/${seg(a.id)}/skills/adopt`,
    method: "POST",
    body: (a) => ({ dir: a.dir, app: a.app }),
  },
  machine_skill_ledger: {
    path: (a) => `/admin/machines/${seg(a.id)}/skills/ledger`,
  },
  machine_skill_uninstall: {
    path: (a) => `/admin/machines/${seg(a.id)}/skills/uninstall`,
    method: "POST",
    body: (a) => ({ dir: a.dir, app: a.app }),
  },
  // —— 一次性密码推公钥（计划 2026-12-29-跨机 功能 2/3）：与桌面 IPC 同源 ——
  // 密码经请求体送进后端，只在该请求内存活（不落盘、不入日志）；桌面与网页版都放（拍板 3）。
  machine_keys_local: { path: "/admin/machines/pubkeys" },
  machine_key_push: {
    path: (a) => `/admin/machines/${seg(a.id)}/keys/push`,
    method: "POST",
    body: (a) => ({ path: a.path, password: a.password }),
  },
  machine_key_ledger: { path: (a) => `/admin/machines/${seg(a.id)}/keys` },
  machine_key_revoke: {
    path: (a) => `/admin/machines/${seg(a.id)}/keys/revoke`,
    method: "POST",
    body: (a) => ({ path: a.path }),
  },
  // —— 跨机扫描设置（跨机计划片⑦ / D4）：扫描间隔 + 漂移自动修复开关 ——
  // IPC 入参 {secs}/{on}；REST 体 {secs}/{on}，无 id。
  // **响应剥壳**：REST 回 {secs}/{on} 对象、桌面 IPC 回裸值——不剥壳 web 版会把
  // 整对象塞进输入框显示成 [object Object]（2026-12-29 实锤），adapt 对齐两侧语义。
  machines_scan_interval_get: {
    path: "/admin/machines/scan-interval",
    adapt: (d) => (d as { secs?: number } | null)?.secs ?? null,
  },
  machines_scan_interval_set: {
    path: "/admin/machines/scan-interval",
    method: "PUT",
    body: (a) => ({ secs: a.secs }),
    adapt: (d) => (d as { secs?: number } | null)?.secs ?? null,
  },
  machines_auto_repair_get: {
    path: "/admin/machines/auto-repair",
    adapt: (d) => (d as { on?: boolean } | null)?.on ?? null,
  },
  machines_auto_repair_set: {
    path: "/admin/machines/auto-repair",
    method: "PUT",
    body: (a) => ({ on: a.on }),
    adapt: (d) => (d as { on?: boolean } | null)?.on ?? null,
  },
  // —— 后端页接线收尾（片② 页面）：模型操作 / 参数中心 / 控制台 / 直连 / 分组 / 能力 / 刷新 ——
  // IPC 入参包一层 {input}，REST 体就是 DiscoverInput / ParamPut 本身（拆包在此）。
  probe_models: { path: "/admin/backends/probe-models", method: "POST", body: (a) => a.input },
  probe_consoles: { path: "/admin/backends/probe-consoles", method: "POST", body: (a) => ({ ids: a.ids ?? [] }) },
  // 前端按 Tauri 惯例送 camelCase，REST ConsoleBody 是 snake_case——在此改名。
  set_backend_console: {
    path: (a) => `/admin/backends/${seg(a.name)}/console`,
    method: "PUT",
    body: (a) => ({
      webui_url: a.webuiUrl,
      webui_user: a.webuiUser,
      webui_password: a.webuiPassword,
      start_script: a.startScript,
      stop_script: a.stopScript,
    }),
  },
  set_backend_direct: {
    path: (a) => `/admin/backends/${seg(a.name)}/direct`,
    method: "POST",
    body: (a) => ({ direct: a.direct }),
  },
  // handler 吃 `Json<ModelMetaBody>{model,ctx,output,reasoning?,vlm?}`，与 IPC 入参同名。
  model_meta_set: {
    path: "/admin/models/meta",
    method: "PUT",
    body: (a) => ({
      model: a.model,
      ctx: a.ctx,
      output: a.output,
      reasoning: (a.reasoning as number) ?? null,
      vlm: (a.vlm as number) ?? null,
    }),
  },
  // 命名差：Tauri 入参一律 camelCase（`cacheRead`/`cacheCreation`），REST 体是
  // `Json<ModelPriceBody>` 的 snake_case——在此改名，页面不动（与 §3.2 同族口径）。
  model_price_set: {
    path: "/admin/models/price",
    method: "PUT",
    body: (a) => ({
      model: a.model,
      input: (a.input as number) ?? null,
      output: (a.output as number) ?? null,
      cache_read: (a.cacheRead as number) ?? (a.cache_read as number) ?? null,
      cache_creation: (a.cacheCreation as number) ?? (a.cache_creation as number) ?? null,
    }),
  },
  rename_model: {
    path: (a) => `/admin/backends/${seg(a.name)}/model/rename`,
    method: "PUT",
    body: (a) => ({ from: a.from, to: a.to }),
  },
  // DELETE 带 JSON 体（handler 吃 Json<ModelRemoveBody>）。
  remove_model: {
    path: (a) => `/admin/backends/${seg(a.name)}/model`,
    method: "DELETE",
    body: (a) => ({ model: a.model }),
  },
  set_model_exposed: {
    path: (a) => `/admin/backends/${seg(a.name)}/model/exposed`,
    method: "PUT",
    body: (a) => ({ model: a.model, exposed: a.exposed }),
  },
  get_param_catalog: { path: "/admin/params/catalog" },
  // 2026-12-27 修（返回值形状不同形，页面按桌面形状消费）：桌面 IPC 直接回**下发战报本身**
  // （`PushReport | null`），REST 这两个 handler 回的是 `{ok:true, push:<战报|null>}`。
  // 不拆包的话页面拿到的是外层对象：`pushReportToast()` 第一行就读 `r.unsupported.length`
  // → undefined 上取 length 直接抛 TypeError，而异常发生在写入成功之后，于是用户看到
  // 「保存失败/删除失败」而其实库里已写、后端已下发（假失败比假成功更误导）。
  // 参数中心与模型铅笔两处都走 `applyPushReport`，故在桥里还原成桌面那个形状。
  upsert_param_override: {
    path: "/admin/params",
    method: "PUT",
    body: (a) => a.input,
    adapt: (d) => (d as { push?: unknown } | null)?.push ?? null,
  },
  delete_param_override: {
    path: (a) => `/admin/params/${seg(a.id)}`,
    method: "DELETE",
    noBody: true,
    adapt: (d) => (d as { push?: unknown } | null)?.push ?? null,
  },
  model_groups: { path: "/admin/model-groups" },
  get_backend_capabilities: { path: (a) => `/admin/backends/${seg(a.backend)}/capabilities` },
  refresh_backend: { path: (a) => `/admin/backends/${seg(a.name)}/refresh`, method: "POST", noBody: true },
};

/** set_paused 的路径随参数走（pause/resume 两条路由，同一个开关）。 */
function resolvePath(cmd: string, spec: Spec, a: Args): string {
  if (cmd === "set_paused") return a.paused === true ? "/admin/gateway/pause" : "/admin/gateway/resume";
  return typeof spec.path === "function" ? spec.path(a) : spec.path;
}

export async function webInvoke<T>(cmd: string, args?: Args): Promise<T> {
  const spec = SPECS[cmd];
  if (!spec) {
    // 如实报错，不假装能用（法条：不做假按钮、不假装正常）。
    throw new Error(ts("web.cmdUnavailable", { key: cmd }));
  }
  if (spec.unavailable) {
    // 如实报错，不发注定失败的请求（比 415/静默丢参都诚实）。
    throw new Error(ts("web.cmdUnavailable", { key: cmd }));
  }
  const a = (args ?? {}) as Args;
  const method = spec.method ?? "GET";
  let url = resolvePath(cmd, spec, a);
  const q = spec.query?.(a);
  if (q) {
    const usp = new URLSearchParams();
    for (const [k, v] of Object.entries(q)) {
      if (v != null && v !== "") usp.set(k, String(v));
    }
    const qs = usp.toString();
    if (qs) url += `?${qs}`;
  }
  const init: RequestInit = { method, credentials: "same-origin" };
  if (spec.body) {
    init.headers = { "content-type": "application/json" };
    init.body = JSON.stringify(spec.body(a));
  }
  const resp = await fetch(url, init);
  if (!resp.ok) {
    let msg = "";
    try {
      const j = (await resp.json()) as Record<string, unknown>;
      const err = j.error as Record<string, unknown> | undefined;
      if (err && typeof err.message === "string") msg = err.message;
    } catch {
      /* 非 JSON 错误体：用状态码兜底 */
    }
    if (resp.status === 401) throw new Error(msg || t("web.authExpired"));
    throw new Error(msg || `${resp.status} ${resp.statusText}`);
  }
  const data = spec.text ? await resp.text() : await resp.json();
  return (spec.adapt ? spec.adapt(data, a) : data) as T;
}
