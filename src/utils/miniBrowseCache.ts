/** 迷你窗已渲染页的复用判定（纯函数，便于单测）：只允许库版本、位置、筛选、模式与条数全部一致时跳过查库。 */
export interface MiniRenderedSnapshot {
  libraryRevision: string;
  smartView: string;
  categoryId: number | null;
  tagId?: number | null;
  query: string;
  page: number;
  pageSize: number;
  pageMode: string;
  itemCount: number;
  total: number;
}
export interface MiniRenderedLocation {
  smartView: string;
  categoryId: number | null;
  tagId?: number | null;
  query: string;
  page: number;
  pageSize: number;
  pageMode: string;
}
export function canReuseRenderedPage(
  snapshot: MiniRenderedSnapshot | null,
  dirty: boolean,
  currentLibraryRevision: string,
  location: MiniRenderedLocation,
  itemCount: number,
  total: number,
): boolean {
  if (!snapshot || dirty || !currentLibraryRevision) return false;
  return snapshot.libraryRevision === currentLibraryRevision
    && snapshot.smartView === location.smartView
    && snapshot.categoryId === location.categoryId
    && (snapshot.tagId ?? null) === (location.tagId ?? null)
    && snapshot.query === location.query.trim()
    && snapshot.page === location.page
    && snapshot.pageSize === location.pageSize
    && snapshot.pageMode === location.pageMode
    && snapshot.itemCount === itemCount
    && snapshot.total === total;
}
/** 冷启动/呼出引导位：只有 bootstrap 与 browse hydrate/恢复位置就绪后才允许第一次搜索。 */
export function browseRequestAllowed(input: { initialized: boolean; hydrated: boolean; restoring: boolean; disposed: boolean }): boolean {
  return input.initialized && input.hydrated && !input.restoring && !input.disposed;
}
