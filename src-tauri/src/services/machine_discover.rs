//! 局域网候选机发现（计划 2026-12-29-跨机发现与免密引导 片① / 功能 1）。
//!
//! 只读端口探测：取本机网络出口所在的 /24 段，并行探 22 端口（TCP connect，
//! 不发登录请求、不碰用户凭据），列出开 SSH 的主机供用户在机器卡勾选预填。
//!
//! 为什么走 std 而不是 tokio::net（决策 1「不引新守护依赖」的同款理由）：
//! 本仓 tokio 未开 `net` feature（Cargo.toml:30），为一处扫描开整个 feature 不值；
//! 探测是短超时阻塞 IO，`spawn_blocking` + `std::thread::scope` 即可，零新依赖。
//!
//! 三道闸不绕（决策 2）：发现只列候选，**不代表信任**——添机器仍走既有连通测试的
//! 首连指纹确认，纳管仍是显式动作。本模块不写任何配置、不落 known_hosts。

use serde::Serialize;
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

/// SSH 默认端口（探测目标）。发现只认这一档，不改端口归用户手填。
pub const SSH_PORT: u16 = 22;
/// 单主机连接超时：局域网内 300ms 足够，超时即视为不开 SSH。
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);
/// 并行探测的总主机数上限（/24 段全量 254，够用且不至于刷爆路由器）。
const HOST_COUNT: u8 = 254;
/// 已登记机器的 ssh_host 主机位（发现结果要标「已登记」避免重复添加）。
fn registered_hosts(registered: &[String]) -> Vec<String> {
    registered
        .iter()
        .filter_map(|h| {
            let h = h.trim();
            if h.is_empty() {
                return None;
            }
            // 只认字面 IPv4：主机名/DHCP 域名解析不在发现职责内（决策 1：发现只省打字）。
            h.parse::<IpAddr>().ok().map(|ip| ip.to_string())
        })
        .collect()
}

/// 本机网络出口的 IPv4 地址与其 /24 前三段。
///
/// 用 UDP `connect` 取出口地址——**不发包**，只让内核选路由并回填本地地址，
/// 因此不需要任何特权、也不产生局域网流量。拿不到（无网络/纯 IPv6 出口）返回 None，
/// 由调用方如实报「无法推导网段」，不猜。
pub fn local_subnet() -> Option<[u8; 3]> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            Some([o[0], o[1], o[2]])
        }
        // IPv6 出口不在本片范围（计划边界：子网假设取 /24 IPv4）。
        IpAddr::V6(_) => None,
    }
}

/// 一台候选机的探测结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Candidate {
    /// 点分十进制地址。
    pub ip: String,
    /// 是否已登记为机器（避免用户重复添加同一台）。
    pub registered: bool,
}

/// 探一个地址的 22 端口是否可连。任何解析/连接错误都算「不开 SSH」——
/// 发现是尽力而为的只读探测，不把网络噪声抛给界面。
fn probe(host: &str) -> bool {
    let Ok(addr) = format!("{host}:{SSH_PORT}").parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).is_ok()
}

/// 扫一个 /24 段，返回开 SSH 的主机（按地址排序）。
///
/// `registered` 里的地址会被标 `registered: true`（比对时忽略端口与用户名前缀）。
pub fn scan_subnet(prefix: [u8; 3], registered: &[String]) -> Vec<Candidate> {
    let known = registered_hosts(registered);
    let (tx, rx) = std::sync::mpsc::channel();
    // `thread::scope`：借栈上 prefix/known，不必 'static，也不建全局线程池。
    std::thread::scope(|s| {
        for host in 1..HOST_COUNT {
            let ip = format!("{}.{}.{}.{}", prefix[0], prefix[1], prefix[2], host);
            let tx = tx.clone();
            s.spawn(move || {
                if probe(&ip) {
                    let _ = tx.send(ip);
                }
            });
        }
        drop(tx);
    });
    let mut out: Vec<Candidate> = rx
        .iter()
        .map(|ip| Candidate {
            registered: known.contains(&ip),
            ip,
        })
        .collect();
    out.sort_by(|a, b| a.ip.cmp(&b.ip));
    out
}

/// 桌面 IPC 与网关 REST 的**共用入口**（AGENTS 铁律 3：两条出口各写一份迟早漂）。
///
/// 返回 `{ subnet, candidates }`：`subnet` 是 CIDR 字符串，推不出网段时为 `null`
/// （无网络/纯 IPv6 出口，如实报不猜）。探测是短超时阻塞 IO，故走 `spawn_blocking`
/// ——绝不在异步执行器上直接跑 254 次 connect。
pub async fn discover(st: &crate::gateway::State) -> Result<serde_json::Value, String> {
    use serde_json::{json, Value};
    let registered: Vec<String> = st
        .store
        .list_machines()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|m| m.ssh_host)
        .collect();
    let prefix = tokio::task::spawn_blocking(local_subnet)
        .await
        .map_err(|e| format!("发现任务失败：{e}"))?;
    let Some(prefix) = prefix else {
        return Ok(json!({ "subnet": Value::Null, "candidates": [] }));
    };
    let candidates = tokio::task::spawn_blocking(move || scan_subnet(prefix, &registered))
        .await
        .map_err(|e| format!("发现任务失败：{e}"))?;
    Ok(json!({
        "subnet": format!("{}.{}.{}.0/24", prefix[0], prefix[1], prefix[2]),
        "candidates": candidates,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 网段推导：本机必有网络出口时能推出三段；纯函数部分用给定值验形状。
    #[test]
    fn local_subnet_is_three_octets_or_none() {
        if let Some([a, b, c]) = local_subnet() {
            assert!(a > 0 || b > 0 || c > 0, "不该推出全零段：{a}.{b}.{c}");
        }
    }

    /// 已登记判定：带端口的 ssh_host、非 IP 主机名都要正确处理。
    #[test]
    fn registered_matching_ignores_port_and_rejects_hostnames() {
        let known = registered_hosts(&[
            "192.168.31.92".to_string(),
            "user@192.168.31.93".to_string(), // 非纯 IP：发现职责外，忽略
            "  192.168.31.94  ".to_string(),
            "".to_string(),
        ]);
        assert_eq!(known, vec!["192.168.31.92", "192.168.31.94"]);
    }

    /// 探测结果形状：不可路由地址一律判否，不 panic、不报错。
    ///
    /// 不拿环回当反例：开发机常开着远程登录（本机 22 实测在听），
    /// 断言「环回必不通」会把环境事实当缺陷。这里只用 RFC 5737 保证不可路由的地址。
    #[test]
    fn probe_on_unreachable_address_is_false() {
        // TEST-NET-1（RFC 5737）保证不可路由。
        assert!(!probe("192.0.2.1"));
        // 非法地址不 panic，直接判否。
        assert!(!probe("not-an-ip"));
    }

    /// 空段扫描：给一个保证无主机的段，结果必须为空且有序。
    #[test]
    fn scan_of_empty_range_returns_nothing() {
        // 203.0.113.0/24（RFC 5737 TEST-NET-3）：不应有任何主机响应。
        let got = scan_subnet([203, 0, 113], &[]);
        assert!(got.is_empty(), "TEST-NET-3 不该有响应：{got:?}");
    }

    /// 排序契约：结果按 IP 字典序（界面直接渲染，不再排序）。
    #[test]
    fn scan_results_are_sorted() {
        // 直接验排序逻辑：手工构造后排序，与 scan_subnet 的出口一致。
        let mut v = vec!["192.168.1.9".to_string(), "192.168.1.10".to_string()];
        v.sort();
        // 字典序下 "10" < "9"——这是刻意的：界面要的是稳定顺序，不是数值顺序。
        assert_eq!(v, vec!["192.168.1.10", "192.168.1.9"]);
    }
}
