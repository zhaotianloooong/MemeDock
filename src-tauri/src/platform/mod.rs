//! 平台相关能力：Windows 剪贴板 / 焦点恢复 / SendInput。
//! 目前只对 Windows 提供真实实现；其他平台保留可编译的空实现，确保非 Windows 构建不崩溃。

use std::path::Path;

/// 不透明窗口句柄。Windows 上是 HWND 的整数值；只在同一进程生命周期内使用。
pub type WindowHandle = isize;

/// `use_sticker` 自动粘贴失败时返回给前端的统一降级提示（此时剪贴板已写入成功）。
pub const MANUAL_PASTE_WARNING: &str = "已复制到剪贴板，请手动 Ctrl+V";

/// 实际写入剪贴板使用的格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMode {
    /// CF_HDROP：指向库内真实原图文件的绝对路径，保留 GIF / 动态 WebP 动画。
    FileDrop,
    /// CF_DIB：24 位兼容位图（首帧），供明确选择 bitmap 模式时使用。
    Bitmap,
}

impl ClipboardMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipboardMode::FileDrop => "file_drop",
            ClipboardMode::Bitmap => "bitmap",
        }
    }
}

/// 将设置项映射到实际格式。
///
/// - `file_drop`：始终写 CF_HDROP。
/// - `bitmap`：显式兼容模式，写 CF_DIB（此时不保留动画）。
/// - `smart`（默认）以及未知值：保守使用 CF_HDROP。聊天工具（QQ / TIM / 微信）都原生接受文件剪贴板；
///   而 Windows 没有可靠的方式在不实际粘贴的前提下探测“某应用是否接受 CF_HDROP”，所以默认不降级成静态位图。
pub fn resolve_clipboard_mode(setting: &str) -> ClipboardMode {
    match setting.trim() {
        "bitmap" => ClipboardMode::Bitmap,
        _ => ClipboardMode::FileDrop,
    }
}

/// 写入剪贴板失败（此时不会隐藏窗口，也不会增加使用次数）。
#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("没有可写入剪贴板的文件")]
    EmptyPaths,
    #[error("文件路径为空或包含非法的 NUL 字符")]
    InvalidPath,
    #[error("解码用于位图兼容模式的图片失败：{0}")]
    Decode(String),
    #[error("Windows 剪贴板操作失败（Win32 错误码 {0}）")]
    Windows(u32),
    #[error("当前平台暂不支持写入剪贴板")]
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
}

/// 自动粘贴的结果。任何非 `Pasted` 结果都不视为崩溃，而是降级为手动粘贴提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOutcome {
    /// 已恢复目标窗口焦点，并成功注入 Ctrl+V。
    Pasted,
    /// 呼出迷你窗口前没有记录到有效的目标窗口。
    NoTarget,
    /// 之前的目标窗口已经关闭或销毁。
    TargetGone,
    /// `SetForegroundWindow` 失败、恢复后的前台窗口不是目标窗口（常见于 Windows 前台锁限制），
    /// 或等待延迟期间前台焦点被切走。
    FocusRestoreFailed,
    /// `SendInput` 失败（典型：目标以管理员权限运行而 MemeDock 不是，UIPI 返回 ERROR_ACCESS_DENIED=5）。
    InputBlocked(u32),
    /// 当前平台没有自动粘贴实现。
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
}

impl PasteOutcome {
    pub fn is_pasted(self) -> bool {
        self == PasteOutcome::Pasted
    }

    /// 失败时给前端的 warning；成功时返回 None。
    pub fn manual_warning(self) -> Option<&'static str> {
        if self.is_pasted() { None } else { Some(MANUAL_PASTE_WARNING) }
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{
    capture_foreground_window, foreground_window_handle, is_window_minimized, is_window_visible, restore_focus_and_paste, write_sticker_clipboard,
};

/// 在系统文件管理器中定位并选中文件（Windows 使用 explorer /select）。
pub fn reveal_in_file_manager(path: &Path) -> Result<(), crate::error::AppError> {
    #[cfg(windows)]
    {
        use std::process::Command;
        if !path.is_file() {
            return Err(crate::error::AppError::coded("sticker_file_missing", format!("找不到原图文件：{}", path.display())));
        }
        let arg = format!("/select,{}", path.to_string_lossy());
        Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|err| crate::error::AppError::coded("reveal_failed", format!("无法打开资源管理器：{err}")))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(crate::error::AppError::coded("unsupported_platform", "当前平台不支持在资源管理器中显示"))
    }
}

/// 用系统文件管理器打开一个已存在的目录（不经过 shell，不拼接命令）。
pub fn open_directory_in_file_manager(path: &Path) -> Result<(), crate::error::AppError> {
    #[cfg(windows)]
    {
        use std::process::Command;
        if !path.is_dir() {
            return Err(crate::error::AppError::coded("directory_missing", "目标文件夹不存在或已被移动"));
        }
        Command::new("explorer.exe")
            .arg(path.as_os_str())
            .spawn()
            .map_err(|err| crate::error::AppError::coded("open_directory_failed", format!("无法打开资源管理器：{err}")))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(crate::error::AppError::coded("unsupported_platform", "当前平台不支持打开文件夹"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_mode_defaults_to_file_drop_and_only_bitmap_opt_in_is_static() {
        assert_eq!(resolve_clipboard_mode("smart"), ClipboardMode::FileDrop);
        assert_eq!(resolve_clipboard_mode(" file_drop "), ClipboardMode::FileDrop);
        assert_eq!(resolve_clipboard_mode("unknown"), ClipboardMode::FileDrop);
        assert_eq!(resolve_clipboard_mode("bitmap"), ClipboardMode::Bitmap);
        assert_eq!(ClipboardMode::FileDrop.as_str(), "file_drop");
        assert_eq!(ClipboardMode::Bitmap.as_str(), "bitmap");
    }

    #[test]
    fn every_non_pasted_outcome_returns_the_exact_manual_paste_warning() {
        assert_eq!(MANUAL_PASTE_WARNING, "已复制到剪贴板，请手动 Ctrl+V");
        for outcome in [
            PasteOutcome::NoTarget,
            PasteOutcome::TargetGone,
            PasteOutcome::FocusRestoreFailed,
            PasteOutcome::InputBlocked(5),
            PasteOutcome::Unsupported,
        ] {
            assert!(!outcome.is_pasted());
            assert_eq!(outcome.manual_warning(), Some(MANUAL_PASTE_WARNING));
        }
        assert!(PasteOutcome::Pasted.is_pasted());
        assert_eq!(PasteOutcome::Pasted.manual_warning(), None);
    }
}

#[cfg(not(windows))]
pub fn capture_foreground_window() -> Option<WindowHandle> {
    None
}

#[cfg(not(windows))]
pub fn foreground_window_handle() -> Option<WindowHandle> {
    None
}

#[cfg(not(windows))]
pub fn is_window_visible(_handle: WindowHandle) -> bool {
    false
}

#[cfg(not(windows))]
pub fn is_window_minimized(_handle: WindowHandle) -> bool {
    false
}

#[cfg(not(windows))]
pub fn write_sticker_clipboard(_path: &Path, _mode: ClipboardMode) -> Result<(), ClipboardError> {
    Err(ClipboardError::Unsupported)
}

#[cfg(not(windows))]
pub fn restore_focus_and_paste(_target: Option<WindowHandle>, _delay_ms: u64) -> PasteOutcome {
    PasteOutcome::Unsupported
}
