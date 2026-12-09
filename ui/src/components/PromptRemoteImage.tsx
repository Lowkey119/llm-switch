// 浮窗右侧只读遥控器图：跟随最后按下的设备切图，实体按键亮热点。
// 从 PromptPanel 拆出，保持主面板在行数预算内。
import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../lib/ipc";
import { IconMouse } from "./icons";
import { t } from "../lib/i18n";
import { RemoteImage } from "../pages/remote/RemoteImage";
import { hasRemoteImage } from "../pages/remote/keys";

/** 浮窗顶部的鼠标模式角标：图标配文字，只在开启时出现。 */
export function PromptMouseBadge() {
  const [on, setOn] = useState(false);
  useEffect(() => {
    let dead = false;
    const load = (profile?: string | null) => {
      if (!profile) return void setOn(false);
      void ipc<boolean>("remote_mouse_mode_get", { profile })
        .then((v) => !dead && setOn(v))
        .catch(() => !dead && setOn(false));
    };
    void ipc<{ bound?: { profile?: string | null } }>("remote_status")
      .then((s) => load(s.bound?.profile))
      .catch(() => {});
    let off: (() => void) | undefined;
    void listen<{ profile: string }>("remote://active-profile", (e) =>
      load(e.payload?.profile ?? null),
    ).then((f) => {
      if (dead) f();
      else off = f;
    });
    void listen<{ enabled: boolean }>("remote://mouse-mode", (e) => setOn(e.payload?.enabled ?? false));
    return () => {
      dead = true;
      off?.();
    };
  }, []);
  if (!on) return null;
  return (
    <div className="flex items-center gap-1 px-3 pt-1 text-2xs text-[var(--key-hl-text)]">
      <IconMouse className="h-3.5 w-3.5" aria-hidden />
      {t("remote.mouseMode")}
    </div>
  );
}

/** 热点三态轮询（独立窗收不到 `remote://key` 广播事件的兜底）：只读 IPC，seq 变化即一帧。 */
function usePolledKeyFlash() {
  const [held, setHeld] = useState<string | null>(null);
  const [after, setAfter] = useState<string | null>(null);
  const seqRef = useRef(0);
  const afterTimer = useRef(0);
  useEffect(() => {
    let dead = false;
    const poll = () => {
      void ipc<{ seq: number; id: string; phase: string; slot: string | null }>("remote_key_flash")
        .then((ev) => {
          if (dead || !ev.seq || ev.seq === seqRef.current || ev.phase === "gesture") return;
          seqRef.current = ev.seq;
          if (ev.phase === "down") {
            setHeld(ev.id);
          } else {
            setHeld((h) => (h === ev.id ? null : h));
            setAfter(ev.id);
            window.clearTimeout(afterTimer.current);
            afterTimer.current = window.setTimeout(() => setAfter(null), 350);
          }
        })
        .catch(() => {});
    };
    const id = window.setInterval(poll, 50);
    return () => {
      dead = true;
      window.clearInterval(id);
      window.clearTimeout(afterTimer.current);
    };
  }, []);
  return { held, after };
}

export function PromptRemoteImage({ standalone = false }: { standalone?: boolean }) {
  const [profile, setProfile] = useState<string | null>(null);
  // 独立窗是动态创建的 webview，收不到 Tauri 全局事件广播；两处都走轮询，口径一致。
  const { held, after } = usePolledKeyFlash();

  useEffect(() => {
    let dead = false;
    void ipc<{ bound?: { profile?: string | null } }>("remote_status")
      .then((s) => !dead && setProfile(s.bound?.profile ?? null))
      .catch(() => {});
    let off: (() => void) | undefined;
    void listen<{ profile: string }>("remote://active-profile", (e) =>
      setProfile(e.payload?.profile ?? null),
    ).then((f) => {
      if (dead) f();
      else off = f;
    });
    return () => {
      dead = true;
      off?.();
    };
  }, []);

  if (!hasRemoteImage(profile)) return null;
  return (
    <div
      className={
        standalone
          ? "flex h-full w-full items-center justify-center"
          : "flex h-1/2 shrink-0 items-start justify-center overflow-hidden border-l border-slate-800"
      }
    >
      <RemoteImage
        profileId={profile}
        edit={false}
        sel={null}
        hover={null}
        live={null}
        held={held}
        after={after}
        onSelect={() => {}}
        onHover={() => {}}
        className="h-full"
        imgClassName="h-full w-auto !max-w-none"
      />
    </div>
  );
}
