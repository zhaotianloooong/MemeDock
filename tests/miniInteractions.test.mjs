import test from "node:test";
import assert from "node:assert/strict";
import {
  MINI_DRAG_CLICK_GUARD_MS,
  MINI_DROP_KEEP_OPEN_MS,
  MINI_LONG_PRESS_MS,
  MINI_PRESS_MOVE_TOLERANCE_PX,
  beginMiniPress,
  isPrimaryPress,
  moveExceedsTolerance,
  parseMiniDropTarget,
  planMiniImageDrop,
  reduceMiniPress,
  reorderVisibleIds,
  resolveSortTarget,
} from "../src/utils/miniInteractions.ts";

test("手势阈值：长按 420ms 才升级、容差 7px、松手防误点 320ms、拖放收尾保窗 3000ms", () => {
  assert.equal(MINI_LONG_PRESS_MS, 420);
  assert.equal(MINI_PRESS_MOVE_TOLERANCE_PX, 7);
  assert.equal(MINI_DRAG_CLICK_GUARD_MS, 320);
  assert.equal(MINI_DROP_KEEP_OPEN_MS, 3000);
  assert.ok(MINI_LONG_PRESS_MS > MINI_DRAG_CLICK_GUARD_MS, "长按是独立计时器，不能由短按防抖触发");
  assert.ok(MINI_DROP_KEEP_OPEN_MS > MINI_DRAG_CLICK_GUARD_MS, "异步归类结束后仍要覆盖 click 防误触时段");
  assert.equal(isPrimaryPress(0, true), true);
  assert.equal(isPrimaryPress(0, undefined), true, "部分 WebView 不传 isPrimary 时按主键处理");
  assert.equal(isPrimaryPress(0, false), false, "多指时的次要接触不能起手");
  assert.equal(isPrimaryPress(1, true), false);
  assert.equal(isPrimaryPress(2, true), false);
  assert.equal(moveExceedsTolerance(7, 0), false, "等于容差仍可继续长按");
  assert.equal(moveExceedsTolerance(0, -7), false);
  assert.equal(moveExceedsTolerance(4, 4), false, "欧氏距离 sqrt(32) < 7");
  assert.equal(moveExceedsTolerance(5, 5), true, "欧氏距离 sqrt(50) > 7，不是曼哈顿距离");
  assert.equal(moveExceedsTolerance(8, 0), true);
  assert.equal(moveExceedsTolerance(6, 8, 10), false, "恰好等于自定义容差不算超出");
  assert.equal(moveExceedsTolerance(6.01, 8, 10), true);
});

test("按压状态机：未达时长松手是 click；长按后才可拖动，拖动松手是 drop 且绝不回落为 click", () => {
  const initial = beginMiniPress(100, 200);
  assert.deepEqual(initial, { phase: "pending", startX: 100, startY: 200, x: 100, y: 200 });
  const wobble = reduceMiniPress(initial, { type: "move", x: 105, y: 204 });
  assert.equal(wobble.phase, "pending");
  assert.deepEqual(wobble, initial, "容差内抖动不累计位移，也不进入 dragging");
  const heldEarly = reduceMiniPress(wobble, { type: "hold" });
  assert.equal(heldEarly.phase, "dragging");
  assert.deepEqual({ ...heldEarly, phase: "pending" }, wobble, "hold 不清空或重置起点");
  const dragging = reduceMiniPress(heldEarly, { type: "move", x: 360, y: -40 });
  assert.deepEqual(dragging, { phase: "dragging", startX: 100, startY: 200, x: 360, y: -40 }, "进入拖动后不再受 7px 容差拦截");
  assert.deepEqual(reduceMiniPress(dragging, { type: "hold" }), dragging, "重复 hold 不重置拖动坐标");
  const dropped = reduceMiniPress(dragging, { type: "release" });
  assert.equal(dropped.phase, "dropped");
  assert.equal(reduceMiniPress(dragging, { type: "release" }).phase, "dropped", "拖动松手绝不返回 clicked");
  assert.equal(reduceMiniPress(dropped, { type: "release" }).phase, "dropped", "结束态幂等");
  assert.equal(reduceMiniPress(dropped, { type: "hold" }).phase, "dropped");
  assert.equal(reduceMiniPress(dropped, { type: "cancel" }).phase, "dropped");
  const clicked = reduceMiniPress(wobble, { type: "release" });
  assert.equal(clicked.phase, "clicked", "未 hold 就松手才是正常短按");
  assert.equal(reduceMiniPress(clicked, { type: "hold" }).phase, "clicked", "松手后的迟到计时器不能把点击升级为拖动");
  assert.equal(reduceMiniPress(clicked, { type: "move", x: 999, y: 999 }).phase, "clicked");
  assert.equal(reduceMiniPress(clicked, { type: "cancel" }).phase, "clicked");
});

test("按压状态机：手指/鼠标稍移出容差取消，不抢原生短按；显式 cancel 在拖动中也安全终止", () => {
  const pending = beginMiniPress(50, 60);
  const outside = reduceMiniPress(pending, { type: "move", x: 56, y: 65 });
  assert.equal(outside.phase, "cancelled");
  assert.equal(reduceMiniPress(pending, { type: "move", x: 56, y: 65 }).phase, "cancelled");
  assert.equal(reduceMiniPress(outside, { type: "hold" }).phase, "cancelled");
  assert.equal(reduceMiniPress(outside, { type: "release" }).phase, "cancelled", "已取消的按压松手不触发点击也不投放");
  assert.equal(reduceMiniPress(outside, { type: "cancel" }).phase, "cancelled");
  const dragging = reduceMiniPress(pending, { type: "hold" });
  assert.equal(dragging.phase, "dragging");
  assert.equal(reduceMiniPress(dragging, { type: "cancel" }).phase, "cancelled");
  assert.equal(reduceMiniPress(pending, { type: "cancel" }).phase, "cancelled");
  const custom = beginMiniPress(10, 10);
  assert.equal(reduceMiniPress(custom, { type: "move", x: 16, y: 18 }, 10).phase, "pending");
  assert.equal(reduceMiniPress(custom, { type: "move", x: 16.01, y: 18 }, 10).phase, "cancelled");
});

test("分类/标签排序：向前、向后、相邻项之间拖动都只改可见项顺序", () => {
  const all = [1, 2, 3, 4];
  assert.deepEqual(reorderVisibleIds(all, all, 1, 3, true), [2, 3, 1, 4], "1 拖到 3 后面");
  assert.deepEqual(reorderVisibleIds(all, all, 4, 2, false), [1, 4, 2, 3], "4 拖到 2 前面");
  assert.deepEqual(reorderVisibleIds(all, all, 4, 1, false), [4, 1, 2, 3]);
  assert.deepEqual(reorderVisibleIds(all, all, 2, 4, true), [1, 3, 4, 2]);
  assert.deepEqual(reorderVisibleIds(all, all, 2, 3, true), [1, 3, 2, 4], "相邻项也可换位");
  assert.deepEqual(reorderVisibleIds(all, all, 3, 2, true), all, "已在目标后面是 no-op");
  assert.deepEqual(reorderVisibleIds(all, all, 2, 3, false), all, "已在目标前面是 no-op");
  assert.deepEqual(all, [1, 2, 3, 4], "绝不原地修改入参");
  assert.deepEqual(reorderVisibleIds(["a", "b", "c"], ["a", "b", "c"], "c", "a", true), ["a", "c", "b"], "数字/字符串 id 通用");
  const copy = reorderVisibleIds(all, all, 2, 2, false);
  assert.deepEqual(copy, all);
  assert.notEqual(copy, all, "总是返回新数组，便于响应式更新");
});

test("隐藏智能视图/自定义分类时：排序只重排可见项，隐藏槽位原位不回填、不丢项", () => {
  const all = [1, 2, 3, 4, 5, 6];
  const visible = [1, 3, 5];
  assert.deepEqual(reorderVisibleIds(all, visible, 1, 5, true), [3, 2, 5, 4, 1, 6], "可见首项拖到可见末项后，隐藏的 2/4/6 仍占原槽");
  assert.deepEqual(reorderVisibleIds(all, visible, 5, 1, false), [5, 2, 1, 4, 3, 6]);
  assert.deepEqual(reorderVisibleIds(all, visible, 3, 5, false), [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(reorderVisibleIds(all, visible, 2, 5, true), all, "隐藏项不能被当作拖动来源");
  assert.deepEqual(reorderVisibleIds(all, visible, 1, 6, false), all, "隐藏项不能作为落点");
  assert.deepEqual(reorderVisibleIds(all, visible, 1, 99, true), all, "未知目标不改顺序");
  assert.deepEqual(all, [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(visible, [1, 3, 5]);
  assert.deepEqual(reorderVisibleIds([8], [8], 8, 8, true), [8], "仅一个可见项也安全");
  assert.deepEqual(reorderVisibleIds([], [], 1, 2, true), []);
});

test("排序落点按其余项的中点判定前后，不受被拖项自身宽度影响", () => {
  const rects = [
    { id: 1, left: 0, right: 40 },
    { id: 2, left: 46, right: 86 },
    { id: 3, left: 92, right: 132 },
  ];
  assert.deepEqual(resolveSortTarget(rects, -10, 2), { targetId: 1, placeAfter: false });
  assert.deepEqual(resolveSortTarget(rects, 20, 2), { targetId: 1, placeAfter: false }, "中点之前插在目标前");
  assert.deepEqual(resolveSortTarget(rects, 20.01, 2), { targetId: 1, placeAfter: true });
  assert.deepEqual(resolveSortTarget(rects, 66, 2), { targetId: 1, placeAfter: true }, "自身原槽不产生落点");
  assert.deepEqual(resolveSortTarget(rects, 112, 2), { targetId: 3, placeAfter: true }, "超过最后一个剩余项中点插在其后");
  assert.deepEqual(resolveSortTarget(rects, 999, 2), { targetId: 3, placeAfter: true });
  assert.deepEqual(resolveSortTarget(rects, 66, 1), { targetId: 2, placeAfter: false }, "相邻项中点 66 之前是插在前面");
  assert.deepEqual(resolveSortTarget(rects, 66.01, 1), { targetId: 2, placeAfter: true });
  assert.deepEqual(resolveSortTarget(rects, 69, 1), { targetId: 2, placeAfter: true });
  assert.deepEqual(resolveSortTarget([{ id: 1, left: 10, right: 50 }], 999, 1), null, "只有一个项无需排序");
  assert.deepEqual(resolveSortTarget([], 10, 1), null);
  const wideSource = [
    { id: 1, left: 0, right: 30 },
    { id: 2, left: 300, right: 500 },
    { id: 3, left: 510, right: 550 },
  ];
  assert.deepEqual(resolveSortTarget(wideSource, 310, 2), { targetId: 1, placeAfter: true }, "指针在宽源项自己的旧范围内仍按邻项中点解析");
  assert.deepEqual(resolveSortTarget(wideSource, 529.99, 2), { targetId: 1, placeAfter: true }, "落在 1 与 3 之间的空档归为紧跟 1，不会被宽源项吞掉");
  assert.deepEqual(resolveSortTarget(wideSource, 530, 2), { targetId: 3, placeAfter: true }, "到达 3 的中点后紧跟 3");
});

test("拖放目标识别：只接受真实分类/标签和收藏，其余一律不可投；不信任坏 id/未知类型", () => {
  assert.equal(parseMiniDropTarget(null, "1", "常用"), null);
  assert.equal(parseMiniDropTarget("", "1", "常用"), null);
  assert.equal(parseMiniDropTarget(undefined, undefined, undefined), null);
  assert.deepEqual(parseMiniDropTarget("category", "12", " 工作 "), { kind: "category", id: 12, label: "工作" });
  assert.deepEqual(parseMiniDropTarget("tag", "3", "摸鱼"), { kind: "tag", id: 3, label: "摸鱼" });
  assert.deepEqual(parseMiniDropTarget("favorite", "999", "  收藏 "), { kind: "favorite", id: null, label: "收藏" }, "收藏是智能视图，不接受伪造 id");
  assert.deepEqual(parseMiniDropTarget("forbidden", "5", "QQ 淘金池"), { kind: "forbidden", id: null, label: "QQ 淘金池" });
  for (const label of ["QQ 淘金池", "常用", "最近", "全部", "回收站"]) {
    const target = parseMiniDropTarget("forbidden", null, label);
    assert.deepEqual(target, { kind: "forbidden", id: null, label }, "不可接收目标保留名称仅用于禁止态提示：" + label);
  }
  for (const rawId of [null, undefined, "", "0", "-1", "1.5", "12abc", " 12 ", "0x10", "9007199254740992"]) {
    for (const kind of ["category", "tag"]) {
      const target = parseMiniDropTarget(kind, rawId, "危险目标");
      assert.deepEqual(target, { kind: "forbidden", id: null, label: "危险目标" }, "坏 id 必须降级为禁止：" + kind + "/" + rawId);
    }
  }
  assert.deepEqual(parseMiniDropTarget("future-smart", "1", "   "), { kind: "forbidden", id: null, label: "未命名" }, "未登记的将来入口默认拒绝");
  assert.deepEqual(parseMiniDropTarget("favorite", null, null), { kind: "favorite", id: null, label: "收藏" });
  assert.deepEqual(parseMiniDropTarget("category", "4", ""), { kind: "category", id: 4, label: "未命名" });
});

test("图片拖放计划：收藏/分类/标签三类可接收目标，库内与池内共用同一判定", () => {
  const category = { kind: "category", id: 7, label: "工作" };
  const favorite = { kind: "favorite", id: null, label: "收藏" };
  const tag = { kind: "tag", id: 3, label: "摸鱼" };
  const membership = { categoryIds: [7, 8], isFavorite: false, tagIds: [3] };
  for (const origin of ["library", "pool"]) {
    assert.deepEqual(planMiniImageDrop(origin, category, { categoryIds: [8] }), {
      action: "assign-category", canDrop: true, hint: "松手放入「工作」", successHint: "已加入「工作」",
    });
    assert.deepEqual(planMiniImageDrop(origin, category, membership), {
      action: "already", canDrop: true, hint: "已在「工作」中", successHint: "已加入「工作」",
    });
    assert.deepEqual(planMiniImageDrop(origin, favorite, { isFavorite: false }), {
      action: "favorite", canDrop: true, hint: "松手放入「收藏」", successHint: "已收藏",
    });
    assert.deepEqual(planMiniImageDrop(origin, favorite, { isFavorite: true, categoryIds: [7] }), {
      action: "already", canDrop: true, hint: "已在「收藏」中", successHint: "已收藏",
    });
    assert.deepEqual(planMiniImageDrop(origin, tag, { tagIds: [4] }), {
      action: "add-tag", canDrop: true, hint: "松手放入「摸鱼」", successHint: "已打上「摸鱼」",
    });
    assert.deepEqual(planMiniImageDrop(origin, tag, membership), {
      action: "already", canDrop: true, hint: "已在「摸鱼」中", successHint: "已打上「摸鱼」",
    });
    assert.deepEqual(planMiniImageDrop(origin, category), {
      action: "assign-category", canDrop: true, hint: "松手放入「工作」", successHint: "已加入「工作」",
    }, "缺少归属字段按未归类处理，不误报已在其中");
    assert.deepEqual(planMiniImageDrop(origin, tag), { action: "add-tag", canDrop: true, hint: "松手放入「摸鱼」", successHint: "已打上「摸鱼」" });
  }
  assert.deepEqual(planMiniImageDrop("library", category, { categoryIds: [7], isFavorite: true }), {
    action: "already", canDrop: true, hint: "已在「工作」中", successHint: "已加入「工作」",
  });
  assert.deepEqual(planMiniImageDrop("pool", tag, { tagIds: [3], isFavorite: true }), {
    action: "already", canDrop: true, hint: "已在「摸鱼」中", successHint: "已打上「摸鱼」",
  });
  assert.equal(planMiniImageDrop("library", tag, { tagIds: [33] }).action, "add-tag", "不能按包含子串/id 前缀误判");
});

test("图片拖放计划：松手空白安全取消，淘金池/常用/最近/全部等不可接收目标恒拒绝", () => {
  for (const origin of ["library", "pool"]) {
    assert.deepEqual(planMiniImageDrop(origin, null, { categoryIds: [1], isFavorite: true, tagIds: [1] }), {
      action: "cancel", canDrop: false, hint: "松手取消", successHint: "",
    });
    for (const label of ["QQ 淘金池", "常用", "最近", "全部", "回收站"]) {
      const target = parseMiniDropTarget("forbidden", null, label);
      assert.deepEqual(planMiniImageDrop(origin, target, { categoryIds: [1], isFavorite: true, tagIds: [1] }), {
        action: "forbidden", canDrop: false, hint: "不能放入「" + label + "」", successHint: "",
      }, "禁止目标不因图片当前归属、来源或其它可投目标而改变：" + label);
    }
    const malformed = parseMiniDropTarget("category", "not-an-id", "坏目标");
    assert.equal(malformed.kind, "forbidden");
    assert.deepEqual(planMiniImageDrop(origin, malformed), { action: "forbidden", canDrop: false, hint: "不能放入「坏目标」", successHint: "" });
  }
});
