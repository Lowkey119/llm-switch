// 遥控器实物图独立浮窗（用户 2026-11-28 拍板）：贴在提示词面板右侧的透明置顶窗，
// 位置/显隐由 Rust gui/promptfloat.rs 跟随面板，这里只画那张图。
import { PromptRemoteImage } from "./PromptRemoteImage";

export function PromptRemoteWindow() {
  return (
    <div className="h-full w-full overflow-hidden">
      <PromptRemoteImage standalone />
    </div>
  );
}
