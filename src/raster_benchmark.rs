use std::{io::Cursor, slice};
use libjpeg_turbo_rs::for_each_rgb_row;

// Streaming integer box downscale for benchmarking: one source strip, one
// accumulator row, and the small destination. Alpha uses premultiplied sums.
struct Sink {
    width: usize,
    height: usize,
    out_width: usize,
    out_height: usize,
    rows: usize,
    current_y: usize,
    sums: Vec<[u64; 5]>,
    output: Vec<u8>,
    hash: u32,
    pipeline: bool,
}

impl Sink {
    fn new(width: usize, height: usize, pipeline: bool) -> Result<Self, String> {
        if width == 0 || height == 0 || width as u64 * height as u64 > 48_000_000 {
            return Err("Raster benchmark supports up to 48 MP".into());
        }
        let out_width = width.min(800);
        let out_height = (height * out_width / width).max(1);
        Ok(Self { width, height, out_width, out_height, rows: 0, current_y: 0,
            sums: if pipeline { vec![[0; 5]; out_width] } else { Vec::new() },
            output: if pipeline { vec![0; out_width * out_height * 4] } else { Vec::new() },
            hash: 2_166_136_261, pipeline })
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
        if !self.pipeline {
            for byte in bytes { self.hash = (self.hash ^ u32::from(*byte)).wrapping_mul(16_777_619); }
        } else {
            let y = self.rows * self.out_height / self.height;
            if y != self.current_y { self.flush(); self.current_y = y; }
            for (x, pixel) in bytes.chunks_exact(channels).enumerate() {
                let sum = &mut self.sums[x * self.out_width / self.width];
                let alpha = if channels == 4 { u64::from(pixel[3]) } else { 255 };
                for c in 0..3 { sum[c] += u64::from(pixel[c]) * alpha; }
                sum[3] += alpha;
                sum[4] += 1;
            }
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<String, String> {
        if self.rows != self.height { return Err("Not every source row was decoded".into()); }
        let (output_bytes, output_width, output_height) = if self.pipeline {
            self.flush();
            let config = oxideav_webp::EncodeOptions::default().with_quality(80.0).with_threads(1);
            let webp = oxideav_webp::encode_rgba8(self.out_width as u32, self.out_height as u32,
                &self.output, &config).map_err(|e| e.to_string())?;
            let info = oxideav_webp::info(&webp).map_err(|e| e.to_string())?;
            if info.width as usize != self.out_width || info.height as usize != self.out_height {
                return Err("Encoded output dimensions mismatch".into());
            }
            // Verify the resulting bitstream decodes, including its alpha plane.
            let decoded = oxideav_webp::decode(&webp).map_err(|e| e.to_string())?;
            let (width, height) = (decoded.width(), decoded.height());
            (webp.len(), width, height)
        } else { (0, 0, 0) };
        Ok(format!("{{\"width\":{},\"height\":{},\"rows\":{},\"pixelHash\":{},\"outputBytes\":{},\"outputWidth\":{},\"outputHeight\":{}}}",
            self.width, self.height, self.rows, self.hash, output_bytes, output_width, output_height))
    }
}

fn run(input: &[u8], format: u32, operation: u32) -> Result<String, String> {
    if !(1..=3).contains(&operation) { return Err("Unknown raster benchmark operation".into()); }
    let pipeline = operation != 1;
    match format {
        1 => {
            let mut decoder = png::Decoder::new(Cursor::new(input));
            decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
            if reader.info().interlaced { return Err("This row benchmark requires non-interlaced PNG".into()); }
            let mut sink = Sink::new(reader.info().width as usize, reader.info().height as usize, pipeline)?;
            let (color, _) = reader.output_color_type();
            let channels = match color { png::ColorType::Rgb => 3, png::ColorType::Rgba => 4,
                _ => return Err("Raster fixtures must be RGB/RGBA".into()) };
            while let Some(row) = reader.next_row().map_err(|e| e.to_string())? {
                sink.row(row.data(), channels)?;
            }
            sink.finish()
        }
        2 => {
            let (width, height) = crate::streaming::baseline_dimensions(input)?;
            let mut sink = Sink::new(width, height, pipeline)?;
            let mut sink_error = None;
            for_each_rgb_row(input, |row| {
                if sink_error.is_none() {
                    sink_error = sink.row(row, 3).err();
                }
                Ok(())
            }).map_err(|e| e.to_string())?;
            if let Some(error) = sink_error { return Err(error); }
            sink.finish()
        }
        // Benchmark-only fallback representative for progressive JPEGs. The
        // decoder returns a full RGB frame, unlike format 2's scanline path.
        3 => {
            let decoded = libjpeg_turbo_rs::decompress_to(input, libjpeg_turbo_rs::PixelFormat::Rgb)
                .map_err(|e| e.to_string())?;
            let width = decoded.width;
            let height = decoded.height;
            let mut sink = Sink::new(width, height, pipeline)?;
            for row in decoded.data.chunks_exact(width * 3) { sink.row(row, 3)?; }
            sink.finish()
        }
        _ => Err("Unknown raster input format".into()),
    }
}

/// # Safety
/// Input must refer to a live readable allocation from this WASM module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn benchmark_raster(ptr: *const u8, len: usize, format: u32, operation: u32) -> u64 {
    let (status, text) = match run(unsafe { slice::from_raw_parts(ptr, len) }, format, operation) {
        Ok(text) => (0, text), Err(error) => (1, error),
    };
    let mut output = vec![status]; output.extend_from_slice(text.as_bytes());
    let output = output.into_boxed_slice(); let length = output.len();
    let ptr = Box::into_raw(output) as *mut u8 as usize;
    ((ptr as u64) << 32) | length as u64
}
