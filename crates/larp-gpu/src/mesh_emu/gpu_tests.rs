//! Opt-in synthetic PREP readback/timestamps. Run ignored tests alone with
//! `--test-threads=1 --nocapture`; use the Agility-aware fixture setup in planes.rs.
//! No title/game input, shader rewriting, or production resource state changes.

use super::*;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

const SENTINEL: u32 = 0x7fc0_1234;
const REPS: u32 = 16;
const RESULT_BYTES: u64 = ARGS_BYTES + SLOT_MAP_BYTES;

struct Fixture {
    host: &'static crate::host::Host,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    args: ID3D12Resource,
    map: ID3D12Resource,
    seed: ID3D12Resource,
    back: ID3D12Resource,
    timestamps: ID3D12Resource,
    queries: ID3D12QueryHeap,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    event: HANDLE,
    serial: u64,
}

fn barrier(list: &ID3D12GraphicsCommandList, resource: &ID3D12Resource,
           before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
    let barrier = transition(resource, before, after);
    // SAFETY: host::transition contains a borrowed COM pointer, not an owned
    // clone. Do not release the barrier's manually-dropped resource field.
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)); }
}

fn read_words(resource: &ID3D12Resource, bytes: usize) -> Vec<u32> {
    let mut at = std::ptr::null_mut();
    // SAFETY: completed readback buffer, with the requested byte range in bounds.
    unsafe {
        resource.Map(0, Some(&D3D12_RANGE { Begin: 0, End: bytes }), Some(&mut at)).expect("Map readback");
        let words = std::slice::from_raw_parts(at.cast::<u32>(), bytes / 4).to_vec();
        resource.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        words
    }
}

impl Fixture {
    fn new() -> Self {
        larp_core::logging::init();
        let host = host().expect("PREP fixture requires a supported D3D12 host, not a skip");
        let (root, pso) = prep(&host.device, PREP, None).expect("production PREP FXC/root/PSO");
        let pool = Pool::Diagnostics;
        let args = host.uav_buffer(pool, ARGS_BYTES).expect("args");
        let map = host.uav_buffer(pool, SLOT_MAP_BYTES).expect("map");
        let back = host.read_back_buffer(pool, RESULT_BYTES).expect("full output readback");
        let timestamps = host.read_back_buffer(pool, u64::from(REPS) * 16).expect("timestamp readback");
        let (seed, at) = host.upload_buffer(pool, RESULT_BYTES).expect("sentinel upload");
        // SAFETY: initialize every argument/map byte; unwritten words remain a quiet-NaN sentinel.
        unsafe { for i in 0..RESULT_BYTES as usize / 4 { at.cast::<u32>().add(i).write(SENTINEL); } }
        // SAFETY: all objects are private to this fixture and retained through completed submissions.
        unsafe {
            let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default()
            }).expect("queue");
            let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
            let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("list");
            list.Close().expect("initial Close");
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
            let event = CreateEventW(None, false, false, None).expect("event");
            let mut queries = None;
            host.device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: REPS * 2, NodeMask: 0,
            }, &mut queries).expect("timestamp heap");
            Self { host, root, pso, args, map, seed, back, timestamps, queries: queries.unwrap(),
                queue, allocator, list, fence, event, serial: 0 }
        }
    }

    fn run(&mut self, records: &[u32], constants: [u32; 8], reps: u32) -> (Vec<u32>, u64) {
        assert!((1..=REPS).contains(&reps));
        let (input, at) = self.host.upload_buffer(Pool::Diagnostics, size_of_val(records) as u64).expect("records upload");
        // SAFETY: upload is large enough; the full records/count buffer is initialized and retained.
        unsafe {
            std::ptr::copy_nonoverlapping(records.as_ptr().cast::<u8>(), at, size_of_val(records));
            self.allocator.Reset().expect("allocator Reset");
            self.list.Reset(&self.allocator, None).expect("list Reset");
        }
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: initialized source covers both destinations; all resources survive finish.
        unsafe {
            self.list.CopyBufferRegion(&self.args, 0, &self.seed, 0, ARGS_BYTES);
            self.list.CopyBufferRegion(&self.map, 0, &self.seed, ARGS_BYTES, SLOT_MAP_BYTES);
        }
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        // SAFETY: production root/PSO and eight-word constants; upload SRVs are GENERIC_READ.
        unsafe {
            self.list.SetComputeRootSignature(&self.root);
            self.list.SetPipelineState(&self.pso);
            self.list.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            self.list.SetComputeRootShaderResourceView(1, input.GetGPUVirtualAddress());
            self.list.SetComputeRootShaderResourceView(2, input.GetGPUVirtualAddress());
            self.list.SetComputeRootUnorderedAccessView(3, self.args.GetGPUVirtualAddress());
            self.list.SetComputeRootUnorderedAccessView(4, self.map.GetGPUVirtualAddress());
            for i in 0..reps {
                self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, i * 2);
                self.list.Dispatch(1, 1, 1);
                self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, i * 2 + 1);
                // Order repeated writes outside the timestamp pair. A global UAV
                // barrier owns no COM reference and covers both private outputs.
                self.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: ManuallyDrop::new(None) }),
                    }, ..Default::default()
                }]);
            }
        }
        // Preserve the production UAV -> indirect/SRV -> COMMON state sequence.
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, D3D12_RESOURCE_STATE_COMMON);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON);
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE);
        // SAFETY: output/state/query ranges fit their private buffers.
        unsafe {
            self.list.CopyBufferRegion(&self.back, 0, &self.args, 0, ARGS_BYTES);
            self.list.CopyBufferRegion(&self.back, ARGS_BYTES, &self.map, 0, SLOT_MAP_BYTES);
            self.list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, reps * 2, &self.timestamps, 0);
        }
        barrier(&self.list, &self.args, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON);
        barrier(&self.list, &self.map, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON);
        self.serial += 1;
        // SAFETY: no object is released/reset while in flight. Abort the isolated process
        // on failure rather than unwind and free resources a stalled GPU may still reference.
        unsafe {
            self.list.Close().expect("Close");
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().expect("list interface"))]);
            if self.queue.Signal(&self.fence, self.serial).is_err()
                || self.fence.SetEventOnCompletion(self.serial, self.event).is_err()
                || WaitForSingleObject(self.event, 10_000) != WAIT_OBJECT_0 {
                eprintln!("PREP fixture fence failed/timed out; aborting isolated test with in-flight resources");
                std::process::abort();
            }
            self.host.device.GetDeviceRemovedReason().expect("PREP device removed");
        }
        let words = read_words(&self.timestamps, reps as usize * 16);
        let ticks = words.chunks_exact(4).map(|w| {
            let start = u64::from(w[0]) | u64::from(w[1]) << 32;
            let end = u64::from(w[2]) | u64::from(w[3]) << 32;
            end.checked_sub(start).expect("monotonic timestamps")
        }).sum();
        (read_words(&self.back, RESULT_BYTES as usize), ticks)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.event); } }
}

fn compare(f: &mut Fixture) {
    // Offset/stride padding, zero y/z interpreted as one, a zero-group record,
    // counted truncation and total-cap clipping. Count lives at word one.
    let mut records = [99, 2, 77, 2, 0, 3, 88, 0, 8, 9, 77, 4, 2, 0, 66];
    for (max, count, cap, groups, count_value) in [(3, None, 65_535, 14, 2), (3, Some(4), 65_535, 6, 2),
                                     (3, Some(4), 5, 5, 2), (1, None, 65_535, 6, 2), (0, None, 65_535, 0, 2),
                                     (3, Some(4), 65_535, 0, 0), (3, Some(4), 65_535, 14, 9)] {
        records[1] = count_value;
        let a = prep_constants(16, 12, count, max, 7, cap, true).unwrap();
        let b = prep_constants(16, 12, count, max, 7, cap, false).unwrap();
        let (mapped, _) = f.run(&records, a, 1);
        let (plain, _) = f.run(&records, b, 1);
        assert_eq!(&mapped[..ARGS_BYTES as usize / 4], &plain[..ARGS_BYTES as usize / 4], "all argument bytes");
        assert_eq!(&plain[..8], &[groups, 1, 1, 0, groups * 7 * 3, 1, 0, 0]);
        assert!(plain[8..].iter().all(|&w| w == SENTINEL), "unused args and disabled map untouched");
        let mut expected = vec![SENTINEL; SLOT_MAP_BYTES as usize / 4];
        if a[5] != 0 { for (at, n) in if groups == 14 { vec![(0, 6), (6, 8)] } else { vec![(0, groups)] } {
            for k in 0..n { expected[(at + k) as usize] = k; }
        }}
        assert_eq!(&mapped[ARGS_BYTES as usize / 4..], expected, "record-local map indices and tail");
    }
}

#[test]
#[ignore = "manual initialized D3D12 PREP full readback; run alone"]
fn mesh_prep_map_gating_matches_full_readback() { compare(&mut Fixture::new()); }

#[test]
#[ignore = "manual PREP debug/GBV validation; run alone, not timings"]
fn mesh_prep_map_gating_validates_with_debug_gbv() {
    larp_core::logging::init();
    assert!(crate::host::d3d12_debug_on() && crate::host::d3d12_gbv_on(), "set LARP_D3D12_DEBUG=1 and LARP_D3D12_GBV=1 before process start");
    let mut debug: Option<ID3D12Debug1> = None;
    unsafe { D3D12GetDebugInterface(&mut debug).expect("GBV debug interface"); }
    assert!(debug.is_some());
    let host = host().expect("D3D12 host");
    let messages: ID3D12InfoQueue = host.device.cast().expect("debug info queue");
    unsafe { messages.ClearStoredMessages(); }
    compare(&mut Fixture::new());
    let mut errors = Vec::new();
    unsafe { for i in 0..messages.GetNumStoredMessages() {
        let mut bytes = 0;
        messages.GetMessage(i, None, &mut bytes).expect("message size");
        let mut storage = vec![0u64; bytes.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        messages.GetMessage(i, Some(message), &mut bytes).expect("message");
        if matches!((*message).Severity, D3D12_MESSAGE_SEVERITY_ERROR | D3D12_MESSAGE_SEVERITY_CORRUPTION) {
            errors.push(String::from_utf8_lossy(std::slice::from_raw_parts((*message).pDescription, (*message).DescriptionByteLength)).into_owned());
        }
    }}
    // Host's existing GBV policy disables state tracking: this is not complete state validation.
    assert!(errors.is_empty(), "PREP validation errors: {errors:?}");
}

#[test]
#[ignore = "manual release PREP GPU timestamp A/B; debug/GBV off; run alone"]
fn benchmark_mesh_prep_map_gating_gpu_timestamps() {
    assert!(!crate::host::d3d12_debug_on() && !crate::host::d3d12_gbv_on(), "timings need debug/GBV off");
    let mut f = Fixture::new();
    compare(&mut f);
    let frequency = unsafe { f.queue.GetTimestampFrequency() }.expect("queue timestamp frequency");
    assert!(frequency > 0);
    let constants = [true, false].map(|needed| prep_constants(16, 0, None, 2, 7, 65_535, needed).unwrap());
    println!("mesh_prep_gpu,groups,round,slot,build_map,reps,ticks,frequency_hz,us_per_dispatch");
    for groups in [0u32, 1, 64, 512, 4096, 65_535] {
        let first = groups.div_ceil(2);
        let second = groups - first;
        let records = [first, 0, 0, 99, second, 1, 1, 88];
        let (mapped, _) = f.run(&records, constants[0], 1);
        let (plain, _) = f.run(&records, constants[1], 1);
        assert_eq!(&mapped[..ARGS_BYTES as usize / 4], &plain[..ARGS_BYTES as usize / 4], "groups={groups}: full arguments");
        assert_eq!(&plain[..8], &[groups, 1, 1, 0, groups * 21, 1, 0, 0]);
        assert!(plain[8..].iter().all(|&w| w == SENTINEL), "groups={groups}: disabled map and argument tail untouched");
        let expected: Vec<u32> = (0..first).chain(0..second)
            .chain(std::iter::repeat_n(SENTINEL, SLOT_MAP_BYTES as usize / 4 - groups as usize)).collect();
        assert_eq!(&mapped[ARGS_BYTES as usize / 4..], expected, "groups={groups}: record-local indices and sentinel tail");
        for which in [0, 1, 1, 0] { f.run(&records, constants[which], REPS); }
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..7 {
            for (slot, which) in (if round % 2 == 0 { [0, 1, 1, 0] } else { [1, 0, 0, 1] }).into_iter().enumerate() {
                let (_, ticks) = f.run(&records, constants[which], REPS);
                let us = ticks as f64 * 1e6 / frequency as f64 / f64::from(REPS);
                println!("mesh_prep_gpu,{groups},{round},{slot},{},{REPS},{ticks},{frequency},{us:.6}", constants[which][5]);
                samples[which].push(us);
            }
        }
        let mut medians = [0.0; 2];
        for (which, values) in samples.iter_mut().enumerate() {
            values.sort_by(f64::total_cmp);
            medians[which] = (values[6] + values[7]) * 0.5;
            println!("mesh_prep_gpu_summary,groups={groups},build_map={},median_us={:.6},p95_us={:.6}", constants[which][5], medians[which], values[13]);
        }
        println!("mesh_prep_gpu_speedup,groups={groups},mapped_median_us={:.6},plain_median_us={:.6},median_ratio={:.6},median_saved_us={:.6}",
            medians[0], medians[1], medians[0] / medians[1], medians[0] - medians[1]);
    }
    println!("Synthetic PREP-only timestamp pairs; copies/barriers outside pairs. Not a game FPS claim.");
}
