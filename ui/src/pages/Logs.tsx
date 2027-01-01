// 日志页：运行日志（logs 表）过滤查看 + 实时 tail + 导出 + 级别热改。
import { Fragment, useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ConfirmDialog, Risk } from "../components/ConfirmDialog";
import { Badge, Card, barSelectCls } from "../components/ui";

import { t, tf, ts } from "../lib/i18n";
import { useSort, sortRows, SortTh } from "../components/Table";
import type { SortState } from "../components/Table";
import { TableRow } from "../components/Row";
import { QueryError } from "../components/QueryError";
import { SearchInput } from "../components/SearchInput";
import { EmptyCell } from "../components/States";
import { ClearFiltersButton, FilterBar } from "../components/FilterBar";
import type { FilterTag } from "../components/FilterBar";
import { Tabs } from "../components/Tabs";
import { ipc } from "../lib/ipc";
import { fmtWhen } from "../lib/time";
import { every, POLL } from "../lib/poll";
import {
  logFilterPayload,
  useLogActions,
  useLogTail,
  type LogFilters,
} from "./logs/useLogActions";

interface LogRow {
  id: number;
  ts: number;
  level: string;
  code: string | null;
  message: string;
  request_id: string | null;
  backend: string | null;
  model: string | null;
  extra: unknown;
}

/** 日志表的可排序列（ui_01 回灌 U4）：短码 / 消息 / 附加排序没读法，不开。 */
type LogKey = "ts" | "level" | "backend";

const LEVEL_COLOR: Record<string, string> = {
  info: "text-ink-2",
  warn: "text-[var(--sem-busy-text)]",
  error: "text-[var(--sem-danger-text)]",
};

export function LogsPage() {
  const [level, setLevel] = useState("");
  const [text, setText] = useState("");
  const [onlyErrors, setOnlyErrors] = useState(false);
  const [backend, setBackend] = useState("");
  const [model, setModel] = useState("");
  const [keyName, setKeyName] = useState("");
  // 跨机事件按机器筛 + 时间窗起点（片④ 审计台账视图：看得见「何时对哪台做了什么」）。
  const [machineId, setMachineId] = useState("");
  const [fromTs, setFromTs] = useState("");
  const [auto, setAuto] = useState(true);
  // 时间窗的「现在」在挂载时算一次：每次 re-render 都取新值会让 <option> 的 value 漂移，
  // 选中项与值对不上。窗口本身是相对的（「最近 24 小时」），起点随选择时刻定住才合理。
  const [now] = useState(() => Date.now());
  const [openId, setOpenId] = useState<number | null>(null);
  const [logLevel, setLogLevel] = useState<string | null>(null);
  // 这几个按钮型 mutation 原先全没有 onError：失败时界面毫无反应，像按钮没点上。
  // 清理是不可逆动作，闸门矩阵要求先说清后果再动手。
  const [confirmPurge, setConfirmPurge] = useState(false);

  const levelQ = useQuery({
    queryKey: ["log-level"],
    queryFn: () => ipc<string>("get_log_level"),
  });
  useEffect(() => {
    if (levelQ.data && logLevel === null) setLogLevel(levelQ.data);
  }, [levelQ.data, logLevel]);

  // 实时 tail 订阅收在 pages/logs/useLogActions 的 useLogTail 里（与动作、载荷同一处）。
  useLogTail(auto);

  // 三个过滤下拉的选项：日志真值里出现过的后端 / 模型 / 机器 id（DISTINCT）——
  // 历史行的后端与机器都可能早已删除，选项不能从配置表推。30s 刷新够用。
  const facets = useQuery({
    queryKey: ["log-facets"],
    queryFn: () =>
      ipc<{ backends: string[]; models: string[]; machines: number[] }>("logs_facets"),
    refetchInterval: () => every(POLL.slow),
  });

  // 钥匙筛选项来自管理列表（钥匙名的真相源，与设置页那张卡共享同一份查询缓存）。
  // 已吊销钥匙的历史行不在选项里，但搜索框找得到——AU200 的消息里就带着钥匙名。
  const keyOpts = useQuery({
    queryKey: ["gateway-keys"],
    queryFn: () => ipc<{ items: { id: number; name: string }[]; max: number }>("gateway_keys_list"),
  });

  // 机器**筛选项**取自 facets（日志真值，删机后历史仍筛得出），这里只取**显示名**：
  // 查不到就显 id（不造假名字）。**按 id 筛不按名字**——机器改名后名字筛会漏掉改名前的行。
  const machineOpts = useQuery({
    queryKey: ["machines"],
    queryFn: () => ipc<{ items: { id: number; name: string }[] }>("machines_list"),
  });

  // 过滤条件与三个动作（导出 / 热改级别 / 清理）收在 pages/logs/useLogActions：
  // 那边同时是「过滤载荷」的唯一出处，查询与导出不会再各拼一份。
  // `fromTs` 是字符串（下拉 option 的 value 只能是字符串），此处一次转成时间戳——
  // 查询与导出共用这一份，不再各算一遍 `Number(fromTs)`。
  const filters: LogFilters = {
    level,
    text,
    onlyErrors,
    backend,
    model,
    keyName,
    machineId,
    from: fromTs ? Number(fromTs) : null,
  };

  const logs = useQuery({
    queryKey: ["logs", level, text, onlyErrors, backend, model, keyName, machineId, fromTs],
    queryFn: () => ipc<LogRow[]>("logs_query", { input: logFilterPayload(filters, 300) }),
    refetchInterval: () => (auto ? every(POLL.tail) : false),
  });

  const { exportNdjson, changeLevel, purge } = useLogActions(filters);

  const rows = logs.data ?? [];
  const machineName = (id: string) =>
    machineOpts.data?.items.find((m) => String(m.id) === id)?.name ?? id;
  // 已选条件 chip（U6）：每个生效条件一颗，各自能单清；一个都没就不占行。
  // **这一份是「哪些维度生效了」的唯一出处**——`filtered` 由它推导，不再另列一遍：
  // 两处各列一次的话，加一维要同步两处，漏一处就出现「chip 显示着但 filtered 说没筛」。
  const activeTags = [
    text.trim() ? { key: "q", label: t("filter.tagSearch"), value: text.trim(), clear: () => setText("") } : null,
    level ? { key: "level", label: t("filter.tagLevel"), value: level, clear: () => setLevel("") } : null,
    backend ? { key: "backend", label: t("filter.tagBackend"), value: backend, clear: () => setBackend("") } : null,
    model ? { key: "model", label: t("filter.tagModel"), value: model, clear: () => setModel("") } : null,
    keyName ? { key: "key", label: t("filter.tagKey"), value: keyName, clear: () => setKeyName("") } : null,
    machineId ? { key: "machine", label: t("filter.tagMachine"), value: machineName(machineId), clear: () => setMachineId("") } : null,
    fromTs ? { key: "from", label: t("filter.tagFrom"), value: fmtWhen(Number(fromTs)), clear: () => setFromTs("") } : null,
    onlyErrors ? { key: "err", label: t("filter.tagOnlyErr"), clear: () => setOnlyErrors(false) } : null,
  ].filter(Boolean) as FilterTag[];
  // 空态分两种（U5）：筛没了 vs 真没日志。两者共用一句「暂无日志」就是骗人——
  // 用户会以为系统没在记，而其实是他自己的筛选把行滤干了。
  const filtered = activeTags.length > 0;
  const clearFilters = () => {
    setLevel("");
    setText("");
    setOnlyErrors(false);
    setBackend("");
    setModel("");
    setKeyName("");
    setMachineId("");
    setFromTs("");
  };
  // 排序（ui_01 回灌 U4）：初始不设排序 = 保持后端给的序（新的在前），
  // 这里一上来就写个 desc 会把后端已经排好的序伪装成是本页排的。
  const logSort = useSort<LogKey>();
  const view = sortRows(rows, logSort.sort as SortState<string>, (r, k) => {
    if (k === "ts") return r.ts;
    if (k === "level") return r.level;
    return r.backend ?? r.model;
  });
  return (
    <div className="flex h-full flex-col gap-3 pt-[var(--content-pad-top)]">
      {/* UI-16（用户 2026-11-16，附截图）：过滤条各自收窄宽度适配；窄窗下 flex-wrap 兜底换行。
          实时 tail / 当前级别 / 导出 / 清理并入过滤条 trailing 槽（用户 2026-11-20 拍板：
          全局控制独占一行右对齐悬空，与过滤条、表头堆成三层）——trailing 本就是
          「不是过滤的页面动作」的槽位（见 FilterBar 注释），ml-auto 顶到行尾。 */}
      <FilterBar
        count={rows.length}
        active={activeTags}
        onClearAll={filtered ? clearFilters : undefined}
        trailing={
          <>
            <label className="flex items-center gap-1 text-ink-3">
              <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
              {t("logs.auto")}
            </label>
            <label className="flex items-center gap-1 text-ink-4">
              {t("logs.curLevel")}
              <select
                aria-label={t("logs.curLevel")}
                value={logLevel ?? ""}
                onChange={(e) => {
                  setLogLevel(e.target.value);
                  changeLevel.mutate(e.target.value);
                }}
                className="rounded border border-slate-700 bg-slate-900 px-1 py-0.5 text-ink-2"
              >
                {["error", "warn", "info", "debug", "trace"].map((lv) => (
                  <option key={lv} value={lv}>
                    {lv}
                  </option>
                ))}
              </select>
            </label>
            <button
              onClick={() => exportNdjson.mutate()}
              className="text-ink-4 hover:text-cyan-300"
              title={t("logs.exportTip")}
            >
              {t("logs.export")}
            </button>
            <button
              onClick={() => setConfirmPurge(true)}
              className="text-ink-4 hover:text-[var(--sem-danger-text)]"
              title={t("logs.purgeTip")}
            >
              {t("logs.purge")}
            </button>
          </>
        }
      >
        <SearchInput
          value={text}
          onChange={setText}
          placeholder={t("logs.searchPh")}
          ariaLabel={ts("logs.searchAria")}
          inputClassName="w-44"
          debounce={250}
        />
        <Tabs
          variant="segmented"
          size="sm"
          ariaLabel={t("filter.byLevel")}
          value={level}
          onChange={setLevel}
          items={[
            { id: "", label: t("filter.allLevels") },
            { id: "info", label: "info" },
            { id: "warn", label: "warn" },
            { id: "error", label: "error" },
          ]}
        />
        <select aria-label={t("filter.byBackend")} value={backend} onChange={(e) => setBackend(e.target.value)} className={barSelectCls}>
          <option value="">{t("filter.allBackends")}</option>
          {(facets.data?.backends ?? []).map((b) => (
            <option key={b} value={b}>
              {b}
            </option>
          ))}
        </select>
        <select
          aria-label={t("filter.byModel")}
          value={model}
          onChange={(e) => setModel(e.target.value)}
          className={barSelectCls + " max-w-32"}
        >
          <option value="">{t("filter.allModels")}</option>
          {(facets.data?.models ?? []).map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
        <select
          aria-label={t("filter.byKey")}
          value={keyName}
          onChange={(e) => setKeyName(e.target.value)}
          className={barSelectCls + " max-w-36"}
        >
          <option value="">{t("filter.allKeys")}</option>
          {(keyOpts.data?.items ?? []).map((k) => (
            <option key={k.id} value={k.name}>
              {k.name}
            </option>
          ))}
        </select>
        <select
          aria-label={t("filter.byMachine")}
          value={machineId}
          onChange={(e) => setMachineId(e.target.value)}
          className={barSelectCls + " max-w-32"}
        >
          <option value="">{t("filter.allMachines")}</option>
          {/* 选项来自 facets（日志真值）：删机/改名后历史仍筛得出。显示名查不到就显 id。 */}
          {(facets.data?.machines ?? []).map((id) => (
            <option key={id} value={String(id)}>
              {machineName(String(id))}
            </option>
          ))}
        </select>
        {/* 时间窗用「最近 N」而非自由输入日期：用户真正想问的总是「刚才那几次」。 */}
        <select
          aria-label={t("filter.byTime")}
          value={fromTs}
          onChange={(e) => setFromTs(e.target.value)}
          className={barSelectCls + " max-w-32"}
        >
          <option value="">{t("filter.anyTime")}</option>
          <option value={String(now - 3600_000)}>{t("filter.lastHour")}</option>
          <option value={String(now - 24 * 3600_000)}>{t("filter.last24h")}</option>
          <option value={String(now - 7 * 24 * 3600_000)}>{t("usage.range.7d")}</option>
        </select>
        <label className="flex items-center gap-1 text-ink-3">
          <input type="checkbox" checked={onlyErrors} onChange={(e) => setOnlyErrors(e.target.checked)} />
          {t("logs.onlyErrors")}
        </label>
      </FilterBar>

      {confirmPurge && (
        <ConfirmDialog
          open
          title={t("logs.purgeTitle")}
          irreversible
          onClose={() => setConfirmPurge(false)}
          onConfirm={() => purge.mutate()}
          confirmLabel={t("logs.purgeConfirm")}
          danger
        >
          {tf("logs.purgeBody", {
            risk: <Risk>{t("logs.purgeRisk")}</Risk>,
            n: rows.length,
          })}
        </ConfirmDialog>
      )}

      {/* mutation 失败提示：导出/清理/改级别原先失败时界面毫无反应 */}

      {/* 表头物理固定（用户 2026-11-20 两轮复核截图：th 上的 sticky 在 WKWebView 始终不生效，
          border-collapse / border-separate 都压不住——WebKit 表格单元 sticky 是历史缺陷）。
          不再依赖 sticky：表头 = 滚动区外的独立 table，表体在下方独立滚动；
          两表 table-fixed + 同一 colgroup 保证列对齐（macOS 悬浮滚动条不占宽，无错位）。 */}
      <Card className="flex min-h-0 flex-1 flex-col overflow-hidden p-0">
        <div className="shrink-0 border-b border-slate-800 bg-slate-900 text-ink-4">
          <table className="w-full table-fixed border-separate border-spacing-0 text-left font-mono text-xs">
            <colgroup>
              <col className="w-[84px]" />
              <col className="w-[48px]" />
              <col className="w-[150px]" />
              <col className="w-[130px]" />
              <col />
              <col />
            </colgroup>
            <thead>
              <tr>
                <SortTh label={t("logs.th.ts")} k="ts" sort={logSort.sort} onSort={logSort.toggle} className="px-2 py-1.5" />
                <SortTh label={t("logs.th.level")} k="level" sort={logSort.sort} onSort={logSort.toggle} className="px-2 py-1.5" />
                <th className="px-2 py-1.5">{t("logs.th.code")}</th>
                <SortTh label={t("logs.th.backend")} k="backend" sort={logSort.sort} onSort={logSort.toggle} className="px-2 py-1.5" />
                <th className="px-2 py-1.5">{t("logs.th.msg")}</th>
                <th className="px-2 py-1.5">{t("logs.th.extra")}</th>
              </tr>
            </thead>
          </table>
        </div>
        <div className="min-h-0 flex-1 overflow-auto">
        <table className="w-full table-fixed text-left font-mono text-xs">
          <colgroup>
            <col className="w-[84px]" />
            <col className="w-[48px]" />
            <col className="w-[150px]" />
            <col className="w-[130px]" />
            <col />
            <col />
          </colgroup>
          <tbody>
            {/* 读取失败要显示失败（可重试），不能渲染成「暂无日志」——两者必须能区分 */}
            {logs.isError && (
              <tr>
                <td colSpan={6} className="px-3 py-4">
                  {/* 表格单元里用 inline：块状红框套在卡片里就是「卡中卡」，
                      impeccable 报的 nested-cards 就是它；inline 一行带重试，同样说清失败了。 */}
                  <QueryError inline title={t("logs.loadFail")} error={logs.error} onRetry={() => logs.refetch()} />
                </td>
              </tr>
            )}
            {view.map((r) => (
              <Fragment key={r.id}>
              <TableRow
                expanded={openId === r.id}
                onClick={() => setOpenId(openId === r.id ? null : r.id)}
                className="border-t border-slate-800/60 align-top hover:bg-slate-800/30"
              >
                <td className="whitespace-nowrap px-2 py-1 text-ink-4">
                  {new Date(r.ts).toLocaleTimeString()}
                </td>
                <td className={`px-2 py-1 ${LEVEL_COLOR[r.level] ?? ""}`}>{r.level}</td>
                <td className="px-2 py-1">
                  <Badge>{r.code ?? "—"}</Badge>
                </td>
                <td className="px-2 py-1 text-ink-3">
                  {r.backend ?? "—"}
                  {r.model ? ` · ${r.model}` : ""}
                </td>
                <td className="px-2 py-1 text-ink-2">
                  {r.message}
                  {r.request_id && (
                    <span className="ml-2 text-ink-4">{r.request_id.slice(0, 8)}</span>
                  )}
                </td>
                <td className="px-2 py-1 text-ink-4">
                  {r.extra ? JSON.stringify(r.extra) : ""}
                </td>
              </TableRow>
              {openId === r.id && (
                <tr className="bg-slate-900/40">
                  <td colSpan={6} className="px-3 py-2 font-mono text-xs text-ink-3">
                    <div className="flex flex-wrap gap-3">
                      {r.request_id && (
                        <button
                          className="text-cyan-400 hover:underline"
                          onClick={(e) => {
                            e.stopPropagation();
                            navigator.clipboard.writeText(r.request_id!);
                          }}
                        >
                          {t("logs.copyReqId")}
                        </button>
                      )}
                      <span className="text-ink-4">ts={new Date(r.ts).toLocaleString()}</span>
                    </div>
                    {r.extra ? (
                      <pre className="mt-1 whitespace-pre-wrap text-ink-4">
                        {JSON.stringify(r.extra, null, 1)}
                      </pre>
                    ) : null}
                  </td>
                </tr>
              )}
              </Fragment>
            ))}
            {/* 空态只在「请求成功且没数据」时出现；失败走上方的错误行 */}
            {!logs.isError && rows.length === 0 && (filtered ? (
              <EmptyCell cols={6}>
                {t("logs.emptyFiltered")}
                <ClearFiltersButton onClick={clearFilters} className="ml-2" />
              </EmptyCell>
            ) : (
              <EmptyCell cols={6}>{t("logs.empty")}</EmptyCell>
            ))}
          </tbody>
        </table>
        </div>
      </Card>
    </div>
  );
}
