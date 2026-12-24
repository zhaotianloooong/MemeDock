<script setup lang="ts">
import { computed } from "vue";
import type { ImportReport } from "../types/models";
import { describeDuplicateDetail, describeExistingOutcome, isDropImportReport } from "../utils/dropImport";
import UiIcon from "./UiIcon.vue";

const props = withDefaults(
  defineProps<{
    report: ImportReport;
    title?: string;
    closable?: boolean;
  }>(),
  { title: "导入结果", closable: false },
);

const emit = defineEmits<{ (e: "close"): void }>();

/** 新版拖入报告会标明重复图的处理结果；旧导入报告没有该契约，仍按“重复跳过”展示。 */
const dropReport = computed(() => (isDropImportReport(props.report) ? props.report : null));
const existingSummary = computed(() => (dropReport.value ? describeExistingOutcome(dropReport.value) : null));
const targetActive = computed(() => {
  const target = dropReport.value?.target;
  return Boolean(target && (target.categoryId !== null || target.tagIds.length > 0 || target.favorite));
});

function duplicateOutcome(index: number): { text: string; tone: string } | null {
  const report = dropReport.value;
  const detail = report?.duplicateDetails[index];
  if (!report || !detail) return null;
  const tone =
    detail.status === "supplemented"
      ? "text-emerald-200"
      : detail.status === "trashed"
        ? "text-amber-200"
        : detail.status === "failed"
          ? "text-rose-200"
          : "text-zinc-400";
  return { text: describeDuplicateDetail(detail, targetActive.value), tone };
}

const stats = computed(() => [
  { key: "scanned", label: "扫描", value: props.report.scanned, class: "text-zinc-100" },
  { key: "imported", label: "新入库", value: props.report.imported.length, class: "text-emerald-300" },
  { key: "duplicates", label: dropReport.value ? "已存在" : "重复跳过", value: props.report.duplicates.length, class: "text-amber-300" },
  { key: "filtered", label: "过滤噪声", value: props.report.filtered.length, class: "text-sky-300" },
  {
    key: "errors",
    label: "失败",
    value: props.report.errors.length,
    class: props.report.errors.length > 0 ? "text-rose-300" : "text-zinc-400",
  },
]);

const importedNames = computed(() => props.report.imported.slice(0, 12));
</script>

<template>
  <section class="rounded-xl border border-zinc-700/80 bg-zinc-900/80 text-xs shadow-lg shadow-black/20">
    <header class="flex flex-wrap items-center gap-x-4 gap-y-1 border-b border-zinc-800/80 px-3.5 py-2.5">
      <span class="inline-flex items-center gap-1.5 font-semibold text-zinc-100">
        <UiIcon name="check" class="size-3.5 text-indigo-300" />
        {{ title }}
      </span>
      <div class="flex flex-wrap items-center gap-x-4 gap-y-1">
        <span v-for="stat in stats" :key="stat.key" class="whitespace-nowrap">
          <span class="text-zinc-500">{{ stat.label }} </span>
          <span class="font-semibold tabular-nums" :class="stat.class">{{ stat.value }}</span>
        </span>
      </div>
      <button
        v-if="closable"
        type="button"
        class="ml-auto inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100"
        title="关闭结果"
        @click="emit('close')"
      >
        <UiIcon name="x" class="size-3.5" />
        关闭
      </button>
    </header>

    <div class="space-y-2 px-3.5 py-2.5">
      <p v-if="report.scanned === 0 && report.imported.length === 0 && report.errors.length === 0" class="text-zinc-400">
        没有扫描到可处理的文件。
      </p>

      <div v-if="importedNames.length > 0" class="flex flex-wrap items-center gap-1.5">
        <span class="text-zinc-500">新入库：</span>
        <span
          v-for="item in importedNames"
          :key="item.id"
          class="max-w-[180px] truncate rounded-md bg-emerald-500/10 px-1.5 py-0.5 text-emerald-200"
          :title="item.name || item.origFilename"
        >
          {{ item.name || item.origFilename || "#" + item.id }}
        </span>
        <span v-if="report.imported.length > importedNames.length" class="text-zinc-500">
          等共 {{ report.imported.length }} 张
        </span>
      </div>

      <p v-if="existingSummary" class="rounded-lg border border-amber-900/50 bg-amber-950/20 px-2.5 py-1.5 leading-relaxed text-amber-100/90">
        {{ existingSummary }}
      </p>

      <ul v-if="report.warnings.length > 0" class="space-y-1 text-amber-300/90">
        <li v-for="(warning, index) in report.warnings" :key="index" class="flex items-start gap-1.5">
          <UiIcon name="alert" class="mt-0.5 size-3.5 shrink-0" />
          <span class="break-all">{{ warning }}</span>
        </li>
      </ul>

      <div class="flex flex-wrap items-center gap-2">
        <details v-if="report.errors.length > 0" class="min-w-[200px] flex-1 rounded-lg border border-rose-900/60 bg-rose-950/25">
          <summary class="cursor-pointer select-none px-2.5 py-1.5 font-medium text-rose-200">
            失败明细（{{ report.errors.length }}）
          </summary>
          <ul class="max-h-44 space-y-1.5 overflow-y-auto border-t border-rose-900/50 px-2.5 py-2 text-rose-200/90">
            <li v-for="(failure, index) in report.errors" :key="index" class="space-y-0.5">
              <p class="break-all font-mono text-[11px] text-rose-100/90">{{ failure.path }}</p>
              <p class="text-rose-300/80">[{{ failure.code || "ERROR" }}] {{ failure.message }}</p>
            </li>
          </ul>
        </details>

        <details v-if="report.filtered.length > 0" class="min-w-[200px] flex-1 rounded-lg border border-sky-900/60 bg-sky-950/25">
          <summary class="cursor-pointer select-none px-2.5 py-1.5 font-medium text-sky-200">
            过滤明细（{{ report.filtered.length }}）
          </summary>
          <ul class="max-h-44 space-y-1.5 overflow-y-auto border-t border-sky-900/50 px-2.5 py-2 text-sky-200/90">
            <li v-for="(entry, index) in report.filtered" :key="index" class="space-y-0.5">
              <p class="break-all font-mono text-[11px] text-sky-100/90">{{ entry.path }}</p>
              <p class="text-sky-300/80">[{{ entry.code || "FILTERED" }}] {{ entry.message }}</p>
            </li>
          </ul>
        </details>

        <details v-if="report.duplicates.length > 0" class="min-w-[200px] flex-1 rounded-lg border border-amber-900/60 bg-amber-950/20">
          <summary class="cursor-pointer select-none px-2.5 py-1.5 font-medium text-amber-200">
            {{ dropReport ? "已存在图片明细" : "重复跳过明细" }}（{{ report.duplicates.length }}）
          </summary>
          <ul class="max-h-44 space-y-1 overflow-y-auto border-t border-amber-900/50 px-2.5 py-2 text-amber-200/90">
            <li v-for="(dup, index) in report.duplicates" :key="index" class="flex items-start gap-2">
              <span class="shrink-0 font-mono text-[11px] text-amber-300/80">#{{ dup.existingId }}</span>
              <span class="min-w-0 flex-1">
                <span class="block break-all font-mono text-[11px]">{{ dup.path }}</span>
                <span
                  v-if="duplicateOutcome(index)"
                  class="mt-0.5 block text-[11px] leading-relaxed"
                  :class="duplicateOutcome(index)?.tone"
                >
                  {{ duplicateOutcome(index)?.text }}
                </span>
              </span>
            </li>
          </ul>
        </details>
      </div>
    </div>
  </section>
</template>
