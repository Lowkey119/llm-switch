// 快速面板的窗口态（从 PromptPanel.tsx 拆出，ui-budget 单文件预算）：
// 缩放联动窗尺寸 + 贴边圆钮形态跟踪。
import { useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../lib/ipc";
import { useZoom } from "../lib/zoom";

/** 缩放手感与浮窗 / 速率线 / 资源小窗完全一致：Cmd+滚轮 / Cmd+±/ 复位 Cmd+0；窗尺寸随倍率缩放。 */
export function usePromptZoom() {
  const zoomRef = useRef<number | null>(null);
  useZoom("prompt", (z) => {
    const prev = zoomRef.current;
    zoomRef.current = z;
    if (prev === null || Math.abs(z - prev) < 0.001) return;
    void (async () => {
      try {
        const win = getCurrentWindow();
        const size = await win.innerSize();
        const scale = await win.scaleFactor();
        const ratio = z / prev;
        await win.setSize(
          new LogicalSize(
            Math.max(320, Math.round((size.width / scale) * ratio)),
            Math.max(200, Math.round((size.height / scale) * ratio)),
          ),
        );
      } catch {
        /* 拿不到尺寸就算了，字号照样跟着倍率走 */
      }
    })();
  });
}

/** 形态：面板 or 贴边圆钮（Rust 裁决，前端只跟画）。 */
export function usePromptOrb() {
  const [orb, setOrb] = useState(false);
  useEffect(() => {
    void ipc<{ orb: boolean }>("prompt_shape")
      .then((s) => setOrb(Boolean(s.orb)))
      .catch(() => {});
    const un = listen<{ orb: boolean }>("prompt://shape", (e) => setOrb(Boolean(e.payload.orb)));
    return () => void un.then((f) => f());
  }, []);
  return orb;
}
