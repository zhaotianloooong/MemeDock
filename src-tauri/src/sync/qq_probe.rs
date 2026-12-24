//! QQ 本地缓存目录探测。只读目录、环境变量、常见 INI 与注册表用户配置；
//! 不访问网络、不注入 QQ、不破解或读取加密数据库。
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::folder_scanner::estimate_image_count;
use super::qq_buckets::QqCategoryKind;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QqCandidateDto {
    pub path: String,
    /// 多账号时同一个 account 只属于一个 QQ 号目录；每条候选都带账号标识便于界面区分。
    pub account: Option<String>,
    pub category_kind: QqCategoryKind,
    pub display_label: String,
    pub risk_hint: String,
    pub default_checked: bool,
    /// 前端允许用户编辑；后端按实际提交的分类名解析或幂等创建。
    pub suggested_category_name: String,
    pub estimated_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QqAccountInfo {
    pub account: String,
    pub root: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqProbeResult {
    pub accounts: Vec<QqAccountInfo>,
    pub candidates: Vec<QqCandidateDto>,
    pub warnings: Vec<String>,
}

/// 探测入口：自动扫常见位置，再把手动指定的目录作为 `manual` 候选合并进去。
pub fn probe_qq_sources(manual_paths: &[String]) -> QqProbeResult {
    let mut warnings = Vec::new();
    let roots = discover_roots(&mut warnings);
    let mut result = probe_with_roots(&roots, manual_paths);
    warnings.append(&mut result.warnings);
    result.warnings = warnings;
    result
}

fn clean_path(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    resolved
}

fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    text.trim_end_matches(['\\', '/']).to_lowercase()
}

fn is_account_name(name: &str) -> bool {
    name.len() >= 5 && name.len() <= 12 && name.bytes().all(|b| b.is_ascii_digit())
}

fn has_account_markers(path: &Path) -> bool {
    path.join("nt_qq").is_dir() || path.join("CustomFace").is_dir() || path.join("Image").is_dir()
}

/// 可测试的纯探测逻辑：`roots` 通常是 Tencent Files 根，也可以直接是某个 QQ 号目录。
pub fn probe_with_roots(roots: &[PathBuf], manual_paths: &[String]) -> QqProbeResult {
    let mut result = QqProbeResult::default();
    let mut warnings = Vec::new();
    let mut accounts: Vec<QqAccountInfo> = Vec::new();
    let mut account_keys = HashSet::new();
    let mut add_account = |account: String, path: &Path| {
        let root = clean_path(path).to_string_lossy().to_string();
        if account_keys.insert(path_key(Path::new(&root))) {
            accounts.push(QqAccountInfo { account, root });
        }
    };
    for raw_root in roots {
        if !raw_root.is_dir() { continue; }
        let root = clean_path(raw_root);
        if let Some(name) = root.file_name().and_then(|n| n.to_str()) {
            if is_account_name(name) {
                add_account(name.to_string(), &root);
            } else if has_account_markers(&root) {
                add_account(name.to_string(), &root);
            }
        }
        match fs::read_dir(&root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let Ok(file_type) = entry.file_type() else { continue; };
                    if !file_type.is_dir() { continue; }
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue; };
                    if is_account_name(&name) {
                        add_account(name, &entry.path());
                    }
                }
            }
            Err(err) => warnings.push(format!("无法读取 QQ 数据根目录 {}: {err}", root.display())),
        }
    }
    accounts.sort_by(|a, b| a.account.cmp(&b.account).then_with(|| a.root.cmp(&b.root)));
    accounts.dedup_by(|a, b| a.root.eq_ignore_ascii_case(&b.root));

    let mut candidates: Vec<QqCandidateDto> = Vec::new();
    let mut seen = HashSet::new();
    for account in &accounts {
        let root = Path::new(&account.root);
        let emoji_dir = root.join("nt_qq").join("nt_data").join("Emoji");
        let personal = emoji_dir.join("personal_emoji");
        if personal.is_dir() {
            let ori = personal.join("Ori");
            if ori.is_dir() {
                push_candidate(&mut candidates, &mut seen, &ori, Some(&account.account), QqCategoryKind::PersonalOriginal, "个人收藏原图（NTQQ personal_emoji\\Ori）· 已同步到本机的收藏/漫游原图", "本机自己的收藏/漫游原图，质量较高，可放心导入（纯云端未加载的内容需先在 QQ 打开一次）");
            } else if estimate_image_count(&personal) > 0 {
                // 没有 Ori 子目录时只把 personal_emoji 本体当作原图候选；扫描/入库会跳过 Thumb，Thumb 另列为未勾选候选。
                push_candidate(&mut candidates, &mut seen, &personal, Some(&account.account), QqCategoryKind::PersonalOriginal, "个人收藏原图（NTQQ personal_emoji）· 已同步到本机的收藏/漫游原图", "本机自己的收藏/漫游原图，已自动排除 Thumb 缩略图子目录");
            }
            let thumb = personal.join("Thumb");
            if thumb.is_dir() {
                push_candidate(&mut candidates, &mut seen, &thumb, Some(&account.account), QqCategoryKind::PersonalThumbnail, "个人收藏缩略图（NTQQ personal_emoji\\Thumb）· 低清预览", "低清缩略图，易与原图重复，不建议导入；默认不勾选，请优先选择个人收藏原图");
            }
        }
        let legacy = root.join("CustomFace");
        if legacy.is_dir() {
            let ori = legacy.join("Ori");
            if ori.is_dir() {
                push_candidate(&mut candidates, &mut seen, &ori, Some(&account.account), QqCategoryKind::PersonalOriginal, "旧版 QQ/TIM 个人收藏原图（CustomFace\\Ori）· 已同步到本机的收藏", "旧版个人收藏原图，质量较高，可放心导入");
            } else if estimate_image_count(&legacy) > 0 {
                push_candidate(&mut candidates, &mut seen, &legacy, Some(&account.account), QqCategoryKind::PersonalOriginal, "旧版 QQ/TIM 个人收藏原图（CustomFace）· 已同步到本机的收藏", "旧版个人收藏原图；扫描/入库会跳过 Thumb 缩略图子目录");
            }
            let thumb = legacy.join("Thumb");
            if thumb.is_dir() {
                push_candidate(&mut candidates, &mut seen, &thumb, Some(&account.account), QqCategoryKind::PersonalThumbnail, "旧版个人收藏缩略图（CustomFace\\Thumb）· 低清预览", "低清缩略图，易与原图重复，不建议导入；默认不勾选，请优先选择 CustomFace\\Ori 原图");
            }
        }
        for dir_name in ["emoji-recv", "emoji_recv"] {
            let dir = emoji_dir.join(dir_name);
            if dir.is_dir() {
                push_candidate(&mut candidates, &mut seen, &dir, Some(&account.account), QqCategoryKind::ReceivedCache, &format!("群聊/好友接收的表情缓存（{dir_name}）· 群聊/私聊收发过的缓存表情"), "群聊/私聊收发过的缓存表情，数量大且较杂，可能混入群聊杂图；默认不勾选");
            }
        }
        let marketface = emoji_dir.join("marketface");
        if marketface.is_dir() {
            push_candidate(&mut candidates, &mut seen, &marketface, Some(&account.account), QqCategoryKind::Marketface, "官方商城表情缓存（marketface）· 官方商城套图缓存", "官方商城套图缓存，不一定是个人收藏，可能包含整套商城表情；默认不勾选");
        }
        // 旧版 QQ/TIM 在 <账号>\Image\Group2|C2C；NTQQ 在 <账号>\nt_qq\nt_data\Image\Group2|C2C。
        // 聊天图片单独成桶且默认不勾选，绝不混入个人收藏原图。
        for image_dir in [root.join("Image"), root.join("nt_qq").join("nt_data").join("Image")] {
            for dir_name in ["Group2", "C2C"] {
                let dir = image_dir.join(dir_name);
                if dir.is_dir() {
                    push_candidate(&mut candidates, &mut seen, &dir, Some(&account.account), QqCategoryKind::ChatImage, &format!("聊天图片缓存（Image\\{dir_name}）· 可能混入普通聊天截图/照片"), "可能混入大量普通截图/照片，慎选；不是专属表情收藏，默认不勾选");
                }
            }
        }
        for pic in [root.join("Pic"), root.join("nt_qq").join("nt_data").join("Pic")] {
            if pic.is_dir() {
                push_candidate(&mut candidates, &mut seen, &pic, Some(&account.account), QqCategoryKind::ChatImage, "聊天图片缓存（Pic）· 可能混入普通聊天截图/照片", "可能混入大量普通截图/照片，慎选；默认不勾选，避免把无关聊天图片导进表情库");
            }
        }
    }

    for raw in manual_paths {
        let trimmed = raw.trim().trim_matches('"');
        if trimmed.is_empty() { continue; }
        let path = clean_path(Path::new(trimmed));
        if !path.exists() {
            warnings.push(format!("手动添加的路径不存在：{trimmed}"));
            continue;
        }
        if !path.is_dir() {
            warnings.push(format!("手动添加的路径不是文件夹：{trimmed}"));
            continue;
        }
        let account = path.components().filter_map(|c| c.as_os_str().to_str()).rev().find(|part| is_account_name(part)).map(str::to_string);
        let label = path.file_name().and_then(|n| n.to_str()).map(|n| format!("手动目录 · {n}")).unwrap_or_else(|| "手动目录".to_string());
        let added = push_candidate(&mut candidates, &mut seen, &path, account.as_deref(), QqCategoryKind::Manual, &label, "用户手动添加的目录，内容性质未知，可能混入任意图片；请自行确认。只按文件魔数识别图片，不改动原文件");
        if !added { warnings.push(format!("该目录已在候选中，无需重复添加：{}", path.display())); }
    }
    if accounts.is_empty() && candidates.is_empty() {
        warnings.push("未自动发现 QQ 数据目录：可手动添加 QQ 数据根目录或其子目录（例如 nt_qq\\nt_data\\Emoji\\personal_emoji）。".to_string());
    } else if accounts.is_empty() {
        warnings.push("未自动发现 QQ 账号目录，当前仅展示手动添加的目录。".to_string());
    }
    // 即使其它地方已经给了提示也保留可读的初始集合。
    warnings.append(&mut result.warnings);
    result.accounts = accounts;
    result.candidates = candidates;
    result.warnings = warnings;
    result
}

fn push_candidate(out: &mut Vec<QqCandidateDto>, seen: &mut HashSet<String>, path: &Path, account: Option<&str>, kind: QqCategoryKind, label: &str, risk_hint: &str) -> bool {
    if !path.is_dir() { return false; }
    let key = path_key(path);
    if !seen.insert(key) { return false; }
    // WalkDir 的深度 0 不过滤：显式指向 Thumb 目录时能如实统计/导入其中的图片；
    // 指向 personal_emoji 或 CustomFace 本体时会跳过嵌套的 Thumb 子目录，避免与原图混在一起。
    let estimated_count = estimate_image_count(path);
    out.push(QqCandidateDto {
        path: path.to_string_lossy().to_string(),
        account: account.map(str::to_string),
        category_kind: kind,
        display_label: label.to_string(),
        risk_hint: risk_hint.to_string(),
        default_checked: kind.default_checked(),
        suggested_category_name: kind.suggested_category_name_for(account),
        estimated_count,
    });
    true
}

fn expand_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                if let Some(value) = std::env::var_os(name) {
                    out.push_str(&value.to_string_lossy());
                    rest = &after[end + 1..];
                    continue;
                }
            }
        }
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// 解析 UserDataInfo.ini 中可能记录自定义保存位置的键；不认识的行一律安全忽略。
pub fn parse_save_paths(content: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in content.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('[') || line.starts_with(';') || line.starts_with('#') { continue; }
        let Some((key, value)) = line.split_once('=') else { continue; };
        let key_lower: String = key.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        let is_path_key = key_lower.contains("savepath") || key_lower.contains("savedir") || key_lower.contains("savedirectory") || key_lower.contains("userdatadir") || key_lower.contains("userdatapath") || key_lower.contains("storagedir");
        if !is_path_key { continue; }
        let value = value.trim().trim_matches('"').trim();
        if value.is_empty() { continue; }
        let expanded = expand_env(value);
        if !expanded.trim().is_empty() { paths.push(expanded); }
    }
    paths
}

/// QQ 的 INI 在部分系统上是 UTF-16LE/BE（带或不带 BOM），也可能是 UTF-8/ANSI。
fn decode_ini(bytes: &[u8]) -> String {
    let utf16 = |data: &[u8], little: bool| -> String {
        let units: Vec<u16> = data.chunks_exact(2).map(|pair| if little { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if bytes.starts_with(&[0xFF, 0xFE]) { return utf16(&bytes[2..], true); }
    if bytes.starts_with(&[0xFE, 0xFF]) { return utf16(&bytes[2..], false); }
    if bytes.len() >= 4 {
        let sample = &bytes[..bytes.len().min(128)];
        let even = sample.iter().step_by(2).filter(|b| **b == 0).count();
        let odd = sample.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
        if odd > sample.len() / 8 && odd > even * 3 { return utf16(bytes, true); }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn read_ini_text(path: &Path, warnings: &mut Vec<String>) -> Option<String> {
    match fs::metadata(path) {
        Ok(meta) if meta.len() > 512 * 1024 => { warnings.push(format!("QQ 配置文件异常偏大，已忽略：{}", path.display())); None }
        Ok(_) => match fs::read(path) {
            Ok(bytes) => Some(decode_ini(&bytes)),
            Err(err) => { warnings.push(format!("无法读取 QQ 配置 {}: {err}", path.display())); None }
        },
        Err(_) => None,
    }
}

#[cfg(windows)]
fn reg_string(subkey: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ};
    let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let val: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut kind = 0u32;
    let mut size = 0u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), val.as_ptr(), flags, &mut kind, std::ptr::null_mut(), &mut size) };
    if status != 0 || size == 0 || size > 64 * 1024 { return None; }
    let mut buf = vec![0u16; (size as usize + 1) / 2 + 1];
    let mut actual = (buf.len() * 2) as u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), val.as_ptr(), flags, &mut kind, buf.as_mut_ptr().cast(), &mut actual) };
    if status != 0 { return None; }
    let units = (actual as usize / 2).min(buf.len());
    let len = buf[..units].iter().position(|c| *c == 0).unwrap_or(units);
    let text = String::from_utf16(&buf[..len]).ok()?;
    let text = text.trim().trim_matches('"').to_string();
    if text.is_empty() { None } else { Some(text) }
}

#[cfg(not(windows))]
fn reg_string(_subkey: &str, _value: &str) -> Option<String> { None }

/// 仅返回实际存在的目录；自动探测的候选来源包括环境变量、系统/用户文档、QQ INI 与注册表。
fn discover_roots(warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let push = |raw: &str, roots: &mut Vec<PathBuf>, seen: &mut HashSet<String>| {
        let expanded = expand_env(raw).trim().trim_matches('"').to_string();
        if expanded.is_empty() { return; }
        let path = PathBuf::from(expanded);
        if path.is_dir() {
            if seen.insert(path_key(&path)) { roots.push(path); }
        }
    };

    // 1) 显式覆盖变量（多个目录可用分号分隔），方便便携部署或测试隔离。
    for var in ["MEMEDOCK_QQ_DIR", "QQ_USER_DATA_DIR", "QQ_DATA_DIR", "TENCENT_FILES"] {
        if let Some(value) = std::env::var_os(var) {
            let text = value.to_string_lossy().to_string();
            let mut any = false;
            for part in text.split(';') {
                let part = part.trim();
                if part.is_empty() { continue; }
                any = true;
                let before = roots.len();
                push(part, &mut roots, &mut seen);
                if roots.len() == before {
                    let expanded = expand_env(part);
                    if !Path::new(expanded.trim().trim_matches('"')).is_dir() {
                        warnings.push(format!("环境变量 {var} 指向的目录不存在或不可访问：{part}"));
                    }
                }
            }
            let _ = any;
        }
    }

    // 2) 文档目录：注册表里的“个人文档”+ 环境变量（兼容文档目录被迁移到其它盘）。
    let mut doc_dirs: Vec<String> = Vec::new();
    if let Some(p) = reg_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders", "Personal") { doc_dirs.push(p); }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile = PathBuf::from(profile);
        doc_dirs.push(profile.join("Documents").to_string_lossy().to_string());
        doc_dirs.push(profile.join("OneDrive").join("Documents").to_string_lossy().to_string());
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        doc_dirs.push(PathBuf::from(public).join("Documents").to_string_lossy().to_string());
    }
    if let Some(one) = std::env::var_os("OneDrive") { doc_dirs.push(PathBuf::from(one).join("Documents").to_string_lossy().to_string()); }
    if let Some(one) = std::env::var_os("OneDriveCommercial") { doc_dirs.push(PathBuf::from(one).join("Documents").to_string_lossy().to_string()); }
    let mut unique_docs: Vec<PathBuf> = Vec::new();
    let mut doc_seen: HashSet<String> = HashSet::new();
    for raw in doc_dirs {
        let expanded = expand_env(&raw);
        let dir = PathBuf::from(expanded.trim().trim_matches('"'));
        if dir.is_dir() && doc_seen.insert(path_key(&dir)) { unique_docs.push(dir); }
    }
    for docs in &unique_docs {
        push(&docs.join("Tencent Files").to_string_lossy(), &mut roots, &mut seen);
    }

    // 3) QQ 常见配置文件中记录的自定义存储位置。
    let mut ini_candidates: Vec<PathBuf> = Vec::new();
    if let Some(public) = std::env::var_os("PUBLIC") { ini_candidates.push(PathBuf::from(public).join("Documents").join("Tencent").join("QQ").join("UserDataInfo.ini")); }
    if let Some(profile) = std::env::var_os("USERPROFILE") { ini_candidates.push(PathBuf::from(profile).join("Documents").join("Tencent").join("QQ").join("UserDataInfo.ini")); }
    if let Some(appdata) = std::env::var_os("APPDATA") { ini_candidates.push(PathBuf::from(appdata).join("Tencent").join("QQ").join("UserDataInfo.ini")); }
    if let Some(roaming) = std::env::var_os("ALLUSERSPROFILE") { ini_candidates.push(PathBuf::from(roaming).join("Tencent").join("QQ").join("UserDataInfo.ini")); }
    let mut ini_seen = HashSet::new();
    for ini in ini_candidates {
        if !ini_seen.insert(path_key(&ini)) { continue; }
        let Some(text) = read_ini_text(&ini, warnings) else { continue; };
        for raw in parse_save_paths(&text) {
            let expanded = expand_env(&raw);
            let trimmed = expanded.trim().trim_matches('"');
            if trimmed.is_empty() { continue; }
            let before_roots = roots.len();
            push(trimmed, &mut roots, &mut seen);
            if roots.len() == before_roots && !Path::new(trimmed).is_dir() {
                warnings.push(format!("QQ 配置 {} 记录的保存路径不存在：{trimmed}", ini.display()));
            }
        }
    }

    // 4) 注册表里 QQ/TIM 可能保存的自定义数据目录（值不存在就静默跳过）。
    for key in [r"Software\Tencent\QQ", r"Software\Tencent\TIM", r"Software\Tencent\QQNT"] {
        for value in ["UserDataSavePath", "UserDataSaveDir", "SavePath", "DataSavePath", "StorageDir"] {
            if let Some(raw) = reg_string(key, value) {
                let expanded = expand_env(&raw);
                push(&expanded, &mut roots, &mut seen);
            }
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];

    #[test]
    fn probe_splits_buckets_and_never_checks_thumbnail_or_chat_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let nt_emoji = base.join("123456").join("nt_qq").join("nt_data").join("Emoji");
        fs::create_dir_all(nt_emoji.join("personal_emoji").join("Ori")).unwrap();
        fs::create_dir_all(nt_emoji.join("personal_emoji").join("Thumb")).unwrap();
        fs::create_dir_all(nt_emoji.join("marketface")).unwrap();
        fs::create_dir_all(nt_emoji.join("emoji-recv")).unwrap();
        fs::write(nt_emoji.join("personal_emoji").join("Ori").join("abc"), PNG).unwrap();
        fs::write(nt_emoji.join("personal_emoji").join("Thumb").join("abc"), PNG).unwrap();
        let image = base.join("123456").join("nt_qq").join("nt_data").join("Image");
        for d in ["Group2", "C2C"] { fs::create_dir_all(image.join(d)).unwrap(); fs::write(image.join(d).join("x"), PNG).unwrap(); }
        fs::create_dir_all(base.join("123456").join("Pic")).unwrap();
        let custom = base.join("654321").join("CustomFace").join("Ori");
        fs::create_dir_all(&custom).unwrap();
        fs::write(custom.join("one.gif"), b"GIF89a\x01\x00\x01\x00").unwrap();
        let manual = dir.path().join("my manual");
        fs::create_dir_all(&manual).unwrap();
        fs::write(manual.join("sticker-without-ext"), PNG).unwrap();

        let result = probe_with_roots(&[base.to_path_buf()], &[manual.to_string_lossy().to_string(), "Z:/no/such/manual".into()]);
        assert_eq!(result.accounts.len(), 2);
        assert!(result.accounts.iter().any(|a| a.account == "123456"));
        assert!(result.accounts.iter().any(|a| a.account == "654321"));
        let find = |suffix: &str| result.candidates.iter().find(|c| c.path.to_lowercase().replace('\\', "/").ends_with(suffix)).unwrap_or_else(|| panic!("missing {suffix}: {:?}", result.candidates));
        assert_eq!(result.candidates.len(), 9, "each directory gets its own candidate: {:?}", result.candidates);
        for (suffix, kind, checked, name, count, account) in [
            ("personal_emoji/ori", QqCategoryKind::PersonalOriginal, true, "QQ个人收藏 - 123456", 1, Some("123456")),
            ("personal_emoji/thumb", QqCategoryKind::PersonalThumbnail, false, "QQ个人收藏缩略图 - 123456", 1, Some("123456")),
            ("emoji/marketface", QqCategoryKind::Marketface, false, "QQ商城表情", 0, Some("123456")),
            ("emoji/emoji-recv", QqCategoryKind::ReceivedCache, false, "QQ接收表情缓存", 0, Some("123456")),
            ("image/group2", QqCategoryKind::ChatImage, false, "QQ聊天图片缓存", 1, Some("123456")),
            ("image/c2c", QqCategoryKind::ChatImage, false, "QQ聊天图片缓存", 1, Some("123456")),
            ("/pic", QqCategoryKind::ChatImage, false, "QQ聊天图片缓存", 0, Some("123456")),
            ("customface/ori", QqCategoryKind::PersonalOriginal, true, "QQ个人收藏 - 654321", 1, Some("654321")),
        ] {
            let c = find(suffix);
            assert_eq!(c.category_kind, kind, "kind for {suffix}");
            assert_eq!(c.default_checked, checked, "checked for {suffix}");
            assert_eq!(c.suggested_category_name, name, "name for {suffix}");
            assert_eq!(c.estimated_count, count, "count for {suffix}");
            assert_eq!(c.account.as_deref(), account, "account for {suffix}");
            assert!(!c.risk_hint.is_empty() && !c.display_label.is_empty(), "explanations for {suffix}");
        }
        let thumb = find("personal_emoji/thumb");
        assert!(thumb.risk_hint.contains("低清") && thumb.risk_hint.contains("默认不勾选"));
        let manual_candidate = find("/my manual");
        assert_eq!(manual_candidate.category_kind, QqCategoryKind::Manual);
        assert!(manual_candidate.default_checked);
        assert!(!manual_candidate.risk_hint.is_empty());
        assert!(result.warnings.iter().any(|w| w.contains("不存在")));
    }

    #[test]
    fn probe_handles_aliases_legacy_fallbacks_and_zero_checked_ambiguous_buckets() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let nt = base.join("222333").join("nt_qq").join("nt_data");
        let thumb = nt.join("Emoji").join("personal_emoji").join("Thumb");
        let recv = nt.join("Emoji").join("emoji_recv");
        let market = nt.join("Emoji").join("marketface");
        let pic = nt.join("Pic");
        for d in [&thumb, &recv, &market, &pic] { fs::create_dir_all(d).unwrap(); }
        for d in [&thumb, &recv, &pic] { fs::write(d.join("a.png"), PNG).unwrap(); }
        let legacy = base.join("555666").join("CustomFace");
        fs::create_dir_all(legacy.join("Thumb")).unwrap();
        fs::write(legacy.join("direct.png"), PNG).unwrap();
        fs::write(legacy.join("Thumb").join("low.png"), PNG).unwrap();

        let result = probe_with_roots(&[base.to_path_buf()], &[]);
        let nt_candidates: Vec<_> = result.candidates.iter().filter(|c| c.account.as_deref() == Some("222333")).collect();
        assert_eq!(nt_candidates.len(), 4);
        assert!(nt_candidates.iter().all(|c| c.category_kind != QqCategoryKind::PersonalOriginal));
        let c = |suffix: &str| result.candidates.iter().find(|c| c.path.to_lowercase().replace('\\', "/").ends_with(suffix)).unwrap();
        assert_eq!(c("emoji_recv").category_kind, QqCategoryKind::ReceivedCache);
        assert_eq!(c("nt_data/pic").category_kind, QqCategoryKind::ChatImage);
        assert_eq!(c("customface").category_kind, QqCategoryKind::PersonalOriginal);
        assert_eq!(c("customface").estimated_count, 1);
        assert_eq!(c("customface/thumb").category_kind, QqCategoryKind::PersonalThumbnail);
        assert!(!c("customface/thumb").default_checked);
        assert_eq!(c("customface/thumb").estimated_count, 1);
        for candidate in &result.candidates {
            assert_eq!(candidate.default_checked, candidate.category_kind.default_checked());
            assert!(!candidate.suggested_category_name.is_empty() && !candidate.risk_hint.is_empty());
        }
    }
    #[test]
    fn ini_parser_tolerates_unknown_lines_and_quotes() {
        let text = "\u{feff}[UserDataInfo]\r\nSaveVersion=1\r\nUserDataSavePath = \"D:\\QQSave\\\"\r\n; UserDataSavePath=C:\\commented\r\nBrokenLine\r\nUserDataSavePath=\r\nStorageDir=%TEMP%\\qq-test\r\n";
        let paths = parse_save_paths(text);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], "D:\\QQSave\\");
        assert!(paths[1].ends_with("qq-test"));
        assert!(!paths.iter().any(|p| p.contains("commented")));
    }

    #[test]
    fn ini_decoder_supports_utf16le_and_utf8() {
        let text = "[UserDataInfo]\nUserDataSavePath=D:\\表情\n";
        let mut le = vec![0xFF, 0xFE];
        for u in text.encode_utf16() { le.extend_from_slice(&u.to_le_bytes()); }
        assert_eq!(decode_ini(&le), text);
        let mut no_bom = Vec::new();
        for u in "UserDataSavePath=D:\\qq".encode_utf16() { no_bom.extend_from_slice(&u.to_le_bytes()); }
        assert!(decode_ini(&no_bom).contains("UserDataSavePath"));
        assert_eq!(decode_ini(text.as_bytes()), text);
    }
}
