<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { fileUrl, thumbUrl } from "../api/miniIpc";
import type { StickerDto } from "../types/models";

/** 虚拟网格中的单个表情卡片：默认只挂载静态 WebP 缩略图。 */
const props = withDefaults(
  defineProps<{
    sticker: StickerDto;
    index: number;
    /** 父级键盘选中（用于视觉描边）。 */
    selected?: boolean;
    /** 选区由方向键驱动时，键盘停留与鼠标悬停一样延时播放动图。 */
    keyboardActive?: boolean;
    hoverDelayMs?: number;
    density?: "compact" | "normal" | "large";
  }>(),
  { selected: false, keyboardActive: false, hoverDelayMs: 150, density: "normal" },
);

const emit = defineEmits<{
  (e: "select", index: number): void;
  (e: "activate", index: number): void;
  (e: "favorite", index: number): void;
  (e: "hover", index: number | null): void;
}>();

const pointerInside = ref(false);
const domFocused = ref(false);
const showAnimated = ref(false);
const originalReady = ref(false);
let hoverTimer: number | undefined;

const isAnimated = computed(() => props.sticker.isAnimated);
/** 只有三种“停留”来源会触发原图：鼠标悬入、真实 DOM 焦点、方向键选区。 */
const shouldAnimate = computed(
  () =>
    isAnimated.value &&
    (pointerInside.value || domFocused.value || (props.selected && props.keyboardActive)),
);
/** 默认静态缩略图永远来自入库时生成的无损 WebP 首帧。 */
const thumbSrc = computed(() => thumbUrl(props.sticker));
/** 原图（GIF / 动态 WebP 等）只在延时结束后才创建 <img>。 */
const originalSrc = computed(() => fileUrl(props.sticker));
const isKeyboardPreview = computed(() => props.selected && props.keyboardActive);
const formatBadge = computed(() => props.sticker.format.trim().toUpperCase() || "动图");
const label = computed(() => {
  const name = props.sticker.name.trim();
  return name || props.sticker.origFilename || "未命名表情";
});

function clearHoverTimer() {
  if (hoverTimer !== undefined) {
    window.clearTimeout(hoverTimer);
    hoverTimer = undefined;
  }
}

function startHoverTimer() {
  if (showAnimated.value) return;
  const raw = props.hoverDelayMs;
  const delay = Number.isFinite(raw) ? Math.max(0, raw) : 150;
  if (delay === 0) {
    originalReady.value = false;
    showAnimated.value = true;
    return;
  }
  hoverTimer = window.setTimeout(() => {
    hoverTimer = undefined;
    if (!shouldAnimate.value) return;
    originalReady.value = false;
    showAnimated.value = true;
  }, delay);
}

watch(
  shouldAnimate,
  (active) => {
    clearHoverTimer();
    if (!active) {
      // 离开即切回缩略图：移除原图节点，停止 GIF/动态 WebP 解码并释放帧缓存。
      showAnimated.value = false;
      originalReady.value = false;
      return;
    }
    startHoverTimer();
  },
  { immediate: true },
);

function onPointerEnter() {
  pointerInside.value = true;
}

function onPointerLeave() {
  pointerInside.value = false;
}

function onFocus() {
  domFocused.value = true;
  emit("select", props.index);
}

function onBlur() {
  domFocused.value = false;
}

function onActivate() {
  emit("activate", props.index);
}

function onFavorite() {
  emit("favorite", props.index);
}

function onKeydown(event: KeyboardEvent) {
  if (event.target !== event.currentTarget) return;
  if (event.repeat || event.isComposing || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    event.stopPropagation();
    onActivate();
  }
}

function onOriginalLoad() {
  if (showAnimated.value) originalReady.value = true;
}

function onOriginalError() {
  // 原图缺失或损坏时静默保留缩略图，不弹错误、不重试风暴。
  originalReady.value = false;
  showAnimated.value = false;
}

onBeforeUnmount(clearHoverTimer);
</script>

<template>
  <div
    class="mini-tile"
    :class="{
      'is-selected': selected,
      'is-keyboard-active': isKeyboardPreview,
      'is-original-ready': originalReady,
      'is-compact': density === 'compact',
    }"
    role="button"
    tabindex="0"
    :title="label"
    :aria-label="`${label}${isAnimated ? '，动态表情' : ''}`"
    :aria-current="selected ? 'true' : undefined"
    :data-mini-index="index"
    :data-sticker-id="sticker.id"
    @pointerenter="onPointerEnter(); emit('hover', index)"
    @pointerleave="onPointerLeave(); emit('hover', null)"
    @focus="onFocus"
    @blur="onBlur"
    @click="onActivate"
    @keydown="onKeydown"
  >
    <img
      class="mini-tile-thumb"
      :src="thumbSrc"
      alt=""
      draggable="false"
      loading="lazy"
      decoding="async"
    />
    <!-- 原图只在延时结束后挂载；未加载完成前仍显示缩略图。 -->
    <img
      v-if="showAnimated"
      class="mini-tile-original"
      :src="originalSrc"
      alt=""
      draggable="false"
      decoding="async"
      @load="onOriginalLoad"
      @error="onOriginalError"
    />
    <span v-if="isAnimated || sticker.isPinned" class="mini-tile-badges" aria-hidden="true">
      <span v-if="isAnimated" class="mini-badge mini-badge-format">{{ formatBadge }}</span>
      <span v-if="sticker.isPinned" class="mini-badge mini-badge-pin">置顶</span>
    </span>
    <span v-if="density !== 'compact'" class="mini-tile-label">{{ label }}</span>
    <button type="button" class="mini-tile-favorite" :class="{ 'is-favorite': sticker.isFavorite }" :aria-pressed="sticker.isFavorite" :aria-label="sticker.isFavorite ? '取消收藏' : '收藏'" :title="sticker.isFavorite ? '取消收藏' : '收藏'" @pointerdown.stop @click.stop.prevent="onFavorite" @keydown.stop><span aria-hidden="true">{{ sticker.isFavorite ? "♥" : "♡" }}</span></button>
  </div>
</template>
