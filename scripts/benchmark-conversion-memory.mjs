import { readFile, writeFile } from 'node:fs/promises';
import { basename, resolve } from 'node:path';

const wasmPath = resolve('worker_image_converter_raster_benchmark.wasm');
const inputs = process.argv.slice(2);
if (inputs.length === 0) {
  throw new Error('Usage: node scripts/benchmark-conversion-memory.mjs <input.png|input.jpg> [... more fixtures]');
}

const module = await WebAssembly.compile(await readFile(wasmPath));
const results = [];

for (const inputPath of inputs) {
  const input = new Uint8Array(await readFile(inputPath));
  const loweredPath = inputPath.toLowerCase();
  const format = loweredPath.endsWith('.png') ? 1 : loweredPath.includes('progressive') && loweredPath.match(/\.jpe?g$/) ? 3 : loweredPath.match(/\.jpe?g$/) ? 2 : 0;
  if (!format) throw new Error(`Unsupported fixture extension: ${inputPath}`);
  const instance = await WebAssembly.instantiate(module, {});
  const wasm = instance.exports;
  const inputPtr = wasm.alloc(input.byteLength);
  new Uint8Array(wasm.memory.buffer, inputPtr, input.byteLength).set(input);
  wasm.heap_reset_peak();
  const packed = wasm.benchmark_raster(inputPtr, input.byteLength, format, 2);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffff_ffffn);
  const response = new Uint8Array(wasm.memory.buffer, outPtr, outLen);
  if (response[0] !== 0) throw new Error(`Conversion failed on ${inputPath}: ${new TextDecoder().decode(response.subarray(1))}`);
  results.push({ fixture: basename(inputPath), format: format === 1 ? 'PNG' : format === 3 ? 'Progressive JPEG (buffered decode benchmark)' : 'Baseline JPEG', inputBytes: input.byteLength,
    requestedHeapPeakBytes: Number(wasm.heap_peak_bytes()), result: new TextDecoder().decode(response.subarray(1)) });
  wasm.dealloc(outPtr, outLen);
  wasm.dealloc(inputPtr, input.byteLength);
}

const report = { note: 'Requested Rust/WASM allocator peak during full decode + resize + WebP encode; excludes linear-memory capacity, stack, JS, and Worker runtime overhead.', results };
await writeFile('conversion-memory-report.json', JSON.stringify(report, null, 2) + '\n');
console.log(JSON.stringify(report, null, 2));
