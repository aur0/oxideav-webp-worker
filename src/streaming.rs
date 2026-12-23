use std::io::Cursor;
use libjpeg_turbo_rs::for_each_rgb_row;

const MAX_SOURCE_PIXELS: u64 = 48_000_000;
const MAX_PROGRESSIVE_PIXELS: u64 = 12_000_000;

struct Resizer {
    width: usize,
    height: usize,
    out_width: usize,
    out_height: usize,
    rows: usize,
    current_y: usize,
    sums: Vec<[u64; 5]>,
    output: Vec<u8>,
}

impl Resizer {
    fn new(width: usize, height: usize, size: u32) -> Result<Self, String> {
        if width == 0 || height == 0 || width > 16_383 || height > 16_383 || width as u64 * height as u64 > MAX_SOURCE_PIXELS {
            return Err("Source exceeds the 48 megapixel streaming limit or dimension limit".into());
        }
        let edge = (size as usize).min(width.max(height));
        let (out_width, out_height) = if width >= height {
            (edge, (height * edge / width).max(1))
        } else { ((width * edge / height).max(1), edge) };
        Ok(Self { width, height, out_width, out_height, rows: 0, current_y: 0,
            sums: vec![[0; 5]; out_width], output: vec![0; out_width * out_height * 4] })
    }

    fn flush(&mut self) {
        for (x, sum) in self.sums.iter_mut().enumerate() {
            let dest = (self.current_y * self.out_width + x) * 4;
            for c in 0..3 {
                self.output[dest + c] = if sum[3] == 0 { 0 } else { ((sum[c] + sum[3] / 2) / sum[3]) as u8 };
            }
            self.output[dest + 3] = ((sum[3] + sum[4] / 2) / sum[4].max(1)) as u8;
            *sum = [0; 5];
        }
    }

    fn row(&mut self, bytes: &[u8], channels: usize) -> Result<(), String> {
        if self.rows >= self.height || bytes.len() != self.width * channels {
            return Err("Unexpected decoded row size/count".into());
        }
        let y = self.rows * self.out_height / self.height;
        if y != self.current_y { self.flush(); self.current_y = y; }
        for (x, pixel) in bytes.chunks_exact(channels).enumerate() {
            let sum = &mut self.sums[x * self.out_width / self.width];
            let alpha = if channels == 2 || channels == 4 { u64::from(pixel[channels - 1]) } else { 255 };
            for c in 0..3 { sum[c] += u64::from(pixel[if channels <= 2 { 0 } else { c }]) * alpha; }
            sum[3] += alpha;
            sum[4] += 1;
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(mut self, quality: u32) -> Result<Vec<u8>, String> {
        if self.rows != self.height { return Err("Not every source row was decoded".into()); }
        self.flush();
        let options = oxideav_webp::EncodeOptions::default().with_quality(quality as f32).with_threads(1);
        oxideav_webp::encode_rgba8(self.out_width as u32, self.out_height as u32,
            &self.output, &options).map_err(|e| e.to_string())
    }
}

// Inspect before creating the decoder: its scanline API can otherwise silently
// buffer progressive/CMYK JPEGs. Accept only one interleaved baseline scan.
pub(super) fn baseline_dimensions(input: &[u8]) -> Result<(usize, usize), String> {
    let unsupported = || "Streaming JPEG requires 8-bit baseline grayscale or YCbCr, with one interleaved scan".to_string();
    let mut offset = 2usize;
    let mut frame = None;
    while offset < input.len() {
        if input[offset] != 0xff { return Err("Invalid JPEG marker".into()); }
        while offset < input.len() && input[offset] == 0xff { offset += 1; }
        let marker = *input.get(offset).ok_or("Truncated JPEG marker")?;
        offset += 1;
        if marker == 0xd9 { break; }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) { continue; }
        let length_bytes = input.get(offset..offset + 2).ok_or("Truncated JPEG segment")?;
        let length = u16::from_be_bytes([length_bytes[0], length_bytes[1]]) as usize;
        if length < 2 { return Err("Invalid JPEG segment length".into()); }
        let data = input.get(offset + 2..offset + length).ok_or("Truncated JPEG segment")?;
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            if marker != 0xc0 || data.len() < 6 || data[0] != 8 { return Err(unsupported()); }
            let count = data[5] as usize;
            if ![1, 3].contains(&count) || data.len() != 6 + count * 3 { return Err(unsupported()); }
            for c in 0..count {
                let sampling = data[7 + c * 3];
                if (c == 0 && ![0x11, 0x21, 0x22].contains(&sampling)) || (c > 0 && sampling != 0x11) {
                    return Err(unsupported());
                }
            }
            let width = u16::from_be_bytes([data[3], data[4]]) as usize;
            let height = u16::from_be_bytes([data[1], data[2]]) as usize;
            frame = Some((width, height, count));
        }
        if marker == 0xda {
            let (width, height, count) = frame.ok_or_else(unsupported)?;
            if data.len() != 1 + 2 * count + 3 || data[0] as usize != count ||
                data[data.len() - 3..] != [0, 63, 0] { return Err(unsupported()); }
            return Ok((width, height));
        }
        offset += length;
    }
    Err("JPEG is missing its first scan".into())
}

fn progressive_dimensions(input: &[u8]) -> Result<Option<(usize, usize)>, String> {
    let mut offset = 2usize;
    while offset < input.len() {
        if input[offset] != 0xff { return Err("Invalid JPEG marker".into()); }
        while offset < input.len() && input[offset] == 0xff { offset += 1; }
        let marker = *input.get(offset).ok_or("Truncated JPEG marker")?;
        offset += 1;
        if marker == 0xda || marker == 0xd9 { return Ok(None); }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) { continue; }
        let len = u16::from_be_bytes(input.get(offset..offset + 2).ok_or("Truncated JPEG segment")?.try_into().unwrap()) as usize;
        if len < 2 { return Err("Invalid JPEG segment length".into()); }
        let data = input.get(offset + 2..offset + len).ok_or("Truncated JPEG segment")?;
        if marker == 0xc2 {
            if data.len() < 6 || data[0] != 8 || ![1, 3].contains(&(data[5] as usize)) {
                return Err("Progressive JPEG must be 8-bit grayscale or YCbCr".into());
            }
            return Ok(Some((u16::from_be_bytes([data[3], data[4]]) as usize,
                u16::from_be_bytes([data[1], data[2]]) as usize)));
        }
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) { return Ok(None); }
        offset += len;
    }
    Ok(None)
}

pub(crate) fn convert(input: &[u8], quality: u32, size: u32) -> Result<Vec<u8>, String> {
    if input.is_empty() { return Err("Image input must not be empty".into()); }
    if !(1..=100).contains(&quality) { return Err("Quality must be an integer from 1 to 100".into()); }
    if !(1..=16_383).contains(&size) { return Err("Size must be an integer from 1 to 16383".into()); }
    if input.len() >= 12 && &input[..4] == b"RIFF" && &input[8..12] == b"WEBP" {
        return Err("WebP input is not accepted; upload PNG or JPEG to convert to WebP".into());
    }
    if input.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut decoder = png::Decoder::new(Cursor::new(input));
        decoder.set_limits(png::Limits { bytes: 64 * 1024 * 1024 });
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        if reader.info().interlaced { return Err("Interlaced PNG is not supported by the streaming converter".into()); }
        if reader.info().animation_control.is_some() { return Err("Animated PNG is not supported by the streaming converter".into()); }
        let mut resizer = Resizer::new(reader.info().width as usize, reader.info().height as usize, size)?;
        let channels = match reader.output_color_type().0 {
            png::ColorType::Rgb => 3, png::ColorType::Rgba => 4,
            png::ColorType::Grayscale => 1, png::ColorType::GrayscaleAlpha => 2,
            _ => return Err("PNG palette could not be expanded".into()),
        };
        while let Some(row) = reader.next_row().map_err(|e| e.to_string())? { resizer.row(row.data(), channels)?; }
        return resizer.finish(quality);
    }
    if input.starts_with(&[0xff, 0xd8]) {
        if let Some((width, height)) = progressive_dimensions(input)? {
            if width == 0 || height == 0 || width > 16_383 || height > 16_383 || width as u64 * height as u64 > MAX_PROGRESSIVE_PIXELS {
                return Err("Progressive JPEG exceeds the 12 megapixel limit or dimension limit".into());
            }
            let decoded = libjpeg_turbo_rs::decompress_to(input, libjpeg_turbo_rs::PixelFormat::Rgb).map_err(|e| e.to_string())?;
            if decoded.width as usize != width || decoded.height as usize != height { return Err("JPEG dimensions changed during decode".into()); }
            let mut resizer = Resizer::new(width, height, size)?;
            for row in decoded.data.chunks_exact(width * 3) { resizer.row(row, 3)?; }
            return resizer.finish(quality);
        }
        let (width, height) = baseline_dimensions(input)?;
        let mut resizer = Resizer::new(width, height, size)?;
        let mut row_error = None;
        for_each_rgb_row(input, |row| {
            if row_error.is_none() { row_error = resizer.row(row, 3).err(); }
            Ok(())
        }).map_err(|e| e.to_string())?;
        if let Some(error) = row_error { return Err(error); }
        if resizer.rows != height { return Err("JPEG decoder ended early".into()); }
        return resizer.finish(quality);
    }
    Err("Streaming conversion supports PNG and baseline JPEG inputs; WebP inputs are rejected".into())
}
