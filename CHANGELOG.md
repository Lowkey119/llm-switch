# 更新日志

> 每个版本的改动在此登记，CI 出包时把对应小节写进 GitHub Release 正文，
> Gitee Release 正文同步带上同一份（见 `.github/workflows/release.yml` 与 `scripts/gitee-release-sync.sh`）。
> 口径：只写用户看得见的变化（修了什么 / 优化了什么 / 新增什么），不写内部流水账。

## v0.2.182

> **远端接管顺带装速率面板，面板上的数就是网关真值**：机器被接管后自动在它上面装好速率面板（向导可勾掉）。每端的面板取数走本机网关 `/admin/rates/line?app=<端>&machine=<机器id>`——与本机浮窗同源同口径（同一份 `gateway/rates.rs`）；transcript 估算在远端版关闭（估算不算数，取不到显 `—`）。远端缺 CLI 的端如实报、不硬装；远端已有用户自有面板文件的按归属记账拒动（配「纳管现有目录」动作）。
> *Remote takeover now also installs the rate panel on the remote machine (wizard checkbox, on by default). Each client's panel queries this gateway's `/admin/rates/line?app=<client>&machine=<machine_id>` — same source, same calibration as the local float window (the same `gateway/rates.rs`). Transcript estimation is off in the remote variant (estimates don't count; unavailable shows `—`). Clients whose CLI is missing remotely are reported honestly instead of force-installed, and remotes that already hold user-owned panel files are protected by the attribution ledger (with an "adopt existing directory" action).*

**新增 / Added**

- `services::machine_ext`：速率面板部署到远端机器——文件直写、StatusLine/登记项与本机版共用同一纯函数核、CLI 类端暂存远端临时目录后登录 shell 装；每机串行锁、SSH 全走 spawn_blocking。远端 `~/.llm-switch/rate-ep.json` = LAN 地址根（刻意不折回 127.0.0.1）+ 机器级凭证 + `machine` 字段。
- 归属记账 `machine_exts`（V23）：(机器, 端) → 我方部署文件的远端现哈希；无记账 + 远端有我方文件 = Foreign 拒动，配「纳管现有目录」动作（`machine_ext_adopt` IPC / REST `/admin/machines/:id/ext/adopt`）。
- 一键接管链尾④：接管成功后给接管成功的端顺带装面板（默认开、向导可关）；面板失败不改接管结论（逐端如实报）。
- CLI 前置探测：远端缺 CLI 的端直接报错且一个文件都不写（不会把端打成「写了一半 + 无记账」的 Foreign 陷阱态）。

**变更 / Changed**

- 三个速率面板脚本（python / pi 扩展 / TUI 扩展）认发现文件的 `machine` 字段：有则取数挂 `machine` 参数 + 关本地估算；本机版行为逐字不变（本机发现文件绝不带 machine）。
- 删机器连带清技能记账与速率面板记账（此前只清公钥记账，留孤儿）。

## v0.2.181

> **远端接管按机按端播种专属钥匙，归属链路闭环**：每个被接管的端自动获得一把名为 `接管·<机器id>·<端>` 的网关钥匙（全局令牌已设也照播——没有钥匙名就没有归属，远端速率面板只能空）；该机器端写配置时用得上自己那把，配合 v0.2.180 的网关归属兜底，远端流量有了完整的（机器, 端）归属。删机器时它的钥匙批量停用（吊销留痕、不自动删）；钥匙表容量 20 → 100（8 端 × 多台机器装得下）。速率面板自动安装本体在下一片。
> *Remote takeover now seeds a dedicated gateway key per machine and client: every taken-over endpoint gets a key named `接管·<machine_id>·<client>` (seeded even when a global token is set — without a key name there is no attribution, and the remote rate panel would stay empty). With the gateway attribution fallback from v0.2.180, remote traffic now carries full (machine, client) attribution. Deleting a machine bulk-disables its keys (revocation is recorded, nothing is auto-deleted); the key table capacity grew from 20 to 100. The rate-panel auto-install itself lands in the next slice.*

**新增 / Added**

- 远端接管/切模型/一键链在写凭证入口播种每机每端钥匙 `接管·<机器id>·<端>`（全局令牌已设也照播；开放回环实例不播——不改语义）；按名幂等认领，停用的不复活。
- `Endpoint::for_app` 机器端点认领每机每端钥匙写入远端配置；认领不到落回机器级凭证（不挡接管）。
- 删机器（桌面 IPC 与网关 REST 同源）批量停用它的每机每端钥匙：吊销留痕、不自动删；本机每端钥匙与用户自建钥匙不捎带。

**变更 / Changed**

- 钥匙表容量 20 → 100（UI 容量提示读常量自动跟上）：8 端 × 多台机器不再撞顶。

## v0.2.180

> **网关认得出「哪台远端机器、哪个端」在打电话了**：远端机器的流量不再一律记作「未知」——拿每机每端钥匙（`接管·<机器id>·<端>`）进门的调用，网关从钥匙名解析出归属，速率出口多出机器维度（`?machine=<id>`）。本机浮窗/速率线/浮条口径一字不变：远端流量不再串进本机同名端的线、也不点亮本机速率线。这是「远程接管自动装速率面板」（跨机速率面板计划片①）的归属地基，面板安装与每端钥匙播种在后续切片。
> *The gateway can now tell which remote machine and which client a call comes from: remote traffic is no longer lumped into "unknown" — calls arriving with a per-machine per-client key are attributed by key name, and the rates endpoint gains a machine dimension (`?machine=<id>`). Local float window / rate line / float bar are unchanged: remote traffic no longer mixes into a same-named local line and no longer pops local rate lines. This is the attribution foundation for the upcoming remote rate panel (cross-machine rates plan, slice 1); the panel installer and key seeding land in later slices.*

**新增 / Added**

- 网关归属加钥匙名兜底：具名钥匙进门且 socket 反查落空（远程设备必然落空）时，从钥匙名解析（机器, 端）挂进在飞记录；认不出照旧 unknown，不猜。
- 速率出口 `/admin/rates/line` 新增 `machine` 参数：不带 = 只本机（现有浮窗/速率线/网页出口可见集不变），带 = 那台远端机器的在飞——远端机器的速率面板取数用。
- 用量/日志的 client 列：拿每端钥匙进门的远端流量从「未知」变成真实端名（AU200 本就记钥匙名 + 来源 IP，审计口径不变）。

**变更 / Changed**

- 自动弹速率线（#46）与本机浮窗/浮条/监控卡一律只吃本机归属：远端流量不再点亮或串进本机同名端的线（本机视图与旧行为逐字一致）。

## v0.2.179

> **远端机器接管写路径从「Claude 单端」泛化到八端**：接管 / 切模型 / 回滚按客户端分发（claude/codex/pi/opencode/gemini/codebuddy/deveco/dsh），备份列表与还原本就跨端。现有 Claude 操作不变，老 URL 与 IPC 向后兼容（`app` 不传即 claude）。这是接下来「一键接管」（局域网扫描 → 勾选/修改 → 一键接管）的后端地基。
> *The remote machine takeover write path is generalized from Claude-only to all eight clients: apply / set-model / revert now dispatch per client, while backup listing and restore remain cross-client. Existing Claude behavior is unchanged and old URLs/IPC stay backward compatible (omitting `app` means claude). This is the backend foundation for the upcoming one-click takeover (LAN scan → check/edit → one-click takeover).*

**变更 / Changed**

- 远端接管六动作支持 `app` 端参数（IPC / REST / web 桥三出口同源）；非法端名 400 拒绝（解析在 SSH 之前，不跑远端就拒）；MC200 审计日志记真实端。

## v0.2.178

> **后端可以配备用地址了，主地址连不上自动切换**：每个后端新增可选的 `backup_base_url`——主地址在连接级完全连不上（如雷电直连断）时，转发与探活自动改走备用地址（如局域网接口），切换落 GW210 日志留痕。重试只发生在「请求根本没到后端」时——超时或上游 5xx 不往备用地址重放，避免双份算力、也不掩盖真故障。探活口径：任一地址可达即健康，经备用健康时不记错误（健康灯不会配着红色错误行吓人）。
> *Backends can now carry a backup address: when the primary address is unreachable at the connection level (e.g. a Thunderbolt direct link going down), forwarding and health probes automatically fall back to the backup address (e.g. a LAN interface), leaving a GW210 audit log. The retry only happens when the request never reached the backend — timeouts or upstream 5xx are not replayed against the backup, avoiding double compute and masked failures. A backend is healthy if either address answers; falling back leaves no error state, so a healthy light is never paired with a red error line.*

**新增 / Added**

- 后端新增可选备用地址 `backup_base_url`：主地址连接级完全连不上时，转发自动改走备用地址并落 GW210 留痕；探活同口径兕底，经备用健康时不记错误。当前管理方式：config.yaml 写 `backup_base_url`（重启生效，播种口径同 health_path——不写保留 DB 现值）或直接改 DB `backends.backup_base_url` 列；UI 表单字段为后续切片。

## v0.2.177

> **网关默认就在局域网里听了**：新装配置（或没写 `server.host` 的配置）的默认监听地址从 `127.0.0.1` 改为 `0.0.0.0`——局域网里其他机器不用改任何设置就能连上这个网关。安全约束没有放松：监听非回环地址仍必须设访问令牌（或至少一把启用中的网关钥匙），否则照旧拒绝启动；只想本机用就显式把 `server.host` 改回 `127.0.0.1`。
> *The gateway now listens on the LAN by default: fresh installs (or configs without `server.host`) default to `0.0.0.0` instead of `127.0.0.1`, so other machines on your network can reach it without any setup. The security constraint is unchanged: a non-loopback listen still requires an access token (or at least one enabled gateway key) or startup is refused; set `server.host` back to `127.0.0.1` explicitly for a local-only gateway.*

**变更 / Changed**

- 默认 `server.host` 从 `127.0.0.1` 改为 `0.0.0.0`（局域网可达）。非回环监听无凭证仍拒绝启动的硬约束不变（令牌或网关钥匙），只想本机用就显式改回 `127.0.0.1`。
- FAQ 新增「局域网监听后 macOS 本地网络权限」排障条目：app 未获「本地网络」权限时，对局域网后端的探活会报「主机不可达」而终端 curl 正常——给出诊断命令与修法。

## v0.2.176

> **日志页能按机器、按时间查账了**：过滤条新增「按机器」与「按时间」两维——机器下拉只列日志里真出现过的机器（显示名查得到就显名，查不到如实显 id），时间窗给「最近 1 小时 / 24 小时 / 7 天」三档。「最近 24 小时对这台做了什么」是审计台账的主问法，此前只能靠搜索框碰运气。桌面与网页版同口径。
> *The Logs page can now filter by machine and by time: the filter bar gains a "Machine" dropdown listing only machines that actually appear in the logs (named when a name is known, shown as a bare id when it isn't), plus a time window of "last hour / 24 hours / 7 days". "What happened on this machine in the last 24 hours" is the main audit question, and until now it meant guessing in the search box. Desktop and web behave identically.*

**新增 / Added**

- 日志过滤新增「按机器」维度：选项取自日志真值（`extra.machine_id` DISTINCT），**删机或改名后历史行仍筛得出**——从机器配置表推选项会让「那台机器删了之后就再也查不到它的免密操作」，而审计的价值恰恰在追溯历史。
- 日志过滤新增「按时间」维度：最近 1 小时 / 24 小时 / 7 天三档，与「按机器」可叠加。
- 已生效的机器与时间条件各自出一颗可单清的条件 chip，与其他过滤维度同形。

**修复 / Fixed**

- 修桌面版时间过滤不生效：`logs_query` / `logs_export` 两个 IPC 命令此前把 `from` / `to` 硬传 `None`，store 与网页 REST 都支持时间窗、唯独桌面调用方永远拿不到——现在两处都转调同一份过滤载荷，桌面与网页口径一致。
- 修网页版丢维度：网页桥没把 `machine_id` 与 `from` 透传给 REST，用户在网页版选了机器、回来的却是全部机器的行，且界面不报错。

## v0.2.175

> **免密推不进去时有了退路，失败原因也说得清了**：推公钥失败不再只丢一句「未成立」——现在按原因分类给明确指引（密码错 / 目标拒密钥 / 主机指纹未确认 / 22 端口没开 / 连接超时 / 目标没回话），认不出的如实附上 SSH 原文、不编原因。同时新增「手工拷钥」退路：一键复制本机公钥，附目标机上的落地步骤（追加进 `authorized_keys`、权限 700/600），手工拷完照样能在这里点「撤销」收回。面板展开时才拉取数据，机器多也不会每台都白跑一遍。
> *When a key push fails you now get a way out and a real reason: instead of a bare "not established", failures are classified with concrete guidance (wrong password / target refuses keys / host fingerprint unconfirmed / port 22 closed / connection timed out / target silent), and unrecognized errors show the raw SSH output rather than inventing a cause. A new "copy by hand" fallback lets you copy the local public key with the exact steps to land it on the target (append to `authorized_keys`, permissions 700/600) — and you can still revoke here afterwards. Data is fetched only when the panel opens, so many machines no longer mean redundant work per machine.*

**新增 / Added**

- 推送失败按原因分类给明确文案（密码错 / 目标拒密钥 / 认证失败 / 主机指纹未确认 / 22 端口未开 / 连接超时 / 目标没回话）；认不出的如实标「未分类」并附 SSH 原文，不编造原因。
- 「手工拷钥」退路：推送失败自动展开，也可主动打开——一键复制本机公钥内容 + 目标机落地步骤（追加进 `~/.ssh/authorized_keys`，目录与文件权限 700/600）；手工拷完仍可用「撤销」收回（记账按公钥内容匹配，与怎么推上去的无关）。
- 空台账如实显示「还没推过公钥」，不留空白让用户猜是不是坏了。

**优化 / Changed**

- 公钥面板的数据改为展开时才拉取（本机公钥清单与机器无关，此前每台机器各拉一遍、每把钥匙都要起一次 `ssh-keygen`）；台账保持常驻可见，免密是持久授权、后悔药不该藏在折叠里。
- 撤销失败的提示与推送侧同口径：认得出只回分类，认不出附原文。

**修复 / Fixed**

- 修「手工拷钥」按钮开合反向：推送失败自动展开指引后，按钮仍写着「手工拷钥」，再点一下反而是收起——现在按钮文案随状态在「手工拷钥 / 收起指引」间切换。
- 修未分类失败在界面上印出键名：后端认不出的 SSH 错误回 `unknown` 码，前端词典漏了该条目，界面会直接显示 `mc.keyFail.unknown`。已补词条，并加测试钉住「后端码全集 ↔ 词典条目」一一对应（动态拼键是门禁的静态盲区，只能靠测试封）。

## v0.2.174

> **免密接入一台机器：输一次密码就够**：机器卡每台机器下新增「推免密」——选本机公钥、输一次目标机密码，系统把公钥装进目标机的 `authorized_keys`，随后用「只许密钥登录」回连验证免密真成立才算成功。密码只在本次请求内存中使用：不进命令行参数、不写文件、不入日志，用完即弃。已推过的公钥列在下方，可一键撤销（二次确认）——免密是持久授权，自带收回手段。桌面与网页版都可用。
> *Passwordless access in one step: pick a local public key, type the target machine's password once, and llm-switch installs it into that machine's `authorized_keys`, then verifies passwordless login with a key-only reconnection before calling it a success. The password is used only in this request's memory — never in command-line arguments, never written to disk, never logged, discarded immediately. Pushed keys are listed below with one-click revoke (confirmed) — passwordless access is a durable grant, so it comes with a way back. Available on both desktop and web.*

**新增 / Added**

- 机器卡「推免密」：把本机公钥装进目标机并用「只许密钥」回连验证（验证不通过如实报失败原因分类：密码错 / 目标拒密钥 / 22 端口未开 / 指纹未确认等）；已推公钥列出台账，一键撤销（ConfirmDialog 二次确认 + 不可逆标注），撤销同时清记账。
- 公钥记账表（`machine_keys`）：记「哪台机器推过哪把公钥、指纹、何时」，撤销照账摘除远端行；删机器连带清记账，不留孤儿授权记录。
- 桌面与网页版双出口：本机公钥清单 / 推送 / 台账 / 撤销四条，IPC 与 REST 转调同一服务函数。

## v0.2.173

> **加远端机器不用再手敲 IP 了**：设置页机器卡新增「发现局域网机器」，一键探测本子网内开着 SSH 的主机，点候选行即把地址填进添加表单。探测是只读的（只连 22 端口、不发登录请求、不碰你的凭据），也不代表信任——添加仍要走首连指纹确认，纳管仍是显式动作。
> *No more typing IP addresses by hand: the machine card on the settings page gains "Discover LAN machines", which probes the local subnet for hosts with SSH open. Click a candidate to fill its address into the add form. The probe is read-only (it connects to port 22 and sends no login request, touching no credentials) and implies no trust — adding a machine still requires first-connection fingerprint confirmation, and adoption is still an explicit action.*

**新增 / Added**

- 设置页机器卡「发现局域网机器」：探测本机所在 /24 段内开着 SSH 的主机，候选行可一键预填添加表单；已登记的候选标「已登记」且不可点，避免重复添加。扫过必留痕——没找到时界面上明说「本子网没有开着 SSH 的主机」，不只弹一条会消失的提示。

## v0.2.172

> **远端接管补上最后按钮 + 修一处网页版显示错误**：v0.2.171 的远端接管只有出口没有入口，用户只能在 IPC/网页层调。本版机器卡 claude 行直接挂上接管/回滚/查看远端接管备份/还原备份四动作组，三态齐全、还原前二次确认。同时修复网页版机器卡「扫描间隔」输入框显示 `[object Object]` 而非秒数的问题（web 桥没剥 REST 响应壳），数字正常显示与提交。
> *Remote takeover finally gets its buttons: the claude row on the machine card now carries Take over / Roll back / View remote backups / Restore backup, all with proper success/failure states and a confirm dialog before restore. Also fixes the web settings page showing "[object Object]" instead of the scan-interval seconds — the web IPC bridge now unwraps the REST response like the desktop path does.*

**新增 / Added**

- 机器卡 claude 行「远端接管」动作组：接管、回滚、查看远端接管备份、还原备份（还原前 ConfirmDialog 二次确认），接通既有六条远端接管出口；其余端如实不出按钮（claude 单端先行口径不变）。

**修复 / Fixed**

- 网页版机器卡「扫描间隔」输入框渲染成 `[object Object]`：web 桥按既有约定剥开跨机扫描设置的 `{secs}`/`{on}` 对象响应，与桌面 IPC 语义对齐，输入框数字正常显示与提交。

## v0.2.171

> **跨机代理接管与同步（第一批）**：把「一台机器装了 llm-switch 网关，家里/公司的其他机器也能被它接管」做成完整闭环。新增机器管理：登记远端机器（SSH 目标 + 网关对外地址 + 令牌引用），扫描远端八家客户端（Claude Code / Codex / OpenCode / DevEco / Gemini / Pi / CodeBuddy / Dsh）的代理配置并建台账，发现「端点指向本网关但未纳管」的端可一键纳管。接管统一走单一同步投递点：本机切档、改后端、改端口/令牌后，所有受管远端机器自动拉回当前口径，按机器去重合并、开机零 SSH。技能（skill）可跨机部署：强制 Copy 传输 + 记账哈希鉴定归属（无记账的同名目录视为foreign 拒动，可显式纳管后管理），支持部署/纳管/卸载。远端配置被手改漂移时，扫描一轮内自动投递拉回（默认开，可在设置页关闭）。
> *Cross-machine agent takeover and sync (first batch): one machine running the llm-switch gateway can now take over agents on other machines. New machine management: register remote machines (SSH target + gateway LAN address + token ref), scan eight client families (Claude Code / Codex / OpenCode / DevEco / Gemini / Pi / CodeBuddy / Dsh) for their proxy configs and keep a ledger, and adopt endpoints that point at this gateway but aren't managed yet. Sync goes through a single dispatch point: after a local slot switch, backend change, or port/token change, every managed remote machine is pulled back to the current setup — deduplicated per machine, zero SSH at boot. Skills can be deployed across machines: forced copy transfer with hash-ledger ownership detection (an untracked same-name directory is treated as foreign and refused; you can adopt it explicitly), with deploy/adopt/uninstall. If a remote config drifts because someone hand-edited it, the next scan round queues a pull-back automatically (on by default, toggleable in settings).*

**新增 / Added**

- 跨机机器管理：设置页机器卡登记远端机器（SSH 主机/用户、网关对外 LAN 地址、令牌引用），连通测试含首连指纹确认（不静默信任），启停/编辑/删除齐备。
- 远端代理扫描器：逐台扫描八家客户端的配置与命令存在性，建台账（配置在否/命令在否/端点/接管态/哈希），新增/消失/漂移各记事件；支持「立即扫描」与显式「纳管」。
- 远端接管写路径（Claude Code 单端先行）：接管/回滚/改模型/备份还原走 SSH 字节通道，每机串行锁，Foreign 守卫拒写非我方部署的配置。
- 单一远端同步投递点：切档对齐、后端增删改、改端口三条链只投意图，按机器去重后异步逐台拉回；启动链不投（开机零 SSH）。
- 技能跨机部署：强制 Copy（逐文件传输），记账哈希鉴定归属——无记账的同名目录拒动（foreign），可显式纳管后管理；部署/纳管/卸载三动作；技能矩阵新增「按机器看」维度。
- 漂移自动修复：扫描发现受管端配置漂移，一轮内自动投递远端同步拉回（默认开）；用户手改的非接管端不碰。
- 跨机扫描设置：扫描间隔（默认 300s，0=关，上限 24h）与漂移自动修复开关，设置页机器卡即时读写、无需重启。

## v0.2.170

> **互斥从「引擎名硬名单」变成后端行上的开关**：以前只有 halogen/gufo 被认作互斥引擎（同时只暴露一个模型、模型行带切档开关），判据写死在引擎名里。现在每个后端行多了一个「互斥」开关：像 mlx-serve 这样当前只加载一个模型的引擎，用户打开它就获得与 halogen 同款的切档机制；将来内存够、要并挂第二个模型（比如一个小的语音模型）时关掉即回并列形态。halogen/gufo 因同机同端口、显存只够一家，互斥锁死恒开，不可改。
> *Exclusivity is now a per-backend switch instead of a hardcoded engine list. Previously only halogen/gufo were treated as exclusive (one model exposed at a time, with a slot switch on each model row); the rule was baked into the engine name. Every backend now has an "Exclusive" toggle: an engine like mlx-serve that currently loads a single model gains the same slot-switch mechanism once you turn it on, and when you later have room to load a second model (say a small speech model) you turn it off to go back to side-by-side exposure. halogen/gufo stay locked-on — same machine, same port, VRAM for only one.*

**新增 / Added**

- 后端行「互斥」开关（三态：按引擎默认 / 强制互斥 / 强制非互斥）；halogen/gufo 锁死恒开。
- 互斥后端（含新开的 mlx-serve）的模型行出现切档开关；非 halctl 机位的引擎（如 mlx-serve）切档编排尚未接入，开关如实禁用并说明原因，不摆点了必报错的假按钮。

## v0.2.169

> **互斥引擎（halogen 等）切档后，各代理里的旧档模型引用真正跟着走**：切档对账以前只认「公开名」这一种写法，槽位 / 清单里记的是别名另一侧（上游名）时永远认不出，切档后留着必然 404 的死模型；codebuddy 的模型清单里我们写过的旧档条目更是只刷连接键、从不摘除，变成选中即 404/503 的死菜单项。现在两种形态都能改派到现档名，网关已不再暴露的我们的条目自动摘除、切回该档时自动补回。
> *After switching an exclusive engine (halogen etc.) to another slot, every reference to the old slot now follows: the remap previously matched only the public model name, so slots and lists storing the alias/upstream form were never claimed and kept serving a guaranteed 404; codebuddy entries we wrote were refreshed but never dropped, leaving dead menu items. Both name forms now remap to the current slot, and our entries the gateway no longer exposes are dropped (re-added automatically when the slot returns).*

**修复 / Fixed**

- 切档对账认领口径补上别名 / 上游名形态：以这种写法记录旧档的槽位与可选清单，切档后一并改派到现档名。
- codebuddy：网关已不再暴露的旧档条目（我们写过的）从 `models` 与 `availableModels` 一起摘除，不再留死菜单项。

## v0.2.168

> **改网关端口 / 令牌后，所有已接管的客户端配置自动跟着重写**：以前认领口径要求「库里记的端点 == 当前端点」，改过端口或令牌后记着旧端点的端永远认不出来，启动自愈对它们是空转——配置一直指着已失效的旧地址（本次事故：deveco / gemini / dsh 三端停在 8899，代理集体连不上）。现在「接管成功过、未回滚、不在直连态」的端一律按当前端点重写，直连态的端不受影响；codebuddy 侧同时补上盲区：我们写过的模型条目（vendor=llm-switch）换端口 / 令牌后连接键一并刷新，不再只刷「当前分配的那批」。
> *Changing the gateway port or token now rewrites every taken-over client config. The old claim rule required the stored endpoint to equal the current one, so clients recorded on an old endpoint were never claimed and startup self-heal skipped them silently (this incident: deveco/gemini/dsh stuck on 8899). Every client that was taken over, not reverted and not in direct mode is now rewritten to the current endpoint, while direct-mode clients stay untouched; on the codebuddy side, every entry we wrote (vendor=llm-switch) has its connection keys refreshed, not just the currently assigned models.*

**修复 / Fixed**

- 认领口径放宽：改端口 / 改令牌后，记着旧端点的受管端在启动、改端口、元数据同步时一律被拉回当前端点（直连态除外）。
- codebuddy：我们写过的模型条目换端口 / 令牌后 url / apiKey 同步刷新，选中旧条目不再连到已失效的地址。

## v0.2.167

> **接管统一写全局令牌**：设了全局令牌后，接管写进各家客户端的进门凭证一律是它——一把令牌管所有端，不再每端发一把专属钥匙（旧用户表里已播的钥匙照忽略、不自动清理）。没设全局令牌时行为不变：有启用中的网关钥匙就每端一把兜底，什么都没设照旧占位。
> *Takeover now writes the global access token into every client's config when one is set — one token for all clients instead of a per-client gateway key (previously seeded keys are ignored, not auto-cleaned). Without a global token nothing changes: per-client keys still back the fallback, placeholder still applies when no credential exists at all.*

**优化 / Improved**

- 接管凭证口径：全局令牌 > 每端专属钥匙 > 占位串；设了全局令牌的实例不再往钥匙表播种。

## v0.2.166

> **全局令牌支持环境变量**：不想把令牌写进 config.yaml 的话，设 `LLM_SWITCH_ACCESS_TOKEN` 即可——优先级环境变量 > yaml > 未设，值只在内存里、永远不会被写回配置文件。注意 macOS 从 Dock 启动不继承终端环境变量，这条只对终端启动有效（FAQ 有详述）。
> *The global access token can now come from the environment variable `LLM_SWITCH_ACCESS_TOKEN` (env > yaml > unset); the value lives only in memory and is never written back to config.yaml. Note: macOS Dock launches don't inherit shell env vars — terminal launches only (details in the FAQ).*

**新增 / Added**

- `LLM_SWITCH_ACCESS_TOKEN` 环境变量：网关鉴权、接管写入、控制台入口、速率发现文件全部认它。

## v0.2.165

> **思考档位下拉上线**：pi / codex / claude 三个有档位槽的客户端，详情页出现「思考档位」下拉（与 Codex wire_api 并排），选一次全局生效、下次接管写入各端；未选则各端回到不写档位。codex 没有 `max` 档，下拉里不摆这个选项（若全局值已是 max 会如实显示，不会假装未选）。
> *A thinking-level dropdown for the three clients that have a slot (pi / codex / claude), next to the Codex wire_api selector. One global choice, applied on next takeover; unset means no level is written. codex has no `max` tier, so the option is hidden there (and honestly shown if the stored value already is max).*

**新增 / Added**

- 代理详情页「思考档位」下拉：off / minimal / low / medium / high / xhigh / max，含「未选」；切换即存全局设置并提示下次接管生效。

## v0.2.164

> **接管参数策略落到每一家**：上一版定下的统一策略现在写进各家配置——输出上限已知取 min(64000, 真值)、未知写 32768（不再让客户端拿默认小值）；选了思考档位后 pi 写档位映射、codex 写官方 `model_reasoning_effort`、claude 补 `CLAUDE_CODE_EFFORT_LEVEL`；codex 目录按真值覆写输入模态、claude 自动补上下文/输出上限环境变量（**键在 = 用户手填，一个字不动**）。opencode/DevEco 思考档位无槽（v1 格式实测存不住）不写，gemini 无 ctx/视觉槽维持原样。
> *The unified parameter policy now lands in every client's config: output cap = min(64000, truth) or 32768 when unknown; a selected thinking level writes pi's level map, codex's official `model_reasoning_effort` and claude's `CLAUDE_CODE_EFFORT_LEVEL`; codex catalog input modalities follow the probed truth; claude gets context/output env keys auto-filled — existing hand-written keys are never touched. opencode/DevEco have no reasoning slot in v1 format (verified) and gemini has no context/vision slot, so both stay as-is.*

**优化 / Improved**

- **pi**：`maxTokens` 恒写策略值；档位已选且模型非明确非思考 → `thinkingLevelMap` 全档钉到所选。
- **codex**：catalog `input_modalities` 按视觉真值覆写（模板有该键才动）；`model_reasoning_effort` 用户没写才自动写（`max` 不在 codex 词表，选了不写）。
- **claude**：`CLAUDE_CODE_MAX_CONTEXT_TOKENS` / `MAX_OUTPUT_TOKENS` / `EFFORT_LEVEL` 三键缺才补。
- **opencode / DevEco**：`limit.output` 走策略（ctx 已知即写齐全 limit）；**codebuddy**：`maxOutputTokens` 恒写；**dsh**：`maxTokens` 走策略并补 `reasoning` / `input`。

## v0.2.163

> **接管设置新增「思考档位」**：词表 off / minimal / low / medium / high / xhigh / max，存进设置、接管端点同源读取，IPC / REST / 网页桥三个入口都能读写（脏值拒收）。输出上限统一策略一并定死：已知取 min(64000, 真值)，未知写 32768，不再让客户端拿各家默认小值。各端配置写者与详情页档位下拉随后片落地。
> *Takeover settings gain a thinking-level key (off / minimal / low / medium / high / xhigh / max), readable and writable through every entry point, plus the unified output-cap policy: known → min(64000, truth), unknown → 32768 instead of each client's small default. Per-client writers and the detail-page dropdown land in the next slices.*

**新增 / Added**

- **思考档位设置键**：未选 = 各端不写档位；空串清除；词表外的值 422 / 报错拒收。
- **输出上限策略** `output_target`：已知 → min(64000, 真值)，未知 → 32768。

## v0.2.162

> **接管写进代理配置的地址终于和网关听的口一致了**：胶囊改过统一转发端口后，接管仍按 config 文件里的旧端口写盘，各家代理集体往没人监听的口打——连接拒绝，或拿着停在旧全局令牌时代的钥匙进门被 401。现在接管与启动对表一律按网关**实际监听端口**写盘，启动时还会把记在旧端口上的接管态自动认领重写，地址与每端专属钥匙一次到位。
> *After the unified listen port is changed from the capsule, takeover still wrote the stale port from the config file, so every agent hit a port nobody was listening on — connection refused, or a 401 from a key stuck in the old global-token era. Takeover and the startup resync now write the gateway's **actual listen port**, and configs recorded on the old port are claimed and rewritten at startup: address and per-agent key land correct in one pass.*

**修复 / Fixed**

- **接管写盘端口错位**：端点构造改用 `effective_listen_port`（settings 覆盖优先，与网关实际绑定同源），改端口联动与离开直连的认领键一并对齐。
- **启动自愈旧端口接管态**：启动对表增加按旧端口根认领的重写路径，历史接管配置（错误地址 + 过期钥匙）重启一次全部修正。

## v0.2.161

> **遥控器搬家了**：本应用的「小米蓝牙遥控器」整套能力——遥控器页、按键映射、宏动作、语音输入、快速面板与提示词速取浮窗——整体迁出到姊妹产品 **remote-wand**，llm-switch 回归纯网关与代理管理。随之本应用不再申请麦克风、蓝牙与语音识别权限，辅助功能/输入监控等系统级项目也随模块退役；安装包与启动装配同步瘦身。
> *The whole remote-control suite (remote page, key mapping, macros, voice, quick panel, prompt palette) has moved out to the companion product **remote-wand**. llm-switch is back to being a focused gateway & agent manager: no more microphone / Bluetooth / speech-recognition requests, and the bundle plus startup wiring slim down with it.*

**移除 / Removed**

- **遥控器页与全部子功能**：设备扫描连接、三槽键位映射、宏库、虚拟键盘、语音坞、预存方案、键时序、App 绑定与聚焦策略、权限体检——迁至 remote-wand 继续使用。
- **提示词速取浮动面板与其全局唤起快捷键**：该体验由 remote-wand 的快速面板独家承接。
- **系统权限**：麦克风、蓝牙、语音识别的用途描述与授权链。

**优化 / Improved**

- 启动不再做 HID 巡检、电量轮询与应用清单预热；前后端合计净删约 2.7 万行，包体与常驻占用随之下降。

> **同一版里，网页版从「进得了门」变成「管得了全套」**：观测、后端、代理、技能、引擎档位、设置
> 六大块管理界面在浏览器里全部接通，数据与桌面调用同一段底层、同一份口径；另带来 Prometheus
> 标准指标出口与模型名后缀定向路由。
> *In the same release, the web UI graduates from "can sign in" to "can manage everything": observation,
> backends, agents, skills, engine profiles and settings are fully wired in the browser, reading the same
> data through the same code the desktop calls. A Prometheus exposition endpoint and model-name suffix
> routing land alongside.*

**新增 / Added**

- **网页版全套界面接线**：观测（实时 / 速率线 / 用量 / 日志 / 指标，在飞流改轮询同源数据）、后端管理
  （增删改、探测模型、改名收录、启停、各家自带面板内嵌）、客户端接管（状态总览、切模型、配置文件
  读写与应用、备份还原、预设一键还原）、技能管理（安装 / 导入 / 检查更新 / 升级 / 卸载 / 按应用停用）、
  引擎档位（互斥切换与参数面板）、设置（App 偏好与网关钥匙管理卡）——浮窗、速率线、任务托盘等桌面
  专属入口在网页版一律隐藏或明示「只在桌面端」，不放假按钮。
- **网关钥匙网页管理**：浏览器里发钥匙 / 改名 / 停用 / 删除，明文只在创建那一刻出现一次；配合
  v0.2.157 起的进门留痕（含来源 IP），「哪台设备进过门」一页可查。
- **Prometheus 指标出口** `GET /metrics`：标准文本 exposition 格式、指标名统一 `llm_switch_` 前缀，
  现成 Grafana / Prometheus 零配置可抓；与网页管理接口同走令牌鉴权门，无新增豁免面。
- **模型名后缀定向路由**：模型名加 `‽<后端>` 后缀即把请求定向到指定上游（只走聊天入口）；上游不可用
  时显式 503，不静默改走别的模型。

**变更 / Changed**

- 桌面 IPC 与网页 HTTP 出口收敛到同一批服务层函数（后端 / 设置 / 引擎 / 技能 / 接管域），「同源同口径」
  由结构成立而非口头承诺；网页传输层桥（命令→REST 映射）单点收口，未接入与 401 一律如实报错。

## v0.2.160

> **网页版的观测数字终于和桌面上是同一份了**：引擎原生速率与「按后端 × 模型」速率卡
> 两条只存在于桌面内部的读数，现在有了正经的管理接口，而且与桌面调用的是**同一段代码**——
> 同源不再是口头承诺，是结构事实。顺带订正了命令映射表里一处指错门的记录。
> *The web UI now reads the same numbers as the desktop: engine-native rates and the
> per-backend model rate card finally have proper admin endpoints, backed by the very same
> code the desktop calls — same-source by construction, not by promise. Also corrected a
> mis-pointed entry in the command mapping table.*

**新增 / Added**

- **引擎原生速率接口** `GET /admin/rates/engine`：halogen 计数器差分与 mlx 引擎 `/metrics`
  差分的真值快照，与桌面监控页吃同一份出口；只探此刻真有流量的后端，不给闲着的引擎发请求。
- **按后端 × 模型速率卡接口** `GET /admin/rates/backend-models`：补上了此前只有桌面才有的
  「每后端一卡、卡内模型行」视图（带后端维度，并把在飞请求的实时解码合进吞吐——曲线与
  下方明细对得上，不再是两套数）。
- **在飞明细无需新接口**：核实后确认网页侧直接轮询既有 `GET /admin/rates` 的 `inflight`
  字段即可，那正是桌面实时推送的同一份数据，故不新增重复端点。

**修复 / Fixed**

- **命令映射表指错门**：`get_rates`（在飞流）此前被登记为对应 `/admin/rates/line`，
  实际对应 `GET /admin/rates` 的 `inflight` 字段；已订正并写明依据，避免后续接线照错表施工。

**变更 / Changed**

- 桌面与网页的速率取数组合逻辑收敛到共用件（`gateway::rates`），桌面命令改为转调——
  删掉一份重复实现，两侧口径不会再各自漂移。

## v0.2.159

> **浏览器里终于进得了门**：网页版的三条进门通道（地址栏带凭证 / 同源来源页 / 会话小票）全部打通，
> 进门一次之后不必反复输；同时修掉一个要命的反转——对外监听的网关在最后一把钥匙被停用后，
> 会从「拒入」变成「对全网开放」。
> *The web UI can now be entered from a browser: all three credential channels work and you only type
> your key once. Also fixed a dangerous inversion — a gateway listening beyond loopback used to flip
> from "deny" to "open to the whole network" once its last key was disabled.*

**新增 / Added**

- **网页版进门通道**：地址栏 `?access_token=`、同源来源页、会话小票三条通道从只服务后端控制台
  扩到网页版本身；进门后发一张 `HttpOnly` + `SameSite=Lax` 的会话票（关掉浏览器即失效，
  密钥不在磁盘上过夜），此后翻页与调管理接口自动带票。
- **未认证一律摸不到东西**：网页版**不开**任何静态文件豁免——没凭证时连页面脚本与图标都拿不到，
  不泄露版本与能力面。（后端控制台那条豁免是跨站内嵌的被迫之举，网页版没有那个困境。）

**修复 / Fixed**

- **停用最后一把凭证不再等于开门大吉**：对外监听的网关一旦一把凭证都不剩，旧逻辑直接放行所有请求
  （守门最该守住的那一刻把门卸了）。现在非回环监听一律拒绝并留痕；回环上的「没设凭证 = 开放代理」
  保持原样不变。

## v0.2.158

> **浏览器第一次打得开这个服务**：前端产物直接内嵌进二进制由网关吐出，单文件搬到哪儿都能开；
> 前端还没构建时如实告诉你「网页未构建」，不是白屏也不是假装正常。
> *The browser can finally open this service: the frontend is embedded into the binary and served by the
> gateway, so a single file works anywhere. When the frontend isn't built, it says so honestly instead of
> showing a blank page.*

**新增 / Added**

- **网关直接吐网页**：构建产物内嵌进二进制，浏览器打开即是完整界面；带内容哈希的资源可长期缓存，
  外壳永不缓存（升级后不会一直吃旧页面）。
- **没构建就说没构建**：只装后端的机器上打开会看到一页中英双语的「网页未构建」说明与修法，
  接口照常可用——不回空页面让人对着白屏猜。
- **桌面浮窗不进网页版**：浮窗是桌面形态，浏览器里摸不到它的入口。

## v0.2.157

> **进门留痕多记一个来源地址**：日志页从此能回答「哪台设备进过门」，而不只是「哪把钥匙进过门」。
> *Entry logs now record the source address, so the log page can answer "which device entered", not just
> "which key entered".*

**新增 / Added**

- **准入留痕带来源 IP**：靠钥匙进门的记录多一个地址字段（只记地址不记端口，端口每条连接都变）；
  拿不到就如实显示 `—`，不从可伪造的转发头里猜。钥匙明文照旧一个字节都不落。

## v0.2.156

> **网页版能自己发钥匙了**：网关补上钥匙管理的接口面，列表 / 新建 / 改名 / 启停 / 删除五个动作齐活；
> 明文只在创建那一刻出现一次，事后再也取不回来。
> *The gateway now exposes gateway-key management over HTTP: list, create, rename, enable/disable and
> delete. The plaintext appears exactly once, at creation, and can never be fetched again.*

**新增 / Added**

- **钥匙管理接口**：网页版不再卡在「要管钥匙先得有接口」的死结上；字段形状与桌面端逐字一致，
  两端读到的是同一个形状。
- **明文只出现一次**：创建响应里给一次完整钥匙，此后只有脱敏视图（头 4 尾 4）；
  **没有**任何「重新取出明文」的接口——要完整钥匙请回桌面端走剪贴板。

## v0.2.155

> **预填速率不再报虚数**：此前把「从缓存恢复的 token」当成了真正算出来的 token，缓存命中越高数字越虚
> （现网实测 97.73% 的输入 token 是缓存恢复）。现在分子只计真正前向的部分，拿不到真值就不喂基准。
> *Prefill rate no longer inflates: cached tokens were counted as genuinely computed ones (97.73% of
> input tokens on the live host were cache reads). The numerator now counts only genuinely forwarded
> tokens, and no baseline is fed when the true value is unavailable.*

**修复 / Fixed**

- **预填速率口径摆正**：分子只计真正前向的 token（引擎自报优先，其次用量里的前向部分），
  分母与分子同源；四条链路一起改，不留半套。
- **离群基准不再被污染**：旧口径把上界估算喂进 P99 基准，导致「超基准三倍」的标记永不响；
  现在拿不到真值就不喂基准。观测页在飞表列头标明这是「上界估算」。

## v0.2.154

> **halogen 档位说明对齐机器上的实况**：102 那边两次调过预设，界面上的参数说明还停在旧事实，
> 照着判断会得出错的结论。三处事实已对齐。
> *The halogen profile help text now matches what's actually configured on the engine host; it had gone
> stale after two preset changes, which would lead to wrong conclusions.*

**变更 / Changed**

- **输出预算说明**：四档现统一 64000（硬上限 65536 内），并写明这笔预算**同时覆盖思考与正文**——
  设小了会只出思考不出答案（这是实际踩过的坑）。
- **并发槽说明**：不再笼统写「默认 4」，改为分档默认值加实测吞吐对照：加槽是换并发路数、
  不是提总吞吐；16 路以内一步算完，再多一步要算两遍。
- **静态 YaRN 说明**：四档一律留空并说明原因（原生已 1M，再填属多余且会重标定所有位置），
  历史遗留值已清除。
- 顺带消掉全仓最后一条 lint 警告。

## v0.2.153

> **切到没加载的档位不再被悄悄改派**：互斥引擎一次只加载一个档，代理里本就不该出现别的档名；
> 现在一律干净报错，收到报错就去手动切档。
> *Switching to a profile that isn't loaded no longer gets silently rerouted: a mutually exclusive engine
> loads one profile at a time, so unknown names now fail cleanly — that error is your cue to switch.*

**修复 / Fixed**

- **代理显示的档与引擎实际跑的档不再对不上**：此前网关会把非当前档的流量兜底给当前档，
  于是监控、速率线、代理界面都记着请求名（图里显示 2 号），引擎实际在跑 1 号。
  现在关闭位与游离档名统一干净报错，**报错即「该手动切档」的信号**。
- 清掉三处已无引用的死组件与对应文案。

## v0.2.152

> **mlx 后端的速率改用引擎原生计数**：不再靠墙钟估，速率线、监控页、浮窗三处同一口径。
> *Rates for mlx backends now come from the engine's own counters instead of wall-clock estimates, with
> the same numbers across the rate line, monitor page and float panel.*

**新增 / Added**

- **mlx 引擎原生速率**：新增 mlx 引擎键与计数差分通道，prefill / 生成取「累计 + 在飞」两段和保单调；
  只探真正在飞的后端，不广撒网。mlx 属本地引擎（不计费），其控制台与能力面保守按自定义后端处理。

## v0.2.151

> **修「找不到配置的模型」**：dsh 的配置文件按条目合并，同 id 时后写的会把先写的整份顶掉，
> 用户自己的 provider 归属就这么没了。
> *Fixes "model not found" for dsh: its config merges per entry, and a same-id entry replaced the whole
> previous one, wiping the user's own provider assignment.*

**修复 / Fixed**

- **接管不再顶掉用户的条目**：先把用户最后一个同 id 条目的配置折进来当底，再盖上本工具需要的那几个键；
  默认模型条目显式带上 provider 归属。
- **看不懂就不动**：用户文件里有解析不了的写法时直接拒绝接管，不做「裸追加」这种会暗伤配置的妥协。

## v0.2.150

> **代理管理支持 dsh（DeepSeek Harness）**：接管时在你配置末尾追加一块带标记的内容，
> 重接管整块替换，你自己的条目与注释一个字都不动。
> *Agent management now supports dsh (DeepSeek Harness): takeover appends a marked block at the end of
> your config and replaces that block wholesale on re-takeover, leaving your own entries and comments
> untouched.*

**新增 / Added**

- **dsh 接管**：单模型位语义与 gemini 一致；技能目录走 `~/.dsh/skills`；提供 npm 安装引导。
- **密钥不落在明面**：凭证以引用形式进凭证文件，不把密钥写进模型配置。

## v0.2.149

> **halogen 的残留行终于删得掉了**：保护闸此前一刀切，把旧的按档拆行和恰好同名的自定义后端也护住，
> 你想清理时怎么删都删不掉。
> *Leftover halogen rows can finally be deleted: the protection rule was too broad and also guarded old
> per-profile rows and custom backends that merely shared the name.*

**修复 / Fixed**

- **保护闸收窄**：命名锚点还在时只护它自己；锚点被改名后才把整组 halogen 行当锚点护住；
  明确标了别的引擎的普通后端一律放行。同名（恰好叫 Halogen）的自定义后端不再被误护。
- 顺带清掉本机 4 行历史残留。

## v0.2.148

> **切档改在模型行上点**：halogen 的常驻模型清单与后端页的互斥开关合并成一处，
> 切档目标由你点开的开关明确给出，不再靠猜映射；指向旧档的接管槽位会自动改派到现档。
> *Profile switching now lives on the model rows: halogen's standing model list and the backend page's
> exclusive switch are merged, the target comes from the switch you flip instead of a guessed mapping,
> and takeover slots pointing at an old profile are remapped to the current one.*

**新增 / Added**

- **模型行开关即切档**：切换前给出确认弹窗与「引擎会重启」的告警；控制台里那个切换下拉退役。
- **常驻模型清单**：互斥引擎扫机位时注册档位条目且只增不删，旧档名不再被摘成游离条目；
  尾部按引擎实况对账暴露位，指向旧档的接管槽位自动改派到现档后重新下发。

## v0.2.147

> **远程设备的调用不再无声无息**：别的设备经网关打进来时，本机现在会聚出一条**「未知」速率线**
> （跟随既有的自动弹出开关，空闲自动收起），线里写明调用的是哪款模型、跑多快、占多少上下文；
> 多行浮动面板里这类行也明标「未知」身份，不再悄悄少一截。
> *Calls from remote devices no longer vanish silently: llm-switch now aggregates them into an
> "Unknown" rate line (following the existing auto-popup preference) showing which model is being
> called, at what rate and with how much context; the multi-line float panel labels those rows
> "Unknown" instead of quietly dropping the identity segment.*

**新增 / Added**

- **「未知」速率线**：认不出发起方的调用（远程设备是典型——socket 归属反查只认得本机进程）
  统一聚成一条「未知」线；总开关、自动弹出开关、「主浮窗开着不弹」、60 秒空闲收起，
  与已知代理的速率线完全同一套规则。
- **模型数据全都在**：未知线的行与本地线同口径展示所调模型（暴露名）、prefill / decode 速率、
  已用上下文；没有的数据一律 `—`，不造假数字。

**修复 / Fixed**

- **远程调用不再让速率观测整体失明**：此前认不出的流量不弹任何窗口、不计入空闲巡检，
  多行面板上还只是静默省掉「调用代理」一段；现在统一归集为「未知」，看得见、分得清。

## v0.2.146

> **打不开的控制台不再占标签位**：控制台页的后端标签只列真正能打开的入口，打不开的（连接被拒、
> 地址无效、根页面 404）一律收起并在空态里如实列出「谁被藏了、为什么、去哪修」；
> 顶栏「刷新」现在是重新探测一遍。
> *Console tabs you can't open no longer sit in the tab strip: unreachable entries are hidden, listed honestly
> with the reason and where to fix them, and the refresh button re-probes.*

**新增 / Added**

- **控制台入口自动探测**：进控制台页时对每个后端探一次它的控制台地址（结果缓存 60 秒，不轮询）；
  探测在 Rust 侧完成，与「打不开」提示页共用同一套判据，判定结果不会两处漂移。
- **被藏入口如实交代**：控制台页顶部一行明列出哪些后端因打不开被收起、各自死因（地址无效 /
  连不上 / 页面不存在）与探测时间；一个都不剩时给出空态，告诉你去后端页填对「控制台地址」。

**修复 / Fixed**

- **打不开的控制台 tab 不再让你点进一整页报错**：此前所有后端都列在标签行，点一个不提供 WebUI
  的后端（例如只给 API 地址的）就变成整页报错 + 三条排查提示。现在只列能打开的入口。
  **行为变化请注意**：标签行原本不按启用状态过滤，所以**已停用的后端 tab 也会因「打不开」一并消失**
  ——需要调试停用后端时，请从后端页或「入口配置」进。
- **改了地址立刻生效**：在后端页修改控制台地址（或新增 / 改 / 删后端、起停、模型行改动）会一并
  让控制台探测缓存失效，切回控制台页立即按新地址重判——不再出现「地址修好了但标签还是藏着」。
- **当前选中的后端打不开时也留个交代**：它不会从标签行悄悄消失（那会让右侧的报错页无从解释），
  而是置灰并挂上「打不开」文字标记，状态不只靠颜色表达。
- **深链不再把你丢进报错页**：从别处点「去控制台」若目标后端打不开，会留在原处并提示死因与去处。

## v0.2.145

> **halogen 控制台多出一个可切的档位**：你手工放进引擎的去审查版 Qwen4-35B-A3B（abliterated）正式进入
> 模型切换下拉——选中即整套加载它的参数；它专用的 n-gram 表与草稿头覆盖也从此受管，切走不再串进别的档。
> *The halogen console switcher gains a fourth tier: the abliterated Qwen4-35B-A3B now loads into the engine
> through the dropdown with its own full parameter slot — and its dedicated ngram-table / draft-head settings
> no longer leak into other tiers when you switch away.*

**新增 / Added**

- **去审查版档位收进模型开关**：控制台「模型」下拉新增「Qwen4-35B-A3B-去审查」档，切换流程不变
  （先快照当前档参数、再整体套用目标档并重启引擎，互不串参）；引擎正在跑该模型时，下拉会如实显示
  对应档位，不再回落误显 Flash-Next。

**修复 / Fixed**

- **切档不再串参（去审查版专属键）**：`HALOGEN_NGRAM_TABLE` 与 `HALOGEN_CK_OVERLAY` 此前不在参数
  白名单内，去审查版的手工配置会在切档后静默残留、污染其他模型档位（草稿头被错误禁用、n-gram 表
  错误指向子目录）；两键已纳入预设管理，每一档的全量表对它们显式设定或清除，参数面板中也可见可改。

## v0.2.144

> **网关钥匙可用、语音不再吊死整窗**：设置页新增网关客户端自定义钥匙（两级凭证进门、按钥匙审计），
> 修复语音快照把主线程吊死导致整窗点不动的问题。
> *Gateway client keys are here (two-level auth, per-key audit) and the voice snapshot no longer wedges
> the whole window by freezing the main thread.*

**新增 / Added**

- **网关客户端自定义钥匙**：设置页可批量创建（自定义或后端生成 `lsk-` 钥匙）、行内改名、暂停/恢复、
  吊销、一键复制完整钥匙；网关认证支持「全局令牌或任一启用钥匙」两级凭证，已吊销的钥匙立即被拒；
  日志页可按钥匙名过滤审计记录；已接管代理的配置在钥匙变更后自动重写。

**修复 / Fixed**

- **语音快照吊死整窗**：音频设备枚举挪出主线程——此前「输出设备打开超时」会让 CoreAudio 建流永久
  阻塞主线程，整窗与托盘图标全部点不动（模型请求不受影响）；现在界面始终可操作。
- **语音报错报准真因**：不再把蓝牙授权缺失等根因一律误报成「输出设备打开超时」。
- **调试启动自动化**：`dev-run.sh` 自动补全 macOS 蓝牙授权（auth_reason 记 4），不再反复弹授权。

## v0.2.143

> **切档不再骗人**：halogen 控制台切模型档后，后端页 / 观测页 / 已接管代理的模型名与上下文
> 会立刻跟着引擎实况对齐，不再停留在上一档；同名动作被静默吞掉的问题也一并修掉。
> *Switching halogen model tiers now realigns the model list and context window everywhere —
> backend page, monitor page and every taken-over agent config — instead of leaving the previous
> tier behind. Same-name actions no longer get silently dropped.*

**修复 / Fixed**

- **切档后模型清单自动对齐**：控制台切换模型档成功后自动重扫上游模型清单，后端页与观测页
  立刻显示引擎真实模型名与上下文长度，不必再回后端页手动点 ⟳；对不上时会明确告警，不再静默。
- **已接管代理配置随之更新**：切档后 Claude Code / Codex CLI / OpenCode / Pi 等已接管代理的
  配置一并重写（上下文长度取引擎真值，不再沿用上一档）；已打开的代理会话需重启后生效。
- **同名动作不再被静默剔除**：新建与出厂动作同名（如「截图」「Esc」）的用户动作此前有约五分之一
  概率被悄悄丢弃，且反向会让出厂键位映射变成死键——两个方向的丢数据都已修掉。

## v0.2.142

> **调试版一键可用**：`dev-run.sh` 现在自动拉起前端服务、补齐应用图标，并自检/补全系统授权，编译后直接能看到界面，不再白屏。
> *The debug build is now self-contained: dev-run.sh starts the Vite server, ships the app icon, and checks/repairs macOS permissions, so a fresh build shows the UI instead of a white screen.*

**修复 / Fixed**

- **调试版不再白屏**：debug 构建读 `devUrl`，脚本先探测并拉起 localhost:1420 的 Vite 服务，已有服务直接复用。
- **调试版有应用图标**：最小 `.app` 补上 `CFBundleIconFile` 与 `icon.icns`，窗口与 Dock 不再显示空白图标。
- **系统授权不再堆叠同名旧条目**：清理同 bundle id 的旧授权，按当前自签证书重新写入辅助功能/输入监控/麦克风/蓝牙/语音识别/本地网络；每次构建自检，缺项自动补。

## v0.2.141

> **三个模型档不再串参**：halogen 后端控制页的模型下拉现在是三档各自一套参数表，
> 切档自动存旧带新；参数旁的 ? 与官方 0.22.4 对齐，英文界面不再默默退回中文。
> *The three halogen profiles no longer share parameters: each keeps its own table and switching
> saves the old and loads the new. Parameter help matches upstream 0.22.4, and the English UI no
> longer silently falls back to Chinese.*

**新增 / Added**

- **三档模型参数各自独立保存，切档自动加载**：Flash-Next / Qwen3.8-27B / Qwen4-35B-A3B
  每档一个参数槽，切走前先把当前档的完整现场存回它自己的槽，再整体套用目标槽的表
  （含空值=清除），不再沿用上一档的采样/推理参数。参数页保存时同步当前模型槽，
  每个参数旁的 ? 给出官方含义（FLAGS.md）与常用值。
  *Each of the three halogen profiles now keeps its own parameter set: switching saves the current
  profile's full state back to its own slot, then applies the target's table (blank meaning cleared),
  so no sampling or reasoning setting leaks across profiles. Saving on the parameter page keeps the
  current profile's slot in sync, and the ? beside each parameter shows its official meaning (FLAGS.md)
  and common values.*

**修复 / Fixed**

- **关着的主机不再被说成“服务未启动”**：探测失败时区分 io 层原因——主机不可达 / 网络不通
  报“主机不可达（对端离线 / 网络不通）”，只有连接被拒才报“端口没在监听 / 服务未启动”；
  以前把关机混成端口问题，会把人支去重启容器（实报）。*A powered-off host is no longer reported
  as “service not started”: probe failures now separate host-unreachable / network-down from
  connection-refused, so a dead workstation no longer sends you to restart the container.*
- **halogen 参数说明与官方 0.22.4 对齐**：Qwen4-35B-A3B 原生上下文就是 1048576（文案不再说
  “当前用 524288 + YaRN=2”）；YaRN 只在超过模型原生值时才需要，不超原生却填了引擎会
  WARNING 多余且重标定所有位置；采样默认说清“留空=Qwen4 按模型卡采样 1.0/0.95/20，
  Flash-Next/27B 留空即贪心”，不再笼统写“官方推荐 0.7”；新增 Qwen4 专属的
  `HALOGEN_THINK_PRESENCE_PENALTY` 说明。英文界面原本因字典键少了下划线而永远查不到译文
  （全部退回中文），已修正并补齐 24 个键。
  *Halogen parameter help now matches upstream 0.22.4: Qwen4-35B-A3B is natively 1048576 (no more
  “524288 + YaRN=2”), YaRN is only for contexts above a model's native limit, the sampling default is
  spelled out per profile, and the Qwen4-only `HALOGEN_THINK_PRESENCE_PENALTY` is documented. The
  English UI never found its translations because dictionary keys lost an underscore; all 24 keys are fixed.*

## v0.2.140

> **Qwen4-35B-A3B 终于能看图了**：halogen 0.22.2 把视觉塔随 checkpoint 一起发，
> 而切到这个档一直把塔写着「关」，所以图片请求全被拒。现在三档都开。
> *Qwen4-35B-A3B can finally see: halogen 0.22.2 ships the vision tower with the checkpoint,
> but switching to that档 kept the tower off, so every image request was refused. All three
> 档 now turn it on.*

**新增 / Added**

- **Qwen4-35B-A3B 档开启视觉塔**：切到该档时写 `HALOGEN_VISION_TOWER=1`，
  与两个 Flash 档一致；图片提问不再被「本档没有视觉」拒掉。
  弹窗里那条「Qwen4 没有视觉塔」的风险提示随之移除（它已是假话）。
  *Switching to the Qwen4 档 now writes `HALOGEN_VISION_TOWER=1`, matching the two Flash 档;
  image questions are no longer refused for "this档 has no vision". The stale risk notice is gone.*

## v0.2.139

> **「上下文上限 262144」不再冒充模型能力**：那个数字一直是后端当前服务的值，
> 现在文案照实说，并告诉你怎么把它抬上去。
> *The "262144 context cap" no longer masquerades as the model's ceiling — it is the backend's
> current served value, and the copy now says so and tells you how to raise it.*

**修复 / Fixed**

- **模型铅笔弹窗与钳界提示的措辞**：原先写「模型上下文上限 / 模型输出上限」，
  读起来像模型本身只能到那么多；实际取的是后端探测值（`/v1/models` 的 `context_length`）。
  Qwen4-35B-A3B 原生 1M，后端却按 262144 起服务，于是填 1024000 被钳到 262144 却无从解释。
  现改为「后端当前上下文上限」，并附上抬高的路径：改后端参数 `ctx` → 重启后端 → ⟳ 重扫。
  *The model-params dialog and the clamp toast said "model context/output cap"; the number is
  really the backend's probed value. Qwen4-35B-A3B is natively 1M, so a 1024000 entry clamped to
  262144 looked unexplained. Both now read "backend's current cap" and name the way to raise it.*

## v0.2.116

> **快速面板的方向键与 OK 终于跟手了**：单击按下去就有反应、一次一格，不再漏按或跳两格；
> 双击/长按依旧归你在遥控器映射里自定义。
> *Arrow keys and OK in the quick panel now respond on every tap — one cell per press, no
> dropped presses and no double jumps. Double-press and long-press still run your own mappings.*

**修复 / Fixed**

- **方向键「按了没反应 / 一下跳两格」**：原先只要绑了任意槽，原生方向键就被抑制、却又不补注，
  这一按就凭空消失；绑成「它自己」的老配置还会在抑制漏账时原生和补注一起发出去，变成跳两格。
  现在方向四键与 OK 的单击：有映射走映射、没映射走原生透传；双击与长按只走映射，
  映射为空就什么也不做。
  *Arrow keys used to be swallowed whenever any slot was bound, and a self-bound click could fire
  twice. Now an unmapped single click passes through natively while mapped gestures run your mapping.*
- **旧键位配置自动归一**：方向键单击绑成「它自己且无修饰」的旧写法载入时视为未绑，不必手动清理。
  *Legacy arrow-click bindings to themselves are normalised to unbound on load.*
- **提示词面板选中行不再乱跳/跑出视野**：列表到顶到底夹住不再回卷，选中项自动滚进视野，
  键盘监听只装一次，减少重挂导致的偶发失灵。
  *The prompt panel now clamps selection at the list ends, scrolls the selected row into view,
  and installs its key listener once instead of on every render.*

## v0.2.115

> **遥控器面板本轮优化全部完成**：动作序列编辑、语音录入、虚拟键盘、键位表联动、
> 方案与动作的删除闸门，全部按新口径落地。
> *The remote-control panel overhaul is complete this round: macro editing, voice dock,
> virtual keyboard, key-table linkage and the delete gates all landed on the new spec.*

**新增 / Added**

- **动作列表模糊检索**：头部名称框平时就是检索框（按名称 + 步骤摘要过滤），双击左列某条动作
  才切成该动作的名称编辑框；点「新建动作」则直接是新动作的名称框。检索态虚线边、改名态实边。
  *The header name field is now a fuzzy action search (name + step summary); double-clicking a
  list item turns it into that action's name editor, and "New action" opens it as the new
  action's name field. Dashed border = search, solid = renaming.*
- **删除二次验证**：删除动作与删除方案都过不可逆确认闸门，正文点名删的是哪一条、
  被几个键槽绑定。
  *Deleting an action or a scheme now passes an irreversible-action confirmation that names the
  target and how many key slots bind it.*

**优化 / Improved**

- **添加步骤统一成「点一下先落一步、原位接着填」**：运行命令（清空提交即删掉该步）、
  系统功能（原位组合框按分类挑预设，挑中即成）、代理 CLI（组合框选代理，选完光标自动落到
  参数框）、等待（原位改毫秒并带 `ms` 单位）。没提交就收起会撤掉刚落的占位步骤，不留半成品。
  *Adding steps is now uniform: the chip drops a step and editing continues in place — run
  command (committing empty removes it), system function (in-place grouped combobox), agent CLI
  (pick the agent, focus jumps to the argument field) and delay (inline milliseconds with a unit).
  Dismissing without committing removes the placeholder step.*
- **虚拟键盘改为窗口底部居中浮层**：不再占一栏，拼完组合即收起；步骤行双击/回车原位改写，
  普通组合交回这把键盘，一个面板里不再出现第二把键盘。
  *The virtual keyboard is now a bottom-centre overlay instead of a dock tab; double-click/Enter
  edits a step in place and plain combos route back to this one keyboard.*
- **语音录入面板**：固定宽度不再被压成竖排文字；取消面板内滚动（整页不竖滚，标题不再被顶出视野）；
  **锁定态禁止切换本地/网关转写**。
  *The voice dock keeps a fixed width, no longer scrolls internally, and the local/gateway route
  cannot be switched while locked.*
- **选中与悬停终于分得开**：动作列表、步骤清单、键位行的选中态改用有色框，悬停仍是淡底光条。
  *Selection now draws a coloured frame while hover stays a light bar — previously both were the
  same tint.*
- **键位表与实物图双向联动**：悬停任意一行或实物上任意按键，都画高亮圈与指向箭头线；
  实物图语音键的说明气泡改为朝下，不再被窗口裁掉半截。
  *Hovering either a key row or the physical key draws the hotspot ring and leader line; the
  mic key's bubble now opens downward instead of being clipped.*
- **浮窗缩放真正可用**：`Cmd+滚轮`/`Cmd±` 原先是「×1.1 后就近吸附档位」，档位间隔超过 10% 时
  会吸回原档（2.0→2.2→2.0、4.0→4.4→4.0），封顶抬多高都摸不到；现改为按档位表逐档 ±1，
  每档都踩得到，浮窗上限放到 8.0。多行速率面板、单条速率条与资源面板共用同一倍率联动。
  *Float zoom actually works: the old "×1.1 then snap to nearest step" stalled whenever the step
  gap exceeded 10% (2.0→2.2→2.0), so a higher ceiling was unreachable. Zoom now walks the step
  table one notch at a time, capped at 8.0, shared by the rate panel, rate line and resource panel.*
- **顶栏浮窗绿点跟真值**：资源小窗可见性改读窗口实时状态，浮窗显隐一落位就广播刷新，
  手动关掉浮窗后绿点立刻灭，不再等轮询。
  *Top-bar dots now track real window visibility and refresh the moment a float hides, instead of
  lingering until the next poll.*

## v0.2.114

**修复 / Fixed**

- **Linux / Windows 安装包恢复出包**：v0.2.102 起遥控器页的输入法清单、应用选择器、授权检测等
  macOS 专属命令未做平台门控，非 macOS 平台编译必炸，Linux/Windows 安装包连挂数个版本——
  现已成对门住，三平台出包恢复。
  *Linux and Windows installers build again: since 0.2.102 several macOS-only remote commands
  (input-method list, app picker, permission checks) lacked platform gating and broke
  non-macOS builds; they are now gated in pairs and all three platforms ship.*
- **变量长度文案读回**：模型矩阵列名、方案来源行、宏摘要等被截断的文字，悬停即可读回全文
  （桌面端此前挂的悬停提示不生效，截断后读不回全貌）。
  *Truncated text (model-matrix column names, scheme source rows, macro summaries) now reveals
  the full content on hover — the previous tooltips never rendered on desktop, so cut-off text
  could not be read back.*
- **页脚读数防抖**：实时监控页脚状态行数字不再每秒抖动（等宽数字对齐）。
  *Monitor footer numbers no longer jitter every second (tabular figures keep columns aligned).*
- **危险动作配色**：提示词删除、确认删除按钮改用危险语义色，与编辑/取消一眼区分。
  *Delete and confirm-delete buttons on prompts now use the danger color, visually distinct from
  edit/cancel.*
- **浮窗小钮易点**：浮窗隐藏钮放大到 24px 且常驻可辨，不再悬停才显形误触拖拽。
  *The float panel's hide button is now 24px and always visible instead of hover-only,
  reducing accidental drags.*

**优化 / Improved**

- **浮动窗放大上限 2.5→4.0**：多行浮窗与速率线可放得更大。
  *Float panel and rate line can now zoom up to 4.0× (was 2.5×).*
- **速率线字号升档**：浮窗速率线正文 15px→17px，远看更省力。
  *Rate-line body text bumped from 15px to 17px for easier reading at a distance.*
- **无障碍收口**：虚拟键盘读屏名走双语、录制底栏页签补读屏关联、卡头状态灯配文字、
  异常标记换标准图标——一批可访问性细节修复。
  *Accessibility sweep: screen-reader names for the virtual keyboard, tab-panel associations in
  the recording dock, status dots paired with text, and glyph markers replaced with proper icons.*

## v0.2.105

**新增 / Added**

- **媒体请求也上实时页**：语音合成、语音转写、图片生成现在和聊天请求一样，在观测·实时与浮动面板里挂号——
  走的是哪个后端、哪个模型、在飞多久、传了多少字节都看得见。之前它们静默经网关转发，页面上不留痕迹。
  *Media requests now show up in the live monitor: speech synthesis, transcription and image generation are tracked in Observe → Live and in the floating panel just like chat traffic — backend, model, in-flight duration and bytes. Before, they passed through the gateway silently.*

## v0.2.104

**新增 / Added**

- **虚拟声卡转写全链路打通**：遥控器语音键 → 设备 🌐 键映射（修复 HID 功能码编码，
  系统认得改写后的 Fn）→ 输入法 HUD 实时转写 → 文字直接进当前焦点输入框；
  输入法可选可校验，卡头实时回显就绪状态。
  *The virtual-soundcard transcription route now works end to end: the remote's voice key maps
  to the device 🌐 key (fixed the HID usage-page encoding so macOS honors the remapped Fn),
  your input method transcribes live and the text lands in the focused field; pick and verify
  the input method, with a ready badge on the card header.*
- **托盘「遥控器」子菜单**：语音转写路快捷切换（系统转写 / 虚拟声卡 / 网关转写 / 关闭语音），
  勾标即当前生效路，与设置页同一份偏好。
  *Tray "Remote" submenu: quick-switch the voice route (system speech / virtual soundcard /
  gateway STT / off), checkmark shows the live route, same preference as the settings page.*
- **预存方案「另存为」**：切换方案后组合框收起时留显方案名，一眼看清当前用的是哪套。
  *Scheme "Save as"; after switching, the combo box keeps showing the applied scheme name.*

**修复 / Fixed**

- 对话框层级修复：删除确认、后端编辑等弹窗不再被顶栏与吸顶行穿透遮挡。
  *Dialogs (delete confirm, backend editor, etc.) are no longer pierced by the top bar or sticky rows.*
- 语音路不再误关：点已选中的路径卡不再关闭采集，关路改走显式「关闭」按钮。
  *Clicking the already-selected route card no longer turns capture off; use the explicit Off button.*
- 小米 RC001 语音键映射失效修复（功能码页编码按 Apple 官方口径重写）。
  *Xiaomi RC001 voice-key remap fixed (usage-page encoding rewritten per Apple's spec).*

**页面优化 / Polish**

- 语音卡改版：本地两路并一张卡与网关卡互斥，字段两列行式（标签左、控件右），
  控件统一行高；全站输入框 / 下拉框高度一并统一。
  *Voice panel rebuilt: two-column inline fields with uniform control heights, now app-wide.*
- 观测页用量区间选择器、后端页控制台工具条与参数中心作用域条并入顶部页签行；
  控制台面板占满剩余高度。
  *Usage range picker, console toolbar and params-center scope bar merged into the tab row;
  the console panel now fills the remaining height.*
- 设置页开关卡与网关日志卡改两列排版；各页顶部留白统一减半。
  *Settings toggle cards and gateway-log cards go two-column; page top padding halved app-wide.*
- 顶栏开关按钮开启时挂绿点徽标；品牌 logo 与页名加大加粗。
  *Top-bar toggles get a green dot when on; brand mark and page title enlarged and bolder.*

## v0.2.102

**新增 / Added**

- **遥控器页大改（三槽映射 + 虚拟键盘编辑）**：每个按键支持单击 / 双击 / 长按三种映射，
  全局冲突检测——撞了别的键的组合就地红闪拒绝；编辑改为内嵌虚拟键盘面板：点修饰键再点
  主键拼组合，分类功能芯片（窗口 / 媒体 / 应用 / 系统 / 视图缩放）点一下直接填入；
  实物图热点与键卡连线联动（已映射常显虚线、悬停高亮实线压顶）。
  *The remote page is rebuilt around three slots per button (click / double-click / long-press)
  with global conflict detection — a clashing shortcut flashes red and is refused. Editing now
  uses an embedded virtual keyboard: tap modifiers then a main key to build a shortcut, or
  click a categorized function chip (window / media / apps / system / view-zoom) to fill it in
  one go; the remote photo and key cards stay wired together.*
- **预存方案**：把当前映射存成命名方案、多套一键切换（覆盖前弹警告确认），并支持改名、
  导出 JSON 文件、从文件导入。
  *Preset schemes: save the current mapping under a name, switch sets with a confirm warning,
  and rename, export to a JSON file, or import one back.*
- **功能键区**：键列下方挂分类功能芯片——编辑态全量可点填入，运行态只显示已映射的
  （绿框只读）；正在录制的槽优先作为填入目标：点槽、点芯片，一步完成映射。
  *Function-chip area under the key columns: fully clickable while editing; in view mode only
  mapped chips remain (green, read-only). A focused recording slot is filled first — click a
  slot, click a chip, done.*
- **设备档案抽象**：小米遥控器 2 / 2 Pro 按档案识别（广播名 / 键表 / 独占策略 / 语音语义），
  为多设备扩展铺路；键位配置改为按档案的外部 JSON 文件并带缺省映射播种。
  *Device-profile abstraction: Xiaomi Remote 2 / 2 Pro are recognized by profile (advertised
  names, key tables, seize policy, voice semantics) to pave the way for multi-device support;
  key configs moved to per-profile JSON files seeded with sane defaults.*
- **边条纯图标轨**：边条收窄为 56px 纯图标轨并换上产品 logo，页名与 ⌘n 快捷键改悬停
  tooltip；版本号搬回顶栏，有更新时呼吸交替提示。
  *The rail is now a 56px icon-only track wearing the product logo; page names and ⌘n
  shortcuts live in hover tooltips. The version badge moved back to the top bar and pulses
  when an update is available.*

**优化 / Improved**

- 流量卡：模型名与逐模型指标上移卡头、曲线拉满卡宽；纯在飞的（后端，模型）也补一行，
  卡片不再等第一条请求跑完才出现。
  *Traffic cards: model name and per-model metrics moved into the card header, charts span
  the full width; in-flight-only (backend, model) pairs now get a row immediately.*
- 后端页：搜索与状态过滤并入页签行；停用后端即清健康灯并拒绝探活；停用态切换网关/直连
  先补启用，杜绝假成功。
  *Backends page: search and status filter joined the tab row; disabled backends clear their
  health light and refuse probing; switching mode while disabled re-enables first instead of
  pretending to succeed.*
- 模型行两列制：长名字自由换行，读数 / 开关钉右不再被挤到第二行；控制台后端标签卡宽
  随名字自适应、顶行滚动吸顶。
  *Model rows use a two-column layout — long names wrap while metrics and toggles stay pinned
  right; console backend tabs size to their names and stick while scrolling.*
- 本窗视图缩放让路系统辅助功能缩放：⌥⌘± 不再被应用自身吃掉（应用缩放只认裸 ⌘±/⌘0），
  遥控器可以映射 macOS 的缩放快捷键了。
  *In-app zoom no longer swallows ⌥⌘± (it only reacts to plain ⌘±/⌘0 now), so the remote can
  drive macOS's own zoom hotkeys.*

**修复 / Fixed**

- 修复吸顶表头穿透留缝：日志表头、遥控器卡头滚动时不再从固定条上方穿过。
  *Fixed sticky headers sliding through the fixed bar with a visible gap (logs table, remote
  card header).*
- 流量卡不再把同一模型裂成「在飞行 + 上游 id」两行——完成记账改按挂号别名。
  *A model no longer splits into two traffic rows ("in-flight" + upstream id); completion is
  booked under the registered alias.*
- 遥控器录制拦截病根修复（事件 tap 从未挂进主 runloop，回调从未被调用）：Esc 可录、
  录制中修饰键不再漏进系统；菜单键长按的系统 autorepeat 被吞；禁用表按真机键表纠偏
  （补返回键、解禁音量键）；mic 键并入设备级禁用表。
  *Recording capture actually works now (the event tap was never attached to the main runloop):
  Esc is recordable, modifiers no longer leak while capturing; menu-key long-press swallows
  system autorepeat; the disable table was corrected against real key reports (back key added,
  volume keys released) and the mic key joins the device-level disable table.*
- 电源键改写表看门狗：共享模式的按键改写表被抹掉（设备重连、被其他应用整表覆盖）时
  能检出并告警——否则电源键会直通关机。
  *Power-key watchdog: if the shared-mode key remap table gets wiped (device reconnect, another
  app overwriting it) it is detected and warned about — otherwise the power key would shut the
  Mac down directly.*
- 机位分派串台：HAL/GU 机位由编译期常量改运行期静态（halogen 一直在读写 gufo 的机位）。
  *Fixed machine-slot cross-talk: HAL/GU slots became runtime statics (halogen had been
  reading and writing gufo's slot all along).*
- 发布仓弹窗支持一键复制；外链窗口二次点击唤不回的问题修复。
  *Release-repos dialog supports one-click copy; clicking an external-link window twice now
  actually brings it back.*

## v0.2.76

**修复 / Fixed**

- **顶栏提示跟随界面语言**：上一版把中英两行一起显示，理解错了需求；现在切到中文只显中文、
  切到英文只显英文（自绘 tooltip 保留，因为 WKWebView 不渲染原生 `title`）。
  *Top-bar tooltips now follow the interface language. The previous release showed Chinese
  and English at once, which was not the request: with the UI in Chinese you get Chinese,
  in English you get English (the in-app tooltip stays, because WKWebView ignores the
  native `title` attribute).*

**已知问题 / Known issue**

- **每次更新后需要重新勾选辅助功能**：macOS 发行包目前是链接器自动 ad-hoc 签名（CI 未做
  Developer ID 签名），系统把每个新构建当成新 App。代理 → 提示词与命令 里的
  「清掉旧授权，重新勾选当前版本」可一键清掉旧条目再重新授权；根治需要把 Developer ID
  证书接入 CI。
  *Accessibility must be re-granted after every update: macOS artifacts are only ad-hoc
  linker-signed (no Developer ID in CI), so the system treats each build as a new app.
  Use "Reset the old grant" under Agents → Prompts & commands to clear the stale entry
  and re-check it; the permanent fix is putting a Developer ID certificate into CI.*

## v0.2.75

**修复 / Fixed**

- **速率线认错代理**：Claude Code 在跑，速率线却挂在 opencode 上。归属判定原来拿整条
  命令行撞子串，而 Orca 传给 claude 的 `--prefill` 提示词里正好写着 `opencode`；
  现在自由文本参数一律不参与判定，只认命令名与安装路径。
  *Rate lines attributed to the wrong agent: a Claude Code session showed up under
  opencode because identity was matched against the whole command line and the
  `--prefill` text happened to contain "opencode". Free-text arguments are now
  ignored; only the command name and install path decide identity.*
- **辅助功能每次更新都重新弹窗**：macOS 发行包是 ad-hoc 签名，系统认的身份就是构建指纹，
  旧条目还勾着但新构建是新身份。代理 → 提示词与命令 里新增「清掉旧授权，重新勾选当前版本」，
  一键重置本 App 自己的条目。
  *Accessibility re-prompted after every update: ad-hoc signed builds are identified by
  their code hash, so a new build is a new app to the system while the old entry stayed
  enabled. A new "Reset the old grant" action clears this app's own entry.*
- **深色主题下选中行看不见**：列表高亮用的是半透明灰，落在墨绿底上几乎没有差别；
  改为主题化的选中底色加描边，浅色深色都一眼可辨。
  *The selected row was invisible in the dark theme — a translucent grey highlight on a
  dark green background. Selection now uses theme tokens for fill plus an outline, in
  both light and dark.*
- **模型分配只能点一次**：某模型已经是该代理的当前模型时，再点那盏灯只提示"正在使用"，
  发现分错了却无处可改；现在原位弹出「设为当前 / 移出清单」，可重复改分配并支持取消。
  *Assigning a model was one-shot: when it was already the agent's current model,
  clicking the chip only said "in use", so a wrong choice could not be undone in place.
  The chip now opens "set as current / remove from list" so re-assignment and
  cancellation both happen where you made the mistake.*

**优化 / Improved**

- **提示词面板键盘不再挑焦点**：搜索框里方向键与回车随时生效——上下移选择、回车注入；
  左右键在光标到头/尾或搜索框为空时切换 tab，中间态仍归文字光标。
  *The prompt palette now takes keys regardless of focus: Up/Down move the selection and
  Enter injects even from the search field; Left/Right switch tabs at the caret bounds or
  when the field is empty, and still move the text cursor in between.*
- **提示词面板改版**：代理标签移到左侧竖排（代理多起来不再把列表挤没）；多行编辑器移到
  列表右侧并自动加宽窗口；去掉搜索框右侧的关闭按钮（收起用 Esc 或顶栏开关）。
  *Prompt palette redesign: agent tabs moved to a left rail, the multi-line editor moved
  to a right-hand pane with the window widening for it, and the close button next to the
  search field is gone (Esc or the top-bar toggle collapses the panel).*
- **顶栏十处双语提示**：状态胶囊、今日 token、六个快捷按钮、版本号与语言键都有
  中英双语 tooltip（此前 WKWebView 不渲染原生 title，改为自绘）。
  *Ten bilingual tooltips across the top bar (status pill, today tokens, six quick
  toggles, version chip, language key) — drawn in-app because WKWebView ignores the
  native `title` attribute.*
- **实时监控新增「代理 · 进程」列**：在飞请求直接显示发起方代理与 pid，归属对不对
  拿 `ps` 一比对就知道，不用再猜。
  *Monitor now shows the client app and pid per in-flight request, so attribution can be
  verified against `ps` instead of guessed.*

**新增 / Added**

- **「项目接管」tab**：提示词面板新增技能清单，选中即把技能名注入到目标输入框，
  同时在右侧只读区展开该技能的文档；技能内容不可在此编辑。
  *New "Skills" tab in the prompt palette: selecting a skill injects its name into the
  target app and shows its documentation in a read-only right-hand pane; skill content
  cannot be edited here.*
- **发布说明双语化**：CHANGELOG 恢复逐版登记并中英双语，GitHub 与 Gitee 的 Release
  正文由同一份小节生成。
  *Release notes are bilingual again: CHANGELOG is maintained per version in Chinese and
  English, and both GitHub and Gitee release bodies are generated from that one section.*

## v0.2.74

- **顶栏改版**：状态胶囊整行居中，双击胶囊切换接单（原独立开关按钮移除）；
  端口编辑仍在胶囊内，点击不会误触切换。
  *Top bar: status pill centered, double-click toggles accepting requests; port editing
  stays inside the pill without triggering the toggle.*
- **改端口联动重写接管配置**：换暴露端口后，已接管的各家客户端配置自动改到新端口。
  *Changing the exposed port now rewrites taken-over client configs to the new port.*
- **提示词与命令管理页**：代理页新增「提示词与命令」，按 tab 增删改条目与注入方式；
  预置常用语与各代理命令库（90 条）。
  *New "Prompts & commands" view under Agents with per-tab CRUD, plus 90 seeded
  phrases and agent commands.*
- **发布页链接改用系统浏览器打开**。
  *Release links now open in the system browser.*

## v0.2.73

- **修提示词面板回车带走整个应用**：注入路径跑在非主线程上调用 CoreGraphics，
  libdispatch 断言直接 SIGTRAP 终止进程；现在激活目标 App、模拟按键全部搬回主线程，
  粘贴前先确认真前台，失败时保留剪贴板并提示手动 ⌘V。
  *Pressing Enter in the prompt panel killed the app: injection called CoreGraphics off
  the main thread, tripping a libdispatch assertion (SIGTRAP). Activation and key
  synthesis now run on the main thread, focus is confirmed before pasting, and failures
  keep the clipboard with a manual ⌘V hint.*

## v0.2.62

- **Gitee Release 不再镜像 AppImage**：AppImage 自带整套 Linux 运行时（84MB），每版重复跨境传输
  没有意义；Gitee 页保留该条目与 SHA256，下载改指向 GitHub，其余安装包照旧 Gitee 本页直下。

## v0.2.61

- **修 Windows / Linux 编译失败**：本机显卡采集的非 mac 分支里一个裸 `None` 缺类型标注，
  在 Windows / Linux 才编译得到的代码上报类型推断错误；本地门禁在 mac 上编不到它，
  到 CI 才炸（与 0.2.58 同一类问题，已补类型标注）。
- **修安装包收集空手而归**：CI 收集产物的命令把路径追加在 `find -exec` 之后，
  find 解析报错又被静默吞掉，包明明打出来了却一个都收不进，四个平台全红在
  「没找到任何安装包产物」；改为单条 `find -path '*/bundle/*'`（macOS / Linux 通用）。

## v0.2.60

- **Gitee 直接下载安装包**：Gitee Release 此前只写 GitHub 直链（包都在 GitHub，国内下载慢）；
  现在安装包与 SHA256 校验文件直接上传为 Gitee Release 附件，发版本页直下、不经 GitHub，
  正文物料表的「下载」同步改为 gitee 直链，GitHub Release 保留作备份镜像。
- **发版同步不再静默漏发**：CI 把包同步到 Gitee 的步骤失败时自动退避重试
  （约 80 分钟、断点续传），网络抖动自愈；确属故障则立即报红，不再悄悄丢 Release。
- 发版链路默认三仓直推（私人仓保底、两公开仓同树同 tag），GitHub 上行偶发抽风时
  有应急通道由 GitHub 从 Gitee 反向补齐，发版不再被网络问题卡死。

## v0.2.59

- **修发布产物收集范围**：安装包检索原先递归整个 `target/`，把 cargo 编出来的构建脚本与
  测试可执行文件也当成安装包上传了（补跑 0.2.48 时一次挂了 69 个资产，58 个是垃圾）。
  现在只认 `bundle` 目录里的产物。
- **修 Gitee 同步被整批跳过**：某个平台编译失败会让整个 build 判失败，
  连带 `sync-gitee` 被 skip，Gitee 上一个 Release 都没同步上。
  现在只要不是人为取消就照常同步——GitHub 上有几个包就写几个。

## v0.2.58

- **修 Windows / Linux 编译失败**：上一版新增的独立显卡采集里把 `json` 当函数用
  （`json` 是宏），而那段代码在非 mac 平台才编译——本地门禁在 mac 上根本编不到它，
  于是全绿过关、到 CI 的 Windows / Linux 才炸。映射逻辑已挪到本地也编译的函数里并补了单测。
- **修 CI 校验和步骤**：校验文件名直接用了带空格与括号的平台名，bash 把 `(Apple Silicon)`
  当语法错误，macOS 两个 job 全挂在这一步；现在文件名转成安全 slug，
  并按 Linux / macOS / Windows 各自可用的工具取 SHA256。

## v0.2.57

- **修复发布链路**：CI 的产物收集路径写错（本仓是 Cargo workspace，安装包落在仓库根 `target/`，
  脚本却只找 `src-tauri/target/`），导致 0.2.48~0.2.52 的 Release 只有源码包没有安装包；
  现在两处都找，且**没找到安装包就直接失败**，不再静默发空 Release。
- **修复发布链路**：CI 构建漏了 `--features gui`（该特性默认关闭），打出来的是无头二进制而非桌面壳；
  现在与本地出包口径一致。
- **修复发布链路**：macOS Intel 包不再依赖已下线的 Intel 托管 runner（旧 job 会永远排队拖死整个发布），
  改在 Apple Silicon runner 上交叉编译，包名不变。
- 每个版本的发布说明（本文件对应小节）自动写进 GitHub / Gitee 的 Release 正文。

## v0.2.56

- **新增应用内更新**：顶栏「有更新」原先是常显占位（无论有没有新版都挂着），现在接真检测——
  GitHub 为主、Gitee 为备，比 semver；**没有新版本时这个标签根本不显示**。
- 点标签打开更新面板：新版本号、发布说明、按当前平台标出该装的那个包，
  每个包给 **GitHub / Gitee 双源**直链与 SHA256。
- 下载 → 校验 SHA256 → 自动拉起系统安装器（macOS 打开 dmg、Windows 跑安装程序、Linux xdg-open）。
  **缺校验和或校验不符的包一律删除并报错，绝不拉起没校验过的包。**
- 有更新时顶栏标签在「有更新」与新版本号之间缓慢交替淡入淡出；
  系统开启「减少动态效果」时不呼吸，固定显示新版本号。
- 断网 / 限流时静默保持原状，不会误报「无更新」；手动点「重新检查」才说明失败原因。

## v0.2.55

- **「系统与引擎」本机卡按平台分支采集**：原先整条链路是 macOS 专属，
  Windows / Linux + 独立显卡用户大面积显示「—」。现在非 mac 走 `nvidia-smi`
  一次取型号 / 占用 / 显存 / 温度；拿不到的照实显示 `—`，绝不编数。
- **修正显存口径**：`vram_shared` 原先硬编码为 true，独显机器说法是错的；
  现在只有 Apple Silicon 统一内存才叫「显存与内存共享」，独显机器显示显存已用 / 总量。
- 取不到 GPU 名时标题退回平台 + 架构，不再只写光秃秃的「本机」。

## v0.2.54

- **后端控制台打不开时的说明页重排**：原先内容挤在居中 640px 小块里、正文 13px 看不清，
  周围大片空白。现在随容器铺满（上限 1080px），字号整体抬到可读区间，卡片留白同步放大。

## v0.2.53

- **halogen / gufo 版本卡去冗余**：同一件事原先说三遍（「线上最新」、
  「发现新版 A → B」徽标、下拉框「（最新）」后缀）。现在「线上最新」收窄成「线上」让位给徽标，
  下拉框的「（最新）」后缀删除；「（本地）」保留（那是本地镜像标记，不同信息）。

## v0.2.52

- **Gitee Release 自动同步**：法条要求 CI 出包后同步 Gitee Release，但工作流里从未实现，
  Gitee 那边一直要手动建。现在自动写入各包 GitHub 直链 + SHA256 + 平台对照表（Gitee 附件接口不开放给 API）。

## v0.2.51

- **接单开关挪到顶栏**，随时能点（原先只在设置页里）；暂停接单时图标加一道斜杠，
  状态不只靠颜色。与设置页、菜单栏是同一个开关，不另起状态。
- 顶栏「后台任务」按钮的提示改成报数：N 个在跑 / N 条未读 / 暂无。
- 顶栏端口号的提示补上后果：改完网关会重启，在飞请求会断。

## v0.2.50

- **安装引导改一行两列**：八家代理一家一行要滚半屏、右边还空着大半。
- 删掉读不懂的「有配置 · 未找到命令」状态徽标（八家全挂着它，等于没说；
  配置在不在下面「配置文件（N）」那一栏本来就看得见）。

## v0.2.49

- **修 pi 代理详情「当前模型（未设）」**：主 / 小模型都配着，上面那行却永远显示未设——
  那行只读默认档，而 pi 的主槽走自己的通道。现在按通道取主位真值，两处都没设显示 `—`。

## v0.2.48

- **档位槽满了不再拒绝分配**：点格子照样弹出槽位菜单，选已占的槽就是顶替。
  原先满了就只弹一句「档位槽已满」什么都不给做，是错的语义——槽位上限是「同时占用的槽数」，
  不是「满了就锁死」。
- 修矩阵格子里长槽位标签（如 `opus/sonnet/subagent`）溢出压住相邻列。

## v0.2.47

- **设置页两张「预设配置」卡合并成一张「预设与归档」**：原先两个按钮都叫「还原」，
  还原的却是不同的东西（按代理存档 vs 整包归档 / 内置预设），点哪个都不知道会覆盖回什么。
  合并后三个动作来源全写在按钮上：备份当前配置 / 整包还原（自己的备份｜内置预设）/ 按代理全部还原，
  快照落点也分别标明。
