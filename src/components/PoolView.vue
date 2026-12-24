<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import {
  cleanupMissingPoolItems,
  ensurePoolThumbs,
  errorMessage,
  formatBytes,
  ignorePoolItems,
  listCachePoolItems,
  poolOriginalUrl,
  poolThumbUrl,
  restorePoolItems,
  togglePoolCategory,
  togglePoolFavorite,
} from "../api/ipc";
import type {
  CategoryDto,
  ListPoolInput,
  PoolBucketKind,
  PoolItemDto,
  PoolPage,
  PoolSortBy,
  PoolStatus,
  PoolSummary,
  PoolToggleResult,
} from "../types/models";
import {
  marqueeHitIds,
  nextMarqueeSelection,
  normalizeMarqueeRect,
  type MainTileDensity,
  type MarqueeRect,
} from "../utils/miniLayout";
import { formatDateTime, isEditableElement } from "../utils/ui";
import {
  isPoolFavoriteLit,
  isPoolTargetLit,
  normalizePoolTargetCategory,
  parsePoolTargetCategoryValue,
  poolFavoriteNextState,
  poolPromotedCategoryText,
  poolTargetNextState,
} from "../utils/poolBadges";
import UiIcon from "./UiIcon.vue";

const props = withDefaults(
  defineProps<{
    categories: CategoryDto[];
    /** 主窗口 QQ 同步 / 瘦身后自增，用于刷新当前池列表。 */
    refreshKey?: number;
  }>(),
  { refreshKey: 0 },
);

type ToastKind = "success" | "error" | "warning" | "info";
const emit = defineEmits<{
  (e: "notify", message: string, kind?: ToastKind): void;
  (e: "library-changed"): void;
  (e: "pending-count", count: number): void;
}>();

const BUCKETS: ReadonlyArray<{ value: PoolBucketKind | "all"; label: string }> = [
  { value: "all", label: "全部来源" },
  { value: "emoji_recv", label: "接收缓存" },
  { value: "marketface", label: "商城表情" },
  { value: "chat_pic", label: "聊天图片" },
  { value: "personal_thumb", label: "缩略图" },
];
const STATUS_OPTIONS: ReadonlyArray<{ value: PoolStatus; label: string }> = [
  { value: "pending", label: "待挑" },
  { value: "promoted", label: "已收入主库" },
  { value: "ignored", label: "已忽略" },
  { value: "missing", label: "已失效" },
];
const SORT_OPTIONS: ReadonlyArray<{ value: PoolSortBy; label: string }> = [
  { value: "mtime_desc", label: "最新缓存优先" },
  { value: "size_desc", label: "体积从大到小" },
  { value: "size_asc", label: "体积从小到大" },
];
const DAY_OPTIONS: ReadonlyArray<{ value: number; label: string }> = [
  { value: 0, label: "全部时间" },
  { value: 7, label: "最近 7 天" },
  { value: 30, label: "最近 30 天" },
  { value: 90, label: "最近 90 天" },
];
const PAGE_SIZES = [24, 48, 60, 100] as const;

function emptySummary(): PoolSummary {
  return { pending: 0, promoted: 0, ignored: 0, missing: 0, total: 0, byBucket: [] };
}

// ── 筛选状态 ──
const searchPath = ref("");
const bucketKind = ref<PoolBucketKind | "all">("all");
const status = ref<PoolStatus>("pending");
const animatedOnly = ref(false);
const hideBmp = ref(true);
const hideLarge = ref(false);
const days = ref(0);
const sortBy = ref<PoolSortBy>("mtime_desc");
const density = ref<MainTileDensity>("normal");
const inspectorOpen = ref(true);
// 「默认收入分类」：null = 不指定分类（仅收入主库）；不自动挑选任何分类，也不持久化旧的内置兜底。
const targetCategoryId = ref<number | null>(null);

// ── 数据状态 ──
const items = ref<PoolItemDto[]>([]);
const total = ref(0);
const summary = ref<PoolSummary>(emptySummary());
const page = ref(0);
const pageSize = ref(48);
const loading = ref(false);
const busy = ref(false);
const loadError = ref("");
const selectedIds = ref<number[]>([]);
const hoveredId = ref<number | null>(null);
const selectedSet = computed(() => new Set(selectedIds.value));
const selectedCount = computed(() => selectedIds.value.length);
const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize.value)));
const rangeText = computed(() => {
  if (total.value === 0) return "共 0 条";
  const from = page.value * pageSize.value + 1;
  const to = Math.min(total.value, from + items.value.length - 1);
  return `第 ${from}–${to} 条，共 ${total.value} 条`;
});
const gridStyle = computed(() => ({
  gridTemplateColumns: `repeat(auto-fill, minmax(${density.value === "compact" ? 96 : density.value === "large" ? 196 : 138}px, 1fr))`,
}));
const bucketCounts = computed(() => {
  const map: Record<string, number> = {};
  for (const row of summary.value.byBucket) map[row.bucketKind] = row.count;
  return map;
});
const selectedItems = computed(() => items.value.filter((it) => selectedSet.value.has(it.id)));
// 批量角标的亮暗：全部选中项已点亮 → 点击为熄灭；否则点击为点亮（混合时统一点亮，不误伤已亮项）。
const selectedFavoriteLit = computed(() => selectedItems.value.length > 0 && selectedItems.value.every((it) => isFavoriteLit(it)));
const selectedTargetLit = computed(() => selectedItems.value.length > 0 && selectedItems.value.every((it) => isTargetLit(it)));
const ignoreIds = computed(() => selectedItems.value.filter((it) => it.status === "pending" || it.status === "missing").map((it) => it.id));
const restoreIds = computed(() => selectedItems.value.filter((it) => it.status === "ignored").map((it) => it.id));
const activeItem = computed<PoolItemDto | null>(() => {
  if (hoveredId.value !== null) {
    const hovered = items.value.find((it) => it.id === hoveredId.value);
    if (hovered) return hovered;
  }
  const selected = selectedItems.value;
  return selected.length > 0 ? selected[0] : null;
});

function bucketLabel(kind: string): string {
  return BUCKETS.find((b) => b.value === kind)?.label ?? kind;
}
function statusLabel(value: string): string {
  return STATUS_OPTIONS.find((s) => s.value === value)?.label ?? value;
}
function categoryOptionLabel(cat: CategoryDto): string {
  return `${cat.icon ? cat.icon + " " : ""}${cat.name}`;
}
watch(
  () => props.categories,
  (list) => {
    // 默认目标是用户的真实分类；若当前选中的分类被删除（或刷新后已不存在），安全回退为「不指定分类」，不报错、不擅自改选别的分类。
    targetCategoryId.value = normalizePoolTargetCategory(targetCategoryId.value, list);
  },
  { immediate: true },
);

// ── 缩略图按需补全 + 防死循环三态回退（缩略图 → 原图 → 报错占位） ──
const thumbAsked = reactive(new Set<number>());
const brokenThumbs = reactive(new Set<number>());
const brokenOriginals = reactive(new Set<number>());
const thumbError = ref("");
const refreshing = ref(false);
function thumbSrc(item: PoolItemDto): string | null {
  if (brokenThumbs.has(item.id) || item.width === 0) return null;
  return poolThumbUrl(item);
}
/** 原图只在缩略图读取/重建失败（width=0 或 brokenThumbs）时按需兜底，绝不让整页 GIF 默认直读原图。 */
function originalFallbackSrc(item: PoolItemDto): string | null {
  if (item.status === "missing" || brokenOriginals.has(item.id)) return null;
  if (!brokenThumbs.has(item.id) && item.width !== 0) return null;
  return poolOriginalUrl(item);
}
function cardThumbSrc(item: PoolItemDto): string | null {
  return item.status === "missing" ? null : thumbSrc(item);
}
function cardOriginalSrc(item: PoolItemDto): string | null {
  return originalFallbackSrc(item);
}
function cardPlaceholder(item: PoolItemDto): string {
  if (item.status === "missing") return "原缓存已被 QQ 清理";
  if (brokenOriginals.has(item.id)) return item.width === 0 ? "无法解码预览" : "原图也无法读取";
  return "缩略图生成中…";
}
function repairThumbInBackground(id: number) {
  const item = items.value.find((it) => it.id === id);
  if (!item || item.status === "missing" || item.width === 0 || thumbAsked.has(id)) return;
  void requestThumbs([id]);
}
function onThumbError(id: number) {
  brokenThumbs.add(id);
  repairThumbInBackground(id);
}
function onOriginalError(id: number) {
  brokenOriginals.add(id);
}

let loadSeq = 0;
let searchTimer: number | undefined;
async function loadPage(opts: { silent?: boolean; skipThumbRequest?: boolean } = {}) {
  const seq = ++loadSeq;
  if (!opts.silent) {
    loading.value = true;
    loadError.value = "";
  }
  try {
    const input: ListPoolInput = {
      status: status.value,
      bucketKind: bucketKind.value === "all" ? null : bucketKind.value,
      animatedOnly: animatedOnly.value || undefined,
      excludeFormats: hideBmp.value ? ["bmp"] : undefined,
      hideLargeScreenshots: hideLarge.value || undefined,
      maxDays: days.value > 0 ? days.value : null,
      sortBy: sortBy.value,
      searchPath: searchPath.value.trim() || null,
      limit: pageSize.value,
      offset: page.value * pageSize.value,
    };
    const res: PoolPage = await listCachePoolItems(input);
    if (seq !== loadSeq) return;
    const maxPage = Math.max(0, Math.ceil(res.total / pageSize.value) - 1);
    if (page.value > maxPage) {
      page.value = maxPage;
      await loadPage(opts);
      return;
    }
    items.value = res.items;
    total.value = res.total;
    summary.value = res.summary;
    emit("pending-count", res.summary.pending);
    const visible = new Set(res.items.map((it) => it.id));
    selectedIds.value = selectedIds.value.filter((id) => visible.has(id));
    if (hoveredId.value !== null && !visible.has(hoveredId.value)) hoveredId.value = null;
    const needThumbs = res.items
      .filter(
        (it) =>
          it.status !== "missing" &&
          it.width !== 0 &&
          (brokenThumbs.has(it.id) || !it.thumbAbsPath || it.width === null || it.height === null || it.isAnimated === null) &&
          !thumbAsked.has(it.id),
      )
      .map((it) => it.id);
    if (!opts.skipThumbRequest && needThumbs.length > 0) void requestThumbs(needThumbs);
  } catch (e) {
    if (seq === loadSeq && !opts.silent) loadError.value = errorMessage(e);
  } finally {
    if (seq === loadSeq && !opts.silent) loading.value = false;
  }
}
async function requestThumbs(ids: number[], opts: { forceRetry?: boolean; announce?: boolean } = {}) {
  const unique = Array.from(new Set(ids));
  if (unique.length === 0) return;
  for (const id of unique) thumbAsked.add(id);
  try {
    const res = await ensurePoolThumbs(unique, opts.forceRetry === true);
    if (res.generated > 0) {
      for (const id of unique) brokenThumbs.delete(id);
    }
    if (res.failed > 0) {
      const message = `${res.failed} 张图片重建或读取失败，已按需回退原图或标记为「无法解码预览」`;
      thumbError.value = message;
      if (opts.announce) emit("notify", message, "warning");
    }
    if (res.generated > 0 || res.failed > 0) await loadPage({ silent: true });
  } catch (e) {
    // 请求本身失败不能静默拉黑：撤销已请求标记，下次加载仍可重试；同时在界面显示错误。
    for (const id of unique) thumbAsked.delete(id);
    const message = `缩略图补全失败：${errorMessage(e)}`;
    thumbError.value = message;
    if (opts.announce) emit("notify", message, "error");
  }
}

/** 「刷新」专用：清空前端失败/已请求缓存，重载当前页，并对当前页显式 forceRetry 校验/重建。 */
async function refreshPool() {
  if (loading.value || refreshing.value || busy.value) return;
  refreshing.value = true;
  thumbError.value = "";
  brokenThumbs.clear();
  brokenOriginals.clear();
  thumbAsked.clear();
  try {
    await loadPage({ skipThumbRequest: true });
    if (loadError.value) return;
    const ids = items.value.filter((it) => it.status !== "missing").map((it) => it.id);
    if (ids.length > 0) await requestThumbs(ids, { forceRetry: true, announce: true });
  } finally {
    refreshing.value = false;
  }
}

function resetViewForFilter() {
  page.value = 0;
  selectedIds.value = [];
  lastClickedIndex = null;
  hoveredId.value = null;
  ctxMenu.value = null;
  thumbAsked.clear();
  brokenThumbs.clear();
  brokenOriginals.clear();
  thumbError.value = "";
  void loadPage();
}
watch([bucketKind, status, animatedOnly, hideBmp, hideLarge, days, sortBy, pageSize, density], resetViewForFilter);
watch(searchPath, () => {
  if (searchTimer !== undefined) window.clearTimeout(searchTimer);
  searchTimer = window.setTimeout(() => {
    searchTimer = undefined;
    resetViewForFilter();
  }, 280);
});
watch(
  () => props.refreshKey,
  () => {
    thumbAsked.clear();
    brokenThumbs.clear();
    brokenOriginals.clear();
    thumbError.value = "";
    void loadPage({ silent: true });
  },
);

// ── 选择与框选 ──
let lastClickedIndex: number | null = null;
let suppressClickUntil = 0;
const mainRef = ref<HTMLElement | null>(null);
const gridRef = ref<HTMLElement | null>(null);
const marqueeRect = ref<MarqueeRect | null>(null);
const marqueeStyle = computed(() => {
  const r = marqueeRect.value;
  if (!r) return undefined;
  return { left: `${r.left}px`, top: `${r.top}px`, width: `${Math.max(0, r.right - r.left)}px`, height: `${Math.max(0, r.bottom - r.top)}px` };
});

function contentPoint(clientX: number, clientY: number): { x: number; y: number } | null {
  const main = mainRef.value;
  if (!main) return null;
  const bounds = main.getBoundingClientRect();
  return { x: clientX - bounds.left + main.scrollLeft, y: clientY - bounds.top + main.scrollTop };
}
function readMarqueeCards(): Array<{ id: number; rect: MarqueeRect }> {
  const grid = gridRef.value;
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
interface MarqueeSession {
  pointerId: number;
  startContentX: number;
  startContentY: number;
  pointerContentX: number;
  pointerContentY: number;
  startClientX: number;
  startClientY: number;
  clientX: number;
  clientY: number;
  toggle: boolean;
  baseSelection: number[];
  rafId: number | null;
}
let pendingDrag: { pointerId: number; startContentX: number; startContentY: number; startClientX: number; startClientY: number; toggle: boolean } | null = null;
let marqueeSession: MarqueeSession | null = null;

function onMainPointerDown(event: PointerEvent) {
  if (!event.isPrimary || event.button !== 0 || busy.value || loading.value || marqueeSession) return;
  const main = mainRef.value;
  const grid = gridRef.value;
  const target = event.target;
  if (!main || !grid || !(target instanceof Element)) return;
  if (target.closest('button,select,input,textarea,a,[role="button"],label')) return;
  const bounds = main.getBoundingClientRect();
  const hitX = event.clientX - bounds.left - main.clientLeft;
  const hitY = event.clientY - bounds.top - main.clientTop;
  if (hitX < 0 || hitY < 0 || hitX >= main.clientWidth || hitY >= main.clientHeight) return;
  if (ctxMenu.value) { ctxMenu.value = null; return; }
  const point = contentPoint(event.clientX, event.clientY);
  if (!point) return;
  pendingDrag = {
    pointerId: event.pointerId,
    startContentX: point.x,
    startContentY: point.y,
    startClientX: event.clientX,
    startClientY: event.clientY,
    toggle: event.shiftKey || event.ctrlKey || event.metaKey,
  };
}
function applyMarquee(session: MarqueeSession) {
  const rect = normalizeMarqueeRect(session.startContentX, session.startContentY, session.pointerContentX, session.pointerContentY);
  marqueeRect.value = rect;
  const desired = new Set(nextMarqueeSelection(session.baseSelection, marqueeHitIds(rect, readMarqueeCards()), session.toggle));
  selectedIds.value = items.value.filter((it) => desired.has(it.id)).map((it) => it.id);
  lastClickedIndex = null;
}
function tickMarquee(session: MarqueeSession) {
  if (marqueeSession !== session) return;
  session.rafId = null;
  const main = mainRef.value;
  if (!main) { finishMarquee(true); return; }
  const bounds = main.getBoundingClientRect();
  const edge = 40;
  const step = 18;
  const nearTop = session.clientY < bounds.top + edge;
  const nearBottom = session.clientY > bounds.bottom - edge;
  if (nearTop) main.scrollTop = Math.max(0, main.scrollTop - step);
  else if (nearBottom) main.scrollTop = Math.min(Math.max(0, main.scrollHeight - main.clientHeight), main.scrollTop + step);
  const point = contentPoint(session.clientX, session.clientY);
  if (point) {
    session.pointerContentX = point.x;
    session.pointerContentY = point.y;
  }
  applyMarquee(session);
  session.rafId = window.requestAnimationFrame(() => tickMarquee(session));
}
function onWindowPointerMove(event: PointerEvent) {
  if (pendingDrag && !marqueeSession) {
    if (event.pointerId !== pendingDrag.pointerId) return;
    const dx = event.clientX - pendingDrag.startClientX;
    const dy = event.clientY - pendingDrag.startClientY;
    if (Math.hypot(dx, dy) < 6) return;
    const drag = pendingDrag;
    pendingDrag = null;
    suppressClickUntil = performance.now() + 400;
    const main = mainRef.value;
    if (!main) return;
    const session: MarqueeSession = {
      pointerId: drag.pointerId,
      startContentX: drag.startContentX,
      startContentY: drag.startContentY,
      pointerContentX: drag.startContentX,
      pointerContentY: drag.startContentY,
      startClientX: drag.startClientX,
      startClientY: drag.startClientY,
      clientX: event.clientX,
      clientY: event.clientY,
      toggle: drag.toggle,
      baseSelection: [...selectedIds.value],
      rafId: null,
    };
    marqueeSession = session;
    try { main.setPointerCapture(event.pointerId); } catch { /* 捕获不可用时仍由窗口级监听跟踪 */ }
    const point = contentPoint(event.clientX, event.clientY);
    if (point) { session.pointerContentX = point.x; session.pointerContentY = point.y; }
    applyMarquee(session);
    session.rafId = window.requestAnimationFrame(() => tickMarquee(session));
    return;
  }
  if (!marqueeSession || event.pointerId !== marqueeSession.pointerId) return;
  marqueeSession.clientX = event.clientX;
  marqueeSession.clientY = event.clientY;
  const point = contentPoint(event.clientX, event.clientY);
  if (point) {
    marqueeSession.pointerContentX = point.x;
    marqueeSession.pointerContentY = point.y;
  }
  applyMarquee(marqueeSession);
}
function releaseCurrentMarquee() {
  const session = marqueeSession;
  marqueeSession = null;
  if (!session) return;
  if (session.rafId !== null) window.cancelAnimationFrame(session.rafId);
  const main = mainRef.value;
  try { if (main?.hasPointerCapture(session.pointerId)) main.releasePointerCapture(session.pointerId); } catch { /* ignore */ }
  marqueeRect.value = null;
}
function finishMarquee(restore = false) {
  const session = marqueeSession;
  if (!session) return;
  if (restore) selectedIds.value = [...session.baseSelection];
  releaseCurrentMarquee();
}
function onWindowPointerUp(event: PointerEvent) {
  if (pendingDrag && event.pointerId === pendingDrag.pointerId) pendingDrag = null;
  if (!marqueeSession || event.pointerId !== marqueeSession.pointerId) return;
  suppressClickUntil = performance.now() + 400;
  finishMarquee();
}
function onWindowPointerCancel(event: PointerEvent) {
  if (pendingDrag && event.pointerId === pendingDrag.pointerId) pendingDrag = null;
  if (marqueeSession && event.pointerId === marqueeSession.pointerId) finishMarquee(true);
}

function onCardClick(index: number, event: MouseEvent | KeyboardEvent) {
  if (performance.now() < suppressClickUntil) return;
  const item = items.value[index];
  if (!item) return;
  const id = item.id;
  const current = new Set(selectedIds.value);
  if (event.shiftKey && lastClickedIndex !== null) {
    const start = Math.min(lastClickedIndex, index);
    const end = Math.max(lastClickedIndex, index);
    if (!(event.ctrlKey || event.metaKey)) current.clear();
    for (const it of items.value.slice(start, end + 1)) current.add(it.id);
    selectedIds.value = items.value.filter((it) => current.has(it.id)).map((it) => it.id);
    return;
  }
  if (event.ctrlKey || event.metaKey) {
    if (current.has(id)) current.delete(id); else current.add(id);
    selectedIds.value = items.value.filter((it) => current.has(it.id)).map((it) => it.id);
    lastClickedIndex = index;
    return;
  }
  selectedIds.value = [id];
  lastClickedIndex = index;
}
function clearSelection() {
  selectedIds.value = [];
  lastClickedIndex = null;
}
function onWindowKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape" && ctxMenu.value) {
    event.preventDefault();
    ctxMenu.value = null;
    return;
  }
  if (event.key === "Escape" && marqueeSession) {
    event.preventDefault();
    event.stopImmediatePropagation();
    finishMarquee(true);
    return;
  }
  const editable = isEditableElement(event.target);
  const mod = event.ctrlKey || event.metaKey;
  if (mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "a") {
    if (editable || busy.value || loading.value || marqueeSession) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    // 只选中当前页已加载的条目。
    selectedIds.value = items.value.map((it) => it.id);
    ctxMenu.value = null;
    return;
  }
  if (event.key === "Escape" && !editable && !mod) {
    if (selectedIds.value.length > 0) {
      event.preventDefault();
      clearSelection();
    } else if (ctxMenu.value) {
      ctxMenu.value = null;
    }
  }
}

// ── 右键菜单 ──
const ctxMenu = ref<{ itemId: number; x: number; y: number } | null>(null);
const ctxItem = computed(() => (ctxMenu.value ? items.value.find((it) => it.id === ctxMenu.value!.itemId) ?? null : null));
function openCtx(item: PoolItemDto, event: MouseEvent) {
  if (!selectedSet.value.has(item.id)) {
    selectedIds.value = [item.id];
    lastClickedIndex = items.value.findIndex((it) => it.id === item.id);
  }
  ctxMenu.value = {
    itemId: item.id,
    x: Math.max(8, Math.min(event.clientX, window.innerWidth - 236)),
    y: Math.max(8, Math.min(event.clientY, window.innerHeight - 232)),
  };
}

// ── 悬浮角标：❤️ 收藏 / ⭐ 所选分类开关 / 忽略 / 恢复 / 清理 ──
// 两个角标完全独立：❤️ 只写 stickers.is_favorite（未入库时一并收入主库且不指定分类，绝不绑定名字带红心的分类）；
// ⭐ 只增删「当前默认收入分类」的归属（多对多，不影响其它分类）；分类名前的图标只是装饰，与角标无关。
const targetCategory = computed(() => (targetCategoryId.value !== null ? props.categories.find((c) => c.id === targetCategoryId.value) ?? null : null));
const targetCategoryName = computed(() => targetCategory.value?.name ?? "");
function onTargetCategoryChange(event: Event) {
  const raw = (event.target as HTMLSelectElement).value;
  targetCategoryId.value = parsePoolTargetCategoryValue(raw, props.categories);
}
function isFavoriteLit(item: PoolItemDto): boolean {
  return isPoolFavoriteLit(item);
}
function isTargetLit(item: PoolItemDto): boolean {
  return isPoolTargetLit(item, targetCategoryId.value);
}
function favoriteAria(item: PoolItemDto): string {
  return isFavoriteLit(item) ? "取消收藏" : "收藏";
}
function favoriteTitle(item: PoolItemDto): string {
  return isFavoriteLit(item)
    ? "❤️ 已收藏 · 点击取消收藏（表情仍在主库，不影响任何分类）"
    : "❤️ 收藏（只点亮智能视图「收藏」；还没进主库会一并收入主库，不指定分类）";
}
function targetAria(item: PoolItemDto): string {
  if (targetCategoryId.value === null) return isTargetLit(item) ? "已在主库（不指定分类）" : "仅收入主库（不指定分类）";
  return isTargetLit(item) ? `从分类「${targetCategoryName.value}」移出` : `加入所选分类「${targetCategoryName.value}」`;
}
function targetTitle(item: PoolItemDto): string {
  const lit = isTargetLit(item);
  if (targetCategoryId.value === null) {
    return lit ? "⭐ 已在主库（不指定分类）· 点亮状态保持不变" : "⭐ 仅收入主库（不指定分类）· 可在「全部 / 最近」找到";
  }
  return lit
    ? `⭐ 已加入「${targetCategoryName.value}」· 点击从该分类移出（其它分类保留）`
    : `⭐ 加入默认收入分类「${targetCategoryName.value}」（不影响其它分类与收藏）`;
}
function promotedCategoryText(item: PoolItemDto): string {
  return poolPromotedCategoryText(item, props.categories);
}
function summarizeToggleIssues(res: PoolToggleResult): string {
  const parts: string[] = [];
  if (res.missing > 0) parts.push(`${res.missing} 张的原缓存已被 QQ 清理，已标记失效`);
  if (res.failed > 0) parts.push(`${res.failed} 张无法识别或读取失败`);
  return parts.join("，");
}
async function toggleFavoriteFor(ids: number[], next: boolean) {
  if (busy.value) return;
  const unique = Array.from(new Set(ids));
  if (unique.length === 0) return;
  busy.value = true;
  ctxMenu.value = null;
  try {
    const res = await togglePoolFavorite(unique, next);
    const issues = summarizeToggleIssues(res);
    if (issues) emit("notify", `${next ? "收藏" : "取消收藏"}：${issues}${res.changed > 0 ? "；其余已更新" : ""}`, "warning");
    else if (next) {
      if (res.promoted > 0) emit("notify", `已收藏，其中 ${res.promoted} 张新收入主库（不指定分类，可在「全部 / 最近」找到）`, "success");
      else emit("notify", "已收藏（只点亮智能视图「收藏」，不会改动分类归属）", "success");
    } else {
      emit("notify", res.changed === 0 ? "这些表情目前没有收藏" : "已取消收藏（表情仍保留在主库，分类归属不变）", res.changed === 0 ? "info" : "success");
    }
    if (res.changed > 0 || res.promoted > 0) emit("library-changed");
    await loadPage({ silent: true });
  } catch (e) {
    emit("notify", `${next ? "收藏" : "取消收藏"}失败：${errorMessage(e)}`, "error");
  } finally {
    busy.value = false;
  }
}
async function toggleTargetFor(ids: number[], next: boolean) {
  if (busy.value) return;
  const unique = Array.from(new Set(ids));
  if (unique.length === 0) return;
  const categoryId = targetCategoryId.value;
  const categoryName = targetCategoryName.value;
  busy.value = true;
  ctxMenu.value = null;
  try {
    const res = await togglePoolCategory(unique, categoryId, next);
    const issues = summarizeToggleIssues(res);
    if (issues) {
      emit("notify", `${categoryId === null ? "收入主库" : next ? `加入「${categoryName}」` : `从「${categoryName}」移出`}：${issues}`, "warning");
    } else if (categoryId === null) {
      if (res.promoted > 0) emit("notify", `已收入主库 ${res.promoted} 张（不指定分类，可在「全部 / 最近」找到）`, "success");
      else emit("notify", "已在主库中（不指定分类），点亮状态保持不变～", "info");
    } else if (next) {
      if (res.changed === 0) emit("notify", `这些表情已经属于「${categoryName}」，其它分类归属没有变化`, "info");
      else if (res.promoted > 0) emit("notify", `已收入主库并加入「${categoryName}」（新增 ${res.promoted} 张，不设为收藏）`, "success");
      else emit("notify", `已加入「${categoryName}」（可同时属于多个分类，其它归属保留）`, "success");
    } else {
      emit("notify", res.changed === 0 ? `这些表情本来就不在「${categoryName}」中` : `已从「${categoryName}」移出（表情与其它分类归属保留，收藏不受影响）`, res.changed === 0 ? "info" : "success");
    }
    if (res.changed > 0 || res.promoted > 0) emit("library-changed");
    await loadPage({ silent: true });
  } catch (e) {
    emit("notify", `${categoryId === null ? "收入主库" : `更新「${categoryName}」归属`}失败：${errorMessage(e)}`, "error");
  } finally {
    busy.value = false;
  }
}
async function ignoreIdsNow(ids: number[]) {
  if (busy.value) return;
  const unique = Array.from(new Set(ids));
  if (unique.length === 0) { emit("notify", "请选择待挑或已失效的条目", "info"); return; }
  busy.value = true;
  ctxMenu.value = null;
  try {
    const changed = await ignorePoolItems(unique);
    emit("notify", `已忽略 ${changed} 张（仅更新索引状态，不删除 QQ 原文件）`, "success");
    selectedIds.value = [];
    lastClickedIndex = null;
    await loadPage({ silent: true });
  } catch (e) {
    emit("notify", `忽略失败：${errorMessage(e)}`, "error");
  } finally {
    busy.value = false;
  }
}
async function restoreIdsNow(ids: number[]) {
  if (busy.value) return;
  const unique = Array.from(new Set(ids));
  if (unique.length === 0) { emit("notify", "请选择已忽略的条目", "info"); return; }
  busy.value = true;
  ctxMenu.value = null;
  try {
    const changed = await restorePoolItems(unique);
    emit("notify", `已恢复 ${changed} 张到待挑`, "success");
    selectedIds.value = [];
    lastClickedIndex = null;
    await loadPage({ silent: true });
  } catch (e) {
    emit("notify", `恢复失败：${errorMessage(e)}`, "error");
  } finally {
    busy.value = false;
  }
}
async function cleanupMissing() {
  if (busy.value) return;
  busy.value = true;
  ctxMenu.value = null;
  try {
    const res = await cleanupMissingPoolItems();
    emit("notify", `已清理 ${res.removed} 条失效索引${res.thumbsRemoved > 0 ? `，移除 ${res.thumbsRemoved} 个孤儿缩略图` : ""}（不触碰 QQ 源目录）`, "success");
    selectedIds.value = [];
    lastClickedIndex = null;
    await loadPage({ silent: true });
  } catch (e) {
    emit("notify", `清理失效索引失败：${errorMessage(e)}`, "error");
  } finally {
    busy.value = false;
  }
}
function onCardFavorite(item: PoolItemDto) {
  void toggleFavoriteFor([item.id], poolFavoriteNextState([item]));
}
function onCardTarget(item: PoolItemDto) {
  // 「不指定分类」只做「收入主库」，已在主库保持点亮；选了具体分类则按该卡当前亮暗取反。
  void toggleTargetFor([item.id], poolTargetNextState([item], targetCategoryId.value));
}
function onInspectorFavorite() {
  const item = activeItem.value;
  if (item) onCardFavorite(item);
}
function onInspectorTarget() {
  const item = activeItem.value;
  if (item) onCardTarget(item);
}
function toggleSelectedFavorite() {
  void toggleFavoriteFor(selectedIds.value, poolFavoriteNextState(selectedItems.value));
}
function toggleSelectedTarget() {
  void toggleTargetFor(selectedIds.value, poolTargetNextState(selectedItems.value, targetCategoryId.value));
}
function onIgnoreClick(item: PoolItemDto) { void ignoreIdsNow([item.id]); }
function onRestoreClick(item: PoolItemDto) { void restoreIdsNow([item.id]); }
function ctxAction(action: "favorite" | "category" | "ignore" | "restore") {
  const item = ctxItem.value;
  ctxMenu.value = null;
  if (!item) return;
  if (action === "favorite") onCardFavorite(item);
  else if (action === "category") onCardTarget(item);
  else if (action === "ignore") onIgnoreClick(item);
  else onRestoreClick(item);
}

// ── 分页 ──
function goToPage(next: number) {
  const clamped = Math.max(0, Math.min(totalPages.value - 1, next));
  if (clamped === page.value) return;
  page.value = clamped;
  selectedIds.value = [];
  lastClickedIndex = null;
  hoveredId.value = null;
  ctxMenu.value = null;
  void loadPage();
}

// ── 检查器预览：动图用原文件播放，失败降到缩略图/占位 ──
const previewOriginalFailed = ref(false);
const previewBroken = ref(false);
watch(
  () => activeItem.value?.id,
  () => {
    previewOriginalFailed.value = false;
    previewBroken.value = false;
  },
);
const previewSrc = computed<string | null>(() => {
  const item = activeItem.value;
  if (!item || previewBroken.value || item.status === "missing") return null;
  if (item.isAnimated) {
    if (!previewOriginalFailed.value) return poolOriginalUrl(item);
    return thumbSrc(item);
  }
  return thumbSrc(item) ?? (brokenOriginals.has(item.id) ? null : poolOriginalUrl(item));
});
function previewUnavailableText(): string {
  const item = activeItem.value;
  if (!item) return "";
  if (item.status === "missing") return "原缓存已被 QQ 清理，预览不可用";
  if (previewBroken.value || brokenOriginals.has(item.id) || brokenThumbs.has(item.id) || item.width === 0) {
    return item.width === 0 ? "无法解码预览" : "缩略图与原图均无法读取";
  }
  return "缩略图正在生成或暂不可用";
}
function onPreviewError() {
  const item = activeItem.value;
  if (!item) return;
  if (item.isAnimated && !previewOriginalFailed.value) {
    previewOriginalFailed.value = true;
    return;
  }
  const thumb = thumbSrc(item);
  if (thumb) {
    brokenThumbs.add(item.id);
    repairThumbInBackground(item.id);
    return;
  }
  brokenOriginals.add(item.id);
  previewBroken.value = true;
}
function cardTooltip(item: PoolItemDto): string {
  const lines = [item.originalPath, `${item.format.toUpperCase()} · ${formatBytes(item.fileSize)}`, `${item.width ?? "?"} × ${item.height ?? "?"}`, `状态：${statusLabel(item.status)}`];
  if (item.promotedInLibrary) {
    lines.push(`主库收藏：${item.promotedIsFavorite ? "已收藏" : "未收藏"}`, `所属分类：${promotedCategoryText(item)}`);
  }
  return lines.join("\n");
}

onMounted(() => {
  window.addEventListener("keydown", onWindowKeydown, true);
  window.addEventListener("pointermove", onWindowPointerMove);
  window.addEventListener("pointerup", onWindowPointerUp);
  window.addEventListener("pointercancel", onWindowPointerCancel);
  void loadPage();
});
onUnmounted(() => {
  window.removeEventListener("keydown", onWindowKeydown, true);
  window.removeEventListener("pointermove", onWindowPointerMove);
  window.removeEventListener("pointerup", onWindowPointerUp);
  window.removeEventListener("pointercancel", onWindowPointerCancel);
  if (searchTimer !== undefined) window.clearTimeout(searchTimer);
  pendingDrag = null;
  releaseCurrentMarquee();
});
</script>

<template>
  <div class="relative flex min-h-0 min-w-0 flex-1 flex-col bg-zinc-950">
    <!-- 顶部筛选条 -->
    <div class="shrink-0 space-y-2.5 border-b border-zinc-800/70 px-4 py-3">
      <div class="flex flex-wrap items-center gap-x-2.5 gap-y-1.5">
        <h2 class="flex items-center gap-1.5 text-sm font-semibold text-white">
          <UiIcon name="sparkles" class="size-4 text-amber-300" />
          QQ 淘金池
          <span class="rounded-full bg-amber-500/15 px-2 py-0.5 text-[10px] font-medium text-amber-200 ring-1 ring-inset ring-amber-400/30">零拷贝只读索引</span>
        </h2>
        <span class="rounded-full bg-zinc-800/80 px-2 py-0.5 text-[11px] tabular-nums text-zinc-300" title="不影响精选主库的表情总数">待挑 {{ summary.pending }} 条 · 不计入精选总数</span>
        <span v-if="loading" class="inline-flex items-center gap-1 text-[11px] text-zinc-500"><span class="size-3 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>加载中…</span>
      </div>
      <div class="flex flex-wrap items-center gap-1.5" role="tablist" aria-label="淘金池状态切换">
        <button v-for="opt in STATUS_OPTIONS" :key="opt.value" type="button" role="tab" :aria-selected="status === opt.value" class="inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-xs transition" :class="status === opt.value ? 'border-indigo-400/60 bg-indigo-500/20 font-medium text-indigo-50' : 'border-zinc-800 bg-zinc-900/70 text-zinc-300 hover:border-zinc-600 hover:text-white'" @click="status = opt.value">
          <span>{{ opt.label }}</span>
          <span class="rounded-full bg-zinc-950/60 px-1.5 py-0.5 text-[10px] tabular-nums text-zinc-400">{{ summary[opt.value] }}</span>
        </button>
      </div>
      <div class="flex flex-wrap items-center gap-2">
        <div class="relative min-w-[200px] flex-1">
          <UiIcon name="search" class="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-zinc-500" />
          <input v-model="searchPath" type="search" placeholder="按缓存原路径搜索，如 emoji_recv / 关键词…" autocomplete="off" spellcheck="false" aria-label="搜索缓存原路径" class="h-9 w-full rounded-lg border border-zinc-700/80 bg-zinc-900/80 pl-9 pr-3 text-xs text-zinc-100 placeholder:text-zinc-500 outline-none transition focus:border-indigo-500" />
        </div>
        <select v-model="bucketKind" class="h-9 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" aria-label="桶筛选" title="按来源桶筛选">
          <option v-for="b in BUCKETS" :key="b.value" :value="b.value">{{ b.label }}{{ b.value === "all" ? "" : `（${bucketCounts[b.value] ?? 0}）` }}</option>
        </select>
        <select v-model.number="days" class="h-9 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" aria-label="时间窗" title="按缓存修改时间筛选">
          <option v-for="d in DAY_OPTIONS" :key="d.value" :value="d.value">{{ d.label }}</option>
        </select>
        <select v-model="sortBy" class="h-9 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-xs text-zinc-200 outline-none transition focus:border-indigo-500" aria-label="排序方式" title="排序方式">
          <option v-for="s in SORT_OPTIONS" :key="s.value" :value="s.value">{{ s.label }}</option>
        </select>
      </div>
      <div class="flex flex-wrap items-center gap-2 text-[11px]">
        <label class="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-zinc-300 transition has-[:checked]:border-indigo-400/60 has-[:checked]:bg-indigo-500/15 has-[:checked]:text-indigo-100">
          <input v-model="animatedOnly" type="checkbox" class="size-3.5 accent-indigo-500" />仅动图</label>
        <label class="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-zinc-300 transition has-[:checked]:border-indigo-400/60 has-[:checked]:bg-indigo-500/15 has-[:checked]:text-indigo-100" title="BMP 通常是低清缓存，默认隐藏">
          <input v-model="hideBmp" type="checkbox" class="size-3.5 accent-indigo-500" />隐藏 BMP</label>
        <label class="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-900/80 px-2.5 text-zinc-300 transition has-[:checked]:border-indigo-400/60 has-[:checked]:bg-indigo-500/15 has-[:checked]:text-indigo-100" title="隐藏长边超过 1080 或宽高比大于 2.5 的超大截图">
          <input v-model="hideLarge" type="checkbox" class="size-3.5 accent-indigo-500" />隐藏超大截图</label>
        <span class="mx-0.5 hidden h-4 w-px bg-zinc-800 sm:block"></span>
        <label class="inline-flex items-center gap-1.5 text-zinc-400">
          默认收入分类
          <select :value="targetCategoryId === null ? '' : String(targetCategoryId)" class="h-8 max-w-[190px] rounded-lg border border-zinc-700 bg-zinc-900 px-2 text-[11px] text-zinc-100 outline-none transition focus:border-amber-400 disabled:opacity-40" :disabled="busy || categories.length === 0" aria-label="默认收入分类" title="卡片上的 ⭐ 跟随这里：选中某个分类后，点 ⭐ 就把图片加入该分类；选「不指定分类」则只收入主库。切换后每张卡的 ⭐ 会实时更新。" @change="onTargetCategoryChange">
            <option value="">不指定分类</option>
            <option v-for="cat in categories" :key="cat.id" :value="String(cat.id)">{{ categoryOptionLabel(cat) }}</option>
          </select>
        </label>
        <span class="hidden items-center gap-1 text-[10px] text-zinc-500 sm:inline-flex" title="❤️ 只管智能视图「收藏」，未入库时一并收入主库且不指定分类；⭐ 只管上方所选分类，一张图可同时属于多个分类"><span aria-hidden="true" class="text-rose-300">❤️</span>收藏独立于<span aria-hidden="true" class="text-amber-300">⭐</span>分类</span>
        <span class="mx-0.5 hidden h-4 w-px bg-zinc-800 sm:block"></span>
        <span class="text-zinc-500">密度</span>
        <div class="inline-flex items-center rounded-md border border-zinc-700 bg-zinc-900 p-0.5" role="group" aria-label="卡片密度">
          <button v-for="d in (['compact', 'normal', 'large'] as const)" :key="d" type="button" class="inline-flex h-6 items-center rounded px-2 transition" :class="density === d ? 'bg-indigo-500/25 font-medium text-indigo-100' : 'text-zinc-400 hover:text-white'" :aria-pressed="density === d" @click="density = d">{{ d === "compact" ? "紧凑" : d === "normal" ? "标准" : "大图" }}</button>
        </div>
        <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-zinc-300 transition hover:border-zinc-500 hover:text-white" :aria-pressed="inspectorOpen" :class="inspectorOpen ? '' : 'border-indigo-400/40 bg-indigo-500/10 text-indigo-100'" @click="inspectorOpen = !inspectorOpen">
          <UiIcon name="eye" class="size-3.5" />{{ inspectorOpen ? "收起检查器" : "展开检查器" }}
        </button>
        <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:opacity-40" :disabled="loading || busy || refreshing" title="刷新淘金池列表并强制重建当前页失效缩略图" @click="refreshPool">
          <UiIcon name="refresh" class="size-3.5" :class="{ 'animate-spin': loading || refreshing }" />刷新
        </button>
        <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-zinc-300 transition hover:border-rose-400/60 hover:text-rose-100 disabled:opacity-40" :disabled="busy" title="清理已标记失效的索引行与孤儿缩略图（不触碰 QQ 源目录）" @click="cleanupMissing">
          <UiIcon name="trash" class="size-3.5" />清理已失效索引
        </button>
      </div>
    </div>

    <!-- 错误 / 安全提示 -->
    <div v-if="loadError" class="mx-4 mt-3 flex items-start gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-3.5 py-2.5 text-xs text-rose-100">
      <UiIcon name="alert" class="mt-0.5 size-4 shrink-0 text-rose-300" />
      <span class="min-w-0 flex-1 break-words">读取淘金池失败：{{ loadError }}</span>
      <button type="button" class="shrink-0 rounded-md border border-rose-400/40 px-2 py-1 text-[11px] transition hover:bg-rose-500/20" @click="loadPage()">重试</button>
    </div>
    <div v-if="thumbError" role="alert" class="mx-4 mt-3 flex items-start gap-2 rounded-xl border border-amber-500/40 bg-amber-500/10 px-3.5 py-2.5 text-xs text-amber-100">
      <UiIcon name="alert" class="mt-0.5 size-4 shrink-0 text-amber-300" />
      <span class="min-w-0 flex-1 break-words">缩略图：{{ thumbError }}</span>
      <button type="button" class="shrink-0 rounded-md border border-amber-400/40 px-2 py-1 text-[11px] transition hover:bg-amber-500/20 disabled:opacity-40" :disabled="loading || busy || refreshing" @click="refreshPool">重试</button>
      <button type="button" class="shrink-0 rounded-md border border-amber-400/40 px-2 py-1 text-[11px] transition hover:bg-amber-500/20" @click="thumbError = ''">关闭</button>
    </div>

    <!-- 主体：网格 + 检查器 -->
    <div class="flex min-h-0 flex-1">
      <section class="relative flex min-w-0 flex-1 flex-col">
        <main ref="mainRef" class="scroll-slim relative min-h-0 flex-1 overflow-y-auto px-4 py-4" :class="{ 'select-none': marqueeRect !== null }" @pointerdown="onMainPointerDown">
          <div v-if="loading && items.length === 0" class="grid h-full place-items-center">
            <div class="flex flex-col items-center gap-3 text-xs text-zinc-500"><span class="size-7 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>正在读取淘金池索引…</div>
          </div>
          <div v-else-if="items.length === 0" class="grid h-full place-items-center">
            <div class="max-w-md rounded-2xl border border-dashed border-zinc-700/80 bg-zinc-900/30 px-7 py-8 text-center">
              <div class="mx-auto grid size-14 place-items-center rounded-2xl bg-amber-500/10 text-amber-300 ring-1 ring-inset ring-amber-400/20"><UiIcon name="sparkles" class="size-6" /></div>
              <p class="mt-4 text-sm font-semibold text-zinc-100">{{ status === "pending" ? "淘金池里暂时没有待挑条目" : "当前筛选下没有「" + statusLabel(status) + "」的条目" }}</p>
              <p class="mt-2 text-xs leading-relaxed text-zinc-500">QQ 同步或后台增量发现缓存后只会零拷贝登记索引，不占精选主库空间；也可以调整上方筛选条件，或点右上角「QQ 同步」重新扫描。</p>
            </div>
          </div>
          <div v-else ref="gridRef" class="grid gap-2.5 pb-28 transition-opacity duration-150" :class="{ 'opacity-60': loading }" :style="gridStyle" role="listbox" aria-multiselectable="true" aria-label="淘金池网格">
            <article v-for="(item, index) in items" :key="item.id" :data-marquee-card-id="item.id" role="option" tabindex="0" :aria-selected="selectedSet.has(item.id)" :title="cardTooltip(item)" class="group relative flex cursor-pointer select-none flex-col overflow-hidden rounded-xl border transition duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-indigo-300" :class="[selectedSet.has(item.id) ? 'border-indigo-400/90 bg-indigo-950/50 shadow-lg shadow-indigo-950/50 ring-2 ring-indigo-400/60' : 'border-zinc-800/90 bg-zinc-900/60 hover:border-zinc-600 hover:bg-zinc-900', item.status === 'missing' ? 'opacity-75' : '']" @click="onCardClick(index, $event)" @keydown.enter.prevent="onCardClick(index, $event)" @keydown.space.prevent="onCardClick(index, $event)" @mouseenter="hoveredId = item.id" @mouseleave="hoveredId === item.id ? (hoveredId = null) : undefined" @contextmenu.prevent.stop="openCtx(item, $event)" @dragstart.prevent>
              <div class="relative aspect-square overflow-hidden bg-[radial-gradient(circle_at_50%_38%,#1e2337_0%,#0b0d15_78%)]">
                <img v-if="cardThumbSrc(item)" :src="cardThumbSrc(item)!" :alt="item.format" loading="lazy" decoding="async" draggable="false" class="size-full object-contain p-1.5 transition duration-200 group-hover:scale-[1.03]" @error="onThumbError(item.id)" />
                <img v-else-if="cardOriginalSrc(item)" :src="cardOriginalSrc(item)!" :alt="item.format" loading="lazy" decoding="async" draggable="false" class="size-full object-contain p-1.5 transition duration-200 group-hover:scale-[1.03]" @error="onOriginalError(item.id)" />
                <div v-else class="grid size-full place-items-center px-2 text-center text-[10px] leading-relaxed text-zinc-600">{{ cardPlaceholder(item) }}</div>
                <span class="absolute left-1.5 top-1.5 rounded-md bg-zinc-950/75 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-zinc-200 backdrop-blur-sm">{{ item.format || "IMG" }}</span>
                <div class="pointer-events-none absolute right-1.5 top-1.5 flex flex-col items-end gap-1">
                  <span v-if="item.isAnimated" class="rounded-md bg-gradient-to-r from-fuchsia-500 to-indigo-500 px-1.5 py-0.5 text-[10px] font-semibold text-white shadow-sm">动图</span>
                  <span v-if="item.status === 'promoted'" class="rounded-md bg-rose-500/90 px-1.5 py-0.5 text-[10px] font-semibold text-white shadow-sm">已入库</span>
                  <span v-else-if="item.status === 'ignored'" class="rounded-md bg-zinc-700/90 px-1.5 py-0.5 text-[10px] font-semibold text-zinc-200">已忽略</span>
                  <span v-else-if="item.status === 'missing'" class="rounded-md bg-amber-500/90 px-1.5 py-0.5 text-[10px] font-semibold text-amber-950">已失效</span>
                </div>
                <span v-if="selectedSet.has(item.id)" class="absolute left-1/2 top-1.5 grid size-5 -translate-x-1/2 place-items-center rounded-full bg-indigo-500 text-white shadow-md shadow-indigo-950/60 ring-2 ring-zinc-950/60" aria-label="已选中"><UiIcon name="check" class="size-3.5" /></span>
                <!-- 右下悬浮角标：上 ⭐（跟随默认收入分类）下 ❤️（智能视图收藏）；统一深色半透明底托，白底图也清晰 -->
                <div class="absolute bottom-1.5 right-1.5 flex flex-col items-center gap-1.5">
                  <button type="button" class="grid size-7 place-items-center rounded-full border backdrop-blur-md transition duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-amber-300 disabled:cursor-not-allowed disabled:opacity-40" :class="isTargetLit(item) ? 'border-amber-300/80 bg-zinc-950/80 text-amber-300 shadow-[0_0_12px_rgba(251,191,36,0.45)]' : 'border-white/15 bg-zinc-950/60 text-zinc-400 hover:border-white/30 hover:bg-zinc-950/80 hover:text-zinc-100'" :disabled="busy" :aria-pressed="isTargetLit(item)" :aria-label="targetAria(item)" :title="targetTitle(item)" @pointerdown.stop @click.stop="onCardTarget(item)" @keydown.enter.stop @keydown.space.stop>
                    <UiIcon :name="isTargetLit(item) ? 'star-filled' : 'star'" class="size-4" />
                  </button>
                  <button type="button" class="grid size-7 place-items-center rounded-full border backdrop-blur-md transition duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-rose-300 disabled:cursor-not-allowed disabled:opacity-40" :class="isFavoriteLit(item) ? 'border-rose-400/80 bg-zinc-950/80 text-rose-400 shadow-[0_0_12px_rgba(244,63,94,0.45)]' : 'border-white/15 bg-zinc-950/60 text-zinc-400 hover:border-white/30 hover:bg-zinc-950/80 hover:text-rose-200'" :disabled="busy" :aria-pressed="isFavoriteLit(item)" :aria-label="favoriteAria(item)" :title="favoriteTitle(item)" @pointerdown.stop @click.stop="onCardFavorite(item)" @keydown.enter.stop @keydown.space.stop>
                    <UiIcon :name="isFavoriteLit(item) ? 'heart-filled' : 'heart'" class="size-4" />
                  </button>
                </div>
                <!-- 左下紧凑悬浮胶囊：忽略/恢复（不占底栏、不删除 QQ 原始缓存） -->
                <button v-if="item.status === 'pending' || item.status === 'missing'" type="button" class="absolute bottom-1.5 left-1.5 inline-flex h-6 items-center gap-1 rounded-full border border-white/10 bg-zinc-950/65 px-2 text-[10px] font-medium text-zinc-300 backdrop-blur-md transition hover:border-white/25 hover:bg-zinc-950/85 hover:text-white focus:outline-none focus-visible:ring-2 focus-visible:ring-zinc-300 disabled:cursor-not-allowed disabled:opacity-40" :disabled="busy" title="忽略（只标记忽略，不删除 QQ 原始缓存；重新扫描也不会回到待挑）" @pointerdown.stop @click.stop="onIgnoreClick(item)" @keydown.enter.stop @keydown.space.stop>
                  <UiIcon name="x" class="size-3" /><span>忽略</span>
                </button>
                <button v-else-if="item.status === 'ignored'" type="button" class="absolute bottom-1.5 left-1.5 inline-flex h-6 items-center gap-1 rounded-full border border-emerald-400/40 bg-emerald-950/70 px-2 text-[10px] font-medium text-emerald-100 backdrop-blur-md transition hover:border-emerald-300/60 hover:bg-emerald-900/80 focus:outline-none focus-visible:ring-2 focus-visible:ring-emerald-300 disabled:cursor-not-allowed disabled:opacity-40" :disabled="busy" title="恢复到待挑（不会动 QQ 原始缓存）" @pointerdown.stop @click.stop="onRestoreClick(item)" @keydown.enter.stop @keydown.space.stop>
                  <UiIcon name="restore" class="size-3" /><span>恢复</span>
                </button>
              </div>
            </article>
          </div>
          <div v-if="marqueeRect && marqueeStyle" class="pointer-events-none absolute z-20 rounded-md border border-indigo-300/80 bg-indigo-400/15 shadow-[0_0_0_1px_rgba(99,102,241,0.15)]" :style="marqueeStyle" aria-hidden="true"></div>
        </main>

        <!-- 批量操作浮动栏 -->
        <div v-if="selectedCount > 0" class="pointer-events-none absolute inset-x-0 bottom-[20px] z-30 flex justify-center px-3">
          <div class="batch-bar pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-2 rounded-2xl border border-indigo-400/35 bg-zinc-900/95 px-3 py-2 shadow-2xl shadow-black/60 backdrop-blur">
            <span class="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500/20 px-2.5 py-1.5 text-xs font-semibold text-indigo-100"><UiIcon name="check" class="size-3.5" />已选 <span class="tabular-nums">{{ selectedCount }}</span> 条</span>
            <button type="button" class="rounded-md px-2 py-1.5 text-[11px] text-zinc-400 transition hover:bg-zinc-800 hover:text-white disabled:opacity-40" :disabled="busy" title="取消选择 (Esc)" @click="clearSelection">取消选择</button>
            <span class="mx-0.5 hidden h-5 w-px bg-zinc-700 sm:block"></span>
            <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-40" :class="selectedFavoriteLit ? 'border-rose-400/70 bg-rose-500/30 text-rose-50 hover:bg-rose-500/40' : 'border-rose-500/45 bg-rose-500/15 text-rose-50 hover:bg-rose-500/25'" :disabled="busy || selectedCount === 0" :title="selectedFavoriteLit ? '取消收藏（只撤收藏标记，表情仍在主库且分类不变）' : '收藏选中项（只点亮智能视图「收藏」；未入库的一并收入主库且不指定分类）'" @click="toggleSelectedFavorite">
              <UiIcon :name="selectedFavoriteLit ? 'heart-filled' : 'heart'" class="size-3.5" /><span>{{ selectedFavoriteLit ? "取消收藏" : "收藏选中" }}（{{ selectedCount }}）</span>
            </button>
            <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-40" :class="targetCategoryId !== null && selectedTargetLit ? 'border-amber-300/70 bg-amber-400/25 text-amber-50 hover:bg-amber-400/35' : 'border-amber-400/45 bg-amber-400/10 text-amber-100 hover:bg-amber-400/20'" :disabled="busy || selectedCount === 0 || (targetCategoryId === null && selectedTargetLit)" :title="targetCategoryId === null ? (selectedTargetLit ? '选中的表情都已在主库（不指定分类）' : '仅收入主库（不指定分类），进入「全部 / 最近」，不改收藏与分类') : (selectedTargetLit ? '把选中的表情从「' + targetCategoryName + '」移出（其它分类与收藏不受影响）' : '把选中的表情加入「' + targetCategoryName + '」（追加，不移出其它分类）')" @click="toggleSelectedTarget">
              <UiIcon :name="targetCategoryId !== null && selectedTargetLit ? 'star-filled' : 'star'" class="size-3.5" />
              <span v-if="targetCategoryId === null">{{ selectedTargetLit ? "已在主库（无分类）" : "收入主库（不指定分类）" }}</span>
              <span v-else>{{ selectedTargetLit ? "移出" : "加入" }}「{{ targetCategoryName }}」（{{ selectedCount }}）</span>
            </button>
            <button type="button" class="inline-flex items-center gap-1 rounded-lg border border-zinc-600 bg-zinc-800/80 px-2.5 py-1.5 text-xs text-zinc-100 transition hover:border-zinc-400 hover:text-white disabled:cursor-not-allowed disabled:opacity-40" :disabled="busy || ignoreIds.length === 0" title="仅更新索引状态，不删除 QQ 原文件" @click="ignoreIdsNow(ignoreIds)">批量忽略（{{ ignoreIds.length }}）</button>
            <button type="button" class="inline-flex items-center gap-1 rounded-lg border border-emerald-500/40 bg-emerald-500/15 px-2.5 py-1.5 text-xs text-emerald-100 transition hover:bg-emerald-500/25 disabled:cursor-not-allowed disabled:opacity-40" :disabled="busy || restoreIds.length === 0" title="把已忽略的条目恢复为待挑" @click="restoreIdsNow(restoreIds)">恢复待挑（{{ restoreIds.length }}）</button>
          </div>
        </div>

        <!-- 分页 -->
        <footer class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-zinc-800/80 bg-zinc-950/90 px-4 py-2.5 text-[11px] text-zinc-400">
          <span class="tabular-nums">{{ rangeText }}</span>
          <div class="flex items-center gap-1.5">
            <span v-if="selectedCount > 0" class="mr-1 text-indigo-200">已选 {{ selectedCount }} 条</span>
            <select v-model.number="pageSize" class="mr-1 h-8 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2 text-[11px] text-zinc-300 outline-none transition focus:border-indigo-500" aria-label="每页数量">
              <option v-for="size in PAGE_SIZES" :key="size" :value="size">每页 {{ size }} 条</option>
            </select>
            <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-[11px] text-zinc-200 transition hover:border-indigo-400/60 hover:text-white disabled:cursor-not-allowed disabled:opacity-35" :disabled="page === 0 || loading" @click="goToPage(page - 1)"><UiIcon name="chevron-left" class="size-3.5" />上一页</button>
            <span class="min-w-[70px] text-center tabular-nums text-zinc-300">第 {{ page + 1 }} / {{ totalPages }} 页</span>
            <button type="button" class="inline-flex h-8 items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 text-[11px] text-zinc-200 transition hover:border-indigo-400/60 hover:text-white disabled:cursor-not-allowed disabled:opacity-35" :disabled="page >= totalPages - 1 || loading" @click="goToPage(page + 1)">下一页<UiIcon name="chevron-right" class="size-3.5" /></button>
          </div>
        </footer>
      </section>

      <!-- 淘金池检查器 -->
      <aside v-if="inspectorOpen" class="flex w-[332px] shrink-0 flex-col border-l border-zinc-800/80 bg-zinc-950/75">
        <div class="flex shrink-0 items-center justify-between border-b border-zinc-800/70 px-4 py-3">
          <h2 class="text-sm font-semibold text-zinc-100">{{ activeItem ? "池内条目检查器" : "淘金池检查器" }}</h2>
          <span v-if="selectedCount > 1" class="rounded-full bg-indigo-500/15 px-2 py-0.5 text-[10px] font-medium text-indigo-200 ring-1 ring-inset ring-indigo-400/30">已选 {{ selectedCount }} 条</span>
          <span v-else-if="activeItem" class="rounded-full px-2 py-0.5 text-[10px] font-medium ring-1 ring-inset" :class="activeItem.status === 'promoted' ? 'bg-rose-500/15 text-rose-200 ring-rose-400/30' : activeItem.status === 'missing' ? 'bg-amber-500/15 text-amber-200 ring-amber-400/30' : activeItem.status === 'ignored' ? 'bg-zinc-700/60 text-zinc-300 ring-zinc-600/50' : 'bg-indigo-500/15 text-indigo-200 ring-indigo-400/30'">{{ statusLabel(activeItem.status) }}</span>
        </div>
        <div class="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
          <div v-if="!activeItem" class="space-y-4">
            <div class="rounded-2xl border border-dashed border-zinc-700/80 bg-zinc-900/40 px-4 py-7 text-center">
              <div class="mx-auto grid size-12 place-items-center rounded-2xl bg-amber-500/10 text-amber-300 ring-1 ring-inset ring-amber-400/20"><UiIcon name="eye" class="size-6" /></div>
              <p class="mt-3 text-sm font-medium text-zinc-200">悬停或选择一张查看详情</p>
              <p class="mt-2 text-[11px] leading-relaxed text-zinc-500">右侧会显示原图路径、尺寸、格式、体积与动图预览。<br />单击选中 · Ctrl / Shift 多选<br />空白处或卡片上按住拖动即可框选，Ctrl+A 全选当前页。</p>
            </div>
            <section class="rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5 text-[11px] leading-relaxed text-zinc-400">
              <h3 class="text-xs font-semibold text-zinc-300">零拷贝说明</h3>
              <ul class="mt-2 space-y-1.5">
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-amber-400"></span><span>淘金池条目只读引用 QQ 缓存原路径，不复制原图进主库，也不占 7GB 库空间。</span></li>
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-amber-400"></span><span>点 ⭐ 或 ❤️ 时，还没进主库的图才会复制进主库并按 SHA-256 去重；⭐ 归入当前默认收入分类（可同属多个分类），❤️ 只控制收藏、不强制归分类。</span></li>
                <li class="flex gap-2"><span class="mt-1.5 size-1 shrink-0 rounded-full bg-amber-400"></span><span>忽略只改池内状态，绝不移动、重命名或删除 QQ 原文件。</span></li>
              </ul>
            </section>
          </div>
          <div v-else class="space-y-4">
            <div class="preview-backdrop overflow-hidden rounded-xl border border-zinc-800 bg-[radial-gradient(circle_at_50%_38%,#1e2337_0%,#0b0d15_78%)]">
              <div class="grid aspect-[4/3] place-items-center p-3">
                <img v-if="previewSrc" :src="previewSrc" :alt="activeItem.format" class="max-h-full max-w-full rounded-lg object-contain" draggable="false" @error="onPreviewError" />
                <div v-else class="px-4 text-center text-[11px] leading-relaxed text-zinc-500">{{ previewUnavailableText() }}</div>
              </div>
              <div v-if="activeItem.isAnimated" class="border-t border-zinc-800/70 bg-zinc-950/60 px-3 py-1.5 text-center text-[10px] text-fuchsia-200">动图预览：直接读取只读缓存原文件播放动画</div>
            </div>
            <div v-if="activeItem.status === 'missing'" class="flex items-start gap-2 rounded-xl border border-amber-500/35 bg-amber-500/10 p-3 text-[11px] leading-relaxed text-amber-100">
              <UiIcon name="alert" class="mt-0.5 size-3.5 shrink-0 text-amber-300" />
              <span>该缓存原文件已被 QQ 清理，无法再收入主库；可以清理失效索引。</span>
            </div>
            <section class="space-y-2.5 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5 text-xs">
              <h3 class="text-xs font-semibold text-zinc-300">条目信息</h3>
              <dl class="space-y-2 text-[11px]">
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">来源桶</dt><dd class="truncate text-zinc-200">{{ bucketLabel(activeItem.bucketKind) }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">格式</dt><dd class="uppercase text-zinc-200">{{ activeItem.format || "—" }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">尺寸</dt><dd class="tabular-nums text-zinc-200">{{ activeItem.width !== null && activeItem.height !== null ? `${activeItem.width} × ${activeItem.height}` : "待探测" }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">体积</dt><dd class="tabular-nums text-zinc-200">{{ formatBytes(activeItem.fileSize) }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">是否动图</dt><dd class="text-zinc-200">{{ activeItem.isAnimated === true ? "是" : activeItem.isAnimated === false ? "否" : "待探测" }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">缓存时间</dt><dd class="tabular-nums text-zinc-200">{{ formatDateTime(activeItem.mtimeMs) }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">状态</dt><dd class="text-zinc-200">{{ statusLabel(activeItem.status) }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">收藏状态</dt><dd class="text-zinc-200">{{ activeItem.promotedInLibrary ? (activeItem.promotedIsFavorite ? "已收藏" : "未收藏") : "—" }}</dd></div>
                <div class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">所属分类</dt><dd class="truncate text-zinc-200">{{ promotedCategoryText(activeItem) }}</dd></div>
                <div v-if="activeItem.promotedStickerId !== null" class="flex items-center justify-between gap-3"><dt class="shrink-0 text-zinc-500">关联主库</dt><dd class="tabular-nums text-rose-200">#{{ activeItem.promotedStickerId }}</dd></div>
              </dl>
              <div class="border-t border-zinc-800 pt-2.5">
                <div class="text-[11px] text-zinc-500">原图路径（只读）</div>
                <div class="mt-1 break-all rounded-lg bg-zinc-950/70 px-2.5 py-2 font-mono text-[10px] leading-relaxed text-zinc-300 select-text">{{ activeItem.originalPath }}</div>
              </div>
            </section>
            <div class="grid grid-cols-2 gap-2">
              <button type="button" class="inline-flex h-9 items-center justify-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-40" :class="isFavoriteLit(activeItem) ? 'border-rose-400/80 bg-rose-500/25 text-rose-50 hover:bg-rose-500/35' : 'border-rose-500/45 bg-rose-500/10 text-rose-100 hover:bg-rose-500/20'" :disabled="busy" :aria-pressed="isFavoriteLit(activeItem)" :title="favoriteTitle(activeItem)" @click="onInspectorFavorite">
                <UiIcon :name="isFavoriteLit(activeItem) ? 'heart-filled' : 'heart'" class="size-3.5 shrink-0" /><span class="truncate">{{ isFavoriteLit(activeItem) ? "已收藏 · 点击取消" : "收藏" }}</span>
              </button>
              <button type="button" class="inline-flex h-9 items-center justify-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-40" :class="isTargetLit(activeItem) ? 'border-amber-300/80 bg-amber-400/20 text-amber-50 hover:bg-amber-400/30' : 'border-amber-400/45 bg-amber-400/10 text-amber-100 hover:bg-amber-400/20'" :disabled="busy" :aria-pressed="isTargetLit(activeItem)" :title="targetTitle(activeItem)" @click="onInspectorTarget">
                <UiIcon :name="isTargetLit(activeItem) ? 'star-filled' : 'star'" class="size-3.5 shrink-0" /><span class="truncate">{{ targetCategoryId === null ? (isTargetLit(activeItem) ? "已在主库（无分类）" : "仅收入主库（无分类）") : (isTargetLit(activeItem) ? "已加入「" + targetCategoryName + "」· 点击移出" : "加入「" + targetCategoryName + "」") }}</span>
              </button>
            </div>
            <div class="flex flex-wrap items-center gap-2">
              <button v-if="activeItem.status === 'pending' || activeItem.status === 'missing'" type="button" class="inline-flex flex-1 items-center justify-center gap-1 rounded-lg border border-zinc-700 px-3 py-2 text-xs text-zinc-200 transition hover:border-zinc-500 hover:text-white disabled:opacity-40" :disabled="busy" title="忽略（只标记忽略，不删除 QQ 原始缓存）" @click="onIgnoreClick(activeItem)"><UiIcon name="x" class="size-3.5" />忽略（不删原图）</button>
              <button v-else-if="activeItem.status === 'ignored'" type="button" class="inline-flex flex-1 items-center justify-center gap-1 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-100 transition hover:bg-emerald-500/20 disabled:opacity-40" :disabled="busy" @click="onRestoreClick(activeItem)"><UiIcon name="restore" class="size-3.5" />恢复待挑</button>
            </div>
            <p class="text-[10px] leading-relaxed text-zinc-500">❤️ 只控制智能视图「收藏」：未入库时一并收入主库且不指定分类，取消收藏不会删图或改动分类（名字带红心的分类只是装饰）。<br />⭐ 跟随顶栏当前默认收入分类（现为{{ targetCategoryId === null ? "「不指定分类」：仅收入主库" : "「" + targetCategoryName + "」" }}）：点亮即加入该分类，再点仅从该分类移出；同一张图可同时属于多个分类。已存在的同哈希表情不会重复落盘，也不会覆盖名称、标签或其它分类。</p>
          </div>
        </div>
      </aside>
    </div>

    <!-- 右键菜单 -->
    <div v-if="ctxMenu" class="fixed inset-0 z-40" @pointerdown="ctxMenu = null" @contextmenu.prevent="ctxMenu = null"></div>
    <div v-if="ctxMenu && ctxItem" class="fixed z-50 w-56 rounded-xl border border-zinc-700 bg-zinc-900/95 p-1.5 text-xs text-zinc-200 shadow-2xl shadow-black/60 backdrop-blur" :style="{ left: ctxMenu.x + 'px', top: ctxMenu.y + 'px' }" role="menu" aria-label="淘金池条目操作" @contextmenu.prevent @pointerdown.stop>
      <div class="truncate px-2.5 pb-1 pt-1 text-[11px] font-semibold text-zinc-400">{{ ctxItem.format.toUpperCase() }} · {{ formatBytes(ctxItem.fileSize) }}</div>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-rose-500/15 hover:text-rose-50 disabled:cursor-not-allowed disabled:text-zinc-600" :disabled="busy" @click="ctxAction('favorite')"><UiIcon :name="isFavoriteLit(ctxItem) ? 'heart-filled' : 'heart'" class="size-3.5 text-rose-300" /><span class="flex-1">{{ isFavoriteLit(ctxItem) ? "取消收藏（仍在主库）" : "收藏（未入库则一并收入主库）" }}</span></button>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-amber-500/15 hover:text-amber-50 disabled:cursor-not-allowed disabled:text-zinc-600" :disabled="busy" @click="ctxAction('category')"><UiIcon :name="isTargetLit(ctxItem) ? 'star-filled' : 'star'" class="size-3.5 text-amber-300" /><span class="flex-1">{{ targetCategoryId === null ? (isTargetLit(ctxItem) ? "已在主库（不指定分类）" : "仅收入主库（不指定分类）") : (isTargetLit(ctxItem) ? "从「" + targetCategoryName + "」移出" : "加入「" + targetCategoryName + "」") }}</span></button>
      <button v-if="ctxItem.status === 'pending' || ctxItem.status === 'missing'" type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-zinc-800" :disabled="busy" @click="ctxAction('ignore')"><UiIcon name="x" class="size-3.5 text-zinc-400" /><span class="flex-1">忽略（不删原图）</span></button>
      <button v-else-if="ctxItem.status === 'ignored'" type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-zinc-800" :disabled="busy" @click="ctxAction('restore')"><UiIcon name="restore" class="size-3.5 text-zinc-400" /><span class="flex-1">恢复待挑</span></button>
      <div class="my-1 h-px bg-zinc-800"></div>
      <button type="button" role="menuitem" class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-zinc-400 transition hover:bg-zinc-800 hover:text-white" @click="ctxMenu = null">关闭菜单</button>
    </div>
  </div>
</template>
