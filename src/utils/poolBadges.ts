/**
 * QQ 淘金池悬浮角标的纯状态规则。
 *
 * ❤️ 只表达主库收藏（stickers.is_favorite）；⭐ 只表达「当前顶栏默认收入分类」的归属。
 * 两者互不推导：分类名称里的 ⭐ / ❤️ 只是装饰图标，不参与这里的任何判断。
 * ⭐ 的归属是多对多集合，切换顶栏目标只改变「用哪一项来点亮」，不会改动任何数据。
 */
export interface PoolBadgeState {
  promotedInLibrary: boolean;
  promotedIsFavorite?: boolean;
  promotedCategoryIds?: readonly number[] | null;
}

export interface PoolCategoryRef {
  id: number;
  name: string;
}

/** 顶栏下拉框允许的目标：null = 不指定分类（仅收入主库）；其余必须是当前真实存在的分类。 */
export function normalizePoolTargetCategory(current: number | null | undefined, categories: readonly { id: number }[]): number | null {
  if (current === null || current === undefined) return null;
  if (!Number.isSafeInteger(current)) return null;
  return categories.some((category) => category.id === current) ? current : null;
}

/** 解析下拉框的原始 value：空串、非法值或已不存在的分类一律安全回退为不指定分类。 */
export function parsePoolTargetCategoryValue(raw: string | null | undefined, categories: readonly { id: number }[]): number | null {
  if (raw === null || raw === undefined || raw.trim() === "") return null;
  const value = Number(raw);
  if (!Number.isSafeInteger(value)) return null;
  return categories.some((category) => category.id === value) ? value : null;
}

/** ❤️ 是否点亮：必须已收入主库且主库收藏为真；与任何分类归属、分类名称无关。 */
export function isPoolFavoriteLit(item: PoolBadgeState): boolean {
  return item.promotedInLibrary === true && item.promotedIsFavorite === true;
}

/**
 * ⭐ 是否点亮：
 * - 未收入主库 → 永不明亮；
 * - 不指定分类 → 已在主库即点亮（点击只负责收入主库）；
 * - 指定分类 → 仅当该图已收入主库且属于「这个」分类时点亮，其它分类已收不会误亮。
 */
export function isPoolTargetLit(item: PoolBadgeState, targetCategoryId: number | null): boolean {
  if (item.promotedInLibrary !== true) return false;
  if (targetCategoryId === null) return true;
  return Array.isArray(item.promotedCategoryIds) && item.promotedCategoryIds.includes(targetCategoryId);
}

/** ❤️ 点击后的目标状态：未收藏→收藏；已收藏→取消（取消只熄收藏，不删图、不改分类）。 */
export function poolFavoriteNextState(items: readonly PoolBadgeState[]): boolean {
  // 批量：只有选中项「全部已收藏」才统一取消；空选/混合/全未收藏时点击都是点亮。
  return !(items.length > 0 && items.every((item) => isPoolFavoriteLit(item)));
}

/** ⭐ 点击后的目标状态：不指定分类时永远是「确保在主库」；指定分类时按全部选中项的当前亮暗取反。 */
export function poolTargetNextState(items: readonly PoolBadgeState[], targetCategoryId: number | null): boolean {
  if (targetCategoryId === null) return true;
  return !(items.length > 0 && items.every((item) => isPoolTargetLit(item, targetCategoryId)));
}

/** 检查器里的「所属分类」文字：未入库 / 分类名按顶栏分类顺序用顿号连接 / 已入库但无归属为「无分类」。 */
export function poolPromotedCategoryText(item: PoolBadgeState, categories: readonly PoolCategoryRef[]): string {
  if (item.promotedInLibrary !== true) return "未收入主库";
  const ids = Array.isArray(item.promotedCategoryIds) ? item.promotedCategoryIds : [];
  const names = categories.filter((category) => ids.includes(category.id)).map((category) => category.name);
  return names.length > 0 ? names.join("、") : "无分类";
}
