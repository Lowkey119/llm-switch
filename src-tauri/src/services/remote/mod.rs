//! 遥控器桥接（计划 2026-11-19-遥控器桥接重写）。
//!
//! S1 只落 BLE 身份与连接（macOS）。平台差异全部关在 `identity`（btleplug 依赖
//! 也只在 macOS 段），跨平台 trait 随 S9/S10 落地时再抽——现在没有第二平台
//! 消费者，提前抽 trait 只会让 clippy -D dead_code 挂门禁。
//!
//! S4 的纯逻辑（`buttons` 按键表/报告/闸门、`actions` 动作表/持久化）不带 cfg，
//! 默认 `cargo test` 就编到并全测；FFI 层（hidapi 通道、注入、抑制）随 S4b 挂
//! `gui` + macOS 段。
//!
//! 非 macOS 走同名 stub：命令门面在三个平台都注册（generate_handler 是静态列表），
//! 但每个动作直接报「平台不支持」——页面在非 macOS 整页降级，本来也不会调。

#[cfg(feature = "gui")]
pub mod platform;

#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod identity;

#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod action_exec; // 槽位动作执行（C2）：快捷键/打开 App/注入文本/聚焦输入框/运行命令。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod applist; // 已安装应用清单（C7）：扫目录读 Info.plist + 图标 + 原生「浏览…」。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod axfocus; // AX 聚焦前台输入区（C2 FocusInput）：ApplicationServices 最小手写绑定。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod battery;
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod frontapp; // 前台 App 监听（C5）：NSWorkspace 激活通知 → 按 App 换方案。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod hid;
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod ime; // 输入法枚举/切换（Carbon TIS）：路 2 虚拟声卡接输入法。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod inject;
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod perms; // 系统授权批量检测：遥控器页统一授权检查入口。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod powermap;
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod speech; // 语音路 1（系统转写）：Speech 框架 + AVAudioEngine，macOS 专属。
#[cfg(all(feature = "gui", target_os = "macos"))]
pub mod voice;

#[cfg(all(feature = "gui", not(target_os = "macos")))]
pub mod hid {
    //! 非 macOS stub：按键通道 macOS 专属（计划 §五：非 macOS 整页降级，不发 IPC）。
    //! 形状与 macOS 版一致，保证命令门面三平台静态注册编得过。
    use serde_json::{json, Value};

    #[derive(Default)]
    pub struct ButtonChannel;

    impl ButtonChannel {
        pub fn new() -> Self {
            Self
        }
        #[allow(clippy::too_many_arguments)]
        pub fn start(
            &self,
            _app: tauri::AppHandle,
            _store: std::sync::Arc<crate::store::Store>,
            _data_dir: std::path::PathBuf,
            _voice: std::sync::Arc<super::voice::VoiceChannel>,
            _session: std::sync::Arc<super::identity::RemoteSession>,
        ) {
        }
        pub fn snapshot(&self, _profile_id: &str) -> Value {
            json!({ "config": null, "hid": { "mode": "unsupported" } })
        }
        pub fn set_config(
            &self,
            _profile_id: &str,
            _config: super::actions::ButtonConfig,
        ) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn set_recording(&self, _active: bool) {}
        pub fn inner(&self) -> &Self {
            self
        }
        pub fn simulate_named(&self, _id: &str, _gesture: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_names(&self, _profile_id: &str) -> Vec<String> {
            Vec::new()
        }
        pub fn scheme_current(&self, _profile_id: &str) -> Option<String> {
            None
        }
        pub fn scheme_save(&self, _profile_id: &str, _name: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_apply(&self, _profile_id: &str, _name: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_rename(&self, _p: &str, _o: &str, _n: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_delete(&self, _p: &str, _n: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_export(&self, _profile_id: &str, _name: &str) -> Result<String, String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn scheme_import(
            &self,
            _profile_id: &str,
            _name: &str,
            _content: &str,
        ) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        // 宏库（C3）：形状与 macOS 版一致，命令门面三平台静态注册编得过。
        pub fn macro_list(&self, _profile_id: &str) -> Vec<super::macros::Macro> {
            Vec::new()
        }
        pub fn macro_save(
            &self,
            _profile_id: &str,
            _mac: super::macros::Macro,
        ) -> Result<super::macros::Macro, String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn macro_delete(&self, _profile_id: &str, _id: &str) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn macro_reorder(&self, _profile_id: &str, _ids: &[String]) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn macro_get(&self, _profile_id: &str, _id: &str) -> Option<super::macros::Macro> {
            None
        }
        pub fn run_macro(&self, _id: &str, _profile_id: &str) {}
        /// stub 永远没绑过设备，一律回兜底档案（与上面 `bound_profile` 自由函数同口径）。
        pub fn bound_profile(&self) -> String {
            super::profile::FALLBACK.id.to_string()
        }
        // 键交互设置（C4）：读回默认、存就明报不支持（判定器 macOS 专属，存了也没人用）。
        pub fn interaction_for(&self, _profile_id: &str) -> super::buttons::KeyInteraction {
            super::buttons::KeyInteraction::default()
        }
        pub fn set_interaction(
            &self,
            _profile_id: &str,
            _v: super::buttons::KeyInteraction,
        ) -> Result<super::buttons::KeyInteraction, String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        // App 聚焦策略（C6）：策略表本身是纯逻辑（跨平台可读），但聚焦动作 macOS 专属，
        // 存了也没人执行，所以照其余命令一律明报不支持。
        pub fn app_focus_get(
            &self,
            _profile_id: &str,
            _bundle_id: &str,
        ) -> Option<super::appfocus::AppFocusProfile> {
            None
        }
        pub fn app_focus_set(
            &self,
            _profile_id: &str,
            _p: super::appfocus::AppFocusProfile,
        ) -> Result<bool, String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        // 日常表（写模式拆分）：非 macOS 没有按键通道，读回默认表。
        pub fn config_for(&self, _profile_id: &str) -> super::actions::ButtonConfig {
            super::actions::ButtonConfig::default()
        }
        // 面板态特殊宏（计划 §三.2）：非 macOS 没有按键通道，读回默认表、写则明报不支持。
        pub fn panel_config_for(&self, _profile_id: &str) -> super::actions::ButtonConfig {
            super::actions::ButtonConfig::default()
        }
        // 鼠标模式（TV 长按/全局快捷键）：非 macOS 无通道，切换是空操作、快照回空。
        pub fn toggle_mouse_mode(self: &std::sync::Arc<Self>, _profile_id: &str) {}
        pub fn key_flash(&self) -> Value {
            json!({ "seq": 0, "id": "", "phase": "", "slot": null })
        }
        pub fn set_panel_config(
            &self,
            _profile_id: &str,
            _config: super::actions::ButtonConfig,
        ) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn set_panel_visible(&self, _visible: bool) {}
        // 前台 App 换方案（C5）：形状与 macOS 版一致，命令门面三平台静态注册编得过。
        pub fn front_app(&self) -> Option<serde_json::Value> {
            None
        }
        pub fn source_json(&self, _profile_id: &str) -> serde_json::Value {
            json!({ "kind": "default" })
        }
        pub fn app_bindings(
            &self,
            _profile_id: &str,
        ) -> std::collections::BTreeMap<String, String> {
            std::collections::BTreeMap::new()
        }
        pub fn set_app_binding(
            &self,
            _profile_id: &str,
            _bundle_id: &str,
            _scheme: Option<&str>,
        ) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
    }

    /// 与 macOS 版同形：未绑定一律回 FALLBACK（stub 的 status 恒 bound=None）。
    pub fn bound_profile(
        session: &super::identity::RemoteSession,
        store: &crate::store::Store,
    ) -> String {
        session
            .status(store)
            .bound
            .as_ref()
            .and_then(|b| b.profile.clone())
            .unwrap_or_else(|| super::profile::FALLBACK.id.to_string())
    }
}

#[cfg(all(feature = "gui", not(target_os = "macos")))]
pub mod voice {
    //! 非 macOS stub：语音通道 macOS 专属（ATVV 走 btleplug，当前只进 macOS 段）。
    //! 形状与 macOS 版一致，保证命令门面三平台静态注册编得过。
    use crate::gateway::State;
    use crate::services::remote::identity::RemoteSession;
    use crate::services::remote::profile::DeviceProfile;
    use crate::store::Store;
    use serde_json::{json, Value};
    use std::sync::Arc;

    #[derive(Default)]
    pub struct VoiceChannel;

    impl VoiceChannel {
        pub fn new() -> Self {
            Self
        }
        pub fn start(
            self: &Arc<Self>,
            _app: tauri::AppHandle,
            _gateway: Arc<State>,
            _store: &Store,
        ) {
        }
        pub fn snapshot(&self) -> Value {
            json!({ "state": "idle", "settings": null, "metrics": null, "note": "平台不支持", "devices": [] })
        }
        pub fn set_settings(&self, _store: &Store, _s: Value) -> Result<(), String> {
            Err("平台不支持（当前仅 macOS）".to_string())
        }
        pub fn press(&self, _session: Arc<RemoteSession>, _prof: &'static DeviceProfile) {}
        pub fn release(&self) {}
    }

    pub fn output_devices() -> Value {
        json!({ "devices": [], "default": "" })
    }
}

#[cfg(all(feature = "gui", not(target_os = "macos")))]
pub mod battery {
    //! 非 macOS stub：电量轮询 macOS 专属（电池走 CoreBluetooth 已连接检索）。
    use crate::services::remote::identity::RemoteSession;
    use std::sync::Arc;

    pub async fn poll_loop(_session: Arc<RemoteSession>) {}
}

pub mod actions;
// App 聚焦策略（C6）：打开 App 后延迟补一次聚焦 + 焦点请求序号闸门。纯逻辑，无 cfg。
pub mod appfocus;
pub mod atvv;
// 宏库（C3）：命名动作序列 + 独立存储 + 删宏前映射检查（有键槽引用即拒绝）。纯逻辑，无 cfg，默认 cargo test 编到。
pub mod buttons;
pub mod macros;
// mSBC-over-HID 语音帧（小米 1 代，计划 §八 P7）：纯逻辑，无 cfg，默认 cargo test 编到。
pub mod msbc; // 设备档案：纯数据 + 纯逻辑，无 cfg（计划 2026-11-19 §四）。
pub mod profile;

#[cfg(all(feature = "gui", not(target_os = "macos")))]
pub mod identity {
    //! 非 macOS stub：形状与 macOS 版一致，动作一律「平台不支持」（计划 §五）。
    use crate::store::Store;
    use serde::Serialize;

    #[derive(Clone, Serialize)]
    pub struct RemoteDevice {
        pub id: String,
        pub name: Option<String>,
        pub model: Option<String>,
        pub connected: bool,
        // 与 macOS 版同形（命令门面三平台静态注册，页面拿到的形状必须一致）。
        pub profile: Option<String>,
        pub supported: bool,
    }

    #[derive(Serialize)]
    pub struct RemoteStatus {
        pub bound: Option<RemoteDevice>,
        pub candidates: Vec<RemoteDevice>,
        pub ble: String,
        pub battery: Option<u8>,
    }

    pub struct RemoteSession;

    impl Default for RemoteSession {
        fn default() -> Self {
            Self
        }
    }

    impl RemoteSession {
        pub fn new() -> Self {
            Self
        }
        pub async fn scan(&self) -> Result<Vec<RemoteDevice>, String> {
            Err("遥控器当前仅支持 macOS".into())
        }
        pub async fn connect(&self, _store: &Store, _id: &str) -> Result<RemoteDevice, String> {
            Err("遥控器当前仅支持 macOS".into())
        }
        pub async fn disconnect(&self) -> Result<(), String> {
            Err("遥控器当前仅支持 macOS".into())
        }
        pub fn status(&self, _store: &Store) -> RemoteStatus {
            RemoteStatus {
                bound: None,
                candidates: Vec::new(),
                ble: "unsupported".into(),
                battery: None,
            }
        }
    }
}
