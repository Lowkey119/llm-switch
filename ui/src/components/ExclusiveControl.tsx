// 后端互斥属性开关（计划 2026-12-28-跨机代理接管与同步 D2）。
// 互斥 = 该后端同时只暴露一个模型（模型行出现切档开关，暴露位即切档器）。
// halogen/gufo 是同机同端口引擎（显存只够一家），互斥锁死恒开——展示锁死态、不发写请求；
// 其余引擎（mlx-serve 这类「当前只加载一个模型」的）由用户手动开，将来并挂多模型时关掉即回并列形态。
import { useState } from "react";
import { useToast } from "./Toast";
import { Toggle } from "./ui";
import { isExclusiveLocked, isBackendExclusive } from "../lib/engine";
import { ipc, type BackendRow } from "../lib/ipc";
import { t, ts } from "../lib/i18n";

export function ExclusiveControl({ b, onChanged }: { b: BackendRow; onChanged: () => void }) {
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const locked = isExclusiveLocked(b.engine);
  const on = isBackendExclusive(b);

  const apply = async (next: boolean) => {
    setBusy(true);
    try {
      await ipc("set_backend_exclusive", { name: b.name, exclusive: next ? 1 : 0 });
      toast.ok(t(next ? "row.exclusiveOn" : "row.exclusiveOff"));
      onChanged();
    } catch (e) {
      toast.err(ts("row.exclusiveFail", { e: String(e) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <span
      className={`tip inline-flex items-center gap-1 ${busy ? "pointer-events-none" : ""}`}
      data-tip={locked ? t("row.exclusiveLockedTip") : t("row.exclusiveTip")}
      aria-disabled={busy || undefined}
    >
      <Toggle
        label={t("row.exclusiveAria")}
        checked={locked ? true : on}
        disabled={locked || busy}
        onChange={(v) => void apply(v)}
      />
      <span className="text-2xs text-ink-4">{t("row.exclusiveLabel")}</span>
    </span>
  );
}
