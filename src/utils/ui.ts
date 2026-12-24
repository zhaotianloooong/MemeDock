// 前端界面通用的小工具（不依赖 Tauri API）。

/** 把后端返回的 #rrggbb / #rgb 标签颜色转成带透明度的 rgba；无法识别时原样返回。 */
export function tagTint(color: string, alpha = 0.18): string {
  const raw = (color || "").trim();
  let hex = raw.startsWith("#") ? raw.slice(1) : raw;
  if (/^[0-9a-fA-F]{3}$/.test(hex)) {
    hex = hex
      .split("")
      .map((ch) => ch + ch)
      .join("");
  }
  if (/^[0-9a-fA-F]{6}$/.test(hex)) {
    const r = parseInt(hex.slice(0, 2), 16);
    const g = parseInt(hex.slice(2, 4), 16);
    const b = parseInt(hex.slice(4, 6), 16);
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  return raw || "transparent";
}

/** 标签圆点颜色：只接受安全的 CSS 颜色写法，避免把奇怪字符串塞进 style。 */
export function safeColor(color: string, fallback = "#818cf8"): string {
  const raw = (color || "").trim();
  if (/^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(raw)) return raw;
  if (/^(rgb|rgba|hsl|hsla)\([0-9.,%\s/]+\)$/.test(raw)) return raw;
  return fallback;
}

/** 判断事件目标是否为文本编辑控件（搜索框等保留原生输入与粘贴行为）。 */
export function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  return target.closest('[contenteditable="true"]') !== null;
}

function pad2(value: number): string {
  return value < 10 ? `0${value}` : String(value);
}

/** 毫秒时间戳 → 本地 YYYY-MM-DD HH:mm；空值显示占位符。 */
export function formatDateTime(ts: number | null | undefined, fallback = "—"): string {
  if (ts === null || ts === undefined || !Number.isFinite(ts) || ts <= 0) return fallback;
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return fallback;
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

const SOURCE_LABELS: Record<string, string> = {
  manual: "手动导入",
  drag: "拖拽导入",
  clipboard: "旧版导入",
  folder: "文件夹导入",
  qq: "QQ 同步",
  qq_sync: "QQ 同步",
  qq_roaming: "QQ 同步",
  qqsync: "QQ 同步",
  sync: "QQ 同步",
};

export function sourceTypeLabel(sourceType: string): string {
  const key = (sourceType || "").trim().toLowerCase();
  return SOURCE_LABELS[key] ?? (sourceType || "未知");
}

/** 生成一次导入/同步的 operationId，用于过滤进度事件。 */
export function newOperationId(prefix = "op"): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return `${prefix}-${crypto.randomUUID()}`;
    }
  } catch {
    // crypto.randomUUID 在非安全上下文可能不可用，退回时间戳 + 随机数。
  }
  return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}
