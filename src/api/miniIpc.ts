import { invoke } from "@tauri-apps/api/core";
import type { AutoSyncOutcome, SmartView } from "../types/models";
import type { MainLayoutMode, MainTileDensity, MiniLayoutMode, MiniPageMode, MiniTileDensity, MiniVisibilityMode } from "../utils/miniLayout";

// 迷你窗口只复用纯 IPC 封装与类型；不引入管理界面的组件、状态或样式。
export {
  ensurePoolThumbs,
  errorMessage,
  fileUrl,
  formatBytes,
  batchUpdateStickers,
  ignorePoolItems,
  importDroppedFiles,
  importFiles,
  listCachePoolItems,
  listCategories,
  listTags,
  poolOriginalUrl,
  poolThumbUrl,
  reorderCategories,
  reorderTags,
  searchStickers,
  tagPoolItem,
  thumbUrl,
  togglePoolCategory,
  togglePoolFavorite,
  updateSticker,
} from "./ipc";
export type { CategoryDto, SearchParams, SearchResult, SmartView, StickerDto, TagDto, PoolItemDto, PoolSortBy, PoolStatus, PoolTagResult, PoolToggleResult } from "../types/models";

/** 后端单页最多返回 200 条（见 db/queries.rs）。 */
export const MINI_PAGE_SIZE = 200;

/** 迷你窗口只暴露非回收站视图。 */
export type MiniSmartView = Exclude<SmartView, "trashed">;

export interface MiniBootstrap {
  hotkey: string;
  hotkeyRegistered: boolean;
  hotkeyConflict: string | null;
  pinned: boolean;
  hoverPlayDelayMs: number;
  clipboardMode: string;
  autoPaste: boolean;
  autoPasteDelayMs: number;
  autoHideOnSend: boolean;
  autoSyncOnStartup: boolean;
  autoWatchSync: boolean;
  autoWatchPollMs: number;
  autoWatchDebounceMs: number;
  miniLayoutMode: MiniLayoutMode;
  miniTileDensity: MiniTileDensity;
  miniFixedCols: number;
  miniPageMode: MiniPageMode;
  miniPageSize: number;
  miniVisibilityMode: MiniVisibilityMode;
  miniHoverPreviewEnabled: boolean;
  miniHoverPreviewDelayMs: number;
  mainLayoutMode: MainLayoutMode;
  mainTileDensity: MainTileDensity;
  mainFixedCols: number | null;
  miniWindowWidth: number;
  miniWindowHeight: number;
  /** 迷你窗可见智能视图（默认常用/最近/收藏，不含 all/inbox）；按此顺序渲染。 */
  miniVisibleSmartViews: string[];
  /** 在迷你窗中隐藏的真实分类 id（v7 起每个分类都是普通分类，不存在内置兜底桶）。 */
  miniHiddenCategoryIds: number[];
  miniShowTagsBar: boolean;
}

/** 与 Rust settings::MiniSettingsPatch 对齐；只发送需要改的字段。 */
export interface MiniSettingsPatch {
  autoHideOnSend?: boolean;
  autoPaste?: boolean;
  autoPasteDelayMs?: number;
  hoverPlayDelayMs?: number;
  autoSyncOnStartup?: boolean;
  autoWatchSync?: boolean;
  autoWatchPollMs?: number;
  autoWatchDebounceMs?: number;
  miniLayoutMode?: MiniLayoutMode;
  miniTileDensity?: MiniTileDensity;
  miniFixedCols?: number;
  miniPageMode?: MiniPageMode;
  miniPageSize?: number;
  miniVisibilityMode?: MiniVisibilityMode;
  miniHoverPreviewEnabled?: boolean;
  miniHoverPreviewDelayMs?: number;
  mainLayoutMode?: MainLayoutMode;
  mainTileDensity?: MainTileDensity;
  /** 传 null 恢复自适应列数。 */
  mainFixedCols?: number | null;
  miniWindowWidth?: number;
  miniWindowHeight?: number;
  miniVisibleSmartViews?: string[];
  miniHiddenCategoryIds?: number[];
  miniShowTagsBar?: boolean;
}

export interface HotkeyConflictPayload {
  hotkey: string;
  message: string;
}

export interface UseStickerResult {
  clipboardMode: string;
  autoPasted: boolean;
  /** 失败降级时后端返回的通知文案，原样展示给用户。 */
  warning?: string;
}

export function getMiniBootstrap(): Promise<MiniBootstrap> {
  return invoke<MiniBootstrap>("get_mini_bootstrap");
}

export function updateMiniSettings(patch: MiniSettingsPatch): Promise<MiniBootstrap> {
  return invoke<MiniBootstrap>("update_mini_settings", { patch });
}

/** 只扫描已启用（enabled）的 QQ 来源；后台执行，不打开管理窗口。 */
export function syncEnabledQqSources(): Promise<AutoSyncOutcome> {
  return invoke<AutoSyncOutcome>("sync_enabled_qq_sources");
}

export function toggleMiniPin(pinned: boolean): Promise<void> {
  return invoke<void>("toggle_mini_pin", { pinned });
}

/** 不传 autoPaste：始终尊重数据库中的用户设置。 */
export function useSticker(id: number): Promise<UseStickerResult> {
  return invoke<UseStickerResult>("use_sticker", { id });
}

/** 迷你窗淘金池：按池条目 id 直接投递缓存原图（只读，不入库、不改池状态）。 */
export function usePoolItem(id: number): Promise<UseStickerResult> {
  return invoke<UseStickerResult>("use_pool_item", { id });
}

export function showMainWindow(): Promise<void> {
  return invoke<void>("show_main_window");
}

/** SW_SHOWNOACTIVATE 后 WebView 自己不会收到 blur，由后端低频检查真实前台窗口；返回 true 表示已收起。 */
export function checkMiniBlurHide(): Promise<boolean> {
  return invoke<boolean>("check_mini_blur_hide");
}

export function getBrowseState(scope: "mini" | "main"): Promise<string | null> {
  return invoke<string | null>("get_browse_state", { scope });
}

export function saveBrowseState(scope: "mini" | "main", raw: string): Promise<void> {
  return invoke<void>("save_browse_state", { scope, raw });
}
/** 应用迷你窗逻辑尺寸：后端夹取到逻辑范围与当前显示器工作区、立即 setSize，并同步落盘两键。 */
export function applyMiniWindowSize(width: number, height: number): Promise<MiniBootstrap> {
  return invoke<MiniBootstrap>("apply_mini_window_size", { width, height });
}

/** 前端直接隐藏原生窗口前 flush 400ms 防抖尺寸（后端 hide/关闭/退出路径也会 flush）。 */
export function flushMiniWindowSize(): Promise<void> {
  return invoke<void>("flush_mini_window_size");
}

/** 单调库版本：与 searchStickers 返回的 libraryRevision 对比，未变时不重复查库/解码。 */
export function getLibraryRevision(): Promise<string> {
  return invoke<string>("get_library_revision");
}
