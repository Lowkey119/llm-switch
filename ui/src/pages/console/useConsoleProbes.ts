// 控制台可用性探测（fix 片②，用户 2026-12-09 直求：打不开的 tab 隐藏）。
//
// 探测的**唯一出处**：判定在 Rust 层与网关 `hint_page` 共用判据（`gateway::console`），
// 前端只负责「什么时候探、结论怎么用」。结果**不落库**，缓存交 react-query：
// TTL 60s = 探一次 + 手动刷新，不轮询（避免每次进页都打一遍第三方站点）。
// 探测在飞/失败时调用方不做过滤——宁可多显，不可误藏。
//
// 用户 2026-12-09 追加口径：**切到后端页就探全部后端**，不等用户点进控制台页签——
// 后端清单是控制台入口显隐的依据，它必须在用户看到后端列表时就位。
// halogen/gufo 是例外：走原生 SSH 面板，Rust 侧 `is_native_panel` 已排除，恒显示不探。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ipc, type ConsoleProbeMap } from "../../lib/ipc";

const KEY = ["console-probes"];

/** 三处共用同一份配置（key / 取数 / TTL / 不重试），差别只在「谁挂载、何时生效」。 */
function useProbeQuery(enabled = true) {
  return useQuery({
    queryKey: KEY,
    queryFn: () => ipc<ConsoleProbeMap>("probe_consoles", { ids: [] }),
    staleTime: 60_000,
    retry: false,
    enabled,
  });
}

/** 进后端页即预热探测（用户 2026-12-09 口径）：同 key 同参数，控制台页签挂载时
 *  直接吃缓存，TTL 内不打第二遍。后端清单还没回来时不探（`ids: []` 探的是全库，
 *  清单在飞时探了也白探——探测结果按后端 id 索引，id 都还没有）。 */
export function useConsoleProbePreload(enabled: boolean) {
  useProbeQuery(enabled);
}

/** 读探测结论（控制台页签用）。返回空表 = 未探到，调用方据此不过滤。 */
export function useConsoleProbes() {
  const q = useProbeQuery();
  return { probes: q.data ?? {}, isSuccess: q.isSuccess };
}

/** 失效探测缓存：入口配置一改、后端增删、起停脚本成功都必须调（6.5 明文「这条最容易漏」）。 */
export function useInvalidateConsoleProbes() {
  const qc = useQueryClient();
  return () => qc.invalidateQueries({ queryKey: KEY });
}