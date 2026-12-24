// @vitest-environment happy-dom
// 主窗口导出 / 完整备份对话框的真实组件交互测试：只模拟系统文件选择器与 Tauri 桥接，不接触文件或正式数据。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import LibraryExportDialog from "../src/components/LibraryExportDialog.vue";
import LibraryBackupDialog from "../src/components/LibraryBackupDialog.vue";

const harness = vi.hoisted(() => ({
  listeners: new Map(),
  unlistenCalls: [],
  open: vi.fn(),
  preview: vi.fn(),
  startExport: vi.fn(),
  startBackup: vi.fn(),
  cancel: vi.fn(),
  openOutput: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event, handler) => {
    harness.listeners.set(event, handler);
    const off = vi.fn();
    harness.unlistenCalls.push(off);
    return off;
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: (...args) => harness.open(...args) }));
vi.mock("../src/api/ipc", async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
    previewLibraryExport: (...args) => harness.preview(...args),
    startLibraryExport: (...args) => harness.startExport(...args),
    startLibraryBackup: (...args) => harness.startBackup(...args),
    cancelLibraryOperation: (...args) => harness.cancel(...args),
    openOutputDirectory: (...args) => harness.openOutput(...args),
  };
});

function deferred() {
  let resolve; let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
function button(wrapper, label) {
  const hit = wrapper.findAll("button").find((node) => node.text().includes(label));
  if (!hit) throw new Error("找不到按钮：" + label);
  return hit;
}
const categories = [
  { id: 2, name: "红心❤️收藏", icon: "❤️", sortOrder: 10, createdAt: 1, updatedAt: 1, stickerCount: 3 },
  { id: 7, name: "猫猫⭐", icon: "⭐", sortOrder: 20, createdAt: 1, updatedAt: 1, stickerCount: 4 },
];
const previewDto = {
  stickerCount: 5, availableStickerCount: 4, copyCount: 6, availableCopyCount: 5, missingCount: 1, totalBytes: 4096,
  categoryName: "猫猫⭐", cutoffMs: null, timeBasis: "created_at",
};
const reportDto = {
  totalStickers: 5, exported: 3, missing: 1, failed: 1, exportedFiles: 4, plannedFiles: 5, totalBytes: 2048, elapsedMs: 1250,
  destination: "C:/fake-export/chosen", cancelled: false, manifestWritten: true, manifestFileName: "MemeDock-导出清单.json",
  issues: [{ stickerId: 9, label: "旧表情.png", reason: "原图缺失" }, { stickerId: 10, label: "失败.gif", reason: "写入失败" }],
};
const backupDto = {
  backupDir: "C:/fake-export/MemeDock-Backup-20261223-140000Z", fileCount: 25, totalBytes: 1572864, elapsedMs: 1250,
  stickerCount: 18, activeStickerCount: 15, schemaVersion: 8,
};
const wrappers = [];
function mountDialog(component, options) {
  const wrapper = mount(component, options);
  wrappers.push(wrapper);
  return wrapper;
}

beforeEach(() => {
  vi.clearAllMocks();
  harness.listeners.clear();
  harness.unlistenCalls.length = 0;
  harness.open.mockResolvedValue(" C:/fake-export/chosen ");
  harness.preview.mockResolvedValue(previewDto);
  harness.cancel.mockResolvedValue(true);
  harness.openOutput.mockResolvedValue(undefined);
});
afterEach(() => {
  while (wrappers.length) wrappers.pop().unmount();
});

describe("主窗口导出表情包对话框（真实挂载）", () => {
  it("按当前分类/多选生成实时预览，时间依据为入库时间；自定义日期、目录布局与开始导出参数一致", async () => {
    const pending = deferred();
    harness.startExport.mockReturnValue(pending.promise);
    const wrapper = mountDialog(LibraryExportDialog, {
      props: { categories, initialScope: "category", initialCategoryId: 7, initialStickerIds: [3, 3, 5] },
      attachTo: document.body,
    });
    await flushPromises();
    expect(harness.preview).toHaveBeenLastCalledWith({ scope: "category", categoryId: 7, stickerIds: [], timeFilter: "all", customSinceMs: null }, "by_category");
    expect(wrapper.text()).toContain("按入库时间筛选");
    expect(wrapper.text()).toContain("预计导出 4 张表情");
    expect(wrapper.text()).toContain("无分类表情统一放在导出根目录");
    // 尚未选择目标文件夹：允许点击，但入口自身防呆拦截且不发任何导出命令。
    await button(wrapper, "开始导出").trigger("click");
    await flushPromises();
    expect(harness.startExport).not.toHaveBeenCalled();
    expect(wrapper.text()).toContain("请先选择导出文件夹。");

    await button(wrapper, "仅收藏").trigger("click");
    await flushPromises();
    expect(harness.preview).toHaveBeenLastCalledWith({ scope: "favorites", categoryId: null, stickerIds: [], timeFilter: "all", customSinceMs: null }, "by_category");
    await button(wrapper, "平铺到同一目录").trigger("click");
    await flushPromises();
    expect(harness.preview.mock.calls.at(-1)[1]).toBe("flat");

    const callsBeforeCustom = harness.preview.mock.calls.length;
    await wrapper.find("#export-time-filter").setValue("custom");
    await flushPromises();
    expect(harness.preview.mock.calls.length).toBe(callsBeforeCustom); // 空日期直接拦在本地，不发 IPC
    expect(wrapper.text()).not.toContain("预计导出");
    expect(wrapper.text()).toContain("请选择自定义起始日期。");
    expect(button(wrapper, "开始导出").attributes("disabled")).toBeDefined();

    await wrapper.find("input[type=date]").setValue("2026-02-03");
    await flushPromises();
    const expectedSince = new Date(2026, 1, 3, 0, 0, 0, 0).getTime();
    expect(harness.preview).toHaveBeenLastCalledWith({ scope: "favorites", categoryId: null, stickerIds: [], timeFilter: "custom", customSinceMs: expectedSince }, "flat");

    await button(wrapper, "选择文件夹…").trigger("click");
    await flushPromises();
    expect(harness.open).toHaveBeenCalledWith({ directory: true, multiple: false, title: "选择导出文件夹" });
    expect(wrapper.text()).toContain("C:/fake-export/chosen");
    expect(button(wrapper, "开始导出").attributes("disabled")).toBeUndefined();
    await button(wrapper, "开始导出").trigger("click");
    await flushPromises();
    expect(harness.startExport).toHaveBeenCalledTimes(1);
    const req = harness.startExport.mock.calls[0][0];
    expect(req).toMatchObject({
      filter: { scope: "favorites", categoryId: null, stickerIds: [], timeFilter: "custom", customSinceMs: expectedSince },
      destination: "C:/fake-export/chosen", layout: "flat", includeManifest: true,
    });
    expect(req.operationId).toMatch(/^export-/);
    expect(wrapper.text()).toContain("正在导出…");
    expect(wrapper.text()).toContain("0 / 5 张 · 0%");
    expect(wrapper.text()).toContain("期间其它主库操作会暂时等待");
    expect(wrapper.text()).not.toContain("开始导出");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(wrapper.emitted("close")).toBeUndefined();

    const progress = harness.listeners.get("export://progress");
    expect(typeof progress).toBe("function");
    progress({ payload: { operationId: "export-not-mine", phase: "exporting", processed: 5, total: 5, exported: 5, missing: 0, failed: 0 } });
    await flushPromises();
    expect(wrapper.text()).toContain("0 / 5 张 · 0%");
    progress({ payload: { operationId: req.operationId, phase: "exporting", processed: 3, total: 5, exported: 2, missing: 1, failed: 0 } });
    await flushPromises();
    expect(wrapper.text()).toContain("3 / 5 张 · 60%");
    expect(wrapper.text()).toContain("已导出 2 张 · 缺失 1 张 · 失败 0 张");

    await button(wrapper, "取消导出").trigger("click");
    await flushPromises();
    expect(harness.cancel).toHaveBeenCalledWith(req.operationId);
    expect(wrapper.text()).toContain("正在取消并清理本次已写文件…");
    expect(button(wrapper, "正在取消…").attributes("disabled")).toBeDefined();
    pending.resolve(reportDto);
    await flushPromises();
    expect(wrapper.text()).not.toContain("正在导出…");
    expect(wrapper.text()).toContain("导出完成，部分表情已跳过");
    expect(wrapper.find("[aria-label=导出结果]").text()).toContain("已导出");
    expect(wrapper.emitted("notify").at(-1)).toEqual(["导出完成：已导出 3 张，缺失跳过 1 张，失败 1 张。", "warning"]);
    expect(button(wrapper, "打开导出目录").exists()).toBe(true);
    await button(wrapper, "打开导出目录").trigger("click");
    await flushPromises();
    expect(harness.openOutput).toHaveBeenCalledWith(reportDto.destination);
  });

  it("取消竞态：后端确认清理后展示取消结果且不提供打开目录，只撤销未完成的本次导出", async () => {
    const pending = deferred();
    harness.startExport.mockReturnValue(pending.promise);
    harness.open.mockResolvedValue("C:/fake-export/cancelled");
    const wrapper = mountDialog(LibraryExportDialog, { props: { categories }, attachTo: document.body });
    await flushPromises();
    expect(harness.preview).toHaveBeenCalledWith({ scope: "all", categoryId: null, stickerIds: [], timeFilter: "all", customSinceMs: null }, "by_category");
    await button(wrapper, "选择文件夹…").trigger("click");
    await button(wrapper, "开始导出").trigger("click");
    await flushPromises();
    const opId = harness.startExport.mock.calls[0][0].operationId;
    await button(wrapper, "取消导出").trigger("click");
    await flushPromises();
    expect(harness.cancel).toHaveBeenCalledWith(opId);
    pending.resolve({ ...reportDto, exported: 0, missing: 0, failed: 0, exportedFiles: 0, totalBytes: 0, elapsedMs: 20, cancelled: true, manifestWritten: false, manifestFileName: null, issues: [] });
    await flushPromises();
    expect(wrapper.text()).toContain("已取消导出");
    expect(wrapper.text()).toContain("已经写出的未完成文件已清理");
    expect(wrapper.text()).not.toContain("导出完成，部分表情已跳过");
    expect(wrapper.text()).not.toContain("打开导出目录");
    expect(harness.openOutput).not.toHaveBeenCalled();
    expect(harness.cancel).toHaveBeenCalledTimes(1);
    expect(wrapper.emitted("notify").at(-1)).toEqual(["已取消导出，本次未完成的文件已清理。", "info"]);
  });

  it("取消请求发送失败时保留运行并允许重试，后端报错后释放界面且可再次导出", async () => {
    const pending = deferred();
    harness.startExport.mockReturnValue(pending.promise);
    harness.cancel.mockRejectedValueOnce("桥接暂不可用");
    harness.open.mockResolvedValue("C:/fake-export/retry");
    const wrapper = mountDialog(LibraryExportDialog, { props: { categories }, attachTo: document.body });
    await flushPromises();
    await button(wrapper, "选择文件夹…").trigger("click");
    await button(wrapper, "开始导出").trigger("click");
    await flushPromises();
    await button(wrapper, "取消导出").trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("取消请求发送失败：桥接暂不可用，导出仍在进行中。");
    expect(wrapper.text()).toContain("正在导出…");
    expect(button(wrapper, "取消导出").attributes("disabled")).toBeUndefined();
    pending.reject("目标位置空间不足");
    await flushPromises();
    expect(wrapper.text()).toContain("目标位置空间不足");
    expect(wrapper.text()).not.toContain("正在导出…");
    expect(wrapper.emitted("notify").at(-1)).toEqual(["导出未完成：目标位置空间不足", "error"]);
    expect(button(wrapper, "开始导出").exists()).toBe(true);
  });
});

describe("主窗口完整备份对话框（真实挂载）", () => {
  it("独立调用完整备份；进度只采纳当前任务，完成后汇报文件数/体积/耗时并可打开备份目录", async () => {
    const pending = deferred();
    harness.startBackup.mockReturnValue(pending.promise);
    const wrapper = mountDialog(LibraryBackupDialog, { props: {}, attachTo: document.body });
    await flushPromises();
    expect(button(wrapper, "开始备份").attributes("disabled")).toBeDefined();
    expect(wrapper.text()).toContain("不包含淘金池缩略图、QQ 原始缓存、调试日志或本机路径配置");
    await button(wrapper, "选择位置…").trigger("click");
    await flushPromises();
    expect(harness.open).toHaveBeenCalledWith({ directory: true, multiple: false, title: "选择备份保存位置" });
    expect(wrapper.text()).toContain("C:/fake-export/chosen");
    await button(wrapper, "开始备份").trigger("click");
    await flushPromises();
    expect(harness.startBackup).toHaveBeenCalledTimes(1);
    const [dest, opId] = harness.startBackup.mock.calls[0];
    expect(dest).toBe("C:/fake-export/chosen");
    expect(opId).toMatch(/^backup-/);
    expect(harness.startExport).not.toHaveBeenCalled();
    expect(wrapper.text()).toContain("正在生成运行中一致的主库快照…");
    expect(wrapper.text()).toContain("准备快照");
    expect(wrapper.text()).toContain("期间其它主库操作会暂时等待");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(wrapper.emitted("close")).toBeUndefined();
    const progress = harness.listeners.get("backup://progress");
    expect(typeof progress).toBe("function");
    progress({ payload: { operationId: "backup-foreign", phase: "copying", processed: 25, total: 25 } });
    await flushPromises();
    expect(wrapper.text()).not.toContain("25 / 25 个文件");
    progress({ payload: { operationId: opId, phase: "snapshot", processed: 2, total: 4 } });
    await flushPromises();
    expect(wrapper.text()).toContain("2 / 4 个文件 · 50%");
    progress({ payload: { operationId: opId, phase: "copying", processed: 4, total: 4 } });
    await flushPromises();
    expect(wrapper.text()).toContain("正在复制主库原图与缩略图…");
    expect(wrapper.text()).toContain("4 / 4 个文件 · 100%");
    pending.resolve(backupDto);
    await flushPromises();
    const result = wrapper.find("[aria-label=完整备份结果]");
    expect(result.exists()).toBe(true);
    expect(result.text()).toContain("25");
    expect(result.text()).toContain("MB");
    expect(result.text()).toContain(backupDto.backupDir);
    expect(result.text()).toContain("共 18 张（其中正常浏览 15 张，回收站 3 张）");
    expect(result.text()).toContain("数据格式版本：8");
    expect(result.text()).toContain("1.3 秒");
    expect(wrapper.emitted("notify").at(-1)[0]).toContain("完整备份完成：共 25 个文件");
    expect(wrapper.emitted("notify").at(-1)[1]).toBe("success");
    await button(wrapper, "打开备份目录").trigger("click");
    await flushPromises();
    expect(harness.openOutput).toHaveBeenCalledWith(backupDto.backupDir);
    await button(wrapper, "完成").trigger("click");
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("主动取消后直到后端确认清理前保持进行中；确认取消才显示已取消，恢复可再次备份", async () => {
    const pending = deferred();
    harness.startBackup.mockReturnValue(pending.promise);
    const wrapper = mountDialog(LibraryBackupDialog, { props: {}, attachTo: document.body });
    await button(wrapper, "选择位置…").trigger("click");
    await button(wrapper, "开始备份").trigger("click");
    await flushPromises();
    const opId = harness.startBackup.mock.calls[0][1];
    await button(wrapper, "取消备份").trigger("click");
    await flushPromises();
    expect(harness.cancel).toHaveBeenCalledWith(opId);
    expect(wrapper.text()).toContain("正在取消并清理半成品…");
    expect(button(wrapper, "正在取消…").attributes("disabled")).toBeDefined();
    expect(wrapper.find("[aria-label=完整备份结果]").exists()).toBe(false);
    pending.reject("已取消备份，未留下临时文件");
    await flushPromises();
    expect(wrapper.text()).toContain("已取消完整备份");
    expect(wrapper.text()).toContain("临时半成品已清理，当前主库和已有备份没有被改动");
    expect(wrapper.text()).not.toContain("正在取消并清理半成品…");
    expect(wrapper.emitted("notify").at(-1)).toEqual(["已取消完整备份，未完成的半成品已清理。", "info"]);
    expect(harness.openOutput).not.toHaveBeenCalled();
    expect(button(wrapper, "开始备份").attributes("disabled")).toBeUndefined();
  });

  it("取消请求失败时保持任务运行并提示；空间/权限等真正失败按错误汇报，不显示完成结果", async () => {
    const pending = deferred();
    harness.startBackup.mockReturnValue(pending.promise);
    harness.cancel.mockRejectedValueOnce("通信中断");
    const wrapper = mountDialog(LibraryBackupDialog, { props: {}, attachTo: document.body });
    await button(wrapper, "选择位置…").trigger("click");
    await button(wrapper, "开始备份").trigger("click");
    await flushPromises();
    await button(wrapper, "取消备份").trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("取消请求发送失败：通信中断，备份仍在进行中。");
    expect(button(wrapper, "取消备份").attributes("disabled")).toBeUndefined();
    expect(wrapper.text()).toContain("正在生成运行中一致的主库快照…");
    pending.reject("目标磁盘空间不足，完整备份已中止");
    await flushPromises();
    expect(wrapper.text()).toContain("备份未完成");
    expect(wrapper.text()).toContain("目标磁盘空间不足，完整备份已中止");
    expect(wrapper.find("[aria-label=完整备份结果]").exists()).toBe(false);
    expect(wrapper.emitted("notify").at(-1)).toEqual(["完整备份未完成：目标磁盘空间不足，完整备份已中止", "error"]);
    expect(button(wrapper, "开始备份").attributes("disabled")).toBeUndefined();
  });
});
