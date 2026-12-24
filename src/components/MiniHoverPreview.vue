<script setup lang="ts">
import { computed } from "vue";
import { fileUrl, formatBytes } from "../api/ipc";
import type { StickerDto } from "../types/models";
import type { HoverPreviewPlacement } from "../utils/miniLayout";

/** 迷你窗内部的纯展示浮层：不创建任何窗口，pointer-events:none，不拦截点击/收藏/滚动。 */
const props = defineProps<{ sticker: StickerDto; placement: HoverPreviewPlacement }>();
const label = computed(() => props.sticker.name.trim() || props.sticker.origFilename || "未命名表情");
const boxStyle = computed(() => ({
  left: props.placement.left + "px",
  top: props.placement.top + "px",
  width: props.placement.width + "px",
  height: props.placement.height + "px",
  maxWidth: props.placement.maxWidth + "px",
  maxHeight: props.placement.maxHeight + "px",
}));
</script>
<template>
  <div class="mini-hover-preview" :style="boxStyle" aria-hidden="true">
    <div class="mini-hover-media">
      <img :src="fileUrl(sticker)" alt="" draggable="false" decoding="async" class="mini-hover-image" />
    </div>
    <div class="mini-hover-info">
      <span class="mini-hover-name" :title="label">{{ label }}</span>
      <span class="mini-hover-meta">{{ sticker.format.toUpperCase() }} · {{ sticker.width }}×{{ sticker.height }} · {{ formatBytes(sticker.fileSize) }}</span>
    </div>
  </div>
</template>
