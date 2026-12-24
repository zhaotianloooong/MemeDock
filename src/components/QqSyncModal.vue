<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  applyQqReclassify,
  applyQqSlimming,
  errorMessage,
  formatBytes,
  listSyncLogs,
  listSyncSources,
  previewQqReclassify,
  previewQqSlimming,
  probeQqSources,
  syncQqDirectories,
  updateSyncSource,
} from "../api/ipc";
import type {
  CategoryDto,
  QqCandidateDto,
  QqCandidateKind,
  QqProbeResult,
  QqReclassifyApplyResult,
  QqReclassifyPreviewDto,
  QqSlimApplyResult,
  QqSlimPreview,
  QqSyncResult,
  QqSyncTarget,
  SyncLogDto,
  SyncProgress,
  SyncSourceDto,
  SyncSourcePatch,
} from "../types/models";
import { sortQqCandidates, sortSyncSources } from "../utils/syncOrder";
import { formatDateTime, newOperationId } from "../utils/ui";
import ImportReportView from "./ImportReportView.vue";
import UiIcon from "./UiIcon.vue";

const props = defineProps<{ categories: CategoryDto[] }>();
const emit = defineEmits<{
  (e: "close"): void;
  (e: "syncing", value: boolean): void;
  (e: "synced"): void;
  (e: "notify", message: string, kind?: "success" | "error" | "warning" | "info"): void;
}>();

const EXPLANATION = "仅能导入本机已缓存到本地的 QQ 图片，纯云端未加载过的收藏需先在 QQ 中打开一次；每个目录按真实用途单独归类";

const KIND_META: Record<QqCandidateKind, { label: string; badge: string }> = {
  personal_original: { label: "个人收藏原图", badge: "border-emerald-500/40 bg-emerald-500/15 text-emerald-300" },
  personal_thumbnail: { label: "低清缩略图", badge: "border-zinc-500/50 bg-zinc-700/40 text-zinc-300" },
  received_cache: { label: "接收表情缓存", badge: "border-amber-500/40 bg-amber-500/15 text-amber-300" },
  marketface: { label: "官方商城表情", badge: "border-sky-500/40 bg-sky-500/15 text-sky-300" },
  chat_image: { label: "聊天图片缓存", badge: "border-rose-500/40 bg-rose-500/15 text-rose-300" },
  manual: { label: "手动目录", badge: "border-violet-500/40 bg-violet-500/15 text-violet-300" },
};

const tab = ref<"sources" | "reclassify" | "slim" | "history">("sources");
const CACHE_KINDS: QqCandidateKind[] = ["personal_thumbnail", "received_cache", "marketface", "chat_image"];
function goesToPool(candidate: QqCandidateDto): boolean {
  return CACHE_KINDS.includes(candidate.categoryKind);
}
const probing = ref(false);
const probe = ref<QqProbeResult | null>(null);
const probeError = ref("");
const manualPaths = ref<string[]>([]);
const checkedPaths = ref<Set<string>>(new Set());
const targetNames = ref<Record<string, string>>({});
const addingManual = ref(false);
const showThumbnails = ref(false);
let probeSeq = 0;

const minSizeKb = ref<number | string>(1);
const minDimPx = ref<number | string>(32);
const updateDuplicateCategories = ref(false);

const running = ref(false);
const progress = ref<SyncProgress | null>(null);
const result = ref<QqSyncResult | null>(null);
const syncError = ref("");
let activeOpId: string | null = null;

const reclassifyResult = ref<QqReclassifyApplyResult | null>(null);
const reclassifyPreview = ref<QqReclassifyPreviewDto | null>(null);
const reclassifyLoading = ref(false);
const reclassifyError = ref("");
const applying = ref(false);

// 旧库安全瘦身：只读试算 → 勾选确认 → 二次确认弹层 → apply；绝不在挂载/启动时自动执行。
const slimPreview = ref<QqSlimPreview | null>(null);
const slimLoading = ref(false);
const slimError = ref("");
const slimResult = ref<QqSlimApplyResult | null>(null);
const slimApplying = ref(false);
const slimConfirmed = ref(false);
const slimConfirmOpen = ref(false);

const history = ref<SyncLogDto[]>([]);
const historyLoading = ref(false);
const historyError = ref("");

// 已入库来源的轻量自动增量开关（不改动上方候选桶的探测/分桶规则）。
const syncSources = ref<SyncSourceDto[]>([]);
const sourcesLoading = ref(false);
const sourcesError = ref("");
const updatingSources = ref<Set<number>>(new Set());
let sourcesSeq = 0;

let disposed = false;
const unlisteners: UnlistenFn[] = [];

// 所有消费列表的 computed 都以稳定顺序为源；筛选不会二次打乱相对顺序。
const candidates = computed<QqCandidateDto[]>(() => sortQqCandidates(probe.value?.candidates ?? [], props.categories, syncSources.value));
const orderedSyncSources = computed<SyncSourceDto[]>(() => sortSyncSources(syncSources.value, props.categories));
const regularCandidates = computed(() => candidates.value.filter((c) => c.categoryKind !== "personal_thumbnail"));
const thumbnailCandidates = computed(() => candidates.value.filter((c) => c.categoryKind === "personal_thumbnail"));
const selectedCandidates = computed(() => candidates.value.filter((c) => checkedPaths.value.has(c.path)));
const checkedThumbnailCount = computed(
  () => thumbnailCandidates.value.filter((c) => checkedPaths.value.has(c.path)).length,
);
const busy = computed(() => running.value || applying.value || slimApplying.value);

const configError = computed(() => {
  const kb = Number(minSizeKb.value);
  const dim = Number(minDimPx.value);
  if (minSizeKb.value === "" || !Number.isFinite(kb) || !Number.isInteger(kb) || kb < 0 || kb > 1_048_576) {
    return "最小文件大小需为 0–1048576 之间的整数（KB）";
  }
  if (minDimPx.value === "" || !Number.isFinite(dim) || !Number.isInteger(dim) || dim < 1 || dim > 32_768) {
    return "最小边长需为 1–32768 之间的整数（px）";
  }
  return "";
});

function nameError(name: string | undefined): string {
  const trimmed = (name ?? "").trim();
  if (!trimmed) return "目标分类名称不能为空";
  if ([...trimmed].length > 60) return "分类名称不能超过 60 个字符";
  return "";
}

function targetNameError(path: string): string {
  return nameError(targetNames.value[path]);
}

const selectedTargetError = computed(() => {
  for (const candidate of selectedCandidates.value) {
    // 缓存桶只进淘金池，不需要也不应该要求目标分类名称。
    if (goesToPool(candidate)) continue;
    const error = targetNameError(candidate.path);
    if (error) return error;
  }
  return "";
});

const progressLabel = computed(() => {
  const p = progress.value;
  if (!p) return running.value ? "正在准备同步…" : "";
  if (p.phase === "done") return "同步完成，正在整理结果…";
  if (p.phase === "scanning") return "正在扫描目录…";
  return "正在导入表情…";
});

const progressPercent = computed<number | null>(() => {
  const p = progress.value;
  if (!p) return null;
  if (p.total > 0) return Math.max(0, Math.min(100, Math.round((p.scanned / p.total) * 100)));
  if (p.phase === "done") return 100;
  return null;
});


function riskTone(kind: QqCandidateKind): string {
  if (kind === "personal_thumbnail") return "bg-zinc-800/60 text-zinc-400";
  if (kind === "personal_original" || kind === "manual") return "bg-emerald-950/35 text-emerald-100/80";
  return "bg-amber-950/35 text-amber-100/90";
}

function statusMeta(status: string): { label: string; badge: string } {
  const key = (status || "").toLowerCase();
  if (["success", "ok", "completed", "done"].includes(key)) {
    return { label: "成功", badge: "border-emerald-500/40 bg-emerald-500/15 text-emerald-300" };
  }
  if (["partial", "warning", "warn"].includes(key)) {
    return { label: "部分成功", badge: "border-amber-500/40 bg-amber-500/15 text-amber-300" };
  }
  if (["failed", "error", "fail"].includes(key)) {
    return { label: "失败", badge: "border-rose-500/40 bg-rose-500/15 text-rose-300" };
  }
  return { label: status || "未知", badge: "border-zinc-600 bg-zinc-800 text-zinc-300" };
}

function sourceStatus(source: SyncSourceDto): { label: string; badge: string } {
  if (!source.enabled) return { label: "已停用", badge: "border-zinc-700 bg-zinc-800/80 text-zinc-400" };
  if (source.autoWatch) return { label: "监听中", badge: "border-emerald-500/40 bg-emerald-500/15 text-emerald-300" };
  return { label: "仅手动同步", badge: "border-indigo-500/35 bg-indigo-500/10 text-indigo-200" };
}
function sourceUpdating(id: number): boolean {
  return updatingSources.value.has(id);
}
function sourceToggleDisabled(source: SyncSourceDto, field: "enabled" | "autoWatch"): boolean {
  if (sourcesLoading.value || busy.value || probing.value || sourceUpdating(source.id)) return true;
  return field === "autoWatch" && !source.enabled;
}
async function refreshSources(silent = false): Promise<void> {
  const seq = ++sourcesSeq;
  sourcesLoading.value = true;
  if (!silent) sourcesError.value = "";
  try {
    const rows = await listSyncSources();
    if (disposed || seq !== sourcesSeq) return;
    syncSources.value = rows.filter((source) => source.sourceType === "qq_scan");
    sourcesError.value = "";
  } catch (error) {
    if (disposed || seq !== sourcesSeq) return;
    sourcesError.value = errorMessage(error);
    if (!silent) emit("notify", "读取已入库同步来源失败：" + sourcesError.value, "error");
  } finally {
    if (!disposed && seq === sourcesSeq) sourcesLoading.value = false;
  }
}
async function toggleSource(source: SyncSourceDto, field: "enabled" | "autoWatch"): Promise<void> {
  if (sourceToggleDisabled(source, field)) return;
  const patch: SyncSourcePatch =
    field === "enabled"
      ? source.enabled
        ? { enabled: false, autoWatch: false }
        : { enabled: true }
      : { autoWatch: !source.autoWatch };
  updatingSources.value = new Set(updatingSources.value).add(source.id);
  try {
    const updated = await updateSyncSource(source.id, patch);
    if (disposed) return;
    syncSources.value = syncSources.value.map((item) => (item.id === updated.id ? updated : item));
  } catch (error) {
    if (!disposed) emit("notify", "更新自动同步设置失败：" + errorMessage(error), "error");
  } finally {
    if (!disposed) {
      const next = new Set(updatingSources.value);
      next.delete(source.id);
      updatingSources.value = next;
    }
  }
}

async function runProbe(paths: string[] = manualPaths.value, silent = false): Promise<void> {
  const seq = ++probeSeq;
  const knownPaths = new Set(candidates.value.map((c) => c.path));
  const previousChecked = checkedPaths.value;
  const previousNames = targetNames.value;
  if (!silent) {
    probing.value = true;
    probeError.value = "";
    showThumbnails.value = false;
  }
  try {
    const res = await probeQqSources([...paths]);
    if (disposed || seq !== probeSeq) return;
    probe.value = res;
    probeError.value = "";
    const nextChecked = new Set<string>();
    const nextNames: Record<string, string> = {};
    for (const c of res.candidates) {
      if (knownPaths.has(c.path)) {
        if (previousChecked.has(c.path)) nextChecked.add(c.path);
      } else if (c.defaultChecked) {
        nextChecked.add(c.path);
      }
      nextNames[c.path] = previousNames[c.path] ?? c.suggestedCategoryName;
    }
    checkedPaths.value = nextChecked;
    targetNames.value = nextNames;
  } catch (error) {
    if (disposed || seq !== probeSeq) return;
    if (!silent) probeError.value = errorMessage(error);
  } finally {
    if (seq === probeSeq) probing.value = false;
  }
}

async function loadHistory(): Promise<void> {
  historyLoading.value = true;
  historyError.value = "";
  try {
    const logs = await listSyncLogs(50);
    if (!disposed) history.value = logs;
  } catch (error) {
    if (!disposed) historyError.value = errorMessage(error);
  } finally {
    if (!disposed) historyLoading.value = false;
  }
}

function togglePath(path: string): void {
  if (busy.value || probing.value) return;
  const next = new Set(checkedPaths.value);
  if (next.has(path)) next.delete(path);
  else next.add(path);
  checkedPaths.value = next;
}

function toggleThumbnails(): void {
  if (probing.value) return;
  showThumbnails.value = !showThumbnails.value;
}

async function addManualPath(): Promise<void> {
  if (addingManual.value || busy.value || probing.value) return;
  addingManual.value = true;
  try {
    const selected = await open({ directory: true, multiple: false, title: "选择 QQ 表情缓存目录" });
    if (!selected || Array.isArray(selected) || disposed) return;
    if (manualPaths.value.includes(selected)) {
      emit("notify", "该目录已在手动目录列表中", "info");
      return;
    }
    manualPaths.value = [...manualPaths.value, selected];
    await runProbe(manualPaths.value);
    if (probeError.value) emit("notify", "探测手动目录失败：" + probeError.value, "error");
  } catch (error) {
    emit("notify", "选择目录失败：" + errorMessage(error), "error");
  } finally {
    addingManual.value = false;
  }
}

async function removeManualPath(path: string): Promise<void> {
  if (busy.value || probing.value) return;
  manualPaths.value = manualPaths.value.filter((p) => p !== path);
  await runProbe(manualPaths.value);
}

function requestClose(): void {
  if (busy.value) return;
  emit("close");
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape" || busy.value) return;
  event.preventDefault();
  event.stopPropagation();
  requestClose();
}

async function refreshReclassify(silent = false): Promise<void> {
  if (disposed || reclassifyLoading.value) return;
  reclassifyLoading.value = true;
  if (!silent) reclassifyError.value = "";
  try {
    const p = await previewQqReclassify();
    if (disposed) return;
    reclassifyPreview.value = p;
    reclassifyError.value = "";
  } catch (error) {
    if (disposed) return;
    reclassifyError.value = errorMessage(error);
    if (!silent) emit("notify", "读取重新分拣预览失败：" + reclassifyError.value, "error");
  } finally {
    reclassifyLoading.value = false;
  }
}

async function previewReclassify(): Promise<void> {
  if (busy.value || reclassifyLoading.value) return;
  reclassifyError.value = "";
  await refreshReclassify(false);
}

const canSync = computed(
  () =>
    !busy.value &&
    !reclassifyLoading.value &&
    !probing.value &&
    !configError.value &&
    selectedCandidates.value.length > 0 &&
    !selectedTargetError.value,
);

const mostlyMissingRefs = computed(() => {
  const p = reclassifyPreview.value;
  return !!p && p.totalQqStickers > 0 && p.withSourceRef * 2 < p.totalQqStickers;
});
const reclassifyAutoCreateCount = computed(
  () => reclassifyPreview.value?.buckets.filter((b) => b.existingCategoryId == null && b.moveCount > 0).length ?? 0,
);
const reclassifyActionable = computed(
  () => !busy.value && !reclassifyLoading.value && (reclassifyPreview.value?.movableCount ?? 0) > 0,
);

async function confirmSync(): Promise<void> {
  if (!canSync.value) return;
  const targets: QqSyncTarget[] = selectedCandidates.value.map((c) => ({
    path: c.path,
    categoryName: (targetNames.value[c.path] ?? c.suggestedCategoryName).trim(),
    categoryKind: c.categoryKind,
  }));
  const operationId = newOperationId("qq");
  activeOpId = operationId;
  running.value = true;
  result.value = null;
  syncError.value = "";
  progress.value = {
    operationId,
    phase: "scanning",
    dirIndex: 0,
    dirTotal: targets.length,
    currentPath: "",
    scanned: 0,
    total: 0,
    imported: 0,
    duplicates: 0,
    filtered: 0,
    errors: 0,
  };
  emit("syncing", true);
  try {
    const res = await syncQqDirectories({
      paths: targets.map((target) => target.path),
      targets,
      updateDuplicateCategories: updateDuplicateCategories.value,
      minSizeKb: Number(minSizeKb.value),
      minDimPx: Number(minDimPx.value),
      operationId,
    });
    if (disposed) return;
    result.value = res;
    progress.value = { ...progress.value, phase: "done" } as SyncProgress;
    emit("synced");
    emit("notify", `同步完成：新导入 ${res.report.imported.length} 张，更新分类 ${res.updatedCategories} 张`, "success");
    await loadHistory();
    await refreshSources(true);
    await runProbe(manualPaths.value, true);
    if (reclassifyPreview.value) await refreshReclassify(true);
  } catch (error) {
    if (disposed) return;
    syncError.value = errorMessage(error);
    emit("notify", "同步失败：" + syncError.value, "error");
  } finally {
    running.value = false;
    activeOpId = null;
    if (!disposed) emit("syncing", false);
  }
}

async function applyReclassify(): Promise<void> {
  const p = reclassifyPreview.value;
  if (busy.value || reclassifyLoading.value || !p || p.movableCount <= 0) return;
  applying.value = true;
  reclassifyResult.value = null;
  emit("syncing", true);
  try {
    const res = await applyQqReclassify();
    if (disposed) return;
    reclassifyResult.value = res;
    reclassifyPreview.value = res.preview;
    emit("synced");
    emit("notify", `整理完成：移动 ${res.movedCount} 张，新建 ${res.createdCategories.length} 个分类`, "success");
  } catch (error) {
    if (disposed) return;
    reclassifyError.value = errorMessage(error);
    emit("notify", "整理已导入表情失败：" + reclassifyError.value, "error");
  } finally {
    applying.value = false;
    if (!disposed) emit("syncing", false);
  }
}

const slimCanApply = computed(
  () =>
    !busy.value &&
    !slimLoading.value &&
    slimConfirmed.value &&
    (slimPreview.value?.migratableCount ?? 0) > 0,
);
const slimReleasableBytes = computed(() => {
  const p = slimPreview.value;
  return p ? p.releasedLibraryBytes + p.releasedThumbsBytes : 0;
});
const slimTotalReclaimBytes = computed(() => {
  const p = slimPreview.value;
  return p ? p.estimatedLibraryBytes + p.estimatedThumbsBytes : 0;
});

async function refreshSlim(): Promise<void> {
  if (disposed || slimLoading.value || slimApplying.value) return;
  slimLoading.value = true;
  slimError.value = "";
  slimConfirmOpen.value = false;
  try {
    const preview = await previewQqSlimming();
    if (disposed) return;
    slimPreview.value = preview;
    slimConfirmed.value = false;
  } catch (error) {
    if (disposed) return;
    slimError.value = errorMessage(error);
    emit("notify", "读取旧库瘦身试算失败：" + slimError.value, "error");
  } finally {
    slimLoading.value = false;
  }
}

function requestApplySlim(): void {
  if (!slimCanApply.value) return;
  slimConfirmOpen.value = true;
}

async function applySlimConfirmed(): Promise<void> {
  if (!slimCanApply.value || slimApplying.value || slimLoading.value) return;
  slimApplying.value = true;
  slimResult.value = null;
  slimError.value = "";
  emit("syncing", true);
  try {
    // apply 只在二次确认弹层的「确认执行」里调用，confirm 恒为 true。
    const res = await applyQqSlimming(true);
    if (disposed) return;
    slimResult.value = res;
    slimPreview.value = res.preview;
    slimConfirmed.value = false;
    slimConfirmOpen.value = false;
    emit("synced");
    emit("notify", `旧库瘦身完成：迁移 ${res.migrated} 张到淘金池索引，保留孤本 ${res.keptOrphans} 张，释放约 ${formatBytes(res.releasedBytes)}`, "success");
  } catch (error) {
    if (disposed) return;
    slimError.value = errorMessage(error);
    slimConfirmOpen.value = false;
    emit("notify", "旧库瘦身失败：" + slimError.value, "error");
  } finally {
    slimApplying.value = false;
    if (!disposed) emit("syncing", false);
  }
}

watch(tab, (value) => {
  if (value === "history" && !historyLoading.value) void loadHistory();
  if (value === "reclassify" && !reclassifyPreview.value && !reclassifyLoading.value && !reclassifyError.value) {
    void refreshReclassify(false);
  }
  if (value === "slim") {
    if (!slimPreview.value && !slimLoading.value && !slimError.value) void refreshSlim();
  } else {
    // 离开瘦身页立即收起二次确认弹层，避免误触。
    slimConfirmOpen.value = false;
  }
});

onMounted(async () => {
  window.addEventListener("keydown", onWindowKeydown, true);
  try {
    const unlisten = await listen<SyncProgress>("sync://progress", ({ payload }) => {
      if (disposed || !running.value || !activeOpId || payload.operationId !== activeOpId) return;
      progress.value = payload;
    });
    if (disposed) unlisten();
    else unlisteners.push(unlisten);
  } catch (error) {
    console.error("[qq-sync] 监听同步进度失败", error);
  }
  void runProbe([]);
  void loadHistory();
  void refreshSources(true);
});

onBeforeUnmount(() => {
  disposed = true;
  probeSeq++;
  window.removeEventListener("keydown", onWindowKeydown, true);
  for (const unlisten of unlisteners.splice(0)) {
    try {
      unlisten();
    } catch {
      // 忽略卸载期间的取消监听错误。
    }
  }
});
</script>

<template>
  <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-sm" @mousedown.self="requestClose">
    <div
      class="relative flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-zinc-700/80 bg-zinc-900 shadow-2xl shadow-black/60"
      role="dialog"
      aria-modal="true"
      aria-label="QQ 同步"
    >
      <header class="flex shrink-0 items-start gap-3 border-b border-zinc-800 px-5 py-4">
        <div class="grid size-9 shrink-0 place-items-center rounded-xl bg-gradient-to-br from-emerald-500/25 to-indigo-500/20 text-emerald-300 ring-1 ring-emerald-400/30">
          <UiIcon name="chat" class="size-5" />
        </div>
        <div class="min-w-0 flex-1">
          <h2 class="text-base font-semibold text-zinc-100">QQ 同步</h2>
          <p class="mt-0.5 text-xs text-zinc-400">先看清单、再选目录；个人收藏原图直接进精选主库，缓存杂图只读零拷贝索引进淘金池</p>
        </div>
        <button
          type="button"
          class="grid size-8 place-items-center rounded-lg text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40"
          :disabled="busy"
          title="关闭"
          @click="requestClose"
        >
          <UiIcon name="x" class="size-4" />
        </button>
      </header>

      <div class="flex shrink-0 items-center gap-1 border-b border-zinc-800 px-4">
        <button
          type="button"
          class="relative px-3 py-2.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50"
          :class="tab === 'sources' ? 'text-indigo-200' : 'text-zinc-400 hover:text-zinc-200'"
          :disabled="busy"
          @click="tab = 'sources'"
        >
          同步来源
          <span v-if="tab === 'sources'" class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-indigo-400"></span>
        </button>
        <button
          type="button"
          class="relative px-3 py-2.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50"
          :class="tab === 'reclassify' ? 'text-indigo-200' : 'text-zinc-400 hover:text-zinc-200'"
          :disabled="busy"
          @click="tab = 'reclassify'"
        >
          整理已导入
          <span v-if="tab === 'reclassify'" class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-indigo-400"></span>
        </button>
        <button
          type="button"
          class="relative px-3 py-2.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50"
          :class="tab === 'slim' ? 'text-indigo-200' : 'text-zinc-400 hover:text-zinc-200'"
          :disabled="busy"
          @click="tab = 'slim'"
        >
          旧库瘦身
          <span v-if="tab === 'slim'" class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-indigo-400"></span>
        </button>
        <button
          type="button"
          class="relative px-3 py-2.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50"
          :class="tab === 'history' ? 'text-indigo-200' : 'text-zinc-400 hover:text-zinc-200'"
          :disabled="busy"
          @click="tab = 'history'"
        >
          同步历史
          <span v-if="history.length > 0" class="ml-1.5 rounded-full bg-zinc-800 px-1.5 py-0.5 text-[10px] tabular-nums text-zinc-300">{{ history.length }}</span>
          <span v-if="tab === 'history'" class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-indigo-400"></span>
        </button>
      </div>

      <!-- 同步来源：先探测，停留确认清单；只有底部按钮才入库 -->
      <div v-if="tab === 'sources'" class="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
        <div class="flex items-start gap-2.5 rounded-xl border border-indigo-500/30 bg-indigo-500/10 px-3.5 py-3 text-xs leading-relaxed text-indigo-100">
          <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-indigo-300" />
          <p>{{ EXPLANATION }}。探测只统计目录和文件数，<b>不会自动导入</b>；请核对下方清单后手动点击「开始导入所选目录」。</p>
        </div>

        <div class="grid gap-2 text-[11px] leading-relaxed sm:grid-cols-2" role="note" aria-label="同步分流说明">
          <div class="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-3.5 py-2.5 text-emerald-100">
            <p class="font-semibold text-emerald-200">个人收藏原图</p>
            <p class="mt-0.5">直接同步进<b>精选主库</b>（复制到 library、生成主库缩略图并绑定分类；手动目录同样直接入精选主库）。</p>
          </div>
          <div class="rounded-xl border border-amber-500/30 bg-amber-500/10 px-3.5 py-2.5 text-amber-100">
            <p class="font-semibold text-amber-200">群接收缓存 / 商城表情 / 聊天图片 / 低清缩略图</p>
            <p class="mt-0.5">仅零拷贝索引进<b>淘金池</b>（不复制原图、不占用 7GB 库空间、不进精选分类；QQ 缓存目录严格只读）。</p>
          </div>
        </div>

        <div role="note" class="flex items-start gap-2.5 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3.5 py-2.5 text-xs leading-relaxed text-amber-100">
          <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-amber-300" />
          <p><b class="font-semibold">账号归属说明：</b>因按文件哈希唯一去重，多个账号收藏同一张完全相同的图片时仅存一份，归属先导入的账号分类。</p>
        </div>

        <section class="rounded-xl border border-zinc-700/70 bg-zinc-950/45 px-3.5 py-3" aria-label="后台自动增量同步">
          <div class="flex flex-wrap items-center gap-2">
            <h3 class="text-xs font-semibold text-zinc-200">后台自动增量 · 已入库来源</h3>
            <span v-if="sourcesLoading" class="inline-flex items-center gap-1.5 text-[11px] text-zinc-500">
              <span class="size-2.5 animate-spin rounded-full border-2 border-zinc-700 border-t-indigo-400"></span>
              读取中…
            </span>
            <button type="button" class="ml-auto rounded-md px-2 py-1 text-[11px] text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100 disabled:cursor-default disabled:opacity-50" :disabled="sourcesLoading || busy" title="刷新已入库来源的自动同步状态" @click="refreshSources(false)">刷新</button>
          </div>
          <p class="mt-1.5 text-[11px] leading-relaxed text-zinc-400">
            启用后才会被迷你窗的同步按钮扫描；开启<b class="font-semibold text-emerald-300">自动监听</b>的来源，会在启动约 4 秒后及运行期间静默增量处理（每 2 秒低频检查，写盘稳定约 1.5 秒后导入；可多选，不会监听下面尚未入库的缓存目录）。个人收藏原图直接增量进精选主库；缓存桶来源只在后台静默更新淘金池索引，不复制原图，也不会弹「已同步新收藏」打断聊天。
          </p>
          <p class="mt-1 text-[11px] leading-relaxed text-zinc-500">
            「个人收藏原图」默认开启自动监听；缓存桶来源即使开启自动监听也只静默更新淘金池索引。其余旧来源默认不自动监听，请按需手动开启。
          </p>
          <div v-if="sourcesError" class="mt-2 flex items-start gap-2 rounded-lg border border-rose-500/30 bg-rose-950/30 px-2.5 py-2 text-[11px] text-rose-200">
            <UiIcon name="alert" class="mt-0.5 size-3.5 shrink-0" />
            <span class="min-w-0 flex-1 break-all">读取已入库来源失败：{{ sourcesError }}</span>
          </div>
          <div v-else-if="!sourcesLoading && syncSources.length === 0" class="mt-2 rounded-lg border border-dashed border-zinc-700/80 px-3 py-2.5 text-[11px] leading-relaxed text-zinc-500">
            还没有已入库的 QQ 来源。先手动导入所选目录，之后可在这里选择哪些来源参与后台自动增量。
          </div>
          <div v-else-if="syncSources.length > 0" class="mt-2.5 space-y-1.5">
            <div v-for="source in orderedSyncSources" :key="source.id" class="flex flex-col gap-2 rounded-lg border border-zinc-800 bg-zinc-900/70 px-2.5 py-2 sm:flex-row sm:items-center">
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="max-w-full truncate text-xs font-semibold text-zinc-200" :title="source.name">{{ source.name }}</span>
                  <span class="rounded-full border px-1.5 py-px text-[10px] font-medium" :class="sourceStatus(source).badge">{{ sourceStatus(source).label }}</span>
                  <span v-if="sourceUpdating(source.id)" class="text-[10px] text-zinc-500">正在保存…</span>
                </div>
                <div class="mt-1 break-all font-mono text-[10px] leading-relaxed text-zinc-500" :title="source.path">{{ source.path }}</div>
              </div>
              <div class="flex shrink-0 items-center gap-1.5">
                <button type="button" role="switch" :aria-checked="source.enabled" :aria-label="'启用来源 ' + source.name" :disabled="sourceToggleDisabled(source, 'enabled')" class="inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] font-medium transition disabled:cursor-not-allowed disabled:opacity-45" :class="source.enabled ? 'border-zinc-600 bg-zinc-700/60 text-zinc-100' : 'border-zinc-800 bg-zinc-900 text-zinc-400 hover:border-zinc-700'" :title="source.enabled ? '点击停用：迷你窗同步按钮将跳过此来源，同时关闭自动监听' : '启用后可由迷你窗同步按钮手动增量扫描'" @click="toggleSource(source, 'enabled')">
                  <span class="size-1.5 rounded-full" :class="source.enabled ? 'bg-emerald-400' : 'bg-zinc-600'"></span>
                  启用
                </button>
                <button type="button" role="switch" :aria-checked="source.autoWatch" :aria-label="'自动监听 ' + source.name" :disabled="sourceToggleDisabled(source, 'autoWatch')" class="inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] font-medium transition disabled:cursor-not-allowed disabled:opacity-45" :class="source.autoWatch ? 'border-emerald-500/40 bg-emerald-500/15 text-emerald-200' : 'border-zinc-800 bg-zinc-900 text-zinc-400 hover:border-zinc-700'" :title="!source.enabled ? '请先启用来源，再开启自动监听' : source.autoWatch ? '点击关闭自动监听（仍可用同步按钮手动扫描）' : '开启后随启动及运行期间自动增量同步'" @click="toggleSource(source, 'autoWatch')">
                  <span class="size-1.5 rounded-full" :class="source.autoWatch ? 'bg-emerald-400' : 'bg-zinc-600'"></span>
                  自动监听
                </button>
              </div>
            </div>
          </div>
        </section>

        <section v-if="probe && probe.accounts.length > 0" class="space-y-1.5">
          <h3 class="text-xs font-semibold tracking-wide text-zinc-400">检测到的 QQ 账号</h3>
          <div class="flex flex-wrap gap-2">
            <div
              v-for="account in probe.accounts"
              :key="account.account + account.root"
              class="max-w-full rounded-lg border border-zinc-700/80 bg-zinc-950/50 px-2.5 py-1.5 text-xs"
              :title="account.root"
            >
              <span class="font-semibold text-zinc-200">{{ account.account || "未知账号" }}</span>
              <span class="ml-2 break-all font-mono text-[11px] text-zinc-500">{{ account.root }}</span>
            </div>
          </div>
        </section>

        <ul v-if="probe && probe.warnings.length > 0" class="space-y-1 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">
          <li v-for="(warning, index) in probe.warnings" :key="index" class="flex items-start gap-1.5">
            <UiIcon name="alert" class="mt-0.5 size-3.5 shrink-0" />
            <span class="break-all">{{ warning }}</span>
          </li>
        </ul>

        <section class="space-y-2">
          <div class="flex flex-wrap items-center gap-2">
            <h3 class="text-sm font-semibold text-zinc-200">候选目录 · 导入前确认</h3>
            <span v-if="probing" class="inline-flex items-center gap-1.5 text-xs text-zinc-400">
              <span class="size-3 animate-spin rounded-full border-2 border-zinc-600 border-t-indigo-400"></span>
              正在探测本机 QQ 目录…
            </span>
            <div class="ml-auto flex items-center gap-2">
              <button
                type="button"
                class="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white disabled:cursor-not-allowed disabled:opacity-40"
                :disabled="probing || busy"
                @click="runProbe(manualPaths)"
              >
                <UiIcon name="refresh" class="size-3.5" :class="{ 'animate-spin': probing }" />
                重新探测
              </button>
              <button
                type="button"
                class="inline-flex items-center gap-1.5 rounded-lg border border-indigo-500/50 bg-indigo-500/15 px-2.5 py-1.5 text-xs font-medium text-indigo-200 transition hover:bg-indigo-500/25 disabled:cursor-not-allowed disabled:opacity-40"
                :disabled="addingManual || probing || busy"
                @click="addManualPath"
              >
                <UiIcon name="folder-plus" class="size-3.5" />
                手动添加目录
              </button>
            </div>
          </div>

          <div v-if="probeError" class="flex items-start gap-2 rounded-lg border border-rose-800/70 bg-rose-950/40 px-3 py-2 text-xs text-rose-200">
            <UiIcon name="alert" class="mt-0.5 size-4 shrink-0" />
            <div class="min-w-0 flex-1">
              <p class="font-medium">探测 QQ 缓存目录失败</p>
              <p class="mt-0.5 break-all text-rose-200/80">{{ probeError }}</p>
            </div>
            <button type="button" class="shrink-0 text-rose-300 underline-offset-2 hover:underline" @click="runProbe(manualPaths)">重试</button>
          </div>

          <div v-if="probe && candidates.length === 0 && !probing" class="rounded-xl border border-dashed border-zinc-700 bg-zinc-950/30 px-4 py-6 text-center text-xs leading-relaxed text-zinc-400">
            <p class="font-medium text-zinc-300">没有自动发现 QQ 表情缓存目录</p>
            <p class="mt-1">可以先在 QQ 中打开一次收藏/漫游表情，或点击「手动添加目录」选择 QQ 的缓存文件夹。</p>
          </div>

          <div v-if="regularCandidates.length > 0" class="space-y-2">
            <div
              v-for="candidate in regularCandidates"
              :key="candidate.path"
              class="flex items-start gap-3 rounded-xl border border-zinc-800 bg-zinc-950/40 px-3 py-2.5 transition hover:border-zinc-600"
              :class="checkedPaths.has(candidate.path) ? 'border-indigo-500/50 bg-indigo-950/20' : ''"
            >
              <input
                :id="'qq-source-' + candidate.path"
                type="checkbox"
                class="mt-0.5 size-4 shrink-0 cursor-pointer accent-indigo-500 disabled:cursor-not-allowed"
                :checked="checkedPaths.has(candidate.path)"
                :disabled="busy || probing"
                :aria-label="'选择导入 ' + candidate.displayLabel"
                @change="togglePath(candidate.path)"
              />
              <div class="min-w-0 flex-1 space-y-1.5">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="rounded-md border px-1.5 py-0.5 text-[10px] font-semibold" :class="KIND_META[candidate.categoryKind].badge">
                    {{ KIND_META[candidate.categoryKind].label }}
                  </span>
                  <span class="text-xs font-medium text-zinc-100">{{ candidate.displayLabel || "未命名目录" }}</span>
                  <span v-if="candidate.account" class="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-300">账号 {{ candidate.account }}</span>
                  <span v-if="candidate.defaultChecked" class="text-[10px] text-emerald-300/80">默认推荐勾选</span>
                  <span v-else class="text-[10px] text-amber-300/80">默认不勾选 · 请谨慎确认</span>
                  <span v-if="goesToPool(candidate)" class="rounded-full border border-amber-500/35 bg-amber-500/10 px-1.5 py-px text-[10px] font-medium text-amber-200">仅索引淘金池 · 零拷贝不占库空间</span>
                  <span v-else class="rounded-full border border-emerald-500/35 bg-emerald-500/10 px-1.5 py-px text-[10px] font-medium text-emerald-200">直接进精选主库</span>
                </div>
                <p class="break-all font-mono text-[11px] leading-relaxed text-zinc-400">{{ candidate.path }}</p>
                <p class="text-[11px] text-zinc-400">预计 <b class="tabular-nums text-zinc-200">{{ candidate.estimatedCount }}</b> 张图片</p>
                <p v-if="candidate.riskHint" class="flex items-start gap-1.5 rounded-md px-2 py-1 text-[11px] leading-relaxed" :class="riskTone(candidate.categoryKind)">
                  <UiIcon :name="candidate.categoryKind === 'personal_original' || candidate.categoryKind === 'manual' ? 'info' : 'alert'" class="mt-0.5 size-3.5 shrink-0" />
                  <span class="break-all">{{ candidate.riskHint }}</span>
                </p>
                <p v-if="goesToPool(candidate)" class="rounded-md border border-amber-500/25 bg-amber-500/5 px-2.5 py-1.5 text-[11px] leading-relaxed text-amber-100/90">
                  只读零拷贝索引进淘金池：不复制原图进 library、不新增精选分类、不增加精选表情总数；之后可在「QQ 淘金池」里按需挑进精选。
                </p>
                <label v-else class="block max-w-sm space-y-1 pt-0.5 text-[11px] text-zinc-400">
                  <span>导入到分类（可修改，不存在时自动创建）</span>
                  <input
                    v-model="targetNames[candidate.path]"
                    type="text"
                    class="w-full rounded-lg border bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none disabled:opacity-50"
                    :class="targetNameError(candidate.path) ? 'border-rose-500/70 focus:border-rose-400' : 'border-zinc-700 focus:border-indigo-500'"
                    :disabled="busy || probing"
                    placeholder="请输入目标分类名称"
                    aria-label="目标分类名称"
                  />
                    <span v-if="targetNameError(candidate.path)" class="block text-[11px] text-rose-300">{{ targetNameError(candidate.path) }}</span>
                    <span v-else class="block text-[10px] text-zinc-500">建议名称：{{ candidate.suggestedCategoryName }}</span>
                  </label>
              </div>
              <button
                v-if="candidate.categoryKind === 'manual'"
                type="button"
                class="shrink-0 rounded-md px-1.5 py-1 text-[11px] text-zinc-500 transition hover:bg-zinc-800 hover:text-rose-300 disabled:opacity-40"
                :disabled="busy || probing"
                title="移除这个手动目录"
                @click="removeManualPath(candidate.path)"
              >
                移除
              </button>
            </div>
          </div>

          <div v-if="thumbnailCandidates.length > 0" class="rounded-xl border border-zinc-700/80 bg-zinc-950/50">
            <button
              type="button"
              class="flex w-full items-center gap-2 px-3 py-2.5 text-left text-xs text-zinc-300 transition hover:text-zinc-100 disabled:opacity-50"
              :aria-expanded="showThumbnails"
              @click="toggleThumbnails"
            >
              <span class="text-zinc-400">{{ showThumbnails ? '▾' : '▸' }}</span>
              <span class="font-medium">低清缩略图（{{ thumbnailCandidates.length }} 个目录）</span>
              <span class="rounded-md border border-zinc-600 bg-zinc-800/70 px-1.5 py-0.5 text-[10px] text-zinc-400">默认折叠 · 灰显警告 · 不勾选</span>
              <span v-if="checkedThumbnailCount > 0" class="ml-auto rounded-full border border-amber-500/40 bg-amber-500/15 px-1.5 py-0.5 text-[10px] text-amber-200">已选 {{ checkedThumbnailCount }}</span>
              <span class="ml-auto text-[11px] text-zinc-500" :class="{ 'ml-2': checkedThumbnailCount > 0 }">{{ showThumbnails ? '收起' : '展开查看' }}</span>
            </button>
            <p class="border-t border-zinc-800/80 px-3 py-2 text-[11px] leading-relaxed text-zinc-500">
              低清缩略图，易与原图重复；勾选后也只把路径零拷贝索引进淘金池（不复制原图、不占 7GB 库空间、不进精选分类），不会批量解码。确实需要时可展开并手动勾选。
            </p>
            <div v-if="showThumbnails" class="space-y-2 border-t border-zinc-800/80 p-2">
              <div
                v-for="candidate in thumbnailCandidates"
                :key="candidate.path"
                class="flex items-start gap-3 rounded-xl border border-zinc-800 bg-zinc-900/40 px-3 py-2.5 opacity-80 transition hover:border-zinc-700"
                :class="checkedPaths.has(candidate.path) ? 'border-amber-500/50 bg-amber-950/15 opacity-100' : ''"
              >
                <input
                  :id="'qq-source-' + candidate.path"
                  type="checkbox"
                  class="mt-0.5 size-4 shrink-0 cursor-pointer accent-amber-500 disabled:cursor-not-allowed"
                  :checked="checkedPaths.has(candidate.path)"
                  :disabled="busy || probing"
                  :aria-label="'选择导入低清缩略图 ' + candidate.displayLabel"
                  @change="togglePath(candidate.path)"
                />
                <div class="min-w-0 flex-1 space-y-1.5">
                  <div class="flex flex-wrap items-center gap-1.5">
                    <span class="rounded-md border px-1.5 py-0.5 text-[10px] font-semibold" :class="KIND_META[candidate.categoryKind].badge">
                      {{ KIND_META[candidate.categoryKind].label }}
                    </span>
                    <span class="text-xs font-medium text-zinc-300">{{ candidate.displayLabel || "个人收藏缩略图" }}</span>
                    <span v-if="candidate.account" class="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-300">账号 {{ candidate.account }}</span>
                    <span class="text-[10px] text-zinc-500">默认不勾选</span>
                  </div>
                  <p class="break-all font-mono text-[11px] leading-relaxed text-zinc-500">{{ candidate.path }}</p>
                  <p class="text-[11px] text-zinc-400">预计 <b class="tabular-nums text-zinc-200">{{ candidate.estimatedCount }}</b> 张图片</p>
                  <p v-if="candidate.riskHint" class="flex items-start gap-1.5 rounded-md bg-zinc-800/60 px-2 py-1 text-[11px] leading-relaxed text-zinc-400">
                    <UiIcon name="alert" class="mt-0.5 size-3.5 shrink-0" />
                    <span class="break-all">{{ candidate.riskHint }}</span>
                  </p>
                  <p class="rounded-md border border-amber-500/25 bg-amber-500/5 px-2.5 py-1.5 text-[11px] leading-relaxed text-amber-100/90">
                    仅零拷贝索引进淘金池：不复制原图、不进分类、不占 7GB 库空间；缩略图在淘金池里按需生成。
                  </p>
                  <label v-if="!goesToPool(candidate)" class="block max-w-sm space-y-1 pt-0.5 text-[11px] text-zinc-400">
                    <span>导入到分类（可修改，不存在时自动创建）</span>
                    <input
                      v-model="targetNames[candidate.path]"
                      type="text"
                      class="w-full rounded-lg border bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none disabled:opacity-50"
                      :class="targetNameError(candidate.path) ? 'border-rose-500/70 focus:border-rose-400' : 'border-zinc-700 focus:border-indigo-500'"
                      :disabled="busy || probing"
                      placeholder="请输入目标分类名称"
                      aria-label="目标分类名称"
                    />
                    <span v-if="targetNameError(candidate.path)" class="block text-[11px] text-rose-300">{{ targetNameError(candidate.path) }}</span>
                    <span v-else class="block text-[10px] text-zinc-500">建议名称：{{ candidate.suggestedCategoryName }}</span>
                  </label>
                </div>
              </div>
            </div>
          </div>
        </section>

        <section class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3.5">
          <h3 class="text-xs font-semibold tracking-wide text-zinc-300">导入选项</h3>
          <div class="mt-2.5 grid grid-cols-1 gap-3 sm:grid-cols-2">
            <label class="block space-y-1 text-xs text-zinc-400">
              <span>最小文件大小（KB）</span>
              <input
                v-model.number="minSizeKb"
                type="number"
                min="0"
                max="1048576"
                step="1"
                class="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 focus:border-indigo-500 focus:outline-none disabled:opacity-50"
                :disabled="busy"
              />
            </label>
            <label class="block space-y-1 text-xs text-zinc-400">
              <span>最小边长（px）</span>
              <input
                v-model.number="minDimPx"
                type="number"
                min="1"
                max="32768"
                step="1"
                class="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 focus:border-indigo-500 focus:outline-none disabled:opacity-50"
                :disabled="busy"
              />
            </label>
          </div>
          <label class="mt-3 flex cursor-pointer items-start gap-2 rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2 text-xs text-zinc-300">
            <input v-model="updateDuplicateCategories" type="checkbox" class="mt-0.5 size-4 shrink-0 accent-indigo-500 disabled:cursor-not-allowed" :disabled="busy" />
            <span class="min-w-0">
              <span class="block font-medium">已存在重复项也按新选择更新分类</span>
              <span class="mt-0.5 block text-[11px] leading-relaxed text-zinc-500">仅更新数据库中已有的 QQ 同步表情（qq_scan）的分类，不改动原文件、不重复解码；手动导入或拖入的表情不受影响。多个目录命中同一张重复图时，以先被选目录的目标分类为准。</span>
            </span>
          </label>
          <p v-if="configError" class="mt-2 text-[11px] text-rose-300">{{ configError }}</p>
          <p v-else-if="selectedTargetError" class="mt-2 text-[11px] text-rose-300">目标分类名称有误：{{ selectedTargetError }}</p>
          <p v-else class="mt-2 text-[11px] leading-relaxed text-zinc-500">
            默认只导入不小于 1 KB 且宽高均不小于 32 px 的图片；过小的图标/噪声文件会被过滤并在结果中列出。默认跳过已入库的重复表情，目标分类见每个目录内的可编辑名称。
          </p>
        </section>

        <section v-if="running || syncError || result" class="space-y-3">
          <div v-if="running || (progress && !result && !syncError)" class="rounded-xl border border-indigo-500/30 bg-indigo-950/25 p-3.5">
            <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
              <span class="inline-flex items-center gap-1.5 font-medium text-indigo-100">
                <span class="size-3.5 animate-spin rounded-full border-2 border-indigo-400/30 border-t-indigo-300"></span>
                {{ progressLabel }}
              </span>
              <span v-if="progress" class="text-zinc-400">
                目录 {{ Math.min(progress.dirTotal, progress.dirIndex + 1) }} / {{ progress.dirTotal }}
              </span>
              <span v-if="progressPercent !== null" class="ml-auto tabular-nums text-indigo-200">{{ progressPercent }}%</span>
            </div>
            <div v-if="progress" class="mt-2 h-2 overflow-hidden rounded-full bg-zinc-800">
              <div
                v-if="progressPercent !== null"
                class="h-full rounded-full bg-gradient-to-r from-indigo-500 to-fuchsia-500 transition-[width] duration-200"
                :style="{ width: progressPercent + '%' }"
              ></div>
              <div v-else class="progress-indeterminate h-full w-1/3 rounded-full bg-gradient-to-r from-indigo-500 to-fuchsia-500"></div>
            </div>
            <p v-if="progress && progress.currentPath" class="mt-2 truncate font-mono text-[11px] text-zinc-400" :title="progress.currentPath">
              {{ progress.currentPath }}
            </p>
            <div v-if="progress" class="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-zinc-400">
              <span>已扫描 <b class="tabular-nums text-zinc-100">{{ progress.scanned }}<template v-if="progress.total > 0"> / {{ progress.total }}</template></b></span>
              <span>新入库 <b class="tabular-nums text-emerald-300">{{ progress.imported }}</b></span>
              <span>重复跳过 <b class="tabular-nums text-amber-300">{{ progress.duplicates }}</b></span>
              <span>过滤 <b class="tabular-nums text-sky-300">{{ progress.filtered }}</b></span>
              <span>失败 <b class="tabular-nums" :class="progress.errors > 0 ? 'text-rose-300' : 'text-zinc-300'">{{ progress.errors }}</b></span>
            </div>
          </div>

          <div v-if="syncError" class="flex items-start gap-2 rounded-lg border border-rose-800/70 bg-rose-950/40 px-3 py-2 text-xs text-rose-200">
            <UiIcon name="alert" class="mt-0.5 size-4 shrink-0" />
            <span class="break-all">同步失败：{{ syncError }}</span>
          </div>

          <ImportReportView v-if="result" :report="result.report" title="QQ 同步结果" />
          <p v-if="result && result.updatedCategories > 0" class="rounded-lg border border-indigo-500/30 bg-indigo-950/25 px-3 py-2 text-xs text-indigo-100">
            已按新选择更新 {{ result.updatedCategories }} 张已有重复项的分类（未重新解码或改动原文件）。
          </p>
          <div v-if="result && result.logs.length > 0" class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3">
            <h3 class="text-xs font-semibold text-zinc-300">本次同步记录</h3>
            <ul class="mt-2 space-y-1.5">
              <li v-for="log in result.logs" :key="log.id" class="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px]">
                <span class="rounded border px-1.5 py-0.5 text-[10px] font-semibold" :class="statusMeta(log.status).badge">{{ statusMeta(log.status).label }}</span>
                <span class="max-w-[200px] truncate font-medium text-zinc-200" :title="log.sourcePath">{{ log.sourceName || log.sourcePath }}</span>
                <span class="text-zinc-400">扫描 {{ log.scannedCount }} · 入库 {{ log.importedCount }} · 重复 {{ log.skippedDupCount }} · 失败 {{ log.errorCount }}</span>
                <span v-if="log.message" class="w-full break-all text-zinc-500">{{ log.message }}</span>
              </li>
            </ul>
          </div>
        </section>
      </div>

      <!-- 旧库按 source_ref 重新分拣：先只读预览，再显式确认 -->
      <div v-else-if="tab === 'reclassify'" class="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
        <div class="flex items-start gap-2.5 rounded-xl border border-indigo-500/30 bg-indigo-500/10 px-3.5 py-3 text-xs leading-relaxed text-indigo-100">
          <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-indigo-300" />
          <p>兼容已入库的 QQ 同步表情（qq_scan）：按 source_ref 中保留的原始路径匹配分桶规则，重新归入对应分类。<b>只更新数据库里的分类</b>，不删除文件、不重复解码，也不会改动手动导入或拖入的表情。预览试算不会写入，确认后才会移动。</p>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          <h3 class="text-sm font-semibold text-zinc-200">按来源重新分拣</h3>
          <button
            type="button"
            class="ml-auto inline-flex items-center gap-1.5 rounded-lg border border-indigo-500/50 bg-indigo-500/15 px-3 py-1.5 text-xs font-medium text-indigo-200 transition hover:bg-indigo-500/25 disabled:cursor-not-allowed disabled:opacity-40"
            :disabled="busy || reclassifyLoading"
            @click="previewReclassify"
          >
            <UiIcon name="refresh" class="size-3.5" :class="{ 'animate-spin': reclassifyLoading }" />
            {{ reclassifyLoading ? '正在试算…' : reclassifyPreview ? '重新预览试算' : '预览试算' }}
          </button>
        </div>

        <div v-if="reclassifyError" class="flex items-start gap-2 rounded-lg border border-rose-800/70 bg-rose-950/40 px-3 py-2 text-xs text-rose-200">
          <UiIcon name="alert" class="mt-0.5 size-4 shrink-0" />
          <span class="break-all">读取或执行重新分拣失败：{{ reclassifyError }}</span>
        </div>

        <div v-if="reclassifyLoading && !reclassifyPreview" class="flex items-center justify-center gap-2 rounded-xl border border-zinc-800 bg-zinc-950/40 py-8 text-xs text-zinc-400">
          <span class="size-3.5 animate-spin rounded-full border-2 border-zinc-600 border-t-indigo-400"></span>
          正在只读统计已导入 QQ 表情的 source_ref…
        </div>

        <template v-if="reclassifyPreview">
          <section class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3.5">
            <h4 class="text-xs font-semibold text-zinc-300">source_ref 检查与试算汇总</h4>
            <div class="mt-2.5 grid grid-cols-2 gap-2 sm:grid-cols-3">
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">已导入 QQ 表情</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ reclassifyPreview.totalQqStickers }}</p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">保留原始路径 source_ref</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-emerald-300">{{ reclassifyPreview.withSourceRef }}</p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">缺少路径</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums" :class="reclassifyPreview.missingSourceRef > 0 ? 'text-amber-300' : 'text-zinc-200'">{{ reclassifyPreview.missingSourceRef }}</p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">识别出目录来源</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ reclassifyPreview.matchedCount }}</p>
              </div>
              <div class="rounded-lg border border-emerald-500/25 bg-emerald-950/20 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">预计 / 可移入目标分类</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-emerald-200">{{ reclassifyPreview.movableCount }}</p>
              </div>
            </div>
            <p class="mt-2 text-[11px] leading-relaxed text-zinc-400">
              已在目标分类 {{ reclassifyPreview.alreadyInPlaceCount }} 张 · 保留在原分类 {{ reclassifyPreview.retainedCount }} 张。试算只读，不会修改数据库。
            </p>
            <p v-if="reclassifyPreview.movableCount === 0" class="mt-2 rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2 text-[11px] text-zinc-400">
              当前没有需要移动的表情，分类顺序保持不变。
            </p>
          </section>

          <div v-if="reclassifyPreview.warnings.length > 0 || mostlyMissingRefs" class="rounded-xl border border-amber-500/30 bg-amber-950/20 px-3 py-2.5 text-[11px] leading-relaxed text-amber-100">
            <p v-if="mostlyMissingRefs" class="font-medium">多数已导入 QQ 表情缺少可识别的原始路径，重新分拣只能覆盖其中一部分。</p>
            <ul v-if="reclassifyPreview.warnings.length > 0" class="mt-1 list-disc space-y-1 pl-4">
              <li v-for="(warning, index) in reclassifyPreview.warnings" :key="index" class="break-all">{{ warning }}</li>
            </ul>
          </div>

          <div v-if="reclassifyResult" class="rounded-xl border border-emerald-500/30 bg-emerald-950/25 px-3 py-2.5 text-xs text-emerald-100">
            已移动 {{ reclassifyResult.movedCount }} 张表情<span v-if="reclassifyResult.createdCategories.length > 0">，新建分类：{{ reclassifyResult.createdCategories.map((item) => item.name).join("、") }}</span>。
          </div>

          <section class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3.5">
            <div class="flex flex-wrap items-center gap-2">
              <h4 class="text-xs font-semibold text-zinc-300">分桶与目标分类预览</h4>
              <span v-if="reclassifyAutoCreateCount > 0" class="ml-auto rounded-full border border-indigo-500/30 bg-indigo-500/10 px-2 py-0.5 text-[10px] text-indigo-200">确认后将新建 {{ reclassifyAutoCreateCount }} 个分类（追加到末尾）</span>
            </div>
            <p v-if="reclassifyPreview.buckets.length === 0" class="mt-2 text-[11px] text-zinc-500">没有识别到可归类的 QQ 来源桶。</p>
            <ul v-else class="mt-2 space-y-2">
              <li v-for="bucket in reclassifyPreview.buckets" :key="bucket.bucketKey" class="rounded-lg border border-zinc-800 bg-zinc-900/55 px-3 py-2">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="rounded border px-1.5 py-0.5 text-[10px] font-medium" :class="KIND_META[bucket.categoryKind].badge">{{ KIND_META[bucket.categoryKind].label }}</span>
                  <span class="text-xs font-semibold text-zinc-200">{{ bucket.targetCategoryName }}</span>
                  <span v-if="bucket.account" class="text-[10px] text-zinc-500">账号 {{ bucket.account }}</span>
                  <span class="ml-auto rounded-full border px-1.5 py-0.5 text-[10px]" :class="bucket.existingCategoryId == null ? 'border-indigo-500/35 bg-indigo-500/10 text-indigo-200' : 'border-zinc-700 bg-zinc-800 text-zinc-300'">{{ bucket.existingCategoryId == null ? '待新建' : '复用已有分类' }}</span>
                </div>
                <p class="mt-1 text-[11px] text-zinc-400">
                  识别 {{ bucket.matchedCount }} 张 · 可移入 {{ bucket.moveCount }} 张 · 已在目标分类 {{ bucket.alreadyInPlaceCount }} 张
                </p>
              </li>
            </ul>
          </section>

          <details v-if="reclassifyPreview.retainedSamples.length > 0" class="rounded-xl border border-zinc-800 bg-zinc-950/40 px-3.5 py-2.5 text-[11px] text-zinc-400">
            <summary class="cursor-pointer text-xs font-medium text-zinc-300">保留未移动的样本（{{ reclassifyPreview.retainedSamples.length }}）</summary>
            <ul class="mt-2 space-y-1.5">
              <li v-for="sample in reclassifyPreview.retainedSamples" :key="sample.id" class="break-all rounded-lg bg-zinc-900/60 px-2.5 py-1.5">
                <span class="font-mono text-zinc-300">{{ sample.sourceRef }}</span>
                <span class="mt-0.5 block text-zinc-500">{{ sample.reason }}</span>
              </li>
            </ul>
          </details>
        </template>
      </div>

      <!-- 旧库安全瘦身：只读预览 → 勾选确认 → 二次确认弹层；不在启动或挂载时自动删数据 -->
      <div v-else-if="tab === 'slim'" class="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
        <div class="flex items-start gap-2.5 rounded-xl border border-indigo-500/30 bg-indigo-500/10 px-3.5 py-3 text-xs leading-relaxed text-indigo-100">
          <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-indigo-300" />
          <p>把旧版直接同步进精选主库的 QQ 缓存表情（<b>接收缓存 / 商城表情 / 聊天图片 / 个人收藏缩略图</b>）迁到零拷贝淘金池：原文件仍在磁盘的项写为淘金池待挑索引并释放旧的 library 原图与缩略图。<b>打开此页只做只读试算</b>，不会写库或删文件；必须预览、勾选确认并在二次确认弹层确认后才会执行。</p>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          <h3 class="text-sm font-semibold text-zinc-200">旧库安全瘦身向导</h3>
          <button
            type="button"
            class="ml-auto inline-flex items-center gap-1.5 rounded-lg border border-indigo-500/50 bg-indigo-500/15 px-3 py-1.5 text-xs font-medium text-indigo-200 transition hover:bg-indigo-500/25 disabled:cursor-not-allowed disabled:opacity-40"
            :disabled="busy || slimLoading"
            @click="refreshSlim"
          >
            <UiIcon name="refresh" class="size-3.5" :class="{ 'animate-spin': slimLoading }" />
            {{ slimLoading ? '正在只读试算…' : slimPreview ? '重新只读试算' : '只读预览试算' }}
          </button>
        </div>

        <div v-if="slimError" class="flex items-start gap-2 rounded-lg border border-rose-800/70 bg-rose-950/40 px-3 py-2 text-xs text-rose-200">
          <UiIcon name="alert" class="mt-0.5 size-4 shrink-0" />
          <span class="min-w-0 flex-1 break-all">读取或执行旧库瘦身失败：{{ slimError }}</span>
        </div>

        <div v-if="slimLoading && !slimPreview" class="flex items-center justify-center gap-2 rounded-xl border border-zinc-800 bg-zinc-950/40 py-8 text-xs text-zinc-400">
          <span class="size-3.5 animate-spin rounded-full border-2 border-zinc-600 border-t-indigo-400"></span>
          正在只读扫描旧 QQ 缓存记录并试算可释放空间（不写库、不删文件）…
        </div>

        <template v-if="slimPreview">
          <section class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3.5">
            <h4 class="text-xs font-semibold text-zinc-300">只读试算结果（不会修改数据库或文件）</h4>
            <div class="mt-2.5 grid grid-cols-2 gap-2 sm:grid-cols-3">
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">符合迁移条件</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ slimPreview.eligibleCount }} <span class="text-[10px] font-normal text-zinc-500">张</span></p>
              </div>
              <div class="rounded-lg border border-emerald-500/25 bg-emerald-950/20 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">原文件仍在磁盘 · 可零拷贝转入淘金池</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-emerald-200">{{ slimPreview.migratableCount }} <span class="text-[10px] font-normal text-zinc-500">张</span></p>
              </div>
              <div class="rounded-lg border border-amber-500/25 bg-amber-950/15 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">原文件已消失的孤本（默认保留不动）</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-amber-200">{{ slimPreview.orphanCount }} <span class="text-[10px] font-normal text-zinc-500">张</span></p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">预计可释放空间（library + thumbs）</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-emerald-300">{{ formatBytes(slimReleasableBytes) }}</p>
                <p class="mt-0.5 text-[10px] tabular-nums text-zinc-500">原图 {{ formatBytes(slimPreview.releasedLibraryBytes) }} · 缩略图 {{ formatBytes(slimPreview.releasedThumbsBytes) }}</p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">孤本占用（保留，不释放）</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-amber-200">{{ formatBytes(slimPreview.orphanLibraryBytes + slimPreview.orphanThumbsBytes) }}</p>
                <p class="mt-0.5 text-[10px] tabular-nums text-zinc-500">原图 {{ formatBytes(slimPreview.orphanLibraryBytes) }} · 缩略图 {{ formatBytes(slimPreview.orphanThumbsBytes) }}</p>
              </div>
              <div class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-2.5 py-2">
                <p class="text-[10px] text-zinc-500">旧缓存合计占用（含孤本）</p>
                <p class="mt-0.5 text-base font-semibold tabular-nums text-zinc-200">{{ formatBytes(slimTotalReclaimBytes) }}</p>
              </div>
            </div>
            <p class="mt-2 text-[11px] leading-relaxed text-zinc-400">可零拷贝转入 {{ slimPreview.migratableCount }} 张，迁移后可释放约 {{ formatBytes(slimReleasableBytes) }}；孤本 {{ slimPreview.orphanCount }} 张永远保留，不删除其原图或缩略图。</p>
          </section>

          <section class="rounded-xl border border-zinc-800 bg-zinc-950/40 p-3.5">
            <h4 class="text-xs font-semibold text-zinc-300">受保护记录 · 不参与迁移（共 {{ slimPreview.protectedTotal }} 张）</h4>
            <ul class="mt-2 grid gap-1.5 text-[11px] text-zinc-400 sm:grid-cols-2">
              <li class="flex justify-between gap-2 rounded-md bg-zinc-900/50 px-2.5 py-1.5"><span>收藏夹标星（is_favorite = 1）</span><b class="tabular-nums text-zinc-200">{{ slimPreview.protectedFavorite }}</b></li>
              <li class="flex justify-between gap-2 rounded-md bg-zinc-900/50 px-2.5 py-1.5"><span>已使用过（usage_count &gt; 0）</span><b class="tabular-nums text-zinc-200">{{ slimPreview.protectedUsed }}</b></li>
              <li class="flex justify-between gap-2 rounded-md bg-zinc-900/50 px-2.5 py-1.5"><span>手工归类到自定义分类 / 有标签 / 自定义命名或别名</span><b class="tabular-nums text-zinc-200">{{ slimPreview.protectedCustomized }}</b></li>
              <li class="flex justify-between gap-2 rounded-md bg-zinc-900/50 px-2.5 py-1.5"><span>非 qq_scan 来源（manual / drag 等手工记录）</span><b class="tabular-nums text-zinc-200">{{ slimPreview.protectedNonQqScan }}</b></li>
            </ul>
            <p class="mt-2 text-[11px] leading-relaxed text-zinc-500">个人收藏原图（Ori）不属于缓存桶，不在迁移范围。旧库中旧缓存分类或系统兜底分类、且未改过名字/标签/别名的记录才算符合条件；任何一项受保护都会整条保留。</p>
          </section>

          <div v-if="slimResult" class="rounded-xl border border-emerald-500/30 bg-emerald-950/25 px-3 py-2.5 text-xs leading-relaxed text-emerald-100">
            <p class="font-semibold">瘦身完成：迁移 {{ slimResult.migrated }} 张到淘金池索引，保留孤本 {{ slimResult.keptOrphans }} 张。</p>
            <p class="mt-1 text-emerald-100/85">清理旧主库原图 {{ slimResult.libraryFilesRemoved }} 个、缩略图 {{ slimResult.thumbFilesRemoved }} 个，释放约 {{ formatBytes(slimResult.releasedBytes) }}；跳过已存在的淘金池路径冲突 {{ slimResult.skippedConflicts }} 条（对应旧记录保留不动）。</p>
            <p v-if="slimResult.migrated > 0" class="mt-1 text-emerald-200/80">可切换到「QQ 淘金池」按需用悬浮角标收入主库或加入分类；迁移出的原图仍留在 QQ 缓存目录，由 QQ 自行管理。</p>
            <ul v-if="slimResult.cleanupFailures.length > 0" class="mt-1.5 list-disc space-y-0.5 pl-4 text-amber-200">
              <li v-for="(failure, index) in slimResult.cleanupFailures" :key="index" class="break-all">{{ failure }}</li>
            </ul>
          </div>

          <p v-if="slimPreview.migratableCount === 0" class="rounded-lg border border-zinc-800 bg-zinc-900/50 px-3 py-2.5 text-[11px] leading-relaxed text-zinc-400">
            当前没有可零拷贝迁移的旧缓存记录；孤本与受保护记录都会原样保留，不需要瘦身。
          </p>

          <label v-if="slimPreview.migratableCount > 0" class="flex cursor-pointer items-start gap-2.5 rounded-xl border border-amber-500/30 bg-amber-950/15 px-3.5 py-3 text-[11px] leading-relaxed text-amber-100">
            <input v-model="slimConfirmed" type="checkbox" class="mt-0.5 size-4 shrink-0 cursor-pointer accent-emerald-500 disabled:cursor-not-allowed" :disabled="busy || slimLoading" />
            <span>我已了解：确认后会把这 <b class="tabular-nums">{{ slimPreview.migratableCount }}</b> 张原文件仍在磁盘的项写入淘金池 <b>pending</b> 索引，从精选主库删除对应旧缓存记录，并清理不再被任何精选表情引用的 library 原图与 thumbs 缩略图。QQ 缓存原文件只读、绝不移动/改名/删除；孤本 {{ slimPreview.orphanCount }} 张与所有受保护记录始终保留。</span>
          </label>
        </template>
      </div>

      <!-- 同步历史 -->
      <div v-else class="min-h-0 flex-1 space-y-3 overflow-y-auto px-5 py-4">
        <div v-if="historyError" class="flex items-start gap-2 rounded-lg border border-rose-800/70 bg-rose-950/40 px-3 py-2 text-xs text-rose-200">
          <UiIcon name="alert" class="mt-0.5 size-4 shrink-0" />
          <span class="min-w-0 flex-1 break-all">读取同步历史失败：{{ historyError }}</span>
          <button type="button" class="shrink-0 rounded px-1.5 py-0.5 text-rose-100 hover:bg-rose-900/50" @click="loadHistory">重试</button>
        </div>
        <div v-if="historyLoading && history.length === 0" class="flex items-center justify-center gap-2 py-8 text-xs text-zinc-400">
          <span class="size-3.5 animate-spin rounded-full border-2 border-zinc-600 border-t-indigo-400"></span>
          正在读取同步历史…
        </div>
        <div v-else-if="!historyLoading && history.length === 0 && !historyError" class="rounded-xl border border-dashed border-zinc-700/80 px-4 py-8 text-center text-xs text-zinc-500">
          还没有同步记录。完成一次同步或重新分拣后，结果会显示在这里。
        </div>
        <ul v-else class="space-y-2">
          <li v-for="log in history" :key="log.id" class="rounded-lg border border-zinc-800 bg-zinc-950/50 px-3 py-2.5 text-[11px]">
            <div class="flex flex-wrap items-center gap-1.5">
              <span class="rounded border px-1.5 py-0.5 text-[10px] font-semibold" :class="statusMeta(log.status).badge">{{ statusMeta(log.status).label }}</span>
              <span class="min-w-0 truncate font-medium text-zinc-200">{{ log.sourceName || "QQ 同步" }}</span>
              <span class="ml-auto tabular-nums text-zinc-500">{{ formatDateTime(log.createdAt) }}</span>
            </div>
            <div class="mt-1 break-all font-mono text-[10px] text-zinc-500">{{ log.sourcePath }}</div>
            <p class="mt-1 text-zinc-400">扫描 {{ log.scannedCount }} · 入库 {{ log.importedCount }} · 重复跳过 {{ log.skippedDupCount }} · 失败 {{ log.errorCount }}</p>
            <p v-if="log.message" class="mt-1 break-all text-zinc-500">{{ log.message }}</p>
          </li>
        </ul>
      </div>

      <footer class="flex shrink-0 flex-wrap items-center gap-2 border-t border-zinc-800 bg-zinc-950/55 px-5 py-3">
        <span v-if="tab === 'sources'" class="min-w-0 flex-1 text-[11px] text-zinc-400">
          <template v-if="running">{{ progressLabel }} <span v-if="progressPercent !== null" class="tabular-nums text-indigo-200">{{ progressPercent }}%</span></template>
          <template v-else>已勾选 <b class="tabular-nums text-zinc-100">{{ selectedCandidates.length }}</b> 个目录<span v-if="checkedThumbnailCount > 0">（含 {{ checkedThumbnailCount }} 个低清缩略图）</span>；确认后才会写入。</template>
        </span>
        <span v-else-if="tab === 'reclassify'" class="min-w-0 flex-1 text-[11px] text-zinc-400">
          <template v-if="applying">正在更新分类，请稍候…</template>
          <template v-else-if="reclassifyActionable">确认后移动 <b class="tabular-nums text-emerald-200">{{ reclassifyPreview?.movableCount }}</b> 张；不改动文件，也不改动已有分类顺序。</template>
          <template v-else>仅移动数据库中表情的分类，原文件和标签保持不变。</template>
        </span>
        <span v-else-if="tab === 'slim'" class="min-w-0 flex-1 text-[11px] text-zinc-400">
          <template v-if="slimApplying">正在迁移并清理旧缓存副本，请稍候…</template>
          <template v-else-if="slimLoading">正在只读试算，不会写入或删除任何数据…</template>
          <template v-else-if="slimCanApply">已勾选确认：将迁移 <b class="tabular-nums text-emerald-200">{{ slimPreview?.migratableCount }}</b> 张，点击右侧按钮后还会再弹出一次最终确认。</template>
          <template v-else>只读预览不写库不删文件；勾选确认后仍需在二次确认弹层中确认才会执行。</template>
        </span>
        <span v-else class="min-w-0 flex-1 text-[11px] text-zinc-400">保留最近 50 条记录</span>
        <button type="button" class="rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 transition hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-40" :disabled="busy" @click="requestClose">{{ result ? '关闭' : '取消' }}</button>
        <button
          v-if="tab === 'sources'"
          type="button"
          class="inline-flex items-center gap-1.5 rounded-lg border border-indigo-400/50 bg-indigo-500/25 px-3 py-1.5 text-xs font-medium text-indigo-50 transition hover:bg-indigo-500/35 disabled:cursor-not-allowed disabled:opacity-40"
          :disabled="!canSync"
          @click="confirmSync"
        >
          <span v-if="running" class="size-3 animate-spin rounded-full border-2 border-indigo-200/30 border-t-indigo-100"></span>
          {{ running ? '正在同步…' : '开始导入所选目录' }}
        </button>
        <button
          v-else-if="tab === 'reclassify'"
          type="button"
          class="inline-flex items-center gap-1.5 rounded-lg border border-emerald-400/50 bg-emerald-500/20 px-3 py-1.5 text-xs font-medium text-emerald-100 transition hover:bg-emerald-500/30 disabled:cursor-not-allowed disabled:opacity-40"
          :disabled="!reclassifyActionable"
          @click="applyReclassify"
        >
          <span v-if="applying" class="size-3 animate-spin rounded-full border-2 border-emerald-200/30 border-t-emerald-100"></span>
          {{ applying ? '正在整理…' : '确认移动可归类表情' }}
        </button>
        <button
          v-else-if="tab === 'slim'"
          type="button"
          class="inline-flex items-center gap-1.5 rounded-lg border border-emerald-400/50 bg-emerald-500/20 px-3 py-1.5 text-xs font-medium text-emerald-100 transition hover:bg-emerald-500/30 disabled:cursor-not-allowed disabled:opacity-40"
          :disabled="!slimCanApply || slimApplying"
          @click="requestApplySlim"
        >
          <span v-if="slimApplying" class="size-3 animate-spin rounded-full border-2 border-emerald-200/30 border-t-emerald-100"></span>
          {{ slimApplying ? '正在瘦身…' : '迁移并瘦身…' }}
        </button>
      </footer>

      <!-- 旧库瘦身二次确认弹层：只有在这里点「确认执行」才会真正调用 apply_qq_slimming -->
      <div
        v-if="slimConfirmOpen && tab === 'slim'"
        class="absolute inset-0 z-20 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
        role="alertdialog"
        aria-modal="true"
        aria-label="确认迁移旧缓存并瘦身"
      >
        <div class="w-full max-w-md space-y-3 rounded-2xl border border-amber-500/40 bg-zinc-900 p-4 shadow-2xl shadow-black/60">
          <h3 class="text-sm font-semibold text-amber-100">二次确认：迁移旧缓存并瘦身？</h3>
          <p class="text-xs leading-relaxed text-zinc-300">
            将把 <b class="tabular-nums text-emerald-200">{{ slimPreview?.migratableCount }}</b> 张原文件仍在磁盘的旧缓存记录转入淘金池索引（pending），从精选主库删除这些旧记录，并清理不再被引用的旧原图与缩略图，预计释放约 <b class="tabular-nums text-emerald-200">{{ formatBytes(slimReleasableBytes) }}</b>。
          </p>
          <p class="text-[11px] leading-relaxed text-zinc-400">
          此操作不可一键撤销：迁移后条目仍可在「QQ 淘金池」重新收入主库或加入分类；孤本 {{ slimPreview?.orphanCount }} 张（原文件已消失）与收藏/使用过/自定义过的受保护记录不会被删除；QQ 缓存原文件始终保持只读。
          </p>
          <div class="flex justify-end gap-2 pt-1">
            <button type="button" class="rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 transition hover:bg-zinc-800 disabled:opacity-40" :disabled="slimApplying" @click="slimConfirmOpen = false">返回再看看</button>
            <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-amber-400/60 bg-amber-500/25 px-3 py-1.5 text-xs font-medium text-amber-50 transition hover:bg-amber-500/35 disabled:cursor-not-allowed disabled:opacity-40" :disabled="slimApplying" @click="applySlimConfirmed">
              <span v-if="slimApplying" class="size-3 animate-spin rounded-full border-2 border-amber-200/30 border-t-amber-100"></span>
              {{ slimApplying ? '正在迁移并清理…' : '确认执行迁移并瘦身' }}
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
