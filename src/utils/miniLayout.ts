/**
 * 迷你窗纯计算逻辑：不依赖 Vue/DOM，便于单元测试与复用。
 * 自适应列数、分页夹取与方向键跨行都只在这里定义一份，避免虚拟网格和键盘导航各写死一套。
 */
export type MiniLayoutMode = "auto" | "fixed";
export type MiniTileDensity = "compact" | "normal" | "large";
export type MiniPageMode = "pagination" | "infinite";
export type MiniVisibilityMode = "click_hide" | "stay_open" | "blur_hide";
export type GridArrowKey = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight";

export const MINI_GRID_GAP = 8;
export const MINI_GRID_PADDING = 8;
export const MINI_MIN_COLUMNS = 2;
export const MINI_MAX_COLUMNS = 10;
export const MINI_FIXED_COLS_MIN = 3;
export const MINI_FIXED_COLS_MAX = 8;
export const MINI_DEFAULT_COLUMNS = 4;
export const MINI_PAGE_SIZES: readonly number[] = [24, 48, 60, 100];
export const MINI_TARGET_TILE_SIZE: Readonly<Record<MiniTileDensity, number>> = {
  compact: 68,
  normal: 84,
  large: 108,
};

export function normalizeVisibilityMode(value: unknown): MiniVisibilityMode {
  return value === "stay_open" || value === "blur_hide" || value === "click_hide" ? value : "click_hide";
}

export function normalizeDensity(value: unknown): MiniTileDensity {
  return value === "compact" || value === "large" || value === "normal" ? value : "normal";
}

export function normalizeLayoutMode(value: unknown): MiniLayoutMode {
  return value === "fixed" ? "fixed" : "auto";
}

export function normalizePageMode(value: unknown): MiniPageMode {
  return value === "infinite" ? "infinite" : "pagination";
}

export function clampInteger(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, Math.trunc(value)));
}

/**
 * auto：clamp(floor((containerWidth + gap) / (targetTileSize + gap)), 2, 10)。
 * 拉宽窗口只会增加列数，卡片保持目标宽度附近而不是无限放大；fixed：夹取到 3..=8。
 */
export function computeMiniColumns(
  containerWidth: number,
  layoutMode: unknown = "auto",
  density: unknown = "normal",
  fixedCols: unknown = MINI_DEFAULT_COLUMNS,
): number {
  if (normalizeLayoutMode(layoutMode) === "fixed") {
    const raw = typeof fixedCols === "number" ? fixedCols : Number(fixedCols);
    return clampInteger(raw, MINI_FIXED_COLS_MIN, MINI_FIXED_COLS_MAX);
  }
  const width = Number.isFinite(containerWidth) ? Math.max(0, containerWidth) : 0;
  const target = MINI_TARGET_TILE_SIZE[normalizeDensity(density)];
  const fitted = Math.floor((width + MINI_GRID_GAP) / (target + MINI_GRID_GAP));
  return clampInteger(fitted, MINI_MIN_COLUMNS, MINI_MAX_COLUMNS);
}

/**
 * 方向键移动真实网格中的选中索引。左右跨行按线性相邻项，上下按当前 columns 整行移动，边界夹取。
 */
export function moveGridSelection(index: number, key: GridArrowKey, itemCount: number, columns: number): number {
  if (!Number.isFinite(itemCount) || itemCount <= 0) return -1;
  const count = Math.trunc(itemCount);
  const cols = clampInteger(columns, 1, Math.max(1, count));
  const current = Number.isFinite(index) && index >= 0 ? Math.min(Math.trunc(index), count - 1) : -1;
  // 未选中任何表情时，按任意方向键都从当前页第一张开始；绝不越界翻页或绕回末尾。
  if (current < 0) return 0;
  let next = current;
  if (key === "ArrowDown") next = current + cols;
  else if (key === "ArrowUp") next = current - cols;
  else if (key === "ArrowRight") next = current + 1;
  else next = current - 1;
  return Math.max(0, Math.min(count - 1, next));
}

export function totalPageCount(totalItems: number, pageSize: number): number {
  const size = Number.isFinite(pageSize) && pageSize > 0 ? Math.max(1, Math.trunc(pageSize)) : 48;
  const total = Number.isFinite(totalItems) && totalItems > 0 ? Math.trunc(totalItems) : 0;
  return Math.max(1, Math.ceil(total / size));
}

/** 将任意页码夹取到 1..=totalPages；totalPages 至少为 1，NaN 视为第 1 页。 */
export function clampPage(page: number, totalPages: number): number {
  const pages = Math.max(1, Number.isFinite(totalPages) ? Math.trunc(totalPages) : 1);
  if (!Number.isFinite(page)) return 1;
  return Math.min(pages, Math.max(1, Math.trunc(page)));
}

/** 页码框按 Enter 的解析：支持整数（含超界值），空串/非数字/小数返回 null 表示不跳页。 */
export function parsePageInput(raw: string, totalPages: number): number | null {
  const text = raw.trim();
  if (!/^[+-]?\d+$/.test(text)) return null;
  const value = Number(text);
  if (!Number.isFinite(value)) return null;
  return clampPage(value, totalPages);
}

/** 保证当前标签完整可见所需的新 scrollLeft（两侧保留 padding）。 */
export function scrollLeftToReveal(
  itemStart: number,
  itemEnd: number,
  currentScroll: number,
  viewportWidth: number,
  padding = 10,
): number {
  // 左侧露出不足：只向左回滚到目标起点前留白处（是否到达容器末尾由真实 scrollWidth 再夹取）。
  if (itemStart < currentScroll + padding) return Math.max(0, itemStart - padding);
  // 右侧露出不足：向右滚到目标终点后仍保留 padding，必要时由浏览器夹取到真实最大 scrollLeft。
  if (itemEnd > currentScroll + viewportWidth - padding) return Math.max(0, itemEnd - viewportWidth + padding);
  return currentScroll;
}

export type CategoryIconView =
  | { kind: "svg"; name: string; source: string }
  | { kind: "emoji"; value: string; source: string };

const CATEGORY_ICON_ALIASES: Readonly<Record<string, string>> = {
  inbox: "inbox",
  cloud: "cloud",
  heart: "heart",
  clock: "clock",
  flame: "flame",
  fire: "flame",
  folder: "folder",
  tag: "tag",
  star: "star",
  image: "image",
  photo: "image",
  picture: "image",
  chat: "chat",
  message: "chat",
  qq: "chat",
  sparkles: "sparkles",
  ai: "sparkles",
  grid: "grid",
  all: "grid",
  trash: "trash",
  eye: "eye",
};

/** 分类 icon 存的是语义名或 emoji，统一转成 SVG 图标名或单个图形符号，绝不把 "inbox"/"cloud" 当正文显示。 */
export function resolveCategoryIcon(raw: string): CategoryIconView {
  const source = raw.trim();
  const mapped = CATEGORY_ICON_ALIASES[source.toLowerCase()];
  if (mapped) return { kind: "svg", name: mapped, source };
  // 纯 ASCII 的未知语义名（例如旧版本的 "sticker"）回退文件夹；含非 ASCII 的短字符串按 emoji 显示。
  if (source.length > 0 && source.length <= 8 && /[^\x00-\x7F]/.test(source)) {
    return { kind: "emoji", value: source, source };
  }
  return { kind: "svg", name: "folder", source };
}

// ---------- 主窗口布局（与迷你窗复用同一套自适应思路，但目标宽度/边界独立） ----------
export type MainLayoutMode = "auto" | "fixed";
export type MainTileDensity = "compact" | "normal" | "large";
export const MAIN_GRID_GAP = 12;
export const MAIN_MIN_COLUMNS = 2;
export const MAIN_MAX_COLUMNS = 12;
export const MAIN_FIXED_COLS_MIN = 3;
export const MAIN_FIXED_COLS_MAX = 12;
export const MAIN_DEFAULT_COLUMNS = 6;
export const MAIN_TARGET_TILE_SIZE: Readonly<Record<MainTileDensity, number>> = {
  compact: 88,
  normal: 132,
  large: 168,
};

export function normalizeMainLayoutMode(value: unknown): MainLayoutMode {
  return value === "fixed" ? "fixed" : "auto";
}

export function normalizeMainDensity(value: unknown): MainTileDensity {
  return value === "compact" || value === "large" || value === "normal" ? value : "normal";
}

export function normalizeMainFixedCols(value: unknown): number | null {
  if (value === null || value === undefined || value === "") return null;
  const raw = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(raw)) return null;
  return clampInteger(raw, MAIN_FIXED_COLS_MIN, MAIN_FIXED_COLS_MAX);
}

/**
 * 主窗口中栏按真实宽度实时计算列数：auto 跟随密度目标卡片宽度，fixed 使用给定 3..=12 列；
 * 无论当前宽度算出多少列，都不再回退到旧的固定 3 列。
 */
export function computeMainColumns(
  containerWidth: number,
  layoutMode: unknown = "auto",
  density: unknown = "normal",
  fixedCols: unknown = MAIN_DEFAULT_COLUMNS,
): number {
  if (normalizeMainLayoutMode(layoutMode) === "fixed") {
    const raw = typeof fixedCols === "number" ? fixedCols : Number(fixedCols);
    return clampInteger(Number.isFinite(raw) ? raw : MAIN_DEFAULT_COLUMNS, MAIN_FIXED_COLS_MIN, MAIN_FIXED_COLS_MAX);
  }
  const width = Number.isFinite(containerWidth) ? Math.max(0, containerWidth) : 0;
  const target = MAIN_TARGET_TILE_SIZE[normalizeMainDensity(density)];
  const fitted = Math.floor((width + MAIN_GRID_GAP) / (target + MAIN_GRID_GAP));
  return clampInteger(fitted, MAIN_MIN_COLUMNS, MAIN_MAX_COLUMNS);
}

// ---------- 迷你窗悬停对角预览（纯几何，供浮层和单元测试共用） ----------
export interface HoverPreviewPlacement {
  /** 预览框所在水平侧/垂直侧，均与悬停卡片中心所在象限相反。 */
  horizontal: "left" | "right";
  vertical: "top" | "bottom";
  left: number;
  top: number;
  width: number;
  height: number;
  maxWidth: number;
  maxHeight: number;
  margin: number;
}

/**
 * 以「当前悬停卡片中心」而非鼠标实时像素判定象限，鼠标在卡片内移动时结果保持稳定。
 * 容器宽高必须来自真实可视区域；最大宽 min(220px, 58%)、最大高 min(220px, 60%)，四周留 8px。
 */
export function computeHoverPreviewPlacement(
  containerWidth: number,
  containerHeight: number,
  cardCenterX: number,
  cardCenterY: number,
  margin = 8,
): HoverPreviewPlacement {
  const width = Number.isFinite(containerWidth) && containerWidth > 0 ? containerWidth : 0;
  const height = Number.isFinite(containerHeight) && containerHeight > 0 ? containerHeight : 0;
  const safeMargin = Number.isFinite(margin) ? Math.max(0, margin) : 8;
  const maxWidth = Math.max(0, Math.min(220, width * 0.58));
  const maxHeight = Math.max(0, Math.min(220, height * 0.6));
  const boxWidth = Math.min(maxWidth, Math.max(0, width - safeMargin * 2));
  const boxHeight = Math.min(maxHeight, Math.max(0, height - safeMargin * 2));
  const centerX = Number.isFinite(cardCenterX) ? cardCenterX : width / 2;
  const centerY = Number.isFinite(cardCenterY) ? cardCenterY : height / 2;
  // 卡片中心在左半边 → 浮层到右侧，在右半边 → 到左侧；上→下、下→上。
  const horizontal: "left" | "right" = centerX < width / 2 ? "right" : "left";
  const vertical: "top" | "bottom" = centerY < height / 2 ? "bottom" : "top";
  const rawLeft = horizontal === "right" ? width - boxWidth - safeMargin : safeMargin;
  const rawTop = vertical === "bottom" ? height - boxHeight - safeMargin : safeMargin;
  const left = Math.max(0, Math.min(Math.max(0, width - boxWidth), rawLeft));
  const top = Math.max(0, Math.min(Math.max(0, height - boxHeight), rawTop));
  return { horizontal, vertical, left, top, width: boxWidth, height: boxHeight, maxWidth, maxHeight, margin: safeMargin };
}

// ---------- 双端最后浏览位置与页码（SQLite settings 持久化前的编解码/夹取/LRU） ----------
export const BROWSE_STATE_VERSION = 1;
export const MAX_BROWSE_PAGE_KEYS = 50;
export const BROWSE_SMART_VIEWS = ["all", "frequent", "recent", "favorite", "trashed"] as const;
export type BrowseSmartView = (typeof BROWSE_SMART_VIEWS)[number];
export interface BrowseState {
  smartView: BrowseSmartView;
  categoryId: number | null;
  /** 仅当激活标签筛选时出现：独立维度，可与智能视图 / 分类叠加，不写入 smart/cat 视图位置。 */
  tagId?: number | null;
  /** 键为 smart:<view>、cat:<id> 或 tag:<id>；对象键顺序即最近使用顺序（旧→新），超过 50 个淘汰最旧。 */
  pagesByView: Record<string, number>;
}

export function defaultBrowseState(): BrowseState {
  return { smartView: "all", categoryId: null, pagesByView: {} };
}

export function isBrowseKey(raw: unknown): raw is string {
  return typeof raw === "string" && (/^smart:(all|frequent|recent|favorite|trashed)$/.test(raw) || /^cat:[1-9]\d*$/.test(raw) || /^tag:[1-9]\d*$/.test(raw));
}

/** 标签筛选使用独立的 tag:<id> 页码键（无论叠加在哪个视图/分类上），不覆盖普通 smart/cat 页码记忆。 */
export function browseKeyFor(smartView: string, categoryId: number | null | undefined, tagId?: number | null): string {
  if (typeof tagId === "number" && Number.isSafeInteger(tagId) && tagId > 0) return "tag:" + tagId;
  if (categoryId !== null && categoryId !== undefined) return "cat:" + Math.max(1, Math.trunc(Number(categoryId) || 1));
  return "smart:" + (BROWSE_SMART_VIEWS.includes(smartView as BrowseSmartView) ? smartView : "all");
}

export function normalizeBrowseState(raw: unknown): BrowseState {
  let source: unknown = raw;
  if (typeof raw === "string") {
    try {
      source = JSON.parse(raw);
    } catch {
      return defaultBrowseState();
    }
  }
  if (!source || typeof source !== "object" || Array.isArray(source)) return defaultBrowseState();
  const input = source as Record<string, unknown>;
  const smartView = BROWSE_SMART_VIEWS.includes(input.smartView as BrowseSmartView) ? (input.smartView as BrowseSmartView) : "all";
  const rawCategory = input.categoryId;
  const categoryId = typeof rawCategory === "number" && Number.isSafeInteger(rawCategory) && rawCategory > 0 ? rawCategory : null;
  const rawTag = input.tagId;
  const tagId = typeof rawTag === "number" && Number.isSafeInteger(rawTag) && rawTag > 0 ? rawTag : null;
  const pages: Record<string, number> = {};
  const rawPages = input.pagesByView;
  if (rawPages && typeof rawPages === "object" && !Array.isArray(rawPages)) {
    for (const [key, value] of Object.entries(rawPages as Record<string, unknown>)) {
      if (!isBrowseKey(key)) continue;
      if (typeof value !== "number" || !Number.isFinite(value) || value < 1) continue;
      // 重复键在 normalize 时不主动重排；最新写入顺序由 touchBrowsePage 维护。
      pages[key] = Math.trunc(value);
    }
  }
  const keys = Object.keys(pages);
  if (keys.length > MAX_BROWSE_PAGE_KEYS) {
    for (const key of keys.slice(0, keys.length - MAX_BROWSE_PAGE_KEYS)) delete pages[key];
  }
  // 未启用标签筛选时保持旧版三键形状，避免无标签的旧状态在往返后多出无意义字段。
  return tagId !== null ? { smartView, categoryId, tagId, pagesByView: pages } : { smartView, categoryId, pagesByView: pages };
}

export function parseBrowseState(raw: string | null | undefined): BrowseState {
  return raw ? normalizeBrowseState(raw) : defaultBrowseState();
}

export function serializeBrowseState(state: unknown): string {
  return JSON.stringify(normalizeBrowseState(state));
}

/** 记录某视图的最新页码，并把该键标记为最近使用；超过上限时按 LRU 淘汰最久未用键。 */
export function touchBrowsePage(state: BrowseState, viewKey: string, page: number): BrowseState {
  const next = normalizeBrowseState(state);
  if (!isBrowseKey(viewKey) || !Number.isFinite(page) || page < 1) return next;
  const entries = Object.entries(next.pagesByView).filter(([key]) => key !== viewKey);
  entries.push([viewKey, Math.trunc(page)]);
  while (entries.length > MAX_BROWSE_PAGE_KEYS) entries.shift();
  next.pagesByView = Object.fromEntries(entries);
  return next;
}

/** 纯查询不改变 LRU 顺序。 */
export function savedBrowsePage(state: unknown, viewKey: string): number {
  const normalized = normalizeBrowseState(state);
  const value = normalized.pagesByView[viewKey];
  return typeof value === "number" && Number.isFinite(value) && value >= 1 ? Math.trunc(value) : 1;
}

export function withBrowseLocation(state: BrowseState, smartView: string, categoryId: number | null, tagId: number | null = null): BrowseState {
  const next = normalizeBrowseState(state);
  next.categoryId = typeof categoryId === "number" && Number.isSafeInteger(categoryId) && categoryId > 0 ? categoryId : null;
  next.smartView = next.categoryId !== null ? "all" : (BROWSE_SMART_VIEWS.includes(smartView as BrowseSmartView) ? (smartView as BrowseSmartView) : "all");
  if (typeof tagId === "number" && Number.isSafeInteger(tagId) && tagId > 0) next.tagId = tagId;
  else delete next.tagId;
  return next;
}

/**
 * 计算实际展示页码：搜索中或无限滚动 → 1；分页 → clamp(记住的页, 1, max(1,totalPages))。
 * 不改写 pagesByView，所以搜索翻页不会覆盖普通浏览页，清空搜索即可恢复原页。
 */
export function resolveBrowsePage(
  state: unknown,
  options: { smartView: string; categoryId: number | null; tagId?: number | null; searching: boolean; totalItems: number; pageSize: number; pageMode?: string },
): number {
  if (options.searching || options.pageMode === "infinite") return 1;
  const key = browseKeyFor(options.smartView, options.categoryId, options.tagId);
  return clampPage(savedBrowsePage(state, key), totalPageCount(options.totalItems, options.pageSize));
}

// ---------- 主窗口框选：矩形相交、选区合并与分类拖拽排序 ----------
export interface MarqueeRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** 把拖拽起点/终点（允许反向）规范为 left<=right、top<=bottom。 */
export function normalizeMarqueeRect(x1: number, y1: number, x2: number, y2: number): MarqueeRect {
  return { left: Math.min(x1, x2), top: Math.min(y1, y2), right: Math.max(x1, x2), bottom: Math.max(y1, y2) };
}

/** 仅面积大于 0 才命中；边/角刚好相切不算选中，避免从间隙擦过误触。 */
export function marqueeRectsIntersect(a: MarqueeRect, b: MarqueeRect): boolean {
  if (![a.left, a.top, a.right, a.bottom, b.left, b.top, b.right, b.bottom].every(Number.isFinite)) return false;
  return Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 0;
}

export function marqueeHitIds(rect: MarqueeRect, cards: ReadonlyArray<{ id: number; rect: MarqueeRect }>): number[] {
  return cards.filter((card) => marqueeRectsIntersect(rect, card.rect)).map((card) => card.id);
}

/**
 * 普通框选：只保留本次矩形命中的卡片（按网格顺序）。
 * Ctrl/Shift 框选：以按下时的选区为基准切换命中项，未命中的原有选区保持不动。
 */
export function nextMarqueeSelection(baseline: readonly number[], hits: readonly number[], toggle: boolean): number[] {
  const uniqueHits = Array.from(new Set(hits));
  if (!toggle) return uniqueHits;
  const base = Array.from(new Set(baseline));
  const hitSet = new Set(uniqueHits);
  return [...base.filter((id) => !hitSet.has(id)), ...uniqueHits.filter((id) => !base.includes(id))];
}

/** 分类排序：把 source 移到 target 前/后；输入/目标非法时返回原顺序。 */
export function reorderCategoryIds(ids: readonly number[], sourceId: number, targetId: number | null, placeAfter = false): number[] {
  if (sourceId === targetId || targetId === null || !ids.includes(sourceId) || !ids.includes(targetId)) return [...ids];
  const remaining = ids.filter((id) => id !== sourceId);
  const targetIndex = remaining.indexOf(targetId);
  remaining.splice(targetIndex + (placeAfter ? 1 : 0), 0, sourceId);
  return remaining;
}

/** 迷你窗尺寸：与后端 settings::clamp_window_* 保持一致，最终还会被当前显示器工作区夹取。 */
export const MINI_WINDOW_WIDTH_MIN = 360;
export const MINI_WINDOW_WIDTH_MAX = 1400;
export const MINI_WINDOW_HEIGHT_MIN = 400;
export const MINI_WINDOW_HEIGHT_MAX = 1100;
export const MINI_WINDOW_DEFAULT_WIDTH = 540;
export const MINI_WINDOW_DEFAULT_HEIGHT = 640;
export function clampMiniWindowSize(width: unknown, height: unknown): { width: number; height: number } {
  const numericWidth = typeof width === "number" ? width : Number(width);
  const numericHeight = typeof height === "number" ? height : Number(height);
  return {
    width: clampInteger(Number.isFinite(numericWidth) ? Math.round(numericWidth) : Number.NaN, MINI_WINDOW_WIDTH_MIN, MINI_WINDOW_WIDTH_MAX),
    height: clampInteger(Number.isFinite(numericHeight) ? Math.round(numericHeight) : Number.NaN, MINI_WINDOW_HEIGHT_MIN, MINI_WINDOW_HEIGHT_MAX),
  };
}

export type MiniArrowIntent = "none" | "move-selection";
export type MiniPageTurnIntent = -1 | 0 | 1;
export interface MiniArrowInput {
  pageMode: MiniPageMode;
  key: string;
  composing: boolean;
  keyCode: number;
  popupOpen: boolean;
  pageInputFocused: boolean;
  editableTarget: boolean;
  searchInputFocused: boolean;
  searchQuery: string;
  selectionBlocked: boolean;
  itemCount: number;
}
/**
 * 四向方向键路由（不碰 DOM）：全部用于当前页网格内选图；翻页只由 Alt+←/→（或鼠标侧键）单独处理。
 * 搜索框聚焦且框内有文字时，←/→ 保留给光标移动；搜索框为空、↑/↓、或焦点不在搜索框时方向键用于选图。
 * 其它可编辑控件、页码框、弹层或输入法组合期间不抢键。
 */
export function resolveMiniArrowIntent(input: MiniArrowInput): MiniArrowIntent {
  if (input.composing || input.keyCode === 229 || input.popupOpen || input.pageInputFocused) return "none";
  const horizontal = input.key === "ArrowLeft" || input.key === "ArrowRight";
  const vertical = input.key === "ArrowUp" || input.key === "ArrowDown";
  if (!horizontal && !vertical) return "none";
  if (input.itemCount <= 0 || input.selectionBlocked) return "none";
  if (input.searchInputFocused) {
    // 搜索框内有文字时左右键留给光标；空搜索框或上下键仍用于选图。
    if (horizontal && input.searchQuery.trim() !== "") return "none";
    return "move-selection";
  }
  if (input.editableTarget) return "none";
  return "move-selection";
}

/** 翻页后或首次载入后的默认选中：新页第一张；空页不选中。 */
export function defaultSelectionAfterLoad(itemCount: number): number {
  return Number.isFinite(itemCount) && itemCount > 0 ? 0 : -1;
}

export interface MiniAltPageInput {
  altKey: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  key: string;
  composing?: boolean;
  keyCode?: number;
}
/** Alt+←/→：上一页/下一页；带 Ctrl/Meta/Shift 或输入法组合中不吞键。返回 0 表示不处理。 */
export function resolveMiniAltPageIntent(input: MiniAltPageInput): MiniPageTurnIntent {
  if (!input.altKey || input.ctrlKey || input.metaKey || input.shiftKey) return 0;
  if (input.composing || input.keyCode === 229) return 0;
  if (input.key === "ArrowLeft") return -1;
  if (input.key === "ArrowRight") return 1;
  return 0;
}

export interface MiniMousePageInput {
  button: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
}
/** 鼠标侧键：XButton 后退(3) = 上一页，XButton 前进(4) = 下一页；其余鼠标键返回 0。 */
export function resolveMiniMousePageIntent(input: MiniMousePageInput): MiniPageTurnIntent {
  if (input.button === 3) return -1;
  if (input.button === 4) return 1;
  return 0;
}
