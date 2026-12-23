# OxideAV WebP WASM converter

A Rust library compiled to WebAssembly for converting PNG and JPEG images to
WebP. The repository also includes a minimal no-database Cloudflare Worker
example in [`example-worker/`](./example-worker/).

## What it accepts and returns

| Item | Behavior |
| --- | --- |
| Accepted input | PNG or JPEG |
| Rejected input | WebP and other formats |
| Output | Newly encoded WebP |
| Storage | None; the example Worker processes the request in memory |
| Encoded upload size | No application-level byte-size cap |

## Format support

| Input or feature | Support | Notes |
| --- | :---: | --- |
| PNG | Yes | Up to 48 MP; includes grayscale, RGB, alpha, palette expansion, and 16-bit-to-8-bit conversion |
| Baseline JPEG | Yes | Grayscale or YCbCr; row-by-row decode; up to 48 MP |
| Progressive JPEG | Yes | Full-frame decode; up to 12 MP due to higher memory use |
| CMYK JPEG | No | Rejected |
| Other/multi-scan JPEG variants | No | Except supported progressive JPEGs above |
| Interlaced PNG | No | Rejected |
| Animated PNG (APNG) | No | Rejected |
| WebP or other input formats | No | Inputs must be PNG or JPEG |
| WebP output | Yes | Newly encoded from accepted PNG/JPEG input |
| EXIF orientation / metadata preservation | No | Orientation is not applied; metadata is not copied |

## Resize and image limits

The streaming conversion path is used by the example Worker.

| Setting | Limit / behavior |
| --- | --- |
| Source dimensions | At most 16,383 px on either side |
| Source pixel count | At most 48 megapixels |
| Progressive JPEG source pixels | At most 12 megapixels |
| Output size | Caller-selected maximum longest edge, 1–16,383 px |
| Upscaling | Never; smaller images keep their original dimensions |
| Output pixel count | No separate cap; it cannot exceed source pixels because images are not enlarged |
| Quality | Integer from 1 to 100; the Worker defaults to 80 |
| Upload bytes | No explicit converter or example-Worker byte-size cap |

For example, a 4000 × 3000 image with `size=1600` becomes 1600 × 1200. A
640 × 480 image with the same setting stays 640 × 480. `size=1600` is an
example request, not a fixed project-wide output size.

The byte-size row means this code does not impose a file-size threshold; it
does not promise unlimited requests or override hosting/runtime request limits.
The decoder and requested output still consume memory, so large images or large
requested output dimensions can exceed a Worker runtime's available memory.

## Run the example Worker

```sh
cd example-worker
npm install
npm run dev
```

The example endpoint is `POST /convert`. Its defaults are `quality=80` and
`size=1280`; both can be overridden with query parameters.

```sh
curl -X POST "http://localhost:8787/convert?quality=80&size=1280" \
  -H "Content-Type: image/jpeg" \
  --data-binary "@photo.jpg" \
  --output photo.webp
```

Deploy the example with `npm run deploy` from `example-worker/`. It needs no
database, bucket, or other Cloudflare binding. See the
[`example-worker README`](./example-worker/README.md) for details.

## Use the WASM from TypeScript

The main application wrapper uses a static WASM import:

```ts
import { imageConverter } from "./image-converter";

const webp = await imageConverter.convert(bytes, {
  format: "webp",
  quality: 80,
  size: 1600,
});
```

Other hosts can instantiate the module with empty imports. The Rust exports
`alloc`, `dealloc`, `convert`, and `convert_resized`. The resized entry point
accepts PNG/JPEG bytes, quality, and a longest-edge size. It returns a packed
`u64` containing pointer and length; the first returned byte is `0` for image
bytes or `1` for a UTF-8 error. Release input and output allocations with
`dealloc`.

## Conversion details

| Area | Implementation |
| --- | --- |
| PNG | `png` row decoder; palette expansion and 16-bit-to-8-bit conversion supported |
| JPEG | `libjpeg-turbo-rs` RGB row callback for baseline; progressive JPEGs decoded as a full RGB frame |
| Resize | Integer box downscale with premultiplied-alpha accumulation |
| WebP encode | `oxideav-webp` / `oxideav-vp8`, one thread |

Progressive JPEGs are accepted up to 12 MP because their full-frame decode uses
more memory; baseline JPEGs retain the 48 MP source cap and row-by-row path.
CMYK JPEG, unsupported multi-scan JPEG, interlaced PNG, and animated PNG are
rejected.
EXIF orientation and metadata are not applied or preserved.

## Build and basic verification

Build the standalone WASM module with:

```sh
cargo build --target wasm32-unknown-unknown --release
```

Typecheck and run the Worker example with:

```sh
cd example-worker
npm install
npm run typecheck
npm run dev
```

## Memory benchmarks

The committed [`conversion-memory-report.json`](./conversion-memory-report.json)
records 12/24/48 MP baseline JPEG and PNG conversions, a 48 MP transparent PNG,
and a 12 MP progressive JPEG. These fixtures use an 800 px resize and WebP encode.

| Fixture | Decode path in benchmark | Peak requested WASM heap |
| --- | --- | ---: |
| 12 MP baseline JPEG | Row-by-row | 11.84 MB |
| 12 MP progressive JPEG | Full-frame RGB buffer | 55.00 MB |
| 48 MP transparent PNG | Row-by-row | 33.62 MB |

The progressive result uses `libjpeg-turbo-rs::decompress_to`, which is also the
production progressive-JPEG decode path. The progressive fixture is generated from the baseline 12 MP
JPEG with:

```sh
cargo run --example make_progressive_jpeg -- input.jpg progressive.jpg
node scripts/benchmark-conversion-memory.mjs progressive.jpg
```

To rebuild and rerun with your own PNG/JPEG fixtures:

```sh
node scripts/build-conversion-memory-wasm.mjs
node scripts/benchmark-conversion-memory.mjs input.jpg input.png
```

The report measures requested Rust/WASM allocator peak bytes for full decode,
resize, and WebP encoding. It excludes stack, JavaScript, retained linear-memory
capacity, and Worker runtime overhead; it is not total Cloudflare isolate RAM.

Other historical and stress benchmarks are described in the scripts and
artifact notes. They are local measurements, not deployed Worker measurements.

## Dependencies and licenses

| Component | Purpose | License |
| --- | --- | --- |
| `libjpeg-turbo-rs` | JPEG decode and encode | MIT OR Apache-2.0 |
| `image`, `png` | PNG decode and encode | MIT OR Apache-2.0 |
| `oxideav-webp`, `oxideav-vp8` | WebP encode/decode primitives | MIT |

Check the license files and metadata for the exact versions before redistribution.
