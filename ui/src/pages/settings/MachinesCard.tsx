// 跨机机器管理卡（计划 2026-12-28-跨机代理接管与同步 片② / D3）：登记远端机器
// （SSH 目标 + 网关对外 LAN 根 + 令牌引用），SSH 连通测试含首连指纹确认（评审 P1-11：
// 不沿用 accept-new 静默信任——指纹先回显给用户确认才落 known_hosts）。
// lan_ip 是「网关对外根」主机位（拍板 3）：DHCP 漂移只改这一处，全链路跟走。
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge, Button, Card, CardHead, IconButton, Toggle, fieldCls } from "../../components/ui";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { QueryError } from "../../components/QueryError";
import { useToast } from "../../components/Toast";
import { IconBackend, IconPencil, IconPlus, IconSearch, IconTrash } from "../../components/icons";
import { ipc } from "../../lib/ipc";
import { fmtWhen } from "../../lib/time";
import { t, ts } from "../../lib/i18n";
import { MachineAgents } from "./MachineAgents";
import { MachineKeyPush } from "./MachineKeyPush";

interface MachineView {
  id: number;
  name: string;
  ssh_host: string;
  ssh_user: string;
  lan_ip: string;
  token_ref: string;
  enabled: boolean;
  last_scan_at: number | null;
  created_at: number;
}

/** 局域网发现出的一台候选机（后端 services::machine_discover 的 Candidate）。 */
interface Candidate {
  ip: string;
  registered: boolean;
}

interface MachineInput {
  name: string;
  ssh_host: string;
  ssh_user: string;
  lan_ip: string;
  token_ref?: string | null;
}

const EMPTY: MachineInput = { name: "", ssh_host: "", ssh_user: "", lan_ip: "", token_ref: "" };

/** 连通测试结果（services::machines 的 test_connection 返回形状）。 */
interface TestResult {
  status: "connected" | "needs_confirmation";
  output?: string;
  fingerprint?: string;
}

/** 新增与编辑共用同一份表单（编辑预填整行，保存走 update 整体覆写）。 */
function MachineForm({
  initial,
  pending,
  error,
  onSubmit,
  onCancel,
}: {
  initial: MachineInput;
  pending: boolean;
  error: unknown;
  onSubmit: (v: MachineInput) => void;
  onCancel: () => void;
}) {
  const [v, setV] = useState<MachineInput>(initial);
  const set = (k: keyof MachineInput) => (e: React.ChangeEvent<HTMLInputElement>) =>
    setV((old) => ({ ...old, [k]: e.target.value }));
  const fields: { key: keyof MachineInput; ph: string; mono?: boolean }[] = [
    { key: "name", ph: t("mc.namePh") },
    { key: "ssh_host", ph: t("mc.hostPh"), mono: true },
    { key: "ssh_user", ph: t("mc.userPh") },
    { key: "lan_ip", ph: t("mc.lanPh"), mono: true },
    { key: "token_ref", ph: t("mc.tokenPh") },
  ];
  const ready = v.name.trim() && v.ssh_host.trim() && v.ssh_user.trim() && v.lan_ip.trim();
  return (
    <div className="mb-2 space-y-1.5 border-t border-slate-800/60 pt-2">
      <div className="flex flex-wrap items-center gap-2">
        {fields.map((f) => (
          <input
            key={f.key}
            className={`${fieldCls} ${f.mono ? "font-mono" : ""} max-w-56`}
            value={v[f.key] ?? ""}
            placeholder={f.ph}
            aria-label={f.ph}
            onChange={set(f.key)}
          />
        ))}
        <Button
          size="sm"
          variant="primary"
          disabled={!ready || pending}
          onClick={() => onSubmit({ ...v, token_ref: v.token_ref?.trim() || null })}
        >
          {t("mc.save")}
        </Button>
        <Button size="sm" onClick={onCancel}>
          {t("common.cancel")}
        </Button>
      </div>
      {error != null && (
        <p className="text-2xs text-[var(--sem-danger-text)]">
          {ts("mc.opFail", { e: String(error) })}
        </p>
      )}
    </div>
  );
}

export function MachinesCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const [creating, setCreating] = useState(false);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [deleting, setDeleting] = useState<MachineView | null>(null);
  // 首连指纹确认（评审 P1-11）：连通测试回 needs_confirmation 时暂存，确认后带 confirm 重发。
  const [confirmFp, setConfirmFp] = useState<{ machine: MachineView; fp: string } | null>(null);

  const machinesQ = useQuery({
    queryKey: ["machines"],
    queryFn: () => ipc<{ items: MachineView[] }>("machines_list"),
  });

  const fail = (e: unknown) => toast.err(ts("mc.opFail", { e: String(e) }));
  // 局域网发现（计划 2026-12-29 片①）：只读探测，结果暂存本地供勾选预填。
  // 不入库——发现只是省打字，登记仍是显式保存动作（决策 1/2）。
  const [found, setFound] = useState<Candidate[] | null>(null);
  const [subnet, setSubnet] = useState<string | null>(null);
  // 候选行预填的表单初值：只带 IP（ssh_host / lan_ip），用户名与名称仍由用户填。
  const [prefill, setPrefill] = useState<MachineInput | null>(null);
  const discover = useMutation({
    mutationFn: () =>
      ipc<{ subnet: string | null; candidates: Candidate[] }>("machines_discover"),
    onSuccess: (r) => {
      setSubnet(r.subnet);
      setFound(r.candidates);
      if (r.subnet == null) toast.info(t("mc.discoverNoSubnet"));
      else if (r.candidates.length === 0) toast.info(t("mc.discoverNone"));
    },
    onError: fail,
  });
  const invalidate = () => qc.invalidateQueries({ queryKey: ["machines"] });

  const create = useMutation({
    mutationFn: (input: MachineInput) => ipc("machines_create", { input }),
    onSuccess: () => {
      setCreating(false);
      invalidate();
    },
    onError: fail,
  });

  const update = useMutation({
    mutationFn: (v: { id: number; input: MachineInput }) => ipc("machines_update", v),
    onSuccess: () => {
      setEditingId(null);
      invalidate();
    },
    onError: fail,
  });

  const toggle = useMutation({
    mutationFn: (v: { id: number; enabled: boolean }) => ipc("machines_set_enabled", v),
    onSuccess: invalidate,
    onError: fail,
  });

  const remove = useMutation({
    mutationFn: (id: number) => ipc("machines_delete", { id }),
    onSuccess: invalidate,
    onError: fail,
  });

  const scan = useMutation({
    mutationFn: (id: number) => ipc("machines_scan", { id }),
    onSuccess: (_r, id) => {
      toast.ok(t("mc.scanOk"));
      invalidate();
      qc.invalidateQueries({ queryKey: ["machine-agents", id] });
    },
    onError: fail,
  });

  const test = useMutation({
    // 随行带上机器本身：onSuccess 的 vars 能拿回是哪台机器触发了首连确认。
    mutationFn: (v: { machine: MachineView; confirm: boolean }) =>
      ipc<TestResult>("machines_test", { id: v.machine.id, confirm: v.confirm }),
    onSuccess: (r, vars) => {
      if (r.status === "needs_confirmation" && r.fingerprint) {
        setConfirmFp({ machine: vars.machine, fp: r.fingerprint });
      } else {
        toast.ok(t("mc.testOk"));
      }
    },
    onError: fail,
  });

  const items = machinesQ.data?.items ?? [];

  // —— 跨机扫描设置（片⑦ / D4）：间隔秒数 + 漂移自动修复开关，即时读写 settings，
  // 后台扫描任务每轮重读，改设置无需重启。 ——
  const intervalQ = useQuery({
    queryKey: ["machines-scan-interval"],
    queryFn: () => ipc<number>("machines_scan_interval_get"),
  });
  const autoRepairQ = useQuery({
    queryKey: ["machines-auto-repair"],
    queryFn: () => ipc<boolean>("machines_auto_repair_get"),
  });
  const [intervalDraft, setIntervalDraft] = useState<string | null>(null);
  const intervalInput = intervalDraft ?? String(intervalQ.data ?? "");
  const intervalValid = /^\d+$/.test(intervalInput) && Number(intervalInput) <= 86_400;
  const intervalDirty = intervalQ.data != null && intervalInput !== String(intervalQ.data);

  const saveInterval = useMutation({
    mutationFn: (secs: number) => ipc<number>("machines_scan_interval_set", { secs }),
    onSuccess: (secs) => {
      qc.setQueryData(["machines-scan-interval"], secs);
      setIntervalDraft(null);
      toast.ok(t("mc.scanSaved"));
    },
    onError: fail,
  });
  const setAutoRepair = useMutation({
    mutationFn: (on: boolean) => ipc<boolean>("machines_auto_repair_set", { on }),
    onSuccess: (on) => {
      qc.setQueryData(["machines-auto-repair"], on);
      toast.ok(t("mc.autoRepairSaved"));
    },
    onError: fail,
  });

  return (
    <Card>
      <CardHead icon={IconBackend} title={t("mc.title")}>
        <div className="flex items-center gap-1">
          <Button
            size="sm"
            disabled={discover.isPending}
            data-tip={t("mc.discoverTip")}
            onClick={() => discover.mutate()}
          >
            <span className="inline-flex items-center gap-1">
              <IconSearch width={11} height={11} />
              {discover.isPending ? t("mc.discoverScanning") : t("mc.discover")}
            </span>
          </Button>
          <Button
            size="sm"
            onClick={() => {
              setPrefill(null);
              setCreating((v) => !v);
            }}
          >
            <span className="inline-flex items-center gap-1">
              <IconPlus width={11} height={11} />
              {t("mc.add")}
            </span>
          </Button>
        </div>
      </CardHead>
      <p className="mb-2 text-sm leading-relaxed text-ink-4">{t("mc.desc")}</p>

      <div className="mb-3 border-t border-slate-800/60 pt-2">
        <p className="mb-1.5 text-2xs font-medium text-ink-3">{t("mc.scanCfg")}</p>
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm">
          <span className="text-ink-4">{t("mc.scanInterval")}</span>
          <input
            className={`${fieldCls} w-20 font-mono`}
            inputMode="numeric"
            aria-label={t("mc.scanInterval")}
            data-tip={t("mc.scanIntervalTip")}
            value={intervalInput}
            onChange={(e) => setIntervalDraft(e.target.value)}
            onBlur={() => {
              // 失焦即提交；非法/超上限回落原值并提示，不静默吞改动。
              if (!intervalDirty) {
                setIntervalDraft(null);
              } else if (intervalValid) {
                saveInterval.mutate(Number(intervalInput));
              } else {
                toast.err(t("mc.intervalBad"));
                setIntervalDraft(null);
              }
            }}
          />
          <span className="text-ink-4">{t("mc.scanIntervalUnit")}</span>
          <label className="ml-3 flex items-center gap-1.5" data-tip={t("mc.autoRepairTip")}>
            <Toggle
              checked={autoRepairQ.data ?? false}
              disabled={autoRepairQ.isPending || setAutoRepair.isPending}
              onChange={(on) => setAutoRepair.mutate(on)}
              label={t("mc.autoRepair")}
            />
            <span className="text-ink-4">{t("mc.autoRepair")}</span>
          </label>
        </div>
      </div>

      {/* 候选清单（计划 2026-12-29 片①）：只列「开着 SSH」的事实，不猜用户名——
          已登记的标出来避免重复添加；点一行把 IP 预填进添加表单，其余仍要用户填。
          扫过就必须留痕（含「没找到」）：toast 会消失，界面上得看得见本轮结果。 */}
      {found != null && (
        <div className="mb-2 border-t border-slate-800/60 pt-2">
          <p className="mb-1.5 text-2xs font-medium text-ink-3">
            {subnet ?? t("mc.discoverNoSubnet")}
            {subnet != null ? ` · ${found.length}` : ""}
          </p>
          {found.length === 0 ? (
            <p className="text-sm text-ink-4">{t("mc.discoverNone")}</p>
          ) : (
            <div className="flex flex-wrap gap-1.5">
              {found.map((c) => (
                <Button
                  key={c.ip}
                  size="xs"
                  disabled={c.registered}
                  title={c.registered ? t("mc.discoverRegistered") : t("mc.discoverPick")}
                  onClick={() => {
                    setCreating(true);
                    setPrefill({
                      name: "",
                      ssh_host: c.ip,
                      ssh_user: "",
                      lan_ip: c.ip,
                      token_ref: "",
                    });
                  }}
                  className="font-mono"
                >
                  {c.ip}
                  {c.registered ? ` · ${t("mc.discoverRegistered")}` : ""}
                </Button>
              ))}
            </div>
          )}
        </div>
      )}

      {creating && (
        <MachineForm
          initial={prefill ?? EMPTY}
          pending={create.isPending}
          error={create.error}
          onSubmit={(input) => create.mutate(input)}
          onCancel={() => setCreating(false)}
        />
      )}

      {machinesQ.isError && (
        <QueryError
          title={t("mc.loadFail")}
          error={machinesQ.error}
          onRetry={() => machinesQ.refetch()}
        />
      )}
      {machinesQ.isLoading && <p className="text-sm text-ink-4">{t("common.loading")}</p>}
      {!machinesQ.isLoading && !machinesQ.isError && items.length === 0 && (
        <p className="text-sm text-ink-4">{t("mc.empty")}</p>
      )}

      {items.map((m) => (
        <div key={m.id}>
          <div className="group/row flex flex-wrap items-center gap-x-2 gap-y-1 border-t border-slate-800/60 py-1.5 text-sm">
            <span className="max-w-40 truncate font-medium text-ink-1" data-tip={m.name}>
              {m.name}
            </span>
            <code className="shrink-0 font-mono text-ink-3">
              {m.ssh_user}@{m.ssh_host}
            </code>
            <code className="shrink-0 font-mono text-ink-4" data-tip={t("mc.lanTip")}>
              {m.lan_ip}
            </code>
            <Badge>{m.enabled ? t("mc.enabled") : t("mc.disabled")}</Badge>
            <span className="text-ink-4">
              {m.last_scan_at ? ts("mc.lastScan", { d: fmtWhen(m.last_scan_at) }) : t("mc.neverScan")}
            </span>
            <span className="ml-auto flex shrink-0 items-center gap-1">
              <button
                type="button"
                onClick={() => scan.mutate(m.id)}
                disabled={scan.isPending}
                className="tip px-1 text-ink-4 transition-colors hover:text-ink-2"
                data-tip={t("mc.scanTip")}
              >
                {scan.isPending && scan.variables === m.id ? t("mc.scanning") : t("mc.scan")}
              </button>
              <button
                type="button"
                onClick={() => test.mutate({ machine: m, confirm: false })}
                disabled={test.isPending}
                className="tip px-1 text-ink-4 transition-colors hover:text-ink-2"
                data-tip={t("mc.test")}
              >
                {t("mc.test")}
              </button>
              <button
                type="button"
                onClick={() => toggle.mutate({ id: m.id, enabled: !m.enabled })}
                className="tip px-1 text-ink-4 transition-colors hover:text-ink-2"
                data-tip={m.enabled ? t("mc.disable") : t("mc.enable")}
              >
                {m.enabled ? t("mc.disable") : t("mc.enable")}
              </button>
              <IconButton
                title={t("mc.edit")}
                onClick={() => setEditingId((cur) => (cur === m.id ? null : m.id))}
              >
                <IconPencil width={13} height={13} />
              </IconButton>
              <IconButton title={t("mc.delete")} tone="danger" onClick={() => setDeleting(m)}>
                <IconTrash width={13} height={13} />
              </IconButton>
            </span>
          </div>
          <MachineAgents machineId={m.id} />
          <MachineKeyPush machineId={m.id} machineName={m.name} />
          {editingId === m.id && (
            <MachineForm
              initial={{
                name: m.name,
                ssh_host: m.ssh_host,
                ssh_user: m.ssh_user,
                lan_ip: m.lan_ip,
                token_ref: m.token_ref === "global" ? "" : m.token_ref,
              }}
              pending={update.isPending}
              error={update.error}
              onSubmit={(input) => update.mutate({ id: m.id, input })}
              onCancel={() => setEditingId(null)}
            />
          )}
        </div>
      ))}

      {confirmFp && (
        <ConfirmDialog
          open
          title={ts("mc.confirmTitle", { name: confirmFp.machine.name })}
          onClose={() => setConfirmFp(null)}
          onConfirm={() => {
            const { machine } = confirmFp;
            setConfirmFp(null);
            test.mutate({ machine, confirm: true });
          }}
          confirmLabel={t("mc.confirmGo")}
        >
          <p>{t("mc.confirmBody")}</p>
          <p className="mt-1.5 break-all font-mono text-ink-1">{confirmFp.fp}</p>
        </ConfirmDialog>
      )}

      {deleting && (
        <ConfirmDialog
          open
          title={ts("mc.deleteTitle", { name: deleting.name })}
          onClose={() => setDeleting(null)}
          onConfirm={() => remove.mutate(deleting.id)}
          confirmLabel={t("mc.deleteConfirm")}
          danger
          irreversible
        >
          {t("mc.deleteBody")}
        </ConfirmDialog>
      )}
    </Card>
  );
}
