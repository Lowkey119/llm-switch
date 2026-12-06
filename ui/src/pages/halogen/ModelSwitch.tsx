// 仅 halogen：Flash-Next ↔ Qwen3.8-27B ↔ Qwen4-35B-A3B 三选一。写 halogen.env 后重启生效；
// 键的白名单与写盘在 102 的 hal_env.py，这里只发值，不拼远端命令。
// 为什么是四个键而不是两个：Qwen4-35B-A3B 这一版没有视觉塔（entrypoint 在 TOWER≠0 时
// 直接 exit 1），且它自带的 tokenizer 与 Flash-Next 的不是同一份，必须各自指对。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ConfirmDialog, Risk } from "../../components/ConfirmDialog";
import { useToast } from "../../components/Toast";
import { fieldCls } from "../../components/ui";
import { ipc, type HalEnv, type HalOp } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";

const TOK_FLASH = "/models/tokenizer";
const TOK_QWEN4 = "/models/tokenizer-qwen4";

/** 一档模型 = 切换时要一起写进 halogen.env 的那几个键。 */
type Model = { ck: string; id: string; tower: string; tok: string; label: string };
const MODELS: Model[] = [
  { ck: "", id: "qwen3.8-flash-next", tower: "1", tok: TOK_FLASH, label: "hl.modelFlash" },
  { ck: "/models/qwen38-27b-ht4.hgn", id: "halogen-qwen3.8-27b", tower: "1", tok: TOK_FLASH, label: "hl.model27b" },
  { ck: "/models/qwen4-35b-a3b-ht4.hgn", id: "halogen-qwen4-35b-a3b", tower: "0", tok: TOK_QWEN4, label: "hl.modelQwen4" },
];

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
  // shortcut: 手写自定义 checkpoint 路径时三档都对不上，一律显示 Flash-Next；要改就重选一次。
  const cur = Math.max(
    0,
    MODELS.findIndex((m) => m.ck === (env.data?.values?.HALOGEN_CHECKPOINT ?? "")),
  );

  const save = useMutation({
    mutationFn: async (to: Model) => {
      const w = await ipc<HalOp>("halctl_env_save", {
        ch,
        values: {
          HALOGEN_CHECKPOINT: to.ck,
          HALOGEN_MODEL_ID: to.id,
          HALOGEN_VISION_TOWER: to.tower,
          HALOGEN_TOKENIZER: to.tok,
        },
      });
      if (!w.ok) throw new Error(w.output || t("hl.modelSwitchFailRaw"));
      const r = await ipc<HalOp>("halctl_control", { ch, action: "restart" });
      if (!r.ok) throw new Error(r.output || t("hl.modelSwitchFailRaw"));
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["hal", ch] });
      toast.ok(t("hl.modelSwitchDone"));
    },
    onError: (e) => toast.err(ts("hl.modelSwitchFail", { e: String(e) })),
    onSettled: () => setAsk(null),
  });

  const target = ask == null ? null : MODELS[ask];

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
              <option key={m.id} value={i}>
                {t(m.label)}
              </option>
            ))}
          </select>
        </label>
        {save.isPending && (
          <span className="text-xs text-[var(--sem-busy-text)]">{t("hl.modelSwitchBusy")}</span>
        )}
      </div>
      <ConfirmDialog
        open={target != null}
        title={t("hl.modelSwitchTitle")}
        danger
        confirmLabel={t("common.confirm")}
        onClose={() => setAsk(null)}
        onConfirm={() => target && save.mutate(target)}
      >
        {target &&
          ts("hl.modelSwitchBody", { from: t(MODELS[cur].label), to: t(target.label) })}
        <br />
        <Risk>{t("hl.modelSwitchRisk")}</Risk>
        {target?.tower === "0" && (
          <>
            <br />
            <Risk>{t("hl.modelQwen4NoVision")}</Risk>
          </>
        )}
      </ConfirmDialog>
    </>
  );
}