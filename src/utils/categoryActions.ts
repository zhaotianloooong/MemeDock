// 主窗口分类操作菜单的纯逻辑：v7 起不再有内置兜底/锁定分类，每条真实分类都可改名、改图标、排序与删除。
export interface CategoryActionSubject {
  id: number;
  count: number;
}

export interface CategoryActionCapabilities {
  canEdit: boolean;
  canChangeIcon: boolean;
  canReorder: boolean;
  canAcceptDrop: boolean;
  canDelete: boolean;
  fallbackProtected: boolean;
}

export function categoryActionCapabilities(category: CategoryActionSubject | null | undefined, busy = false): CategoryActionCapabilities {
  if (!category) {
    return {
      canEdit: false,
      canChangeIcon: false,
      canReorder: false,
      canAcceptDrop: false,
      canDelete: false,
      fallbackProtected: false,
    };
  }
  // 保留字段名兼容旧组件，但不再因 id、名称或是否内置而锁定任何分类。
  const fallbackProtected = false;
  return {
    canEdit: !busy,
    canChangeIcon: !busy,
    canReorder: !busy,
    canAcceptDrop: !busy && category.count >= 0,
    canDelete: !busy,
    fallbackProtected,
  };
}

export interface FloatingMenuPoint {
  x: number;
  y: number;
}

/** 把固定定位的菜单收进视口，四周保留 margin；视口比菜单还小时优先保证左上角可见。 */
export function clampFloatingMenuPosition(
  anchorX: number,
  anchorY: number,
  menuWidth: number,
  menuHeight: number,
  viewportWidth: number,
  viewportHeight: number,
  margin = 8,
): FloatingMenuPoint {
  const safeMargin = Number.isFinite(margin) ? Math.max(0, margin) : 8;
  const width = Number.isFinite(menuWidth) ? Math.max(0, menuWidth) : 0;
  const height = Number.isFinite(menuHeight) ? Math.max(0, menuHeight) : 0;
  const viewWidth = Number.isFinite(viewportWidth) ? Math.max(0, viewportWidth) : 0;
  const viewHeight = Number.isFinite(viewportHeight) ? Math.max(0, viewportHeight) : 0;
  const x = Number.isFinite(anchorX) ? anchorX : safeMargin;
  const y = Number.isFinite(anchorY) ? anchorY : safeMargin;
  return {
    x: Math.round(Math.min(Math.max(x, safeMargin), Math.max(safeMargin, viewWidth - width - safeMargin))),
    y: Math.round(Math.min(Math.max(y, safeMargin), Math.max(safeMargin, viewHeight - height - safeMargin))),
  };
}
