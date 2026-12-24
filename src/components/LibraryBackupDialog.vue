<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  cancelLibraryOperation,
  errorMessage,
  formatBytes,
  openOutputDirectory,
  startLibraryBackup,
} from "../api/ipc";
import type { BackupProgress, BackupReport } from "../types/models";
import { newOperationId } from "../utils/ui";
import UiIcon from "./UiIcon.vue";

const emit = defineEmits<{
  (e: "close"): void;
  (e: "notify", message: string, kind?: "success" | "error" | "warning" | "info"): void;
}>();

const destination = ref("");
const running = ref(false);
const cancelling = ref(false);
const progress = ref<BackupProgress | null>(null);
const result = ref<BackupReport | null>(null);
const operationError = ref("");
const failureKind = ref<"" | "cancelled" | "error">("");
const cancelError = ref("");
const openError = ref("");
const opening = ref(false);
let activeOpId: string | null = null;
let disposed = false;
let unlistenProgress: UnlistenFn | null = null;

const canStart = computed(() => !running.value && destination.value.trim().length > 0);

const progressPercent = computed(() => {
  const current = progress.value;
  if (!current) return 0;
  if (current.total <= 0) return current.phase === "completed" ? 100 : 0;
  return Math.max(0, Math.min(100, Math.round((current.processed / current.total) * 100)));
});

const stageLabel = computed(() => {
  if (cancelling.value) return "正在取消并清理半成品…";
  const phase = progress.value?.phase;
  if (phase === "snapshot") return "正在生成运行中一致的主库快照…";
  if (phase === "copying") return "正在复制主库原图与缩略图…";
  return "正在准备完整备份…";
});

function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "—";
  if (ms < 1000) return Math.round(ms) + " 毫秒";
  if (ms < 60_000) return (ms / 1000).toFixed(ms < 10_000 ? 1 : 0) + " 秒";
  return Math.floor(ms / 60_000) + " 分 " + Math.round((ms % 60_000) / 1000) + " 秒";
}

function clearMessages(): void {
  operationError.value = "";
  failureKind.value = "";
  cancelError.value = "";
  openError.value = "";
}

async function chooseDestination(): Promise<void> {
  if (running.value) return;
  try {
    const selected = await open({ directory: true, multiple: false, title: "选择备份保存位置" });
    if (disposed || typeof selected !== "string" || !selected) return;
    destination.value = selected;
    result.value = null;
    progress.value = null;
    clearMessages();
  } catch (error) {
    if (!disposed) {
      failureKind.value = "error";
      operationError.value = "打开文件夹选择框失败：" + errorMessage(error);
    }
  }
}

async function startBackup(): Promise<void> {
  if (running.value) return;
  if (!destination.value.trim()) {
    failureKind.value = "error";
    operationError.value = "请先选择保存备份的位置。";
    return;
  }
  const opId = newOperationId("backup");
  activeOpId = opId;
  running.value = true;
  cancelling.value = false;
  result.value = null;
  progress.value = { operationId: opId, phase: "snapshot", processed: 0, total: 0 };
  clearMessages();
  try {
    const report = await startLibraryBackup(destination.value.trim(), opId);
    if (disposed) return;
    result.value = report;
    progress.value = { operationId: opId, phase: "completed", processed: report.fileCount, total: report.fileCount };
    emit("notify", "完整备份完成：共 " + report.fileCount + " 个文件，" + formatBytes(report.totalBytes) + "。", "success");
  } catch (error) {
    if (disposed) return;
    const message = errorMessage(error);
    if (cancelling.value || message.includes("已取消备份")) {
      failureKind.value = "cancelled";
      emit("notify", "已取消完整备份，未完成的半成品已清理。", "info");
    } else {
      failureKind.value = "error";
      operationError.value = message;
      emit("notify", "完整备份未完成：" + message, "error");
    }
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
  cancelError.value = "";
  try {
    await cancelLibraryOperation(activeOpId);
  } catch (error) {
    if (disposed) return;
    cancelling.value = false;
    cancelError.value = "取消请求发送失败：" + errorMessage(error) + "，备份仍在进行中。";
  }
}

async function openBackupDirectory(): Promise<void> {
  const report = result.value;
  if (!report || opening.value) return;
  opening.value = true;
  openError.value = "";
  try {
    await openOutputDirectory(report.backupDir);
  } catch (error) {
    if (!disposed) openError.value = errorMessage(error);
  } finally {
    if (!disposed) opening.value = false;
  }
}

function backupAgain(): void {
  if (running.value) return;
  result.value = null;
  progress.value = null;
  clearMessages();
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

onMounted(async () => {
  window.addEventListener("keydown", onWindowKeydown, true);
  try {
    const unlisten = await listen<BackupProgress>("backup://progress", ({ payload }) => {
      if (disposed || !running.value || !activeOpId || payload.operationId !== activeOpId) return;
      progress.value = payload;
    });
    if (disposed) unlisten();
    else unlistenProgress = unlisten;
  } catch (error) {
    console.error("[backup] 监听备份进度失败", error);
  }
});

onBeforeUnmount(() => {
  disposed = true;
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
    <div class="relative flex max-h-[92vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-zinc-700/80 bg-zinc-900 shadow-2xl shadow-black/60" role="dialog" aria-modal="true" aria-labelledby="backup-dialog-title">
      <header class="flex shrink-0 items-start gap-3 border-b border-zinc-800 px-5 py-4">
        <div class="grid size-9 shrink-0 place-items-center rounded-xl bg-gradient-to-br from-emerald-500/25 to-teal-500/15 text-emerald-300 ring-1 ring-emerald-400/30">
          <UiIcon name="cloud" class="size-5" />
        </div>
        <div class="min-w-0 flex-1">
          <h2 id="backup-dialog-title" class="text-base font-semibold text-zinc-100">完整备份主库</h2>
          <p class="mt-0.5 text-xs text-zinc-400">独立于普通导出：给整个主库存一份运行中也安全一致的完整备份。</p>
        </div>
        <button type="button" class="grid size-8 place-items-center rounded-lg text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100 disabled:cursor-not-allowed disabled:opacity-40" :disabled="running" title="关闭" aria-label="关闭完整备份主库" @click="requestClose">
          <UiIcon name="x" class="size-4" />
        </button>
      </header>

      <div class="scroll-slim min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs">
        <div class="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-4 py-3.5 leading-relaxed text-emerald-50">
          <div class="flex items-start gap-2.5">
            <UiIcon name="info" class="mt-0.5 size-4 shrink-0 text-emerald-300" />
            <div class="min-w-0">
              <p class="font-semibold text-emerald-100">完整备份包含哪些内容</p>
              <ul class="mt-2 space-y-1 text-[11px] text-emerald-50/90">
                <li>主库全部原图（含回收站里的表情）与主库缩略图；</li>
                <li>数据库中的全部记录：分类与归属、标签、名称、别名、收藏、使用次数、回收站、同步来源与设置；</li>
                <li>附带一份不含本机路径的备份说明清单。</li>
              </ul>
              <p class="mt-2 text-[11px] text-emerald-100/90">不包含淘金池缩略图、QQ 原始缓存、调试日志或本机路径配置；备份过程不会改动当前主库。</p>
            </div>
          </div>
        </div>

        <div>
          <label class="mb-2 block font-semibold text-zinc-200">保存备份的位置</label>
          <div class="flex flex-wrap items-center gap-2">
            <button type="button" class="inline-flex h-9 items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 text-xs font-medium text-emerald-100 transition hover:bg-emerald-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="running" @click="chooseDestination">
              <UiIcon name="folder" class="size-4" />选择位置…
            </button>
            <span v-if="!destination" class="text-zinc-500">尚未选择保存位置。</span>
          </div>
          <p v-if="destination" class="mt-2 break-all rounded-lg border border-zinc-800 bg-zinc-950/60 px-2.5 py-2 leading-relaxed text-zinc-300">{{ destination }}</p>
          <p class="mt-2 leading-relaxed text-zinc-400">开始后会在所选位置里自动新建独立文件夹「MemeDock-Backup-日期-时间Z」，不覆盖旧备份。请选择主库数据目录之外的普通文件夹（不能是数据目录本身、它的子目录，或包含它的上级目录）。</p>
        </div>

        <div class="rounded-xl border border-zinc-800 bg-zinc-950/40 px-4 py-3 leading-relaxed text-zinc-300">
          <div class="flex items-start gap-2.5">
            <UiIcon name="save" class="mt-0.5 size-4 shrink-0 text-zinc-400" />
            <p>备份会先为运行中的主库生成一致的数据库快照，再逐个核对并复制主库引用的文件。为保证截图时刻完全一致，复制结束前其它主库读取和修改会暂时等待（界面仍可查看进度或取消）。完成后汇报文件数、总体积与耗时；空间或权限不足时会中止并清理半成品，不留下损坏的备份。</p>
          </div>
        </div>

        <div v-if="running" class="rounded-xl border border-emerald-500/35 bg-emerald-500/10 px-4 py-3.5" role="status" aria-live="polite">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <span class="font-medium text-emerald-100">{{ stageLabel }}</span>
            <span class="tabular-nums text-emerald-200">
              <template v-if="progress && progress.total > 0">{{ progress.processed }} / {{ progress.total }} 个文件 · {{ progressPercent }}%</template>
              <template v-else>准备快照</template>
            </span>
          </div>
          <div class="mt-2.5 h-2 overflow-hidden rounded-full bg-zinc-800">
            <div class="h-full rounded-full bg-gradient-to-r from-emerald-500 to-teal-400 transition-all duration-150" :style="{ width: progressPercent + '%' }"></div>
          </div>
          <div class="mt-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-zinc-300">
            <span>复制在后台进行，进度会实时更新；期间其它主库操作会暂时等待，备份结束或取消后恢复。</span>
            <button type="button" class="rounded-lg border border-amber-400/40 bg-amber-500/10 px-3 py-1.5 font-medium text-amber-100 transition hover:bg-amber-500/20 disabled:cursor-not-allowed disabled:opacity-50" :disabled="cancelling" @click="requestCancel">{{ cancelling ? "正在取消…" : "取消备份" }}</button>
          </div>
          <p v-if="cancelError" class="mt-2 break-words text-[11px] leading-relaxed text-amber-200" role="alert">{{ cancelError }}</p>
        </div>

        <div v-if="failureKind === 'cancelled'" class="rounded-xl border border-amber-500/35 bg-amber-500/10 px-4 py-4 leading-relaxed text-amber-50" role="status">
          <div class="flex items-center gap-2 font-semibold"><UiIcon name="info" class="size-4 text-amber-300" />已取消完整备份</div>
          <p class="mt-1.5 text-amber-100/90">备份已停止，临时半成品已清理，当前主库和已有备份没有被改动。</p>
        </div>

        <div v-if="failureKind === 'error'" class="flex items-start gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-3.5 py-3 leading-relaxed text-rose-100" role="alert">
          <UiIcon name="alert" class="mt-0.5 size-4 shrink-0 text-rose-300" />
          <div class="min-w-0">
            <p class="font-semibold text-rose-100">备份未完成</p>
            <p class="mt-1 break-words">{{ operationError }}</p>
          </div>
        </div>

        <section v-if="result && !running" class="rounded-xl border border-emerald-500/35 bg-emerald-500/[0.07] px-4 py-4" aria-label="完整备份结果">
          <div class="flex items-start gap-2.5">
            <div class="grid size-8 shrink-0 place-items-center rounded-lg bg-emerald-500/15 text-emerald-300 ring-1 ring-inset ring-emerald-400/30"><UiIcon name="check" class="size-4" /></div>
            <div class="min-w-0 flex-1">
              <h3 class="text-sm font-semibold text-zinc-100">完整备份完成</h3>
              <p class="mt-1 leading-relaxed text-zinc-300">备份文件夹已经生成，可直接打开或整份复制到其它磁盘保存。</p>
            </div>
          </div>
          <div class="mt-3 grid grid-cols-3 gap-2 text-center">
            <div class="rounded-lg border border-emerald-500/20 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">文件数</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums text-emerald-200">{{ result.fileCount }} <span class="text-[11px] font-normal">个</span></div>
            </div>
            <div class="rounded-lg border border-zinc-700/70 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">总体积</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ formatBytes(result.totalBytes) }}</div>
              <div class="mt-0.5 text-[10px] tabular-nums text-zinc-500">{{ result.totalBytes.toLocaleString() }} 字节</div>
            </div>
            <div class="rounded-lg border border-zinc-700/70 bg-zinc-950/40 px-2 py-2.5">
              <div class="text-[10px] text-zinc-400">耗时</div>
              <div class="mt-0.5 text-base font-semibold tabular-nums text-zinc-100">{{ formatDuration(result.elapsedMs) }}</div>
            </div>
          </div>
          <dl class="mt-3 space-y-1.5 text-[11px] leading-relaxed text-zinc-300">
            <div class="flex gap-1.5"><dt class="shrink-0 text-zinc-500">备份位置：</dt><dd class="min-w-0 break-all text-zinc-200">{{ result.backupDir }}</dd></div>
            <div><span class="text-zinc-500">表情记录：</span>共 {{ result.stickerCount }} 张（其中正常浏览 {{ result.activeStickerCount }} 张，回收站 {{ result.stickerCount - result.activeStickerCount }} 张）<span class="mx-1.5 text-zinc-700">·</span><span class="text-zinc-500">数据格式版本：</span>{{ result.schemaVersion }}</div>
          </dl>
          <p v-if="openError" class="mt-2 break-words text-[11px] leading-relaxed text-rose-300" role="alert">{{ openError }}</p>
        </section>
      </div>

      <footer class="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-zinc-800 bg-zinc-900/80 px-5 py-3.5">
        <template v-if="!running && result">
          <button type="button" class="mr-auto rounded-lg border border-zinc-700 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white" @click="backupAgain">再备份一份</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg border border-emerald-400/50 bg-emerald-500/15 px-3.5 py-2 text-xs font-semibold text-emerald-100 transition hover:bg-emerald-500/25 disabled:cursor-not-allowed disabled:opacity-50" :disabled="opening" @click="openBackupDirectory">
            <UiIcon name="folder" class="size-4" />{{ opening ? "正在打开…" : "打开备份目录" }}
          </button>
          <button type="button" class="rounded-lg bg-indigo-500 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-indigo-950/30 transition hover:bg-indigo-400" @click="requestClose">完成</button>
        </template>
        <template v-else-if="!running">
          <button type="button" class="rounded-lg border border-zinc-700 px-3.5 py-2 text-xs text-zinc-300 transition hover:border-zinc-500 hover:text-white" @click="requestClose">关闭</button>
          <button type="button" class="inline-flex items-center gap-1.5 rounded-lg bg-emerald-500 px-4 py-2 text-xs font-semibold text-white shadow-lg shadow-emerald-950/30 transition hover:bg-emerald-400 disabled:cursor-not-allowed disabled:opacity-40" :disabled="!canStart" @click="startBackup">
            <UiIcon name="cloud" class="size-4" />开始备份
          </button>
        </template>
      </footer>
    </div>
  </div>
</template>
