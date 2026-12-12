# Non-RT test11: scope and validation

This experimental Windows update targets the same non-RT/mesh-emulation fork as test10. **No game or GTX 1060 in-game A/B was available on the build PC.** The changes below do not establish an achieved game-FPS target or a complete silver-lighting fix.

## Changes

- Preserve packed local-light shadow-atlas occluders. Far-cascade omission now recognizes only full-width square cells in a vertical sun strip. This is a correctness repair and may increase indoor shadow work; deleting local shadows is not a performance improvement.
- Resolve stand-in writes only compatible known diffuse UAV slots, with legacy `(1,176)` before `(1,184)`. It no longer falls back onto similarly formatted metadata/specular UAVs. Descriptor kind and explicit view/resource formats must agree. Unsupported float diffuse is skipped, not reinterpreted. A first-Resolve log records active bindings without a per-frame mutex.
- Restore title topology after mesh emulation even when the title-side cache is unchanged.
- Skip PREP's GroupID slot-map writes for multi-record shaders that never read that map. Arguments, PREP HLSL, output, bindings and barriers are unchanged.
- Combine copy-planner interval lookup/insertion, adapted from upstream #2214 (`ee001067`), preserving ordering and generation wrapping.
- Experimental immutable live prompt movies follow meaningful physical input and the last controller disconnect. Synthesized/scripted pad state is not physical connectivity. Unknown executable builds retain original icons; checked known-build hooks and static prompt styles remain documented in [controls-and-input.md](controls-and-input.md).
- Native Windows NVIDIA gather uses 32x2 groups rather than 8x8, eliminating padded output lanes. Wine and other vendors retain the original shape. All LDS, sample arithmetic and synchronization remain unchanged. The runtime-compiled stand-in is not a translated-title shader cache change.

## Isolated performance evidence

Build PC: RTX 3060 Ti, NVIDIA 621.40 (`32.0.16.2140`), Intel i5-12400F, Windows. Supported GPU fixtures use documented test executable Agility exports and Microsoft-signed SDK 1.620.2 redistributables; no driver/TDR/system or capability changes.

### PREP map gating

Seven alternating ABBA/BAAB rounds, 14 samples/path, 16 dispatch timestamp pairs/sample, copies/barriers outside pairs, same warmed PSO/input except `build_map`. Two process repeats:

| Total groups in two records | Map on median | Map off median |
|---|---:|---:|
| 64 | 2.282-2.293 us | 1.536-1.600 us |
| 512 | 6.107-6.191 us | 1.595-1.600 us |
| 4096 | 36.811-36.814 us | 1.536-1.592 us |
| 65535 (deliberately large) | 568.602-660.718 us | 1.333-1.593 us |

Zero/one-group differences were noise-scale (under 0.06 us). Savings apply only to batches whose shaders do not consume GroupID maps. In-game frequency/batch sizes are unknown. Do not convert the large synthetic case into a whole-frame speedup.

### Gather shape

Six initialized scene/resolution pairs (room, courtyard/sky, contrast; 848x480 and 1280x720), all 248,832 output bytes read back. Raw 32x2 matches the original exactly, including a startup-confirmed debug/GBV run. Seven ABBA/BAAB rounds with 16 dispatches and identical point-UAV barriers/sample: original median 8.256 us; repeated candidate medians approximately 6.85-7.01 us. Absolute gain is around 1.3-1.4 us, not 16-17% game FPS.

More aggressive compact/re-tiled gathers were rejected when exact readback failed; no tolerance was relaxed. Compiler inspection found the existing FXC `[unroll(4)]` does not mean an unroll factor: uninstrumented system FXC emits only four iterations per tile. No sampling/cost change is silently bundled into this group-shape update. A full intended 576-tap loop would add substantial arithmetic and needs separate image/performance validation.

### Copy planner

Independent old/new reference harness: 60,000 random batches and 111,151 exhaustive small sequences match. Two repeated CPU harness runs reduce overlap-heavy/mixed planner time roughly 4-18%; unchanged fast-path differences are noise/layout. This measures CPU planning only, not game frame time.

## Verification boundaries

Final frozen-source workspace run: **1,531 passed, 0 failed, 74 ignored**. Diagnostics workspace check passed, as did `legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory`. Ignored GPU fixtures are executed separately on the supported host; ordinary workspace success alone is not GPU proof.

- Production-path pure regressions cover local-shadow classification, descriptor semantic selection, mesh topology restore, PREP constants and input ownership.
- Full argument/map GPU readback covers offsets, stride padding, count zero/truncation/over-limit, cap clipping, zero Y/Z handling and untouched sentinel tails.
- Supported GPU fixtures check D3D12 InfoQueue error/corruption with debug layer and GBV. The host's existing GBV policy disables state tracking, so this is not complete GPU state validation.
- Separate-HUD regression checks all 32 SDR composition pixels; ambient smoke executes every role and a shared-buffer reuse cycle. Neither establishes title appearance, HDR or frame-generation backend correctness.
- AS3 execution and real controller disconnect/reconnect remain unverified in the title; fixed `LARP_PROMPTS=keys`, `playstation`, or `xbox` avoids live switching.
- Silver skin/indoor lighting, glass and 480p `0x80000003` startup are **not declared fixed**. Active diffuse/specular formats and the exact crash RVA are still required.
- Cache impact from test10: **NONE** for translated-title shaders and driver-scoped blobs. Keep caches. Replacement payloads must be hash-checked against test10 during packaging.

## Required next game evidence

1. Same scene/settings/save/camera, warm caches, FrameGen off, `LARP_CARD_TIMES` and `LARP_GPU_TIMING` unset: compare base FPS/frame time against test10.
2. Separate 30-60 second heavy-scene `LARP_CARD_TIMES=1` capture. Do not compare instrumented FPS to normal runs; timestamps can slow recording/submission.
3. Same silver house scene with defaults and once with `LARP_AMBIENT=0`, then restore defaults. Include `ambient resolve descriptors (first variant)` from the log.
4. Physical controller unplug, idle reconnect and meaningful input in already-visible menus/gameplay. Verify fixed-style fallback if needed.
5. For a crash, run `bin\larp.exe zip-logs`, review personal paths, and report version, GPU/driver, preset, exact resolution/upscaler and crash RVA. Exit code alone cannot locate an assertion.

GPL-3.0-or-later. Generic authored prompt/bytecode portions are adapted from VODKA `b41937665944205050d39aca516887a53b2796c9` (v0.6.3). No game assets or binaries are committed.
