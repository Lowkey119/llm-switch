/** 时间显示到分：本地工具看的多是近期记录，年份不占行宽。
 *  （设置页钥匙卡与机器卡共用——两处格式必须一致，别各自手抄。） */
export function fmtWhen(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}
