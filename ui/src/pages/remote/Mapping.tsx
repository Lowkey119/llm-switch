// 按键映射区（docs/ui_02/mapping.html 原型回灌；范围 = 真实数据骨架，用户 2026-11-19 拍板）。
//
// 接后端真实能力：三槽快捷键绑定（S-D）走 remote_buttons_get / remote_buttons_set
// （整体替换，落 settings 即时生效）。键卡与槽位交互在 KeyCard.tsx，键码表在 shortcut.ts。
// 未接入的（要扩 Rust IPC 契约，一律不画）：方案条、语音触发——原型里那些是演示态，
// 照搬就是造假状态。
// 实物图热点坐标按 mi-remote.png 实拍标定（统一直径 HOT_D），见 keys.ts。
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Card, CardHead, SkeletonRows } from "../../components/ui";
import { QueryError, errText } from "../../components/QueryError";
import { useToast } from "../../components/Toast";
import { IconPencil, IconRemote } from "../../components/icons";
import { t } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { KEYS, SLOTS, type KeyDef, type SlotKey } from "./keys";
import { accelToShortcut, fmtShortcut, type Shortcut } from "./shortcut";
import { ConfirmDialog, Risk } from "../../components/ConfirmDialog";
import { fmtAction, shortcutOf, type Action } from "./action";
import { useMacroLabels } from "./macros";
import { DEFAULT_KEY, KeyCard, KeyColumn, type KeyConfig } from "./KeyCard";
import { FN_CATEGORIES } from "./FnPicker";
import { useMacroBoard } from "./MacroLibrary";
import { BottomDock } from "./BottomDock";
import { countMacroBindings } from "./macros";
import { MapCenter } from "./MapCenter";
import { useKeyFlash } from "./useKeyFlash";
import { useMapWires, WireLayer } from "./MapWires";
import { SchemeSelect } from "./Schemes";
import { KeyTimingPanel } from "./KeyTimingPanel";
import PermBanner from "./PermBanner";

/** 与后端 ButtonConfig 对齐（三槽形状，S-A）。 */
interface ButtonConfig {
  keys: Record<string, KeyConfig>;
}
/** remote_buttons_get 的快照（hid 通道状态这里用不到，不读）。 */
interface ButtonsSnapshot {
  config: ButtonConfig;
  hid: unknown;
}

const EMPTY: ButtonConfig = { keys: {} };

/** 语音坞列宽（用户 2026-11-25 拍板：固定宽，不跟实物图列走）：语音面板
 *  （路由 / 转写方式 / 输出设备 / 输入法）窄于这个宽度就会逐字竖排。 */
const VOICE_DOCK_W = 320;
/**
 * 底栏带最小高（px）：语音坞整列内容 + 动作编辑面板可用下限。
 * 窗口最小高度按「画布底 + 本值」算（App.tsx 量遥控器页），拖矮窗口时底栏不被裁。
 */
export const MAP_BAND_MIN_H = 500;

/** 组合身份键（冲突判定与「已映射」标记共用）：C1 起 fn/side 参与——
 *  左⌘ 与右⌘ 是两个不同组合，fn⌘X 与 ⌘X 也是。 */
const scId = (s: Shortcut) => `${s.mods}:${s.key}:${s.fn ? 1 : 0}:${s.side ?? ""}`;

export function Mapping({
  statusBar,
  deviceSelect,
  deviceTip,
  settingsButton,
  settingsPanel,
  bindReq,
  onBindDone,
  profileKeys,
  hasImage,
  profileId,
  voiceAvailable,
}: {
  statusBar?: ReactNode;
  /** 卡头设备切换组合框（Remote.tsx 构建）：选候选=连接并切换整页档案。 */
  deviceSelect?: ReactNode;
  /** 卡头设置入口按钮 + 展开面板（Remote.tsx 构建），与全局设置页区分。 */
  settingsButton?: ReactNode;
  settingsPanel?: ReactNode;
  /** 绑定待命态：点设置里「绑定」后传入，映射区闪烁等点槽位格完成绑定。 */
  bindReq?: { name: string; accelerator: string } | null;
  onBindDone?: () => void;
  /** 绑定档案的键 id 表（remote_status.profile_keys）：键位区只渲染档案真实有的键。 */
  profileKeys: string[];
  /** 该档案有实物图标定资产（keys.ts::hasRemoteImage）；无图走键名网格中位。 */
  hasImage: boolean;
  /** 当前档案 id（决定实物图与热点、中位列宽高比）。 */
  profileId?: string | null;
  /** 档案有语音通道（remote_status.profile_voice）：没有就不画语音坞（旧「按档案能力摆卡」口径）。 */
  voiceAvailable?: boolean;
  /** 设备型号文案（用户 2026-11-24 拍板）：卡头不再挂设备组合框，型号悬停在遥控器图标上。 */
  deviceTip?: string;
}) {
  const qc = useQueryClient();
  const toast = useToast();
  // 档案键表（队列 22）：空键表档案由 Remote.tsx 的「未验证」状态卡拦下，到这里的必有键。
  // 原生透传键（方向四键 / 确定键 / 返回键）不进网格：它们不参与映射，也就没有可编辑的格。
  const keys = useMemo(
    () => KEYS.filter((k) => profileKeys.includes(k.id)),
    [profileKeys],
  );
  const [sel, setSel] = useState<string | null>(null);
  const macroName = useMacroLabels();
  // 宏库（动作库）：列表窗格与编辑窗格共用这一份状态。
  // 2026-11-24 用户拍板：整块移入居中弹层，映射画布独占屏幕——卡头常驻入口 +
  // 槽位录制浮层「动作库」按需入口，编辑完回槽位挑绑。
  const macroB = useMacroBoard();
  // 设置态 / 运行态（用户 2026-11-19 拍板）：卡标题就是开关。
  // 设置态 = 点选/真键选中 + 灰显高亮；运行态 = 真键只闪不选：单击闪一下、双击闪两下、长按持续亮。
  const [edit, setEdit] = useState(false);
  const editRef = useRef(false);
  editRef.current = edit;
  // 绑定待命期间强制进编辑态（槽位按钮才可点），退出待命自动恢复原 edit——不改 edit state 本身。
  const effectiveEdit = edit || !!bindReq;
  // 实物图与热点层抽到 RemoteImage（自量图框）；这里只要它量完触发一次连线重画。
  const [imgTick, setImgTick] = useState(0);
  // 悬停键卡也画连线（用户 2026-11-20：要连线呀）——选中或悬停任一即亮这一条，仍不画全量灰线。
  const [hover, setHover] = useState<string | null>(null);

  // 写模式（用户 2026-11-28 拍板）：三态循环 双写/日常映射/快速面板，默认双写。
  // 双写：显示日常表、写入时两张表都写；日常/面板：显示+写对应那张。
  // 与「哪张表在生效」（面板显隐决定）是两回事。
  type MapMode = "both" | "daily" | "panel";
  const MODES: MapMode[] = ["both", "daily", "panel"];
  const MODE_LABEL: Record<MapMode, string> = { both: "remote.modeBoth", daily: "remote.modeDaily", panel: "remote.modePanel" };
  const [mapMode, setMapMode] = useState<MapMode>("both");
  const readMode: "daily" | "panel" = mapMode === "panel" ? "panel" : "daily";
  const buttons = useQuery({
    queryKey: ["remote-buttons", readMode],
    queryFn: () =>
      readMode === "panel"
        ? ipc<ButtonConfig>("remote_panel_buttons_get").then((config) => ({ config, hid: null }))
        : ipc<ButtonsSnapshot>("remote_buttons_get"),
  });
  // 旧后端（S-A 之前的运行实例）回的是旧形状 {bindings,rapid}，没有 keys——
  // 归一成空态整页照常可用（开发前端配旧二进制的实况；生产前后端同版发布，这是兜底）。
  const rawCfg = buttons.data?.config;
  const config = rawCfg?.keys ? rawCfg : EMPTY;
  // HID 通道错误（抑制器起不来等）必须显出来（inject 模块口径「不许静默」）——
  // 之前只沉在快照里，页面看不见，录制拦截失效都无从归因。
  const hidErr = (buttons.data?.hid as { error?: string | null } | undefined)?.error ?? null;

  // 功能芯片不再摆在键列下方（用户 2026-11-23 拍板）：改为悬停「定义它的那一格」时浮出名字。
  // 芯片排既占掉键列下方的空白，读数又与槽位重复；信息回到所属的格上，画布只剩键与实物图。
  // 只有快捷键动作能对得上芯片（C2）：其余动作类型（宏 / 文本 / 打开 App…）不参与。
  const fnTipOf = useMemo(() => {
    const bySc = new Map<string, string>();
    for (const c of FN_CATEGORIES)
      for (const p of c.items) bySc.set(scId(p.sc), `${t(p.nameKey)} ${fmtShortcut(p.sc)}`);
    return (a: Action | null | undefined) => {
      const sc = a ? shortcutOf(a) : undefined;
      return sc ? bySc.get(scId(sc)) : undefined;
    };
  }, []);

  const save = useMutation({
    mutationFn: async (next: ButtonConfig) => {
      if (mapMode === "both") {
        await ipc("remote_buttons_set", { config: next });
        await ipc("remote_panel_buttons_set", { config: next });
      } else if (mapMode === "panel") {
        await ipc("remote_panel_buttons_set", { config: next });
      } else {
        await ipc("remote_buttons_set", { config: next });
      }
    },
    onSuccess: () => toast.ok(t("remote.map.saved")),
    onError: (e) => toast.err(`${t("remote.map.saveFail")}：${errText(e)}`),
    // 成败都回读后端为准：失败时这一步同时把乐观写入回滚掉。
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ["remote-buttons", "daily"] });
      void qc.invalidateQueries({ queryKey: ["remote-buttons", "panel"] });
      void qc.invalidateQueries({ queryKey: ["remote-panel-buttons"] });
      void qc.invalidateQueries({ queryKey: ["remote-macros"] });
    },
  });

  // 缓存里可能是旧形状（同 config 的归一口径）：读缓存一律走这里，缺 keys 当空态。
  const cachedConfig = (): ButtonConfig => {
    const c = qc.getQueryData<ButtonsSnapshot>(["remote-buttons", readMode])?.config;
    return c?.keys ? c : EMPTY;
  };

  // 改动基于缓存里的最新 config 计算并乐观写回：连点两把键时，
  // 第二次若还基于 refetch 前的旧 config 整体替换，会把第一次的改动吞掉。
  const mutateConfig = (fn: (c: ButtonConfig) => ButtonConfig) => {
    const cur = cachedConfig();
    const next = fn({ keys: { ...cur.keys } });
    qc.setQueryData<ButtonsSnapshot>(["remote-buttons", readMode], (p) => (p ? { ...p, config: next } : p));
    save.mutate(next);
  };

  const keyOf = (c: ButtonConfig, id: string): KeyConfig => ({ ...(c.keys[id] ?? DEFAULT_KEY) });

  // 三槽绑定（S-D）：前端预检全局唯一（后端兜底整份拒绝）——撞了别的键/槽
  // 就红闪 900ms + toast 说明撞在哪，**不保存**（原绑定天然保留，无需还原动作）。
  const [flash, setFlash] = useState<string | null>(null);
  const redFlashTimer = useRef(0);
  // 卸载时清红闪定时器（审查 P3.3）：回调摸已卸载 state，React 18 不告警但属脏账。
  useEffect(() => () => window.clearTimeout(redFlashTimer.current), []);
  const nameOf = (id: string) => t(KEYS.find((k) => k.id === id)?.nameKey ?? id);

  // 组合全局唯一检查（S-D 口径）：除 except（`${键}:${槽}`）外任何槽占了同一组合即冲突，
  // 返回撞上的「键名·槽名」。setSlotAction 与功能面板的虚拟键盘共用这一份判据，红闪口径一致。
  const conflictAt = (sc: Shortcut, except: string): string | null => {
    const cur = cachedConfig();
    for (const [kid, kc] of Object.entries(cur.keys)) {
      for (const s of SLOTS) {
        const v = shortcutOf(kc[s.id]);
        if (v && scId(v) === scId(sc) && `${kid}:${s.id}` !== except)
          return `${nameOf(kid)}·${t(s.labelKey)}`;
      }
    }
    return null;
  };

  // 三槽写入（C2 起槽里是动作）：全局唯一只对快捷键判定，
  // 打开 App / 命令 / 文本重复是合法配置（计划 §三）。
  // 宏例外（用户 2026-11-25 拍板）：同一条动作绑到第二个槽即重复，红闪拒绝——
  // 误操作远多于有意复用，要复用先解绑。
  const blinkSlot = (at: string) => {
    setFlash(at);
    window.clearTimeout(redFlashTimer.current);
    redFlashTimer.current = window.setTimeout(() => setFlash(null), 900);
  };
  const macroBoundAt = (mid: string, except: string): string | null => {
    const cur = cachedConfig();
    for (const [kid, kc] of Object.entries(cur.keys)) {
      for (const s of SLOTS) {
        const v = kc[s.id];
        if (v?.type === "macro" && v.id === mid && `${kid}:${s.id}` !== except)
          return `${nameOf(kid)}·${t(s.labelKey)}`;
      }
    }
    return null;
  };
  // 绑定待命态：点「绑定」后映射区闪烁，点任意槽位格直接把快捷键动作绑到该键·该槽；
  // 已占用则先确认替换。写入哪张表由 mapMode 决定（双写=两张都写）。
  const [bindPending, setBindPending] = useState<{ key: string; slot: SlotKey; old: Action | null } | null>(null);
  const doBind = (key: string, slot: SlotKey) => {
    if (!bindReq) return;
    const sc = accelToShortcut(bindReq.accelerator);
    if (!sc) {
      toast.err(t("set.hotkeyUnparsable"));
      return;
    }
    void ipc("remote_hotkey_bind_action", {
      name: bindReq.name,
      shortcut: sc,
      button: key,
      slot,
      mode: mapMode,
    })
      .then(() => {
        toast.ok(t("set.bindDone"));
        setBindPending(null);
        onBindDone?.();
        void qc.invalidateQueries({ queryKey: ["remote-buttons", "daily"] });
        void qc.invalidateQueries({ queryKey: ["remote-buttons", "panel"] });
        void qc.invalidateQueries({ queryKey: ["remote-panel-buttons"] });
        void qc.invalidateQueries({ queryKey: ["remote-macros"] });
      })
      .catch((e) => toast.err(String(e)));
  };
  const bindClick = (id: string, slot: SlotKey) => {
    const old = cachedConfig().keys[id]?.[slot] ?? null;
    if (old) setBindPending({ key: id, slot, old });
    else doBind(id, slot);
  };

  const setSlotAction = (id: string, slot: SlotKey, action: Action | null) => {
    if (bindReq) {
      bindClick(id, slot);
      return;
    }
    // 占位检测（用户 2026-11-25 拍板）：槽已有绑定就红闪拒绝，不许静默顶掉；
    // 清除（action=null，行内 ×）不受限——先清后绑是既定流程。
    if (action && cachedConfig().keys[id]?.[slot]) {
      blinkSlot(`${id}:${slot}`);
      toast.err(t("remote.map.slotOccupied"));
      return;
    }
    if (action?.type === "macro") {
      const at = macroBoundAt(action.id, `${id}:${slot}`);
      if (at) {
        blinkSlot(`${id}:${slot}`);
        toast.err(t("remote.map.macroConflict").replace("{a}", at));
        return;
      }
    }
    const sc = shortcutOf(action);
    const at = sc ? conflictAt(sc, `${id}:${slot}`) : null;
    if (at) {
      blinkSlot(`${id}:${slot}`);
      toast.err(t("remote.map.slotConflict").replace("{a}", at));
      return;
    }
    mutateConfig((c) => {
      const k = keyOf(c, id);
      k[slot] = action;
      c.keys[id] = k;
      return c;
    });
  };

  // 「绑定当前」目标 = 选中键的单击槽（用户 2026-11-25：全部映射统一走动作绑定）。
  const macroBind = useMemo(
    () => ({ count: macroB.shown?.id ? countMacroBindings(config.keys, macroB.shown.id) : 0 }),
    [config, macroB.shown],
  );
  // 点选联动（原型口径）：选中的键高亮，键卡滚到可视区。
  const selectKey = (id: string) => {
    setSel(id);
    cardRefs.current.get(id)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  };

  // 退出设置态（用户 2026-11-19 拍板）：再点一次已选中的键 = 取消选中，实物图还原原色。
  // 实体键实时联动走 selectKey（真按同键两次要保持高亮，不做 toggle）。
  // 运行态下点卡不选中（只读展示），选中动作只在设置态生效。
  const toggleKey = (id: string) => {
    if (!edit) return;
    if (sel === id) setSel(null);
    else selectKey(id);
  };

  // 标题开关：进/出设置态；退出时清选中，实物图还原原色。
  const toggleMode = () => {
    if (edit) setSel(null);
    setEdit(!edit);
  };

  // Esc 退出设置态还原原色。
  // Radix 弹层（方案对话框）在 document 捕获阶段已对 Esc preventDefault，这里让位：
  // Esc 只关最上层弹层，不连带退出设置态（审查 1.2）。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) {
        setEdit(false);
        setSel(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // 实体键实时联动（用户 2026-11-19 拍板）：事件 → live/held/after，逻辑在 useKeyFlash。
  const { live, held, after } = useKeyFlash({ editRef, selectKey });

  // 连线几何与画布 refs 拆到 MapWires.tsx（贝塞尔 + RO 重画 + 等值短路，注释见该文件）。
  const { canvasRef, svgRef, cardRefs, hotRefs, imgW, wires } = useMapWires({
    keys,
    profileId,
    cachedConfig,
    dataReady: !!buttons.data,
    hover,
    sel,
    imgTick,
  });

  const card = (k: KeyDef) => (
    <KeyCard
      key={k.id}
      k={k}
      kc={config.keys[k.id] ?? DEFAULT_KEY}
      selected={sel === k.id}
      live={live === k.id}
      edit={effectiveEdit}
      flash={flash}
      onSelect={toggleKey}
      onSlot={setSlotAction}
      fnTipOf={fnTipOf}
      macros={macroB.list}
      onGoMacro={() => macroB.closeKbd()}
      onHover={setHover}
      bindSlot={bindReq ? bindClick : undefined}
      setRef={(el) => {
        if (el) cardRefs.current.set(k.id, el);
        else cardRefs.current.delete(k.id);
      }}
    />
  );

  return (
    <Card className="flex min-h-0 min-w-[1180px] flex-1 flex-col overflow-y-auto">
      {/* 卡头吸顶（用户 2026-11-20 拍板：滚动时这行不动）：负 margin 撑到卡内沿，
          背景 = 卡片合成色（slate-900 60% 叠 slate-950，color-mix 双主题都严丝合缝），
          内容从条下滚过被盖住；pb 盖住 CardHead 自带的 mb-3 缝，不留透底细条。 */}
      <div data-map-head className="sticky top-0 z-20 -mx-3 -mt-3 rounded-t-lg px-3 pt-1.5 pb-0.5 [background:color-mix(in_srgb,var(--color-slate-900)_60%,var(--color-slate-950))]">
        <CardHead
          icon={IconRemote}
          iconTip={deviceTip}
          title={
          /* 标题即设置态开关（用户 2026-11-19 拍板）：点亮进设置态，再点退出回运行态。
             编辑中（用户 2026-11-20 拍板）：文本换红色呼吸的「编辑中...」，再点还原退出。
             其后（用户 2026-11-21 拍板）：虚拟键盘直达按钮 + 设备切换组合框。 */
          <span className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={toggleMode}
            aria-pressed={edit}
            data-tip={t(edit ? "remote.map.editOff" : "remote.map.editOn")}
            className={`tip -my-0.5 -ml-1 flex items-center gap-1.5 rounded px-1.5 py-0.5 transition-colors ${
              edit ? "bg-[var(--sel-bg)] text-[var(--key-hl-text)] ring-1 ring-[var(--key-hl-text)]/40" : "hover:text-ink-1"
            }`}
          >
            <IconPencil className="h-3 w-3 shrink-0" />
            {edit ? <span className="live-breathe text-[var(--sem-danger-text)]">{t("remote.map.editing")}</span> : t("remote.map.title")}
          </button>
          {/* 方案下拉归功能组（用户 2026-11-21 拍板重排）：它动的是映射，跟按键映射放一起。 */}
          <SchemeSelect />
          {/* 键时序（C4）：双击窗/长按窗/按住连发，一个档案一份。 */}
          <KeyTimingPanel />
          {deviceSelect}
          {settingsButton}
          </span>
        }
      >
        {/* 卡头右侧 = 写模式循环钮 + 设备状态条。
            写模式（用户 2026-11-28 拍板）：双写 / 日常映射 / 快速面板，默认双写——
            决定手动编辑与绑定待命时写入哪张表；双写时显示日常表。 */}
        <span className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <button
            type="button"
            data-tip={t("remote.modeTip")}
            onClick={() => {
              setMapMode(MODES[(MODES.indexOf(mapMode) + 1) % MODES.length]);
              setSel(null);
            }}
            className="tip h-8 shrink-0 cursor-pointer rounded-md border border-slate-700 bg-slate-800/60 px-2 text-sm text-ink-2 transition-colors hover:border-[var(--sel-ring)]"
          >
            {t(MODE_LABEL[mapMode])}
          </button>
          {statusBar}
        </span>
      </CardHead>
      </div>
      {settingsPanel}
      <PermBanner />
      {hidErr && (
        <div className="mb-2">
          <QueryError inline title={hidErr} onRetry={() => void buttons.refetch()} />
        </div>
      )}
      {buttons.isError ? (
        <div className="mt-3">
          <QueryError
            inline
            title={t("remote.map.loadFail")}
            error={buttons.error}
            onRetry={() => void buttons.refetch()}
          />
        </div>
      ) : !buttons.data ? (
        <div className="mt-3">
          <SkeletonRows rows={4} />
        </div>
      ) : (
        <>
        {/* 视口弹性布局（用户 2026-11-24 终稿）：整页撑满可视区、禁横向滚动；
            画布行高 = 键列自然高（min-content），多出来的高度整份让给下方动作库带。 */}
        {bindReq && (
          <div className="mt-2 flex items-center gap-2 rounded-md border border-[var(--key-hl-text)] bg-[var(--sel-bg)] px-3 py-1.5 text-sm text-[var(--key-hl-text)]">
            <span className="bind-pulse h-2 w-2 shrink-0 rounded-full bg-[var(--key-hl)]" aria-hidden />
            {t("remote.bindHint").replace("{name}", bindReq.name).replace("{accel}", bindReq.accelerator)}
            <button type="button" onClick={onBindDone} className="ml-auto text-sm underline">
              {t("dlg.cancel")}
            </button>
          </div>
        )}
        <div
          ref={canvasRef}
          data-map-canvas
          className={`relative mt-2 grid shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] gap-3 ${
            bindReq ? "bind-active" : ""
          }`}
        >
          <WireLayer wires={wires} active={hover ?? sel} svgRef={svgRef} />
          <div className="flex min-w-0 flex-col gap-3 min-h-0">
            <KeyColumn side="l">{keys.filter((k) => k.col === "l").map(card)}</KeyColumn>
          </div>
          <div className="relative z-10 min-h-0" style={{ width: imgW }}>
            <MapCenter
              hasImage={hasImage}
              profileId={profileId}
              keys={keys}
              edit={effectiveEdit}
              sel={sel}
              hover={hover}
              live={live}
              held={held}
              after={after}
              onSelect={toggleKey}
              onHover={setHover}
              regHot={(id, el) => {
                if (el) hotRefs.current.set(id, el);
                else hotRefs.current.delete(id);
              }}
              onMeasure={() => setImgTick((v) => v + 1)}
              // 中位居中（用户 2026-11-24 拍板「左右间距相等」）：列宽 = 行高 × 宽高比
              // （imgW，draw 里量），图 absolute inset-0 严丝合缝填满列——列居中于两
              // 等宽 1fr 键列之间 ⇒ 到左右表格间距相等；图与热点层同锚点，连线不漂。
              className="h-full"
              imgClassName=""
            />
          </div>
          <div className="flex min-w-0 flex-col gap-3 min-h-0">
            <KeyColumn side="r">{keys.filter((k) => k.col === "r").map(card)}</KeyColumn>
          </div>
        </div>
        {/* 水平线下方带（用户 2026-11-25 终稿）：左 = 动作序列编辑面板，右 = 语音录入面板
            （固定宽并列）；虚拟键盘改成按需浮动层（MacroEditBar 内向上弹）。
            外框与上方键表同款虚线框（用户 2026-11-25：上下同一套分隔口径）。 */}
        <div
          data-map-band
          style={{ minHeight: MAP_BAND_MIN_H }}
          className="mt-3 flex flex-1 gap-3 rounded-[10px] border border-dashed border-slate-600 px-3 py-2.5 [&>*]:min-h-0"
        >
          <div className="min-w-0 flex-1">
            <BottomDock
              macroB={macroB}
              boundCount={macroBind.count}
              voiceAvailable={!!voiceAvailable}
              voiceWidth={VOICE_DOCK_W}
              profileId={profileId}
            />
          </div>
        </div>
        </>
      )}
      <ConfirmDialog
        open={!!bindPending}
        title={t("set.matrixReplaceTitle")}
        onClose={() => setBindPending(null)}
        onConfirm={() => {
          if (bindPending) doBind(bindPending.key, bindPending.slot);
        }}
        confirmLabel={t("set.bindCommit")}
        danger
      >
        {bindPending && (
          <>
            {t("set.matrixReplaceBody")
              .replace("{key}", nameOf(bindPending.key))
              .replace("{slot}", t(SLOTS.find((s) => s.id === bindPending.slot)!.labelKey))}{" "}
            <b>{fmtAction(bindPending.old!, macroName)}</b> {t("set.matrixReplaceWith")}{" "}
            <Risk>{bindReq?.name ?? ""}</Risk>？
          </>
        )}
      </ConfirmDialog>
    </Card>
  );
}
