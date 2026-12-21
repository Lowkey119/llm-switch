// 「最近发送」标红/打钩态 + 批量删除（OK 单击标红、长按删标红/清空）。
import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { ipc } from "../lib/ipc";

export function useRecentPicks() {
  const qc = useQueryClient();
  const [picked, setPicked] = useState<string[]>([]);
  const remove = useMutation({
    mutationFn: (texts: string[]) => ipc<string[]>("prompt_recent_remove", { texts }),
    // 把后端返回的列表写回缓存（useRecent 用 staleTime: Infinity，不写回就不会刷新）。
    onSuccess: (list) => {
      qc.setQueryData(["prompt-recent"], list);
      setPicked([]);
    },
  });
  const toggle = (content: string) =>
    setPicked((p) => (p.includes(content) ? p.filter((x) => x !== content) : [...p, content]));
  const clear = () => setPicked([]);
  const markAll = (all: string[]) => setPicked([...all]);
  return { picked, toggle, clear, markAll, remove };
}
