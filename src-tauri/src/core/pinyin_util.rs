//! 名称/别名的全拼与小写首字母索引生成。

use pinyin::ToPinyin;

/// 返回 `(pinyin_full, pinyin_abbr)`：小写无空格，中文取全拼/首字母，ASCII 字母数字原样保留。
pub fn compute_pinyin(text: &str) -> (String, String) {
    let mut full = String::new();
    let mut abbr = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            full.push(lower);
            abbr.push(lower);
            continue;
        }
        if let Some(py) = ch.to_pinyin() {
            full.push_str(py.plain());
            abbr.push_str(py.first_letter());
        }
    }
    (full, abbr)
}

/// 名称与别名拼在一起生成检索索引（名称优先，别名紧随其后）。
pub fn compute_sticker_pinyin(name: &str, aliases: &str) -> (String, String) {
    let (full_name, abbr_name) = compute_pinyin(name);
    let (full_alias, abbr_alias) = compute_pinyin(aliases);
    (format!("{full_name}{full_alias}"), format!("{abbr_name}{abbr_alias}"))
}

/// 去掉首尾空白并压缩别名分隔符，返回用于展示/入库的别名。
pub fn normalize_aliases(raw: &str) -> String {
    raw.split(|c: char| c == ',' || c == '，' || c == ';' || c == '；' || c == '\n')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_full_and_initials_are_lowercase_without_spaces() {
        assert_eq!(compute_pinyin("滑稽"), ("huaji".to_string(), "hj".to_string()));
        assert_eq!(compute_pinyin("哈 哈"), ("haha".to_string(), "hh".to_string()));
        assert_eq!(compute_pinyin("猫猫_2"), ("maomao2".to_string(), "mm2".to_string()));
    }

    #[test]
    fn sticker_index_covers_name_and_aliases() {
        let (full, abbr) = compute_sticker_pinyin("狗头", "doge,滑稽");
        assert_eq!(full, "goutoudogehuaji");
        assert_eq!(abbr, "gtdogehj");
        assert!(abbr.contains("doge"));
        assert!(abbr.contains("hj"));
    }

    #[test]
    fn aliases_are_trimmed_and_deduplicated_separators() {
        assert_eq!(normalize_aliases("  doge， 滑稽 ;  " ), "doge,滑稽");
    }
}
