//! 首帧解码与静态 WebP 缩略图生成。
//! 解码前先读取尺寸并施加硬上限，避免恶意构造的大图撑爆内存。

use std::path::Path;

use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageReader, Limits};

/// 缩略图最长边（像素）。
pub const THUMB_MAX_EDGE: u32 = 160;
/// 单边最大允许尺寸。
const MAX_DECODE_EDGE: u32 = 16_384;
/// 最大允许像素总数（约 6400 万像素，RGBA 解码峰值约 256MB，仅作为极端上限）。
const MAX_DECODE_PIXELS: u64 = 64_000_000;
const MAX_DECODE_ALLOC: u64 = 512 * 1024 * 1024;

/// 只读取图片头尺寸并施加同一套硬上限；用于文件夹噪声过滤，不完整解码。
pub fn probe_dimensions(path: &Path) -> Result<(u32, u32), ThumbnailError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut probe = ImageReader::open(path)?.with_guessed_format()?;
    probe.limits(limits);
    let (width, height) = probe.into_dimensions()?;
    if width == 0 || height == 0 || width > MAX_DECODE_EDGE || height > MAX_DECODE_EDGE
        || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS
    {
        return Err(ThumbnailError::TooLarge { width, height });
    }
    Ok((width, height))
}

#[derive(Debug)]
pub struct ThumbnailInfo {
    /// 原图（首帧）宽高，写入 stickers.width / height。
    pub width: u32,
    pub height: u32,
    /// 无损 WebP 缩略图字节。
    pub thumb_webp: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ThumbnailError {
    #[error("图片尺寸异常或过大（{width}×{height}），已拒绝解码")]
    TooLarge { width: u32, height: u32 },
    #[error("图片解码/编码失败：{0}")]
    Image(#[from] image::ImageError),
    #[error("读取图片文件失败：{0}")]
    Io(#[from] std::io::Error),
}

/// 读取首帧（GIF/APNG 天然只取第一帧），缩放到最长边 160px 并编码为无损 WebP。
pub fn generate_thumbnail(path: &Path) -> Result<ThumbnailInfo, ThumbnailError> {
    // 注意：不能用 `image::image_dimensions(path)`——它只按扩展名判断格式，无后缀文件会失败。
    // 这里统一先按魔数猜格式，再读尺寸/解码。
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);

    let mut probe = ImageReader::open(path)?.with_guessed_format()?;
    probe.limits(limits.clone());
    let (probe_width, probe_height) = probe.into_dimensions()?;
    if probe_width == 0
        || probe_height == 0
        || probe_width > MAX_DECODE_EDGE
        || probe_height > MAX_DECODE_EDGE
        || u64::from(probe_width) * u64::from(probe_height) > MAX_DECODE_PIXELS
    {
        return Err(ThumbnailError::TooLarge {
            width: probe_width,
            height: probe_height,
        });
    }

    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits);
    let image = reader.decode()?;
    let (width, height) = (image.width(), image.height());

    // 统一转 RGBA8 再编码：保留透明通道，且避免 16 位/灰度等色彩类型被编码器拒绝。
    let thumb = image.thumbnail(THUMB_MAX_EDGE, THUMB_MAX_EDGE).to_rgba8();
    let mut thumb_webp = Vec::new();
    WebPEncoder::new_lossless(&mut thumb_webp).encode(
        thumb.as_raw(),
        thumb.width(),
        thumb.height(),
        ExtendedColorType::Rgba8,
    )?;
    Ok(ThumbnailInfo {
        width,
        height,
        thumb_webp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

    #[test]
    fn creates_webp_thumbnail_with_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        let img = RgbaImage::from_pixel(640, 320, Rgba([12, 34, 56, 255]));
        DynamicImage::ImageRgba8(img)
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        let info = generate_thumbnail(&path).unwrap();
        assert_eq!((info.width, info.height), (640, 320));
        assert!(info.thumb_webp.starts_with(b"RIFF"));
        assert_eq!(&info.thumb_webp[8..12], b"WEBP");
        let decoded = image::load_from_memory_with_format(&info.thumb_webp, ImageFormat::WebP).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (160, 80));
    }
}
