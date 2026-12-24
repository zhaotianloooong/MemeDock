//! Windows 平台实现：CF_HDROP / CF_DIB 剪贴板、前台窗口记录、焦点恢复与 SendInput。
//! 仅在 `#[cfg(windows)]` 下编译；非 Windows 平台在 `platform/mod.rs` 有空实现。

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, POINT};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
};
use windows_sys::Win32::UI::Shell::DROPFILES;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

use super::{ClipboardError, ClipboardMode, PasteOutcome, WindowHandle};

/// DROPFILES 头部字节数；在 64 位与 32 位 Windows 上均为 20（全为 32 位字段，4 字节对齐）。
pub const DROPFILES_HEADER_SIZE: usize = size_of::<DROPFILES>();
const VK_V: u16 = 0x56;
/// DWORD 对齐：DROPFILES 头部后紧跟 UTF-16LE 路径列表。
const FILE_DROP_LIST_OFFSET: usize = DROPFILES_HEADER_SIZE;

/// 构造 CF_HDROP 剪贴板负载：DROPFILES(pFiles=20, pt=0, fNC=0, fWide=1) + UTF-16LE 路径列表。
///
/// 每个路径以单个 NUL(0x0000) 结尾，整个列表末尾再加一个 NUL，因此最后一个路径之后是双 NUL；
/// 返回的是紧凑的字节缓冲区，直接交给 `SetClipboardData(CF_HDROP, hGlobal)`。
pub fn build_drop_files_buffer(paths: &[PathBuf]) -> Result<Vec<u8>, ClipboardError> {
    if paths.is_empty() {
        return Err(ClipboardError::EmptyPaths);
    }

    // 先在逻辑层用 u16 构造并校验，避免半截写入。
    let mut wide_units: Vec<u16> = Vec::new();
    for path in paths {
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        if units.is_empty() || units.contains(&0) {
            return Err(ClipboardError::InvalidPath);
        }
        wide_units.extend_from_slice(&units);
        wide_units.push(0); // 当前路径的终止 NUL
    }
    wide_units.push(0); // 列表结束 NUL：最后一个路径的 NUL 与它组成双 NUL

    let payload_bytes = wide_units
        .len()
        .checked_mul(2)
        .ok_or(ClipboardError::InvalidPath)?;
    let total_bytes = FILE_DROP_LIST_OFFSET
        .checked_add(payload_bytes)
        .ok_or(ClipboardError::InvalidPath)?;
    let mut buffer = vec![0u8; total_bytes];

    // 标准布局：pFiles=20 指向 DROPFILES 之后；pt 不使用；fNC=0；fWide=TRUE 表示宽字符路径。
    let header = DROPFILES {
        pFiles: FILE_DROP_LIST_OFFSET as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    // Vec<u8> 的对齐只有 1，不能假设指针对齐到 DROPFILES，必须用非对齐写入。
    unsafe {
        ptr::write_unaligned(buffer.as_mut_ptr() as *mut DROPFILES, header);
    }
    for (index, unit) in wide_units.iter().enumerate() {
        let offset = FILE_DROP_LIST_OFFSET + index * 2;
        let bytes = unit.to_le_bytes();
        buffer[offset] = bytes[0];
        buffer[offset + 1] = bytes[1];
    }
    Ok(buffer)
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// 打开剪贴板并在离开作用域时自动关闭。剪贴板可能被其他进程短暂占用，因此做有限重试。
fn open_clipboard_with_retry() -> Result<(), ClipboardError> {
    for attempt in 0..8u32 {
        let ok = unsafe { OpenClipboard(ptr::null_mut()) };
        if ok != 0 {
            return Ok(());
        }
        if attempt < 7 {
            thread::sleep(Duration::from_millis(5 + u64::from(attempt) * 5));
        }
    }
    Err(ClipboardError::Windows(last_error()))
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// 用 GMEM_MOVEABLE | GMEM_ZEROINIT 分配全局内存并写入 `data`，然后交给剪贴板。
///
/// 成功时所有权转移给系统（由系统在清空剪贴板时释放），绝不能重复 GlobalFree；
/// 任何失败路径都会在返回前释放自己分配的 HGLOBAL，不会泄漏。
unsafe fn set_clipboard_bytes(format: u32, data: &[u8]) -> Result<(), ClipboardError> {
    if data.is_empty() {
        return Err(ClipboardError::EmptyPaths);
    }
    open_clipboard_with_retry()?;
    let _guard = ClipboardGuard;
    if EmptyClipboard() == 0 {
        return Err(ClipboardError::Windows(last_error()));
    }

    let hglobal = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len());
    if hglobal.is_null() {
        return Err(ClipboardError::Windows(last_error()));
    }
    let locked = GlobalLock(hglobal);
    if locked.is_null() {
        let code = last_error();
        GlobalFree(hglobal);
        return Err(ClipboardError::Windows(code));
    }
    ptr::copy_nonoverlapping(data.as_ptr(), locked as *mut u8, data.len());
    // GlobalUnlock 对 GMEM_MOVEABLE 内存在释放最后一个锁时返回 0，这是文档规定的成功行为。
    let _ = GlobalUnlock(hglobal);

    let stored = SetClipboardData(format, hglobal);
    if stored.is_null() {
        let code = last_error();
        GlobalFree(hglobal);
        return Err(ClipboardError::Windows(code));
    }
    // 成功后 hglobal 归系统所有；ClipboardGuard 关闭句柄后其他程序即可读取。
    Ok(())
}

/// 把 RGB8 图像编码为 CF_DIB 所需的 BITMAPINFOHEADER(40 字节) + 24 位 BGR 像素。
///
/// - `biHeight` 为正：自下而上的行序；
/// - 每行字节数按 4 字节对齐（padding 填 0）；
/// - `biSizeImage` 是包含 padding 的像素数据总字节数。
fn encode_dib_from_rgb(rgb: &image::RgbImage) -> Result<Vec<u8>, ClipboardError> {
    let width = rgb.width();
    let height = rgb.height();
    if width == 0 || height == 0 {
        return Err(ClipboardError::Decode("图片尺寸为 0，无法转换为位图".to_string()));
    }
    let width_i32 = i32::try_from(width).map_err(|_| ClipboardError::Decode("图片宽度超出位图范围".to_string()))?;
    let height_i32 = i32::try_from(height).map_err(|_| ClipboardError::Decode("图片高度超出位图范围".to_string()))?;
    let row_bytes = (width as usize)
        .checked_mul(3)
        .ok_or_else(|| ClipboardError::Decode("图片过大".to_string()))?;
    let stride = (row_bytes + 3) & !3;
    let pixel_bytes = stride
        .checked_mul(height as usize)
        .ok_or_else(|| ClipboardError::Decode("图片过大".to_string()))?;
    let pixel_bytes_u32 = u32::try_from(pixel_bytes).map_err(|_| ClipboardError::Decode("图片过大".to_string()))?;
    let mut buffer = vec![0u8; 40 + pixel_bytes];

    // BITMAPINFOHEADER：小端序。
    buffer[0..4].copy_from_slice(&40u32.to_le_bytes()); // biSize
    buffer[4..8].copy_from_slice(&width_i32.to_le_bytes()); // biWidth
    buffer[8..12].copy_from_slice(&height_i32.to_le_bytes()); // biHeight（正数 = bottom-up）
    buffer[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
    buffer[14..16].copy_from_slice(&24u16.to_le_bytes()); // biBitCount
    buffer[16..20].copy_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    buffer[20..24].copy_from_slice(&pixel_bytes_u32.to_le_bytes()); // biSizeImage

    let raw = rgb.as_raw();
    for y in 0..height as usize {
        let source_row = &raw[y * row_bytes..(y + 1) * row_bytes];
        // 最底下一行先写：目标行 = height - 1 - y。
        let dest_row_start = 40 + (height as usize - 1 - y) * stride;
        for x in 0..width as usize {
            let dest = dest_row_start + x * 3;
            buffer[dest] = source_row[x * 3 + 2]; // B
            buffer[dest + 1] = source_row[x * 3 + 1]; // G
            buffer[dest + 2] = source_row[x * 3]; // R
        }
    }
    Ok(buffer)
}

fn encode_dib(path: &Path) -> Result<Vec<u8>, ClipboardError> {
    let reader = image::ImageReader::open(path)
        .map_err(|err| ClipboardError::Decode(err.to_string()))?
        .with_guessed_format()
        .map_err(|err| ClipboardError::Decode(err.to_string()))?;
    let decoded = reader
        .decode()
        .map_err(|err| ClipboardError::Decode(err.to_string()))?;
    let rgb = decoded.to_rgb8();
    encode_dib_from_rgb(&rgb)
}

/// 把表情文件写入系统剪贴板。
///
/// - `FileDrop`：CF_HDROP，内容是真实原图绝对路径（必须是 .gif/.webp/.png 等文件本身），
///   聊天软件读取文件后自行解码，动态 GIF / 动态 WebP 的帧与动画得以保留。
/// - `Bitmap`：CF_DIB，首帧 24 位兼容位图；只适合作为不支持文件剪贴板时的显式兼容选项，**不会保留动画**。
pub fn write_sticker_clipboard(path: &Path, mode: ClipboardMode) -> Result<(), ClipboardError> {
    match mode {
        ClipboardMode::FileDrop => {
            let buffer = build_drop_files_buffer(&[path.to_path_buf()])?;
            unsafe { set_clipboard_bytes(u32::from(CF_HDROP), &buffer) }
        }
        ClipboardMode::Bitmap => {
            let dib = encode_dib(path)?;
            unsafe { set_clipboard_bytes(u32::from(CF_DIB), &dib) }
        }
    }
}

/// 呼出迷你窗口前调用：记录当前前台窗口，用于关闭迷你窗口后恢复焦点并粘贴。
pub fn capture_foreground_window() -> Option<WindowHandle> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as WindowHandle)
    }
}

/// 仅查询当前前台窗口句柄；用于 blur_hide 模式在非激活显示后的低频焦点判定。
pub fn foreground_window_handle() -> Option<WindowHandle> {
    capture_foreground_window()
}

/// 真实 Win32 可见性（不读 Tauri/WebView 的缓存布尔值，也不要求前台焦点）。
pub fn is_window_visible(handle: WindowHandle) -> bool {
    if handle == 0 {
        return false;
    }
    unsafe { IsWindowVisible(handle as *mut c_void) != 0 }
}

/// Win32 最小化伪状态（IsIconic），与隐藏同为不可信尺寸事件来源。
pub fn is_window_minimized(handle: WindowHandle) -> bool {
    if handle == 0 {
        return false;
    }
    unsafe { IsIconic(handle as *mut c_void) != 0 }
}

fn make_key_input(vk: u16, flags: u32) -> INPUT {
    let mut input: INPUT = unsafe { zeroed() };
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous = INPUT_0 {
        ki: KEYBDINPUT {
            wVk: vk,
            wScan: 0,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        },
    };
    input
}

/// 构造一次 Ctrl+V 按键序列：Ctrl↓ → V↓ → V↑ → Ctrl↑。
pub fn build_keyboard_inputs() -> [INPUT; 4] {
    [
        make_key_input(VK_CONTROL, 0),
        make_key_input(VK_V, 0),
        make_key_input(VK_V, KEYEVENTF_KEYUP),
        make_key_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ]
}

/// 通过 SendInput 注入 Ctrl+V。失败时返回 Win32 错误码（UIPI 拦截典型为 ERROR_ACCESS_DENIED=5）。
pub fn send_ctrl_v() -> Result<(), u32> {
    let inputs = build_keyboard_inputs();
    let expected = inputs.len() as u32;
    let sent = unsafe { SendInput(expected, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent == expected {
        return Ok(());
    }
    let code = last_error();
    if sent > 0 {
        // 极少数部分注入成功时，尽力补发抬起事件，避免 Ctrl 或 V 卡在按下状态。
        let releases = [inputs[2], inputs[3]];
        unsafe {
            SendInput(releases.len() as u32, releases.as_ptr(), size_of::<INPUT>() as i32);
        }
    }
    Err(code)
}

/// 恢复 `target` 到前台，等待 `delay_ms` 让系统完成焦点切换，再发送 Ctrl+V。
///
/// 任何失败（目标已销毁、前台锁定、UIPI 权限不匹配等）都不会 panic，而是返回对应的 `PasteOutcome`，
/// 由上层降级为“已复制到剪贴板，请手动 Ctrl+V”。
pub fn restore_focus_and_paste(target: Option<WindowHandle>, delay_ms: u64) -> PasteOutcome {
    let Some(handle) = target else {
        return PasteOutcome::NoTarget;
    };
    let hwnd = handle as *mut c_void;
    unsafe {
        if IsWindow(hwnd) == 0 {
            return PasteOutcome::TargetGone;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd) == 0 {
            return PasteOutcome::FocusRestoreFailed;
        }
        if GetForegroundWindow() != hwnd {
            return PasteOutcome::FocusRestoreFailed;
        }
    }
    thread::sleep(Duration::from_millis(delay_ms));
    // 延迟期间用户可能已切换到别的窗口；此时绝不能把 Ctrl+V 误发到非目标应用。
    if unsafe { GetForegroundWindow() } != hwnd {
        return PasteOutcome::FocusRestoreFailed;
    }
    match send_ctrl_v() {
        Ok(()) => PasteOutcome::Pasted,
        Err(code) => PasteOutcome::InputBlocked(code),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    use windows_sys::Win32::System::DataExchange::{GetClipboardData, IsClipboardFormatAvailable};
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};

    fn decode_payload_utf16(buffer: &[u8]) -> Vec<u16> {
        buffer[FILE_DROP_LIST_OFFSET..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    }

    #[test]
    fn dropfiles_header_layout_is_stable() {
        assert_eq!(size_of::<DROPFILES>(), 20);
        assert_eq!(DROPFILES_HEADER_SIZE, 20);
        assert_eq!(offset_of!(DROPFILES, pFiles), 0);
        assert_eq!(offset_of!(DROPFILES, pt), 4);
        assert_eq!(offset_of!(DROPFILES, fNC), 12);
        assert_eq!(offset_of!(DROPFILES, fWide), 16);
    }

    #[test]
    fn dropfiles_buffer_has_wide_double_nul_paths() {
        let paths = vec![PathBuf::from("C:\\表情 库\\图片\\a.gif"), PathBuf::from("D:\\b c\\测试 2.webp")];
        let buffer = build_drop_files_buffer(&paths).expect("应成功构造");
        let header = unsafe { ptr::read_unaligned(buffer.as_ptr() as *const DROPFILES) };
        // DROPFILES 是 packed 结构：先按值拷出字段，避免 assert_eq! 借用未对齐字段。
        let (p_files, point, f_nc, f_wide) = (header.pFiles, header.pt, header.fNC, header.fWide);
        assert_eq!(p_files as usize, 20);
        assert_eq!((point.x, point.y), (0, 0));
        assert_eq!(f_nc, 0);
        assert_eq!(f_wide, 1);
        assert_eq!(buffer.len() % 2, 0);

        let units = decode_payload_utf16(&buffer);
        let mut expected: Vec<u16> = Vec::new();
        for path in &paths {
            let encoded: Vec<u16> = path.as_os_str().encode_wide().collect();
            expected.extend_from_slice(&encoded);
            expected.push(0);
        }
        expected.push(0);
        assert_eq!(units, expected);

        // 列表末尾必须是两个连续 NUL（双空结尾），且负载长度与 pFiles 对齐。
        assert_eq!(&units[units.len() - 2..], &[0, 0]);
        assert_eq!(buffer.len(), p_files as usize + units.len() * 2);
        // 精确检查第一个路径的字节序（UTF-16LE）。
        let first_char = u16::from_le_bytes([buffer[20], buffer[21]]);
        assert_eq!(first_char, 'C' as u16);
    }

    #[test]
    fn dropfiles_single_path_ends_with_exactly_two_zero_units() {
        let buffer = build_drop_files_buffer(&[PathBuf::from("C:\\a\\b.gif")]).unwrap();
        let units = decode_payload_utf16(&buffer);
        let trailing_zeros = units.iter().rev().take_while(|unit| **unit == 0).count();
        assert_eq!(trailing_zeros, 2);
    }

    #[test]
    fn dropfiles_rejects_empty_list() {
        assert!(matches!(build_drop_files_buffer(&[]), Err(ClipboardError::EmptyPaths)));
    }

    #[test]
    fn dropfiles_rejects_empty_or_embedded_nul_path() {
        assert!(matches!(build_drop_files_buffer(&[PathBuf::new()]), Err(ClipboardError::InvalidPath)));
        use std::os::windows::ffi::OsStringExt;
        let embedded = PathBuf::from(std::ffi::OsString::from_wide(&[0x41, 0x0000, 0x42]));
        assert!(matches!(build_drop_files_buffer(&[embedded]), Err(ClipboardError::InvalidPath)));
    }

    #[test]
    fn keyboard_inputs_are_ctrl_v_in_order() {
        let inputs = build_keyboard_inputs();
        assert_eq!(inputs.len(), 4);
        let mut sequence = Vec::new();
        for input in &inputs {
            assert_eq!(input.r#type, INPUT_KEYBOARD);
            // SAFETY: 我们刚构造的 INPUT 必然是 ki 成员。
            let ki = unsafe { input.Anonymous.ki };
            assert_eq!(ki.wScan, 0);
            sequence.push((ki.wVk, ki.dwFlags));
        }
        assert_eq!(
            sequence,
            vec![
                (VK_CONTROL, 0),
                (VK_V, 0),
                (VK_V, KEYEVENTF_KEYUP),
                (VK_CONTROL, KEYEVENTF_KEYUP),
            ]
        );
        assert_eq!(size_of::<INPUT>(), 40);
    }

    #[test]
    fn focus_restore_without_live_target_degrades_without_sending_input() {
        // 无目标或空句柄都不应尝试发送键盘输入，而是返回可降级的结果。
        assert_eq!(restore_focus_and_paste(None, 0), PasteOutcome::NoTarget);
        assert_eq!(restore_focus_and_paste(Some(0), 0), PasteOutcome::TargetGone);
        assert_eq!(PasteOutcome::NoTarget.manual_warning(), Some(super::super::MANUAL_PASTE_WARNING));
        assert_eq!(PasteOutcome::Pasted.manual_warning(), None);
    }

    #[test]
    fn dib_is_bottom_up_24bpp_with_4_byte_row_padding() {
        // 2x2：上排红、绿，下排蓝、白。每行 6 字节，需要 2 字节 padding → stride=8。
        let rgb = image::RgbImage::from_fn(2, 2, |x, y| match (x, y) {
            (0, 0) => image::Rgb([255, 0, 0]),
            (1, 0) => image::Rgb([0, 255, 0]),
            (0, 1) => image::Rgb([0, 0, 255]),
            (1, 1) => image::Rgb([255, 255, 255]),
            _ => unreachable!(),
        });
        let dib = encode_dib_from_rgb(&rgb).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2); // 正高度 = 自下而上
        assert_eq!(u16::from_le_bytes(dib[12..14].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 24);
        assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 0); // BI_RGB
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 16);
        // 文件中最先出现的是图像最底下一行：蓝(0,0,255)→BGR[255,0,0]，白→BGR[255,255,255]，padding [0,0]。
        assert_eq!(&dib[40..48], &[255, 0, 0, 255, 255, 255, 0, 0]);
        // 接着是上排：红→BGR[0,0,255]，绿→BGR[0,255,0]，padding [0,0]。
        assert_eq!(&dib[48..56], &[0, 0, 255, 0, 255, 0, 0, 0]);
    }

    #[test]
    fn dib_row_width_already_padded_stays_aligned() {
        // 4x1：4*3=12 字节本身是 4 的倍数，不应额外 padding。
        let rgb = image::RgbImage::from_pixel(4, 1, image::Rgb([1, 2, 3]));
        let dib = encode_dib_from_rgb(&rgb).unwrap();
        assert_eq!(dib.len(), 40 + 12);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 12);
        assert_eq!(&dib[40..43], &[3, 2, 1]);
    }

    /// 手动真机验证（会清空/替换当前用户的系统剪贴板，默认忽略）：
    /// `cargo test --lib platform::windows::tests::clipboard_file_drop_roundtrip_manual -- --ignored --nocapture`
    #[test]
    #[ignore = "会临时清空并替换系统剪贴板；仅在需要真机验证 CF_HDROP 时手动运行"]
    fn clipboard_file_drop_roundtrip_manual() {
        let source = std::env::current_exe().expect("current_exe");
        let source = source.canonicalize().unwrap_or(source);
        write_sticker_clipboard(&source, ClipboardMode::FileDrop).expect("写入 CF_HDROP 失败");
        unsafe {
            let opened = OpenClipboard(ptr::null_mut());
            assert_ne!(opened, 0, "OpenClipboard 失败：{}", last_error());
            let _guard = ClipboardGuard;
            assert_ne!(IsClipboardFormatAvailable(u32::from(CF_HDROP)), 0);
            assert_eq!(IsClipboardFormatAvailable(u32::from(CF_DIB)), 0);
            let handle = GetClipboardData(u32::from(CF_HDROP));
            assert!(!handle.is_null(), "GetClipboardData 失败：{}", last_error());
            let hdrop: HDROP = handle;
            let count = DragQueryFileW(hdrop, u32::MAX, ptr::null_mut(), 0);
            assert_eq!(count, 1);
            let mut wide = vec![0u16; 32768];
            let len = DragQueryFileW(hdrop, 0, wide.as_mut_ptr(), wide.len() as u32) as usize;
            assert!(len > 0);
            let got = String::from_utf16_lossy(&wide[..len]);
            assert_eq!(PathBuf::from(got), source);
        }
    }
}
