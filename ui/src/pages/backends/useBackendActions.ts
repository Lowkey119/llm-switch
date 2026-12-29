import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useToast } from "../../components/Toast";
import { t, ts } from "../../lib/i18n";
import { ipc, type BackendInput, type BackendRow, type DeleteOutcome } from "../../lib/ipc";
import { useInvalidateConsoleProbes } from "../console/useConsoleProbes";

/**
 * 后端页的**写路径**收口（2026-12-27 从 `pages/Backends.tsx` 拆出，行为逐字未变）。
 *
 * 为什么拆：那个文件同时装着查询编排、四条写路径、页签分流与四个对话框，481 行里
 * 最容易被改错的是写路径——它们各自带着一串「改完之后要让谁失效」的账（复核 R1），
 * 与页面怎么摆没有任何关系。搬进钩子后，页面只管状态与渲染，写路径的账只有一份。
 *
 * 拆出去的东西一件没动：失效清单、toast 文案、`also_disabled` 的如实转述、
 * 探活「过了但没扫出来」与「连不上」分开报、掩码占位符永不写回。
 */
export function useBackendActions(opts: {
  /** 后端被删掉后回调：页面负责把**按 id 记的展开态**一起作废（钩子不碰页面状态）。
   *  不清会留下幽灵展开键——下次同 id 的新后端一进来就是展开的。 */
  onRemoved: (name: string) => void;
}) {
  const qc = useQueryClient();
  const toast = useToast();
  // 复核 R1：本页**任何改地址/增删后端的写路径**都必须失效探测缓存，否则用户照
  // 控制台空态的指示来这儿填对「控制台地址」、切回去标签照旧是藏的（TTL 60s 内不重探），
  // 就是「修好了但没生效」那类会被当回归报回来的形态。失效函数只此一份（铁律 3）。
  const invalidateProbes = useInvalidateConsoleProbes();

  // 改后端清单的写路径统一收口：列表之外还要带上控制台可用性探测缓存（复核 R1）。
  // 「后端清单变了」与「入口地址变了」是同一件事的两面——探测按后端 id 索引，
  // 清单一动，旧结论就可能指向一个已经不存在的入口。
  const refresh = () => {
    qc.invalidateQueries({ queryKey: ["backends"] });
    invalidateProbes();
  };
  const refreshAll = () => {
    refresh();
    qc.invalidateQueries({ queryKey: ["params"] });
    qc.invalidateQueries({ queryKey: ["matrix"] });
    qc.invalidateQueries({ queryKey: ["model-metrics"] });
  };

  const toggleMut = useMutation({
    mutationFn: (v: { name: string; enabled: boolean }) =>
      ipc<{ changed: boolean; also_disabled: string[] }>("set_backend_enabled", {
        name: v.name,
        enabled: v.enabled,
      }),
    onSuccess: (r, v) => {
      // halogen 与 gufo 同端口互斥（内存只够一家）：开一家后端会顺手关另一家，
      // 动了谁必须说清，不然用户以为开关坏了。
      if (r.also_disabled.length) {
        toast.ok(
          ts("bk.toast.mutualDisabled", { name: v.name, others: r.also_disabled.join("、") }),
        );
      }
      refresh();
    },
    onError: (e) => toast.err(ts("bk.toast.toggleFail", { e: String(e) })),
  });

  // ⟳ = 探活 + 重扫上游模型清单（diff 合并）。二次确认在 UI 把关，真操作走这里。
  const refreshBe = useMutation({
    mutationFn: (name: string) =>
      ipc<{
        healthy: boolean;
        /** 探活过了、但上游模型列表扫不出来（本地清单原样保留）。 */
        scan_failed: boolean;
        latency_ms: number;
        error: string | null;
        added: string[];
        removed: string[];
        kept: number;
      }>("refresh_backend", { name }),
    onSuccess: (r) => {
      refreshAll();
      if (!r.healthy) {
        toast.err(ts("bk.toast.probeFail", { e: r.error ?? t("bk.unknownReason") }));
      } else if (r.scan_failed) {
        // 探活过了、扫描没过：别再笼统报「刷新失败」，否则会被读成「后端连不上」。
        toast.err(
          ts("bk.toast.probeScanFail", {
            ms: r.latency_ms,
            e: r.error ?? t("bk.unknownReason"),
          }),
        );
      } else {
        toast.ok(
          ts("bk.toast.probeOk", {
            ms: r.latency_ms,
            added: r.added.length,
            removed: r.removed.length,
            kept: r.kept,
          }),
        );
      }
    },
    onError: (e) => toast.err(ts("bk.toast.refreshFail", { e: String(e) })),
  });

  // 删除后端：连带清掉它独占的参数覆盖与全局声明，服务端回报清了几条，这里如实转述。
  const deleteMut = useMutation({
    mutationFn: (name: string) => ipc<DeleteOutcome>("delete_backend", { name }),
    onSuccess: (r, name) => {
      opts.onRemoved(name);
      refreshAll();
      toast.ok(
        r.dropped_params || r.dropped_meta
          ? ts("bk.toast.deletedWith", {
              base: ts("bk.toast.deleted", { name }),
              params: r.dropped_params,
              meta: r.dropped_meta,
            })
          : ts("bk.toast.deleted", { name }),
      );
    },
    onError: (e) => toast.err(ts("bk.toast.deleteFail", { e: String(e) })),
  });

  // url / key 原位编辑：保存即 upsert（key 的掩码占位符永不写回）。
  const inlineSave = useMutation({
    mutationFn: (v: { row: BackendRow; field: "url" | "key"; value: string }) => {
      const seed = seedFrom(v.row);
      const input: BackendInput =
        v.field === "url"
          ? { ...seed, base_url: v.value.replace(/\/+$/, "") }
          : { ...seed, api_key: v.value };
      // 原位编辑是「改这一行」：带上原名，后端才认作更新而不是撞名新增。
      return ipc("upsert_backend", { input: { ...input, original_name: v.row.name } });
    },
    onSuccess: (_r, v) => {
      toast.ok(v.field === "url" ? t("bk.toast.urlSaved") : t("bk.toast.keySaved"));
      refreshAll();
    },
    onError: (e) => toast.err(ts("bk.toast.saveFail", { e: String(e) })),
  });

  return { refresh, refreshAll, toggleMut, refreshBe, deleteMut, inlineSave };
}

/** 行内编辑要把整行回填成 BackendInput（upsert 是全量语义）。 */
function seedFrom(row: BackendRow): BackendInput {
  return {
    ...row,
    api_key: row.api_key ?? "",
    webui_password: row.webui_password ?? "",
    models: [...row.models],
  };
}
