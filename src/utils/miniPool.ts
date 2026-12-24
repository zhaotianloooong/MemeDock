/**
 * 迷你窗「QQ 淘金池」纯逻辑：独立页码/筛选记忆、可见性回退、卡片角标本地联动与失效占位。
 * 不依赖 Vue/DOM，便于单元测试；只描述索引与主库的映射状态，绝不涉及任何 QQ 缓存文件操作。
 */
import type { PoolItemDto, PoolSortBy } from "../types/models";

export const MINI_POOL_PREFS_KEY = "memedock.miniPoolPrefs.v1";
export const MINI_POOL_VISIBLE_KEY = "memedock.miniPoolVisible.v1";
export const MINI_POOL_PAGE_SIZE = 200;
export type MiniPoolMode = "library" | "pool";
export type MiniPoolLastMode = MiniPoolMode;
export type MiniPoolArrowKey = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight";

export const POOL_SORT_OPTIONS: ReadonlyArray<{ value: PoolSortBy; label: string }> = [
  { value: "mtime_desc", label: "最新缓存优先" },
  { value: "size_desc", label: "体积从大到小" },
  { value: "size_asc", label: "体积从小到大" },
];
const POOL_SORT_VALUES: readonly PoolSortBy[] = ["mtime_desc", "size_desc", "size_asc"];

export interface MiniPoolPrefs {
  /** 非搜索状态下迷你窗淘金池自己的页码；与 BrowseState（常用/最近/收藏/分类）完全隔离。 */
  page: number;
  sortBy: PoolSortBy;
  hideBmp: boolean;
  /** ⭐ 联动目标；null 表示不指定分类（只收入主库），不强制归入任何分类。 */
  targetCategoryId: number | null;
  lastMode: MiniPoolLastMode;
}

export function defaultMiniPoolPrefs(): MiniPoolPrefs {
  return { page: 1, sortBy: "mtime_desc", hideBmp: true, targetCategoryId: null, lastMode: "library" };
}

function normalizeCategoryId(raw: unknown): number | null {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw > 0 ? raw : null;
}

export function normalizeMiniPoolPrefs(raw: unknown): MiniPoolPrefs {
  const base = defaultMiniPoolPrefs();
  let source: unknown = raw;
  if (typeof raw === "string") {
    try {
      source = JSON.parse(raw);
    } catch {
      return base;
    }
  }
  if (!source || typeof source !== "object" || Array.isArray(source)) return base;
  const input = source as Record<string, unknown>;
  const page = typeof input.page === "number" && Number.isFinite(input.page) && input.page >= 1 ? Math.max(1, Math.trunc(input.page)) : base.page;
  const sortBy = POOL_SORT_VALUES.includes(input.sortBy as PoolSortBy) ? (input.sortBy as PoolSortBy) : base.sortBy;
  const hideBmp = typeof input.hideBmp === "boolean" ? input.hideBmp : base.hideBmp;
  const targetCategoryId = normalizeCategoryId(input.targetCategoryId);
  const lastMode: MiniPoolLastMode = input.lastMode === "pool" ? "pool" : "library";
  return { page, sortBy, hideBmp, targetCategoryId, lastMode };
}

export function parseMiniPoolPrefs(raw: string | null | undefined): MiniPoolPrefs {
  if (!raw) return defaultMiniPoolPrefs();
  return normalizeMiniPoolPrefs(raw);
}

export function serializeMiniPoolPrefs(prefs: unknown): string {
  return JSON.stringify(normalizeMiniPoolPrefs(prefs));
}

/** 迷你窗可见视图设置里关闭「QQ 淘金池」后，若正停留在池中则安全回退到其它可见视图。 */
export function resolveMiniPoolMode(requestedPool: boolean, poolVisible: boolean): { mode: MiniPoolMode; fallback: boolean } {
  if (requestedPool && poolVisible) return { mode: "pool", fallback: false };
  return { mode: "library", fallback: requestedPool && !poolVisible };
}

/** 搜索时固定第 1 页且不覆盖记住的普通浏览页；清空搜索后回到记住的页。 */
export function resolveMiniPoolInitialPage(savedPage: number, searching: boolean): number {
  if (searching) return 1;
  return Number.isFinite(savedPage) && savedPage >= 1 ? Math.max(1, Math.trunc(savedPage)) : 1;
}

/** 排序/隐藏 BMP 改变后重置到第 1 页，其它偏好保留。 */
export function withMiniPoolFilterChange(prefs: MiniPoolPrefs, patch: { sortBy?: PoolSortBy; hideBmp?: boolean }): MiniPoolPrefs {
  const next = normalizeMiniPoolPrefs(prefs);
  let changed = false;
  if (patch.sortBy !== undefined && POOL_SORT_VALUES.includes(patch.sortBy) && patch.sortBy !== next.sortBy) {
    next.sortBy = patch.sortBy;
    changed = true;
  }
  if (patch.hideBmp !== undefined && typeof patch.hideBmp === "boolean" && patch.hideBmp !== next.hideBmp) {
    next.hideBmp = patch.hideBmp;
    changed = true;
  }
  if (changed) next.page = 1;
  return next;
}

export type PoolLocalToggle =
  | { kind: "favorite"; lit: boolean }
  | { kind: "category"; categoryId: number | null; lit: boolean };

export type PoolBadgeFields = Pick<PoolItemDto, "id" | "status" | "promotedInLibrary" | "promotedIsFavorite" | "promotedCategoryIds">;

/**
 * 角标点击后的乐观本地状态（与后端 toggle_pool_flag 语义一致）：
 * - ❤️ 点亮：未入库则收入主库（保留已有分类，不新增分类），并置收藏；熄灭只取消收藏，不删表情/分类。
 * - ⭐ 指定分类点亮：确保入库并追加该分类（可同时属于多个分类，不设为收藏）；熄灭只移出该分类。
 * - ⭐ 不指定分类(null)点亮：只确保入库（target null 在库里恒亮，熄灭不改变分类）。
 * 返回新数组；未命中的条目保持原引用，绝不删除任何卡片（收入/收藏后先保留在当前画面）。
 */
export function applyPoolToggleLocally<T extends PoolBadgeFields>(items: readonly T[], ids: readonly number[], change: PoolLocalToggle): T[] {
  const idSet = new Set(ids);
  if (idSet.size === 0) return [...items];
  return items.map((item) => {
    if (!idSet.has(item.id)) return item;
    const currentCats = Array.isArray(item.promotedCategoryIds) ? item.promotedCategoryIds : [];
    if (change.kind === "favorite") {
      if (item.promotedInLibrary && item.promotedIsFavorite === change.lit) return item;
      const next: T = { ...item, promotedInLibrary: change.lit ? true : item.promotedInLibrary, promotedIsFavorite: change.lit === true, promotedCategoryIds: currentCats };
      return next;
    }
    const cid = normalizeCategoryId(change.categoryId);
    if (cid === null) {
      if (change.lit && !item.promotedInLibrary) return { ...item, promotedInLibrary: true, promotedCategoryIds: currentCats };
      return item;
    }
    const has = currentCats.includes(cid);
    if (change.lit) {
      if (item.promotedInLibrary && has) return item;
      return { ...item, promotedInLibrary: true, promotedCategoryIds: has ? currentCats : [...currentCats, cid] };
    }
    if (!has) return item;
    return { ...item, promotedCategoryIds: currentCats.filter((id) => id !== cid) };
  });
}

/** 后端确认已收入主库：原地点亮池卡的“已入库”状态，保留其它字段与卡片位置，不重载列表。 */
export function markPoolItemsPromoted<T extends Pick<PoolItemDto, "id" | "status">>(items: readonly T[], ids: readonly number[]): T[] {
  const idSet = new Set(ids);
  if (idSet.size === 0) return [...items];
  return items.map((item) => {
    if (!idSet.has(item.id) || item.status === "missing" || item.status === "promoted") return item;
    return { ...item, status: "promoted" as const };
  });
}

/** 后端报告某些缓存原图已失效：仅本地标记为 missing 并清空主库点亮状态，卡片保留占位，不删除任何文件。 */
export function markPoolItemsMissing<T extends PoolBadgeFields>(items: readonly T[], ids: readonly number[]): T[] {
  const idSet = new Set(ids);
  if (idSet.size === 0) return [...items];
  return items.map((item) => {
    if (!idSet.has(item.id) || item.status === "missing") return item;
    return { ...item, status: "missing", promotedInLibrary: false, promotedIsFavorite: false, promotedCategoryIds: [] };
  });
}

export interface PoolPlaceholderOptions {
  thumbBroken?: boolean;
}

/** 卡片缩略图占位文案：失效缓存必须给出清晰、不报错的提示。 */
export function poolTilePlaceholder(item: Pick<PoolItemDto, "status" | "thumbAbsPath" | "width">, options: PoolPlaceholderOptions = {}): string | null {
  if (item.status === "missing") return "原缓存已被 QQ 清理";
  if (item.thumbAbsPath) return options.thumbBroken ? "缩略图读取失败" : null;
  if (item.width === 0) return "无法解码预览";
  if (options.thumbBroken) return "缩略图读取失败";
  return "预览准备中…";
}

export function isMissingPoolStatus(status: unknown): boolean {
  return status === "missing";
}

/** 判断后端错误是否属于“缓存原图已失效”（pool_file_missing）。 */
export function isPoolSourceMissingError(error: unknown): boolean {
  let code = "";
  let message = "";
  if (typeof error === "string") {
    message = error;
  } else if (error && typeof error === "object") {
    const record = error as { code?: unknown; message?: unknown };
    if (typeof record.code === "string") code = record.code;
    if (typeof record.message === "string") message = record.message;
  }
  if (code === "pool_file_missing") return true;
  return /已被\s*QQ\s*清理|原图已失效|原缓存已失效|原缓存原图已失效/.test(message);
}

/** 右键菜单定位：以指针为锚点夹取到窗口内，避免贴边溢出。 */
export function clampPoolMenuPosition(
  anchor: { x: number; y: number },
  menu: { width: number; height: number },
  viewport: { width: number; height: number },
  margin = 6,
): { x: number; y: number } {
  const safeViewportW = Number.isFinite(viewport.width) && viewport.width > 0 ? viewport.width : 0;
  const safeViewportH = Number.isFinite(viewport.height) && viewport.height > 0 ? viewport.height : 0;
  const menuW = Number.isFinite(menu.width) ? Math.max(0, menu.width) : 0;
  const menuH = Number.isFinite(menu.height) ? Math.max(0, menu.height) : 0;
  const rawX = Number.isFinite(anchor.x) ? anchor.x : 0;
  const rawY = Number.isFinite(anchor.y) ? anchor.y : 0;
  const maxX = Math.max(margin, safeViewportW - menuW - margin);
  const maxY = Math.max(margin, safeViewportH - menuH - margin);
  return { x: Math.min(maxX, Math.max(margin, rawX)), y: Math.min(maxY, Math.max(margin, rawY)) };
}

/** 本地移除已忽略的卡片后修正选中索引；返回 -1 表示页内已空。 */
export function selectionAfterRemoval(selectedIndex: number, removedIndex: number, remainingCount: number): number {
  if (remainingCount <= 0) return -1;
  if (selectedIndex === removedIndex) return Math.min(removedIndex, remainingCount - 1);
  if (selectedIndex > removedIndex) return selectedIndex - 1;
  return Math.max(0, Math.min(selectedIndex, remainingCount - 1));
}

export { poolFavoriteNextState, poolTargetNextState, isPoolFavoriteLit, isPoolTargetLit } from "./poolBadges.ts";
