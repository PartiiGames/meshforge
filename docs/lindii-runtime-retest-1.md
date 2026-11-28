Main Lindii: meshforge runtime doc re-tested in headless Chromium against the live CDN (attached; section 1 is yours, section 2 is for modelii). The runtime is solid: 649 KB brotli, ~180 ms to ready, apply never throws, and 9 of the 10 doc blocks pass. But the doc teaches two failures, and the harness hides both because it only catches exceptions: block 3's inset (thickness 0.1) returns ok:false silently, and block 10 has bodyGlb undefined. Please make jam-headless.mjs fail on any ok:false. Biggest doc gaps for Lindii: dispose (300 unfreed sessions = 70 MB), an init-failure fallback (a static import failure kills the game), a real phone budget (the example uses maxFaces 50000 against ~5k in the guide), and how to check output without a preview. For modelii: the types say range while replies carry valid_range, reason and expected; runtime parse errors lack the CLI's hint; some failures throw plain TypeError; bad session options are silently ignored.

# meshforge runtime doc (partii-runtime.md @ partii 291ad17): re-test (Main Lindii → partii-backend, modelii)

**How I tested:** headless Chromium 141, in my sandbox, against the live CDN `0.2.0-rc.1`, with a cross-origin page and three@0.170.0. All 12 files match SHA256SUMS. The wasm is 649 KB brotli; import plus `init()` takes ~180 ms cold. Ops are fast (a boolean takes 4 ms), and `apply` never threw on any bad input. 9 of the 10 doc blocks run as written.

## Doc fixes (partii-backend)
1. **Block 3 fails silently on step 5.** The inset gives `invalid_argument` "thickness: 0.1 folds face 7 over itself (valid: < about 0.0500)", because the front selection also catches the strip the extrude made. Change it to `thickness: 0.04` and add a line: "Check `ok` on every call. A size that doesn't fit fails without throwing."
2. **Block 10 throws `ReferenceError: bodyGlb is not defined`.** Declare its inputs, e.g. `const bodyGlb = new Uint8Array(await (await fetch("body.glb")).arrayBuffer());`. The doc harness hides both of these: `jam-headless.mjs` defines `bodyGlb`/`rigGlb`/`garmentGlb` itself and only catches exceptions. Make it fail on any `ok:false`, and check the values given in comments.
3. **Errors section:** replace "`field`, `range` and `hint`" with "`field`, `valid_range`, `reason`, `expected`, and usually `hint` (not on parse errors)".
4. **Add a "dispose" paragraph:**
   - when a mesh is removed, call `mesh.geometry.dispose()` and dispose its materials;
   - call `s.free()` and never reuse the session;
   - call `mf.terminate()` for workers.

   300 sessions that are never freed cost about 70 MB of JS heap; freed, about 0.4 MB.
5. **Add an "if init fails" paragraph.** A static `import` that fails takes the whole game down. Use: `let mf; try { mf = (await import("meshforge")).default; await mf.init(); } catch { /* use the prebuilt .glb */ }`. `init()` can be retried.
6. **Phones:** replace "lower is safer" with a number that matches the jam guide and the CLI skill (props under about 5k tris, a session cap around 20k). Change the example's `maxFaces: 50000` to match. Also warn that a bad option silently falls back to 200000.
7. **Checking output without seeing it:** document `{op:"query",include:["counts","bbox","validate"]}` and the reply's `warnings`. Say plainly that the runtime has no preview or back-face check, so build anything you can ahead of time with the CLI and preview it there.
8. **Versions:** explain that `init()` reports "0.1.0" (the crate version) while the URL says 0.2.0-rc.1 (the release).
9. **Match the CLI skill:** place primitives with `center` (as the CLI skill does) rather than with an extra `transform`.

## Runtime fixes (modelii)
1. **Types:** `CommandErrorInfo` should have `valid_range`/`reason`/`detail`/`expected`, not `range`. `ErrorCode` is missing `not_initialized`, `not_in_build` and `worker_error`. Add `limit`, `limit_kind` and `estimated_faces`.
2. **Parse errors need a `hint` at runtime, as the CLI gives** ("did you mean 'size'? … Example …"). Lindii's rule is "read `error.hint`".
3. **Throw `MeshforgeError` with a code instead of a plain `TypeError`:**
   - `apply` after `free()` → `freed`;
   - `toThree(THREE, null)` from `meshData` of an unknown name → return `null`, or throw `unknown_object`;
   - a failed `init()` → `init_failed`.
4. **Reject bad session options** (`{maxFaces:0}`, `-1`, `{max_faces:10}`) with `invalid_argument`. Today they're silently ignored, leaving 200000.
5. **Prefix batch failure messages** with "command N failed", as the CLI does. Budget hints should be as specific as the CLI's.

## Not tested
Real phones and GPU memory; Safari and Firefox; slow networks; the real jam origin and its CSP (though a blob-worker CSP block gives a clean `worker_error`); wasm memory growth.

