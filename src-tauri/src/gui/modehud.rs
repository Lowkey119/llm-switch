//! 鼠标模式切换的全局提示 HUD（用户 2026-11-28 拍板）：遥控器远距离操作看不见托盘，
//! 切换瞬间在主屏上方弹一个大字透明置顶窗，几秒后自动隐藏。走独立窗口而非面板内胶囊，
//! 因为鼠标模式是全局状态——前台可能是别的 App、面板可能没开，只有置顶窗一定能看到。

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "mode-hud";
/// HUD 停留时长（毫秒）：两秒，用户 2026-11-29 拍板。
const HOLD_MS: u64 = 2000;
const W: f64 = 1280.0;
const H: f64 = 820.0;
/// 最近一次提示的鼠标模式状态（只读 IPC 供 HUD 读取——动态窗收不到 emit 广播）。
static LAST_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn last_enabled() -> bool {
    LAST_ENABLED.load(Ordering::SeqCst)
}

/// 显示 HUD；到点自动隐藏。两条写入路径（快捷键 toggle / UI set）都调这里。
pub fn show(app: &AppHandle, enabled: bool) {
    LAST_ENABLED.store(enabled, Ordering::SeqCst);
    let win = if let Some(w) = app.get_webview_window(LABEL) {
        w
    } else {
        let Ok(w) = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("float.html".into()))
            .title("模式提示")
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .shadow(false)
            .visible(false)
            .inner_size(W, H)
            .center()
            .build()
        else {
            return;
        };
        w
    };
    let _ = win.show();
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(HOLD_MS));
        if let Some(w) = handle.get_webview_window(LABEL) {
            let _ = w.hide();
        }
    });
}
