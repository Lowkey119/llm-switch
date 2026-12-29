import { useEffect } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useToast } from "../../components/Toast";
import { ipc } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";

/**
 * 日志页的数据面（2026-12-27 从 `pages/Logs.tsx` 拆出）：过滤载荷、实时 tail 订阅、
 * 三个按钮型动作。页面只留过滤控件、表格渲染与两个确认闸门。
 *
 * 拆的理由与后端页那次同源：这几块各自带着「改完之后要让谁失效」的账（导出、热改级别、
 * 清理），与页面怎么摆无关；而过滤载荷原先**查询与导出各拼一份**，靠人保持同步。
 */

/** 日志页当前的过滤条件（与 FilterBar 的控件一一对应）。 */
export interface LogFilters {
  level: string;
  text: string;
  onlyErrors: boolean;
  backend: string;
  model: string;
  keyName: string;
  /** 跨机事件按机器筛（机器 id；空串 = 不限）。 */
  machineId: string;
  /** 时间窗起点（毫秒时间戳）；null = 不限。 */
  from: number | null;
}

/**
 * 「当前过滤对后端意味着什么」的**唯一**定义。
 *
 * 原先 `logs_query` 与 `logs_export` 各手拼一份同样的载荷（只有 limit 不同：300 / 100000）。
 * 两份靠人同步的代价是：加一个过滤维度得改两处，漏一处就变成「筛出来的行和导出的行不是
 * 同一批」——这种偏差不报错、不留痕，没人会立刻发现。
 */
export function logFilterPayload(f: LogFilters, limit: number) {
  return {
    level: f.level || null,
    backend: f.backend || null,
    model: f.model || null,
    key_name: f.keyName || null,
    // 机器按 id 筛（不是名字）——机器改名后名字筛会漏掉改名前的行。
    // `machineId` 是字符串（下拉 option 的 value 只能是字符串），显式转 number：
    // 后端 `Option<i64>` 收 JSON number，传 `"7"` 会反序列化失败。
    machine_id: f.machineId === "" ? null : Number(f.machineId),
    text: f.text || null,
    only_errors: f.onlyErrors,
    // 时间窗起点：null 时传 null（后端 None = 不限），不传 0——0 会把全部历史滤掉。
    from: f.from,
    limit,
  };
}

/** 实时 tail：GUI 内 1s 合并推流，收到即刷新查询（单一数据源，不双轨维护）。 */
export function useLogTail(auto: boolean) {
  const qc = useQueryClient();
  useEffect(() => {
    if (!auto) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen("logs://tail", () => {
          if (!cancelled) qc.invalidateQueries({ queryKey: ["logs"] });
        }),
      )
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [auto, qc]);
}

/** 三个按钮型动作：导出 NDJSON / 热改级别 / 清理 24 小时前的旧行。 */
export function useLogActions(filters: LogFilters) {
  const qc = useQueryClient();
  const toast = useToast();

  const exportNdjson = useMutation({
    mutationFn: () => ipc<string>("logs_export", { input: logFilterPayload(filters, 100000) }),
    onSuccess: (nd) => {
      const blob = new Blob([nd], { type: "application/x-ndjson" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `llm-switch-logs-${new Date().toISOString().slice(0, 10)}.ndjson`;
      a.click();
      URL.revokeObjectURL(url);
    },
    onError: (e) => toast.err(ts("logs.exportFail", { e: String(e) })),
  });

  const changeLevel = useMutation({
    mutationFn: (lv: string) => ipc("set_log_level", { level: lv }),
    onSuccess: () => {
      toast.ok(t("logs.levelUpdated"));
      qc.invalidateQueries({ queryKey: ["log-level"] });
    },
    onError: (e) => toast.err(ts("logs.levelFail", { e: String(e) })),
  });

  const purge = useMutation({
    mutationFn: () => ipc("logs_purge", { beforeTs: Date.now() - 24 * 3600 * 1000 }),
    onSuccess: () => {
      toast.ok(t("logs.purgedOk"));
      qc.invalidateQueries({ queryKey: ["logs"] });
      // 清理会删掉老后端 / 老模型的行，过滤下拉的选项要跟着缩
      qc.invalidateQueries({ queryKey: ["log-facets"] });
    },
    onError: (e) => toast.err(ts("logs.purgeFail", { e: String(e) })),
  });

  return { exportNdjson, changeLevel, purge };
}
