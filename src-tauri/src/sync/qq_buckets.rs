//! QQ 缓存来源的纯规则：探测目录、同步目标和旧库重分拣共用同一套分桶定义。
use serde::{Deserialize, Serialize};

/// 面向用户的目录用途，而不是旧版的「漫游 / 其他」一锅端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QqCategoryKind {
    /// 个人收藏 / 漫游表情原图（personal_emoji\Ori、旧版 CustomFace 原图）。
    PersonalOriginal,
    /// 个人收藏缩略图（personal_emoji\Thumb 等，低清且易与原图重复）。
    PersonalThumbnail,
    /// 群聊 / 好友收发过的缓存表情（emoji-recv / emoji_recv）。
    ReceivedCache,
    /// 官方商城套图缓存（marketface）。
    Marketface,
    /// 聊天图片缓存（Image\Group2、Image\C2C、Pic 等，可能混有大量截图/照片）。
    ChatImage,
    /// 用户主动添加、用途未知的目录。
    Manual,
}

impl QqCategoryKind {
    /// 按 QQ 号生成默认分类名；只有个人收藏原图/缩略图按账号拆分，共享缓存/商城/聊天图片维持合并桶。
    pub fn suggested_category_name_for(self, account: Option<&str>) -> String {
        match self {
            Self::PersonalOriginal | Self::PersonalThumbnail => {
                let account = account.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("未知账号");
                format!("{} - {account}", self.suggested_category_name())
            }
            other => other.suggested_category_name().to_string(),
        }
    }

    pub fn is_personal(self) -> bool {
        matches!(self, Self::PersonalOriginal | Self::PersonalThumbnail)
    }

    pub fn suggested_category_name(self) -> &'static str {
        match self {
            Self::PersonalOriginal => "QQ个人收藏",
            Self::PersonalThumbnail => "QQ个人收藏缩略图",
            Self::ReceivedCache => "QQ接收表情缓存",
            Self::Marketface => "QQ商城表情",
            Self::ChatImage => "QQ聊天图片缓存",
            Self::Manual => "QQ手动导入",
        }
    }

    /// 自动创建分类时使用的图标语义名（前端 UiIcon 可直接渲染）。
    pub fn icon(self) -> &'static str {
        match self {
            Self::PersonalOriginal => "heart",
            Self::PersonalThumbnail => "image",
            Self::ReceivedCache => "chat",
            Self::Marketface => "star",
            Self::ChatImage => "image",
            Self::Manual => "folder",
        }
    }

    /// 只有真正的个人收藏原图和用户主动添加的目录默认勾选；其余一律由用户明确选择。
    pub fn default_checked(self) -> bool {
        matches!(self, Self::PersonalOriginal | Self::Manual)
    }

    /// 供规则单测校验的桶名称；前端界面用 `KIND_META` 展示更细的内容性质。
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::PersonalOriginal => "个人收藏原图",
            Self::PersonalThumbnail => "个人收藏缩略图",
            Self::ReceivedCache => "群聊/好友接收缓存",
            Self::Marketface => "官方商城表情",
            Self::ChatImage => "聊天图片缓存",
            Self::Manual => "手动目录",
        }
    }
}

/// 从个人收藏目录/文件路径提取 5..12 位纯数字 QQ 号。优先取 personal_emoji/CustomFace 之前最近的数字段，
/// 避免误取更深的数字子目录；无法识别时返回 None，由调用方使用「未知账号」兜底。
pub fn extract_account_from_path(raw: &str) -> Option<String> {
    let parts = path_parts(raw);
    let marker = parts.iter().rposition(|p| p == "personal_emoji" || p == "customface");
    let candidates = match marker {
        Some(pos) => &parts[..pos],
        None => &parts[..],
    };
    candidates.iter().rev().find(|part| {
        (5..=12).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    }).cloned()
}

/// 返回用途及来源路径中的 QQ 号（仅作为来源元信息；共享缓存同样可识别账号，但不会拆分类）。
pub fn classify_with_account(raw: &str) -> Option<(QqCategoryKind, Option<String>)> {
    let kind = classify_source_ref(raw)?;
    // 只有个人收藏按账号拆桶；接收缓存/商城/聊天图片即使路径里有数字也保持合并归属。
    let account = if matches!(kind, QqCategoryKind::PersonalOriginal | QqCategoryKind::PersonalThumbnail) {
        extract_account_from_path(raw)
    } else {
        None
    };
    Some((kind, account))
}

fn is_received_dir(name: &str) -> bool {
    matches!(name, "emoji-recv" | "emoji_recv")
}

fn is_marketface_dir(name: &str) -> bool {
    matches!(name, "marketface" | "market_face")
}

fn is_legacy_thumbnail_dir(name: &str) -> bool {
    matches!(name, "thumb" | "thumbs" | "thumbnail" | "thumbnails" | "缩略图")
}

fn classify_dirs(dirs: &[String]) -> Option<QqCategoryKind> {
    if dirs.iter().any(|d| is_received_dir(d)) { return Some(QqCategoryKind::ReceivedCache); }
    if dirs.iter().any(|d| is_marketface_dir(d)) { return Some(QqCategoryKind::Marketface); }
    for marker in ["personal_emoji", "customface"] {
        if let Some(pos) = dirs.iter().rposition(|d| d == marker) {
            let below = &dirs[pos + 1..];
            if below.iter().any(|d| is_legacy_thumbnail_dir(d)) {
                return Some(QqCategoryKind::PersonalThumbnail);
            }
            return Some(QqCategoryKind::PersonalOriginal);
        }
    }
    if dirs.windows(2).any(|pair| pair[0] == "image" && matches!(pair[1].as_str(), "group2" | "c2c")) || dirs.iter().any(|d| d == "pic") {
        return Some(QqCategoryKind::ChatImage);
    }
    None
}

fn path_parts(raw: &str) -> Vec<String> {
    let trimmed = raw.trim().trim_matches('"');
    let normalized = trimmed.replace('\\', "/");
    normalized.split('/').filter(|p| !p.is_empty()).map(|p| p.to_lowercase()).collect()
}

/// 根据原始文件路径（source_ref）匹配用途。只按目录组件判断，不要求文件仍存在，也从不读取文件内容。
/// 无法确认的目录返回 `None`，重分拣时保留原位，避免误动用户自己添加的目录。
pub fn classify_source_ref(raw: &str) -> Option<QqCategoryKind> {
    let parts = path_parts(raw);
    // 最后一段是文件名，只按它前面的目录判断。
    if parts.len() < 2 { return None; }
    classify_dirs(&parts[..parts.len() - 1])
}

/// 同步目标也可能是缓存目录本身（而不是文件）；这时目录最后一段同样参与匹配，
/// 特别是 `personal_emoji\Thumb` 必须落入缩略图桶，不能被误认成原图。
pub fn classify_cache_directory(raw: &str) -> Option<QqCategoryKind> {
    let parts = path_parts(raw);
    if parts.is_empty() { return None; }
    classify_dirs(&parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_map_each_real_qq_directory_to_its_own_bucket() {
        let cases = [
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Ori\a.gif", QqCategoryKind::PersonalOriginal),
            ("d:/tencent files/1405512654/nt_qq/nt_data/emoji/PERSONAL_EMOJI/ori/a.jpg", QqCategoryKind::PersonalOriginal),
            (r"D:\Tencent Files\1405512654\CustomFace\Ori\legacy.png", QqCategoryKind::PersonalOriginal),
            (r"D:\Tencent Files\1405512654\CustomFace\direct.png", QqCategoryKind::PersonalOriginal),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Thumb\a.jpg", QqCategoryKind::PersonalThumbnail),
            (r"D:\Tencent Files\1405512654\CustomFace\Thumb\a.jpg", QqCategoryKind::PersonalThumbnail),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\emoji-recv\a.gif", QqCategoryKind::ReceivedCache),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\emoji_recv\nested\a.png", QqCategoryKind::ReceivedCache),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\marketface\a.gif", QqCategoryKind::Marketface),
            (r"D:\Tencent Files\1405512654\Image\Group2\a.jpg", QqCategoryKind::ChatImage),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Image\C2C\a.jpg", QqCategoryKind::ChatImage),
            (r"D:\Tencent Files\1405512654\Pic\a.png", QqCategoryKind::ChatImage),
            (r"D:\Tencent Files\1405512654\nt_qq\nt_data\Pic\a.png", QqCategoryKind::ChatImage),
        ];
        for (path, expected) in cases {
            assert_eq!(classify_source_ref(path), Some(expected), "{path}");
        }
        let dir_cases = [
            (r"D:\QQ\nt_qq\nt_data\Emoji\personal_emoji\Ori", QqCategoryKind::PersonalOriginal),
            (r"D:\QQ\nt_qq\nt_data\Emoji\personal_emoji\Thumb", QqCategoryKind::PersonalThumbnail),
            (r"D:\QQ\nt_qq\nt_data\Emoji\emoji_recv", QqCategoryKind::ReceivedCache),
            (r"D:\QQ\nt_qq\nt_data\Emoji\marketface", QqCategoryKind::Marketface),
            (r"D:\QQ\Image\Group2", QqCategoryKind::ChatImage),
            (r"D:\QQ\nt_qq\nt_data\Pic", QqCategoryKind::ChatImage),
        ];
        for (path, expected) in dir_cases {
            assert_eq!(classify_cache_directory(path), Some(expected), "{path}");
        }
        assert_eq!(classify_cache_directory(r"D:\my custom stickers"), None);
    }

    #[test]
    fn unknown_or_empty_sources_are_retained_and_names_follow_the_product_spec() {
        for path in ["", "   ", r"D:\my manual\cute.png", r"D:\photos\Image\Other\a.jpg", "personal_emoji"] {
            assert_eq!(classify_source_ref(path), None, "{path}");
        }
        assert_eq!(QqCategoryKind::PersonalOriginal.suggested_category_name(), "QQ个人收藏");
        assert_eq!(QqCategoryKind::ReceivedCache.suggested_category_name(), "QQ接收表情缓存");
        assert_eq!(QqCategoryKind::Marketface.suggested_category_name(), "QQ商城表情");
        assert_eq!(QqCategoryKind::ChatImage.suggested_category_name(), "QQ聊天图片缓存");
        assert_eq!(QqCategoryKind::PersonalThumbnail.suggested_category_name(), "QQ个人收藏缩略图");
        for kind in [QqCategoryKind::PersonalOriginal, QqCategoryKind::PersonalThumbnail, QqCategoryKind::ReceivedCache, QqCategoryKind::Marketface, QqCategoryKind::ChatImage, QqCategoryKind::Manual] {
            assert!(!kind.icon().is_empty() && !kind.label().is_empty());
        }
    }

    #[test]
    fn default_checked_only_allows_original_favorites_and_explicit_manual_dirs() {
        for kind in [QqCategoryKind::PersonalOriginal, QqCategoryKind::PersonalThumbnail, QqCategoryKind::ReceivedCache, QqCategoryKind::Marketface, QqCategoryKind::ChatImage, QqCategoryKind::Manual] {
        assert_eq!(kind.default_checked(), matches!(kind, QqCategoryKind::PersonalOriginal | QqCategoryKind::Manual), "{kind:?}");
        }
    }

    #[test]
    fn personal_favorites_split_by_detected_account_while_caches_stay_merged() {
        let personal = r"D:\Tencent Files\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Ori\a.gif";
        assert_eq!(classify_with_account(personal), Some((QqCategoryKind::PersonalOriginal, Some("1405512654".into()))));
        assert_eq!(QqCategoryKind::PersonalOriginal.suggested_category_name_for(Some("1405512654")), "QQ个人收藏 - 1405512654");
        assert_eq!(QqCategoryKind::PersonalOriginal.suggested_category_name_for(None), "QQ个人收藏 - 未知账号");
        assert_eq!(QqCategoryKind::PersonalThumbnail.suggested_category_name_for(Some("1405512654")), "QQ个人收藏缩略图 - 1405512654");
        // 非 personal_emoji/CustomFace 路径中的数字段不参与账号推断。
        assert_eq!(extract_account_from_path(r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Ori\a.gif"), Some("1405512654".into()));
        assert_eq!(extract_account_from_path(r"D:\legacy\CustomFace\Ori\a.gif"), None);
        assert_eq!(extract_account_from_path(r"D:\QQ\1234\personal_emoji\Ori\a.gif"), None);
        assert_eq!(extract_account_from_path(r"D:\QQ\a1405512654\personal_emoji\Ori\a.gif"), None);
        for (raw, kind, expected) in [
            (r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\emoji-recv\x.gif", QqCategoryKind::ReceivedCache, "QQ接收表情缓存"),
            (r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\marketface\x.gif", QqCategoryKind::Marketface, "QQ商城表情"),
            (r"D:\QQ\1405512654\Image\Group2\123456\a.jpg", QqCategoryKind::ChatImage, "QQ聊天图片缓存"),
        ] {
            assert_eq!(classify_with_account(raw), Some((kind, None)));
            assert_eq!(kind.suggested_category_name_for(Some("1405512654")), expected);
        }
    }
}
