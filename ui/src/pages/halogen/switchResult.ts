// 切档结果的后处理（`halctl_env_preset_apply` 的收尾），**两处消费同一份**：
// 模型下拉（ModelSwitch）与参数面板「套用预设」（HalogenParams）走的是同一条 IPC，
// 语义都是「换了模型键 = 也是切档」。早先只有 ModelSwitch 消费对齐告警，
// 参数面板那条门把告警丢了、后端页缓存也不刷（乙审 P2-a）——收在这里就不可能再漏。
import type { QueryClient } from "@tanstack/react-query";
import type { ToastApi } from "../../components/Toast";
import type { HalOp } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";

/** 切档成功后端会顺手把模型清单对齐（走 ⟳ 同一条链），这里只负责让界面跟上并如实报。 */
export function afterModelSwitch(qc: QueryClient, toast: ToastApi, ch: string, r: HalOp) {
  qc.invalidateQueries({ queryKey: ["hal", ch] });
  // 后端已改库，前端不失效缓存就仍显旧清单（实报 bug 的前半截）。
  // 集合与 Backends.tsx 的 refreshAll 对齐，model-metrics 一并刷。
  for (const k of ["backends", "model-meta", "matrix", "params", "model-metrics"]) {
    qc.invalidateQueries({ queryKey: [k] });
  }
  // 没对齐必须说出来，不得跟成功长得一模一样（AGENTS §六）。
  const warn = r.align_warnings?.[0];
  if (warn) {
    toast.err(ts("hl.alignWarn", { backend: warn.backend, why: warn.why }));
    return;
  }
  // 只在真写过接管配置时才提重启；一个都没写时不提（不造不存在的事实）。
  toast.ok(
    (r.resynced ?? 0) > 0
      ? ts("hl.modelSwitchDoneResync")
      : t("hl.modelSwitchDone"),
  );
}
