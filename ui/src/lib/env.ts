// 「是不是跑在桌面壳里」的唯一真相（计划《网页版远程操控》§三.1 收口：全站只许这一种写法）。
//
// 此前判定散了两处手搓：Monitor.tsx 的 `"__TAURI_INTERNALS__" in window` 与 App.tsx 的
// hasTauri——同一件事两种写法，将来加第三种判定就会分叉。Tauri v2 只在 webview 里注入
// `__TAURI_INTERNALS__`，普通浏览器没有，据此分流：桌面走 invoke，网页走 webIpc 的 fetch。
export const IS_TAU =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in (window as object);

/** 网页版（浏览器里由网关承载）：传输走 webIpc，桌面专属入口一律按法条隐藏。 */
export const IS_WEB = !IS_TAU;
