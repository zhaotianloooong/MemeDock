import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  MINI_POOL_PAGE_SIZE,
  MINI_POOL_PREFS_KEY,
  MINI_POOL_VISIBLE_KEY,
  POOL_SORT_OPTIONS,
  applyPoolToggleLocally,
  clampPoolMenuPosition,
  defaultMiniPoolPrefs,
  isPoolSourceMissingError,
  markPoolItemsMissing,
  markPoolItemsPromoted,
  normalizeMiniPoolPrefs,
  parseMiniPoolPrefs,
  poolTilePlaceholder,
  resolveMiniPoolInitialPage,
  resolveMiniPoolMode,
  selectionAfterRemoval,
  serializeMiniPoolPrefs,
  withMiniPoolFilterChange,
  isPoolFavoriteLit,
  isPoolTargetLit,
  poolFavoriteNextState,
  poolTargetNextState,
} from "../src/utils/miniPool.ts";
import { normalizePoolTargetCategory, parsePoolTargetCategoryValue } from "../src/utils/poolBadges.ts";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const readSource = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const miniView = readSource("src/MiniView.vue");
const miniPoolCss = readSource("src/mini.css");
function functionBody(source, name) {
  const start = source.indexOf("function " + name + "(");
  assert.ok(start >= 0, "找不到函数 " + name);
  // 跳过参数列表里的对象类型字面量，定位到真正的函数体起始花括号。
  const parenOpen = source.indexOf("(", start);
  let parenDepth = 0;
  let parenClose = -1;
  for (let i = parenOpen; i < source.length; i++) {
    if (source[i] === "(") parenDepth++;
    else if (source[i] === ")") {
      parenDepth--;
      if (parenDepth === 0) { parenClose = i; break; }
    }
  }
  assert.ok(parenClose > parenOpen, "函数参数未闭合：" + name);
  const open = source.indexOf("{", parenClose);
  let depth = 0;
  for (let i = open; i < source.length; i++) {
    if (source[i] === "{") depth++;
    else if (source[i] === "}") {
      depth--;
      if (depth === 0) return source.slice(open, i + 1);
    }
  }
  assert.fail("函数未闭合：" + name);
}

let nextId = 1;
function makeItem(overrides = {}) {
  const id = overrides.id ?? nextId++;
  return {
    id,
    sourceId: 1,
    bucketKind: "qq",
    originalPath: "C:/QQ/cache/" + id + ".gif",
    fileSize: 1000 + id,
    mtimeMs: 1700000000000 + id,
    format: "gif",
    isAnimated: true,
    width: 120,
    height: 120,
    thumbRelPath: "pool_thumbs/" + id + ".png",
    thumbAbsPath: "C:/temp-data/pool_thumbs/" + id + ".png",
    status: "pending",
    promotedStickerId: null,
    promotedInLibrary: false,
    promotedIsFavorite: false,
    promotedCategoryIds: [],
    lastSeenAt: 0,
    createdAt: 0,
    ...overrides,
  };
}

test("迷你窗淘金池默认偏好：最新缓存优先、隐藏 BMP、不指定分类、从第 1 页开始", () => {
  assert.deepEqual(defaultMiniPoolPrefs(), { page: 1, sortBy: "mtime_desc", hideBmp: true, targetCategoryId: null, lastMode: "library" });
  assert.deepEqual(parseMiniPoolPrefs(null), defaultMiniPoolPrefs());
  assert.deepEqual(parseMiniPoolPrefs(undefined), defaultMiniPoolPrefs());
  for (const broken of ["", "{oops", "null", "[]", "42", JSON.stringify({ page: -1, sortBy: "random", hideBmp: "yes", targetCategoryId: -5, lastMode: "main" })]) {
    assert.deepEqual(parseMiniPoolPrefs(broken), defaultMiniPoolPrefs(), broken);
  }
  assert.equal(MINI_POOL_PAGE_SIZE, 200);
  assert.equal(MINI_POOL_PREFS_KEY, "memedock.miniPoolPrefs.v1");
  assert.equal(MINI_POOL_VISIBLE_KEY, "memedock.miniPoolVisible.v1");
  assert.deepEqual(POOL_SORT_OPTIONS.map((entry) => entry.value), ["mtime_desc", "size_desc", "size_asc"]);
  assert.equal(POOL_SORT_OPTIONS[0].label, "最新缓存优先");
});

test("迷你窗淘金池偏好独立序列化：页码与筛选可记忆，非法字段安全纠正且不改入参", () => {
  const input = { page: 7.9, sortBy: "size_asc", hideBmp: false, targetCategoryId: 12, lastMode: "pool" };
  const normalized = normalizeMiniPoolPrefs(input);
  assert.deepEqual(normalized, { page: 7, sortBy: "size_asc", hideBmp: false, targetCategoryId: 12, lastMode: "pool" });
  assert.equal(input.page, 7.9, "不原地改入参");
  assert.deepEqual(parseMiniPoolPrefs(serializeMiniPoolPrefs(normalized)), normalized);
  assert.deepEqual(normalizeMiniPoolPrefs({ page: Number.NaN, targetCategoryId: 1.5, lastMode: "other" }), defaultMiniPoolPrefs());
  assert.deepEqual(normalizeMiniPoolPrefs({ targetCategoryId: "3", hideBmp: null }), defaultMiniPoolPrefs(), "字符串分类 id 与 null 开关不冒充合法值");
  assert.equal(normalizeMiniPoolPrefs({ targetCategoryId: Number.MAX_SAFE_INTEGER + 2 }).targetCategoryId, null);
});

test("迷你窗淘金池可见性：默认显示，允许手动隐藏；隐藏时正在池中必须回退精选且不丢池偏好", () => {
  assert.deepEqual(resolveMiniPoolMode(false, true), { mode: "library", fallback: false });
  assert.deepEqual(resolveMiniPoolMode(true, true), { mode: "pool", fallback: false });
  assert.deepEqual(resolveMiniPoolMode(true, false), { mode: "library", fallback: true });
  assert.deepEqual(resolveMiniPoolMode(false, false), { mode: "library", fallback: false });
  const saved = normalizeMiniPoolPrefs({ page: 5, sortBy: "size_desc", hideBmp: false, targetCategoryId: 8, lastMode: "pool" });
  assert.deepEqual(resolveMiniPoolMode(saved.lastMode === "pool", true), { mode: "pool", fallback: false });
  assert.equal(saved.page, 5, "隐藏/回退是纯函数操作，不清空独立记忆");
  const leave = functionBody(miniView, "leavePoolForLibrary");
  assert.match(leave, /poolMode\.value = "library"/);
  assert.match(leave, /poolLastMode\.value = "library"/);
  const toggle = functionBody(miniView, "togglePoolVisible");
  assert.match(toggle, /poolVisible\.value = !poolVisible\.value/);
  assert.match(toggle, /savePoolVisible\(\)/);
  assert.match(toggle, /if \(hiddenActivePool\) leavePoolForLibrary\(\)/);
  assert.match(toggle, /scheduleReload\(0\)/);
  assert.doesNotMatch(leave + toggle, /poolPage\.value\s*=|poolSortBy\.value\s*=|poolHideBmp\.value\s*=|poolTargetCategoryId\.value\s*=/, "隐藏入口不重置池的页码、筛选或目标分类");
});

test("迷你窗淘金池独立页码：非搜索记住普通浏览页，搜索固定第 1 页；排序/隐藏 BMP 变化才重置普通页码", () => {
  assert.equal(resolveMiniPoolInitialPage(6, false), 6);
  assert.equal(resolveMiniPoolInitialPage(6, true), 1);
  assert.equal(resolveMiniPoolInitialPage(2.8, false), 2);
  for (const bad of [0, -1, Number.NaN, Number.POSITIVE_INFINITY, "8", null, undefined]) {
    assert.equal(resolveMiniPoolInitialPage(bad, false), 1);
  }
  const starting = { page: 9, sortBy: "mtime_desc", hideBmp: true, targetCategoryId: 4, lastMode: "pool" };
  assert.deepEqual(withMiniPoolFilterChange(starting, { sortBy: "size_desc" }), { ...starting, sortBy: "size_desc", page: 1 });
  assert.deepEqual(withMiniPoolFilterChange(starting, { hideBmp: false }), { ...starting, hideBmp: false, page: 1 });
  assert.deepEqual(withMiniPoolFilterChange(starting, { sortBy: "mtime_desc", hideBmp: true }), starting, "值未变不丢页码");
  assert.deepEqual(withMiniPoolFilterChange(starting, { sortBy: "invalid", hideBmp: "no" }), starting);
  assert.equal(starting.page, 9, "不原地修改旧偏好");
  // 实际接线：池偏好写入独立键；搜索中保存的是记住的普通浏览页而不是临时的第 1 页。
  const save = functionBody(miniView, "savePoolPrefs");
  assert.match(save, /localStorage\.setItem\(\s*MINI_POOL_PREFS_KEY/);
  assert.match(save, /page: isPoolSearching\(\) \? poolLastSearchRestorePage : poolPage\.value/);
  assert.match(save, /sortBy: poolSortBy\.value/);
  assert.match(save, /hideBmp: poolHideBmp\.value/);
  assert.match(save, /targetCategoryId: effectivePoolTarget\.value/);
  assert.doesNotMatch(save, /browsePersistence|currentPage|categoryId\.value|smartView\.value|saveBrowseState/, "池收藏/翻页不写主库浏览记忆");
  const applyFilter = functionBody(miniView, "applyPoolFilterChange");
  assert.match(applyFilter, /if \(!isPoolSearching\(\)\) poolLastSearchRestorePage = next\.page/);
  const queryChanged = functionBody(miniView, "onPoolQueryChanged");
  assert.match(queryChanged, /poolPage\.value = isPoolSearching\(\) \? 1 : resolveMiniPoolInitialPage\(poolLastSearchRestorePage, false\)/);
  assert.match(queryChanged, /if \(!isPoolSearching\(\)\) poolLastSearchRestorePage = poolPage\.value/);
});

test("迷你窗淘金池筛选接线：路径/关键词查询、默认隐藏 BMP、mtime_desc，使用独立当前页偏移且不请求全池探测", () => {
  const listInput = functionBody(miniView, "poolListInput");
  assert.match(listInput, /status: "pending" as const/);
  assert.match(listInput, /searchPath: query\.value\.trim\(\) \|\| null/);
  assert.match(listInput, /excludeFormats: poolHideBmp\.value \? \["bmp"\] : null/);
  assert.match(listInput, /sortBy: poolSortBy\.value/);
  assert.match(listInput, /limit: MINI_POOL_PAGE_SIZE/);
  assert.match(listInput, /offset/);
  assert.doesNotMatch(listInput, /animatedOnly|minWidth|minHeight|hideLargeScreenshots/, "迷你窗不把尺寸/动图过滤发给会前台探测的后端路径");
  const reload = functionBody(miniView, "reloadPool");
  assert.match(reload, /listCachePoolItems\(poolListInput\(\(requestedPage - 1\) \* MINI_POOL_PAGE_SIZE\)\)/);
  const warmup = functionBody(miniView, "startPoolThumbWarmup");
  assert.match(warmup, /for \(let cursor = 0; cursor < ids\.length; cursor \+= POOL_THUMB_CHUNK\)/);
  assert.match(warmup, /const chunk = ids\.slice\(cursor, cursor \+ POOL_THUMB_CHUNK\)/);
  assert.match(warmup, /ensurePoolThumbs\(chunk\)/);
  assert.doesNotMatch(warmup, /ensurePoolThumbs\(ids\)/, "不一次探测整页/整池，只分批补当前页缺预览");
  assert.match(reload, /startPoolThumbWarmup\(seq, result\.items\)/);
});

test("迷你窗淘金池发送接线：仅激活时调用 use_pool_item；不调用任何入库、收藏、分类、忽略接口", () => {
  assert.equal((miniView.match(/await usePoolItem\(/g) || []).length, 1, "整个迷你窗只有发送原图这一处调用");
  assert.equal((miniView.match(/await togglePoolFavorite\(/g) || []).length, 2, "旧悬浮角标 + 独立的图片显式拖放归类");
  assert.equal((miniView.match(/await togglePoolCategory\(/g) || []).length, 2, "旧悬浮角标 + 独立的图片显式拖放归类");
  assert.equal((miniView.match(/ignorePoolItems\(/g) || []).length, 1);
  const activate = functionBody(miniView, "activatePool");
  assert.match(activate, /const result = await usePoolItem\(item\.id\)/);
  assert.doesNotMatch(activate, /togglePool|ignorePoolItems|applyPoolToggleLocally|ensurePoolThumbs|promote|reloadPool|refreshFromLibrary|scheduleLibraryRefresh|currentPage\.value\s*=/, "直发不自动收入主库、不能触发库刷新或丢当前页");
  assert.match(activate, /if \(item\.status === "missing"\)/, "本地已知失效项直接提示，不调用后端");
  assert.match(activate, /isPoolSourceMissingError\(error\)/);
  assert.match(activate, /markPoolItemsMissing\(poolItems\.value, \[item\.id\]\)/);
  const ipc = readSource("src/api/miniIpc.ts");
  assert.match(ipc, /export function usePoolItem\(id: number\): Promise<UseStickerResult> \{\s*return invoke<UseStickerResult>\("use_pool_item", \{ id \}\);\s*\}/);
});

test("池卡拖放成功：原地转为 promoted 点亮已入库角标，不删卡、不重排、不点亮 missing", () => {
  const items = [
    makeItem({ id: 101, status: "pending" }),
    makeItem({ id: 102, status: "ignored" }),
    makeItem({ id: 103, status: "missing", promotedInLibrary: false, promotedIsFavorite: false, promotedCategoryIds: [] }),
    makeItem({ id: 104, status: "promoted", promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: [7] }),
  ];
  const next = markPoolItemsPromoted(items, [101, 103, 104, 999]);
  assert.deepEqual(next.map((item) => item.id), [101, 102, 103, 104], "不增删、不调换网格顺序");
  assert.deepEqual(next.map((item) => item.status), ["promoted", "ignored", "missing", "promoted"]);
  assert.equal(items[0].status, "pending", "不原地修改输入");
  assert.notEqual(next[0], items[0]);
  assert.equal(next[1], items[1], "未命中的卡片保持引用");
  assert.equal(next[2], items[2], "已失效卡片不能因拖放被点亮为已入库");
  assert.equal(next[3], items[3], "已是 promoted 的卡片幂等保持引用");
  const empty = markPoolItemsPromoted(items, []);
  assert.deepEqual(empty, items);
  assert.notEqual(empty, items, "空 ids 也返回浅拷贝，不意外共享顶层数组");
  assert.equal(empty[0], items[0]);
});

test("池卡拖入分类/收藏成功后：主库角标与已入库状态同时点亮，卡仍留在当前页可继续操作", () => {
  const items = [makeItem({ id: 111 }), makeItem({ id: 112 })];
  const categoryLit = applyPoolToggleLocally(items, [111], { kind: "category", categoryId: 7, lit: true });
  assert.equal(categoryLit[0].status, "pending", "仅乐观角标阶段尚未收到后端确认，不能冒充已落库");
  assert.equal(categoryLit[0].promotedInLibrary, true);
  assert.deepEqual(categoryLit[0].promotedCategoryIds, [7]);
  const categoryConfirmed = markPoolItemsPromoted(categoryLit, [111]);
  assert.deepEqual(categoryConfirmed.map((item) => item.id), [111, 112]);
  assert.equal(categoryConfirmed[0].status, "promoted");
  assert.equal(categoryConfirmed[0].promotedInLibrary, true);
  assert.equal(categoryConfirmed[0].promotedIsFavorite, false, "归入分类不强制收藏");
  assert.deepEqual(categoryConfirmed[0].promotedCategoryIds, [7]);
  assert.equal(categoryConfirmed[1], items[1], "邻卡引用和顺序不变");
  const favoriteLit = applyPoolToggleLocally(items, [112], { kind: "favorite", lit: true });
  const favoriteConfirmed = markPoolItemsPromoted(favoriteLit, [112]);
  assert.equal(favoriteConfirmed[1].status, "promoted");
  assert.equal(favoriteConfirmed[1].promotedInLibrary, true);
  assert.equal(favoriteConfirmed[1].promotedIsFavorite, true);
  assert.deepEqual(favoriteConfirmed[1].promotedCategoryIds, [], "收藏不强制塞进某个分类");
  assert.deepEqual(favoriteConfirmed.map((item) => item.id), [111, 112]);
  assert.equal(items[0].status, "pending");
  assert.equal(items[1].promotedInLibrary, false);
});

test("迷你窗淘金池卡片悬浮角标：仅 ⭐ 在 ❤️ 正上方两个按钮，无底部按钮栏；忽略仅在右键菜单", () => {
  const tile = readSource("src/components/MiniPoolTile.vue");
  const targetPos = tile.indexOf('class="mini-pool-badge-btn is-target"');
  const favPos = tile.indexOf('class="mini-pool-badge-btn is-favorite"');
  assert.ok(targetPos > 0 && favPos > targetPos, "模板顺序：⭐ 先于 ❤️");
  assert.equal((tile.match(/class="mini-pool-badge-btn/g) || []).length, 2, "卡片只有两个角标按钮");
  assert.match(tile, /:class="\{ 'is-lit': targetLit \}"/);
  assert.match(tile, /:class="\{ 'is-lit': favoriteLit \}"/);
  assert.match(tile, /@contextmenu\.prevent="onContextMenu"/);
  assert.doesNotMatch(tile, /忽略|ignorePoolItems/, "忽略不常驻卡片");
  assert.match(tile, /const showActions = computed\(\(\) => props\.selected && props\.keyboardActive\)/);
  assert.match(tile, /v-if="thumbSrc"/);
  assert.match(tile, /v-else class="mini-pool-placeholder"/);
  assert.doesNotMatch(tile, /usePoolItem|togglePoolFavorite|togglePoolCategory|ignorePoolItems|poolOriginalUrl/, "卡片不直接调接口，更不探测原图");
  const badgesRule = miniPoolCss.indexOf(".mini-pool-badges {");
  assert.ok(badgesRule > 0);
  const badgesCss = miniPoolCss.slice(badgesRule, badgesRule + 900);
  assert.match(badgesCss, /display:\s*none|visibility:\s*hidden|opacity:\s*0/);
  assert.match(badgesCss, /right:/);
  assert.match(badgesCss, /bottom:/);
  const badgesRuleBody = badgesCss.slice(0, badgesCss.indexOf("}"));
  assert.match(badgesRuleBody, /flex-direction:\s*column\s*;/, "列方向；⭐（模板在前）视觉上在 ❤️ 正上方");
  assert.doesNotMatch(badgesRuleBody, /column-reverse/, "不要反转，否则 ❤️ 会跑到上方");
  assert.match(miniPoolCss, /\.mini-pool-tile:hover \.mini-pool-badges/);
  assert.match(miniPoolCss, /\.mini-pool-tile\.show-actions \.mini-pool-badges/);
  assert.match(miniPoolCss, /\.mini-pool-badge-btn\.is-target\.is-lit \{[^}]*color:\s*#fbbf24/);
  assert.match(miniPoolCss, /\.mini-pool-badge-btn\.is-favorite\.is-lit \{[^}]*color:\s*#fb7185/);
  assert.match(badgesRuleBody, /background:\s*rgba\(8,\s*10,\s*18,\s*0\.72\)/, "深色半透明底托保证白底图上角标可辨");
  assert.match(miniPoolCss, /rgb\(17 19 29|rgba\(18,\s*20,\s*31|rgba\(17,\s*19,\s*29|rgba\(0,\s*0,\s*0/);
  const menuStart = miniView.indexOf('<template v-if="poolMenu">');
  assert.ok(menuStart >= 0, "找到淘金池右键菜单模板");
  const menuTemplate = miniView.slice(menuStart, menuStart + 1700);
  assert.match(menuTemplate, /class="mini-pool-context-backdrop"/);
  assert.match(menuTemplate, /class="mini-pool-context-item"/);
  assert.match(menuTemplate, /ignorePoolMenuItem/);
  assert.match(menuTemplate, /不删除 QQ 原始缓存|未删除 QQ 原始缓存/);
  const ignore = functionBody(miniView, "ignorePoolMenuItem");
  assert.match(ignore, /await ignorePoolItems\(\[id\]\)/);
  assert.doesNotMatch(ignore, /unlink|remove_file|std::fs|removePool|deletePool|\.splice\(/, "忽略只改索引状态，不做文件删除");
});

test("目标分类下拉：可记住任意真实分类，也允许不指定分类；无固定分类名", () => {
  const categories = [{ id: 3, name: "猫猫" }, { id: 9, name: "自定义名称" }];
  assert.equal(normalizePoolTargetCategory(9, categories), 9);
  assert.equal(normalizePoolTargetCategory(99, categories), null, "分类已删除/隐藏时安全回退");
  assert.equal(normalizePoolTargetCategory(null, categories), null);
  assert.equal(normalizePoolTargetCategory(undefined, categories), null);
  assert.equal(parsePoolTargetCategoryValue("9", categories), 9);
  assert.equal(parsePoolTargetCategoryValue("", categories), null);
  assert.equal(parsePoolTargetCategoryValue("3.5", categories), null);
  assert.equal(parsePoolTargetCategoryValue("99999999999999999999", categories), null);
  const targetHandler = functionBody(miniView, "onPoolTargetChange");
  assert.match(targetHandler, /parsePoolTargetCategoryValue\(target\.value, userCategories\.value\)/);
  assert.match(targetHandler, /poolTargetCategoryId\.value = next/);
  assert.match(targetHandler, /savePoolPrefs\(\)/);
  assert.doesNotMatch(targetHandler, /reloadPool|schedulePoolReload|poolItems\.value\s*=|poolPage\.value\s*=/, "切换目标仅实时刷新亮暗，不重载、不丢卡片/页码");
  const targetSection = miniView.slice(miniView.indexOf("mini-pool-target-note"), miniView.indexOf("mini-pool-target-note") + 500);
  assert.match(targetSection, /不强制|只收入主库|不指定/);
  assert.match(miniView, /v-model\.number="poolTargetCategoryId"|@change="onPoolTargetChange"/);
});

test("❤️ 只表达智能视图收藏：点亮不清空或新增自定义分类，熄灭也不从主库删除", () => {
  assert.equal(isPoolFavoriteLit(makeItem({ promotedInLibrary: true, promotedIsFavorite: true })), true);
  assert.equal(isPoolFavoriteLit(makeItem({ promotedInLibrary: false, promotedIsFavorite: true })), false, "未入库不算已收藏");
  assert.equal(isPoolFavoriteLit(makeItem({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: [1] })), false, "只在自定义分类不等于收藏");
  assert.equal(poolFavoriteNextState([makeItem({ promotedInLibrary: true, promotedIsFavorite: false })]), true);
  assert.equal(poolFavoriteNextState([makeItem({ promotedInLibrary: true, promotedIsFavorite: true })]), false);
  const fresh = makeItem();
  const [on] = applyPoolToggleLocally([fresh], [fresh.id], { kind: "favorite", lit: true });
  assert.equal(on.id, fresh.id);
  assert.equal(on.promotedInLibrary, true);
  assert.equal(on.promotedIsFavorite, true);
  assert.deepEqual(on.promotedCategoryIds, [], "❤️ 不强制归入任何分类");
  assert.equal(isPoolTargetLit(on, 42), false, "收藏不会点亮未选中的 ⭐ 目标分类");
  const [off] = applyPoolToggleLocally([on], [on.id], { kind: "favorite", lit: false });
  assert.equal(off.promotedInLibrary, true);
  assert.equal(off.promotedIsFavorite, false);
  assert.equal(off.status, "pending", "取消收藏不删除/不忽略池卡片");
  const inCat = makeItem({ promotedInLibrary: true, promotedIsFavorite: false, promotedCategoryIds: [10] });
  const [onAgain] = applyPoolToggleLocally([inCat], [inCat.id], { kind: "favorite", lit: true });
  assert.deepEqual(onAgain.promotedCategoryIds, [10], "保留已有分类");
  const [offAgain] = applyPoolToggleLocally([onAgain], [onAgain.id], { kind: "favorite", lit: false });
  assert.deepEqual(offAgain.promotedCategoryIds, [10], "熄灭只关收藏，不丢分类");
});

test("⭐ 联动当前目标分类：切换目标实时亮暗且互不串分类；不指定分类时仅收入主库", () => {
  const base = makeItem();
  const [inA] = applyPoolToggleLocally([base], [base.id], { kind: "category", categoryId: 10, lit: true });
  assert.equal(inA.promotedInLibrary, true);
  assert.deepEqual(inA.promotedCategoryIds, [10]);
  assert.equal(inA.promotedIsFavorite, false, "⭐ 不冒充 ❤️ 收藏");
  assert.equal(isPoolTargetLit(inA, 10), true);
  assert.equal(isPoolTargetLit(inA, 20), false, "切换到另一个目标分类，星标立即熄灭");
  assert.equal(isPoolTargetLit(inA, null), true, "不指定分类时，已在主库即点亮");
  assert.equal(isPoolTargetLit(base, null), false);
  assert.deepEqual(inA.promotedCategoryIds, [10], "查看其它目标是纯查询，不改数据");
  assert.equal(isPoolTargetLit(inA, 10), true, "切回原目标实时恢复点亮");
  const [inBoth] = applyPoolToggleLocally([inA], [inA.id], { kind: "category", categoryId: 20, lit: true });
  assert.deepEqual(inBoth.promotedCategoryIds, [10, 20]);
  const [outA] = applyPoolToggleLocally([inBoth], [inBoth.id], { kind: "category", categoryId: 10, lit: false });
  assert.deepEqual(outA.promotedCategoryIds, [20], "移出目标只移除该分类，不影响其它分类");
  assert.equal(isPoolTargetLit(outA, 10), false);
  assert.equal(isPoolTargetLit(outA, 20), true);
  const [nullLit] = applyPoolToggleLocally([base], [base.id], { kind: "category", categoryId: null, lit: true });
  assert.equal(nullLit.promotedInLibrary, true);
  assert.deepEqual(nullLit.promotedCategoryIds, [], "不指定分类时绝不绑定任何分类");
  assert.equal(nullLit.promotedIsFavorite, false);
  const [nullOff] = applyPoolToggleLocally([nullLit], [nullLit.id], { kind: "category", categoryId: null, lit: false });
  assert.equal(nullOff.promotedInLibrary, true, "不指定分类的熄灭不会删除主库表情");
  assert.equal(poolTargetNextState([nullLit], null), true, "null 目标始终是确保在主库");
  assert.equal(poolTargetNextState([inA], 10), false);
  assert.equal(poolTargetNextState([inA], 20), true);
  assert.equal(poolTargetNextState([base], 10), true);
});

test("❤️ 与 ⭐ 组合联动：同一张图可既收藏又属于多个分类，角标互不推导", () => {
  const row = [makeItem(), makeItem(), makeItem()];
  const id = row[1].id;
  let items = applyPoolToggleLocally(row, [id], { kind: "category", categoryId: 10, lit: true });
  items = applyPoolToggleLocally(items, [id], { kind: "favorite", lit: true });
  const card = items[1];
  assert.equal(isPoolFavoriteLit(card), true);
  assert.equal(isPoolTargetLit(card, 10), true);
  assert.equal(isPoolTargetLit(card, 20), false);
  assert.equal(card.promotedIsFavorite, true);
  assert.deepEqual(card.promotedCategoryIds, [10]);
  items = applyPoolToggleLocally(items, [id], { kind: "category", categoryId: 20, lit: true });
  assert.equal(isPoolTargetLit(items[1], 20), true);
  assert.equal(isPoolFavoriteLit(items[1]), true, "加入另一分类不影响收藏");
  items = applyPoolToggleLocally(items, [id], { kind: "category", categoryId: 10, lit: false });
  assert.equal(isPoolTargetLit(items[1], 20), true);
  assert.equal(isPoolFavoriteLit(items[1]), true);
  assert.equal(items.length, 3, "角标切换期间绝不删卡片或改变顺序");
  assert.equal(items[0], row[0]);
  assert.equal(items[2], row[2]);
  assert.equal(row[1].promotedInLibrary, false, "输入快照不被原地修改");
});

test("点击 ❤️/⭐ 后：不自动收起、不重置页码或选中、不重载网格，卡片保留且角标保持点亮", () => {
  for (const name of ["handlePoolFavorite", "handlePoolTarget"]) {
    const body = functionBody(miniView, name);
    assert.match(body, /applyPoolToggleLocally\(poolItems\.value, \[id\],/, name + " 先本地点亮同一张卡");
    assert.doesNotMatch(body, /miniIsOpen\s*=|win\.hide\(|hide_popup|toggle_mini_win|pin_mini|setPinned/, name + " 点击角标不收起/不改变窗口固定状态");
    assert.doesNotMatch(body, /reloadPool|schedulePoolReload|listCachePoolItems|startPoolThumbWarmup/, name + " 不重载导致卡片消失/网格前移");
    assert.doesNotMatch(body, /poolPage(?:Count|Input)?\.value\s*[+\-]?=|poolSelectedIndex\.value\s*[+\-]?=|poolTotal\.value\s*[+\-]?=|keyboardNavigated\.value\s*=/, name + " 不重置页码/选中");
    assert.doesNotMatch(body, /\.filter\(|\.slice\(|\.splice\(/, name + " 不在本画面删卡");
    assert.match(body, /markPoolItemsMissing\(poolItems\.value, \[id\]\)/, name + " 后端报告失效时仅标失效占位并保留卡片");
  }
  const favorite = functionBody(miniView, "handlePoolFavorite");
  assert.match(favorite, /const lit = poolFavoriteNextState\(\[item\]\)/);
  assert.match(favorite, /await togglePoolFavorite\(\[id\], lit\)/);
  const target = functionBody(miniView, "handlePoolTarget");
  assert.match(target, /const target = effectivePoolTarget\.value/);
  assert.match(target, /const lit = poolTargetNextState\(\[item\], target\)/);
  assert.match(target, /await togglePoolCategory\(\[id\], target, lit\)/);
  assert.match(target, /categoryId: target, lit/);
  assert.match(target, /if \(target === null && isPoolTargetLitNow\(item\)\)/, "不指定分类且已入库时幂等提示，不误取消入库");
  assert.match(miniPoolCss, /\.mini-pool-badge-btn\.is-(?:target|favorite)\.is-lit/);
});

test("失效缓存：占位文案明确；未知或失效原图错误可识别；标失效保留卡片并熄掉主库角标", () => {
  assert.equal(poolTilePlaceholder(makeItem({ status: "missing" })), "原缓存已被 QQ 清理");
  assert.equal(poolTilePlaceholder(makeItem({ status: "missing" }), { thumbBroken: true }), "原缓存已被 QQ 清理");
  assert.equal(poolTilePlaceholder(makeItem({ thumbAbsPath: null, width: null })), "预览准备中…");
  assert.equal(poolTilePlaceholder(makeItem({ thumbAbsPath: null, width: 0 })), "无法解码预览");
  assert.equal(poolTilePlaceholder(makeItem(), { thumbBroken: true }), "缩略图读取失败");
  assert.equal(poolTilePlaceholder(makeItem({ thumbAbsPath: null }), { thumbBroken: true }), "缩略图读取失败");
  assert.equal(poolTilePlaceholder(makeItem()), null);
  assert.equal(isPoolSourceMissingError({ code: "pool_file_missing", message: "该缓存原图已失效（可能已被 QQ 清理），无法发送" }), true);
  assert.equal(isPoolSourceMissingError({ message: "该缓存原图已失效（可能已被 QQ 清理），无法发送" }), true);
  assert.equal(isPoolSourceMissingError("原图已失效"), true);
  assert.equal(isPoolSourceMissingError({ code: "pool_item_not_found" }), false);
  assert.equal(isPoolSourceMissingError(new Error("clipboard_error")), false);
  assert.equal(isPoolSourceMissingError(null), false);
  assert.equal(isPoolSourceMissingError(undefined), false);
  const row = [makeItem(), makeItem({ promotedInLibrary: true, promotedIsFavorite: true, promotedCategoryIds: [3, 8] })];
  const id = row[1].id;
  const next = markPoolItemsMissing(row, [id]);
  assert.equal(next.length, 2);
  assert.equal(next[1].status, "missing");
  assert.equal(next[1].promotedInLibrary, false);
  assert.equal(next[1].promotedIsFavorite, false);
  assert.deepEqual(next[1].promotedCategoryIds, []);
  assert.equal(row[1].status, "pending", "不修改旧快照");
  assert.equal(next[0], row[0], "其它卡片原引用保留");
  assert.equal(poolTilePlaceholder(next[1]), "原缓存已被 QQ 清理");
});

test("右键菜单定位：四角与窄窗口都夹在视口内，不溢出遮挡到不可点", () => {
  const menu = { width: 232, height: 92 };
  const viewport = { width: 540, height: 640 };
  assert.deepEqual(clampPoolMenuPosition({ x: 120, y: 200 }, menu, viewport), { x: 120, y: 200 });
  assert.deepEqual(clampPoolMenuPosition({ x: 0, y: 0 }, menu, viewport), { x: 6, y: 6 });
  assert.deepEqual(clampPoolMenuPosition({ x: 9999, y: 9999 }, menu, viewport), { x: 540 - 232 - 6, y: 640 - 92 - 6 });
  assert.deepEqual(clampPoolMenuPosition({ x: -20, y: -5 }, menu, viewport), { x: 6, y: 6 });
  assert.deepEqual(clampPoolMenuPosition({ x: 100, y: 100 }, menu, { width: 180, height: 80 }), { x: 6, y: 6 }, "极小窗口也保持安全边距");
  assert.deepEqual(clampPoolMenuPosition({ x: 120, y: 200 }, menu, viewport, 10), { x: 120, y: 200 });
  assert.deepEqual(clampPoolMenuPosition({ x: 0, y: 0 }, menu, viewport, 10), { x: 10, y: 10 });
});

test("忽略后本地移除选中项：选中修正到合理邻项，不移到页首、不越界", () => {
  assert.equal(selectionAfterRemoval(5, 2, 8), 4, "移除前项后保持同一张卡仍选中");
  assert.equal(selectionAfterRemoval(2, 5, 8), 2, "移除后项不改变当前选中");
  assert.equal(selectionAfterRemoval(5, 5, 8), 5, "移除当前项优先选中原位置的下一项");
  assert.equal(selectionAfterRemoval(9, 9, 9), 8, "移除末项选中新的末项");
  assert.equal(selectionAfterRemoval(2, 2, 2), 1);
  assert.equal(selectionAfterRemoval(0, 0, 1), 0);
  assert.equal(selectionAfterRemoval(0, 0, 0), -1, "空页没有选中项");
  assert.equal(selectionAfterRemoval(1, 0, 0), -1);
  assert.equal(selectionAfterRemoval(-1, 3, 5), 0);
  const ignore = functionBody(miniView, "ignorePoolMenuItem");
  assert.match(ignore, /if \(changed > 0\)/);
  assert.match(ignore, /selectionAfterRemoval\(poolSelectedIndex\.value, currentIndex, next\.length\)/);
  assert.match(ignore, /poolTotal\.value = Math\.max\(0, poolTotal\.value - 1\)/);
});

test("键盘/侧键接线：全局监听只在本迷你窗文档，Alt+←/→ 与侧键三/四翻页，其他键放行不干扰外部程序", () => {
  const keyHandler = functionBody(miniView, "onWindowKeydown");
  const altBlock = keyHandler.slice(keyHandler.indexOf("const altDelta"), keyHandler.indexOf("if (sending.value) return"));
  assert.match(altBlock, /resolveMiniAltPageIntent\(/);
  assert.match(altBlock, /event\.preventDefault\(\)/);
  assert.match(altBlock, /event\.stopPropagation\(\)/);
  assert.match(altBlock, /!event\.repeat && !sending\.value/);
  assert.match(altBlock, /poolMode\.value === "pool"\) turnPoolPage\(altDelta\)/);
  assert.match(altBlock, /else if \(pageMode\.value === "pagination"\) turnPage\(altDelta\)/);
  assert.ok(keyHandler.indexOf("resolveMiniAltPageIntent") < keyHandler.indexOf("if (sending.value) return"), "发送中仍吞掉 Alt+方向，不泄漏给 WebView 历史导航");
  const mouseHandler = functionBody(miniView, "onWindowMouseButton");
  assert.match(mouseHandler, /resolveMiniMousePageIntent\(/);
  assert.match(mouseHandler, /event\.preventDefault\(\)/);
  assert.match(mouseHandler, /event\.stopPropagation\(\)/);
  assert.match(mouseHandler, /event\.type !== "mousedown" \|\| sending\.value/);
  assert.match(mouseHandler, /turnPoolPage\(delta\)/);
  assert.match(mouseHandler, /turnPage\(delta\)/);
  for (const eventName of ["keydown", "mousedown", "mouseup", "auxclick"]) {
    assert.ok(miniView.includes('window.addEventListener("' + eventName + '", onWindow' + (eventName === "keydown" ? "Keydown" : "MouseButton") + ', true)'), "注册捕获监听：" + eventName);
    assert.ok(miniView.includes('window.removeEventListener("' + eventName + '", onWindow' + (eventName === "keydown" ? "Keydown" : "MouseButton") + ', true)'), "卸载清理监听：" + eventName);
  }
  const arrowCall = keyHandler.slice(keyHandler.indexOf("const arrowIntent"));
  assert.match(arrowCall, /searchInputFocused: target === searchInput\.value/);
  assert.match(arrowCall, /searchQuery: query\.value/);
  assert.match(arrowCall, /itemCount: inPool \? poolItems\.value\.length : items\.value\.length/);
  assert.match(arrowCall, /if \(arrowIntent === "move-selection"\)/);
  assert.match(arrowCall, /moveGridSelection\(/);
  assert.doesNotMatch(arrowCall.slice(0, arrowCall.indexOf('if (key === "Enter")')), /turnPage\(|turnPoolPage\(|goToPage\(|goToPoolPage\(/, "方向键路由绝不触发翻页");
});

test("迷你窗快捷键提示同步：去掉旧的裸左右键翻页说法，保留 Enter 发送与 Alt/侧键翻页提示", () => {
  for (const stale of ["上一页（PageUp / ←）", "下一页（PageDown / →）", "←/→ 翻页", "/←→ 翻页", "←→ 页码"]) {
    assert.ok(!miniView.includes(stale), "残留旧提示：" + stale);
  }
  assert.doesNotMatch(miniView, /(?<!Alt\+)←→ 翻页/, "允许 Alt+←→ 翻页提示，但不能再出现裸左右键翻页");
  assert.ok(miniView.includes('title="上一页（Alt+← / 鼠标侧键 3）"'));
  assert.ok(miniView.includes('title="下一页（Alt+→ / 鼠标侧键 4）"'));
  assert.ok(miniView.includes('title="上一页（PageUp / Alt+← / 鼠标侧键 3）"'));
  assert.ok(miniView.includes('title="下一页（PageDown / Alt+→ / 鼠标侧键 4）"'));
  assert.ok(miniView.includes("四向键选图（搜索框有文字时 ←/→ 移动光标）· Enter 发送"));
  assert.ok(miniView.includes("单击或 Enter 直发缓存原图（不入库）"));
  assert.ok(miniView.includes("Alt+←/→ 或鼠标侧键 3/4 翻页"));
  assert.ok(miniView.includes("鼠标侧键 3/4 翻页（PageUp / PageDown 亦可），四向键选图"));
  assert.ok(miniView.includes("悬停或选中显示 ⭐❤️ 角标"));
});

test("进入/离开池的浏览位置互斥：池不响应主库分类 watch，返回精选时即使视图键相同也重新加载真实页", () => {
  const watchStart = miniView.indexOf("watch([smartView, categoryId, selectedTagId]");
  assert.ok(watchStart >= 0, "找到主库浏览条件 watch");
  const watchBlock = miniView.slice(watchStart, miniView.indexOf("const poolPageInputEl", watchStart));
  assert.match(watchBlock, /if \(poolMode\.value === "pool"\) return/);
  for (const name of ["selectSmart", "selectCategory"]) {
    const body = functionBody(miniView, name);
    assert.match(body, /const leavingPool = poolMode\.value === "pool"/);
    assert.match(body, /if \(leavingPool\)/);
    assert.match(body, /scheduleReload\(0\)/);
  }
  const changedStart = miniView.indexOf('listen("library://changed"');
  assert.ok(changedStart >= 0, "找到 library://changed 监听");
  const messageHandler = miniView.slice(changedStart, miniView.indexOf("await listen", changedStart + 10));
  const messageCode = messageHandler.replace(/\/\/[^\n]*/g, "");
  assert.match(messageCode, /if \(poolMode\.value === "pool"\) \{\s*renderedDirty = true;\s*void refreshCategories\(\);\s*return;\s*\}/, "池内收到库变化只刷分类目标，不重载/清空当前网格");
  const poolBranch = messageCode.slice(messageCode.indexOf('if (poolMode.value === "pool")'), messageCode.indexOf("if (Date.now()"));
  assert.doesNotMatch(poolBranch, /reloadPool|scheduleLibraryRefresh|poolItems\.value\s*=/, "池内库变化不重载、不清空当前池网格");
});

test("只有迷你窗关闭 WebView 浏览器快捷键：Alt+←/→ 与鼠标侧键不会被 WebView2 历史导航抢先处理", () => {
  const config = JSON.parse(readSource("src-tauri/tauri.conf.json"));
  const main = config.app.windows.find((w) => w.label === "main");
  const mini = config.app.windows.find((w) => w.label === "mini");
  assert.ok(main && mini);
  assert.equal(mini.browserAcceleratorKeys, false);
  assert.equal(main.browserAcceleratorKeys, undefined, "不影响主窗口原有行为");
});
