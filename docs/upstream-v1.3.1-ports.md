# Selected upstream v1.3.1 ports

## Comparison

Original release: [`v1.3.1`](https://github.com/larpcity/larp/releases/tag/v1.3.1), commit `01a5913403c77f5f86823079791e963f92998daf`. Fork base for this comparison: `8a325fd3a51f7c8cab0379b4693b9e2b376c63af`. Common ancestor: `6e833784677f63b6cc14929ffa0549d13ed94630`.

This is **not** a wholesale merge, a rebase onto v1.3.1, or an assertion that all original release features are present. Existing fork-specific non-RT lighting, software mesh emulation, presets, prompt switching and FrameGen/HUD controls remain intact.

Several advertised fixes were already in our ancestry or previously ported: NVIDIA mesh-object flicker, 32-lane tiled shadows, idle LDS water/plane reads and recycled-command-list state clearing. They are not counted as new fixes here.

## Selected changes

| Upstream source | Port | Scope / limit |
|---|---|---|
| `3e29efdbdb749d00ba5e9235866c61b440da7c7b` (residency portion only), `3c47b30bcefad3866e7e940af85f06a9c01335ea` (#4650) | Shared alias-pool heaps use the same HIGH WDDM residency priority as committed render/depth targets by default. | Only where the alias pool is used (card budget below 10 GiB), subject to existing supported-API checks. Original opt-out `LARP_RESIDENCY_ALIAS_POOL=0` retained. Does not allocate more VRAM or guarantee a particular FPS. No session-watch telemetry imported. |
| `323edde0edda93788e7bf58947963b16280c6f45` (#5466) | Read-lock unlocks cannot consume a concurrent active write lock's bookkeeping. | Prevents lost uploads/finalization at an overlapping pointer; includes regression coverage. |
| `45a1509f818b848fd2083455912a2f9aad72a562` (#5461) | Queued DirectStorage reads retain the source file COM reference until processing/release. | Protects queued work when the title releases its own handle; includes lifetime tests. |
| `f2f86d229bd87f8bbf197ce9347e23376d26b4d5` (#5065), `0f50bf7b181a9df3f3ea5a0bbdb8998d8486cccc` (#5356) | Treat unknown disk free space conservatively; stop decoded-result cache growth before consuming the last 10 GiB. | Checks before first entry and after each 256 MiB stored. No existing data is deleted. Concurrent unrelated disk writers can still consume space between checks. Does not cap text support logs. |
| `15e1720e95ca163550e41e55a6b86c5597e2dc10` (#4355) | Sync converted cache output before publication and reject empty torn entries. | Extra flush latency is on cache misses/cold writes, not the warm hit path. Cache identity/driver scoping unchanged. |

## Attribution

The selected patches retain their original authorship through source commit references and commit trailers:

- gamingwithhomie: alias-pool residency.
- yaro: write-lock bookkeeping and DirectStorage file lifetimes.
- vanya890: conservative unknown disk space.
- Jeff Mitchell / jfm1894: decoded-cache disk headroom.
- s3lverd: cache write durability / empty-entry handling.

See the original commits for their full co-author history. GPL-3.0-or-later remains applicable.

## Deliberately not imported

- Stock hardware recommendation presets: not tuned for the fork's 6 GB Pascal non-RT target.
- New weather/FOV/screen-effect hooks: separate experimental scope and overlap with fork controls.
- Upstream live prompt implementation: overlaps the guarded implementation already in this fork.
- Full translator / BDD / export rewrites: require a separately tested cache-impacting update.
- AMD/Intel/Wine-specific workarounds: not transplanted into Windows NVIDIA defaults.
- Other promising changes (save publication, commit-guard hysteresis, descriptor retirement, fog bounds) remain review candidates, not delivered features of this limited port.

## Cache and testing

**Cache: NONE** relative to test11: no translated-shader source changes, replacement shader changes, cache-key changes or weakening of per-adapter / per-driver / per-PIX pipeline blob identity. Keep caches. Switching executables may rescan the executable-keyed warm manifest without invalidating translated shaders or scoped blobs.

The final test/build results belong in the package release notes. Unit tests and synthetic GPU fixtures are not an in-game performance/visual benchmark. No claim is made that silver skin, indoor glare, glass artifacts or the 480p breakpoint is solved by these ports. The original upstream residency improvement was observed on an 8 GB GPU; it must not be presented as this fork's measured GTX 1060 result.
