// 控制台顶部：后端标签网格（从 ConsolePage 原样搬出，纯展示 + 回调）。
import { StatusDot } from "../../components/ui";
import { t, ts } from "../../lib/i18n";
import type { BackendRow, ConsoleVerdict } from "../../lib/ipc";

/** 左列点亮口径（见 useConsoleFlow）：每个后端此刻在飞的请求数。 */
export type FlowMap = Record<string, number>;

/**
 * 判死原因 → 人话（状态不得只靠颜色/隐藏，被藏了也要说得出为什么）。
 * 死因（藏了的理由）与 unknown（只是没探准，入口仍可见）分两套键：
 * 混成一句会让用户以为可见的入口也被判死了。
 */
export function deadWhyLabel(v: ConsoleVerdict): string {
  if (v.state === "dead" && v.why === "bad_url") return t("cs.deadWhy.badUrl");
  if (v.state === "dead" && v.why === "unreachable") return t("cs.deadWhy.unreachable");
  if (v.state === "dead" && v.why === "not_found") return t("cs.deadWhy.notFound");
  if (v.state === "unknown" && v.why === "timeout") return t("cs.unknownWhy.timeout");
  if (v.state === "unknown" && v.why === "server_error") return t("cs.unknownWhy.serverError");
  return t("cs.tabDeadMark");
}

/** 判定时间戳 → 本地可读时间（空态要说清「什么时候探的」）。 */
function fmtCheckedAt(ms: number): string {
  if (!ms) return "—";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/**
 * 后端标签网格——过滤分段已按用户 2026-11-20 拍板删除：每格自带健康状态灯，
 * 有效无效一目了然，分段是多余的重复表达。
 *
 * 控制台可用性过滤（fix 片②，用户 2026-12-09 直求）：**只裁本组件的 rows 入参**，
 * 源头 rows 不动（不然会连带改「进页自动选在飞请求后端」与默认选中逻辑，那是另一片账）。
 * 判据 = Rust `probe_consoles` 的结论：只有确定性 `dead` 隐藏；`alive` / `unknown`
 * （超时、5xx）一律保持可见。探测在飞或失败时不过滤（宁可多显，不可误藏）。
 */
export function BackendTags({
  rows,
  selected,
  flow,
  onSelect,
  probes,
  keepDead,
}: {
  rows: BackendRow[];
  selected: number | null;
  flow: FlowMap;
  onSelect: (id: number) => void;
  /** 后端 id → 探测结论；缺键 = 未探/探测失败，按可见处理。 */
  probes: Record<string, ConsoleVerdict>;
  /** 判死但必须保持可见的后端 id（深链「去控制台」临时纳入）。 */
  keepDead: Set<number>;
}) {
  const sel = rows.find((x) => x.id === selected) ?? rows[0] ?? null;
  // 判死且不在保留名单 → 隐藏；其余（含未探测）全部可见。
  const visible = rows.filter(
    (b) => !(probes[String(b.id)]?.state === "dead" && !keepDead.has(b.id)),
  );
  // 死因明细与空态时间都从**全量 rows** 取（不是 visible）：全隐时 visible 里
  // 一条死的都没有，拿它算时间会恒显示「—」，用户就看不到「什么时候探的」。
  const deadRows = rows.filter((b) => probes[String(b.id)]?.state === "dead");
  const hiddenRows = deadRows.filter((b) => !keepDead.has(b.id));
  // 横排标签：宽度随名字自适应（用户 2026-11-20 拍板），超长封顶截断、放不下自动换行。
  return (
    <div className="flex max-h-48 shrink-0 flex-wrap gap-2 overflow-auto">
      {visible.map((b) => {
        // 有数据流（此刻在飞请求）= 点亮，否则压暗。
        const live = (flow[b.name] ?? 0) > 0;
        // 判死却被保留（深链/当前选中）：置灰 + 「打不开」文字——状态不得只靠颜色。
        const isDead = probes[String(b.id)]?.state === "dead";
        return (
          <button
            key={b.id}
            onClick={() => onSelect(b.id)}
            className={`max-w-64 rounded-lg border-l-[3px] px-3 py-2 text-left text-sm transition-colors ${
              sel?.id === b.id
                ? "border-l-cyan-500/50 bg-cyan-500/10 text-ink-1"
                : live
                  ? "border-l-[var(--sw-on)] bg-[var(--sw-on)]/10 text-ink-1 shadow-[0_0_14px_-4px_var(--sw-on)]"
                  : isDead
                    ? "border-slate-800 bg-slate-900/40 text-ink-4"
                    : "border-slate-800 bg-slate-900/40 text-ink-3 hover:border-slate-700"
            }`}
          >
            <span className="flex min-w-0 items-center gap-2">
              <StatusDot state={b.health_state} />
              {/* 截断读回走全局 tooltip（.tip + data-tip）：原生 title 在 WKWebView 里不渲染，
                  而「后端名 + 地址」正是用户想看清的那条（UI-AUDIT-7 P1-2 同款修法，改到哪迁到哪）。 */}
              <span className="tip truncate" data-tip={`${b.name} · ${b.base_url}`}>
                {b.name}
              </span>
              {isDead && (
                <span className="shrink-0 rounded border border-slate-700 px-1 text-2xs text-ink-4">
                  {t("cs.tabDeadMark")}
                </span>
              )}
            </span>
          </button>
        );
      })}
      {/* 判死但全部被藏之后的空态：不复用 console.tagNone（那是「一个后端都没有」），
          如实列出被隐藏的入口 + 判定时间 + 下一步（AGENTS §六：无数据一律 —，不造假）。 */}
      {!rows.length && <p className="px-1 text-sm text-ink-4">{t("console.tagNone")}</p>}
      {!!rows.length && !visible.length && (
        <div className="px-1 text-sm text-ink-4">
          <p className="font-medium text-ink-3">{t("cs.allHiddenTitle")}</p>
          <p className="mt-1">
            {ts("cs.allHiddenDesc", {
              time: (() => {
                // 判定时间取被隐藏条目里最新的（多台死因可能不同批，如实报最近一次）。
                let latest = 0;
                for (const b of hiddenRows) {
                  const v = probes[String(b.id)];
                  const at = v && v.state !== "alive" ? v.checked_at : 0;
                  if (at > latest) latest = at;
                }
                return fmtCheckedAt(latest);
              })(),
            })}
          </p>
          <ul className="mt-1 space-y-0.5">
            {hiddenRows.map((b) => {
              // 地址整行如实写出来（不靠 title 气泡）：气泡在 WKWebView 里本就不渲染，
              // 而「被藏了哪些、去哪儿修」正是这个空态唯一要回答的问题。
              const entry = b.webui_url || b.base_url;
              return (
                <li key={b.id} className="font-mono text-xs break-all">
                  {b.name} · {entry}
                </li>
              );
            })}
          </ul>
        </div>
      )}
      {/* 死因明细（有保留的死入口时也如实给一句为什么）。
          判死原因与判定时间是两条独立事实，分开标：死因说「为什么藏」，时间说
          「什么时候探的」——用户要能分清「刚探过是死的」和「三天前的缓存」。 */}
      {!!deadRows.length && !!visible.length && (
        <p className="w-full px-1 text-sm text-ink-4" aria-live="polite">
          {deadRows.map((b) => {
            const v = probes[String(b.id)];
            // dead/unknown 才有判定时间（alive 没有「判定过期」一说），取不到一律 `—`。
            const at = v && v.state !== "alive" ? v.checked_at : 0;
            return `${b.name}：${v ? deadWhyLabel(v) : "—"} · ${t("cs.probedAt")} ${fmtCheckedAt(at)}`;
          }).join("　")}
        </p>
      )}
    </div>
  );
}
