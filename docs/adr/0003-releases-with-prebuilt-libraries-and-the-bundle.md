# ADR-0003 — Releases with prebuilt libraries and the bundle

- Status: Accepted
- Date: 2026-12-13
- Deciders: Harald Lapp (project owner)
- Amended: 2026-12-27, macOS arm64 added to the release's list (point 2)

## Context

ADR-0001 left three questions open that decide how a program gets libdbspec:

- whether QueryMole takes prebuilt libraries from libdbspec releases or builds the library from source;
- whether the bundle is embedded into the library or shipped next to it;
- whether database-specs provides a runtime bundle without `verification` (and `syntax`).

QueryMole's ADR-0058 (Proposed) has answered its side: it pins libdbspec as a submodule on a release tag, takes
`dbspec.dll` (win-x64) and `libdbspec.so` (linux-x64) from that release, checked against checksums, and builds from
source only while the pin is not on a tag. It ships `db-specs.json` as a separate file next to the program and loads
it with `LoadFromFile`. Its AppImage needs a library that loads on glibc 2.34 or older (QueryMole ADR-0027). It asks
libdbspec for tagged releases, the runtime bundle, the licence texts, checksums and a fetch script like velopack-pas's.
Its list of requests ([docs/libdbspec-requests.md](../libdbspec-requests.md)) puts releases before everything else
([docs/roadmap.md](../roadmap.md), step 0).

What exists:

- CI builds and tests on Linux (`cargo test`, C smoke test, Pascal tests) and cross-builds `dbspec.dll` with
  `x86_64-pc-windows-gnu`, uploaded as a workflow artifact. There is no tag and no release; `Cargo.toml` says `0.1.0`.
- The ABI is `0.6`. Its rules already say that status values and existing signatures never change and that new
  functions bump the minor.
- velopack-pas, the model for the Pascal side, publishes native libraries with its releases (its ADR 0009) and builds
  the Linux library in a `manylinux_2_28` container with a check of the glibc symbols (its ADR 0010).
- **The bundle as CI builds it is already a runtime bundle.** `dbspecs build` adds `verification` only when a
  `dbspecs test` run has left results in the checkout; a clean checkout has none. The bundle at the pinned commit is
  2.2 MB (1.46 MB without whitespace, 0.25 MB compressed), of which `syntax` is 0.7 MB and `keywords` 0.37 MB. The
  "about 1.9 MB of verification" in ADR-0001 was measured on a checkout with test results.

## Decision

Accepted:

1. **Tags and versions.** A release is a tag `vMAJOR.MINOR.PATCH` on `main`; `Cargo.toml`'s version equals it (the
   release workflow checks this). While the ABI is `0.x`, a release that adds functions raises the minor version; a
   release that only moves the database-specs pin (new facts, same format) or fixes bugs raises the patch version.
   The ABI version (`dbspec_abi_version`) stays separate from the release version and keeps its own rules. When the
   ABI becomes `1.0` is not decided here.

2. **What a release carries**, built by a release workflow on the tag, published only if CI passed for the tagged
   commit (a dry run otherwise, as in velopack-pas):
   - `dbspec-<version>-linux-x64.tar.gz`: `libdbspec.so`, built in the `manylinux_2_28` container for
     `x86_64-unknown-linux-gnu`. The workflow fails if the library references a glibc symbol newer than 2.28
     (`objdump -T`), so it loads on QueryMole's AppImage base (2.34) and older systems;
   - `dbspec-<version>-windows-x64.zip`: `dbspec.dll` and its import library `libdbspec.dll.a`, cross-built with
     `x86_64-pc-windows-gnu` as CI does today, the target QueryMole's fallback builds as well. The workflow fails if
     the DLL imports anything but Windows system DLLs (`objdump -p`), so no MinGW runtime DLL (`libgcc_s_seh-1.dll`,
     `libwinpthread-1.dll`) and no Visual C++ runtime has to be shipped with it;
   - `dbspec-<version>-macos-arm64.tar.gz` (added 2026-12-27: QueryMole builds for Apple Silicon, its ADR-0059):
     `libdbspec.dylib`, built on a macOS runner for `aarch64-apple-darwin` with macOS 11.0 as the oldest version and
     the install name `@rpath/libdbspec.dylib`. The workflow fails if the library needs a newer macOS, has another
     install name or loads anything but system libraries (`otool`). It is signed ad hoc by the linker, not notarised;
     the program that ships it signs its bundle. Intel Macs and a universal library only when a consumer needs them;
   - the library archives contain `include/dbspec.h`, `LICENSE` (MPL-2.0) and `BUILD-INFO.txt` (libdbspec commit, Rust
     target and version, ABI version, database-specs commit, bundle `format_version`, SHA-256 of the library);
   - `db-specs-<version>.zip`: the bundle `db-specs.json` built from the pinned database-specs commit, its
     `LICENSE` (MIT) and `BUILD-INFO.txt`; the workflow fails if the bundle has a `verification` section;
   - `SHA256SUMS` over every asset.

   Only shared libraries are published. The static library and other targets (macOS on Intel, Linux arm64, 32-bit Windows)
   can be built from source; adding one to the release is a change to this ADR's list, not a new decision. The
   Pascal binding is source and comes with the tag (GitHub's source archive, or the submodule).

3. **The bundle is shipped next to the library, not embedded.** The library loads whatever bundle the program gives
   it (`dbspec_specs_load_file` / `_load_bytes`) and checks its `format_version`; a release names the bundle it was
   tested with. A program may embed the bytes itself and use `_load_bytes`. A Cargo feature that compiles a bundle
   into the library is not built now; it can be added if a consumer needs a single file.

4. **The runtime bundle is the bundle as built in a clean checkout:** no `verification`, with `syntax` and
   `keywords`, because the roadmap's syntax check and grammar documentation (steps 4 and 5) need `syntax` at run time.
   database-specs is asked for an explicit option (`dbspecs build --runtime` or the like) that guarantees the
   section's absence instead of relying on the checkout's state, but the release does not wait for it: its check in
   point 2 covers the gap. libdbspec never edits or strips the bundle.

5. **Tested before published.** Linux: the existing CI (`cargo test` with the conformance fixtures, C smoke test,
   Pascal tests), and the C smoke test once more against the `manylinux` build. Windows: `cargo test` and the C
   smoke test for `x86_64-pc-windows-gnu` on a Windows runner, added to CI with the release workflow. macOS: `cargo test`, the C smoke test and the Pascal tests on an Apple
   Silicon runner, and the C smoke test once more against the release library. The release
   notes say what was tested where; the Pascal tests on Windows are not part of this decision.

6. **A fetch script for consumers:** `scripts/fetch-release.py` (Python standard library only) downloads the
   assets of a tag for a platform into a directory and verifies them against `SHA256SUMS`. A consumer that has
   libdbspec as a submodule calls it from there with the tag the submodule is on; it fails on a commit that is not
   a release tag, so the consumer falls back to building from source.

## Consequences

### Positive

- QueryMole and other programs get a library and a bundle that were tested together, without a Rust toolchain, and
  the same release defines the Pascal binding's source; ADR-0058's follow-ups for libdbspec are covered.
- The glibc check makes the AppImage requirement a CI failure instead of a user's crash report.
- The runtime-bundle question needs no change in database-specs to start: the clean build is already it.
- Patch releases for data-only pin moves let consumers take new facts without code changes on either side.

### Negative

- Each release is a promise: a moved pin with a security or correctness fix in the library means a new release,
  and consumers on an old tag keep the old behaviour until they move.
- The release workflow depends on the `manylinux` image and on rustup being reachable inside it; the image tag
  moves (the symbol check still guards the result).
- Libraries are not signed; a consumer that needs signed binaries builds its own.
- Windows is tested with Rust and C, not with Pascal, until a Windows Pascal job exists.
- The "no verification" property of the bundle rests on the clean checkout and the release check until
  database-specs offers an explicit option.

## Alternatives considered

- **No releases; consumers build from source.** Puts Rust and cargo into every consumer's build and CI, the cost
  QueryMole's ADR-0003 avoided; ADR-0058 keeps it only as the fallback.
- **The Linux library from the Ubuntu runner.** Its glibc (2.35 and newer) is above QueryMole's AppImage base; the
  `manylinux_2_28` build is the fix velopack-pas already made (its ADR 0010).
- **Windows with the MSVC target.** Works with Free Pascal and Delphi as well, but needs the Visual C++ runtime or a
  static CRT setting, and differs from the MinGW target QueryMole cross-builds in its fallback; one Windows flavour is
  simpler to test.
- **Embedding the bundle in the library.** One file less, but every fact change becomes a new binary, and the
  library would grow by the bundle on every platform; consumers that want one file can embed the bytes themselves.
- **libdbspec strips `verification` (and `syntax`) itself.** Edits another project's interface and would hide a
  bundle problem; a check that fails is the honest form.
- **A bundle without `syntax`.** Saves 0.7 MB, but the roadmap's next large steps need it; reconsider only if a
  consumer shows the size matters.

## Related

- [ADR-0001](0001-rust-library-with-c-abi-over-the-database-specs-bundle.md): the library and the questions this ADR
  answers (its "Not decided here" list).
- [docs/roadmap.md](../roadmap.md), step 0; [docs/libdbspec-requests.md](../libdbspec-requests.md): QueryMole's
  requests.
- QueryMole ADR-0058 (`../mysql-query-browser/docs/adr/0058-server-knowledge-from-libdbspec.md`): the consumer's
  side, its follow-ups for libdbspec; QueryMole ADR-0027: the AppImage's glibc baseline.
- velopack-pas ADR 0009 and ADR 0010: prebuilt native libraries with releases, the `manylinux_2_28` build.
- database-specs: a requested explicit runtime build option (point 4).
