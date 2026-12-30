import type { SVGProps } from "react";

const base = (props: SVGProps<SVGSVGElement>) => ({
  width: 18,
  height: 18,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.7,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  ...props,
});

export const IconBackend = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="3" y="4" width="18" height="6" rx="1.5" />
    <rect x="3" y="14" width="18" height="6" rx="1.5" />
    <path d="M7 7h.01M7 17h.01" />
  </svg>
);




export const IconMonitor = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M3 12h4l2 5 4-10 2 5h6" />
  </svg>
);


export const IconSkills = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M12 2l2.4 5.6L20 8l-4 4 1 6-5-2.8L7 18l1-6-4-4 5.6-.4L12 2z" />
  </svg>
);


export const IconConsole = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M3 9h18M6.5 6.5h.01M9 6.5h.01" />
  </svg>
);

/** 代理（可接管客户端）：小机器人头。 */
export const IconAgents = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="4" y="8" width="16" height="11" rx="3" />
    <path d="M12 8V5M9.5 5h5" />
    <circle cx="9.5" cy="13" r="1" />
    <circle cx="14.5" cy="13" r="1" />
    <path d="M9.5 16h5" />
  </svg>
);











export const IconSettings = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="3" />
    <path d="M19 12a7 7 0 00-.1-1.2l2-1.5-2-3.4-2.3 1a7 7 0 00-2-1.2L14.2 3h-4l-.4 2.5a7 7 0 00-2 1.2l-2.3-1-2 3.4 2 1.5A7 7 0 005 12c0 .4 0 .8.1 1.2l-2 1.5 2 3.4 2.3-1a7 7 0 002 1.2l.4 2.5h4l.4-2.5a7 7 0 002-1.2l2.3 1 2-3.4-2-1.5c.1-.4.1-.8.1-1.2z" />
  </svg>
);

export const IconSun = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="4" />
    <path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
  </svg>
);

export const IconMoon = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M21 12.8A8.5 8.5 0 1 1 11.2 3a6.8 6.8 0 0 0 9.8 9.8z" />
  </svg>
);

/** 「有流量自动弹出速率线」开关：一条速率线 + 右端向上弹出的箭头。 */
export const IconFlowAuto = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M2 14h3l2.5-6L10 16l2-5h3" />
    <path d="M19.5 15V7.5M17 10l2.5-2.5L22 10" />
  </svg>
);


/** 主题「跟随系统」档：半明半暗的圆（对比度符号），与日/月同一族线条。
 *  三态按钮（深绿/暖白/跟随系统）里代表 auto 那一档。 */
export const IconThemeAuto = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="9" />
    <path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor" stroke="none" />
  </svg>
);

/** 展开用的右尖角（配合 group-open / rotate 类名使用）。 */
export const IconChevron = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M9 6l6 6-6 6" />
  </svg>
);

/** 探活（⟳）。 */
export const IconRefresh = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M20 12a8 8 0 1 1-2.34-5.66" />
    <path d="M20 4v4h-4" />
  </svg>
);

export const IconPencil = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M12 20h9" />
    <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
  </svg>
);

/** 格式化（魔棒 + 星芒，P3-6：原先用 emoji 当功能图标）。 */
export const IconWand = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M3 21l10-10" />
    <path d="M15 3l1.4 3.1L19.5 7.5l-3.1 1.4L15 12l-1.4-3.1L10.5 7.5l3.1-1.4L15 3Z" />
    <path d="M19.5 15.5v3" />
    <path d="M18 17h3" />
  </svg>
);


export const IconTrash = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14" />
  </svg>
);

/** 锁（受保护资源：删不掉，点它只为问一句「为什么」）。 */
export const IconLock = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="4" y="10.5" width="16" height="10" rx="2" />
    <path d="M8 10.5V7a4 4 0 0 1 8 0v3.5" />
  </svg>
);

/** 悬浮窗（画中画：大窗 + 右下角小浮窗）。 */
export const IconFloat = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="3" y="5" width="18" height="14" rx="2" />
    <rect x="12" y="11.5" width="8" height="6" rx="1.5" />
  </svg>
);

/** 悬浮窗「隐藏」态（大窗 + 右下角 ✕）：顶栏开关随状态换图标，语义 = 点击隐藏。 */
export const IconFloatHide = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="3" y="5" width="18" height="14" rx="2" />
    <path d="M13.5 13l5 4M18.5 13l-5 4" />
  </svg>
);

/** 资源悬浮小窗（顶栏快捷开关）：小窗里一条脉搏线，语义 = CPU/内存监视。 */
export const IconSysFloat = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="4" y="6" width="16" height="12" rx="2" />
    <path d="M7 13l2.5-3 2.5 3 2.5-4 2.5 4" />
  </svg>
);


export const IconCheck = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="9" />
    <path d="M8.5 12.5l2.5 2.5 4.5-5" />
  </svg>
);

export const IconAlert = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="9" />
    <path d="M12 7.5v5.5M12 16.3h.01" />
  </svg>
);

export const IconInfo = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="9" />
    <path d="M12 11v5.5M12 7.7h.01" />
  </svg>
);

export const IconClose = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M6.5 6.5l11 11M17.5 6.5l-11 11" />
  </svg>
);

export const IconSearch = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="11" cy="11" r="6.5" />
    <path d="M16 16l4.5 4.5" />
  </svg>
);

export const IconZoom = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="10.5" cy="10.5" r="6" />
    <path d="M15 15l4.5 4.5" />
    <path d="M8 10.5h5" />
  </svg>
);

export const IconCopy = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <rect x="9" y="9" width="11" height="11" rx="2" />
    <path d="M15 5.5H6a1.5 1.5 0 0 0-1.5 1.5v9" />
  </svg>
);

/* U2 那两个图标（品牌标记 + 折叠钮）已随产品决定退役，别照着旧注释再画一份：
   品牌标记换成 `components/Rail.tsx` 的 `BrandMark`（用户 2026-11-20 拍板重画的渐变字标，
   不属线性族）；折叠钮随「边条取消折叠」（bdf1bc8，⌘n 徽标改悬停 tooltip）一起退役，
   图标本体在迁出片（b91492a）删净，这里只留一行去向记录（铁律 3：不留平行实现）。 */

/* ui_01 原型回灌 U11：把散在页面里顶替图标的 unicode 字形收进同一族
   （同一 strokeWidth 1.7、圆头、fill none）。字形当图标有两个硬伤：读屏念不出（或念成
   「黑圆点」），且 WKWebView 不渲染 title，原先挂在旁边的解释本来就是空的。 */

/** 折叠指示：收起朝右、展开转 90° 朝下（旋向口径同 BackendRowItem）。
    页面上原先是 ▾/▸ 两个字符，五处各写一遍。 */
export const IconCaret = ({
  open = false,
  className = "",
  ...p
}: SVGProps<SVGSVGElement> & { open?: boolean }) => (
  <IconChevron width={12} height={12} {...p} className={`shrink-0 ${open ? "rotate-90" : ""} ${className}`.trim()} />
);

/** 新增一行（原先是「+ 添加模型」那个加号字符）。 */
export const IconPlus = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M12 5v14M5 12h14" />
  </svg>
);


/** 有任务在跑时的转圈（后台任务托盘）。底圈是轨道、只压不承载信息的装饰，压暗不许用在文字上。 */
export const IconSpinner = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <circle cx="12" cy="12" r="9" opacity="0.25" />
    <path d="M21 12a9 9 0 0 0-9-9" />
  </svg>
);

/* ui_01 原型回灌 U4：表头排序标记（未排序态的双向箭头；已排序态复用 IconChevron 转向）。 */

export const IconSort = (p: SVGProps<SVGSVGElement>) => (
  <svg {...base(p)}>
    <path d="M8 10l4-4 4 4" />
    <path d="M8 14l4 4 4-4" />
  </svg>
);
