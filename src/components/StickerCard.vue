<script setup lang="ts">
import { computed } from "vue";
import { thumbUrl } from "../api/ipc";
import { tagTint, safeColor } from "../utils/ui";
import type { StickerDto } from "../types/models";
import UiIcon from "./UiIcon.vue";

interface SelectModifiers {
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
}

const props = withDefaults(
  defineProps<{
    sticker: StickerDto;
    selected?: boolean;
    draggable?: boolean;
    /** 是否允许按住卡片拖到左侧分类（用指针事件实现，不依赖会被 Windows 原生拖入禁用的 HTML5 DnD）。 */
    dragging?: boolean;
    density?: "compact" | "normal" | "large";
  }>(),
  { selected: false, draggable: true, dragging: false, density: "normal" },
);

const emit = defineEmits<{
  (e: "select", modifiers: SelectModifiers): void;
  (e: "dragpointerdown", event: PointerEvent): void;
  (e: "favorite", id: number): void;
}>();

const displayName = computed(
  () => props.sticker.name.trim() || props.sticker.origFilename.trim() || "未命名表情",
);
const aliasHint = computed(() => props.sticker.aliases.trim());
const tooltip = computed(() =>
  [
    displayName.value,
    aliasHint.value ? `别名：${aliasHint.value}` : "",
    `${props.sticker.width} × ${props.sticker.height} · ${(props.sticker.format || "").toUpperCase()}`,
    props.sticker.categoryName ? `分类：${props.sticker.categoryName}` : "",
  ]
    .filter(Boolean)
    .join("\n"),
);
const visibleTags = computed(() => props.sticker.tags.slice(0, 3));
const extraTagCount = computed(() => Math.max(0, props.sticker.tags.length - 3));

function modifiersOf(event: MouseEvent | KeyboardEvent): SelectModifiers {
  return { shiftKey: event.shiftKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey };
}

function onPointerDown(event: PointerEvent) {
  // 回收站卡片也上报长按（用于框选），是否允许短拖分类由父级按视图决定。
  if (!event.isPrimary || event.button !== 0) return;
  emit("dragpointerdown", event);
}
</script>

<template>
  <article
    class="group relative flex cursor-pointer select-none flex-col overflow-hidden rounded-xl border transition duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-indigo-300"
    :class="[
      selected
        ? 'is-selected border-indigo-400/90 bg-indigo-950/50 shadow-lg shadow-indigo-950/50 ring-2 ring-indigo-400/60'
        : 'border-zinc-800/90 bg-zinc-900/60 hover:border-zinc-600 hover:bg-zinc-900',
      dragging ? 'cursor-grabbing opacity-45' : '',
    ]"
    :title="tooltip"
    role="option"
    :data-marquee-card-id="sticker.id"
    :aria-selected="selected"
    tabindex="0"
    @click="emit('select', modifiersOf($event))"
    @keydown.enter.prevent="emit('select', modifiersOf($event))"
    @keydown.space.prevent="emit('select', modifiersOf($event))"
    @pointerdown="onPointerDown"
    @dragstart.prevent
  >
    <div class="relative aspect-square overflow-hidden bg-[radial-gradient(circle_at_50%_38%,#1e2337_0%,#0b0d15_78%)]">
      <img
        :src="thumbUrl(sticker)"
        :alt="displayName"
        loading="lazy"
        decoding="async"
        draggable="false"
        class="size-full object-contain p-1.5 transition duration-200 group-hover:scale-[1.03]"
        @error="($event.target as HTMLImageElement).style.visibility = 'hidden'"
      />
      <span class="absolute left-1.5 top-1.5 rounded-md bg-zinc-950/75 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-zinc-200 backdrop-blur-sm">
        {{ sticker.format || "IMG" }}
      </span>
      <div class="pointer-events-none absolute right-1.5 top-1.5 flex flex-col items-end gap-1">
        <span
          v-if="sticker.isAnimated"
          class="rounded-md bg-gradient-to-r from-fuchsia-500 to-indigo-500 px-1.5 py-0.5 text-[10px] font-semibold text-white shadow-sm"
        >
          动图
        </span>
        <span
          v-if="sticker.isPinned"
          class="inline-flex items-center gap-0.5 rounded-md bg-amber-400/90 px-1 py-0.5 text-[10px] font-semibold text-amber-950"
          title="已置顶"
        >
          <UiIcon name="pin" class="size-3" />
          置顶
        </span>
      </div>
      <span
        v-if="selected"
        class="absolute bottom-1.5 left-1.5 grid size-5 place-items-center rounded-full bg-indigo-500 text-white shadow-md shadow-indigo-950/60 ring-2 ring-zinc-950/60"
      >
        <UiIcon name="check" class="size-3.5" />
      </span>
      <button
        type="button"
        class="sticker-favorite-btn absolute bottom-1.5 right-1.5 z-10 grid place-items-center rounded-lg border backdrop-blur-sm transition focus:outline-none focus-visible:ring-2 focus-visible:ring-rose-300"
        :class="[
          density === 'compact' ? 'is-compact size-6 text-xs' : 'size-7 text-sm',
          sticker.isFavorite
            ? 'is-favorite border-rose-400/70 bg-rose-500/90 text-white opacity-100 shadow-md shadow-rose-950/50'
            : 'border-white/15 bg-zinc-950/45 text-white/65 opacity-65 hover:border-rose-300/50 hover:text-white hover:opacity-100 focus-visible:opacity-100',
        ]"
        :aria-pressed="sticker.isFavorite"
        :aria-label="sticker.isFavorite ? '取消收藏' : '收藏'"
        :title="sticker.isFavorite ? '取消收藏（不改变多选）' : '收藏（不改变多选）'"
        @pointerdown.stop
        @click.stop.prevent="emit('favorite', sticker.id)"
        @keydown.enter.stop.prevent="emit('favorite', sticker.id)"
        @keydown.space.stop.prevent="emit('favorite', sticker.id)"
      ><span aria-hidden="true">{{ sticker.isFavorite ? "♥" : "♡" }}</span></button>
    </div>

    <div v-if="density !== 'compact'" class="min-w-0 flex-1 space-y-1 px-2.5 py-2">
      <p class="truncate text-xs font-medium text-zinc-100">{{ displayName }}</p>
      <p class="truncate text-[10px] text-zinc-500">
        {{ aliasHint ? `别名 · ${aliasHint}` : `${sticker.width} × ${sticker.height}` }}
      </p>
      <div class="flex items-center justify-between gap-1.5 text-[10px] text-zinc-500">
        <span class="min-w-0 truncate" :title="sticker.categoryName">{{ sticker.categoryName || "无分类" }}</span>
        <span class="shrink-0 tabular-nums" :title="`已使用 ${sticker.useCount} 次`">×{{ sticker.useCount }}</span>
      </div>
      <div v-if="visibleTags.length > 0" class="flex flex-wrap items-center gap-1 pt-0.5">
        <span
          v-for="tag in visibleTags"
          :key="tag.id"
          class="inline-flex max-w-[72px] items-center gap-1 truncate rounded px-1 py-px text-[9px] leading-tight text-zinc-200"
          :style="{ backgroundColor: tagTint(safeColor(tag.color), 0.22) }"
          :title="tag.name"
        >
          <span class="size-1.5 shrink-0 rounded-full" :style="{ backgroundColor: safeColor(tag.color) }"></span>
          <span class="truncate">{{ tag.name }}</span>
        </span>
        <span v-if="extraTagCount > 0" class="text-[9px] text-zinc-500">+{{ extraTagCount }}</span>
      </div>
    </div>
  </article>
</template>
