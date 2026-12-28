// 互斥引擎（halogen/gufo）：内存只够一家，引擎同一时刻只服务一个模型，
// 模型暴露位即切档器（计划 2026-12-21）。判据与 src-tauri/src/engine.rs 的
// `is_exclusive_engine` 同口径，改动两处要一起。
export function isExclusiveEngine(engine: string | null | undefined): boolean {
  const e = engine?.trim().toLowerCase();
  return e === "halogen" || e === "gufo";
}
