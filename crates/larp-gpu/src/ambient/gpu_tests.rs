//! Opt-in synthetic GPU A/B fixture for baseline, wide and production-selected gather.
//! Run one ignored test at a time (`--ignored --exact ... --test-threads=1 --nocapture`).
//! For Agility-aware libtest exports/build flags, use the existing fixture documented
//! in `planes.rs`; place the matching D3D12 runtime beside that executable.
//! Correctness/validation use initialized inputs and full readback, not timing as a verdict.

use super::*;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

const DISPATCHES: u32 = 16;
// Shapes: 0 = baseline 8x8/64; 1 = 32x2/64, unchanged LDS/math.
const GROUPS: [(u32, u32); 2] = [GATHER_BASE_GROUPS, GATHER_WIDE_GROUPS];
const SIZES: [(u32, u32); 2] = [(848, 480), (1280, 720)];

struct Fixture {
    host: &'static crate::host::Host,
    pass: Pass,
    comparison: [ID3D12PipelineState; 2],
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    event: HANDLE,
    serial: u64,
    queries: ID3D12QueryHeap,
    timestamps: ID3D12Resource,
    readback: ID3D12Resource,
    sentinel: ID3D12Resource,
}

struct Scene {
    // Retain the depth resource while its SRV is used; descriptors do not own it.
    _depth: ID3D12Resource,
    words: [u32; 13],
    width: u32,
    height: u32,
    cells: Vec<[f32; 4]>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: this fixture alone owns the event, and each submission waits before reuse.
        unsafe { let _ = CloseHandle(self.event); }
    }
}

/// Transition and release the temporary COM clone hidden in the barrier union.
fn transition(list: &ID3D12GraphicsCommandList, resource: &ID3D12Resource,
              before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before, StateAfter: after,
            }),
        },
        ..Default::default()
    };
    // SAFETY: states are tracked by this fixture; the resource outlives execution.
    unsafe {
        list.ResourceBarrier(std::slice::from_ref(&barrier));
        drop(ManuallyDrop::into_inner(ManuallyDrop::into_inner(barrier.Anonymous.Transition).pResource));
    }
}

fn read_bytes(buffer: &ID3D12Resource, bytes: usize) -> Vec<u8> {
    let mut data = std::ptr::null_mut();
    let range = D3D12_RANGE { Begin: 0, End: bytes };
    // SAFETY: caller has waited for the completed copy/query resolve; size fits the buffer.
    unsafe {
        buffer.Map(0, Some(&range), Some(&mut data)).expect("readback Map");
        let copied = std::slice::from_raw_parts(data.cast::<u8>(), bytes).to_vec();
        buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        copied
    }
}

impl Fixture {
    fn new() -> Self {
        larp_core::logging::init();
        let host = host().expect("ignored gather fixture requires a supported D3D12 host, not a skip");
        let device = &host.device;
        let pass = make(device, gather_wide(host.is_discrete_nvidia(), crate::host::on_wine()), |bytes| host.uav_buffer(crate::hostmem::Pool::Diagnostics, bytes))
            .expect("production ambient pass/root");
        // Compile both reference PSOs independently: production make() may
        // already select wide on this host and must never become its own oracle.
        let comparison: [ID3D12PipelineState; 2] = ["", "#define GATHER_WIDE\n"].map(|extra| {
            let code = crate::host::compile(&format!("#define GATHER\n{extra}{SOURCE}"), s!("gather"), s!("cs_5_1"))
                .expect("comparison gather compile");
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(pass.root.clone())),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            // SAFETY: same production root; code/descriptor live through creation.
            let result = unsafe { device.CreateComputePipelineState(&desc) };
            drop(ManuallyDrop::into_inner(desc.pRootSignature));
            result.expect("comparison gather PSO")
        });
        let readback = host.read_back_buffer(crate::hostmem::Pool::Diagnostics, POINT_BYTES).expect("points readback");
        let timestamps = host.read_back_buffer(crate::hostmem::Pool::Diagnostics, 16).expect("timestamp readback");
        let (sentinel, at) = host.upload_buffer(crate::hostmem::Pool::Diagnostics, POINT_BYTES).expect("point sentinel");
        // SAFETY: upload is mapped for POINT_BYTES; a quiet NaN makes unwritten points fail.
        unsafe {
            for i in 0..POINT_BYTES as usize / 4 {
                std::ptr::copy_nonoverlapping(f32::NAN.to_bits().to_ne_bytes().as_ptr(), at.add(i * 4), 4);
            }
        }
        // SAFETY: fresh self-contained direct queue/allocator/list/fence, never shared with title work.
        unsafe {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default()
            }).expect("fixture queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("fixture allocator");
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("fixture list");
            list.Close().expect("initial Close");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fixture fence");
            let event = CreateEventW(None, false, false, None).expect("fixture event");
            let mut queries = None;
            device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0,
            }, &mut queries).expect("timestamp query heap");
            Self { host, pass, comparison, queue, allocator, list, fence, event, serial: 0,
                queries: queries.expect("query heap"), timestamps, readback, sentinel }
        }
    }

    fn begin(&self) {
        // SAFETY: every preceding submission completed before its allocator/list are reset.
        unsafe {
            self.allocator.Reset().expect("allocator Reset");
            self.list.Reset(&self.allocator, None).expect("list Reset");
        }
    }

    fn finish(&mut self) {
        self.serial += 1;
        // SAFETY: all recorded resources remain owned by the fixture/scene until this wait ends.
        unsafe {
            self.list.Close().expect("Close");
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().expect("command-list interface"))]);
            // An uncompleted GPU may still reference scene/upload resources on the
            // caller's stack. Fail the isolated test process rather than unwind and
            // release those objects while commands might still be running.
            if self.queue.Signal(&self.fence, self.serial).is_err()
                || self.fence.SetEventOnCompletion(self.serial, self.event).is_err()
                || WaitForSingleObject(self.event, 10_000) != WAIT_OBJECT_0
            {
                eprintln!("gather fixture fence failed/timed out after at most 10s; aborting isolated test to retain in-flight resources");
                std::process::abort();
            }
            self.host.device.GetDeviceRemovedReason().expect("gather fixture device removed");
        }
    }

    fn scene(&mut self, width: u32, height: u32, kind: u32) -> Scene {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: u64::from(width), Height: height,
            DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_R32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, ..Default::default()
        };
        let mut depth: Option<ID3D12Resource> = None;
        // SAFETY: one R32 depth input, initially writable by our upload copy.
        unsafe { self.host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc,
            D3D12_RESOURCE_STATE_COPY_DEST, None, &mut depth).expect("depth texture"); }
        let depth = depth.expect("depth");
        let pitch = (width as usize * 4).next_multiple_of(256);
        let (upload, data) = self.host.upload_buffer(crate::hostmem::Pool::Diagnostics, (pitch * height as usize) as u64)
            .expect("depth upload");
        let mut cells = vec![[0.0f32; 4]; (2 * CELLS + 1) as usize];
        // Three finite synthetic scenes: room/walls, courtyard/sky, contrast partitions.
        let depth_at = |x: u32, y: u32| -> f32 {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let z = match kind {
                0 => if !(0.15..=0.85).contains(&u) { 2.0 + 5.0 * v } else { 5.0 + 18.0 * v },
                1 => if v < 0.32 && u > 0.28 { 1000.0 } else { 3.0 + 34.0 * u * v },
                _ => if (x / 37 + y / 29) % 7 == 0 { 1000.0 } else if u < 0.5 { 1.2 + 4.0 * v } else { 48.0 + 12.0 * v },
            };
            if z >= 1000.0 { 0.0 } else { 0.1 / z }
        };
        // SAFETY: every upload row/padding byte is initialized before execution.
        unsafe {
            std::ptr::write_bytes(data, 0, pitch * height as usize);
            for y in 0..height { for x in 0..width {
                std::ptr::copy_nonoverlapping(depth_at(x, y).to_ne_bytes().as_ptr(), data.add(y as usize * pitch + x as usize * 4), 4);
            }}
        }
        for y in 0..18u32 { for x in 0..32u32 {
            let i = (y * 32 + x) as usize;
            let bright = if (x * 7 + y * 11 + kind) % 9 == 0 { 8.0 } else { 0.07 };
            cells[i] = [bright + x as f32 * 0.013, 0.12 + y as f32 * 0.021, 0.08 + (x + y) as f32 * 0.009, 1.0];
            let px = ((x as f32 + 0.5) * width as f32 / 32.0) as u32;
            let py = ((y as f32 + 0.5) * height as f32 / 18.0) as u32;
            let z = (0.1 / depth_at(px, py).max(1e-7)).min(1000.0);
            let nx = (px as f32 + 0.5) / width as f32 * 2.0 - 1.0;
            let ny = (py as f32 + 0.5) / height as f32 * 2.0 - 1.0;
            cells[CELLS as usize + 1 + i] = [nx * 0.6 * width as f32 / height as f32 * z, -ny * 0.6 * z, z, (z * z).min(100.0)];
        }}
        cells[CELLS as usize] = [0.3, 0.25, 0.2, 1.0]; // Mean is initialized even though gather does not read it.
        let (cell_upload, at) = self.host.upload_buffer(crate::hostmem::Pool::Diagnostics, CELL_BYTES).expect("cells upload");
        // SAFETY: all (2*CELLS+1) float4s are initialized, exactly CELL_BYTES.
        unsafe { std::ptr::copy_nonoverlapping(cells.as_ptr().cast::<u8>(), at, CELL_BYTES as usize); }
        self.begin();
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        let destination = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(depth.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ..Default::default() };
        let source = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(upload.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_FLOAT,
                    Width: width, Height: height, Depth: 1, RowPitch: pitch as u32 },
            } }, };
        // SAFETY: correctly pitched upload covers the full texture; upload/resources survive finish.
        unsafe {
            self.list.CopyTextureRegion(&destination, 0, 0, 0, &source, None);
            self.list.CopyBufferRegion(&self.pass.cells, 0, &cell_upload, 0, CELL_BYTES);
        }
        drop(ManuallyDrop::into_inner(destination.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
        transition(&self.list, &depth, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);
        self.finish();
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC { Format: DXGI_FORMAT_R32_FLOAT,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D, Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } } };
        let unused = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D, ..Default::default() };
        // SAFETY: no submissions are in flight; bind a valid null descriptor for unused u0.
        unsafe {
            self.host.device.CreateShaderResourceView(&depth, Some(&srv), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.pass.cpu });
            self.host.device.CreateUnorderedAccessView(None::<&ID3D12Resource>, None::<&ID3D12Resource>, Some(&unused),
                D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.pass.cpu + self.pass.step as usize });
        }
        let mut words = [0u32; 13];
        words[4] = 0.1f32.to_bits(); words[5] = 0.6f32.to_bits(); words[6] = width; words[7] = height;
        Scene { _depth: depth, words, width, height, cells }
    }

    fn light_cells(&mut self, scene: &Scene, bright: impl Fn(u32, u32) -> bool) {
        let mut cells = scene.cells.clone();
        for y in 0..18 { for x in 0..32 {
            let c = if bright(x, y) { 4.0f32 } else { 0.05f32 };
            cells[(y * 32 + x) as usize] = [c, c, c, 1.0];
        }}
        let (upload, at) = self.host.upload_buffer(crate::hostmem::Pool::Diagnostics, CELL_BYTES)
            .expect("coverage cells upload");
        // SAFETY: the upload spans every initialized cell; it remains alive through finish().
        unsafe { std::ptr::copy_nonoverlapping(cells.as_ptr().cast::<u8>(), at, CELL_BYTES as usize); }
        self.begin();
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: same-size buffers, correct copy states, no submissions in flight.
        unsafe { self.list.CopyBufferRegion(&self.pass.cells, 0, &upload, 0, CELL_BYTES); }
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);
        self.finish();
    }

    fn prepare(&self, scene: &Scene, which: usize) {
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        // SAFETY: open list, initialized resources and production root layout.
        unsafe {
            bind_roots(&self.list, &self.pass, &scene.words, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.pass.gpu });
            self.list.SetPipelineState(if which == 2 { &self.pass.gather } else { &self.comparison[which] });
        }
    }

    fn dispatch(&self, which: usize, count: u32) {
        // SAFETY: prepared PSO/root bindings, points in UAV state; same math/LDS.
        unsafe {
            for _ in 0..count {
                let groups = if which == 2 { self.pass.gather_groups } else { GROUPS[which] };
                self.list.Dispatch(groups.0, groups.1, 1);
                buf_uav_barrier(&self.list, &self.pass.points);
            }
        }
    }

    fn restore(&self) {
        transition(&self.list, &self.pass.cells, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
    }

    fn result(&mut self, scene: &Scene, which: usize) -> Vec<u8> {
        self.begin();
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: sentinel is a fully initialized upload, copy spans are exactly the buffer size.
        unsafe { self.list.CopyBufferRegion(&self.pass.points, 0, &self.sentinel, 0, POINT_BYTES); }
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        self.prepare(scene, which);
        self.dispatch(which, 1);
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
        // SAFETY: readback is POINT_BYTES long in COPY_DEST; source was transitioned.
        unsafe { self.list.CopyBufferRegion(&self.readback, 0, &self.pass.points, 0, POINT_BYTES); }
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        self.restore();
        self.finish();
        let bytes = read_bytes(&self.readback, POINT_BYTES as usize);
        let floats: Vec<_> = bytes.chunks_exact(4).map(|x| f32::from_ne_bytes(x.try_into().unwrap())).collect();
        assert!(floats.iter().all(|x| x.is_finite()), "NaN/Inf or an unwritten point");
        assert!(floats.chunks_exact(4).all(|v| v[3] > 0.0), "every point/channel has positive light");
        bytes
    }

    fn sample(&mut self, scene: &Scene, which: usize) -> (u64, u64) {
        self.begin();
        transition(&self.list, &self.pass.points, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        self.prepare(scene, which);
        // SAFETY: the two timestamp queries bracket exactly the dispatches and identical point barriers.
        unsafe { self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0); }
        self.dispatch(which, DISPATCHES);
        unsafe {
            self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            self.list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.timestamps, 0);
        }
        self.restore();
        self.finish();
        let bytes = read_bytes(&self.timestamps, 16);
        let start = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
        let end = u64::from_ne_bytes(bytes[8..].try_into().unwrap());
        assert!(end > start, "timestamps must advance, not a CPU-clock substitute");
        (start, end)
    }
}

fn compare_scenes(f: &mut Fixture) {
    assert_eq!(POINT_BYTES, 248_832);
    for (width, height) in SIZES {
        let mut hashes = Vec::new();
        for kind in 0..3 {
            let scene = f.scene(width, height, kind);
            let a = f.result(&scene, 0);
            assert!(a.chunks_exact(16).any(|v| v[..12].chunks_exact(4)
                .any(|x| f32::from_ne_bytes(x.try_into().unwrap()).abs() > 1e-6)), "nontrivial directional light");
            let b = f.result(&scene, 1);
            assert!(a == b, "gather mismatch {width}x{height} scene={kind}, first byte {:?}", a.iter().zip(&b).position(|(a,b)| a != b));
            assert!(a == f.result(&scene, 2), "production-selected PSO/dispatch mismatch {width}x{height} scene={kind}");
            let hash = blake3::hash(&a);
            println!("gather_exact,{width},{height},{kind},{POINT_BYTES},{hash}");
            hashes.push(hash);
        }
        assert!(hashes.windows(2).all(|p| p[0] != p[1]), "scenes must not collapse to one output");
    }
}

/// A lamp may enter on either side of the view. Every radiance column and
/// row must contribute; a compiler-truncated unroll must not sample only the
/// first four cells of each LDS tile (x=0..3, alternate rows).
#[test]
#[ignore = "manual D3D12 screen-light coverage regression; requires a supported host"]
fn gather_responds_to_lights_across_entire_screen() {
    let mut f = Fixture::new();
    let scene = f.scene(848, 480, 0);
    f.light_cells(&scene, |_, _| false);
    let baseline = f.result(&scene, 2);
    let center = (27 * 96 + 48) * 48;
    let mean_at = |bytes: &[u8]| f32::from_ne_bytes(bytes[center + 12..center + 16].try_into().unwrap());
    let dark = mean_at(&baseline);
    assert!((dark - 0.05).abs() < 1e-5, "uniform positive-light control: {dark}");
    let mut missing = Vec::new();
    for column in 0..32 {
        f.light_cells(&scene, |x, _| x == column);
        let lit = mean_at(&f.result(&scene, 2));
        println!("gather_coverage,column={column},baseline={dark:.8},lit={lit:.8}");
        if lit <= dark + 1e-5 { missing.push(format!("column {column}")); }
    }
    for row in 0..18 {
        f.light_cells(&scene, |_, y| y == row);
        let lit = mean_at(&f.result(&scene, 2));
        println!("gather_coverage,row={row},baseline={dark:.8},lit={lit:.8}");
        if lit <= dark + 1e-5 { missing.push(format!("row {row}")); }
    }
    assert!(missing.is_empty(), "radiance cells ignored by production gather: {}", missing.join(", "));
}

#[test]
#[ignore = "manual initialized D3D12 gather readback; requires a supported host"]
fn gather_group_shapes_match_full_readback() {
    compare_scenes(&mut Fixture::new());
}

#[test]
#[ignore = "manual D3D12 DEBUG=1 and GBV=1; run alone, not for timings"]
fn gather_group_shapes_validate_with_debug_gbv() {
    larp_core::logging::init();
    assert!(crate::host::d3d12_debug_on() && crate::host::d3d12_gbv_on(), "set LARP_D3D12_DEBUG=1 and LARP_D3D12_GBV=1 before process start");
    // Check availability before host creates the device; never enable validation
    // after creation. These switches request it, not an independent status query.
    let mut debug1: Option<ID3D12Debug1> = None;
    // SAFETY: plain interface acquisition, without changing debug settings here.
    unsafe { D3D12GetDebugInterface(&mut debug1).expect("ID3D12Debug1 required for GBV"); }
    assert!(debug1.is_some(), "GBV interface must be available, not silently skipped");
    let host = host().expect("supported D3D12 host required");
    // Host enables GBV with DISABLE_STATE_TRACKING. This test checks messages
    // under that existing policy, not full resource-state validation coverage.
    // SAFETY: debug layer is required, and this test runs alone to own its message interval.
    let messages: ID3D12InfoQueue = host.device.cast().expect("debug info queue");
    unsafe { messages.ClearStoredMessages(); }
    compare_scenes(&mut Fixture::new());
    let mut errors = Vec::new();
    // SAFETY: aligned message storage sized by GetMessage; text copied while it is alive.
    unsafe {
        for i in 0..messages.GetNumStoredMessages() {
            let mut len = 0;
            messages.GetMessage(i, None, &mut len).expect("message size");
            let mut storage = vec![0u64; len.div_ceil(size_of::<u64>())];
            let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
            messages.GetMessage(i, Some(message), &mut len).expect("message");
            if (*message).Severity == D3D12_MESSAGE_SEVERITY_ERROR || (*message).Severity == D3D12_MESSAGE_SEVERITY_CORRUPTION {
                let text = std::slice::from_raw_parts((*message).pDescription, (*message).DescriptionByteLength);
                errors.push(String::from_utf8_lossy(text).trim_end_matches('\0').to_owned());
            }
        }
    }
    assert!(errors.is_empty(), "gather validation errors: {}", errors.join("\n"));
}

#[test]
#[ignore = "manual release GPU timestamp A/B; DEBUG/GBV must be off; run alone"]
fn benchmark_gather_group_shapes_gpu_timestamps() {
    assert!(!crate::host::d3d12_debug_on() && !crate::host::d3d12_gbv_on(), "GPU timings require DEBUG/GBV off before process start");
    let mut f = Fixture::new();
    // SAFETY: frequency is from the exact direct queue used for timestamp queries.
    let frequency = unsafe { f.queue.GetTimestampFrequency() }.expect("timestamp frequency");
    assert!(frequency > 0);
    println!("gather_gpu,width,height,scene,round,slot,shape,dispatches,start_tick,end_tick,frequency_hz,us_per_dispatch");
    for (width, height) in SIZES {
        let scene = f.scene(width, height, 2);
        // Check timed inputs, then warm both PSOs outside measured intervals.
        let a = f.result(&scene, 0);
        assert!(a == f.result(&scene, 1), "timed input mismatch");
        for which in [0, 1, 1, 0] {
            f.begin();
            transition(&f.list, &f.pass.points, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            f.prepare(&scene, which); f.dispatch(which, DISPATCHES); f.restore(); f.finish();
        }
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..7 {
            let order = if round % 2 == 0 { [0, 1, 1, 0] } else { [1, 0, 0, 1] };
            for (slot, which) in order.into_iter().enumerate() {
                let (start, end) = f.sample(&scene, which);
                let us = (end - start) as f64 * 1e6 / frequency as f64 / DISPATCHES as f64;
                println!("gather_gpu,{},{},2,{round},{slot},{which},{DISPATCHES},{start},{end},{frequency},{us:.6}", scene.width, scene.height);
                samples[which].push(us);
            }
        }
        for (which, values) in samples.iter_mut().enumerate() {
            values.sort_by(f64::total_cmp);
            let mid = values.len() / 2;
            let median = (values[mid - 1] + values[mid]) * 0.5;
            let p95 = values[(values.len() as f64 * 0.95).ceil() as usize - 1];
            println!("gather_gpu_summary,{width},{height},shape={which},samples={},median_us={median:.6},p95_us={p95:.6}", values.len());
        }
    }
    println!("Synthetic warm-cache gather+identical point barriers only; no game FPS/lighting claim.");
}
