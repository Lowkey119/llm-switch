// 互斥引擎（halogen/gufo）：内存只够一家，引擎同一时刻只服务一个模型，
// 模型暴露位即切档器（计划 2026-12-21）。
//
// 互斥属性化（计划 2026-12-28-跨机 D2）：判据升级为「行属性优先，-1 回退引擎名」，
// 与后端 `engine::exclusive_of` 同口径——行属性三态：1=强制互斥（用户手动开的
// mlx-serve 这类单模型引擎）、0=强制非互斥、-1=按引擎默认（halogen/gufo）。
// 本文件是 Rust 判据的 TS 镜像（文件头旧注释自陈「改动两处要一起」），改动必须同步。
export function isExclusiveEngine(engine: string | null | undefined): boolean {
  const e = engine?.trim().toLowerCase();
  return e === "halogen" || e === "gufo";
}

/** 互斥判据唯一前端入路：读行属性三态，-1 回退引擎名默认。 */
export function isBackendExclusive(b: { exclusive?: number; engine?: string | null }): boolean {
  if (b.exclusive === 1) return true;
  if (b.exclusive === 0) return false;
  return isExclusiveEngine(b.engine);
}

/** 互斥属性是否锁死（halogen/gufo 显存物理约束，UI 展示锁死态、不发写请求）。 */
export function isExclusiveLocked(engine: string | null | undefined): boolean {
  return isExclusiveEngine(engine);
}

/**
 * halctl 切档放行判据（与后端 `engine::halctl_channel_ok` 同口径，评审 P1-3）：
 * 只有 halogen/gufo 有 halctl 机位可走 `hal_model_switch`；行属性开互斥的其它引擎
 * （mlx-serve）没有机位——模型行开关要如实降级为「未接入」，不摆点了必报错的假按钮。
 */
export function isHalctlSwitchable(engine: string | null | undefined): boolean {
  return isExclusiveEngine(engine);
}
