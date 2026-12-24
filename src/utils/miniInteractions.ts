/** 迷你窗长按排序与图片拖放的纯逻辑：点击、计时器和 DOM 操作留在 MiniView 内。 */

/** 短按松手一定早于该阈值；到点仍保持按下才进入拖动。 */
export const MINI_LONG_PRESS_MS = 420;
/** 长按前手指/鼠标的轻微抖动容差，超过则视为滚动手势，不进入拖动。 */
export const MINI_PRESS_MOVE_TOLERANCE_PX = 7;
/** 拖动松手后的合成 click 也会被拦截；稍后再释放抑制，避免误收窗。 */
export const MINI_DRAG_CLICK_GUARD_MS = 320;
/** 图片拖放完成/取消后至少保持迷你窗不自动收起，避免异步归类落地时把窗口藏起来。 */
export const MINI_DROP_KEEP_OPEN_MS = 3000;

export type MiniId = string | number;

export interface MiniPoint { x: number; y: number }

export function isPrimaryPress(button: number, isPrimary: boolean | undefined): boolean {
  return button === 0 && isPrimary !== false;
}

export function moveExceedsTolerance(dx: number, dy: number, tolerance = MINI_PRESS_MOVE_TOLERANCE_PX): boolean {
  return dx * dx + dy * dy > tolerance * tolerance;
}

/** pending 阶段的移动不累积为拖动；只有计时器触发的 hold 才能进入 dragging。 */
export type MiniPressPhase = "pending" | "dragging" | "clicked" | "dropped" | "cancelled";
export type MiniPressEvent =
  | { type: "move"; x: number; y: number }
  | { type: "hold" }
  | { type: "release" }
  | { type: "cancel" };
export interface MiniPressState { phase: MiniPressPhase; startX: number; startY: number; x: number; y: number }

export function beginMiniPress(x: number, y: number): MiniPressState {
  return { phase: "pending", startX: x, startY: y, x, y };
}

export function reduceMiniPress(
  state: MiniPressState,
  event: MiniPressEvent,
  tolerance = MINI_PRESS_MOVE_TOLERANCE_PX,
): MiniPressState {
  if (state.phase === "cancelled" || state.phase === "clicked" || state.phase === "dropped") return state;
  if (event.type === "cancel") return { ...state, phase: "cancelled" };
  if (event.type === "hold") return state.phase === "pending" ? { ...state, phase: "dragging" } : state;
  if (event.type === "move") {
    if (state.phase === "pending" && moveExceedsTolerance(event.x - state.startX, event.y - state.startY, tolerance)) {
      return { ...state, phase: "cancelled" };
    }
    return state.phase === "dragging" ? { ...state, x: event.x, y: event.y } : state;
  }
  // release：计时器未到时是普通短按；已进入 dragging 才是放置，绝不反过来触发点击。
  return { ...state, phase: state.phase === "dragging" ? "dropped" : "clicked" };
}

/** 长按排序只移动可见项；隐藏项留在原位（完整的隐藏槽位不变）。 */
export function reorderVisibleIds<T extends MiniId>(
  allIds: readonly T[],
  visibleIds: readonly T[],
  sourceId: T,
  targetId: T,
  placeAfter: boolean,
): T[] {
  const result = [...allIds];
  if (sourceId === targetId) return result;
  if (!visibleIds.includes(sourceId) || !visibleIds.includes(targetId)) return result;
  const nextVisible = [...visibleIds];
  const from = nextVisible.indexOf(sourceId);
  nextVisible.splice(from, 1);
  const targetIndex = nextVisible.indexOf(targetId);
  if (targetIndex < 0) return result;
  nextVisible.splice(targetIndex + (placeAfter ? 1 : 0), 0, sourceId);
  if (nextVisible.every((id, i) => id === visibleIds[i])) return result;
  let cursor = 0;
  for (let i = 0; i < result.length; i++) {
    if (visibleIds.includes(result[i])) result[i] = nextVisible[cursor++];
  }
  return result;
}

export interface MiniSortRect { id: MiniId; left: number; right: number }
export interface MiniSortTarget<T extends MiniId = MiniId> { targetId: T; placeAfter: boolean }

/** 按其余项的中点判断插入位置；source 自己的宽窄不会吞掉邻项的可放置区域。 */
export function resolveSortTarget<T extends MiniId>(items: readonly MiniSortRect[], pointerX: number, sourceId: T): MiniSortTarget<T> | null {
  const others = items.filter((item) => item.id !== sourceId);
  if (others.length === 0) return null;
  let chosen = { targetId: others[0].id as T, placeAfter: true };
  if (pointerX <= others[0].left + (others[0].right - others[0].left) / 2) {
    return { targetId: others[0].id as T, placeAfter: false };
  }
  for (let i = 1; i < others.length; i++) {
    const midpoint = others[i].left + (others[i].right - others[i].left) / 2;
    if (pointerX < midpoint) break;
    chosen = { targetId: others[i].id as T, placeAfter: true };
  }
  return chosen;
}

export type MiniDropKind = "category" | "favorite" | "tag" | "forbidden";
export type MiniDropOrigin = "library" | "pool";
export interface MiniDropTarget { kind: MiniDropKind; id: number | null; label: string }
export interface MiniDropMembership { categoryIds?: readonly number[]; isFavorite?: boolean; tagIds?: readonly number[] }
export type MiniDropAction = "assign-category" | "favorite" | "add-tag" | "already" | "forbidden" | "cancel";
export interface MiniDropPlan { action: MiniDropAction; canDrop: boolean; hint: string; successHint: string }

/** 只读取 data-drop-*；任何未知键（含将来新增的智能视图）默认拒绝。 */
export function parseMiniDropTarget(kind: string | null | undefined, rawId: string | null | undefined, rawLabel: string | null | undefined): MiniDropTarget | null {
  if (!kind) return null;
  const label = (rawLabel ?? "").trim() || (kind === "favorite" ? "收藏" : "未命名");
  if (kind === "forbidden") return { kind, id: null, label };
  if (kind === "favorite") return { kind, id: null, label };
  if (kind === "category" || kind === "tag") {
    if (!rawId || !/^\d+$/.test(rawId)) return { kind: "forbidden", id: null, label };
    const id = Number(rawId);
    if (!Number.isSafeInteger(id) || id <= 0) return { kind: "forbidden", id: null, label };
    return { kind, id, label };
  }
  return { kind: "forbidden", id: null, label };
}

export function planMiniImageDrop(origin: MiniDropOrigin, target: MiniDropTarget | null, membership: MiniDropMembership = {}): MiniDropPlan {
  if (!target) return { action: "cancel", canDrop: false, hint: "松手取消", successHint: "" };
  if (target.kind === "forbidden") return { action: "forbidden", canDrop: false, hint: `不能放入「${target.label}」`, successHint: "" };
  const already = target.kind === "category"
    ? membership.categoryIds?.includes(target.id as number) === true
    : target.kind === "favorite"
      ? membership.isFavorite === true
      : membership.tagIds?.includes(target.id as number) === true;
  const successHint = target.kind === "category"
    ? `已加入「${target.label}」`
    : target.kind === "favorite"
      ? "已收藏"
      : `已打上「${target.label}」`;
  if (already) return { action: "already", canDrop: true, hint: `已在「${target.label}」中`, successHint };
  const action: MiniDropAction = target.kind === "category" ? "assign-category" : target.kind === "favorite" ? "favorite" : "add-tag";
  // origin 明确由调用方校验；入池/入库只是同一命中动作的不同后端路径。
  void origin;
  return { action, canDrop: true, hint: `松手放入「${target.label}」`, successHint };
}
