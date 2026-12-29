// halogen 多模型互斥档位（现为四档）：切换 = 应用该模型的完整参数槽（102 上的固定名预设），
// 而不是只写四个模型键——那样会沿用上一档的采样/推理参数（用户实报的串参 bug）。
// 预设名一处定义，切档与参数面板「保存即同步当前槽」共用。

export const MODEL_PRESET_PREFIX = "模型·";

/** 一档模型 = 一个预设槽 = 切换时要写进 halogen.env 的模型键（键在 102 白名单）。 */
export type HalModel = {
  ck: string; // HALOGEN_CHECKPOINT
  modelId: string; // HALOGEN_MODEL_ID
  tokenizer: string; // HALOGEN_TOKENIZER
  preset: string;
};

const TOK_FLASH = "/models/tokenizer";
const TOK_QWEN4 = "/models/tokenizer-qwen4";

export const MODELS: HalModel[] = [
  { ck: "", modelId: "qwen3.8-flash-next", tokenizer: TOK_FLASH, preset: "Flash-Next" },
  { ck: "/models/qwen38-27b-ht4.hgn", modelId: "halogen-qwen3.8-27b", tokenizer: TOK_FLASH, preset: "27B" },
  // 2026-12-23 现网切到 0.24.0 的 5-bit 官方权重（ht5），ck 串须与 102 实值逐字符一致，
  // 否则 HalogenParams 的当前档反查会落到 Flash-Next，且保存会把 ht4 写回槽位。
  { ck: "/models/qwen4-35b-a3b-ht5.hgn", modelId: "halogen-qwen4-35b-a3b", tokenizer: TOK_QWEN4, preset: "Qwen4" },
  // 去审查版（abliterated，Quat3rnion/Qwen4-35B-A3B-abliterated-Halogen）：2026-12-09 起由用户手工
  // 写在 102 的 halogen.env 里，本档把它收进档位体系。ck 串必须与 102 实值逐字符一致——cur 靠它对号；
  // 专属的 NGRAM_TABLE / CK_OVERLAY 两键随 102 白名单扩项受管，全量表在「模型·Qwen4-unlist」预设里。
  { ck: "/models/qwen4-abliterated/qwen4-35b-a3b-ht4-abliterated-mtp1207.hgn", modelId: "un_Qwen4-35b-a3b", tokenizer: TOK_QWEN4, preset: "Qwen4-unlist" },
];

export function presetName(m: HalModel): string {
  return MODEL_PRESET_PREFIX + m.preset;
}

/** 单参数说明与常用值：官方 docs/FLAGS.md + 本机 halogen.env 注释（已核实）。
 * 中文为默认；英文版经 i18n 词典键 hpHelp.<参数小写> 提供，缺键自动退回中文原文。
 * 常用值选项本身是数字/枚举，不需要翻译。 */
export type ParamHelp = { desc: string; values: string[] };
export const PARAM_HELP: Record<string, ParamHelp> = {
  HALOGEN_TEMPERATURE: { desc: "服务端默认采样温度：空=吃引擎默认（Flash-Next/27B 即贪心逐字节可复现；Qwen4 自 0.22.3 起按模型卡采样 1.0 + top_p 0.95 + top_k 20，官方说贪心在长推理会打转），0=强制贪心。请求显式带 temperature 永远优先。", values: ["", "0", "0.7", "1"] },
  HALOGEN_TOP_P: { desc: "核采样阈值 0~1；只在采样时生效。官方 generation_config 默认 0.95。", values: ["0.95", "0.8", "1"] },
  HALOGEN_TOP_K: { desc: "每步只从概率最高的 K 个 token 中采样；0=关闭。官方默认 20。", values: ["20", "40", "0"] },
  HALOGEN_MIN_P: { desc: "相对最高概率的最小阈值 0~1，过滤长尾；与 top_p/top_k 取交集。", values: ["0.05", "0.1", "0"] },
  HALOGEN_PRESENCE_PENALTY: { desc: "对已出现过的 token 加固定惩罚 -2~2；仅采样生效。", values: ["0", "1.5"] },
  HALOGEN_FREQUENCY_PENALTY: { desc: "按出现次数累加惩罚 -2~2；仅采样生效。", values: ["0", "0.5", "1"] },
  HALOGEN_REPETITION_PENALTY: { desc: "乘性重复惩罚，1=关闭；仅采样生效。", values: ["1", "1.05", "1.1"] },
  HALOGEN_REASONING_EFFORT: { desc: "思考强度：minimal/low/medium/high/xhigh/max；xhigh 在 agent 任务上思考最充分，也更费输出 token。", values: ["xhigh", "high", "medium", "low", "max"] },
  HALOGEN_ENABLE_THINKING: { desc: "是否默认渲染思考块；空=模板默认（开）。请求显式带 enable_thinking 时以请求为准。", values: ["1", "0"] },
  HALOGEN_MAX_THINKING_TOKENS: { desc: "思考预算 token 上限；空=不单独设限（仍受 max_tokens 总预算约束）。", values: ["", "4096", "8192", "16384"] },
  HALOGEN_MAX_TOKENS_DEFAULT: { desc: "请求未带 max_tokens 时的默认输出预算；镜像默认 8192，四档现统一 64000（20261220 用户指令，硬上限 65536 内）。预算同时覆盖思考与正文，设小了会只出思考不出答案。", values: ["", "64000", "32768", "16384"] },
  HALOGEN_MAX_TOK: { desc: "单次预填调用的最大 token 数，决定预填暂存大小；官方默认 32768，切勿提到原生上下文长度。", values: ["", "16384", "32768"] },
  HALOGEN_MAX_TOKENS_CAP: { desc: "单请求输出硬上限，超出返回 400；默认 65536。", values: ["65536", "32768"] },
  HALOGEN_KV_SLOTS: { desc: "同时生成的会话槽数（1~64）：Flash-Next/27B 默认 4，Qwen4-35B-A3B 自 0.23.3 起官方默认 8。实测 4 路合计约 76 tok/s（每路 11~19）、8 路合计约 85（每路约 10）——加槽是换并发路数、不是提总吞吐；16 路以内一步算完，再多一步要算两遍。", values: ["8", "4", "16", "1"] },
  HALOGEN_KV_POOL_POSITIONS: { desc: "KV 池驻留位置总数；空=自动 2×上下文（上限 1048576；Qwen4 8 槽 @1M 实测池 1048576 位置 ≈ 25.2 GiB）。", values: ["", "524288", "1048576"] },
  HALOGEN_QUEUE_TIMEOUT: { desc: "排队超时秒；默认 3600。", values: ["3600", "600", "7200"] },
  HALOGEN_CTX: { desc: "单请求最大上下文：Flash-Next/27B 原生 262144；Qwen4-35B-A3B 原生就是 1048576（现网用 1048576，无需 YaRN）。", values: ["262144", "524288", "1048576"] },
  HALOGEN_DRAFTER_DEFAULT: { desc: "默认草稿器：1=MTP 投机解码（贪心逐字节一致、更快），0=串行批处理。", values: ["1", "0"] },
  HALOGEN_MTP_DEPTH: { desc: "MTP 连续草拟深度；空=按草稿器置信度自动（官方推荐）。", values: ["", "2", "3"] },
  HALOGEN_INDEXER_BUDGET: { desc: "稀疏注意力预算 2048~8192；默认 2048 即权重训练值，调高会改变长文本答案。", values: ["2048", "4096", "8192"] },
  HALOGEN_ROPE_YARN: { desc: "静态 YaRN 系数，只在上下文超过该模型原生值时才填（Flash-Next/27B 原生 262144：2=524288、4=1048576）。Qwen4 原生已 1048576，≤原生时填了据上游说明会 WARNING「多余、且重标定所有位置」，故四档一律留空——两张 qwen4 系槽 2026-12-12 起已把历史值 2 清除（原生即 1M，静态 YaRN 无容量收益）。", values: ["", "2", "4"] },
  HALOGEN_THINK_PRESENCE_PENALTY: { desc: "仅在思考块内施加的存在惩罚（-2~2），最终回答与工具调用不受影响；Qwen4-35B-A3B 专属且只对采样请求生效（0.22.3+）。1.5 是 Qwen 建议值，治长会话思考打转，代价是回复里可能夹带中文。", values: ["", "1.5", "1", "0"] },
  HALOGEN_VISION_TOWER: { desc: "视觉塔开关：1=接受图片请求，0=图片请求直接 400。每一档都应为 1。", values: ["1", "0"] },
  HALOGEN_SERVE_TRACE: { desc: "输出引擎 trace 行（日志 trace 数据源）；调试时才开。", values: ["0", "1"] },
  HALOGEN_NGRAM_TABLE: { desc: "FP8G n-gram 查表路径：空=用 /models/ 根的官方同名表；去审查版必须指向自带子目录的表（据上游说明：与官方表同名不同内容；两张表 sha256 实测不同），绝不能拿它覆盖根表。", values: [] },
  HALOGEN_CK_OVERLAY: { desc: "草稿头覆盖：空=自动取 models/ 旁最新草稿头；none=不覆盖、用权重内嵌草稿头（去审查版据 Quat3rnion 上游建议以内嵌 1207 MTP 为草稿器）。", values: ["none"] },
};
