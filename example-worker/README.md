# Minimal WebP conversion Worker

A no-database Cloudflare Worker example. It accepts a PNG, JPEG, or WebP body
at `POST /convert` and returns WebP. Input is processed in memory and is not
stored. WebP input is passed through unchanged by the converter.

## Run locally

```sh
npm install
npm run dev
```

Example request:

```sh
curl -X POST "http://localhost:8787/convert?quality=80&size=1280" \
  -H "Content-Type: image/jpeg" \
  --data-binary "@photo.jpg" \
  --output photo.webp
```

`quality` defaults to 80 (range 1-100). `size` defaults to 1280 and caps the
longest output edge without enlarging smaller images (range 1-16383). The
converter enforces its own input, dimension, and memory limits; unsupported or
invalid images receive a JSON error response.

Deploy with `npm run deploy`. This example has no database, bucket, or other
Cloudflare binding. The bundled WASM file is copied from the root project and
should be refreshed when the converter is rebuilt.

The converter dependencies and their licensing are documented in the root
README. Review those terms before deploying it in your application.
