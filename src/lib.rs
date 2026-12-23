use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::{io::Cursor, slice};
mod streaming;

#[cfg(feature = "benchmark-memory")]
mod memory_metrics;

#[cfg(feature = "benchmark-raster")]
mod raster_benchmark;

const MAX_SOURCE_PIXELS: u64 = 48_000_000;

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    Box::into_raw(vec![0_u8; len].into_boxed_slice()) as *mut u8
}

/// # Safety
/// The host must pass a live allocation from this module, exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        unsafe { drop(Box::from_raw(slice::from_raw_parts_mut(ptr, len))) };
    }
}

/// Returns (pointer << 32) | length. First output byte is 0 for image bytes,
/// or 1 for a UTF-8 error. Both buffers must be released by the host.
/// Formats: 1 = WebP, 2 = PNG, 3 = JPEG. Quality: 1..=100.
/// # Safety
/// Input must be a readable allocation returned by this module's alloc.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn convert(ptr: *const u8, len: usize, format: u32, quality: u32) -> u64 {
    let input = unsafe { slice::from_raw_parts(ptr, len) };
    let (status, bytes) = match convert_bytes(input, format, quality) {
        Ok(bytes) => (0, bytes),
        Err(error) => (1, error.into_bytes()),
    };
    let mut output = Vec::with_capacity(bytes.len() + 1);
    output.push(status);
    output.extend_from_slice(&bytes);
    let output = output.into_boxed_slice();
    let len = output.len();
    let ptr = Box::into_raw(output) as *mut u8 as usize;
    ((ptr as u64) << 32) | len as u64
}

/// PNG/JPEG streaming resize to a caller-supplied longest-edge cap, then WebP.
/// # Safety
/// Input must name a readable allocation produced by this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn convert_resized(ptr: *const u8, len: usize, quality: u32, size: u32) -> u64 {
    let (status, bytes) = match streaming::convert(unsafe { slice::from_raw_parts(ptr, len) }, quality, size) {
        Ok(bytes) => (0, bytes), Err(error) => (1, error.into_bytes()),
    };
    let mut output = vec![status]; output.extend_from_slice(&bytes);
    let output = output.into_boxed_slice(); let len = output.len();
    let ptr = Box::into_raw(output) as *mut u8 as usize;
    ((ptr as u64) << 32) | len as u64
}

fn convert_bytes(input: &[u8], format: u32, quality: u32) -> Result<Vec<u8>, String> {
    if input.is_empty() { return Err("Image input must not be empty".into()); }
    if !(1..=3).contains(&format) { return Err("Unsupported output format".into()); }
    if !(1..=100).contains(&quality) { return Err("Quality must be an integer from 1 to 100".into()); }
    let input_format = image::guess_format(input).map_err(|e| e.to_string())?;
    if input_format == ImageFormat::WebP {
        return Err("WebP input is not accepted; upload PNG or JPEG to convert to WebP".into());
    }
    if !matches!(input_format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err("Supported inputs are PNG and JPEG".into());
    }
    let decoded = if input_format == ImageFormat::Jpeg {
        let info = libjpeg_turbo_rs::probe(input).map_err(|e| e.to_string())?;
        check_dimensions(info.width as u32, info.height as u32)?;
        let jpeg = libjpeg_turbo_rs::decompress_to(input, libjpeg_turbo_rs::PixelFormat::Rgb)
            .map_err(|e| e.to_string())?;
        DynamicImage::ImageRgb8(image::RgbImage::from_raw(jpeg.width as u32, jpeg.height as u32, jpeg.data)
            .ok_or("JPEG decoder returned an invalid pixel buffer")?)
    } else {
    let mut reader = ImageReader::with_format(Cursor::new(input), input_format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(if cfg!(feature = "benchmark-large-images") {
        1024 * 1024 * 1024
    } else { 64 * 1024 * 1024 });
    limits.max_image_width = Some(16_383);
    limits.max_image_height = Some(16_383);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?
    };
    let (width, height) = (decoded.width(), decoded.height());
    match format {
        1 => {
            let rgba = decoded.to_rgba8();
            let config = oxideav_webp::EncodeOptions::default().with_quality(quality as f32).with_threads(1);
            oxideav_webp::encode_rgba8(width, height, rgba.as_raw(), &config).map_err(|e| e.to_string())
        }
        2 => {
            let mut output = Cursor::new(Vec::new());
            decoded.write_to(&mut output, ImageFormat::Png).map_err(|e| e.to_string())?;
            Ok(output.into_inner())
        }
        3 => {
            // JPEG has no alpha: composite transparent pixels onto white.
            let rgba = decoded.to_rgba8();
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for pixel in rgba.pixels() {
                let alpha = u32::from(pixel[3]);
                for channel in &pixel.0[..3] {
                    rgb.push(((u32::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8);
                }
            }
            libjpeg_turbo_rs::compress(&rgb, width as usize, height as usize,
                libjpeg_turbo_rs::PixelFormat::Rgb, quality as u8,
                libjpeg_turbo_rs::Subsampling::S420).map_err(|e| e.to_string())
        }
        _ => unreachable!(),
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || width > 16_383 || height > 16_383 ||
        u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
        return Err("Image exceeds the 48 megapixel source limit or dimension limit".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 128])));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        png.into_inner()
    }

    #[test]
    fn converts_all_supported_input_output_pairs() {
        let png = fixture();
        let sources = [png.clone(), convert_bytes(&png, 3, 80).unwrap()];
        for source in sources {
            for format in 1..=3 {
                let output = convert_bytes(&source, format, 80).unwrap();
                let dimensions = if format == 1 {
                    let info = oxideav_webp::info(&output).unwrap(); (info.width, info.height)
                } else {
                    let decoded = image::load_from_memory(&output).unwrap(); (decoded.width(), decoded.height())
                };
                assert_eq!(dimensions, (8, 8));
            }
        }
    }

    #[test]
    fn validates_inputs_and_options() {
        let png = fixture();
        assert!(convert_bytes(b"", 1, 80).is_err());
        assert!(convert_bytes(b"invalid image", 1, 80).is_err());
        assert!(convert_bytes(&png, 4, 80).is_err());
        assert!(convert_bytes(&png, 1, 101).is_err());
    }

    #[test]
    fn jpeg_transparency_is_composited_onto_white() {
        let jpeg = convert_bytes(&fixture(), 3, 100).unwrap();
        let rgb = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        let pixel = rgb.get_pixel(4, 4);
        assert!(pixel[0] > 245 && (120..=135).contains(&pixel[1]) && (120..=135).contains(&pixel[2]));
    }

    #[test]
    fn webp_is_rejected_and_encoded_webp_preserves_transparency() {
        let webp = convert_bytes(&fixture(), 1, 80).unwrap();
        assert!(oxideav_webp::info(&webp).unwrap().has_alpha);
        let rgba = oxideav_webp::decode(&webp).unwrap().to_rgba8();
        assert!(rgba.chunks_exact(4).all(|pixel| pixel[3] == 128));
        assert!(convert_bytes(&webp, 1, 20).unwrap_err().contains("WebP input is not accepted"));
        assert!(streaming::convert(&webp, 80, 1).unwrap_err().contains("WebP input is not accepted"));
        assert!(streaming::convert(&webp[..webp.len() - 1], 80, 1).unwrap_err().contains("WebP input is not accepted"));
        assert!(convert_bytes(&webp, 2, 80).unwrap_err().contains("WebP input is not accepted"));
        assert!(convert_bytes(&webp, 3, 80).unwrap_err().contains("WebP input is not accepted"));
    }

    #[test]
    fn streaming_resize_caps_longest_edge_without_enlarging() {
        for (width, height, size, expected) in [(200, 100, 80, (80, 40)),
            (100, 200, 80, (40, 80)), (8, 8, 1600, (8, 8)), (160, 90, 140, (140, 78))] {
            let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(width, height, image::Rgba([50, 80, 120, 128])));
            let mut png = Cursor::new(Vec::new()); image.write_to(&mut png, ImageFormat::Png).unwrap();
            let output = streaming::convert(&png.into_inner(), 80, size).unwrap();
            let info = oxideav_webp::info(&output).unwrap();
            assert_eq!((info.width, info.height), expected);
            assert!(oxideav_webp::decode(&output).unwrap().to_rgba8().chunks_exact(4).all(|p| p[3] == 128));
        }
    }

    #[test]
    fn streaming_jpeg_resize_and_rejection_before_buffered_fallback() {
        let image = image::RgbImage::from_pixel(160, 100, image::Rgb([80, 100, 120]));
        let mut jpeg = libjpeg_turbo_rs::Encoder::new(image.as_raw(), 160, 100,
            libjpeg_turbo_rs::PixelFormat::Rgb).quality(80).encode().unwrap();
        let output = streaming::convert(&jpeg, 80, 80).unwrap();
        let info = oxideav_webp::info(&output).unwrap();
        assert_eq!((info.width, info.height), (80, 50));
        let sof = jpeg.windows(2).position(|p| p == [0xff, 0xc0]).unwrap();
        jpeg[sof + 1] = 0xc2;
        assert!(streaming::convert(&jpeg, 80, 80).unwrap_err().contains("baseline"));
        assert!(streaming::convert(&fixture(), 80, 0).is_err());
    }

    #[test]
    fn streaming_progressive_jpeg_conversion() {
        let image = image::RgbImage::from_pixel(160, 100, image::Rgb([80, 100, 120]));
        let pixels = image.into_raw();
        let progressive = libjpeg_turbo_rs::Encoder::new(&pixels, 160, 100,
            libjpeg_turbo_rs::PixelFormat::Rgb).quality(80).progressive(true).encode().unwrap();
        let output = streaming::convert(&progressive, 80, 80).unwrap();
        let info = oxideav_webp::info(&output).unwrap();
        assert_eq!((info.width, info.height), (80, 50));
    }

    #[test]
    fn transparent_output_over_one_megapixel_is_encoded() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1600, 1200, image::Rgba([60, 90, 120, 128])));
        let mut png = Cursor::new(Vec::new()); image.write_to(&mut png, ImageFormat::Png).unwrap();
        let output = streaming::convert(&png.into_inner(), 80, 1600).unwrap();
        let info = oxideav_webp::info(&output).unwrap();
        assert_eq!((info.width, info.height), (1600, 1200));
    }
}
