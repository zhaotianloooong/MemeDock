import {
  normalizeBrowseState,
  parseBrowseState,
  serializeBrowseState,
  touchBrowsePage,
  withBrowseLocation,
  browseKeyFor,
  type BrowseState,
  type BrowseSmartView,
} from "./miniLayout.ts";

export interface BrowsePersistenceOptions {
  load: () => Promise<string | null | undefined>;
  save: (raw: string) => Promise<void>;
  onError?: (error: unknown, phase: "load" | "save") => void;
  debounceMs?: number;
  setTimer?: (callback: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (handle: ReturnType<typeof setTimeout>) => void;
}

/**
 * SQLite 浏览位置的唯一写入入口。hydrate 成功前只保留内存态，绝不把初始默认值写回数据库；
 * 同一时间仅一笔写入在途，期间的修改保留 dirty，待在途写完成后写入最新快照。
 */
export class BrowsePersistence {
  state: BrowseState = normalizeBrowseState(undefined);
  hydrated = false;
  dirty = false;
  private inflight: Promise<void> | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private readonly debounceMs: number;
  private readonly setTimer: NonNullable<BrowsePersistenceOptions["setTimer"]>;
  private readonly clearTimer: NonNullable<BrowsePersistenceOptions["clearTimer"]>;
  private readonly load: BrowsePersistenceOptions["load"];
  private readonly save: BrowsePersistenceOptions["save"];
  private readonly onError?: BrowsePersistenceOptions["onError"];

  constructor(options: BrowsePersistenceOptions) {
    this.load = options.load;
    this.save = options.save;
    this.onError = options.onError;
    this.debounceMs = Math.max(0, options.debounceMs ?? 350);
    this.setTimer = options.setTimer ?? ((callback, ms) => setTimeout(callback, ms));
    this.clearTimer = options.clearTimer ?? ((handle) => clearTimeout(handle));
  }

  /** 读取失败不置 hydrated，后续交互仍可用，但不会用默认位置覆盖未知的持久化数据。 */
  async hydrate(): Promise<boolean> {
    try {
      const raw = await this.load();
      this.state = parseBrowseState(raw);
      this.hydrated = true;
      return true;
    } catch (error) {
      this.onError?.(error, "load");
      return false;
    }
  }

  private armTimer() {
    if (this.timer !== undefined) this.clearTimer(this.timer);
    this.timer = this.setTimer(() => {
      this.timer = undefined;
      void this.flush();
    }, this.debounceMs);
  }

  private cancelTimer() {
    if (this.timer !== undefined) {
      this.clearTimer(this.timer);
      this.timer = undefined;
    }
  }

  markLocation(
    smartView: string,
    categoryId: number | null,
    page = 1,
    options: { pagination: boolean; searching: boolean; immediate?: boolean; tagId?: number | null },
  ): void {
    const tagId = options.tagId ?? null;
    let next = withBrowseLocation(this.state, smartView, categoryId, tagId);
    if (options.pagination && !options.searching) {
      const safePage = Number.isFinite(page) ? Math.max(1, Math.trunc(page)) : 1;
      next = touchBrowsePage(next, browseKeyFor(smartView, categoryId, tagId), safePage);
    }
    this.replace(next, options.immediate === true);
  }

  /** 用于替换为已规范化/回退后的完整位置；与普通 mark 一样受 hydrated 闸门保护。 */
  replace(next: BrowseState, immediate = false): void {
    this.state = normalizeBrowseState(next);
    if (!this.hydrated) return;
    this.dirty = true;
    this.armTimer();
    if (immediate) void this.flush();
  }

  /**
   * 清掉防抖并等待最新快照真正落库；失败保留 dirty，之后隐藏/交互可重试。
   * 即使 dirty 已被在途请求清掉，也必须等该请求结束（可能失败并重新置 dirty），
   * 这样切页后立即隐藏窗口时不会在保存真正落地前就返回。
   */
  async flush(): Promise<void> {
    this.cancelTimer();
    if (!this.hydrated) return;
    while (this.inflight) await this.inflight;
    if (!this.dirty) return;
    this.dirty = false;
    const raw = serializeBrowseState(this.state);
    const request = (async () => {
      try {
        await this.save(raw);
      } catch (error) {
        this.dirty = true;
        this.onError?.(error, "save");
      }
    })();
    this.inflight = request;
    try {
      await request;
    } finally {
      if (this.inflight === request) this.inflight = null;
    }
  }
}

export type MiniRestoreView = Exclude<BrowseSmartView, "trashed">;

export interface MiniBrowseRestore {
  smartView: MiniRestoreView;
  categoryId: number | null;
  fallback: boolean;
  /** 仅在恢复出的位置带标签筛选时出现。 */
  tagId?: number;
  /** 所有智能视图与分类都被隐藏：兜底展示 favorite，界面应提示去设置重新开启。 */
  allHidden?: boolean;
}

const MINI_RESTORE_VIEWS: readonly MiniRestoreView[] = ["all", "frequent", "recent", "favorite"];
/** 迷你窗默认只展示精选视图；「全部」需用户在设置里显式开启。无分类表情仍按使用/收藏状态出现在这些视图里。 */
export const DEFAULT_MINI_VISIBLE_SMART_VIEWS: readonly MiniRestoreView[] = ["frequent", "recent", "favorite"];

export interface MiniRestoreCategory {
  id: number;
  isHidden: boolean;
  sortOrder?: number | null;
}

export interface MiniRestoreOptions {
  /** 按设置顺序提供；缺省为常用/最近/收藏；空数组表示一个智能视图都不展示。 */
  visibleSmartViews?: readonly string[] | null;
  hiddenCategoryIds?: readonly number[] | null;
}

/**
 * 呼出时恢复迷你窗位置。智能视图与自定义分类是两个互斥维度，不能因为 categoryId 非空就误判非法；
 * categories 为 null 表示读取失败，此时保留已保存的合法位置，不贸然清空用户记忆。
 */
export function resolveMiniBrowseRestore(
  saved: unknown,
  categories: ReadonlyArray<MiniRestoreCategory> | null,
  options?: MiniRestoreOptions,
): MiniBrowseRestore {
  const rawVisible = options?.visibleSmartViews ?? DEFAULT_MINI_VISIBLE_SMART_VIEWS;
  const visibleSmartViews: MiniRestoreView[] = [];
  for (const value of rawVisible) {
    if (!MINI_RESTORE_VIEWS.includes(value as MiniRestoreView)) continue;
    if (!visibleSmartViews.includes(value as MiniRestoreView)) visibleSmartViews.push(value as MiniRestoreView);
  }
  const hiddenCategoryIds = new Set<number>();
  for (const id of options?.hiddenCategoryIds ?? []) {
    if (typeof id === "number" && Number.isSafeInteger(id) && id > 0) hiddenCategoryIds.add(id);
  }
  // 旧设置里可能残留 inbox：它已不是合法智能视图，上方白名单会直接忽略；旧位置也会安全回退到首个可见标签。
  const normalized = normalizeBrowseState(saved);
  const tagId = typeof normalized.tagId === "number" && normalized.tagId > 0 ? normalized.tagId : null;
  const keepTag = (result: MiniBrowseRestore): MiniBrowseRestore => (tagId !== null ? { ...result, tagId } : result);
  if (normalized.categoryId !== null) {
    // 每个真实分类都是平等的普通分类（旧的内置兜底桶 id=1 已不存在）。
    const savedCategoryId = normalized.categoryId;
    const validCategory = savedCategoryId > 0 && !hiddenCategoryIds.has(savedCategoryId)
      && (categories === null || categories.some((category) => category.id === savedCategoryId && !category.isHidden));
    if (validCategory) return keepTag({ smartView: "all", categoryId: savedCategoryId, fallback: false });
    // 记住的分类被隐藏/删除：不报错也不硬跳回隐藏的 all，统一回退到下方首个可见标签。
  } else {
    const view = normalized.smartView;
    if (MINI_RESTORE_VIEWS.includes(view as MiniRestoreView) && visibleSmartViews.includes(view as MiniRestoreView)) {
      return keepTag({ smartView: view as MiniRestoreView, categoryId: null, fallback: false });
    }
  }
  if (visibleSmartViews.length > 0) {
    return { smartView: visibleSmartViews[0], categoryId: null, fallback: true };
  }
  // 没有可见智能视图时：回退到第一个可见分类（严格按 sortOrder ASC, id ASC）。
  if (categories !== null) {
    const visibleCategories = categories
      .filter((category) => Number.isSafeInteger(category.id) && category.id > 0 && !category.isHidden && !hiddenCategoryIds.has(category.id))
      .slice()
      .sort((a, b) => {
        const aOrder = typeof a.sortOrder === "number" && Number.isFinite(a.sortOrder) ? a.sortOrder : Number.MAX_SAFE_INTEGER;
        const bOrder = typeof b.sortOrder === "number" && Number.isFinite(b.sortOrder) ? b.sortOrder : Number.MAX_SAFE_INTEGER;
        return aOrder - bOrder || a.id - b.id;
      });
    if (visibleCategories.length > 0) return { smartView: "all", categoryId: visibleCategories[0].id, fallback: true };
  }
  // 全部智能视图与分类都不可见（或分类读取失败且没有可见智能视图）：兜底 favorite 并提示去设置开启。
  return { smartView: "favorite", categoryId: null, fallback: true, allHidden: true };
}
