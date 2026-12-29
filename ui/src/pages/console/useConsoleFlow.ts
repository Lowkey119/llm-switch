// 控制台左列点亮：每个后端此刻在飞的请求数（>0 点亮，=0 压暗）。
// 口径 = 网关 monitor 的活跃流注册表，与历史用量无关（与历史用量无关这条是原样保留）。
//
// 2026-12-27 收口进 `useLive`（全站「谁在干活」的唯一出口），不再自起一条私有轮询：
// 此前这里每 2 秒调 `console_flow`，而**网页版没有那条命令**（映射表未定档），
// `ipc()` 抛「尚未接入」又被 catch 吞掉——于是既不报错也不点亮：左列永远压暗，
// 进页也永不自动选中「此刻真正在用」的后端（用户 2026-11-20 拍板的那条行为在网页版失效）。
//
// 为什么换源不算改口径：桌面 `console_flow` 回的是 `monitor.count_by_backend()`，
// 而 `get_rates` / `/admin/rates` 的 `.inflight` 是**同一张 streams 锁表**的逐条快照
// （`gateway/rates.rs::snapshot` 里两者同源），按后端归堆即等价——归堆函数写在
// `lib/live.ts`（口径唯一出口），不在这里另算一份。
// 附带好处：数据与缓存回到 react-query 的同一 queryKey（观测页/后端页/状态胶囊共用一份），
// 本页也不再自持 setInterval；节奏仍由各调用方的 refetchMs 决定，不在此处硬编码。
import { useLive } from "../../lib/live";

export function useConsoleFlow(): { flow: Record<string, number>; ready: boolean } {
  const { counts, isFetched } = useLive();
  return { flow: counts, ready: isFetched };
}
