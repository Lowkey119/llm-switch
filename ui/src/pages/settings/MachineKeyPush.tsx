// 一次性密码推公钥（计划 2026-12-29-跨机发现与免密引导 功能 2/3 / 决策 2·4·5）。
//
// 三条硬纪律在 UI 层的体现：
// 1. 密码框旁一行明示「仅内存、不落盘、不入日志」——如实讲、不粉饰（决策 2）；
// 2. 推送成功以「只许密钥回连验证通过」为准，不拿「命令跑完了」当成功；
// 3. 撤销是后悔药：免密是持久授权，必须自带收回手段（决策 5）。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge, Button, FieldLabel, fieldCls } from "../../components/ui";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { useToast } from "../../components/Toast";
import { copyText } from "../../lib/clipboard";
import { ipc } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";

/** 本机一把可用公钥（后端 machine_keys_local 的条目）。 */
interface LocalKey {
  path: string;
  fingerprint: string;
  /** 公钥内容（手工拷钥退路直接复制；公钥本就公开）。 */
  content: string;
}

/** 记账一行（后端 machine_key_ledger 的条目）。 */
interface LedgerEntry {
  machine_id: number;
  key_path: string;
  pubkey: string;
  fingerprint: string;
  pushed_at: number;
  /** 本机是否仍有该公钥文件（没了则撤销时无从摘起，如实标出）。 */
  present: boolean;
}

interface Props {
  machineId: number;
  machineName: string;
}

export function MachineKeyPush({ machineId, machineName }: Props) {
  const qc = useQueryClient();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [picked, setPicked] = useState("");
  const [password, setPassword] = useState("");
  // 撤销是「摘掉远端授权」——不可逆且改变访问面，配 ConfirmDialog（与删机器同闸门）。
  const [revoking, setRevoking] = useState<LedgerEntry | null>(null);
  // 手工拷钥退路（功能 5）：一个 state 管「面板开不开」——失败自动置真，按钮做取反。
  // 原先拆成 `failed` + `showManual` 两份，失败自动展开时 `showManual` 仍是 false，
  // 按钮标签还写着「手工拷钥」而面板已经开着，再点一下反而是**关**（用户以为在开）。
  const [manual, setManual] = useState(false);

  // `localQ` 按面板展开态门控：本机公钥与机器无关（每用户一份），不门控的话
  // N 台机器就是 N 次拉取，而 `local_pubkey_items` 每把钥匙要 spawn 一次
  // `ssh-keygen`——机器数正是这功能的 growth axis，浪费随功能成功而放大。
  // `ledgerQ` **不门控**：台账徽章与撤销入口是常驻可见的（免密是持久授权，
  // 后悔药不该藏在折叠里），折叠了就没法一眼看出哪台已推过。
  const localQ = useQuery({
    queryKey: ["machine-keys-local"],
    queryFn: () => ipc<{ items: LocalKey[] }>("machine_keys_local"),
    enabled: open,
    staleTime: 60_000,
  });
  const ledgerQ = useQuery({
    queryKey: ["machine-key-ledger", machineId],
    queryFn: () => ipc<{ items: LedgerEntry[] }>("machine_key_ledger", { id: machineId }),
    staleTime: 30_000,
  });

  const fail = (e: unknown) => toast.err(ts("mc.opFail", { e: String(e) }));

  const push = useMutation({
    mutationFn: () =>
      ipc<{
        outcome: {
          verified: boolean;
          fingerprint: string;
          reason: { code: string; detail: string | null } | null;
        };
      }>(
        "machine_key_push",
        { id: machineId, path: picked, password },
      ),
    onSuccess: (r) => {
      // 密码用完即弃：界面状态里不留（后端也不留——仅内存、不入日志）。
      setPassword("");
      if (r.outcome.verified) {
        toast.ok(t("mc.keyPushOk"));
        // 成功即清失败痕迹：否则下次开面板还摊着上次的退路块。
        setManual(false);
        setOpen(false);
      } else {
        // 后端只回稳定码，文案在这里查（i18n 铁律：不在后端硬编码中文）。
        const code = r.outcome.reason?.code ?? "unknown";
        const detail = r.outcome.reason?.detail;
        toast.err(
          detail ? `${t(`mc.keyFail.${code}`)} ${detail}` : t(`mc.keyFail.${code}`),
        );
        // 失败后把面板留在原地并展开手工指引——用户要能立刻看到退路。
        setManual(true);
      }
      qc.invalidateQueries({ queryKey: ["machine-key-ledger", machineId] });
    },
    onError: fail,
  });

  const revoke = useMutation({
    mutationFn: (path: string) => ipc("machine_key_revoke", { id: machineId, path }),
    onSuccess: () => {
      setRevoking(null);
      toast.ok(t("mc.keyRevoked"));
      qc.invalidateQueries({ queryKey: ["machine-key-ledger", machineId] });
    },
    // 失败也要收起确认框，否则框卡在那儿、用户以为还在等。
    onError: (e) => {
      setRevoking(null);
      fail(e);
    },
  });

  const items = localQ.data?.items ?? [];
  // 选中那把公钥的内容（手工拷钥用）。
  const pickedContent = items.find((k) => k.path === picked)?.content ?? "";
  const ledger = ledgerQ.data?.items ?? [];
  const ready = picked.trim() !== "" && password !== "";

  return (
    <div className="border-t border-slate-800/60 py-1.5">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          className="tip px-1 text-ink-4 transition-colors hover:text-ink-2"
          data-tip={t("mc.keyPushDesc")}
        >
          {t("mc.keyPush")}
        </button>
        {revoking && (
        <ConfirmDialog
          open
          title={ts("mc.keyRevokeTitle", { name: machineName })}
          onClose={() => setRevoking(null)}
          onConfirm={() => revoke.mutate(revoking.key_path)}
          confirmLabel={t("mc.keyRevokeConfirm")}
          danger
          irreversible
        >
          {t("mc.keyRevokeBody")}
        </ConfirmDialog>
      )}

      {ledger.length > 0 && (
          <Badge>
            {t("mc.keyLedger")} {ledger.length}
          </Badge>
        )}
      </div>

      {open && (
        <div className="mt-1.5 space-y-1.5">
          <p className="text-2xs font-medium text-ink-3">
            {ts("mc.keyPushTitle", { name: machineName })}
          </p>
          <p className="text-2xs leading-relaxed text-ink-4">{t("mc.keyPushDesc")}</p>

          {localQ.isError && (
            <p className="text-2xs text-[var(--sem-danger-text)]">
              {ts("mc.opFail", { e: String(localQ.error) })}
            </p>
          )}
          {!localQ.isLoading && items.length === 0 && (
            <p className="text-2xs text-ink-4">{t("mc.keyNoLocal")}</p>
          )}

          {items.length > 0 && (
            <FieldLabel label={t("mc.keyPick")} row className="text-sm">
              <select
                aria-label={t("mc.keyPick")}
                className={`${fieldCls} max-w-72`}
                value={picked}
                onChange={(e) => setPicked(e.target.value)}
              >
                <option value="">—</option>
                {items.map((k) => (
                  <option key={k.path} value={k.path}>
                    {k.path} · {k.fingerprint}
                  </option>
                ))}
              </select>
            </FieldLabel>
          )}

          <FieldLabel label={t("mc.keyPassword")} row className="text-sm">
            <input
              type="password"
              aria-label={t("mc.keyPassword")}
              className={`${fieldCls} max-w-56`}
              value={password}
              autoComplete="off"
              onChange={(e) => setPassword(e.target.value)}
            />
          </FieldLabel>
          {/* 「密码去哪了」常驻一行、不藏悬停（决策 2 要求如实讲）。
              字段上不再传 hint：FieldLabel 的 hint 只进 data-tip，与这行同键
              会在悬停时把同一句重复两遍。 */}
          <p className="text-2xs leading-relaxed text-ink-4">{t("mc.keyPassTip")}</p>

          {/* 手工拷钥退路（功能 5）：推不进去时给一条不依赖免密的路。
              失败后自动展开，也可主动看；撤销照旧可用（记账按内容匹配）。
              没选公钥就点开时如实说「先选一把」，不留一块空白骗人。 */}
          {manual && (
            <div className="space-y-1 rounded-md border border-slate-700/60 bg-slate-900/40 p-2">
              {pickedContent ? (
                <>
                  <p className="text-2xs font-medium text-ink-3">{t("mc.keyManualTitle")}</p>
                  <code className="block break-all font-mono text-2xs text-ink-3">
                    {pickedContent}
                  </code>
                  <div className="flex items-center gap-2">
                    <Button
                      size="xs"
                      onClick={async () => {
                        // 成功文案自定（不带正文，公钥 ~500 字符灌进 toast 会撑爆），
                        // 失败复用既有 cb.fail——与 GatewayKeysCard.copyFull 同型。
                        if (await copyText(pickedContent)) toast.ok(t("mc.keyManualCopied"));
                        else toast.err(t("cb.fail"));
                      }}
                    >
                      {t("mc.keyManualCopy")}
                    </Button>
                  </div>
                  <p className="text-2xs leading-relaxed text-ink-4">{t("mc.keyManualSteps")}</p>
                  <p className="text-2xs leading-relaxed text-ink-4">{t("mc.keyManualNote")}</p>
                </>
              ) : (
                // 退路此刻不可用，用语义色说明「为什么空着」，不用正文色混过去。
                <p className="text-2xs text-[var(--sem-danger-text)]">
                  {t("mc.keyManualNeedPick")}
                </p>
              )}
            </div>
          )}

          <div className="flex items-center gap-2">
            <Button
              size="sm"
              variant="primary"
              disabled={!ready || push.isPending}
              onClick={() => push.mutate()}
            >
              {push.isPending ? t("mc.keyPushing") : t("mc.keyPushGo")}
            </Button>
            <Button size="sm" onClick={() => setOpen(false)}>
              {t("common.cancel")}
            </Button>
            <Button size="xs" onClick={() => setManual((v) => !v)}>
              {manual ? t("mc.keyManualHide") : t("mc.keyManualBtn")}
            </Button>
          </div>
        </div>
      )}

      {ledger.length > 0 && (
        <div className="mt-1 space-y-0.5">
          {ledger.map((k) => (
            <div
              key={k.key_path}
              className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-2xs text-ink-4"
            >
              <code className="font-mono">{k.key_path}</code>
              <span data-tip={t("mc.keyFp")}>{k.fingerprint}</span>
              {!k.present && <Badge>{t("mc.keyMissing")}</Badge>}
              <button
                type="button"
                onClick={() => setRevoking(k)}
                disabled={revoke.isPending}
                className="tip ml-auto px-1 transition-colors hover:text-[var(--sem-danger-text)]"
                data-tip={t("mc.keyRevokeTip")}
              >
                {t("mc.keyRevoke")}
              </button>
            </div>
          ))}
        </div>
      )}

      {/* 空台账如实说「还没推过」，不留一块空白让用户猜是不是坏了。
          加载期不说（`isLoading`）——否则会闪一下「还没推过」再变成清单。 */}
      {!ledgerQ.isLoading && ledger.length === 0 && (
        <p className="mt-1 text-2xs text-ink-4">{t("mc.keyLedgerEmpty")}</p>
      )}
    </div>
  );
}