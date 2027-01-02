// Cloudflare Workers sketch for the wasm32-wasi runtime pair (spec 17
// §1a) — NOT a working deployment: Workers has no WASI preview1 host,
// so the preview1 imports below must be backed by an in-isolate WASI
// implementation over the image bytes (see README.md's caveat table).
//
// The spec-17 guest contract the adapter must reproduce:
//   argv: <module> --tebako-image /tebako/payload/0/hello.tfs:0:/__tfs__
//                  --tebako-entry /__tfs__/local/hello.rb
//   env:  TEBAKO_RUNTIME_IMAGE=/tebako/env/<env-image>.tfs
//   fds:  fd 3 -> the env image directory, fd 4 -> the payload directory
//         (preopens are READ-ONLY, spec 17 §1a)

export default {
  async fetch(request, env) {
    // The two images would come from R2, not from the bundle: the ruby
    // env image exceeds the Workers module size cap.
    const runtimeModule = await env.TEBAKO_R2.get("wasi-wasm32/runtime.wasm");
    const envImage = await env.TEBAKO_R2.get("wasi-wasm32/env.tfs");
    const payload = await env.TEBAKO_R2.get("payloads/hello.tfs");
    if (!runtimeModule || !envImage || !payload) {
      return new Response("tebako: missing wasm32-wasi images in R2\n", {
        status: 500,
      });
    }

    // A Workers WASI preview1 implementation is required here. This
    // placeholder exposes the import namespace the module declares so
    // the shape of the gap is visible; a real adapter implements the
    // preview1 calls over the bytes loaded above (read-only).
    const wasi = wasiPreview1OverBytes({ envImage, payload });

    const instance = await WebAssembly.instantiate(
      await runtimeModule.arrayBuffer(),
      { wasi_snapshot_preview1: wasi },
    );
    const argv = [
      "tebako-runtime-ruby",
      "--tebako-image",
      "/tebako/payload/0/hello.tfs:0:/__tfs__",
      "--tebako-entry",
      "/__tfs__/local/hello.rb",
    ];
    const exitCode = wasi.start(instance, {
      argv,
      env: { TEBAKO_RUNTIME_IMAGE: "/tebako/env/env.tfs" },
    });
    return new Response(`guest exit ${exitCode}\n`);
  },
};

function wasiPreview1OverBytes() {
  throw new Error(
    "tebako: Cloudflare Workers has no WASI preview1 host — an in-isolate preview1 adapter over the image bytes is required (spec 17 §1a; see examples/wasi/cloudflare/README.md)",
  );
}
