// 远端机器代理台账（跨机计划片③）：读最近一次扫描结果，显示 config_present /
// bin_present 双探测与接管态；config 存在的未纳管端给显式「纳管」动作。
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge, Button } from "../../components/ui";
import { QueryError } from "../../components/QueryError";
import { useToast } from "../../components/Toast";
import { ipc } from "../../lib/ipc";
import { t, ts } from "../../lib/i18n";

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
        </div>
      ))}
    </div>
  );
}
