# Non-RT test13: lighting correctness, wave semantics and bounded performance work

## Scope and cache impact

This is a focused continuation of test12, not a wholesale upstream upgrade. It preserves the existing controller-prompt fallback, local-shadow classification, mesh/PREP fixes and optimized support-log feature.

**Cache: FULL relative to test12.** The wave fixes change the core hashed translator source (`emit/lower.rs`); the preserved-half fix also changes the already registered scoped `emit/alike.rs`. Expect full shader/pipeline preparation on the next launch. Do not hide this invalidation, weaken adapter/driver/PIX blob identity, or ask users to delete all caches. The replacement shader payload is unchanged and must be byte-checked against test12 when packaging.

No driver, TDR, registry, page-file, capability, assertion or permission settings are changed. No game executables, assets or proprietary SDK files are committed.

## Confirmed fixes

### Ambient gather sampled only 36 of 576 cells

The production FXC shader used `[unroll(4)]` around a 64-iteration loop in each of nine shared-memory tiles. With the system compiler this executes only four iterations, not an unroll factor of four. As a result, only columns 0-3 and even rows contributed to the directional light estimate.

The fix uses `[loop]`, keeping all intended 576 samples and the existing math, barriers and native-Windows NVIDIA 32x2 group shape. No new brightness clamp, reflection adjustment or shadow skip is introduced.

Red/green evidence on physical RTX 3060 Ti:

- Baseline failed when only a column outside 0-3 or an odd row was brightened.
- Fixed production shader responds to all 32 independent column probes and all 18 row probes.
- Six initialized scene/resolution combinations compare the entire 248,832-byte points output: 8x8 reference, 32x2 candidate and production selection match exactly within each normal or startup-debug/GBV configuration.
- All ambient roles and a later shared-buffer reuse cycle execute without device removal or InfoQueue error/corruption. Normal versus GBV output is **not** asserted byte-identical across compiler/validation configurations.

Correct sampling costs more than the broken loop: approximately 32-33 us for the full gather versus about 7 us for the truncated path on this RTX 3060 Ti. This is a correctness fix, not a measured FPS optimization. In-game appearance on the affected PC is unverified.

The first-two-observations-per-role logger also replaces a per-dispatch mutex with a saturating atomic counter. A 16-thread regression verifies exactly two log claims; no game-FPS gain is attributed to this small CPU-path change.

### DPP destination masks and implicit/preserved register inputs

Three translator failures were reproduced with synthetic guest instructions, required DXIL validation and full per-lane GPU readback on native-wave32 hardware:

1. **DPP destination row/bank masks:** source addressing remains in host lanes, but destination masking now uses logical guest lanes. This covers both half-local and exchanged guest64 paths, without changing the common `console_lane` contract.
2. **Implicit accumulator uniformity:** adapted upstream #2096 (`ddeceb8c38e9dfc7f1c6ef72dceb47b1b32aceeb`) conservatively, including the local legacy-MAC case. Accumulator/swap/dot inputs, all scalar dwords and special lane-state operands must participate in uniformity decisions. `v_div_fmas` is excluded from the source-only shortcut.
3. **Preserved-half uniformity:** writing a uniform low 16 bits does not make the whole VGPR uniform if the old high half varies. Both `lane_uniform` and the separate `Alike` analysis now require the old destination. Fixing only the first analysis left the physical GPU regression failing; fixing both resolves it. The existing `made::partial` classification is reused. A full overwrite is not pessimistically treated as a partial write.

Manual GPU coverage:

- DPP: guest32/64, half-local/exchange, 64/128 threads, six row masks by five bank masks: **240 combinations**, every output lane checked.
- FMAC, MAC, legacy MAC followed by a first-lane read: **12 cases**, every lane checked.
- Partial f16 write followed by a first-lane read: guest32/64, 64/128 threads, uniform/varying old-destination controls: **8 cases**.
- The old partial-write path returned `0x13c00` instead of `0x3c00` at guest32 lane 1; the old implicit accumulator path returned 33 instead of 1 at guest64 lane 32. The fixed versions pass normal and startup-enabled debug/GBV checks.

These are translator-correctness proofs, not evidence of how often the title uses these patterns or proof that indoor whiteout/silver skin is fixed. Correct cross-half exchanges can add necessary work. Native-wave64 hardware is not available and is not claimed tested.

### Optional pipeline retention: sampling and recovery

- Port upstream #4499 (`8f49177b`): count completed guarded retention candidates rather than an overall graphics counter whose sampling boundaries ordinary draws can consume.
- Recheck the pause state at completion. An actual draw request arriving during compilation still wins under the existing queue lock.
- Conservative recovery subset of upstream #2469: pause optional retention below **4 GiB of currently available commit**, resume only at **6 GiB**. No speculative page-file growth is counted.
- Serialize OS sampling and transitions; the progress thread resamples every 30 seconds even while optional retention is paused. Failed OS queries do not invent free space.
- Three deterministic regressions cover sampling cadence, in-flight demand, hysteresis and paused resampling. Existing blob-scope regressions remain mandatory.

The supplied affected-PC log pauses retention only after low FPS has already occurred for minutes. This fix is not presented as the original low-FPS or lighting root cause.

## MVFG PREP shared-read optimization

Only native Windows discrete NVIDIA selects the tiled PREP; other vendors and Wine keep the direct-texture fallback. An 8x8 group's overlapping depth/motion neighborhood is staged once in a 12x12 shared tile, including its two-texel halo. Every padded edge thread reaches the group barrier before returning. Sampling order, ties, edge rules, motion flip, output format and all other MVFG passes are preserved. No edge rejection, effect or quality setting is disabled.

A frozen pre-change PREP oracle, the production tiled path and the direct-texture fallback produce identical complete outputs in **120 initialized cases**, normal and startup-debug/GBV:

- Sizes 1x1, 7x5, 9x11, 65x37, 848x480 and 1280x720.
- Sky, flat/tied depths, depth steps, checker patterns and deterministic noise.
- Normal/reversed depth, motion flip and no-edge controls.
- NaN-seeded RGBA16F outputs, full byte comparison, finite/unwritten checks.

### Timestamp evidence and limits

Hardware: Windows, RTX 3060 Ti, NVIDIA 621.40 (`32.0.16.2140`), i5-12400F. Agility-aware isolated tests use documented executable exports and official signed SDK 1.620.2 runtime files beside the test executable.

Initial separate-submission measurements were noisy and included regressions; they are **not** used to assert a universal speedup. The final comparison uses four A/B/B/A or B/A/A/B batches in one command-list submission, 16 dispatches/batch with identical UAV barriers, three warm rounds, nine measured rounds (18 samples/path), and two process repetitions. Readback is outside timestamped regions; debug/GBV are off and GPU tests run alone.

Representative medians across the two paired repetitions, in microseconds per PREP dispatch:

| Input | Frozen reference | Tiled PREP |
|---|---:|---:|
| 848x480 flat | 75.456-75.584 | 38.080 |
| 848x480 depth step | 75.648 | 38.400 |
| 848x480 noise | 78.048-78.208 | 41.728-41.952 |
| 1280x720 depth step | 163.072-172.576 | 71.712-72.576 |
| 1920x1080 noise | 367.776-378.752 | 195.872-197.504 |

For the edge-enabled non-sky cases, every paired-round mean favored tiled PREP in both repetitions. Sky/no-edge controls have smaller/noisier gains; some tail samples regress. Clock/scheduling variation remains, especially at larger sizes. This is a warmed, repeated, single-pass measurement on Ampere, **not a game benchmark, Pascal result, whole-MVFG speedup or percentage FPS claim**. No improvement is attributed to FrameGen-off operation.

## Bounded support evidence

The first Resolve descriptor log records `main_cbv_bytes` and `pack_flag_cpu_observed` only for the known `34fb51b8a0312e82` layout. Reads are bounds-checked through the existing safe title-memory reader. The line explicitly says **CPU observation only, not GPU execution proof**: GPU-produced/copied constants can differ. This diagnostic never selects a rendering UAV or changes the existing diffuse-only semantic/format gates.

The optimized support package uses `support-log` only, fat LTO and one codegen unit. GPU timestamps/validation, Tracy, Aftermath and full diagnostics are not enabled automatically. Actual near-normal FPS still requires a same-scene game A/B test.

## Final verification and outstanding work

Final frozen-source locked workspace suites: **1,550 passed, 0 failed, 82 ignored** ordinary; **1,560 passed, 0 failed, 83 ignored** with `support-log`. The combined diagnostics/support workspace check passes. The support-only feature tree contains no diagnostics, Tracy or Aftermath. Adapter/driver/PIX blob scoping passes in both suites. Optimized executable smoke tests and package hashes are recorded separately in the release evidence after verification. Ordinary workspace tests alone can skip unsupported GPU paths, so the manual physical-GPU checks above are separate evidence. The host's existing GBV policy disables state tracking; this is not a claim of complete GPU-state validation.

**Still unresolved in-game:** lamp-triggered whiteout, occasional silver skin, remaining lighting/glass errors, the 480p `0x80000003` assertion, and approximately 20 base FPS at 720p on GTX 1060. There is no working local title or affected GPU. Screenshot symptoms are not substituted for a located pass/root cause.

For the next affected-PC run:

1. Let preparation finish. Use the same save, camera, settings and warm caches, **FrameGen off**. Compare ordinary test12/test13 base FPS without heavy profiling. Keep settings/exposure equal.
2. With test13-debug1, spend at least 60 seconds in the affected interior, look at the lamps, exit normally and retain the new support text. No remembered old timestamp is required.
3. If the slow pass is still unidentified, a **separate opt-in** 30-60-second `LARP_CARD_TIMES=1` run can identify expensive categories/pipelines. It adds timestamps and can lower FPS; do not use that FPS for the normal comparison. Queue zones include barriers/interference, not only pure kernel execution. Remove the variable afterward.
4. Check physical controller disconnect/reconnect in existing menus and gameplay. Report any crash with its native exception address/RVA and full new support log; do not disable assertions.

Selective upstream attribution: #2096 is by egemego; #4499 by cjt42554-crypto; the recovery/resampling design of #2469 is by BeegSchmooze, conservatively adapted without its speculative commit-ceiling/page-file extension. Their original commits remain available in upstream history. The partial-write two-analysis fix, bounded CPU observation and MVFG shared tile are local changes, not represented as exact upstream cherry-picks.

Publication policy: ordinary package **Release/Latest**; support/debug **Pre-release/not Latest**. These are distribution labels, not certification of all-platform soak testing. Published test12 and all earlier assets/tags remain immutable.
