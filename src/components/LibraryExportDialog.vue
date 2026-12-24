<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  cancelLibraryOperation,
  errorMessage,
  formatBytes,
  openOutputDirectory,
  previewLibraryExport,
  startLibraryExport,
} from "../api/ipc";
import type {
  CategoryDto,
  ExportFilter,
  ExportLayout,
  ExportPreview,
  ExportProgress,
  ExportReport,
  ExportScope,
  ExportTimeFilter,
} from "../types/models";
import { formatDateTime, newOperationId } from "../utils/ui";
import UiIcon from "./UiIcon.vue";

const props = defineProps<{
  categories: CategoryDto[];
  initialScope?: ExportScope;
  initialCategoryId?: number | null;
  initialStickerIds?: number[];
}>();
const emit = defineEmits<{
  (e: "close"): void;
  (e: "notify", message: string, kind?: "success" | "error" | "warning" | "info"): void;
}>();

const selectedIds = Array.from(new Set(props.initialStickerIds ?? []));
const hasInitialCategory = props.initialCategoryId !== null && props.initialCategoryId !== undefined && props.categories.some((cat) => cat.id === props.initialCategoryId);
const categoryId = ref<number | null>(hasInitialCategory ? props.initialCategoryId! : (props.categories[0]?.id ?? null));
function resolveInitialScope(): ExportScope {
  const initial = props.initialScope ?? "all";
  if (initial === "selected") return selectedIds.length > 0 ? "selected" : "all";
  if (initial === "category") return hasInitialCategory ? "category" : "all";
  return initial;
}
const scope = ref<ExportScope>(resolveInitialScope());
const timeFilter = ref<ExportTimeFilter>("all");
const customDate = ref("");
const layout = ref<ExportLayout>("by_category");
const includeManifest = ref(true);
const destination = ref("");
const preview = ref<ExportPreview | null>(null);
const previewLoading = ref(false);
const previewError = ref("");
let previewSeq = 0;

const running = ref(false);
const cancelling = ref(false);
const progress = ref<ExportProgress | null>(null);
const result = ref<ExportReport | null>(null);
const operationError = ref("");
const openError = ref("");
const opening = ref(false);
let activeOpId: string | null = null;

let disposed = false;
let unlistenProgress: UnlistenFn | null = null;
let unlistenReady: Promise<void> = Promise.resolve();

const scopeOptions = computed<Array<{ value: ExportScope; label: string }>>(() => {
  const options: Array<{ value: ExportScope; label: string }> = [
    { value: "all", label: "全部主库" },
    { value: "favorites", label: "仅收藏" },
  ];
  if (props.categories.length > 0) {
    options.push({ value: "category", label: props.initialScope === "category" ? "当前分类" : "指定分类" });
  }
  if (selectedIds.length > 0) {
    options.push({ value: "selected", label: "当前多选（" + selectedIds.length + " 张）" });
  }
  return options;
});

const selectedCategory = computed(() => props.categories.find((cat) => cat.id === categoryId.value) ?? null);

/** 自定义起始日期：按用户本地时区的当天 00:00:00 换算，和后端一样用毫秒时间戳比较入库时间。 */
function parseDateStart(raw: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(raw);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const date = new Date(year, month - 1, day, 0, 0, 0, 0);
  if (date.getFullYear() !== year || date.getMonth() !== month - 1 || date.getDate() !== day) return null;
  const ms = date.getTime();
  return Number.isFinite(ms) && ms > 0 ? ms : null;
}

const filterProblem = computed(() => {
  if (scope.value === "category") {
    if (categoryId.value === null) return "请选择要导出的分类。";
    if (!selectedCategory.value) return "所选分类已不存在，请重新选择。";
  }
  if (timeFilter.value === "custom") {
    if (!customDate.value) return "请选择自定义起始日期。";
    if (parseDateStart(customDate.value) === null) return "自定义起始日期无效，请重新选择。";
  }
  return "";
});

function buildFilter(): ExportFilter {
  return {
    scope: scope.value,
    categoryId: scope.value === "category" ? categoryId.value : null,
    stickerIds: scope.value === "selected" ? [...selectedIds] : [],
    timeFilter: timeFilter.value,
    customSinceMs: timeFilter.value === "custom" ? parseDateStart(customDate.value) : null,
  };
}

function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "—";
  if (ms < 1000) return Math.round(ms) + " 毫秒";
  if (ms < 60_000) return (ms / 1000).toFixed(ms < 10_000 ? 1 : 0) + " 秒";
  return Math.floor(ms / 60_000) + " 分 " + Math.round((ms % 60_000) / 1000) + " 秒";
}

async function refreshPreview(): Promise<void> {
  const seq = ++previewSeq;
  preview.value = null;
  previewError.value = "";
  if (!running.value && result.value) {
    result.value = null;
    operationError.value = "";
    openError.value = "";
  }
  if (filterProblem.value) {
    previewLoading.value = false;
    previewError.value = filterProblem.value;
    return;
  }
  previewLoading.value = true;
  try {
    const res = await previewLibraryExport(buildFilter(), layout.value);
    if (disposed || seq !== previewSeq) return;
    preview.value = res;
  } catch (error) {
    if (disposed || seq !== previewSeq) return;
    previewError.value = errorMessage(error);
  } finally {
    if (!disposed && seq === previewSeq) previewLoading.value = false;
  }
}

async function chooseDestination(): Promise<void> {
  if (running.value) return;
  try {
    const selected = await open({ directory: true, multiple: false, title: "选择导出文件夹" });
    if (disposed || typeof selected !== "string" || !selected) return;
    destination.value = selected;
    result.value = null;
    operationError.value = "";
    openError.value = "";
  } catch (error) {
    if (!disposed) operationError.value = "打开文件夹选择框失败：" + errorMessage(error);
  }
}

const progressPercent = computed(() => {
  const current = progress.value;
  if (!current) return 0;
  if (current.total <= 0) return current.phase === "completed" ? 100 : 0;
  return Math.max(0, Math.min(100, Math.round((current.processed / current.total) * 100)));
});

const canStart = computed(() => {
  return !running.value && !previewLoading.value && !previewError.value && !filterProblem.value && preview.value !== null && preview.value.stickerCount > 0;
});

async function startExport(): Promise<void> {
  if (running.value) return;
  if (previewLoading.value || filterProblem.value || !preview.value) return;
  if (!destination.value.trim()) {
    operationError.value = "请先选择导出文件夹。";
    return;
  }
  if (preview.value.stickerCount === 0) {
    operationError.value = "当前筛选下没有可导出的表情。";
    return;
  }
  const currentFilter = buildFilter();
  const opId = newOperationId("export");
  activeOpId = opId;
  running.value = true;
  cancelling.value = false;
  operationError.value = "";
  openError.value = "";
  result.value = null;
  progress.value = { operationId: opId, phase: "exporting", processed: 0, total: preview.value.stickerCount, exported: 0, missing: 0, failed: 0 };
  try {
    const report = await startLibraryExport({
      filter: currentFilter,
      destination: destination.value.trim(),
      layout: layout.value,
      includeManifest: includeManifest.value,
      operationId: opId,
    });
    if (disposed) return;
    result.value = report;
    progress.value = {
      operationId: opId,
      phase: report.cancelled ? "cancelled" : "completed",
      processed: report.totalStickers,
      total: report.totalStickers,
      exported: report.exported,
      missing: report.missing,
      failed: report.failed,
    };
    if (report.cancelled) {
      emit("notify", "已取消导出，本次未完成的文件已清理。", "info");
    } else if (report.missing > 0 || report.failed > 0) {
      emit("notify", "导出完成：已导出 " + report.exported + " 张，缺失跳过 " + report.missing + " 张，失败 " + report.failed + " 张。", "warning");
    } else {
      emit("notify", "导出完成：已导出 " + report.exported + " 张表情，共 " + report.exportedFiles + " 个文件。", "success");
    }
  } catch (error) {
    if (disposed) return;
    operationError.value = errorMessage(error);
    emit("notify", "导出未完成：" + operationError.value, "error");
  } finally {
    if (activeOpId === opId) {
      running.value = false;
      cancelling.value = false;
      activeOpId = null;
    }
  }
}

async function requestCancel(): Promise<void> {
  if (!running.value || cancelling.value || !activeOpId) return;
  cancelling.value = true;
  try {
    await cancelLibraryOperation(activeOpId);
  } catch (error) {
    if (disposed) return;
    cancelling.value = false;
    operationError.value = "取消请求发送失败：" + errorMessage(error) + "，导出仍在进行中。";
  }
}

async function openDestination(): Promise<void> {
  const report = result.value;
  if (!report || report.cancelled || opening.value) return;
  opening.value = true;
  openError.value = "";
  try {
    await openOutputDirectory(report.destination);
  } catch (error) {
    if (!disposed) openError.value = errorMessage(error);
  } finally {
    if (!disposed) opening.value = false;
  }
}

function resetForAnother(): void {
  if (running.value) return;
  result.value = null;
  progress.value = null;
  operationError.value = "";
  openError.value = "";
  void refreshPreview();
}

function requestClose(): void {
  if (running.value) return;
  emit("close");
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape" || event.isComposing) return;
  event.preventDefault();
  event.stopPropagation();
  if (!running.value) requestClose();
}

watch([scope, categoryId, timeFilter, customDate, layout], () => {
  if (!running.value) void refreshPreview();
});
watch(
  () => props.categories.map((cat) => cat.id),
  () => {
    if (scope.value === "category" && !selectedCategory.value) {
      if (props.categories.length > 0) {
        categoryId.value = props.categories[0]?.id ?? null;
      } else {
        categoryId.value = null;
        scope.value = "all";
      }
    } else if (categoryId.value === null && props.categories.length > 0) {
      categoryId.value = props.categories[0]?.id ?? null;
    }
  },
);

onMounted(() => {
  window.addEventListener("keydown", onWindowKeydown, true);
  unlistenReady = (async () => {
    try {
      const unlisten = await listen<ExportProgress>("export://progress", ({ payload }) => {
        if (disposed || !running.value || !activeOpId || payload.operationId !== activeOpId) return;
        progress.value = payload;
      });
      if (disposed) unlisten();
      else unlistenProgress = unlisten;
    } catch (error) {
      console.error("[export] 监听导出进度失败", error);
    }
  })();
  void unlistenReady.then(() => {
    if (!disposed) void refreshPreview();
  });
});

onBeforeUnmount(() => {
  disposed = true;
  previewSeq++;
  window.removeEventListener("keydown", onWindowKeydown, true);
  try {
    unlistenProgress?.();
  } catch {
    // 忽略卸载期间取消监听的错误。
  }
  unlistenProgress = null;
});
</script>

<template>
  <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-sm" @mousedown.self="requestClose">
    <div class="relative flex max-h-[92vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-zinc-700/80 bg-zinc-900 shadow-2xl shadow-black/60" role="dialog" aria-modal="true" aria-labelledby="export-dialog-title">
      <header class="flex shrink-0 items-start gap-3 border-b border-zinc-800 px-5 py-4">
        <div class="grid size-9 shrink-0 place-items-center rounded-xl bg-gradient-to-br from-indigo-500/25 to-sky-500/15 text-indigo-300 ring-1 ring-indigo-400/30">
          <UiIcon name="save" class="size-5" />
        </div>
        <div class="min-w-0 flex-1">
          <h2 id="export-dialog-title" class="text-base font-semibold text-zinc-100">导出表情包</h2>
          <p class="mt-0.5 text-xs text-zinc-400">原图无损复制到本地文件夹，动图保持可播放；先预览，再导出。</p>
        </div>
        <button type="button" class="grid size-8 place-items-center rounded-lg text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40" :disabled="running" title="关闭" aria-label="关闭导出表情包" @click="requestClose">
          <UiIcon name="x" class="size-4" />
        </button>
      </header>

      <div class="scroll-slim min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs">
        <div class="flex items-start gap-2.5 rounded-xl border border-indigo-500/30 bg-indigo-500/10 px-3.5 py-3 leading-relaxed text-indigo-100">
          <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-indigo-300" />
          <p>只导出<b>已收入主库且不在回收站</b>的表情。淘金池里尚未收入的缓存项不会导出；全程不读取、不改动 QQ 原始缓存。</p>
        </div>

        <fieldset :disabled="running" class="min-w-0">
          <legend class="mb-2 font-semibold text-zinc-200">导出范围</legend>
          <div class="grid grid-cols-2 gap-2 sm:grid-cols-4" role="radiogroup" aria-label="导出范围">
            <button v-for="option in scopeOptions" :key="option.value" type="button" role="radio" :aria-checked="scope === option.value" class="rounded-xl border px-3 py-2.5 text-left leading-snug transition disabled:cursor-not-allowed disabled:opacity-50" :class="scope === option.value ? 'border-indigo-400/70 bg-indigo-500/15 text-indigo-100' : 'border-zinc-800 bg-zinc-950/40 text-zinc-300 hover:border-zinc-700'" @click="scope = option.value">
              {{ option.label }}
            </button>
          </div>
          <div v-if="scope === 'category'" class="mt-3 flex flex-wrap items-center gap-2">
            <label for="export-category" class="text-zinc-400">要导出的分类</label>
            <select id="export-category" v-model="categoryId" class="h-8 min-w-[190px] max-w-full rounded-lg border border-zinc-700 bg-zinc-950 px-2 text-xs text-zinc-100 outline-none transition focus:border-indigo-500 disabled:opacity-50">
              <option v-for="cat in categories" :key="cat.id" :value="cat.id">{{ cat.icon ? cat.icon + " " : "" }}{{ cat.name }}</option>
            </select>
          </div>
          <p v-if="scope === 'selected'" class="mt-2 leading-relaxed text-zinc-400">仅导出当前多选的 {{ selectedIds.length }} 张；其中已在回收站的会被排除。</p>
        </fieldset>

        <div class="grid gap-4 sm:grid-cols-2">
          <div class="min-w-0">
            <label for="export-time-filter" class="mb-2 block font-semibold text-zinc-200">时间筛选</label>
            <div class="flex flex-wrap items-center gap-2">
              <select id="export-time-filter" v-model="timeFilter" :disabled="running" class="h-9 min-w-[170px] flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 text-xs text-zinc-100 outline-none transition focus:border-indigo-500 disabled:opacity-50">
                <option value="all">全部时间</option>
                <option value="recent2">最近 2 天</option>
                <option value="recent7">最近 7 天</option>
                <option value="custom">自定义起始日期</option>
              </select>
              <input v-if="timeFilter === 'custom'" v-model="customDate" type="date" :disabled="running" aria-label="自定义起始日期" class="h-9 min-w-[150px] rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 text-xs text-zinc-100 outline-none transition focus:border-indigo-500 disabled:opacity-50" />
            </div>
            <p class="mt-2 leading-relaxed text-zinc-400">
              依据：<b class="font-medium text-zinc-300">按入库时间筛选</b>（首次收入主库的时间），不是收藏时间或最近使用时间。
              <span v-if="preview?.cutoffMs" class="mt-1 block text-indigo-200/90">本次起始时间：{{ formatDateTime(preview.cutoffMs) }}（本机时间）</span>
            </p>
          </div>
          <div class="min-w-0">
            <label class="mb-2 block font-semibold text-zinc-200">保存到本地文件夹</label>
            <button type="button" class="inline-flex h-9 items-center gap-1.5 rounded-lg border border-indigo-500/40 bg-indigo-500/10 px-3 text-xs font-medium text-indigo-100 transition hover:bg-indigo-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="running" @click="chooseDestination">
              <UiIcon name="folder" class="size-4" />选择文件夹…
            </button>
            <p v-if="destination" class="mt-2 break-all rounded-lg border border-zinc-800 bg-zinc-950/60 px-2.5 py-2 leading-relaxed text-zinc-300">{{ destination }}</p>
            <p v-else class="mt-2 text-zinc-500">尚未选择导出位置。</p>
          </div>
        </div>

        <fieldset :disabled="running" class="min-w-0">
          <legend class="mb-2 font-semibold text-zinc-200">目录结构</legend>
          <div class="grid gap-2 sm:grid-cols-2" role="radiogroup" aria-label="目录结构">
            <button type="button" role="radio" :aria-checked="layout === 'by_category'" class="rounded-xl border px-3.5 py-3 text-left leading-relaxed transition disabled:cursor-not-allowed disabled:opacity-50" :class="layout === 'by_category' ? 'border-indigo-400/70 bg-indigo-500/15 text-indigo-50' : 'border-zinc-800 bg-zinc-950/40 text-zinc-300 hover:border-zinc-700'" @click="layout = 'by_category'">
              <span class="block font-medium">按分类建子文件夹</span>
              <span class="mt-1 block text-[11px] text-zinc-400">多分类表情在每个所属分类各放一份；无分类表情统一放在导出根目录。</span>
            </button>
            <button type="button" role="radio" :aria-checked="layout === 'flat'" class="rounded-xl border px-3.5 py-3 text-left leading-relaxed transition disabled:cursor-not-allowed disabled:opacity-50" :class="layout === 'flat' ? 'border-indigo-400/70 bg-indigo-500/15 text-indigo-50' : 'border-zinc-800 bg-zinc-950/40 text-zinc-300 hover:border-zinc-700'" @click="layout = 'flat'">
              <span class="block font-medium">平铺到同一目录</span>
              <span class="mt-1 block text-[11px] text-zinc-400">每张表情只在导出根目录保留一份，不创建分类子文件夹。</span>
            </button>
          </div>
        </fieldset>

        <label class="flex cursor-pointer items-start gap-2.5 rounded-xl border border-zinc-800 bg-zinc-950/40 px-3.5 py-3 leading-relaxed">
          <input v-model="includeManifest" type="checkbox" :disabled="running" class="mt-0.5 size-4 shrink-0 accent-indigo-500" />
          <span class="min-w-0">
            <span class="block font-medium text-zinc-200">附带元数据清单（推荐）</span>
            <span class="mt-1 block text-[11px] text-zinc-400">记录筛选条件、导出位置（仅相对文件名）以及表情名称、别名、标签、所属分类、收藏状态和入库时间。严禁写入本机绝对路径、QQ 缓存路径或 QQ 号。</span>
          </span>
        </label>

        <div class="rounded-xl border border-zinc-700/80 bg-zinc-950/60 px-4 py-3.5" aria-live="polite">
          <div class="flex items-center justify-between gap-3">
            <span class="font-semibold text-zinc-100">实时预览</span>
            <span class="inline-flex items-center gap-1.5 text-indigo-200/90">
              <span v-if="previewLoading" class="size-3 animate-spin rounded-full border-2 border-indigo-300/30 border-t-indigo-300"></span>
              <template v-if="previewLoading">正在统计…</template>
            </span>
          </div>
          <p v-if="previewError" class="mt-2 break-words leading-relaxed text-rose-300">{{ previewError }}</p>
          <template v-else-if="preview">
            <div class="mt-2.5 flex flex-wrap items-baseline gap-x-2 gap-y-1">
              <span class="text-sm font-semibold text-zinc-100">预计导出 <b class="text-lg tabular-nums text-indigo-200">{{ preview.availableStickerCount }}</b> 张表情</span>
              <span class="text-zinc-400">/ {{ preview.availableCopyCount }} 个图片文件 · 约 {{ formatBytes(preview.totalBytes) }}</span>
            </div>
            <p class="mt-1.5 leading-relaxed text-zinc-400">符合筛选条件共 {{ preview.stickerCount }} 张；<span class="text-zinc-300">按入库时间筛选</span><template v-if="preview.categoryName">，分类「{{ preview.categoryName }}」</template>。</p>
            <p v-if="preview.missingCount > 0" class="mt-1.5 leading-relaxed text-amber-300">其中 {{ preview.missingCount }} 张的原图文件缺失，导出时会跳过并计入「缺失跳过」。</p>
            <p v-if="preview.stickerCount === 0" class="mt-1.5 leading-relaxed text-zinc-400">当前条件下没有可导出的表情，请调整范围或时间筛选。</p>
            <p v-else-if="layout === 'by_category' && preview.availableCopyCount > preview.availableStickerCount" class="mt-1.5 leading-relaxed text-zinc-400">多分类表情会在每个所属分类各复制一份，所以图片文件数多于表情张数。</p>
          </template>
        </div>

        <div v-if="running" class="rounded-xl border border-indigo-500/35 bg-indigo-500/10 px-4 py-3.5" role="status" aria-live="polite">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <span class="font-medium text-indigo-100">{{ cancelling ? "正在取消并清理本次已写文件…" : "正在导出…" }}</span>
            <span class="tabular-nums text-indigo-200">{{ progress?.processed ?? 0 }} / {{ progress?.total ?? preview?.stickerCount ?? 0 }} 张 · {{ progressPercent }}%</span>
          </div>
          <div class="mt-2.5 h-2 overflow-hidden rounded-full bg-zinc-800">
            <div class="h-full rounded-full bg-gradient-to-r from-indigo-500 to-sky-400 transition-all duration-150" :style="{ width: progressPercent + '%' }"></div>
          </div>
          <p class="mt-2 text-[11px] leading-relaxed text-indigo-200/75">复制在后台逐张进行，可随时取消；为保证导出的是同一时刻的主库，期间其它主库操作会暂时等待，结束或取消后恢复。</p>
          <div class="mt-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-zinc-300">
            <span>已导出 {{ progress?.exported ?? 0 }} 张 · 缺失 {{ progress?.missing ?? 0 }} 张 · 失败 {{ progress?.failed ?? 0 }} 张</span>
            <button type="button" class="rounded-lg border border-amber-400/40 bg-amber-500/10 px-3 py-1.5 font-medium text-amber-100 transition hover:bg-amber-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="cancelling" @click="requestCancel">{{ cancelling ? "正在取消…" : "取消导出" }}</button>
          </div>
        </div>

        <div v-if="operationError" class="flex items-start gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-3.5 py-3 leading-relaxed text-rose-100" role="alert">
          <UiIcon name="alert" class="mt-0.5 size-4 shrink-0 text-rose-300" />
          <span class="min-w-0 break-words">{{ operationError }}</span>
        </div>

        <div v-if="result && !running && result.cancelled" class="rounded-xl border border-amber-500/35 bg-amber-500/10 px-4 py-4 leading-relaxed text-amber-50" role="status">
          <div class="flex items-center gap-2 font-semibold"><UiIcon name="info" class="size-4 text-amber-300" />已取消导出</div>
          <p class="mt-1.5 text-amber-100/90">本次导出已停止：已经写出的未完成文件已清理，你原先放在该文件夹里的文件没有被改动。</p>
        </div>

        <section v-if="result && !running && !result.cancelled" class="rounded-xl border border-emerald-500/35 bg-emerald-500/[0.07] px-4 py-4" aria-label="导出结果">
          <div class="flex items-start gap-2.5">
            <div class="grid size-8 shrink-0 place-items-center rounded-lg bg-emerald-500/15 text-emerald-300 ring-1 ring-inset ring-emerald-400/30"><UiIcon name="check" class="size-4" /></div>
            <div class="min-w-0 flex-1">
              <h3 class="text-sm font-semibold text-zinc-100">{{ result.missing > 0 || result.failed > 0 ? "导出完成，部分表情已跳过" : "导出完成" }}</h3>
              <p class="mt-1 leading-relaxed text-zinc-300">仅导出了主库中符合条件的表情，未改动回收站、淘金池和 QQ 原始缓存。</p>
            </div>
          </div>
          <div class="mt-3 grid grid-cols-3 gap-2 text-center">
            <div class="rounded-lg border border-emerald-500/20 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">已导出</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums text-emerald-200">{{ result.exported }} <span class="text-[11px] font-normal">张</span></div>
              <div class="mt-0.5 text-[10px] text-zinc-500">{{ result.exportedFiles }} 个文件 · {{ formatBytes(result.totalBytes) }}</div>
            </div>
            <div class="rounded-lg border border-zinc-700/70 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">缺失跳过</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums" :class="result.missing > 0 ? 'text-amber-300' : 'text-zinc-300'">{{ result.missing }} <span class="text-[11px] font-normal">张</span></div>
              <div class="mt-0.5 text-[10px] text-zinc-500">原图找不到，已跳过</div>
            </div>
            <div class="rounded-lg border border-zinc-700/70 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">失败</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums" :class="result.failed > 0 ? 'text-rose-300' : 'text-zinc-300'">{{ result.failed }} <span class="text-[11px] font-normal">张</span></div>
              <div class="mt-0.5 text-[10px] text-zinc-500">写入失败，其余继续</div>
            </div>
          </div>
          <dl class="mt-3 space-y-1.5 text-[11px] leading-relaxed text-zinc-300">
            <div class="flex gap-1.5"><dt class="shrink-0 text-zinc-500">导出位置：</dt><dd class="min-w-0 break-all text-zinc-200">{{ result.destination }}</dd></div>
            <div><span class="text-zinc-500">耗时：</span>{{ formatDuration(result.elapsedMs) }}<span class="mx-1.5 text-zinc-700">·</span><span class="text-zinc-500">元数据清单：</span>{{ result.manifestWritten ? "已附带「" + (result.manifestFileName || "MemeDock-导出清单.json") + "」" : "未附带" }}</div>
          </dl>
          <div v-if="result.issues.length > 0" class="mt-3 rounded-lg border border-amber-500/25 bg-zinc-950/40 px-3 py-2.5">
            <div class="font-medium text-amber-200">跳过 / 失败明细（最多显示 20 条）</div>
            <ul class="mt-1.5 space-y-1 text-[11px] leading-relaxed text-zinc-300">
              <li v-for="issue in result.issues" :key="issue.stickerId" class="flex gap-1.5"><span class="min-w-0 shrink break-all font-medium text-zinc-200">{{ issue.label }}</span><span class="shrink-0 text-zinc-500">—</span><span class="min-w-0 break-words">{{ issue.reason }}</span></li>
            </ul>
          </div>
          <p v-if="openError" class="mt-2 break-words text-[11px] leading-relaxed text-rose-300" role="alert">{{ openError }}</p>
        </section>
      </div>

      <footer class="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-zinc-800 bg-zinc-900/80 px-5 py-3.5">
        <template v-if="!running && result && !result.cancelled">
          <button type="button" class="mr-auto rounded-lg border border-zinc-700 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white" @click="resetForAnother">再导出一次</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-indigo-400/50 bg-indigo-500/15 px-3.5 py-2 text-xs font-semibold text-indigo-100 transition hover:bg-indigo-500/25 disabled:cursor-not-allowed disabled:opacity-50" :disabled="opening" @click="openDestination">
            <UiIcon name="folder" class="size-4" />{{ opening ? "正在打开…" : "打开导出目录" }}
          </button>
          <button type="button" class="rounded-lg bg-indigo-500 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400" @click="requestClose">完成</button>
        </template>
        <template v-else-if="!running">
          <button v-if="result?.cancelled" type="button" class="rounded-lg border border-zinc-700 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white" @click="resetForAnother">重新设置</button>
          <button type="button" class="rounded-lg border border-zinc-700 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white" @click="requestClose">{{ result?.cancelled ? "关闭" : "取消" }}</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400 disabled:cursor-not-allowed disabled:opacity-40" :disabled="!canStart" @click="startExport">
            <span v-if="previewLoading" class="size-3 animate-spin rounded-full border-2 border-white/30 border-t-white"></span>
            <UiIcon v-else name="save" class="size-4" />开始导出
          </button>
        </template>
      </footer>
    </div>
  </div>
</template>
