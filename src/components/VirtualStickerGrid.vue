<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import MiniStickerTile from "./MiniStickerTile.vue";
import type { StickerDto } from "../types/models";
import { MINI_GRID_GAP, MINI_GRID_PADDING } from "../utils/miniLayout";

const PADDING = MINI_GRID_PADDING;
const GAP = MINI_GRID_GAP;
const OVERSCAN_ROWS = 2;
const LOAD_MORE_THRESHOLD = 140;

const props = withDefaults(
  defineProps<{
    items: StickerDto[];
    selectedIndex: number;
    /** 由父级根据容器宽度 / 密度 / 固定列数实时计算；网格切片和行高都用它，绝不写死 4。 */
    columns?: number;
    hoverDelayMs?: number;
    keyboardActive?: boolean;
    loading?: boolean;
    loadingMore?: boolean;
    done?: boolean;
    density?: "compact" | "normal" | "large";
  }>(),
  {
    columns: 4,
    hoverDelayMs: 150,
    keyboardActive: false,
    loading: false,
    loadingMore: false,
    done: false,
    density: "normal",
  },
);

const emit = defineEmits<{
  (e: "select", index: number): void;
  (e: "activate", index: number): void;
  (e: "loadMore"): void;
  (e: "favorite", index: number): void;
  (e: "hover-change", payload: { index: number; cardCenterX: number; cardCenterY: number; viewportWidth: number; viewportHeight: number } | null): void;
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

/** 只生成可视行 + 上下各 OVERSCAN_ROWS 行缓冲的卡片；其余条目仅占位。 */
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
  const cells: Array<{ item: StickerDto; index: number; x: number; y: number }> = [];
  for (let row = startRow; row <= endRow; row += 1) {
    for (let col = 0; col < columns; col += 1) {
      const index = row * columns + col;
      const item = props.items[index];
      if (!item) break;
      cells.push({
        item,
        index,
        x: PADDING + col * (cell + GAP),
        y: PADDING + row * stride,
      });
    }
  }
  return cells;
});

function measureViewport() {
  const el = viewport.value;
  if (!el) return;
  // 隐藏态下若 WebView 尚未完成布局（宽高为 0），保留默认值，等显示后的 ResizeObserver 再校正。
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
  emit("hover-change", null);
  const el = viewport.value;
  if (!el) return;
  scrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) viewportHeight.value = el.clientHeight;
  maybeLoadMore();
}

function scrollToTop() {
  emit("hover-change", null);
  const el = viewport.value;
  if (el) el.scrollTop = 0;
  scrollTop.value = 0;
}

/** 方向键切换选中项、翻页或列数变化时，仅滚动到刚好能看见整张卡片的位置。 */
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

function onTileSelect(index: number) {
  emit("select", index);
}

function onTileActivate(index: number) {
  emit("activate", index);
}

function onTileHover(index: number | null) {
  if (index === null) {
    emit("hover-change", null);
    return;
  }
  const cell = visibleCells.value.find((entry) => entry.index === index);
  if (!cell) {
    emit("hover-change", null);
    return;
  }
  // 以卡片中心判定象限，卡片内微移鼠标不会让预览跳角。
  emit("hover-change", {
    index,
    cardCenterX: cell.x + cellSize.value / 2,
    cardCenterY: cell.y + cellSize.value / 2 - scrollTop.value,
    viewportWidth: viewportWidth.value,
    viewportHeight: viewportHeight.value,
  });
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
    class="mini-grid-viewport"
    role="region"
    tabindex="0"
    aria-label="表情网格"
    @scroll.passive="onScroll"
  >
    <div class="mini-grid-spacer" :style="{ height: `${totalHeight}px` }">
      <MiniStickerTile
        v-for="cell in visibleCells"
        :key="cell.item.id"
        :sticker="cell.item"
        :index="cell.index"
        :selected="cell.index === selectedIndex"
        :keyboard-active="keyboardActive"
        :hover-delay-ms="hoverDelayMs"
        :density="density"
        :style="{
          width: `${cellSize}px`,
          height: `${cellSize}px`,
          transform: `translate3d(${cell.x}px, ${cell.y}px, 0)`,
        }"
        @select="onTileSelect"
        @activate="onTileActivate"
        @favorite="emit('favorite', $event)"
        @hover="onTileHover"
      />
    </div>
  </div>
</template>
