// 远端机器代理台账（跨机计划片③）：读最近一次扫描结果，显示 config_present /
// bin_present 双探测与接管态；config 存在的未纳管端给显式「纳管」动作。
// 跨机计划片④ 远端接管写路径（claude 单端先行）：接管 / 回滚 / 查看备份 / 还原备份，
// 与桌面 IPC `machine_takeover_*` 同源（转调同一批 services::machine_takeover 函数）。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge, Button } from "../../components/ui";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { QueryError } from "../../components/QueryError";
import { useToast } from "../../components/Toast";
import { ipc } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";
import { when, type BackupEntry } from "../agents/types";

interface MachineAgentView {
  machine_id: number;
  app: string;
  config_present: boolean;
  bin_present: boolean;
  endpoint_found: string | null;
  takeover_state: string | null;
  managed: boolean;
  adopted: boolean;
  config_hash: string | null;
  last_seen_at: number;
  first_seen_at: number;
}

const APP_KEYS: Record<string, string> = {
  claude: "mc.app.claude",
  codex: "mc.app.codex",
  opencode: "mc.app.opencode",
  deveco: "mc.app.deveco",
  gemini: "mc.app.gemini",
  pi: "mc.app.pi",
  codebuddy: "mc.app.codebuddy",
  dsh: "mc.app.dsh",
};

function appLabel(app: string): string {
  return APP_KEYS[app] ? t(APP_KEYS[app]) : app;
}

const STATE_KEYS: Record<string, string> = {
  taken_over: "mc.agTakenOver",
  pending: "mc.agPending",
  error: "mc.agError",
  absent: "mc.agAbsent",
};

/** 远端 claude 接管动作组（片④）：接管 / 回滚 / 备份列表 / 还原备份。 */
function ClaudeTakeover({ machineId }: { machineId: number }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [showBackups, setShowBackups] = useState(false);
  const [restoreId, setRestoreId] = useState<string | null>(null);

  const refresh = () => {
    qc.invalidateQueries({ queryKey: ["machine-agents", machineId] });
    qc.invalidateQueries({ queryKey: ["machine-backups", machineId] });
  };
  const act = useMutation({
    mutationFn: ({ cmd, args }: { cmd: string; args?: Record<string, unknown> }) =>
      ipc(cmd, args),
    onSuccess: (res: unknown, vars) => {
      const r = res as { changed?: boolean };
      if (vars.cmd === "machine_takeover_apply" && r?.changed === false) {
        toast.info(t("ag.alreadyTaken"));
      } else if (vars.cmd === "machine_takeover_apply") {
        toast.ok(t("ag.tookOverOk"));
      } else if (vars.cmd === "machine_takeover_revert") {
        toast.ok(t("ag.revertedOk"));
      } else if (vars.cmd === "machine_takeover_restore_backup") {
        toast.ok(t("ag.restoredBackupOk"));
        setRestoreId(null);
      }
      refresh();
    },
    onError: (e) => toast.err(ts("ag.actFail", { e: String(e) })),
  });

  const backups = useQuery({
    queryKey: ["machine-backups", machineId],
    queryFn: () =>
      ipc<{ backups: BackupEntry[] }>("machine_takeover_backups", { id: machineId }),
    enabled: showBackups,
  });
  const rows = backups.data?.backups ?? [];

  return (
    <div className="w-full border-t border-slate-800/60 pt-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          size="sm"
          disabled={act.isPending}
          onClick={() => act.mutate({ cmd: "machine_takeover_apply", args: { id: machineId } })}
        >
          {t("ag.takeover")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          disabled={act.isPending}
          onClick={() => act.mutate({ cmd: "machine_takeover_revert", args: { id: machineId } })}
        >
          {t("ag.revert")}
        </Button>
        <Button size="sm" variant="ghost" onClick={() => setShowBackups((v) => !v)}>
          {showBackups ? t("ag.collapseBackups") : t("mc.agViewBackups")}
        </Button>
      </div>
      {showBackups && (
        <ul className="mt-1.5 space-y-1">
          {backups.isLoading && (
            <li className="text-2xs text-ink-4">{t("common.loading")}</li>
          )}
          {/* 读取失败 ≠ 没有备份：失败时不得落到「还没有备份」误导用户 */}
          {backups.isError && (
            <li>
              <QueryError
                inline
                title={t("ag.backupReadFail")}
                error={backups.error}
                onRetry={() => backups.refetch()}
              />
            </li>
          )}
          {rows.length === 0 && !backups.isLoading && !backups.isError && (
            <li className="text-2xs text-ink-4">{t("ag.noBackups")}</li>
          )}
          {rows.map((b) => (
            <li
              key={b.backup_id}
              className="flex flex-wrap items-center gap-2 rounded border border-slate-800/60 px-1.5 py-1 text-2xs"
            >
              <span className="text-ink-4">{when(b.created_at)}</span>
              <span className="break-all font-mono text-ink-4">{b.files.join("、")}</span>
              <Button
                size="sm"
                variant="ghost"
                disabled={act.isPending}
                onClick={() => setRestoreId(b.backup_id)}
              >
                {t("set.restore")}
              </Button>
            </li>
          ))}
        </ul>
      )}
      {restoreId && (
        <ConfirmDialog
          open
          title={t("mc.restoreTitle")}
          onClose={() => setRestoreId(null)}
          onConfirm={() =>
            act.mutate({
              cmd: "machine_takeover_restore_backup",
              args: { id: machineId, backup_id: restoreId },
            })
          }
          confirmLabel={t("set.restore")}
        >
          {t("mc.restoreBody")}
        </ConfirmDialog>
      )}
    </div>
  );
}

export function MachineAgents({ machineId }: { machineId: number }) {
  const qc = useQueryClient();
  const toast = useToast();
  const agentsQ = useQuery({
    queryKey: ["machine-agents", machineId],
    queryFn: () => ipc<{ items: MachineAgentView[] }>("machines_agents", { id: machineId }),
  });

  const adopt = useMutation({
    mutationFn: (app: string) => ipc("machines_adopt", { id: machineId, app }),
    onSuccess: (_r, app) => {
      toast.ok(ts("mc.adoptedOk", { app: appLabel(app) }));
      qc.invalidateQueries({ queryKey: ["machine-agents", machineId] });
    },
    onError: (e) => toast.err(ts("mc.opFail", { e: String(e) })),
  });

  if (agentsQ.isError) {
    return (
      <div className="border-t border-slate-800/60 py-1 pl-1">
        <QueryError
          inline
          title={t("mc.agLoadFail")}
          error={agentsQ.error}
          onRetry={() => agentsQ.refetch()}
        />
      </div>
    );
  }
  const items = agentsQ.data?.items ?? [];
  if (items.length === 0) return null;

  return (
    <div className="flex flex-wrap gap-1.5 border-t border-slate-800/60 py-1.5 pl-1">
      {items.map((a) => (
        <div
          key={a.app}
          className="flex flex-wrap items-center gap-1 rounded border border-slate-800/60 px-1.5 py-1 text-2xs"
        >
          <span className="font-medium text-ink-2">{appLabel(a.app)}</span>
          <Badge>{a.config_present ? t("mc.agConfig") : t("mc.agNoConfig")}</Badge>
          <Badge>{a.bin_present ? t("mc.agBin") : t("mc.agNoBin")}</Badge>
          <Badge>{t(STATE_KEYS[a.takeover_state ?? ""] ?? "mc.agAbsent")}</Badge>
          {a.endpoint_found && (
            <span
              className="max-w-56 truncate font-mono text-ink-4"
              data-tip={ts("mc.agEndpoint", { ep: a.endpoint_found })}
            >
              {a.endpoint_found}
            </span>
          )}
          {a.adopted ? (
            <Badge>{t("mc.agAdopted")}</Badge>
          ) : (
            a.config_present && (
              <Button size="sm" disabled={adopt.isPending} onClick={() => adopt.mutate(a.app)}>
                {t("mc.adopt")}
              </Button>
            )
          )}
          {/* 片④ 远端接管写路径目前只支持 claude 单端（计划 D1），其余端如实不出按钮。 */}
          {a.app === "claude" && a.config_present && <ClaudeTakeover machineId={machineId} />}
        </div>
      ))}
    </div>
  );
}
