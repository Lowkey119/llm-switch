// 画布连线几何与渲染（从 Mapping.tsx 拆出，ui-budget 单文件预算）：
// 卡侧边中点 → 热点侧边中点的三次贝塞尔 + 箭头；布局一切变化由 ResizeObserver 兜住重画。
import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { zoomFactor } from "../../lib/zoom";
import { HOT_F, remoteAsset, type KeyDef } from "./keys";
import { wirePath, type Wire } from "./wires";
import type { KeyConfig } from "./KeyCard";

/** 与 Mapping 的 ButtonConfig 对齐的最小结构（只读 keys 判「已映射」）。 */
type ConfigLike = { keys: Record<string, KeyConfig | undefined> };

export function useMapWires(args: {
  keys: KeyDef[];
  profileId?: string | null;
  cachedConfig: () => ConfigLike;
  /** 按钮配置到位与否：数据晚到要重画一次（端点元素那时才挂载）。 */
  dataReady: boolean;
  hover: string | null;
  sel: string | null;
  /** 实物图量完图框的计数：图框变了必须重画。 */
  imgTick: number;
}) {
  const { keys, profileId, dataReady, hover, sel, imgTick } = args;
  const canvasRef = useRef<HTMLDivElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const cardRefs = useRef(new Map<string, HTMLDivElement>());
  const hotRefs = useRef(new Map<string, HTMLButtonElement>());
  // 中位列宽 = 画布行高 × 裁切图宽高比（draw 里量，remoteAsset 按档案取）：
  // 图 absolute 脱流不撑行，列宽得由行高反推，否则 auto 列塌成 0。
  const [imgW, setImgW] = useState(0);
  const [wires, setWires] = useState<Wire[]>([]);
  /** 上一次画出来的连线指纹（见 draw 里的等值短路）。 */
  const wiresRef = useRef("");
  // cachedConfig 挂 ref：draw 依赖不必追它的引用（每次渲染都是新闭包，追了等于没 memo）。
  const cfgRef = useRef(args.cachedConfig);
  cfgRef.current = args.cachedConfig;

  const draw = useCallback(() => {
    const cv = canvasRef.current;
    const svg = svgRef.current;
    if (!cv || !svg) return;
    const cr = cv.getBoundingClientRect();
    // getBoundingClientRect 返回缩放后（×zoom）尺寸；viewBox 与 path 坐标同乘 zoom 抵消，
    // 但 imgW 是文档空间宽度，必须换回文档高，否则 zoom≠1 时中位列被拉宽 z 倍（用户：缩放失真）。
    const z = zoomFactor() || 1;
    // viewBox 只在画布框真的变了才写回：RO 回调里直接改 DOM 布局会再喂一次 RO，自激的又一条腿。
    const vb = `0 0 ${cr.width} ${cr.height}`;
    if (svg.getAttribute("viewBox") !== vb) svg.setAttribute("viewBox", vb);
    // 中位列宽随画布高（= 行高）走：宽 = 文档高 × 宽高比（remoteAsset 按档案取）。
    // 同值不 setState，防 RO→setState→RO 回环。
    const w = Math.round((cr.height / z) * (remoteAsset(profileId)?.hotF ?? HOT_F));
    setImgW((v) => (v === w ? v : w));
    const out: Wire[] = [];
    for (const k of keys) {
      const cardEl = cardRefs.current.get(k.id);
      const hotEl = hotRefs.current.get(k.id);
      if (!cardEl || !hotEl) continue;
      const kr = cardEl.getBoundingClientRect();
      const hr = hotEl.getBoundingClientRect();
      const kc = cfgRef.current().keys[k.id];
      const mapped = !!kc && !!(kc.click || kc.double || kc.long);
      const y1 = kr.top + kr.height / 2 - cr.top;
      const hy = hr.top + hr.height / 2 - cr.top;
      const left = k.col === "l";
      const x1 = left ? kr.right - cr.left : kr.left - cr.left;
      const x2 = left ? hr.left - cr.left - 4 : hr.right - cr.left + 4;
      out.push({ id: k.id, ...wirePath(x1, y1, x2, hy, left), mapped });
    }
    // 等值才 setState：本函数挂在 ResizeObserver 上，而 setWires 每次都给新数组
    // = 必发一次重渲染 = 布局可能又变 = RO 再触发。虚拟键盘这类浮层一改动布局，
    // 这条链就自激，WebContent 直接吃满一核、整个窗口点不动（2026-11-25 实报卡死，
    // sample 出来是 click→microtask→JS 死循环）。指纹一致就什么都不做，链子当场断。
    const sig = JSON.stringify(out);
    if (sig !== wiresRef.current) {
      wiresRef.current = sig;
      setWires(out);
    }
  }, [keys, profileId]);

  useEffect(() => {
    const cv = canvasRef.current;
    if (!cv) return;
    draw();
    // rAF 合帧：同一帧里 RO 连报多次（浮层弹出、滚动条出现/消失、横滚）只画一次。
    let raf = 0;
    const ro = new ResizeObserver(() => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        draw();
      });
    });
    ro.observe(cv);
    return () => {
      if (raf) cancelAnimationFrame(raf);
      ro.disconnect();
    };
    // hover/sel/imgTick 也要重画：热点层在图框量出后才挂载（imgTick，比 RO 晚一个 React 周期），
    // 只挂 cv 的 RO 会拿到空/旧端点——连线连到图边的病根（用户 2026-11-20 抓）。
    // imgTick 现在只在图框真的变了才动（RemoteImage 里已去抖），不会再带着 effect 反复重挂。
  }, [draw, dataReady, hover, sel, imgTick]);

  return { canvasRef, svgRef, cardRefs, hotRefs, imgW, wires };
}

/** 连线 SVG 层：常显虚线（已映射键）+ 高亮实线（悬停优先、没悬停显选中）。 */
export function WireLayer({
  wires,
  active,
  svgRef,
}: {
  wires: Wire[];
  active: string | null;
  svgRef: RefObject<SVGSVGElement>;
}) {
  return (
    <svg ref={svgRef} aria-hidden="true" className="pointer-events-none absolute inset-0 z-0 h-full w-full">
      {/* 两类线（用户 2026-11-20 拍板，原型回灌时保留）：① 常显虚线——三槽有任一映射的键，
          行↔实物键平时就牵着，一眼看清哪些键绑了、绑在哪；没映射的键不连。
          ② 高亮实线——悬停优先、没悬停显选中，荧光青加箭头，压在虚线之上、互不影响。 */}
      {wires.map((w) =>
        w.id !== active && w.mapped ? (
          <path
            key={w.id}
            d={w.d}
            fill="none"
            className="stroke-[var(--key-hl)]/45"
            strokeWidth={2.5}
            strokeDasharray="7 6"
          />
        ) : null,
      )}
      {wires.map((w) =>
        w.id === active ? (
          <g key={w.id} className="stroke-[var(--key-hl)]">
            <path d={w.d} fill="none" strokeWidth={4} />
            <path d={w.arrow} fill="none" strokeWidth={3.5} />
          </g>
        ) : null,
      )}
    </svg>
  );
}
