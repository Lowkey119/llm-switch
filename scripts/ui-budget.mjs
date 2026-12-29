#!/usr/bin/env node
// UI 债务度量：每轮改造前后各跑一次，数字只许降不许升。
// 预算 = 本轮收口时的实测值，作用是「已归零的不许长回来、暂欠的别再加」。
// 用法：node scripts/ui-budget.mjs
import { readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "ui", "src");

function walk(dir, re, out = []) {
  for (const e of readdirSync(dir)) {
    const p = path.join(dir, e);
    if (statSync(p).isDirectory()) walk(p, re, out);
    else if (re.test(e)) out.push(p);
  }
  return out;
}

// 类名类指标只看 ts/tsx：styles.css 里 --chart-* 的 hex 定义是合法出处，不是债。
const code = walk(SRC, /\.(tsx|ts)$/);
const all = code.map((f) => readFileSync(f, "utf8")).join("\n");
const count = (re) => (all.match(re) ?? []).length;

/**
 * Dialog.Content 上的 vh 高度（计划 §6.1 门禁）。
 *
 * zoom 挂在 documentElement 上，vh 会被倍率乘高：zoom 到 1.33 时 86vh 的弹窗
 * 实际比窗口还高，标题和关闭钮直接被顶出去。所以弹窗高度一律用百分比。
 * 这里按行扫：命中 Dialog.Content 之后往下看若干行，出现 `数字vh` 就算违规。
 */
function dialogVh() {
  let hits = 0;
  for (const f of code) {
    const lines = readFileSync(f, "utf8").split("\n");
    for (let i = 0; i < lines.length; i++) {
      if (!lines[i].includes("Dialog.Content")) continue;
      for (const win of lines.slice(i, i + 12)) {
        if (/\d+vh/.test(win)) {
          hits++;
          console.log(`    ${path.relative(SRC, f)}:${i + 1}  Dialog.Content 用了 vh 高度`);
          break;
        }
      }
    }
  }
  return hits;
}

/**
 * U11：unicode 字形当功能图标（计划出局项之外的页面）。
 *
 * 功能图标的唯一出处是 `components/icons.tsx` 那份线性族（同一 strokeWidth 1.7、圆头、fill none）。
 * 拿 ▾▸●○★✓✕ 这类字符顶替图标有两个硬伤：读屏念不出（或念成「黑圆点」），而 WKWebView 不渲染
 * `title`，原先挂在旁边的解释本来就是空的。计数前先剥掉注释——注释里提到这些字形不算债。
 * 白名单：`icons.tsx`（族本身）、`ui.tsx`（StatusDot 的状态形状是刻意的双路冗余，旁边必有文字/sr-only）、
 * 浮窗那四件（计划出局项 2「浮窗与速率线全部不改」）。
 */
function glyphIcons() {
  const skip = [
    /components\/icons\.tsx$/,
    /components\/ui\.tsx$/,
    /components\/(PromptPanel|FloatPanel|SysFloat|FloatRateLine)\.tsx$/,
  ];
  let n = 0;
  for (const f of code) {
    const rel = path.relative(SRC, f).split(path.sep).join("/");
    if (skip.some((re) => re.test(rel))) continue;
    const src = readFileSync(f, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    n += (src.match(/[▾▸●○★✓✕]/g) ?? []).length;
  }
  return n;
}

/**
 * U1b：正文按角色分流后剩下的 `text-xs`（12 号）。
 *
 * 法条 §7.2：`text-xs` 只留给「说明 / 表格次要列」，正文、控件、按钮、输入框一律 `text-sm`(14)。
 * U1b 把在范围的站点逐行分完流，于是「按角色该升 14 却还写着 12」的站点归零，这一行钉死在 0。
 * 剩下的那些 `text-xs` 全是**按角色该留的**，不算站点：
 *   表格根（`<table` / `tableCls`）  等宽数据（模型 id、路径、URL、JSON、日志）  微标注（`uppercase`）
 *   图表与矩阵读数（`charts/` `model-matrix/` `SkillMatrix`）  等宽数值（`tabular-nums`）
 * 注释里提到 `text-xs` 不算站点。出局文件（浮窗四件 / PromptPanel / UpdateDialog / TaskTray /
 * GuidedTour / CommandPalette / Halogen 那几件）按计划出局项 2、3 保持原样，不计。
 * PromptRightPane / PromptTabRail / PromptFooter 是 PromptPanel 为压行数拆出去的右栏、
 * tab 轨与底栏，字号口径跟着面板走，一并出局。
 */
function bodyTier() {
  const skip = [
    /components\/(PromptPanel|PromptRightPane|PromptTabRail|PromptFooter|FloatPanel|SysFloat|FloatRateLine|UpdateDialog|TaskTray|GuidedTour|CommandPalette)\.tsx$/,
    /pages\/Halogen(Panel|Params)\.tsx$/,
    /pages\/halogen\//,
  ];
  const keepLine = /(?:<table|tableCls|font-mono|uppercase|tabular-nums)/;
  const keepFile = /components\/(charts\/|model-matrix\/|SkillMatrix\.tsx)/;
  let n = 0;
  for (const f of code) {
    const rel = path.relative(SRC, f).split(path.sep).join("/");
    if (skip.some((re) => re.test(rel))) continue;
    const lines = readFileSync(f, "utf8").split("\n");
    for (let i = 0; i < lines.length; i++) {
      const t = lines[i].trim();
      if (!t.includes("text-xs")) continue;
      if (t.startsWith("*") || t.startsWith("//") || t.startsWith("/*")) continue;
      if (keepLine.test(t) || keepFile.test(rel)) continue;
      n++;
      console.log(`    ${rel}:${i + 1}  正文档站点仍写着 text-xs（应升 text-sm）`);
    }
  }
  return n;
}

/**
 * §六：禁原生 confirm() / alert() / prompt()。
 *
 * WKWebView 弹的是系统框：双主题管不到它、按钮文案不可控、也放不进「此操作不可撤销」这类后果标注，
 * 而它一弹就把用户挡在应用之外。全站唯一确认出口是 ConfirmDialog（危险动作另带 dlg.irreversible），
 * 提示统一走 toast —— 这条法条从 UI 重构起就在，此前只靠人记，没有门禁会红。
 *
 * 判定：剥注释后找**处在标识符位置上的调用**，即 `confirm(` / `window.confirm(` / `alert(` / `prompt(`。
 * `onConfirm=` `setConfirming(` `<ConfirmDialog` `doConfirm(` 都不算（前面紧邻单词字符或 `.`）。
 * 已知误报只有一类：词典/文案里正好写着 "alert(" 这种字面量 —— 命中会打印文件:行号，人判即可。
 */
function nativeDialogs() {
  const re = /(?:^|[^\w.$])(?:window\.)?(?:confirm|alert|prompt)\s*\(/g;
  let n = 0;
  for (const f of code) {
    const rel = path.relative(SRC, f).split(path.sep).join("/");
    const src = readFileSync(f, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    const lines = src.split("\n");
    lines.forEach((l, i) => {
      re.lastIndex = 0;
      if (re.test(l)) {
        n++;
        console.log(`    ${rel}:${i + 1}  原生弹窗（改用 ConfirmDialog / toast）`);
      }
    });
  }
  return n;
}

/**
 * 没有可访问名的 `<select>`（读屏只念得出「组合框」，说不出它选的是什么）。
 *
 * 2026-12-27 用 Chrome 自己的可访问名计算（CDP `Accessibility.getFullAXTree`）扫过一遍：
 * 渲染态 14 处 `<select>` 全部无名，而同页的文本框/复选框/按钮都有名 —— 缺名的正是下拉。
 * 修法与 `Toggle` 同一条思路：显式写 `aria-label`（值复用旁边可见文案的同一个 i18n 键），
 * 而不是依赖外层 `<label>` 的隐式关联——那样名字挂在结构上，谁把 label 拆了名字就没了。
 *
 * 扫描口径与 `domTitleAttr` 一致：括号/引号感知，模板串里的 `${}` 不计深度。
 * 已知边界：JSX 属性区里若出现未加引号的 `>`（如 `{a > b}`），会被当成标签结束 —— 与既有
 * 两项同款取舍，真出现时命中的行号会打印出来，人判即可。
 */
function bareSelects() {
  let n = 0;
  for (const f of walk(SRC, /\.tsx$/)) {
    const src = readFileSync(f, "utf8");
    const rel = path.relative(SRC, f).split(path.sep).join("/");
    let i = 0;
    while ((i = src.indexOf("<select", i)) >= 0) {
      let j = i + 7;
      let depth = 0;
      let quote = null;
      while (j < src.length) {
        const c = src[j];
        if (quote) {
          if (c === quote) quote = null;
        } else if (c === '"' || c === "'" || c === "`") quote = c;
        else if (c === "{") depth++;
        else if (c === "}") depth--;
        else if (c === ">" && depth === 0) break;
        j++;
      }
      const attrs = src.slice(i, j);
      if (!/aria-label(ledby)?=/.test(attrs)) {
        n++;
        console.log(`    ${rel}:${src.slice(0, i).split("\n").length}  <select> 没有 aria-label`);
      }
      i = j < src.length ? j + 1 : i + 7;
    }
  }
  return n;
}

const ROWS = [
  ["outline-none（吃掉焦点环）", () => count(/outline-none/g), 0],
  ["text-[9px] 及以下", () => count(/text-\[[1-9]px\]/g), 0],
  // UI 审查 2026-11：文字色唯一合法来源是 text-ink-1..4（随主题翻转、对比度已校）；
  // text-slate-950 只许用在亮底反白徽章上，故只禁 1xx–8xx。
  ["text-slate-* 作文字（用 text-ink-1..4）", () => count(/text-slate-[1-8]\d\d/g), 0],
  // 字号刻度收定：正文 text-xs(12px) 起步，徽章用 text-2xs；不再写任意值。
  // clamp 只许下限 ≥12px（UI-AUDIT-7 P1-5：KeyCard 曾用 text-[clamp(10px…)] 探到地板下；
  // 键帽的 cqw 流式缩放保留——红线是下限，不是 clamp 形态本身）。
  ["任意字号 text-[Npx] / clamp 下限<12px", () => count(/text-\[(?:\d+px|clamp\((?:[1-9]|1[01])px)/g), 0],
  ["硬编码图表 hex", () => count(/#22d3ee|#a78bfa|#34d399|#fbbf24|#f472b6|#94a3b8/g), 0],
  ["裸状态色 text-rose-*/red/emerald/amber", () => count(/text-(?:rose|red|emerald|amber)-\d/g), 0],
  // P3-4：disabled:opacity-40/50 会把正文压到 ~2.9:1（对比度必崩）。合法残留只有
  // Toggle 的填充压暗（压灯/底不压文字），文字降级一律 text-ink-4 + cursor-not-allowed。
  ["disabled:opacity 压文字（仅 Toggle 填充可留）", () => count(/disabled:opacity-\d+/g) - count(/disabled:opacity-\d+ data-\[state/g), 0],
  ["toast 实现点（flash/setToast/setMsg）", () => count(/const flash|setToast\(|setMsg\(/g), 1],
  ["轮询裸毫秒数（应引用 POLL.*）", () => count(/refetchInterval:\s*\d/g), 0],
  ["轮询未走 every()（暂停会漏）", () => count(/refetchInterval: (?!\(\) =>)/g), 0],
  ["Dialog.Content 上的 vh 高度", dialogVh, 0],
  // U9 连续重排：栅格列数由容器宽算出来（styles.css 的 .tiles / .kpi-grid / .form-grid /
  // .param-grid / .cards-2 / .split-*），不再按视口断点整排跳列。
  // 预算 5 = 本轮收口后剩下的，全部是**故意留的**，别当债清掉：
  //   pages/HalogenPanel.tsx ×2、pages/HalogenParams.tsx ×2 —— 计划出局项 3「原型没画的保持现状」；
  //   pages/agents/InstallPanel.tsx ×1 —— 用户 2026-11-17 拍板「安装引导一行两列」，宽窗不许自己变三列。
  ["栅格硬断点（用 styles.css 的连续重排栅格）", () => count(/(?:sm|md|lg|xl|2xl):grid-cols-/g), 5],
  ["unicode 字形当功能图标（用 icons.tsx 线性族）", glyphIcons, 0],
  ["正文/控件站点残留 text-xs（U1b 分流后按角色留档）", bodyTier, 0],
  [">550 行的 UI 文件", () => bigFiles(550).length, 0],
  // DOM 元素 title= 在 WKWebView 里不渲染（本文件 :53 注释自证）——读回/提示唯一活路是 .tip/data-tip。
  // 存量是 UI-AUDIT-7 P2-3 已知债（「改到哪迁到哪」），预算只降不升；新写一个 DOM title= 直接红。
  // 90→89：2026-12-09 复核 N1/N2——同片「Console 标签行迁 1 处 + ModelSwitch 新增 1 处」
  // 其实是 1:1 对冲、债务没回收，这次把新增那处真迁成 .tip/data-tip，棘轮才算真收紧。
  // 89→52：2026-12-27 一次性回收——把「截断/nowrap 且只挂原生 title」的 30 处全迁成 .tip/data-tip
  // （WKWebView 不渲染原生 title，那些截断文案此前根本没有读回途径）。
  // 52→0：同日第二批把余下 69 处（含棘轮正则漏计的嵌套花括号 9 处）全迁完，检测器同时改成
  // 括号/引号感知，从此新写一个 DOM title= 直接红。iframe 的可访问名不算债（见函数注释）。
  ["DOM title= / 库原语 title= 死提示（用 .tip data-tip）", domTitleAttr, 0],
  // i18n 两项（2026-12-27 立）：`tf()` 的语义是「变量缺失就原样留下 {name}」，也就是界面上
  // 直接露花括号字面量；词典同名键重复则被 JS 对象字面量静默覆盖（后写的赢）。两条都是
  // 「改一行就悄悄引入」的用户可见故障，立规当天实测均为 0，直接钉死不给回弹空间。
  ["插值调用点缺占位符（会露 {name}）", interpMissing, 0],
  ["词典重复键（后者静默覆盖前者）", dictDupKeys, 0],
  // 2026-12-27 补两条（法条「双语必须走 i18n、缺 key 原样返回」的执行面）：
  // 拼错键 = 界面印键名；半译条目 = 切 EN 缺字串。两条都是「改一行就悄悄引入」且门禁全绿的那类。
  ["i18n 调用点的键不在词典里（界面会印出键名）", i18nMissingKeys, 0],
  ["词典条目半译（切 EN 缺字串或露中文）", i18nHalfTranslated, 0],
  // 「页面里硬编码的中文文案」——上一片说剥注释是启发式、不敢钉，这片改用 TypeScript AST：
  // AST 天然看不见注释，中文注释满仓也不会误报。豁免只剩三类且各有硬理由（见函数注释），
  // 其中 halogen 的中文兜底说明做成条件式：缺英文 hpHelp 键即算违规，豁免不再是一句话放行。
  ["页面里硬编码的中文文案（应进词典走 t()）", cjkCopy, 0],
  // §六 老法条补执行：原生 confirm/alert/prompt 一律禁（见函数注释），立规当天实测 0，直接钉死。
  ["原生 confirm()/alert()/prompt()（用 ConfirmDialog / toast）", nativeDialogs, 0],
  // §六 老法条的续篇：控件必须有名字。下拉最容易被漏（没有可见文字），CDP 实测曾 14 处全缺。
  ["没有 aria-label 的 <select>（读屏只念 combobox）", bareSelects, 0],
  // §六 老法条「禁 div 冒充按钮」的执行面（2026-12-27 立）：可点击的裸标签必须有键盘等价物。
  ["可点击的裸标签没键盘等价物（div 冒充按钮）", fakeButtons, 0],
  // §7.1 token 法条两条（2026-12-27 立）：别名不许塞值、语义色灯与字分家。
  // 这两条守的都是「浅色主题整体失效」那类回归，混用当场不报、换主题才崩。
  ["--color-ink-* 塞了非别名值（绕开双主题与对比度）", inkAliasOnly, 0],
  ["文字/描边用了填充色语义（应 --sem-*-text）", semTextSplit, 0],
];

/** §六「禁 `div` 冒充按钮」的执行版：可点击的小写裸标签必须有键盘等价物。
 *
 *  为什么值得钉：`<div onClick>` 点得中，但读屏念不出、Tab 到不了、Enter/Space 不响应——
 *  用户看不出它是按钮，键盘用户根本不知道它存在。本仓的正确写法都有现成范例：
 *  `components/charts/Bars.tsx` 的柱子（`role="button"` + `aria-pressed` + `aria-label` + `tabIndex`）、
 *  `components/Row.tsx` 的 `DivRow`（`role=button` + Enter/Space）、`components/InlineEdit.tsx`。
 *
 *  判据（保守，只抓「像按钮的东西」）：小写非原生标签挂 `onClick=`，且**既无 `role=` 也无 `tabIndex=`**。
 *  两类自动放行、各有硬理由：
 *  ① handler 只做 `stopPropagation`/`preventDefault`——那是拦冒泡（行内套输入框、动作区防冒泡），不是激活；
 *  ② 原生交互元素（button/a/input/…）本就是按钮。
 *  其余进 WAIVERS 且**逐处写明理由**（遮罩点击关闭：同文件有 `useEscape` + `useFocusTrap` 兜键盘）。
 *  2026-12-27 立规当天：候选 14 处逐个核过，真违规 0，钉死。
 */
function fakeButtons() {
  const NATIVE_OK = new Set(["button", "a", "input", "select", "textarea", "label", "summary"]);
  const WAIVERS = [
    {
      file: "components/CommandPalette.tsx",
      match: "setOpen(false)",
      why: "命令面板遮罩：点空白关闭是便捷路径，键盘退路是同文件的 useEscape(() => setOpen(false), open)（已核）。",
    },
    {
      file: "components/GuidedTour.tsx",
      match: "onClick={close}",
      why: "引导浮层遮罩：同上，useEscape(close, open) 在，且面板本身 role=dialog + aria-modal + 焦点陷阱。",
    },
  ];
  let n = 0;
  for (const f of walk(SRC, /\.tsx$/)) {
    const rel = path.relative(SRC, f);
    const src = readFileSync(f, "utf8");
    let i = 0;
    while (i < src.length) {
      if (src[i] !== "<") {
        i++;
        continue;
      }
      const head = /^<([a-zA-Z][a-zA-Z0-9.]*)/.exec(src.slice(i));
      if (!head) {
        i++;
        continue;
      }
      const tag = head[1];
      const attrsStart = i + head[0].length;
      let j = attrsStart;
      let depth = 0;
      let quote = null;
      while (j < src.length) {
        const c = src[j];
        if (quote) {
          if (c === "\\") j++;
          else if (c === quote) quote = null;
        } else if (c === '"' || c === "'") quote = c;
        else if (c === "{") depth++;
        else if (c === "}") depth--;
        else if (c === ">" && depth === 0) break;
        j++;
      }
      const attrs = src.slice(attrsStart, j);
      const line = src.slice(0, i).split("\n").length;
      i = j < src.length ? j + 1 : i + 1;
      if (tag[0] !== tag[0].toLowerCase() || NATIVE_OK.has(tag) || tag.includes(".")) continue;
      if (!/(^|\s)onClick=/.test(attrs)) continue;
      if (/(^|\s)(role|tabIndex)=/.test(attrs)) continue;
      const mv = /(^|\s)onClick=/.exec(attrs);
      const after = attrs.slice(mv.index + mv[0].length);
      const val = after.trimStart().startsWith("{")
        ? after.slice(after.indexOf("{") + 1, after.indexOf("}") + 1)
        : after.split(/\s/)[0];
      // 只拦冒泡/默认行为的 handler 不是「激活」：行内套输入框、动作区防冒泡都长这样。
      if (/stopPropagation|preventDefault/.test(val)
        && !/\b(set|close|run|open|toggle|select|delete|copy|save|refresh|mutate|go|pick)\w*\s*\(/i.test(val)) continue;
      const w = WAIVERS.find((x) => x.file === rel && attrs.includes(x.match));
      if (w) {
        console.log(`    豁免  ${rel}  <${tag}>  ${w.why}`);
        continue;
      }
      n++;
      console.log(`    ${rel}:${line}  <${tag}> 挂 onClick 且无 role/tabIndex（键盘到不了）`);
    }
  }
  return n;
}

/** §7.1 两条 token 法条的执行版（2026-12-27 立）。
 *
 *  ① **`--color-ink-*` 只能是指回 `--text-*` 的别名**。它在 `@theme` 里的唯一作用是把
 *     `text-ink-1..4` 这四个工具类生成出来（值走 var 间接引用，跟着 data-theme 一起翻转）。
 *     往里塞字面量色值 = 绕开双主题、绕开 check-contrast，浅色主题就是这么整体失效过一次的。
 *  ② **语义色「灯与字分家」**：填充（灯 / 点 / 进度条）用 `--sem-ok|danger|busy`，
 *     **文字与描边**必须用 `--sem-*-text`。法条原文写着「混用即回归」——填充色是给 3:1 图形
 *     用的，拿到 4.5:1 的文字上必崩，而崩的往往只有浅色那一套。
 *
 *  两条当天实测违规均为 0（存量核过：`--color-ink-1..4` 四行全是 `var(--text-N)`；
 *  全仓无 `text-[var(--sem-ok)]` 这类写法，唯一的非 text 用法是 App.tsx 的状态点填充与
 *  styles.css 的图形填充，都属合规用法），直接钉死不给回弹空间。
 */

/** `--color-ink-N` 的值必须是 `var(--text-N)`（N 一致）。 */
function inkAliasOnly() {
  const css = readFileSync(path.join(SRC, "styles.css"), "utf8");
  let n = 0;
  for (const m of css.matchAll(/--color-ink-(\w+)\s*:\s*([^;]+);/g)) {
    const want = `var(--text-${m[1]})`;
    const got = m[2].trim();
    if (got !== want) {
      n++;
      console.log(`    styles.css:${css.slice(0, m.index).split("\n").length}  --color-ink-${m[1]} 的值是 "${got}"，应为 "${want}"`);
    }
  }
  return n;
}

/** 文字/描边用了填充色语义（应为 --sem-*-text）。只判 `text-[var(...)]` 与 `border-[var(...)]`
 *  两种写法：填充色用在 `bg-*`（灯、点、进度条）与 SVG 的 fill/stroke 上是**合规**用法，不在此列。 */
function semTextSplit() {
  let n = 0;
  for (const f of code) {
    const src = readFileSync(f, "utf8");
    const re = /(?:text|border)-\[var\(--sem-(ok|danger|busy)\)(?!-text)\]/g;
    for (const m of src.matchAll(re)) {
      n++;
      console.log(`    ${path.relative(SRC, f)}:${src.slice(0, m.index).split("\n").length}  ${m[0]} 该用 --sem-${m[1]}-text`);
    }
  }
  // CSS 侧同样判一次（图里的 .tip / 状态类可能直接写 var）
  const css = readFileSync(path.join(SRC, "styles.css"), "utf8");
  for (const m of css.matchAll(/(?:color|border-color)\s*:\s*[^;]*var\(--sem-(ok|danger|busy)\)/g)) {
    n++;
    console.log(`    styles.css:${css.slice(0, m.index).split("\n").length}  ${m[0].trim()} 该用 --sem-${m[1]}-text`);
  }
  return n;
}

/** title= 死提示计数（括号/引号感知：模板串 `${}`、多行值、跨行属性都算得准）。
 *  旧正则 `\{[^}]*\}` 漏计嵌套花括号的值，实测少算 9 处（2026-12-27 查出并已一并迁移）。
 *  计两类：
 *  ① **小写 DOM 标签**上的 title=——WKWebView 不渲染，是死提示（存量已迁完，钉死 0）；
 *  ② **成员表达式标签**（`Dialog.Title` / `Switch.Thumb` 这类点号形式）上的 title=——
 *     2026-12-27 补：这类是**外部库原语**，Radix 一律 `createElement(PRIMITIVE, {...props})`
 *     把未知 prop 直铺到 DOM 元素上，`title` 照样是死提示。此前按「大写组件不算」一刀切豁免，
 *     漏掉了 `pages/Skills.tsx` 的 SKILL.md 预览标题：那条路径被 `truncate` 截断、全文只挂在
 *     原生 title 上，等于**根本没有读回途径**（法条 §六：变长文案不许裸截断吞字）。
 *  本仓自有组件（Button / IconButton / InlineEdit / Tile / QueryError / ConfirmDialog …）
 *  的 title prop 不算——逐个核过，它们都真转成了 data-tip（Button 见 components/ui.tsx:337，
 *  IconButton :84，InlineEdit :69，Tile 见 pages/monitor/SysMonCards.tsx:85）。
 *  iframe 的 title 是框架的可访问名、且指针事件进不去子文档，故意排除。 */
function domTitleAttr() {
  let n = 0;
  for (const f of walk(SRC, /\.tsx$/)) {
    const src = readFileSync(f, "utf8");
    let i = 0;
    while (i < src.length) {
      if (src[i] !== "<") {
        i++;
        continue;
      }
      const head = /^<([a-zA-Z][a-zA-Z0-9.]*)/.exec(src.slice(i));
      if (!head) {
        i++;
        continue;
      }
      const tag = head[1];
      const attrsStart = i + head[0].length;
      let j = attrsStart;
      let depth = 0;
      let quote = null;
      while (j < src.length) {
        const c = src[j];
        if (quote) {
          if (c === quote) quote = null;
        } else if (c === '"' || c === "'") quote = c;
        else if (c === "{") depth++;
        else if (c === "}") depth--;
        else if (c === ">" && depth === 0) break;
        j++;
      }
      const attrs = src.slice(attrsStart, j);
      const hasTitle = /(^|\s)title=/.test(attrs);
      if (!hasTitle) {
        i = j < src.length ? j + 1 : i + 1;
        continue;
      }
      // ① 小写 DOM 标签（iframe 除外）；② 点号形式的库原语。自有大写组件不在此列（见函数注释）。
      if ((tag[0] === tag[0].toLowerCase() && tag !== "iframe") || tag.includes(".")) {
        n++;
        console.log(`    ${path.relative(SRC, f)}:${src.slice(0, i).split("\n").length}  <${tag}> 挂了原生 title=`);
      }
      i = j < src.length ? j + 1 : i + 1;
    }
  }
  return n;
}

/* ── i18n 两项的解析器 ───────────────────────────────────────────────────────
 * 口径与 2026-12-27 的人工复核版一致：括号/引号感知（模板串 `${}` 里的花括号不计深度）、
 * 认 `{ a, b }` 简写与 `name: value`、带展开（`...`）的调用点跳过（静态判不了）。
 * 这两条检测器都做过反证：临时注入一个重复键与一处缺参调用，计数确实跳红，随后还原。 */

/** 扫词典：key → [中, EN]（转义已还原）；同时收集重复键。 */
function dictTexts() {
  const src = readFileSync(path.join(SRC, "lib", "i18n.ts"), "utf8");
  const head = src.indexOf("const DICT");
  if (head < 0) return { map: new Map(), dupes: [] };
  const body = src.slice(head, src.indexOf("\n}", head));
  const map = new Map();
  const dupes = [];
  for (const m of body.matchAll(/"([A-Za-z][\w.]*)":\s*\[/g)) {
    const key = m[1];
    const from = m.index + m[0].length;
    let i = from;
    let depth = 1;
    while (i < body.length && depth > 0) {
      if (body[i] === "[") depth++;
      else if (body[i] === "]") depth--;
      i++;
    }
    const block = body.slice(from, i - 1);
    const strs = [];
    let q = null;
    let buf = "";
    for (let j = 0; j < block.length; j++) {
      const c = block[j];
      if (q) {
        if (c === "\\") {
          buf += block[j + 1] ?? "";
          j++;
          continue;
        }
        if (c === q) {
          strs.push(buf);
          buf = "";
          q = null;
          continue;
        }
        buf += c;
        continue;
      }
      if (c === '"' || c === "`") q = c;
    }
    if (map.has(key)) dupes.push(key);
    else map.set(key, strs.slice(0, 2));
  }
  return { map, dupes };
}

/** 解析 `ts()/tf()` 第二个实参（对象字面量）里提供的变量名；解析不动返回 null。 */
function providedVars(argText) {
  const s = argText.trim();
  if (!s.startsWith("{") || !s.endsWith("}")) return null;
  const inner = s.slice(1, -1);
  const parts = [];
  let depth = 0;
  let q = null;
  let buf = "";
  for (const ch of inner) {
    if (q) {
      buf += ch;
      if (ch === q) q = null;
      continue;
    }
    if (ch === '"' || ch === "`") {
      q = ch;
      buf += ch;
      continue;
    }
    if ("([{".includes(ch)) depth++;
    else if (")]}".includes(ch)) depth--;
    if (ch === "," && depth === 0) {
      parts.push(buf);
      buf = "";
      continue;
    }
    buf += ch;
  }
  if (buf.trim()) parts.push(buf);
  const keys = new Set();
  for (let raw of parts) {
    raw = raw.trim();
    if (!raw) continue;
    const kv = /^([A-Za-z_]\w*)\s*:/.exec(raw);
    if (kv) {
      keys.add(kv[1]);
      continue;
    }
    if (/^[A-Za-z_]\w*$/.test(raw)) {
      keys.add(raw);
      continue;
    }
    return null;
  }
  return keys;
}

/** i18n 调用点的键必须真在词典里。
 *
 *  `t()` 的语义是「缺 key 原样返回 key」（lib/i18n.ts 头部注释：漏译一眼可见，不许静默掉词），
 *  所以拼错一个字母不是崩溃、也不是空白，而是**界面上直接印出 `set.routingTitlee` 给用户看**。
 *  这类故障改一行就悄悄引入，且门禁全绿——正是「法条有、执行无」的典型，2026-12-27 立规当天实测 0。
 *
 *  只判**字面量**调用点（`t("a.b")` / `ts("a.b", …)` / `tf("a.b", …)`）。动态拼键
 *  （`t(`page.${k}`)`、`t(PAGES[page].titleKey)`、`t(SLOT_LABELS[key] ?? key)`）静态判不了，
 *  一律跳过——所以本条**只能防拼错，不能证明全覆盖**。
 *  反向也不做：「词典里零字面量调用点的键」实测 185 个，逐个查过绝大多数是上面那些间接调用在用，
 *  拿它当债会误报一片，故不设「死键」指标。
 */
function i18nMissingKeys() {
  const { map } = dictTexts();
  let n = 0;
  for (const f of code) {
    if (f.endsWith(path.join("lib", "i18n.ts"))) continue;
    const src = readFileSync(f, "utf8");
    for (const m of src.matchAll(/\b(?:t|ts|tf)\(\s*"([A-Za-z][\w.]*)"/g)) {
      if (map.has(m[1])) continue;
      n++;
      console.log(`    ${path.relative(SRC, f)}:${src.slice(0, m.index).split("\n").length}  键 "${m[1]}" 不在词典里`);
    }
  }
  return n;
}

/** 词典条目必须两元齐全且 EN 非空：半译条目切到 EN 就是缺字串或露中文。
 *  「EN 与中文全同」**不算**违规——实测 16 处全是品牌词/缩写（Skills / CPU / GPU / LLM / MoE）、
 *  语言名（中文 / EN）与纯占位模板（`· pid {pid}`、`{label} {status}`），本来就该长一样。
 *  立规当天实测违规 0（元数 ≠2、中文空、EN 空各 0），直接钉死。 */
function i18nHalfTranslated() {
  const { map } = dictTexts();
  let n = 0;
  for (const [key, texts] of map) {
    const zh = (texts[0] ?? "").trim();
    const en = (texts[1] ?? "").trim();
    if (!zh || !en) {
      n++;
      console.log(`    词典键 "${key}" 半译（中 "${zh.slice(0, 20)}" / EN "${en.slice(0, 20)}"）`);
    }
  }
  return n;
}

/** 模板里有 `{name}` 而调用点没传 → 界面会露出 `{name}` 字面量。 */
function interpMissing() {
  const { map } = dictTexts();
  const ph = /\{(\w+)\}/g;
  let n = 0;
  for (const f of code) {
    if (f.endsWith(path.join("lib", "i18n.ts"))) continue;
    const src = readFileSync(f, "utf8");
    for (const m of src.matchAll(/\b(?:ts|tf)\(\s*"([\w.]+)"\s*,/g)) {
      const texts = map.get(m[1]);
      if (!texts) continue; // 缺键不属本条（`t()` 原样返回 key，肉眼即可见）
      let i = m.index + m[0].length;
      let depth = 1;
      let q = null;
      while (i < src.length && depth > 0) {
        const c = src[i];
        if (q) {
          if (c === q) q = null;
        } else if (c === '"' || c === "`") q = c;
        else if ("([{".includes(c)) depth++;
        else if (")]}".includes(c)) depth--;
        i++;
      }
      const args = src.slice(m.index + m[0].length, i - 1);
      if (args.includes("...")) continue;
      const prov = providedVars(args);
      if (prov === null) continue;
      const need = new Set();
      for (const t of texts) for (const x of t.matchAll(ph)) need.add(x[1]);
      for (const w of need) {
        if (prov.has(w)) continue;
        n++;
        console.log(`    ${path.relative(SRC, f)}:${src.slice(0, m.index).split("\n").length}  ${m[1]} 缺 ${w}`);
      }
    }
  }
  return n;
}

function dictDupKeys() {
  const { dupes } = dictTexts();
  for (const k of new Set(dupes)) console.log(`    lib/i18n.ts  重复键 ${k}`);
  return dupes.length;
}

/**
 * 页面里硬编码的中文文案（i18n 法条：新增文案一律先进词典，不许页面里裸中文）。
 *
 * 为什么这片敢钉、上一片不敢：用 TypeScript AST 取「字符串字面量 / 模板片段 / JSX 文本」，
 * 注释根本不在 AST 里，所以不存在「剥注释剥错→拿假阳性红门禁」的风险。
 *
 * 三类豁免（都写死理由，不按文件放行）：
 *   1. 属性名 `keywords` —— 命令面板搜索词刻意中英并列，两种语言下都要搜得到；
 *   2. `new Error(...)` 的实参 —— 开发者误用断言，不是界面文案；
 *   3. `pages/halogen/models.ts` 里 `PARAM_HELP` 的 `desc` —— 中文兜底源，
 *      但**必须**有同键的英文 `hpHelp.<参数小写>`；缺英文才计违规（条件式豁免）。
 * 另放行 `MODEL_PRESET_PREFIX`（「模型·」）：它是与 halogen 引擎约定的预设命名空间，
 * `halctl.rs` 单测钉着 `"模型·Qwen4"`，翻译等于断匹配，不是文案。
 */
function cjkCopy() {
  const require = createRequire(path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "ui", "package.json"));
  const ts = require("typescript");
  const { map } = dictTexts();
  const han = /\p{Script=Han}/u;
  let n = 0;

  const nearestName = (node) => {
    let cur = node.parent;
    while (cur) {
      if (ts.isPropertyAssignment(cur) && cur.name) return cur.name.getText();
      if (ts.isVariableDeclaration(cur) && ts.isIdentifier(cur.name)) return cur.name.text;
      cur = cur.parent;
    }
    return "";
  };
  const inNewError = (node) => {
    let cur = node.parent;
    while (cur) {
      if (ts.isNewExpression(cur) && cur.expression.getText() === "Error") return true;
      cur = cur.parent;
    }
    return false;
  };

  for (const f of code) {
    if (f.endsWith(path.join("lib", "i18n.ts"))) continue;
    const text = readFileSync(f, "utf8");
    const sf = ts.createSourceFile(
      f,
      text,
      ts.ScriptTarget.Latest,
      true,
      f.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
    );
    const visit = (node) => {
      const isCopy =
        ts.isStringLiteral(node) ||
        ts.isNoSubstitutionTemplateLiteral(node) ||
        ts.isJsxText(node) ||
        ts.isTemplateHead(node) ||
        ts.isTemplateMiddle(node) ||
        ts.isTemplateTail(node);
      if (isCopy && han.test(node.getText(sf))) {
        const owner = nearestName(node);
        const rel = path.relative(SRC, f);
        let excuse = "";
        if (owner === "keywords") excuse = "搜索词双语并列";
        else if (inNewError(node)) excuse = "开发者断言";
        else if (owner === "MODEL_PRESET_PREFIX") excuse = "引擎预设命名空间";
        else if (rel.endsWith(path.join("pages", "halogen", "models.ts")) && owner === "desc") {
          // 条件式豁免：中文兜底必须有英文覆盖。
          // 层级是 PARAM_HELP → HALOGEN_XXX → { desc, values }，所以参数名要越过
          // desc/values 这层往上找第一个别的具名属性（取错层会让 26 条全变误报，已踩过）。
          let paramName = "";
          let up = node.parent;
          while (up) {
            if (ts.isPropertyAssignment(up) && up.name) {
              const nm = up.name.getText().replace(/"/g, "");
              if (nm !== "desc" && nm !== "values") {
                paramName = nm;
                break;
              }
            }
            up = up.parent;
          }
          const en = paramName ? map.get(`hpHelp.${paramName.toLowerCase()}`) : undefined;
          if (!en || !en[1]) excuse = "";
          else excuse = "中文兜底且有英文覆盖";
        }
        if (!excuse) {
          n++;
          const line = sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;
          console.log(`    ${rel}:${line}  裸中文（owner=${owner || "无"}）: ${node.getText(sf).replace(/\s+/g, " ").slice(0, 60)}`);
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(sf);
  }
  return n;
}

/** 超过 `max` 行的 UI 文件，按行数从多到少。 */
function bigFiles(max) {
  return walk(SRC, /\.tsx$/)
    .map((f) => [f, readFileSync(f, "utf8").split("\n").length])
    .filter((entry) => entry[1] > max)
    .sort((a, b) => b[1] - a[1]);
}

let bad = 0;
console.log("UI 债务度量（ui/src）\n");
for (const [name, fn, budget] of ROWS) {
  const now = fn();
  const over = now > budget;
  if (over) bad++;
  console.log(`  ${over ? "OVER" : "ok  "}  ${name.padEnd(34)} ${String(now).padStart(4)} / 预算 ${budget}`);
}
// >400 行只告警不失败：拆文件是持续收敛的事，硬失败会让每个小改动都得先还债。
const warn = bigFiles(400);
if (warn.length) {
  console.log(`\n提示：${warn.length} 个文件超过 400 行（计划 §6.1 目标），建议顺手再拆：`);
  for (const [f, n] of warn) console.log(`    ${String(n).padStart(4)} 行  ${path.relative(SRC, f)}`);
}

console.log(bad === 0 ? "\n全部在预算内" : `\n${bad} 项超预算`);
process.exit(bad === 0 ? 0 : 1);
