<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import MiniPoolTile from "./MiniPoolTile.vue";
import type { PoolItemDto, TagDto } from "../types/models";
import { MINI_GRID_GAP, MINI_GRID_PADDING } from "../utils/miniLayout";

const PADDING = MINI_GRID_PADDING;
const GAP = MINI_GRID_GAP;
const OVERSCAN_ROWS = 2;
const LOAD_MORE_THRESHOLD = 140;

const props = withDefaults(
  defineProps<{
    items: PoolItemDto[];
    selectedIndex: number;
    columns?: number;
    keyboardActive?: boolean;
    loading?: boolean;
    loadingMore?: boolean;
    done?: boolean;
    density?: "compact" | "normal" | "large";
    targetCategoryId: number | null;
    targetCategoryName?: string;
    appliedTags?: Record<number, Array<Pick<TagDto, "id" | "name" | "color">>>;
  }>(),
  {
    columns: 4,
    keyboardActive: false,
    loading: false,
    loadingMore: false,
    done: false,
    density: "normal",
    targetCategoryName: "",
    appliedTags: () => ({}),
  },
);

const emit = defineEmits<{
  (e: "select", index: number): void;
  (e: "activate", index: number): void;
  (e: "favorite", index: number): void;
  (e: "target", index: number): void;
  (e: "contextmenu", event: MouseEvent, index: number): void;
  (e: "loadMore"): void;
}>();

const viewport = ref<HTMLElement | null>(null);
const viewportWidth = ref(364);
const viewportHeight = ref(360);
const scrollTop = ref(0);
let resizeObserver: ResizeObserver | undefined;

const activeColumns = computed(() => {
  const raw = Number(props.columns);
  return Number.isFinite(raw) ? Math.max(1, Math.trunc(raw)) : 4;
});
const cellSize = computed(() => {
  const columns = activeColumns.value;
  const available = viewportWidth.value - PADDING * 2 - GAP * (columns - 1);
  return Math.max(24, Math.floor(available / columns));
});
const rowStride = computed(() => cellSize.value + GAP);
const totalRows = computed(() => Math.ceil(props.items.length / activeColumns.value));
const totalHeight = computed(() =>
  totalRows.value === 0 ? 0 : totalRows.value * rowStride.value + PADDING * 2 - GAP,
);

/** 虚拟滚动：只挂载可视行 ±2 行；缩略图懒加载，打开时不对全池解码/探测。 */
const visibleCells = computed(() => {
  const rows = totalRows.value;
  const columns = activeColumns.value;
  if (rows === 0) return [];
  const stride = rowStride.value;
  const cell = cellSize.value;
  const top = Math.max(0, scrollTop.value);
  const bottom = top + Math.max(viewportHeight.value, cell);
  const startRow = Math.max(0, Math.floor(top / stride) - OVERSCAN_ROWS);
  const endRow = Math.min(rows - 1, Math.floor(bottom / stride) + OVERSCAN_ROWS);
  const cells: Array<{ item: PoolItemDto; index: number; x: number; y: number }> = [];
  for (let row = startRow; row <= endRow; row += 1) {
    for (let col = 0; col < columns; col += 1) {
      const index = row * columns + col;
      const item = props.items[index];
      if (!item) break;
      cells.push({ item, index, x: PADDING + col * (cell + GAP), y: PADDING + row * stride });
    }
  }
  return cells;
});

function measureViewport() {
  const el = viewport.value;
  if (!el) return;
  if (el.clientWidth > 0) viewportWidth.value = el.clientWidth;
  if (el.clientHeight > 0) viewportHeight.value = el.clientHeight;
}

function maybeLoadMore() {
  const el = viewport.value;
  if (!el || props.loading || props.loadingMore || props.done || props.items.length === 0) return;
  const nearBottom = el.scrollTop + el.clientHeight >= el.scrollHeight - LOAD_MORE_THRESHOLD;
  if (nearBottom) emit("loadMore");
}

function onScroll() {
  const el = viewport.value;
  if (!el) return;
  scrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) viewportHeight.value = el.clientHeight;
  maybeLoadMore();
}

function scrollToTop() {
  const el = viewport.value;
  if (el) el.scrollTop = 0;
  scrollTop.value = 0;
}

function ensureSelectedVisible(index: number) {
  const el = viewport.value;
  if (!el || index < 0 || index >= props.items.length) return;
  const row = Math.floor(index / activeColumns.value);
  const cellTop = PADDING + row * rowStride.value;
  const cellBottom = cellTop + cellSize.value;
  const viewTop = el.scrollTop;
  const viewBottom = viewTop + el.clientHeight;
  let next = viewTop;
  if (cellTop - PADDING < viewTop) {
    next = Math.max(0, cellTop - PADDING);
  } else if (cellBottom + PADDING > viewBottom) {
    next = Math.max(0, cellBottom + PADDING - el.clientHeight);
  }
  if (next !== viewTop) {
    el.scrollTop = next;
    scrollTop.value = el.scrollTop;
  }
}

watch(
  [() => props.selectedIndex, activeColumns],
  async ([index]) => {
    await nextTick();
    measureViewport();
    ensureSelectedVisible(index);
  },
  { flush: "post" },
);

onMounted(() => {
  const el = viewport.value;
  if (!el) return;
  measureViewport();
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => measureViewport());
    resizeObserver.observe(el);
  }
});

onBeforeUnmount(() => {
  resizeObserver?.disconnect();
  resizeObserver = undefined;
});

defineExpose({ scrollToTop });
</script>

<template>
  <div
    ref="viewport"
    class="mini-grid-viewport mini-pool-viewport"
    role="region"
    aria-label="QQ 淘金池缓存索引"
    @scroll.passive="onScroll"
  >
    <div class="mini-grid-spacer" :style="{ height: `${totalHeight}px` }">
      <MiniPoolTile
        v-for="cell in visibleCells"
        :key="cell.item.id"
        :item="cell.item"
        :index="cell.index"
        :selected="cell.index === selectedIndex"
        :keyboard-active="keyboardActive"
        :density="density"
        :target-category-id="targetCategoryId"
        :target-category-name="targetCategoryName"
        :applied-tags="appliedTags[cell.item.id] ?? []"
        :style="{
          width: `${cellSize}px`,
          height: `${cellSize}px`,
          transform: `translate3d(${cell.x}px, ${cell.y}px, 0)`,
        }"
        @select="emit('select', $event)"
        @activate="emit('activate', $event)"
        @favorite="emit('favorite', $event)"
        @target="emit('target', $event)"
        @contextmenu="(event, index) => emit('contextmenu', event, index)"
      />
    </div>
  </div>
</template>
