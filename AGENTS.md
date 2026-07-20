# AGENTS.md

## Cursor Cloud specific instructions

This is a multi-product monorepo. Standard commands live in `README.md`,
`turbovec/README.md`, `turbovec/CONTRIBUTING.md`, `docs/`, and the CI files
under `turbovec/.github/workflows/`. Notes below are only the non-obvious
caveats discovered while setting up this environment.

### Products / services

- Static explainer site (repo root: `index.html`, `styles.css`, `script.js`).
  Serve with `python3 -m http.server 8080` from the repo root; open
  `http://localhost:8080/`. No build/lint/test tooling.
- `turbovec/` — Rust crate + PyO3/maturin Python bindings. This is the main
  library with an automated test suite (`turbovec/.github/workflows/ci.yml`).
- `android/TurboQuantBench/` — Gradle Android apps (benchmark app, `turbovec-lib`
  AAR, sample app). See below.

### Rust (`turbovec/`)

- The crate uses `avx512f`/`avx512bw` `#[target_feature]`s in
  `turbovec/src/search.rs`, which require a **recent stable Rust (>= 1.89)**.
  The preinstalled toolchain may be older (1.83) and will fail to compile with
  `error[E0658]: the target feature 'avx512f' is currently unstable`. Fix with
  `rustup update stable && rustup default stable` (already done in the snapshot;
  re-run if you see that error).
- Linux builds link OpenBLAS via `build.rs`; `libopenblas-dev` and `pkg-config`
  are required system deps (installed in the snapshot).
- Test: `cd turbovec && cargo test -p turbovec --release`. Also run the CI
  downstream smoke test: `cargo run --release --manifest-path examples/downstream-smoke/Cargo.toml`.
- Release profile uses LTO + `codegen-units=1`, so the first build is slow
  (~1-2 min); subsequent builds are incremental.

### Python bindings (`turbovec/turbovec-python`)

- Use the prebuilt virtualenv at `~/.venvs/turbovec` (it has `maturin`,
  `pytest`, `patchelf`, the built `turbovec` wheel, and the four integration
  extras installed). `maturin` needs `patchelf` on Linux to bundle OpenBLAS.
- After changing Rust code, rebuild + reinstall the wheel before testing:
  `cd turbovec/turbovec-python && ~/.venvs/turbovec/bin/maturin build --release --out dist && ~/.venvs/turbovec/bin/pip install --force-reinstall dist/*.whl`.
- Run tests from `turbovec/`: `~/.venvs/turbovec/bin/pytest turbovec-python/tests/ -v`.
- The Python class is `turbovec.TurboQuantIndex(dim, bit_width)` (not `Index`).

### Known pre-existing test failures (NOT environment problems)

- `test_id_map.py`, `test_index.py`, `test_security.py`: the `bit_width=8`
  rejection cases fail because the `turbovec-android` branch intentionally
  **added 8-bit index support** (see root `README.md` "Rust Changes"); these
  tests were not updated to reflect that 8-bit is now valid.
- `test_haystack.py::test_pipeline_end_to_end_retrieval` fails when
  `haystack-ai >= 3.0` is installed (it moved `SentenceTransformersTextEmbedder`).
  The extra is unpinned; pin `haystack-ai<3` if that test matters.
- The remaining ~374 tests pass.

### Android (`android/TurboQuantBench/`)

- Requires Android SDK + NDK 27.2, JDK 17, and Rust with the
  `aarch64-linux-android` target; Gradle `preBuild` invokes `cargo build`.
- Apps target `arm64-v8a` only, so end-to-end runs need a physical arm64 device
  or arm64 emulator. This is not runnable E2E in the x86_64 cloud VM; prebuilt
  APK/AAR artifacts live in `releases/android/`.
