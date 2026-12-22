// 鼠标/键盘模式切换的全局提示 HUD：屏幕正中央只显示当前模式的一个大图标，无文字。
// 动态窗收不到事件广播，挂载时读只读 IPC 轮询状态。
import { useEffect, useState } from "react";
import { ipc } from "../lib/ipc";
import { IconKeyboard, IconMouse } from "./icons";

export function ModeHudWindow() {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    void ipc<boolean>("mouse_hud_state").then(setOn).catch(() => {});
    const id = window.setInterval(() => {
      void ipc<boolean>("mouse_hud_state").then(setOn).catch(() => {});
    }, 300);
    return () => window.clearInterval(id);
  }, []);
  const ModeIcon = on === true ? IconMouse : IconKeyboard;
  return (
    <div className="flex h-full w-full items-center justify-center">
      <ModeIcon className="h-[26rem] w-[26rem] text-[var(--key-hl)]" aria-hidden="true" />
    </div>
  );
}
