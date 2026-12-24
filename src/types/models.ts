// 与 Rust 侧 serde(rename_all = "camelCase") 的 DTO 一一对应。

export type SmartView = "all" | "frequent" | "recent" | "favorite" | "trashed";
export type StickerFormat = "gif" | "png" | "jpg" | "webp" | "bmp";
export type StickerSort = "default" | "frequent" | "recent" | "name" | "created";

export interface TagDto {
  id: number;
  name: string;
  color: string;
  /** 全局持久化排序位（含未在迷你窗显示的标签）。 */
  sortOrder?: number;
  /** 关联的表情数量；在 StickerDto.tags 中可能为 0。 */
  count: number;
}

export interface CategoryDto {
  id: number;
  name: string;
  icon: string;
  sortOrder: number;
  isHidden: boolean;
  isSystem: boolean;
  count: number;
}

export interface StickerDto {
  id: number;
  sha256: string;
  dhash: string;
  filePath: string;
  thumbPath: string;
  origFilename: string;
  format: string;
  isAnimated: boolean;
  width: number;
  height: number;
  fileSize: number;
  name: string;
  aliases: string;
  pinyinFull: string;
  pinyinAbbr: string;
  ocrText: string;
  /** 主分类：多个分类中排序最靠前的一个；无分类时为 null。 */
  categoryId: number | null;
  categoryName: string;
  /** v7 多分类：表情所属的全部分类 id（按分类排序）；无分类时为空数组。 */
  categoryIds: number[];
  categoryNames: string[];
  tags: TagDto[];
  sourceType: string;
  sourceRef: string;
  useCount: number;
  isPinned: boolean;
  isFavorite: boolean;
  isTrashed: boolean;
  lastUsedAt: number | null;
  createdAt: number;
  updatedAt: number;
  fileAbsPath: string;
  thumbAbsPath: string;
}

export interface SearchParams {
  query?: string;
  smartView?: SmartView;
  categoryId?: number | null;
  /** 仅「全部」视图的轻量筛选：只看没有任何分类归属的表情。 */
  uncategorizedOnly?: boolean;
  tagIds?: number[];
  animatedOnly?: boolean;
  format?: string | null;
  sort?: StickerSort | null;
  includeHidden?: boolean;
  limit?: number;
  offset?: number;
}

export interface SearchResult {
  items: StickerDto[];
  total: number;
  /** SQLite 库数据版本（触发器推进），用于前端校验缓存。 */
  libraryRevision?: string;
}

export interface ImportDuplicate {
  path: string;
  existingId: number;
}

export interface ImportFileError {
  path: string;
  code: string;
  message: string;
}

export interface ImportReport {
  scanned: number;
  imported: StickerDto[];
  duplicates: ImportDuplicate[];
  filtered: ImportFileError[];
  errors: ImportFileError[];
  warnings: string[];
}

/** 外部拖入时随本次拖放生效的目标（仅追加，不替换已有归属）。 */
export interface DropImportTarget {
  categoryId: number | null;
  tagIds: number[];
  favorite: boolean;
}

export type DropDuplicateStatus = "supplemented" | "unchanged" | "trashed" | "failed";

export interface DropDuplicateDetail {
  path: string;
  existingId: number;
  existingName: string;
  status: DropDuplicateStatus;
  addedCategoryIds: number[];
  addedTagIds: number[];
  favoriteAdded: boolean;
}

/** import_dropped_files 的扩展报告：保留 ImportReport 字段，由补充信息说明重复图的处理结果。 */
export interface DropImportReport extends ImportReport {
  target: DropImportTarget;
  existingSupplemented: number;
  existingUnchanged: number;
  existingTrashed: number;
  duplicateDetails: DropDuplicateDetail[];
}

export interface ImportProgress {
  operationId: string;
  phase: "scanning" | "progress" | "done";
  scanned: number;
  total: number;
  imported: number;
  duplicates: number;
  filtered: number;
  errors: number;
  currentPath: string;
}

export interface LibraryStats {
  total: number;
  animated: number;
  totalBytes: number;
  dataRoot: string;
  formats: Record<string, number>;
}

export interface DataRootProbe {
  targetPath: string;
  /** empty：空目标（可迁移）；existing：已有 MemeDock 表情库（可直接切换）。 */
  kind: "empty" | "existing";
  stickerCount: number;
  currentRoot: string;
  currentTotal: number;
}

export interface ChangeDataRootResult {
  dataRoot: string;
  mode: "migrated" | "adopted";
  stickerCount: number;
  message: string;
}

export interface AppError {
  code: string;
  message: string;
}

// ---------- 分类 / 标签 / 编辑 ----------

export interface UpsertCategoryInput {
  id?: number | null;
  name: string;
  icon?: string | null;
}

export interface UpsertTagInput {
  id?: number | null;
  name: string;
  color?: string | null;
}

export interface UpdateStickerInput {
  id: number;
  name?: string | null;
  aliases?: string | null;
  /** 省略/ null = 保持原分类；传入数组 = 整体替换为该分类集合；空数组 = 清空分类。 */
  categoryIds?: number[] | null;
  tagIds?: number[] | null;
  isPinned?: boolean | null;
  isFavorite?: boolean | null;
}

export interface BatchUpdateInput {
  ids: number[];
  /** 追加到这些表情的分类归属（不会顶掉已有分类）。 */
  categoryIds?: number[] | null;
  addTagIds?: number[];
  removeTagIds?: number[];
  moveToTrash?: boolean | null;
}

export interface DeleteStickersResult {
  deleted: number;
  errors: ImportFileError[];
}

export type DeleteCategoryMode = "migrate" | "uncategorize" | "trash";

export interface DeleteCategoryResult {
  mode: DeleteCategoryMode;
  /** 实际受影响的未删除/全部成员数（migrate 时为本次新迁移的数量）。 */
  affectedStickers: number;
  movedStickers: number;
  trashedStickers: number;
}

export interface PinyinPreview {
  full: string;
  abbr: string;
}

// ---------- QQ 同步 ----------

export type QqCandidateKind =
  | "personal_original"
  | "personal_thumbnail"
  | "received_cache"
  | "marketface"
  | "chat_image"
  | "manual";

export interface QqCandidateDto {
  path: string;
  account: string | null;
  categoryKind: QqCandidateKind;
  /** 内容性质（例如：NTQQ 个人收藏原图 / 群聊接收缓存），不直接当分类名用。 */
  displayLabel: string;
  riskHint: string;
  defaultChecked: boolean;
  /** 建议的目标分类名，仅作前端输入框初值，可编辑。 */
  suggestedCategoryName: string;
  estimatedCount: number;
}

export interface QqSyncTarget {
  path: string;
  categoryName: string;
  categoryKind?: QqCandidateKind | null;
}

export interface QqAccountInfo {
  account: string;
  root: string;
}

export interface QqProbeResult {
  accounts: QqAccountInfo[];
  candidates: QqCandidateDto[];
  warnings: string[];
}

export interface QqSyncInput {
  paths: string[];
  /** 旧调用兼容：显式 categoryId 优先于逐目录 targets。 */
  categoryId?: number | null;
  targets?: QqSyncTarget[] | null;
  updateDuplicateCategories?: boolean;
  minSizeKb?: number | null;
  minDimPx?: number | null;
  operationId?: string | null;
}

export interface SyncLogDto {
  id: number;
  sourceId: number | null;
  sourceName: string;
  sourcePath: string;
  status: string;
  scannedCount: number;
  importedCount: number;
  skippedDupCount: number;
  errorCount: number;
  message: string;
  createdAt: number;
}

export interface QqSyncResult {
  report: ImportReport;
  logs: SyncLogDto[];
  /** 勾选重复项更新分类后，实际改分类的已有 qq_scan 记录数。 */
  updatedCategories: number;
  /** 仅淘金池：本轮新增索引/更新内容的缓存文件数（不计入精选库）。 */
  poolIndexed?: number;
  poolUpdated?: number;
}

export interface SyncSourceDto {
  id: number;
  name: string;
  sourceType: string;
  path: string;
  enabled: boolean;
  autoWatch: boolean;
  minSizeKb: number;
  minDimPx: number;
  lastScanAt: number | null;
  /** 记住此源目录绑定的目标分类；用户在同步页改名后后续增量同步仍沿用。 */
  targetCategoryId: number | null;
}

/** 只修改允许的来源开关；autoWatch 开启时来源必须保持 enabled。 */
export interface SyncSourcePatch {
  enabled?: boolean;
  autoWatch?: boolean;
}

/** 一次后台增量扫描的汇总（迷你窗手动触发与自动事件共用）。 */
export interface AutoSyncOutcome {
  importedCount: number;
  /** 仅淘金池静默索引计数：不新增精选时不弹出“已同步新收藏”。 */
  poolIndexed?: number;
  poolUpdated?: number;
  updatedCategories: number;
  scannedCount: number;
  duplicateCount: number;
  filteredCount: number;
  errorCount: number;
  sourceCount: number;
  retriedSources: number;
  failedSources: number;
}

export interface SyncProgress {
  operationId: string;
  phase: "scanning" | "progress" | "done";
  dirIndex: number;
  dirTotal: number;
  currentPath: string;
  scanned: number;
  total: number;
  imported: number;
  duplicates: number;
  filtered: number;
  errors: number;
}
// ---------- 已导入 QQ 表情的来源重分拣 ----------

export interface ReclassifyBucketDto {
  bucketKey: string;
  categoryKind: Exclude<QqCandidateKind, "manual">;
  account: string | null;
  targetCategoryName: string;
  icon: string;
  existingCategoryId: number | null;
  matchedCount: number;
  moveCount: number;
  alreadyInPlaceCount: number;
}

export interface ReclassifySampleDto {
  id: number;
  sourceRef: string;
  reason: string;
}

export interface QqReclassifyPreviewDto {
  totalQqStickers: number;
  /** totalQqStickers = withSourceRef + missingSourceRef。 */
  withSourceRef: number;
  missingSourceRef: number;
  matchedCount: number;
  movableCount: number;
  alreadyInPlaceCount: number;
  retainedCount: number;
  buckets: ReclassifyBucketDto[];
  retainedSamples: ReclassifySampleDto[];
  warnings: string[];
}

export interface ReclassifyCreatedCategoryDto {
  id: number;
  name: string;
  icon: string;
}

export interface QqReclassifyApplyResult {
  movedCount: number;
  createdCategories: ReclassifyCreatedCategoryDto[];
  preview: QqReclassifyPreviewDto;
}

// ---------- 零拷贝淘金池（cache_pool_items） ----------

export type PoolStatus = "pending" | "promoted" | "ignored" | "missing";
export type PoolBucketKind = "emoji_recv" | "marketface" | "chat_pic" | "personal_thumb";
export type PoolSortBy = "mtime_desc" | "size_asc" | "size_desc";

export interface ListPoolInput {
  status?: PoolStatus;
  bucketKind?: PoolBucketKind | "all" | null;
  format?: string | null;
  excludeFormats?: string[] | null;
  animatedOnly?: boolean;
  minWidth?: number | null;
  minHeight?: number | null;
  maxDays?: number | null;
  searchPath?: string | null;
  sortBy?: PoolSortBy;
  hideLargeScreenshots?: boolean;
  limit?: number;
  offset?: number;
}

export interface PoolItemDto {
  id: number;
  sourceId: number | null;
  bucketKind: string;
  originalPath: string;
  fileSize: number;
  mtimeMs: number;
  format: string;
  isAnimated: boolean | null;
  width: number | null;
  height: number | null;
  thumbRelPath: string | null;
  thumbAbsPath: string | null;
  status: string;
  promotedStickerId: number | null;
  /** 是否已收入主库且未进回收站（决定 ⭐/❤️ 底托是否点亮）。 */
  promotedInLibrary: boolean;
  promotedIsFavorite: boolean;
  promotedCategoryIds: number[];
  lastSeenAt: number;
  createdAt: number;
}

export interface PoolBucketCount {
  bucketKind: string;
  count: number;
}

export interface PoolSummary {
  pending: number;
  promoted: number;
  ignored: number;
  missing: number;
  total: number;
  byBucket: PoolBucketCount[];
}

export interface PoolPage {
  items: PoolItemDto[];
  total: number;
  summary: PoolSummary;
}

export interface EnsurePoolThumbsResult {
  generated: number;
  failed: number;
}

export interface PromotePoolResult {
  promoted: number;
  alreadyExisted: number;
  missing: number;
  failed: number;
}

export interface PoolTagResult {
  changed: number;
  promoted: number;
  alreadyExisted: number;
  alreadyTagged: number;
  missing: number;
  failed: number;
  stickerId: number | null;
}

export interface PoolToggleResult {
  changed: number;
  promoted: number;
  alreadyExisted: number;
  missing: number;
  failed: number;
}

export interface CleanupPoolResult {
  removed: number;
  thumbsRemoved: number;
}

// ---------- 旧库安全瘦身（只读试算 + 二次确认执行） ----------

export interface QqSlimPreview {
  eligibleCount: number;
  migratableCount: number;
  orphanCount: number;
  estimatedLibraryBytes: number;
  estimatedThumbsBytes: number;
  migratableLibraryBytes: number;
  migratableThumbsBytes: number;
  releasedLibraryBytes: number;
  releasedThumbsBytes: number;
  orphanLibraryBytes: number;
  orphanThumbsBytes: number;
  protectedFavorite: number;
  protectedUsed: number;
  protectedCustomized: number;
  protectedNonQqScan: number;
  protectedTotal: number;
}

export interface QqSlimApplyResult {
  migrated: number;
  keptOrphans: number;
  libraryFilesRemoved: number;
  thumbFilesRemoved: number;
  releasedBytes: number;
  skippedConflicts: number;
  cleanupFailures: string[];
  preview: QqSlimPreview;
}

// ---------- 主库普通导出（只导出已入库、未进回收站的表情） ----------

export type ExportScope = "all" | "favorites" | "category" | "selected";
export type ExportTimeFilter = "all" | "recent2" | "recent7" | "custom";
export type ExportLayout = "by_category" | "flat";

export interface ExportFilter {
  scope: ExportScope;
  categoryId: number | null;
  stickerIds: number[];
  timeFilter: ExportTimeFilter;
  customSinceMs: number | null;
}

export interface ExportRequest {
  filter: ExportFilter;
  destination: string;
  layout: ExportLayout;
  includeManifest: boolean;
  operationId: string;
}

export interface ExportPreview {
  stickerCount: number;
  availableStickerCount: number;
  copyCount: number;
  availableCopyCount: number;
  missingCount: number;
  totalBytes: number;
  categoryName: string | null;
  cutoffMs: number | null;
  timeBasis: string;
}

export interface ExportIssue {
  stickerId: number;
  label: string;
  reason: string;
}

export interface ExportReport {
  totalStickers: number;
  exported: number;
  missing: number;
  failed: number;
  exportedFiles: number;
  plannedFiles: number;
  totalBytes: number;
  elapsedMs: number;
  destination: string;
  cancelled: boolean;
  manifestWritten: boolean;
  manifestFileName: string | null;
  issues: ExportIssue[];
}

export interface ExportProgress {
  operationId: string;
  phase: "exporting" | "cancelled" | "completed";
  processed: number;
  total: number;
  exported: number;
  missing: number;
  failed: number;
}

// ---------- 独立完整备份（含主库原图、缩略图、记录、设置；不含淘金池缩略图） ----------

export interface BackupReport {
  backupDir: string;
  fileCount: number;
  totalBytes: number;
  elapsedMs: number;
  stickerCount: number;
  activeStickerCount: number;
  schemaVersion: number;
}

export interface BackupProgress {
  operationId: string;
  phase: "snapshot" | "copying" | "completed";
  processed: number;
  total: number;
}
