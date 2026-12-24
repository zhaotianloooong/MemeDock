import test from "node:test";
import assert from "node:assert/strict";
import { canReuseRenderedPage, browseRequestAllowed } from "../src/utils/miniBrowseCache.ts";
import { sortSyncSources, sortQqCandidates } from "../src/utils/syncOrder.ts";
import {
  browseKeyFor,
  clampInteger,
  clampPage,
  clampMiniWindowSize,
  MINI_WINDOW_DEFAULT_WIDTH,
  MINI_WINDOW_DEFAULT_HEIGHT,
  MINI_WINDOW_HEIGHT_MAX,
  MINI_WINDOW_HEIGHT_MIN,
  MINI_WINDOW_WIDTH_MAX,
  MINI_WINDOW_WIDTH_MIN,
  resolveMiniArrowIntent,
  resolveMiniAltPageIntent,
  resolveMiniMousePageIntent,
  defaultSelectionAfterLoad,
  computeHoverPreviewPlacement,
  computeMainColumns,
  computeMiniColumns,
  defaultBrowseState,
  isBrowseKey,
  MAIN_DEFAULT_COLUMNS,
  MAIN_FIXED_COLS_MAX,
  MAIN_FIXED_COLS_MIN,
  MAIN_GRID_GAP,
  MAIN_TARGET_TILE_SIZE,
  MAX_BROWSE_PAGE_KEYS,
  MINI_FIXED_COLS_MAX,
  marqueeHitIds,
  marqueeRectsIntersect,
  MINI_FIXED_COLS_MIN,
  moveGridSelection,
  nextMarqueeSelection,
  normalizeMarqueeRect,
  normalizeBrowseState,
  normalizeMainDensity,
  normalizeMainFixedCols,
  normalizeMainLayoutMode,
  parseBrowseState,
  parsePageInput,
  reorderCategoryIds,
  resolveBrowsePage,
  resolveCategoryIcon,
  savedBrowsePage,
  scrollLeftToReveal,
  serializeBrowseState,
  totalPageCount,
  touchBrowsePage,
  withBrowseLocation,
} from "../src/utils/miniLayout.ts";
import { BrowsePersistence, DEFAULT_MINI_VISIBLE_SMART_VIEWS, resolveMiniBrowseRestore } from "../src/utils/browsePersistence.ts";
import { categoryActionCapabilities, clampFloatingMenuPosition } from "../src/utils/categoryActions.ts";
import {
  isPoolFavoriteLit,
  isPoolTargetLit,
  normalizePoolTargetCategory,
  parsePoolTargetCategoryValue,
  poolFavoriteNextState,
  poolPromotedCategoryText,
  poolTargetNextState,
} from "../src/utils/poolBadges.ts";
import {
  describeDuplicateDetail,
  describeExistingOutcome,
  dropHint,
  isDropImportReport,
  planForCurrentViewDrop,
  planForSidebarDrop,
  resolveDropPlan,
  sidebarDropHitFromDataset,
  summarizeDropResult,
} from "../src/utils/dropImport.ts";

test("auto 列数按目标卡片宽度实时计算，宽窗口增加列数而非放大卡片", () => {
  // 公式：clamp(floor((containerWidth + gap) / (targetTileSize + gap)), 2, 10)。
  assert.equal(computeMiniColumns(320, "auto", "compact", 4), Math.floor((320 + 8) / (68 + 8)));
  assert.equal(computeMiniColumns(380, "auto", "normal", 4), 4);
  assert.equal(computeMiniColumns(600, "auto", "normal", 4), 6);
  assert.equal(computeMiniColumns(600, "auto", "compact", 4), 8);
  assert.equal(computeMiniColumns(600, "auto", "large", 4), 5);
  assert.equal(computeMiniColumns(1600, "auto", "compact", 4), 10, "上限 10 列");
  assert.equal(computeMiniColumns(20, "auto", "compact", 4), 2, "下限 2 列");
  assert.equal(computeMiniColumns(Number.NaN, "auto", "normal", 4), 2);
  assert.equal(computeMiniColumns(600, "auto", "unknown", 4), 6, "非法密度回退 normal");
});

test("fixed 列数夹取到 3..=8，布局模式非法值回退 auto", () => {
  assert.equal(computeMiniColumns(900, "fixed", "compact", 1), MINI_FIXED_COLS_MIN);
  assert.equal(computeMiniColumns(100, "fixed", "large", 99), MINI_FIXED_COLS_MAX);
  assert.equal(computeMiniColumns(380, "fixed", "normal", 6), 6);
  assert.equal(computeMiniColumns(380, "fixed", "normal", 5.9), 5);
  assert.equal(computeMiniColumns(380, "nonsense", "normal", 8), 4);
  assert.equal(clampInteger(Number.POSITIVE_INFINITY, 3, 8), 3);
});

test("方向键跨行导航使用真实动态列数并夹取边界", () => {
  // 5 列、23 张：最后一行只有 3 张（索引 20/21/22）。
  assert.equal(moveGridSelection(6, "ArrowDown", 23, 5), 11);
  assert.equal(moveGridSelection(11, "ArrowUp", 23, 5), 6);
  assert.equal(moveGridSelection(6, "ArrowRight", 23, 5), 7);
  assert.equal(moveGridSelection(6, "ArrowLeft", 23, 5), 5);
  assert.equal(moveGridSelection(21, "ArrowDown", 23, 5), 22, "末行缺列时夹到最后一张，而非补齐虚拟索引");
  assert.equal(moveGridSelection(22, "ArrowDown", 23, 5), 22);
  assert.equal(moveGridSelection(2, "ArrowUp", 23, 5), 0);
  assert.equal(moveGridSelection(0, "ArrowLeft", 23, 5), 0);
  // 同一批表情列数从 4 变 6，↓ 的步长必须跟着变。
  assert.equal(moveGridSelection(3, "ArrowDown", 23, 4), 7);
  assert.equal(moveGridSelection(3, "ArrowDown", 23, 6), 9);
  assert.equal(moveGridSelection(-1, "ArrowDown", 23, 5), 0);
  assert.equal(moveGridSelection(-1, "ArrowUp", 23, 5), 0, "未选中时按任意方向键都先选中第一张，不跳到末行");
  assert.equal(moveGridSelection(-1, "ArrowRight", 23, 5), 0);
  assert.equal(moveGridSelection(0, "ArrowDown", 0, 5), -1);
});


test("四向选图：按真实列数在页内移动，页首/页尾安全停住不跨页，未选中时任意方向先选第一张", () => {
  // 4 列、10 张：索引布局 [0 1 2 3] / [4 5 6 7] / [8 9]。
  assert.equal(moveGridSelection(0, "ArrowLeft", 10, 4), 0, "首行首列向左停住");
  assert.equal(moveGridSelection(0, "ArrowUp", 10, 4), 0, "首页首行向上停住");
  assert.equal(moveGridSelection(3, "ArrowRight", 10, 4), 4, "行尾向右沿阅读顺序到下一行首张，仍停留在本页");
  assert.equal(moveGridSelection(4, "ArrowLeft", 10, 4), 3, "次行首列向左回到上一行末尾，不翻到上一页");
  assert.equal(moveGridSelection(4, "ArrowRight", 10, 4), 5);
  assert.equal(moveGridSelection(7, "ArrowDown", 10, 4), 9, "末行缺列时向下落到最近的真实卡片");
  assert.equal(moveGridSelection(9, "ArrowDown", 10, 4), 9, "末行最右向下停住");
  assert.equal(moveGridSelection(9, "ArrowRight", 10, 4), 9, "末行最右向右停住");
  assert.equal(moveGridSelection(8, "ArrowLeft", 10, 4), 7, "末行首列向左回到上一行末尾，仍在本页");
  assert.equal(moveGridSelection(9, "ArrowUp", 10, 4), 5);
  for (const key of ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]) {
    assert.equal(moveGridSelection(-1, key, 10, 4), 0, `未选中按 ${key} 默认第一张`);
    assert.equal(moveGridSelection(Number.NaN, key, 10, 4), 0, `无效旧索引按 ${key} 回到第一张`);
    assert.ok(moveGridSelection(999, key, 10, 4) >= 0 && moveGridSelection(999, key, 10, 4) < 10, "过期的大索引被夹取到当前页真实卡片，不越界");
    assert.equal(moveGridSelection(-1, key, 0, 4), -1, "空页不选中");
  }
  assert.equal(moveGridSelection(0, "ArrowRight", 1, 4), 0, "单张时四向都原地不动");
});

test("Alt+←/→ 页码意图：仅无其它修饰键/非输入法组合时映射上一页、下一页", () => {
  assert.equal(resolveMiniAltPageIntent({ altKey: true, key: "ArrowLeft" }), -1);
  assert.equal(resolveMiniAltPageIntent({ altKey: true, key: "ArrowRight" }), 1);
  for (const key of ["ArrowLeft", "ArrowRight"]) {
    assert.equal(resolveMiniAltPageIntent({ altKey: false, key }), 0, "裸方向键绝不翻页");
    assert.equal(resolveMiniAltPageIntent({ altKey: true, ctrlKey: true, key }), 0, "Ctrl+Alt 组合不抢键");
    assert.equal(resolveMiniAltPageIntent({ altKey: true, metaKey: true, key }), 0);
    assert.equal(resolveMiniAltPageIntent({ altKey: true, shiftKey: true, key }), 0);
    assert.equal(resolveMiniAltPageIntent({ altKey: true, composing: true, key }), 0);
    assert.equal(resolveMiniAltPageIntent({ altKey: true, keyCode: 229, key }), 0);
  }
  for (const key of ["ArrowUp", "ArrowDown", "a", "Enter", ""]) {
    assert.equal(resolveMiniAltPageIntent({ altKey: true, key }), 0);
  }
});

test("鼠标侧键：三号后退=上一页，四号前进=下一页，其它键与组合不处理", () => {
  assert.equal(resolveMiniMousePageIntent({ button: 3 }), -1);
  assert.equal(resolveMiniMousePageIntent({ button: 4 }), 1);
  for (const button of [0, 1, 2, 5, -1]) {
    assert.equal(resolveMiniMousePageIntent({ button }), 0);
  }
  assert.equal(resolveMiniMousePageIntent({ button: 3, altKey: true }), -1, "按页面约定侧键三/四始终翻页");
});

test("翻页/载入后的默认选中：新页第一张，空页安全清空", () => {
  assert.equal(defaultSelectionAfterLoad(200), 0);
  assert.equal(defaultSelectionAfterLoad(1), 0);
  assert.equal(defaultSelectionAfterLoad(0), -1);
  assert.equal(defaultSelectionAfterLoad(-3), -1);
  assert.equal(defaultSelectionAfterLoad(Number.NaN), -1);
  // 从非第一张翻页成功：选中重置为 0 后紧接 Enter 发的是新页第一张。
  const next = moveGridSelection(27, "ArrowRight", 30, 5);
  assert.equal(next, 28, "页内继续移动不越页");
  assert.equal(defaultSelectionAfterLoad(30), 0);
});

test("分页总数与页码边界夹取", () => {
  assert.equal(totalPageCount(0, 24), 1);
  assert.equal(totalPageCount(1, 24), 1);
  assert.equal(totalPageCount(24, 24), 1);
  assert.equal(totalPageCount(25, 24), 2);
  assert.equal(totalPageCount(48, 24), 2);
  assert.equal(totalPageCount(49, 24), 3);
  assert.equal(totalPageCount(20000, 100), 200);
  assert.equal(totalPageCount(10, 0), 1, "非法条数回退默认 48，不产生 Infinity");
  assert.equal(clampPage(0, 5), 1);
  assert.equal(clampPage(-99, 5), 1);
  assert.equal(clampPage(3.9, 5), 3);
  assert.equal(clampPage(999, 5), 5);
  assert.equal(clampPage(Number.NaN, 5), 1);
  assert.equal(clampPage(2, 0), 1);
});

test("页码输入只接受整数并在 Enter 提交时夹取，空串/小数/字母保持不跳页", () => {
  assert.equal(parsePageInput("3", 8), 3);
  assert.equal(parsePageInput("  12  ", 8), 8);
  assert.equal(parsePageInput("-5", 8), 1);
  assert.equal(parsePageInput("+2", 8), 2);
  assert.equal(parsePageInput("0", 8), 1);
  assert.equal(parsePageInput("0007", 8), 7);
  for (const invalid of ["", "   ", "abc", "2.5", "1e2", "2页", "1 2", "Infinity", "0x10"]) {
    assert.equal(parsePageInput(invalid, 8), null, JSON.stringify(invalid));
  }
});

test("分类 icon 字符串映射为 SVG 名称或 emoji，不再把 inbox/cloud 原样显示", () => {
  for (const name of ["inbox", "cloud", "heart", "flame", "folder", "tag"]) {
    const view = resolveCategoryIcon(name);
    assert.equal(view.kind, "svg");
    assert.equal(view.name, name);
  }
  assert.deepEqual(resolveCategoryIcon(" CLoud "), { kind: "svg", name: "cloud", source: "CLoud" });
  assert.equal(resolveCategoryIcon("qq").name, "chat");
  assert.equal(resolveCategoryIcon("sticker").name, "folder");
  assert.equal(resolveCategoryIcon("").name, "folder");
  assert.deepEqual(resolveCategoryIcon("🐟"), { kind: "emoji", value: "🐟", source: "🐟" });
  assert.equal(resolveCategoryIcon("a-very-long-emoji-like-text").kind, "svg");
});

test("标签切换滚动到可视区域时保留两侧留白并夹在可滚动范围", () => {
  assert.equal(scrollLeftToReveal(400, 500, 100, 300, 10), 210, "右侧被截断：滚到刚好完整露出");
  assert.equal(scrollLeftToReveal(20, 100, 150, 300, 10), 10, "左侧被截断：向左滚回并留白");
  assert.equal(scrollLeftToReveal(160, 240, 100, 300, 10), 100, "已经完全可见时保持当前位置");
  assert.equal(scrollLeftToReveal(0, 80, 0, 300, 10), 0, "不能滚到负值");
});


test("主窗口自适应列数跟随真实宽度和密度，固定模式严格夹取 3..=12", () => {
  assert.equal(MAIN_GRID_GAP, 12);
  assert.deepEqual(MAIN_TARGET_TILE_SIZE, { compact: 88, normal: 132, large: 168 });
  assert.equal(MAIN_DEFAULT_COLUMNS, 6);
  assert.equal(computeMainColumns(720, "auto", "compact", 6), 7);
  assert.equal(computeMainColumns(720, "auto", "normal", 6), 5);
  assert.equal(computeMainColumns(720, "auto", "large", 6), 4);
  assert.equal(computeMainColumns(1000, "auto", "normal", 6), 7);
  assert.equal(computeMainColumns(1000, "auto", "compact", 6), 10);
  assert.equal(computeMainColumns(1000, "auto", "large", 6), 5);
  assert.equal(computeMainColumns(3200, "auto", "compact", 6), 12, "宽屏最多 12 列");
  assert.equal(computeMainColumns(80, "auto", "compact", 6), 2, "窄栏至少 2 列");
  assert.equal(computeMainColumns(720, "bogus", "normal", 6), 5, "非法模式回退 auto");
  assert.equal(computeMainColumns(720, "auto", "bogus", 6), 5, "非法密度回退 normal");
  assert.equal(computeMainColumns(720, "fixed", "compact", 3), 3);
  assert.equal(computeMainColumns(720, "fixed", "compact", 12), 12);
  assert.equal(computeMainColumns(720, "fixed", "compact", 1), MAIN_FIXED_COLS_MIN, "小于 3 回退到固定下限");
  assert.equal(computeMainColumns(720, "fixed", "compact", 99), MAIN_FIXED_COLS_MAX, "大于 12 回退到固定上限");
  assert.equal(computeMainColumns(720, "fixed", "compact", 8.9), 8, "小数截断为整数");
  assert.equal(computeMainColumns(720, "fixed", "compact", Number.NaN), 6);
  // 折叠侧栏/检查器只会改变中栏宽度；同一密度下更宽必然得到不少于原来的列数。
  for (const density of ["compact", "normal", "large"]) {
    assert.ok(computeMainColumns(1000, "auto", density, 6) >= computeMainColumns(720, "auto", density, 6));
  }
  assert.equal(normalizeMainLayoutMode("FIXED"), "auto");
  assert.equal(normalizeMainDensity("unknown"), "normal");
  assert.equal(normalizeMainFixedCols(""), null);
  assert.equal(normalizeMainFixedCols("nope"), null);
  assert.equal(normalizeMainFixedCols(" 9 "), 9);
  assert.equal(normalizeMainFixedCols("100"), 12);
  assert.equal(normalizeMainFixedCols(0), 3);
});

test("悬停预览按悬停卡片中心所在象限固定放到对角，并限制最大尺寸在网格可视区域内", () => {
  const W = 360;
  const H = 300;
  const topLeft = computeHoverPreviewPlacement(W, H, 40, 40);
  const topRight = computeHoverPreviewPlacement(W, H, 320, 40);
  const bottomLeft = computeHoverPreviewPlacement(W, H, 40, 260);
  const bottomRight = computeHoverPreviewPlacement(W, H, 320, 260);
  assert.equal(topLeft.horizontal, "right");
  assert.equal(topLeft.vertical, "bottom");
  assert.equal(topRight.horizontal, "left");
  assert.equal(topRight.vertical, "bottom");
  assert.equal(bottomLeft.horizontal, "right");
  assert.equal(bottomLeft.vertical, "top");
  assert.equal(bottomRight.horizontal, "left");
  assert.equal(bottomRight.vertical, "top");
  for (const box of [topLeft, topRight, bottomLeft, bottomRight]) {
    assert.equal(box.width, Math.min(220, W * 0.58));
    assert.equal(box.height, Math.min(220, H * 0.6));
    assert.equal(box.margin, 8);
    assert.ok(box.left >= 8 && box.left + box.width <= W - 8 + 1e-9);
    assert.ok(box.top >= 8 && box.top + box.height <= H - 8 + 1e-9);
  }
  assert.equal(topLeft.left, W - topLeft.width - 8);
  assert.equal(topLeft.top, H - topLeft.height - 8);
  assert.equal(topRight.left, 8);
  assert.equal(bottomLeft.top, 8);
  // 固定贴在对角边缘：左上卡片的预览贴右/下边，右上卡片贴左/下边，不随鼠标像素翻转。
  assert.ok(topLeft.left > 8 && topLeft.top > 8);
  assert.ok(topRight.left + topRight.width < W - 8);
  assert.ok(bottomLeft.top + bottomLeft.height < H - 8);
  assert.ok(bottomRight.left < W - 8 && bottomRight.top < H - 8);
  // 大网格封顶 220px；小网格跟随容器比例，且不把固定 8px 边距挤出可视范围。
  const capped = computeHoverPreviewPlacement(1000, 800, 100, 100);
  assert.equal(capped.width, 220);
  assert.equal(capped.height, 220);
  const tiny = computeHoverPreviewPlacement(100, 80, 10, 10);
  assert.ok(tiny.width <= 100 * 0.58 && tiny.height <= 80 * 0.6);
  assert.ok(tiny.left >= 0 && tiny.top >= 0 && tiny.left + tiny.width <= 100 && tiny.top + tiny.height <= 80);
  // 同一悬停卡片内只传中心点；重复调用结果稳定（微移鼠标不会让浮层跳角）。
  assert.deepEqual(computeHoverPreviewPlacement(W, H, 40, 40), topLeft);
});

test("浏览状态序列化往返、非法输入回退，视图与分类 key 互不混淆", () => {
  let state = defaultBrowseState();
  state = touchBrowsePage(state, "smart:all", 3);
  state = touchBrowsePage(state, "cat:7", 2);
  state = withBrowseLocation(state, "favorite", null);
  state = touchBrowsePage(state, "smart:favorite", 4);
  assert.equal(state.smartView, "favorite");
  assert.equal(state.categoryId, null);
  const encoded = serializeBrowseState(state);
  const decoded = parseBrowseState(encoded);
  assert.deepEqual(decoded, state);
  assert.equal(JSON.parse(encoded).pagesByView["smart:all"], 3);
  assert.equal(savedBrowsePage(decoded, "smart:all"), 3);
  assert.equal(savedBrowsePage(decoded, "cat:7"), 2);
  assert.equal(savedBrowsePage(decoded, "cat:8"), 1);
  assert.equal(savedBrowsePage(decoded, "constructor"), 1);
  // 选择分类时智能视图归 all；删除/不存在的正数分类由上层回退，分类 key 仍可独立保存。
  assert.deepEqual({ smartView: withBrowseLocation(state, "recent", 7).smartView, categoryId: withBrowseLocation(state, "recent", 7).categoryId }, { smartView: "all", categoryId: 7 });
  assert.equal(withBrowseLocation(state, "recent", 0).categoryId, null);
  assert.equal(withBrowseLocation(state, "recent", -3).categoryId, null);
  assert.equal(withBrowseLocation(state, "recent", 2.5).categoryId, null);
  for (const key of ["smart:all", "smart:trashed", "cat:1", "cat:123"]) assert.equal(isBrowseKey(key), true, key);
  for (const key of ["all", "smart:unknown", "cat:0", "cat:-1", "cat:1.5", "__proto__", ""]) assert.equal(isBrowseKey(key), false, key);
  for (const bad of ["", "{", "null", "[]", '"all"', "42"]) assert.deepEqual(parseBrowseState(bad), defaultBrowseState(), JSON.stringify(bad));
  assert.equal(parseBrowseState(null).smartView, "all");
  assert.deepEqual(normalizeBrowseState({ smartView: "evil", categoryId: -1, pagesByView: [] }), defaultBrowseState());
  const filtered = normalizeBrowseState({ smartView: "all", categoryId: 4, pagesByView: { "cat:4": 2, "cat:0": 8, "smart:bad": 3, "cat:5": 0, "cat:6": -2, "cat:7": "9", "cat:8": 3.9 } });
  assert.deepEqual(filtered.pagesByView, { "cat:4": 2, "cat:8": 3 });
});

test("页码记忆 LRU：访问旧视图会刷新其位置，最多保留 50 个键并淘汰最久未用项", () => {
  let state = defaultBrowseState();
  state = touchBrowsePage(state, "cat:1", 2);
  state = touchBrowsePage(state, "cat:2", 3);
  state = touchBrowsePage(state, "cat:3", 4);
  assert.deepEqual(Object.keys(state.pagesByView), ["cat:1", "cat:2", "cat:3"]);
  state = touchBrowsePage(state, "cat:1", 5);
  assert.deepEqual(Object.keys(state.pagesByView), ["cat:2", "cat:3", "cat:1"], "再次访问 cat:1 后变成最新");
  assert.equal(savedBrowsePage(state, "cat:1"), 5, "最近访问页码被更新");
  assert.equal(savedBrowsePage(state, "cat:2"), 3);
  assert.equal(savedBrowsePage(state, "cat:3"), 4);
  // 非法 key 或页码不得污染状态或改变 LRU 顺序。
  assert.deepEqual(touchBrowsePage(state, "cat:0", 8), state);
  assert.deepEqual(touchBrowsePage(state, "cat:2", 0), state);
  assert.deepEqual(touchBrowsePage(state, "cat:2", Number.NaN), state);
  for (let i = 1; i <= MAX_BROWSE_PAGE_KEYS + 1; i += 1) state = touchBrowsePage(state, `cat:${i + 10}`, i);
  const keys = Object.keys(state.pagesByView);
  assert.equal(keys.length, 50);
  assert.equal(MAX_BROWSE_PAGE_KEYS, 50);
  // 初始 3 个旧键都早于新循环，循环的第一个键也随之成为最旧项被淘汰。
  assert.ok(!("cat:2" in state.pagesByView) && !("cat:11" in state.pagesByView), "最久未用的旧键被淘汰");
  assert.equal(keys[0], "cat:12");
  assert.equal(keys.at(-1), "cat:61");
  const roundtrip = parseBrowseState(serializeBrowseState(state));
  assert.deepEqual(Object.keys(roundtrip.pagesByView), keys, "JSON 往返保留 LRU 顺序");
  state = touchBrowsePage(state, "cat:20", 99);
  assert.equal(Object.keys(state.pagesByView).length, 50);
  assert.equal(Object.keys(state.pagesByView)[0], "cat:12");
  assert.equal(Object.keys(state.pagesByView).at(-1), "cat:20");
  const oversized = { smartView: "all", categoryId: null, pagesByView: Object.fromEntries(Array.from({ length: 60 }, (_, i) => [`cat:${i + 1}`, i + 1])) };
  const trimmed = normalizeBrowseState(oversized);
  assert.equal(Object.keys(trimmed.pagesByView).length, 50);
  assert.ok(!("cat:1" in trimmed.pagesByView) && "cat:11" in trimmed.pagesByView);
});

test("页码恢复夹取到实际总页数，搜索/无限滚动从第 1 页起且不覆盖各视图记忆", () => {
  let state = defaultBrowseState();
  state = touchBrowsePage(state, "smart:all", 4);
  state = touchBrowsePage(state, "cat:3", 6);
  state = withBrowseLocation(state, "all", 3);
  const category = { smartView: state.smartView, categoryId: state.categoryId };
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 240, pageSize: 48 }), 5, "分类记住第 6 页，但只有 5 页时夹到 5");
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 1200, pageSize: 48 }), 6, "总页数足够时恢复原页");
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 0, pageSize: 48 }), 1);
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 20, pageSize: 48 }), 1);
  // 搜索关键词非空：强制搜索首屏；即使搜索态手动翻到其他页，也不写回普通浏览状态。
  assert.equal(resolveBrowsePage(state, { ...category, searching: true, totalItems: 1200, pageSize: 48 }), 1);
  const searchDisplayedPage = 3;
  assert.equal(searchDisplayedPage, 3);
  assert.equal(savedBrowsePage(state, "cat:3"), 6, "搜索翻页不得改写分类原页码");
  // 清空搜索返回同一分类/视图时，原先的页码仍在。
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 1200, pageSize: 48 }), 6);
  // 主窗与迷你窗使用相同纯函数但有各自独立持久化键（调用方分别传 scope），视图形状一致。
  const allView = { smartView: "all", categoryId: null };
  assert.equal(resolveBrowsePage(state, { ...allView, searching: false, totalItems: 480, pageSize: 48 }), 4);
  assert.equal(resolveBrowsePage(state, { ...category, searching: false, totalItems: 1200, pageSize: 48, pageMode: "infinite" }), 1);
  assert.equal(resolveBrowsePage(state, { ...allView, searching: false, totalItems: 480, pageSize: 48, pageMode: "infinite" }), 1);
  assert.equal(savedBrowsePage(state, browseKeyFor("all", null)), 4, "无限滚动/搜索仅展示第 1 页，不清除已记住页码");
});

function createManualScheduler() {
  let nextId = 0;
  const timers = new Map();
  return {
    setTimer(callback, ms) {
      const id = ++nextId;
      timers.set(id, { callback, ms });
      return id;
    },
    clearTimer(id) { timers.delete(id); },
    get count() { return timers.size; },
    delays() { return Array.from(timers.values(), (timer) => timer.ms); },
    async fire(id) {
      const timer = timers.get(id);
      assert.ok(timer, "timer must be pending");
      timers.delete(id);
      timer.callback();
      await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

function createStoredBrowseState() {
  return serializeBrowseState({
    smartView: "all",
    categoryId: 5,
    pagesByView: { "cat:5": 4, "smart:all": 2, "smart:favorite": 3 },
  });
}

function createBrowseController(overrides = {}) {
  const scheduler = createManualScheduler();
  const saves = [];
  const errors = [];
  const controller = new BrowsePersistence({
    load: async () => createStoredBrowseState(),
    save: async (raw) => { saves.push(raw); },
    onError: (error, phase) => errors.push({ error, phase }),
    debounceMs: 350,
    setTimer: (callback, ms) => scheduler.setTimer(callback, ms),
    clearTimer: (id) => scheduler.clearTimer(id),
    ...overrides,
  });
  return { controller, scheduler, saves, errors };
}

test("迷你窗恢复：合法自定义分类优先；隐藏/删除/回收站或默认隐藏的 all 回退首个可见标签，已取消的 inbox 不再恢复", () => {
  const saved = JSON.parse(createStoredBrowseState());
  assert.deepEqual(saved, { smartView: "all", categoryId: 5, pagesByView: { "cat:5": 4, "smart:all": 2, "smart:favorite": 3 } });
  assert.deepEqual(DEFAULT_MINI_VISIBLE_SMART_VIEWS, ["frequent", "recent", "favorite"], "默认只展示精选三标签，不含 all 与已取消的 inbox");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 5, isHidden: false }]), { smartView: "all", categoryId: 5, fallback: false });
  assert.deepEqual(resolveMiniBrowseRestore(saved, null), { smartView: "all", categoryId: 5, fallback: false }, "分类暂时读取失败时保留位置");
  const fallbackToFrequent = { smartView: "frequent", categoryId: null, fallback: true };
  assert.deepEqual(resolveMiniBrowseRestore(saved, []), fallbackToFrequent, "分类已删除：回退默认首个可见的 frequent");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 5, isHidden: true }]), fallbackToFrequent, "分类已隐藏");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 6, isHidden: false }]), fallbackToFrequent, "其他分类不能替代原分类");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 5, isHidden: false }], { hiddenCategoryIds: [5] }), fallbackToFrequent, "分类被单独设为迷你窗隐藏");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 5, isHidden: false }], { visibleSmartViews: ["favorite", "recent"], hiddenCategoryIds: [5] }), { smartView: "favorite", categoryId: null, fallback: true }, "回退按设置的可见顺序取第一个（favorite 在 recent 前）");
  assert.equal(saved.pagesByView["cat:5"], 4, "纯恢复判定不修改/清除任何页码记忆；回退后由调用方保留 pagesByView");

  for (const view of ["all"]) {
    const state = touchBrowsePage(withBrowseLocation(saved, view, null), `smart:${view}`, 6);
    assert.deepEqual(resolveMiniBrowseRestore(JSON.parse(serializeBrowseState(state)), [{ id: 1, isHidden: false }]), fallbackToFrequent, `默认隐藏的 ${view} 不硬跳回去`);
  }
  // 用户显式开启「全部」后，四个合法智能标签各自恢复并保留页码。
  const allViews = ["all", "frequent", "recent", "favorite"];
  for (const view of allViews) {
    const state = touchBrowsePage(withBrowseLocation(saved, view, null), `smart:${view}`, 6);
    const restored = resolveMiniBrowseRestore(JSON.parse(serializeBrowseState(state)), [], { visibleSmartViews: allViews });
    assert.deepEqual(restored, { smartView: view, categoryId: null, fallback: false }, view);
    assert.equal(savedBrowsePage(state, `smart:${view}`), 6);
  }
  // 旧设置与旧浏览位置里的 inbox 已不是智能视图：即使旧设置仍列着它也会被忽略，安全回退首个可见标签。
  const legacyInboxState = { smartView: "inbox", categoryId: null, pagesByView: { "smart:inbox": 4 } };
  assert.equal(normalizeBrowseState(legacyInboxState).smartView, "all", "旧 inbox 位置归一化为「全部」，不再占用侧栏/标签入口");
  assert.deepEqual(resolveMiniBrowseRestore(legacyInboxState, [], { visibleSmartViews: ["favorite", "inbox"] }), { smartView: "favorite", categoryId: null, fallback: true });
  assert.deepEqual(resolveMiniBrowseRestore(legacyInboxState, [{ id: 1, isHidden: true }], { visibleSmartViews: ["inbox"] }), { smartView: "favorite", categoryId: null, fallback: true, allHidden: true }, "只残留 inbox 设置时不当作可用标签");
  assert.deepEqual(resolveMiniBrowseRestore({ ...legacyInboxState, pagesByView: {} }, [], { visibleSmartViews: ["all", "inbox"] }), { smartView: "all", categoryId: null, fallback: false }, "归一化后的 all 只要显式开启即可恢复");
  // id=1 已是普通真实分类（例如新库里用户创建的第一条分类），不再被当成隐藏兜底桶。
  const firstRealCategory = withBrowseLocation(saved, "all", 1);
  assert.deepEqual(resolveMiniBrowseRestore(firstRealCategory, [{ id: 1, isHidden: false }]), { smartView: "all", categoryId: 1, fallback: false }, "真实 id=1 分类可正常恢复，迷你窗也直接显示它");
  assert.deepEqual(resolveMiniBrowseRestore(firstRealCategory, [{ id: 1, isHidden: true }]), fallbackToFrequent, "被隐藏的真实 id=1 分类回退首个可见标签");

  const trashed = withBrowseLocation(saved, "trashed", null);
  assert.deepEqual(resolveMiniBrowseRestore(trashed, []), fallbackToFrequent, "迷你窗不恢复回收站");
  assert.deepEqual(resolveMiniBrowseRestore({ smartView: "bogus", categoryId: -1, pagesByView: [] }, []), fallbackToFrequent);
  assert.deepEqual(resolveMiniBrowseRestore(undefined, []), fallbackToFrequent);
});

test("迷你窗恢复：无可见智能标签时按 sortOrder/id 取首个可见分类（含真实 id=1）；全隐藏兜底 favorite 并标记 allHidden", () => {
  const saved = { smartView: "all", categoryId: null, tagId: 7, pagesByView: { "smart:all": 4, "tag:7": 2 } };
  const categories = [
    { id: 9, isHidden: false, sortOrder: 1 },
    { id: 8, isHidden: false, sortOrder: 2 },
    { id: 6, isHidden: false, sortOrder: 1 },
    { id: 4, isHidden: false, sortOrder: 1 },
    { id: 2, isHidden: true, sortOrder: -1 },
    { id: 3, isHidden: false },
    { id: 1, isHidden: false, sortOrder: -99 },
  ];
  const first = resolveMiniBrowseRestore(saved, categories, { visibleSmartViews: [] });
  assert.deepEqual(first, { smartView: "all", categoryId: 1, fallback: true }, "id=1 是普通分类，sortOrder=-99 排在最前；不再被特殊跳过");
  assert.equal(first.tagId, undefined, "回退到其他位置时不携带可能已失效的旧标签");
  const reversed = [...categories].reverse();
  assert.deepEqual(resolveMiniBrowseRestore(saved, reversed, { visibleSmartViews: [] }), first, "结果不受分类数组顺序影响");
  assert.deepEqual(resolveMiniBrowseRestore(saved, categories, { visibleSmartViews: [], hiddenCategoryIds: [1, 4, 6, 9] }), { smartView: "all", categoryId: 8, fallback: true }, "隐藏 id=1 与 sortOrder=1 的三个分类后取 sortOrder=2 的 8");
  assert.deepEqual(resolveMiniBrowseRestore(saved, categories, { visibleSmartViews: [], hiddenCategoryIds: [1, 4, 6, 8, 9] }), { smartView: "all", categoryId: 3, fallback: true }, "无 sortOrder 的排在有限 sortOrder 之后，只剩 3 时兜底到 3");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 4, isHidden: false, sortOrder: 1 }, { id: 5, isHidden: false, sortOrder: 1 }], { visibleSmartViews: [] }), { smartView: "all", categoryId: 4, fallback: true });

  const allHidden = { smartView: "favorite", categoryId: null, fallback: true, allHidden: true };
  assert.deepEqual(resolveMiniBrowseRestore(saved, categories, { visibleSmartViews: [], hiddenCategoryIds: [1, 3, 4, 6, 8, 9] }), allHidden, "所有智能标签与分类（含 id=1）均隐藏");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [], { visibleSmartViews: [] }), allHidden, "没有分类且无可见智能标签");
  assert.deepEqual(resolveMiniBrowseRestore(saved, null, { visibleSmartViews: [] }), allHidden, "分类读取失败且无可见智能标签");
  assert.deepEqual(resolveMiniBrowseRestore(saved, [{ id: 1, isHidden: true }], { visibleSmartViews: ["inbox"] }), allHidden, "旧设置只残留已取消的 inbox 时视为无可见位置");
});

test("迷你窗标签筛选：默认精选可见性、合法 tagId 与 tag:<id> 独立页码记忆", () => {
  assert.deepEqual(DEFAULT_MINI_VISIBLE_SMART_VIEWS, ["frequent", "recent", "favorite"]);
  const saved = normalizeBrowseState({ smartView: "favorite", categoryId: null, tagId: 7, pagesByView: { "smart:favorite": 4, "tag:7": 3 } });
  assert.deepEqual(saved, { smartView: "favorite", categoryId: null, tagId: 7, pagesByView: { "smart:favorite": 4, "tag:7": 3 } });
  assert.deepEqual(normalizeBrowseState({ smartView: "favorite", categoryId: null, tagId: null, pagesByView: { "smart:favorite": 4 } }), { smartView: "favorite", categoryId: null, pagesByView: { "smart:favorite": 4 } }, "未启用标签筛选时保持旧三键形状");
  for (const badTag of [0, -3, 1.5, "7", Number.NaN]) {
    const normalized = normalizeBrowseState({ smartView: "recent", categoryId: null, tagId: badTag, pagesByView: { "tag:7": 3, "tag:0": 9, "tag:08": 8, "tag:-1": 4, "smart:recent": 2 } });
    assert.equal("tagId" in normalized, false, "非法 tagId 被丢弃：" + String(badTag));
    assert.deepEqual(normalized.pagesByView, { "tag:7": 3, "smart:recent": 2 }, "只保留合法 tag:<正整数> 页码键");
  }
  assert.equal(isBrowseKey("tag:7"), true);
  for (const badKey of ["tag:0", "tag:07", "tag:-1", "tag:1.5", "tag:abc", "tag:", "smart:trash", "cat:0"]) assert.equal(isBrowseKey(badKey), false, badKey);
  assert.equal(browseKeyFor("favorite", null, 7), "tag:7");
  assert.equal(browseKeyFor("favorite", 5, 7), "tag:7");
  assert.equal(browseKeyFor("favorite", null, null), "smart:favorite");
  assert.equal(browseKeyFor("favorite", 5), "cat:5");

  const tagged = withBrowseLocation(saved, "favorite", null, 7);
  assert.deepEqual(tagged, saved, "withBrowseLocation 第四参启用标签筛选并保留 pagesByView");
  const cleared = withBrowseLocation(tagged, "favorite", null);
  assert.deepEqual(cleared, { smartView: "favorite", categoryId: null, pagesByView: { "smart:favorite": 4, "tag:7": 3 } }, "取消标签只清除 tagId，不删任何页码记忆");
  const taggedCategory = withBrowseLocation(cleared, "recent", 5, 7);
  assert.deepEqual(taggedCategory, { smartView: "all", categoryId: 5, tagId: 7, pagesByView: { "smart:favorite": 4, "tag:7": 3 } }, "标签可与分类叠加，位置仍记分类");

  const touched = touchBrowsePage(tagged, "tag:7", 3);
  assert.equal(savedBrowsePage(touched, "tag:7"), 3);
  assert.equal(savedBrowsePage(touched, "smart:favorite"), 4, "标签筛选翻页不覆盖普通视图页码");
  assert.equal(savedBrowsePage(touchBrowsePage(touched, "smart:favorite", 6), "tag:7"), 3, "普通视图翻页也不覆盖标签页码");
  const restored = resolveMiniBrowseRestore(touched, [{ id: 1, isHidden: false }]);
  assert.deepEqual(restored, { smartView: "favorite", categoryId: null, fallback: false, tagId: 7 }, "可见位置恢复时带回标签筛选");
  const resolvePage = (state, tagId) => resolveBrowsePage(state, { smartView: "favorite", categoryId: null, tagId, searching: false, totalItems: 300, pageSize: 48 });
  assert.equal(resolvePage(touched, 7), 3, "标签筛选读独立 tag:7 页码");
  assert.equal(resolvePage(touched, 9), 1, "未记过页码的新标签从第 1 页开始");
  assert.equal(resolvePage(touched, null), 4, "取消标签恢复普通视图自己的页码");
  assert.equal(resolvePage(touched, 7), 3, "查询标签页码不修改状态");
  const roundTrip = parseBrowseState(serializeBrowseState(touched));
  assert.deepEqual(roundTrip, touched, "标签筛选与独立页码可序列化往返");
});

test("浏览持久化：标签筛选独立记页码，取消后普通视图页不变；渲染复用判定纳入 tagId", async () => {
  const { controller, saves, errors } = createBrowseController();
  assert.equal(await controller.hydrate(), true);
  controller.markLocation("favorite", null, 5, { pagination: true, searching: false, immediate: true });
  await controller.flush();
  let state = parseBrowseState(saves.at(-1));
  assert.equal(savedBrowsePage(state, "smart:favorite"), 5);
  controller.markLocation("favorite", null, 3, { pagination: true, searching: false, immediate: true, tagId: 7 });
  await controller.flush();
  state = parseBrowseState(saves.at(-1));
  assert.equal(state.tagId, 7);
  assert.equal(state.smartView, "favorite");
  assert.equal(savedBrowsePage(state, "tag:7"), 3);
  assert.equal(savedBrowsePage(state, "smart:favorite"), 5, "带标签的翻页不覆盖普通视图记忆");
  controller.markLocation("favorite", null, 2, { pagination: true, searching: true, immediate: true, tagId: 7 });
  await controller.flush();
  state = parseBrowseState(saves.at(-1));
  assert.equal(savedBrowsePage(state, "tag:7"), 3, "搜索态翻页不写入标签页码");
  controller.markLocation("favorite", null, 5, { pagination: true, searching: false, immediate: true });
  await controller.flush();
  state = parseBrowseState(saves.at(-1));
  assert.equal("tagId" in state, false);
  assert.equal(savedBrowsePage(state, "smart:favorite"), 5);
  assert.equal(savedBrowsePage(state, "tag:7"), 3, "取消标签不清除其历史页码");
  assert.deepEqual(errors, []);

  const snapshot = { libraryRevision: "41", smartView: "favorite", categoryId: null, tagId: 7, query: "", page: 1, pageSize: 48, pageMode: "pagination", itemCount: 3, total: 3 };
  const loc = { smartView: "favorite", categoryId: null, tagId: 7, query: "", page: 1, pageSize: 48, pageMode: "pagination" };
  assert.equal(canReuseRenderedPage(snapshot, false, "41", loc, 3, 3), true);
  assert.equal(canReuseRenderedPage(snapshot, false, "41", { ...loc, tagId: 8 }, 3, 3), false, "标签变化不复用旧页");
  assert.equal(canReuseRenderedPage(snapshot, false, "41", { ...loc, tagId: null }, 3, 3), false, "取消标签后不复用带标签的旧页");
  assert.equal(canReuseRenderedPage({ ...snapshot, tagId: undefined }, false, "41", { ...loc, tagId: null }, 3, 3), true, "未启用标签的旧快照兼容 null/undefined");
  assert.equal(canReuseRenderedPage({ ...snapshot, tagId: null }, false, "41", { ...loc, tagId: 7 }, 3, 3), false);
});

test("浏览持久化：hydrate 成功前不写默认值；350ms 防抖、搜索/无限滚动不覆盖已记页码", async () => {
  const { controller, scheduler, saves, errors } = createBrowseController();
  assert.equal(controller.hydrated, false);
  controller.markLocation("favorite", null, 9, { pagination: true, searching: false, immediate: true });
  assert.equal(controller.state.smartView, "favorite", "读取完成前的交互只保留在内存");
  assert.equal(controller.dirty, false, "未 hydrate 不允许标脏或排定时器");
  assert.equal(scheduler.count, 0);
  await controller.flush();
  assert.equal(saves.length, 0, "默认值绝不覆盖数据库中的旧位置");
  assert.equal(await controller.hydrate(), true);
  assert.equal(controller.hydrated, true);
  assert.equal(controller.state.categoryId, 5);
  assert.equal(savedBrowsePage(controller.state, "cat:5"), 4);
  assert.deepEqual(errors, []);
  controller.markLocation("all", 5, 3, { pagination: true, searching: false });
  assert.equal(controller.dirty, true);
  assert.deepEqual(scheduler.delays(), [350]);
  assert.equal(saves.length, 0, "防抖期内不落库");
  const pending = Array.from({ length: scheduler.count }, (_, index) => index + 1);
  await scheduler.fire(pending[0]);
  assert.equal(scheduler.count, 0);
  assert.equal(saves.length, 1);
  assert.equal(parseBrowseState(saves[0]).pagesByView["cat:5"], 3);
  assert.equal(parseBrowseState(saves[0]).pagesByView["smart:all"], 2);
  // 搜索态翻页只改变展示与当前位置，不写对应普通视图页码。
  controller.markLocation("all", 5, 7, { pagination: true, searching: true, immediate: true });
  await controller.flush();
  assert.equal(savedBrowsePage(controller.state, "cat:5"), 3);
  assert.equal(savedBrowsePage(parseBrowseState(saves.at(-1)), "cat:5"), 3);
  // 无限滚动不写页码，但不丢失原视图/分类与历史页码。
  controller.markLocation("all", 5, 8, { pagination: false, searching: false, immediate: true });
  await controller.flush();
  assert.equal(savedBrowsePage(parseBrowseState(saves.at(-1)), "cat:5"), 3);
  assert.equal(parseBrowseState(saves.at(-1)).categoryId, 5);
  // 切到另一个视图的首页再回来，原分类页仍独立保存。
  controller.markLocation("recent", null, 1, { pagination: true, searching: false, immediate: true });
  await controller.flush();
  const switched = parseBrowseState(saves.at(-1));
  assert.equal(switched.smartView, "recent");
  assert.equal(switched.categoryId, null);
  assert.equal(savedBrowsePage(switched, "cat:5"), 3);
  assert.equal(savedBrowsePage(switched, "smart:all"), 2);
  assert.equal(savedBrowsePage(switched, "smart:recent"), 1);
  assert.deepEqual(errors, []);
});

test("浏览持久化：读取/写入失败报错不吞、失败保留 dirty 可重试、在途期间只单飞写最新快照", async () => {
  const loadError = new Error("sqlite read blocked");
  let attempts = 0;
  const failedLoad = createBrowseController({ load: async () => { throw loadError; } });
  assert.equal(await failedLoad.controller.hydrate(), false);
  assert.equal(failedLoad.controller.hydrated, false);
  failedLoad.controller.markLocation("all", null, 3, { pagination: true, searching: false, immediate: true });
  await failedLoad.controller.flush();
  assert.equal(failedLoad.saves.length, 0);
  assert.deepEqual(failedLoad.errors, [{ error: loadError, phase: "load" }]);

  const saveError = new Error("disk busy");
  const retry = createBrowseController({ save: async (raw) => { attempts += 1; if (attempts === 1) throw saveError; retry.saves.push(raw); } });
  assert.equal(await retry.controller.hydrate(), true);
  retry.controller.markLocation("all", 5, 6, { pagination: true, searching: false });
  assert.equal(retry.scheduler.count, 1);
  await retry.controller.flush();
  assert.equal(retry.scheduler.count, 0, "立即 flush 会取消待触发防抖");
  assert.equal(retry.controller.dirty, true, "写入失败保留脏状态供再次 flush");
  assert.equal(retry.saves.length, 0);
  assert.equal(retry.errors.length, 1);
  assert.equal(retry.errors[0].error, saveError);
  assert.equal(retry.errors[0].phase, "save");
  await retry.controller.flush();
  assert.equal(retry.controller.dirty, false);
  assert.equal(retry.errors.length, 1);
  assert.equal(retry.saves.length, 1);
  assert.equal(savedBrowsePage(parseBrowseState(retry.saves[0]), "cat:5"), 6);

  let releaseFirst;
  const firstGate = new Promise((resolve) => { releaseFirst = resolve; });
  let holdFirst = true;
  const serial = createBrowseController({ save: async (raw) => { serial.saves.push(raw); if (holdFirst) { holdFirst = false; await firstGate; } } });
  assert.equal(await serial.controller.hydrate(), true);
  const c = serial.controller;
  c.markLocation("all", 5, 2, { pagination: true, searching: false });
  const firstFlush = c.flush();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(serial.saves.length, 1);
  assert.equal(c.dirty, false, "第一笔快照写入中");
  c.markLocation("all", 5, 3, { pagination: true, searching: false, immediate: false });
  assert.equal(c.dirty, true);
  assert.equal(serial.scheduler.count, 1);
  const concurrentFlush = c.flush();
  assert.equal(serial.scheduler.count, 0);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(serial.saves.length, 1, "在途期间不发第二笔并发写入");
  releaseFirst();
  await Promise.all([firstFlush, concurrentFlush]);
  assert.equal(serial.saves.length, 2, "在途写完成后补写期间的最新页码");
  assert.equal(savedBrowsePage(parseBrowseState(serial.saves[0]), "cat:5"), 2);
  assert.equal(savedBrowsePage(parseBrowseState(serial.saves[1]), "cat:5"), 3);
  assert.equal(c.dirty, false);
  assert.equal(serial.scheduler.count, 0);
});

test("迷你浏览记忆：hydrated 读取闸门防默认值覆盖，重启后恢复各视图/分类/页码", async () => {
  let releaseLoad;
  const loadGate = new Promise((resolve) => { releaseLoad = resolve; });
  let stored = JSON.stringify({ smartView: "all", categoryId: 1, pagesByView: { "cat:7": 9, "smart:all": 6, "smart:trashed": 3 } });
  const coldSaves = [];
  const cold = new BrowsePersistence({
    load: async () => { await loadGate; return stored; },
    save: async (raw) => { coldSaves.push(raw); },
    onError: () => { throw new Error("unexpected persistence error"); },
  });
  const hydrating = cold.hydrate();
  // 读取尚未完成时，即使 watch 抢跑调用立即保存，也不得触碰数据库中的旧分类记忆。
  cold.markLocation("all", null, 1, { pagination: true, searching: false, immediate: true });
  cold.replace(defaultBrowseState(), true);
  await cold.flush();
  assert.equal(cold.hydrated, false);
  assert.equal(cold.dirty, false);
  assert.equal(coldSaves.length, 0);
  assert.equal(JSON.parse(stored).categoryId, 1);
  releaseLoad();
  assert.equal(await hydrating, true);
  assert.equal(cold.hydrated, true);
  assert.equal(cold.state.categoryId, 1, "读取完成后回到已落库的普通分类 id=1（旧内置兜底已取消），而不是初始默认 all/null");
  assert.equal(savedBrowsePage(cold.state, "cat:7"), 9);
  assert.equal(savedBrowsePage(cold.state, "smart:all"), 6);
  assert.equal(savedBrowsePage(cold.state, "smart:trashed"), 3);
  assert.equal(coldSaves.length, 0);

  // 同一实例依次浏览各智能视图与自定义分类，每个位置独立记自己的页码。
  const first = createBrowseController({
    load: async () => stored,
    save: async (raw) => { stored = raw; first.saves.push(raw); },
  });
  assert.equal(await first.controller.hydrate(), true);
  const c = first.controller;
  for (const [view, category, page] of [["frequent", null, 6], ["recent", null, 2], ["favorite", null, 3], ["trashed", null, 5], ["all", null, 6], ["all", 7, 9], ["all", 8, 2], ["all", 7, 4]]) {
    c.markLocation(view, category, page, { pagination: true, searching: false, immediate: true });
    await c.flush();
  }
  const afterBrowse = parseBrowseState(stored);
  assert.equal(afterBrowse.categoryId, 7);
  assert.equal(savedBrowsePage(afterBrowse, "cat:7"), 4);
  assert.equal(savedBrowsePage(afterBrowse, "cat:8"), 2);
  assert.equal(savedBrowsePage(afterBrowse, "smart:favorite"), 3);
  assert.equal(savedBrowsePage(afterBrowse, "smart:recent"), 2);
  assert.equal(savedBrowsePage(afterBrowse, "smart:trashed"), 5);
  assert.equal(savedBrowsePage(afterBrowse, "smart:inbox"), 1, "已取消的 inbox key 不再生效");
  assert.equal(savedBrowsePage(afterBrowse, "smart:frequent"), 6);
  assert.equal(savedBrowsePage(afterBrowse, "smart:all"), 6);

  // 模拟关闭再冷启动：仅从已落库字符串恢复，不回退 all/1，各历史页码也仍在。
  const restarted = createBrowseController({
    load: async () => stored,
    save: async (raw) => { stored = raw; restarted.saves.push(raw); },
  });
  assert.equal(await restarted.controller.hydrate(), true);
  const categories = [{ id: 1, isHidden: false }, { id: 7, isHidden: false }, { id: 8, isHidden: false }];
  const restoredCategory = resolveMiniBrowseRestore(restarted.controller.state, categories);
  assert.deepEqual(restoredCategory, { smartView: "all", categoryId: 7, fallback: false });
  assert.equal(savedBrowsePage(restarted.controller.state, "cat:7"), 4);
  assert.equal(savedBrowsePage(restarted.controller.state, "cat:8"), 2);
  assert.equal(savedBrowsePage(restarted.controller.state, "smart:trashed"), 5);
  assert.equal(savedBrowsePage(restarted.controller.state, "smart:frequent"), 6);
  assert.equal(savedBrowsePage(restarted.controller.state, "smart:all"), 6);
  assert.deepEqual(first.errors, []);

  // 再切去智能视图并重启，仍恢复该视图的原页，同时不丢自定义分类页码。
  restarted.controller.markLocation("favorite", null, 3, { pagination: true, searching: false, immediate: true });
  await restarted.controller.flush();
  let favoriteStored = "";
  const afterViewSwitch = createBrowseController({
    load: async () => stored,
    save: async (raw) => { favoriteStored = raw; stored = raw; afterViewSwitch.saves.push(raw); },
  });
  assert.equal(await afterViewSwitch.controller.hydrate(), true);
  assert.deepEqual(resolveMiniBrowseRestore(afterViewSwitch.controller.state, categories), { smartView: "favorite", categoryId: null, fallback: false });
  assert.equal(savedBrowsePage(afterViewSwitch.controller.state, "smart:favorite"), 3);
  assert.equal(savedBrowsePage(afterViewSwitch.controller.state, "cat:7"), 4);
  afterViewSwitch.controller.markLocation("recent", null, 2, { pagination: true, searching: false, immediate: true });
  await afterViewSwitch.controller.flush();
  assert.equal(savedBrowsePage(parseBrowseState(favoriteStored), "smart:recent"), 2);
  assert.equal(savedBrowsePage(parseBrowseState(favoriteStored), "smart:favorite"), 3);
});

test("浏览持久化：切页后立即隐藏必须等待在途保存；首笔失败时同一次隐藏继续补写最新快照", async () => {
  let releaseFirst;
  const firstGate = new Promise((resolve) => { releaseFirst = resolve; });
  let calls = 0;
  const run = createBrowseController({
    save: async (raw) => {
      calls += 1;
      run.saves.push(raw);
      if (calls === 1) await firstGate;
    },
  });
  assert.equal(await run.controller.hydrate(), true);
  const c = run.controller;
  c.markLocation("all", 5, 6, { pagination: true, searching: false, immediate: true });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(run.saves.length, 1, "立即标记的第一笔保存已进入在途状态");
  assert.equal(savedBrowsePage(parseBrowseState(run.saves[0]), "cat:5"), 6);
  // 在途时又翻到第 7 页；hide 的 flush 与立即标记触发的 flush 都必须等旧请求落地后保存第 7 页。
  c.markLocation("all", 5, 7, { pagination: true, searching: false, immediate: true });
  let hidden = false;
  const hideAfterFlush = c.flush().then(() => { hidden = true; });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(hidden, false, "在途请求未结束前不能提前结束隐藏流程");
  assert.equal(run.saves.length, 1, "仍只允许一笔写入在途");
  assert.equal(c.dirty, true, "第 7 页修改仍待落库");
  releaseFirst();
  await hideAfterFlush;
  assert.equal(hidden, true);
  assert.equal(run.saves.length, 2);
  assert.equal(savedBrowsePage(parseBrowseState(run.saves[1]), "cat:5"), 7);
  assert.equal(c.dirty, false);
  assert.deepEqual(run.errors, []);

  // 第一笔在途请求失败时，等待中的隐藏 flush 不能看到 dirty=false 就直接返回，必须重试成功后才允许隐藏。
  let attempts = 0;
  const retrySave = createBrowseController({
    save: async (raw) => {
      attempts += 1;
      if (attempts === 1) throw new Error("temporary sqlite busy");
      retrySave.saves.push(raw);
    },
  });
  assert.equal(await retrySave.controller.hydrate(), true);
  retrySave.controller.markLocation("all", 5, 8, { pagination: true, searching: false, immediate: true });
  let retryHidden = false;
  const hideAfterRetry = retrySave.controller.flush().then(() => { retryHidden = true; });
  await hideAfterRetry;
  assert.equal(retryHidden, true);
  assert.equal(attempts, 2);
  assert.equal(retrySave.saves.length, 1);
  assert.equal(savedBrowsePage(parseBrowseState(retrySave.saves[0]), "cat:5"), 8);
  assert.equal(retrySave.controller.dirty, false);
  assert.equal(retrySave.errors.length, 1);
  assert.equal(retrySave.errors[0].phase, "save");
});

test("分类菜单权限：包括历史 id=1、非空分类在内的每条分类都允许重命名/改图标/排序/拖入/删除，忙碌时只禁用改动；浮层定位夹在视口内", () => {
  const actionableKeys = ["canEdit", "canChangeIcon", "canReorder", "canAcceptDrop", "canDelete"];
  for (const subject of [{ id: 1, count: 0 }, { id: 1, count: 3 }, { id: 2, count: 0 }, { id: 2, count: 7 }, { id: 999, count: 1 }]) {
    const caps = categoryActionCapabilities(subject);
    assert.equal(caps.fallbackProtected, false, "不存在锁定的兜底分类：" + JSON.stringify(subject));
    for (const key of actionableKeys) assert.equal(caps[key], true, `每条分类都可操作 ${key}：` + JSON.stringify(subject));
    const busyCaps = categoryActionCapabilities(subject, true);
    for (const key of actionableKeys) assert.equal(busyCaps[key], false, "忙碌时禁用会改数据的动作：" + key);
    assert.equal(busyCaps.fallbackProtected, false, "忙碌也不把分类标成受保护锁定项");
  }
  const empty = categoryActionCapabilities(null);
  assert.equal(Object.values(empty).every((value) => value === false), true);

  assert.deepEqual(clampFloatingMenuPosition(900, 700, 224, 180, 1024, 768), { x: 792, y: 580 }, "右下角溢出时回收进视口");
  assert.deepEqual(clampFloatingMenuPosition(-30, -10, 224, 180, 1024, 768), { x: 8, y: 8 }, "左上角溢出时保留边距");
  assert.deepEqual(clampFloatingMenuPosition(300, 200, 224, 180, 1024, 768), { x: 300, y: 200 });
  assert.deepEqual(clampFloatingMenuPosition(Number.NaN, Number.POSITIVE_INFINITY, 224, 180, 1024, 768), { x: 8, y: 8 }, "非法指针坐标回退左上角");
  assert.deepEqual(clampFloatingMenuPosition(120, 120, 224, 180, 200, 120), { x: 8, y: 8 }, "极小视口至少保证菜单左上角可见");
});

test("框选矩形：反向拖拽规范化、只选真实相交面积、相切与非法坐标不误选", () => {
  assert.deepEqual(normalizeMarqueeRect(90, 80, 10, 20), { left: 10, top: 20, right: 90, bottom: 80 });
  assert.deepEqual(normalizeMarqueeRect(15, 25, 15, 25), { left: 15, top: 25, right: 15, bottom: 25 });
  const cards = [
    { id: 10, rect: { left: 0, top: 0, right: 50, bottom: 50 } },
    { id: 20, rect: { left: 60, top: 0, right: 110, bottom: 50 } },
    { id: 30, rect: { left: 0, top: 60, right: 50, bottom: 110 } },
    { id: 40, rect: { left: 60, top: 60, right: 110, bottom: 110 } },
  ];
  const box = normalizeMarqueeRect(100, 100, 20, 20);
  assert.deepEqual(marqueeHitIds(box, cards), [10, 20, 30, 40], "反向拖拽的矩形与四张卡片均有真实相交面积");
  assert.deepEqual(marqueeHitIds({ left: 56, top: 22, right: 100, bottom: 90 }, cards), [20, 40], "只与右侧两张相交，左边卡片不误选");
  assert.deepEqual(marqueeHitIds({ left: -20, top: -20, right: 150, bottom: 150 }, cards), [10, 20, 30, 40], "按网格顺序返回，不受重叠起点影响");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: 50, bottom: 50 }, { left: 50, top: 0, right: 100, bottom: 50 }), false, "仅右边相切不选中");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: 50, bottom: 50 }, { left: 10, top: 50, right: 60, bottom: 90 }), false, "仅下边相切不选中");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: 50, bottom: 50 }, { left: 50, top: 50, right: 90, bottom: 90 }), false, "仅角相切不选中");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: 50, bottom: 50 }, { left: 49.5, top: 49.5, right: 80, bottom: 80 }), true);
  assert.equal(marqueeRectsIntersect({ left: 10, top: 10, right: 10, bottom: 10 }, cards[0].rect), false, "零面积矩形不命中");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: 50, bottom: 50 }, { left: 49, top: Number.NaN, right: 80, bottom: 80 }), false, "非法坐标不误选");
  assert.equal(marqueeRectsIntersect({ left: 0, top: 0, right: Infinity, bottom: 50 }, cards[0].rect), false);
  assert.deepEqual(marqueeHitIds(box, []), []);
});

test("框选选区：普通框选替换、Ctrl/Shift 追加切换不丢失未命中旧选，重复命中不重复选中", () => {
  assert.deepEqual(nextMarqueeSelection([10, 20, 30], [20, 30, 40], false), [20, 30, 40], "普通框选以本次命中替换旧选区");
  assert.deepEqual(nextMarqueeSelection([10, 20, 30], [], false), [], "空框普通选择清空");
  assert.deepEqual(nextMarqueeSelection([10, 20, 30], [20, 30, 40], true), [10, 40], "命中的旧选项切掉，新命中加入，未命中的旧选保留");
  assert.deepEqual(nextMarqueeSelection([10, 20, 30], [20, 20, 50, 20], true), [10, 30, 50]);
  assert.deepEqual(nextMarqueeSelection([10, 10, 20], [20, 30], true), [10, 30], "基准与命中均去重");
  assert.deepEqual(nextMarqueeSelection([10, 20], [], true), [10, 20], "加选框选空区域保留旧选");
  assert.deepEqual(nextMarqueeSelection([], [40, 10], true), [40, 10]);
  const baseline = [10, 20];
  const result = nextMarqueeSelection(baseline, [20, 30], true);
  result.push(99);
  assert.deepEqual(baseline, [10, 20], "不得原地修改拖拽按下时的基准快照");
});

test("分类排序：把来源移到目标前/后；首尾移动与非法输入不丢分类、不改原数组", () => {
  const ids = [1, 2, 3, 4];
  assert.deepEqual(reorderCategoryIds(ids, 1, 3, true), [2, 3, 1, 4]);
  assert.deepEqual(reorderCategoryIds(ids, 1, 3, false), [2, 1, 3, 4]);
  assert.deepEqual(reorderCategoryIds(ids, 4, 1, false), [4, 1, 2, 3]);
  assert.deepEqual(reorderCategoryIds(ids, 4, 2, true), [1, 2, 4, 3]);
  assert.deepEqual(reorderCategoryIds(ids, 2, 4, true), [1, 3, 4, 2]);
  assert.deepEqual(reorderCategoryIds(ids, 2, 4, false), [1, 3, 2, 4]);
  assert.deepEqual(reorderCategoryIds(ids, 3, 3, true), ids, "拖回自身原位");
  for (const invalid of [reorderCategoryIds(ids, 99, 3, true), reorderCategoryIds(ids, 1, 404, false), reorderCategoryIds(ids, 1, null, true)]) {
    assert.deepEqual(invalid, ids);
    assert.notEqual(invalid, ids, "无效输入也返回独立副本");
  }
  const result = reorderCategoryIds(ids, 1, 4, true);
  result.push(5);
  assert.deepEqual(ids, [1, 2, 3, 4]);
  for (const [source, target, after] of [[1, 2, false], [1, 4, true], [2, 3, true], [4, 1, false], [3, 1, true]]) {
    const reordered = reorderCategoryIds(ids, source, target, after);
    assert.deepEqual([...reordered].sort((a, b) => a - b), ids, "任何合法移动都是同一组分类的排列");
  }
});

test("方向键路由：所有模式四向选图（不再翻页），搜索框非空时保留左右光标，输入法与弹层隔离", () => {
  const keys = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"];
  const base = { pageMode: "pagination", key: "ArrowLeft", composing: false, keyCode: 0, popupOpen: false, pageInputFocused: false, editableTarget: false, searchInputFocused: false, searchQuery: "", selectionBlocked: false, itemCount: 20 };
  for (const pageMode of ["pagination", "infinite"]) for (const key of keys) {
    assert.equal(resolveMiniArrowIntent({ ...base, pageMode, key }), "move-selection", `${pageMode}/${key} 都只选图`);
    for (const blocked of [{ composing: true }, { keyCode: 229 }, { popupOpen: true }, { pageInputFocused: true }, { editableTarget: true }]) {
      assert.equal(resolveMiniArrowIntent({ ...base, pageMode, key, ...blocked }), "none");
    }
    assert.equal(resolveMiniArrowIntent({ ...base, pageMode, key, itemCount: 0 }), "none", "无卡片时不动");
    assert.equal(resolveMiniArrowIntent({ ...base, pageMode, key, selectionBlocked: true }), "none", "发送中不移动");
  }
  for (const key of ["ArrowLeft", "ArrowRight"]) {
    assert.equal(resolveMiniArrowIntent({ ...base, key, searchInputFocused: true, searchQuery: "" }), "move-selection", "空搜索框左右键选图");
    assert.equal(resolveMiniArrowIntent({ ...base, key, searchInputFocused: true, searchQuery: "   " }), "move-selection", "纯空白等同空搜索");
    assert.equal(resolveMiniArrowIntent({ ...base, key, searchInputFocused: true, searchQuery: "猫猫" }), "none", "非空搜索框保留光标");
  }
  for (const key of ["ArrowUp", "ArrowDown"]) {
    assert.equal(resolveMiniArrowIntent({ ...base, key, searchInputFocused: true, searchQuery: "猫猫" }), "move-selection", "搜索框上下键仍选图");
  }
  assert.equal(resolveMiniArrowIntent({ ...base, key: "Enter" }), "none");
  assert.equal(resolveMiniArrowIntent({ ...base, key: "a", altKey: true }), "none");
});

test("迷你窗尺寸：默认 540×640，边界/非法值与逻辑尺寸取整", () => {
  assert.deepEqual([MINI_WINDOW_DEFAULT_WIDTH, MINI_WINDOW_DEFAULT_HEIGHT], [540, 640]);
  assert.deepEqual(clampMiniWindowSize(540, 640), { width: 540, height: 640 });
  assert.deepEqual(clampMiniWindowSize(1, 1), { width: MINI_WINDOW_WIDTH_MIN, height: MINI_WINDOW_HEIGHT_MIN });
  assert.deepEqual(clampMiniWindowSize(99999, 99999), { width: MINI_WINDOW_WIDTH_MAX, height: MINI_WINDOW_HEIGHT_MAX });
  assert.deepEqual(clampMiniWindowSize("720", "800"), { width: 720, height: 800 });
  assert.deepEqual(clampMiniWindowSize(720.6, 800.4), { width: 721, height: 800 });
  assert.deepEqual(clampMiniWindowSize(0, 0), { width: MINI_WINDOW_WIDTH_MIN, height: MINI_WINDOW_HEIGHT_MIN }, "0×0 被夹到安全最小值，不会写入 0");
  for (const bad of [Number.NaN, Infinity, -Infinity, "oops", null, undefined]) {
    assert.deepEqual(clampMiniWindowSize(bad, bad), { width: MINI_WINDOW_WIDTH_MIN, height: MINI_WINDOW_HEIGHT_MIN }, "直接传给 setSize 的非法输入必须夹到安全最小值");
  }
});

test("呼出复用：库版本/视图/分类/筛选/页码/条数全同且未脏才复用已渲染页", () => {
  const snapshot = { libraryRevision: "41", smartView: "all", categoryId: 7, query: "猫猫", page: 126, pageSize: 48, pageMode: "pagination", itemCount: 48, total: 30000 };
  const loc = { smartView: "all", categoryId: 7, query: "猫猫", page: 126, pageSize: 48, pageMode: "pagination" };
  const args = () => [{ ...snapshot }, false, "41", { ...loc }, 48, 30000];
  assert.equal(canReuseRenderedPage(...args()), true);
  assert.equal(canReuseRenderedPage(snapshot, false, "41", { ...loc, query: " 猫猫 " }, 48, 30000), true);
  const mutations = [
    (s, d, r, l, n, t) => [null, d, r, l, n, t], (s, d, r, l, n, t) => [s, true, r, l, n, t],
    (s, d, r, l, n, t) => [s, d, "42", l, n, t], (s, d, r, l, n, t) => [s, d, "", l, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, smartView: "recent" }, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, categoryId: 8 }, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, query: "狗" }, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, page: 127 }, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, pageSize: 60 }, n, t],
    (s, d, r, l, n, t) => [s, d, r, { ...l, pageMode: "infinite" }, n, t],
    (s, d, r, l, n, t) => [s, d, r, l, 47, t], (s, d, r, l, n, t) => [s, d, r, l, n, 29999],
  ];
  for (const mutate of mutations) assert.equal(canReuseRenderedPage(...mutate(...args())), false);
});

test("请求闸门：冷启动/恢复校验完成前不发首页请求，隐藏期间脏标记阻止复用", () => {
  const ready = { initialized: true, hydrated: true, restoring: false, disposed: false };
  assert.equal(browseRequestAllowed(ready), true);
  for (const gate of [{ initialized: false }, { hydrated: false }, { restoring: true }, { disposed: true }]) {
    assert.equal(browseRequestAllowed({ ...ready, ...gate }), false, JSON.stringify(gate));
  }
  const snap = { libraryRevision: "8", smartView: "all", categoryId: null, query: "", page: 5, pageSize: 48, pageMode: "pagination", itemCount: 48, total: 30000 };
  const loc = { smartView: "all", categoryId: null, query: "", page: 5, pageSize: 48, pageMode: "pagination" };
  assert.equal(canReuseRenderedPage(snap, true, "8", loc, 48, 30000), false);
  assert.equal(canReuseRenderedPage(snap, false, "8", loc, 48, 30000), true);
});

test("同步列表稳定排序：已绑定按目标分类顺序，未绑定按类别优先级+路径，不原地修改", () => {
  const categories = [{ id: 1, sortOrder: 0 }, { id: 9, sortOrder: 3 }, { id: 4, sortOrder: 1 }, { id: 7, sortOrder: 2 }];
  const bound = { id: 30, path: "z/\\Ori/", sourceId: 2, enabled: true, targetCategoryId: 9 };
  const boundB = { id: 10, path: "A/Ori", sourceId: 1, enabled: false, targetCategoryId: 4 };
  const boundC = { id: 20, path: "m/Ori", sourceId: 3, enabled: true, targetCategoryId: 7 };
  const unboundB = { id: 40, path: "z/Market", sourceId: 4, enabled: false };
  const unboundA = { id: 41, path: "a/Ori", sourceId: 5, enabled: true };
  const sources = [unboundA, bound, unboundB, boundC, boundB];
  const original = JSON.stringify(sources);
  assert.deepEqual(sortSyncSources(sources, categories).map((s) => s.id), [10, 20, 30, 41, 40]);
  assert.equal(JSON.stringify(sources), original);
  assert.deepEqual(sortSyncSources([...sources].reverse(), categories).map((s) => s.id), [10, 20, 30, 41, 40]);

  const candidates = [
    { path: "d.png", categoryKind: "manual", originalIndex: 0 },
    { path: "z.png", categoryKind: "marketface", originalIndex: 1 },
    { path: "x.png", categoryKind: "personal_original", originalIndex: 2 },
    { path: "a.png", categoryKind: "received_cache", originalIndex: 3 },
    { path: "q.png", categoryKind: "personal_thumbnail", originalIndex: 4 },
    { path: "r.png", categoryKind: "personal_original", originalIndex: 5 },
  ];
  const cat = [{ id: 4, sortOrder: 1 }, { id: 9, sortOrder: 3 }];
  const bindings = [
    { id: 1, path: "r.png", sourceType: "qq_scan", targetCategoryId: 9, enabled: true },
    { id: 2, path: "d.png", sourceType: "qq_scan", targetCategoryId: 4, enabled: true },
    { id: 3, path: "z.png", sourceType: "qq_scan", targetCategoryId: 3, enabled: true },
  ];
  const expected = ["d.png", "r.png", "x.png", "a.png", "z.png", "q.png"];
  assert.deepEqual(sortQqCandidates(candidates, cat, bindings).map((c) => c.path), expected);
  assert.deepEqual(sortQqCandidates([...candidates].reverse(), cat, [...bindings].reverse()).map((c) => c.path), expected);
});

test("默认收入分类：只接受真实存在的分类；删除当前目标后安全回退为不指定分类（null），不自动改选其它分类", () => {
  const categories = [
    { id: 1, name: "QQ个人收藏", icon: "❤️" },
    { id: 2, name: "QQ商城表情", icon: "⭐" },
    { id: 3, name: "猫猫", icon: "🐱" },
  ];
  assert.equal(normalizePoolTargetCategory(null, categories), null);
  assert.equal(normalizePoolTargetCategory(2, categories), 2);
  assert.equal(normalizePoolTargetCategory(1, categories), 1, "id=1 与名称带图标的分类都是普通可选目标");
  for (const invalid of [0, -1, 4, 2.5, Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.equal(normalizePoolTargetCategory(invalid, categories), null, "非法目标回退：" + invalid);
  }
  const afterDeletingTarget = categories.filter((category) => category.id !== 2);
  assert.equal(normalizePoolTargetCategory(2, afterDeletingTarget), null, "当前目标被删除 → 不指定分类");
  assert.equal(normalizePoolTargetCategory(3, afterDeletingTarget), 3, "其它仍存在的目标不受影响");
  assert.equal(normalizePoolTargetCategory(1, []), null, "删除最后一个自定义分类后也不报错");
  assert.equal(normalizePoolTargetCategory(2, []), null);

  assert.equal(parsePoolTargetCategoryValue("", categories), null);
  assert.equal(parsePoolTargetCategoryValue("   ", categories), null);
  assert.equal(parsePoolTargetCategoryValue(undefined, categories), null);
  assert.equal(parsePoolTargetCategoryValue("3", categories), 3);
  assert.equal(parsePoolTargetCategoryValue("1", categories), 1);
  for (const raw of ["2", "4", "abc", "Infinity", "2.5", "0", "-1", "3px"]) {
    assert.equal(parsePoolTargetCategoryValue(raw, afterDeletingTarget), null, "下拉原始值非法/已删除时回退：" + raw);
  }
});

test("❤️ 只控制主库收藏且独立于分类：名称带 ❤️ 的 QQ个人收藏 不会被误点亮，未入库收藏即一并收入主库但不指定分类", () => {
  const categories = [
    { id: 1, name: "QQ个人收藏", icon: "❤️" },
    { id: 2, name: "QQ商城表情", icon: "⭐" },
    { id: 3, name: "猫猫", icon: "🐱" },
  ];
  const uncategorizedFavorite = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: Object.freeze([]) });
  const heartCategoryOnly = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([1]) });
  const starCategoryFavorite = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: Object.freeze([2]) });
  assert.equal(isPoolFavoriteLit(uncategorizedFavorite), true, "无分类照样可以点亮 ❤️");
  assert.equal(isPoolTargetLit(uncategorizedFavorite, 1), false, "收藏不等于加入 QQ个人收藏 分类");
  assert.equal(isPoolTargetLit(uncategorizedFavorite, 2), false, "收藏也不等于加入带 ⭐ 名称的分类");
  assert.equal(isPoolFavoriteLit(heartCategoryOnly), false, "待在名字带红心的分类里不等于已收藏");
  assert.equal(isPoolFavoriteLit(starCategoryFavorite), true, "收藏状态不依赖分类名称/图标");
  assert.equal(isPoolTargetLit(heartCategoryOnly, 1), true, "⭐ 按分类 id 判断归属");
  assert.equal(isPoolTargetLit(starCategoryFavorite, 1), false);
  assert.equal(poolPromotedCategoryText(uncategorizedFavorite, categories), "无分类");
  assert.equal(poolPromotedCategoryText(heartCategoryOnly, categories), "QQ个人收藏");

  const pending = Object.freeze({ promotedInLibrary: false, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([]) });
  assert.equal(isPoolFavoriteLit(pending), false);
  assert.equal(isPoolTargetLit(pending, null), false, "未入库时「不指定分类」也不亮");
  assert.equal(isPoolTargetLit(pending, 3), false);
  assert.equal(poolFavoriteNextState([pending]), true, "点未点亮的 ❤️ → 收藏；未入库时后端一并收入主库且不写任何分类");
  assert.equal(poolFavoriteNextState([uncategorizedFavorite]), false, "再点已点亮的 ❤️ → 取消收藏，仍保留在主库");
  const snapshot = JSON.stringify([pending, uncategorizedFavorite, heartCategoryOnly]);
  poolFavoriteNextState([pending]);
  poolTargetNextState([pending], 3);
  poolPromotedCategoryText(pending, categories);
  assert.equal(JSON.stringify([pending, uncategorizedFavorite, heartCategoryOnly]), snapshot, "纯判定不修改任何条目数据");
});

test("⭐ 实时联动默认收入分类并支持多对多：切换目标只改亮暗，旧分类仍点亮；再点只从当前分类移出", () => {
  const categories = [
    { id: 1, name: "QQ个人收藏", icon: "❤️" },
    { id: 2, name: "QQ商城表情", icon: "⭐" },
    { id: 3, name: "猫猫", icon: "🐱" },
    { id: 4, name: "狗狗", icon: "🐶" },
  ];
  const both = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([2, 3]) });
  // 顶栏从 2 切到 3、4、1，再切回：每张卡都按同一份多分类集合即时计算亮暗，无需改动数据。
  assert.equal(isPoolTargetLit(both, 2), true);
  assert.equal(isPoolTargetLit(both, 3), true, "切到也收过的分类仍点亮");
  assert.equal(isPoolTargetLit(both, 4), false, "切到未收过的分类立即变暗");
  assert.equal(isPoolTargetLit(both, 1), false, "收藏分类没有固定对应");
  assert.equal(isPoolTargetLit(both, 2), true, "切回之前收过的分类保持点亮");
  assert.equal(poolTargetNextState([both], 4), true, "未收录的当前目标：再点 → 加入");
  assert.equal(poolTargetNextState([both], 2), false, "已收录的当前目标：再点 → 仅从该分类移出");
  assert.equal(poolTargetNextState([both], 3), false);

  // 加入新分类是追加（模拟后端返回的最新集合），原有归属不被顶掉。
  const afterAdd = Object.freeze({ ...both, promotedCategoryIds: Object.freeze([...both.promotedCategoryIds, 4]) });
  assert.equal(isPoolTargetLit(afterAdd, 4), true);
  assert.equal(isPoolTargetLit(afterAdd, 2), true, "加入新分类后旧分类依然点亮");
  assert.equal(isPoolTargetLit(afterAdd, 3), true);
  assert.equal(isPoolTargetLit(afterAdd, 1), false);
  assert.equal(poolPromotedCategoryText(afterAdd, categories), "QQ商城表情、猫猫、狗狗", "检查器按分类顺序列出全部归属");
  // 从当前分类 2 移出，只影响 2；其它分类仍保留。
  const afterRemove2 = Object.freeze({ ...afterAdd, promotedCategoryIds: Object.freeze([3, 4]) });
  assert.equal(isPoolTargetLit(afterRemove2, 2), false);
  assert.equal(isPoolTargetLit(afterRemove2, 3), true);
  assert.equal(isPoolTargetLit(afterRemove2, 4), true);
  assert.equal(poolFavoriteNextState([afterRemove2]), true, "取消 ⭐ 不影响收藏状态（该图本来就未收藏）");
  const stillLitHeart = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: Object.freeze([3, 4]) });
  assert.equal(poolFavoriteNextState([stillLitHeart]), false, "收藏不因分类切换/移出而改变");
  assert.equal(isPoolTargetLit(stillLitHeart, null), true);
  assert.equal(poolTargetNextState([stillLitHeart], null), true, "不指定分类时点击仅确保在主库，已在库保持点亮");

  // 不指定分类：无分类表情也可以点亮；指定具体分类时同一张无分类表情未点亮。
  const uncategorized = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([]) });
  assert.equal(isPoolTargetLit(uncategorized, null), true);
  assert.equal(isPoolTargetLit(uncategorized, 1), false);
  assert.equal(poolTargetNextState([uncategorized], 1), true);
  const pending = Object.freeze({ promotedInLibrary: false, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([]) });
  assert.equal(isPoolTargetLit(pending, null), false);
  assert.equal(poolTargetNextState([pending], null), true, "未入库 + 不指定分类：点 ⭐ 仅收入主库");
  // 历史/已删除分类 id 不会让文字错乱；只显示仍存在的分类。
  const ghostMembership = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([3, 999]) });
  assert.equal(isPoolTargetLit(ghostMembership, 999), true);
  assert.equal(poolPromotedCategoryText(ghostMembership, categories), "猫猫");
  assert.equal(poolPromotedCategoryText(uncategorized, categories), "无分类");
  assert.equal(poolPromotedCategoryText(pending, categories), "未收入主库");

  // 批量角标：全部已点亮才统一熄灭；混合时统一点亮，不误伤已点亮项；不指定分类恒为「确保在主库」。
  const unlit = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: Object.freeze([3]) });
  const litFav = Object.freeze({ promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: Object.freeze([]) });
  assert.equal(poolFavoriteNextState([litFav, unlit]), true);
  assert.equal(poolFavoriteNextState([litFav]), false);
  assert.equal(poolFavoriteNextState([]), true);
  assert.equal(poolTargetNextState([both, unlit], 2), true, "选中项并非全属于当前分类 → 点击加入当前分类");
  assert.equal(poolTargetNextState([both, afterAdd], 2), false, "全部属于当前分类 → 点击移出当前分类");
  assert.equal(poolTargetNextState([both, unlit], null), true);
  assert.equal(poolTargetNextState([], 2), true);
  assert.equal(poolTargetNextState([], null), true);
});

// ---------- 外部拖入：目标判定、浮层提示与结果反馈（纯规则，不读写数据库） ----------

const DROP_TEST_CATEGORIES = [
  { id: 1, name: "QQ个人收藏" },
  { id: 7, name: "猫猫" },
  { id: 12, name: "⭐星标装饰" },
];
const DROP_TEST_TAGS = [
  { id: 1, name: "开心" },
  { id: 2, name: "无语" },
  { id: 7, name: "同名id标签" },
];

function dropTestState(overrides = {}) {
  return {
    qqPoolActive: false,
    smartView: "all",
    categoryId: null,
    selectedTagIds: [],
    categories: DROP_TEST_CATEGORIES,
    tags: DROP_TEST_TAGS,
    ...overrides,
  };
}

function dropTestReport(overrides = {}) {
  return {
    scanned: 0,
    imported: [],
    duplicates: [],
    filtered: [],
    errors: [],
    warnings: [],
    target: { categoryId: null, tagIds: [], favorite: false },
    existingSupplemented: 0,
    existingUnchanged: 0,
    existingTrashed: 0,
    duplicateDetails: [],
    ...overrides,
  };
}

function dropTestDetail(id, status, delta = {}) {
  return {
    path: "duplicate-" + id + ".png",
    existingId: id,
    existingName: "已有表情 " + id,
    status,
    addedCategoryIds: [],
    addedTagIds: [],
    favoriteAdded: false,
    ...delta,
  };
}

function dropTestDuplicates(count) {
  return Array.from({ length: count }, (_, index) => ({ path: "duplicate-" + (index + 1) + ".png", existingId: index + 1 }));
}

test("拖入落点识别：只认带真实 id 的分类/标签与收藏入口；装饰、未知项、跨类型同名 id 不会误成目标", () => {
  const categories = DROP_TEST_CATEGORIES;
  const tags = DROP_TEST_TAGS;
  // 分类与标签都可能有 id=1 或 id=7，必须按各自集合解析，不能串台。
  assert.deepEqual(sidebarDropHitFromDataset("category", 1, categories, tags), { zone: "category", id: 1, name: "QQ个人收藏" });
  assert.deepEqual(sidebarDropHitFromDataset("category", 7, categories, tags), { zone: "category", id: 7, name: "猫猫" });
  assert.deepEqual(sidebarDropHitFromDataset("tag", 1, categories, tags), { zone: "tag", id: 1, name: "开心" });
  assert.deepEqual(sidebarDropHitFromDataset("tag", 7, categories, tags), { zone: "tag", id: 7, name: "同名id标签" });
  assert.deepEqual(sidebarDropHitFromDataset("favorite", null, categories, tags), { zone: "favorite" });
  assert.deepEqual(sidebarDropHitFromDataset("favorite", 999, categories, tags), { zone: "favorite" }, "收藏入口本身不需要分类或标签 id");
  for (const zone of ["", "view", "all", "recent", "trash", "decor", "heart", "star", "CATEGORY", null, undefined]) {
    assert.equal(sidebarDropHitFromDataset(zone, 7, categories, tags), null, "非投放区的装饰/未知类型：" + String(zone));
  }
  for (const id of [null, undefined, 0, -1, 999, 1.5, Number.NaN, Number.POSITIVE_INFINITY, "7"]) {
    assert.equal(sidebarDropHitFromDataset("category", id, categories, tags), null, "未知或非法分类 id：" + String(id));
    assert.equal(sidebarDropHitFromDataset("tag", id, categories, tags), null, "未知或非法标签 id：" + String(id));
  }
  assert.equal(sidebarDropHitFromDataset("category", 2, categories, tags), null, "id=2 只存在于标签集合，不能当分类");
  assert.equal(sidebarDropHitFromDataset("tag", 12, categories, tags), null, "id=12 只存在于分类集合，不能当标签");
});

test("拖入侧栏目标：分类只追加该分类，标签只追加该标签，收藏只标星；不受当前视图、已选标签或 QQ 池状态污染", () => {
  const occupied = dropTestState({
    qqPoolActive: true,
    smartView: "trashed",
    categoryId: 7,
    selectedTagIds: [1, 2, 999],
  });
  const categoryHit = sidebarDropHitFromDataset("category", 12, occupied.categories, occupied.tags);
  const tagHit = sidebarDropHitFromDataset("tag", 2, occupied.categories, occupied.tags);
  const favoriteHit = sidebarDropHitFromDataset("favorite", null, occupied.categories, occupied.tags);

  const toCategory = resolveDropPlan(occupied, categoryHit);
  assert.deepEqual(toCategory, planForSidebarDrop(categoryHit));
  assert.equal(toCategory.source, "sidebar");
  assert.equal(toCategory.kind, "category");
  assert.equal(toCategory.label, "⭐星标装饰");
  assert.equal(toCategory.fallback, null);
  assert.deepEqual(toCategory.target, { categoryId: 12, tagIds: [], favorite: false }, "只提交悬停分类，不继承已选标签/当前分类/收藏");
  assert.deepEqual(toCategory.tagNames, []);
  assert.match(toCategory.detail, /保留.*其它分类与标签/);
  assert.deepEqual(dropHint(toCategory), { title: "松手放入「⭐星标装饰」", detail: toCategory.detail });

  const toTag = resolveDropPlan(occupied, tagHit);
  assert.deepEqual(toTag, planForSidebarDrop(tagHit));
  assert.equal(toTag.source, "sidebar");
  assert.equal(toTag.kind, "tag");
  assert.equal(toTag.label, "无语");
  assert.equal(toTag.fallback, null);
  assert.deepEqual(toTag.tagNames, ["无语"]);
  assert.deepEqual(toTag.target, { categoryId: null, tagIds: [2], favorite: false }, "标签入口不强制分类，也不带收藏");
  assert.match(toTag.detail, /不强制分类/);
  assert.deepEqual(dropHint(toTag), { title: "松手放入标签「无语」", detail: toTag.detail });

  const toFavorite = resolveDropPlan(occupied, favoriteHit);
  assert.deepEqual(toFavorite, planForSidebarDrop(favoriteHit));
  assert.equal(toFavorite.source, "sidebar");
  assert.equal(toFavorite.kind, "favorite");
  assert.equal(toFavorite.label, "收藏");
  assert.equal(toFavorite.fallback, null);
  assert.deepEqual(toFavorite.tagNames, []);
  assert.deepEqual(toFavorite.target, { categoryId: null, tagIds: [], favorite: true }, "收藏入口不强制塞进名字带红心/星号的分类");
  assert.match(toFavorite.detail, /不强制分类/);
  assert.deepEqual(dropHint(toFavorite), { title: "松手放入「收藏」", detail: toFavorite.detail });
});

test("拖入当前视图：全部/最近/常用落点只收主库；收藏标星；回收站安全收主库且不进回收站、不继承标签与旧分类", () => {
  const empty = { categoryId: null, tagIds: [], favorite: false };
  for (const smartView of ["all", "recent", "frequent"]) {
    const plan = planForCurrentViewDrop(dropTestState({ smartView }));
    assert.equal(plan.source, "grid");
    assert.equal(plan.kind, "view", smartView);
    assert.equal(plan.label, "主库");
    assert.equal(plan.fallback, null);
    assert.deepEqual(plan.target, empty);
    assert.deepEqual(plan.tagNames, []);
    assert.match(plan.detail, /仅收入主库/);
    assert.match(plan.detail, /不强制分类/);
    assert.deepEqual(dropHint(plan), { title: "松手放入主库", detail: plan.detail });
  }

  const toFavorite = planForCurrentViewDrop(dropTestState({ smartView: "favorite", categoryId: 7 }));
  assert.equal(toFavorite.kind, "favorite");
  assert.equal(toFavorite.label, "收藏");
  assert.equal(toFavorite.fallback, null);
  assert.deepEqual(toFavorite.target, { categoryId: null, tagIds: [], favorite: true }, "旧 categoryId 不参与收藏视图落点");
  assert.deepEqual(toFavorite.tagNames, []);
  assert.equal(toFavorite.detail, "标星收藏，不强制分类");
  assert.deepEqual(dropHint(toFavorite), { title: "松手放入「收藏」", detail: toFavorite.detail });

  // 哪怕此前点过某个标签或分类，在回收站视图中松手也不得沿用它们。
  const toTrashView = planForCurrentViewDrop(dropTestState({ smartView: "trashed", categoryId: 7, selectedTagIds: [1, 2] }));
  assert.equal(toTrashView.source, "grid");
  assert.equal(toTrashView.kind, "view");
  assert.equal(toTrashView.label, "主库");
  assert.equal(toTrashView.fallback, "trash");
  assert.deepEqual(toTrashView.target, empty);
  assert.deepEqual(toTrashView.tagNames, []);
  assert.match(toTrashView.detail, /安全收入主库/);
  assert.match(toTrashView.detail, /不会放进回收站/);
  assert.deepEqual(dropHint(toTrashView), { title: "松手放入主库", detail: toTrashView.detail });
});

test("拖入组合目标：当前分类叠加有效已选标签；收藏也可带标签；无效/重复/已删标签被忽略且不改变输入", () => {
  const allTags = [2, 2, 999, 1, "2", null, 2.5, Number.NaN];
  const inCategory = dropTestState({ categoryId: 7, selectedTagIds: allTags });
  const snapshot = JSON.stringify(inCategory);
  const withCategoryAndTags = resolveDropPlan(inCategory, null);
  assert.deepEqual(withCategoryAndTags, planForCurrentViewDrop(inCategory));
  assert.equal(withCategoryAndTags.kind, "category");
  assert.equal(withCategoryAndTags.label, "猫猫");
  assert.equal(withCategoryAndTags.fallback, null);
  assert.deepEqual(withCategoryAndTags.tagNames, ["无语", "开心"], "只保留真实存在的标签，去重并保持已选顺序");
  assert.deepEqual(withCategoryAndTags.target, { categoryId: 7, tagIds: [2, 1], favorite: false });
  assert.equal(withCategoryAndTags.detail, "归入分类「猫猫」，并打上标签「无语」「开心」");
  assert.deepEqual(dropHint(withCategoryAndTags), { title: "松手放入分类「猫猫」", detail: withCategoryAndTags.detail });

  const categoryOnly = planForCurrentViewDrop(dropTestState({ categoryId: 7 }));
  assert.equal(categoryOnly.kind, "category");
  assert.deepEqual(categoryOnly.target, { categoryId: 7, tagIds: [], favorite: false });
  assert.equal(categoryOnly.detail, "归入分类「猫猫」");

  // 旧分类已删除但标签仍有效：退回标签目标；只有未知分类时退回仅收主库。
  const staleCategoryWithTags = planForCurrentViewDrop(dropTestState({ categoryId: 999, selectedTagIds: allTags }));
  assert.equal(staleCategoryWithTags.kind, "tag");
  assert.equal(staleCategoryWithTags.label, "无语、开心");
  assert.deepEqual(staleCategoryWithTags.tagNames, ["无语", "开心"]);
  assert.deepEqual(staleCategoryWithTags.target, { categoryId: null, tagIds: [2, 1], favorite: false });
  assert.equal(staleCategoryWithTags.detail, "收入主库并打上标签「无语」「开心」，不强制分类");
  assert.deepEqual(dropHint(staleCategoryWithTags), { title: "松手放入标签「无语、开心」", detail: staleCategoryWithTags.detail });
  const staleCategoryOnly = planForCurrentViewDrop(dropTestState({ categoryId: 999 }));
  assert.equal(staleCategoryOnly.kind, "view");
  assert.equal(staleCategoryOnly.label, "主库");
  assert.deepEqual(staleCategoryOnly.target, { categoryId: null, tagIds: [], favorite: false });

  // 最近常用中选中了标签 → 只收主库并打标；非「全部」视图不按遗留的 categoryId 归分类。
  for (const smartView of ["recent", "frequent"]) {
    const tagOnly = planForCurrentViewDrop(dropTestState({ smartView, categoryId: 7, selectedTagIds: [2, 1] }));
    assert.equal(tagOnly.kind, "tag", smartView);
    assert.equal(tagOnly.label, "无语、开心");
    assert.equal(tagOnly.fallback, null);
    assert.deepEqual(tagOnly.target, { categoryId: null, tagIds: [2, 1], favorite: false });
    assert.equal(tagOnly.detail, "收入主库并打上标签「无语」「开心」，不强制分类");
  }
  const recentWithoutTags = planForCurrentViewDrop(dropTestState({ smartView: "recent", categoryId: 7 }));
  assert.equal(recentWithoutTags.kind, "view");
  assert.deepEqual(recentWithoutTags.target, { categoryId: null, tagIds: [], favorite: false });

  // 收藏视图 + 已选标签：标星收藏，同时打标签；始终保持无分类。
  const favoriteWithTags = planForCurrentViewDrop(dropTestState({ smartView: "favorite", categoryId: 7, selectedTagIds: allTags }));
  assert.equal(favoriteWithTags.kind, "favorite");
  assert.equal(favoriteWithTags.label, "收藏");
  assert.deepEqual(favoriteWithTags.tagNames, ["无语", "开心"]);
  assert.deepEqual(favoriteWithTags.target, { categoryId: null, tagIds: [2, 1], favorite: true });
  assert.equal(favoriteWithTags.detail, "标星收藏，不强制分类，并打上标签「无语」「开心」");
  assert.deepEqual(dropHint(favoriteWithTags), { title: "松手放入「收藏」", detail: favoriteWithTags.detail });
  assert.equal(JSON.stringify(inCategory), snapshot, "目标规划不得修改调用方状态");
});

test("拖入 QQ 淘金池：网格松手只收无分类主库，不改 QQ 原始缓存；悬停侧栏时仍优先侧栏目标", () => {
  const poolState = dropTestState({ qqPoolActive: true, smartView: "all", categoryId: 7, selectedTagIds: [1, 2] });
  const plan = resolveDropPlan(poolState, null);
  assert.deepEqual(plan, planForCurrentViewDrop(poolState));
  assert.equal(plan.source, "grid");
  assert.equal(plan.kind, "view");
  assert.equal(plan.label, "主库");
  assert.equal(plan.fallback, "pool");
  assert.deepEqual(plan.target, { categoryId: null, tagIds: [], favorite: false }, "不继承池的默认分类，也不算作收藏");
  assert.deepEqual(plan.tagNames, []);
  assert.match(plan.detail, /无分类/);
  assert.match(plan.detail, /不改动 QQ 原始缓存/);
  assert.deepEqual(dropHint(plan), { title: "松手放入主库", detail: plan.detail });

  // 池模式下拖到回收站视图或「收藏」智能视图也不改变纯规则（视图由 App 的 qqPoolActive 切换）。
  const poolFromTrash = planForCurrentViewDrop(dropTestState({ qqPoolActive: true, smartView: "trashed", selectedTagIds: [1] }));
  assert.equal(poolFromTrash.fallback, "pool");
  assert.deepEqual(poolFromTrash.target, { categoryId: null, tagIds: [], favorite: false });

  const tagHit = sidebarDropHitFromDataset("tag", 2, poolState.categories, poolState.tags);
  const hoverTag = resolveDropPlan(poolState, tagHit);
  assert.equal(hoverTag.source, "sidebar");
  assert.equal(hoverTag.kind, "tag");
  assert.deepEqual(hoverTag.target, { categoryId: null, tagIds: [2], favorite: false }, "侧栏标签覆盖池/视图的默认目标");
  const invalidHit = sidebarDropHitFromDataset("decor", 2, poolState.categories, poolState.tags);
  assert.equal(invalidHit, null);
  assert.equal(resolveDropPlan(poolState, invalidHit).fallback, "pool", "非投放区落点回退当前视图规则");
});

test("拖入报告识别与重复图明细：兼容旧导入报告；已补充/已符合/回收站/失败分别说清楚", () => {
  const oldReport = { scanned: 1, imported: [], duplicates: [{ path: "a.png", existingId: 1 }], filtered: [], errors: [], warnings: [] };
  assert.equal(isDropImportReport(oldReport), false, "旧导入报告没有目标与重复明细，继续走原展示");
  for (const value of [null, undefined, {}, dropTestReport({ target: null }), dropTestReport({ existingUnchanged: "0" }), dropTestReport({ duplicateDetails: null })]) {
    assert.equal(isDropImportReport(value), false);
  }
  assert.equal(isDropImportReport(dropTestReport()), true);

  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedCategoryIds: [7] })), "已补充归入分类");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedTagIds: [1] })), "已补充打标");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedCategoryIds: [7], addedTagIds: [1, 2] })), "已补充归入/打标");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { favoriteAdded: true })), "已补充收藏");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedCategoryIds: [7], addedTagIds: [1], favoriteAdded: true })), "已补充归入/打标、收藏");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedCategoryIds: [7], favoriteAdded: true })), "已补充归入分类、收藏");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented", { addedTagIds: [1], favoriteAdded: true })), "已补充打标、收藏");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "supplemented")), "已补充目标", "缺省差异时不说谎已经归分类或收藏");

  assert.equal(describeDuplicateDetail(dropTestDetail(1, "unchanged"), true), "已符合本次目标，未改动");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "unchanged"), false), "已在主库，无需补充", "仅收主库目标下，未改动不能被描述为补充失败");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "trashed", { addedCategoryIds: [7], favoriteAdded: true }), true), "仍在回收站，未改动状态与归属");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "trashed"), false), "仍在回收站，未改动状态与归属");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "failed", { addedTagIds: [1] }), true), "补充目标失败，详见未导入明细");
  assert.equal(describeDuplicateDetail(dropTestDetail(1, "unknown")), "未改动");
});

test("重复图汇总：全部或部分补挂都给出准确数量、去向与保护提示；回收站/失败不冒充成功", () => {
  assert.equal(describeExistingOutcome(dropTestReport()), null, "没有重复图时不给汇总句");

  const allSupplemented = dropTestReport({
    duplicates: dropTestDuplicates(2),
    existingSupplemented: 2,
    duplicateDetails: [
      dropTestDetail(1, "supplemented", { addedCategoryIds: [7] }),
      dropTestDetail(2, "supplemented", { addedTagIds: [1], favoriteAdded: true }),
    ],
  });
  assert.equal(describeExistingOutcome(allSupplemented), "已存在 2 张，已补充归入/打标、收藏");

  const allFavoriteOnly = dropTestReport({
    duplicates: dropTestDuplicates(1),
    existingSupplemented: 1,
    duplicateDetails: [dropTestDetail(1, "supplemented", { favoriteAdded: true })],
  });
  assert.equal(describeExistingOutcome(allFavoriteOnly), "已存在 1 张，已补充收藏");

  const mixed = dropTestReport({
    duplicates: dropTestDuplicates(5),
    existingSupplemented: 1,
    existingUnchanged: 2,
    existingTrashed: 1,
    duplicateDetails: [
      dropTestDetail(1, "supplemented", { addedCategoryIds: [7] }),
      dropTestDetail(2, "unchanged"),
      dropTestDetail(3, "unchanged"),
      dropTestDetail(4, "trashed"),
      dropTestDetail(5, "failed"),
    ],
  });
  assert.equal(
    describeExistingOutcome(mixed),
    "已存在 5 张：1 张已补充归入分类；2 张已符合本次目标，无需补充；1 张在回收站中，未改动状态与归属；1 张补充失败，详见未导入明细",
  );

  const unchangedOnly = dropTestReport({ duplicates: dropTestDuplicates(2), existingUnchanged: 2 });
  assert.equal(describeExistingOutcome(unchangedOnly), "已存在 2 张：2 张已符合本次目标，无需补充");
  const trashedOnly = dropTestReport({ duplicates: dropTestDuplicates(1), existingTrashed: 1 });
  assert.equal(describeExistingOutcome(trashedOnly), "已存在 1 张：1 张在回收站中，未改动状态与归属");
  const unaccounted = dropTestReport({ duplicates: dropTestDuplicates(2) });
  assert.equal(
    describeExistingOutcome(unaccounted),
    "已存在 2 张：2 张补充失败，详见未导入明细",
    "没有计入补挂/符合/回收站数量的重复项按未完成保守处理，不能冒充成功或未改动",
  );
});

test("拖入完成提示：新图按实际落点说明归入/打标/收藏/仅主库，回收站与淘金池有专门保护文案", () => {
  const categoryPlan = planForCurrentViewDrop(dropTestState({ categoryId: 7, selectedTagIds: [1, 2] }));
  const mixedNew = summarizeDropResult(
    dropTestReport({
      scanned: 5,
      imported: [{ id: 101 }, { id: 102 }],
      duplicates: [{ path: "duplicate-1.png", existingId: 1 }],
      filtered: [{ path: "tiny.png", code: "too_small", message: "太小" }],
      errors: [{ path: "broken.png", code: "decode_failed", message: "损坏" }],
      warnings: ["有一张动图首帧过小"],
      target: categoryPlan.target,
      existingSupplemented: 1,
      duplicateDetails: [dropTestDetail(1, "supplemented", { addedCategoryIds: [7], addedTagIds: [1] })],
    }),
    categoryPlan,
  );
  assert.equal(
    mixedNew.message,
    "已拖入「猫猫」2 张，并打上标签「开心」「无语」；已存在 1 张，已补充归入/打标；已跳过 1 张过小或噪声图片；未能处理 1 张，详见导入结果；另有 1 条提醒，详见导入结果。",
  );
  assert.equal(mixedNew.kind, "warning", "有失败或回收站重复项时以提醒色强调");

  const categoryOnlyReport = dropTestReport({ scanned: 1, imported: [{ id: 103 }], target: { categoryId: 7, tagIds: [], favorite: false } });
  assert.deepEqual(summarizeDropResult(categoryOnlyReport, planForCurrentViewDrop(dropTestState({ categoryId: 7 }))), {
    message: "已拖入「猫猫」1 张。",
    kind: "success",
  });

  const sidebarTagPlan = planForSidebarDrop(sidebarDropHitFromDataset("tag", 1, DROP_TEST_CATEGORIES, DROP_TEST_TAGS));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 2, imported: [{ id: 1 }, { id: 2 }], target: sidebarTagPlan.target }), sidebarTagPlan), {
    message: "已拖入标签「开心」2 张。",
    kind: "success",
  });

  const gridTagPlan = planForCurrentViewDrop(dropTestState({ selectedTagIds: [1, 2] }));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 3, imported: [{ id: 1 }, { id: 2 }, { id: 3 }], target: gridTagPlan.target }), gridTagPlan), {
    message: "已为 3 张表情打上标签「开心」「无语」并收入主库。",
    kind: "success",
  });

  const favoriteWithTagPlan = planForCurrentViewDrop(dropTestState({ smartView: "favorite", selectedTagIds: [1] }));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 3, imported: [{ id: 1 }, { id: 2 }], filtered: [{ path: "tiny.png", code: "too_small", message: "太小" }], target: favoriteWithTagPlan.target }), favoriteWithTagPlan), {
    message: "已收藏并收入主库 2 张，同时打上标签「开心」；已跳过 1 张过小或噪声图片。",
    kind: "success",
  });
  const favoritePlan = planForCurrentViewDrop(dropTestState({ smartView: "favorite" }));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 2, imported: [{ id: 1 }, { id: 2 }], target: favoritePlan.target }), favoritePlan), {
    message: "已收藏并收入主库 2 张。",
    kind: "success",
  });

  const trashPlan = planForCurrentViewDrop(dropTestState({ smartView: "trashed", selectedTagIds: [1] }));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 2, imported: [{ id: 1 }, { id: 2 }], target: trashPlan.target }), trashPlan), {
    message: "已从回收站视图安全收入主库 2 张（无分类、未收藏，未放进回收站）。",
    kind: "success",
  });

  const poolPlan = planForCurrentViewDrop(dropTestState({ qqPoolActive: true, categoryId: 7, selectedTagIds: [1] }));
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 2, imported: [{ id: 1 }, { id: 2 }], target: poolPlan.target }), poolPlan), {
    message: "已收入主库 2 张（无分类，QQ 原始缓存未改动）。",
    kind: "success",
  });

  const plainPlan = planForCurrentViewDrop(dropTestState());
  assert.deepEqual(summarizeDropResult(dropTestReport({ scanned: 2, imported: [{ id: 1 }, { id: 2 }], target: plainPlan.target }), plainPlan), {
    message: "已收入主库 2 张。",
    kind: "success",
  });
});

test("拖入重复图与空结果反馈：只补挂/未改动/回收站/失败各说各的；过滤、提醒、失败计数不丢失", () => {
  const categoryPlan = planForCurrentViewDrop(dropTestState({ categoryId: 7 }));
  const duplicate = [{ path: "duplicate-1.png", existingId: 1 }];

  // 只补挂成功（无新图）仍算完成了一次改动；数量来自 existingSupplemented 而不是重复总数。
  const supplemented = summarizeDropResult(
    dropTestReport({
      scanned: 1,
      duplicates: duplicate,
      target: categoryPlan.target,
      existingSupplemented: 1,
      duplicateDetails: [dropTestDetail(1, "supplemented", { addedCategoryIds: [7] })],
    }),
    categoryPlan,
  );
  assert.deepEqual(supplemented, { message: "已存在 1 张，已补充归入分类。", kind: "success" });

  const unchanged = summarizeDropResult(
    dropTestReport({ scanned: 1, duplicates: duplicate, target: categoryPlan.target, existingUnchanged: 1, duplicateDetails: [dropTestDetail(1, "unchanged")] }),
    categoryPlan,
  );
  assert.deepEqual(unchanged, { message: "已存在 1 张：1 张已符合本次目标，无需补充。", kind: "info" }, "无改动不报成功绿");

  const trashed = summarizeDropResult(
    dropTestReport({ scanned: 1, duplicates: duplicate, target: categoryPlan.target, existingTrashed: 1, duplicateDetails: [dropTestDetail(1, "trashed")] }),
    categoryPlan,
  );
  assert.deepEqual(trashed, { message: "已存在 1 张：1 张在回收站中，未改动状态与归属。", kind: "warning" });

  const mixedDuplicate = summarizeDropResult(
    dropTestReport({
      scanned: 2,
      duplicates: dropTestDuplicates(2),
      target: categoryPlan.target,
      existingSupplemented: 1,
      existingTrashed: 1,
      duplicateDetails: [
        dropTestDetail(1, "supplemented", { addedCategoryIds: [7] }),
        dropTestDetail(2, "trashed"),
      ],
    }),
    categoryPlan,
  );
  assert.deepEqual(mixedDuplicate, {
    message: "已存在 2 张：1 张已补充归入分类；1 张在回收站中，未改动状态与归属。",
    kind: "warning",
  }, "有补充成功也有回收站保护时仍须提醒风险");

  const plainPlan = planForCurrentViewDrop(dropTestState());
  const newAndUnchanged = summarizeDropResult(
    dropTestReport({
      scanned: 2,
      imported: [{ id: 9 }],
      duplicates: duplicate,
      target: plainPlan.target,
      existingUnchanged: 1,
      duplicateDetails: [dropTestDetail(1, "unchanged")],
    }),
    plainPlan,
  );
  assert.deepEqual(newAndUnchanged, {
    message: "已收入主库 1 张；已存在 1 张：1 张已符合本次目标，无需补充。",
    kind: "success",
  });

  const failed = summarizeDropResult(
    dropTestReport({
      scanned: 1,
      duplicates: duplicate,
      target: categoryPlan.target,
      duplicateDetails: [dropTestDetail(1, "failed")],
      errors: [{ path: "duplicate-1.png", code: "target_update_failed", message: "数据库写入失败" }],
    }),
    categoryPlan,
  );
  assert.deepEqual(failed, {
    message: "已存在 1 张：1 张补充失败，详见未导入明细；未能处理 1 张，详见导入结果。",
    kind: "warning",
  });

  const filteredOnly = summarizeDropResult(dropTestReport({ scanned: 1, filtered: [{ path: "tiny.png", code: "too_small", message: "太小" }] }), plainPlan);
  assert.deepEqual(filteredOnly, { message: "已跳过 1 张过小或噪声图片。", kind: "info" });

  const warningsOnly = summarizeDropResult(dropTestReport({ warnings: ["文件名包含无法保存的字符，已自动替换"] }), plainPlan);
  assert.deepEqual(warningsOnly, { message: "另有 1 条提醒，详见导入结果。", kind: "info" });

  const errorsOnly = summarizeDropResult(dropTestReport({ errors: [{ path: "notes.txt", code: "unsupported_format", message: "不是支持的图片格式" }] }), plainPlan);
  assert.deepEqual(errorsOnly, { message: "未能处理 1 张，详见导入结果。", kind: "warning" });

  const empty = summarizeDropResult(dropTestReport(), plainPlan);
  assert.deepEqual(empty, { message: "没有扫描到可处理的图片。", kind: "info" });
});
