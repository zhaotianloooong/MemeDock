<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { poolThumbUrl } from "../api/miniIpc";
import UiIcon from "./UiIcon.vue";
import type { PoolItemDto, TagDto } from "../types/models";
import { isPoolFavoriteLit, isPoolTargetLit, poolTilePlaceholder } from "../utils/miniPool";

/**
 * 迷你窗淘金池卡片：默认只显示轻量缩略图（不在前台探测原图尺寸/动画）。
 * 不设底栏/常驻按钮；仅在鼠标悬停或键盘选中时显示深色半透明底托的 ⭐/❤️ 悬浮角标。
 */
const props = withDefaults(
  defineProps<{
    item: PoolItemDto;
    index: number;
    selected?: boolean;
    keyboardActive?: boolean;
    density?: "compact" | "normal" | "large";
    targetCategoryId: number | null;
    targetCategoryName?: string;
    /** 本次在迷你窗里从池拖入的标签：池 DTO 不带标签关联，仅作成功后即时角标反馈。 */
    appliedTags?: Array<Pick<TagDto, "id" | "name" | "color">>;
  }>(),
  { selected: false, keyboardActive: false, density: "normal", targetCategoryName: "", appliedTags: () => [] },
);

const emit = defineEmits<{
  (e: "select", index: number): void;
  (e: "activate", index: number): void;
  (e: "favorite", index: number): void;
  (e: "target", index: number): void;
  (e: "contextmenu", event: MouseEvent, index: number): void;
}>();

const thumbBroken = ref(false);
const isMissing = computed(() => props.item.status === "missing");
const favoriteLit = computed(() => isPoolFavoriteLit(props.item));
const targetLit = computed(() => isPoolTargetLit(props.item, props.targetCategoryId));
const showActions = computed(() => props.selected && props.keyboardActive);
const thumbSrc = computed(() => {
  if (isMissing.value || thumbBroken.value || !props.item.thumbAbsPath) return null;
  return poolThumbUrl(props.item);
});
const placeholder = computed(() => {
  if (thumbSrc.value) return null;
  return poolTilePlaceholder(props.item, { thumbBroken: thumbBroken.value });
});
const formatBadge = computed(() => props.item.format.trim().toUpperCase() || "FILE");
const targetCategoryName = computed(() => props.targetCategoryName.trim() || "目标分类");
const targetTitle = computed(() => {
  if (props.targetCategoryId === null) {
    return targetLit.value
      ? "⭐ 已在主库（不指定分类）· 点击状态保持不变"
      : "⭐ 仅收入主库（不指定分类），不强制归入任何分类";
  }
  return targetLit.value
    ? `⭐ 已加入「${targetCategoryName.value}」· 点击从该分类移出（其它分类保留）`
    : `⭐ 加入「${targetCategoryName.value}」（不影响其它分类与收藏）`;
});
const favoriteTitle = computed(() =>
  favoriteLit.value ? "❤️ 已收藏 · 点击取消收藏（表情与分类保留）" : "❤️ 收入「收藏」（不强制归入任何分类）",
);
const tileLabel = computed(() => {
  const path = props.item.originalPath;
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || `缓存条目 #${props.item.id}`;
});

watch(
  () => [props.item.thumbAbsPath, props.item.thumbRelPath, props.item.id],
  () => {
    thumbBroken.value = false;
  },
);

function onThumbError() {
  thumbBroken.value = true;
}
function onFocus() {
  emit("select", props.index);
}
function onFavorite() {
  emit("favorite", props.index);
}
function onTarget() {
  emit("target", props.index);
}
function onContextMenu(event: MouseEvent) {
  emit("contextmenu", event, props.index);
}
function onKeydown(event: KeyboardEvent) {
  if (event.target !== event.currentTarget) return;
  if (event.repeat || event.isComposing || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    event.stopPropagation();
    emit("activate", props.index);
  }
}
</script>

<template>
  <div
    class="mini-tile mini-pool-tile"
    :class="{
      'is-selected': selected,
      'is-keyboard-active': selected && keyboardActive,
      'show-actions': showActions,
      'is-missing': isMissing,
      'is-compact': density === 'compact',
    }"
    role="button"
    tabindex="0"
    :title="isMissing ? `${tileLabel} · 原缓存已被 QQ 清理` : `${tileLabel} · 点击或 Enter 直接发送原图（不收入主库）`"
    :aria-label="`缓存表情 ${tileLabel}${isMissing ? '，原缓存已被 QQ 清理' : ''}`"
    :aria-current="selected ? 'true' : undefined"
    :data-pool-id="item.id"
    :data-mini-index="index"
    @focus="onFocus"
    @click="emit('activate', index)"
    @keydown="onKeydown"
    @contextmenu.prevent="onContextMenu"
  >
    <img
      v-if="thumbSrc"
      class="mini-tile-thumb mini-pool-thumb"
      :src="thumbSrc"
      alt=""
      draggable="false"
      loading="lazy"
      decoding="async"
      @error="onThumbError"
    />
    <div v-else class="mini-pool-placeholder" :class="{ 'is-missing': isMissing }" role="note">
      <span class="mini-pool-placeholder-mark" aria-hidden="true">{{ isMissing ? "∅" : "◌" }}</span>
      <span class="mini-pool-placeholder-text">{{ placeholder }}</span>
    </div>
    <span class="mini-pool-format" aria-hidden="true">{{ formatBadge }}</span>
    <span v-if="isMissing" class="mini-pool-status is-missing">已失效</span>
    <span v-else-if="item.status === 'promoted'" class="mini-pool-status">已入库</span>
    <div v-if="!isMissing && appliedTags.length > 0" class="mini-pool-applied-tags" :aria-label="'本次拖入标签：' + appliedTags.map((tag) => tag.name).join('、')">
      <span v-for="tag in appliedTags.slice(0, 2)" :key="'applied-tag-' + tag.id" class="mini-pool-applied-tag" :title="'已打上标签「' + tag.name + '」'">
        <span class="mini-pool-applied-dot" :style="{ backgroundColor: tag.color || '#ff8fab' }" aria-hidden="true"></span>
        <span class="mini-pool-applied-name">{{ tag.name }}</span>
      </span>
    </div>
    <div v-if="!isMissing" class="mini-pool-badges" role="group" aria-label="缓存表情快捷操作">
      <button
        type="button"
        class="mini-pool-badge-btn is-target"
        :class="{ 'is-lit': targetLit }"
        :aria-pressed="targetLit"
        :aria-label="targetLit ? `已加入${targetCategoryName}，点击移出` : `加入${targetCategoryName}`"
        :title="targetTitle"
        @pointerdown.stop
        @click.stop.prevent="onTarget"
        @keydown.stop
      >
        <UiIcon :name="targetLit ? 'star-filled' : 'star'" />
      </button>
      <button
        type="button"
        class="mini-pool-badge-btn is-favorite"
        :class="{ 'is-lit': favoriteLit }"
        :aria-pressed="favoriteLit"
        :aria-label="favoriteLit ? '取消收藏' : '收入收藏（不归类）'"
        :title="favoriteTitle"
        @pointerdown.stop
        @click.stop.prevent="onFavorite"
        @keydown.stop
      >
        <UiIcon :name="favoriteLit ? 'heart-filled' : 'heart'" />
      </button>
    </div>
  </div>
</template>
