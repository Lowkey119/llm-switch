//! 单一「远端同步」投递点（计划 2026-12-28-跨机 D5 / 片⑤）。
//!
//! 为什么要有这个模块（评审 P1-5）：切档对齐链 `align_after_switch`→`refresh_one`→
//! `resync_takeovers` 本就串联，`resync_takeovers` 另有后端增删改/改参数触发点，
//! `resync_managed` 更在启动主链与改端口跑——照初稿在每条尾部分别挂远端同步，
//! 每次切档会对每台机器重复远端写，开机还会来一轮 SSH 风暴。
//!
//! 收敛口径：各触发源（切档、后端增删改、改端口）**只投递意图**，不直接跑远端写；
//! 本模块的队列按机器去重合并、异步消费（每机串行由 `machine_takeover` 的每机锁
//! 保证）；**启动链默认不投**——`boot_init` 只 spawn 消费任务，队列初始空，
//! 没有意图就不动（开机零 SSH）。
//!
//! 同步内容 = 端点 + 令牌 + 模型清单 + 槽位 + ctx 参数，与本地 resync 完全同口径：
//! 消费任务转调 `machine_takeover::machine_resync`（内部是 `resync_managed_with_endpoint`
//! 遍历八端 + IO 注入），同源由「同一函数」结构性保证，不抄第二份。

use crate::gateway::State;
use crate::services::machine_takeover;
use serde_json::json;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex, Notify};

/// 待同步机器 id 集合（去重：同一机器多次投递只排一轮）+ 唤醒信号。
struct Queue {
    pending: Mutex<HashSet<i64>>,
    notify: Notify,
}

static QUEUE: LazyLock<Queue> = LazyLock::new(|| Queue {
    pending: Mutex::new(HashSet::new()),
    notify: Notify::new(),
});

/// 投递「对全部启用机器做远端同步」的意图。
///
/// 触发源只调这一处（切档对齐尾、后端增删改尾、改端口），不直接跑远端写。
/// 机器清单现读 store（启用才投）；store 读失败只 warn 不抛——投递是尽力而为，
/// 不该让触发源（切档/保存后端）因为远端同步排不上而失败。
pub fn request(st: &State, reason: &'static str) {
    let machines: Vec<i64> = st
        .store
        .list_machines()
        .map(|rows| rows.into_iter().filter(|m| m.enabled).map(|m| m.id).collect())
        .unwrap_or_else(|e| {
            tracing::warn!(target: "llm_switch::remote_sync", error = %e, "远端同步投递读机器清单失败");
            Vec::new()
        });
    if machines.is_empty() {
        return;
    }
    tracing::info!(
        target: "llm_switch::remote_sync",
        reason,
        machines = ?machines,
        "远端同步意图已投递"
    );
    // 塞进队列 + 唤醒消费任务。queue 锁与 notify 都在 static 里，无需借 st。
    let queue = &QUEUE;
    tokio::spawn(async move {
        let mut pending = queue.pending.lock().await;
        pending.extend(machines);
        drop(pending);
        queue.notify.notify_one();
    });
}

/// 消费任务（`boot_init` spawn，常驻）：等唤醒 → 取走待同步集合 → 逐台远端 resync。
///
/// 每机串行由 `machine_takeover` 的每机锁保证（本任务逐台 await，天然不并发同机）。
/// 单台失败只记日志不拖垮其余机器；同步期间新投递的意图留在队列里，下一轮消费。
pub async fn run(st: Arc<State>) {
    loop {
        QUEUE.notify.notified().await;
        let batch: Vec<i64> = {
            let mut pending = QUEUE.pending.lock().await;
            // 取走并清空：投递与消费之间的窗口里新投的机器留在下一轮。
            std::mem::take(&mut *pending).into_iter().collect()
        };
        for id in batch {
            match machine_takeover::machine_resync(&st, id).await {
                Ok(reports) => {
                    let written = reports
                        .iter()
                        .filter(|r| r.get("error").is_none() && r["changed"] == json!(true))
                        .count();
                    st.log.log(crate::gateway::log::Event {
                        level: crate::gateway::log::Level::Info,
                        code: "MC201 machine.remote_synced",
                        message: &format!("机器 {id} 远端同步完成（写入 {written} 端）"),
                        request_id: None,
                        backend: None,
                        model: None,
                        extra: json!({ "machine_id": id, "written": written, "reports": reports }),
                    });
                }
                Err(e) => {
                    st.log.log(crate::gateway::log::Event {
                        level: crate::gateway::log::Level::Warn,
                        code: "MC202 machine.remote_sync_failed",
                        message: &format!("机器 {id} 远端同步失败"),
                        request_id: None,
                        backend: None,
                        model: None,
                        extra: json!({ "machine_id": id, "error": e }),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;

    fn state_with_machines(enabled: &[(&str, bool)]) -> Arc<State> {
        let store = Arc::new(Store::in_memory().unwrap());
        for (name, en) in enabled {
            let row = store
                .add_machine(name, "127.0.0.1", "u", "127.0.0.1", "global")
                .unwrap();
            if !en {
                store.set_machine_enabled(row.id, false).unwrap();
            }
        }
        State::new(store, Arc::new(Config::default()))
    }

    /// 队列语义三钉（共享全局 `QUEUE`，**必须单函数顺序跑**——两个并行测试会互踩）：
    /// ① 投递只排启用机器、空清单早退；② 同一机器去重为一轮；③ 消费取走后队列清空。
    #[tokio::test]
    async fn queue_semantics() {
        // 前置：队列必须干净（防其他测试残留）。
        QUEUE.pending.lock().await.clear();

        // ① 投递只排启用机器；无启用机器早退。
        let st = state_with_machines(&[("a", true), ("b", false), ("c", true)]);
        let ids: Vec<i64> = st
            .store
            .list_machines()
            .unwrap()
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.id)
            .collect();
        assert_eq!(ids.len(), 2, "启用机器应为 a/c 两台");
        let empty = state_with_machines(&[("x", false)]);
        request(&empty, "test-empty");
        request(&st, "test");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        {
            let pending = QUEUE.pending.lock().await;
            for id in &ids {
                assert!(pending.contains(id), "启用机器 {id} 应在待同步队列里");
            }
        }
        // 清场，进入②。
        QUEUE.pending.lock().await.clear();

        // ② 去重：同一机器连续投递两次，只排一轮。
        let solo = state_with_machines(&[("solo", true)]);
        let solo_id = solo.store.list_machines().unwrap()[0].id;
        request(&solo, "first");
        request(&solo, "second");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        {
            let pending = QUEUE.pending.lock().await;
            assert_eq!(pending.len(), 1, "同一机器两次投递应去重为一轮");
            assert!(pending.contains(&solo_id));
        }

        // ③ 消费：取走并清空（与 run() 的 mem::take 同语义）。
        let batch: Vec<i64> = {
            let mut pending = QUEUE.pending.lock().await;
            std::mem::take(&mut *pending).into_iter().collect()
        };
        assert_eq!(batch, vec![solo_id]);
        assert!(QUEUE.pending.lock().await.is_empty(), "消费后队列应清空");
    }
}
