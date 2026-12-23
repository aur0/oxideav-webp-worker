use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 3 { return Err("usage: make_progressive_jpeg <baseline.jpg> <progressive.jpg>".into()); }
    let input = fs::read(&args[1])?;
    let decoded = libjpeg_turbo_rs::decompress_to(&input, libjpeg_turbo_rs::PixelFormat::Rgb)?;
    let output = libjpeg_turbo_rs::Encoder::new(&decoded.data, decoded.width, decoded.height,
        libjpeg_turbo_rs::PixelFormat::Rgb).quality(80).progressive(true).encode()?;
    fs::write(&args[2], output)?;
    Ok(())
}
