// 网关钥匙管理卡（计划 2026-12-09-网关客户端自定义钥匙 片②）：给外部设备签发/改名/
// 暂停/恢复/吊销钥匙。口径（myplan 八决策）：钥匙与全局令牌等价进门；完整明文只在
// 创建成功那一刻显示一次，列表恒脱敏；「复制」经 gateway_keys_secret 按需取出直达
// 剪贴板、不在屏幕渲染；吊销走二次确认 + 不可逆标注。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge, Button, Card, CardHead, IconButton, fieldCls } from "../../components/ui";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { CopyButton } from "../../components/CopyButton";
import { InlineEdit } from "../../components/InlineEdit";
import { QueryError } from "../../components/QueryError";
import { useToast } from "../../components/Toast";
import { IconCopy, IconLock, IconPlus, IconTrash } from "../../components/icons";
import { ipc } from "../../lib/ipc";
import { IS_TAU } from "../../lib/env";
import { copyText } from "../../lib/clipboard";
import { t, ts } from "../../lib/i18n";

interface GatewayKeyView {
  id: number;
  name: string;
  key_masked: string;
  enabled: boolean;
  created_at: number;
  last_used_at: number | null;
}

/** 时间显示到分：本地工具看的多是近期记录，年份不占行宽。 */
function fmtWhen(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function GatewayKeysCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [customKey, setCustomKey] = useState("");
  // 一次性明文横幅：只在创建成功后存在，点「已保存」即清除——此后界面只剩脱敏值。
  const [secretOnce, setSecretOnce] = useState<{ name: string; value: string } | null>(null);
  const [revoking, setRevoking] = useState<GatewayKeyView | null>(null);

  const keysQ = useQuery({
    queryKey: ["gateway-keys"],
    queryFn: () => ipc<{ items: GatewayKeyView[]; max: number }>("gateway_keys_list"),
  });

  const fail = (e: unknown) => toast.err(ts("gk.opFail", { e: String(e) }));
  const invalidate = () => qc.invalidateQueries({ queryKey: ["gateway-keys"] });

  const create = useMutation({
    mutationFn: () =>
      ipc<{ item: GatewayKeyView; secret: string }>("gateway_keys_create", {
        input: { name: name.trim(), key: customKey.trim() || null },
      }),
    onSuccess: (r) => {
      setSecretOnce({ name: r.item.name, value: r.secret });
      setCreating(false);
      setName("");
      setCustomKey("");
      invalidate();
    },
    onError: fail,
  });

  const rename = useMutation({
    mutationFn: (v: { id: number; name: string }) =>
      ipc("gateway_keys_rename", { id: v.id, name: v.name }),
    onSuccess: invalidate,
    onError: fail,
  });

  const toggle = useMutation({
    mutationFn: (v: { id: number; enabled: boolean }) =>
      ipc("gateway_keys_set_enabled", { id: v.id, enabled: v.enabled }),
    onSuccess: invalidate,
    onError: fail,
  });

  const remove = useMutation({
    mutationFn: (id: number) => ipc("gateway_keys_delete", { id }),
    onSuccess: invalidate,
    onError: fail,
  });

  // 复制完整钥匙：按需取出 → 直达剪贴板，屏幕全程不渲染明文。
  // 失败提示不复用 cb.copied（那条会把文本正文带进 toast，等于明文上屏）。
  const copyFull = async (k: GatewayKeyView) => {
    try {
      const secret = await ipc<string>("gateway_keys_secret", { id: k.id });
      const ok = await copyText(secret);
      if (ok) toast.ok(t("gk.copiedFull"));
      else toast.err(t("cb.fail"));
    } catch (e) {
      fail(e);
    }
  };

  const items = keysQ.data?.items ?? [];
  const atMax = items.length >= (keysQ.data?.max ?? 20);

  return (
    <Card>
      <CardHead icon={IconLock} title={t("gk.title")}>
        <Button
          size="sm"
          disabled={atMax || create.isPending}
          title={atMax ? t("gk.maxTip") : undefined}
          onClick={() => setCreating((v) => !v)}
        >
          <span className="inline-flex items-center gap-1">
            <IconPlus width={11} height={11} />
            {t("gk.create")}
          </span>
        </Button>
      </CardHead>
      <p className="mb-2 text-sm leading-relaxed text-ink-4">{t("gk.desc")}</p>

      {secretOnce && (
        <div
          role="status"
          className="mb-2 rounded-md border border-cyan-500/40 bg-cyan-500/10 p-2.5 text-sm"
        >
          <p className="font-medium text-ink-1">{t("gk.secretTitle")}</p>
          <p className="mt-0.5 text-ink-3">{t("gk.secretBody")}</p>
          <div className="mt-1.5 flex items-start gap-2">
            <code className="min-w-0 break-all font-mono text-ink-1">{secretOnce.value}</code>
            <CopyButton
              text={secretOnce.value}
              label={t("gk.copySecretTip")}
              className="mt-0.5 shrink-0"
            />
          </div>
          <div className="mt-2">
            <Button size="xs" onClick={() => setSecretOnce(null)}>
              {t("gk.secretDone")}
            </Button>
          </div>
        </div>
      )}

      {creating && (
        <div className="mb-2 space-y-1.5 border-t border-slate-800/60 pt-2">
          <div className="flex flex-wrap items-center gap-2">
            <input
              className={`${fieldCls} max-w-52`}
              value={name}
              placeholder={t("gk.namePh")}
              aria-label={t("gk.namePh")}
              onChange={(e) => setName(e.target.value)}
            />
            <input
              className={`${fieldCls} max-w-72 font-mono`}
              value={customKey}
              placeholder={t("gk.customPh")}
              aria-label={t("gk.customPh")}
              onChange={(e) => setCustomKey(e.target.value)}
            />
            <Button
              size="sm"
              variant="primary"
              disabled={!name.trim() || create.isPending}
              onClick={() => create.mutate()}
            >
              {t("gk.createGo")}
            </Button>
            <Button size="sm" onClick={() => setCreating(false)}>
              {t("common.cancel")}
            </Button>
          </div>
          {create.isError && (
            <p className="text-2xs text-[var(--sem-danger-text)]">
              {ts("gk.createFail", { e: String(create.error) })}
            </p>
          )}
        </div>
      )}

      {keysQ.isError && (
        <QueryError title={t("gk.loadFail")} error={keysQ.error} onRetry={() => keysQ.refetch()} />
      )}
      {keysQ.isLoading && <p className="text-sm text-ink-4">{t("common.loading")}</p>}
      {!keysQ.isLoading && !keysQ.isError && items.length === 0 && (
        <p className="text-sm text-ink-4">{t("gk.empty")}</p>
      )}

      {items.map((k) => (
        <div
          key={k.id}
          className="group/row flex flex-wrap items-center gap-x-2 gap-y-1 border-t border-slate-800/60 py-1.5 text-sm"
        >
          <InlineEdit
            value={k.name}
            onSave={(next) => rename.mutate({ id: k.id, name: next })}
            validate={(next) => {
              if (!next.trim()) {
                toast.err(t("gk.nameRequired"));
                return "empty";
              }
              if ([...next].length > 40) {
                toast.err(t("gk.nameTooLong"));
                return "long";
              }
              return null;
            }}
            ariaLabel={t("gk.renameAria")}
            title={t("gk.renameAria")}
            className="max-w-44"
          />
          <code className="shrink-0 font-mono text-ink-3">{k.key_masked}</code>
          <Badge>{k.enabled ? t("gk.enabled") : t("gk.paused")}</Badge>
          <span className="text-ink-4">
            {ts("gk.created", { d: fmtWhen(k.created_at) })}
            {" · "}
            {k.last_used_at ? ts("gk.lastUsed", { d: fmtWhen(k.last_used_at) }) : t("gk.neverUsed")}
          </span>
          <span className="ml-auto flex shrink-0 items-center gap-1">
            <button
              type="button"
              onClick={() => toggle.mutate({ id: k.id, enabled: !k.enabled })}
              className="tip px-1 text-ink-4 transition-colors hover:text-ink-2"
              data-tip={k.enabled ? t("gk.pause") : t("gk.resume")}
            >
              {k.enabled ? t("gk.pause") : t("gk.resume")}
            </button>
            {/* 复制完整钥匙走 gateway_keys_secret（桌面剪贴板通道，刻意无 HTTP 路由——
                控制面不漏钥匙）；网页版隐藏此钮，明文只在创建响应出现一次。 */}
            {IS_TAU && (
              <IconButton title={t("gk.copyFullTip")} onClick={() => copyFull(k)}>
                <IconCopy width={13} height={13} />
              </IconButton>
            )}
            <IconButton title={t("gk.revoke")} tone="danger" onClick={() => setRevoking(k)}>
              <IconTrash width={13} height={13} />
            </IconButton>
          </span>
        </div>
      ))}

      {revoking && (
        <ConfirmDialog
          open
          title={ts("gk.revokeTitle", { name: revoking.name })}
          onClose={() => setRevoking(null)}
          onConfirm={() => remove.mutate(revoking.id)}
          confirmLabel={t("gk.revokeConfirm")}
          danger
          irreversible
        >
          {t("gk.revokeBody")}
        </ConfirmDialog>
      )}
    </Card>
  );
}
