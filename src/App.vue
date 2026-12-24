<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow, type DragDropEvent } from "@tauri-apps/api/webviewWindow";
import { open } from "@tauri-apps/plugin-dialog";
import ImportReportView from "./components/ImportReportView.vue";
import LibraryBackupDialog from "./components/LibraryBackupDialog.vue";
import LibraryExportDialog from "./components/LibraryExportDialog.vue";
import PoolView from "./components/PoolView.vue";
import QqSyncModal from "./components/QqSyncModal.vue";
import StickerCard from "./components/StickerCard.vue";
import UiIcon from "./components/UiIcon.vue";
import {
  batchUpdateStickers,
  changeDataRoot,
  copyStickerToClipboard,
  deleteCategory,
  deleteStickers,
  deleteTag,
  errorMessage,
  fileUrl,
  formatBytes,
  getLibraryStats,
  getStickerDetail,
  importDroppedFiles,
  importFiles,
  importFolder,
  listCategories,
  listCachePoolItems,
  listTags,
  previewPinyin,
  probeDataRoot,
  reorderCategories,
  restoreStickers,
  revealInExplorer,
  searchStickers,
  updateSticker,
  upsertCategory,
  upsertTag,
} from "./api/ipc";
import { getBrowseState, getMiniBootstrap, saveBrowseState, updateMiniSettings } from "./api/miniIpc";
import type { MiniBootstrap, MiniSettingsPatch } from "./api/miniIpc";
import type {
  BatchUpdateInput,
  CategoryDto,
  DataRootProbe,
  DeleteCategoryMode,
  ExportScope,
  ImportProgress,
  ImportReport,
  LibraryStats,
  PinyinPreview,
  SearchParams,
  SmartView,
  StickerDto,
  StickerFormat,
  StickerSort,
  TagDto,
  UpdateStickerInput,
} from "./types/models";
import {
  browseKeyFor,
  computeMainColumns,
  defaultBrowseState,
  MAIN_DEFAULT_COLUMNS,
  marqueeHitIds,
  nextMarqueeSelection,
  normalizeMarqueeRect,
  normalizeMainDensity,
  normalizeMainFixedCols,
  normalizeMainLayoutMode,
  parseBrowseState,
  reorderCategoryIds,
  savedBrowsePage,
  serializeBrowseState,
  touchBrowsePage,
  withBrowseLocation,
} from "./utils/miniLayout";
import type { BrowseState, MainLayoutMode, MainTileDensity, MarqueeRect } from "./utils/miniLayout";
import { formatDateTime, isEditableElement, newOperationId, safeColor, sourceTypeLabel, tagTint } from "./utils/ui";
import { categoryActionCapabilities, clampFloatingMenuPosition } from "./utils/categoryActions";
import {
  dropHint,
  isDropImportReport,
  resolveDropPlan,
  sidebarDropHitFromDataset,
  summarizeDropResult,
} from "./utils/dropImport";
import type { DropPlan, DropViewContext } from "./utils/dropImport";

interface SelectModifiers {
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
}

interface ToastItem {
  id: number;
  kind: ToastKind;
  message: string;
}
type ToastKind = "success" | "error" | "warning" | "info";

interface ImportTask {
  title: string;
  run: (opId: string) => Promise<ImportReport>;
  /** 导入完成并刷新列表后调用；目前仅外部拖入用它报告目标与重复图的处理结果。 */
  onComplete?: (report: ImportReport) => void;
}

interface ConfirmState {
  title: string;
  message: string;
  detail: string;
  confirmLabel: string;
  tone: "danger" | "primary";
  action: () => Promise<void>;
}

interface EmptyState {
  icon: string;
  title: string;
  hint: string;
  action: string | null;
  actionLabel: string;
}

const SMART_VIEWS: ReadonlyArray<{ value: SmartView; label: string; icon: string; hint: string }> = [
  { value: "frequent", label: "常用", icon: "flame", hint: "按使用次数排序" },
  { value: "recent", label: "最近", icon: "clock", hint: "最近使用过的表情" },
  { value: "all", label: "全部", icon: "grid", hint: "全部表情，置顶优先" },
  { value: "favorite", label: "收藏", icon: "heart", hint: "已收藏的表情" },
  { value: "trashed", label: "回收站", icon: "trash", hint: "已移入回收站，可恢复或彻底删除" },
];

const VIEW_TITLES: Record<SmartView, string> = {
  all: "全部表情",
  frequent: "常用表情",
  recent: "最近使用",
  favorite: "收藏",
  trashed: "回收站",
};

const SORT_OPTIONS: ReadonlyArray<{ value: StickerSort; label: string }> = [
  { value: "default", label: "默认排序" },
  { value: "frequent", label: "经常使用" },
  { value: "recent", label: "最近使用" },
  { value: "name", label: "按名称" },
  { value: "created", label: "最新入库" },
];

const FORMAT_OPTIONS: ReadonlyArray<{ value: "" | StickerFormat; label: string }> = [
  { value: "", label: "全部格式" },
  { value: "gif", label: "GIF" },
  { value: "png", label: "PNG" },
  { value: "jpg", label: "JPG" },
  { value: "webp", label: "WebP" },
  { value: "bmp", label: "BMP" },
];

const PAGE_SIZES = [24, 48, 96] as const;
const DROP_GUIDANCE = "QQ 未提供可直接读取的文件，请在 QQ 中另存为图片后拖入或手动导入，或使用『QQ 同步』导入本地缓存";

const TOAST_STYLE: Record<ToastKind, { box: string; icon: string; duration: number }> = {
  success: { box: "border-emerald-500/40 bg-emerald-950/95 text-emerald-100", icon: "check", duration: 3400 },
  error: { box: "border-rose-500/45 bg-rose-950/95 text-rose-100", icon: "alert", duration: 6500 },
  warning: { box: "border-amber-500/45 bg-amber-950/95 text-amber-100", icon: "alert", duration: 7000 },
  info: { box: "border-indigo-500/45 bg-indigo-950/95 text-indigo-100", icon: "info", duration: 3800 },
};

let disposed = false;
const toasts = ref<ToastItem[]>([]);
const toastTimers = new Map<number, number>();
let toastSeq = 0;

function dismissToast(id: number) {
  const timer = toastTimers.get(id);
  if (timer !== undefined) {
    window.clearTimeout(timer);
    toastTimers.delete(id);
  }
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

function pushToast(message: string, kind: ToastKind = "info") {
  if (disposed) return;
  const id = ++toastSeq;
  toasts.value = [...toasts.value.slice(-3), { id, kind, message }];
  const timer = window.setTimeout(() => {
    toastTimers.delete(id);
    toasts.value = toasts.value.filter((t) => t.id !== id);
  }, TOAST_STYLE[kind].duration);
  toastTimers.set(id, timer);
}

// ---------------------------------------------------------------------------
// Library / filters state
// ---------------------------------------------------------------------------
const items = ref<StickerDto[]>([]);
const total = ref(0);
const page = ref(0);
const pageSize = ref<number>(48);
const query = ref("");
const smartView = ref<SmartView>("all");
const categoryId = ref<number | null>(null);
const selectedTagIds = ref<number[]>([]);
const animatedOnly = ref(false);
// 「全部」视图里的轻量筛选：只显示不属于任何分类的表情（不占侧栏，也不作为智能视图持久化）。
const uncategorizedOnly = ref(false);
const formatFilter = ref<"" | StickerFormat>("");
const sort = ref<StickerSort>("default");
const loading = ref(false);
const loadError = ref("");
const stats = ref<LibraryStats | null>(null);
const categories = ref<CategoryDto[]>([]);
const tags = ref<TagDto[]>([]);
const selectedIds = ref<number[]>([]);
let lastClickedIndex: number | null = null;
let loadSeq = 0;

// 主窗口布局：中栏列数由真实可用宽度决定；设置写入与迷你窗共用同一张 SQLite settings 表。
const mainLayoutMode = ref<MainLayoutMode>("auto");
const mainTileDensity = ref<MainTileDensity>("normal");
const mainFixedCols = ref<number | null>(null);
const mainGridWidth = ref(0);
const mainRef = ref<HTMLElement | null>(null);
const leftSidebarOpen = ref(true);
const inspectorOpen = ref(true);
let mainResizeObserver: ResizeObserver | undefined;

const mainEffectiveFixedCols = computed(() => normalizeMainFixedCols(mainFixedCols.value ?? MAIN_DEFAULT_COLUMNS) ?? MAIN_DEFAULT_COLUMNS);
const mainColumns = computed(() =>
  computeMainColumns(mainGridWidth.value, mainLayoutMode.value, mainTileDensity.value, mainFixedCols.value ?? MAIN_DEFAULT_COLUMNS),
);
const mainGridStyle = computed(() => ({
  gridTemplateColumns: "repeat(" + mainColumns.value + ", minmax(0, 1fr))",
}));

function applyMainLayoutSettings(settings: MiniBootstrap) {
  mainLayoutMode.value = normalizeMainLayoutMode(settings.mainLayoutMode);
  mainTileDensity.value = normalizeMainDensity(settings.mainTileDensity);
  mainFixedCols.value = normalizeMainFixedCols(settings.mainFixedCols);
}

async function loadMainLayoutPreferences() {
  try {
    const settings = await getMiniBootstrap();
    if (!disposed) applyMainLayoutSettings(settings);
  } catch (e) {
    pushToast("读取主窗口布局设置失败，暂用自适应默认布局：" + errorMessage(e), "error");
  }
}

let mainSettingsRevision = 0;
const mainSettingsFieldRevisions: Record<string, number> = {};
async function saveMainLayoutSettings(patch: MiniSettingsPatch, rollback: () => void) {
  const revision = ++mainSettingsRevision;
  const entries = Object.entries(patch);
  for (const [key] of entries) mainSettingsFieldRevisions[key] = revision;
  try {
    const saved = await updateMiniSettings(patch);
    if (disposed) return;
    // 只采纳本次仍为最新的字段；较早请求的响应不能覆盖用户随后修改的另一种布局设置。
    for (const [key] of entries) {
      if (mainSettingsFieldRevisions[key] !== revision) continue;
      if (key === "mainLayoutMode") mainLayoutMode.value = normalizeMainLayoutMode(saved.mainLayoutMode);
      else if (key === "mainTileDensity") mainTileDensity.value = normalizeMainDensity(saved.mainTileDensity);
      else if (key === "mainFixedCols") mainFixedCols.value = normalizeMainFixedCols(saved.mainFixedCols);
    }
  } catch (e) {
    if (!disposed && entries.some(([key]) => mainSettingsFieldRevisions[key] === revision)) rollback();
    pushToast("保存主窗口布局设置失败：" + errorMessage(e), "error");
  }
}

function setMainLayoutMode(mode: MainLayoutMode) {
  if (mainLayoutMode.value === mode) return;
  const previous = mainLayoutMode.value;
  mainLayoutMode.value = mode;
  void saveMainLayoutSettings({ mainLayoutMode: mode }, () => {
    mainLayoutMode.value = previous;
  });
}

function setMainTileDensity(density: MainTileDensity) {
  if (mainTileDensity.value === density) return;
  const previous = mainTileDensity.value;
  mainTileDensity.value = density;
  void saveMainLayoutSettings({ mainTileDensity: density }, () => {
    mainTileDensity.value = previous;
  });
}

function setMainFixedCols(event: Event) {
  const input = event.target as HTMLInputElement;
  const next = normalizeMainFixedCols(input.value);
  if (next === null) {
    input.value = String(mainEffectiveFixedCols.value);
    return;
  }
  if (mainFixedCols.value === next) return;
  const previous = mainFixedCols.value;
  mainFixedCols.value = next;
  void saveMainLayoutSettings({ mainFixedCols: next }, () => {
    mainFixedCols.value = previous;
  });
}

function measureMainGrid() {
  const el = mainRef.value;
  if (!el) return;
  const styles = window.getComputedStyle(el);
  const horizontalPadding = (Number.parseFloat(styles.paddingLeft) || 0) + (Number.parseFloat(styles.paddingRight) || 0);
  mainGridWidth.value = Math.max(0, el.clientWidth - horizontalPadding);
}

function observeMainGrid() {
  mainResizeObserver?.disconnect();
  mainResizeObserver = undefined;
  const el = mainRef.value;
  if (!el) return;
  measureMainGrid();
  if (typeof ResizeObserver !== "undefined") {
    mainResizeObserver = new ResizeObserver(() => measureMainGrid());
    mainResizeObserver.observe(el);
  }
}

// 主窗口最后浏览位置：页码对外是 1 基，内部 page 为 0 基。主窗口与迷你窗使用独立 SQLite 键。
const isSearching = computed(() => query.value.trim().length > 0);
const mainBrowseState = ref<BrowseState>(defaultBrowseState());
let mainBrowseHydrated = false;
let mainBrowseDirty = false;
let mainBrowseSaving = false;
let mainBrowseResave = false;
let mainBrowseSaveTimer: number | undefined;

async function flushMainBrowse() {
  if (mainBrowseSaveTimer !== undefined) {
    window.clearTimeout(mainBrowseSaveTimer);
    mainBrowseSaveTimer = undefined;
  }
  if (!mainBrowseHydrated || !mainBrowseDirty) return;
  if (mainBrowseSaving) {
    mainBrowseResave = true;
    return;
  }
  mainBrowseDirty = false;
  mainBrowseSaving = true;
  const raw = serializeBrowseState(mainBrowseState.value);
  try {
    await saveBrowseState("main", raw);
  } catch (e) {
    mainBrowseDirty = true;
    pushToast("保存浏览位置失败：" + errorMessage(e), "error");
  } finally {
    mainBrowseSaving = false;
    if (mainBrowseResave && !disposed) {
      mainBrowseResave = false;
      mainBrowseDirty = true;
      void flushMainBrowse();
    }
  }
}

function scheduleMainBrowseSave(delay = 350) {
  if (!mainBrowseHydrated) return;
  mainBrowseDirty = true;
  if (mainBrowseSaveTimer !== undefined) window.clearTimeout(mainBrowseSaveTimer);
  mainBrowseSaveTimer = window.setTimeout(() => {
    mainBrowseSaveTimer = undefined;
    void flushMainBrowse();
  }, delay);
}

function markMainBrowse(pageIndex = page.value, persistPage = !isSearching.value) {
  if (!mainBrowseHydrated) return;
  let next = withBrowseLocation(mainBrowseState.value, smartView.value, categoryId.value);
  if (persistPage) next = touchBrowsePage(next, browseKeyFor(smartView.value, categoryId.value), Math.max(1, pageIndex + 1));
  mainBrowseState.value = next;
  scheduleMainBrowseSave();
}

async function hydrateMainBrowse() {
  let state = defaultBrowseState();
  let needsSave = false;
  let canPersist = true;
  try {
    state = parseBrowseState(await getBrowseState("main"));
  } catch (e) {
    // 读取失败时无法确认数据库里的原位置：本次可正常浏览，但不拿默认值覆盖未知的旧记忆。
    pushToast("读取上次浏览位置失败，本次先回到全部第 1 页（不会覆盖已保存记忆）：" + errorMessage(e), "error");
    canPersist = false;
  }
  // 只接受匹配的位置形态；上次停留在回收站时按约定丢弃该位置，回到「全部」第 1 页。
  state = withBrowseLocation(state, state.smartView, state.categoryId);
  if (state.smartView === "trashed") {
    state = touchBrowsePage(withBrowseLocation(state, "all", null), "smart:all", 1);
    needsSave = true;
  }
  mainBrowseState.value = state;
  smartView.value = state.smartView;
  categoryId.value = state.categoryId;
  const saved = savedBrowsePage(state, browseKeyFor(state.smartView, state.categoryId));
  page.value = Math.max(0, saved - 1);
  mainBrowseHydrated = canPersist;
  if (needsSave && canPersist) {
    mainBrowseDirty = true;
    await flushMainBrowse();
  }
}

function handleMainBrowsePersistRequest() {
  void flushMainBrowse();
}

function handleMainVisibilityChange() {
  if (document.visibilityState === "hidden") void flushMainBrowse();
}

const selectedCount = computed(() => selectedIds.value.length);
const selectedSet = computed(() => new Set(selectedIds.value));
const singleId = computed<number | null>(() => (selectedIds.value.length === 1 ? selectedIds.value[0] ?? null : null));
const primaryItem = computed<StickerDto | null>(() => {
  if (selectedIds.value.length < 2) return null;
  const id = selectedIds.value[selectedIds.value.length - 1];
  return items.value.find((it) => it.id === id) ?? null;
});
const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize.value)));
const rangeText = computed(() => {
  if (total.value === 0) return "共 0 张";
  const start = page.value * pageSize.value + 1;
  const end = Math.min(total.value, page.value * pageSize.value + items.value.length);
  return `第 ${start}–${end} 张，共 ${total.value} 张`;
});
const activeCategory = computed<CategoryDto | null>(() => categories.value.find((c) => c.id === categoryId.value) ?? null);
const activeTags = computed<TagDto[]>(() => tags.value.filter((t) => selectedTagIds.value.includes(t.id)));
const hasTagFilter = computed(() => selectedTagIds.value.length > 0);
const formatEntries = computed<Array<[string, number]>>(() => {
  const formats = stats.value?.formats ?? {};
  return Object.entries(formats).sort((a, b) => b[1] - a[1]);
});
const viewTitle = computed(() => {
  if (query.value.trim()) return `搜索“${query.value.trim()}”`;
  if (smartView.value === "all") {
    if (activeCategory.value) return `${activeCategory.value.name}${hasTagFilter.value ? " · 标签筛选" : ""}`;
    if (uncategorizedOnly.value && hasTagFilter.value) return "无分类 · 标签筛选";
    if (uncategorizedOnly.value) return "无分类表情";
    if (hasTagFilter.value) return "标签筛选";
  }
  return VIEW_TITLES[smartView.value];
});
// 系统分类的 inbox/cloud 是图标语义名，不是要显示的文字；未知自定义图标仍按 emoji/字符原样呈现。
const CATEGORY_ICON_NAMES = new Set(["inbox", "cloud", "heart", "star", "clock", "tag", "flame", "folder", "image", "eye", "pin", "chat", "sparkles", "grid", "gear"]);
function isBuiltinCategoryIcon(icon: string | null | undefined): boolean {
  return !!icon && CATEGORY_ICON_NAMES.has(icon);
}
function categoryIconText(icon: string | null | undefined): string {
  return isBuiltinCategoryIcon(icon) ? "" : (icon ?? "");
}
function categoryOptionLabel(icon: string | null | undefined, name: string): string {
  const glyph = categoryIconText(icon);
  return glyph ? glyph + " " + name : name;
}

function isViewActive(view: SmartView): boolean {
  return smartView.value === view && categoryId.value === null;
}
function isCategoryActive(id: number): boolean {
  return smartView.value === "all" && categoryId.value === id;
}

function buildSearchParams(offset: number): SearchParams {
  return {
    query: query.value.trim() || undefined,
    smartView: smartView.value,
    categoryId: categoryId.value,
    uncategorizedOnly: uncategorizedOnly.value && smartView.value === "all" && categoryId.value === null,
    tagIds: selectedTagIds.value.length > 0 ? [...selectedTagIds.value] : undefined,
    animatedOnly: animatedOnly.value,
    format: formatFilter.value || null,
    sort: sort.value,
    limit: pageSize.value,
    offset,
  };
}

function reconcileSelection() {
  if (selectedIds.value.length === 0) return;
  const valid = new Map<number, number>();
  items.value.forEach((it, index) => valid.set(it.id, index));
  const next = selectedIds.value.filter((id) => valid.has(id));
  if (next.length !== selectedIds.value.length) {
    selectedIds.value = next;
  }
  if (next.length === 0) {
    lastClickedIndex = null;
  } else {
    const anchor = next[next.length - 1];
    if (anchor !== undefined) lastClickedIndex = valid.get(anchor) ?? null;
  }
}

async function loadPage(target: number) {
  const seq = ++loadSeq;
  loading.value = true;
  loadError.value = "";
  try {
    let nextPage = Math.max(0, target);
    let res = await searchStickers(buildSearchParams(nextPage * pageSize.value));
    if (seq !== loadSeq) return;
    const lastPage = Math.max(0, Math.ceil(res.total / pageSize.value) - 1);
    if (nextPage > lastPage) {
      nextPage = lastPage;
      res = await searchStickers(buildSearchParams(nextPage * pageSize.value));
      if (seq !== loadSeq) return;
    }
    page.value = nextPage;
    items.value = res.items;
    total.value = res.total;
    reconcileSelection();
    // 正常浏览/刷新只夹取并记住实际页码；搜索结果的翻页不覆盖该视图已记住的页码。
    if (!isSearching.value) markMainBrowse(nextPage);
  } catch (e) {
    if (seq !== loadSeq) return;
    loadError.value = errorMessage(e);
    items.value = [];
    total.value = 0;
    selectedIds.value = [];
    lastClickedIndex = null;
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function loadMeta(): Promise<boolean> {
  try {
    const [cats, tgs, st] = await Promise.all([listCategories(), listTags(), getLibraryStats()]);
    categories.value = cats;
    tags.value = tgs;
    stats.value = st;
    let changed = false;
    if (categoryId.value !== null && !cats.some((c) => c.id === categoryId.value)) {
      // 记住的分类已删除：丢弃旧位置，显式回到「全部」第 1 页并持久化。
      categoryId.value = null;
      smartView.value = "all";
      page.value = 0;
      changed = true;
      if (mainBrowseHydrated) {
        mainBrowseState.value = touchBrowsePage(withBrowseLocation(mainBrowseState.value, "all", null), "smart:all", 1);
        scheduleMainBrowseSave();
        void flushMainBrowse();
      }
    }
    if (selectedTagIds.value.some((id) => !tgs.some((t) => t.id === id))) {
      selectedTagIds.value = selectedTagIds.value.filter((id) => tgs.some((t) => t.id === id));
      changed = true;
    }
    if (importTarget.value !== null && !cats.some((c) => c.id === importTarget.value)) {
      importTarget.value = null;
    }
    return changed;
  } catch (e) {
    pushToast(`读取分类/标签/统计失败：${errorMessage(e)}`, "error");
    return false;
  }
}

async function refreshAll(opts: { keepDetail?: boolean } = {}) {
  const wantDetail = !opts.keepDetail && singleId.value !== null && !saving.value && !formDirty.value;
  const detailTask = wantDetail && singleId.value !== null ? syncDetail(singleId.value) : null;
  // 先校验筛选元数据再查询当前页，避免失效分类/标签与旧列表请求竞争后把页码误写回。
  const changed = await loadMeta();
  if (changed === true) page.value = 0;
  const tasks: Array<Promise<unknown>> = [loadPage(page.value)];
  if (detailTask) tasks.push(detailTask);
  await Promise.all(tasks);
}

// ---------------------------------------------------------------------------
// Selection, drag & drop to categories
// ---------------------------------------------------------------------------
function clearSelection() {
  selectedIds.value = [];
  lastClickedIndex = null;
}

function handleCardClick(index: number, mods: SelectModifiers) {
  // 指针拖拽结束（无论是否落在分类上）后浏览器仍可能派发一次 click，不能让它把多选折叠成单选。
  if (performance.now() < suppressCardClickUntil) {
    suppressCardClickUntil = 0;
    return;
  }
  const item = items.value[index];
  if (!item) return;
  const id = item.id;
  const current = new Set(selectedIds.value);
  if (mods.shiftKey && lastClickedIndex !== null) {
    const start = Math.min(lastClickedIndex, index);
    const end = Math.max(lastClickedIndex, index);
    const rangeIds = items.value.slice(start, end + 1).map((it) => it.id);
    if (!(mods.ctrlKey || mods.metaKey)) current.clear();
    for (const rid of rangeIds) current.add(rid);
    selectedIds.value = items.value.filter((it) => current.has(it.id)).map((it) => it.id);
    return;
  }
  if (mods.ctrlKey || mods.metaKey) {
    if (current.has(id)) current.delete(id);
    else current.add(id);
    selectedIds.value = items.value.filter((it) => current.has(it.id)).map((it) => it.id);
    lastClickedIndex = index;
    return;
  }
  selectedIds.value = [id];
  lastClickedIndex = index;
}

const favoritePendingIds = reactive(new Set<number>());

function setLocalFavorite(id: number, isFavorite: boolean) {
  items.value = items.value.map((it) => (it.id === id && it.isFavorite !== isFavorite ? { ...it, isFavorite } : it));
  if (detail.value && detail.value.id === id && detail.value.isFavorite !== isFavorite) {
    detail.value = { ...detail.value, isFavorite };
  }
}

async function handleCardFavorite(id: number) {
  if (favoritePendingIds.has(id)) return;
  const current = items.value.find((it) => it.id === id);
  if (!current) return;
  const previous = current.isFavorite;
  const next = !previous;
  favoritePendingIds.add(id);
  setLocalFavorite(id, next);
  try {
    const updated = await updateSticker({ id, isFavorite: next });
    setLocalFavorite(id, updated.isFavorite);
    if (detail.value && detail.value.id === id) {
      detail.value = {
        ...updated,
        name: detail.value.name,
        aliases: detail.value.aliases,
        categoryIds: detail.value.categoryIds,
        categoryNames: detail.value.categoryNames,
        tags: detail.value.tags,
      };
    }
  } catch (e) {
    setLocalFavorite(id, previous);
    pushToast("更新收藏失败：" + errorMessage(e), "error");
  } finally {
    favoritePendingIds.delete(id);
  }
}

const draggingStickerIds = ref<number[]>([]);
const dragOverCategoryId = ref<number | null>(null);
const dragPointer = ref<{ x: number; y: number } | null>(null);
const DRAG_THRESHOLD_PX = 5;

interface CardDragSession {
  pointerId: number;
  startX: number;
  startY: number;
  cardId: number;
  cardIndex: number;
  source: HTMLElement;
  active: boolean;
  pointerType: string;
  toggleSelection: boolean;
}

let cardDrag: CardDragSession | null = null;
let cardHoldTimer: number | undefined;
let suppressCardClickUntil = 0;

const dragOverCategoryName = computed(() => categories.value.find((c) => c.id === dragOverCategoryId.value)?.name ?? null);
const dragGhostStyle = computed(() => {
  const p = dragPointer.value;
  if (!p) return {};
  return {
    left: `${Math.max(8, Math.min(p.x + 16, window.innerWidth - 270))}px`,
    top: `${Math.max(8, Math.min(p.y + 16, window.innerHeight - 48))}px`,
  };
});

function clearCardHoldTimer() {
  if (cardHoldTimer !== undefined) {
    window.clearTimeout(cardHoldTimer);
    cardHoldTimer = undefined;
  }
}
function clearCardDrag() {
  clearCardHoldTimer();
  const session = cardDrag;
  cardDrag = null;
  if (session) {
    try {
      if (session.source.hasPointerCapture(session.pointerId)) session.source.releasePointerCapture(session.pointerId);
    } catch {
      // 源卡片可能已因刷新而卸载，捕获会自动释放。
    }
  }
  draggingStickerIds.value = [];
  dragOverCategoryId.value = null;
  dragPointer.value = null;
}

function cancelCardDrag() {
  if (cardDrag?.active) suppressCardClickUntil = performance.now() + 450;
  clearCardDrag();
}

function findDropCategory(x: number, y: number): number | null {
  const hit = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-category-drop-id]");
  const id = Number(hit?.dataset.categoryDropId);
  return Number.isInteger(id) && categories.value.some((c) => c.id === id) ? id : null;
}

// ---------- 主窗口框选：短拖移动分类，静止长按约 220ms 后转入框选 ----------
const MARQUEE_LONG_PRESS_MS = 220;
const MARQUEE_EDGE_PX = 44;
const MARQUEE_MAX_SCROLL_STEP = 18;
const mainGridRef = ref<HTMLElement | null>(null);
const marqueeRect = ref<MarqueeRect | null>(null);
const marqueeStyle = computed(() => {
  const r = marqueeRect.value;
  if (!r) return undefined;
  return { left: `${r.left}px`, top: `${r.top}px`, width: `${Math.max(0, r.right - r.left)}px`, height: `${Math.max(0, r.bottom - r.top)}px` };
});

interface MarqueeSession {
  pointerId: number;
  startContentX: number;
  startContentY: number;
  pointerContentX: number;
  pointerContentY: number;
  clientX: number;
  clientY: number;
  toggle: boolean;
  baseSelection: number[];
  captureTarget: HTMLElement;
  rafId: number | null;
}
let marqueeSession: MarqueeSession | null = null;

function contentPointFromClient(clientX: number, clientY: number): { x: number; y: number } | null {
  const main = mainRef.value;
  if (!main) return null;
  const bounds = main.getBoundingClientRect();
  return { x: clientX - bounds.left + main.scrollLeft, y: clientY - bounds.top + main.scrollTop };
}

/** 卡片与矩形使用同一套滚动容器内容坐标（包含 scrollTop/scrollLeft），自动滚动后仍能准确相交。 */
function readMarqueeCards(): Array<{ id: number; rect: MarqueeRect }> {
  const grid = mainGridRef.value;
  const main = mainRef.value;
  if (!grid || !main) return [];
  const bounds = main.getBoundingClientRect();
  const offsetX = main.scrollLeft - bounds.left;
  const offsetY = main.scrollTop - bounds.top;
  const cards: Array<{ id: number; rect: MarqueeRect }> = [];
  for (const el of grid.querySelectorAll<HTMLElement>("[data-marquee-card-id]")) {
    const id = Number(el.dataset.marqueeCardId);
    if (!Number.isSafeInteger(id)) continue;
    const r = el.getBoundingClientRect();
    cards.push({ id, rect: { left: r.left + offsetX, top: r.top + offsetY, right: r.right + offsetX, bottom: r.bottom + offsetY } });
  }
  return cards;
}

function updateMarqueeSelection(session: MarqueeSession) {
  if (marqueeSession !== session) return;
  const rect = normalizeMarqueeRect(session.startContentX, session.startContentY, session.pointerContentX, session.pointerContentY);
  marqueeRect.value = rect;
  const desired = new Set(nextMarqueeSelection(session.baseSelection, marqueeHitIds(rect, readMarqueeCards()), session.toggle));
  selectedIds.value = items.value.filter((item) => desired.has(item.id)).map((item) => item.id);
  lastClickedIndex = null;
}

function releaseMarquee(session: MarqueeSession) {
  if (session.rafId !== null) {
    window.cancelAnimationFrame(session.rafId);
    session.rafId = null;
  }
  try {
    if (session.captureTarget.hasPointerCapture(session.pointerId)) session.captureTarget.releasePointerCapture(session.pointerId);
  } catch {
    // 网格在拖动中刷新并被卸载时，浏览器会自动释放捕获。
  }
}

function beginMarquee(pointerId: number, clientX: number, clientY: number, toggle: boolean, captureTarget: HTMLElement) {
  const main = mainRef.value;
  const point = contentPointFromClient(clientX, clientY);
  if (!main || !point || marqueeSession || bulkBusy.value) return;
  const session: MarqueeSession = {
    pointerId,
    startContentX: point.x,
    startContentY: point.y,
    pointerContentX: point.x,
    pointerContentY: point.y,
    clientX,
    clientY,
    toggle,
    baseSelection: [...selectedIds.value],
    captureTarget,
    rafId: null,
  };
  marqueeSession = session;
  marqueeRect.value = normalizeMarqueeRect(point.x, point.y, point.x, point.y);
  try {
    captureTarget.setPointerCapture(pointerId);
  } catch {
    // 捕获不可用时仍由窗口级监听跟踪，直到 pointerup/pointercancel。
  }
  const tick = () => {
    if (marqueeSession !== session) return;
    session.rafId = null;
    const el = mainRef.value;
    if (!el) {
      cancelMarquee(true);
      return;
    }
    const bounds = el.getBoundingClientRect();
    let delta = 0;
    let deltaX = 0;
    if (session.clientY < bounds.top + MARQUEE_EDGE_PX) {
      const ratio = Math.min(1, (bounds.top + MARQUEE_EDGE_PX - session.clientY) / MARQUEE_EDGE_PX);
      delta = -Math.ceil(ratio * MARQUEE_MAX_SCROLL_STEP);
    } else if (session.clientY > bounds.bottom - MARQUEE_EDGE_PX) {
      const ratio = Math.min(1, (session.clientY - (bounds.bottom - MARQUEE_EDGE_PX)) / MARQUEE_EDGE_PX);
      delta = Math.ceil(ratio * MARQUEE_MAX_SCROLL_STEP);
    }
    if (delta !== 0) {
      const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
      el.scrollTop = Math.max(0, Math.min(maxScroll, el.scrollTop + delta));
    }
    // 横向溢出（窄窗口/放大密度）同样支持边缘滚动；默认垂直网格时 maxScrollLeft=0，不产生副作用。
    if (session.clientX < bounds.left + MARQUEE_EDGE_PX) {
      const ratio = Math.min(1, (bounds.left + MARQUEE_EDGE_PX - session.clientX) / MARQUEE_EDGE_PX);
      deltaX = -Math.ceil(ratio * MARQUEE_MAX_SCROLL_STEP);
    } else if (session.clientX > bounds.right - MARQUEE_EDGE_PX) {
      const ratio = Math.min(1, (session.clientX - (bounds.right - MARQUEE_EDGE_PX)) / MARQUEE_EDGE_PX);
      deltaX = Math.ceil(ratio * MARQUEE_MAX_SCROLL_STEP);
    }
    if (deltaX !== 0) {
      const maxScrollLeft = Math.max(0, el.scrollWidth - el.clientWidth);
      el.scrollLeft = Math.max(0, Math.min(maxScrollLeft, el.scrollLeft + deltaX));
    }
    session.pointerContentX = session.clientX - bounds.left + el.scrollLeft;
    session.pointerContentY = session.clientY - bounds.top + el.scrollTop;
    updateMarqueeSelection(session);
    if (marqueeSession === session) session.rafId = window.requestAnimationFrame(tick);
  };
  session.rafId = window.requestAnimationFrame(tick);
}

function updateMarqueePointer(session: MarqueeSession, event: PointerEvent) {
  session.clientX = event.clientX;
  session.clientY = event.clientY;
  const point = contentPointFromClient(event.clientX, event.clientY);
  if (!point) return;
  session.pointerContentX = point.x;
  session.pointerContentY = point.y;
  updateMarqueeSelection(session);
}

function finishMarquee(event?: PointerEvent) {
  const session = marqueeSession;
  if (!session) return;
  if (event) updateMarqueePointer(session, event);
  suppressCardClickUntil = performance.now() + 450;
  marqueeSession = null;
  releaseMarquee(session);
  marqueeRect.value = null;
}

function cancelMarquee(restoreSelection = true) {
  const session = marqueeSession;
  if (!session) return;
  marqueeSession = null;
  releaseMarquee(session);
  marqueeRect.value = null;
  if (restoreSelection) selectedIds.value = [...session.baseSelection];
}

function handleMainPointerDown(event: PointerEvent) {
  if (marqueeSession || !event.isPrimary || event.button !== 0 || bulkBusy.value || loading.value) return;
  const main = mainRef.value;
  const grid = mainGridRef.value;
  const target = event.target;
  if (!main || !grid || !(target instanceof Element) || (target !== main && !grid.contains(target))) return;
  // 点在原生滚动条上时 target 也可能是滚动容器本身；只接受真实 client 区域，避免拖滚动条误起框选。
  const bounds = main.getBoundingClientRect();
  const hitX = event.clientX - bounds.left - main.clientLeft;
  const hitY = event.clientY - bounds.top - main.clientTop;
  if (hitX < 0 || hitY < 0 || hitX >= main.clientWidth || hitY >= main.clientHeight) return;
  if (target.closest('button,input,textarea,select,a,[role="button"],[data-marquee-card-id]')) return;
  event.preventDefault();
  beginMarquee(event.pointerId, event.clientX, event.clientY, event.shiftKey || event.ctrlKey || event.metaKey, main);
}

function handleCardPointerDown(index: number, event: PointerEvent) {
  clearCardDrag();
  if (!event.isPrimary || event.button !== 0 || bulkBusy.value || marqueeSession) return;
  const item = items.value[index];
  const source = event.currentTarget as HTMLElement | null;
  if (!item || !source) return;
  const session: CardDragSession = {
    pointerId: event.pointerId,
    startX: event.clientX,
    startY: event.clientY,
    cardId: item.id,
    cardIndex: index,
    source,
    active: false,
    pointerType: event.pointerType,
    toggleSelection: event.shiftKey || event.ctrlKey || event.metaKey,
  };
  cardDrag = session;
  // 长按期间不 preventDefault/捕获，只有位移始终小于 5px 且满 220ms 才切入框选；短拖仍走分类移动。
  cardHoldTimer = window.setTimeout(() => {
    cardHoldTimer = undefined;
    if (cardDrag !== session || session.active || marqueeSession || bulkBusy.value) return;
    const capture = mainRef.value ?? session.source;
    cardDrag = null;
    beginMarquee(session.pointerId, session.startX, session.startY, session.toggleSelection, capture);
  }, MARQUEE_LONG_PRESS_MS);
}

// 用 Pointer Events 实现库内拖动：WebView2 开启原生文件拖入（dragDropEnabled: true）时 HTML5 dragstart 不可靠。
function handleCardPointerMove(event: PointerEvent) {
  if (categoryReorder) {
    updateCategoryReorder(event);
    return;
  }
  if (marqueeSession) {
    const current = marqueeSession;
    if (event.pointerId !== current.pointerId) return;
    if (event.pointerType === "mouse" && (event.buttons & 1) === 0) {
      finishMarquee(event);
      return;
    }
    event.preventDefault();
    updateMarqueePointer(current, event);
    return;
  }
  const session = cardDrag;
  if (!session || event.pointerId !== session.pointerId) return;
  if (!session.active) {
    if (event.pointerType === "mouse" && (event.buttons & 1) === 0) {
      clearCardDrag();
      return;
    }
    if (Math.hypot(event.clientX - session.startX, event.clientY - session.startY) < DRAG_THRESHOLD_PX) return;
    clearCardHoldTimer();
    if (smartView.value === "trashed" || bulkBusy.value) {
      cardDrag = null;
      return;
    }
    session.active = true;
    try {
      session.source.setPointerCapture(session.pointerId);
    } catch {
      // 捕获不可用时仍由窗口级监听继续跟踪指针。
    }
    if (!selectedIds.value.includes(session.cardId)) {
      selectedIds.value = [session.cardId];
      lastClickedIndex = session.cardIndex;
    }
    draggingStickerIds.value = [...selectedIds.value];
  }
  event.preventDefault();
  dragPointer.value = { x: event.clientX, y: event.clientY };
  dragOverCategoryId.value = findDropCategory(event.clientX, event.clientY);
}

async function handleCardPointerUp(event: PointerEvent) {
  if (categoryReorder) {
    await finishCategoryReorder(event);
    return;
  }
  if (marqueeSession) {
    if (event.pointerId === marqueeSession.pointerId) finishMarquee(event);
    return;
  }
  const session = cardDrag;
  if (!session || event.pointerId !== session.pointerId) return;
  if (!session.active) {
    clearCardDrag();
    return;
  }
  const ids = [...draggingStickerIds.value];
  const targetId = findDropCategory(event.clientX, event.clientY);
  // 先清理拖动状态再等待后端；下一次 click 被抑制，保留原有多选。
  suppressCardClickUntil = performance.now() + 450;
  clearCardDrag();
  const cat = categories.value.find((c) => c.id === targetId);
  if (!cat) return;
  await moveStickersToCategory(ids, cat);
}

function handleCardPointerCancel(event: PointerEvent) {
  if (categoryReorder && event.pointerId === categoryReorder.pointerId) {
    clearCategoryReorder();
    return;
  }
  if (marqueeSession && event.pointerId === marqueeSession.pointerId) cancelMarquee(true);
  if (cardDrag && event.pointerId === cardDrag.pointerId) cancelCardDrag();
}

function handleWindowBlurForDrag() {
  clearCardDrag();
  cancelMarquee(true);
  clearCategoryReorder();
}

// ---------- 分类排序：只改 sort_order，不触碰分类里的表情 ----------
interface CategoryReorderSession {
  pointerId: number;
  sourceId: number;
  startX: number;
  startY: number;
  active: boolean;
  targetId: number | null;
  placeAfter: boolean;
  source: HTMLElement;
}
let categoryReorder: CategoryReorderSession | null = null;
const catDragOverId = ref<number | null>(null);
const catDragAfter = ref(false);
const catReorderBusy = ref(false);

function clearCategoryReorder() {
  const session = categoryReorder;
  categoryReorder = null;
  catDragOverId.value = null;
  catDragAfter.value = false;
  if (session) {
    try {
      if (session.source.hasPointerCapture(session.pointerId)) session.source.releasePointerCapture(session.pointerId);
    } catch {
      // 行节点因刷新被替换时捕获已随节点释放。
    }
  }
}

function startCategoryReorder(cat: CategoryDto, event: PointerEvent) {
  if (!event.isPrimary || event.button !== 0 || catReorderBusy.value || bulkBusy.value || categoryReorder) return;
  if (!(event.currentTarget instanceof HTMLElement)) return;
  event.preventDefault();
  event.stopPropagation();
  categoryReorder = {
    pointerId: event.pointerId,
    sourceId: cat.id,
    startX: event.clientX,
    startY: event.clientY,
    active: false,
    targetId: null,
    placeAfter: false,
    source: event.currentTarget,
  };
  try {
    event.currentTarget.setPointerCapture(event.pointerId);
  } catch {
    // 无捕获时仍可通过窗口监听完成排序。
  }
}

/** 仅按当前指针位置计算放置目标；不安排下一轮拖动收尾，pointerup 与 pointermove 共用。 */
function updateCategoryReorderTarget(session: CategoryReorderSession, event: PointerEvent) {
  event.preventDefault();
  const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-category-row-id]");
  const targetId = Number(row?.dataset.categoryRowId);
  if (!row || !Number.isInteger(targetId) || !categories.value.some((cat) => cat.id === targetId)) {
    session.targetId = null;
    catDragOverId.value = null;
    catDragAfter.value = false;
    return;
  }
  const placeAfter = event.clientY >= row.getBoundingClientRect().top + row.getBoundingClientRect().height / 2;
  session.targetId = targetId;
  session.placeAfter = placeAfter;
  catDragOverId.value = targetId === session.sourceId ? null : targetId;
  catDragAfter.value = placeAfter;
}

function updateCategoryReorder(event: PointerEvent) {
  const session = categoryReorder;
  if (!session || event.pointerId !== session.pointerId) return;
  if (!session.active) {
    // 鼠标已松开但 pointerup 丢失（例如在窗口外释放）：收尾一次，绝不在收尾里递归调用自己。
    if (event.pointerType === "mouse" && (event.buttons & 1) === 0) {
      void finishCategoryReorder(event);
      return;
    }
    if (Math.hypot(event.clientX - session.startX, event.clientY - session.startY) < DRAG_THRESHOLD_PX) return;
    session.active = true;
  }
  updateCategoryReorderTarget(session, event);
}

async function finishCategoryReorder(event: PointerEvent) {
  const session = categoryReorder;
  if (!session || event.pointerId !== session.pointerId) return;
  // pointerup 的 MouseEvent.buttons 恒为 0；这里直接按释放坐标定目标，不能走会再次收尾的 move 分支。
  if (session.active) updateCategoryReorderTarget(session, event);
  const active = session.active;
  const sourceId = session.sourceId;
  const targetId = session.targetId;
  const placeAfter = session.placeAfter;
  clearCategoryReorder();
  if (!active || targetId === null || targetId === sourceId || catReorderBusy.value) return;
  const currentIds = categories.value.map((cat) => cat.id);
  const order = reorderCategoryIds(currentIds, sourceId, targetId, placeAfter);
  if (order.every((id, index) => id === currentIds[index])) return;
  catReorderBusy.value = true;
  try {
    categories.value = await reorderCategories(order);
    pushToast("分类顺序已保存", "success");
  } catch (e) {
    pushToast(`调整分类顺序失败：${errorMessage(e)}`, "error");
    try {
      categories.value = await listCategories();
    } catch {
      // 保留原始错误提示；下次 refreshAll 会再次以数据库顺序校准。
    }
  } finally {
    catReorderBusy.value = false;
  }
}

// ---------------------------------------------------------------------------
// Mutations: batch / trash / category / tag
// ---------------------------------------------------------------------------
const bulkBusy = ref(false);

async function moveStickersToCategory(ids: number[], cat: CategoryDto) {
  if (bulkBusy.value || ids.length === 0) return;
  bulkBusy.value = true;
  try {
    // v7：拖到分类 / 批量归类是「添加归属」，不会把表情从其它分类移出（同一张图可同时属于多个分类）。
    const affected = await batchUpdateStickers({ ids, categoryIds: [cat.id] });
    pushToast(`已将 ${affected} 张表情添加到「${cat.name}」`, "success");
    await refreshAll();
  } catch (e) {
    pushToast(`添加到「${cat.name}」失败：${errorMessage(e)}`, "error");
  } finally {
    bulkBusy.value = false;
  }
}

async function batchMove(catId: number) {
  const cat = categories.value.find((c) => c.id === catId);
  if (!cat) return;
  await moveStickersToCategory([...selectedIds.value], cat);
}

async function batchTag(kind: "add" | "remove", tagId: number) {
  const ids = [...selectedIds.value];
  const tag = tags.value.find((t) => t.id === tagId);
  if (bulkBusy.value || ids.length === 0 || !tag) return;
  bulkBusy.value = true;
  try {
    const input: BatchUpdateInput = kind === "add" ? { ids, addTagIds: [tagId] } : { ids, removeTagIds: [tagId] };
    const affected = await batchUpdateStickers(input);
    pushToast(kind === "add" ? `已为 ${affected} 张表情添加标签「${tag.name}」` : `已从 ${affected} 张表情移除标签「${tag.name}」`, "success");
    await refreshAll();
  } catch (e) {
    pushToast(`${kind === "add" ? "添加" : "移除"}标签失败：${errorMessage(e)}`, "error");
  } finally {
    bulkBusy.value = false;
  }
}

const removableTags = computed<TagDto[]>(() => {
  if (selectedIds.value.length === 0) return [];
  const ids = new Set(selectedIds.value);
  const present = new Set<number>();
  for (const it of items.value) {
    if (ids.has(it.id)) for (const t of it.tags) present.add(t.id);
  }
  return tags.value.filter((t) => present.has(t.id));
});

function onBatchMoveSelect(event: Event) {
  const el = event.target as HTMLSelectElement;
  const raw = el.value;
  el.value = "";
  if (!raw) return;
  void batchMove(Number(raw));
}
function onBatchTagSelect(kind: "add" | "remove", event: Event) {
  const el = event.target as HTMLSelectElement;
  const raw = el.value;
  el.value = "";
  if (!raw) return;
  void batchTag(kind, Number(raw));
}

async function softDeleteStickers(ids: number[]) {
  if (bulkBusy.value || ids.length === 0) return;
  bulkBusy.value = true;
  try {
    const res = await deleteStickers(ids, false);
    if (res.errors.length > 0) {
      pushToast(`已移入回收站 ${res.deleted} 张，${res.errors.length} 张失败：${res.errors[0]?.message ?? "未知错误"}`, "error");
    } else {
      pushToast(`已将 ${res.deleted} 张表情移入回收站`, "success");
    }
    selectedIds.value = selectedIds.value.filter((id) => !ids.includes(id));
    lastClickedIndex = null;
    await refreshAll();
  } catch (e) {
    pushToast(`移入回收站失败：${errorMessage(e)}`, "error");
  } finally {
    bulkBusy.value = false;
  }
}

async function restoreStickerIds(ids: number[]) {
  if (bulkBusy.value || ids.length === 0) return;
  bulkBusy.value = true;
  try {
    const restored = await restoreStickers(ids);
    pushToast(restored > 0 ? `已恢复 ${restored} 张表情` : "没有可恢复的表情", restored > 0 ? "success" : "info");
    selectedIds.value = selectedIds.value.filter((id) => !ids.includes(id));
    lastClickedIndex = null;
    await refreshAll();
  } catch (e) {
    pushToast(`恢复失败：${errorMessage(e)}`, "error");
  } finally {
    bulkBusy.value = false;
  }
}

const confirmDialog = ref<ConfirmState | null>(null);
const confirmBusy = ref(false);

function cancelConfirm() {
  if (confirmBusy.value) return;
  confirmDialog.value = null;
}

async function runConfirm() {
  const current = confirmDialog.value;
  if (!current || confirmBusy.value) return;
  confirmBusy.value = true;
  try {
    await current.action();
  } catch (e) {
    pushToast(errorMessage(e), "error");
  } finally {
    confirmBusy.value = false;
  }
}

function askPermanentDelete(ids: number[], message: string) {
  confirmDialog.value = {
    title: "彻底删除表情",
    message,
    detail: "此操作不可恢复：将同时永久删除原图文件、缩略图与数据库记录。",
    confirmLabel: "彻底删除",
    tone: "danger",
    action: async () => {
      bulkBusy.value = true;
      try {
        const res = await deleteStickers(ids, true);
        if (res.errors.length > 0) {
          pushToast(`已彻底删除 ${res.deleted} 张，${res.errors.length} 张失败：${res.errors[0]?.message ?? "未知错误"}`, "error");
        } else {
          pushToast(`已彻底删除 ${res.deleted} 张表情`, "success");
        }
        selectedIds.value = selectedIds.value.filter((id) => !ids.includes(id));
        lastClickedIndex = null;
        confirmDialog.value = null;
        await refreshAll();
      } finally {
        bulkBusy.value = false;
      }
    },
  };
}

async function collectTrashedIds(): Promise<number[]> {
  const all: number[] = [];
  const limit = 200;
  let offset = 0;
  for (let guard = 0; guard < 500; guard += 1) {
    const res = await searchStickers({ smartView: "trashed", sort: "default", limit, offset });
    for (const it of res.items) all.push(it.id);
    offset += res.items.length;
    if (res.items.length === 0 || offset >= res.total) break;
  }
  return Array.from(new Set(all));
}

function askClearTrash() {
  confirmDialog.value = {
    title: "清空回收站",
    message: "确定清空回收站中的全部表情吗？",
    detail: "此操作不可恢复：回收站内所有表情的原图文件、缩略图与数据库记录都会被永久删除。",
    confirmLabel: "永久清空回收站",
    tone: "danger",
    action: async () => {
      bulkBusy.value = true;
      try {
        const ids = await collectTrashedIds();
        if (ids.length === 0) {
          pushToast("回收站已经是空的", "info");
          confirmDialog.value = null;
          return;
        }
        let deleted = 0;
        let failed = 0;
        let firstError = "";
        for (let i = 0; i < ids.length; i += 100) {
          const chunk = ids.slice(i, i + 100);
          const res = await deleteStickers(chunk, true);
          deleted += res.deleted;
          failed += res.errors.length;
          if (!firstError && res.errors[0]) firstError = res.errors[0].message;
        }
        if (failed > 0) pushToast(`已彻底删除 ${deleted} 张，${failed} 张失败：${firstError}`, "error");
        else pushToast(`已清空回收站，彻底删除 ${deleted} 张表情`, "success");
        clearSelection();
        detail.value = null;
        detailId.value = null;
        confirmDialog.value = null;
        page.value = 0;
        await refreshAll({ keepDetail: true });
      } finally {
        bulkBusy.value = false;
      }
    },
  };
}

// Categories CRUD ------------------------------------------------------------
const catFormOpen = ref(false);
const catSaving = ref(false);
const catFormError = ref("");
const catForm = reactive({ mode: "add" as "add" | "edit", id: null as number | null, name: "", icon: "" });
const catNameInput = ref<HTMLInputElement | null>(null);
const catIconInput = ref<HTMLInputElement | null>(null);

function startAddCategory() {
  catForm.mode = "add";
  catForm.id = null;
  catForm.name = "";
  catForm.icon = "";
  catFormError.value = "";
  catFormOpen.value = true;
  void nextTick(() => catNameInput.value?.focus());
}
function startEditCategory(cat: CategoryDto, focusField: "name" | "icon" = "name") {
  catForm.mode = "edit";
  catForm.id = cat.id;
  catForm.name = cat.name;
  catForm.icon = cat.icon ?? "";
  catFormError.value = "";
  catFormOpen.value = true;
  void nextTick(() => (focusField === "icon" ? catIconInput.value : catNameInput.value)?.focus());
}
function cancelCategoryForm() {
  if (catSaving.value) return;
  catFormOpen.value = false;
  catFormError.value = "";
}
async function submitCategoryForm() {
  if (catSaving.value) return;
  const name = catForm.name.trim();
  if (!name) {
    catFormError.value = "请输入分类名称";
    return;
  }
  catSaving.value = true;
  catFormError.value = "";
  try {
    const wasEdit = catForm.mode === "edit";
    const saved = await upsertCategory({ id: wasEdit ? catForm.id : null, name, icon: catForm.icon.trim() || null });
    catFormOpen.value = false;
    pushToast(wasEdit ? "分类已更新" : `已添加分类「${saved?.name ?? name}」`, "success");
    await refreshAll({ keepDetail: true });
  } catch (e) {
    catFormError.value = errorMessage(e);
  } finally {
    catSaving.value = false;
  }
}
const deleteCatDialog = ref<{ cat: CategoryDto; mode: DeleteCategoryMode; targetId: number | null; saving: boolean; error: string } | null>(null);
const deleteCatTargets = computed(() => categories.value.filter((c) => c.id !== deleteCatDialog.value?.cat.id));
const deleteCatCanConfirm = computed(() => {
  const d = deleteCatDialog.value;
  if (!d || d.saving) return false;
  if (d.mode === "migrate") return d.targetId !== null && deleteCatTargets.value.some((c) => c.id === d.targetId);
  return true;
});
function askDeleteCategory(cat: CategoryDto) {
  if (deleteCatDialog.value?.saving) return;
  // v7：任何分类（包括旧版兜底「未分类」改名后的历史分类）都可删除；非空时必须由用户明确选择去向。
  deleteCatDialog.value = { cat, mode: "uncategorize", targetId: null, saving: false, error: "" };
}
function closeDeleteCatDialog() {
  if (deleteCatDialog.value?.saving) return;
  deleteCatDialog.value = null;
}
async function confirmDeleteCategory() {
  const d = deleteCatDialog.value;
  if (!d || d.saving) return;
  if (d.mode === "migrate") {
    if (d.targetId === null) {
      d.error = "请选择要迁移到的目标分类";
      return;
    }
    if (!deleteCatTargets.value.some((c) => c.id === d.targetId)) {
      d.error = "目标分类已不可用，请重新选择";
      return;
    }
  }
  d.saving = true;
  d.error = "";
  try {
    const cat = d.cat;
    const targetId = d.mode === "migrate" ? d.targetId : null;
    const targetName = targetId !== null ? deleteCatTargets.value.find((c) => c.id === targetId)?.name ?? "" : "";
    const res = await deleteCategory(cat.id, d.mode, targetId);
    const wasCurrentCategory = categoryId.value === cat.id;
    if (wasCurrentCategory) {
      categoryId.value = null;
      smartView.value = "all";
      uncategorizedOnly.value = false;
      page.value = 0;
    }
    if (mainBrowseHydrated) {
      // 分类 ID 已不存在：移除它的页码键；当前若停在该分类则回退「全部」第 1 页。
      const pages = { ...mainBrowseState.value.pagesByView };
      delete pages[browseKeyFor("all", cat.id)];
      let next: BrowseState = { ...mainBrowseState.value, pagesByView: pages };
      if (wasCurrentCategory) {
        next = touchBrowsePage(withBrowseLocation(next, "all", null), "smart:all", 1);
      }
      mainBrowseState.value = next;
      scheduleMainBrowseSave();
    }
    if (importTarget.value === cat.id) importTarget.value = null;
    if (catFormOpen.value && catForm.id === cat.id) catFormOpen.value = false;
    // 详情与未保存的编辑表单里也同步剔除已删除的分类，避免残留幽灵 id。
    if (detail.value && (detail.value.categoryIds ?? []).includes(cat.id)) {
      const keptIds: number[] = [];
      const keptNames: string[] = [];
      (detail.value.categoryIds ?? []).forEach((id, index) => {
        if (id !== cat.id) {
          keptIds.push(id);
          keptNames.push(detail.value?.categoryNames?.[index] ?? "");
        }
      });
      detail.value = { ...detail.value, categoryIds: keptIds, categoryNames: keptNames, categoryId: keptIds[0] ?? null, categoryName: keptNames[0] || "无分类" };
    }
    if (form.categoryIds.includes(cat.id)) {
      form.categoryIds = form.categoryIds.filter((id) => id !== cat.id);
    }
    deleteCatDialog.value = null;
    const removed = `已删除分类「${cat.name}」`;
    let toast = removed;
    if (d.mode === "migrate" && res.movedStickers > 0) toast = `${removed}，${res.movedStickers} 张表情已迁移到「${targetName}」`;
    else if (d.mode === "uncategorize" && res.affectedStickers > 0) toast = `${removed}，${res.affectedStickers} 张表情已取消分类并保留在主库`;
    else if (d.mode === "trash" && res.trashedStickers > 0) toast = `${removed}，${res.trashedStickers} 张表情已移入回收站`;
    pushToast(toast, "success");
    await refreshAll();
  } catch (e) {
    if (deleteCatDialog.value) {
      deleteCatDialog.value.error = errorMessage(e);
      deleteCatDialog.value.saving = false;
    }
  }
}



// 分类右键 / 「更多」菜单 -----------------------------------------------------
interface CategoryMenuState {
  categoryId: number;
  x: number;
  y: number;
}
const categoryMenu = ref<CategoryMenuState | null>(null);
const categoryMenuRef = ref<HTMLElement | null>(null);
let categoryMenuTrigger: HTMLElement | null = null;
const categoryMenuCategory = computed(() => {
  const current = categoryMenu.value;
  return current ? categories.value.find((category) => category.id === current.categoryId) ?? null : null;
});
const categoryMenuCapabilities = computed(() => categoryActionCapabilities(categoryMenuCategory.value, catReorderBusy.value || bulkBusy.value));
const categoryMenuStyle = computed(() => ({ left: (categoryMenu.value?.x ?? 0) + "px", top: (categoryMenu.value?.y ?? 0) + "px" }));

function closeCategoryMenu(restoreFocus = false) {
  const trigger = categoryMenuTrigger;
  categoryMenu.value = null;
  categoryMenuTrigger = null;
  if (restoreFocus) {
    void nextTick(() => {
      if (trigger?.isConnected) trigger.focus({ preventScroll: true });
    });
  }
}
function openCategoryMenu(cat: CategoryDto, event: MouseEvent) {
  event.preventDefault();
  event.stopPropagation();
  const trigger = event.currentTarget instanceof HTMLElement ? event.currentTarget : null;
  const triggerRect = trigger?.getBoundingClientRect();
  // 键盘触发的 click 没有鼠标坐标，贴着触发按钮展开；鼠标右键/点击则跟随指针。
  const keyboardTriggered = event.type === "click" && event.detail === 0 && triggerRect !== undefined;
  const rawX = keyboardTriggered ? triggerRect.right : event.clientX;
  const rawY = keyboardTriggered ? triggerRect.bottom + 4 : event.clientY;
  categoryMenuTrigger = trigger;
  categoryMenu.value = { categoryId: cat.id, x: rawX, y: rawY };
  void nextTick(() => {
    const current = categoryMenu.value;
    const menu = categoryMenuRef.value;
    if (!current || !menu) return;
    const bounds = menu.getBoundingClientRect();
    categoryMenu.value = { ...current, ...clampFloatingMenuPosition(current.x, current.y, bounds.width, bounds.height, window.innerWidth, window.innerHeight) };
    menu.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])')?.focus({ preventScroll: true });
  });
}
function onCategoryMenuPointerDown(event: PointerEvent) {
  if (!categoryMenu.value) return;
  const menu = categoryMenuRef.value;
  if (menu && event.target instanceof Node && menu.contains(event.target)) return;
  closeCategoryMenu();
}
function onCategoryMenuViewportChange() {
  if (categoryMenu.value) closeCategoryMenu();
}
function onCategoryMenuKeydown(event: KeyboardEvent) {
  if (event.key === "Tab") {
    closeCategoryMenu();
    return;
  }
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
  const menu = categoryMenuRef.value;
  if (!menu) return;
  const entries = Array.from(menu.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])'));
  if (entries.length === 0) return;
  event.preventDefault();
  event.stopPropagation();
  const index = entries.indexOf(document.activeElement as HTMLElement);
  let next = 0;
  if (event.key === "ArrowDown") next = index < 0 ? 0 : (index + 1) % entries.length;
  else if (event.key === "ArrowUp") next = index < 0 ? entries.length - 1 : (index - 1 + entries.length) % entries.length;
  else if (event.key === "End") next = entries.length - 1;
  entries[next].focus({ preventScroll: true });
}
function editCategoryFromMenu(field: "name" | "icon") {
  const cat = categoryMenuCategory.value;
  if (!cat || !categoryMenuCapabilities.value.canEdit) return;
  closeCategoryMenu();
  startEditCategory(cat, field);
}
function requestDeleteCategoryFromMenu() {
  const cat = categoryMenuCategory.value;
  if (!cat || !categoryMenuCapabilities.value.canDelete) return;
  closeCategoryMenu();
  askDeleteCategory(cat);
}
function exportCategoryFromMenu() {
  const cat = categoryMenuCategory.value;
  if (!cat || !categoryMenuCapabilities.value.canEdit) return;
  openExportDialog("category", { categoryId: cat.id, stickerIds: [] });
}
watch(categories, () => {
  const current = categoryMenu.value;
  if (current && !categories.value.some((category) => category.id === current.categoryId)) closeCategoryMenu();
});

// Tags CRUD -----------------------------------------------------------------
const tagFormOpen = ref(false);
const tagSaving = ref(false);
const tagFormError = ref("");
const tagForm = reactive({ mode: "add" as "add" | "edit", id: null as number | null, name: "", color: "#818cf8" });
const tagNameInput = ref<HTMLInputElement | null>(null);

function normalizeHex(color: string | null | undefined, fallback = "#818cf8"): string {
  if (!color) return fallback;
  const c = color.trim();
  if (/^#[0-9a-fA-F]{6}$/.test(c)) return c.toLowerCase();
  if (/^#[0-9a-fA-F]{3}$/.test(c)) return `#${c[1]}${c[1]}${c[2]}${c[2]}${c[3]}${c[3]}`.toLowerCase();
  return fallback;
}
function startAddTag() {
  tagForm.mode = "add";
  tagForm.id = null;
  tagForm.name = "";
  tagForm.color = "#818cf8";
  tagFormError.value = "";
  tagFormOpen.value = true;
  void nextTick(() => tagNameInput.value?.focus());
}
function startEditTag(tag: TagDto) {
  tagForm.mode = "edit";
  tagForm.id = tag.id;
  tagForm.name = tag.name;
  tagForm.color = normalizeHex(tag.color);
  tagFormError.value = "";
  tagFormOpen.value = true;
  void nextTick(() => tagNameInput.value?.focus());
}
function cancelTagForm() {
  if (tagSaving.value) return;
  tagFormOpen.value = false;
  tagFormError.value = "";
}
async function submitTagForm() {
  if (tagSaving.value) return;
  const name = tagForm.name.trim();
  if (!name) {
    tagFormError.value = "请输入标签名称";
    return;
  }
  tagSaving.value = true;
  tagFormError.value = "";
  try {
    const wasEdit = tagForm.mode === "edit";
    const saved = await upsertTag({ id: wasEdit ? tagForm.id : null, name, color: normalizeHex(tagForm.color) });
    tagFormOpen.value = false;
    pushToast(wasEdit ? "标签已更新" : `已添加标签「${saved?.name ?? name}」`, "success");
    await refreshAll({ keepDetail: true });
  } catch (e) {
    tagFormError.value = errorMessage(e);
  } finally {
    tagSaving.value = false;
  }
}
function askDeleteTag(tag: TagDto) {
  confirmDialog.value = {
    title: "删除标签",
    message: `确定删除标签「${tag.name}」吗？`,
    detail: `该标签会从 ${tag.count} 张表情上移除，表情本身不会被删除。`,
    confirmLabel: "删除标签",
    tone: "danger",
    action: async () => {
      await deleteTag(tag.id);
      selectedTagIds.value = selectedTagIds.value.filter((id) => id !== tag.id);
      if (tagFormOpen.value && tagForm.id === tag.id) tagFormOpen.value = false;
      form.tagIds = form.tagIds.filter((id) => id !== tag.id);
      if (detail.value) {
        detail.value = { ...detail.value, tags: detail.value.tags.filter((t) => t.id !== tag.id) };
      }
      confirmDialog.value = null;
      pushToast(`已删除标签「${tag.name}」`, "success");
      await refreshAll();
    },
  };
}

// ---------------------------------------------------------------------------
// Inspector / detail editing
// ---------------------------------------------------------------------------
const detail = ref<StickerDto | null>(null);
const detailId = ref<number | null>(null);
const detailLoading = ref(false);
const detailError = ref("");
const saving = ref(false);
const quickBusy = ref(false);
const previewFailed = ref(false);
let detailSeq = 0;

const form = reactive({
  name: "",
  aliases: "",
  // v7：一张表情可同时属于多个分类；空数组 = 无分类。
  categoryIds: [] as number[],
  tagIds: [] as number[],
});

function sameIdSet(a: number[], b: number[]): boolean {
  if (a.length !== b.length) return false;
  const sa = [...a].sort((x, y) => x - y);
  const sb = [...b].sort((x, y) => x - y);
  return sa.every((v, i) => v === sb[i]);
}

function applyForm(d: StickerDto) {
  form.name = d.name ?? "";
  form.aliases = d.aliases ?? "";
  form.categoryIds = [...(d.categoryIds ?? (d.categoryId != null ? [d.categoryId] : []))];
  form.tagIds = d.tags.map((t) => t.id);
}

const formDirty = computed(() => {
  const d = detail.value;
  if (!d) return false;
  const savedAliases = d.aliases ?? "";
  return (
    form.name !== (d.name ?? "") ||
    form.aliases !== savedAliases ||
    !sameIdSet(form.categoryIds, d.categoryIds ?? (d.categoryId != null ? [d.categoryId] : [])) ||
    !sameIdSet(form.tagIds, d.tags.map((t) => t.id))
  );
});

const inspectorTags = computed<TagDto[]>(() => {
  const map = new Map<number, TagDto>();
  for (const t of tags.value) map.set(t.id, t);
  if (detail.value) {
    for (const t of detail.value.tags) {
      if (!map.has(t.id)) map.set(t.id, t);
    }
  }
  return [...map.values()];
});

async function syncDetail(id: number) {
  const seq = ++detailSeq;
  if (detailId.value !== id) {
    detail.value = null;
    detailId.value = null;
  }
  detailLoading.value = true;
  detailError.value = "";
  try {
    const res = await getStickerDetail(id);
    if (seq !== detailSeq || disposed) return;
    if (!selectedIds.value.includes(id)) return;
    detail.value = res;
    detailId.value = id;
    applyForm(res);
  } catch (e) {
    if (seq !== detailSeq) return;
    detailError.value = errorMessage(e);
  } finally {
    if (seq === detailSeq) detailLoading.value = false;
  }
}

watch(singleId, (id) => {
  if (id === null) {
    detailSeq += 1;
    detailLoading.value = false;
    detailError.value = "";
    detail.value = null;
    detailId.value = null;
    return;
  }
  if (detailId.value !== id) {
    // 切换选中时立即丢弃上一条详情，避免加载期间展示或误操作上一张表情。
    detailSeq += 1;
    detail.value = null;
    detailId.value = null;
    detailError.value = "";
    void syncDetail(id);
  }
});

watch(
  () => (detail.value ? `${detail.value.id}-${detail.value.updatedAt}` : ""),
  () => {
    previewFailed.value = false;
  },
);

function resetForm() {
  if (detail.value) applyForm(detail.value);
}

function toggleFormTag(id: number) {
  form.tagIds = form.tagIds.includes(id) ? form.tagIds.filter((x) => x !== id) : [...form.tagIds, id];
}
function toggleFormCategory(id: number) {
  if (saving.value) return;
  form.categoryIds = form.categoryIds.includes(id) ? form.categoryIds.filter((x) => x !== id) : [...form.categoryIds, id];
}

async function saveDetail() {
  const d = detail.value;
  if (!d || saving.value || !formDirty.value) return;
  const targetId = d.id;
  saving.value = true;
  try {
    const input: UpdateStickerInput = {
      id: targetId,
      name: form.name.trim(),
      aliases: form.aliases.trim(),
      categoryIds: [...form.categoryIds],
      tagIds: [...form.tagIds],
    };
    const updated = await updateSticker(input);
    if (detail.value && detail.value.id === targetId && selectedIds.value.includes(targetId)) {
      detail.value = updated;
      detailId.value = updated.id;
      applyForm(updated);
    }
    pushToast("已保存修改", "success");
    await refreshAll({ keepDetail: true });
  } catch (e) {
    pushToast(`保存失败：${errorMessage(e)}`, "error");
  } finally {
    saving.value = false;
  }
}

async function togglePinned() {
  const d = detail.value;
  if (!d || quickBusy.value) return;
  quickBusy.value = true;
  try {
    const updated = await updateSticker({ id: d.id, isPinned: !d.isPinned });
    if (detail.value && detail.value.id === updated.id) {
      detail.value = { ...updated, name: detail.value.name, aliases: detail.value.aliases, categoryIds: detail.value.categoryIds, categoryNames: detail.value.categoryNames, tags: detail.value.tags };
    }
    pushToast(updated.isPinned ? "已置顶" : "已取消置顶", "success");
    await refreshAll({ keepDetail: true });
  } catch (e) {
    pushToast(`操作失败：${errorMessage(e)}`, "error");
  } finally {
    quickBusy.value = false;
  }
}

async function toggleFavorite() {
  const d = detail.value;
  if (!d || quickBusy.value) return;
  quickBusy.value = true;
  try {
    const updated = await updateSticker({ id: d.id, isFavorite: !d.isFavorite });
    if (detail.value && detail.value.id === updated.id) {
      detail.value = { ...updated, name: detail.value.name, aliases: detail.value.aliases, categoryIds: detail.value.categoryIds, categoryNames: detail.value.categoryNames, tags: detail.value.tags };
    }
    pushToast(updated.isFavorite ? "已收藏" : "已取消收藏", "success");
    await refreshAll({ keepDetail: true });
  } catch (e) {
    pushToast(`操作失败：${errorMessage(e)}`, "error");
  } finally {
    quickBusy.value = false;
  }
}

async function revealDetail() {
  const d = detail.value;
  if (!d) return;
  try {
    await revealInExplorer(d.id);
    pushToast("已在资源管理器中定位原图", "info");
  } catch (e) {
    pushToast(`无法打开资源管理器：${errorMessage(e)}`, "error");
  }
}

async function copyDetail() {
  const d = detail.value;
  if (!d) return;
  try {
    await copyStickerToClipboard(d.id);
    pushToast("已复制原图到剪贴板", "success");
  } catch (e) {
    pushToast(`复制原图失败：${errorMessage(e)}`, "error");
  }
}

// Live pinyin preview ---------------------------------------------------------
const pinyinPreview = ref<PinyinPreview | null>(null);
const pinyinLoading = ref(false);
const pinyinError = ref("");
let pinyinTimer: number | undefined;
let pinyinSeq = 0;

const previewText = computed(() => {
  const parts = [form.name, ...form.aliases.split(/[\s,，、;；|/]+/)]
    .map((s) => s.trim())
    .filter(Boolean);
  return parts.join(" ");
});

watch(
  previewText,
  (text) => {
    if (pinyinTimer !== undefined) {
      window.clearTimeout(pinyinTimer);
      pinyinTimer = undefined;
    }
    pinyinError.value = "";
    if (!text) {
      pinyinSeq += 1;
      pinyinPreview.value = null;
      pinyinLoading.value = false;
      return;
    }
    pinyinLoading.value = true;
    pinyinTimer = window.setTimeout(() => {
      pinyinTimer = undefined;
      const seq = ++pinyinSeq;
      previewPinyin(text)
        .then((res) => {
          if (seq !== pinyinSeq || disposed) return;
          pinyinPreview.value = res;
          pinyinError.value = "";
        })
        .catch((e: unknown) => {
          if (seq !== pinyinSeq || disposed) return;
          pinyinPreview.value = null;
          pinyinError.value = errorMessage(e);
        })
        .finally(() => {
          if (seq === pinyinSeq) pinyinLoading.value = false;
        });
    }, 220);
  },
  { immediate: true },
);

// ---------------------------------------------------------------------------
// Filters / navigation
// ---------------------------------------------------------------------------
let searchTimer: number | undefined;
watch(query, (value) => {
  if (searchTimer !== undefined) window.clearTimeout(searchTimer);
  // 立即作废旧列表请求；搜索态与非搜索态各自维护页码，清空搜索时恢复当前视图记住的页。
  loadSeq++;
  clearSelection();
  if (value.trim().length > 0) {
    page.value = 0;
  } else {
    const saved = savedBrowsePage(mainBrowseState.value, browseKeyFor(smartView.value, categoryId.value));
    page.value = Math.max(0, saved - 1);
  }
  searchTimer = window.setTimeout(() => {
    searchTimer = undefined;
    if (disposed) return;
    void loadPage(page.value);
  }, 220);
});
watch([animatedOnly, formatFilter, sort, pageSize, uncategorizedOnly], () => {
  if (disposed) return;
  clearSelection();
  page.value = 0;
  markMainBrowse(0);
  void loadPage(0);
});

function showMainFirstPage() {
  clearSelection();
  page.value = 0;
  // 搜索态翻页只作用于搜索结果；非搜索态重置会把该视图的页码记忆更新为 1。
  markMainBrowse(0);
  void loadPage(0);
}

function selectSmartView(view: SmartView) {
  // 再点当前已选中的智能视图 = 快速回该视图首页；搜索时只回搜索结果首页，不改写记住的浏览页。
  if (isViewActive(view)) {
    // 在「全部」里点「仅看无分类」后再次点击侧栏「全部」= 取消该轻量筛选，回到完整全部视图。
    if (view === "all" && uncategorizedOnly.value) {
      uncategorizedOnly.value = false;
    } else {
      void goToPage(0);
    }
    return;
  }
  if (searchTimer !== undefined) {
    window.clearTimeout(searchTimer);
    searchTimer = undefined;
  }
  smartView.value = view;
  categoryId.value = null;
  uncategorizedOnly.value = false;
  selectedTagIds.value = [];
  clearSelection();
  const target = isSearching.value ? 0 : Math.max(0, savedBrowsePage(mainBrowseState.value, browseKeyFor(view, null)) - 1);
  page.value = target;
  markMainBrowse(target);
  void loadPage(target);
}
function selectCategory(id: number) {
  if (isCategoryActive(id)) {
    void goToPage(0);
    return;
  }
  if (searchTimer !== undefined) {
    window.clearTimeout(searchTimer);
    searchTimer = undefined;
  }
  smartView.value = "all";
  categoryId.value = id;
  uncategorizedOnly.value = false;
  clearSelection();
  const target = isSearching.value ? 0 : Math.max(0, savedBrowsePage(mainBrowseState.value, browseKeyFor("all", id)) - 1);
  page.value = target;
  markMainBrowse(target);
  void loadPage(target);
}
function toggleTagFilter(id: number) {
  selectedTagIds.value = selectedTagIds.value.includes(id) ? selectedTagIds.value.filter((x) => x !== id) : [...selectedTagIds.value, id];
  showMainFirstPage();
}
function clearCategoryFilter() {
  categoryId.value = null;
  showMainFirstPage();
}
function clearTagFilter() {
  selectedTagIds.value = [];
  showMainFirstPage();
}
function resetAllFilters() {
  query.value = "";
  animatedOnly.value = false;
  formatFilter.value = "";
  sort.value = "default";
  selectedTagIds.value = [];
  categoryId.value = null;
  smartView.value = "all";
  uncategorizedOnly.value = false;
  showMainFirstPage();
}
function goToPage(next: number) {
  const clamped = Math.max(0, Math.min(totalPages.value - 1, next));
  if (!isSearching.value) markMainBrowse(clamped);
  if (clamped === page.value && !loadError.value) return;
  clearSelection();
  void loadPage(clamped);
}

const hasActiveFilters = computed(() => Boolean(query.value.trim() || animatedOnly.value || uncategorizedOnly.value || formatFilter.value || selectedTagIds.value.length > 0 || categoryId.value !== null));

const emptyState = computed<EmptyState>(() => {
  const q = query.value.trim();
  if (q) {
    return { icon: "search", title: `没有找到“${q}”`, hint: "换个关键词试试：名称、别名、拼音全拼或首字母（如 hj 找滑稽）、文件名或格式。", action: "clear-filters", actionLabel: "清除全部筛选" };
  }
  if (smartView.value === "trashed") {
    return { icon: "trash", title: "回收站是空的", hint: "移入回收站的表情会暂存在这里，可随时恢复；彻底删除后原图将无法找回。", action: null, actionLabel: "" };
  }
  if (animatedOnly.value || formatFilter.value) {
    return { icon: "image", title: "当前筛选条件下没有表情", hint: "试试关闭「仅动图」或切换格式筛选。", action: "clear-filters", actionLabel: "清除全部筛选" };
  }
  if (smartView.value === "all" && uncategorizedOnly.value) {
    return { icon: "inbox", title: "没有无分类的表情", hint: "所有表情都已归入分类。取消「仅看无分类」可查看全部表情。", action: "show-all", actionLabel: "查看全部表情" };
  }
  if (smartView.value === "all" && selectedTagIds.value.length > 0) {
    return { icon: "tag", title: "没有匹配所选标签的表情", hint: "减少选中的标签即可放宽条件，或清除标签筛选查看全部。", action: "clear-tags", actionLabel: "清除标签筛选" };
  }
  if (smartView.value === "all" && activeCategory.value) {
    return {
      icon: "folder",
      title: `「${activeCategory.value.name}」里还没有表情`,
      hint: "把表情卡片拖到左侧分类即可归入；也可以在右侧勾选分类，或选中后用下方批量栏添加分类。",
      action: "show-all",
      actionLabel: "查看全部表情",
    };
  }
  if (smartView.value === "favorite") {
    return { icon: "heart", title: "还没有收藏的表情", hint: "在右侧详情面板点击「收藏」，喜欢的表情会集中显示在这里。", action: "show-all", actionLabel: "去全部表情看看" };
  }
  if (smartView.value === "frequent") {
    return { icon: "flame", title: "还没有常用表情", hint: "在迷你窗口发送表情后，使用次数会累计在这里。", action: "show-all", actionLabel: "去全部表情看看" };
  }
  if (smartView.value === "recent") {
    return { icon: "clock", title: "还没有最近使用的表情", hint: "发送过的表情会按最近使用时间排在这里。", action: "show-all", actionLabel: "去全部表情看看" };
  }
  if (stats.value && stats.value.total > 0) {
    return { icon: "trash", title: "这里暂时没有可显示的表情", hint: "表情可能都在回收站中，可以到回收站恢复，或导入新的表情。", action: "show-all", actionLabel: "刷新列表" };
  }
  return { icon: "sparkles", title: "表情库还是空的", hint: "导入图片、整个文件夹，或者试试从本机 QQ 缓存同步收藏/漫游表情。", action: "primary-import", actionLabel: "导入图片" };
});

function handleEmptyAction(action: string | null) {
  if (!action) return;
  if (action === "primary-import") {
    void chooseFiles();
    return;
  }
  if (action === "clear-tags") {
    clearTagFilter();
    return;
  }
  if (action === "show-all") {
    selectSmartView("all");
    return;
  }
  resetAllFilters();
}

// ---------------------------------------------------------------------------
// Import pipeline (files / folder / clipboard / drag-drop) with queue + progress
// ---------------------------------------------------------------------------
const pendingImports = ref(0);
const importing = ref(false);
const importProgress = ref<ImportProgress | null>(null);
const report = ref<ImportReport | null>(null);
const reportTitle = ref("导入结果");
const importError = ref("");
const importTarget = ref<number | null>(null);
let activeImportOpId: string | null = null;
let importChain: Promise<void> = Promise.resolve();

const importBusy = computed(() => importing.value || pendingImports.value > 0);
const importCategoryOptions = computed(() => categories.value);
const importPercent = computed<number | null>(() => {
  const p = importProgress.value;
  if (!p) return null;
  if (p.total > 0) return Math.min(100, Math.round((p.scanned / p.total) * 100));
  if (p.phase === "done") return 100;
  return null;
});
const importPhaseLabel = computed(() => {
  const p = importProgress.value;
  if (!p) return "正在准备导入…";
  if (p.phase === "scanning") return "正在扫描文件…";
  if (p.phase === "progress") return "正在导入表情…";
  return "导入完成，正在汇总结果…";
});

function enqueueImport(task: ImportTask) {
  if (changingRoot.value) {
    pushToast("正在切换数据目录，暂时不能导入，请稍候再试。", "warning");
    return;
  }
  pendingImports.value += 1;
  importChain = importChain.then(async () => {
    const opId = newOperationId("import");
    activeImportOpId = opId;
    importing.value = true;
    importProgress.value = null;
    importError.value = "";
    report.value = null;
    reportTitle.value = task.title;
    try {
      const res = await task.run(opId);
      report.value = res;
      await refreshAll();
      // 先让目标视图拿到最新列表，再给出本次拖入的结果提示。
      task.onComplete?.(res);
    } catch (e) {
      const raw = errorMessage(e);
      importError.value = raw;
      pushToast(`导入失败：${raw}`, "error");
    } finally {
      if (activeImportOpId === opId) {
        activeImportOpId = null;
        importing.value = false;
        importProgress.value = null;
      }
      pendingImports.value = Math.max(0, pendingImports.value - 1);
    }
  });
}

async function chooseFiles() {
  if (changingRoot.value) return;
  try {
    const selected = await open({
      multiple: true,
      title: "选择要导入的表情图片（可多选，非图片文件会被自动过滤）",
    });
    const paths = Array.isArray(selected) ? selected.filter((p): p is string => typeof p === "string") : typeof selected === "string" ? [selected] : [];
    if (paths.length === 0) return;
    const target = importTarget.value ?? null;
    enqueueImport({ title: "导入图片文件", run: () => importFiles(paths, target, "manual") });
  } catch (e) {
    pushToast(`打开文件选择框失败：${errorMessage(e)}`, "error");
  }
}

async function chooseFolder() {
  if (changingRoot.value) return;
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择要导入的表情文件夹（自动递归扫描并过滤过小文件）",
    });
    if (typeof selected !== "string" || !selected) return;
    const target = categoryId.value !== null ? categoryId.value : importTarget.value ?? null;
    enqueueImport({
      title: "导入文件夹",
      run: (opId) => importFolder(selected, target, 1, 32, opId),
    });
  } catch (e) {
    pushToast(`打开文件夹选择框失败：${errorMessage(e)}`, "error");
  }
}

function onWindowKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape" && categoryMenu.value) {
    event.preventDefault();
    event.stopPropagation();
    closeCategoryMenu(true);
    return;
  }
  // 「QQ 淘金池」激活时由 PoolView 接管快捷键（Ctrl+A 只选当前页池条目、Esc 清空池选择、框选取消）。
  if (qqPoolActive.value) return;
  if (event.key === "Escape" && marqueeSession) {
    event.preventDefault();
    event.stopPropagation();
    cancelMarquee(true);
    return;
  }
  if (event.key === "Escape" && categoryReorder) {
    event.preventDefault();
    event.stopPropagation();
    clearCategoryReorder();
    return;
  }
  if (event.key === "Escape" && cardDrag?.active) {
    event.preventDefault();
    event.stopPropagation();
    cancelCardDrag();
    return;
  }
  const modalOpen = rootDialog.value || confirmDialog.value || deleteCatDialog.value !== null || qqModalOpen.value || exportDialog.value !== null || backupDialogOpen.value || categoryMenu.value !== null;
  const target = event.target;
  const editableTarget = isEditableElement(target);
  const outsideGrid = !(target instanceof Node && mainRef.value?.contains(target));
  const reservedWidget = target instanceof HTMLElement && target.closest("select,[role=menu],[role=listbox]") !== null && outsideGrid;
  const reservedTarget = editableTarget || reservedWidget;
  const noModifiers = !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey;
  if (event.key === "Escape" && noModifiers && !modalOpen && !reservedTarget) {
    if (marqueeSession) {
      event.preventDefault();
      event.stopPropagation();
      cancelMarquee(true);
      return;
    }
    if (selectedIds.value.length > 0 || lastClickedIndex !== null) {
      event.preventDefault();
      event.stopPropagation();
      clearSelection();
    }
    return;
  }
  if (event.key === "Home" && noModifiers && !event.repeat && !modalOpen && !reservedTarget) {
    event.preventDefault();
    event.stopPropagation();
    void goToPage(0);
    return;
  }
  const mod = event.ctrlKey || event.metaKey;
  if (mod && !event.altKey && event.key.toLowerCase() === "a") {
    if (event.shiftKey || modalOpen || reservedTarget) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat || bulkBusy.value || loading.value || marqueeSession || cardDrag) return;
    // 只选中当前页已加载的表情，不跨页偷偷选中看不见的项目。
    selectedIds.value = items.value.map((item) => item.id);
    lastClickedIndex = null;
    return;
  }
  if (event.key === "Delete" && noModifiers) {
    if (modalOpen || reservedTarget || event.repeat || marqueeSession || cardDrag) return;
    if (bulkBusy.value || loading.value || selectedIds.value.length === 0) return;
    event.preventDefault();
    event.stopPropagation();
    const ids = [...selectedIds.value];
    if (smartView.value === "trashed") askPermanentDelete(ids, `彻底删除选中的 ${ids.length} 张表情？`);
    else void softDeleteStickers(ids);
  }
}

// ---------------------------------------------------------------------------
// QQ sync modal integration / data root migration (M1 preserved)
// ---------------------------------------------------------------------------
const qqModalOpen = ref(false);
const qqSyncing = ref(false);
const qqPoolActive = ref(false);
interface ExportDialogState {
  key: number;
  scope: ExportScope;
  categoryId: number | null;
  stickerIds: number[];
}
const exportDialog = ref<ExportDialogState | null>(null);
const backupDialogOpen = ref(false);
let exportDialogSeq = 0;
function openExportDialog(scope: ExportScope = "all", options: { categoryId?: number | null; stickerIds?: number[] } = {}) {
  closeCategoryMenu();
  const stickerIds = [...(options.stickerIds ?? selectedIds.value)];
  if (scope === "selected" && stickerIds.length === 0) {
    pushToast("请先选择要导出的表情。", "info");
    return;
  }
  const targetCategoryId = scope === "category" ? options.categoryId ?? null : null;
  if (scope === "category" && targetCategoryId === null) return;
  exportDialog.value = { key: ++exportDialogSeq, scope, categoryId: targetCategoryId, stickerIds: scope === "category" ? [] : stickerIds };
}
function openBackupDialog() {
  closeCategoryMenu();
  backupDialogOpen.value = true;
}
const poolPendingCount = ref<number | null>(null);
const poolRefreshKey = ref(0);
async function refreshPoolPending() {
  try {
    const page = await listCachePoolItems({ status: "pending", limit: 1 });
    poolPendingCount.value = page.summary.pending;
  } catch {
    // 淘金池计数读取失败不影响精选主库与 QQ 同步入口。
  }
}
function handleQqSynced() {
  void refreshAll({ keepDetail: true });
  poolRefreshKey.value += 1;
  void refreshPoolPending();
}
function handlePoolLibraryChanged() {
  void refreshAll({ keepDetail: true });
  void refreshPoolPending();
}

const rootDialog = ref(false);
const rootProbe = ref<DataRootProbe | null>(null);
const rootTargetPath = ref("");
const rootBusy = ref(false);
const changingRoot = ref(false);
const rootNotice = ref("");

const dataRootBusy = computed(() => changingRoot.value || importing.value || pendingImports.value > 0 || qqSyncing.value || saving.value || bulkBusy.value || confirmBusy.value || exportDialog.value !== null || backupDialogOpen.value);

async function chooseDataRoot() {
  if (dataRootBusy.value) {
    pushToast(importBusy.value ? "正在导入表情，请等导入完成后再更改数据目录。" : "当前有操作正在进行，请稍后再更改数据目录。", "warning");
    return;
  }
  rootBusy.value = true;
  rootNotice.value = "";
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择新的数据目录（空目录将迁移当前表情库，已有表情库则直接切换）",
    });
    if (typeof selected !== "string" || !selected) return;
    rootTargetPath.value = selected;
    rootProbe.value = await probeDataRoot(selected);
    rootDialog.value = true;
  } catch (e) {
    pushToast(`探测数据目录失败：${errorMessage(e)}`, "error");
  } finally {
    rootBusy.value = false;
  }
}

function closeRootDialog() {
  if (changingRoot.value) return;
  rootDialog.value = false;
  rootProbe.value = null;
  rootTargetPath.value = "";
}

async function confirmDataRootChange() {
  if (changingRoot.value || rootBusy.value) return;
  if (importing.value || pendingImports.value > 0 || qqSyncing.value) {
    pushToast("正在导入表情，请等导入完成后再更改数据目录。", "warning");
    return;
  }
  const target = rootProbe.value?.targetPath || rootTargetPath.value;
  if (!target) {
    pushToast("请先选择目标数据目录。", "warning");
    return;
  }
  changingRoot.value = true;
  try {
    const result = await changeDataRoot(target);
    rootDialog.value = false;
    rootProbe.value = null;
    rootTargetPath.value = "";
    rootNotice.value = result.message || "数据目录已更新。";
    report.value = null;
    importError.value = "";
    importProgress.value = null;
    clearSelection();
    await refreshAll({ keepDetail: true });
  } catch (e) {
    pushToast(`切换数据目录失败：${errorMessage(e)}`, "error");
  } finally {
    changingRoot.value = false;
  }
}

// ---------------------------------------------------------------------------
// External events (import progress, library changed, native drag-drop)
// ---------------------------------------------------------------------------
let libraryTimer: number | undefined;
function scheduleLibraryRefresh() {
  if (libraryTimer !== undefined) window.clearTimeout(libraryTimer);
  libraryTimer = window.setTimeout(() => {
    libraryTimer = undefined;
    if (!disposed) void refreshAll();
  }, 180);
}

function extractDropPaths(payload: DragDropEvent): string[] {
  if (payload.type !== "drop") return [];
  const raw: unknown = payload.paths;
  if (!Array.isArray(raw)) return [];
  return raw.filter((p): p is string => typeof p === "string" && p.trim().length > 0);
}

const dragging = ref(false);
const externalDropPlan = ref<DropPlan | null>(null);
const externalDropPointer = ref<{ x: number; y: number } | null>(null);

function externalViewContext(): DropViewContext {
  return {
    qqPoolActive: qqPoolActive.value,
    smartView: smartView.value,
    categoryId: categoryId.value,
    selectedTagIds: selectedTagIds.value,
    categories: categories.value,
    tags: tags.value,
  };
}

/** 用 WebView 物理坐标做 DOM 命中；只认显式的 data-external-drop-zone，命中侧栏项时优先于当前视图。 */
function resolveExternalDropPlanAt(position: { x: number; y: number } | null | undefined): DropPlan {
  const context = externalViewContext();
  if (!position || !Number.isFinite(position.x) || !Number.isFinite(position.y)) return resolveDropPlan(context, null);
  const scale = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
  let zone: HTMLElement | null = null;
  try {
    const element = document.elementFromPoint(position.x / scale, position.y / scale);
    zone = element?.closest<HTMLElement>("[data-external-drop-zone]") ?? null;
  } catch {
    zone = null;
  }
  if (!zone) return resolveDropPlan(context, null);
  const rawId = zone.dataset.externalDropId;
  const parsedId = rawId === undefined ? null : Number(rawId);
  const id = parsedId !== null && Number.isFinite(parsedId) ? parsedId : null;
  const hit = sidebarDropHitFromDataset(zone.dataset.externalDropZone, id, context.categories, context.tags);
  return resolveDropPlan(context, hit);
}

function clearExternalDragVisuals() {
  dragging.value = false;
  externalDropPlan.value = null;
  externalDropPointer.value = null;
}

function trackExternalDrop(position: { x: number; y: number } | null | undefined) {
  dragging.value = true;
  externalDropPlan.value = resolveExternalDropPlanAt(position);
  if (position && Number.isFinite(position.x) && Number.isFinite(position.y)) {
    const scale = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
    externalDropPointer.value = { x: position.x / scale, y: position.y / scale };
  } else {
    externalDropPointer.value = null;
  }
}

const externalDropCategoryId = computed<number | null>(() => {
  const plan = externalDropPlan.value;
  return dragging.value && plan?.source === "sidebar" && plan.kind === "category" ? plan.target.categoryId : null;
});
const externalDropTagId = computed<number | null>(() => {
  const plan = externalDropPlan.value;
  return dragging.value && plan?.source === "sidebar" && plan.kind === "tag" ? (plan.target.tagIds[0] ?? null) : null;
});
const externalFavoriteDropActive = computed(
  () => dragging.value && externalDropPlan.value?.source === "sidebar" && externalDropPlan.value.kind === "favorite",
);
const externalGridDropActive = computed(() => dragging.value && externalDropPlan.value?.source === "grid");
const externalDropHintData = computed(() => (externalDropPlan.value ? dropHint(externalDropPlan.value) : null));
const externalDropHintIcon = computed(() => {
  const plan = externalDropPlan.value;
  if (!plan) return "image";
  if (plan.fallback === "trash") return "restore";
  if (plan.fallback === "pool") return "sparkles";
  if (plan.kind === "category") return "folder";
  if (plan.kind === "tag") return "tag";
  if (plan.kind === "favorite") return "heart-filled";
  return "image";
});
const externalDropHintStyle = computed<Record<string, string>>(() => {
  const pointer = externalDropPointer.value;
  if (!pointer) return { left: "50%", top: "16px", transform: "translateX(-50%)" };
  const viewportWidth = window.innerWidth || 1280;
  const viewportHeight = window.innerHeight || 720;
  const left = Math.max(12, Math.min(pointer.x + 16, viewportWidth - 328));
  const top = Math.max(12, Math.min(pointer.y + 20, viewportHeight - 96));
  return { left: `${left}px`, top: `${top}px`, transform: "none" };
});
const unlisteners: UnlistenFn[] = [];

async function registerUnlisten(p: Promise<UnlistenFn>) {
  try {
    const unlisten = await p;
    if (disposed) unlisten();
    else unlisteners.push(unlisten);
  } catch (e) {
    pushToast(`注册事件监听失败：${errorMessage(e)}`, "error");
  }
}

onMounted(async () => {
  window.addEventListener("keydown", onWindowKeydown, true);
  window.addEventListener("pointermove", handleCardPointerMove, { passive: false });
  window.addEventListener("pointerup", handleCardPointerUp);
  window.addEventListener("pointercancel", handleCardPointerCancel);
  window.addEventListener("blur", handleWindowBlurForDrag);
  window.addEventListener("blur", handleMainBrowsePersistRequest);
  window.addEventListener("pagehide", handleMainBrowsePersistRequest);
  window.addEventListener("pointerdown", onCategoryMenuPointerDown, true);
  window.addEventListener("scroll", onCategoryMenuViewportChange, true);
  window.addEventListener("resize", onCategoryMenuViewportChange);
  window.addEventListener("blur", onCategoryMenuViewportChange);
  document.addEventListener("visibilitychange", handleMainVisibilityChange);
  await registerUnlisten(
    listen<ImportProgress>("import://progress", ({ payload }) => {
      if (disposed) return;
      if (!activeImportOpId || payload.operationId !== activeImportOpId) return;
      importProgress.value = payload;
    }),
  );
  await registerUnlisten(listen("library://changed", () => { if (!disposed) scheduleLibraryRefresh(); }));
  await registerUnlisten(
    getCurrentWebviewWindow().onDragDropEvent((event) => {
      if (disposed) return;
      const payload = event.payload;
      if (payload.type === "enter" || payload.type === "over") {
        trackExternalDrop(payload.position);
        return;
      }
      if (payload.type === "drop") {
        // 松手位置决定目标：先按落点定目标，再收起高亮，避免把队列目标和拖入后的新视图混在一起。
        const plan = resolveExternalDropPlanAt(payload.position);
        clearExternalDragVisuals();
        const paths = extractDropPaths(payload);
        if (paths.length === 0) {
          pushToast(DROP_GUIDANCE, "warning");
          return;
        }
        const uniquePaths = Array.from(new Set(paths));
        enqueueImport({
          title: "拖拽导入",
          run: () => importDroppedFiles(uniquePaths, plan.target),
          onComplete: (res) => {
            if (!isDropImportReport(res)) return;
            const feedback = summarizeDropResult(res, plan);
            pushToast(feedback.message, feedback.kind);
          },
        });
        return;
      }
      clearExternalDragVisuals();
    }),
  );
  await nextTick();
  observeMainGrid();
  // 先恢复主窗自己的视图/页码和布局，再加载列表；不读取或覆盖迷你窗的浏览状态。
  await hydrateMainBrowse();
  await loadMainLayoutPreferences();
  await refreshAll({ keepDetail: true });
  void refreshPoolPending();
});

onUnmounted(() => {
  void flushMainBrowse();
  disposed = true;
  clearExternalDragVisuals();
  clearCardDrag();
  cancelMarquee(false);
  clearCategoryReorder();
  closeCategoryMenu();
  window.removeEventListener("keydown", onWindowKeydown, true);
  window.removeEventListener("pointermove", handleCardPointerMove);
  window.removeEventListener("pointerup", handleCardPointerUp);
  window.removeEventListener("pointercancel", handleCardPointerCancel);
  window.removeEventListener("blur", handleWindowBlurForDrag);
  window.removeEventListener("blur", handleMainBrowsePersistRequest);
  window.removeEventListener("pagehide", handleMainBrowsePersistRequest);
  window.removeEventListener("pointerdown", onCategoryMenuPointerDown, true);
  window.removeEventListener("scroll", onCategoryMenuViewportChange, true);
  window.removeEventListener("resize", onCategoryMenuViewportChange);
  window.removeEventListener("blur", onCategoryMenuViewportChange);
  document.removeEventListener("visibilitychange", handleMainVisibilityChange);
  mainResizeObserver?.disconnect();
  mainResizeObserver = undefined;
  if (mainBrowseSaveTimer !== undefined) {
    window.clearTimeout(mainBrowseSaveTimer);
    mainBrowseSaveTimer = undefined;
  }
  for (const unlisten of unlisteners.splice(0)) {
    try {
      unlisten();
    } catch {
      // ignore cleanup failure
    }
  }
  if (libraryTimer !== undefined) window.clearTimeout(libraryTimer);
  if (searchTimer !== undefined) window.clearTimeout(searchTimer);
  if (pinyinTimer !== undefined) window.clearTimeout(pinyinTimer);
  for (const timer of toastTimers.values()) window.clearTimeout(timer);
  toastTimers.clear();
});
</script>
<template>
  <div class="relative flex h-full min-w-[980px] flex-col overflow-hidden bg-zinc-950 text-zinc-100 selection:bg-indigo-500/40">
    <!-- 顶栏 -->
    <header class="relative z-20 shrink-0 border-b border-zinc-800/80 bg-zinc-950/95">
      <div class="flex items-center gap-3 px-5 py-3">
        <div class="grid size-9 shrink-0 place-items-center rounded-xl bg-gradient-to-br from-indigo-500 to-violet-600 text-white shadow-lg shadow-indigo-950/40">
          <UiIcon name="sparkles" class="size-5" />
        </div>
        <div class="min-w-0">
          <div class="flex items-baseline gap-2">
            <h1 class="text-base font-bold tracking-tight text-white">MemeDock <span class="bg-gradient-to-r from-indigo-300 to-violet-300 bg-clip-text text-transparent">M3</span></h1>
            <span class="hidden truncate text-[11px] text-zinc-500 xl:inline">QQ 外置表情库 · 管理台</span>
          </div>
          <div class="mt-0.5 flex items-center gap-2 text-[11px] text-zinc-500">
            <span class="inline-flex items-center gap-1"><span class="size-1.5 rounded-full" :class="stats ? 'bg-emerald-400' : 'bg-zinc-600'"></span>{{ stats ? '本地库已连接' : '正在读取…' }}</span>
            <template v-if="stats">
              <span class="text-zinc-700">·</span>
              <span class="tabular-nums">{{ stats.total }} 张</span>
              <span class="text-zinc-700">·</span>
              <span class="tabular-nums">{{ stats.animated }} 动图</span>
              <span class="text-zinc-700">·</span>
              <span class="tabular-nums">{{ formatBytes(stats.totalBytes) }}</span>
            </template>
          </div>
        </div>
        <div class="ml-auto flex min-w-0 items-center gap-2 rounded-xl border border-zinc-800 bg-zinc-900/70 py-1.5 pl-3 pr-1.5">
          <UiIcon name="folder" class="size-4 shrink-0 text-zinc-500" />
          <div class="hidden min-w-0 sm:block">
            <div class="text-[10px] leading-none text-zinc-500">数据目录</div>
            <div class="mt-1 max-w-[210px] truncate text-[11px] leading-none text-zinc-300" :title="stats?.dataRoot ?? ''">{{ stats?.dataRoot ?? '读取中…' }}</div>
          </div>
          <button type="button" class="ml-1 shrink-0 rounded-lg border border-zinc-700 bg-zinc-800/80 px-2.5 py-1.5 text-[11px] font-medium text-zinc-200 transition hover:border-indigo-400/60 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="dataRootBusy || rootBusy" :title="importBusy ? '导入进行中，暂不能切换数据目录' : '选择或迁移数据目录'" @click="chooseDataRoot">
            {{ changingRoot ? "切换中…" : rootBusy ? "探测中…" : "更改" }}
          </button>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-2 border-t border-zinc-800/60 px-5 py-2.5">
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400 disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot" @click="chooseFiles">
          <span v-if="importing" class="size-3.5 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
          <UiIcon v-else name="image" class="size-4" />
          导入图片
        </button>
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs font-medium text-zinc-200 transition hover:border-indigo-400/60 hover:bg-zinc-800 hover:text-white disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot" title="递归导入整个文件夹，自动跳过过小文件与重复图片" @click="chooseFolder">
          <UiIcon name="folder-plus" class="size-4" />
          导入文件夹
        </button>
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/35 bg-emerald-500/10 px-3 py-2 text-xs font-medium text-emerald-100 transition hover:border-emerald-400/70 hover:bg-emerald-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot" title="从本机 QQ 缓存同步收藏 / 漫游表情" @click="qqModalOpen = true">
          <UiIcon name="chat" class="size-4" />
          QQ 同步
          <span v-if="qqSyncing" class="size-3 animate-spin rounded-full border-2 border-emerald-200/30 border-t-emerald-200"></span>
        </button>
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-transparent px-2.5 py-2 text-xs font-medium text-zinc-400 transition hover:bg-zinc-800/70 hover:text-white disabled:opacity-50" :disabled="loading" title="刷新表情、分类、标签与统计" @click="refreshAll()">
          <UiIcon name="refresh" class="size-4" :class="{ 'animate-spin': loading }" />
          刷新
        </button>
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-sky-500/35 bg-sky-500/10 px-3 py-2 text-xs font-medium text-sky-100 transition hover:border-sky-400/70 hover:bg-sky-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot" title="把已收入主库的表情导出到本地文件夹：可选范围、时间和目录布局（不含回收站与淘金池未收入缓存）" @click="openExportDialog('all')">
          <UiIcon name="save" class="size-4" />导出表情包…
        </button>
        <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-teal-500/35 bg-teal-500/10 px-3 py-2 text-xs font-medium text-teal-100 transition hover:border-teal-400/70 hover:bg-teal-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot" title="独立完整备份整个主库：含回收站原图、主库缩略图与记录，不含淘金池缩略图" @click="openBackupDialog()">
          <UiIcon name="cloud" class="size-4" />完整备份主库…
        </button>
        <label class="ml-auto flex min-w-0 items-center gap-2 text-[11px] text-zinc-400">
          <span class="shrink-0 whitespace-nowrap">导入后归入</span>
          <select v-model="importTarget" class="h-8 max-w-[190px] rounded-lg border border-zinc-700 bg-zinc-900 px-2 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" title="手动选择图片或导入文件夹时，自动归入所选分类；拖入图片会跟随拖放落点目标">
            <option :value="null">不指定分类（无分类）</option>
            <option v-for="cat in importCategoryOptions" :key="cat.id" :value="cat.id">{{ categoryOptionLabel(cat.icon, cat.name) }}</option>
          </select>
        </label>
      </div>
    </header>

    <div class="flex min-h-0 flex-1">
      <!-- 左侧栏 -->
      <aside v-if="leftSidebarOpen" class="flex w-56 shrink-0 flex-col border-r border-zinc-800/80 bg-zinc-950/75">
        <div class="scroll-slim min-h-0 flex-1 space-y-5 overflow-y-auto px-3 py-4">
          <section>
            <h3 class="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-500">智能视图</h3>
            <div class="space-y-0.5">
              <button v-for="view in SMART_VIEWS" :key="view.value" type="button" :data-external-drop-zone="view.value === 'favorite' ? 'favorite' : null" class="group flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-[13px] transition" :class="[!qqPoolActive && isViewActive(view.value) ? 'bg-indigo-500/15 font-medium text-indigo-100 ring-1 ring-inset ring-indigo-400/40' : 'text-zinc-300 hover:bg-zinc-800/70 hover:text-white', externalFavoriteDropActive ? 'external-drop-target' : '']" :title="view.hint" @click="qqPoolActive = false; selectSmartView(view.value)">
                <UiIcon :name="view.icon" class="size-4 shrink-0" :class="isViewActive(view.value) ? 'text-indigo-300' : 'text-zinc-500 group-hover:text-zinc-300'" />
                <span class="flex-1 truncate">{{ view.label }}</span>
                <span v-if="view.value === 'trashed' && smartView === 'trashed'" class="shrink-0 rounded-md bg-zinc-800/80 px-1.5 py-0.5 text-[10px] tabular-nums text-zinc-400">{{ total }}</span>
              </button>
            </div>
          </section>

          <section>
            <h3 class="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-500">双层库</h3>
            <button type="button" class="group flex w-full items-center gap-2.5 rounded-xl border px-2.5 py-2 text-left text-[13px] transition" :class="qqPoolActive ? 'border-amber-400/50 bg-amber-500/15 font-medium text-amber-50 shadow-lg shadow-amber-950/20' : 'border-amber-500/25 bg-gradient-to-r from-amber-500/10 to-indigo-500/5 text-amber-100 hover:border-amber-400/50 hover:from-amber-500/15'" title="零拷贝只读索引 QQ 缓存：用卡片悬浮角标收入主库 / 收藏 / 加入默认收入分类；忽略只改索引状态，不删 QQ 源文件、不计入表情总数" @click="qqPoolActive = true">
              <UiIcon name="sparkles" class="size-4 shrink-0" :class="qqPoolActive ? 'text-amber-200' : 'text-amber-300'" />
              <span class="min-w-0 flex-1 truncate">QQ 淘金池</span>
              <span v-if="poolPendingCount !== null" class="shrink-0 rounded-md px-1.5 py-0.5 text-[10px] font-semibold tabular-nums" :class="qqPoolActive ? 'bg-amber-400/25 text-amber-50' : 'bg-zinc-800/80 text-amber-200'" :title="`待挑 ${poolPendingCount} 条（不计入精选主库总数）`">{{ poolPendingCount > 999 ? "999+" : poolPendingCount }}</span>
            </button>
          </section>

          <section>
            <div class="flex items-center justify-between px-2 pb-1.5">
              <h3 class="text-[11px] font-semibold uppercase tracking-wider text-zinc-500">分类</h3>
              <button type="button" class="grid size-6 place-items-center rounded-md text-zinc-400 transition hover:bg-zinc-800 hover:text-indigo-200" title="新建分类" @click="startAddCategory">
                <UiIcon name="plus" class="size-3.5" />
              </button>
            </div>
            <form v-if="catFormOpen" class="mb-2 space-y-1.5 rounded-xl border border-indigo-500/35 bg-zinc-900/95 p-2 shadow-lg shadow-black/30" @submit.prevent="submitCategoryForm">
              <div class="px-0.5 text-[11px] font-medium text-indigo-200">{{ catForm.mode === "edit" ? "重命名 / 编辑分类" : "新建分类" }}</div>
              <input ref="catNameInput" v-model="catForm.name" type="text" maxlength="40" placeholder="分类名称" class="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-indigo-500 focus:outline-none" :disabled="catSaving" />
              <input ref="catIconInput" v-model="catForm.icon" type="text" maxlength="8" placeholder="图标（可选，如 🐶 或 ★）" class="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-indigo-500 focus:outline-none" :disabled="catSaving" />
              <p v-if="catFormError" class="break-words px-0.5 text-[11px] text-rose-300">{{ catFormError }}</p>
              <div class="flex items-center gap-1.5">
                <button type="submit" class="inline-flex flex-1 items-center justify-center gap-1 rounded-lg bg-indigo-500 px-2 py-1.5 text-[11px] font-semibold text-white transition hover:bg-indigo-400 disabled:opacity-50" :disabled="catSaving">
                  <span v-if="catSaving" class="size-3 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
                  {{ catSaving ? "保存中…" : "保存" }}
                </button>
                <button type="button" class="rounded-lg border border-zinc-700 px-2.5 py-1.5 text-[11px] text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:opacity-50" :disabled="catSaving" @click="cancelCategoryForm">取消</button>
              </div>
            </form>
            <div class="space-y-0.5">
              <div v-for="cat in categories" :key="cat.id" data-external-drop-zone="category" :data-external-drop-id="cat.id" :data-category-drop-id="cat.id" :data-category-row-id="cat.id" class="group relative flex items-center rounded-lg transition" :class="[isCategoryActive(cat.id) ? 'bg-indigo-500/15 ring-1 ring-inset ring-indigo-400/40' : 'hover:bg-zinc-800/70', dragOverCategoryId === cat.id ? 'category-drop-target' : '', externalDropCategoryId === cat.id ? 'external-drop-target' : '', categoryReorder?.active && categoryReorder.sourceId === cat.id ? 'opacity-55' : '']" @contextmenu.prevent.stop="openCategoryMenu(cat, $event)">
                <span v-if="catDragOverId === cat.id && !catDragAfter" class="pointer-events-none absolute inset-x-1 top-0 z-10 h-0.5 -translate-y-1/2 rounded-full bg-indigo-300"></span>
                <span v-if="catDragOverId === cat.id && catDragAfter" class="pointer-events-none absolute inset-x-1 bottom-0 z-10 h-0.5 translate-y-1/2 rounded-full bg-indigo-300"></span>
                <button type="button" class="ml-0.5 grid size-5 shrink-0 cursor-grab touch-none place-items-center rounded text-[13px] leading-none text-zinc-600 transition hover:bg-zinc-800 hover:text-indigo-200 active:cursor-grabbing disabled:cursor-not-allowed disabled:opacity-35" :disabled="catReorderBusy || bulkBusy" :title="'按住拖动调整分类顺序：' + cat.name" :aria-label="'调整分类顺序：' + cat.name" @pointerdown="startCategoryReorder(cat, $event)" @click.stop @keydown.enter.stop @keydown.space.stop>⠿</button>
                <button type="button" class="flex min-w-0 flex-1 items-center gap-2 px-1.5 py-2 text-left text-[13px] transition" :class="!qqPoolActive && isCategoryActive(cat.id) ? 'font-medium text-indigo-100' : 'text-zinc-300 group-hover:text-white'" :title="cat.name + '（可把表情卡片拖到这里；不会移出其它分类）'" @click="qqPoolActive = false; selectCategory(cat.id)">
                  <UiIcon v-if="isBuiltinCategoryIcon(cat.icon)" :name="cat.icon ?? 'folder'" class="size-4 shrink-0 text-indigo-300" />
                  <span v-else class="grid size-4 shrink-0 place-items-center text-sm leading-none">{{ cat.icon || "📁" }}</span>
                  <span class="min-w-0 flex-1 truncate">{{ cat.name }}</span>
                  <span v-if="cat.isHidden" class="shrink-0 rounded bg-zinc-800 px-1 text-[9px] text-zinc-400">隐藏</span>
                  <span class="shrink-0 tabular-nums text-[11px] text-zinc-500">{{ cat.count }}</span>
                </button>
                <div class="mr-1 flex shrink-0 items-center gap-0.5 opacity-0 transition focus-within:opacity-100 group-hover:opacity-100">
                  <button type="button" class="grid size-5 place-items-center rounded text-zinc-400 transition hover:bg-indigo-500/20 hover:text-indigo-200" :title="'更多操作：' + cat.name" :aria-label="'更多操作：' + cat.name" aria-haspopup="menu" :aria-expanded="categoryMenu?.categoryId === cat.id" @click.stop="openCategoryMenu(cat, $event)" @contextmenu.prevent.stop="openCategoryMenu(cat, $event)"><span class="-mt-1 text-sm leading-none">⋯</span></button>
                  <button type="button" class="grid size-5 place-items-center rounded text-zinc-400 transition hover:bg-indigo-500/20 hover:text-indigo-200 disabled:opacity-35" :title="'编辑名称 / 图标：' + cat.name" @click.stop="startEditCategory(cat)"><UiIcon name="edit" class="size-3" /></button>
                  <button type="button" class="grid size-5 place-items-center rounded text-zinc-400 transition hover:bg-rose-500/20 hover:text-rose-200 disabled:opacity-35" :disabled="catReorderBusy" :title="'删除分类 ' + cat.name" @click.stop="askDeleteCategory(cat)"><UiIcon name="trash" class="size-3" /></button>
                </div>
              </div>
              <p v-if="categories.length === 0 && !catFormOpen" class="rounded-lg border border-dashed border-zinc-800 px-2.5 py-2.5 text-[11px] leading-relaxed text-zinc-500">
                还没有分类。点上方 + 新建；没有归类的表情可在「全部」里用「仅看无分类」找到。
              </p>
            </div>
          </section>

          <section>
            <div class="flex items-center justify-between px-2 pb-1.5">
              <h3 class="text-[11px] font-semibold uppercase tracking-wider text-zinc-500">标签 <span class="font-normal normal-case tracking-normal text-zinc-600">（可多选筛选）</span></h3>
              <button type="button" class="grid size-6 place-items-center rounded-md text-zinc-400 transition hover:bg-zinc-800 hover:text-indigo-200" title="新建标签" @click="startAddTag">
                <UiIcon name="plus" class="size-3.5" />
              </button>
            </div>
            <form v-if="tagFormOpen" class="mb-2 space-y-1.5 rounded-xl border border-indigo-500/35 bg-zinc-900/95 p-2 shadow-lg shadow-black/30" @submit.prevent="submitTagForm">
              <div class="px-0.5 text-[11px] font-medium text-indigo-200">{{ tagForm.mode === "edit" ? "编辑标签" : "新建标签" }}</div>
              <input ref="tagNameInput" v-model="tagForm.name" type="text" maxlength="30" placeholder="标签名称" class="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-indigo-500 focus:outline-none" :disabled="tagSaving" />
              <label class="flex items-center gap-2 rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1 text-[11px] text-zinc-400">
                <input v-model="tagForm.color" type="color" class="h-6 w-8 cursor-pointer rounded border-0 bg-transparent p-0" :disabled="tagSaving" />
                <span class="flex-1">标签颜色</span>
                <span class="font-mono text-[10px] text-zinc-500">{{ tagForm.color }}</span>
              </label>
              <p v-if="tagFormError" class="break-words px-0.5 text-[11px] text-rose-300">{{ tagFormError }}</p>
              <div class="flex items-center gap-1.5">
                <button type="submit" class="inline-flex flex-1 items-center justify-center gap-1 rounded-lg bg-indigo-500 px-2 py-1.5 text-[11px] font-semibold text-white transition hover:bg-indigo-400 disabled:opacity-50" :disabled="tagSaving">
                  <span v-if="tagSaving" class="size-3 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
                  {{ tagSaving ? "保存中…" : "保存" }}
                </button>
                <button type="button" class="rounded-lg border border-zinc-700 px-2.5 py-1.5 text-[11px] text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:opacity-50" :disabled="tagSaving" @click="cancelTagForm">取消</button>
              </div>
            </form>
            <div v-if="tags.length === 0 && !tagFormOpen" class="rounded-lg border border-dashed border-zinc-800 px-2.5 py-2.5 text-[11px] leading-relaxed text-zinc-600">暂无标签，点右上角 + 新建。</div>
            <div class="space-y-0.5">
              <div v-for="tag in tags" :key="tag.id" data-external-drop-zone="tag" :data-external-drop-id="tag.id" class="group flex items-center rounded-lg transition" :class="[selectedTagIds.includes(tag.id) ? 'ring-1 ring-inset' : 'hover:bg-zinc-800/70', externalDropTagId === tag.id ? 'external-drop-target' : '']" :style="selectedTagIds.includes(tag.id) ? { backgroundColor: tagTint(safeColor(tag.color), 0.16), boxShadow: 'inset 0 0 0 1px ' + tagTint(safeColor(tag.color), 0.6) } : undefined">
                <button type="button" class="flex min-w-0 flex-1 items-center gap-2 px-2.5 py-1.5 text-left text-[13px] transition" :class="!qqPoolActive && selectedTagIds.includes(tag.id) ? 'font-medium text-white' : 'text-zinc-300 group-hover:text-white'" :title="'筛选标签：' + tag.name" @click="qqPoolActive = false; toggleTagFilter(tag.id)">
                  <span class="size-2.5 shrink-0 rounded-full ring-2 ring-black/20" :style="{ backgroundColor: safeColor(tag.color) }"></span>
                  <span class="min-w-0 flex-1 truncate">{{ tag.name }}</span>
                  <span class="shrink-0 tabular-nums text-[11px] text-zinc-500">{{ tag.count }}</span>
                </button>
                <div class="mr-1 flex shrink-0 items-center gap-0.5 opacity-0 transition focus-within:opacity-100 group-hover:opacity-100">
                  <button type="button" class="grid size-5 place-items-center rounded text-zinc-400 transition hover:bg-indigo-500/20 hover:text-indigo-200" :title="'编辑标签 ' + tag.name" @click.stop="startEditTag(tag)"><UiIcon name="edit" class="size-3" /></button>
                  <button type="button" class="grid size-5 place-items-center rounded text-zinc-400 transition hover:bg-rose-500/20 hover:text-rose-200" :title="'删除标签 ' + tag.name" @click.stop="askDeleteTag(tag)"><UiIcon name="trash" class="size-3" /></button>
                </div>
              </div>
            </div>
          </section>
        </div>
        <div class="shrink-0 border-t border-zinc-800/70 p-3">
          <button type="button" class="flex w-full items-center gap-2.5 rounded-xl border border-emerald-500/30 bg-gradient-to-r from-emerald-500/15 to-indigo-500/10 px-3 py-2.5 text-left transition hover:border-emerald-400/60 hover:from-emerald-500/25" @click="qqModalOpen = true">
            <UiIcon name="chat" class="size-4 shrink-0 text-emerald-300" />
            <span class="min-w-0 flex-1">
              <span class="block text-xs font-semibold text-emerald-50">QQ 同步</span>
              <span class="mt-0.5 block truncate text-[10px] text-zinc-400" title="导入本机 QQ 收藏与漫游表情">导入 QQ 收藏与漫游表情</span>
            </span>
            <UiIcon name="chevron-right" class="size-3.5 shrink-0 text-zinc-500" />
          </button>
        </div>
      </aside>

      <!-- 中间内容区 -->
      <section v-if="!qqPoolActive" class="relative flex min-w-0 flex-1 flex-col bg-zinc-950">
        <div class="shrink-0 space-y-2.5 border-b border-zinc-800/70 px-4 py-3">
          <div class="flex flex-wrap items-center gap-2">
            <div class="relative min-w-[220px] flex-1">
              <UiIcon name="search" class="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-zinc-500" />
              <input v-model="query" type="search" placeholder="搜索名称 / 拼音 / 格式…" autocomplete="off" spellcheck="false" aria-label="搜索表情" title="搜索名称、别名、拼音、首字母或格式" class="h-9 w-full rounded-lg border border-zinc-700/80 bg-zinc-900/80 pl-9 pr-8 text-xs text-zinc-100 placeholder:text-zinc-500 transition focus:border-indigo-500 focus:bg-zinc-900 focus:outline-none focus:ring-2 focus:ring-indigo-500/20" />
              <button v-if="query" type="button" class="absolute right-2 top-1/2 grid size-5 -translate-y-1/2 place-items-center rounded-md text-zinc-500 transition hover:bg-zinc-700 hover:text-white" title="清空搜索" @click="query = ''"><UiIcon name="x" class="size-3.5" /></button>
            </div>
            <label class="inline-flex h-9 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-300 transition hover:border-zinc-600 has-[:checked]:border-indigo-400/60 has-[:checked]:bg-indigo-500/15 has-[:checked]:text-indigo-100">
              <input v-model="animatedOnly" type="checkbox" class="size-3.5 accent-indigo-500" />
              仅动图
            </label>
            <select v-model="formatFilter" class="h-9 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" title="按图片格式筛选" aria-label="格式筛选">
              <option v-for="opt in FORMAT_OPTIONS" :key="opt.value" :value="opt.value">{{ opt.label }}</option>
            </select>
            <select v-model="sort" class="h-9 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" title="排序方式" aria-label="排序方式">
              <option v-for="opt in SORT_OPTIONS" :key="opt.value" :value="opt.value">{{ opt.label }}</option>
            </select>
          </div>
          <div class="flex flex-wrap items-center gap-1.5 text-[11px]" aria-label="布局与面板控制">
            <button type="button" class="inline-flex h-7 items-center gap-1 rounded-md border px-2 transition disabled:opacity-40" :class="leftSidebarOpen ? 'border-zinc-700 bg-zinc-900 text-zinc-300 hover:border-zinc-500 hover:text-white' : 'border-indigo-400/40 bg-indigo-500/10 text-indigo-100 hover:bg-indigo-500/20'" :aria-pressed="!leftSidebarOpen" :aria-label="leftSidebarOpen ? '收起左栏' : '展开左栏'" :title="leftSidebarOpen ? '收起左栏，让网格铺满空间' : '展开左栏'" @click="leftSidebarOpen = !leftSidebarOpen">
              <UiIcon name="grid" class="size-3.5" />{{ leftSidebarOpen ? "收起左栏" : "展开左栏" }}
            </button>
            <button type="button" class="inline-flex h-7 items-center gap-1 rounded-md border px-2 transition disabled:opacity-40" :class="inspectorOpen ? 'border-zinc-700 bg-zinc-900 text-zinc-300 hover:border-zinc-500 hover:text-white' : 'border-indigo-400/40 bg-indigo-500/10 text-indigo-100 hover:bg-indigo-500/20'" :aria-pressed="!inspectorOpen" :aria-label="inspectorOpen ? '收起检查器' : '展开检查器'" :title="inspectorOpen ? '收起右侧检查器，让网格铺满空间' : '展开右侧检查器'" @click="inspectorOpen = !inspectorOpen">
              <UiIcon name="eye" class="size-3.5" />{{ inspectorOpen ? "收起检查器" : "展开检查器" }}
            </button>
            <span class="mx-0.5 hidden h-4 w-px bg-zinc-800 sm:block" aria-hidden="true"></span>
            <span class="text-zinc-500">布局</span>
            <div class="inline-flex items-center rounded-md border border-zinc-700 bg-zinc-900 p-0.5" role="group" aria-label="列数模式">
              <button type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="mainLayoutMode === 'auto' ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="mainLayoutMode === 'auto'" title="按中栏真实宽度自适应列数" @click="setMainLayoutMode('auto')">自适应</button>
              <button type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="mainLayoutMode === 'fixed' ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="mainLayoutMode === 'fixed'" title="固定列数，密度只影响卡片宽度与内容" @click="setMainLayoutMode('fixed')">固定列</button>
            </div>
            <span class="ml-1 text-zinc-500">密度</span>
            <div class="inline-flex items-center rounded-md border border-zinc-700 bg-zinc-900 p-0.5" role="group" aria-label="卡片密度">
              <button type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="mainTileDensity === 'compact' ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="mainTileDensity === 'compact'" title="紧凑纯图，悬停看名称" @click="setMainTileDensity('compact')">紧凑</button>
              <button type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="mainTileDensity === 'normal' ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="mainTileDensity === 'normal'" title="标准卡片" @click="setMainTileDensity('normal')">标准</button>
              <button type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="mainTileDensity === 'large' ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="mainTileDensity === 'large'" title="大图卡片" @click="setMainTileDensity('large')">大图</button>
            </div>
            <label v-if="mainLayoutMode === 'fixed'" class="ml-1 inline-flex items-center gap-1 text-zinc-500">
              列数
              <select :value="mainEffectiveFixedCols" class="h-7 rounded-md border border-zinc-700 bg-zinc-900 px-1.5 text-[11px] text-zinc-200 outline-none transition focus:border-indigo-500" aria-label="固定列数" title="固定 3–12 列" @change="setMainFixedCols">
                <option v-for="n in 10" :key="n + 2" :value="n + 2">{{ n + 2 }} 列</option>
              </select>
            </label>
          </div>
          <div class="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-[11px]">
            <h2 class="mr-1 truncate text-sm font-semibold text-zinc-100">{{ viewTitle }}</h2>
            <span class="rounded-full bg-zinc-800/80 px-2 py-0.5 tabular-nums text-zinc-300">{{ total }} 张</span>
            <span v-if="loading" class="inline-flex items-center gap-1 text-zinc-500"><span class="size-3 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>加载中…</span>
            <span v-if="smartView === 'trashed'" class="rounded-full border border-rose-500/30 bg-rose-500/10 px-2 py-0.5 text-rose-200">回收站中的表情不参与常规搜索与迷你窗口</span>
            <button v-if="categoryId !== null && activeCategory" type="button" class="inline-flex items-center gap-1 rounded-full border border-indigo-400/40 bg-indigo-500/15 px-2 py-0.5 text-indigo-100 transition hover:bg-indigo-500/25" title="清除分类筛选" @click="clearCategoryFilter">
              <UiIcon v-if="isBuiltinCategoryIcon(activeCategory.icon)" :name="activeCategory.icon ?? 'folder'" class="size-3 shrink-0" />
              <span v-if="categoryIconText(activeCategory.icon)" class="shrink-0">{{ categoryIconText(activeCategory.icon) }}</span>
              <span class="max-w-[120px] truncate">{{ activeCategory.name }}</span>
              <UiIcon name="x" class="size-3" />
            </button>
            <button v-if="smartView === 'all' && categoryId === null" type="button" class="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 transition" :class="uncategorizedOnly ? 'border-amber-400/50 bg-amber-500/20 text-amber-100' : 'border-zinc-700 bg-zinc-900/70 text-zinc-400 hover:border-zinc-500 hover:text-zinc-200'" :aria-pressed="uncategorizedOnly" title="只显示不属于任何分类的表情" @click="uncategorizedOnly = !uncategorizedOnly">
              <UiIcon name="inbox" class="size-3" />仅看无分类<UiIcon v-if="uncategorizedOnly" name="x" class="size-3" />
            </button>
            <button v-for="tag in activeTags" :key="tag.id" type="button" class="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 transition hover:brightness-125" :style="{ borderColor: tagTint(safeColor(tag.color), 0.6), backgroundColor: tagTint(safeColor(tag.color), 0.18), color: '#f4f4f5' }" title="移除该标签筛选" @click="toggleTagFilter(tag.id)">
              <span class="size-2 rounded-full" :style="{ backgroundColor: safeColor(tag.color) }"></span>
              <span class="max-w-[100px] truncate">{{ tag.name }}</span>
              <UiIcon name="x" class="size-3" />
            </button>
            <button v-if="hasActiveFilters" type="button" class="rounded-md px-1.5 py-0.5 text-zinc-400 transition hover:bg-zinc-800 hover:text-white" @click="resetAllFilters">清除筛选</button>
            <button v-if="smartView === 'trashed' && total > 0" type="button" class="ml-auto inline-flex items-center gap-1 rounded-lg border border-rose-500/35 bg-rose-500/10 px-2.5 py-1.5 text-[11px] font-medium text-rose-200 transition hover:border-rose-400/70 hover:bg-rose-500/20 disabled:opacity-40" :disabled="bulkBusy" @click="askClearTrash">
              <UiIcon name="trash" class="size-3.5" />清空回收站
            </button>
          </div>
        </div>

        <!-- 通知 / 导入进度 / 报告区域 -->
        <div v-if="rootNotice || importError || importing || importProgress || report || (loadError && items.length > 0)" class="scroll-slim shrink-0 space-y-2 overflow-y-auto border-b border-zinc-800/60 bg-zinc-950/60 px-4 py-3" :class="report || importing ? 'max-h-[44%]' : ''">
          <div v-if="rootNotice" class="flex items-start gap-2 rounded-xl border border-emerald-500/35 bg-emerald-500/10 px-3.5 py-2.5 text-xs leading-relaxed text-emerald-100">
            <UiIcon name="check" class="mt-0.5 size-4 shrink-0 text-emerald-300" />
            <span class="min-w-0 flex-1 break-words">{{ rootNotice }}</span>
            <button type="button" class="shrink-0 opacity-60 transition hover:opacity-100" title="关闭" @click="rootNotice = ''"><UiIcon name="x" class="size-3.5" /></button>
          </div>
          <div v-if="importError" class="flex items-start gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-3.5 py-2.5 text-xs leading-relaxed text-rose-100">
            <UiIcon name="alert" class="mt-0.5 size-4 shrink-0 text-rose-300" />
            <span class="min-w-0 flex-1 break-words">{{ reportTitle }}失败：{{ importError }}</span>
            <button type="button" class="shrink-0 opacity-60 transition hover:opacity-100" title="关闭" @click="importError = ''"><UiIcon name="x" class="size-3.5" /></button>
          </div>
          <div v-if="importing" class="rounded-xl border border-indigo-500/35 bg-indigo-500/[0.07] px-3.5 py-3">
            <div class="flex items-center gap-2 text-xs">
              <span class="size-3.5 animate-spin rounded-full border-2 border-indigo-300/25 border-t-indigo-300"></span>
              <span class="min-w-0 flex-1 truncate font-medium text-indigo-100">{{ reportTitle }}</span>
              <span v-if="pendingImports > 1" class="rounded-full bg-indigo-500/20 px-2 py-0.5 text-[10px] text-indigo-200">另有 {{ pendingImports - 1 }} 个任务排队</span>
              <span class="shrink-0 tabular-nums text-[11px] text-indigo-200/80">{{ importPercent === null || !importProgress ? importPhaseLabel : "已扫描 " + importProgress.scanned + (importProgress.total > 0 ? " / " + importProgress.total : "") + " · " + importPercent + "%" }}</span>
            </div>
            <div class="mt-2 h-2 overflow-hidden rounded-full bg-zinc-800/90">
              <div v-if="importPercent !== null" class="progress-bar-fill h-full rounded-full bg-gradient-to-r from-indigo-500 to-violet-400" :style="{ width: importPercent + '%' }"></div>
              <div v-else class="progress-indeterminate h-full w-1/3 rounded-full bg-gradient-to-r from-indigo-500 to-violet-400"></div>
            </div>
            <div v-if="importProgress" class="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-zinc-400">
              <span>{{ importPhaseLabel }}</span>
              <span>新入库 <b class="tabular-nums text-emerald-300">{{ importProgress.imported }}</b></span>
              <span>重复 <b class="tabular-nums text-zinc-300">{{ importProgress.duplicates }}</b></span>
              <span>过滤 <b class="tabular-nums text-amber-300">{{ importProgress.filtered }}</b></span>
              <span>失败 <b class="tabular-nums text-rose-300">{{ importProgress.errors }}</b></span>
              <span v-if="importProgress.currentPath" class="min-w-0 flex-1 truncate text-[10px] text-zinc-600" :title="importProgress.currentPath">{{ importProgress.currentPath }}</span>
            </div>
          </div>
          <ImportReportView v-if="report" :report="report" :title="reportTitle" closable @close="report = null" />
          <div v-if="loadError && items.length > 0" class="flex items-center gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-3.5 py-2.5 text-xs text-rose-100">
            <UiIcon name="alert" class="size-4 shrink-0 text-rose-300" />
            <span class="min-w-0 flex-1 break-words">刷新列表失败：{{ loadError }}</span>
            <button type="button" class="shrink-0 rounded-md border border-rose-400/40 px-2 py-1 text-[11px] transition hover:bg-rose-500/20" @click="loadPage(page)">重试</button>
          </div>
        </div>

        <!-- 网格 -->
        <main ref="mainRef" class="scroll-slim relative min-h-0 flex-1 overflow-y-auto px-4 py-4" :class="{ 'select-none': marqueeRect !== null, 'external-drop-region': externalGridDropActive }" @pointerdown="handleMainPointerDown">
          <div v-if="loadError && items.length === 0" class="grid h-full place-items-center">
            <div class="max-w-sm rounded-2xl border border-rose-500/30 bg-rose-500/[0.06] px-6 py-7 text-center">
              <div class="mx-auto grid size-12 place-items-center rounded-2xl bg-rose-500/15 text-rose-300"><UiIcon name="alert" class="size-6" /></div>
              <p class="mt-3 text-sm font-semibold text-rose-50">加载表情列表失败</p>
              <p class="mt-1.5 break-words text-xs leading-relaxed text-rose-200/75">{{ loadError }}</p>
              <button type="button" class="mt-4 inline-flex items-center gap-1.5 rounded-lg border border-rose-400/40 bg-rose-500/15 px-3.5 py-2 text-xs font-medium text-rose-50 transition hover:bg-rose-500/25" @click="loadPage(page)">
                <UiIcon name="refresh" class="size-3.5" />重试
              </button>
            </div>
          </div>
          <div v-else-if="loading && items.length === 0" class="grid h-full place-items-center">
            <div class="flex flex-col items-center gap-3 text-xs text-zinc-500">
              <span class="size-7 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>
              正在读取表情库…
            </div>
          </div>
          <div v-else-if="items.length === 0" class="grid h-full place-items-center">
            <div class="max-w-sm rounded-2xl border border-dashed border-zinc-700/80 bg-zinc-900/30 px-7 py-8 text-center">
              <div class="mx-auto grid size-14 place-items-center rounded-2xl bg-indigo-500/10 text-indigo-300 ring-1 ring-inset ring-indigo-400/20"><UiIcon :name="emptyState.icon" class="size-6" /></div>
              <p class="mt-4 text-sm font-semibold text-zinc-100">{{ emptyState.title }}</p>
              <p class="mt-2 text-xs leading-relaxed text-zinc-500">{{ emptyState.hint }}</p>
              <button v-if="emptyState.action" type="button" class="mt-4 inline-flex items-center gap-1.5 rounded-lg border border-indigo-400/40 bg-indigo-500/15 px-3.5 py-2 text-xs font-medium text-indigo-100 transition hover:bg-indigo-500/25" @click="handleEmptyAction(emptyState.action)">
                <UiIcon :name="emptyState.action === 'primary-import' ? 'image' : 'sparkles'" class="size-3.5" />{{ emptyState.actionLabel }}
              </button>
            </div>
          </div>
          <div v-else ref="mainGridRef" class="sticker-grid pb-16 transition-opacity duration-150" :class="{ 'opacity-60': loading }" :style="mainGridStyle" role="listbox" aria-multiselectable="true" aria-label="表情网格">
            <StickerCard v-for="(item, index) in items" :key="item.id" :sticker="item" :selected="selectedSet.has(item.id)" :draggable="smartView !== 'trashed'" :dragging="draggingStickerIds.includes(item.id)" :density="mainTileDensity" @select="handleCardClick(index, $event)" @favorite="handleCardFavorite" @dragpointerdown="handleCardPointerDown(index, $event)" />
          </div>
          <!-- 选框与卡片使用同一内容坐标系；作为滚动容器子节点自动跟随滚动。 -->
          <div v-if="marqueeRect && marqueeStyle" class="pointer-events-none absolute z-20 rounded-md border border-indigo-300/80 bg-indigo-400/15 shadow-[0_0_0_1px_rgba(99,102,241,0.15)]" :style="marqueeStyle" aria-hidden="true"></div>
        </main>

        <!-- 批量操作浮动栏 -->
        <div v-if="selectedCount > 0" class="pointer-events-none absolute inset-x-0 bottom-[58px] z-30 flex justify-center px-3">
          <div class="batch-bar pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-2 rounded-2xl border border-indigo-400/35 bg-zinc-900/95 px-3 py-2 shadow-2xl shadow-black/60 backdrop-blur">
            <span class="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500/20 px-2.5 py-1.5 text-xs font-semibold text-indigo-100">
              <UiIcon name="check" class="size-3.5" />已选 <span class="tabular-nums">{{ selectedCount }}</span> 张
            </span>
            <button type="button" class="rounded-md px-2 py-1.5 text-[11px] text-zinc-400 transition hover:bg-zinc-800 hover:text-white disabled:opacity-40" :disabled="bulkBusy" title="取消选择 (Esc)" @click="clearSelection">取消选择</button>
            <template v-if="smartView === 'trashed'">
              <span class="mx-0.5 hidden h-5 w-px bg-zinc-700 sm:block"></span>
              <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/15 px-2.5 py-1.5 text-xs font-medium text-emerald-100 transition hover:bg-emerald-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="restoreStickerIds([...selectedIds])">
                <UiIcon name="restore" class="size-3.5" />恢复
              </button>
              <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/15 px-2.5 py-1.5 text-xs font-medium text-rose-100 transition hover:bg-rose-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="askPermanentDelete([...selectedIds], '彻底删除选中的 ' + selectedCount + ' 张表情？')">
                <UiIcon name="trash" class="size-3.5" />彻底删除
              </button>
              <button type="button" class="rounded-lg px-2 py-1.5 text-xs text-rose-300/80 transition hover:bg-rose-500/15 hover:text-rose-100 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="askClearTrash">清空回收站</button>
            </template>
            <template v-else>
              <span class="mx-0.5 hidden h-5 w-px bg-zinc-700 sm:block"></span>
              <select class="h-8 max-w-[150px] rounded-lg border border-zinc-700 bg-zinc-800 px-2 text-[11px] text-zinc-200 outline-none transition focus:border-indigo-500 disabled:opacity-40" :disabled="bulkBusy" aria-label="批量添加到分类" title="把选中的表情添加到所选分类（不会移出其它分类）" @change="onBatchMoveSelect">
                <option value="">添加到分类…</option>
                <option v-for="cat in categories" :key="cat.id" :value="cat.id">{{ categoryOptionLabel(cat.icon, cat.name) }}</option>
              </select>
              <select class="h-8 max-w-[140px] rounded-lg border border-zinc-700 bg-zinc-800 px-2 text-[11px] text-zinc-200 outline-none transition focus:border-indigo-500 disabled:opacity-40" :disabled="bulkBusy || tags.length === 0" :title="tags.length === 0 ? '还没有标签，请先在左侧新建标签' : '为选中的表情添加标签'" aria-label="批量添加标签" @change="onBatchTagSelect('add', $event)">
                <option value="">{{ tags.length === 0 ? "添加标签（暂无标签）" : "添加标签…" }}</option>
                <option v-for="tag in tags" :key="tag.id" :value="tag.id">{{ tag.name }}</option>
              </select>
              <select v-if="removableTags.length > 0" class="h-8 max-w-[140px] rounded-lg border border-zinc-700 bg-zinc-800 px-2 text-[11px] text-zinc-200 outline-none transition focus:border-indigo-500 disabled:opacity-40" :disabled="bulkBusy" aria-label="批量移除标签" @change="onBatchTagSelect('remove', $event)">
                <option value="">移除标签…</option>
                <option v-for="tag in removableTags" :key="tag.id" :value="tag.id">{{ tag.name }}</option>
              </select>
              <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-sky-500/40 bg-sky-500/15 px-2.5 py-1.5 text-xs font-medium text-sky-100 transition hover:bg-sky-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" title="把当前选中的表情导出到本地文件夹" @click="openExportDialog('selected', { stickerIds: [...selectedIds] })">
                <UiIcon name="save" class="size-3.5" />导出选中…
              </button>
              <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/15 px-2.5 py-1.5 text-xs font-medium text-rose-100 transition hover:bg-rose-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="softDeleteStickers([...selectedIds])">
                <UiIcon name="trash" class="size-3.5" />移入回收站
              </button>
            </template>
          </div>
        </div>

        <!-- 分页 -->
        <footer class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-zinc-800/80 bg-zinc-950/90 px-4 py-2.5 text-[11px] text-zinc-400">
          <span class="tabular-nums">{{ rangeText }}</span>
          <div class="flex items-center gap-1.5">
            <select v-model.number="pageSize" class="mr-1 h-8 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2 text-[11px] text-zinc-300 outline-none transition focus:border-indigo-500" aria-label="每页数量">
              <option v-for="size in PAGE_SIZES" :key="size" :value="size">每页 {{ size }} 张</option>
            </select>
            <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-[11px] text-zinc-200 transition hover:border-indigo-400/60 hover:text-white disabled:cursor-not-allowed disabled:opacity-35" :disabled="page === 0 || loading" @click="goToPage(page - 1)">
              <UiIcon name="chevron-left" class="size-3.5" />上一页
            </button>
            <span class="min-w-[70px] text-center tabular-nums text-zinc-300">第 {{ page + 1 }} / {{ totalPages }} 页</span>
            <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-[11px] text-zinc-200 transition hover:border-indigo-400/60 hover:text-white disabled:cursor-not-allowed disabled:opacity-35" :disabled="page >= totalPages - 1 || loading" @click="goToPage(page + 1)">
              下一页<UiIcon name="chevron-right" class="size-3.5" />
            </button>
          </div>
        </footer>
      </section>

      <!-- QQ 淘金池：零拷贝索引视图（不计入精选主库总数） -->
      <PoolView v-if="qqPoolActive" :categories="categories" :refresh-key="poolRefreshKey" @notify="pushToast" @library-changed="handlePoolLibraryChanged" @pending-count="poolPendingCount = $event" />

      <!-- 右侧检查器 -->
      <aside v-if="!qqPoolActive && inspectorOpen" class="flex w-[332px] shrink-0 flex-col border-l border-zinc-800/80 bg-zinc-950/75">
        <div class="flex shrink-0 items-center justify-between border-b border-zinc-800/70 px-4 py-3">
          <h2 class="text-sm font-semibold text-zinc-100">{{ selectedCount > 1 ? `已选 ${selectedCount} 张` : selectedCount === 1 ? "表情详情" : "检查器" }}</h2>
          <span v-if="selectedCount > 1" class="rounded-full bg-indigo-500/15 px-2 py-0.5 text-[10px] font-medium text-indigo-200 ring-1 ring-inset ring-indigo-400/30">批量选择</span>
          <span v-else-if="selectedCount === 1 && detail?.isTrashed" class="rounded-full bg-rose-500/15 px-2 py-0.5 text-[10px] font-medium text-rose-200 ring-1 ring-inset ring-rose-400/30">回收站</span>
        </div>
        <div class="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
          <!-- 未选中 -->
          <div v-if="selectedCount === 0" class="space-y-4">
            <div class="rounded-2xl border border-dashed border-zinc-700/80 bg-zinc-900/40 px-4 py-7 text-center">
              <div class="mx-auto grid size-12 place-items-center rounded-2xl bg-indigo-500/10 text-indigo-300 ring-1 ring-inset ring-indigo-400/20"><UiIcon name="eye" class="size-6" /></div>
              <p class="mt-3 text-sm font-medium text-zinc-200">选择一张表情查看详情</p>
              <p class="mt-2 text-[11px] leading-relaxed text-zinc-500">单击选中 · Ctrl 点击多选 · Shift 点击连选<br />选中后可编辑名称、别名、分类与标签，或把卡片直接拖到左侧分类。</p>
            </div>
            <section v-if="stats" class="rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5">
              <h3 class="text-xs font-semibold text-zinc-300">表情库概览</h3>
              <div class="mt-2.5 grid grid-cols-3 gap-2 text-center">
                <div class="rounded-lg bg-zinc-950/60 px-2 py-2"><div class="text-[10px] text-zinc-500">表情总数</div><div class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ stats.total }}</div></div>
                <div class="rounded-lg bg-zinc-950/60 px-2 py-2"><div class="text-[10px] text-zinc-500">动图</div><div class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ stats.animated }}</div></div>
                <div class="rounded-lg bg-zinc-950/60 px-2 py-2"><div class="text-[10px] text-zinc-500">占用空间</div><div class="mt-0.5 truncate text-sm font-semibold tabular-nums text-zinc-100" :title="formatBytes(stats.totalBytes)">{{ formatBytes(stats.totalBytes) }}</div></div>
              </div>
              <div v-if="formatEntries.length" class="mt-3 flex flex-wrap gap-1.5">
                <span v-for="entry in formatEntries" :key="entry[0]" class="rounded-md bg-zinc-800/80 px-1.5 py-0.5 text-[10px] uppercase text-zinc-300">{{ entry[0] }} · {{ entry[1] }}</span>
              </div>
            </section>
            <section class="rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5 text-[11px] leading-relaxed text-zinc-400">
              <h3 class="text-xs font-semibold text-zinc-300">快捷操作</h3>
              <ul class="mt-2 space-y-1.5">
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-indigo-400"></span><span><b class="font-medium text-zinc-300">拖拽卡片到左侧分类</b>：把选中的表情添加到该分类（可同时属于多个分类）。</span></li>
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-indigo-400"></span><span>把图片或文件夹直接拖进窗口即可导入。</span></li>
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-indigo-400"></span><span><b class="font-medium text-zinc-300">Home</b>：回到当前视图第 1 页（再点已选中的分类也可回首页）。</span></li>
              </ul>
            </section>
          </div>

          <!-- 多选 -->
          <div v-else-if="selectedCount > 1" class="space-y-4">
            <div class="rounded-xl border border-indigo-500/30 bg-indigo-500/10 p-3.5 text-xs leading-relaxed text-indigo-100">
              <p class="flex items-center gap-1.5 font-semibold"><UiIcon name="sparkles" class="size-4 text-indigo-300" />已选 {{ selectedCount }} 张表情</p>
              <p class="mt-1.5 text-indigo-100/80">使用网格下方的浮动工具栏批量添加分类、添加或移除标签{{ smartView === "trashed" ? "、恢复或彻底删除" : "，或移入回收站" }}。</p>
              <p class="mt-1 text-[11px] text-indigo-100/60">单选一张表情即可编辑名称、别名与拼音。</p>
            </div>
            <div v-if="primaryItem" class="overflow-hidden rounded-xl border border-zinc-800 bg-zinc-900/60">
              <div class="preview-backdrop grid aspect-[4/3] place-items-center p-3">
                <img :src="fileUrl(primaryItem)" :alt="primaryItem.name || primaryItem.origFilename" class="max-h-full max-w-full rounded-lg object-contain" draggable="false" />
              </div>
              <div class="space-y-1 border-t border-zinc-800 px-3 py-2.5 text-xs">
                <div class="flex items-center justify-between gap-2">
                  <span class="truncate font-medium text-zinc-100">{{ primaryItem.name || primaryItem.origFilename || "未命名表情" }}</span>
                  <span class="shrink-0 rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400">{{ primaryItem.format }}</span>
                </div>
                <p class="text-[11px] text-zinc-500">最后选中的表情预览 · {{ primaryItem.categoryNames?.length ? primaryItem.categoryNames.join("、") : "无分类" }}</p>
              </div>
            </div>
            <div class="rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5 text-[11px] leading-relaxed text-zinc-500">「移除标签」只会列出所选表情里实际包含的标签；「添加标签」会为所有选中的表情都打上该标签。批量修改后如需分别编辑，请单击其中一张。</div>
          </div>

          <!-- 单选 -->
          <div v-else class="space-y-4">
            <div v-if="detailLoading && !detail" class="flex items-center justify-center gap-2 rounded-xl border border-zinc-800 bg-zinc-900/40 py-16 text-xs text-zinc-400">
              <span class="size-4 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>正在读取详情…
            </div>
            <div v-else-if="detailError && !detail" class="rounded-xl border border-rose-800/70 bg-rose-950/30 px-3.5 py-4 text-xs text-rose-200">
              <p class="font-medium">读取表情详情失败</p>
              <p class="mt-1 break-all leading-relaxed text-rose-200/80">{{ detailError }}</p>
              <button v-if="singleId !== null" type="button" class="mt-2.5 rounded-lg border border-rose-500/40 bg-rose-500/15 px-3 py-1.5 text-rose-100 transition hover:bg-rose-500/25" @click="syncDetail(singleId)">重试</button>
            </div>
            <template v-else-if="detail">
              <div class="overflow-hidden rounded-xl border border-zinc-800 bg-zinc-900/60">
                <div class="preview-backdrop relative grid aspect-[4/3] place-items-center p-3">
                  <img v-if="!previewFailed" :key="detail.id + '-' + detail.updatedAt" :src="fileUrl(detail)" :alt="detail.name || detail.origFilename" class="max-h-full max-w-full rounded-lg object-contain drop-shadow-2xl" draggable="false" @error="previewFailed = true" />
                  <div v-else class="text-center text-xs text-zinc-500">
                    <p>原图加载失败</p>
                    <p class="mt-1 text-[11px] text-zinc-600">文件可能已被外部移动或删除</p>
                  </div>
                  <div class="pointer-events-none absolute left-2.5 top-2.5 flex items-center gap-1.5">
                    <span class="rounded-md bg-zinc-950/75 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-zinc-200 backdrop-blur">{{ detail.format }}</span>
                    <span v-if="detail.isAnimated" class="rounded-md bg-gradient-to-r from-fuchsia-500 to-indigo-500 px-1.5 py-0.5 text-[10px] font-semibold text-white">动图</span>
                    <span v-if="detail.isTrashed" class="rounded-md bg-rose-500/85 px-1.5 py-0.5 text-[10px] font-semibold text-white">回收站</span>
                    <span v-if="detail.isPinned" class="rounded-md bg-amber-500/20 px-1.5 py-0.5 text-[10px] font-medium text-amber-200 ring-1 ring-inset ring-amber-400/40">已置顶</span>
                  </div>
                  <span v-if="detail.isAnimated" class="pointer-events-none absolute bottom-2 right-2.5 text-[10px] text-zinc-500">原图自然播放</span>
                  <span v-if="detailLoading" class="absolute right-2.5 top-2.5 size-3.5 animate-spin rounded-full border-2 border-zinc-600 border-t-indigo-300"></span>
                </div>
                <div class="flex flex-wrap items-center gap-1.5 border-t border-zinc-800 px-2.5 py-2">
                  <button type="button" class="inline-flex items-center gap-1 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2 py-1.5 text-[11px] text-zinc-300 transition hover:border-indigo-400/60 hover:text-white" title="在资源管理器中定位原图" @click="revealDetail"><UiIcon name="external" class="size-3.5" />资源管理器</button>
                  <button type="button" class="inline-flex items-center gap-1 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2 py-1.5 text-[11px] text-zinc-300 transition hover:border-indigo-400/60 hover:text-white" title="把原图复制到剪贴板" @click="copyDetail"><UiIcon name="copy" class="size-3.5" />复制原图</button>
                  <button v-if="!detail.isTrashed" type="button" class="inline-flex items-center gap-1 rounded-lg border px-2 py-1.5 text-[11px] transition disabled:cursor-not-allowed disabled:opacity-40" :class="detail.isPinned ? 'border-amber-400/50 bg-amber-500/15 text-amber-100' : 'border-zinc-700/80 bg-zinc-900 text-zinc-300 hover:border-amber-400/50 hover:text-amber-100'" :disabled="quickBusy" :title="detail.isPinned ? '取消置顶' : '置顶这张表情'" @click="togglePinned"><UiIcon name="pin" class="size-3.5" />{{ detail.isPinned ? "已置顶" : "置顶" }}</button>
                  <button v-if="!detail.isTrashed" type="button" class="inline-flex items-center gap-1 rounded-lg border px-2 py-1.5 text-[11px] transition disabled:cursor-not-allowed disabled:opacity-40" :class="detail.isFavorite ? 'border-rose-400/50 bg-rose-500/15 text-rose-100' : 'border-zinc-700/80 bg-zinc-900 text-zinc-300 hover:border-rose-400/50 hover:text-rose-100'" :disabled="quickBusy" :title="detail.isFavorite ? '取消收藏' : '收藏这张表情'" @click="toggleFavorite"><UiIcon name="heart" class="size-3.5" :class="{ 'fill-current': detail.isFavorite }" />{{ detail.isFavorite ? "已收藏" : "收藏" }}</button>
                </div>
              </div>
              <div v-if="detailError" class="rounded-lg border border-amber-700/60 bg-amber-950/30 px-3 py-2 text-[11px] leading-relaxed text-amber-200">刷新详情失败：{{ detailError }}</div>

              <form class="space-y-3" @submit.prevent="saveDetail">
                <div class="flex items-center justify-between">
                  <h3 class="text-xs font-semibold tracking-wide text-zinc-400">名称与检索</h3>
                  <span v-if="formDirty" class="inline-flex items-center gap-1 text-[10px] text-amber-300"><span class="size-1.5 rounded-full bg-amber-400"></span>有未保存的修改</span>
                  <span v-else class="text-[10px] text-zinc-600">已与数据库同步</span>
                </div>
                <label class="block space-y-1">
                  <span class="text-[11px] text-zinc-400">名称</span>
                  <input v-model="form.name" type="text" maxlength="120" placeholder="给表情起个容易记住的名字" autocomplete="off" class="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 transition focus:border-indigo-500 focus:outline-none focus:ring-2 focus:ring-indigo-500/15 disabled:opacity-50" :disabled="saving" />
                </label>
                <label class="block space-y-1">
                  <span class="text-[11px] text-zinc-400">别名 <span class="text-zinc-600">（空格或逗号分隔）</span></span>
                  <input v-model="form.aliases" type="text" maxlength="400" placeholder="例如：滑稽 狗头 huaji" autocomplete="off" class="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 placeholder:text-zinc-600 transition focus:border-indigo-500 focus:outline-none focus:ring-2 focus:ring-indigo-500/15 disabled:opacity-50" :disabled="saving" />
                </label>
                <div class="rounded-lg border border-zinc-800 bg-zinc-900/60 px-2.5 py-2">
                  <div class="flex items-center justify-between text-[11px] text-zinc-400">
                    <span class="inline-flex items-center gap-1.5"><UiIcon name="sparkles" class="size-3.5 text-indigo-300" />拼音实时预览</span>
                    <span v-if="pinyinLoading" class="inline-flex items-center gap-1 text-[10px] text-zinc-500"><span class="size-2.5 animate-spin rounded-full border border-zinc-600 border-t-indigo-400"></span>计算中</span>
                  </div>
                  <div v-if="pinyinError" class="mt-1.5 break-words text-[11px] text-amber-300/90">预览暂不可用：{{ pinyinError }}</div>
                  <template v-else>
                    <p class="mt-1.5 break-all text-[11px] leading-relaxed"><span class="mr-2 text-zinc-500">全拼</span><span class="font-mono text-indigo-200">{{ pinyinPreview?.full || "—" }}</span></p>
                    <p class="mt-1 break-all text-[11px] leading-relaxed"><span class="mr-2 text-zinc-500">首字母</span><span class="font-mono text-indigo-200">{{ pinyinPreview?.abbr || "—" }}</span></p>
                  </template>
                  <p class="mt-1.5 text-[10px] leading-relaxed text-zinc-600">输入名称或别名时实时计算；保存后写入数据库，迷你窗口可按拼音全拼或首字母搜索。</p>
                </div>
                <div class="space-y-1.5">
                  <span class="text-[11px] text-zinc-400">分类 <span class="text-zinc-600">（可多选，点选切换；不选即无分类）</span></span>
                  <div v-if="categories.length" class="flex flex-wrap gap-1.5">
                    <button v-for="cat in categories" :key="cat.id" type="button" class="inline-flex items-center gap-1 rounded-lg border px-2 py-1 text-[11px] transition disabled:opacity-50" :class="form.categoryIds.includes(cat.id) ? 'border-indigo-400/60 bg-indigo-500/20 text-indigo-100' : 'border-zinc-700 bg-zinc-900/60 text-zinc-400 hover:border-zinc-500 hover:text-zinc-200'" :disabled="saving" :aria-pressed="form.categoryIds.includes(cat.id)" @click="toggleFormCategory(cat.id)">
                      <UiIcon v-if="isBuiltinCategoryIcon(cat.icon)" :name="cat.icon ?? 'folder'" class="size-3 shrink-0" />
                      <span v-else>{{ categoryIconText(cat.icon) || "📁" }}</span>{{ cat.name }}<UiIcon v-if="form.categoryIds.includes(cat.id)" name="check" class="size-3" />
                    </button>
                  </div>
                  <p v-else class="text-[11px] text-zinc-600">还没有分类，可在左侧新建；当前表情属于无分类。</p>
                  <p v-if="categories.length && form.categoryIds.length === 0" class="text-[10px] leading-relaxed text-zinc-500">无分类（不属于任何分类，仍可在「全部 / 最近」找到）</p>
                </div>
                <div class="space-y-1.5">
                  <span class="text-[11px] text-zinc-400">标签</span>
                  <div v-if="inspectorTags.length" class="flex flex-wrap gap-1.5">
                    <button v-for="tag in inspectorTags" :key="tag.id" type="button" class="inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] transition disabled:opacity-50" :class="form.tagIds.includes(tag.id) ? 'text-white' : 'border-zinc-700 bg-zinc-900/60 text-zinc-400 hover:border-zinc-500 hover:text-zinc-200'" :style="form.tagIds.includes(tag.id) ? { borderColor: safeColor(tag.color), backgroundColor: tagTint(safeColor(tag.color), 0.22) } : undefined" :disabled="saving" @click="toggleFormTag(tag.id)">
                      <span class="size-2 rounded-full" :style="{ backgroundColor: safeColor(tag.color) }"></span>{{ tag.name }}<UiIcon v-if="form.tagIds.includes(tag.id)" name="check" class="size-3" />
                    </button>
                  </div>
                  <p v-else class="text-[11px] text-zinc-600">还没有标签，可在左侧「标签」处点击 + 新建。</p>
                </div>
                <div class="flex items-center gap-2">
                  <button type="submit" class="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg bg-indigo-500 px-3 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400 disabled:cursor-not-allowed disabled:opacity-40" :disabled="!formDirty || saving">
                    <span v-if="saving" class="size-3 animate-spin rounded-full border-2 border-white/30 border-t-white"></span><UiIcon v-else name="save" class="size-3.5" />{{ saving ? "保存中…" : "保存修改" }}
                  </button>
                  <button type="button" class="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="!formDirty || saving" @click="resetForm">重置</button>
                </div>
              </form>

              <section class="rounded-xl border border-zinc-800 bg-zinc-900/50 p-3 text-[11px]">
                <h3 class="text-xs font-semibold text-zinc-300">文件信息</h3>
                <dl class="mt-2 space-y-1.5">
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">格式</dt><dd class="min-w-0 break-all text-right text-zinc-200"><span class="uppercase">{{ detail.format }}</span><span v-if="detail.isAnimated" class="ml-1.5 text-fuchsia-300">动图</span></dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">尺寸</dt><dd class="min-w-0 break-all text-right tabular-nums text-zinc-200">{{ detail.width }} × {{ detail.height }} px</dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">文件大小</dt><dd class="min-w-0 break-all text-right tabular-nums text-zinc-200">{{ formatBytes(detail.fileSize) }} <span class="text-zinc-500">({{ detail.fileSize }} B)</span></dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">分类</dt><dd class="min-w-0 break-all text-right text-zinc-200">{{ detail.categoryNames?.length ? detail.categoryNames.join("、") : "无分类" }}</dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">使用次数</dt><dd class="min-w-0 break-all text-right tabular-nums text-zinc-200">{{ detail.useCount }} 次</dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">入库时间</dt><dd class="min-w-0 break-all text-right tabular-nums text-zinc-200">{{ formatDateTime(detail.createdAt) }}</dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">最近使用</dt><dd class="min-w-0 break-all text-right tabular-nums text-zinc-200">{{ formatDateTime(detail.lastUsedAt) }}</dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">来源</dt><dd class="min-w-0 break-all text-right text-zinc-200">{{ sourceTypeLabel(detail.sourceType) }}<span v-if="detail.sourceRef" class="mt-0.5 block break-all text-[10px] text-zinc-500">{{ detail.sourceRef }}</span></dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">原始文件名</dt><dd class="min-w-0 break-all text-right text-zinc-200">{{ detail.origFilename || "—" }}</dd></div>
                  <div v-if="detail.pinyinFull || detail.pinyinAbbr" class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">已存拼音</dt><dd class="min-w-0 break-all text-right font-mono text-[10px] leading-relaxed text-zinc-400">{{ detail.pinyinFull }}<span v-if="detail.pinyinAbbr" class="mt-0.5 block">{{ detail.pinyinAbbr }}</span></dd></div>
                  <div class="flex items-start justify-between gap-3"><dt class="shrink-0 text-zinc-500">原图路径</dt><dd class="min-w-0 break-all text-right font-mono text-[10px] leading-relaxed text-zinc-400" :title="detail.fileAbsPath">{{ detail.fileAbsPath || "—" }}</dd></div>
                </dl>
              </section>

              <div class="flex flex-wrap gap-2 pb-1">
                <template v-if="detail.isTrashed">
                  <button type="button" class="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/15 px-3 py-2 text-xs font-medium text-emerald-100 transition hover:bg-emerald-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="restoreStickerIds([detail.id])"><UiIcon name="restore" class="size-3.5" />恢复表情</button>
                  <button type="button" class="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/15 px-3 py-2 text-xs font-medium text-rose-100 transition hover:bg-rose-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="askPermanentDelete([detail.id], '彻底删除这张表情？')"><UiIcon name="trash" class="size-3.5" />彻底删除</button>
                </template>
                <button v-else type="button" class="inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs font-medium text-rose-200 transition hover:border-rose-400/60 hover:bg-rose-500/20 disabled:cursor-not-allowed disabled:opacity-40" :disabled="bulkBusy" @click="softDeleteStickers([detail.id])"><UiIcon name="trash" class="size-3.5" />移入回收站</button>
              </div>
            </template>
          </div>
        </div>
      </aside>
    </div>

    <!-- 窗口级拖拽遮罩 -->
    <Transition name="fade">
      <div v-if="dragging && externalDropHintData" class="pointer-events-none fixed inset-0 z-40">
        <div class="fixed z-50 flex max-w-[316px] items-start gap-2 rounded-xl border px-3 py-2 shadow-2xl shadow-black/45 backdrop-blur-sm" :class="externalDropPlan?.source === 'sidebar' ? 'border-indigo-300/80 bg-indigo-950/95 text-indigo-50 shadow-indigo-950/40' : externalDropPlan?.fallback === 'trash' ? 'border-amber-300/70 bg-zinc-950/95 text-amber-50' : 'border-indigo-400/50 bg-zinc-950/95 text-indigo-50'" :style="externalDropHintStyle" role="status" aria-live="polite">
          <UiIcon :name="externalDropHintIcon" class="mt-0.5 size-4 shrink-0 text-indigo-200" />
          <span class="min-w-0">
            <span class="block text-xs font-semibold leading-snug">{{ externalDropHintData.title }}</span>
            <span class="mt-0.5 block text-[11px] leading-relaxed opacity-80">{{ externalDropHintData.detail }}</span>
          </span>
        </div>
      </div>
    </Transition>

    <!-- 数据目录迁移对话框（保留 M1 逻辑） -->
    <div v-if="rootDialog && rootProbe" class="fixed inset-0 z-[70] grid place-items-center bg-black/65 p-6 backdrop-blur-sm" @mousedown.self="closeRootDialog">
      <div class="w-full max-w-lg rounded-2xl border border-zinc-700 bg-zinc-900 p-5 shadow-2xl shadow-black/60" role="dialog" aria-modal="true" aria-label="更改数据目录">
        <div class="flex items-start gap-3">
          <div class="grid size-10 shrink-0 place-items-center rounded-xl bg-indigo-500/15 text-indigo-300 ring-1 ring-inset ring-indigo-400/25"><UiIcon name="folder" class="size-5" /></div>
          <div class="min-w-0 flex-1">
            <h2 class="text-base font-semibold text-white">更改数据目录</h2>
            <p class="mt-1 text-xs leading-relaxed text-zinc-400">把表情库切换到新的位置。切换前请确认下面的目标目录信息。</p>
          </div>
          <button type="button" class="grid size-7 place-items-center rounded-lg text-zinc-500 transition hover:bg-zinc-800 hover:text-white disabled:opacity-40" :disabled="changingRoot" title="关闭" @click="closeRootDialog"><UiIcon name="x" class="size-4" /></button>
        </div>
        <div class="mt-4 space-y-2.5 text-xs">
          <div class="rounded-xl border border-zinc-800 bg-zinc-950/60 px-3.5 py-3">
            <div class="text-[11px] text-zinc-500">当前数据目录</div>
            <div class="mt-1 break-all font-mono text-[11px] leading-relaxed text-zinc-200">{{ rootProbe.currentRoot }}</div>
            <div class="mt-1 text-[11px] text-zinc-500">当前表情库共 {{ rootProbe.currentTotal }} 张表情</div>
          </div>
          <div class="flex justify-center text-zinc-600"><UiIcon name="chevron-down" class="size-4" /></div>
          <div class="rounded-xl border px-3.5 py-3" :class="rootProbe.kind === 'existing' ? 'border-emerald-500/35 bg-emerald-500/[0.07]' : 'border-indigo-500/35 bg-indigo-500/[0.07]'">
            <div class="flex items-center justify-between gap-2">
              <span class="text-[11px] text-zinc-400">目标数据目录</span>
              <span class="rounded-full px-2 py-0.5 text-[10px] font-medium" :class="rootProbe.kind === 'existing' ? 'bg-emerald-500/15 text-emerald-200' : 'bg-indigo-500/15 text-indigo-200'">{{ rootProbe.kind === "existing" ? "已有 MemeDock 表情库" : "空目录" }}</span>
            </div>
            <div class="mt-1 break-all font-mono text-[11px] leading-relaxed text-zinc-100">{{ rootProbe.targetPath }}</div>
            <div v-if="rootProbe.kind === 'existing'" class="mt-1.5 text-[11px] leading-relaxed text-emerald-200/80">将直接采用目标目录里已有的表情库（{{ rootProbe.stickerCount }} 张表情），当前内存中的旧表情库不会被删除。</div>
            <div v-else class="mt-1.5 text-[11px] leading-relaxed text-indigo-200/80">将把当前表情库的 {{ rootProbe.currentTotal }} 张表情及数据库迁移到该空目录，完成后自动切换到新位置。</div>
          </div>
          <p class="text-[11px] leading-relaxed text-zinc-500">切换过程中请勿关闭窗口；导入或同步进行中时无法执行切换。</p>
        </div>
        <div class="mt-5 flex items-center justify-end gap-2">
          <button type="button" class="rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="changingRoot" @click="closeRootDialog">取消</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400 disabled:cursor-not-allowed disabled:opacity-50" :disabled="changingRoot || importBusy || qqSyncing" @click="confirmDataRootChange">
            <span v-if="changingRoot" class="size-3.5 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
            {{ changingRoot ? "正在切换…" : importBusy || qqSyncing ? "导入进行中，暂不能切换" : rootProbe.kind === "existing" ? "切换到该表情库" : "迁移并切换" }}
          </button>
        </div>
      </div>
    </div>

    <!-- 删除分类：任何分类都可删除；非空分类先选择表情去向 -->
    <div v-if="deleteCatDialog" class="fixed inset-0 z-[75] grid place-items-center bg-black/65 p-6 backdrop-blur-sm" @mousedown.self="closeDeleteCatDialog">
      <form class="w-full max-w-md rounded-2xl border border-zinc-700 bg-zinc-900 p-5 shadow-2xl shadow-black/60" role="dialog" aria-modal="true" aria-label="删除分类" @submit.prevent="confirmDeleteCategory">
        <div class="flex items-start gap-3">
          <div class="grid size-10 shrink-0 place-items-center rounded-xl bg-rose-500/15 text-rose-300 ring-1 ring-inset ring-rose-400/30"><UiIcon name="trash" class="size-5" /></div>
          <div class="min-w-0 flex-1">
            <h2 class="text-base font-semibold text-white">删除分类「{{ deleteCatDialog.cat.name }}」</h2>
            <p v-if="deleteCatDialog.cat.count > 0" class="mt-1.5 text-xs leading-relaxed text-zinc-300">该分类下有 <span class="font-semibold text-white tabular-nums">{{ deleteCatDialog.cat.count }}</span> 张表情，删除分类后它们要去哪里？</p>
            <p v-else class="mt-1.5 text-xs leading-relaxed text-zinc-400">这个分类里没有表情，删除后分类本身无法恢复。</p>
          </div>
          <button type="button" class="grid size-7 place-items-center rounded-lg text-zinc-500 transition hover:bg-zinc-800 hover:text-white disabled:opacity-40" :disabled="deleteCatDialog.saving" title="关闭" @click="closeDeleteCatDialog"><UiIcon name="x" class="size-4" /></button>
        </div>
        <template v-if="deleteCatDialog.cat.count > 0">
          <div class="mt-4 space-y-2" role="radiogroup" aria-label="删除后表情的去向">
            <label class="flex cursor-pointer gap-2.5 rounded-xl border p-3 transition" :class="deleteCatDialog.mode === 'uncategorize' ? 'border-indigo-400/60 bg-indigo-500/10' : 'border-zinc-700/80 bg-zinc-950/40 hover:border-zinc-600'">
              <input v-model="deleteCatDialog.mode" type="radio" name="delete-category-mode" value="uncategorize" class="mt-0.5 size-3.5 shrink-0 accent-indigo-500" :disabled="deleteCatDialog.saving" />
              <span class="min-w-0">
                <span class="flex items-center gap-1.5 text-xs font-medium text-zinc-100"><UiIcon name="eye" class="size-3.5 text-indigo-300" />取消分类（保留在主库）</span>
                <span class="mt-1 block text-[11px] leading-relaxed text-zinc-400">表情留在主库，可在「全部 / 最近 / 常用 / 收藏」继续浏览、搜索和使用；不会归入其它分类。</span>
              </span>
            </label>
            <label class="block rounded-xl border p-3 transition" :class="[deleteCatDialog.mode === 'migrate' ? 'border-indigo-400/60 bg-indigo-500/10' : 'border-zinc-700/80 bg-zinc-950/40 hover:border-zinc-600', deleteCatTargets.length === 0 ? 'cursor-not-allowed opacity-60' : 'cursor-pointer']">
              <span class="flex gap-2.5">
                <input v-model="deleteCatDialog.mode" type="radio" name="delete-category-mode" value="migrate" class="mt-0.5 size-3.5 shrink-0 accent-indigo-500" :disabled="deleteCatDialog.saving || deleteCatTargets.length === 0" />
                <span class="min-w-0 flex-1">
                  <span class="flex items-center gap-1.5 text-xs font-medium text-zinc-100"><UiIcon name="folder" class="size-3.5 text-indigo-300" />迁移到另一个指定分类</span>
                  <span class="mt-1 block text-[11px] leading-relaxed text-zinc-400">把这些表情归入下方所选分类；它们原有的其它分类归属保留，已在目标分类中的不会重复。</span>
                </span>
              </span>
              <div v-if="deleteCatDialog.mode === 'migrate' && deleteCatTargets.length > 0" class="mt-2.5 pl-6">
                <select v-model.number="deleteCatDialog.targetId" aria-label="迁移目标分类" class="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 outline-none transition focus:border-indigo-500 disabled:opacity-50" :disabled="deleteCatDialog.saving">
                  <option :value="null" disabled>请选择目标分类…</option>
                  <option v-for="target in deleteCatTargets" :key="target.id" :value="target.id">{{ categoryOptionLabel(target.icon, target.name) }}</option>
                </select>
              </div>
              <p v-if="deleteCatTargets.length === 0" class="mt-1.5 pl-6 text-[11px] text-zinc-500">暂无其它分类可迁移，可以先新建一个分类。</p>
            </label>
            <label class="flex cursor-pointer gap-2.5 rounded-xl border p-3 transition" :class="deleteCatDialog.mode === 'trash' ? 'border-rose-400/60 bg-rose-500/10' : 'border-zinc-700/80 bg-zinc-950/40 hover:border-zinc-600'">
              <input v-model="deleteCatDialog.mode" type="radio" name="delete-category-mode" value="trash" class="mt-0.5 size-3.5 shrink-0 accent-rose-500" :disabled="deleteCatDialog.saving" />
              <span class="min-w-0">
                <span class="flex items-center gap-1.5 text-xs font-medium text-zinc-100"><UiIcon name="trash" class="size-3.5 text-rose-300" />移入回收站</span>
                <span class="mt-1 block text-[11px] leading-relaxed text-zinc-400">把这些表情移入回收站，可稍后恢复；不会删除原图文件。</span>
              </span>
            </label>
          </div>
          <p v-if="deleteCatDialog.error" class="mt-3 break-words rounded-lg bg-rose-500/10 px-3 py-2 text-[11px] leading-relaxed text-rose-200" role="alert">{{ deleteCatDialog.error }}</p>
        </template>
        <div class="mt-5 flex items-center justify-end gap-2">
          <button type="button" class="rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="deleteCatDialog.saving" @click="closeDeleteCatDialog">取消</button>
          <button type="submit" class="inline-flex items-center gap-1.5 rounded-lg bg-rose-600 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-rose-950/30 transition hover:bg-rose-500 disabled:cursor-not-allowed disabled:opacity-50" :disabled="!deleteCatCanConfirm">
            <span v-if="deleteCatDialog.saving" class="size-3.5 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
            {{ deleteCatDialog.saving ? "处理中…" : deleteCatDialog.mode === "trash" && deleteCatDialog.cat.count > 0 ? "删除并移入回收站" : "删除分类" }}
          </button>
        </div>
      </form>
    </div>

    <!-- 通用确认对话框 -->
    <div v-if="confirmDialog" class="fixed inset-0 z-[70] grid place-items-center bg-black/65 p-6 backdrop-blur-sm" @mousedown.self="cancelConfirm">
      <div class="w-full max-w-md rounded-2xl border border-zinc-700 bg-zinc-900 p-5 shadow-2xl shadow-black/60" role="alertdialog" aria-modal="true">
        <div class="flex items-start gap-3">
          <div class="grid size-10 shrink-0 place-items-center rounded-xl ring-1 ring-inset" :class="confirmDialog.tone === 'danger' ? 'bg-rose-500/15 text-rose-300 ring-rose-400/30' : 'bg-indigo-500/15 text-indigo-300 ring-indigo-400/30'"><UiIcon :name="confirmDialog.tone === 'danger' ? 'alert' : 'info'" class="size-5" /></div>
          <div class="min-w-0 flex-1">
            <h2 class="text-base font-semibold text-white">{{ confirmDialog.title }}</h2>
            <p class="mt-1.5 break-words text-sm leading-relaxed text-zinc-200">{{ confirmDialog.message }}</p>
            <p v-if="confirmDialog.detail" class="mt-2 break-words rounded-lg px-3 py-2 text-[11px] leading-relaxed" :class="confirmDialog.tone === 'danger' ? 'bg-rose-500/10 text-rose-200/85' : 'bg-zinc-800/70 text-zinc-400'">{{ confirmDialog.detail }}</p>
          </div>
        </div>
        <div class="mt-5 flex items-center justify-end gap-2">
          <button type="button" class="rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="confirmBusy" @click="cancelConfirm">取消</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg px-4 py-2 text-xs font-semibold text-white shadow-lg transition disabled:cursor-not-allowed disabled:opacity-50" :class="confirmDialog.tone === 'danger' ? 'bg-rose-600 shadow-rose-950/30 hover:bg-rose-500' : 'bg-indigo-500 shadow-indigo-950/30 hover:bg-indigo-400'" :disabled="confirmBusy" @click="runConfirm">
            <span v-if="confirmBusy" class="size-3.5 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
            {{ confirmBusy ? "处理中…" : confirmDialog.confirmLabel }}
          </button>
        </div>
      </div>
    </div>

    <!-- QQ 同步弹窗 -->
    <QqSyncModal v-if="qqModalOpen" :categories="categories" @close="qqModalOpen = false" @syncing="qqSyncing = $event" @synced="handleQqSynced" @notify="pushToast" />

    <!-- 普通导出与独立完整备份：只读取当前主库，与 QQ 缓存及淘金池未收入缓存无关。 -->
    <LibraryExportDialog v-if="exportDialog" :key="exportDialog.key" :categories="categories" :initial-scope="exportDialog.scope" :initial-category-id="exportDialog.categoryId" :initial-sticker-ids="exportDialog.stickerIds" @close="exportDialog = null" @notify="pushToast" />
    <LibraryBackupDialog v-if="backupDialogOpen" @close="backupDialogOpen = false" @notify="pushToast" />

    <!-- 库内拖到分类时的指针跟随提示（原生文件拖入仍由 WebviewWindow.onDragDropEvent 处理） -->
    <div v-if="dragPointer && draggingStickerIds.length > 0" class="pointer-events-none fixed z-[85] flex max-w-[260px] items-center gap-1.5 truncate rounded-lg border px-2.5 py-1.5 text-[11px] font-medium shadow-xl" :class="dragOverCategoryName ? 'border-indigo-300/70 bg-indigo-500/95 text-white shadow-indigo-950/60' : 'border-zinc-600 bg-zinc-900/95 text-zinc-100 shadow-black/50'" :style="dragGhostStyle" role="status">
      <UiIcon name="folder" class="size-3.5 shrink-0" />
      <span class="truncate">{{ dragOverCategoryName ? `释放以添加 ${draggingStickerIds.length} 张到「${dragOverCategoryName}」` : `拖动 ${draggingStickerIds.length} 张 → 左侧分类` }}</span>
    </div>

    <!-- 分类右键 / 「更多」菜单：按 ID 判断兜底权限，分类改名后仍然有效 -->
    <div v-if="categoryMenu && categoryMenuCategory" ref="categoryMenuRef" class="fixed z-[80] w-56 rounded-xl border border-zinc-700 bg-zinc-900/95 p-1.5 text-xs text-zinc-200 shadow-2xl shadow-black/60 backdrop-blur" :style="categoryMenuStyle" role="menu" aria-label="分类操作" @contextmenu.prevent @pointerdown.stop @keydown="onCategoryMenuKeydown">
      <div class="truncate px-2.5 pb-1 pt-1 text-[11px] font-semibold text-zinc-400">分类：{{ categoryMenuCategory.name }}</div>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-zinc-800 focus:bg-zinc-800 focus:outline-none disabled:cursor-not-allowed disabled:opacity-35" :disabled="!categoryMenuCapabilities.canEdit" @click="editCategoryFromMenu('name')">
        <UiIcon name="edit" class="size-3.5 text-zinc-400" /><span class="flex-1">重命名…</span>
      </button>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-zinc-800 focus:bg-zinc-800 focus:outline-none disabled:cursor-not-allowed disabled:opacity-35" :disabled="!categoryMenuCapabilities.canChangeIcon" @click="editCategoryFromMenu('icon')">
        <UiIcon name="sparkles" class="size-3.5 text-zinc-400" /><span class="flex-1">修改图标…</span>
      </button>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-zinc-800 focus:bg-zinc-800 focus:outline-none disabled:cursor-not-allowed disabled:opacity-35" :disabled="!categoryMenuCapabilities.canEdit" @click="exportCategoryFromMenu()">
        <UiIcon name="save" class="size-3.5 text-sky-300" /><span class="flex-1">导出此分类…</span>
      </button>
      <div class="my-1 h-px bg-zinc-800"></div>
      <div class="rounded-lg px-2.5 py-1.5 text-[11px] leading-relaxed text-zinc-400">
        拖动左侧 <span class="font-semibold text-indigo-200">⠿</span> 调整排序；把表情卡片拖到分类行即可添加到此分类（不会移出其它分类）。
      </div>
      <div class="my-1 h-px bg-zinc-800"></div>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-rose-500/15 hover:text-rose-100 focus:bg-rose-500/15 focus:text-rose-100 focus:outline-none disabled:cursor-not-allowed disabled:text-zinc-600 disabled:hover:bg-transparent" :disabled="!categoryMenuCapabilities.canDelete" title="删除分类…" @click="requestDeleteCategoryFromMenu()">
        <UiIcon name="trash" class="size-3.5" /><span class="flex-1">删除分类</span>
      </button>
    </div>

    <!-- Toast 通知 -->
    <div class="pointer-events-none fixed inset-x-0 top-3 z-[90] flex flex-col items-center gap-2 px-4">
      <TransitionGroup name="toast">
        <div v-for="t in toasts" :key="t.id" class="pointer-events-auto flex w-full max-w-md items-start gap-2.5 rounded-xl border px-3.5 py-2.5 text-xs leading-relaxed shadow-2xl shadow-black/50 backdrop-blur" :class="TOAST_STYLE[t.kind].box" role="status">
          <UiIcon :name="TOAST_STYLE[t.kind].icon" class="mt-0.5 size-4 shrink-0" />
          <span class="min-w-0 flex-1 break-words">{{ t.message }}</span>
          <button type="button" class="shrink-0 opacity-60 transition hover:opacity-100" title="关闭提示" @click="dismissToast(t.id)"><UiIcon name="x" class="size-3.5" /></button>
        </div>
      </TransitionGroup>
    </div>
  </div>
</template>
