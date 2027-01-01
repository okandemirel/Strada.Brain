- Start: Fri Jan  1 03:12:43 UTC 2027

# W10-PKG1: prebuilt native programs, their release files and the install that fetches them

`STRADA_ENGINE` unset or not `rust` runs Node as before.

## Files

| file | what |
|---|---|
| `scripts/native-binary.mjs` | new: fetch, check, install, sweep, and the hand-off to the program |
| `bin/dist/index.js` | new: the npm `bin`; `dist/index.js`, or the program with `STRADA_ENGINE=rust` |
| `scripts/source-launcher.mjs` | `main` hands off with `STRADA_ENGINE=rust`; a checkout with no `node_modules` installs its dependencies first |
| `rust/ci/package-native.mjs` | new: the archive and the checksum file (outside `scripts/`, which is the specification) |
| `package.json` | `bin`, `files`; and `postinstall`, `postbuild`, which the unit's file list does not name |
| `package-lock.json` | `hasInstallScript` and `bin`; without the first `npm install` rewrites the lock and a checkout's update defers |
| `.gitignore` | `!bin/dist/` |
| `.github/workflows/publish-npm.yml` | builds the five programs; uploads them to the release `v<version>` before `npm publish` (job permission `contents: write`, the workflow's own token, no new secret) |
| `.github/workflows/ci.yml` | job `native`, builds all five, never fails the run (Version Bump waits for it) |
| `rust/crates/sb-app/src/native.rs` | `--strada-native-version`; what a supervisor starts after an update |
| `rust/crates/sb-app/src/index/{mod,process}.rs`, `main.rs`, `lib.rs` | the npm entry (no launcher before the app); the supervisor's child |
| `.../core/auto_updater/runtime_inspect.rs` | a program of any installed version is a runtime |
| `rust/crates/sb-devtools` (release tooling) | `cli-release-smoke` runs against the native program (`mock_tls_proxy.rs`); the env audit exempts `STRADA_NATIVE_ENTRY` and `STRADA_NATIVE_ROOT`; adds `rcgen`, `rustls` (both already in the lock) |
| `rust/crates/sb-door` (lower crate) | Windows `exec`: Node as a child, Ctrl+C and Ctrl+Break left to it, its exit code; `libc` on every target |

`strada`, `strada.js`, `strada.ps1` and `strada.cmd` are unchanged: all go through `source-launcher.mjs`.
`bin/dist/index.js` has that path because the updater finds a runtime by `dist/index.js start` in its command line.
`rust/crates/sb-app/tests/w10_swt1_cli.rs` has one line reformatted: `cargo fmt --check` failed on the base.

## Release files

Of version `<v>` of `package.json`, at `https://github.com/okandemirel/Strada.Brain/releases/download/v<v>/`:

- `strada-<v>-<platform>.gz`: the one executable, gzipped. No tar or zip, so no modes or links to lose;
  the installer sets mode 755. `<platform>`: `darwin-arm64`, `darwin-x64`, `linux-x64`, `linux-arm64`, `win32-x64`.
- `strada-<v>-SHA256SUMS`: a line `<sha256 in hex>  <archive name>` per archive.

The build sets `STRADA_BUILD_VERSION=<v>`; `strada --strada-native-version` prints it.
Linux programs are built on Ubuntu 22.04 (its glibc or newer); a Linux without glibc gets none.

## Install

`<root>/node_modules/.strada-native/<v>/strada[.exe]`, ignored by git at every commit, kept by `npm install`
and `npm prune`, removed by `npm ci` and an uninstall purge.

Download beside the target, SHA-256, unpack, ask the program its version, then rename the folder into place.
The version installed before the new one and the one started last (`.started` in the store) are kept, older ones
are removed. What cannot be removed (a running program on Windows) is moved aside and removed by a later install
or start. An `npm` update replaces the package folder: the programs are taken over from the folder npm sets aside.

The program learns its install from `STRADA_NATIVE_ROOT` (its own place does not tell it where `node_modules` is
a link). The Node that waits for the program moves to the file system root, so the process list does not name it
as a second runtime.

- Install and update reach it through `postinstall` (npm package, first `./strada`) and `postbuild`
  (`npm run build`, which both the Node and the Rust updater run). The updater's steps, messages, records and
  rollback are untouched. The command always exits 0.
- npm 12 runs no install script of a dependency (probed with 12.2.3), nor does `--ignore-scripts`: then the
  first start with `STRADA_ENGINE=rust` fetches, if no install ever tried.
- A failure prints `Strada: the native binary <v> was not installed (<reason>). Strada keeps running on Node.`
  once per version; a start says `there is no native binary <v> in this install` once more, because the
  updater swallows the build's output. Markers: `.unavailable-<v>`, `.said-<v>`; in the temp folder when the
  store cannot be written to.
- A program of another version than `package.json` is never run: Node runs.

## Not proven, and what waits

- No workflow has run: no build on macOS, Linux arm64 or Windows, no release, no registry install.
- Windows: `sb-door` type-checks for `x86_64-pc-windows-msvc`; nothing was run. The program is not expected to
  build there yet (`rust-windows.yml` has no green run), so the Windows job may fail without failing a publish,
  and the Rust root commands are Unix only: an install on Windows says so and runs Node.
- macOS: the tests are to be run there. Node sets no quarantine attribute on what it writes (not checked).
- A checkout at a version that was never published has no archive and runs on Node.
- `fetch` of Node follows no proxy variable unless `NODE_USE_ENV_PROXY` is set.
- Without install scripts (npm 12, `--ignore-scripts`) an `npm` update loses the program before: the first start
  downloads the new one.
- The publish job waits for the builds: a failed macOS or Linux build stops the `npm publish` too.
- A Node command finds a native runtime only by the runtime lock, as before (W10-SWT1).

## Proof

Linux x64, Node 26.15.0, on a release build packed by `rust/ci/package-native.mjs`, installed from the
`npm pack` tarball with `npm install -g`, fetched from a loopback server.

- `--version`, `--help`, an unknown command, `doctor`, `status`, `skill list`, `metrics`, `daemon status`,
  `learning status` and more: output and exit code equal to Node's on the same install.
- `scripts/ci/boot-smoke.mjs` through `bin` with `STRADA_ENGINE=rust`: the native program answered `/health`
  and left with 0 on SIGTERM.
- Release acceptance with `STRADA_ENGINE=rust` and a 4.2.1018 package built from its commit: 3 of 3 proven.
  It starts `dist/index.js`, so it proves the package, not the native program.
- CLI release smoke: `STRADA_ENGINE=rust STRADA_DEV_BINARY=<the installed program> strada-dev cli-release-smoke`
  passes all five scenarios; without `STRADA_ENGINE` the Node path passes as before.
  `scripts/release/cli-release-smoke.mjs` is unchanged and starts `src/index.ts` under Node itself.
  For the native program the scripted provider answers behind a loopback `CONNECT` proxy named in `HTTPS_PROXY`,
  under a certificate authority made for the run and named in `NODE_EXTRA_CA_CERTS`, both settings the product
  already reads. No product code is involved. The staged install has no `src/`, and its `dist/index.js` fails,
  so a hand-over to Node cannot pass.
- `tests/w10_pkg1_install.rs`: right, wrong checksum, wrong version, cut off, missing platform, no release,
  no network; an install killed before each step; hand-off, signals, exit codes.
- The independent check: a real `strada update` of a git checkout, with a fake `npm`, killed during and after
  the build, and one failed and rolled back; the install started on both engines each time. Seven defects found
  and repaired, each with a test.
- `status` and `kill` against a running app: the same lines for both engines.

## Gates

Linux x64, Node 26.15.0, without debug info and incremental data, with `origin/feat/rust-next` at c88bf7fb
merged. Code as of c424b207.

- `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings` (whole workspace): clean.
- `python3 ci/shard.py 0 4` to `3 4`: 4188, 4842, 4657 and 4174 tests passed at first. One failure for good,
  in shard 2: `xtask --test fix_guarded_rewrite_test`, known here because git is older than 2.44
  (`src/tests/fix-guarded.test.ts` fails for the same reason). Shard 0 failed on its first run (two direct
  `std::env` reads, repaired in c424b207; a `web-portal/dist` left over from the package proof) and was run
  again in full.
- The original's workflow-contract, release-acceptance, npm-package-contract, source-launcher and
  provider-key-literals tests: pass.
- On a program built from c424b207: the CLI release smoke, and `status`/`kill` on both engines. The other
  package proofs above ran on earlier commits of this branch.

- End: Fri Jan  1 11:05:04 UTC 2027
