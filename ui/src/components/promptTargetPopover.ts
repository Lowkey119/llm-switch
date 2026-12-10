// 注入目标组合框的"打开中"标志 + 收起钩子（PromptTargetPicker ↔ promptKeys 共用）：
// 打开期间方向键让给组合框高亮条、OK/左右/语音/原弹出键收起组合框，避免两处同时响应。
// 用一个独立小模块承接，避免两个组件互相 import 成环。
let open = false;
let closeFn: (() => void) | null = null;
export const setTargetPopoverOpen = (v: boolean) => { open = v; };
export const isTargetPopoverOpen = () => open;
/** PromptTargetPicker 挂载时登记收起钩子（含"保留高亮目标"语义）。 */
export const registerTargetPopoverClose = (fn: (() => void) | null) => { closeFn = fn; };
export const closeTargetPopover = () => {
  if (!open) return;
  setTargetPopoverOpen(false);
  closeFn?.();
};
