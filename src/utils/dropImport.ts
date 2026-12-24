// 外部拖入的纯规则：视图/侧栏命中 -> 本次目标 -> 浮层文案 -> 结果提示。
// 这里不访问数据库，也不改写视图；后端只按传入目标做追加，回收站记录另由后端保护。
import type {
  DropDuplicateDetail,
  DropImportReport,
  DropImportTarget,
  ImportReport,
  SmartView,
} from "../types/models";

export type DropPlanSource = "grid" | "sidebar";
export type DropPlanKind = "category" | "tag" | "favorite" | "view";
export type DropFallback = "trash" | "pool" | null;

export interface DropPlan {
  source: DropPlanSource;
  kind: DropPlanKind;
  /** 分类名 / 标签名（多个用顿号连接）/ 收藏 / 主库。 */
  label: string;
  tagNames: string[];
  target: DropImportTarget;
  /** 浮层里的目标说明，直接告诉用户本次会补挂什么。 */
  detail: string;
  fallback: DropFallback;
}

export interface DropViewContext {
  qqPoolActive: boolean;
  smartView: SmartView;
  categoryId: number | null;
  selectedTagIds: number[];
  categories: { id: number; name: string }[];
  tags: { id: number; name: string }[];
}

export type SidebarDropHit =
  | { zone: "category"; id: number; name: string }
  | { zone: "tag"; id: number; name: string }
  | { zone: "favorite" };

function emptyTarget(): DropImportTarget {
  return { categoryId: null, tagIds: [], favorite: false };
}

function existingUniqueIds(ids: number[], available: { id: number }[]): number[] {
  const known = new Set(available.map((item) => item.id));
  const seen = new Set<number>();
  const result: number[] = [];
  for (const id of ids) {
    if (!Number.isInteger(id) || !known.has(id) || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
  }
  return result;
}

/** 把 DOM 上的 drop-zone/data-id 映射为侧栏目标；装饰图标或未知 id 不构成投递目标。 */
export function sidebarDropHitFromDataset(
  zone: string | null | undefined,
  id: number | null | undefined,
  categories: { id: number; name: string }[],
  tags: { id: number; name: string }[],
): SidebarDropHit | null {
  if (zone === "favorite") return { zone: "favorite" };
  if (zone !== "category" && zone !== "tag") return null;
  if (typeof id !== "number" || !Number.isInteger(id)) return null;
  if (zone === "category") {
    const category = categories.find((item) => item.id === id);
    return category ? { zone: "category", id: category.id, name: category.name } : null;
  }
  const tag = tags.find((item) => item.id === id);
  return tag ? { zone: "tag", id: tag.id, name: tag.name } : null;
}

/** 侧栏直接投放：只认悬停的这一个目标，不继承当前视图的分类、标签或收藏。 */
export function planForSidebarDrop(hit: SidebarDropHit): DropPlan {
  if (hit.zone === "category") {
    return {
      source: "sidebar",
      kind: "category",
      label: hit.name,
      tagNames: [],
      target: { categoryId: hit.id, tagIds: [], favorite: false },
      detail: "只加入此分类，保留图片已有的其它分类与标签",
      fallback: null,
    };
  }
  if (hit.zone === "tag") {
    return {
      source: "sidebar",
      kind: "tag",
      label: hit.name,
      tagNames: [hit.name],
      target: { categoryId: null, tagIds: [hit.id], favorite: false },
      detail: `收入主库并打上标签「${hit.name}」，不强制分类`,
      fallback: null,
    };
  }
  return {
    source: "sidebar",
    kind: "favorite",
    label: "收藏",
    tagNames: [],
    target: { categoryId: null, tagIds: [], favorite: true },
    detail: "收入主库并标星收藏，不强制分类",
    fallback: null,
  };
}

/** 主内容区松手：跟随拖入开始时的当前视图，不沿用顶栏手动导入分类。 */
export function planForCurrentViewDrop(state: DropViewContext): DropPlan {
  if (state.qqPoolActive) {
    return {
      source: "grid",
      kind: "view",
      label: "主库",
      tagNames: [],
      target: emptyTarget(),
      detail: "仅收入主库（无分类、不收藏），不改动 QQ 原始缓存",
      fallback: "pool",
    };
  }
  if (state.smartView === "trashed") {
    return {
      source: "grid",
      kind: "view",
      label: "主库",
      tagNames: [],
      target: emptyTarget(),
      detail: "新图会安全收入主库（无分类、不收藏），不会放进回收站",
      fallback: "trash",
    };
  }
  const tagIds = existingUniqueIds(state.selectedTagIds, state.tags);
  const tagNames = tagIds.map((id) => state.tags.find((item) => item.id === id)?.name ?? `#${id}`);
  const quotedTags = tagNames.map((name) => `「${name}」`).join("");
  if (state.smartView === "favorite") {
    return {
      source: "grid",
      kind: "favorite",
      label: "收藏",
      tagNames,
      target: { categoryId: null, tagIds, favorite: true },
      detail: `标星收藏，不强制分类${tagIds.length > 0 ? `，并打上标签${quotedTags}` : ""}`,
      fallback: null,
    };
  }
  if (state.smartView === "all" && state.categoryId !== null) {
    const category = state.categories.find((item) => item.id === state.categoryId);
    if (category) {
      return {
        source: "grid",
        kind: "category",
        label: category.name,
        tagNames,
        target: { categoryId: category.id, tagIds, favorite: false },
        detail: `归入分类「${category.name}」${tagIds.length > 0 ? `，并打上标签${quotedTags}` : ""}`,
        fallback: null,
      };
    }
  }
  if (tagIds.length > 0) {
    return {
      source: "grid",
      kind: "tag",
      label: tagNames.join("、"),
      tagNames,
      target: { categoryId: null, tagIds, favorite: false },
      detail: `收入主库并打上标签${quotedTags}，不强制分类`,
      fallback: null,
    };
  }
  return {
    source: "grid",
    kind: "view",
    label: "主库",
    tagNames: [],
    target: emptyTarget(),
    detail: "仅收入主库，不强制分类，也不改动已有收藏状态",
    fallback: null,
  };
}

/** 单一入口：有侧栏目标时优先侧栏，否则才跟随当前视图。 */
export function resolveDropPlan(state: DropViewContext, sidebarHit: SidebarDropHit | null): DropPlan {
  return sidebarHit ? planForSidebarDrop(sidebarHit) : planForCurrentViewDrop(state);
}

export function dropHint(plan: DropPlan): { title: string; detail: string } {
  if (plan.source === "sidebar") {
    if (plan.kind === "category") return { title: `松手放入「${plan.label}」`, detail: plan.detail };
    if (plan.kind === "tag") return { title: `松手放入标签「${plan.label}」`, detail: plan.detail };
    return { title: "松手放入「收藏」", detail: plan.detail };
  }
  if (plan.kind === "category") return { title: `松手放入分类「${plan.label}」`, detail: plan.detail };
  if (plan.kind === "tag") return { title: `松手放入标签「${plan.label}」`, detail: plan.detail };
  if (plan.kind === "favorite") return { title: "松手放入「收藏」", detail: plan.detail };
  return { title: "松手放入主库", detail: plan.detail };
}

export function isDropImportReport(report: ImportReport | null | undefined): report is DropImportReport {
  if (!report) return false;
  const candidate = report as Partial<DropImportReport>;
  return (
    typeof candidate.existingSupplemented === "number" &&
    typeof candidate.existingUnchanged === "number" &&
    typeof candidate.existingTrashed === "number" &&
    Array.isArray(candidate.duplicateDetails) &&
    candidate.target !== null &&
    typeof candidate.target === "object"
  );
}

function supplementVerb(details: DropDuplicateDetail[]): string {
  const addedCategory = details.some((item) => item.addedCategoryIds.length > 0);
  const addedTag = details.some((item) => item.addedTagIds.length > 0);
  const addedFavorite = details.some((item) => item.favoriteAdded);
  const parts: string[] = [];
  if (addedCategory && addedTag) parts.push("归入/打标");
  else if (addedCategory) parts.push("归入分类");
  else if (addedTag) parts.push("打标");
  if (addedFavorite) parts.push("收藏");
  return parts.length > 0 ? `已补充${parts.join("、")}` : "已补充目标";
}

/** 单张重复图在结果明细里的状态；不会把回收站里的重复图写成成功补挂。 */
export function describeDuplicateDetail(detail: DropDuplicateDetail, targetActive = true): string {
  switch (detail.status) {
    case "supplemented":
      return supplementVerb([detail]);
    case "unchanged":
      return targetActive ? "已符合本次目标，未改动" : "已在主库，无需补充";
    case "trashed":
      return "仍在回收站，未改动状态与归属";
    case "failed":
      return "补充目标失败，详见未导入明细";
    default:
      return "未改动";
  }
}

/** 重复图汇总句：主结果和导入报告共用，保证“已存在”与“已补充”只描述实际发生的改动。 */
export function describeExistingOutcome(report: DropImportReport): string | null {
  const total = report.duplicates.length;
  if (total === 0) return null;
  const supplementedDetails = report.duplicateDetails.filter((item) => item.status === "supplemented");
  if (report.existingSupplemented === total) {
    return `已存在 ${total} 张，${supplementVerb(supplementedDetails)}`;
  }
  const parts: string[] = [];
  if (report.existingSupplemented > 0) {
    parts.push(`${report.existingSupplemented} 张${supplementVerb(supplementedDetails)}`);
  }
  if (report.existingUnchanged > 0) parts.push(`${report.existingUnchanged} 张已符合本次目标，无需补充`);
  if (report.existingTrashed > 0) parts.push(`${report.existingTrashed} 张在回收站中，未改动状态与归属`);
  const failed = total - report.existingSupplemented - report.existingUnchanged - report.existingTrashed;
  if (failed > 0) parts.push(`${failed} 张补充失败，详见未导入明细`);
  return parts.length > 0 ? `已存在 ${total} 张：${parts.join("；")}` : `已存在 ${total} 张，未改动`;
}

export interface DropToast {
  message: string;
  kind: "success" | "info" | "warning";
}

/** 拖入完成提示：新图数、重复图补挂、回收站保护、跳过/失败数各说各的，不把未改动说成成功。 */
export function summarizeDropResult(report: DropImportReport, plan: DropPlan): DropToast {
  const imported = report.imported.length;
  const segments: string[] = [];
  const label = `「${plan.label}」`;
  const quotedTags = plan.tagNames.map((name) => `「${name}」`).join("");
  const extraTags = plan.tagNames.length > 0 && plan.kind !== "tag" ? `，并打上标签${quotedTags}` : "";
  const favoriteExtraTags = plan.tagNames.length > 0 ? `，同时打上标签${quotedTags}` : "";
  if (imported > 0) {
    if (plan.fallback === "trash") {
      segments.push(`已从回收站视图安全收入主库 ${imported} 张（无分类、未收藏，未放进回收站）`);
    } else if (plan.fallback === "pool") {
      segments.push(`已收入主库 ${imported} 张（无分类，QQ 原始缓存未改动）`);
    } else if (plan.kind === "category") {
      segments.push(`已拖入${label}${imported} 张${extraTags}`);
    } else if (plan.kind === "tag") {
      segments.push(plan.source === "sidebar" ? `已拖入标签${label}${imported} 张` : `已为 ${imported} 张表情打上标签${quotedTags}并收入主库`);
    } else if (plan.kind === "favorite") {
      segments.push(`已收藏并收入主库 ${imported} 张${favoriteExtraTags}`);
    } else {
      segments.push(`已收入主库 ${imported} 张`);
    }
  }
  const existing = describeExistingOutcome(report);
  if (existing) segments.push(existing);
  if (report.filtered.length > 0) segments.push(`已跳过 ${report.filtered.length} 张过小或噪声图片`);
  if (report.errors.length > 0) segments.push(`未能处理 ${report.errors.length} 张，详见导入结果`);
  if (report.warnings.length > 0) segments.push(`另有 ${report.warnings.length} 条提醒，详见导入结果`);
  if (segments.length === 0) return { message: "没有扫描到可处理的图片。", kind: "info" };
  const warning = report.errors.length > 0 || report.existingTrashed > 0;
  const changed = imported > 0 || report.existingSupplemented > 0;
  return { message: `${segments.join("；")}。`, kind: warning ? "warning" : changed ? "success" : "info" };
}
