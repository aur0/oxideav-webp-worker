import converterModule from "../worker_image_converter.wasm";

interface ConverterExports extends WebAssembly.Exports {
  memory: WebAssembly.Memory;
  alloc(length: number): number;
  dealloc(pointer: number, length: number): void;
  convert_resized(pointer: number, length: number, quality: number, size: number): bigint;
}

let converterPromise: Promise<ConverterExports> | undefined;

function converter(): Promise<ConverterExports> {
  converterPromise ??= WebAssembly.instantiate(converterModule, {}).then((instance) =>
    instance.exports as ConverterExports,
  );
  return converterPromise;
}

function json(message: string, status: number): Response {
  return Response.json({ error: message }, { status });
}

export default {
  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname !== "/convert") return json("Not found", 404);
    if (request.method !== "POST") {
      return new Response("Method not allowed", { status: 405, headers: { Allow: "POST" } });
    }

    const contentType = request.headers.get("content-type")?.split(";", 1)[0].trim().toLowerCase();
    if (!contentType || !["image/png", "image/jpeg", "image/webp"].includes(contentType)) {
      return json("Send a PNG, JPEG, or WebP image as the request body", 415);
    }

    const quality = Number(url.searchParams.get("quality") ?? "80");
    const size = Number(url.searchParams.get("size") ?? "1280");
    if (!Number.isInteger(quality) || quality < 1 || quality > 100) return json("quality must be 1-100", 400);
    if (!Number.isInteger(size) || size < 1 || size > 16_383) return json("size must be 1-16383", 400);

    const input = new Uint8Array(await request.arrayBuffer());
    if (input.byteLength === 0 || input.byteLength > 10_000_000) {
      return json("Image body must be between 1 byte and 10 MB", 413);
    }

    const wasm = await converter();
    const inputPointer = wasm.alloc(input.byteLength);
    try {
      new Uint8Array(wasm.memory.buffer, inputPointer, input.byteLength).set(input);
      const packed = wasm.convert_resized(inputPointer, input.byteLength, quality, size);
      const outputPointer = Number(packed >> 32n);
      const outputLength = Number(packed & 0xffff_ffffn);
      try {
        const result = new Uint8Array(wasm.memory.buffer, outputPointer, outputLength);
        if (result[0] !== 0) {
          return json(new TextDecoder().decode(result.subarray(1)), 422);
        }
        const body = result.slice(1);
        return new Response(body, {
          headers: {
            "content-type": "image/webp",
            "cache-control": "no-store",
            "x-content-type-options": "nosniff",
          },
        });
      } finally {
        wasm.dealloc(outputPointer, outputLength);
      }
    } finally {
      wasm.dealloc(inputPointer, input.byteLength);
    }
  },
};
