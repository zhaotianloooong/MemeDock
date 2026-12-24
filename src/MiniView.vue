<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebviewWindow, type DragDropEvent } from "@tauri-apps/api/webviewWindow";
import VirtualStickerGrid from "./components/VirtualStickerGrid.vue";
import MiniHoverPreview from "./components/MiniHoverPreview.vue";
import MiniPoolGrid from "./components/MiniPoolGrid.vue";
import UiIcon from "./components/UiIcon.vue";
import {
  checkMiniBlurHide,
  applyMiniWindowSize,
  ensurePoolThumbs,
  errorMessage,
  flushMiniWindowSize,
  getBrowseState,
  getLibraryRevision,
  getMiniBootstrap,
  batchUpdateStickers,
  ignorePoolItems,
  importFiles,
  listCachePoolItems,
  listCategories,
  listTags,
  MINI_PAGE_SIZE,
  reorderCategories,
  reorderTags,
  searchStickers,
  saveBrowseState,
  showMainWindow,
  syncEnabledQqSources,
  tagPoolItem,
  togglePoolCategory,
  togglePoolFavorite,
  toggleMiniPin,
  updateMiniSettings,
  updateSticker,
  usePoolItem,
  useSticker,
  type CategoryDto,
  type HotkeyConflictPayload,
  type MiniBootstrap,
  type MiniSettingsPatch,
  type MiniSmartView,
  type PoolItemDto,
  type PoolToggleResult,
  type TagDto,
} from "./api/miniIpc";
import {
  clampInteger,
  clampPage,
  computeMiniColumns,
  computeHoverPreviewPlacement,
  browseKeyFor,
  normalizeVisibilityMode,
  clampMiniWindowSize,
  MINI_WINDOW_DEFAULT_HEIGHT,
  MINI_WINDOW_DEFAULT_WIDTH,
  MINI_WINDOW_HEIGHT_MAX,
  MINI_WINDOW_HEIGHT_MIN,
  MINI_WINDOW_WIDTH_MAX,
  MINI_WINDOW_WIDTH_MIN,
  resolveMiniArrowIntent,
  resolveMiniAltPageIntent,
  resolveMiniMousePageIntent,
  savedBrowsePage,
  withBrowseLocation,
  MINI_DEFAULT_COLUMNS,
  MINI_FIXED_COLS_MAX,
  MINI_FIXED_COLS_MIN,
  MINI_PAGE_SIZES,
  moveGridSelection,
  normalizeDensity,
  normalizeLayoutMode,
  normalizePageMode,
  parsePageInput,
  resolveCategoryIcon,
  scrollLeftToReveal,
  totalPageCount,
  type CategoryIconView,
  type HoverPreviewPlacement,
  type GridArrowKey,
  type MiniLayoutMode,
  type MiniPageMode,
  type MiniTileDensity,
  type MiniVisibilityMode,
} from "./utils/miniLayout";
import { BrowsePersistence, DEFAULT_MINI_VISIBLE_SMART_VIEWS, resolveMiniBrowseRestore, type MiniBrowseRestore } from "./utils/browsePersistence";
import { browseRequestAllowed, canReuseRenderedPage, type MiniRenderedSnapshot } from "./utils/miniBrowseCache";
import {
  MINI_POOL_PAGE_SIZE,
  MINI_POOL_PREFS_KEY,
  MINI_POOL_VISIBLE_KEY,
  POOL_SORT_OPTIONS,
  applyPoolToggleLocally,
  clampPoolMenuPosition,
  defaultMiniPoolPrefs,
  isPoolSourceMissingError,
  markPoolItemsMissing,
  markPoolItemsPromoted,
  parseMiniPoolPrefs,
  poolFavoriteNextState,
  poolTargetNextState,
  resolveMiniPoolInitialPage,
  selectionAfterRemoval,
  serializeMiniPoolPrefs,
  withMiniPoolFilterChange,
  type MiniPoolMode,
  type MiniPoolPrefs,
} from "./utils/miniPool";
import { normalizePoolTargetCategory, parsePoolTargetCategoryValue } from "./utils/poolBadges";
import {
  MINI_DRAG_CLICK_GUARD_MS,
  MINI_DROP_KEEP_OPEN_MS,
  MINI_LONG_PRESS_MS,
  MINI_PRESS_MOVE_TOLERANCE_PX,
  beginMiniPress,
  isPrimaryPress,
  parseMiniDropTarget,
  planMiniImageDrop,
  reduceMiniPress,
  reorderVisibleIds,
  resolveSortTarget,
  type MiniDropOrigin,
  type MiniDropPlan,
  type MiniDropTarget,
  type MiniPressState,
  type MiniSortRect,
} from "./utils/miniInteractions";
import type { AutoSyncOutcome, ImportReport, StickerDto } from "./types/models";

const SEARCH_DEBOUNCE_MS = 60;
const LIBRARY_REFRESH_DEBOUNCE_MS = 160;
const BROWSE_SAVE_DEBOUNCE_MS = 350;
/** 原生拖放拿不到文件路径（例如 QQ 只提供虚拟文件）时给用户的明确指引。 */
const DROP_GUIDANCE = "QQ 未提供可直接读取的文件，请在 QQ 中另存为图片后拖入或手动导入，或使用『QQ 同步』导入本地缓存";
const TOAST_DURATION_MS = { success: 3600, warning: 8000, error: 5000 } as const;
const VIEW_TABS_BASE: ReadonlyArray<{ value: MiniSmartView; label: string; title: string; icon: string }> = [
  { value: "frequent", label: "常用", title: "按使用次数从高到低", icon: "flame" },
  { value: "recent", label: "最近", title: "最近使用过的排在前面", icon: "clock" },
  { value: "all", label: "全部", title: "全部表情，置顶优先", icon: "grid" },
  { value: "favorite", label: "收藏", title: "已收藏的表情", icon: "heart" },
];
const LAYOUT_OPTIONS: ReadonlyArray<{ value: MiniLayoutMode; label: string }> = [
  { value: "auto", label: "自适应" },
  { value: "fixed", label: "固定列数" },
];
const DENSITY_OPTIONS: ReadonlyArray<{ value: MiniTileDensity; label: string; hint: string }> = [
  { value: "compact", label: "紧凑", hint: "约 68px" },
  { value: "normal", label: "标准", hint: "约 84px" },
  { value: "large", label: "大图", hint: "约 108px" },
];
const VISIBILITY_OPTIONS: ReadonlyArray<{ value: MiniVisibilityMode; label: string; hint: string }> = [
  { value: "click_hide", label: "点击隐藏", hint: "方案 B（默认）：点击 / Enter 发送后自动隐藏，失焦也自动收起。" },
  { value: "stay_open", label: "始终展开", hint: "方案 A：发送或点击都不关窗，忽略失焦；仅再按 Alt+E、Esc 或点关闭按钮时收起。" },
  { value: "blur_hide", label: "连发失焦退", hint: "方案 D：发送后不关窗，方便连续发送；切到其他窗口 / 失焦时自动收起。" },
];
const FIXED_COL_OPTIONS: readonly number[] = Array.from(
  { length: MINI_FIXED_COLS_MAX - MINI_FIXED_COLS_MIN + 1 },
  (_, index) => MINI_FIXED_COLS_MIN + index,
);

type ToastKind = keyof typeof TOAST_DURATION_MS;
interface ToastState {
  id: number;
  kind: ToastKind;
  message: string;
}
interface DisplayCategory extends CategoryDto {
  iconView: CategoryIconView;
}
interface SortGesture {
  kind: "tab" | "tag";
  pointerId: number;
  sourceId: number;
  label: string;
  press: MiniPressState;
  grabX: number;
  grabY: number;
  width: number;
  height: number;
  targetId: number | null;
  placeAfter: boolean;
  indicatorX: number | null;
  indicatorTop: number;
  indicatorHeight: number;
}
interface ImageDragGesture {
  pointerId: number;
  origin: MiniDropOrigin;
  sourceId: number;
  index: number;
  label: string;
  thumbSrc: string;
  press: MiniPressState;
  grabX: number;
  grabY: number;
  width: number;
  height: number;
  target: MiniDropTarget | null;
  plan: MiniDropPlan;
}

const win = getCurrentWindow();
const miniWebview = getCurrentWebviewWindow();
const searchInput = ref<HTMLInputElement | null>(null);
const pageInputEl = ref<HTMLInputElement | null>(null);
const gridRef = ref<InstanceType<typeof VirtualStickerGrid> | null>(null);
const mainRef = ref<HTMLElement | null>(null);
const tabsRef = ref<HTMLElement | null>(null);
const tagsBarRef = ref<HTMLElement | null>(null);
const settingsPanel = ref<HTMLElement | null>(null);

const query = ref("");
const smartView = ref<MiniSmartView>("all");
const categories = ref<CategoryDto[]>([]);
const categoryId = ref<number | null>(null);
const tags = ref<TagDto[]>([]);
/** 标签筛选是叠加在智能视图/分类上的独立维度；null 表示未启用。 */
const selectedTagId = ref<number | null>(null);
/** 迷你窗精选显示设置：默认只展示常用/最近/收藏，不展示全部。无分类表情照常出现在这些智能视图里。 */
const visibleSmartViews = ref<string[]>([...DEFAULT_MINI_VISIBLE_SMART_VIEWS]);
const hiddenCategoryIds = ref<number[]>([]);
const showTagsBar = ref(true);
const dragging = ref(false);
const dragImporting = ref(false);
const items = ref<StickerDto[]>([]);
const total = ref(0);
const loading = ref(false);
const loadingMore = ref(false);
const loadError = ref("");
const selectedIndex = ref(-1);
/** 只有方向键移动选区后才允许“键盘停留播放”，避免打开窗口时首张动图自动播放。 */
const keyboardNavigated = ref(false);
const hoverDelayMs = ref(150);

const pinned = ref(false);
const pinPending = ref(false);
const hotkey = ref("Alt+E");
const hotkeyRegistered = ref(true);
const hotkeyConflict = ref<string | null>(null);
const autoSyncOnStartup = ref(true);
const autoWatchSync = ref(true);
const visibilityMode = ref<MiniVisibilityMode>("click_hide");
const hoverPreviewEnabled = ref(true);
const hoverPreviewDelayMs = ref(350);
const autoPaste = ref(true);
const layoutMode = ref<MiniLayoutMode>("auto");
const tileDensity = ref<MiniTileDensity>("normal");
const fixedCols = ref(MINI_DEFAULT_COLUMNS);
const pageMode = ref<MiniPageMode>("pagination");
const pageSize = ref(48);
const currentPage = ref(1);
const pageCount = ref(1);
const pageInput = ref("1");
const settingsOpen = ref(false);
const categoryMenuOpen = ref(false);
const tabsDragging = ref(false);
const tagsDragging = ref(false);
const sortGesture = ref<SortGesture | null>(null);
const imageGesture = ref<ImageDragGesture | null>(null);
const dropPending = ref(false);
const poolAppliedTags = ref<Record<number, Array<Pick<TagDto, "id" | "name" | "color">>>>({});
const canScrollLeft = ref(false);
const canScrollRight = ref(false);
const mainWidth = ref(MINI_WINDOW_DEFAULT_WIDTH);
const windowWidth = ref(MINI_WINDOW_DEFAULT_WIDTH);
const windowHeight = ref(MINI_WINDOW_DEFAULT_HEIGHT);
const windowWidthDraft = ref(String(MINI_WINDOW_DEFAULT_WIDTH));
const windowHeightDraft = ref(String(MINI_WINDOW_DEFAULT_HEIGHT));
const windowSizeBusy = ref(false);
const windowSizeError = ref("");
const sending = ref(false);
const syncingQq = ref(false);
const syncDone = ref(false);
const openedOnce = ref(false);
const toast = ref<ToastState | null>(null);
const hoverPreview = ref<{ sticker: StickerDto; placement: HoverPreviewPlacement } | null>(null);
const hoverPreviewIndex = ref<number | null>(null);

// ---------- 迷你窗「QQ 淘金池」：只读缓存索引，独立于精选浏览状态 ----------
const poolMode = ref<MiniPoolMode>("library");
/** 迷你窗本地可见性（不写后端设置，不影响主窗口）。 */
const poolVisible = ref(true);
const poolItems = ref<PoolItemDto[]>([]);
const poolTotal = ref(0);
const poolLoading = ref(false);
const poolError = ref("");
const poolSelectedIndex = ref(-1);
const poolPage = ref(1);
const poolPageCount = ref(1);
const poolPageInput = ref("1");
const poolSortBy = ref<MiniPoolPrefs["sortBy"]>("mtime_desc");
const poolHideBmp = ref(true);
const poolTargetCategoryId = ref<number | null>(null);
const poolLastMode = ref<MiniPoolMode>("library");
const poolScrollRef = ref<InstanceType<typeof MiniPoolGrid> | null>(null);
const poolBadgePending = new Set<number>();
const poolMenu = ref<{ item: PoolItemDto; index: number; x: number; y: number } | null>(null);
const POOL_SEARCH_DEBOUNCE_MS = 120;
const POOL_THUMB_CHUNK = 24;

/** 恢复持久化位置期间 watcher 只同步界面，不重复重置或发请求。 */
let restoringBrowse = false;
let hoverTimer: number | undefined;
let foregroundPollTimer: number | undefined;
let foregroundCheckBusy = false;
/** 收藏更新先广播 favorite-changed，再广播 changed；短暂忽略后者以免整页闪烁。 */
let favoriteSyncHoldUntil = 0;
const favoritePending = new Set<number>();

let searchTimer: number | undefined;
let toastTimer: number | undefined;
let syncDoneTimer: number | undefined;
let suppressTimer: number | undefined;
let suppressUntil = 0;
let requestSeq = 0;
let toastSeq = 0;
let settingsRevision = 0;
let libraryTimer: number | undefined;
let dropKeepAlive: number | undefined;
let suppressTabClick = false;
let suppressTagClick = false;
let sortPressTimer: number | undefined;
let sortDragResetTimer: number | undefined;
let sortCaptureElement: HTMLElement | null = null;
let sortCommitBusy = false;
let suppressImageClick = false;
let imageClickResetTimer: number | undefined;
let imagePressTimer: number | undefined;
let imageCaptureElement: HTMLElement | null = null;
let mainResizeObserver: ResizeObserver | undefined;
let tabsResizeObserver: ResizeObserver | undefined;
/** 搜索词/视图/页码已变化但防抖尚未触发：此时旧列表不可用于键盘发送。 */
let pendingSearch = false;
let disposed = false;
const unlisteners: UnlistenFn[] = [];
// 淘金池独立请求/防抖/恢复栅栏；与精选的 searchTimer/requestSeq 完全分开。
let poolSearchTimer: number | undefined;
let poolRequestSeq = 0;
let restoringPool = false;

const browsePersistence = new BrowsePersistence({
  load: () => getBrowseState("mini"),
  save: (raw) => saveBrowseState("mini", raw),
  debounceMs: BROWSE_SAVE_DEBOUNCE_MS,
  onError: (error, phase) => {
    if (disposed) return;
    showToast(phase === "load" ? "读取浏览位置失败：" + errorMessage(error) : "保存浏览位置失败：" + errorMessage(error), "error");
  },
});
/** 启动读取 + 设置初始化完成前不处理呼出事件，更不允许写回默认位置。 */
let miniInitialized = false;
let pendingOpenEvent = false;
/** 每次呼出/隐藏递增；并发呼出或恢复途中被隐藏时，旧请求不得再改界面或解除恢复栅栏。 */
let openRestoreEpoch = 0;
/** 已渲染页的库版本快照 + 脏标志：未变化时隐藏再呼出不查库、不清 DOM、不重解码缩略图。 */
let renderedSnapshot: MiniRenderedSnapshot | null = null;
let renderedDirty = true;
let miniIsOpen = false;
let browseHydrated = false;
const MINI_TRACE = typeof localStorage !== "undefined" && localStorage.getItem("memedockMiniTrace") === "1";
function traceStart(label: string) {
  const started = performance.now();
  return {
    mark(stage: string, detail: Record<string, unknown> = {}) {
      if (!MINI_TRACE) return;
      console.info("[mini-trace] " + stage, { trace: label, ms: Number((performance.now() - started).toFixed(2)), ...detail });
    },
  };
}
type MiniTrace = ReturnType<typeof traceStart>;
/** 仅调试开关启用：双 rAF 后记录首帧与首屏缩略图 decode 完成时间，不干扰正常加载。 */
function traceFirstScreenPaint(trace: MiniTrace, seq: number, extra: Record<string, unknown>) {
  if (!MINI_TRACE || typeof requestAnimationFrame === "undefined") return;
  requestAnimationFrame(() => requestAnimationFrame(() => {
    if (disposed || seq !== requestSeq) return;
    const images = Array.from(mainRef.value?.querySelectorAll<HTMLImageElement>(".mini-grid-viewport img") ?? []);
    const first = images.slice(0, 12);
    trace.mark("first-frame", { ...extra, images: images.length, decoded: first.filter((image) => image.complete && image.naturalWidth > 0).length });
    if (first.length === 0) return;
    const decoded = Promise.allSettled(first.map((image) => image.decode ? image.decode() : Promise.resolve()));
    const timeout = new Promise<void>((resolve) => window.setTimeout(resolve, 2500));
    void Promise.race([decoded, timeout]).then(() => {
      if (disposed || seq !== requestSeq) return;
      trace.mark("first-images-decoded", { ...extra, requested: first.length, totalImages: images.length });
    });
  }));
}

const SMART_VIEW_ORDER = VIEW_TABS_BASE.map((tab) => tab.value);
function normalizeVisibleSmartViews(raw: unknown): string[] {
  const source = Array.isArray(raw) ? raw : DEFAULT_MINI_VISIBLE_SMART_VIEWS;
  const wanted = new Set<string>();
  for (const item of source) {
    if (typeof item !== "string") continue;
    const value = item.trim().toLowerCase();
    if ((SMART_VIEW_ORDER as readonly string[]).includes(value)) wanted.add(value);
  }
  // 按固定顺序展示，空数组合法保留（界面会兜底收藏并提示去设置开启）。
  return SMART_VIEW_ORDER.filter((value) => wanted.has(value));
}
function normalizeHiddenCategoryIds(raw: unknown): number[] {
  if (!Array.isArray(raw)) return [];
  const result: number[] = [];
  for (const item of raw) {
    if (typeof item !== "number" || !Number.isSafeInteger(item) || item <= 0) continue;
    if (!result.includes(item)) result.push(item);
  }
  return result;
}
/** 仅渲染设置允许的智能标签；旧设置里的 inbox 已被白名单过滤，不会再占迷你窗入口。 */
const viewTabs = computed(() =>
  visibleSmartViews.value.flatMap((value) => {
    const tab = VIEW_TABS_BASE.find((item) => item.value === value);
    return tab ? [tab] : [];
  }),
);
const tagsBarVisible = computed(() => showTagsBar.value && tags.value.length > 0);
const imageDragging = computed(() => imageGesture.value?.press.phase === "dragging");
const imageDropHint = computed(() => {
  const gesture = imageGesture.value;
  if (!gesture || gesture.press.phase !== "dragging") return "";
  return gesture.target ? gesture.plan.hint : "拖到分类 / 收藏 / 标签上方，松手取消";
});
/** 提示标签跟随浮起的卡片，但在窗口边缘处收回来，避免在 125% / 150% 或小窗口下被裁掉。 */
const imageGhostLabelLeft = computed(() => {
  const gesture = imageGesture.value;
  if (!gesture) return "50%";
  const ghostLeft = gesture.press.x - gesture.grabX;
  const text = imageDropHint.value;
  let units = 0;
  for (const char of text) units += char.charCodeAt(0) < 128 ? 0.58 : 1;
  const labelWidth = Math.min(240, Math.max(68, Math.round(units * 12 + 26)));
  const half = labelWidth / 2;
  const viewportWidth = typeof window === "undefined" ? 360 : window.innerWidth;
  const center = Math.min(Math.max(ghostLeft + gesture.width / 2, half + 8), Math.max(half + 8, viewportWidth - half - 8));
  return Math.round(center - ghostLeft) + "px";
});
const imageGhostLabelAbove = computed(() => {
  const gesture = imageGesture.value;
  if (!gesture) return false;
  const viewportHeight = typeof window === "undefined" ? 480 : window.innerHeight;
  return gesture.press.y - gesture.grabY + gesture.height + 48 > viewportHeight;
});
type DropVisualClasses = Record<string, boolean>;
/** 图片拖动期间的目标反馈：可接收项亮边，禁止项只变暗；当前悬停项单独标识。 */
function dropVisualClass(kind: MiniDropTarget["kind"], id: number | null, label: string): DropVisualClasses {
  if (!imageDragging.value) return {};
  const active = imageGesture.value?.target ?? null;
  const sameTarget = active !== null && active.kind === kind && (kind === "category" || kind === "tag" ? active.id === id && active.label === label : active.label === label);
  if (kind === "forbidden") return { "is-drop-muted": true, "is-drop-blocked": sameTarget };
  return {
    "is-drop-ready": true,
    "is-drop-hover": sameTarget && imageGesture.value?.plan.action !== "already",
    "is-drop-already": sameTarget && imageGesture.value?.plan.action === "already",
  };
}
const activeTag = computed(() => tags.value.find((tag) => tag.id === selectedTagId.value) ?? null);
const totalPages = computed(() => Math.max(1, pageCount.value));
const isDone = computed(() => items.value.length >= total.value);
const gridDone = computed(() => pageMode.value === "pagination" || isDone.value);
/** 迷你窗淘金池自己的目标分类始终以当前真实存在且未在主库隐藏的分类为准；失效时回退为“不指定分类”。 */
const effectivePoolTarget = computed(() => normalizePoolTargetCategory(poolTargetCategoryId.value, userCategories.value));
const poolTargetCategoryName = computed(() => userCategories.value.find((category) => category.id === effectivePoolTarget.value)?.name ?? "");
const poolPageTotal = computed(() => Math.max(1, poolPageCount.value));
const poolCountLabel = computed(() => {
  if (poolLoading.value && poolItems.value.length === 0) return "加载中…";
  const count = poolTotal.value > poolItems.value.length ? `${poolItems.value.length} / ${poolTotal.value} 条缓存` : `${poolTotal.value} 条缓存`;
  return `QQ 淘金池 · ${count}`;
});
const poolEmptyTitle = computed(() => {
  if (query.value.trim()) return `缓存里没有找到“${query.value.trim()}”`;
  if (poolHideBmp.value) return "淘金池里还没有可预览的缓存表情";
  return "缓存索引里还没有待处理的表情";
});
const poolEmptyHint = computed(() =>
  query.value.trim()
    ? "换个路径或文件名关键词试试；也可以取消「隐藏 BMP」再搜"
    : "先打开管理窗口并同步 QQ 来源建立缓存索引；已收藏/入库的缓存不会在这里重复出现",
);
/** 自适应列数只在这里算一次：虚拟网格的行高/切片与方向键导航共享同一个 columns。 */
const columns = computed(() =>
  computeMiniColumns(mainWidth.value, layoutMode.value, tileDensity.value, fixedCols.value),
);
const countLabel = computed(() => {
  if (loading.value && items.value.length === 0) return "加载中…";
  if (total.value > items.value.length) return `${items.value.length} / ${total.value} 张`;
  return `${total.value} 张`;
});
const countTitle = computed(() => `已加载 ${items.value.length} 张，共 ${total.value} 张`);
/** 迷你窗口的可见分类：所有真实分类一视同仁，只排除主窗隐藏与迷你窗单独隐藏的分类。 */
const displayCategories = computed<DisplayCategory[]>(() =>
  categories.value
    .filter((category) => !category.isHidden && !hiddenCategoryIds.value.includes(category.id))
    .map((category) => ({ ...category, iconView: resolveCategoryIcon(category.icon) })),
);
/** 全部分类面板与标签条保持同一可见口径，不再单独露出被隐藏的分类。 */
const panelCategories = computed<DisplayCategory[]>(() =>
  categories.value
    .filter((category) => !category.isHidden && !hiddenCategoryIds.value.includes(category.id))
    .map((category) => ({ ...category, iconView: resolveCategoryIcon(category.icon) })),
);
/** 设置面板里可切换「在迷你窗中隐藏」的分类：每条实际存在的分类都可以单独隐藏。 */
const userCategories = computed<DisplayCategory[]>(() =>
  categories.value
    .filter((category) => !category.isHidden)
    .map((category) => ({ ...category, iconView: resolveCategoryIcon(category.icon) })),
);
const activeCategory = computed(() => categories.value.find((category) => category.id === categoryId.value) ?? null);
const dropTargetLabel = "无分类";
const activeTabKey = computed(() => (poolMode.value === "pool" ? "pool" : categoryId.value !== null ? `cat-${categoryId.value}` : `smart-${smartView.value}`));
const conflictHint = computed(
  () => "仍可通过托盘菜单「显示迷你窗口」呼出；请关闭占用该组合键的程序后重启应用重试。",
);
function isSmartActive(value: MiniSmartView) {
  return poolMode.value === "library" && categoryId.value === null && smartView.value === value;
}
function isCategoryActive(id: number) {
  return poolMode.value === "library" && categoryId.value === id;
}
const emptyTitle = computed(() => {
  if (poolMode.value === "pool") return poolEmptyTitle.value;
  const keyword = query.value.trim();
  if (keyword) return `没有找到“${keyword}”`;
  if (selectedTagId.value !== null) return `「${activeTag.value?.name ?? "当前标签"}」下没有符合条件的表情`;
  if (categoryId.value !== null) return `「${activeCategory.value?.name ?? "当前分类"}」里还没有表情`;
  if (smartView.value === "favorite") return "还没有收藏的表情";
  if (smartView.value === "recent") return "还没有使用记录";
  return "表情库还是空的";
});
const emptyHint = computed(() => {
  if (poolMode.value === "pool") return poolEmptyHint.value;
  if (query.value.trim()) return "换个关键词试试：名称、别名、拼音、首字母或格式（如 hj、GIF）";
  if (selectedTagId.value !== null) return "再点一次该标签可取消筛选，或换个分类/搜索词试试";
  if (categoryId.value !== null) return "点击右上角打开管理窗口导入，或切换到其他分类看看";
  if (smartView.value === "favorite") return "收藏的表情会出现在这里";
  if (smartView.value === "recent") return "发送过的表情会出现在这里";
  return "点击右上角打开管理窗口，导入第一批表情吧";
});

// ---------- Toast ----------
function clearToastTimer() {
  if (toastTimer !== undefined) {
    window.clearTimeout(toastTimer);
    toastTimer = undefined;
  }
}
function dismissToast() {
  clearToastTimer();
  toast.value = null;
}
function showToast(message: string, kind: ToastKind) {
  clearToastTimer();
  const id = ++toastSeq;
  toast.value = { id, kind, message };
  toastTimer = window.setTimeout(() => {
    if (toast.value?.id === id) {
      toast.value = null;
      toastTimer = undefined;
    }
  }, TOAST_DURATION_MS[kind]);
}

// ---------- 失焦抑制（异步发送 / 弹层 / 隐藏导致的状态切换） ----------
function clearAutoHideSuppression() {
  if (suppressTimer !== undefined) {
    window.clearTimeout(suppressTimer);
    suppressTimer = undefined;
  }
  suppressUntil = 0;
}
function suppressAutoHide(durationMs: number) {
  const now = Date.now();
  const until = now + durationMs;
  // 只延长、不缩短：拖动期间的保护不能被嵌套调用（例如另一条 60s 分支或收尾）意外降级。
  if (suppressTimer !== undefined && suppressUntil >= until) return;
  if (suppressTimer !== undefined) window.clearTimeout(suppressTimer);
  suppressUntil = until;
  suppressTimer = window.setTimeout(() => {
    suppressUntil = 0;
    suppressTimer = undefined;
  }, Math.max(0, until - now) + 25);
}
function isAutoHideSuppressed() {
  return Date.now() < suppressUntil;
}
/** 长按手势期间会申请较长的失焦保护；拖动真正结束时收回到短暂尾部保护，让正常自动隐藏恢复生效。 */
function settleGestureAutoHide() {
  clearAutoHideSuppression();
  suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);
}
let focusHideEpoch = 0;
function invalidateRenderedPage() {
  renderedSnapshot = null;
  renderedDirty = true;
}
/** 原生隐藏前同时落盘浏览位置与 400ms 尺寸防抖；只清悬停预览，保留网格 DOM 与缩略图缓存。 */
async function hideMiniWindow() {
  miniIsOpen = false;
  openRestoreEpoch += 1;
  restoringBrowse = false;
  clearHoverPreview();
  try {
    await flushMiniWindowSize();
  } catch (error) {
    console.error("[mini] 保存窗口尺寸失败", error);
  }
  await win.hide();
}
async function handleFocusChanged(focused: boolean) {
  // 重新获得焦点时作废尚未落地的失焦收起，避免异步保存完成后把已聚焦的窗口藏起来。
  if (focused) {
    focusHideEpoch += 1;
    return;
  }
  if (visibilityMode.value === "stay_open") return;
  if (!openedOnce.value || pinned.value || sending.value || isAutoHideSuppressed()) return;
  if (sortGesture.value || imageGesture.value) return;
  // 分类面板 / 设置弹层打开期间禁止失焦自动隐藏，直到用户显式关闭。
  if (settingsOpen.value || categoryMenuOpen.value) return;
  const epoch = ++focusHideEpoch;
  clearHoverPreview();
  miniIsOpen = false;
  openRestoreEpoch += 1;
  restoringBrowse = false;
  try {
    await flushMiniWindowSize();
  } catch (error) {
    console.error("[mini] 保存窗口尺寸失败", error);
  }
  // 先等待浏览位置（含在途写）落库，再收起窗口；防止防抖保存随窗口隐藏被截断。
  await flushBrowseState();
  if (disposed || epoch !== focusHideEpoch || miniIsOpen) return;
  try {
    await win.hide();
  } catch {
    // 窗口可能已被其他路径收起。
  }
}

// ---------- blur_hide：SW_SHOWNOACTIVATE 恢复后没有 DOM blur，由后端低频核对真实前台句柄 ----------
function stopForegroundPoll() {
  if (foregroundPollTimer !== undefined) {
    window.clearInterval(foregroundPollTimer);
    foregroundPollTimer = undefined;
  }
}
function startForegroundPoll() {
  stopForegroundPoll();
  foregroundPollTimer = window.setInterval(() => {
    void pollForegroundOnce();
  }, 320);
}
async function pollForegroundOnce() {
  if (foregroundCheckBusy || disposed || visibilityMode.value !== "blur_hide") return;
  if (!openedOnce.value || pinned.value || settingsOpen.value || categoryMenuOpen.value) return;
  if (sending.value || dragging.value || dragImporting.value || sortGesture.value || imageGesture.value || isAutoHideSuppressed()) return;
  foregroundCheckBusy = true;
  try {
    const shouldClose = await checkMiniBlurHide();
    if (shouldClose && !disposed && !sortGesture.value && !imageGesture.value && !sending.value && !dragging.value && !dragImporting.value && !isAutoHideSuppressed()) {
      miniIsOpen = false;
      clearHoverPreview();
      await flushBrowseState();
    }
  } catch (error) {
    console.error("[mini] 检查前台窗口失败", error);
  } finally {
    foregroundCheckBusy = false;
  }
}

// ---------- 搜索 / 分页 / 无限滚动 ----------
function syncPageInput() {
  const next = String(clampPage(currentPage.value, totalPages.value));
  if (document.activeElement !== pageInputEl.value) pageInput.value = next;
}
watch([currentPage, totalPages], () => {
  pageInput.value = String(clampPage(currentPage.value, totalPages.value));
});
// ---------- 最后浏览位置：SQLite settings，防抖 350ms；搜索态不写普通浏览页 ----------
function isSearching() {
  return query.value.trim().length > 0;
}
function activeBrowseKey() {
  return browseKeyFor(smartView.value, categoryId.value, selectedTagId.value);
}
function markBrowseLocation(page = currentPage.value, immediate = false) {
  browsePersistence.markLocation(smartView.value, categoryId.value, page, {
    pagination: pageMode.value === "pagination",
    searching: isSearching(),
    immediate,
    tagId: selectedTagId.value,
  });
}
async function flushBrowseState(): Promise<void> {
  await browsePersistence.flush();
}
async function hydrateBrowseState() {
  await browsePersistence.hydrate();
}
/** 切换视图/清空搜索时采用该视图记住的页；其余加载只夹取，不强制回第 1 页。 */
function preparePageForLocation() {
  if (pageMode.value !== "pagination") {
    currentPage.value = 1;
    pageCount.value = 1;
    pageInput.value = "1";
    return;
  }
  const target = isSearching() ? 1 : savedBrowsePage(browsePersistence.state, activeBrowseKey());
  currentPage.value = target;
  pageCount.value = Math.max(1, pageCount.value, target);
  pageInput.value = String(target);
}
function applyBrowsePage(target: number) {
  currentPage.value = target;
  pageCount.value = Math.max(pageCount.value, target, 1);
  pageInput.value = String(target);
}
function scheduleReload(delayMs: number) {
  if (searchTimer !== undefined) {
    window.clearTimeout(searchTimer);
    searchTimer = undefined;
  }
  invalidateRenderedPage();
  pendingSearch = true;
  searchTimer = window.setTimeout(() => {
    searchTimer = undefined;
    pendingSearch = false;
    void reload();
  }, Math.max(0, delayMs));
}

/** 在防抖到期前立刻执行搜索（例如用户输入完马上按 Enter），而不是发送旧列表里的表情。 */
function flushPendingReload() {
  if (searchTimer !== undefined) {
    window.clearTimeout(searchTimer);
    searchTimer = undefined;
  }
  pendingSearch = false;
  void reload();
}

async function reload() {
  if (!browseRequestAllowed({ initialized: miniInitialized, hydrated: browseHydrated, restoring: restoringBrowse, disposed })) return;
  pendingSearch = false;
  clearHoverPreview();
  invalidateRenderedPage();
  const seq = ++requestSeq;
  const paged = pageMode.value === "pagination";
  const requestedPage = currentPage.value;
  const trace = traceStart("search");
  const trimmedQuery = query.value.trim();
  loading.value = true;
  loadingMore.value = false;
  loadError.value = "";
  items.value = [];
  total.value = 0;
  selectedIndex.value = -1;
  keyboardNavigated.value = false;
  gridRef.value?.scrollToTop();
  try {
    trace.mark("search-request", { page: paged ? requestedPage : 1, limit: paged ? pageSize.value : MINI_PAGE_SIZE, offset: paged ? (requestedPage - 1) * pageSize.value : 0, query: trimmedQuery });
    const result = await searchStickers({
      query: trimmedQuery,
      smartView: smartView.value,
      categoryId: categoryId.value,
      tagIds: selectedTagId.value !== null ? [selectedTagId.value] : undefined,
      limit: paged ? pageSize.value : MINI_PAGE_SIZE,
      offset: paged ? (requestedPage - 1) * pageSize.value : 0,
    });
    if (seq !== requestSeq || disposed) return;
    trace.mark("search-response", { total: result.total, returned: result.items.length, revision: result.libraryRevision ?? "" });
    if (paged) {
      pageCount.value = totalPageCount(result.total, pageSize.value);
      if (requestedPage > pageCount.value) {
        // 删除/筛选使最后一页消失：夹取到新的末页并重新请求，绝不展示越界空页。
        applyBrowsePage(pageCount.value);
        if (!isSearching()) markBrowseLocation(pageCount.value);
        void reload();
        return;
      }
      if (requestedPage < 1) {
        applyBrowsePage(1);
        void reload();
        return;
      }
    }
    items.value = result.items;
    total.value = result.total;
    selectedIndex.value = result.items.length > 0 ? 0 : -1;
    renderedSnapshot = {
      libraryRevision: result.libraryRevision ?? "",
      smartView: smartView.value,
      categoryId: categoryId.value,
      tagId: selectedTagId.value,
      query: trimmedQuery,
      page: currentPage.value,
      pageSize: pageSize.value,
      pageMode: pageMode.value,
      itemCount: result.items.length,
      total: result.total,
    };
    renderedDirty = false;
    syncPageInput();
    await nextTick();
    if (seq === requestSeq && !disposed) {
      gridRef.value?.scrollToTop();
      trace.mark("paint-dom", { items: items.value.length });
      traceFirstScreenPaint(trace, seq, { page: currentPage.value });
    }
  } catch (error) {
    if (seq !== requestSeq || disposed) return;
    invalidateRenderedPage();
    items.value = [];
    total.value = 0;
    selectedIndex.value = -1;
    loadError.value = errorMessage(error);
  } finally {
    if (seq === requestSeq) loading.value = false;
  }
}

async function loadMore() {
  if (pageMode.value !== "infinite" || loading.value || loadingMore.value || isDone.value || pendingSearch || disposed) return;
  const seq = requestSeq;
  loadingMore.value = true;
  const offset = items.value.length;
  try {
    const result = await searchStickers({
      query: query.value.trim(),
      smartView: smartView.value,
      categoryId: categoryId.value,
      tagIds: selectedTagId.value !== null ? [selectedTagId.value] : undefined,
      limit: MINI_PAGE_SIZE,
      offset,
    });
    if (seq !== requestSeq || disposed) return;
    const seen = new Set(items.value.map((item) => item.id));
    const fresh = result.items.filter((item) => !seen.has(item.id));
    if (fresh.length > 0) {
      items.value = [...items.value, ...fresh];
      total.value = Math.max(result.total, items.value.length);
    } else {
      // 空页或全部重复：停止无限触底加载。
      total.value = items.value.length;
    }
    if (renderedSnapshot && !renderedDirty) {
      renderedSnapshot = {
        ...renderedSnapshot,
        libraryRevision: result.libraryRevision ?? renderedSnapshot.libraryRevision,
        itemCount: items.value.length,
        total: total.value,
      };
    } else {
      // 无限滚动追加期间如果收到库变化，宁可下次呼出重新校验，也不标记为干净缓存。
      renderedDirty = true;
    }
  } catch (error) {
    if (seq !== requestSeq || disposed) return;
    // 保留已加载的表情，下次滚动到底部时仍可重试。
    showToast(errorMessage(error), "error");
  } finally {
    if (seq === requestSeq) loadingMore.value = false;
  }
}

function retryLoad() {
  if (!loading.value) void reload();
}

/** 跳到分页模式下的目标页；自动夹取到 1..=totalPages，切换后滚动条回到顶部。 */
function goToPage(requested: number) {
  if (sending.value || disposed || pageMode.value !== "pagination") return;
  const page = clampPage(requested, totalPages.value);
  pageInput.value = String(page);
  clearHoverPreview();
  if (page === currentPage.value) {
    if (!isSearching()) markBrowseLocation(page);
    if (loadError.value && !loading.value) void reload();
    return;
  }
  currentPage.value = page;
  keyboardNavigated.value = false;
  if (!isSearching()) markBrowseLocation(page);
  gridRef.value?.scrollToTop();
  if (pendingSearch) flushPendingReload();
  else scheduleReload(0);
}
function turnPage(delta: number) {
  goToPage(currentPage.value + delta);
}
function commitPageInput() {
  const parsed = parsePageInput(pageInput.value, totalPages.value);
  if (parsed === null) {
    pageInput.value = String(currentPage.value);
    return;
  }
  goToPage(parsed);
  pageInputEl.value?.select();
}
function onPageInputFocus(event: FocusEvent) {
  const el = event.target;
  if (el instanceof HTMLInputElement) void nextTick(() => el.select());
}
function onPageInputBlur() {
  // 未提交的草稿（空串/字母/小数）在失焦时恢复为当前真实页码。
  pageInput.value = String(currentPage.value);
}

watch(query, (nextQuery, previousQuery) => {
  keyboardNavigated.value = false;
  clearHoverPreview();
  if (restoringPool) return;
  if (poolMode.value === "pool") {
    onPoolQueryChanged();
    return;
  }
  if (restoringBrowse) return;
  const wasSearching = previousQuery.trim().length > 0;
  const nowSearching = nextQuery.trim().length > 0;
  if (pageMode.value === "pagination") {
    if (nowSearching) applyBrowsePage(1);
    else if (wasSearching) preparePageForLocation();
  }
  scheduleReload(SEARCH_DEBOUNCE_MS);
});
watch([smartView, categoryId, selectedTagId], () => {
  if (poolMode.value === "pool") return;
  keyboardNavigated.value = false;
  clearHoverPreview();
  if (restoringBrowse) return;
  preparePageForLocation();
  // 新位置与它记住/刚翻到的页一起立即落库；watch 是标签切换的唯一调度入口，避免重复 reload。
  markBrowseLocation(currentPage.value, true);
  scheduleReload(0);
});

// ---------- 迷你窗「QQ 淘金池」：独立取数、筛选/分页记忆、角标联动与右键忽略 ----------
const poolPageInputEl = ref<HTMLInputElement | null>(null);
let poolLastSearchRestorePage = 1;
function isPoolSearching() {
  return query.value.trim().length > 0;
}
function poolListInput(offset: number) {
  return {
    status: "pending" as const,
    searchPath: query.value.trim() || null,
    excludeFormats: poolHideBmp.value ? ["bmp"] : null,
    sortBy: poolSortBy.value,
    limit: MINI_POOL_PAGE_SIZE,
    offset,
  };
}
function savePoolPrefs() {
  try {
    localStorage.setItem(
      MINI_POOL_PREFS_KEY,
      serializeMiniPoolPrefs({
        // 搜索固定在第 1 页，但不能覆盖记住的淘金池普通浏览页。
        page: isPoolSearching() ? poolLastSearchRestorePage : poolPage.value,
        sortBy: poolSortBy.value,
        hideBmp: poolHideBmp.value,
        targetCategoryId: effectivePoolTarget.value,
        lastMode: poolLastMode.value,
      }),
    );
  } catch {
    // 本地存储不可用（隐私模式/配额）时仅本次会话生效，不影响浏览与收藏。
  }
}
function savePoolVisible() {
  try {
    localStorage.setItem(MINI_POOL_VISIBLE_KEY, poolVisible.value ? "1" : "0");
  } catch {
    // 同上：可见性退回会话内状态。
  }
}
function loadPoolLocalState() {
  try {
    const storedVisible = localStorage.getItem(MINI_POOL_VISIBLE_KEY);
    if (storedVisible === "0") poolVisible.value = false;
    else if (storedVisible === "1") poolVisible.value = true;
  } catch {
    poolVisible.value = true;
  }
  let prefs: MiniPoolPrefs = defaultMiniPoolPrefs();
  try {
    prefs = parseMiniPoolPrefs(localStorage.getItem(MINI_POOL_PREFS_KEY));
  } catch {
    prefs = defaultMiniPoolPrefs();
  }
  poolSortBy.value = prefs.sortBy;
  poolHideBmp.value = prefs.hideBmp;
  poolTargetCategoryId.value = prefs.targetCategoryId;
  poolPage.value = resolveMiniPoolInitialPage(prefs.page, false);
  poolLastSearchRestorePage = poolPage.value;
  poolPageCount.value = Math.max(1, poolPage.value);
  poolPageInput.value = String(poolPage.value);
  if (prefs.lastMode !== "pool") poolLastMode.value = "library";
}
function clearPoolSearchTimer() {
  if (poolSearchTimer !== undefined) {
    window.clearTimeout(poolSearchTimer);
    poolSearchTimer = undefined;
  }
}
function closePoolMenu() {
  poolMenu.value = null;
}
function cancelPoolWork() {
  poolRequestSeq += 1;
  clearPoolSearchTimer();
  poolLoading.value = false;
  closePoolMenu();
}
function schedulePoolReload(delayMs: number, resetSelection = true) {
  clearPoolSearchTimer();
  closePoolMenu();
  clearHoverPreview();
  if (searchTimer !== undefined) {
    window.clearTimeout(searchTimer);
    searchTimer = undefined;
  }
  pendingSearch = false;
  poolSearchTimer = window.setTimeout(() => {
    poolSearchTimer = undefined;
    void reloadPool(resetSelection);
  }, Math.max(0, delayMs));
}
function flushPoolReloadNow() {
  clearPoolSearchTimer();
  void reloadPool(true);
}
function onPoolQueryChanged() {
  keyboardNavigated.value = false;
  poolSelectedIndex.value = -1;
  if (restoringPool) return;
  poolPage.value = isPoolSearching() ? 1 : resolveMiniPoolInitialPage(poolLastSearchRestorePage, false);
  poolPageInput.value = String(poolPage.value);
  if (!isPoolSearching()) poolLastSearchRestorePage = poolPage.value;
  savePoolPrefs();
  schedulePoolReload(POOL_SEARCH_DEBOUNCE_MS, true);
}
async function reloadPool(resetSelection = true) {
  if (disposed || poolMode.value !== "pool") return;
  const seq = ++poolRequestSeq;
  const requestedPage = poolPage.value;
  poolLoading.value = true;
  poolError.value = "";
  if (resetSelection) {
    poolSelectedIndex.value = -1;
    keyboardNavigated.value = false;
    poolItems.value = [];
    poolTotal.value = 0;
    poolScrollRef.value?.scrollToTop();
  }
  try {
    const result = await listCachePoolItems(poolListInput((requestedPage - 1) * MINI_POOL_PAGE_SIZE));
    if (disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
    const count = Math.max(1, Math.ceil(result.total / MINI_POOL_PAGE_SIZE));
    poolPageCount.value = count;
    if (requestedPage > count) {
      poolPage.value = count;
      poolPageInput.value = String(count);
      if (!isPoolSearching()) poolLastSearchRestorePage = count;
      savePoolPrefs();
      poolLoading.value = false;
      void reloadPool(true);
      return;
    }
    poolItems.value = result.items;
    poolTotal.value = result.total;
    poolSelectedIndex.value = result.items.length > 0 ? 0 : -1;
    keyboardNavigated.value = false;
    poolPageInput.value = String(poolPage.value);
    if (!isPoolSearching()) poolLastSearchRestorePage = poolPage.value;
    savePoolPrefs();
    startPoolThumbWarmup(seq, result.items);
  } catch (error) {
    if (disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
    poolItems.value = [];
    poolTotal.value = 0;
    poolSelectedIndex.value = -1;
    poolError.value = errorMessage(error);
  } finally {
    if (seq === poolRequestSeq) poolLoading.value = false;
  }
}
/** 只对当前页里缺少缩略图/元数据的少量条目分批补缩略图；绝不在打开时探测全池。 */
function startPoolThumbWarmup(seq: number, list: readonly PoolItemDto[]) {
  const ids = list
    .filter((item) => item.status !== "missing" && item.width !== 0 && (!item.thumbAbsPath || item.width === null || item.isAnimated === null))
    .map((item) => item.id);
  if (ids.length === 0) return;
  void (async () => {
    let touched = false;
    try {
      for (let cursor = 0; cursor < ids.length; cursor += POOL_THUMB_CHUNK) {
        if (disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
        const chunk = ids.slice(cursor, cursor + POOL_THUMB_CHUNK);
        const result = await ensurePoolThumbs(chunk);
        if (disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
        if (result.generated > 0 || result.failed > 0) touched = true;
      }
      if (!touched || disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
      const fresh = await listCachePoolItems(poolListInput((poolPage.value - 1) * MINI_POOL_PAGE_SIZE));
      if (disposed || seq !== poolRequestSeq || poolMode.value !== "pool") return;
      const byId = new Map(fresh.items.map((item) => [item.id, item]));
      poolItems.value = poolItems.value.map((item) => {
        const next = byId.get(item.id);
        if (!next || item.status === "missing" || next.status === "missing") return item;
        return {
          ...item,
          thumbRelPath: next.thumbRelPath,
          thumbAbsPath: next.thumbAbsPath,
          width: next.width,
          height: next.height,
          isAnimated: next.isAnimated,
        };
      });
    } catch (error) {
      // 预览补全失败只影响缩略图/元数据展示，不打断浏览，也不触碰源文件。
      console.error("[mini] 淘金池缩略图预取失败", error);
    }
  })();
}
function goToPoolPage(requested: number) {
  if (sending.value || disposed || poolMode.value !== "pool") return;
  const page = clampPage(requested, poolPageTotal.value);
  poolPageInput.value = String(page);
  clearHoverPreview();
  if (page === poolPage.value) {
    if (poolError.value && !poolLoading.value) void reloadPool(true);
    return;
  }
  poolPage.value = page;
  keyboardNavigated.value = false;
  if (!isPoolSearching()) poolLastSearchRestorePage = page;
  savePoolPrefs();
  poolScrollRef.value?.scrollToTop();
  schedulePoolReload(0, true);
}
function turnPoolPage(delta: number) {
  if (poolLoading.value) return;
  goToPoolPage(poolPage.value + delta);
}
function commitPoolPageInput() {
  const parsed = parsePageInput(poolPageInput.value, poolPageTotal.value);
  if (parsed === null) {
    poolPageInput.value = String(poolPage.value);
    return;
  }
  goToPoolPage(parsed);
  poolPageInputEl.value?.select();
}
function onPoolPageInputFocus(event: FocusEvent) {
  const el = event.target;
  if (el instanceof HTMLInputElement) void nextTick(() => el.select());
}
function onPoolPageInputBlur() {
  poolPageInput.value = String(poolPage.value);
}
function applyPoolFilterChange(patch: { sortBy?: MiniPoolPrefs["sortBy"]; hideBmp?: boolean }) {
  const current: MiniPoolPrefs = {
    page: poolPage.value,
    sortBy: poolSortBy.value,
    hideBmp: poolHideBmp.value,
    targetCategoryId: effectivePoolTarget.value,
    lastMode: poolLastMode.value,
  };
  const next = withMiniPoolFilterChange(current, patch);
  if (next.sortBy === poolSortBy.value && next.hideBmp === poolHideBmp.value) {
    // 非法值被忽略：把受控控件恢复为真实状态。
    if (patch.sortBy !== undefined) poolSortBy.value = next.sortBy;
    if (patch.hideBmp !== undefined) poolHideBmp.value = next.hideBmp;
    return;
  }
  poolSortBy.value = next.sortBy;
  poolHideBmp.value = next.hideBmp;
  poolPage.value = next.page;
  if (!isPoolSearching()) poolLastSearchRestorePage = next.page;
  poolPageInput.value = String(next.page);
  savePoolPrefs();
  schedulePoolReload(0, true);
}
function onPoolSortChange(event: Event) {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) return;
  const option = POOL_SORT_OPTIONS.find((entry) => entry.value === target.value);
  if (!option) {
    target.value = poolSortBy.value;
    return;
  }
  applyPoolFilterChange({ sortBy: option.value });
}
function onPoolHideBmpChange(event: Event) {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) return;
  applyPoolFilterChange({ hideBmp: target.checked });
}
function onPoolTargetChange(event: Event) {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) return;
  const next = parsePoolTargetCategoryValue(target.value, userCategories.value);
  if (next === effectivePoolTarget.value) {
    target.value = effectivePoolTarget.value === null ? "" : String(effectivePoolTarget.value);
    return;
  }
  poolTargetCategoryId.value = next;
  savePoolPrefs();
}
function leavePoolForLibrary() {
  if (poolMode.value !== "pool") return;
  cancelPoolWork();
  clearHoverPreview();
  poolMode.value = "library";
  poolLastMode.value = "library";
  keyboardNavigated.value = false;
  savePoolPrefs();
  if (query.value !== "") {
    restoringPool = true;
    query.value = "";
    void nextTick(() => {
      restoringPool = false;
    });
  }
}
function togglePoolVisible() {
  poolVisible.value = !poolVisible.value;
  savePoolVisible();
  const hiddenActivePool = !poolVisible.value && poolMode.value === "pool";
  if (hiddenActivePool) leavePoolForLibrary();
  if (!miniInitialized) return;
  preparePageForLocation();
  scheduleReload(0);
  if (hiddenActivePool) showToast("已隐藏「QQ 淘金池」，已回到精选视图；可在设置里随时重新显示", "success");
}
function selectPool() {
  if (sending.value || !poolVisible.value) return;
  categoryMenuOpen.value = false;
  settingsOpen.value = false;
  closePoolMenu();
  clearHoverPreview();
  if (poolMode.value !== "pool") {
    if (searchTimer !== undefined) {
      window.clearTimeout(searchTimer);
      searchTimer = undefined;
    }
    pendingSearch = false;
    requestSeq += 1;
    loading.value = false;
    loadingMore.value = false;
    poolMode.value = "pool";
    poolLastMode.value = "pool";
    keyboardNavigated.value = false;
    poolSelectedIndex.value = -1;
    savePoolPrefs();
    if (query.value !== "") {
      restoringPool = true;
      query.value = "";
      void nextTick(() => {
        restoringPool = false;
      });
    }
    poolPage.value = resolveMiniPoolInitialPage(poolLastSearchRestorePage, false);
    poolPageInput.value = String(poolPage.value);
    schedulePoolReload(0, true);
  }
  void focusSearch(false);
  void scrollActiveTabIntoView();
}
function restorePoolBadgeFields(id: number, snapshot: Pick<PoolItemDto, "promotedInLibrary" | "promotedIsFavorite" | "promotedCategoryIds">) {
  poolItems.value = poolItems.value.map((item) =>
    item.id === id
      ? {
          ...item,
          promotedInLibrary: snapshot.promotedInLibrary,
          promotedIsFavorite: snapshot.promotedIsFavorite,
          promotedCategoryIds: snapshot.promotedCategoryIds,
        }
      : item,
  );
}
function releaseBadgeButtonFocus() {
  if (document.activeElement instanceof HTMLElement && document.activeElement.classList.contains("mini-pool-badge-btn")) {
    document.activeElement.blur();
  }
  void focusSearch(false);
}
function snapshotPoolBadge(item: PoolItemDto) {
  return {
    promotedInLibrary: item.promotedInLibrary,
    promotedIsFavorite: item.promotedIsFavorite,
    promotedCategoryIds: [...item.promotedCategoryIds],
  };
}
async function handlePoolFavorite(index: number) {
  const item = poolItems.value[index];
  if (!item || item.status === "missing" || poolBadgePending.has(item.id) || disposed) return;
  const id = item.id;
  const snapshot = snapshotPoolBadge(item);
  const lit = poolFavoriteNextState([item]);
  poolBadgePending.add(id);
  // 乐观更新只改这一张卡片的角标字段，不删除卡片、不改选中/页码、不收起窗口、不重载列表。
  poolItems.value = applyPoolToggleLocally(poolItems.value, [id], { kind: "favorite", lit });
  releaseBadgeButtonFocus();
  try {
    const result: PoolToggleResult = await togglePoolFavorite([id], lit);
    if (disposed || poolMode.value !== "pool") return;
    if (result.missing > 0) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [id]);
      showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
    } else if (result.failed > 0) {
      restorePoolBadgeFields(id, snapshot);
      showToast("更新收藏失败，请稍后重试", "error");
    } else {
      showToast(lit ? "❤️ 已收入「收藏」（不强制归类，卡片保留在当前画面）" : "已取消收藏（表情与分类保留）", "success");
    }
  } catch (error) {
    if (disposed || poolMode.value !== "pool") return;
    if (isPoolSourceMissingError(error)) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [id]);
      showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
    } else {
      restorePoolBadgeFields(id, snapshot);
      showToast("更新收藏失败：" + errorMessage(error), "error");
    }
  } finally {
    poolBadgePending.delete(id);
  }
}
function isPoolTargetLitNow(item: PoolItemDto) {
  return item.promotedInLibrary === true && (effectivePoolTarget.value === null || item.promotedCategoryIds.includes(effectivePoolTarget.value));
}
async function handlePoolTarget(index: number) {
  const item = poolItems.value[index];
  if (!item || item.status === "missing" || poolBadgePending.has(item.id) || disposed) return;
  const id = item.id;
  const target = effectivePoolTarget.value;
  const lit = poolTargetNextState([item], target);
  if (target === null && isPoolTargetLitNow(item)) {
    releaseBadgeButtonFocus();
    showToast("⭐ 当前不指定目标分类：已在主库即点亮，不会强制归入任何分类", "success");
    return;
  }
  const snapshot = snapshotPoolBadge(item);
  poolBadgePending.add(id);
  poolItems.value = applyPoolToggleLocally(poolItems.value, [id], { kind: "category", categoryId: target, lit });
  releaseBadgeButtonFocus();
  const name = poolTargetCategoryName.value || "目标分类";
  try {
    const result: PoolToggleResult = await togglePoolCategory([id], target, lit);
    if (disposed || poolMode.value !== "pool") return;
    if (result.missing > 0) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [id]);
      showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
    } else if (result.failed > 0) {
      restorePoolBadgeFields(id, snapshot);
      showToast("更新目标分类失败，请稍后重试", "error");
    } else if (target === null) {
      showToast("⭐ 已收入主库（不指定分类）", "success");
    } else {
      showToast(lit ? `⭐ 已加入「${name}」` : `⭐ 已从「${name}」移出（其它分类保留）`, "success");
    }
  } catch (error) {
    if (disposed || poolMode.value !== "pool") return;
    if (isPoolSourceMissingError(error)) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [id]);
      showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
    } else {
      restorePoolBadgeFields(id, snapshot);
      showToast("更新目标分类失败：" + errorMessage(error), "error");
    }
  } finally {
    poolBadgePending.delete(id);
  }
}
function onPoolGridSelect(index: number) {
  if (index < 0 || index >= poolItems.value.length) return;
  poolSelectedIndex.value = index;
  keyboardNavigated.value = false;
}
function onPoolGridActivate(index: number) {
  if (settingsOpen.value || categoryMenuOpen.value || imageGesture.value || dropPending.value || suppressImageClick) return;
  void activatePool(index);
}
/** 单击或 Enter：用缓存原图直发（use_pool_item 只写剪贴板/自动粘贴，不写主库、不改池状态、不动源文件）。 */
async function activatePool(index: number) {
  if (sending.value || disposed || poolMode.value !== "pool" || imageGesture.value || dropPending.value || suppressImageClick) return;
  if (poolSearchTimer !== undefined) {
    flushPoolReloadNow();
    return;
  }
  if (poolLoading.value) return;
  const item = poolItems.value[index];
  if (!item || index < 0) return;
  closePoolMenu();
  clearHoverPreview();
  if (item.status === "missing") {
    poolSelectedIndex.value = index;
    showToast("该缓存原图已失效（可能已被 QQ 清理），无法发送", "warning");
    return;
  }
  sending.value = true;
  suppressAutoHide(10_000);
  // 迷你窗没有“发送后自动收起”的设置时保持原有可见性约定：跟随主库发送的隐藏策略。
  const staysVisibleOnSend = pinned.value || visibilityMode.value !== "click_hide";
  let trailingSuppressMs = 300;
  try {
    const result = await usePoolItem(item.id);
    if (disposed) return;
    if (result.warning) {
      trailingSuppressMs = 0;
      await revealForToast();
      clearAutoHideSuppression();
      showToast(result.warning, "warning");
    } else if (!staysVisibleOnSend) {
      miniIsOpen = false;
      clearHoverPreview();
    }
  } catch (error) {
    trailingSuppressMs = 0;
    clearAutoHideSuppression();
    try {
      if (!(await win.isVisible())) {
        await win.show();
        miniIsOpen = true;
        await win.setFocus();
      }
    } catch {
      // 窗口不可用时仍尽量保留失效/错误状态供下次展示。
    }
    if (isPoolSourceMissingError(error)) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [item.id]);
      showToast("该缓存原图已失效（可能已被 QQ 清理），无法发送", "warning");
    } else {
      showToast(errorMessage(error), "error");
    }
  } finally {
    sending.value = false;
    if (trailingSuppressMs > 0) suppressAutoHide(trailingSuppressMs);
    else clearAutoHideSuppression();
    void focusSearch(false);
  }
}
function onPoolContextMenu(event: MouseEvent, index: number) {
  const item = poolItems.value[index];
  if (!item || disposed) return;
  clearHoverPreview();
  poolSelectedIndex.value = index;
  keyboardNavigated.value = false;
  const pos = clampPoolMenuPosition(
    { x: event.clientX, y: event.clientY },
    { width: 232, height: 92 },
    { width: window.innerWidth, height: window.innerHeight },
  );
  poolMenu.value = { item, index, x: pos.x, y: pos.y };
  void nextTick(() => {
    const first = document.querySelector<HTMLElement>(".mini-pool-context-item");
    first?.focus({ preventScroll: true });
  });
}
async function ignorePoolMenuItem() {
  const menu = poolMenu.value;
  if (!menu || disposed) return;
  const id = menu.item.id;
  if (poolBadgePending.has(id)) return;
  closePoolMenu();
  poolBadgePending.add(id);
  try {
    const changed = await ignorePoolItems([id]);
    if (disposed || poolMode.value !== "pool") return;
    if (changed > 0) {
      const currentIndex = poolItems.value.findIndex((item) => item.id === id);
      const next = poolItems.value.filter((item) => item.id !== id);
      poolSelectedIndex.value = currentIndex < 0 ? Math.max(-1, Math.min(poolSelectedIndex.value, next.length - 1)) : selectionAfterRemoval(poolSelectedIndex.value, currentIndex, next.length);
      poolItems.value = next;
      poolTotal.value = Math.max(0, poolTotal.value - 1);
      keyboardNavigated.value = false;
      showToast("已忽略这张（仅标记忽略，未删除 QQ 原始缓存）", "success");
    } else {
      showToast("这张缓存状态已变化，未重复忽略", "warning");
    }
  } catch (error) {
    if (!disposed) showToast("忽略失败：" + errorMessage(error), "error");
  } finally {
    poolBadgePending.delete(id);
    void focusSearch(false);
  }
}

// ---------- 分类 / 库变更刷新 ----------
async function fetchCategories(accept: () => boolean = () => true): Promise<CategoryDto[] | null> {
  try {
    const list = await listCategories();
    if (disposed || !accept()) return null;
    categories.value = list;
    return list;
  } catch (error) {
    // 分类条失败不影响表情网格；保留上一次成功的分类列表。
    console.error("[mini] 读取分类失败", error);
    return null;
  }
}
/** 读取用户标签胶囊；列表刷新后若当前选中的标签已被删除则自动取消筛选。 */
async function refreshTags(accept: () => boolean = () => true): Promise<void> {
  try {
    const list = await listTags();
    if (disposed || !accept()) return;
    tags.value = list;
    if (selectedTagId.value !== null && !list.some((tag) => tag.id === selectedTagId.value)) {
      selectedTagId.value = null;
    }
  } catch (error) {
    // 标签条失败不影响表情网格；保留上一次成功的标签列表。
    console.error("[mini] 读取标签失败", error);
  }
}
function isCurrentLocationVisible(list: CategoryDto[]): boolean {
  if (categoryId.value !== null) {
    return !hiddenCategoryIds.value.includes(categoryId.value) && list.some((category) => category.id === categoryId.value && !category.isHidden);
  }
  return visibleSmartViews.value.includes(smartView.value);
}
/** 把设置变化或分类删除后的安全回退写成真实位置：保留 pagesByView，只修正当前位置并立即落库。 */
function adoptRestoredLocation(restored: MiniBrowseRestore) {
  browsePersistence.replace(withBrowseLocation(browsePersistence.state, restored.smartView, restored.categoryId, restored.tagId ?? null), true);
  smartView.value = restored.smartView;
  categoryId.value = restored.categoryId;
  selectedTagId.value = restored.tagId ?? null;
  keyboardNavigated.value = false;
  clearHoverPreview();
  if (restored.allHidden) {
    showToast("迷你窗的智能视图和分类已全部隐藏，已临时显示「收藏」；请点击齿轮设置重新开启至少一个显示项。", "warning");
  }
}
async function refreshCategories() {
  const list = await fetchCategories();
  if (!list) return;
  const normalizedTarget = normalizePoolTargetCategory(poolTargetCategoryId.value, list.filter((category) => !category.isHidden));
  if (normalizedTarget !== poolTargetCategoryId.value) {
    poolTargetCategoryId.value = normalizedTarget;
    savePoolPrefs();
  }
  if (restoringBrowse) return;
  void refreshTags();
  // 初始化尚未完成（浏览记忆还没 hydrate / 首次呼出还没恢复）时不校验 refs 里的默认值，避免误覆盖已保存位置。
  if (!browseHydrated || !miniInitialized) return;
  if (!isCurrentLocationVisible(list)) {
    // 分类被删/隐藏，或设置刚把当前智能视图/分类隐藏：回退到首个可见标签（没有则首个可见分类，全隐藏兜底收藏）。
    const restored = resolveMiniBrowseRestore(
      { ...browsePersistence.state, smartView: smartView.value, categoryId: categoryId.value, tagId: selectedTagId.value },
      list,
      { visibleSmartViews: visibleSmartViews.value, hiddenCategoryIds: hiddenCategoryIds.value },
    );
    adoptRestoredLocation(restored);
  }
}

function scheduleLibraryRefresh(delayMs = LIBRARY_REFRESH_DEBOUNCE_MS) {
  if (disposed) return;
  renderedDirty = true;
  if (libraryTimer !== undefined) window.clearTimeout(libraryTimer);
  libraryTimer = window.setTimeout(() => {
    libraryTimer = undefined;
    void refreshFromLibrary();
  }, Math.max(0, delayMs));
}

async function refreshFromLibrary() {
  if (disposed || !miniIsOpen) return;
  if (poolMode.value === "pool") {
    await refreshCategories();
    return;
  }
  invalidateRenderedPage();
  await refreshCategories();
  if (disposed || !miniIsOpen) return;
  // 正在发送 / 等待搜索防抖时不抢跑：稍后重试，避免重置发送流程依赖的列表。
  if (sending.value || pendingSearch) {
    scheduleLibraryRefresh(220);
    return;
  }
  await reload();
}

// ---------- 分类条：滚轮 / 左键拖拽滚动 / 溢出渐变与微调按钮 ----------
function updateTabsOverflow() {
  const el = tabsRef.value;
  if (!el) {
    canScrollLeft.value = false;
    canScrollRight.value = false;
    return;
  }
  const hasOverflow = el.scrollWidth > el.clientWidth + 1;
  canScrollLeft.value = hasOverflow && el.scrollLeft > 1;
  canScrollRight.value = hasOverflow && el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
}
function onTabsWheel(event: WheelEvent) {
  const el = tabsRef.value;
  if (!el || el.scrollWidth <= el.clientWidth + 1) return;
  const primaryDelta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
  if (primaryDelta === 0) return;
  const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? el.clientWidth : 1;
  el.scrollLeft += primaryDelta * unit;
  updateTabsOverflow();
}
function onTagsWheel(event: WheelEvent) {
  const el = tagsBarRef.value;
  if (!el || el.scrollWidth <= el.clientWidth + 1) return;
  const primaryDelta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
  if (primaryDelta === 0) return;
  const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? el.clientWidth : 1;
  el.scrollLeft += primaryDelta * unit;
}
function scrollTabsBy(direction: -1 | 1) {
  const el = tabsRef.value;
  if (!el) return;
  const distance = Math.max(96, Math.round(el.clientWidth * 0.62));
  el.scrollBy({ left: direction * distance, behavior: "smooth" });
  updateTabsOverflow();
}
async function scrollActiveTabIntoView() {
  await nextTick();
  const el = tabsRef.value;
  if (!el || disposed) return;
  const tab = el.querySelector<HTMLElement>(`[data-tab-key="${activeTabKey.value}"]`);
  if (!tab) {
    updateTabsOverflow();
    return;
  }
  const navRect = el.getBoundingClientRect();
  const tabRect = tab.getBoundingClientRect();
  const itemStart = tabRect.left - navRect.left + el.scrollLeft;
  const itemEnd = itemStart + tabRect.width;
  const next = scrollLeftToReveal(itemStart, itemEnd, el.scrollLeft, el.clientWidth, 10);
  if (Math.abs(next - el.scrollLeft) > 1) el.scrollTo({ left: next, behavior: "smooth" });
  updateTabsOverflow();
}
function detachSortPointerListeners() {
  window.removeEventListener("pointermove", onSortPointerMove);
  window.removeEventListener("pointerup", onSortPointerUp);
  window.removeEventListener("pointercancel", onSortPointerCancel);
  window.removeEventListener("blur", onSortWindowBlur);
}
function sortRootFor(kind: SortGesture["kind"]): HTMLElement | null {
  return kind === "tab" ? tabsRef.value : tagsBarRef.value;
}
function sortItemSelector(kind: SortGesture["kind"]): string {
  return kind === "tab" ? ".mini-tab-category" : ".mini-tag-pill";
}
function endSortGesture(suppressClick: boolean) {
  const gesture = sortGesture.value;
  if (!gesture) return;
  const kind = gesture.kind;
  const wasDragging = gesture.press.phase === "dragging";
  if (sortPressTimer !== undefined) {
    window.clearTimeout(sortPressTimer);
    sortPressTimer = undefined;
  }
  detachSortPointerListeners();
  tabsDragging.value = false;
  tagsDragging.value = false;
  const capture = sortCaptureElement;
  sortCaptureElement = null;
  if (capture) {
    try {
      if (capture.hasPointerCapture(gesture.pointerId)) capture.releasePointerCapture(gesture.pointerId);
    } catch {
      // 指针捕获可能已被系统取消；排序清理不依赖它。
    }
  }
  sortGesture.value = null;
  if (wasDragging) settleGestureAutoHide();
  if (suppressClick) {
    if (kind === "tab") suppressTabClick = true;
    else suppressTagClick = true;
    if (sortDragResetTimer !== undefined) window.clearTimeout(sortDragResetTimer);
    sortDragResetTimer = window.setTimeout(() => {
      suppressTabClick = false;
      suppressTagClick = false;
      sortDragResetTimer = undefined;
    }, MINI_DRAG_CLICK_GUARD_MS);
  }
}
function cancelSortGesture() {
  if (sortGesture.value) endSortGesture(true);
}
function readSortRects(root: HTMLElement, kind: SortGesture["kind"]): MiniSortRect[] {
  return Array.from(root.querySelectorAll<HTMLElement>(sortItemSelector(kind))).flatMap((el) => {
    const id = Number(el.dataset.sortId);
    if (!Number.isSafeInteger(id) || id <= 0) return [];
    const rect = el.getBoundingClientRect();
    return [{ id, left: rect.left, right: rect.right }];
  });
}
function updateSortCandidate(gesture: SortGesture) {
  const root = sortRootFor(gesture.kind);
  if (!root) return;
  const target = resolveSortTarget(readSortRects(root, gesture.kind), gesture.press.x, gesture.sourceId);
  if (!target) {
    gesture.targetId = null;
    gesture.placeAfter = false;
    gesture.indicatorX = null;
    return;
  }
  gesture.targetId = target.targetId;
  gesture.placeAfter = target.placeAfter;
  const targetEl = Array.from(root.querySelectorAll<HTMLElement>(sortItemSelector(gesture.kind))).find((el) => Number(el.dataset.sortId) === target.targetId);
  if (!targetEl) {
    gesture.indicatorX = null;
    return;
  }
  const rootRect = root.getBoundingClientRect();
  const rect = targetEl.getBoundingClientRect();
  gesture.indicatorX = rect.left - rootRect.left - root.clientLeft + root.scrollLeft + (target.placeAfter ? rect.width + 2 : -2);
  gesture.indicatorTop = rect.top - rootRect.top - root.clientTop + root.scrollTop;
  gesture.indicatorHeight = rect.height;
}
function onSortPointerDown(kind: SortGesture["kind"], event: PointerEvent) {
  if (disposed || sortGesture.value || sortCommitBusy || imageGesture.value || dropPending.value) return;
  if (!isPrimaryPress(event.button, event.isPrimary) || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (kind === "tab" && suppressTabClick) return;
  if (kind === "tag" && suppressTagClick) return;
  const root = sortRootFor(kind);
  const target = event.target instanceof Element ? event.target.closest<HTMLElement>(sortItemSelector(kind)) : null;
  if (!root || !target || !root.contains(target)) return;
  const sourceId = Number(target.dataset.sortId);
  if (!Number.isSafeInteger(sourceId) || sourceId <= 0) return;
  const label = kind === "tab" ? categories.value.find((category) => category.id === sourceId)?.name : tags.value.find((tag) => tag.id === sourceId)?.name;
  if (!label) return;
  const rect = target.getBoundingClientRect();
  const pointerId = event.pointerId;
  sortGesture.value = {
    kind,
    pointerId,
    sourceId,
    label,
    press: beginMiniPress(event.clientX, event.clientY),
    grabX: event.clientX - rect.left,
    grabY: event.clientY - rect.top,
    width: rect.width,
    height: rect.height,
    targetId: null,
    placeAfter: false,
    indicatorX: null,
    indicatorTop: 0,
    indicatorHeight: 0,
  };
  sortCaptureElement = target;
  window.addEventListener("pointermove", onSortPointerMove, { passive: false });
  window.addEventListener("pointerup", onSortPointerUp);
  window.addEventListener("pointercancel", onSortPointerCancel);
  window.addEventListener("blur", onSortWindowBlur);
  sortPressTimer = window.setTimeout(() => {
    sortPressTimer = undefined;
    const gesture = sortGesture.value;
    if (!gesture || gesture.pointerId !== pointerId || gesture.press.phase !== "pending") return;
    const next = reduceMiniPress(gesture.press, { type: "hold" }, MINI_PRESS_MOVE_TOLERANCE_PX);
    if (next.phase !== "dragging") {
      endSortGesture(false);
      return;
    }
    gesture.press = next;
    tabsDragging.value = gesture.kind === "tab";
    tagsDragging.value = gesture.kind === "tag";
    // 进入真正拖动后才开始防自动收窗，轻点与未达阈值的短按不改变显隐节奏。
    suppressAutoHide(300_000);
    clearHoverPreview();
    try {
      sortCaptureElement?.setPointerCapture(pointerId);
    } catch {
      // 捕获失败时 window 上的监听仍能完成排序。
    }
    updateSortCandidate(gesture);
  }, MINI_LONG_PRESS_MS);
}
function onTabsPointerDown(event: PointerEvent) {
  onSortPointerDown("tab", event);
}
function onTagPointerDown(event: PointerEvent) {
  onSortPointerDown("tag", event);
}
function onSortPointerMove(event: PointerEvent) {
  const gesture = sortGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  if (gesture.press.phase === "pending") {
    const next = reduceMiniPress(gesture.press, { type: "move", x: event.clientX, y: event.clientY }, MINI_PRESS_MOVE_TOLERANCE_PX);
    gesture.press = next;
    if (next.phase === "cancelled") endSortGesture(false);
    return;
  }
  if (gesture.press.phase !== "dragging") return;
  event.preventDefault();
  const next = reduceMiniPress(gesture.press, { type: "move", x: event.clientX, y: event.clientY }, MINI_PRESS_MOVE_TOLERANCE_PX);
  if (next.phase !== "dragging") return;
  gesture.press = next;
  const root = sortRootFor(gesture.kind);
  if (root) {
    const bounds = root.getBoundingClientRect();
    if (gesture.press.x < bounds.left + 30) root.scrollLeft = Math.max(0, root.scrollLeft - 14);
    else if (gesture.press.x > bounds.right - 30) root.scrollLeft += 14;
  }
  updateSortCandidate(gesture);
}
function onSortPointerUp(event: PointerEvent) {
  const gesture = sortGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  if (gesture.press.phase === "pending") {
    // 短按：不进入排序、不吞 click，让原生按钮正常切换视图/标签。
    endSortGesture(false);
    return;
  }
  if (gesture.press.phase !== "dragging") return;
  event.preventDefault();
  const kind = gesture.kind;
  const sourceId = gesture.sourceId;
  const targetId = gesture.targetId;
  const placeAfter = gesture.placeAfter;
  endSortGesture(true);
  if (targetId !== null && targetId !== sourceId) void commitSort(kind, sourceId, targetId, placeAfter);
}
function onSortPointerCancel(event: PointerEvent) {
  const gesture = sortGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  endSortGesture(gesture.press.phase === "dragging");
}
function onSortWindowBlur() {
  const gesture = sortGesture.value;
  if (gesture) endSortGesture(gesture.press.phase === "dragging");
}
async function commitSort(kind: SortGesture["kind"], sourceId: number, targetId: number, placeAfter: boolean) {
  if (sortCommitBusy || disposed) return;
  sortCommitBusy = true;
  const previousCategories = categories.value;
  const previousTags = tags.value;
  try {
    if (kind === "tab") {
      const allIds = previousCategories.map((category) => category.id);
      const visibleIds = displayCategories.value.map((category) => category.id);
      const nextIds = reorderVisibleIds(allIds, visibleIds, sourceId, targetId, placeAfter);
      if (nextIds.every((id, index) => id === allIds[index])) return;
      const byId = new Map(previousCategories.map((category) => [category.id, category]));
      categories.value = nextIds.map((id) => byId.get(id)!);
      const saved = await reorderCategories(nextIds);
      if (disposed) return;
      categories.value = saved;
      void refreshTags();
    } else {
      const allIds = previousTags.map((tag) => tag.id);
      const nextIds = reorderVisibleIds(allIds, allIds, sourceId, targetId, placeAfter);
      if (nextIds.every((id, index) => id === allIds[index])) return;
      const byId = new Map(previousTags.map((tag) => [tag.id, tag]));
      tags.value = nextIds.map((id) => byId.get(id)!);
      const saved = await reorderTags(nextIds);
      if (disposed) return;
      tags.value = saved;
    }
  } catch (error) {
    if (disposed) return;
    if (kind === "tab") {
      categories.value = previousCategories;
      showToast("保存分类顺序失败：" + errorMessage(error), "error");
      void refreshCategories();
    } else {
      tags.value = previousTags;
      showToast("保存标签顺序失败：" + errorMessage(error), "error");
      void refreshTags();
    }
  } finally {
    sortCommitBusy = false;
  }
}

// ---------- 图片长按拖放：独立于原生文件拖入与单击发送，不改池列表、不切视图、不关窗 ----------
type ImageDropCommit = Pick<ImageDragGesture, "origin" | "sourceId" | "target" | "plan">;
function detachImagePointerListeners() {
  window.removeEventListener("pointermove", onImagePointerMove, { passive: false } as EventListenerOptions);
  window.removeEventListener("pointerup", onImagePointerUp);
  window.removeEventListener("pointercancel", onImagePointerCancel);
  window.removeEventListener("blur", onImageWindowBlur);
}
function armImageClickGuard(ms = MINI_DRAG_CLICK_GUARD_MS) {
  suppressImageClick = true;
  if (imageClickResetTimer !== undefined) window.clearTimeout(imageClickResetTimer);
  imageClickResetTimer = window.setTimeout(() => {
    suppressImageClick = false;
    imageClickResetTimer = undefined;
  }, ms);
}
function endImageGesture(suppressClick: boolean) {
  const gesture = imageGesture.value;
  const wasDragging = gesture?.press.phase === "dragging";
  if (imagePressTimer !== undefined) {
    window.clearTimeout(imagePressTimer);
    imagePressTimer = undefined;
  }
  detachImagePointerListeners();
  imageGesture.value = null;
  const capture = imageCaptureElement;
  imageCaptureElement = null;
  if (capture) {
    capture.classList.remove("is-drag-source");
    if (gesture) {
      try {
        if (capture.hasPointerCapture(gesture.pointerId)) capture.releasePointerCapture(gesture.pointerId);
      } catch {
        // 捕获已释放时只需清掉浮层状态。
      }
    }
  }
  if (wasDragging) settleGestureAutoHide();
  if (suppressClick) armImageClickGuard();
}
function cancelImageGesture() {
  if (!imageGesture.value) return;
  const wasDragging = imageGesture.value.press.phase === "dragging";
  endImageGesture(true);
  if (wasDragging) armImageClickGuard(1500);
}
function imageMembership(gesture: ImageDragGesture) {
  if (gesture.origin === "library") {
    const current = items.value.find((item) => item.id === gesture.sourceId);
    if (!current) return {};
    return { categoryIds: current.categoryIds, isFavorite: current.isFavorite, tagIds: current.tags.map((tag) => tag.id) };
  }
  const item = poolItems.value.find((entry) => entry.id === gesture.sourceId);
  if (!item) return {};
  return {
    categoryIds: item.promotedInLibrary ? item.promotedCategoryIds : [],
    isFavorite: item.promotedInLibrary && item.promotedIsFavorite,
    tagIds: undefined,
  };
}
function updateImageDropTarget(gesture: ImageDragGesture, x: number, y: number) {
  const under = document.elementFromPoint(x, y);
  const targetEl = under?.closest<HTMLElement>("[data-drop-kind]") ?? null;
  const parsed =
    targetEl && targetEl.dataset.dropKind
      ? parseMiniDropTarget(targetEl.dataset.dropKind, targetEl.dataset.dropId ?? null, targetEl.dataset.dropLabel ?? "")
      : null;
  gesture.target = parsed;
  gesture.plan = planMiniImageDrop(gesture.origin, parsed, imageMembership(gesture));
}
function onMainPointerDown(event: PointerEvent) {
  if (disposed || imageGesture.value || sortGesture.value || sortCommitBusy || dropPending.value || suppressImageClick) return;
  if (!isPrimaryPress(event.button, event.isPrimary) || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (sending.value || dragging.value || dragImporting.value || settingsOpen.value || categoryMenuOpen.value || poolMenu.value) return;
  const target = event.target instanceof Element ? event.target : null;
  const tile = target?.closest<HTMLElement>(".mini-tile") ?? null;
  if (!tile || target?.closest("button, input, select, textarea, a")) return;
  const origin: MiniDropOrigin = poolMode.value === "pool" ? "pool" : "library";
  const index = Number(tile.dataset.miniIndex);
  if (!Number.isSafeInteger(index) || index < 0) return;
  let sourceId: number;
  let label: string;
  if (origin === "pool") {
    const item = poolItems.value[index];
    if (!item || item.id !== Number(tile.dataset.poolId)) return;
    sourceId = item.id;
    label = poolMenuFileName(item.originalPath);
  } else {
    const sticker = items.value[index];
    if (!sticker || sticker.id !== Number(tile.dataset.stickerId)) return;
    sourceId = sticker.id;
    label = sticker.name || sticker.origFilename;
  }
  const img = tile.querySelector<HTMLImageElement>("img.mini-tile-thumb");
  const rect = tile.getBoundingClientRect();
  const pointerId = event.pointerId;
  imageCaptureElement = tile;
  imageGesture.value = {
    pointerId,
    origin,
    sourceId,
    index,
    label,
    thumbSrc: img ? img.currentSrc || img.src : "",
    press: beginMiniPress(event.clientX, event.clientY),
    grabX: event.clientX - rect.left,
    grabY: event.clientY - rect.top,
    width: rect.width,
    height: rect.height,
    target: null,
    plan: planMiniImageDrop(origin, null, {}),
  };
  window.addEventListener("pointermove", onImagePointerMove, { passive: false });
  window.addEventListener("pointerup", onImagePointerUp);
  window.addEventListener("pointercancel", onImagePointerCancel);
  window.addEventListener("blur", onImageWindowBlur);
  imagePressTimer = window.setTimeout(() => {
    imagePressTimer = undefined;
    const gesture = imageGesture.value;
    if (!gesture || gesture.pointerId !== pointerId || gesture.press.phase !== "pending") return;
    const next = reduceMiniPress(gesture.press, { type: "hold" }, MINI_PRESS_MOVE_TOLERANCE_PX);
    if (next.phase !== "dragging") return;
    gesture.press = next;
    clearHoverPreview();
    suppressAutoHide(300_000);
    const capture = imageCaptureElement;
    if (capture) {
      capture.classList.add("is-drag-source");
      try {
        capture.setPointerCapture(pointerId);
      } catch {
        // 捕获失败时 elementFromPoint 与 window 监听仍可判定目标。
      }
    }
    updateImageDropTarget(gesture, gesture.press.x, gesture.press.y);
  }, MINI_LONG_PRESS_MS);
}
function onImagePointerMove(event: PointerEvent) {
  const gesture = imageGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  if (gesture.press.phase === "pending") {
    const next = reduceMiniPress(gesture.press, { type: "move", x: event.clientX, y: event.clientY }, MINI_PRESS_MOVE_TOLERANCE_PX);
    gesture.press = next;
    if (next.phase === "cancelled") endImageGesture(false);
    return;
  }
  if (gesture.press.phase !== "dragging") return;
  event.preventDefault();
  const next = reduceMiniPress(gesture.press, { type: "move", x: event.clientX, y: event.clientY }, MINI_PRESS_MOVE_TOLERANCE_PX);
  if (next.phase !== "dragging") return;
  gesture.press = next;
  updateImageDropTarget(gesture, gesture.press.x, gesture.press.y);
}
function onImagePointerUp(event: PointerEvent) {
  const gesture = imageGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  if (gesture.press.phase === "pending") {
    // 未达到长按时长：让原生 click 照常触发单击发送，不改变焦点。
    endImageGesture(false);
    return;
  }
  if (gesture.press.phase !== "dragging") return;
  event.preventDefault();
  const commit: ImageDropCommit = { origin: gesture.origin, sourceId: gesture.sourceId, target: gesture.target, plan: gesture.plan };
  endImageGesture(true);
  if (!commit.target) return;
  if (commit.plan.action === "already") {
    showToast(commit.plan.hint, "success");
    return;
  }
  if (commit.plan.action === "forbidden" || !commit.plan.canDrop) return;
  void performImageDrop(commit);
}
function onImagePointerCancel(event: PointerEvent) {
  const gesture = imageGesture.value;
  if (!gesture || gesture.pointerId !== event.pointerId) return;
  const wasDragging = gesture.press.phase === "dragging";
  endImageGesture(wasDragging);
}
function onImageWindowBlur() {
  const gesture = imageGesture.value;
  if (!gesture) return;
  if (gesture.press.phase === "dragging") cancelImageGesture();
  else if (imageGesture.value === gesture) endImageGesture(false);
}
function onWindowClickCapture(event: MouseEvent) {
  if (!suppressImageClick && !suppressTabClick && !suppressTagClick) return;
  event.preventDefault();
  event.stopImmediatePropagation();
  if (suppressImageClick) {
    suppressImageClick = false;
    if (imageClickResetTimer !== undefined) {
      window.clearTimeout(imageClickResetTimer);
      imageClickResetTimer = undefined;
    }
  }
  if (suppressTabClick || suppressTagClick) {
    suppressTabClick = false;
    suppressTagClick = false;
    if (sortDragResetTimer !== undefined) {
      window.clearTimeout(sortDragResetTimer);
      sortDragResetTimer = undefined;
    }
  }
}
async function performImageDrop(commit: ImageDropCommit) {
  const target = commit.target;
  if (!target || target.kind === "forbidden" || target.id === null && target.kind !== "favorite") return;
  if (dropPending.value) return;
  dropPending.value = true;
  suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);
  try {
    if (commit.origin === "pool") await performPoolImageDrop(commit.sourceId, target);
    else await performLibraryImageDrop(commit.sourceId, target);
  } finally {
    dropPending.value = false;
    // 成功、重复、失效或失败都已安全收尾；给结果提示和用户回看角标留出时间，不立刻自动收窗。
    if (!disposed) suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);
  }
}
async function performLibraryImageDrop(sourceId: number, target: MiniDropTarget) {
  const current = items.value.find((item) => item.id === sourceId);
  if (!current) {
    showToast("这张表情已不在当前列表", "warning");
    return;
  }
  if (target.kind === "category" && target.id !== null) {
    const catId = target.id;
    if (current.categoryIds.includes(catId)) {
      showToast("已在「" + target.label + "」中", "success");
      return;
    }
    const previous = { categoryIds: [...current.categoryIds], categoryNames: [...current.categoryNames], categoryId: current.categoryId, categoryName: current.categoryName };
    items.value = items.value.map((item) =>
      item.id === sourceId
        ? {
            ...item,
            categoryIds: [...item.categoryIds, catId],
            categoryNames: [...item.categoryNames, target.label],
            categoryId: item.categoryId ?? catId,
            categoryName: item.categoryId === null ? target.label : item.categoryName,
          }
        : item,
    );
    try {
      const updated = await batchUpdateStickers({ ids: [sourceId], categoryIds: [catId] });
      if (disposed) return;
      if (updated <= 0) throw new Error("没有更新这张表情");
      showToast("已加入「" + target.label + "」", "success");
      void refreshCategories();
    } catch (error) {
      if (disposed) return;
      items.value = items.value.map((item) => (item.id === sourceId ? { ...item, ...previous } : item));
      showToast("加入分类失败：" + errorMessage(error), "error");
    }
    return;
  }
  if (target.kind === "favorite") {
    if (current.isFavorite) {
      showToast("已在「收藏」中", "success");
      return;
    }
    if (favoritePending.has(sourceId)) {
      showToast("正在更新这张表情的收藏，请稍候", "warning");
      return;
    }
    favoritePending.add(sourceId);
    replaceFavorite(sourceId, true);
    try {
      const updated = await updateSticker({ id: sourceId, isFavorite: true });
      if (disposed) return;
      reconcileFavorite(updated);
      showToast("已收藏", "success");
    } catch (error) {
      if (disposed) return;
      replaceFavorite(sourceId, false);
      showToast("收藏失败：" + errorMessage(error), "error");
    } finally {
      favoritePending.delete(sourceId);
    }
    return;
  }
  if (target.kind === "tag" && target.id !== null) {
    const tagId = target.id;
    if (current.tags.some((tag) => tag.id === tagId)) {
      showToast("已在「" + target.label + "」中", "success");
      return;
    }
    const previousTags = current.tags;
    const known = tags.value.find((tag) => tag.id === tagId);
    const optimisticTag: TagDto = { ...(known ?? { id: tagId, name: target.label, color: "#ff8fab", count: 0 }), count: 0 };
    items.value = items.value.map((item) => (item.id === sourceId ? { ...item, tags: [...item.tags, optimisticTag] } : item));
    try {
      const updated = await batchUpdateStickers({ ids: [sourceId], addTagIds: [tagId] });
      if (disposed) return;
      if (updated <= 0) throw new Error("没有更新这张表情");
      tags.value = tags.value.map((tag) => (tag.id === tagId ? { ...tag, count: tag.count + 1 } : tag));
      showToast("已打上「" + target.label + "」", "success");
    } catch (error) {
      if (disposed) return;
      items.value = items.value.map((item) => (item.id === sourceId ? { ...item, tags: previousTags } : item));
      showToast("添加标签失败：" + errorMessage(error), "error");
    }
  }
}
async function performPoolImageDrop(sourceId: number, target: MiniDropTarget) {
  const itemNow = poolItems.value.find((item) => item.id === sourceId);
  if (!itemNow) {
    showToast("这张缓存已不在当前列表", "warning");
    return;
  }
  if (itemNow.status === "missing") {
    showToast("这张缓存的原图已失效（可能已被 QQ 清理），无法归类", "warning");
    return;
  }
  if (poolBadgePending.has(sourceId)) {
    showToast("正在处理这张缓存，请稍候", "warning");
    return;
  }
  const snapshot = snapshotPoolBadge(itemNow);
  poolBadgePending.add(sourceId);
  try {
    if (target.kind === "category" && target.id !== null) {
      const catId = target.id;
      if (itemNow.promotedInLibrary && itemNow.promotedCategoryIds.includes(catId)) {
        showToast("已在「" + target.label + "」中", "success");
        return;
      }
      poolItems.value = applyPoolToggleLocally(poolItems.value, [sourceId], { kind: "category", categoryId: catId, lit: true });
      const result: PoolToggleResult = await togglePoolCategory([sourceId], catId, true);
      if (disposed) return;
      if (result.missing > 0) {
        poolItems.value = markPoolItemsMissing(poolItems.value, [sourceId]);
        showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
        return;
      } else if (result.failed > 0) {
        restorePoolBadgeFields(sourceId, snapshot);
        showToast("加入分类失败，请稍后重试", "error");
        return;
      } else if (result.changed === 0 && result.alreadyExisted > 0) {
        // 已收入主库且属于该分类（并发下本地角标可能滞后），按成功处理。
        poolItems.value = applyPoolToggleLocally(poolItems.value, [sourceId], { kind: "category", categoryId: catId, lit: true });
        showToast("已在「" + target.label + "」中", "success");
      } else {
        showToast("已收入主库并加入「" + target.label + "」", "success");
      }
      poolItems.value = markPoolItemsPromoted(poolItems.value, [sourceId]);
      return;
    }
    if (target.kind === "favorite") {
      if (itemNow.promotedInLibrary && itemNow.promotedIsFavorite) {
        showToast("已在「收藏」中", "success");
        return;
      }
      poolItems.value = applyPoolToggleLocally(poolItems.value, [sourceId], { kind: "favorite", lit: true });
      const result: PoolToggleResult = await togglePoolFavorite([sourceId], true);
      if (disposed) return;
      if (result.missing > 0) {
        poolItems.value = markPoolItemsMissing(poolItems.value, [sourceId]);
        showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
        return;
      } else if (result.failed > 0) {
        restorePoolBadgeFields(sourceId, snapshot);
        showToast("收藏失败，请稍后重试", "error");
        return;
      } else if (result.changed === 0 && result.alreadyExisted > 0) {
        poolItems.value = applyPoolToggleLocally(poolItems.value, [sourceId], { kind: "favorite", lit: true });
        showToast("已在「收藏」中", "success");
      } else {
        showToast("已收入主库并收藏", "success");
      }
      poolItems.value = markPoolItemsPromoted(poolItems.value, [sourceId]);
      return;
    }
    if (target.kind === "tag" && target.id !== null) {
      const tagId = target.id;
      const result = await tagPoolItem(sourceId, tagId);
      if (disposed) return;
      if (result.missing > 0) {
        poolItems.value = markPoolItemsMissing(poolItems.value, [sourceId]);
        showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
      } else if (result.failed > 0) {
        restorePoolBadgeFields(sourceId, snapshot);
        showToast("添加标签失败，请稍后重试", "error");
      } else {
        const alreadyTagged = result.alreadyTagged > 0 || (result.changed === 0 && result.promoted === 0);
        // 成功后只原地更新池卡片的状态/标签角标：保留当前页、选中项和卡片位置，不 reload、不跳页。
        poolItems.value = poolItems.value.map((item) =>
          item.id === sourceId
            ? {
                ...item,
                promotedStickerId: result.stickerId ?? item.promotedStickerId,
                promotedInLibrary: true,
                status: item.status === "missing" ? item.status : "promoted",
              }
            : item,
        );
        if (!alreadyTagged) {
          const color = tags.value.find((tag) => tag.id === tagId)?.color || "#ff8fab";
          const applied = poolAppliedTags.value[sourceId] ?? [];
          if (!applied.some((tag) => tag.id === tagId)) {
            poolAppliedTags.value = { ...poolAppliedTags.value, [sourceId]: [...applied, { id: tagId, name: target.label, color }] };
          }
          tags.value = tags.value.map((tag) => (tag.id === tagId ? { ...tag, count: tag.count + 1 } : tag));
          showToast("已收入主库并打上「" + target.label + "」", "success");
        } else {
          showToast("已在「" + target.label + "」中", "success");
        }
      }
    }
  } catch (error) {
    if (disposed) return;
    if (isPoolSourceMissingError(error)) {
      poolItems.value = markPoolItemsMissing(poolItems.value, [sourceId]);
      showToast("这张缓存的原图已失效（可能已被 QQ 清理），未收入主库", "warning");
    } else {
      restorePoolBadgeFields(sourceId, snapshot);
      showToast((target.kind === "tag" ? "添加标签失败：" : target.kind === "favorite" ? "收藏失败：" : "加入分类失败：") + errorMessage(error), "error");
    }
  } finally {
    poolBadgePending.delete(sourceId);
  }
}

// ---------- 轻量弹层：分类面板 / 设置 ----------
function toggleCategoryMenu() {
  if (sending.value) return;
  clearHoverPreview();
  settingsOpen.value = false;
  categoryMenuOpen.value = !categoryMenuOpen.value;
  if (categoryMenuOpen.value) void nextTick(updateTabsOverflow);
}
function closeCategoryMenu() {
  categoryMenuOpen.value = false;
}
async function toggleSettings() {
  if (sending.value) return;
  clearHoverPreview();
  categoryMenuOpen.value = false;
  settingsOpen.value = !settingsOpen.value;
  if (settingsOpen.value) {
    await nextTick();
    settingsPanel.value?.focus({ preventScroll: true });
  } else {
    void focusSearch(false);
  }
}
function closeSettings() {
  settingsOpen.value = false;
  void focusSearch(false);
}
function dismissPopoverFromBackdrop() {
  if (settingsOpen.value) {
    closeSettings();
    return;
  }
  if (categoryMenuOpen.value) {
    closeCategoryMenu();
    void focusSearch(false);
  }
}

// ---------- 设置持久化 ----------
function applyBootstrap(boot: MiniBootstrap, refreshList = true) {
  hotkey.value = boot.hotkey.trim() || "Alt+E";
  hotkeyRegistered.value = boot.hotkeyRegistered;
  const conflict = boot.hotkeyConflict?.trim();
  if (conflict) {
    hotkeyConflict.value = boot.hotkeyConflict;
  } else if (!boot.hotkeyRegistered) {
    hotkeyConflict.value = `全局快捷键 ${hotkey.value} 注册失败，可能已被其他程序占用。`;
  } else {
    hotkeyConflict.value = null;
  }
  autoSyncOnStartup.value = boot.autoSyncOnStartup !== false;
  autoWatchSync.value = boot.autoWatchSync !== false;
  pinned.value = boot.pinned;
  hoverDelayMs.value = boot.hoverPlayDelayMs;
  visibilityMode.value = normalizeVisibilityMode(boot.miniVisibilityMode);
  hoverPreviewEnabled.value = boot.miniHoverPreviewEnabled !== false;
  hoverPreviewDelayMs.value = clampInteger(boot.miniHoverPreviewDelayMs, 100, 1500);
  if (!hoverPreviewEnabled.value) clearHoverPreview();
  autoPaste.value = boot.autoPaste;
  layoutMode.value = normalizeLayoutMode(boot.miniLayoutMode);
  tileDensity.value = normalizeDensity(boot.miniTileDensity);
  fixedCols.value = clampInteger(boot.miniFixedCols, MINI_FIXED_COLS_MIN, MINI_FIXED_COLS_MAX);
  pageMode.value = normalizePageMode(boot.miniPageMode);
  pageSize.value = MINI_PAGE_SIZES.includes(boot.miniPageSize) ? boot.miniPageSize : 48;
  visibleSmartViews.value = normalizeVisibleSmartViews(boot.miniVisibleSmartViews);
  hiddenCategoryIds.value = normalizeHiddenCategoryIds(boot.miniHiddenCategoryIds);
  showTagsBar.value = boot.miniShowTagsBar !== false;
  windowWidth.value = boot.miniWindowWidth;
  windowHeight.value = boot.miniWindowHeight;
  if (document.activeElement?.id !== "mini-window-width") windowWidthDraft.value = String(boot.miniWindowWidth);
  if (document.activeElement?.id !== "mini-window-height") windowHeightDraft.value = String(boot.miniWindowHeight);
  if (refreshList) {
    void refreshCategories();
    void refreshTags();
  }
}
async function saveMiniSettings(patch: MiniSettingsPatch): Promise<boolean> {
  const revision = ++settingsRevision;
  try {
    const boot = await updateMiniSettings(patch);
    if (disposed || revision !== settingsRevision) return false;
    applyBootstrap(boot, false);
    return true;
  } catch (error) {
    if (disposed || revision !== settingsRevision) return false;
    showToast(`保存设置失败：${errorMessage(error)}`, "error");
    try {
      const boot = await getMiniBootstrap();
      if (!disposed && revision === settingsRevision) applyBootstrap(boot, false);
    } catch {
      // 回读失败时保留当前界面值，下一次成功保存会再次同步。
    }
    return false;
  }
}
/** 迷你窗显示项变更后立即重新校验当前位置：隐藏当前视图/分类会安全回退到首个可见标签。 */
async function saveMiniVisibility(patch: MiniSettingsPatch) {
  if (await saveMiniSettings(patch)) await refreshCategories();
}
function toggleSmartViewVisible(value: MiniSmartView) {
  const next = visibleSmartViews.value.includes(value)
    ? visibleSmartViews.value.filter((item) => item !== value)
    : [...visibleSmartViews.value, value];
  void saveMiniVisibility({ miniVisibleSmartViews: normalizeVisibleSmartViews(next) });
}
function toggleCategoryHiddenInMini(id: number) {
  if (!Number.isSafeInteger(id) || id <= 0) return;
  const next = hiddenCategoryIds.value.includes(id)
    ? hiddenCategoryIds.value.filter((item) => item !== id)
    : [...hiddenCategoryIds.value, id];
  void saveMiniVisibility({ miniHiddenCategoryIds: normalizeHiddenCategoryIds(next) });
}
function setShowTagsBar(value: boolean) {
  if (showTagsBar.value === value) return;
  void saveMiniSettings({ miniShowTagsBar: value });
}
async function applyWindowSizeFromInputs(widthInput: unknown = windowWidthDraft.value, heightInput: unknown = windowHeightDraft.value) {
  if (windowSizeBusy.value || disposed) return;
  const desired = clampMiniWindowSize(widthInput, heightInput);
  windowSizeBusy.value = true;
  windowSizeError.value = "";
  const trace = traceStart("apply-window-size");
  try {
    const boot = await applyMiniWindowSize(desired.width, desired.height);
    if (disposed) return;
    applyBootstrap(boot, false);
    windowWidthDraft.value = String(boot.miniWindowWidth);
    windowHeightDraft.value = String(boot.miniWindowHeight);
    trace.mark("size-applied", { requested: desired, actual: { width: boot.miniWindowWidth, height: boot.miniWindowHeight } });
    await nextTick();
    requestAnimationFrame(() => {
      if (disposed) return;
      if (mainRef.value) mainWidth.value = mainRef.value.clientWidth;
      updateTabsOverflow();
      trace.mark("columns-recomputed", { columns: columns.value });
    });
  } catch (error) {
    if (disposed) return;
    windowSizeError.value = "应用失败：" + errorMessage(error);
  } finally {
    windowSizeBusy.value = false;
  }
}
async function useCurrentWindowSize() {
  if (windowSizeBusy.value || disposed) return;
  try {
    const [scale, size] = await Promise.all([win.scaleFactor(), win.innerSize()]);
    if (disposed || !(scale > 0)) return;
    windowWidthDraft.value = String(Math.round(size.width / scale));
    windowHeightDraft.value = String(Math.round(size.height / scale));
  } catch {
    windowWidthDraft.value = String(windowWidth.value);
    windowHeightDraft.value = String(windowHeight.value);
  }
  await applyWindowSizeFromInputs(windowWidthDraft.value, windowHeightDraft.value);
}
function resetWindowSize() {
  windowWidthDraft.value = String(MINI_WINDOW_DEFAULT_WIDTH);
  windowHeightDraft.value = String(MINI_WINDOW_DEFAULT_HEIGHT);
  void applyWindowSizeFromInputs(MINI_WINDOW_DEFAULT_WIDTH, MINI_WINDOW_DEFAULT_HEIGHT);
}
function setVisibilityMode(next: MiniVisibilityMode) {
  if (visibilityMode.value === next) return;
  clearHoverPreview();
  visibilityMode.value = next;
  void saveMiniSettings({ miniVisibilityMode: next });
}
function setHoverPreviewEnabled(next: boolean) {
  if (hoverPreviewEnabled.value === next) return;
  clearHoverPreview();
  hoverPreviewEnabled.value = next;
  void saveMiniSettings({ miniHoverPreviewEnabled: next });
}
function onHoverDelayChange(event: Event) {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) return;
  const parsed = Number(target.value);
  const normalized = clampInteger(Number.isFinite(parsed) ? parsed : 350, 100, 1500);
  target.value = String(normalized);
  if (hoverPreviewDelayMs.value === normalized) return;
  clearHoverPreview();
  hoverPreviewDelayMs.value = normalized;
  void saveMiniSettings({ miniHoverPreviewDelayMs: normalized });
}
function setAutoPaste(next: boolean) {
  if (autoPaste.value === next) return;
  autoPaste.value = next;
  void saveMiniSettings({ autoPaste: next });
}
function setAutoSyncOnStartup(next: boolean) {
  if (autoSyncOnStartup.value === next) return;
  autoSyncOnStartup.value = next;
  void saveMiniSettings({ autoSyncOnStartup: next });
}
function setAutoWatchSync(next: boolean) {
  if (autoWatchSync.value === next) return;
  autoWatchSync.value = next;
  void saveMiniSettings({ autoWatchSync: next });
}
function setLayoutMode(next: MiniLayoutMode) {
  if (layoutMode.value === next) return;
  layoutMode.value = next;
  void saveMiniSettings({ miniLayoutMode: next });
}
function setTileDensity(next: MiniTileDensity) {
  if (tileDensity.value === next) return;
  tileDensity.value = next;
  void saveMiniSettings({ miniTileDensity: next });
}
function setFixedCols(next: number) {
  const cols = clampInteger(next, MINI_FIXED_COLS_MIN, MINI_FIXED_COLS_MAX);
  if (fixedCols.value === cols) return;
  fixedCols.value = cols;
  void saveMiniSettings({ miniFixedCols: cols });
}
function resetPagingStateForModeChange() {
  keyboardNavigated.value = false;
  currentPage.value = 1;
  pageCount.value = 1;
  total.value = 0;
  pageInput.value = "1";
}
function setPageMode(next: MiniPageMode) {
  if (pageMode.value === next) return;
  clearHoverPreview();
  pageMode.value = next;
  resetPagingStateForModeChange();
  if (next === "pagination") preparePageForLocation();
  scheduleReload(0);
  void saveMiniSettings({ miniPageMode: next });
}
function onPageSizeChange(event: Event) {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) return;
  const next = Number(target.value);
  const normalized = MINI_PAGE_SIZES.includes(next) ? next : 48;
  if (pageSize.value === normalized) return;
  clearHoverPreview();
  pageSize.value = normalized;
  resetPagingStateForModeChange();
  if (pageMode.value === "pagination") {
    markBrowseLocation(1);
    scheduleReload(0);
  }
  void saveMiniSettings({ miniPageSize: normalized });
}

// ---------- 粘贴 / 拖放导入 ----------
function reportSummary(report: ImportReport) {
  return `新入库 ${report.imported.length} · 重复跳过 ${report.duplicates.length} · 过滤噪声 ${report.filtered.length} · 失败 ${report.errors.length}`;
}
function stopDropKeepAlive() {
  if (dropKeepAlive !== undefined) {
    window.clearInterval(dropKeepAlive);
    dropKeepAlive = undefined;
  }
}
function startDropKeepAlive() {
  stopDropKeepAlive();
  // 导入耗时可能超过一次拖放抑制窗口：导入期间持续续期，避免窗口在用户不知情时收起。
  dropKeepAlive = window.setInterval(() => {
    suppressAutoHide(3000);
  }, 1500);
}
async function importDroppedPaths(paths: string[]) {
  if (disposed) return;
  const cleanPaths = Array.from(new Set(paths.map((path) => path.trim()).filter(Boolean)));
  if (cleanPaths.length === 0) {
    showToast(DROP_GUIDANCE, "warning");
    return;
  }
  if (dragImporting.value) return;
  dragImporting.value = true;
  startDropKeepAlive();
  try {
    // 拖入导入不指定分类：直接进入「无分类」，仍可在全部/最近/常用/收藏正常浏览与使用。
    const report = await importFiles(cleanPaths, null, "drag");
    if (disposed) return;
    const summary = reportSummary(report);
    if (report.imported.length > 0) {
      showToast(`拖入导入完成：${summary}`, report.errors.length > 0 ? "warning" : "success");
    } else if (report.errors.length > 0) {
      showToast(`拖入导入失败：${report.errors[0]?.message ?? "未知错误"}（${summary}）`, "error");
    } else if (report.scanned === 0) {
      showToast("没有从拖入的内容里找到可导入的图片文件", "warning");
    } else {
      showToast(`没有新图片入库：${summary}`, "warning");
    }
    if (report.scanned > 0) scheduleLibraryRefresh();
  } catch (error) {
    if (!disposed) showToast(`拖入导入失败：${errorMessage(error)}`, "error");
  } finally {
    dragImporting.value = false;
    stopDropKeepAlive();
    if (!disposed) suppressAutoHide(2500);
  }
}
function handleDragDropEvent(payload: DragDropEvent) {
  if (disposed) return;
  if (payload.type === "enter" || payload.type === "over") {
    dragging.value = true;
    suppressAutoHide(600);
    return;
  }
  if (payload.type === "leave") {
    dragging.value = false;
    return;
  }
  dragging.value = false;
  suppressAutoHide(2500);
  void importDroppedPaths(payload.paths);
}

// ---------- 焦点 / 呼出 / 收起 ----------
async function focusSearch(selectAll = false) {
  await nextTick();
  const el = searchInput.value;
  if (!el) return;
  el.focus({ preventScroll: true });
  if (selectAll) el.select();
}
async function handleOpened() {
  const epoch = ++openRestoreEpoch;
  const wantPool = poolLastMode.value === "pool" && poolVisible.value;
  const trace = traceStart("open");
  openedOnce.value = true;
  miniIsOpen = true;
  clearAutoHideSuppression();
  dismissToast();
  clearHoverPreview();
  keyboardNavigated.value = false;
  dragging.value = false;
  settingsOpen.value = false;
  categoryMenuOpen.value = false;
  trace.mark("opened", { reusable: Boolean(renderedSnapshot), dirty: renderedDirty, page: currentPage.value, smartView: smartView.value, categoryId: categoryId.value });
  // 隐藏期间库未变、位置/筛选/模式/页码/条数未变：只轻校验单调库版本，直接复用已渲染 DOM 与缩略图。
  if (!wantPool && query.value === "" && !pendingSearch && !loading.value && !restoringBrowse && renderedSnapshot && !renderedDirty) {
    try {
      const revision = await getLibraryRevision();
      if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
      const reusable = canReuseRenderedPage(renderedSnapshot, renderedDirty, revision, {
        smartView: smartView.value, categoryId: categoryId.value, tagId: selectedTagId.value, query: "", page: currentPage.value,
        pageSize: pageSize.value, pageMode: pageMode.value,
      }, items.value.length, total.value);
      if (reusable) {
        renderedSnapshot = { ...renderedSnapshot, libraryRevision: revision };
        trace.mark("reuse-rendered", { revision, items: items.value.length, page: currentPage.value });
        void focusSearch(false);
        updateTabsOverflow();
        void scrollActiveTabIntoView();
        void refreshTags();
        return;
      }
    } catch (error) {
      console.error("[mini] 校验库版本失败，回退到完整恢复", error);
    }
    if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
    invalidateRenderedPage();
  }
  if (wantPool) {
    restoringPool = true;
    if (query.value !== "") query.value = "";
    poolMode.value = "pool";
    poolLastMode.value = "pool";
    keyboardNavigated.value = false;
    poolSelectedIndex.value = -1;
    poolPage.value = resolveMiniPoolInitialPage(poolLastSearchRestorePage, false);
    poolPageInput.value = String(poolPage.value);
    try {
      trace.mark("categories-request");
      const list = await fetchCategories(() => epoch === openRestoreEpoch);
      if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
      trace.mark("categories-loaded", { count: list?.length ?? 0 });
      const normalizedTarget = normalizePoolTargetCategory(poolTargetCategoryId.value, (list ?? []).filter((category) => !category.isHidden));
      if (normalizedTarget !== poolTargetCategoryId.value) {
        poolTargetCategoryId.value = normalizedTarget;
        savePoolPrefs();
      }
      await nextTick();
      if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
    } finally {
      if (epoch === openRestoreEpoch) restoringPool = false;
    }
    if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
    void refreshTags();
    schedulePoolReload(0, true);
    void focusSearch(false);
    updateTabsOverflow();
    void scrollActiveTabIntoView();
    return;
  }
  // 恢复本窗口上次的视图/分类/页码；搜索永远不跨呼出保留。恢复期间 watcher 不发重复请求。
  restoringBrowse = true;
  if (poolMode.value === "pool") {
    poolMode.value = "library";
    poolLastMode.value = "library";
    keyboardNavigated.value = false;
    poolSelectedIndex.value = -1;
    savePoolPrefs();
  }
  let restored: MiniBrowseRestore | null = null;
  try {
    if (query.value !== "") query.value = "";
    trace.mark("categories-request");
    const list = await fetchCategories(() => epoch === openRestoreEpoch);
    if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
    trace.mark("categories-loaded", { count: list?.length ?? 0 });
    restored = resolveMiniBrowseRestore(browsePersistence.state, list, {
      visibleSmartViews: visibleSmartViews.value,
      hiddenCategoryIds: hiddenCategoryIds.value,
    });
    if (restored.fallback) {
      // 旧的 inbox/隐藏分类/已删除分类的默认记忆：不报错，安全回退到首个可见标签并修正记忆（保留 pagesByView）。
      browsePersistence.replace(withBrowseLocation(browsePersistence.state, restored.smartView, restored.categoryId, restored.tagId ?? null), true);
    }
    smartView.value = restored.smartView;
    categoryId.value = restored.categoryId;
    selectedTagId.value = restored.tagId ?? null;
    if (pageMode.value === "pagination") {
      const target = savedBrowsePage(browsePersistence.state, activeBrowseKey());
      applyBrowsePage(target);
    } else {
      resetPagingStateForModeChange();
    }
    // 让本次 refs 变更的 pre watcher 在 restoringBrowse 仍为 true 时执行完，再开放普通 watch。
    await nextTick();
    if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
  } finally {
    // 仅为最新一次恢复解除栅栏；被取代的旧呼出不能提前放行新恢复的 watcher。
    if (epoch === openRestoreEpoch && miniIsOpen) restoringBrowse = false;
  }
  if (disposed || epoch !== openRestoreEpoch || !miniIsOpen) return;
  trace.mark("browse-restored", { smartView: smartView.value, categoryId: categoryId.value, page: currentPage.value });
  if (restored?.allHidden) {
    showToast("迷你窗的智能视图和分类已全部隐藏，已临时显示「收藏」；请点击齿轮设置重新开启至少一个显示项。", "warning");
  }
  void refreshTags();
  scheduleReload(0);
  void focusSearch();
  updateTabsOverflow();
  void scrollActiveTabIntoView();
}

async function hidePopup() {
  clearHoverPreview();
  suppressAutoHide(350);
  dismissToast();
  settingsOpen.value = false;
  categoryMenuOpen.value = false;
  try {
    await flushBrowseState();
    await hideMiniWindow();
  } catch (error) {
    clearAutoHideSuppression();
    miniIsOpen = true;
    showToast(errorMessage(error), "error");
  }
}

// ---------- 图钉 / 管理窗口 ----------
async function togglePin() {
  if (pinPending.value) return;
  pinPending.value = true;
  const next = !pinned.value;
  try {
    await toggleMiniPin(next);
    pinned.value = next;
  } catch (error) {
    showToast(errorMessage(error), "error");
  } finally {
    pinPending.value = false;
    void focusSearch(false);
  }
}
async function openManager() {
  if (sending.value) return;
  clearHoverPreview();
  suppressAutoHide(1500);
  dismissToast();
  settingsOpen.value = false;
  categoryMenuOpen.value = false;
  try {
    await flushBrowseState();
    await showMainWindow();
    await hideMiniWindow();
  } catch (error) {
    clearAutoHideSuppression();
    miniIsOpen = true;
    try {
      if (!(await win.isVisible())) await win.show();
    } catch {
      // 展示错误提示是尽力而为，失败也不能让 Promise 未处理。
    }
    showToast(errorMessage(error), "error");
    void focusSearch(false);
  }
}

function selectSmart(value: MiniSmartView) {
  if (sending.value) return;
  const leavingPool = poolMode.value === "pool";
  leavePoolForLibrary();
  categoryMenuOpen.value = false;
  clearHoverPreview();
  const changed = categoryId.value !== null || smartView.value !== value;
  categoryId.value = null;
  smartView.value = value;
  if (changed) {
    keyboardNavigated.value = false;
    // refs 的 watch 统一计算目标页、立即 flush 新位置并只调度一次 reload。
  } else if (pageMode.value === "pagination") {
    // 点击当前已选中的同一标签：快捷回到该视图第 1 页（搜索态只回搜索结果第 1 页）。
    keyboardNavigated.value = false;
    applyBrowsePage(1);
    if (!isSearching()) markBrowseLocation(1, true);
    if (pendingSearch) flushPendingReload();
    else scheduleReload(0);
  } else if (leavingPool) {
    // 从淘金池回到同一个智能视图：位置没变不会触发 watch，这里主动刷新被暂缓的库列表。
    keyboardNavigated.value = false;
    scheduleReload(0);
  }
  void focusSearch(false);
  void scrollActiveTabIntoView();
}

function selectCategory(id: number) {
  if (sending.value) return;
  const leavingPool = poolMode.value === "pool";
  leavePoolForLibrary();
  categoryMenuOpen.value = false;
  clearHoverPreview();
  const changed = smartView.value !== "all" || categoryId.value !== id;
  smartView.value = "all";
  categoryId.value = id;
  if (changed) {
    keyboardNavigated.value = false;
    // 与智能标签相同：交给互斥位置 watch 恢复该分类自己的页码并立即持久化。
  } else if (pageMode.value === "pagination") {
    keyboardNavigated.value = false;
    applyBrowsePage(1);
    if (!isSearching()) markBrowseLocation(1, true);
    if (pendingSearch) flushPendingReload();
    else scheduleReload(0);
  } else if (leavingPool) {
    keyboardNavigated.value = false;
    scheduleReload(0);
  }
  void focusSearch(false);
  void scrollActiveTabIntoView();
}
/** 标签胶囊：单选，再点同一个取消；与当前智能视图/分类叠加筛选，页码记在独立 tag:<id> 键。 */
function selectTag(id: number) {
  if (sending.value) return;
  leavePoolForLibrary();
  clearHoverPreview();
  const next = selectedTagId.value === id ? null : id;
  if (next === selectedTagId.value) return;
  keyboardNavigated.value = false;
  selectedTagId.value = next;
  void focusSearch(false);
}

// ---------- 悬停对角预览：只在停留满延迟后挂载原图节点，任何离场/操作立即释放 ----------
interface GridHoverPayload {
  index: number;
  cardCenterX: number;
  cardCenterY: number;
  viewportWidth: number;
  viewportHeight: number;
}
function clearHoverPreview() {
  if (hoverTimer !== undefined) {
    window.clearTimeout(hoverTimer);
    hoverTimer = undefined;
  }
  hoverPreviewIndex.value = null;
  hoverPreview.value = null;
}
function onGridHover(payload: GridHoverPayload | null) {
  clearHoverPreview();
  if (!payload || disposed || !hoverPreviewEnabled.value || loading.value || sending.value || imageGesture.value) return;
  if (settingsOpen.value || categoryMenuOpen.value || dragging.value || imageGesture.value) return;
  const index = payload.index;
  hoverPreviewIndex.value = index;
  hoverTimer = window.setTimeout(() => {
    hoverTimer = undefined;
    if (disposed || !hoverPreviewEnabled.value || hoverPreviewIndex.value !== index) return;
    if (loading.value || sending.value || settingsOpen.value || categoryMenuOpen.value || dragging.value || imageGesture.value) return;
    const item = items.value[index];
    if (!item) return;
    const placement = computeHoverPreviewPlacement(payload.viewportWidth, payload.viewportHeight, payload.cardCenterX, payload.cardCenterY, 8);
    if (placement.width <= 0 || placement.height <= 0) return;
    hoverPreview.value = { sticker: item, placement };
  }, hoverPreviewDelayMs.value);
}

// ---------- 爱心收藏：乐观更新原地替换条目；回滚只影响目标卡片，绝不重载整页 ----------
function replaceFavorite(id: number, isFavorite: boolean) {
  if (!items.value.some((item) => item.id === id && item.isFavorite !== isFavorite)) return;
  items.value = items.value.map((item) => (item.id === id ? { ...item, isFavorite } : item));
}
function reconcileFavorite(dto: StickerDto) {
  if (!dto || typeof dto.id !== "number") return;
  favoriteSyncHoldUntil = Date.now() + 180;
  replaceFavorite(dto.id, dto.isFavorite === true);
  if (categoryId.value !== null || smartView.value !== "favorite" || dto.isFavorite) return;
  const removedAt = items.value.findIndex((item) => item.id === dto.id);
  if (removedAt < 0) return;
  items.value = items.value.filter((item) => item.id !== dto.id);
  total.value = Math.max(0, total.value - 1);
  if (removedAt < selectedIndex.value) selectedIndex.value -= 1;
  else if (removedAt === selectedIndex.value) selectedIndex.value = Math.min(removedAt, items.value.length - 1);
  if (items.value.length === 0) selectedIndex.value = -1;
  if (pageMode.value === "pagination") {
    pageCount.value = totalPageCount(total.value, pageSize.value);
    if (currentPage.value > pageCount.value) {
      applyBrowsePage(pageCount.value);
      if (!isSearching()) markBrowseLocation(pageCount.value);
      scheduleReload(0);
    }
  }
  if (renderedSnapshot && !renderedDirty && !pendingSearch) {
    renderedSnapshot = { ...renderedSnapshot, itemCount: items.value.length, total: total.value };
  }
}
/** 收藏更新会推进库版本；持锁期间忽略的 library://changed 不会导致缓存误判为干净。 */
async function refreshRenderedRevision(clearDirty: boolean) {
  if (disposed || !renderedSnapshot) return;
  try {
    const revision = await getLibraryRevision();
    if (disposed || !renderedSnapshot || pendingSearch || loading.value) return;
    renderedSnapshot = { ...renderedSnapshot, libraryRevision: revision, itemCount: items.value.length, total: total.value };
    if (clearDirty) renderedDirty = false;
  } catch {
    renderedDirty = true;
  }
}
async function handleFavoriteToggle(index: number) {
  const item = items.value[index];
  if (!item || favoritePending.has(item.id) || disposed || imageGesture.value || dropPending.value) return;
  clearHoverPreview();
  const id = item.id;
  const previous = item.isFavorite;
  const next = !previous;
  favoritePending.add(id);
  replaceFavorite(id, next);
  try {
    const updated = await updateSticker({ id, isFavorite: next });
    if (disposed) return;
    reconcileFavorite(updated);
    await refreshRenderedRevision(true);
  } catch (error) {
    if (disposed) return;
    replaceFavorite(id, previous);
    showToast("更新收藏失败：" + errorMessage(error), "error");
  } finally {
    favoritePending.delete(id);
  }
}

// ---------- 发送流程 ----------
function onGridSelect(index: number) {
  if (index < 0 || index >= items.value.length) return;
  if (selectedIndex.value !== index) {
    selectedIndex.value = index;
    keyboardNavigated.value = false;
  }
}
function onGridActivate(index: number) {
  if (settingsOpen.value || categoryMenuOpen.value || imageGesture.value || dropPending.value || suppressImageClick) return;
  void activate(index);
}

/** 仅在窗口确实被隐藏时才恢复显示并聚焦；keep-open 的非激活提示绝不抢走聊天窗口焦点。 */
async function revealForToast() {
  try {
    if (await win.isVisible()) return;
    await win.show();
    miniIsOpen = true;
    await win.setAlwaysOnTop(true);
    await win.setFocus();
  } catch (error) {
    console.error("[mini] 显示降级提示窗口失败", error);
  }
}

async function activate(index: number) {
  if (sending.value || imageGesture.value || dropPending.value || suppressImageClick) return;
  clearHoverPreview();
  if (pendingSearch) {
    flushPendingReload();
    return;
  }
  const item = items.value[index];
  if (!item || index < 0) return;
  sending.value = true;
  suppressAutoHide(10_000);
  // 始终展开/连发：后端保持真实可见，直接向 prev_hwnd 校验并投递 Ctrl+V，不再隐藏整窗。
  const staysVisibleOnSend = pinned.value || visibilityMode.value !== "click_hide";
  let trailingSuppressMs = 300;
  try {
    const result = await useSticker(item.id);
    if (result.warning) {
      trailingSuppressMs = 0;
      // 仅在窗口被收起时重新显示并聚焦；可见的非激活迷你窗保持避让，让用户可直接继续手动 Ctrl+V。
      await revealForToast();
      clearAutoHideSuppression();
      showToast(result.warning, "warning");
    } else if (!staysVisibleOnSend) {
      // 点击隐藏已由后端真实收起；不触发 library 刷新，保留已渲染页等待下次直接复用。
      miniIsOpen = false;
      clearHoverPreview();
    }
  } catch (error) {
    trailingSuppressMs = 0;
    clearAutoHideSuppression();
    try {
      if (!(await win.isVisible())) {
        await win.show();
        miniIsOpen = true;
        await win.setFocus();
      }
    } catch {
      // 如果窗口已不可用，至少把错误状态留给下次可见时展示。
    }
    showToast(errorMessage(error), "error");
  } finally {
    sending.value = false;
    if (trailingSuppressMs > 0) suppressAutoHide(trailingSuppressMs);
    else clearAutoHideSuppression();
    void focusSearch(false);
  }
}

// ---------- 键盘流（window 捕获阶段：搜索框、页码框、卡片、按钮焦点下都生效） ----------
/** 只有真正可编辑文本的目标才交还原生粘贴（搜索框里 Ctrl+V 仍然是粘贴文字）。 */
function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return true;
  if (target.isContentEditable) return true;
  const editable = target.closest("[contenteditable]");
  return editable !== null && editable.getAttribute("contenteditable")?.toLowerCase() !== "false";
}
function isPageInputTarget(target: EventTarget | null): boolean {
  return target instanceof HTMLInputElement && target.dataset.pageInput === "true";
}
/** 仅搜索框或虚拟网格（含其中的卡片）聚焦时响应 PageUp/PageDown，设置控件与页码输入框不响应。 */
function isPageTurnTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target === searchInput.value) return true;
  return target.closest(".mini-grid-viewport") !== null;
}

function onWindowKeydown(event: KeyboardEvent) {
  const target = event.target instanceof HTMLElement ? event.target : null;
  const key = event.key;

  // 长按手势进行中：吞掉键盘/鼠标快捷键，Esc 只取消当前手势，绝不触发送图、翻页或收窗。
  if (imageGesture.value) {
    event.preventDefault();
    event.stopPropagation();
    if (key === "Escape" && !event.repeat) cancelImageGesture();
    return;
  }
  if (sortGesture.value) {
    event.preventDefault();
    event.stopPropagation();
    if (key === "Escape" && !event.repeat) cancelSortGesture();
    return;
  }

  // 淘金池右键菜单：Esc 只关菜单并把焦点还回搜索框，其余按键不穿透到卡片网格。
  if (poolMenu.value) {
    if (key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closePoolMenu();
      void focusSearch(false);
    }
    return;
  }

  // Alt+←/→：仅在迷你窗内翻页，始终优先于搜索框、页码框与弹层；连按保焦点且不触系统提示音。
  if (event.isComposing || event.keyCode === 229) return;
  const altDelta = resolveMiniAltPageIntent({
    altKey: event.altKey,
    ctrlKey: event.ctrlKey,
    metaKey: event.metaKey,
    shiftKey: event.shiftKey,
    key,
    composing: event.isComposing,
    keyCode: event.keyCode,
  });
  if (altDelta !== 0) {
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat && !sending.value) {
      if (poolMode.value === "pool") turnPoolPage(altDelta);
      else if (pageMode.value === "pagination") turnPage(altDelta);
    }
    return;
  }
  if (sending.value) return;

  // 页码输入框：Enter 只跳页、Esc 取消草稿。输入法组词中的 Enter 不拦截，交给 IME 上屏。
  if (isPageInputTarget(event.target)) {
    if (key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) {
        if (poolMode.value === "pool") commitPoolPageInput();
        else commitPageInput();
      }
      return;
    }
    if (key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (poolMode.value === "pool") {
        poolPageInput.value = String(poolPage.value);
        poolPageInputEl.value?.blur();
      } else {
        pageInput.value = String(currentPage.value);
        pageInputEl.value?.blur();
      }
      void focusSearch(false);
      return;
    }
    return;
  }

  // 弹层打开时保留原生控件键盘语义；只处理 Esc 关闭弹层。
  if (settingsOpen.value || categoryMenuOpen.value) {
    if (key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (settingsOpen.value) closeSettings();
      else {
        closeCategoryMenu();
        void focusSearch(false);
      }
    }
    return;
  }

  if (key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    void hidePopup();
    return;
  }
  if (event.ctrlKey || event.metaKey || event.altKey) return;

  if (poolMode.value === "pool") {
    if (key === "Home" && !isEditableTarget(event.target)) {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) goToPoolPage(1);
      return;
    }
    if ((key === "PageUp" || key === "PageDown") && isPageTurnTarget(event.target)) {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) turnPoolPage(key === "PageDown" ? 1 : -1);
      return;
    }
  } else {
    if (key === "Home" && pageMode.value === "pagination" && !isEditableTarget(event.target)) {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) goToPage(1);
      return;
    }
    if ((key === "PageUp" || key === "PageDown") && pageMode.value === "pagination" && isPageTurnTarget(event.target)) {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) turnPage(key === "PageDown" ? 1 : -1);
      return;
    }
  }

  const inPool = poolMode.value === "pool";
  const arrowIntent = resolveMiniArrowIntent({
    pageMode: pageMode.value,
    key,
    composing: event.isComposing,
    keyCode: event.keyCode,
    popupOpen: settingsOpen.value || categoryMenuOpen.value,
    pageInputFocused: isPageInputTarget(event.target),
    editableTarget: isEditableTarget(event.target),
    searchInputFocused: target === searchInput.value,
    searchQuery: query.value,
    selectionBlocked: Boolean(target && target !== searchInput.value && target.closest("button, a, select, input") !== null),
    itemCount: inPool ? poolItems.value.length : items.value.length,
  });
  if (arrowIntent === "move-selection") {
    event.preventDefault();
    event.stopPropagation();
    const next = moveGridSelection(
      inPool ? poolSelectedIndex.value : selectedIndex.value,
      key as GridArrowKey,
      inPool ? poolItems.value.length : items.value.length,
      columns.value,
    );
    if (inPool) poolSelectedIndex.value = next;
    else selectedIndex.value = next;
    keyboardNavigated.value = true;
    // ↑/↓ 或无限滚动选图时把 DOM 焦点留在搜索框：可以继续输入，Enter 也不会误触发旧的按钮焦点。
    if (document.activeElement !== searchInput.value) void focusSearch(false);
    return;
  }

  if (key === "Enter") {
    if (event.shiftKey) return;
    // 网格卡片自身的 keydown 已负责 Enter（含发送守卫）；窗口捕获阶段不得重复触发。
    if (target?.closest(".mini-tile")) return;
    if (target?.closest("button, select, a, textarea")) return;
    if (inPool) {
      // 搜索防抖尚未加载新结果：Enter 只立即刷新筛选，绝不发送旧列表里的表情。
      if (poolSearchTimer !== undefined) {
        event.preventDefault();
        event.stopPropagation();
        flushPoolReloadNow();
        return;
      }
      if (poolSelectedIndex.value < 0 || !poolItems.value[poolSelectedIndex.value]) return;
      event.preventDefault();
      event.stopPropagation();
      void activatePool(poolSelectedIndex.value);
      return;
    }
    const button = target?.closest<HTMLElement>("button") ?? null;
    if (button) {
      // 图钉 / 管理 / 分类 / 分页 / 设置控件：保留原生 Enter 激活语义，绝不在这里误发卡片。
      return;
    }
    // 输入后立刻按 Enter：先让新关键词或页码的结果加载出来，绝不发送上一轮列表里的表情。
    if (pendingSearch) {
      event.preventDefault();
      event.stopPropagation();
      flushPendingReload();
      return;
    }
    if (selectedIndex.value < 0 || !items.value[selectedIndex.value]) return;
    event.preventDefault();
    event.stopPropagation();
    void activate(selectedIndex.value);
  }
}

/** 鼠标侧键 3（后退键）= 上一页，侧键 4（前进键）= 下一页；只在迷你窗文档内拦截，阻止 WebView 历史导航。 */
function onWindowMouseButton(event: MouseEvent) {
  if (disposed) return;
  const delta = resolveMiniMousePageIntent({
    button: event.button,
    ctrlKey: event.ctrlKey,
    metaKey: event.metaKey,
    altKey: event.altKey,
    shiftKey: event.shiftKey,
  });
  if (delta === 0) return;
  event.preventDefault();
  event.stopPropagation();
  if (imageGesture.value || sortGesture.value) return;
  if (event.type !== "mousedown" || sending.value) return;
  if (poolMode.value === "pool") turnPoolPage(delta);
  else if (pageMode.value === "pagination") turnPage(delta);
}

// ---------- 启动 / 清理 ----------
/** 右键菜单标题只显示缓存文件名（不暴露过长目录）；纯展示，不触碰任何文件。 */
function poolMenuFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || "缓存表情";
}

function registerUnlisten(unlisten: UnlistenFn) {
  if (disposed) unlisten();
  else unlisteners.push(unlisten);
}

function autoSyncText(importedCount: number) {
  return `已同步 ${importedCount} 张新收藏`;
}
function clearSyncDone() {
  if (syncDoneTimer !== undefined) {
    window.clearTimeout(syncDoneTimer);
    syncDoneTimer = undefined;
  }
  syncDone.value = false;
}
/** 迷你窗手动同步：只入库已启用来源，不主动改联网设置，也不打开管理窗口。 */
async function syncFromMini() {
  if (syncingQq.value || sending.value) return;
  clearSyncDone();
  syncingQq.value = true;
  try {
    const outcome = await syncEnabledQqSources();
    if (disposed) return;
    if (outcome.sourceCount === 0) {
      showToast("还没有已启用的 QQ 同步来源，请打开管理窗口在「QQ 同步」中启用来源", "warning");
      return;
    }
    if (outcome.failedSources === 0) {
      syncDone.value = true;
      syncDoneTimer = window.setTimeout(() => {
        syncDone.value = false;
        syncDoneTimer = undefined;
      }, 2600);
    }
    if (outcome.importedCount > 0) {
      showToast(autoSyncText(outcome.importedCount), outcome.failedSources > 0 ? "warning" : "success");
      scheduleLibraryRefresh(0);
    } else if (outcome.failedSources > 0) {
      showToast("本次没有新增收藏；部分来源暂时无法读取，已安全跳过", "warning");
    }
  } catch (error) {
    if (!disposed) showToast(`同步失败：${errorMessage(error)}`, "error");
  } finally {
    if (!disposed) syncingQq.value = false;
  }
}

onMounted(async () => {
  loadPoolLocalState();
  window.addEventListener("keydown", onWindowKeydown, true);
  window.addEventListener("click", onWindowClickCapture, true);
  window.addEventListener("mousedown", onWindowMouseButton, true);
  window.addEventListener("mouseup", onWindowMouseButton, true);
  window.addEventListener("auxclick", onWindowMouseButton, true);
  startForegroundPoll();
  measureMain();
  if (typeof ResizeObserver !== "undefined") {
    if (mainRef.value) {
      mainResizeObserver = new ResizeObserver(() => measureMain());
      mainResizeObserver.observe(mainRef.value);
    }
    if (tabsRef.value) {
      tabsResizeObserver = new ResizeObserver(() => updateTabsOverflow());
      tabsResizeObserver.observe(tabsRef.value);
    }
  }
  void nextTick(updateTabsOverflow);

  try {
    registerUnlisten(await win.onFocusChanged(({ payload }) => void handleFocusChanged(payload)));
  } catch (error) {
    console.error("[mini] 注册失焦监听失败", error);
  }
  try {
    registerUnlisten(
      await listen("mini://opened", () => {
        if (!miniInitialized) {
          pendingOpenEvent = true;
          return;
        }
        void handleOpened();
      }),
    );
  } catch (error) {
    console.error("[mini] 监听呼出事件失败", error);
  }
  try {
    registerUnlisten(
      await listen("mini://hidden", () => {
        // 原生快捷键 / 托盘 / 发送后隐藏不会总是触发 DOM blur；以真实隐藏事件兜底释放浮层。
        if (disposed) return;
        // 若恰在恢复途中被 Esc/失焦收起，作废尚未完成的恢复，下一次呼出重新读取同一份已持久化位置。
        openRestoreEpoch += 1;
        restoringBrowse = false;
        restoringPool = false;
        cancelPoolWork();
        miniIsOpen = false;
        if (imageGesture.value) cancelImageGesture();
        if (sortGesture.value) endSortGesture(true);
        clearHoverPreview();
        void flushBrowseState();
      }),
    );
  } catch (error) {
    console.error("[mini] 监听隐藏事件失败", error);
  }
  try {
    registerUnlisten(
      await listen<HotkeyConflictPayload>("hotkey://conflict", ({ payload }) => {
        if (disposed) return;
        hotkey.value = payload.hotkey.trim() || hotkey.value;
        hotkeyRegistered.value = false;
        hotkeyConflict.value =
          payload.message.trim() || `全局快捷键 ${hotkey.value} 注册失败，可能已被其他程序占用。`;
      }),
    );
  } catch (error) {
    console.error("[mini] 监听快捷键冲突事件失败", error);
  }
  try {
    registerUnlisten(
      await listen<AutoSyncOutcome>("sync://auto-result", ({ payload }) => {
        if (disposed || !payload || payload.importedCount <= 0) return;
        showToast(autoSyncText(payload.importedCount), payload.failedSources > 0 ? "warning" : "success");
      }),
    );
  } catch (error) {
    console.error("[mini] 监听自动增量同步结果失败", error);
  }
  try {
    registerUnlisten(
      await listen("library://changed", () => {
        if (disposed) return;
        // 本窗手势/归类操作进行中不让广播刷新重排网格或抢走当前操作；结束后由操作自身轻量更新。
        if (imageGesture.value || dropPending.value || sortGesture.value) {
          renderedDirty = true;
          if (poolMode.value === "pool" && !sortGesture.value && !imageGesture.value) void refreshCategories();
          return;
        }
        if (poolMode.value === "pool") {
          renderedDirty = true;
          // 主窗口可能刚改过分类：刷新目标下拉与 ⭐ 亮暗，不影响当前页码或卡片。
          void refreshCategories();
          return;
        }
        if (Date.now() < favoriteSyncHoldUntil) {
          renderedDirty = true;
          return;
        }
        if (!miniIsOpen) {
          renderedDirty = true;
          return;
        }
        scheduleLibraryRefresh(LIBRARY_REFRESH_DEBOUNCE_MS);
      }),
    );
  } catch (error) {
    console.error("[mini] 监听库变更事件失败", error);
  }
  try {
    registerUnlisten(
      await listen<StickerDto>("library://favorite-changed", ({ payload }) => {
        if (!disposed) {
          reconcileFavorite(payload);
          void refreshRenderedRevision(false);
        }
      }),
    );
  } catch (error) {
    console.error("[mini] 监听收藏更新事件失败", error);
  }
  try {
    // 原生拖放：QQ 等来源可能只提供虚拟文件（拿不到路径），此时按 DROP_GUIDANCE 指引用户。
    registerUnlisten(
      await miniWebview.onDragDropEvent((event) => {
        handleDragDropEvent(event.payload);
      }),
    );
  } catch (error) {
    console.error("[mini] 注册拖放监听失败", error);
  }

  try {
    const boot = await getMiniBootstrap();
    if (!disposed) applyBootstrap(boot);
  } catch (error) {
    if (!disposed) showToast(`读取迷你窗口设置失败：${errorMessage(error)}`, "error");
  }
  if (disposed) return;
  // 浏览位置单独从 SQLite 读取；读取成功（hydrated=true）前 controller 拒绝任何防抖/即时写入。
  await hydrateBrowseState();
  if (disposed) return;
  // 读取尝试已经完成（失败时 persistence.hydrated 仍为 false，继续保护数据库不被默认态覆盖）。
  browseHydrated = true;
  try {
    await win.setAlwaysOnTop(true);
  } catch (error) {
    console.error("[mini] 设置窗口置顶失败", error);
  }
  if (disposed) return;
  miniInitialized = true;
  await nextTick();
  try {
    // 初始化期间到达的 mini://opened 不丢；初始隐藏则只就绪不加载列表，首次呼出再恢复记忆。
    if (pendingOpenEvent || (await win.isVisible())) {
      pendingOpenEvent = false;
      await handleOpened();
    }
  } catch (error) {
    console.error("[mini] 读取窗口可见状态失败", error);
  }
});

function measureMain() {
  const el = mainRef.value;
  if (el && el.clientWidth > 0) mainWidth.value = el.clientWidth;
}
function cleanupTabsPointer() {
  if (sortGesture.value) endSortGesture(false);
  if (sortPressTimer !== undefined) {
    window.clearTimeout(sortPressTimer);
    sortPressTimer = undefined;
  }
  if (sortDragResetTimer !== undefined) {
    window.clearTimeout(sortDragResetTimer);
    sortDragResetTimer = undefined;
  }
  sortCaptureElement = null;
  tabsDragging.value = false;
  tagsDragging.value = false;
  suppressTabClick = false;
  suppressTagClick = false;
}
function cleanupImagePointer() {
  if (imageGesture.value) endImageGesture(false);
  if (imagePressTimer !== undefined) {
    window.clearTimeout(imagePressTimer);
    imagePressTimer = undefined;
  }
  if (imageClickResetTimer !== undefined) {
    window.clearTimeout(imageClickResetTimer);
    imageClickResetTimer = undefined;
  }
  imageCaptureElement = null;
  suppressImageClick = false;
}

onBeforeUnmount(() => {
  openRestoreEpoch += 1;
  restoringBrowse = false;
  restoringPool = false;
  cancelPoolWork();
  void flushBrowseState();
  stopForegroundPoll();
  clearHoverPreview();
  disposed = true;
  window.removeEventListener("keydown", onWindowKeydown, true);
  window.removeEventListener("click", onWindowClickCapture, true);
  window.removeEventListener("mousedown", onWindowMouseButton, true);
  window.removeEventListener("mouseup", onWindowMouseButton, true);
  window.removeEventListener("auxclick", onWindowMouseButton, true);
  if (searchTimer !== undefined) window.clearTimeout(searchTimer);
  if (toastTimer !== undefined) window.clearTimeout(toastTimer);
  if (suppressTimer !== undefined) window.clearTimeout(suppressTimer);
  if (libraryTimer !== undefined) window.clearTimeout(libraryTimer);
  if (syncDoneTimer !== undefined) window.clearTimeout(syncDoneTimer);
  syncDoneTimer = undefined;
  stopDropKeepAlive();
  cleanupTabsPointer();
  cleanupImagePointer();
  mainResizeObserver?.disconnect();
  tabsResizeObserver?.disconnect();
  mainResizeObserver = undefined;
  tabsResizeObserver = undefined;
  searchTimer = undefined;
  pendingSearch = false;
  toastTimer = undefined;
  suppressTimer = undefined;
  libraryTimer = undefined;
  suppressUntil = 0;
  dragging.value = false;
  dragImporting.value = false;
  for (const unlisten of unlisteners.splice(0)) {
    try {
      unlisten();
    } catch {
      // 窗口销毁期间取消监听失败可忽略。
    }
  }
});
</script>

<template>
  <div class="mini-shell" :class="{ 'is-image-drag': imageDragging, 'is-sorting': sortGesture !== null, 'is-drop-accepting': imageDragging && imageGesture?.plan.canDrop === true, 'is-drop-forbidden': imageDragging && imageGesture?.plan.action === 'forbidden' }">
    <div class="mini-top-area">
      <header class="mini-header" data-tauri-drag-region>
        <div class="mini-search" data-tauri-drag-region>
          <svg class="mini-search-icon" data-tauri-drag-region viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="11" cy="11" r="7" />
            <path d="m20 20-3.4-3.4" />
          </svg>
          <input ref="searchInput" v-model="query" class="mini-search-input" type="text" :placeholder="poolMode === 'pool' ? '搜索缓存路径 / 文件名关键词' : '搜索名称 / 别名 / 拼音 / 格式'" :aria-label="poolMode === 'pool' ? '搜索缓存路径或文件名关键词' : '搜索表情'" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="send" />
          <kbd v-if="hotkeyRegistered" class="mini-hotkey" data-tauri-drag-region :title="'全局快捷键 ' + hotkey">{{ hotkey }}</kbd>
        </div>

        <button type="button" class="mini-icon-btn mini-sync-btn" :class="{ 'is-syncing': syncingQq, 'is-done': syncDone }" :disabled="syncingQq || sending" :aria-busy="syncingQq" :aria-label="syncingQq ? '正在同步已启用的 QQ 来源' : syncDone ? '同步完成' : '后台同步已启用的 QQ 来源'" :title="syncingQq ? '正在同步已启用的 QQ 来源…' : syncDone ? '同步完成' : '同步已启用的 QQ 来源（后台增量，不打开管理窗口）'" @mousedown.prevent @click="syncFromMini">
          <span v-if="syncingQq" class="mini-sync-spinner" aria-hidden="true"></span>
          <svg v-else-if="syncDone" viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m5 12.5 4.2 4.2L19 7" />
          </svg>
          <svg v-else viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M20 7v5h-5" />
            <path d="M4 17v-5h5" />
            <path d="M6.1 8.2A7.5 7.5 0 0 1 19.7 12" />
            <path d="M17.9 15.8A7.5 7.5 0 0 1 4.3 12" />
          </svg>
        </button>

        <button type="button" class="mini-icon-btn" :class="{ 'is-active': pinned, 'is-pending': pinPending }" :disabled="pinPending" :aria-pressed="pinned" :aria-label="pinned ? '取消固定窗口' : '固定窗口'" :title="pinned ? '本次运行已临时固定为展开：发送与失焦均不收起，点击取消' : '临时固定：本次运行强制保持展开（覆盖显隐模式与失焦）'" @mousedown.prevent @click="togglePin">
          <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M9 3h6l-1 6 4 3v2H6v-2l4-3-1-6Z" />
            <path d="M12 14v7" />
          </svg>
        </button>

        <button type="button" class="mini-icon-btn mini-settings-trigger" :class="{ 'is-active': settingsOpen }" :aria-expanded="settingsOpen" aria-haspopup="dialog" aria-controls="mini-settings-panel" aria-label="迷你窗设置" title="迷你窗设置" @mousedown.prevent @click="toggleSettings">
          <UiIcon name="gear" />
        </button>

        <button type="button" class="mini-icon-btn mini-icon-btn-manage" aria-label="打开管理窗口" title="打开管理窗口" @mousedown.prevent @click="openManager">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M14 4h6v6" />
            <path d="M20 4 10 14" />
            <path d="M18 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5" />
          </svg>
        </button>
      </header>

      <div v-if="hotkeyConflict" class="mini-conflict" role="alert">
        <svg class="mini-conflict-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 3.5 22 20H2L12 3.5Z" />
          <path d="M12 10v4.5" />
          <path d="M12 17.5h.01" />
        </svg>
        <div class="mini-conflict-body">
          <span class="mini-conflict-text">{{ hotkeyConflict }}</span>
          <span class="mini-conflict-hint">{{ conflictHint }}</span>
        </div>
      </div>

      <div class="mini-tabs-shell">
        <button v-if="canScrollLeft" type="button" class="mini-tabs-arrow is-left" aria-label="向左滚动分类" title="向左滚动分类" @mousedown.prevent @click="scrollTabsBy(-1)">
          <UiIcon name="chevron-left" />
        </button>
        <div class="mini-tabs-track">
          <nav ref="tabsRef" class="mini-tabs" aria-label="表情视图与分类" @scroll.passive="updateTabsOverflow" @wheel.prevent="onTabsWheel" @pointerdown="onTabsPointerDown" @dragstart.prevent>
            <button v-for="tab in viewTabs" :key="tab.value" type="button" class="mini-tab mini-tab-smart" :data-tab-key="'smart-' + tab.value" :data-drop-kind="tab.value === 'favorite' ? 'favorite' : 'forbidden'" :data-drop-id="tab.value" :data-drop-label="tab.label" :class="[{ 'is-active': isSmartActive(tab.value) }, dropVisualClass(tab.value === 'favorite' ? 'favorite' : 'forbidden', null, tab.label)]" :title="tab.title" :aria-pressed="isSmartActive(tab.value)" @mousedown.prevent @click="selectSmart(tab.value)">
              <UiIcon class="mini-tab-svg" :name="tab.icon" aria-hidden="true" />
              <span class="mini-tab-name">{{ tab.label }}</span>
            </button>
            <template v-if="poolVisible">
              <span v-if="viewTabs.length > 0" class="mini-tabs-sep" aria-hidden="true"></span>
              <button type="button" class="mini-tab mini-tab-smart mini-pool-tab" data-tab-key="pool" data-drop-kind="forbidden" data-drop-id="pool" data-drop-label="QQ 淘金池" :class="[{ 'is-active': poolMode === 'pool' }, dropVisualClass('forbidden', null, 'QQ 淘金池')]" :aria-pressed="poolMode === 'pool'" title="QQ 淘金池：只读缓存索引（不会写入主库）；单击或 Enter 直发原图，右键忽略不删 QQ 缓存" @mousedown.prevent @click="selectPool">
                <svg class="mini-pool-tab-svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <ellipse cx="12" cy="5.5" rx="7.5" ry="3" />
                  <path d="M4.5 5.5v6c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3v-6" />
                  <path d="M4.5 11.5v6c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3v-6" />
                </svg>
                <span class="mini-tab-name">QQ 淘金池</span>
                <span class="mini-pool-tag">缓存</span>
              </button>
            </template>
            <span v-if="displayCategories.length > 0" class="mini-tabs-sep" aria-hidden="true"></span>
            <button v-for="category in displayCategories" :key="'cat-' + category.id" type="button" class="mini-tab mini-tab-category" :data-tab-key="'cat-' + category.id" :data-sort-id="category.id" data-drop-kind="category" :data-drop-id="category.id" :data-drop-label="category.name" :class="[{ 'is-active': isCategoryActive(category.id), 'is-sort-source': sortGesture !== null && sortGesture.kind === 'tab' && sortGesture.sourceId === category.id }, dropVisualClass('category', category.id, category.name)]" :title="category.name + '（' + category.count + ' 张）'" :aria-pressed="isCategoryActive(category.id)" @mousedown.prevent @click="selectCategory(category.id)">
              <UiIcon v-if="category.iconView.kind === 'svg'" class="mini-tab-svg" :name="category.iconView.name" aria-hidden="true" />
              <span v-else class="mini-tab-icon" aria-hidden="true">{{ category.iconView.value }}</span>
              <span class="mini-tab-name">{{ category.name }}</span>
              <span class="mini-tab-count">{{ category.count }}</span>
            </button>
            <span v-if="sortGesture && sortGesture.indicatorX !== null" class="mini-sort-indicator" :class="'is-' + sortGesture.kind" :style="{ left: sortGesture.indicatorX + 'px', top: sortGesture.indicatorTop + 'px', height: sortGesture.indicatorHeight + 'px' }" aria-hidden="true"></span>
          </nav>
          <span class="mini-tabs-fade is-left" :class="{ 'is-visible': canScrollLeft }" aria-hidden="true"></span>
          <span class="mini-tabs-fade is-right" :class="{ 'is-visible': canScrollRight }" aria-hidden="true"></span>
        </div>
        <button v-if="canScrollRight" type="button" class="mini-tabs-arrow is-right" aria-label="向右滚动分类" title="向右滚动分类" @mousedown.prevent @click="scrollTabsBy(1)">
          <UiIcon name="chevron-right" />
        </button>
        <button type="button" class="mini-cats-toggle" :class="{ 'is-active': categoryMenuOpen }" :aria-expanded="categoryMenuOpen" aria-haspopup="dialog" aria-controls="mini-cats-panel" aria-label="全部分类" title="展开全部分类" @mousedown.prevent @click="toggleCategoryMenu">
          <span aria-hidden="true">▾</span>
        </button>
      </div>

      <div v-if="tagsBarVisible" class="mini-tags-bar">
        <span class="mini-tags-eyebrow">标签</span>
        <div ref="tagsBarRef" class="mini-tags-track" role="group" aria-label="标签筛选" @wheel.prevent="onTagsWheel" @pointerdown="onTagPointerDown" @dragstart.prevent>
          <button v-for="tag in tags" :key="'tag-' + tag.id" type="button" class="mini-tag-pill" :data-sort-id="tag.id" data-drop-kind="tag" :data-drop-id="tag.id" :data-drop-label="tag.name" :class="[{ 'is-active': selectedTagId === tag.id, 'is-sort-source': sortGesture !== null && sortGesture.kind === 'tag' && sortGesture.sourceId === tag.id }, dropVisualClass('tag', tag.id, tag.name)]" :aria-pressed="selectedTagId === tag.id" :title="'筛选 / 长按拖动排序 / 图片可拖入打标签：' + tag.name" @mousedown.prevent @click="selectTag(tag.id)">
            <span class="mini-tag-dot" :style="{ backgroundColor: tag.color || '#ff8fab' }" aria-hidden="true"></span>
            <span class="mini-tag-name">{{ tag.name }}</span>
            <span class="mini-tag-count">{{ tag.count }}</span>
          </button>
          <span v-if="sortGesture && sortGesture.indicatorX !== null" class="mini-sort-indicator" :class="'is-' + sortGesture.kind" :style="{ left: sortGesture.indicatorX + 'px', top: sortGesture.indicatorTop + 'px', height: sortGesture.indicatorHeight + 'px' }" aria-hidden="true"></span>
        </div>
        <button v-if="selectedTagId !== null" type="button" class="mini-tag-clear" aria-label="取消标签筛选" title="取消标签筛选" @mousedown.prevent @click="selectTag(selectedTagId)">×</button>
      </div>

      <Transition name="mini-pop">
        <section v-if="categoryMenuOpen" id="mini-cats-panel" class="mini-cats-panel" role="dialog" aria-label="全部分类与智能视图">
          <div class="mini-panel-eyebrow">智能视图</div>
          <div class="mini-cats-grid">
            <button v-for="tab in viewTabs" :key="'panel-' + tab.value" type="button" class="mini-cats-item" :class="{ 'is-active': isSmartActive(tab.value) }" :aria-pressed="isSmartActive(tab.value)" :title="tab.title" @click="selectSmart(tab.value)">
              <UiIcon class="mini-cats-icon" :name="tab.icon" aria-hidden="true" />
              <span class="mini-cats-name">{{ tab.label }}</span>
            </button>
          </div>
          <div class="mini-panel-eyebrow">所有分类<span class="mini-panel-meta">{{ panelCategories.length }} 个</span></div>
          <div v-if="panelCategories.length > 0" class="mini-cats-grid">
            <button v-for="category in panelCategories" :key="'panel-cat-' + category.id" type="button" class="mini-cats-item mini-cats-category" :class="{ 'is-active': isCategoryActive(category.id) }" :aria-pressed="isCategoryActive(category.id)" :title="category.name + '（' + category.count + ' 张）'" @click="selectCategory(category.id)">
              <UiIcon v-if="category.iconView.kind === 'svg'" class="mini-cats-icon" :name="category.iconView.name" aria-hidden="true" />
              <span v-else class="mini-tab-icon" aria-hidden="true">{{ category.iconView.value }}</span>
              <span class="mini-cats-name">{{ category.name }}</span>
              <span class="mini-cats-count">{{ category.count }}</span>
            </button>
          </div>
          <p v-else class="mini-cats-empty">还没有分类</p>
        </section>
      </Transition>

      <Transition name="mini-pop">
        <section v-if="settingsOpen" id="mini-settings-panel" ref="settingsPanel" class="mini-settings-panel" role="dialog" aria-label="迷你窗设置" tabindex="-1">
          <div class="mini-settings-head">
            <div>
              <div class="mini-settings-title">迷你窗设置</div>
              <div class="mini-settings-subtitle">修改后自动保存，无需重启</div>
            </div>
            <button type="button" class="mini-panel-close" aria-label="关闭设置" title="关闭设置（Esc）" @click="closeSettings">
              <UiIcon name="x" />
            </button>
          </div>

          <div class="mini-setting-block">
            <div class="mini-setting-label">显隐模式 <span class="mini-setting-label-hint">发送 / 点击 / 失焦时如何收起</span></div>
            <div class="mini-visibility-options" role="radiogroup" aria-label="迷你窗显隐模式">
              <label v-for="option in VISIBILITY_OPTIONS" :key="option.value" class="mini-visibility-option" :class="{ 'is-active': visibilityMode === option.value }">
                <input type="radio" name="mini-visibility-mode" :value="option.value" :checked="visibilityMode === option.value" @change="setVisibilityMode(option.value)" />
                <span class="mini-visibility-copy"><strong>{{ option.label }}</strong><small>{{ option.hint }}</small></span>
              </label>
            </div>
            <p class="mini-setting-hint mini-visibility-note">不支持按住 Alt+E 呼出，避免 Alt 干扰搜索输入。右上角图钉仅在本次运行临时覆盖为“始终展开”。</p>
          </div>

          <div class="mini-setting-row">
            <div class="mini-setting-copy">
              <div class="mini-setting-label">发送后自动粘贴</div>
              <div class="mini-setting-hint">临时把焦点交还给上一个窗口并发送 Ctrl+V；恢复失败会提示手动粘贴</div>
            </div>
            <button type="button" class="mini-switch" :class="{ 'is-on': autoPaste }" role="switch" :aria-checked="autoPaste" aria-label="发送后自动粘贴" @click="setAutoPaste(!autoPaste)">
              <span class="mini-switch-knob"></span>
            </button>
          </div>
          <p v-if="visibilityMode !== 'click_hide' && autoPaste" class="mini-setting-tip">{{ visibilityMode === 'blur_hide' ? '连发：发送时保持迷你窗可见，直接恢复上一窗口、校验前台后投递 Ctrl+V；随后低频检查真实前台窗口，切到第三窗口时自动收起。' : '始终展开：发送时保持迷你窗可见，直接恢复上一窗口、校验前台后投递 Ctrl+V，并忽略失焦；完成后按 Alt+E 仍可收起。' }} 受系统前台锁或窗口权限限制时会降级为手动粘贴提示。</p>

          <div class="mini-setting-row">
            <div class="mini-setting-copy">
              <div class="mini-setting-label">启动后自动增量同步</div>
              <div class="mini-setting-hint">启动约 4 秒后在后台静默扫描已启用且开启监听的 QQ 来源；无新增不提示</div>
            </div>
            <button type="button" class="mini-switch" :class="{ 'is-on': autoSyncOnStartup }" role="switch" :aria-checked="autoSyncOnStartup" aria-label="启动后自动增量同步" @click="setAutoSyncOnStartup(!autoSyncOnStartup)">
              <span class="mini-switch-knob"></span>
            </button>
          </div>

          <div class="mini-setting-row">
            <div class="mini-setting-copy">
              <div class="mini-setting-label">运行中自动监听 QQ 收藏</div>
              <div class="mini-setting-hint">只低频检查已启用并开启监听的来源；QQ 写盘稳定约 1.5 秒后才增量入库，不监听未勾选的缓存目录</div>
            </div>
            <button type="button" class="mini-switch" :class="{ 'is-on': autoWatchSync }" role="switch" :aria-checked="autoWatchSync" aria-label="运行中自动监听 QQ 收藏" @click="setAutoWatchSync(!autoWatchSync)">
              <span class="mini-switch-knob"></span>
            </button>
          </div>

          <div class="mini-setting-block mini-window-size-block">
            <div class="mini-setting-label">窗口尺寸 <span class="mini-setting-label-hint">逻辑像素 · 宽 {{ MINI_WINDOW_WIDTH_MIN }}–{{ MINI_WINDOW_WIDTH_MAX }} · 高 {{ MINI_WINDOW_HEIGHT_MIN }}–{{ MINI_WINDOW_HEIGHT_MAX }}</span></div>
            <div class="mini-window-size-row">
              <label class="mini-window-size-field"><span>宽</span><input id="mini-window-width" v-model="windowWidthDraft" class="mini-hotkey-input" type="number" inputmode="numeric" :min="MINI_WINDOW_WIDTH_MIN" :max="MINI_WINDOW_WIDTH_MAX" step="1" :disabled="windowSizeBusy" aria-label="迷你窗宽度（逻辑像素）" @keydown.enter.prevent="applyWindowSizeFromInputs()" /></label>
              <span class="mini-window-size-times" aria-hidden="true">×</span>
              <label class="mini-window-size-field"><span>高</span><input id="mini-window-height" v-model="windowHeightDraft" class="mini-hotkey-input" type="number" inputmode="numeric" :min="MINI_WINDOW_HEIGHT_MIN" :max="MINI_WINDOW_HEIGHT_MAX" step="1" :disabled="windowSizeBusy" aria-label="迷你窗高度（逻辑像素）" @keydown.enter.prevent="applyWindowSizeFromInputs()" /></label>
              <button type="button" class="mini-mini-btn" :disabled="windowSizeBusy" title="保存尺寸并立即调整当前迷你窗大小" @click="applyWindowSizeFromInputs()">{{ windowSizeBusy ? '应用中…' : '应用' }}</button>
            </div>
            <div class="mini-window-size-actions">
              <button type="button" class="mini-mini-btn is-quiet" :disabled="windowSizeBusy" title="读取迷你窗当前宽高并保存，自动夹取到屏幕工作区" @click="useCurrentWindowSize">设为当前尺寸</button>
              <button type="button" class="mini-mini-btn is-quiet" :disabled="windowSizeBusy" title="恢复更宽敞的默认逻辑尺寸并立即应用" @click="resetWindowSize">恢复默认（{{ MINI_WINDOW_DEFAULT_WIDTH }}×{{ MINI_WINDOW_DEFAULT_HEIGHT }}）</button>
            </div>
            <p v-if="windowSizeError" class="mini-window-size-error" role="alert">{{ windowSizeError }}</p>
            <p class="mini-setting-hint">当前 {{ windowWidth }}×{{ windowHeight }}，超出显示器工作区时自动适配；应用后立即重算自适应列数。</p>
          </div>

          <div class="mini-setting-block">
            <div class="mini-setting-label">布局模式</div>
            <div class="mini-segmented" role="group" aria-label="布局模式">
              <button v-for="option in LAYOUT_OPTIONS" :key="option.value" type="button" class="mini-seg-btn" :class="{ 'is-active': layoutMode === option.value }" :aria-pressed="layoutMode === option.value" @click="setLayoutMode(option.value)">{{ option.label }}</button>
            </div>
          </div>

          <div class="mini-setting-block">
            <div class="mini-setting-label">卡片密度 <span class="mini-setting-label-hint">{{ layoutMode === 'auto' ? '自适应目标宽度' : '作用于固定列数网格' }}</span></div>
            <div class="mini-segmented is-three" role="group" aria-label="卡片密度">
              <button v-for="option in DENSITY_OPTIONS" :key="option.value" type="button" class="mini-seg-btn mini-seg-density" :class="{ 'is-active': tileDensity === option.value }" :aria-pressed="tileDensity === option.value" :title="option.label + ' · ' + option.hint" @click="setTileDensity(option.value)">
                <span>{{ option.label }}</span><small>{{ option.hint }}</small>
              </button>
            </div>
          </div>

          <div v-if="layoutMode === 'fixed'" class="mini-setting-block">
            <div class="mini-setting-label">固定列数</div>
            <div class="mini-segmented is-cols" role="group" aria-label="固定列数">
              <button v-for="cols in FIXED_COL_OPTIONS" :key="cols" type="button" class="mini-seg-btn" :class="{ 'is-active': fixedCols === cols }" :aria-pressed="fixedCols === cols" :title="cols + ' 列'" @click="setFixedCols(cols)">{{ cols }}</button>
            </div>
          </div>

          <div class="mini-setting-block">
            <div class="mini-setting-label">列表方式</div>
            <div class="mini-segmented" role="group" aria-label="列表方式">
              <button type="button" class="mini-seg-btn" :class="{ 'is-active': pageMode === 'pagination' }" :aria-pressed="pageMode === 'pagination'" @click="setPageMode('pagination')">分页</button>
              <button type="button" class="mini-seg-btn" :class="{ 'is-active': pageMode === 'infinite' }" :aria-pressed="pageMode === 'infinite'" @click="setPageMode('infinite')">无限滚动</button>
            </div>
          </div>

          <div v-if="pageMode === 'pagination'" class="mini-setting-row is-compact">
            <div class="mini-setting-copy">
              <div class="mini-setting-label">每页条数</div>
              <div class="mini-setting-hint">底栏输入页码后按 Enter 直达；Alt+←/→ 或鼠标侧键 3/4 翻页（PageUp / PageDown 亦可），四向键选图，搜索框有文字时 ←/→ 移动光标</div>
            </div>
            <select class="mini-select" :value="pageSize" aria-label="每页条数" @change="onPageSizeChange">
              <option v-for="size in MINI_PAGE_SIZES" :key="size" :value="size">{{ size }} 张</option>
            </select>
          </div>

          <div class="mini-setting-row is-compact">
            <div class="mini-setting-copy">
              <div class="mini-setting-label">悬停对角预览</div>
              <div class="mini-setting-hint">卡片停留满延迟后，在网格内对角显示原图（支持动态 GIF / WebP）；移出、滚动、翻页、搜索或发送立即释放</div>
            </div>
            <button type="button" class="mini-switch" :class="{ 'is-on': hoverPreviewEnabled }" role="switch" :aria-checked="hoverPreviewEnabled" aria-label="启用悬停对角预览" @click="setHoverPreviewEnabled(!hoverPreviewEnabled)">
              <span class="mini-switch-knob"></span>
            </button>
          </div>
          <div v-if="hoverPreviewEnabled" class="mini-setting-row is-compact">
            <div class="mini-setting-copy">
              <label class="mini-setting-label" for="mini-hover-preview-delay">悬停延迟（毫秒）</label>
              <div class="mini-setting-hint">100–1500 ms，默认 350 ms；失焦或输入提交时夹取到有效范围</div>
            </div>
            <input id="mini-hover-preview-delay" class="mini-select mini-delay-input" type="number" min="100" max="1500" step="50" :value="hoverPreviewDelayMs" aria-label="悬停预览延迟（毫秒）" @change="onHoverDelayChange" />
          </div>

          <div class="mini-setting-block mini-picks-block">
            <div class="mini-setting-label">迷你窗精选显示 <span class="mini-setting-label-hint">「全部」默认隐藏</span></div>
            <div class="mini-picks-chips" role="group" aria-label="迷你窗智能视图显示">
              <label v-for="tab in VIEW_TABS_BASE" :key="'pick-' + tab.value" class="mini-pick-chip" :class="{ 'is-on': visibleSmartViews.includes(tab.value) }" :title="tab.title">
                <input type="checkbox" :checked="visibleSmartViews.includes(tab.value)" :aria-label="'在迷你窗显示' + tab.label" @change="toggleSmartViewVisible(tab.value)" />
                <UiIcon class="mini-pick-icon" :name="tab.icon" aria-hidden="true" />
                <span>{{ tab.label }}</span>
              </label>
              <label class="mini-pick-chip" :class="{ 'is-on': poolVisible }" title="QQ 淘金池是只读缓存索引，默认在迷你窗显示；隐藏仅影响迷你窗入口，不会删除缓存或改变主窗口">
                <input type="checkbox" :checked="poolVisible" aria-label="在迷你窗显示 QQ 淘金池" @change="togglePoolVisible" />
                <UiIcon class="mini-pick-icon" name="inbox" aria-hidden="true" />
                <span>QQ 淘金池</span>
              </label>
            </div>
            <p class="mini-setting-hint">默认只展示常用 / 最近 / 收藏；「QQ 淘金池」默认显示，可随时隐藏（仅影响迷你窗）。被隐藏的视图不会出现在迷你窗分类条，也不会成为浏览位置的回退目标。</p>
            <div class="mini-pick-subhead">在迷你窗隐藏分类 <span class="mini-setting-label-hint">{{ userCategories.length }} 个分类</span></div>
            <div v-if="userCategories.length > 0" class="mini-picks-chips" role="group" aria-label="在迷你窗隐藏分类">
              <label v-for="category in userCategories" :key="'hide-' + category.id" class="mini-pick-chip" :class="{ 'is-on': !hiddenCategoryIds.includes(category.id) }" :title="hiddenCategoryIds.includes(category.id) ? '点击在迷你窗重新显示' : '点击在迷你窗隐藏（不删除分类）'">
                <input type="checkbox" :checked="!hiddenCategoryIds.includes(category.id)" :aria-label="'在迷你窗显示分类 ' + category.name" @change="toggleCategoryHiddenInMini(category.id)" />
                <UiIcon v-if="category.iconView.kind === 'svg'" class="mini-pick-icon" :name="category.iconView.name" aria-hidden="true" />
                <span v-else class="mini-pick-icon" aria-hidden="true">{{ category.iconView.value }}</span>
                <span>{{ category.name }}</span>
              </label>
            </div>
            <p v-else class="mini-setting-hint">还没有可隐藏的自定义分类。</p>
            <div class="mini-setting-row is-compact">
              <div class="mini-setting-copy">
                <div class="mini-setting-label">显示标签胶囊条</div>
                <div class="mini-setting-hint">分类条下方展示已创建的标签，点击按标签筛选、再点取消；没有标签时自动隐藏不占高度</div>
              </div>
              <button type="button" class="mini-switch" :class="{ 'is-on': showTagsBar }" role="switch" :aria-checked="showTagsBar" aria-label="显示标签胶囊条" @click="setShowTagsBar(!showTagsBar)">
                <span class="mini-switch-knob"></span>
              </button>
            </div>
          </div>

          <div class="mini-hotkeys-section">
            <div class="mini-hotkey-row">
              <span class="mini-hotkey-name">呼出 / 收起迷你窗</span>
              <kbd class="mini-hotkey-value">{{ hotkey }}</kbd>
              <span class="mini-hotkey-state" :class="{ 'is-conflict': !hotkeyRegistered }">{{ hotkeyRegistered ? '已注册' : '注册冲突' }}</span>
            </div>
          </div>
        </section>
      </Transition>
    </div>

    <Transition name="mini-fade">
      <div v-if="settingsOpen || categoryMenuOpen" class="mini-popover-backdrop" aria-hidden="true" @pointerdown="dismissPopoverFromBackdrop"></div>
    </Transition>

    <main ref="mainRef" class="mini-main" @pointerdown="onMainPointerDown">
      <template v-if="poolMode === 'library'">
        <VirtualStickerGrid ref="gridRef" :items="items" :selected-index="selectedIndex" :hover-delay-ms="hoverDelayMs" :keyboard-active="keyboardNavigated" :columns="columns" :loading="loading" :loading-more="loadingMore" :done="gridDone" :density="tileDensity" @select="onGridSelect" @activate="onGridActivate" @load-more="loadMore" @favorite="handleFavoriteToggle" @hover-change="onGridHover" />
        <MiniHoverPreview v-if="hoverPreview && !loading" :key="hoverPreview.sticker.id" :sticker="hoverPreview.sticker" :placement="hoverPreview.placement" />

        <div v-if="loading && items.length === 0" class="mini-state mini-state-loading" role="status" aria-live="polite">
          <span class="mini-spinner" aria-hidden="true"></span>
          <p class="mini-state-title">正在加载表情…</p>
        </div>

        <div v-else-if="!loading && items.length === 0" class="mini-state" :class="{ 'is-error': Boolean(loadError) }" role="status" aria-live="polite">
          <svg v-if="loadError" class="mini-state-icon" viewBox="0 0 64 64" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="32" cy="32" r="22" />
            <path d="M32 20v15" />
            <path d="M32 44h.01" />
          </svg>
          <svg v-else class="mini-state-icon" viewBox="0 0 64 64" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="9" y="11" width="46" height="42" rx="14" />
            <circle cx="24" cy="30" r="2" fill="currentColor" stroke="none" />
            <circle cx="40" cy="30" r="2" fill="currentColor" stroke="none" />
            <path d="M24 39c4 4 12 4 16 0" />
          </svg>
          <p class="mini-state-title">{{ loadError ? '表情加载失败' : emptyTitle }}</p>
          <p class="mini-state-hint">{{ loadError || emptyHint }}</p>
          <button v-if="loadError" type="button" class="mini-retry-btn" @mousedown.prevent @click="retryLoad">重新加载</button>
        </div>

        <Transition name="mini-fade">
          <div v-if="loadingMore" class="mini-more-indicator" role="status" aria-live="polite">
            <span class="mini-spinner mini-spinner-sm" aria-hidden="true"></span>
            正在加载更多…
          </div>
        </Transition>
      </template>

      <div v-else class="mini-pool-wrap">
        <div class="mini-pool-toolbar" role="toolbar" aria-label="QQ 淘金池浏览选项（仅影响迷你窗，不改动主窗口）">
          <label class="mini-pool-control" title="仅调整迷你窗淘金池的排序，不影响主窗口；默认最新收到/修改的缓存优先">
            <span>排序</span>
            <select class="mini-pool-select" :value="poolSortBy" aria-label="淘金池排序" @change="onPoolSortChange">
              <option v-for="option in POOL_SORT_OPTIONS" :key="option.value" :value="option.value">{{ option.label }}</option>
            </select>
          </label>
          <label class="mini-pool-control mini-pool-check" title="默认沿用隐藏 BMP 过滤；仅影响迷你窗淘金池，可在主窗口设置中调整全局规则">
            <input type="checkbox" :checked="poolHideBmp" aria-label="隐藏 BMP" @change="onPoolHideBmpChange" />
            <span>隐藏 BMP</span>
          </label>
          <label class="mini-pool-control mini-pool-target" title="⭐ 只联动这里选中的目标分类；不强制归入任何固定分类，可随时切换、改成别的分类或不指定分类">
            <span>⭐ 目标分类</span>
            <select class="mini-pool-select" :value="effectivePoolTarget === null ? '' : String(effectivePoolTarget)" aria-label="⭐ 目标分类（可选，不强制归类）" @change="onPoolTargetChange">
              <option value="">不指定分类（仅收入主库）</option>
              <option v-for="category in userCategories" :key="'pool-target-' + category.id" :value="String(category.id)">{{ category.name }}</option>
            </select>
          </label>
          <span class="mini-pool-target-note">不强制归类</span>
        </div>
        <div class="mini-pool-main">
          <MiniPoolGrid
            ref="poolScrollRef"
            :items="poolItems"
            :selected-index="poolSelectedIndex"
            :columns="columns"
            :keyboard-active="keyboardNavigated"
            :loading="poolLoading"
            :loading-more="false"
            :done="true"
            :density="tileDensity"
            :applied-tags="poolAppliedTags"
            :target-category-id="effectivePoolTarget"
            :target-category-name="poolTargetCategoryName"
            @select="onPoolGridSelect"
            @activate="onPoolGridActivate"
            @favorite="handlePoolFavorite"
            @target="handlePoolTarget"
            @contextmenu="onPoolContextMenu"
          />
          <div v-if="poolLoading && poolItems.length === 0" class="mini-state mini-state-loading" role="status" aria-live="polite">
            <span class="mini-spinner" aria-hidden="true"></span>
            <p class="mini-state-title">正在读取缓存索引…</p>
          </div>
          <div v-else-if="!poolLoading && poolItems.length === 0" class="mini-state" :class="{ 'is-error': Boolean(poolError) }" role="status" aria-live="polite">
            <svg class="mini-state-icon" viewBox="0 0 64 64" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <ellipse cx="32" cy="18" rx="20" ry="8" />
              <path d="M12 18v14c0 4.4 9 8 20 8s20-3.6 20-8V18" />
              <path d="M12 32v14c0 4.4 9 8 20 8s20-3.6 20-8V32" />
            </svg>
            <p class="mini-state-title">{{ poolError ? '淘金池加载失败' : poolEmptyTitle }}</p>
            <p class="mini-state-hint">{{ poolError || poolEmptyHint }}</p>
            <button v-if="poolError" type="button" class="mini-retry-btn" @mousedown.prevent @click="reloadPool(true)">重新加载</button>
          </div>
        </div>
      </div>
    </main>

    <footer class="mini-status" :class="{ 'has-pagination': pageMode === 'pagination' || poolMode === 'pool' }">
      <span class="mini-count" :title="poolMode === 'pool' ? 'QQ 淘金池：只读缓存索引（不写入主库）' : countTitle">{{ poolMode === 'pool' ? poolCountLabel : countLabel }}</span>
      <nav v-if="poolMode === 'pool'" class="mini-pager" aria-label="QQ 淘金池分页">
        <button type="button" class="mini-pager-btn" :disabled="poolLoading || poolPage <= 1" aria-label="上一页" title="上一页（Alt+← / 鼠标侧键 3）" @mousedown.prevent @click="turnPoolPage(-1)">
          <UiIcon name="chevron-left" />
        </button>
        <div class="mini-page-jump" :title="'淘金池第 ' + poolPage + ' / ' + poolPageTotal + ' 页（独立页码），输入页码按 Enter 跳转'">
          <input ref="poolPageInputEl" v-model="poolPageInput" class="mini-page-input" type="text" inputmode="numeric" maxlength="6" data-page-input="true" aria-label="淘金池当前页码，输入数字后按 Enter 跳转" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="go" @focus="onPoolPageInputFocus" @blur="onPoolPageInputBlur" />
          <span class="mini-page-total">/ {{ poolPageTotal }}</span>
        </div>
        <button type="button" class="mini-pager-btn" :disabled="poolLoading || poolPage >= poolPageTotal" aria-label="下一页" title="下一页（Alt+→ / 鼠标侧键 4）" @mousedown.prevent @click="turnPoolPage(1)">
          <UiIcon name="chevron-right" />
        </button>
      </nav>
      <nav v-else-if="pageMode === 'pagination'" class="mini-pager" aria-label="表情分页">
        <button type="button" class="mini-pager-btn" :disabled="loading || currentPage <= 1" aria-label="上一页" title="上一页（PageUp / Alt+← / 鼠标侧键 3）" @mousedown.prevent @click="turnPage(-1)">
          <UiIcon name="chevron-left" />
        </button>
        <div class="mini-page-jump" :title="'第 ' + currentPage + ' / ' + totalPages + ' 页，输入页码按 Enter 跳转'">
          <input ref="pageInputEl" v-model="pageInput" class="mini-page-input" type="text" inputmode="numeric" maxlength="6" data-page-input="true" aria-label="当前页码，输入数字后按 Enter 跳转" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="go" @focus="onPageInputFocus" @blur="onPageInputBlur" />
          <span class="mini-page-total">/ {{ totalPages }}</span>
        </div>
        <button type="button" class="mini-pager-btn" :disabled="loading || currentPage >= totalPages" aria-label="下一页" title="下一页（PageDown / Alt+→ / 鼠标侧键 4）" @mousedown.prevent @click="turnPage(1)">
          <UiIcon name="chevron-right" />
        </button>
      </nav>
      <span v-if="poolMode === 'pool'" class="mini-hints" title="单击或 Enter 直发缓存原图（不入库）· 长按图片拖到分类 / 收藏 / 标签可收入主库并归类 · 四向键选图 · 悬停或选中显示 ⭐❤️ 角标 · 右键忽略（不删 QQ 缓存）· Alt+←/→ 或鼠标侧键 3/4 翻页 · Esc 收起">单击直发 · 四向键选图 · Alt+←→ 翻页 · 右键忽略</span>
      <span v-else-if="pageMode === 'pagination'" class="mini-hints mini-hints-paged" title="四向键选图（搜索框有文字时 ←/→ 移动光标）· Enter 发送 · 长按图片拖到收藏 / 分类 / 标签归类 · Alt+←/→ 或鼠标侧键 3/4 翻页 · PageUp/PageDown 翻页 · Esc 收起">四向键选图 · Enter 发送 · Alt+←→ 翻页</span>
      <span v-else class="mini-hints" title="四向键选图（搜索框有文字时 ←/→ 移动光标）· Enter 发送 · Esc 收起">↑↓←→ 选图 · Enter 发送 · Esc 收起</span>
    </footer>

    <Teleport to="body">
      <div v-if="sortGesture" class="mini-sort-ghost" :class="'is-' + sortGesture.kind" :style="{ left: (sortGesture.press.x - sortGesture.grabX) + 'px', top: (sortGesture.press.y - sortGesture.grabY) + 'px', minWidth: sortGesture.width + 'px', height: sortGesture.height + 'px' }" aria-hidden="true">
        <span class="mini-sort-ghost-name">{{ sortGesture.label }}</span>
        <span class="mini-sort-ghost-hint">拖动排序</span>
      </div>
      <div v-if="imageDragging && imageGesture" class="mini-image-ghost" :class="{ 'is-over-target': imageGesture.plan.canDrop && imageGesture.plan.action !== 'already', 'is-already': imageGesture.plan.action === 'already', 'is-blocked': imageGesture.plan.action === 'forbidden', 'is-label-above': imageGhostLabelAbove }" :style="{ left: (imageGesture.press.x - imageGesture.grabX) + 'px', top: (imageGesture.press.y - imageGesture.grabY) + 'px', width: imageGesture.width + 'px', height: imageGesture.height + 'px' }" aria-hidden="true">
        <img v-if="imageGesture.thumbSrc" class="mini-image-ghost-thumb" :src="imageGesture.thumbSrc" alt="" draggable="false" />
        <span v-else class="mini-image-ghost-placeholder">表情</span>
        <span class="mini-image-ghost-label" :style="{ left: imageGhostLabelLeft }">{{ imageDropHint }}</span>
      </div>
    </Teleport>

    <Transition name="mini-fade">
      <div v-if="dragging || dragImporting" class="mini-drop-overlay" role="status" aria-live="polite">
        <svg class="mini-drop-icon" viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 16V5" />
          <path d="m7.5 9.5 4.5-4.5 4.5 4.5" />
          <path d="M5 15v3a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-3" />
        </svg>
        <p class="mini-drop-title">{{ dragImporting ? "正在导入拖入的图片…" : "松开鼠标，导入图片" }}</p>
        <p class="mini-drop-hint">{{ dragImporting ? "请稍候，完成后会显示导入结果" : "导入后存入主库：" + dropTargetLabel }}</p>
      </div>
    </Transition>

    <Transition name="mini-toast">
      <div v-if="toast" :key="toast.id" class="mini-toast" :class="toast.kind === 'warning' ? 'is-warning' : toast.kind === 'error' ? 'is-error' : 'is-success'" role="status" aria-live="polite">
        <svg v-if="toast.kind === 'success'" class="mini-toast-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="m8 12.5 2.6 2.6L16 9.6" />
        </svg>
        <svg v-else-if="toast.kind === 'warning'" class="mini-toast-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 3.5 22 20H2L12 3.5Z" />
          <path d="M12 10v4.5" />
          <path d="M12 17.5h.01" />
        </svg>
        <svg v-else class="mini-toast-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M12 8v4.5" />
          <path d="M12 16h.01" />
        </svg>
        <span class="mini-toast-text">{{ toast.message }}</span>
      </div>
    </Transition>

    <template v-if="poolMenu">
      <div class="mini-pool-context-backdrop" aria-hidden="true" @pointerdown="closePoolMenu" @contextmenu.prevent="closePoolMenu"></div>
      <div class="mini-pool-context" role="menu" aria-label="缓存表情操作" :style="{ left: poolMenu.x + 'px', top: poolMenu.y + 'px' }" @contextmenu.prevent>
        <p class="mini-pool-context-title" :title="poolMenu.item.originalPath">{{ poolMenuFileName(poolMenu.item.originalPath) }}</p>
        <button type="button" class="mini-pool-context-item" role="menuitem" @click="ignorePoolMenuItem">忽略这张</button>
        <span class="mini-pool-context-hint">仅标记忽略（不再出现在待处理列表），不删除 QQ 原始缓存</span>
      </div>
    </template>
  </div>
</template>
