//! A stand-in for the indirect light the title traces rays for, on a card
//! without host ray queries (below ray-tracing tier 1.1, `crate::rt`).
//!
//! There the title's rays find nothing: no structures are built. Its program
//! that resolves the diffuse light of its screen probes
//! (`CS_ScreenProbes_TemporalResolve_*`) then leaves the sky's light
//! outdoors, nothing indoors (walls are black where no lamp or sun reaches)
//! and, in blocks of the picture's tiles, what the probes' memory held. Right
//! after that program the light is raised to an estimate and bounded by a
//! multiple of it.
//!
//! Ported from Victory (crates/victory-gpu/src/ambient.rs, the GTX 1660
//! fork's diffuse part, GPL-3.0-or-later). That a stand-in can be put there,
//! and the shade in creases, are beloooo's find (VIctory-Belobug-AMD,
//! 06031237, 4f45ab88, cd9f78ce), which puts a constant there. The estimate
//! is worked out from the frame instead, so it follows the hour, the room and
//! its lamps: the light the visible surfaces send out (the title keeps it for
//! its own screen traces: `CS_CacheScreenSpaceRadiance`, the frame before) is
//! averaged in 32x18 cells, and every point gets the mean of the cells
//! weighted by the share of its surroundings they cover, as a directional
//! value (first-order harmonics at 96x54 points, taken between them by
//! depth). What it assumes: what is not on screen sends out what is (with a
//! slow mean, so that turning into a dark corner is not black at once). No
//! occlusion but the creases'.
//!
//! Reflections are traced too, at half the picture's size: rays the title's
//! screen-space march resolves take the light seen on screen; the others
//! find nothing, and `CS_RayMiss_*` gives each the sky's light (indoors 10 to
//! 30 times the room's: floors, eyes and glass shine). Right after that
//! program the same estimate, taken along the reflected direction, is put
//! in its place ([`Role::Miss`]); the screen-space resolve that comes next
//! still writes what it found over it.
//!
//! `LARP_AMBIENT`:
//! - unset: the estimate at [`SHARE`] (the share tested on a GTX 1660 SUPER).
//! - `0`/`off`: the title's own output.
//! - a number: that share of the estimate (1: all of it).
//! - `constant:<level>`: the same light everywhere, as beloooo's fork has it.
//!
//! `LARP_AMBIENT_SHADE=<strength>,<radius in metres>` sets the creases.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::host::{HostList, host};

#[cfg(test)]
mod gpu_tests;

/// Programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the diffuse light.
    Resolve,
    /// Keeps the light visible surfaces send out.
    Radiance,
    /// Gives the reflection rays that found nothing the sky's light
    /// (`CS_RayMiss`, not `CS_RayMiss_Volumetrics` nor the screen probes').
    Miss,
    /// Clamps indoor volumetric air sky-light inscattering (`CS_AccumulateLocalLightInscatteringVolume`).
    Air,
    /// Clamps indoor sky-tinted volumetric/transparent alpha volume (`CS_SpatialFilterAlpha`).
    Alpha,
}

/// The program's part in this, by its name in the container.
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve)
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if has(b"CS_SpatialFilterAlpha") {
        Some(Role::Alpha)
    } else if is_miss(container) {
        Some(Role::Miss)
    } else {
        None
    }
}

/// `CS_RayMiss_` and the eight hex digits of a variant's hash.
fn is_miss(container: &[u8]) -> bool {
    const NAME: &[u8] = b"CS_RayMiss_";
    container.windows(NAME.len() + 9).any(|w| {
        w.starts_with(NAME) && w[NAME.len()..NAME.len() + 8].iter().all(u8::is_ascii_hexdigit) && w[NAME.len() + 8] == b'_'
    })
}

/// Where the resolve writes the diffuse light (R9G9B9E5 as 32-bit integers)
/// and reads the scene's depth, and where the other writes the light of
/// visible surfaces: root parameter and place in its table, in dwords (as
/// Victory found them; other places are searched by format and size).
pub(crate) const LIGHT: (u8, u32) = (1, 176);
/// Alternate diffuse-light UAV slot used by Series S checkerboard resolve
/// (`CS_ScreenProbes_TemporalResolve_CB_*`).
pub(crate) const LIGHT_CB: (u8, u32) = (1, 184);
pub(crate) const DEPTH: (u8, u32) = (0, 464);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);
/// Volumetric air inscattering UAV slot (`CS_AccumulateLocalLightInscatteringVolume`).
pub(crate) const AIR: (u8, u32) = (1, 32);
/// Spatial alpha volume UAV slot (`CS_SpatialFilterAlpha`).
pub(crate) const ALPHA: (u8, u32) = (1, 24);
/// The images' formats: R32_UINT holding R9G9B9E5, R11G11B10_FLOAT.
pub(crate) const LIGHT_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32_UINT;
pub(crate) const RADIANCE_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;
pub(crate) const AIR_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;
pub(crate) const ALPHA_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;
/// Where the miss program writes the reflected light (R11G11B10, half the
/// picture's size) and reads the depth it is given (32-bit, the picture's
/// size).
pub(crate) const MISS_LIGHT: (u8, u32) = (1, 104);
pub(crate) const MISS_DEPTH: (u8, u32) = (0, 1000);
/// The miss program's first root constant: which surfaces its rays are of.
/// Water's are left as they are (the depth there is of what lies under it).
pub(crate) const MISS_OPAQUE: u32 = 0;
pub(crate) const MISS_ALPHA: u32 = 1;
/// The share of the estimate reflections take (`0.45` keeps indoor glass/rim from blowing out).
const REFLECTED: f32 = 0.45;
/// Indoor air inscattering cap as a multiple of surrounding room light (`LARP_AMBIENT_AIR`).
const AIR_DEFAULT: f32 = 0.5;
/// Indoor spatial-alpha volume cap as a multiple of surrounding room light (`LARP_AMBIENT_ALPHA`).
const ALPHA_DEFAULT: f32 = 0.5;
/// The share of the estimate with `LARP_AMBIENT` unset: keeps indoor shadows readable without
/// washing out rooms (`0.65`).
const SHARE: f32 = 0.65;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Set {
    Off,
    Estimate(f32),
    Constant(f32),
}

fn parse(set: Option<&str>) -> Set {
    let Some(set) = set else {
        return Set::Estimate(SHARE);
    };
    let number = |t: &str| t.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    match set.trim().strip_prefix("constant:") {
        Some(level) => number(level).map_or(Set::Off, Set::Constant),
        None => number(set).map_or(Set::Off, Set::Estimate),
    }
}

fn set() -> Set {
    static SET: OnceLock<Set> = OnceLock::new();
    *SET.get_or_init(|| parse(std::env::var("LARP_AMBIENT").ok().as_deref()))
}

/// Whether the stand-in runs with `set` and host ray queries `queries`: only
/// where the title's rays find nothing.
fn on_with(set: Set, queries: bool) -> bool {
    set != Set::Off && !queries
}

/// Whether the stand-in is on.
pub(crate) fn on() -> bool {
    on_with(set(), larp_shader::emit::host_inline_rt())
}

/// Strength and radius of the creases' shade.
fn shade() -> [f32; 2] {
    static SET: OnceLock<[f32; 2]> = OnceLock::new();
    *SET.get_or_init(|| {
        let mut shade = [1.0, 0.6];
        let set = std::env::var("LARP_AMBIENT_SHADE").unwrap_or_default();
        for (to, v) in shade.iter_mut().zip(set.split(',')) {
            if let Ok(v) = v.trim().parse::<f32>()
                && v.is_finite()
                && v >= 0.0
            {
                *to = v;
            }
        }
        shade
    })
}

fn parse_air(value: Option<&str>) -> f32 {
    match value {
        None => AIR_DEFAULT,
        Some(raw) => raw
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0),
    }
}

/// Indoor air inscattering cap as a multiple of surrounding room light
/// (`LARP_AMBIENT_AIR`, default `0.5`; `0` disables).
fn air() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| parse_air(std::env::var("LARP_AMBIENT_AIR").ok().as_deref()))
}

fn parse_alpha(value: Option<&str>) -> f32 {
    match value {
        None => ALPHA_DEFAULT,
        Some(raw) => raw
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0),
    }
}

/// Indoor spatial-alpha volume cap as a multiple of surrounding room light
/// (`LARP_AMBIENT_ALPHA`, default `0.5`; `0` disables).
fn alpha() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| parse_alpha(std::env::var("LARP_AMBIENT_ALPHA").ok().as_deref()))
}

/// Clock-based frame delta in milliseconds so walking into a dark room snaps
/// promptly and settles smoothly regardless of frame rate.
fn frame_ms(role: Role) -> f32 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    static DT: AtomicU32 = AtomicU32::new(0x4204_0000); // 33.0 ms
    if role != Role::Radiance {
        return f32::from_bits(DT.load(Ordering::Relaxed));
    }
    let now = EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let last = LAST.swap(now, Ordering::Relaxed);
    let dt = match now.saturating_sub(last) {
        0 => 1.0,
        dt if last == 0 || dt > 1000 => 33.0,
        dt => dt as f32,
    };
    DT.store(dt.to_bits(), Ordering::Relaxed);
    dt
}

/// The format a shader reads the depth plane of a texture of `format` as.
pub(crate) fn depth_read(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_FLOAT => Some(DXGI_FORMAT_R32_FLOAT),
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS),
        _ => None,
    }
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=13, b0), DescriptorTable(SRV(t0), UAV(u0)), UAV(u1), UAV(u2)"
#define CX 32
#define CY 18
#define CELLS (CX * CY)
#define PX 96
#define PY 54
cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; uint first; float air;
    float jump;
};
Texture2D<float> depth : register(t0);
// Cells: the light they send out (then, at CELLS, the slow mean), from
// CELLS + 1 on where they are.
RWStructuredBuffer<float4> cells : register(u1);
// Three a point: red, green and blue, each a mean and a direction.
RWStructuredBuffer<float4> points : register(u2);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

// The point seen at a texel, in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    if (at.x >= CX || at.y >= CY) return;
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        // Soft Reinhard compression keeps sunlit windows from blowing out indoor rooms.
        float lum = dot(c, LUMA);
        sum += c / (1.0 + lum / 18.0);
    }
    cells[at.y * CX + at.x] = float4(sum / 25.0, 1.0);
}
groupshared float3 gs_mean[64];
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void mean(uint tid : SV_GroupIndex) {
    float3 sum = 0;
    for (uint i = tid; i < CELLS; i += 64) sum += cells[i].rgb;
    gs_mean[tid] = sum;
    GroupMemoryBarrierWithGroupSync();
    if (tid < 32) gs_mean[tid] += gs_mean[tid + 32];
    GroupMemoryBarrierWithGroupSync();
    if (tid < 16) gs_mean[tid] += gs_mean[tid + 16];
    GroupMemoryBarrierWithGroupSync();
    if (tid < 8) gs_mean[tid] += gs_mean[tid + 8];
    GroupMemoryBarrierWithGroupSync();
    if (tid < 4) gs_mean[tid] += gs_mean[tid + 4];
    GroupMemoryBarrierWithGroupSync();
    if (tid < 2) gs_mean[tid] += gs_mean[tid + 2];
    GroupMemoryBarrierWithGroupSync();
    if (tid == 0) {
        float4 was = cells[CELLS];
        float3 now = (gs_mean[0] + gs_mean[1]) / CELLS;
        float3 next = now;
        if (first == 0u && was.a > 0.0 && !any(isnan(was.rgb)) && !any(isinf(was.rgb))) {
            float a = max(dot(now, LUMA), 1e-5), b = max(dot(was.rgb, LUMA), 1e-5);
            bool jumped = jump > 0.0 && max(a / b, b / a) > jump;
            next = lerp(was.rgb, now, jumped ? 1.0 : follow);
        }
        cells[CELLS] = float4(next, 1.0);
    }
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    if (at.x >= CX || at.y >= CY) return;
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    // Cap solid-angle weight at 100 (10m) so a sunlit window (1,000,000 weight) cannot flood
    // an interior room and erase indoor shadows.
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, min(p.z * p.z, 100.0));
}
#endif

#ifdef GATHER
// LDS-tiled gather (CELLS = 9 * 64 tiled cells; group shape only varies below).
groupshared float4 gs_pos[64];
groupshared float3 gs_lit[64];
[RootSignature(RS)]
#ifdef GATHER_WIDE
[numthreads(32, 2, 1)]
#else
[numthreads(8, 8, 1)]
#endif
void gather(uint3 at : SV_DispatchThreadID, uint gid : SV_GroupIndex) {
    bool inside = at.x < PX && at.y < PY;
    float2 size = float2(width, height);
    uint2 clamped = min(at.xy, uint2(PX - 1, PY - 1));
    float3 p = seen(int2((float2(clamped) + 0.5) * size / float2(PX, PY)), size);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint base = 0; base < CELLS; base += 64) {
        uint idx = base + gid;
        gs_pos[gid] = cells[CELLS + 1 + idx];
        gs_lit[gid] = cells[idx].rgb;
        GroupMemoryBarrierWithGroupSync();
        // FXC treats unroll(4) as a four-iteration limit, not an unroll
        // factor. Keep all cells instead of only the first four per tile.
        [loop]
        for (uint j = 0; j < 64; j++) {
            float4 c = gs_pos[j];
            float3 L = gs_lit[j];
            float3 d = c.xyz - p;
            float dd = dot(d, d);
            float w = c.w / (dd + r2);
            float3 wdir = (w * rsqrt(dd + 0.25 * r2)) * d;
            whole += w;
            toward += wdir;
            light += w * L;
            red += L.r * wdir;
            green += L.g * wdir;
            blue += L.b * wdir;
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (!inside) return;
    float inv = rcp(max(whole, 1e-6));
    light *= inv;
    toward *= inv;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red * inv - light.r * toward, light.r);
    points[at0 + 1] = float4(green * inv - light.g * toward, light.g);
    points[at0 + 2] = float4(blue * inv - light.b * toward, light.b);
}
#endif

#if defined(REFLECT) || defined(RAISE) || defined(AIR)
bool is_probe_garbage(float3 c) {
    if (any(isnan(c)) || any(isinf(c))) return true;
    if (c.g < 0.78 * min(c.r, c.b) && max(c.r, c.b) > 0.015) return true;
    if (c.b > 3.5 * c.g && c.b > 1.35 * c.r && c.b > 0.015) return true;
    if (c.g > 1.42 * max(c.r, c.b) && c.g > 0.015) return true;
    if (c.r < 0.30 * min(c.g, c.b) && c.g > 0.85 * c.b && max(c.g, c.b) > 0.015) return true;
    return false;
}
#endif

#ifdef AIR
RWTexture3D<float4> scattered : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void clear_air(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    scattered.GetDimensions(w, h, d);
    if (w == 0 || h == 0 || d == 0 || at.x >= w || at.y >= h || at.z >= d) return;
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(w, h) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 seen_there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float room_luma = dot(cells[CELLS].rgb, LUMA);
    float local_luma = dot(seen_there, LUMA);
    float base_luma = min(min(room_luma, local_luma), 1.5);
    float cap = air * base_luma;
    float4 orig = scattered[at];
    float3 c = orig.rgb;
    if (any(isnan(c)) || any(isinf(c))) {
        scattered[at] = float4(0.0, 0.0, 0.0, orig.a);
        return;
    }
    c = max(c, 0.0);
    if (first == 0u && is_probe_garbage(c)) {
        scattered[at] = float4(0.0, 0.0, 0.0, orig.a);
        return;
    }
    float has = dot(c, LUMA);
    if (has > cap && has > 1e-6) scattered[at] = float4(c * (cap / has), orig.a);
}
#endif

#ifdef REFLECT
RWTexture2D<float3> reflected : register(u0);
// Each texel of the reflections' image (half the picture's size): the light
// the points around send along the reflected direction, as `raise` takes it
// along the normal; `level` is the share.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void reflect_light(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    reflected.GetDimensions(w, h);
    if (at.x >= w || at.y >= h) return;
    if (first != 0u) {
        float3 fill = max(cells[CELLS].rgb * level, 0.0);
        reflected[at.xy] = any(isnan(fill)) || any(isinf(fill)) ? 0.0 : fill;
        return;
    }
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(w, h));
    float3 c = seen(p, size);
    // Replace sky/missing-depth pixels cleanly rather than leaving stale title probe garbage on glass.
    if (c.z >= 999.0) {
        float3 fill = max(cells[CELLS].rgb * level, 0.0);
        reflected[at.xy] = any(isnan(fill)) || any(isinf(fill)) ? 0.0 : fill;
        return;
    }
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    float3 v = normalize(c);
    float3 ray = v - 2.0 * dot(v, n) * n;
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float wgt = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += wgt * points[at0];
        sg += wgt * points[at0 + 1];
        sb += wgt * points[at0 + 2];
        sum += wgt;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = all + 1.6 * float3(dot(sr.xyz, ray), dot(sg.xyz, ray), dot(sb.xyz, ray)) / sum;
    found = clamp(found, 0.1 * all, 2.2 * all);
    float3 room_light = min(cells[CELLS].rgb, max(found, 0.0));
    found = lerp(found, room_light, 0.2) * level;
    reflected[at.xy] = any(isnan(found)) || any(isinf(found)) ? 0.0 : max(found, 0.0);
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    if (c.z >= 999.0) return;
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    // Crease AO with deterministic 2x2 Bayer phase + depth-jump rejection (fast & noise-free).
    float open = 1.0;
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 48.0);
    float bayer = float(((p.x & 1) * 2 + (p.y & 1) * 3) & 3) * 0.25;
    if (strength > 0.0 && px >= 1.5 && c.z < 180.0) {
        float sum = 0.0;
        const int N = 6;
        float inv_r2 = rcp(radius * radius);
        [unroll]
        for (int i = 0; i < N; i++) {
            float a = (i + bayer) * (6.2831853 / N);
            float sa, ca;
            sincos(a, sa, ca);
            float2 o = float2(ca, sa) * (sqrt((i + 0.5) / N) * px);
            float3 sp = seen(p + int2(round(o)), size);
            if (sp.z >= 180.0) continue;
            float3 v = sp - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.012 * c.z - 0.025;
            float range_w = saturate(1.0 - vv * inv_r2);
            float depth_jump = abs(v.z) / max(0.055 * c.z, 0.14);
            range_w *= smoothstep(1.0, 0.0, depth_jump);
            sum += max(over, 0.0) * rsqrt(vv + 1e-6) * range_w;
        }
        open = lerp(0.55, 1.0, saturate(1.0 - strength * 1.4 * sum / N));
    }
    float3 found;
    if (constant > 0.0) {
        found = float3(1.0, 0.98, 0.94) * constant * open;
        light[p] = pack(found);
        return;
    }
    // Depth-aware bilinear probe lookup.
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        sum += w;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    found = all + 1.15 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found = clamp(found, 0.35 * all, 1.8 * all);
    float3 room_light = min(cells[CELLS].rgb, max(found, 0.0));
    found = lerp(found, room_light, 0.22) * level * open;
    found = any(isnan(found)) || any(isinf(found)) ? 0.0 : max(found, 0.0);
    float3 was = unpack(light[p]);
    if (is_probe_garbage(was)) was = 0.0;
    was = min(was, found * most);
    light[p] = pack(max(was, found));
}
#endif
"#;

/// Bytes of the cells' buffer and of the points'.
const CELLS: u64 = 32 * 18;
const CELL_BYTES: u64 = (2 * CELLS + 1) * 16;
const POINT_BYTES: u64 = 96 * 54 * 48;
/// View pairs (depth, image) the pass cycles through in its heap: far more
/// than the dispatches of the frames in flight.
const PAIRS: u32 = 256;
const GATHER_BASE_GROUPS: (u32, u32) = (12, 7);
const GATHER_WIDE_GROUPS: (u32, u32) = (3, 27);

/// Only the measured native NVIDIA path changes; Wine/other vendors retain stock.
fn gather_wide(nvidia: bool, wine: bool) -> bool {
    cfg!(target_os = "windows") && nvidia && !wine
}

fn gather_groups(wide: bool) -> (u32, u32) {
    if wide { GATHER_WIDE_GROUPS } else { GATHER_BASE_GROUPS }
}

struct Pass {
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    gather_groups: (u32, u32),
    raise: ID3D12PipelineState,
    reflect: ID3D12PipelineState,
    air: ID3D12PipelineState,
    cells: ID3D12Resource,
    points: ID3D12Resource,
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn make(device: &ID3D12Device, wide: bool, buffer: impl Fn(u64) -> Option<ID3D12Resource>) -> windows::core::Result<Pass> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut pipeline = |part: &str, entry| -> windows::core::Result<ID3D12PipelineState> {
        let extra = if part == "GATHER" && wide { "#define GATHER_WIDE\n" } else { "" };
        let code = crate::host::compile(&format!("#define {part}\n{extra}{SOURCE}"), entry, s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            device.CreateComputePipelineState(&desc)
        }
    };
    let keep = pipeline("KEEP", s!("keep"))?;
    let mean = pipeline("KEEP", s!("mean"))?;
    let place = pipeline("PLACE", s!("place"))?;
    let gather = pipeline("GATHER", s!("gather"))?;
    let raise = pipeline("RAISE", s!("raise"))?;
    let reflect = pipeline("REFLECT", s!("reflect_light"))?;
    let air = pipeline("AIR", s!("clear_air"))?;
    let made = |bytes| buffer(bytes).ok_or_else(windows::core::Error::empty);
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    // SAFETY: plain heap creation and queries.
    let (views, cpu, gpu, step) = unsafe {
        let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: 2 * PAIRS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?;
        let cpu = views.GetCPUDescriptorHandleForHeapStart().ptr;
        let gpu = views.GetGPUDescriptorHandleForHeapStart().ptr;
        (views, cpu, gpu, device.GetDescriptorHandleIncrementSize(kind))
    };
    Ok(Pass {
        root: root.ok_or_else(windows::core::Error::empty)?,
        keep,
        mean,
        place,
        gather,
        gather_groups: gather_groups(wide),
        raise,
        reflect,
        air,
        cells: made(CELL_BYTES)?,
        points: made(POINT_BYTES)?,
        views,
        cpu,
        gpu,
        step,
        next: AtomicU32::new(0),
    })
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = host()?;
        make(&host.device, gather_wide(host.is_discrete_nvidia(), crate::host::on_wine()), |bytes| host.uav_buffer(crate::hostmem::Pool::RayTracing, bytes))
            .inspect_err(|e| tracing::warn!(error = %e, "no stand-in for the indirect light"))
            .ok()
    })
    .as_ref()
}

fn take_role_log_sample(count: &AtomicU32) -> bool {
    count.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 2).then_some(n + 1)).is_ok()
}

/// Completes prior reads as well as writes before the shared cells/points are
/// reused by another ambient role or frame. An image-only barrier cannot order
/// a previous raise/reflect/air read against the next keep/place/gather write.
fn ambient_entry_barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }
}

fn uav_barrier(list: &ID3D12GraphicsCommandList) {
    let barrier = ambient_entry_barrier();
    // SAFETY: an open list; the barrier names no resource.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

fn buf_uav_barrier(list: &ID3D12GraphicsCommandList, res: &ID3D12Resource) {
    let barriers = [D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(res.clone())),
            }),
        },
    }];
    // SAFETY: an open list; `res` is kept alive by `list.keep`.
    unsafe { list.ResourceBarrier(&barriers) };
    for b in barriers {
        drop(std::mem::ManuallyDrop::into_inner(
            // SAFETY: initialized manually dropped UAV barrier above.
            unsafe { std::mem::ManuallyDrop::into_inner(b.Anonymous.UAV) }.pResource,
        ));
    }
}

/// Whether the light of a frame has been kept: the estimate has something
/// to begin with.
static KEPT: AtomicBool = AtomicBool::new(false);
/// Whether the next `mean` dispatch is the first one for `cells[CELLS]`,
/// ensuring the initial frame overwrites uninitialized GPU memory.
static FIRST_MEAN: AtomicBool = AtomicBool::new(true);
/// Whether the resolve's stand-in has gathered the points once: reflections
/// and air take them from then on instead of gathering them again.
static GATHERED: AtomicBool = AtomicBool::new(false);

unsafe fn bind_roots(
    l: &ID3D12GraphicsCommandList,
    pass: &Pass,
    words: &[u32; 13],
    table: D3D12_GPU_DESCRIPTOR_HANDLE,
) {
    // SAFETY: caller ensures `l` is an open list and `pass` resources/heap stay alive.
    unsafe {
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, 13, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, table);
        l.SetComputeRootUnorderedAccessView(2, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(3, pass.points.GetGPUVirtualAddress());
    }
}

/// After the title's program of that role, in `list`: `image` is the image
/// it just wrote (in the unordered-access state), `depth` the scene's depth
/// it read ([`Role::Resolve`], [`Role::Miss`]; readable by compute). Sets the list's view
/// heap, compute root signature and pipeline of its own; false if it
/// recorded nothing.
pub(crate) fn after(list: &HostList, role: Role, image: &ID3D12Resource, depth: Option<&ID3D12Resource>) -> bool {
    let Some(pass) = pass() else {
        return false;
    };
    let (level, constant) = match (set(), role) {
        (Set::Off, _) => return false,
        // Reflections, air clamp, and alpha clamp only of the estimate.
        (Set::Constant(_), Role::Miss | Role::Radiance | Role::Air | Role::Alpha) => return false,
        (Set::Estimate(_), Role::Miss) => (REFLECTED, 0.0f32),
        (Set::Estimate(level), _) => (level, 0.0f32),
        (Set::Constant(level), _) => (0.0, level),
    };
    let kept = KEPT.load(Ordering::Relaxed);
    let gathered = GATHERED.load(Ordering::Relaxed);
    if role == Role::Air && (!kept || !gathered || constant > 0.0 || air() == 0.0) {
        return false;
    }
    if role == Role::Alpha && (!kept || !gathered || constant > 0.0 || alpha() == 0.0) {
        return false;
    }
    // The estimate needs a frame's light kept first.
    if role != Role::Radiance && constant == 0.0 && !kept {
        return false;
    }
    // SAFETY: live resources.
    let (of, seen) = unsafe { (image.GetDesc(), depth.map(|d| d.GetDesc())) };
    let depth_format = match (role, &seen) {
        (Role::Radiance | Role::Air | Role::Alpha, _) => None,
        (Role::Miss, None) => None,
        (_, Some(d)) => match depth_read(d.Format) {
            Some(f) => Some(f),
            None => return false,
        },
        (_, None) => return false,
    };
    // Only the first two observations per role are logged. Once saturated,
    // a relaxed load replaces the old per-dispatch mutex on the recording path.
    static SAID: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
    if take_role_log_sample(&SAID[role as usize]) {
        tracing::info!(?role, width = of.Width, height = of.Height, depth = of.DepthOrArraySize, level, constant, "a stand-in for the indirect light");
    }
    let Some(host) = host() else {
        return false;
    };
    let pair = pass.next.fetch_add(1, Ordering::Relaxed) % PAIRS;
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((2 * pair + i) * pass.step) as usize };
    let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(2 * pair * pass.step) };
    let depth_view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: depth_format.unwrap_or(DXGI_FORMAT_R32_FLOAT),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let image_view = if of.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: of.Format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_UAV {
                    MipSlice: 0,
                    FirstWSlice: 0,
                    WSize: u32::from(of.DepthOrArraySize),
                },
            },
        }
    } else {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: if of.Format == DXGI_FORMAT_R32_TYPELESS { DXGI_FORMAT_R32_UINT } else { of.Format },
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        }
    };
    let [strength, radius] = shade();
    let dt_ms = frame_ms(role).max(1.0);
    let follow = if role == Role::Radiance { 1.0f32 - (-dt_ms / 250.0).exp() } else { 0.04 };
    let floats = [level, constant, strength, radius, 0.1, 0.45];
    let mut words = [0u32; 13];
    for (to, v) in words.iter_mut().zip(floats) {
        *to = v.to_bits();
    }
    let size = seen.map_or([of.Width as u32, of.Height], |d| [d.Width as u32, d.Height]);
    words[6] = size[0];
    words[7] = size[1];
    words[8] = follow.to_bits();
    words[9] = 1.25f32.to_bits();
    words[10] = match role {
        Role::Radiance => u32::from(FIRST_MEAN.swap(false, Ordering::Relaxed)),
        Role::Miss => u32::from(depth.is_none()),
        Role::Alpha => 1,
        Role::Resolve | Role::Air => 0,
    };
    words[11] = if role == Role::Alpha { alpha() } else { air() }.to_bits();
    words[12] = 3.0f32.to_bits();
    list.keep(&pass.views);
    list.keep(&pass.cells);
    list.keep(&pass.points);
    list.keep(image);
    if let Some(depth) = depth {
        list.keep(depth);
    }
    crate::cardzones::mark(list, 0xA3B1_E470, || "layer: the stand-in for the indirect light".into());
    let l = &list.list;
    // SAFETY: an open list; slots of our heap, the pair not reused while
    // the frames in flight can read it; the title's program has just used
    // both textures, so they are in the states these views need; buffers
    // the list keeps.
    unsafe {
        host.device.CreateShaderResourceView(depth, Some(&depth_view), cpu(0));
        host.device.CreateUnorderedAccessView(image, None::<&ID3D12Resource>, Some(&image_view), cpu(1));
        uav_barrier(l);
        bind_roots(l, pass, &words, table);
        let run = |pso: &ID3D12PipelineState, x, y, z| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, z);
            buf_uav_barrier(l, image);
        };
        let run_buf = |pso: &ID3D12PipelineState, x, y, z, buf: &ID3D12Resource| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, z);
            buf_uav_barrier(l, buf);
        };
        match role {
            Role::Radiance => {
                run_buf(&pass.keep, 4, 5, 1, &pass.cells);
                run_buf(&pass.mean, 1, 1, 1, &pass.cells);
                KEPT.store(true, Ordering::Relaxed);
            }
            Role::Air | Role::Alpha => {
                run(&pass.air, of.Width.div_ceil(8) as u32, of.Height.div_ceil(8), u32::from(of.DepthOrArraySize).div_ceil(2));
            }
            Role::Resolve => {
                if constant == 0.0 {
                    run_buf(&pass.place, 4, 5, 1, &pass.cells);
                    run_buf(&pass.gather, pass.gather_groups.0, pass.gather_groups.1, 1, &pass.points);
                    GATHERED.store(true, Ordering::Relaxed);
                }
                run(&pass.raise, of.Width.div_ceil(8) as u32, of.Height.div_ceil(8), 1);
            }
            Role::Miss => {
                // The resolve's points of the frame before (its light only:
                // the depth read is this frame's); gathered here only until
                // the resolve has gathered them once (skipped in depth-free mode).
                if !gathered && depth.is_some() {
                    run_buf(&pass.place, 4, 5, 1, &pass.cells);
                    run_buf(&pass.gather, pass.gather_groups.0, pass.gather_groups.1, 1, &pass.points);
                }
                run(&pass.reflect, of.Width.div_ceil(8) as u32, of.Height.div_ceil(8), 1);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_entry_orders_shared_buffers_not_just_the_output() {
        let barrier = ambient_entry_barrier();
        assert_eq!(barrier.Type, D3D12_RESOURCE_BARRIER_TYPE_UAV);
        // SAFETY: the helper initializes the UAV union with a null resource,
        // which orders every UAV, including the persistent cells and points.
        assert!(unsafe { &barrier.Anonymous.UAV.pResource }.is_none());
    }

    #[test]
    fn settings() {
        assert_eq!(parse(None), Set::Estimate(SHARE));
        assert_eq!(parse(Some("")), Set::Off);
        assert_eq!(parse(Some("off")), Set::Off);
        assert_eq!(parse(Some("0")), Set::Off);
        assert_eq!(parse(Some("0.8")), Set::Estimate(0.8));
        assert_eq!(parse(Some(" 1.8 ")), Set::Estimate(1.8));
        assert_eq!(parse(Some("constant:0.3")), Set::Constant(0.3));
        assert_eq!(parse(Some("constant:nan")), Set::Off);
        assert_eq!(parse_air(None), AIR_DEFAULT);
        assert_eq!(parse_air(Some("0")), 0.0);
        assert_eq!(parse_air(Some("0.5")), 0.5);
        assert_eq!(parse_air(Some("nan")), 0.0);
        assert_eq!(parse_alpha(None), ALPHA_DEFAULT);
        assert_eq!(parse_alpha(Some("0")), 0.0);
        assert_eq!(parse_alpha(Some("0.4")), 0.4);
        assert_eq!(parse_alpha(Some("nan")), 0.0);
    }

    #[test]
    fn ambient_off_while_host_ray_tracing_is_ready() {
        assert!(!on_with(Set::Estimate(SHARE), true));
        assert!(!on_with(Set::Constant(0.3), true));
        assert!(on_with(Set::Estimate(SHARE), false));
        assert!(!on_with(Set::Off, false));
    }

    #[test]
    fn roles_by_name() {
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_a911b49c_Wrapped.."), Some(Role::Resolve));
        assert_eq!(role(b"..CS_CacheScreenSpaceRadiance_eed2fc35.."), Some(Role::Radiance));
        assert_eq!(role(b"..CS_AccumulateLocalLightInscatteringVolume_1234abcd.."), Some(Role::Air));
        assert_eq!(role(b"..CS_SpatialFilterAlpha_1234abcd.."), Some(Role::Alpha));
        assert_eq!(role(b"CS_TemporalResolve"), None);
        assert_eq!(role(b"..CS_RayMiss_de6b91a6_Wrapped.."), Some(Role::Miss));
        assert_eq!(role(b"..CS_RayMiss_Volumetrics_3c5d8c00_Wrapped.."), None);
        assert_eq!(role(b"..CS_ScreenProbe_RayMiss_80a88544_Wrapped.."), None);
    }

    #[test]
    fn depth_planes_are_read_as_floats() {
        assert_eq!(depth_read(DXGI_FORMAT_R32_TYPELESS), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(depth_read(DXGI_FORMAT_D32_FLOAT), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(depth_read(DXGI_FORMAT_R32G8X24_TYPELESS), Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS));
        assert_eq!(depth_read(DXGI_FORMAT_R24G8_TYPELESS), Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS));
        assert_eq!(depth_read(DXGI_FORMAT_R11G11B10_FLOAT), None);
    }

    #[test]
    fn role_logging_saturates_at_two_without_serializing_later_dispatches() {
        let count = AtomicU32::new(0);
        let logged = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| {
                    for _ in 0..128 {
                        if take_role_log_sample(&count) { logged.fetch_add(1, Ordering::Relaxed); }
                    }
                });
            }
        });
        assert_eq!(count.load(Ordering::Relaxed), 2);
        assert_eq!(logged.load(Ordering::Relaxed), 2);
        assert!(!take_role_log_sample(&count));
    }

    #[test]
    fn gather_shape_gate_keeps_wine_and_other_vendors_stock() {
        for (nvidia, wine) in [(false, false), (false, true), (true, true)] {
            assert!(!gather_wide(nvidia, wine));
            assert_eq!(gather_groups(gather_wide(nvidia, wine)), GATHER_BASE_GROUPS);
        }
        assert_eq!(gather_wide(true, false), cfg!(target_os = "windows"));
    }

    #[test]
    fn gather_shapes_cover_each_point_once() {
        for (wide, threads) in [(false, (8, 8)), (true, (32, 2))] {
            let groups = gather_groups(wide);
            let mut writes = vec![0u8; 96 * 54];
            for gy in 0..groups.1 { for gx in 0..groups.0 {
                for y in 0..threads.1 { for x in 0..threads.0 {
                    let (x, y) = (gx * threads.0 + x, gy * threads.1 + y);
                    if x < 96 && y < 54 { writes[(y * 96 + x) as usize] += 1; }
                }}
            }}
            assert!(writes.iter().all(|&n| n == 1));
            assert_eq!(threads.0 * threads.1, 64, "LDS/group-index shape unchanged");
        }
    }

    /// The passes compile with the system's compiler and the host takes them.
    #[test]
    fn the_passes_build() {
        for (part, entry) in [
            ("KEEP", s!("keep")),
            ("KEEP", s!("mean")),
            ("PLACE", s!("place")),
            ("GATHER", s!("gather")),
            ("RAISE", s!("raise")),
            ("REFLECT", s!("reflect_light")),
            ("AIR", s!("clear_air")),
        ] {
            crate::host::compile(&format!("#define {part}\n{SOURCE}"), entry, s!("cs_5_1")).expect(part);
        }
        crate::host::compile(&format!("#define GATHER\n#define GATHER_WIDE\n{SOURCE}"), s!("gather"), s!("cs_5_1"))
            .expect("wide gather");
        let Some(host) = host() else {
            return;
        };
        make(&host.device, gather_wide(host.is_discrete_nvidia(), crate::host::on_wine()), |bytes| host.uav_buffer(crate::hostmem::Pool::RayTracing, bytes)).expect("the passes");
    }

    /// Dispatches every ambient compute pass on the live D3D12 host device to catch
    /// root-signature, descriptor-table, or UAV format mismatches (`DXGI_ERROR_DEVICE_REMOVED`).
    #[test]
    fn the_passes_execute_without_device_removal() {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        use windows::core::Interface;

        larp_core::logging::init();
        let Some(host) = host() else {
            eprintln!("ambient device smoke skipped: no supported D3D12 host");
            return;
        };
        let device = &host.device;
        let messages = if crate::host::d3d12_debug_on() {
            Some(device.cast::<ID3D12InfoQueue>().expect("D3D12 debug layer"))
        } else {
            None
        };
        let pass = make(device, gather_wide(host.is_discrete_nvidia(), crate::host::on_wine()), |bytes| host.uav_buffer(crate::hostmem::Pool::RayTracing, bytes))
            .expect("ambient passes");

        let make_tex = |dim: D3D12_RESOURCE_DIMENSION,
                        w: u64,
                        h: u32,
                        d: u16,
                        format: DXGI_FORMAT,
                        flags: D3D12_RESOURCE_FLAGS,
                        state: D3D12_RESOURCE_STATES|
         -> ID3D12Resource {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: dim,
                Width: w,
                Height: h,
                DepthOrArraySize: d,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: flags,
                ..Default::default()
            };
            let mut out: Option<ID3D12Resource> = None;
            // SAFETY: valid default-heap resource creation for hardware test.
            unsafe {
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)
                    .expect("CreateCommittedResource failed");
            }
            out.expect("resource")
        };

        let depth = make_tex(
            D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            64,
            64,
            1,
            DXGI_FORMAT_R32_FLOAT,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        let rad = make_tex(
            D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            64,
            64,
            1,
            RADIANCE_FORMAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let light = make_tex(
            D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            64,
            64,
            1,
            LIGHT_FORMAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let air11 = make_tex(
            D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            16,
            16,
            8,
            AIR_FORMAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let air16 = make_tex(
            D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            16,
            16,
            8,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );

        let mut words = [0u32; 13];
        for (to, v) in words.iter_mut().zip([SHARE, 0.0, 1.0, 0.6, 0.1, 0.45]) {
            *to = v.to_bits();
        }
        words[6] = 64;
        words[7] = 64;
        words[8] = 0.04f32.to_bits();
        words[9] = 4.0f32.to_bits();
        words[10] = 1;
        words[11] = AIR_DEFAULT.to_bits();
        words[12] = 3.0f32.to_bits();

        // SAFETY: self-contained command queue, allocator, list, and fence on `host.device`.
        unsafe {
            if let Some(messages) = &messages {
                messages.ClearStoredMessages();
            }
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .expect("CreateCommandList");

            let record_pair = |slot: u32,
                               srv_res: Option<&ID3D12Resource>,
                               srv_fmt: DXGI_FORMAT,
                               uav_res: &ID3D12Resource,
                               uav_fmt: DXGI_FORMAT,
                               depth_3d: Option<u16>|
             -> D3D12_GPU_DESCRIPTOR_HANDLE {
                let cpu0 = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (2 * slot * pass.step) as usize };
                let cpu1 = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((2 * slot + 1) * pass.step) as usize };
                let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: srv_fmt,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                    },
                };
                let uav = match depth_3d {
                    Some(d) => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: uav_fmt,
                        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: u32::from(d) },
                        },
                    },
                    None => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: uav_fmt,
                        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                };
                device.CreateShaderResourceView(srv_res, Some(&srv), cpu0);
                device.CreateUnorderedAccessView(uav_res, None::<&ID3D12Resource>, Some(&uav), cpu1);
                D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(2 * slot * pass.step) }
            };

            // 1. Role::Radiance -> keep + mean. Use the production entry
            // barrier; per-output barriers alone do not order shared buffers.
            uav_barrier(&list);
            let t0 = record_pair(0, None, DXGI_FORMAT_R32_FLOAT, &rad, RADIANCE_FORMAT, None);
            bind_roots(&list, &pass, &words, t0);
            list.SetPipelineState(&pass.keep);
            list.Dispatch(4, 5, 1);
            buf_uav_barrier(&list, &pass.cells);
            list.SetPipelineState(&pass.mean);
            list.Dispatch(1, 1, 1);
            buf_uav_barrier(&list, &pass.cells);

            // 2. Role::Resolve -> place + gather + raise
            uav_barrier(&list);
            words[10] = 0;
            let t1 = record_pair(1, Some(&depth), DXGI_FORMAT_R32_FLOAT, &light, LIGHT_FORMAT, None);
            bind_roots(&list, &pass, &words, t1);
            list.SetPipelineState(&pass.place);
            list.Dispatch(4, 5, 1);
            buf_uav_barrier(&list, &pass.cells);
            list.SetPipelineState(&pass.gather);
            list.Dispatch(pass.gather_groups.0, pass.gather_groups.1, 1);
            buf_uav_barrier(&list, &pass.points);
            list.SetPipelineState(&pass.raise);
            list.Dispatch(8, 8, 1);
            buf_uav_barrier(&list, &light);

            // 3. Role::Miss -> reflect_light (with depth & depth-free MISS_ALPHA fill)
            uav_barrier(&list);
            let t2 = record_pair(2, Some(&depth), DXGI_FORMAT_R32_FLOAT, &rad, RADIANCE_FORMAT, None);
            bind_roots(&list, &pass, &words, t2);
            list.SetPipelineState(&pass.reflect);
            list.Dispatch(8, 8, 1);
            uav_barrier(&list);

            words[10] = 1;
            let t2b = record_pair(5, None, DXGI_FORMAT_R32_FLOAT, &rad, RADIANCE_FORMAT, None);
            bind_roots(&list, &pass, &words, t2b);
            list.SetPipelineState(&pass.reflect);
            list.Dispatch(8, 8, 1);
            uav_barrier(&list);
            words[10] = 0;

            // 4. Role::Air & Role::Alpha -> clear_air (R11G11B10_FLOAT & R16G16B16A16_FLOAT)
            let t3 = record_pair(3, None, DXGI_FORMAT_R32_FLOAT, &air11, AIR_FORMAT, Some(8));
            bind_roots(&list, &pass, &words, t3);
            list.SetPipelineState(&pass.air);
            list.Dispatch(2, 2, 4);
            uav_barrier(&list);

            words[10] = 1;
            words[11] = ALPHA_DEFAULT.to_bits();
            let t4 = record_pair(4, None, DXGI_FORMAT_R32_FLOAT, &air16, DXGI_FORMAT_R16G16B16A16_FLOAT, Some(8));
            bind_roots(&list, &pass, &words, t4);
            list.SetPipelineState(&pass.air);
            list.Dispatch(2, 2, 4);
            uav_barrier(&list);

            // A later frame reuses cells/points on the same list. Match the
            // production entry fence before changing the preceding readers' data.
            uav_barrier(&list);
            words[10] = 0;
            bind_roots(&list, &pass, &words, t0);
            list.SetPipelineState(&pass.keep);
            list.Dispatch(4, 5, 1);
            buf_uav_barrier(&list, &pass.cells);
            list.SetPipelineState(&pass.mean);
            list.Dispatch(1, 1, 1);
            buf_uav_barrier(&list, &pass.cells);
            uav_barrier(&list);
            bind_roots(&list, &pass, &words, t1);
            list.SetPipelineState(&pass.place);
            list.Dispatch(4, 5, 1);
            buf_uav_barrier(&list, &pass.cells);
            list.SetPipelineState(&pass.gather);
            list.Dispatch(pass.gather_groups.0, pass.gather_groups.1, 1);
            buf_uav_barrier(&list, &pass.points);
            list.SetPipelineState(&pass.raise);
            list.Dispatch(8, 8, 1);
            buf_uav_barrier(&list, &light);

            list.Close().expect("Close");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("ID3D12CommandList"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
            let waited = WaitForSingleObject(event, 10_000);
            let _ = CloseHandle(event);
            assert_eq!(waited, WAIT_OBJECT_0, "ambient device smoke did not finish in 10 seconds");

            device.GetDeviceRemovedReason().expect("D3D12 device removed during ambient passes");
            if let Some(messages) = &messages {
                let mut errors = Vec::new();
                for i in 0..messages.GetNumStoredMessages() {
                    let mut length = 0;
                    messages.GetMessage(i, None, &mut length).expect("message size");
                    let mut storage = vec![0u64; length.div_ceil(size_of::<u64>())];
                    let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    messages.GetMessage(i, Some(message), &mut length).expect("message");
                    let message = &*message;
                    if message.Severity == D3D12_MESSAGE_SEVERITY_CORRUPTION || message.Severity == D3D12_MESSAGE_SEVERITY_ERROR {
                        let text = std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength);
                        errors.push(String::from_utf8_lossy(text).trim_end_matches('\0').to_owned());
                    }
                }
                assert!(errors.is_empty(), "D3D12 ambient validation errors: {}", errors.join("\n"));
            }
        }
        eprintln!("ambient device smoke executed all roles and shared-buffer reuse; debug_checked={}", messages.is_some());
    }
}
