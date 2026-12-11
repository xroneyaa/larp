# LarpCity (`larp`) — Non-RT / Pascal Fork (`xroneyaa/larp`)

> **Non-RT / GTX 1060 6GB (Pascal) Fork** of [`larpcity/larp`](https://github.com/larpcity/larp) (`GPL-3.0-or-later`) — **`v1.3.0-no-rt-test8` (Cache: FULL)**.
>
> > **IMPORTANT (`Cache: FULL`):** Upgrading from `test7` or earlier updates both `larp-shader` passes and `bin\shader-replace\` (including removing 9 retired graphics shaders and adding `no-rt/3592426e3e9142d8` + `b1317a69b11072be`). **Delete your old `Larp\bin\shader-replace\` folder** before extracting the new one, and **clear `Larp\cache\` once** so pipelines recompile cleanly!
> >
> > **What changed in `test8` (Per-Frame Black Spots Fix + Indoor Shadows + VODKA `v0.5.5` Opts & Graphics):**
> > - **Per-Frame Black Spots on Characters & Textures Fixed (`larp-shader` / `shaders/replace/` / `descriptor/host.rs`):**
> >   - Disabled `FAST_FP` (`512`) and `FAST_MUL_LEGACY` (`256`) by default (`mod.rs`), added `Sqrt` (`24`) to `may_be_non_finite()` (`bitcode.rs`), and guarded emulated Pascal mesh shaders (`self.emu_uav`/`emu_srv` in `shader.rs`) so `SV_Position` stays bit-exact with depth prepass (`DepthFunc == EQUAL`).
> >   - Fixed [`940c2635dc1312f4.compute.hlsl`](shaders/replace/940c2635dc1312f4.compute.hlsl) (character skin SSS & probe GI `sqrt(<0)`, `bentVec/aoFinal` division underflow, `0 * -Inf` NaNs) and [`deferred_lighting_common.hlsli`](shaders/replace/deferred_lighting_common.hlsli) (added `NonUniformResourceIndex` from PR `#2890` `2e39bc04`, safe normals, `sqrt`/`log2`/`rcp` NaN guards, and finite-output clamping before HDR `SV_Target0`).
> >   - Removed 9 retired VODKA graphics-stage shader replacements (`f12cd372c7` `#109`) that bypassed LarpCity `#2811` (`USER_ZERO`) and caused flashing/black characters and props.
> >   - Added `NoRtQuery` + neighbor-voxel guard for [`3592426e3e9142d8.compute.hlsl`](shaders/replace/3592426e3e9142d8.compute.hlsl) (`no-rt/`, stopping boiling black dither clusters), ported zero-element raw `buffer_uav` length handling (`host.rs`, `d679a5f9`), VODKA `v0.5.5` `narrow_guarded_selects()` (`8c65543e1b` `#222`), and VODKA PR `#503` `cbufferLoadLegacy` LICM guard (`opt.rs`).
> > - **Indoor Shadows Fixed (`draw.rs` / `ambient.rs` / `settings.rs`):**
> >   - Restricted `far_shadow_mesh()` (`draw.rs`) strictly to vertical 1x4 sun-cascade strips so 2D packed indoor local-light shadow atlases are never stripped; set `local_shadow_quality = 1.0` (`medium`).
> >   - Clamped `ambient.rs` room-mean bleed (`min(cells[CELLS], found)`), lowered probe cap `most` from `4.0` to `1.5` (and reflections to `min(most, 1.25)`), deepened crease AO floor (`0.25..1.0`), removed the false-positive yellow light filter in `clear_air`, and added sky early-out (`c.z >= 999.0`) + scoped UAV barriers in `raise()`.
> > - **VODKA `v0.5.5` & Pascal FPS/VRAM Wins:** Ported `fold_simple_diamonds()` + 4-lane `SLOT_TABLES` loads (`6d08b4deb6`), added [`b1317a69b11072be.compute.hlsl`](shaders/replace/b1317a69b11072be.compute.hlsl) (`efcd2aed7d`), replaced `UDiv`/`URem` with bit-shifts/masks for power-of-two `max_primitives` in [`mesh_emu.rs`](crates/larp-shader/src/emit/mesh_emu.rs), and added `async_compute_enabled = 0.0` + `decoration_texture_shift = 1.0` to `NO_RT_DEFAULTS`. (Credits: [`larpcity/larp`](https://github.com/larpcity/larp), [`skuza-oss/vodka`](https://github.com/skuza-oss/vodka), `balci3/Vice-Pascal`, `cgz12345/larp-nomesh-patch`, `nogueiraaaabb/aura`, `paulotoddy234-coder`, `Carl-Llewellyn` — all under `GPL-3.0-or-later`.)
>
> This fork enables launching and playing smoothly on GPUs without hardware Ray Tracing (RT cores) or Mesh Shaders — specifically targeting **NVIDIA GeForce GTX 1060 6GB (Pascal)**, other GTX 10-series / GTX 16-series cards, and DXR Tier 0.0 / 1.0 GPUs:
> - **Close-Up Vehicle FPS & Fullscreen Pascal Shader Optimizations (`test5`):**
>   - **Clustered Deferred Main Lighting Replacements (PR `#2890`):** hand-written wave-agnostic SM 6.6 replacements for `1cd9bc634417a981` (standard PBR) and `78a7a69c077ecfdc` (sheen/fuzz PBR), cutting pixel shader time (~24%) and freeing 32–42 GPU registers when close-up cars, headlights, and geometry fill the screen.
>   - **Compact Structured Tiled Sun Shadows (PR `#5603`) + Atomic Tile Flags (`#710`):** shrinks `CS_ShadowRenderTiledCascades` (`191ecaed66eea3b1`) DXIL by ~76.5% with 19.3× fewer SSA PHIs and -86.2% branches while keeping bit-exact shadow accuracy.
>   - **Volumetric Atmosphere / Cloud Froxel Replacement (PR `#3511`):** wave-agnostic `0184869d6e47e5fa.compute.hlsl` removing `Int64` and `!dx.precise` register overhead.
>   - **RE-Verified Vehicle / Shadow Settings (PR `#3289`) & Close-Up Car Tuning (`NO_RT_DEFAULTS`):** automatically sets `vehicle_hd_count = 0`, `vehicle_lod_bias = -0.5` (`0.5×` vehicle LOD distance — avoiding showroom-grade close-up car poly/meshlet overload), `damage_models_enabled = off`, `local_shadow_quality = low`, `directional_screen_space_shadow_quality = 0.5`, `world_height_shadow_quality = 0.5`, `shadow_grass_shadows = off`, `pom_quality = low`, and `decal_quality = medium` on cards without inline RT — fixing severe FPS drops during close-up vehicle missions while keeping `test4`'s fixed water and full-cascade shadows.
>   - **Upstream CPU / D3D12 Submission Speedups:** lock-free `card_dirty` fast path + zero-alloc `WATCH_SCRATCH` (`b99238c`), thread-affine reset command allocators (`1a0ed80`), 25 ms `fence_wait_detour` timeout (`dc60746`), and stack-allocated FSR/DittoSR dispatch bookkeeping (PR `#3756`).
> - **Red Water & Visual Bug Fixes (`test4`):**
>   - **Format-Scoped `#1818` `neutral_for()`:** restricts the `0x80` mid-grey 2D SRV stand-in strictly to RGBA/BGRA/BC1/BC2/BC3/BC5/BC7 color/normal formats so single-channel/float/mask SRVs (water masks, depth/absorption maps) stay zero-fallback instead of turning water red.
>   - **Water & Exposure Stability:** ports VODKA `#142` (`narrow_raw_loads` keeps base addresses intact to stop buffer/auto-exposure blowout), upstream PR `#3785` (`5e7cd6d3557a6c35.compute.hlsl` explicit LDS barriers + UINT UAVs), PR `#3531` (`0xcbf9b65f2249ba96` water culling & `0xbad01f53f53248e5` plane-shot idle LDS guards), and PR `#5653` (`LARP_ALIAS_SHARE=0/off/false/no` workaround parser).
> - **Significantly Improved Shadows & Graphics Quality (`test4`):**
>   - Keeps **all sun-shadow cascades enabled by default** (`LARP_SKIP_SHADOW_MESH` defaults off; opt in with `LARP_SKIP_SHADOW_MESH=far` if extra FPS is needed), sets crisp 2048 CSM sun shadows + smooth `shadow_soft_shadows = medium` + `directional_screen_space_shadow_quality = 1`, and ports PR `#710` (`191ecaed66eea3b1` atomic shadow tile flags), PR `#4426` (`CS_MinMaxGenerateMipMaps` NVIDIA 1-texel-off shadow square fix), and PR `#3854` (`Rule::LanePairs` local-shadow classifier).
>   - Upgrades [`ambient.rs`](crates/larp-gpu/src/ambient.rs) grid (`48x27` / `120x68` / `N=8` SSAO) for cleaner indoor bounce lighting and contact occlusion while keeping green/cyan filters, PR `#4307` pooled-RT clearing, and `909d7b7af414d9e0` daylight phone screen fix.
>   - Restores core water quality/lighting/waves, lighting, decals, tree/LOD detail, and native `draw_scale` by default (removed `test3`'s overly aggressive visual downgrades) while retaining safe 6 GB Pascal gains (volumetrics, tessellation, hair/fur, `motion_blur`, `heat_haze`, `mirror_quality`, `particle_quality`, texture limits).
> - **New 16:9 Sub-720p & Intermediate Resolutions (`test4`):** adds **`1600x900` (`900p`)**, **`1152x648` (`648p`)**, **`1024x576` (`580p` / `576p`)**, **`960x540` (`540p`)**, **`848x480` (`480p`)**, and **`640x360` (`360p`)** to `F10`, `settings.ini`, and `LARP_RESOLUTION`, with retail SDR mode-table + UI-pool patching so low resolutions stay sharp and do not snap back to `720p`/`1080p`.
> - **VODKA DXIL Optimizer, D3D12 Pipeline Speedups & Live `F10` Tuning:** ported `skuza-oss/vodka` DXIL optimizer Sprints 1–8 + `FAST_FP`, 17 Pascal-safe SM 6.6 Wave32 replacement shaders (`shaders/replace/`), `drivercache`, `cullfirst`, `heaps` empty-spare trimming, Zero-GS `TOPO(19)` rect bypass, `ROOT_CACHE` / `DENY_*` / `DATA_STATIC`, FSR `45%`/`40%` (`0.45`/`0.4`) presets, `F10` live `draw_scale`/`crowd_density`/`traffic_density`, `F10 -> Screen Effects` (`postfx` + `heat_haze` + `aim_vignette` toggles + `LARP_LEAVE_OUT`), `LARP_PRELOAD_THREADS_MENU`, soft-shoulder exposure (`LARP_EXPOSURE_SOFT`), `< 10 GiB` stream-budget backoff (`#3746`), AVX2 BCPack (`#1881`), multi-thread detile (`#3635`), lock-free descriptor/heaps optimizations (`#3859`, `#4219`, `#3072`, `#4234`, `#5409`, `#3667`), and `MONITORX`/`MWAITX` (`#4581`).
> - **Pascal Shader & Non-RT Foundation:** `SV_Barycentrics` geometry-shader fallback with `corner-0` copy (`#4740`–`#4744` by `Carl-Llewellyn`), compute Mesh Shader emulation + D3D12 barriers, automatic `rt_tlas_present_q = 0` + `no-bvh` (`LARP_RT_FALLBACK`) + native CSM shadows, DXR Tier 0.0 startup without exit code `78` (`#1918`), `CS_MaterialTilesInitial` barrier (`#4576`), `LARP_AMBIENT` screen-radiance lighting (`#3083`/`#3084`), and `<= 6 GiB` heap blocks (`#4574`).
>
> **GTX 1060 6GB Quick Start (`test8`):** Extract official `larp-v1.3.0-windows-FULL.zip` first, **delete any old `Larp\bin\shader-replace\` and clear `Larp\cache\` once (`Cache: FULL`)**, then extract `larp-v1.3.0-no-rt-test8-windows-UPDATE.zip` over `Larp\`. Install VC++ 2015–2022 x64 Redistributable, run `configure.cmd` -> `series-s`, and launch via `series-s.cmd`. Choose `720p`, `580p` (`1024x576`), or `480p` (`848x480`) in `F10`/`settings.ini` + FSR (`bin\fsr\`), keep graphic/shadow settings on `default` in `settings.ini` so `test8` Pascal defaults apply automatically (you can tweak `draw_scale`, `crowd_density`, `traffic_density`, and `Screen Effects` live in `F10`), and optionally set `LARP_SKIP_SHADOW_MESH=0` (if you want distant sun shadow cascades at an FPS cost) or `LARP_ALIAS_SHARE=0` if water-edge fringes appear.

---

# LarpCity (`larp`)

[![CI](https://github.com/larpcity/larp/actions/workflows/ci.yml/badge.svg)](https://github.com/larpcity/larp/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/larpcity/larp?label=latest%20stable)](https://github.com/larpcity/larp/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**LarpCity** is a modified version of [VIctory](https://github.com/Marvisak/VIctory), a
compatibility layer that runs an Xbox Series title natively on Windows from
files the user supplies. LarpCity is its own project: it is not CNF's original `larp` ("CNF-Larp", the base it started from, see [Credits](#credits-contributors--license)) and not one of the other forks (`larp-amd`, `VIda-LARP`, `larp-amd-linux`, Darner, ...). A current LarpCity build shows `LarpCity vX.Y.Z` after the game's title in the window's title bar (LarpCity releases before v1.2.4 showed `larp NN fps` with no version; a build you compile yourself shows `LarpCity dev`) and writes a `LarpCity ... larp build vX.Y.Z` line to its log at start. The program and its files keep their names: `larp.exe`, the `Larp\` folder, `settings.ini` and every `LARP_*` variable.

**This repository contains no game files, code or assets.** You need your own
copy of the game. It is not affiliated with or endorsed by the game's
developer or publisher.

> **Questions, Saves & Setup Help:** Use **[GitHub Discussions (Q&A)](https://github.com/larpcity/larp/discussions)** or join **[Fluxer](https://fluxer.gg/AIsq2bg7)** (keep **GitHub Issues** for bug reports with `zip-logs`).
>
> **Want to Help Review or Contribute?** Read **[CONTRIBUTING.md](CONTRIBUTING.md)** and check the **[Maintainer & Triage Call (#909)](https://github.com/larpcity/larp/discussions/909)**.
>
> **Radicle P2P Mirror (backup if GitHub is unavailable):** **`rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn`** — browse on **[app.radicle.xyz](https://app.radicle.xyz/nodes/iris.radicle.xyz/rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn)** or clone directly via `rad clone rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn` / `git clone https://iris.radicle.xyz/z2nvNqdyYH5xcH1zYiBKDdUS7C2cn.git`.

---

## Documentation Hub

| Guide | What It Covers |
|---|---|
| **[Releases — Which One Do I Download?](docs/releases.md)** | Stable vs AMD channels, FULL vs UPDATE zips, updating without recompiling shaders, verifying SHA-256 |
| **[Setup, Quick Start & Save Migration](docs/setup-and-quickstart.md)** | Required `Larp\` folder structure, `nv-profile`, VRAM presets (`series-s` vs `series-x`), laptop iGPU fix, save transfers, AmericasLauncher, [MFG Unlocker + Streamline](docs/setup-and-quickstart.md#6-mfg-unlocker-and-streamline-dlss-frame-generation) |
| **[Troubleshooting, Exit Codes & Crash Offsets](docs/troubleshooting-and-crashes.md)** | Instant fixes for `-2005270523`, `-1073741819` (AMD), `-1073740791` (`WaterTarget`), `-2147483645` (`+0x3e42541`, `+0x247af2d`, etc.) |
| **[Controls, Mouse & Keyboard, DualSense & Mods](docs/controls-and-input.md)** | Raw Input mouse capture, default PC action-game keys, custom [`controls.example.ini`](docs/controls.example.ini), native DualSense USB/BT, `mods\` loader |
| **[Community FAQ (Q&A)](docs/faq.md)** | Why RAM/FPS is better (UMA), Ray Tracing & resolution defaults, 5–10 min 8 GB crash fix, Profile Inspector `victory.exe` mistake, building from source |
| **[CLI & Environment Variables Reference](docs/environment-variables.md)** | Every `larp.exe` command and `LARP_*` environment switch |

---

## <a name="original-stock-source-vs-enhanced-fork"></a>Original Stock Source (CNF) vs. LarpCity

Both the **untouched original `larp` release (`1c2a608`)** and **LarpCity** (our enhanced build, the one this README describes) are preserved in this repository:

| Version | Branch / Release | Direct Source ZIP |
|---|---|---|
| **LarpCity (Recommended)** | [`main`](https://github.com/larpcity/larp/tree/main) / [**Latest Release**](https://github.com/larpcity/larp/releases/latest) | [Download LarpCity Source (.zip)](https://github.com/larpcity/larp/archive/refs/heads/main.zip) |
| **Original Stock `larp` by CNF (`1c2a608`)** | [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch / `v1c2a608-stock-original` git tag (archive — not on the Releases page) | [Download Stock Source (.zip)](https://github.com/larpcity/larp/archive/refs/tags/v1c2a608-stock-original.zip) |

---

## 5-Step Quick Start

> **Easiest:** Download the **FULL** zip from [**Releases**](https://github.com/larpcity/larp/releases/latest) (e.g. `larp-v1.1.11-windows-nvidia-FULL.zip`, or `-linux-proton-FULL.zip`; AMD Radeon users use the latest **`-amd`** pre-release such as `v1.1.11-amd`) — it is the complete ready-to-run `Larp\` folder (`configure.cmd`, `series-s.cmd`, `series-x.cmd`, `bin\larp.exe`, `bin\dlss\`, `bin\fsr\`, `bin\D3D12\`, `bin\shader-replace\`). This is LarpCity's complete package: no CNF base package or files from another fork are needed. Extract it, run `configure.cmd` once (point it at your own game folder), then `series-x.cmd` / `series-s.cmd`. The smaller **UPDATE** zip (`~15.7 MB`) is only for people who already have a working `Larp\` folder (it replaces `bin\larp.exe` and keeps saves, settings, and shader cache intact).

1. **Extract the FULL release zip** (or, if updating, extract the UPDATE zip over your existing `Larp\` folder).
2. **Run `configure.cmd`** and select your unpacked game folder (containing `game_scarlett_master.exe` and `.rpf` files).
3. **NVIDIA GPUs — Set Shader Heap once.** In File Explorer, Shift-right-click the extracted folder containing `configure.cmd` and select **Copy as path**. Open **Windows PowerShell as Administrator**, type `cd -LiteralPath ` (including the space), paste the quoted folder path, and press Enter. From that folder run:
   ```powershell
   .\bin\larp.exe nv-profile --mb 2048
   ```
   Use `--mb 1024` for 8–10 GB VRAM cards. Run `.\bin\larp.exe nv-profile` from the same folder to check the setting.
4. **Laptops / CPUs with Integrated Graphics:** Go to **Windows Settings > System > Display > Graphics**, add `Larp\bin\larp.exe`, and set it to **High Performance** (your dedicated GPU).
5. **Launch via `series-s.cmd`** (recommended for 8–12 GB VRAM) or **`series-x.cmd`** (16 GB+ VRAM). **Wait for the shader compilation counter at the top of the window to reach 100%** — keyboard, mouse, and controller input are intentionally held until compilation finishes!

---

## Fast Self-Diagnosis (Most Common Issues)

*(Full details and register/offset tables in **[docs/troubleshooting-and-crashes.md](docs/troubleshooting-and-crashes.md)**.)*

| Symptom / Error | Cause & Fix |
|---|---|
| **`exit -2005270523`** (`0x887A0005` after loading screen) | **GPU Device Removed.** On NVIDIA, run `& "C:\path\to\Larp\bin\larp.exe" nv-profile --mb 2048` (or `1024`) from **Admin PowerShell**. On 8–12 GB cards, use `series-s.cmd` and set `stream_budget = 2500` in `options.ini`. |
| **`exit -1073741819`** (`0xC0000005` on **AMD RX 9060 XT / 9070 / 9070 XT**) | If the fault is in **`amdxc64.dll`** during shader compilation, update to the newest **Windows AMD** package from the **AMD Radeon [Test]** pre-release and clear `Larp\cache` before relaunching. See [release channels](docs/releases.md#channels). |
| **`exit -1073740791`** (`WaterTarget: no host copy`) | **Wrong GPU or out of VRAM.** Force `Larp\bin\larp.exe` to **High Performance** in Windows Graphics Settings (fixes laptops/iGPUs), launch `series-s.cmd`, and set `stream_budget = 2000` in `options.ini`. |
| **`exit -2147483645`** (`+0x3e42541` in `crashes.log` after title screen) | **Missing texture DB file.** Verify `<game_dir>\data\ttdb\graphics\ttdb_graphics.ttpf` (`34,411,776` bytes) exists — incomplete game dumps sometimes omit the `graphics\` subfolder. |
| **`exit -2147483645`** (`+0x247af2d` at `System Init`, Frame 0) | **Custom output resolution assert.** **Fixed in [v4+](https://github.com/larpcity/larp/releases/latest)** (`2560x1440`, `1920x1080`, `1664x936`, `1280x720` now launch cleanly via legacy UI layout + 2 MiB-aligned UI pool sizing). On older builds, delete `resolution = ...` from `settings.ini`. |
| **`Error: no replacement shaders: none of these folders exists`** | You ran `larp.exe` outside the full Larp package. Place `larp.exe` inside **`Larp\bin\`** next to `shader-replace\`, `dlss\`, and `fsr\`, and launch via `series-s.cmd` / `series-x.cmd`. |
| **Keyboard / Mouse / Controller doesn't respond at startup** | Wait for the pipeline compilation bar at the top of the screen to finish! For DualSense/controllers, also **close Steam and DS4Windows** so they don't hijack the controller. |
| **Where is `controls.ini`? / How to transfer Darner saves?** | `controls.ini` is optional — copy [`docs/controls.example.ini`](docs/controls.example.ini) to `Larp\controls.ini` to customize keys. For saves, copy **both** `saves\` and `storage\` into `Larp\data\7952987A\` ([guide](docs/setup-and-quickstart.md#4-migrating-game-saves-darner--victory--foxhound--larp)). |
| **Missing voice audio on phone calls** | **Fixed in [`v2026.12.05-enhanced-v5`](https://github.com/larpcity/larp/releases/latest) and later releases** — ported `DECODE_CONVERT_OPUS` + `CONVERT_PCM` sample-rate conversion (`xapu.dll`) and XMA2 overlap carry/resume (`acphal.dll`). Update `Larp\bin\larp.exe` to the latest release. |

---

## Reporting Bugs (`larp zip-logs`)

If you hit an issue not covered above, generate a log archive. Before sharing, check file names and contents for personal information. The tool masks common Windows and Linux profile paths in text.

```powershell
& "C:\path\to\Larp\bin\larp.exe" zip-logs
```

Attach the generated `Larp\logs\larp-logs-*.zip` along with your GPU, driver version, CPU, RAM, and launcher (`series-s` / `series-x`) in **[GitHub Issues](https://github.com/larpcity/larp/issues)** or our **[Fluxer Community Channel](https://fluxer.gg/AIsq2bg7)**.

---

## What's Added in LarpCity (Up to v1.1.11 / v1.1.11-amd)

### Recent Release Highlights
- **v1.1.11 (Current Stable — Windows NVIDIA + Linux/Proton, Cache: NONE from `v1.1.7`–`v1.1.10`):**
  - **Hot Drawn-Pipeline Residency (`drawn-pipelines.txt`):** Records only the graphics pipelines actual draws use (zero hot-path lock contention, saved every 20 s and on exit) and keeps that hot subset resident from your 2nd launch onward — eliminating first-use driving hitches on 16–32 GB PCs without needing 64 GB RAM. Includes a built-in 4 GiB Windows commit-headroom OOM guard, `LARP_PRELOAD=1` skip, and `LARP_KEEP_DRAWN_PIPELINES=0` opt-out.
- **v1.1.11-amd (AMD Radeon [Pre-release Test]):**
  - Includes everything from `v1.1.9` + `v1.1.10` + `v1.1.11` (`#819` float null UAV, `drawn-pipelines.txt`, +12% FPS speedups, direct mouse camera, Series S 4K UI cap, auto TAA bypass with FSR, since reverted) **plus**:
  - **Pixel-shader `WaveReadLaneFirst` heap-index scalarization (#906, `LARP_HEAP_FIRST_LANE=1` on Windows AMD):** targets remaining `0x887A0006` low-VA view-heap page faults on RDNA 2/3/4 (`#151`, `#636`, `#430`) without touching compute shaders.
  - **AMD `amdxc64.dll` compiler-crash survival (#669, `LARP_COMPILER_GUARD=1`):** catches parallel compiler access violations (`#208`) on worker threads, records bad keys to `warm-bad.txt`, replaces the worker, and caps default AMD workers at 8.
  - **Opt-in AMD Radeon Anti-Lag 2 (#671, `F10 -> antilag2` or `LARP_ANTILAG2=1`)** and **Windows-only `LARP_NO_LIVE_QUADS` gate (#1039)** fixing `#1087` rainbow glass/glow on RDNA 4 under Linux/Proton.
- **v1.1.10 (Cache: NONE):**
  - **Direct 1:1 mouse camera ON by default** for KBM (`LARP_MOUSE_CAMERA=stick` or `0`/`off` to restore right-stick emulation).
  - **Series S 4K UI overlay swapchain cap (#1071)**, **Series X shorthand sub-4K presets & virtual-HUD UI pool fix (#1024)**, **automatic game TAA bypass with DLSS/FSR/DittoSR (#518, `LARP_KEEP_GAME_TAA=1` opt-out)** (since reverted: under DLSS/FSR/DittoSR the title runs its FidelityFX path instead of TAA2, so there is no second temporal pass to bypass; `taa` at `default` now keeps the title's own value and `LARP_KEEP_GAME_TAA` is gone), **Series S mode 7→6 TAA2 fallback & auto-detected `dlss\`/`fsr\` folders (#444)**, **built-in RTX 40/50 MFG Unlocker `2x`–`6x` (#640)**, **F10 Streamline/larp FG pacing switch (#503)**, **opt-in warmed graphics pipeline residency (#915, `LARP_KEEP_GRAPHICS_PIPELINES=1`, 64 GB+ RAM)**, **bounded parallel DXC builds (#531)**, and 14 maintainer-merged CPU/memory/stability fixes (`#768`, `#778`, `#805`, `#809`, `#911`, `#914`, `#934`, `#939`, `#940`, `#1095`, `#1096`, `#1106`, `#1111`, `#1127`).
- **v1.1.9 (Cache: NONE):**
  - **Measured RTX 3070 Ti A/B speedup:** **+12% median FPS** (`20.9 → 23.4`), **-20% p95** (`60.3 → 48.0 ms`), **-21% p99** (`66.6 → 52.7 ms`), **-41% longest spike** (`714.5 → 420.6 ms`) via once-per-submission buffer uploads, AVX2 shadow diffing, lock-free `RangeSet`, and DirectStorage scratch reuse (`#926`, `#899`, `#820`, `#811`, `#827`, `#868`, `#866`).
  - **RTX 5090 / Blackwell world-entry crash fix (#819)** (typed null UAVs match float channel formats), **8–12 GB VRAM pressure relief (#887, #641 `LARP_KEPT_MIPS_MB=512`)**, stale DLSS history reset (`#590`), and opt-in `LARP_REFLEX_SLEEP=0` (`#871`, `#770`).
- **v1.1.8 (Cache: NONE):**
  - Progressive host RAM leak fixed (`#795`, `#826`), 5-second periodic stutters removed (`#464`, `#497`), audio stutter/crackle fixed (`#515`, `#860` `LARP_AUDIO_LOCK=1`), hybrid-GPU laptop auto-selection (`#852`), DualSense R2 stuck-trigger fix (`#875`), 240Hz+ DSC borderless fix (`#804`), native `5120×1440` (`#508`), reversible F10 performance preset (`#824`), Linux/SteamOS/Proton `#755`/`#738`/`#720`/`#498`, and `v1.1.8-amd` live-quads breakthrough (`#353`/`#430`).
- **v1.1.7:** driver/adapter/PIX-scoped Windows PSO blobs (`#376`), NVIDIA 616.x 40–139 GB `ptxas` OOM leak fix (`#249`/`#452`), RAM-aware 9/12 pipeline workers (~8% faster cold compile) + blob-writer exit flush, configurable `LARP_PIPELINE_CACHE_DIR` / `pipeline_cache_dir` (`#512`), MFG Unlocker auto-Streamline backend (`#492`/`#438`/`#473`), per-minute `memory:` diagnostics (`#468`), Agility SDK loader (`#139`), crash stack-dump/watchdog switches (`#140`), full mouse button mapping, and optional Defender cache exclusion `.bat`.
- **v1.1.3 – v1.1.6:** `#335` BRDF/LUT drop fix, `#240` d16 integer view fix, `#227` dual-heap (1M + 2M) replacement shaders across all channels, `#153` vehicle auto-center & handbrake, `#296` live ultrawide HUD placement/scale, `#247` AMD loop register reduction, `#320`/`#301`/`#306` cross-page shader/readback/hot-path perf, `#309` `LARP_SKIP_INTRO`/`LARP_SKIP_BINK`, `#211` frame-82 audio lock fix, BC7 texture decode fix, native `3440×1440`, tabbed `F10` menu + live Controls editor, black ground tiles & save safety fixes.
- **v1.0.6 – v1.1.2:** FULL ready-to-run zips, FG UI/HUD exclusion, MVFG any-GPU frame gen, Streamline FG, DittoSR, direct 1:1 mouse camera & world-map mouse, first-person view (`F7`), wave64 stall-guard retry, Wine/Proton fixes, phone-call Opus/XMA2 audio fix, custom resolutions (`1440p`/`1080p`/`936p`/`720p`), water mosaic fix, aspect-ratio pillarbox, and 9-language UI localisation.

### Core Built-in Features
- **11-Language UI Localisation (`--lang` / `LARP_LANGUAGE` / `F10` Language Menu):** English, Deutsch, Français, Español, Italiano, Polski, Português (Brasil), Русский, Türkçe, 简体中文, and 繁體中文.
- **Full Mouse & Keyboard + Live `F10 → Controls` Editor (`LARP_CONTROLS=auto|mnk|pad`):** Raw Input mouse look, direct 1:1 camera, world-map mouse, full mouse-button bindings, keyboard driving toggle, and custom `controls.ini`.
- **Native DualSense / DualSense Edge / DualShock 4 HID** (USB & Bluetooth) with rumble, lightbar (`LARP_DS_LIGHTBAR`), adaptive triggers (`LARP_DS_TRIGGERS=1`), and PlayStation / PC keycap prompts (`LARP_PROMPTS=auto|playstation|keys|xbox`).
- **Upscalers & Frame Gen:** DLSS, FSR, DittoSR, MVFG, NVIDIA Streamline FG (`LARP_FG_BACKEND=streamline`, or picked automatically when `LARP_MFG_UNLOCKER=1` and the Streamline files are present), Reflex, HDR10 (`LARP_HDR=1`), live Exposure slider, and `LARP_MFG_UNLOCKER=1`. The multiplier is chosen in the MFG Unlocker menu (Backspace by default), not only in `F10`. Setup: [docs/setup-and-quickstart.md](docs/setup-and-quickstart.md#6-mfg-unlocker-and-streamline-dlss-frame-generation).
- **Built-in Tools:** `larp nv-profile` (auto NVIDIA shader heap without Profile Inspector), `larp zip-logs` (sanitized log packager), startup hardware/driver advisor, `mods\` DLL/ASI loader, and `LARP_TRAINER=1`.

---

## Building from Source

Requirements: Windows 10/11 x64, Rust (`stable`), Visual Studio 2022 C++ Build Tools, and Windows 10/11 SDK (`dxc.exe`).

```powershell
$env:RUSTUP_TOOLCHAIN = 'stable'
cargo test --workspace
cargo build --release -p larp
# Then copy target\release\larp.exe into your Larp\bin\ folder!
```

### Running a source build in place

`cargo build --release -p larp` makes `target\release\larp.exe` and compiles the replacement shaders into `target\shader-replace\`, which `target\release\larp.exe` finds on its own. The other runtime files are redistributable SDK files that are not in this repository; they come with the **FULL** release package. Copying `larp.exe` into a FULL package's `Larp\bin\` (above) gives it all of them. To run `target\release\larp.exe` where it was built, give it each piece:

| Runtime piece | Where `larp.exe` looks | For `target\release\larp.exe` |
|---|---|---|
| Replacement shaders | `LARP_SHADER_REPLACE`, else `shader-replace\` beside `larp.exe`, else the build tree's `target\shader-replace` | Nothing to do: `target\release\larp.exe` finds `target\shader-replace` on its own (#1897). With a custom `CARGO_TARGET_DIR`, set `LARP_SHADER_REPLACE` to that folder's `shader-replace`. Do not point it at `shaders\replace\`: those are the HLSL sources, and every file there is refused. |
| Agility SDK (D3D12 runtime) | `D3D12\D3D12Core.dll` beside `larp.exe` | Copy the package's `bin\D3D12\` folder to `target\release\D3D12\`, or take `D3D12Core.dll` and `d3d12SDKLayers.dll` from `build\native\bin\x64\` of the NuGet package [`Microsoft.Direct3D.D3D12` 1.620.2](https://www.nuget.org/packages/Microsoft.Direct3D.D3D12/1.620.2) (the version `apps/larp/src/agility.rs` asks for). Without it, larp runs on Windows' own D3D12 runtime, logs `D3D12 runtime: asking Windows for SDK version ... (no D3D12\D3D12Core.dll beside larp.exe)`, and byte-offset buffer views are off. |
| DLSS | `LARP_DLSS_PATH`, else `dlss\` beside `larp.exe` | Copy the package's `bin\dlss\` to `target\release\dlss\`, or set `LARP_DLSS_PATH` to it. |
| FSR | `LARP_FSR_PATH`, else `fsr\` beside `larp.exe` | Copy the package's `bin\fsr\` to `target\release\fsr\`, or set `LARP_FSR_PATH` to it. With neither, FSR is unavailable. |
| SDL3 (pads, optional) | `LARP_SDL_PATH`'s folder, else `SDL3.dll` beside `larp.exe` | Not in the release package. If you want it (Switch Pro, 8BitDo and generic pads), take `SDL3.dll` from an official SDL 3.4.x or newer Windows x64 release, as in [controls-and-input.md §3](docs/controls-and-input.md#3-other-controllers-via-sdl3-switch-pro-8bitdo-generic-bluetoothusb-pads). Put it in `target\release\`, or set `LARP_SDL_PATH` to its folder. A DualSense read through SDL gets no adaptive triggers or light bar effects. Without it, larp's own backend reads XInput pads and DualSense / DualShock 4 pads over HID. By default it reads the PlayStation pads only while no XInput pad is connected. `LARP_DUALSENSE=1` reads both kinds, and `LARP_DUALSENSE=0` reads no PlayStation pad. |

`larp.exe` links the Visual C++ runtime dynamically (it imports `MSVCP140.dll` and `VCRUNTIME140.dll`). Copied to a PC without the [Visual C++ 2015-2022 x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe), it will not start, so install that there first.

With no DLSS or FSR folder, nothing answers the title's upscaler and its own path runs; on NVIDIA with `series-s` that path can leave the 3D scene black (#81). Give larp the `dlss\` folder (or `LARP_UPSCALER=dlss` with `LARP_DLSS_PATH`) before reporting a black picture from a source build.

A launch from the repository root, in PowerShell:

```powershell
$env:LARP_DLSS_PATH = 'C:\path\to\dlss'      # folder with nvngx_dlss.dll
$env:LARP_UPSCALER  = 'dlss'
& .\target\release\larp.exe run "C:\path\to\game_scarlett_master.exe" --execute --console series-s
```

See **[CONTRIBUTING.md](CONTRIBUTING.md)** for PR rules, CI checks, and how to join our triage/reviewer team.

---

## Credits, Contributors & License

### Upstream Foundations
- **CNF (`larp` commit `1c2a608`, `GPL-3.0-or-later`)** — original `larp` base preserved untouched on the [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors (`GPL-3.0-or-later`).
- **[Darner](https://github.com/tyr0nsur/Darner)** and contributors (`GPL-3.0-or-later`) for DualSense HID, button prompts, `nv-profile`, HDR10, exposure, AMD `amdxc64` fixes, phone audio, direct mouse camera, and Z-ROX controller hold.
- **[XCL](https://github.com/ivall/xcl)** by ivall and contributors (`GPL-2.0-only`) as behavioral reference.

### Community Contributors & Maintainers
Huge thanks to everyone whose PRs, debugging, DRED/RGD captures, and hardware testing made LarpCity possible:
- **Core Reviewers, GPU, Shaders, Memory & Stability:** `@vanya890`, `@ZerefDragnee1l`, `@Kal0s-design`, `@weidana678-star`, `@snakeed`, `@erdtreefaithful`, `@yyc160`, `@kadiratesdev`, `@ambrosia-works`, `@Lakanya`, `@smacket-dev`, `@prikhi`, `@SteamEngineAmur`, `@ExzoTikStyle`, `@unluckiestly`, `@mikakod`, `@az1111mb`, `@HolyRoses`, `@DriifterSelf`, `@Logan1h`, `@iws322112`, `@rtho782`, `@kirksw`, `@talfour`, `@Sans0001010`, `@owsware`, `@Bud-Open`, **Mitto** (`drawn-pipelines.txt` hot-PSO residency design).
- **AMD RDNA Debugging, Live-Quads Breakthrough & Community Forks:** `@Dyll-Dot`, `@Skilletz-ttv`, `@Spo7ty`, `@iceboerg00` (`larp-amd`), `@Bov3rs` (`larp-amd`), `@Zelbrad` (`VIda-LARP`), `@StormicK` (`larp-amd-linux`), `@MrStuffnStuff` ([`MrStuffnStuff/larp-amd-linux`](https://github.com/MrStuffnStuff/larp-amd-linux)).
- **Linux / SteamOS / Proton:** `@cadae`, `@r32601366`.
- **Controls, Input, Ultrawide, UI & Localisation:** `@greedtv92`, `@IndianStalker`, `@Kassadd`, `@860776819`, `@Logard0`, `@Lynat1k`, `@Wraithstalker90`, `@H-Bole`, `@Magn-coder`, `@SheppardX`, `@Omnicrash`, `@compl3xity1337`.
- **Non-RT / Pascal Fork & Optimization Credits (`GPL-3.0-or-later`):**
  - **[`larpcity/larp`](https://github.com/larpcity/larp)** and upstream PR contributors (`Carl-Llewellyn`, `kazmc99`, `iguessrob`, `thedanmaor`, and PR `#710`, `#1818`, `#1881`, `#2563`, `#3072`, `#3531`, `#3635`, `#3667`, `#3746`, `#3785`, `#3854`, `#3859`, `#4219`, `#4234`, `#4307`, `#4426`, `#4581`, `#5405`, `#5409`, `#5653` authors).
  - **[`skuza-oss/vodka`](https://github.com/skuza-oss/vodka)** (`GPL-3.0-or-later`) for DXIL optimizer sprints + `#142` fix, `FAST_FP`, Pascal-safe SM 6.6 HLSL replacements, `drivercache`, `cullfirst`, Zero-GS `TOPO(19)` rect bypass, `heaps` spare trimming, and `postfx`/`heat_haze` toggles.
  - **[`cicicitroen/pascal-gtx10`](https://github.com/cicicitroen/pascal-gtx10)** (`GPL-3.0-or-later`) for `LARP_SKIP_SHADOW_MESH`, preload menu-thread tuning, soft-shoulder exposure, and daylight phone-screen fixes.
  - **Darner / VI-Patch & AMRIATO** for Xbox/`VI-Patch` compatibility heritage and `LARP_LEAVE_OUT` post-processing stripping presets.
- **Fluxer Community Moderators:** **Xinsys** (`Xinsys#6772`) and **NotPecunia** (`9soqko#7988`).

Licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE).

