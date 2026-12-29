// 「谁在干活」的唯一出口：把在飞请求按后端/模型归堆，给各处的小圆点用。
//
// 为什么不各页自己拉：同一个 queryKey 在 react-query 里只会有一份轮询，
// 后端页、模型页、监控页共用也不会变成每秒三次 IPC。
import { useQuery } from "@tanstack/react-query";
import { ipc } from "./ipc";
import { every, POLL } from "./poll";

export interface LiveRow {
  backend?: string | null;
  model?: string | null;
}

/**
 * 在飞请求按后端归堆：`{ 后端名: 条数 }`。
 *
 * 为什么放这里：这份口径的唯一出口就是本模块（文件头写死）。控制台左列要点亮/压暗，
 * 需要的正是「每个后端此刻几条在飞」——桌面侧由 `console_flow` 直接回（后端侧
 * `monitor.count_by_backend()`），网页版没有那条命令，但 `/admin/rates` 的 `.inflight`
 * 与它读的是**同一张 streams 锁表**（一个计数、一个逐条），归堆即等价，不是近似。
 * 写在这里而不是各页各 reduce 一遍：口径只许有一份（铁律 3）。
 */
export function countInflightByBackend(rows: LiveRow[] | undefined): Record<string, number> {
  const out: Record<string, number> = {};
  for (const r of rows ?? []) {
    if (!r.backend) continue;
    out[r.backend] = (out[r.backend] ?? 0) + 1;
  }
  return out;
}

interface RatesLike {
  inflight?: LiveRow[];
}

/** 在飞请求的归属集合 + 总数。 */
export function useLive(refetchMs: number = POLL.live) {
  const { data, isFetched } = useQuery<RatesLike>({
    queryKey: ["live"],
    queryFn: () => ipc<RatesLike>("get_rates"),
    refetchInterval: () => every(refetchMs),
    refetchOnWindowFocus: false,
  });
  const rows = data?.inflight ?? [];
  const byBackend = new Set(
    rows.map((r) => r.backend).filter((b): b is string => !!b),
  );
  const byModel = new Set(rows.map((r) => r.model).filter((m): m is string => !!m));
  // counts：每后端在飞条数（控制台左列点亮/压暗用）；isFetched：首轮是否已 settle
  // （成功或失败都算——调用方要的是「别在数据到达前抢着做默认选择」，不是「成功了吗」）。
  return { byBackend, byModel, total: rows.length, counts: countInflightByBackend(rows), isFetched };
}
