// @vitest-environment happy-dom
// 淘金池缩略图三态回退、首次补全与显式刷新：只模拟 Tauri IPC，不接触文件或真实数据。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import PoolView from "../src/components/PoolView.vue";

const harness = vi.hoisted(() => ({
  list: vi.fn(),
  ensure: vi.fn(),
  toggleFavorite: vi.fn(),
}));

vi.mock("../src/api/ipc", async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
    listCachePoolItems: (...args) => harness.list(...args),
    ensurePoolThumbs: (...args) => harness.ensure(...args),
    poolThumbUrl: (item) => (item.thumbAbsPath ? `thumb://${item.thumbAbsPath}` : null),
    poolOriginalUrl: (item) => `original://${item.originalPath}`,
    togglePoolFavorite: (...args) => harness.toggleFavorite(...args),
  };
});

function item(id, overrides = {}) {
  const abs = `C:/fake-data/pool_thumbs/${id}.webp`;
  return {
    id,
    sourceId: null,
    bucketKind: "emoji_recv",
    originalPath: `C:/fake-cache/${id}.png`,
    fileSize: 128,
    mtimeMs: 1700000000000 + id,
    format: "png",
    isAnimated: false,
    width: 48,
    height: 48,
    thumbRelPath: `pool_thumbs/${id}.webp`,
    thumbAbsPath: abs,
    status: "promoted",
    promotedStickerId: id,
    promotedInLibrary: true,
    promotedIsFavorite: false,
    promotedCategoryIds: [],
    lastSeenAt: 1700000000000,
    createdAt: 1700000000000,
    ...overrides,
  };
}

function page(items) {
  return {
    items,
    total: items.length,
    summary: {
      pending: items.filter((it) => it.status === "pending").length,
      promoted: items.filter((it) => it.status === "promoted").length,
      ignored: 0,
      missing: items.filter((it) => it.status === "missing").length,
      total: items.length,
      byBucket: [{ bucketKind: "emoji_recv", count: items.length }],
    },
  };
}

const wrappers = [];
function mountPool() {
  const wrapper = mount(PoolView, { props: { categories: [] }, attachTo: document.body });
  wrappers.push(wrapper);
  return wrapper;
}
function cardImage(wrapper, id) {
  return wrapper.find(`article[data-marquee-card-id="${id}"] img`);
}
function refreshButton(wrapper) {
  return wrapper.find('button[title^="刷新淘金池列表"]');
}

beforeEach(() => {
  vi.clearAllMocks();
  harness.ensure.mockResolvedValue({ generated: 0, failed: 0 });
  harness.toggleFavorite.mockResolvedValue({ changed: 0, promoted: 0, alreadyExisted: 0, missing: 0, failed: 0 });
});
afterEach(() => {
  while (wrappers.length) wrappers.pop().unmount();
});

describe("淘金池缩略图补全与三态兜底（真实挂载 PoolView）", () => {
  it("首次补全放行无 thumbAbsPath 但 width 非 0 的旧行，跳过 width=0 与 missing", async () => {
    const legacy = item(1, { thumbRelPath: null, thumbAbsPath: null, width: 64, height: 64 });
    const failedBefore = item(2, { thumbRelPath: null, thumbAbsPath: null, width: 0, height: 0 });
    const good = item(3);
    const missing = item(4, { status: "missing", thumbRelPath: null, thumbAbsPath: null });
    harness.list.mockResolvedValue(page([legacy, failedBefore, good, missing]));
    harness.ensure.mockResolvedValue({ generated: 1, failed: 0 });

    mountPool();
    await flushPromises();
    await flushPromises();

    expect(harness.ensure).toHaveBeenCalledTimes(1);
    expect(harness.ensure).toHaveBeenCalledWith([1], false);
  });

  it("缩略图读取失败后按需回退原图，原图也失败才显示错误，且不会来回循环", async () => {
    harness.list.mockResolvedValue(page([item(1)]));
    const wrapper = mountPool();
    await flushPromises();

    let img = cardImage(wrapper, 1);
    expect(img.attributes("src")).toBe("thumb://C:/fake-data/pool_thumbs/1.webp");
    await img.trigger("error");
    await flushPromises();

    expect(harness.ensure).toHaveBeenCalledTimes(1);
    expect(harness.ensure).toHaveBeenCalledWith([1], false);
    img = cardImage(wrapper, 1);
    expect(img.attributes("src")).toBe("original://C:/fake-cache/1.png");

    await img.trigger("error");
    await flushPromises();
    expect(cardImage(wrapper, 1).exists()).toBe(false);
    expect(wrapper.find('article[data-marquee-card-id="1"]').text()).toContain("原图也无法读取");
    expect(harness.ensure).toHaveBeenCalledTimes(1);
  });

  it("width=0 历史失败行默认不自动重试：直接回退原图，原图失败提示无法解码预览", async () => {
    const failedBefore = item(2, { thumbRelPath: null, thumbAbsPath: null, width: 0, height: 0 });
    harness.list.mockResolvedValue(page([failedBefore]));
    const wrapper = mountPool();
    await flushPromises();
    await flushPromises();

    expect(harness.ensure).not.toHaveBeenCalled();
    const img = cardImage(wrapper, 2);
    expect(img.attributes("src")).toBe("original://C:/fake-cache/2.png");
    await img.trigger("error");
    await flushPromises();
    expect(cardImage(wrapper, 2).exists()).toBe(false);
    expect(wrapper.find('article[data-marquee-card-id="2"]').text()).toContain("无法解码预览");
    expect(harness.ensure).not.toHaveBeenCalled();
  });

  it("刷新清空失败缓存并对当前页非 missing 条目 forceRetry，失败提示可见且成功项恢复缩略图", async () => {
    let current = [
      item(1),
      item(2, { thumbRelPath: null, thumbAbsPath: null, width: 0, height: 0 }),
      item(3, { status: "missing", thumbRelPath: null, thumbAbsPath: null }),
    ];
    harness.list.mockImplementation(async () => page(current.map((it) => ({ ...it }))));
    const wrapper = mountPool();
    await flushPromises();

    // 先让 1 号缩略图报错进入 brokenThumbs + 原图兜底（后台校验返回 0/0）。
    await cardImage(wrapper, 1).trigger("error");
    await flushPromises();
    expect(cardImage(wrapper, 1).attributes("src")).toBe("original://C:/fake-cache/1.png");
    expect(harness.ensure).toHaveBeenLastCalledWith([1], false);

    harness.list.mockClear();
    harness.ensure.mockReset();
    harness.ensure.mockImplementation(async (_ids, forceRetry) => {
      expect(forceRetry).toBe(true);
      current = current.map((it) =>
        it.id === 1
          ? item(1, { thumbRelPath: "pool_thumbs/rebuilt/1.webp", thumbAbsPath: "C:/fake-data/pool_thumbs/rebuilt/1.webp" })
          : it,
      );
      return { generated: 1, failed: 1 };
    });

    await refreshButton(wrapper).trigger("click");
    await flushPromises();
    await flushPromises();

    expect(harness.ensure).toHaveBeenCalledTimes(1);
    expect(harness.ensure.mock.calls[0][0]).toEqual([1, 2]);
    expect(harness.ensure.mock.calls[0][1]).toBe(true);
    expect(cardImage(wrapper, 1).attributes("src")).toBe("thumb://C:/fake-data/pool_thumbs/rebuilt/1.webp");
    expect(cardImage(wrapper, 2).attributes("src")).toBe("original://C:/fake-cache/2.png");
    const alert = wrapper.find('[role="alert"]');
    expect(alert.exists()).toBe(true);
    expect(alert.text()).toContain("重建或读取失败");
    expect(alert.text()).toContain("无法解码预览");
    expect(wrapper.emitted("notify")?.at(-1)?.[1]).toBe("warning");
  });

  it("刷新请求被拒绝时界面显示错误并撤销已请求标记，后续刷新可再次重试", async () => {
    harness.list.mockResolvedValue(page([item(1)]));
    harness.ensure.mockRejectedValueOnce("桥接暂不可用");
    const wrapper = mountPool();
    await flushPromises();
    expect(harness.ensure).not.toHaveBeenCalled();

    await refreshButton(wrapper).trigger("click");
    await flushPromises();
    const alert = wrapper.find('[role="alert"]');
    expect(alert.exists()).toBe(true);
    expect(alert.text()).toContain("缩略图补全失败：桥接暂不可用");
    expect(wrapper.emitted("notify")?.at(-1)?.[1]).toBe("error");

    harness.ensure.mockResolvedValue({ generated: 0, failed: 0 });
    await refreshButton(wrapper).trigger("click");
    await flushPromises();
    expect(harness.ensure).toHaveBeenCalledTimes(2);
    expect(harness.ensure).toHaveBeenLastCalledWith([1], true);
  });
});
