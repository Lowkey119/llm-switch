//! 网关钥匙的**共用口径**：脱敏视图、列表形状与生成规则集中在这里，
//! 桌面 IPC（`commands/gateway_keys.rs`）与网关 HTTP 出口（`gateway/routes.rs` 的
//! `/admin/keys*`）同源调用 —— 两边各写一份脱敏或生成规则迟早会漂
//! （AGENTS 铁律 3：复用优先、禁硬编码）。
//!
//! 安全口径（承自 `docs/plans/archive/2026-12-09-网关客户端自定义钥匙.md`）：
//! 明文只在**创建成功那一刻**出现一次；列表恒脱敏（头 4 尾 4，过短全遮）；
//! **HTTP 侧没有明文重取端点** —— 桌面 IPC 的 `gateway_keys_secret`（按需取出、
//! 直达剪贴板、不在屏幕渲染）保留，「控制面不漏钥匙」的既有原则不外借到网络。

use crate::types::GatewayKeyRow;
use serde_json::{json, Value};

/// 脱敏：头 4 尾 4 中间省略号（钥匙至少 12 位，头尾不会重叠）；过短的全遮。
pub fn mask_key(key: &str) -> String {
    let n = key.chars().count();
    if n <= 8 {
        return "•".repeat(n);
    }
    let head: String = key.chars().take(4).collect();
    let tail: String = key.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

/// 列表/单条视图：**绝不带明文 `key` 字段**（HTTP 与 IPC 共用同一形状，
/// 网页端与桌面端读到的字段名一致，前端不必为传输层写第二套解析）。
pub fn view(row: &GatewayKeyRow) -> Value {
    json!({
        "id": row.id,
        "name": row.name,
        "key_masked": mask_key(&row.key),
        "enabled": row.enabled,
        "created_at": row.created_at,
        "last_used_at": row.last_used_at,
    })
}

/// 生成强钥匙：`lsk-` 前缀 + 32 位 hex（UUIDv4 去连字符，约 122 bit 熵）。
/// 恒满足 `Store::MIN_GATEWAY_KEY_LEN`，长度口径由 store 侧校验兜底。
pub fn generate() -> String {
    format!("lsk-{}", uuid::Uuid::new_v4().simple())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn mask_keeps_head_and_tail_only() {
        // 常规长度钥匙：头 4 + … + 尾 4（测试值刻意避开任何密钥形态字面量，
        // 公开仓推送门禁会扫 sk-* 一类形状——真钥匙永远不该以字面量出现在源码里）
        assert_eq!(mask_key("test-key-value-1234chars"), "test…hars");
        // 12 位下限：头尾不重叠
        assert_eq!(mask_key("abcdefghijkl"), "abcd…ijkl");
        // 过短全遮，不透任何真实字符
        assert_eq!(mask_key("abc"), "•••");
        assert_eq!(mask_key(""), "");
    }

    #[test]
    fn view_never_contains_plaintext() {
        let row = GatewayKeyRow {
            id: 1,
            name: "书房笔记本".into(),
            key: "secret-value-123456".into(),
            enabled: true,
            created_at: 0,
            last_used_at: None,
        };
        let v = view(&row);
        assert!(v.get("key").is_none(), "列表视图不得带明文 key 字段");
        assert_eq!(v["key_masked"], "secr…3456");
        assert_eq!(v["name"], "书房笔记本");
    }

    /// 生成口径钉死：前缀 + 32 位 hex，且必满足 store 的长度下限
    /// （网页端与桌面端新建钥匙走的是同一个函数，漂了就两边一起错）。
    #[test]
    fn generated_key_is_strong_and_passes_store_min_length() {
        let k = generate();
        assert!(k.starts_with("lsk-"), "生成钥匙要带可识别前缀");
        assert_eq!(k.len(), 36, "lsk- + 32 位 hex");
        assert!(k[4..].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(
            k.len() >= Store::MIN_GATEWAY_KEY_LEN,
            "生成值必须过 store 的长度下限，否则自建自拒"
        );
        // 两次生成不重复（熵来自 UUIDv4，这条防的是「有人把随机换成固定值」）。
        assert_ne!(generate(), generate());
    }
}
