import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { MINI_DROP_KEEP_OPEN_MS, MINI_LONG_PRESS_MS, MINI_PRESS_MOVE_TOLERANCE_PX, planMiniImageDrop, parseMiniDropTarget, reorderVisibleIds } from "../src/utils/miniInteractions.ts";

// 这些是集成回归：检查真实 Vue/Rust 接线；手势算法与拖放计划本身由 miniInteractions.test.mjs 覆盖。
// 仅读取仓库源文件；不启动应用、不访问正式库、不读取任何 QQ 缓存。
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const compact = (source) => source.replace(/\s+/g, " ").trim();
const miniView = read("src/MiniView.vue");
const miniCss = read("src/mini.css");
const app = read("src/App.vue");
function functionBody(source, name) {
  const start = source.indexOf("function " + name + "(");
  assert.ok(start >= 0, "找不到函数 " + name);
  let depth = 0;
  let open = -1;
  for (let i = start; i < source.length; i++) {
    if (source[i] === "{") { if (open < 0) open = i; depth++; }
    else if (source[i] === "}") { depth--; if (open >= 0 && depth === 0) return source.slice(start, i + 1); }
  }
  assert.fail("函数未闭合：" + name);
}
function body(name) { return compact(functionBody(miniView, name)); }
function has(source, text, message) { assert.ok(compact(source).includes(compact(text)), message ?? ("缺少: " + text)); }
function matches(source, pattern, message) { assert.ok(pattern.test(source), message ?? ("不匹配: " + pattern)); }
function notMatches(source, pattern, message) { assert.ok(!pattern.test(source), message ?? ("不应匹配: " + pattern)); }
function lacks(source, text, message) { assert.ok(!compact(source).includes(compact(text)), message ?? ("不应出现: " + text)); }
function walk(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const absolute = path.join(dir, entry.name);
    return entry.isDirectory() ? walk(absolute) : [absolute];
  });
}

test("调整一：界面与前端接口不含剪贴板入库、秒存入口，历史来源标签并未误删", () => {
  const files = walk(path.join(root, "src")).filter((file) => /\.(ts|vue|js)$/.test(file));
  const forbidden = /importClipboard|import_clipboard|pasteFromClipboard|quickSave|quick_save|粘贴入库|剪贴板入库|秒存/;
  for (const file of files) assert.doesNotMatch(fs.readFileSync(file, "utf8"), forbidden, "残留剪贴板入库术语：" + path.relative(root, file));
  const api = read("src/api/ipc.ts");
  notMatches(api, /export function (?:importClipboard|quickSave)|invoke\(["'](?:import_clipboard|quick_save)/);
  has(api, 'export function importFiles( paths: string[], categoryId: number | null = null, sourceType: "manual" | "drag" = "manual", ): Promise<ImportReport>');
  has(api, 'return invoke<ImportReport>("import_files", { paths, categoryId, sourceType });');
  matches(api, /export function importFolder\(/);
  matches(api, /export function importDroppedFiles\(/);
  const ui = read("src/utils/ui.ts");
  matches(ui, /clipboard:\s*"旧版导入"/);
  const lib = read("src-tauri/src/lib.rs");
  notMatches(lib, /import_clipboard|quick_save/);
  notMatches(read("src-tauri/src/commands/sticker_cmd.rs"), /fn import_clipboard|fn paste_from_clipboard/);
  notMatches(read("src-tauri/Cargo.toml"), /clipboard-manager/);
  notMatches(read("package.json"), /clipboard-manager/);
});

test("调整一：主库复制原图、迷你窗及池发送仍写剪贴板，自动粘贴和正常发图未被误伤", () => {
  const copy = compact(functionBody(app, "copyDetail"));
  has(copy, "await copyStickerToClipboard(d.id)");
  has(copy, "已复制原图到剪贴板");
  has(app, '<button type="button" class="inline-flex items-center gap-1 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2 py-1.5 text-[11px] text-zinc-300 transition hover:border-indigo-400/60 hover:text-white" title="把原图复制到剪贴板" @click="copyDetail">');
  const ipc = read("src/api/ipc.ts");
  has(ipc, "export function copyStickerToClipboard(id: number): Promise<void>");
  has(ipc, "invoke<void>(\"copy_sticker_to_clipboard\", { id })");
  const rust = read("src-tauri/src/commands/sticker_cmd.rs");
  matches(rust, /pub fn copy_sticker_to_clipboard\(state: State<'_, AppState>, id: i64\)/);
  has(rust, "platform::write_sticker_clipboard(Path::new(&path), ClipboardMode::FileDrop)");
  const miniRust = read("src-tauri/src/commands/mini_cmd.rs");
  assert.equal((miniRust.match(/platform::write_sticker_clipboard\(/g) ?? []).length, 2, "主库 mini 发送与淘金池发送仍各有写剪贴板路径");
  has(miniRust, "platform::write_sticker_clipboard(&file_path, clipboard_mode)");
  has(miniRust, "platform::write_sticker_clipboard(&original_path, plan.clipboard_mode)");
  has(miniView, "const autoPaste = ref(true)");
  has(miniView, "void saveMiniSettings({ autoPaste: next });");
  has(miniView, 'aria-label="发送后自动粘贴"');
  has(body("activate"), "if (sending.value || imageGesture.value || dropPending.value || suppressImageClick) return;");
  has(body("activate"), "const result = await useSticker(item.id);");
  has(body("activate"), "if (trailingSuppressMs > 0) suppressAutoHide(trailingSuppressMs);");
  has(body("activatePool"), "if (sending.value || disposed || poolMode.value !== \"pool\" || imageGesture.value || dropPending.value || suppressImageClick) return;");
  has(body("activatePool"), "const result = await usePoolItem(item.id);");
  has(miniView, "window.addEventListener(\"keydown\", onWindowKeydown, true);");
});

test("调整一：旧 clipboard 来源仍保留为只读标签，兼容测试只用临时库", () => {
  const importer = read("src-tauri/src/core/importer.rs");
  has(importer, '"clipboard" => "clipboard"');
  const start = importer.indexOf("fn legacy_clipboard_rows_remain_fully_manageable_in_temporary_library()");
  assert.ok(start > 0);
  const legacy = importer.slice(start);
  const bodyText = legacy.slice(0, legacy.indexOf("\n    }\n}") + 3);
  has(bodyText, "let env = TestEnv::new();");
  has(bodyText, "UPDATE stickers SET source_type = 'clipboard'");
  has(bodyText, "queries::search(");
  has(bodyText, "queries::record_sticker_use(");
  has(bodyText, "queries::delete_stickers(");
  has(bodyText, "queries::restore_stickers(");
  notMatches(bodyText, /MemeDockData|Tencent Files|QQ\\|write_sticker_clipboard|set_clipboard/);
});

test("调整二：淘金池按钮在智能视图之后、自定义分类之前，无自定义分类或隐藏视图也不改固定区", () => {
  const navStart = miniView.indexOf('ref="tabsRef"');
  const nav = miniView.slice(navStart, miniView.indexOf("</nav>", navStart));
  const smart = nav.indexOf('v-for="tab in viewTabs"');
  const poolTemplate = nav.indexOf('<template v-if="poolVisible">');
  const pool = nav.indexOf('class="mini-tab mini-tab-smart mini-pool-tab"');
  const personal = nav.indexOf('v-for="category in displayCategories"');
  assert.ok(smart >= 0 && smart < poolTemplate && poolTemplate < pool && pool < personal, "DOM 顺序应为 智能视图 → 独立淘金池条件节点 → 个人分类");
  notMatches(nav.slice(poolTemplate, personal), /data-sort-id|v-for="category/);
  matches(nav.slice(pool, personal), /class="mini-pool-tab-svg"/);
  has(nav.slice(pool, personal), "QQ 淘金池");
  has(nav.slice(pool, personal), '<span class="mini-pool-tag">缓存</span>');
  has(nav.slice(pool, personal), 'data-tab-key="pool"');
  has(nav.slice(pool, personal), 'data-drop-kind="forbidden"');
  has(nav.slice(pool, personal), "@click=\"selectPool\"");
  // 淘金池不在 displayCategories 派生过程中，也不依赖个人分类数量。
  const categoryStart = miniView.indexOf("const displayCategories = computed");
  const categoryEnd = miniView.indexOf("/** 全部分类面板", categoryStart);
  assert.ok(categoryStart > 0 && categoryEnd > categoryStart);
  const categoryDerivation = compact(miniView.slice(categoryStart, categoryEnd));
  assert.ok(categoryDerivation.includes("categories.value .filter((category) => !category.isHidden && !hiddenCategoryIds.value.includes(category.id))"));
  notMatches(categoryDerivation, /pool|淘金池/i);
  const tabs = body("onTabsPointerDown");
  has(tabs, "onSortPointerDown(\"tab\", event)");
  const sortDown = body("onSortPointerDown");
  has(sortDown, "sortItemSelector(kind)");
  has(body("sortItemSelector"), "kind === \"tab\" ? \".mini-tab-category\" : \".mini-tag-pill\"");
  has(sortDown, "root.contains(target)");
  has(sortDown, "Number.isSafeInteger(sourceId)");
  notMatches(sortDown, /selectPool|selectCategory\(|togglePool|reorderPool/);
});

test("调整三：排序采用独立长按状态机，短按放行原生 click，真正拖动才吞松手后的 click", () => {
  assert.equal(MINI_LONG_PRESS_MS, 420);
  assert.equal(MINI_PRESS_MOVE_TOLERANCE_PX, 7);
  const down = body("onSortPointerDown");
  has(down, "if (disposed || sortGesture.value || sortCommitBusy || imageGesture.value || dropPending.value) return;");
  has(down, "if (kind === \"tab\" && suppressTabClick) return;");
  has(down, "if (kind === \"tag\" && suppressTagClick) return;");
  has(down, "gesture.press.phase !== \"pending\"");
  has(down, "reduceMiniPress(gesture.press, { type: \"hold\" }, MINI_PRESS_MOVE_TOLERANCE_PX)");
  has(down, "if (next.phase !== \"dragging\")");
  has(down, "}, MINI_LONG_PRESS_MS);");
  const move = body("onSortPointerMove");
  has(move, "if (next.phase === \"cancelled\") endSortGesture(false);");
  has(move, "if (gesture.press.phase !== \"dragging\") return;");
  has(move, "event.preventDefault();");
  has(move, "updateSortCandidate(gesture);");
  const up = body("onSortPointerUp");
  has(up, "// 短按：不进入排序、不吞 click，让原生按钮正常切换视图/标签。");
  has(up, "endSortGesture(false);");
  has(up, "event.preventDefault();");
  has(up, "endSortGesture(true);");
  has(up, "if (targetId !== null && targetId !== sourceId) void commitSort(kind, sourceId, targetId, placeAfter);");
  const end = body("endSortGesture");
  assert.ok(end.indexOf("if (wasDragging) settleGestureAutoHide();") < end.indexOf("if (suppressClick) {"), "只有实际拖动才结算保护并开启 click 守卫");
  has(end, 'if (kind === "tab") suppressTabClick = true; else suppressTagClick = true;');
  const click = body("onWindowClickCapture");
  has(click, "if (!suppressImageClick && !suppressTabClick && !suppressTagClick) return;");
  has(click, "event.preventDefault();");
  has(click, "event.stopImmediatePropagation();");
  notMatches(click, /useSticker|activate\(|selectCategory\(|selectTag\(/);
  const tagsDown = body("onTagPointerDown");
  has(tagsDown, 'onSortPointerDown("tag", event)');
});

test("调整三：排序只提交所属整个列表的持久顺序，隐藏槽位不丢；失败回滚并给出错误提示", () => {
  const commit = body("commitSort");
  has(commit, "const allIds = previousCategories.map((category) => category.id);");
  has(commit, "const visibleIds = displayCategories.value.map((category) => category.id);");
  has(commit, "const nextIds = reorderVisibleIds(allIds, visibleIds, sourceId, targetId, placeAfter);");
  has(commit, "const saved = await reorderCategories(nextIds);");
  has(commit, "categories.value = saved;");
  has(commit, "const allIds = previousTags.map((tag) => tag.id);");
  has(commit, "const nextIds = reorderVisibleIds(allIds, allIds, sourceId, targetId, placeAfter);");
  has(commit, "const saved = await reorderTags(nextIds);");
  has(commit, "tags.value = saved;");
  has(commit, "categories.value = previousCategories;");
  has(commit, "showToast(\"保存分类顺序失败：\" + errorMessage(error), \"error\");");
  has(commit, "tags.value = previousTags;");
  has(commit, "showToast(\"保存标签顺序失败：\" + errorMessage(error), \"error\");");
  // 模拟可见区仅 [B, D]，原始 [A, B, C, D]：把 D 放到 B 前，隐藏 A/C 留在各自槽位。
  assert.deepEqual(reorderVisibleIds([1, 2, 3, 4], [2, 4], 4, 2, false), [1, 4, 3, 2]);
  assert.deepEqual(reorderVisibleIds([1, 2, 3, 4], [2, 4], 2, 4, true), [1, 4, 3, 2]);
  const ipc = read("src/api/ipc.ts");
  has(ipc, "export function reorderCategories(ids: number[]): Promise<CategoryDto[]>");
  has(ipc, "export function reorderTags(ids: number[]): Promise<TagDto[]>");
  has(ipc, 'invoke<TagDto[]>("reorder_tags", { ids })');
  const rust = read("src-tauri/src/commands/sticker_cmd.rs");
  has(rust, "pub fn reorder_tags(app: AppHandle, state: State<'_, AppState>, ids: Vec<i64>) -> Result<Vec<TagDto>, AppError> {");
  has(rust, "queries::reorder_tags(&db, &ids)");
  const nav = miniView.slice(miniView.indexOf('ref="tabsRef"'), miniView.indexOf("</nav>", miniView.indexOf('ref="tabsRef"')));
  has(nav, ':data-sort-id="category.id"');
  has(miniView, ':data-sort-id="tag.id"');
  matches(miniCss, /\.mini-sort-ghost\s*\{[^}]*position:\s*fixed/);
  matches(miniCss, /\.mini-sort-indicator\s*\{[^}]*position:\s*absolute/);
  matches(miniCss, /\.is-sort-source\s*\{[^}]*opacity:/);
});

function dropPlan(origin, target, membership = {}) { return planMiniImageDrop(origin, target, membership); }

test("调整四：收藏/自定义分类/标签为接收目标；池、常用、最近、全部禁止，已归属给出轻量提示", () => {
  for (const label of ["QQ 淘金池", "常用", "最近", "全部", "随机"]) {
    const plan = dropPlan("library", { kind: "forbidden", id: null, label }, { categoryIds: [1], isFavorite: false, tagIds: [] });
    assert.equal(plan.canDrop, false, label);
    assert.equal(plan.action, "forbidden", label);
  }
  const fav = { kind: "favorite", id: null, label: "收藏" };
  assert.equal(dropPlan("pool", fav).action, "favorite");
  assert.equal(dropPlan("pool", fav).canDrop, true);
  assert.equal(dropPlan("pool", fav).hint, "松手放入「收藏」");
  assert.equal(dropPlan("library", fav, { isFavorite: true }).action, "already");
  assert.equal(dropPlan("library", fav, { isFavorite: true }).hint, "已在「收藏」中");
  const cat = { kind: "category", id: 3, label: "猫猫" };
  assert.equal(dropPlan("pool", cat).action, "assign-category");
  assert.equal(dropPlan("pool", cat).canDrop, true);
  assert.equal(dropPlan("pool", cat).hint, "松手放入「猫猫」");
  assert.equal(dropPlan("library", cat, { categoryIds: [1, 3] }).action, "already");
  assert.equal(dropPlan("library", cat, { categoryIds: [1, 3] }).hint, "已在「猫猫」中");
  assert.equal(dropPlan("library", cat, { categoryIds: [1] }).action, "assign-category");
  const tag = { kind: "tag", id: 8, label: "开心" };
  assert.equal(dropPlan("pool", tag).action, "add-tag");
  assert.equal(dropPlan("pool", tag).canDrop, true);
  assert.equal(dropPlan("pool", tag).hint, "松手放入「开心」");
  assert.equal(dropPlan("library", tag, { tagIds: [8] }).action, "already");
  assert.equal(dropPlan("library", tag, { tagIds: [8] }).hint, "已在「开心」中");
  assert.equal(parseMiniDropTarget("pool", "pool", "QQ 淘金池")?.kind, "forbidden");
  assert.equal(parseMiniDropTarget("unknown", "3", "x")?.kind, "forbidden");
  assert.equal(parseMiniDropTarget("category", "-1", "坏分类")?.kind, "forbidden");
});

test("调整四：图片手势独立于发送/排序，长按阈值保护；短按仍走原生 click 发图", () => {
  assert.equal(MINI_LONG_PRESS_MS, 420);
  const down = body("onMainPointerDown");
  has(down, "if (disposed || imageGesture.value || sortGesture.value || sortCommitBusy || dropPending.value || suppressImageClick) return;");
  has(down, "if (!isPrimaryPress(event.button, event.isPrimary) || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;");
  has(down, "if (sending.value || dragging.value || dragImporting.value || settingsOpen.value || categoryMenuOpen.value || poolMenu.value) return;");
  has(down, "const tile = target?.closest<HTMLElement>(\".mini-tile\") ?? null;");
  has(down, "if (!tile || target?.closest(\"button, input, select, textarea, a\")) return;");
  has(down, 'const origin: MiniDropOrigin = poolMode.value === "pool" ? "pool" : "library";');
  has(down, "if (!item || item.id !== Number(tile.dataset.poolId)) return;");
  has(down, "if (!sticker || sticker.id !== Number(tile.dataset.stickerId)) return;");
  has(down, "reduceMiniPress(gesture.press, { type: \"hold\" }, MINI_PRESS_MOVE_TOLERANCE_PX)");
  has(down, "suppressAutoHide(300_000);");
  has(down, "}, MINI_LONG_PRESS_MS);");
  notMatches(down, /useSticker|usePoolItem|miniIsOpen\s*=|hideMiniWindow|win\.hide\(|win\.blur\(/);
  const move = body("onImagePointerMove");
  has(move, "if (next.phase === \"cancelled\") endImageGesture(false);");
  has(move, "if (gesture.press.phase !== \"dragging\") return;");
  has(move, "event.preventDefault();");
  has(move, "updateImageDropTarget(gesture, gesture.press.x, gesture.press.y);");
  const up = body("onImagePointerUp");
  has(up, "// 未达到长按时长：让原生 click 照常触发单击发送，不改变焦点。");
  has(up, "endImageGesture(false);");
  has(up, "void performImageDrop(commit);");
  notMatches(up, /useSticker|usePoolItem|hideMiniWindow|closePoolMenu|selectCategory|selectSmart|selectPool|win\.blur/);
  const guard = body("armImageClickGuard");
  has(guard, "suppressImageClick = true;");
  has(guard, "imageClickResetTimer = window.setTimeout(() => { suppressImageClick = false;");
  notMatches(functionBody(miniView, "onMainPointerDown"), /focus\(|blur\(/);
  // 原生发送仍走子卡片的 click/Enter → 组件 activate 事件；未改为 pointerup 驱动。
  has(miniView, '<VirtualStickerGrid ref="gridRef"');
  has(miniView, '@activate="onGridActivate"');
  has(miniView, '@activate="onPoolGridActivate"');
  has(read("src/components/VirtualStickerGrid.vue"), 'emit("activate", index);');
  has(read("src/components/MiniStickerTile.vue"), '@click="onActivate"');
  has(read("src/components/MiniPoolTile.vue"), '@click="emit(\'activate\', index)"');
  has(functionBody(read("src/components/MiniPoolTile.vue"), "onKeydown"), 'if (event.key === "Enter" || event.key === " ") {');
  has(body("onWindowKeydown"), "if (imageGesture.value) {");
  has(body("onWindowKeydown"), "if (key === \"Escape\" && !event.repeat) cancelImageGesture();");
});

test("调整四：库内拖入追加分类/标签或标星，不顶旧分类；已存在不重复写库，失败回滚", () => {
  const lib = body("performLibraryImageDrop");
  has(lib, "if (current.categoryIds.includes(catId)) {");
  has(lib, "showToast(\"已在「\" + target.label + \"」中\", \"success\");");
  has(lib, "categoryIds: [...item.categoryIds, catId]");
  has(lib, "const updated = await batchUpdateStickers({ ids: [sourceId], categoryIds: [catId] });");
  has(lib, "showToast(\"已加入「\" + target.label + \"」\", \"success\");");
  has(lib, "items.value = items.value.map((item) => (item.id === sourceId ? { ...item, ...previous } : item));");
  has(lib, "if (current.isFavorite) {");
  has(lib, "showToast(\"已在「收藏」中\", \"success\");");
  has(lib, "replaceFavorite(sourceId, true);");
  has(lib, "const updated = await updateSticker({ id: sourceId, isFavorite: true });");
  has(lib, "replaceFavorite(sourceId, false);");
  has(lib, "if (current.tags.some((tag) => tag.id === tagId)) {");
  has(lib, "tags: [...item.tags, optimisticTag]");
  has(lib, "const updated = await batchUpdateStickers({ ids: [sourceId], addTagIds: [tagId] });");
  has(lib, "showToast(\"已打上「\" + target.label + \"」\", \"success\");");
  has(lib, "items.value = items.value.map((item) => (item.id === sourceId ? { ...item, tags: previousTags } : item));");
  notMatches(lib, /categoryIds:\s*\[catId\]\s*\}\s*as|removeTagIds|isFavorite:\s*false|isFavorite:\s*!|splice\(|reload|activate/);
});

test("调整四：池内拖入主库并角标原地点亮，不重载/移除/关窗；池标签重复或失败不误标", () => {
  const perform = body("performImageDrop");
  has(perform, "if (!target || target.kind === \"forbidden\" || target.id === null && target.kind !== \"favorite\") return;");
  has(perform, "if (dropPending.value) return;");
  has(perform, "dropPending.value = true;");
  has(perform, "if (commit.origin === \"pool\") await performPoolImageDrop(commit.sourceId, target);");
  has(perform, "else await performLibraryImageDrop(commit.sourceId, target);");
  has(perform, "suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);");
  assert.ok(perform.includes("finally") && perform.includes("if (!disposed) suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);"));
  assert.equal(MINI_DROP_KEEP_OPEN_MS, 3000);
  const pool = body("performPoolImageDrop");
  has(pool, "if (result.missing > 0) {");
  has(pool, "const result: PoolToggleResult = await togglePoolCategory([sourceId], catId, true);");
  has(pool, "poolItems.value = markPoolItemsPromoted(poolItems.value, [sourceId]);");
  has(pool, "const result: PoolToggleResult = await togglePoolFavorite([sourceId], true);");
  has(pool, "const result = await tagPoolItem(sourceId, tagId);");
  has(pool, "if (result.missing > 0) {");
  has(pool, "else if (result.failed > 0) {");
  has(pool, "const alreadyTagged = result.alreadyTagged > 0 || (result.changed === 0 && result.promoted === 0);");
  has(pool, "poolItems.value = poolItems.value.map((item) => item.id === sourceId ? {");
  has(pool, "promotedStickerId: result.stickerId ?? item.promotedStickerId,");
  has(pool, "promotedInLibrary: true,");
  has(pool, "status: item.status === \"missing\" ? item.status : \"promoted\",");
  has(pool, "poolAppliedTags.value = { ...poolAppliedTags.value, [sourceId]: [...applied, { id: tagId, name: target.label, color }] };");
  has(pool, "showToast(\"已收入主库并打上「\" + target.label + \"」\", \"success\");");
  has(pool, "showToast(\"已在「\" + target.label + \"」中\", \"success\");");
  has(pool, "restorePoolBadgeFields(sourceId, snapshot);");
  notMatches(pool, /splice\(|filter\(|reloadPool|refreshPool|miniIsOpen\s*=|hideMiniWindow|win\.hide\(|selectPool|selectCategory|selectSmart|nextPage|setPoolPage|poolPage\.value\s*=|\.blur\(/);
  has(miniView, '<MiniPoolGrid ref="poolScrollRef"');
  const tile = read("src/components/MiniPoolTile.vue");
  has(tile, 'class="mini-pool-applied-tags"');
  has(tile, 'v-for="tag in appliedTags.slice(0, 2)"');
  has(tile, 'class="mini-pool-applied-name">{{ tag.name }}');
});

test("调整四：高分屏用指针视口坐标 + elementFromPoint，命中靠 data 属性而非缓存矩形；目标悬停/禁止样式明确", () => {
  const update = body("updateImageDropTarget");
  has(update, "const under = document.elementFromPoint(x, y);");
  has(update, "const targetEl = under?.closest<HTMLElement>(\"[data-drop-kind]\") ?? null;");
  has(update, "parseMiniDropTarget(targetEl.dataset.dropKind, targetEl.dataset.dropId ?? null, targetEl.dataset.dropLabel ?? \"\")");
  has(update, "planMiniImageDrop(gesture.origin, parsed, imageMembership(gesture));");
  has(body("onImagePointerMove"), "updateImageDropTarget(gesture, gesture.press.x, gesture.press.y);");
  const classes = body("dropVisualClass");
  has(classes, "if (!imageDragging.value) return {};");
  has(classes, 'return { "is-drop-muted": true, "is-drop-blocked": sameTarget };');
  has(classes, "kind === \"category\" || kind === \"tag\" ? active.id === id && active.label === label : active.label === label");
  has(classes, "imageGesture.value?.plan.action !== \"already\"");
  matches(miniCss, /\.mini-image-ghost\s*\{[^}]*position:\s*fixed[^}]*pointer-events:\s*none/);
  matches(miniCss, /\.mini-tab\.is-drop-muted/);
  matches(miniCss, /\.mini-tab\.is-drop-ready\.is-drop-hover\s*\{[^}]*transform:/);
  matches(miniCss, /\.mini-tag-pill\.is-drop-ready\.is-drop-hover\s*\{[^}]*transform:/);
  matches(miniCss, /\.mini-tab\.is-drop-muted\s*\{[^}]*opacity:\s*0\.27;[^}]*filter:\s*grayscale/);
  matches(miniCss, /\.mini-tab\.is-drop-muted\.is-drop-blocked,[^{]*\{[^}]*transform:\s*none/);
  matches(miniCss, /\.mini-tag-pill\.is-drop-muted\s*\{[^}]*opacity:\s*0\.28;[^}]*filter:\s*grayscale/);
  matches(miniCss, /@media \(prefers-reduced-motion: reduce\)/);
  // 不可接收项不得携带分类/标签/收藏的 data-drop 接收标记。
  has(miniView, 'data-drop-kind="forbidden"');
  assert.ok(miniView.includes("data-drop-id=\"recent\"") === false, "最近视图不应挂载图片接收 id");
});

test("调整四：释放手势后的保窗保护只保留 3 秒尾部，不残留长按时的 5 分钟失焦屏蔽", () => {
  const suppress = body("suppressAutoHide");
  has(suppress, "if (suppressTimer !== undefined && suppressUntil >= until) return;");
  has(body("settleGestureAutoHide"), "clearAutoHideSuppression(); suppressAutoHide(MINI_DROP_KEEP_OPEN_MS);");
  const sortEnd = body("endSortGesture");
  has(sortEnd, "const wasDragging = gesture.press.phase === \"dragging\";");
  has(sortEnd, "if (wasDragging) settleGestureAutoHide();");
  const imageEnd = body("endImageGesture");
  has(imageEnd, "const wasDragging = gesture?.press.phase === \"dragging\";");
  has(imageEnd, "if (wasDragging) settleGestureAutoHide();");
  const pendingUp = body("onImagePointerUp").slice(0, body("onImagePointerUp").indexOf("if (gesture.press.phase !== \"dragging\") return;"));
  assert.ok(pendingUp.includes("endImageGesture(false)"));
  assert.ok(!pendingUp.includes("settleGestureAutoHide"));
  has(body("handleFocusChanged"), "if (!openedOnce.value || pinned.value || sending.value || isAutoHideSuppressed()) return;");
  has(body("pollForegroundOnce"), "if (sending.value || dragging.value || dragImporting.value || sortGesture.value || imageGesture.value || isAutoHideSuppressed()) return;");
  // 确认这些静态断言不是仅凭注释里的名称命中。
  assert.ok(!suppress.includes("MINI_DROP_KEEP_OPEN_MS"));
});
