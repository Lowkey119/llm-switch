// 仅 halogen：Flash-Next ↔ Qwen3.8-27B ↔ Qwen4-35B-A3B ↔ Qwen4-unlist（去审查版）四选一。
// 每个模型有自己的参数槽（102 上的固定名预设）：切走前先保存当前槽，
// 切到目标时应用其槽（参数 + 模型键一起写 + 重启），不再串用上一档参数。
// 键的白名单与写盘在 102 的 hal_env.py，这里只发值，不拼远端命令。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ConfirmDialog, Risk } from "../../components/ConfirmDialog";
import { useToast } from "../../components/Toast";
import { fieldCls } from "../../components/ui";
import { ipc, type HalEnv, type HalOp } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";
import { MODELS, presetName } from "./models";
import { afterModelSwitch } from "./switchResult";

const LABELS = ["hl.modelFlash", "hl.model27b", "hl.modelQwen4", "hl.modelQwen4Unlist"];

export function ModelSwitch({ ch }: { ch: string }) {
  const qc = useQueryClient();
  const toast = useToast();
  // 存的是待切到哪一档的下标；null = 弹窗关着。
  const [ask, setAsk] = useState<number | null>(null);
  // 与参数面板共用同一份 env 查询：任一侧保存后 invalidate 都会让这里回读到磁盘真值。
  const env = useQuery({
    queryKey: ["hal", ch, "env"],
    queryFn: () => ipc<HalEnv>("halctl_env", { ch }),
  });
  // ck 对号：手写自定义 checkpoint（不对任何一档）时不再回落 Flash-Next——
  // 回落会让快照把当前实况写进「模型·Flash-Next」全量表，造成跨档污染
  // （双代理报告 D4）。报告倾向「禁切换」，但下拉停用就选不了档，会死锁；
  // 改为：仍可选档，弹窗正文如实显示当前 ck（不是档位名），用户确认后才切。
  const ck = env.data?.values?.HALOGEN_CHECKPOINT ?? "";
  const matched = MODELS.findIndex((m) => m.ck === ck);
  const cur = matched >= 0 ? matched : 0;
  const offProfile = matched < 0;

  const save = useMutation({
    mutationFn: async (to: number) => {
      const udev = env.data?.values ?? {};
      // ck 不对档时「当前档」不存在：快照槽仍记在显示档（Flash-Next）名下，但模型三键
      // 如实取当前 env 真值——用 Flash-Next 的模型键冒充正是跨档污染的根（报告 D4）。
      const from = MODELS[cur];
      const values = {
        ...udev,
        HALOGEN_CHECKPOINT: ck || from.ck,
        HALOGEN_MODEL_ID: udev.HALOGEN_MODEL_ID ?? from.modelId,
        HALOGEN_TOKENIZER: udev.HALOGEN_TOKENIZER ?? from.tokenizer,
        HALOGEN_VISION_TOWER: udev.HALOGEN_VISION_TOWER ?? "1",
      };
      const w = await ipc<HalOp>("halctl_env_preset_save", {
        ch,
        name: presetName(from),
        values,
      });
      if (!w.ok) throw new Error(w.output || t("hl.modelSwitchFailRaw"));
      // 再整体套用目标槽：preset-apply 写参数、写模型键、重启，一次往返完成切换。
      const r = await ipc<HalOp>("halctl_env_preset_apply", {
        ch,
        name: presetName(MODELS[to]),
      });
      if (!r.ok) throw new Error(r.output || t("hl.modelSwitchFailRaw"));
      return r;
    },
    // 收尾统一走 switchResult（与参数面板「套用预设」共用一份，别各写一套）。
    onSuccess: (r) => afterModelSwitch(qc, toast, ch, r),
    onError: (e) => toast.err(ts("hl.modelSwitchFail", { e: String(e) })),
    onSettled: () => setAsk(null),
  });

  const target = ask;

  return (
    <>
      <div className="flex items-center gap-2">
        <label className="flex items-center gap-2">
          <span className="text-xs text-ink-3">{t("hl.modelLabel")}</span>
          <select
            className={fieldCls}
            value={cur}
            disabled={save.isPending || !env.data}
            onChange={(e) => {
              const to = Number(e.target.value);
              if (to !== cur) setAsk(to);
            }}
          >
            {MODELS.map((m, i) => (
              <option key={m.modelId} value={i}>
                {t(LABELS[i])}
              </option>
            ))}
          </select>
        </label>
        {/* ck 不对档：给一句「未对档」+ 真实 ck 悬浮可读（状态不得只靠颜色，也不许静默回落）。
            ck 值不在正文里：工具条只有一行宽，长 ck 裸 truncate 会吞字（AGENTS §六），
            而原生 title 在 WKWebView 里根本不渲染——读回唯一活路是 .tip + data-tip。
            完整 ck 另在切换确认弹窗正文如实给出（复核 N2）。 */}
        {offProfile && (
          <span className="tip shrink-0 font-mono text-xs text-ink-4" data-tip={ck}>
            {t("hl.modelOffProfile")}
          </span>
        )}
        {save.isPending && (
          <span className="text-xs text-[var(--sem-busy-text)]">{t("hl.modelSwitchBusy")}</span>
        )}
        <span className="text-xs text-ink-4">{t("hl.modelSlotHint")}</span>
      </div>
      <ConfirmDialog
        open={target != null}
        title={t("hl.modelSwitchTitle")}
        danger
        confirmLabel={t("common.confirm")}
        onClose={() => setAsk(null)}
        onConfirm={() => target != null && save.mutate(target)}
      >
        {target && (offProfile
          ? ts("hl.modelSwitchBodyOff", { ck, to: t(LABELS[target]) })
          : ts("hl.modelSwitchBody", { from: t(LABELS[cur]), to: t(LABELS[target]) }))}
        <br />
        <Risk>{t("hl.modelSwitchRisk")}</Risk>
      </ConfirmDialog>
    </>
  );
}