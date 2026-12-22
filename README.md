# Standalone Worker image converter

Independent Rust WASM module with no Codex, Computer, network, or filesystem dependency.
Supports PNG and JPEG inputs and WebP output. WebP encoding uses
oxideav-webp 0.3.2 and oxideav-vp8 0.2.9. PNG decoding/encoding uses image 0.25.10
with its PNG feature; JPEG decode/encode uses libjpeg-turbo-rs 0.10.2. No native C dependencies.

From apps/workspace-lab:

    npm.cmd run image:wasm
    npm.cmd run test:images

Use the reusable TypeScript wrapper:

    import { imageConverter } from './image-converter';
    const webp = await imageConverter.convert(bytes, { format: 'webp', quality: 80, size: 1600 });
    const smaller = await imageConverter.convert(bytes, { format: 'webp', size: 800 });

The wrapper statically imports the module for Cloudflare Workers. Other hosts can
instantiate the .wasm with empty imports. Allocate/copy input using alloc, then
call convert(pointer, length, format, quality). Format IDs: WebP=1, PNG=2, JPEG=3.
The returned u64 is (pointer << 32) | length. Result byte 0 is status: 0 followed
by encoded bytes, or 1 followed by a UTF-8 error. Release both allocations with dealloc.

For WebP output, size is a required caller-supplied longest-edge cap (1?16383).
It preserves aspect ratio and never enlarges smaller images. For example, size
1600 changes 4000?3000 to 1600?1200 but leaves 640?480 unchanged. Size and quality
are ignored for existing WebP content, which passes through unchanged; requests
to convert WebP to PNG/JPEG are rejected. The TypeScript wrapper avoids copying
input into WASM. Native hosts can call convert_resized(ptr, len, quality, size)
with the same status-byte/result-allocation convention as convert.
The streaming converter accepts PNG/JPEG inputs only and always creates a new
WebP output; it does not accept or pass through WebP inputs.

JPEG/PNG -> resized WebP uses png row decoding and libjpeg-turbo-rs baseline JPEG rows,
integer box downscaling with premultiplied alpha, then OxideAV encoding (quality
80 by default, effort 4, one thread). Source pixels are consumed in strips;
only a destination image and one accumulator row are retained. Supported source
size: up to 48 MP, dimension at most 16383, encoded input at most 10 MB. Output
is limited to 4 MP for opaque content and 1 MP for actual transparent output.
The transparency guard runs before allocating the encoder's large working buffers;
it rejects an oversized request instead of silently reducing the requested size.
Memory increases with the requested destination dimensions;
those caps do not guarantee a whole-Worker memory bound for every size/content.
Progressive/multi-scan/CMYK JPEG, interlaced PNG, and animated PNG are rejected
before entering an unsupported buffered decode path. Grayscale, grayscale+alpha,
RGB/RGBA, and expanded palette PNGs are supported, with 16-bit input reduced to 8-bit.
Orientation and metadata are not preserved or applied.

The legacy convert export and PNG/JPEG output branches retain the 4 MP
full-resolution limit for compatibility. The TypeScript WebP route always uses
convert_resized. Screenshot callers select size 1280 explicitly.

## Benchmarks

All benchmarks are local Node/V8 tests, not deployed Worker measurements.
Requested heap counts exclude allocator overhead, stack, and transient internal
reallocation copies. WASM capacity is a retained high-water mark, not live heap.
Neither metric includes JavaScript or total isolate memory.

- npm.cmd run bench:images: instrumented PNG-to-WebP memory tests, with production
  timings measured separately. Writes artifacts/image-wasm-benchmark/report.md.
- npm.cmd run bench:decode: standalone OxideAV full-frame decode to native YUV/YUVA,
  avoiding an RGBA copy. Writes artifacts/oxideav-webp-memory/report.md.
- npm.cmd run bench:raster (or bench:raster:oxide): streaming png and
  libjpeg-turbo-rs JPEG row decoding at 12/24/48 MP, box resize to 800 pixels wide, then
  OxideAV WebP quality 80 encoding. Output is validated with OxideAV decode.
  Four runs per mode: one warm-up and three measured. PNG input pixels are hashed
  against fixture-generator expectations. Progressive JPEG, CMYK, interlaced PNG,
  and photographic fixtures are not covered. Reports use raster or raster-oxide
  prefixes under artifacts/image-wasm-benchmark.

- To measure complete JPEG-to-WebP and PNG-to-WebP conversion memory, run
  `node scripts/build-conversion-memory-wasm.mjs`, then
  `node scripts/benchmark-conversion-memory.mjs <input.jpg> <input.png> [... fixtures]`.
  This uses the same 800px box resize and WebP encode pipeline for each input,
  and writes `conversion-memory-report.json`. Peak is requested Rust allocator
  bytes, not total Cloudflare isolate RAM or retained WASM linear-memory capacity.

The raster benchmark uses one source strip and one premultiplied-alpha accumulator
row plus the small destination. It averages integer pixel bins, not Lanczos.
The row/scanline resize path is now used in production through convert_resized.
Raster/decode benchmarks expect fixtures from the 48 MP stress test. Historical
comparison reports retain the names of the libraries and versions actually tested.

The optional local 48 MP full-frame stress test uses a separate module:

`npm.cmd run bench:webp:jpeg` tests same-resolution WebP to JPEG quality 80
at 4, 6, 8, 10, 12, 24, and 48 MP, with and without real transparency.
Each fixture runs twice on a fresh instance; Chromium independently validates
output JPEG decoding and dimensions. Results are saved to `webp-jpeg-report.md`
and `webp-jpeg-results.json`. This uses the benchmark-only 48 MP module;
production limits are unchanged. Lossless WebP and animation are not covered.

    node scripts/build-image-wasm.mjs --large-images
    node --expose-gc scripts/benchmark-large-image-wasm.mjs

That build raises the pixel limit to 48 MP and PNG/JPEG decoder allocation budget
to 1 GiB solely in worker_image_converter_large_benchmark.wasm; it never replaces
the production module. This full-frame path exceeds the 128 MB Worker budget.

A separate artifacts/tiny-webp-memory crate contains the historical tiny-webp
encoder comparison. Build it for wasm32-unknown-unknown with target directory
src/codex/wasm-kernel/target, then run node --expose-gc scripts/benchmark-tiny-webp.mjs.

## Licenses

oxideav-webp and oxideav-vp8: MIT. image and png: MIT OR Apache-2.0.
The JPEG decoder/encoder libjpeg-turbo-rs is MIT OR Apache-2.0. tiny-webp's separate benchmark crate
is MIT OR Apache-2.0. Consult upstream license texts.
