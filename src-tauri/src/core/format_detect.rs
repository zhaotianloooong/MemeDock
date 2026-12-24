//! 基于文件头（魔数）的格式嗅探与动图判定。
//! 不信任扩展名：无后缀或错误后缀但魔数正确的图片同样能被识别。

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    Gif,
    Png,
    Jpg,
    Webp,
    Bmp,
}

impl DetectedFormat {
    /// 写入数据库 `stickers.format` 使用的规范名称。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
        }
    }

    /// 落盘时统一使用的扩展名。
    pub fn extension(self) -> &'static str {
        self.as_str()
    }
}

/// 仅根据字节头判断格式。BMP 额外校验保留字段与像素偏移，降低 `BM` 文本误判。
pub fn detect(bytes: &[u8]) -> Option<DetectedFormat> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(DetectedFormat::Gif);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(DetectedFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(DetectedFormat::Jpg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(DetectedFormat::Webp);
    }
    if bytes.len() >= 14
        && &bytes[0..2] == b"BM"
        && bytes[6..10] == [0, 0, 0, 0]
        && u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) >= 26
    {
        return Some(DetectedFormat::Bmp);
    }
    None
}

/// 读取文件头（16 字节足够覆盖上述所有魔数）并判断格式。
pub fn detect_file(path: &Path) -> io::Result<Option<DetectedFormat>> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 16];
    let n = read_up_to(&mut file, &mut head)?;
    Ok(detect(&head[..n]))
}

/// 解析失败一律按“静态”处理，绝不因为动画探测失败而阻断导入。
pub fn is_animated(path: &Path, format: DetectedFormat) -> bool {
    match format {
        DetectedFormat::Gif => gif_frame_count(path).map(|n| n > 1).unwrap_or(false),
        DetectedFormat::Webp => webp_is_animated(path).unwrap_or(false),
        DetectedFormat::Png => png_is_apng(path).unwrap_or(false),
        DetectedFormat::Jpg | DetectedFormat::Bmp => false,
    }
}

fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

fn skip_bytes(reader: &mut impl Read, mut remaining: usize) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    while remaining > 0 {
        let take = remaining.min(buf.len());
        reader.read_exact(&mut buf[..take])?;
        remaining -= take;
    }
    Ok(())
}

fn skip_sub_blocks(reader: &mut impl Read) -> io::Result<()> {
    loop {
        let mut len = [0u8; 1];
        reader.read_exact(&mut len)?;
        let len = len[0] as usize;
        if len == 0 {
            return Ok(());
        }
        skip_bytes(reader, len)?;
    }
}

/// 按 GIF 规范顺序解析并统计图像描述符（0x2C）数量；遇到截断/非法数据即停止。
fn gif_frame_count(path: &Path) -> io::Result<u32> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut header = [0u8; 13];
    reader.read_exact(&mut header)?;
    // 逻辑屏幕描述符 packed 字段：bit7 = 全局颜色表存在，低 3 位 = 颜色表大小指数
    let packed = header[10];
    if packed & 0x80 != 0 {
        let colors = 1usize << ((packed & 0x07) as usize + 1);
        skip_bytes(&mut reader, 3 * colors)?;
    }

    let mut frames = 0u32;
    loop {
        let mut marker = [0u8; 1];
        if reader.read_exact(&mut marker).is_err() {
            break;
        }
        match marker[0] {
            0x3B => break, // trailer
            0x21 => {
                // 扩展块：跳过标签字节后，跳过全部数据子块
                let mut label = [0u8; 1];
                reader.read_exact(&mut label)?;
                skip_sub_blocks(&mut reader)?;
            }
            0x2C => {
                // 图像描述符：9 字节（left, top, width, height, packed）
                let mut descriptor = [0u8; 9];
                reader.read_exact(&mut descriptor)?;
                let local_packed = descriptor[8];
                if local_packed & 0x80 != 0 {
                    let colors = 1usize << ((local_packed & 0x07) as usize + 1);
                    skip_bytes(&mut reader, 3 * colors)?;
                }
                // LZW 最小码长 1 字节 + 图像数据子块
                let mut lzw_min_code_size = [0u8; 1];
                reader.read_exact(&mut lzw_min_code_size)?;
                skip_sub_blocks(&mut reader)?;
                frames = frames.saturating_add(1);
            }
            _ => break,
        }
    }
    Ok(frames)
}

/// 遍历 RIFF 块：VP8X 的动画标志位（0x02）或 ANIM/ANMF 块都代表动态 WebP。
fn webp_is_animated(path: &Path) -> io::Result<bool> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut header = [0u8; 12];
    reader.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return Ok(false);
    }
    loop {
        let mut chunk_header = [0u8; 8];
        match reader.read_exact(&mut chunk_header) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(err) => return Err(err),
        }
        let id = &chunk_header[0..4];
        let size = u32::from_le_bytes([
            chunk_header[4],
            chunk_header[5],
            chunk_header[6],
            chunk_header[7],
        ]) as u64;
        if id == b"ANIM" || id == b"ANMF" {
            return Ok(true);
        }
        if id == b"VP8X" {
            let mut payload = [0u8; 10];
            reader.read_exact(&mut payload)?;
            if payload[0] & 0x02 != 0 {
                return Ok(true);
            }
            let rest = size.saturating_sub(10) + (size & 1);
            if rest > 0 {
                reader.seek(SeekFrom::Current(rest as i64))?;
            }
        } else {
            // RIFF 块按偶数字节对齐
            let rest = size + (size & 1);
            if rest > 0 {
                reader.seek(SeekFrom::Current(rest as i64))?;
            }
        }
    }
}

/// APNG：acTL 块必须先于 IDAT 出现；读取前 64KB 足够覆盖正常文件头。
fn png_is_apng(path: &Path) -> io::Result<bool> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut head = vec![0u8; 64 * 1024];
    let n = read_up_to(&mut reader, &mut head)?;
    let bytes = &head[..n];
    let Some(actl) = find_subslice(bytes, b"acTL") else {
        return Ok(false);
    };
    let idat = find_subslice(bytes, b"IDAT").unwrap_or(usize::MAX);
    Ok(actl < idat)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_magic_numbers() {
        assert_eq!(detect(b"GIF89a123456"), Some(DetectedFormat::Gif));
        assert_eq!(detect(b"GIF87a123456"), Some(DetectedFormat::Gif));
        assert_eq!(detect(b"\x89PNG\r\n\x1a\nrest"), Some(DetectedFormat::Png));
        assert_eq!(detect(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(DetectedFormat::Jpg));
        assert_eq!(detect(b"RIFF\x10\x00\x00\x00WEBPVP8L"), Some(DetectedFormat::Webp));
        let mut bmp = vec![0u8; 14];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[10] = 54;
        assert_eq!(detect(&bmp), Some(DetectedFormat::Bmp));
        assert_eq!(detect(b"BMW is not a bitmap"), None);
        assert_eq!(detect(b""), None);
    }
}
