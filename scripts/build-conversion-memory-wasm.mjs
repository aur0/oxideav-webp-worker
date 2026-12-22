import { copyFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { resolve } from 'node:path';

const rustc = execFileSync('rustup', ['which', '--toolchain', '1.95.0', 'rustc'], { encoding: 'utf8' }).trim();
const targetDir = resolve(process.env.CARGO_TARGET_DIR || 'target');
const result = spawnSync('rustup', [
  'run', '1.95.0', 'cargo', 'build', '--manifest-path', 'Cargo.toml',
  '--target', 'wasm32-unknown-unknown', '--release', '--features', 'benchmark-raster',
], { stdio: 'inherit', env: { ...process.env, RUSTC: rustc, CARGO_TARGET_DIR: targetDir } });
if (result.error) throw result.error;
if (result.status !== 0) process.exit(result.status ?? 1);
copyFileSync(resolve(targetDir, 'wasm32-unknown-unknown/release/worker_image_converter.wasm'),
  'worker_image_converter_raster_benchmark.wasm');
