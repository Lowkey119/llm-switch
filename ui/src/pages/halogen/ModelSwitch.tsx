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
  // shortcut: 手写自定义 checkpoint 路径时哪档都对不上，一律显示 Flash-Next；要改就重选一次。
  const cur = Math.max(
    0,
    MODELS.findIndex((m) => m.ck === (env.data?.values?.HALOGEN_CHECKPOINT ?? "")),
  );

  const save = useMutation({
    mutationFn: async (to: number) => {
      const udev = env.data?.values ?? {};
      const from = MODELS[cur];
      // 先存当前槽：切走前把这一档正在用的参数完整快照下来。
      // 模型键用已验证的本地真值兜底——手写 checkpoint 时远端 ID 可能对不上档位。
      const values = {
        ...udev,
        HALOGEN_CHECKPOINT: from.ck,
        HALOGEN_MODEL_ID: from.modelId,
        HALOGEN_TOKENIZER: from.tokenizer,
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
        {target &&
          ts("hl.modelSwitchBody", { from: t(LABELS[cur]), to: t(LABELS[target]) })}
        <br />
        <Risk>{t("hl.modelSwitchRisk")}</Risk>
      </ConfirmDialog>
    </>
  );
}