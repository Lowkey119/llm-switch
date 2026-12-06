// 遥控器快捷键与鼠标设置（用户 2026-11-28 拍板）：三个可自定义全局快捷键 +
// 鼠标基础移动步长 + 快速面板自动隐藏秒数。入口在遥控器页标题行的设置按钮，
// 与全局设置页区分开。快捷键直接用 tauri accelerator 串（如 Alt+Shift+M），
// 回车/失焦即提交；后端只解绑被改的那一键，不互相清。
// 每个快捷键旁的「绑定」按钮：进入映射区绑定待命态（下方整体闪烁），点任意槽位格
// 即把该快捷键动作绑到该键·该槽（占用则确认替换），写入哪张表由映射卡头的写模式开关决定。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button, FieldLabel, inputCls } from "../../components/ui";
import { useToast } from "../../components/Toast";
import { ipc } from "../../lib/ipc";
import { t } from "../../lib/i18n";

interface HotkeyFieldProps {
  label: string;
  hint: string;
  queryKey: string;
  getCmd: string;
  setCmd: string;
  /** 绑定动作的固定名（有则覆盖、无则新建）。给了才显示「绑定」按钮。 */
  bindName?: string;
  /** 点「绑定」后进入待命态：把 {name, accelerator} 交给映射区处理。 */
  onBind?: (name: string, accelerator: string) => void;
}

function HotkeyField({ label, hint, queryKey, getCmd, setCmd, bindName, onBind }: HotkeyFieldProps) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: [queryKey], queryFn: () => ipc<string>(getCmd) });
  const [draft, setDraft] = useState<string | null>(null);
  const set = useMutation({
    mutationFn: (v: string) => ipc<string>(setCmd, { accelerator: v }),
    onSuccess: () => {
      setDraft(null);
      void qc.invalidateQueries({ queryKey: [queryKey] });
      toast.ok(t("set.savedHot"));
    },
    onError: (e) => toast.err(String(e)),
  });
  const value = draft ?? q.data ?? "";
  const commit = () => {
    const v = value.trim();
    if (!v || v === q.data) return setDraft(null);
    set.mutate(v);
  };
  return (
    <FieldLabel label={label} hint={hint}>
      <div className="flex min-w-0 items-center gap-1.5">
        <input
          className={`${inputCls} min-w-0 flex-1`}
          value={value}
          aria-label={label}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            }
            if (e.key === "Escape") setDraft(null);
          }}
        />
        {bindName && (
          <Button size="sm" onClick={() => onBind?.(bindName, value)}>
            {t("set.bindToKey")}
          </Button>
        )}
      </div>
    </FieldLabel>
  );
}

export function RemoteHotkeysFields({ onBind }: { onBind?: (name: string, accelerator: string) => void }) {
  const qc = useQueryClient();
  const toast = useToast();
  const stepQ = useQuery({ queryKey: ["remote-mouse-step"], queryFn: () => ipc<number>("remote_mouse_step_get") });
  const setStep = useMutation({
    mutationFn: (step: number) => ipc("remote_mouse_step_set", { step }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["remote-mouse-step"] }),
    onError: (e) => toast.err(String(e)),
  });
  const autoHideQ = useQuery({ queryKey: ["prompt-autohide"], queryFn: () => ipc<number>("prompt_autohide_get") });
  const setAutoHide = useMutation({
    mutationFn: (seconds: number) => ipc("prompt_autohide_set", { seconds }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["prompt-autohide"] }),
    onError: (e) => toast.err(String(e)),
  });

  return (
    <div className="form-grid gap-3 text-sm">
      <HotkeyField
        label={t("set.promptHotkey")}
        hint={t("set.promptHotkeyTip")}
        queryKey="prompt-hotkey"
        getCmd="prompt_hotkey_get"
        setCmd="prompt_hotkey_set"
        bindName={t("set.actNamePanel")}
        onBind={onBind}
      />
      <HotkeyField
        label={t("set.mouseHotkey")}
        hint={t("set.mouseHotkeyTip")}
        queryKey="prompt-mouse-hotkey"
        getCmd="prompt_mouse_hotkey_get"
        setCmd="prompt_mouse_hotkey_set"
        bindName={t("set.actNameMouse")}
        onBind={onBind}
      />
      <HotkeyField
        label={t("set.targetHotkey")}
        hint={t("set.targetHotkeyTip")}
        queryKey="prompt-target-hotkey"
        getCmd="prompt_target_hotkey_get"
        setCmd="prompt_target_hotkey_set"
        bindName={t("set.actNameTarget")}
        onBind={onBind}
      />
      <FieldLabel label={t("set.mouseStep")} hint={t("set.mouseStepTip")}>
        <input
          className={inputCls}
          type="number"
          min={1}
          max={100}
          value={stepQ.data ?? 10}
          aria-label={t("set.mouseStep")}
          onChange={(e) =>
            setStep.mutate(Math.min(100, Math.max(1, Number(e.target.value) || 10)))
          }
        />
      </FieldLabel>
      <FieldLabel label={t("remote.autoHide")} hint={t("remote.autoHideTip")}>
        <input
          className={inputCls}
          type="number"
          min={0}
          max={300}
          value={autoHideQ.data ?? 10}
          aria-label={t("remote.autoHide")}
          onChange={(e) =>
            setAutoHide.mutate(Math.min(300, Math.max(0, Number(e.target.value) || 0)))
          }
        />
      </FieldLabel>
    </div>
  );
}
