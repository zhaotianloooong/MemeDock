import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type {
  BatchUpdateInput,
  BackupReport,
  CategoryDto,
  ChangeDataRootResult,
  DataRootProbe,
  DeleteCategoryResult,
  DeleteStickersResult,
  DropImportReport,
  DropImportTarget,
  ImportReport,
  LibraryStats,
  PinyinPreview,
  PoolPage,
  PoolStatus,
  PoolBucketKind,
  PoolSortBy,
  ListPoolInput,
  EnsurePoolThumbsResult,
  ExportFilter,
  ExportLayout,
  ExportPreview,
  ExportReport,
  ExportRequest,
  PromotePoolResult,
  PoolToggleResult,
  PoolTagResult,
  CleanupPoolResult,
  DeleteCategoryMode,
  QqSlimPreview,
  QqSlimApplyResult,
  QqProbeResult,
  QqReclassifyApplyResult,
  QqReclassifyPreviewDto,
  QqSyncInput,
  QqSyncResult,
  SearchParams,
  SearchResult,
  StickerDto,
  SyncLogDto,
  SyncSourceDto,
  SyncSourcePatch,
  TagDto,
  UpdateStickerInput,
  UpsertCategoryInput,
  UpsertTagInput,
} from "../types/models";

// ---------- 导入 ----------

export function importFiles(
  paths: string[],
  categoryId: number | null = null,
  sourceType: "manual" | "drag" = "manual",
): Promise<ImportReport> {
  return invoke<ImportReport>("import_files", { paths, categoryId, sourceType });
}

export function importFolder(
  path: string,
  categoryId: number | null = null,
  minSizeKb = 1,
  minDimPx = 32,
  operationId?: string,
): Promise<ImportReport> {
  return invoke<ImportReport>("import_folder", { path, categoryId, minSizeKb, minDimPx, operationId });
}

/** 外部拖入专用入口：新图与库内重复图都按 target 追加归属，绝不改同步分流与淘金池源缓存。 */
export function importDroppedFiles(paths: string[], target: DropImportTarget): Promise<DropImportReport> {
  return invoke<DropImportReport>("import_dropped_files", { paths, target });
}

// ---------- 检索 / 统计 / 数据目录 ----------

export function searchStickers(params: SearchParams): Promise<SearchResult> {
  return invoke<SearchResult>("search_stickers", {
    query: params.query ?? null,
    smartView: params.smartView ?? "all",
    categoryId: params.categoryId ?? null,
    uncategorizedOnly: params.uncategorizedOnly ?? false,
    tagIds: params.tagIds ?? null,
    animatedOnly: params.animatedOnly ?? false,
    format: params.format ?? null,
    sort: params.sort ?? null,
    includeHidden: params.includeHidden ?? false,
    limit: params.limit ?? 48,
    offset: params.offset ?? 0,
  });
}

export function getLibraryStats(): Promise<LibraryStats> {
  return invoke<LibraryStats>("get_library_stats");
}

export function probeDataRoot(targetPath: string): Promise<DataRootProbe> {
  return invoke<DataRootProbe>("probe_data_root", { targetPath });
}

export function changeDataRoot(targetPath: string): Promise<ChangeDataRootResult> {
  return invoke<ChangeDataRootResult>("change_data_root", { targetPath });
}

// ---------- 分类 ----------

export function listCategories(): Promise<CategoryDto[]> {
  return invoke<CategoryDto[]>("list_categories");
}

export function upsertCategory(input: UpsertCategoryInput): Promise<CategoryDto> {
  return invoke<CategoryDto>("upsert_category", { input });
}

export function deleteCategory(
  id: number,
  mode: DeleteCategoryMode = "uncategorize",
  targetCategoryId: number | null = null,
): Promise<DeleteCategoryResult> {
  return invoke<DeleteCategoryResult>("delete_category", { id, mode, targetCategoryId });
}

export function reorderCategories(ids: number[]): Promise<CategoryDto[]> {
  return invoke<CategoryDto[]>("reorder_categories", { ids });
}

// ---------- 标签 ----------

export function listTags(): Promise<TagDto[]> {
  return invoke<TagDto[]>("list_tags");
}

export function upsertTag(input: UpsertTagInput): Promise<TagDto> {
  return invoke<TagDto>("upsert_tag", { input });
}

export function deleteTag(id: number): Promise<number> {
  return invoke<number>("delete_tag", { id });
}

/** 提交全部标签 id 的新顺序（隐藏/未显示标签由调用方保留在排列中），返回持久化后的标签列表。 */
export function reorderTags(ids: number[]): Promise<TagDto[]> {
  return invoke<TagDto[]>("reorder_tags", { ids });
}

// ---------- 单张编辑 / 批量 / 删除 / 恢复 ----------

export function getStickerDetail(id: number): Promise<StickerDto> {
  return invoke<StickerDto>("get_sticker_detail", { id });
}

export function updateSticker(input: UpdateStickerInput): Promise<StickerDto> {
  return invoke<StickerDto>("update_sticker", { input });
}

export function previewPinyin(text: string): Promise<PinyinPreview> {
  return invoke<PinyinPreview>("preview_pinyin", { text });
}

export function batchUpdateStickers(input: BatchUpdateInput): Promise<number> {
  return invoke<number>("batch_update_stickers", { input });
}

export function deleteStickers(ids: number[], permanent = false): Promise<DeleteStickersResult> {
  return invoke<DeleteStickersResult>("delete_stickers", { ids, permanent });
}

export function restoreStickers(ids: number[]): Promise<number> {
  return invoke<number>("restore_stickers", { ids });
}

export function revealInExplorer(id: number): Promise<void> {
  return invoke<void>("reveal_in_explorer", { id });
}

export function copyStickerToClipboard(id: number): Promise<void> {
  return invoke<void>("copy_sticker_to_clipboard", { id });
}

// ---------- QQ 同步 ----------

export function probeQqSources(manualPaths: string[] = []): Promise<QqProbeResult> {
  return invoke<QqProbeResult>("probe_qq_sources", { manualPaths });
}

export function syncQqDirectories(input: QqSyncInput): Promise<QqSyncResult> {
  return invoke<QqSyncResult>("sync_qq_directories", { input });
}

/** 只读试算旧 QQ 表情按 source_ref 的分拣结果：不创建分类、不改库、不碰文件。 */
export function previewQqReclassify(): Promise<QqReclassifyPreviewDto> {
  return invoke<QqReclassifyPreviewDto>("preview_qq_reclassify");
}

/** 仅在用户确认后调用：批量移动已有 qq_scan 表情的分类，不删除或重复解码文件。 */
export function applyQqReclassify(): Promise<QqReclassifyApplyResult> {
  return invoke<QqReclassifyApplyResult>("apply_qq_reclassify");
}

// ---------- 零拷贝淘金池 ----------

export function listCachePoolItems(input: ListPoolInput = {}): Promise<PoolPage> {
  return invoke<PoolPage>("list_cache_pool_items", { input });
}

/** 让后端为当前页指定池条目按需生成/修复轻量缩略图并探测宽高/动画；forceRetry 仅由用户显式刷新传入。 */
export function ensurePoolThumbs(ids: number[], forceRetry = false): Promise<EnsurePoolThumbsResult> {
  return invoke<EnsurePoolThumbsResult>("ensure_pool_thumbs", { ids, forceRetry });
}

export function promotePoolItems(
  ids: number[],
  targetCategoryId: number | null = null,
  markFavorite = false,
): Promise<PromotePoolResult> {
  return invoke<PromotePoolResult>("promote_pool_items", { ids, targetCategoryId, markFavorite });
}

/** 从淘金池把单个条目收入主库并打上指定标签；已在主库则只追加标签，保留既有分类与收藏。 */
export function tagPoolItem(id: number, tagId: number): Promise<PoolTagResult> {
  return invoke<PoolTagResult>("tag_pool_items", { id, tagId });
}

/** ❤️ 角标：只控制主库收藏状态；点亮时若不在主库一并收入（不进入任何分类）。 */
export function togglePoolFavorite(ids: number[], favorite?: boolean): Promise<PoolToggleResult> {
  return invoke<PoolToggleResult>("toggle_pool_favorite", { ids, favorite: favorite ?? null });
}

/** ⭐ 角标：通用分类开关。categoryId=null 表示“不指定分类”，只确保收入主库。 */
export function togglePoolCategory(
  ids: number[],
  categoryId: number | null,
  included?: boolean,
): Promise<PoolToggleResult> {
  return invoke<PoolToggleResult>("toggle_pool_category", { ids, categoryId, included: included ?? null });
}

export function ignorePoolItems(ids: number[]): Promise<number> {
  return invoke<number>("ignore_pool_items", { ids });
}

export function restorePoolItems(ids: number[]): Promise<number> {
  return invoke<number>("restore_pool_items", { ids });
}

export function cleanupMissingPoolItems(): Promise<CleanupPoolResult> {
  return invoke<CleanupPoolResult>("cleanup_missing_pool_items");
}

/** 旧库瘦身只读试算：不改库、不删文件。 */
export function previewQqSlimming(): Promise<QqSlimPreview> {
  return invoke<QqSlimPreview>("preview_qq_slimming");
}

/** 仅在用户二次确认后调用：confirm 必须为 true。 */
export function applyQqSlimming(confirm: boolean): Promise<QqSlimApplyResult> {
  return invoke<QqSlimApplyResult>("apply_qq_slimming", { confirm });
}

export function poolThumbUrl(item: { thumbAbsPath: string | null }): string | null {
  return item.thumbAbsPath ? convertFileSrc(item.thumbAbsPath) : null;
}

export function poolOriginalUrl(item: { originalPath: string }): string {
  return convertFileSrc(item.originalPath);
}

export type { PoolStatus, PoolBucketKind, PoolSortBy };

export function listSyncLogs(limit = 50): Promise<SyncLogDto[]> {
  return invoke<SyncLogDto[]>("list_sync_logs", { limit });
}

export function listSyncSources(): Promise<SyncSourceDto[]> {
  return invoke<SyncSourceDto[]>("list_sync_sources");
}

/** 设置某个已入库 QQ 来源是否参与自动增量；关闭启用会同时关闭监听。 */
export function updateSyncSource(id: number, patch: SyncSourcePatch): Promise<SyncSourceDto> {
  return invoke<SyncSourceDto>("update_sync_source", { id, patch });
}

// ---------- 主库导出 / 完整备份 ----------

/** 只读实时预览：预计导出的表情张数、副本数、总体积与缺失数。 */
export function previewLibraryExport(filter: ExportFilter, layout: ExportLayout): Promise<ExportPreview> {
  return invoke<ExportPreview>("preview_library_export", { filter, layout });
}

/** 导出到用户选定的本地文件夹；可通过 cancelLibraryOperation 中途取消。 */
export function startLibraryExport(request: ExportRequest): Promise<ExportReport> {
  return invoke<ExportReport>("start_library_export", { request });
}

/** 独立完整备份入口：返回最终备份文件夹与统计信息。 */
export function startLibraryBackup(destination: string, operationId: string): Promise<BackupReport> {
  return invoke<BackupReport>("start_library_backup", { destination, operationId });
}

/** 请求取消正在进行的导出或备份；返回是否命中活动任务。 */
export function cancelLibraryOperation(operationId: string): Promise<boolean> {
  return invoke<boolean>("cancel_library_operation", { operationId });
}

/** 用系统文件管理器打开已完成的导出/备份目录。 */
export function openOutputDirectory(path: string): Promise<void> {
  return invoke<void>("open_output_directory", { path });
}

// ---------- 资源地址 / 格式化 ----------

// asset 协议只被允许访问 data_root；这里把后端返回的绝对路径转成 WebView 可加载的地址。
export function thumbUrl(sticker: StickerDto): string {
  return convertFileSrc(sticker.thumbAbsPath);
}

export function fileUrl(sticker: StickerDto): string {
  return convertFileSrc(sticker.fileAbsPath);
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  const exp = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const value = bytes / 1024 ** exp;
  return `${exp === 0 ? value.toFixed(0) : value.toFixed(value >= 100 ? 0 : 1)} ${units[exp]}`;
}

export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") return message;
  }
  try {
    return JSON.stringify(error);
  } catch {
    return "未知错误";
  }
}
