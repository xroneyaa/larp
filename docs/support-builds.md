# Low-overhead support builds

## Purpose

A support build is an **optimized release executable with automatic text capture**, not a full Rust debug build. Build it with:

```powershell
cargo build --locked --release -p larp --features support-log
```

Use the same release LTO/codegen settings as the ordinary package. Do **not** add `--features diagnostics` to a normal support package. `support-log` adds only the Windows console-handle binding; it does not enable the counting allocator, per-command accounting, Tracy, Aftermath, GPU timestamps or validation layers. Other platforms retain ordinary console behavior.

## Using a published package

Install the diagnostic UPDATE over the existing same-platform installation, as with the ordinary UPDATE. Start the game with the existing launcher. No extra environment variables or launcher edits are required.

Only `larp run ... --execute` activates capture. Commands such as `config`, `zip-logs`, `startup-report`, `inspect`, `translate` and `--help` keep their normal console output and do not create or prune support logs.

The console prints the new file location before capture. While the game runs, most subsequent output goes directly to the text file rather than being duplicated to the console. An existing launcher that uses `Tee-Object` may therefore produce an almost-empty `play.log`; use the new support text file instead.

## Location and retention

- Packaged executable at `Larp\bin\larp.exe`: `Larp\logs\larp-support-*.txt`.
- Standalone executable: `logs\larp-support-*.txt` beside the executable.
- Each executed game run creates a distinct file without overwriting an earlier run.
- At startup, cleanup keeps the current file and the two newest owned, regular support files. It does not delete `play.log`, crash logs, unrelated files, directories or reparse-point entries. Active concurrent sessions can temporarily exceed three files.
- The console handles are restored on ordinary return. Once installed, the new file handle stays valid until process exit so detached/native writers cannot race a closed/reused handle; Windows releases it at exit.
- There is **no per-session size cap** and no mid-run truncation. A pathological warning flood or a very long session can still use significant disk space. Copy a useful log elsewhere before three more launches.
- Repository-derived paths and reparse-point log paths (including reparse-point ancestors) are rejected conservatively. Capture may therefore be unavailable from OneDrive-managed folders, junctions or mounted-folder installations: use an ordinary local install directory for a support run. If capture cannot start, a warning is printed and the game can continue with ordinary console logging; no permission changes are attempted.

## What is captured

The support file preserves the existing release's stdout and stderr as plain text, including:

- Executable build/commit/hash, OS, CPU, RAM, launch options and relevant environment settings.
- GPU/driver, D3D12 initialization, console profile, shader/pipeline startup and upscaler configuration.
- Existing five-second FPS, observed present-interval median/P95/P99, CPU/copy/wait accounting, pipeline/drop counts and VRAM usage/budget reports.
- Existing minute-scale process memory and host-resource reports.
- Non-RT/ambient activation and first Resolve descriptor evidence, warnings, device-removal context, native exception reports and Rust panic output when available.
- A clean-command result or full returned error chain on ordinary return.

These are existing release measurements, **not** new per-pass GPU timestamp measurements. Abrupt process termination, power loss, stack corruption or failures before capture can prevent a complete report. Native DLLs that cache their C-runtime output descriptors may not follow the redirected Windows standard handles. Existing separate crash logs remain useful.

## FPS comparison and privacy

The feature adds no per-frame instrumentation or GPU work. It writes the existing output to a file using the operating system's normal buffered file I/O. The same optimized core is used, but actual overhead depends on the disk, log volume and system; game FPS parity requires an in-game A/B test and is not guaranteed by unit tests.

For an initial report, use the same scene, save, camera, resolution and settings, warm caches, and FrameGen off. Spend at least 60 seconds in the affected interior, then exit normally and send the corresponding support text file. Leave heavy instrumentation off unless specifically requested. In particular, do not enable `LARP_GPU_TIMING`, `LARP_CARD_TIMES`, `LARP_D3D12_DEBUG`, `LARP_D3D12_GBV`, `LARP_D3D12_DRED`, captures or PIX merely to collect this log. Explicit user choices are not silently overridden; such choices can still change FPS.

Logs can include personal and game paths. Review before sharing. `bin\larp.exe zip-logs` includes support `.txt` files and applies its existing path redaction, but review the resulting ZIP too. Nothing is uploaded automatically.

Switching executables can trigger a warm-manifest rescan because it includes the executable identity. The `support-log` feature itself does not invalidate translated shaders or driver-scoped pipeline blobs; keep existing caches. A release can independently contain translator changes: **test13 has Cache: FULL relative to test12**, so full preparation is expected in both ordinary and support flavors. See [the test13 evidence](non-rt-test13.md).

## Fork publication channels

- Ordinary optimized game packages: GitHub **Release**. The newest ordinary package is **Latest**.
- Support/debug diagnostic packages: GitHub **Pre-release**, never Latest.
- Existing ordinary fork releases are reclassified without replacing their assets, moving tags or rewriting their build commits.

These channel labels follow the fork user's distribution policy. They do not certify that every platform has completed upstream's stable-release soak requirements or that unresolved game visuals/crashes are fixed.
