import type { CategoryDto, QqCandidateDto, QqCandidateKind, SyncSourceDto } from "../types/models";

/** 未绑定来源/候选的稳定类别优先级（不改变 QQ 分桶规则本身）。 */
const QQ_KIND_PRIORITY: Record<QqCandidateKind, number> = {
  personal_original: 0,
  received_cache: 1,
  marketface: 2,
  chat_image: 3,
  manual: 4,
  personal_thumbnail: 5,
};

/** 只用于前后端同一路径的稳定匹配；不写回数据库、不参与来源去重。 */
export function normalizeSyncPath(path: string): string {
  return path.trim().replace(/\\/g, "/").replace(/\/+$/g, "").toLocaleLowerCase("en-US");
}

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function compareBoundOrder(
  a: { sortOrder: number; categoryId: number; sourceId: number; path: string },
  b: { sortOrder: number; categoryId: number; sourceId: number; path: string },
): number {
  return (
    a.sortOrder - b.sortOrder ||
    a.categoryId - b.categoryId ||
    a.sourceId - b.sourceId ||
    compareText(normalizeSyncPath(a.path), normalizeSyncPath(b.path)) ||
    compareText(a.path, b.path)
  );
}

/** 已绑定来源按目标分类 sort_order ASC（再按 id/path 决定并列）；未绑定排在后面，按类别优先级 + 路径。 */
export function sortSyncSources(sources: readonly SyncSourceDto[], categories: readonly CategoryDto[]): SyncSourceDto[] {
  const categoryOrder = new Map<number, number>();
  for (const category of categories) categoryOrder.set(category.id, category.sortOrder);
  const bound: { source: SyncSourceDto; sortOrder: number; categoryId: number; sourceId: number; path: string }[] = [];
  const unbound: SyncSourceDto[] = [];
  for (const source of sources) {
    const sortOrder = source.targetCategoryId == null ? undefined : categoryOrder.get(source.targetCategoryId);
    if (sortOrder !== undefined) {
      bound.push({ source, sortOrder, categoryId: source.targetCategoryId as number, sourceId: source.id, path: source.path });
    } else {
      unbound.push(source);
    }
  }
  bound.sort(compareBoundOrder);
  const boundIds = new Set(bound.map((entry) => entry.source.id));
  unbound.sort(
    (a, b) => (a.enabled === b.enabled ? 0 : a.enabled ? -1 : 1) ||
      compareText(normalizeSyncPath(a.path), normalizeSyncPath(b.path)) ||
      compareText(a.path, b.path) ||
      a.id - b.id,
  );
  return [...bound.map((entry) => entry.source), ...unbound.filter((source) => !boundIds.has(source.id))];
}

/**
 * 探测候选的稳定顺序：路径已登记绑定且目标分类存在时，按该分类 sort_order ASC；
 * 其余按类别优先级 + 规范化路径 + 原始路径（最后用原顺序兜底，避免完全相同路径抖动）。
 * 不修改传入数组，也不改变任何候选的分桶/去重规则。
 */
export function sortQqCandidates(
  candidates: readonly QqCandidateDto[],
  categories: readonly CategoryDto[],
  sources: readonly SyncSourceDto[] = [],
): QqCandidateDto[] {
  const categoryOrder = new Map<number, number>();
  const categoryIds = new Map<number, number>();
  for (const category of categories) {
    categoryOrder.set(category.id, category.sortOrder);
    categoryIds.set(category.id, category.id);
  }
  const bindingByPath = new Map<string, { sortOrder: number; categoryId: number }>();
  for (const source of sources) {
    if (source.sourceType !== "qq_scan" || source.targetCategoryId == null) continue;
    const sortOrder = categoryOrder.get(source.targetCategoryId);
    if (sortOrder === undefined) continue;
    const key = normalizeSyncPath(source.path);
    const previous = bindingByPath.get(key);
    if (!previous || sortOrder < previous.sortOrder || (sortOrder === previous.sortOrder && source.targetCategoryId < previous.categoryId)) {
      bindingByPath.set(key, { sortOrder, categoryId: source.targetCategoryId });
    }
  }
  const decorated = candidates.map((candidate, originalIndex) => {
    const binding = bindingByPath.get(normalizeSyncPath(candidate.path));
    return { candidate, originalIndex, binding, normalizedPath: normalizeSyncPath(candidate.path) };
  });
  decorated.sort((a, b) => {
    if (a.binding && b.binding) {
      return a.binding.sortOrder - b.binding.sortOrder || a.binding.categoryId - b.binding.categoryId ||
        compareText(a.normalizedPath, b.normalizedPath) || compareText(a.candidate.path, b.candidate.path) || a.originalIndex - b.originalIndex;
    }
    if (a.binding || b.binding) return a.binding ? -1 : 1;
    return (QQ_KIND_PRIORITY[a.candidate.categoryKind] ?? 99) - (QQ_KIND_PRIORITY[b.candidate.categoryKind] ?? 99) ||
      compareText(a.normalizedPath, b.normalizedPath) || compareText(a.candidate.path, b.candidate.path) || a.originalIndex - b.originalIndex;
  });
  return decorated.map((entry) => entry.candidate);
}
