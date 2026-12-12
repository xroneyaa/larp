//! Manual, initialized full-output A/B of the production MVFG PREP and its
//! frozen pre-tiling reference. No title assets; run each ignored test alone.
//! Use the Agility-aware libtest setup documented in planes.rs.

use super::*;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, s};

const REPS: u32 = 16;

struct Scene {
    _depth: ID3D12Resource,
    _vectors: ID3D12Resource,
    output: ID3D12Resource,
    back: ID3D12Resource,
    seed: ID3D12Resource,
    constants: Constants,
    pitch: u32,
}

struct Fixture {
    host: &'static crate::host::Host,
    shared: Shared,
    reference: ID3D12PipelineState,
    fallback: ID3D12PipelineState,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    event: HANDLE,
    serial: u64,
    queries: ID3D12QueryHeap,
    timestamps: ID3D12Resource,
}

fn barrier(
    list: &ID3D12GraphicsCommandList,
    r: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    // host::transition borrows its COM pointer, it must not be released here.
    unsafe {
        list.ResourceBarrier(&[transition(r, before, after)]);
    }
}

fn copy_texture(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    buffer: &ID3D12Resource,
    pitch: u32,
    upload: bool,
) {
    let desc = unsafe { texture.GetDesc() };
    let image = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        ..Default::default()
    };
    let linear = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: desc.Format,
                    Width: desc.Width as u32,
                    Height: desc.Height,
                    Depth: 1,
                    RowPitch: pitch,
                },
            },
        },
    };
    // SAFETY: correctly pitched buffers, states tracked by the fixture; callers retain
    // all objects until finish. Both temporary owned COM clones are dropped below.
    unsafe {
        if upload {
            list.CopyTextureRegion(&image, 0, 0, 0, &linear, None);
        } else {
            list.CopyTextureRegion(&linear, 0, 0, 0, &image, None);
        }
    }
    drop(ManuallyDrop::into_inner(image.pResource));
    drop(ManuallyDrop::into_inner(linear.pResource));
}

fn read_bytes(r: &ID3D12Resource, len: usize) -> Vec<u8> {
    let mut p = std::ptr::null_mut();
    // SAFETY: finish completed the copy, and len fits the private readback.
    unsafe {
        r.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut p))
            .expect("readback Map");
        let out = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
        r.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        out
    }
}

impl Fixture {
    fn new() -> Self {
        larp_core::logging::init();
        let host = crate::host::host()
            .expect("manual MVFG fixture requires physical supported D3D12 hardware");
        let device = &host.device;
        let tiled = prep_tiled(host.is_discrete_nvidia(), crate::host::on_wine());
        assert!(
            tiled,
            "manual tiling fixture requires the production-selected native NVIDIA path"
        );
        let shared = Shared::new(device, tiled).expect("production MVFG root and all pass PSOs");
        let start = SOURCE
            .find("// Stage the 8x8 group's")
            .expect("candidate PREP start");
        let end = SOURCE[start..].find("#elif PASS == 0").unwrap() + start;
        let reference_source = format!(
            "#define PASS 1\n{}{}{}",
            &SOURCE[..start],
            include_str!("prep_reference.hlsl"),
            &SOURCE[end..]
        );
        let code = crate::host::compile(&reference_source, s!("main"), s!("cs_5_1"))
            .expect("frozen PREP FXC");
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(shared.root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let result = unsafe { device.CreateComputePipelineState(&desc) };
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        let reference = result.expect("frozen PREP PSO");
        let code = crate::host::compile(
            &format!("#define PASS 1\n{SOURCE}"),
            s!("main"),
            s!("cs_5_1"),
        )
        .expect("fallback PREP FXC");
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(shared.root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let result = unsafe { device.CreateComputePipelineState(&desc) };
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        let fallback = result.expect("fallback PREP PSO");
        let timestamps = host
            .read_back_buffer(crate::hostmem::Pool::Diagnostics, 64)
            .expect("timestamp readback");
        // SAFETY: fresh, private objects, retained until all submitted work has completed.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("queue");
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("allocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("list");
            list.Close().expect("initial Close");
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
            let event = CreateEventW(None, false, false, None).expect("event");
            let mut queries = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 8,
                        NodeMask: 0,
                    },
                    &mut queries,
                )
                .expect("queries");
            Self {
                host,
                shared,
                reference,
                fallback,
                queue,
                allocator,
                list,
                fence,
                event,
                serial: 0,
                queries: queries.unwrap(),
                timestamps,
            }
        }
    }

    fn begin(&self) {
        unsafe {
            self.allocator.Reset().expect("allocator Reset");
            self.list.Reset(&self.allocator, None).expect("list Reset");
        }
    }

    fn finish(&mut self) {
        self.serial += 1;
        // SAFETY: resources survive this completed fence. Abort rather than unwind
        // and release in-flight resources on a timeout or failed submission.
        unsafe {
            self.list.Close().expect("Close");
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast().expect("list interface"))]);
            if self.queue.Signal(&self.fence, self.serial).is_err()
                || self
                    .fence
                    .SetEventOnCompletion(self.serial, self.event)
                    .is_err()
                || WaitForSingleObject(self.event, 10_000) != WAIT_OBJECT_0
            {
                eprintln!(
                    "MVFG fixture fence failed; aborting isolated process with in-flight resources"
                );
                std::process::abort();
            }
            self.host
                .device
                .GetDeviceRemovedReason()
                .expect("MVFG device removed");
        }
    }

    fn texture(
        &self,
        size: [u32; 2],
        format: DXGI_FORMAT,
        flags: D3D12_RESOURCE_FLAGS,
    ) -> ID3D12Resource {
        let mut r = None;
        unsafe {
            self.host
                .device
                .CreateCommittedResource(
                    &heap_default(),
                    D3D12_HEAP_FLAG_NONE,
                    &texture_desc(size, format, flags),
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut r,
                )
                .expect("texture");
        }
        r.unwrap()
    }

    fn scene(&mut self, size: [u32; 2], kind: u32, flags: u32) -> Scene {
        let [w, h] = size;
        let depth = self.texture(size, DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE);
        let vectors = self.texture(size, DXGI_FORMAT_R32G32_FLOAT, D3D12_RESOURCE_FLAG_NONE);
        let output = self.texture(
            size,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        );
        let pool = crate::hostmem::Pool::Diagnostics;
        let pitches = [(w * 4).next_multiple_of(256), (w * 8).next_multiple_of(256)];
        let (up_d, at_d) = self
            .host
            .upload_buffer(pool, u64::from(pitches[0]) * u64::from(h))
            .expect("depth upload");
        let (up_m, at_m) = self
            .host
            .upload_buffer(pool, u64::from(pitches[1]) * u64::from(h))
            .expect("motion upload");
        // Finite, deterministic scenes include sky, flat/tied depths, object and
        // image edges, noisy high contrast and near/far depth discontinuities.
        unsafe {
            std::ptr::write_bytes(at_d, 0, pitches[0] as usize * h as usize);
            std::ptr::write_bytes(at_m, 0, pitches[1] as usize * h as usize);
            for y in 0..h {
                for x in 0..w {
                    let hash = x
                        .wrapping_mul(747_796_405)
                        .wrapping_add(y.wrapping_mul(2_891_336_453))
                        .wrapping_add(kind * 97);
                    let rz = match kind {
                        0 => 0.0,
                        1 => 0.25,
                        2 => {
                            if x < w / 2 {
                                0.8
                            } else {
                                0.02
                            }
                        }
                        3 => {
                            if (x / 3 + y / 5) % 2 == 0 {
                                0.001
                            } else {
                                0.9
                            }
                        }
                        _ => (hash % 17) as f32 / 20.0,
                    };
                    let d = if flags & F_DEPTH_INVERTED != 0 {
                        rz
                    } else {
                        1.0 - rz
                    };
                    at_d.add(y as usize * pitches[0] as usize + x as usize * 4)
                        .cast::<f32>()
                        .write(d);
                    let m = at_m
                        .add(y as usize * pitches[1] as usize + x as usize * 8)
                        .cast::<f32>();
                    m.write(((hash >> 3) % 257) as f32 * 0.25 - 32.0);
                    m.add(1).write(((hash >> 12) % 257) as f32 * 0.125 - 16.0);
                }
            }
        }
        let pitch = pitches[1];
        let back = self
            .host
            .read_back_buffer(pool, u64::from(pitch) * u64::from(h))
            .expect("full output readback");
        let (seed, at) = self
            .host
            .upload_buffer(pool, u64::from(pitch) * u64::from(h))
            .expect("NaN sentinel");
        unsafe {
            for i in 0..pitch as usize * h as usize / 2 {
                at.cast::<u16>().add(i).write(0x7e00);
            }
        }
        self.begin();
        copy_texture(&self.list, &depth, &up_d, pitches[0], true);
        copy_texture(&self.list, &vectors, &up_m, pitches[1], true);
        for r in [&depth, &vectors] {
            barrier(
                &self.list,
                r,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            );
        }
        barrier(
            &self.list,
            &output,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        self.finish();
        let srv = |r: &ID3D12Resource, format, slot| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            unsafe {
                self.host.device.CreateShaderResourceView(
                    r,
                    Some(&desc),
                    D3D12_CPU_DESCRIPTOR_HANDLE {
                        ptr: self.shared.cpu + slot * self.shared.step as usize,
                    },
                );
            }
        };
        srv(&depth, DXGI_FORMAT_R32_FLOAT, 2);
        srv(&vectors, DXGI_FORMAT_R32G32_FLOAT, 3);
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV::default(),
            },
        };
        unsafe {
            self.host.device.CreateUnorderedAccessView(
                &output,
                None::<&ID3D12Resource>,
                Some(&desc),
                D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: self.shared.cpu + 6 * self.shared.step as usize,
                },
            );
        }
        let constants = Constants {
            rsz: size,
            rsz_a: size,
            osz: size,
            flags,
            vscale: [1.0, 0.75],
            near: 0.1,
            far: 1000.0,
            ..Default::default()
        };
        Scene {
            _depth: depth,
            _vectors: vectors,
            output,
            back,
            seed,
            constants,
            pitch,
        }
    }

    /// Four warmed A/B batches in one submission reduce CPU gaps and clock drift.
    /// Correctness is checked independently before these timestamp-only samples.
    fn paired_ticks(&mut self, s: &Scene, paths: [bool; 4]) -> [u64; 4] {
        self.begin();
        let all_uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        unsafe {
            self.list
                .SetDescriptorHeaps(&[Some(self.shared.views.clone())]);
            self.list.SetComputeRootSignature(&self.shared.root);
            self.list.SetComputeRootDescriptorTable(
                1,
                D3D12_GPU_DESCRIPTOR_HANDLE {
                    ptr: self.shared.gpu,
                },
            );
            self.list.SetComputeRoot32BitConstants(
                0,
                CONSTANTS,
                (&s.constants as *const Constants).cast(),
                0,
            );
            for (i, tiled) in paths.into_iter().enumerate() {
                self.list.SetPipelineState(if tiled {
                    &self.shared.pipelines[PREP]
                } else {
                    &self.reference
                });
                self.list
                    .EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, i as u32 * 2);
                for _ in 0..REPS {
                    self.list.Dispatch(
                        s.constants.rsz[0].div_ceil(8),
                        s.constants.rsz[1].div_ceil(8),
                        1,
                    );
                    self.list.ResourceBarrier(std::slice::from_ref(&all_uav));
                }
                self.list
                    .EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, i as u32 * 2 + 1);
            }
            self.list.ResolveQueryData(
                &self.queries,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                8,
                &self.timestamps,
                0,
            );
        }
        self.finish();
        let bytes = read_bytes(&self.timestamps, 64);
        std::array::from_fn(|i| {
            let a = u64::from_ne_bytes(bytes[i * 16..i * 16 + 8].try_into().unwrap());
            let b = u64::from_ne_bytes(bytes[i * 16 + 8..i * 16 + 16].try_into().unwrap());
            b.checked_sub(a).expect("monotonic paired timestamps")
        })
    }

    fn run(&mut self, s: &Scene, tiled: bool, reps: u32) -> (Vec<u8>, u64) {
        self.run_path(s, usize::from(tiled), reps)
    }

    fn run_path(&mut self, s: &Scene, path: usize, reps: u32) -> (Vec<u8>, u64) {
        assert!((1..=REPS).contains(&reps));
        self.begin();
        barrier(
            &self.list,
            &s.output,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        copy_texture(&self.list, &s.output, &s.seed, s.pitch, true);
        barrier(
            &self.list,
            &s.output,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let all_uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        unsafe {
            self.list
                .SetDescriptorHeaps(&[Some(self.shared.views.clone())]);
            self.list.SetComputeRootSignature(&self.shared.root);
            self.list.SetComputeRootDescriptorTable(
                1,
                D3D12_GPU_DESCRIPTOR_HANDLE {
                    ptr: self.shared.gpu,
                },
            );
            self.list.SetComputeRoot32BitConstants(
                0,
                CONSTANTS,
                (&s.constants as *const Constants).cast(),
                0,
            );
            self.list.SetPipelineState(match path {
                0 => &self.reference,
                1 => &self.shared.pipelines[PREP],
                2 => &self.fallback,
                _ => panic!("unknown PREP path"),
            });
            self.list
                .EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            for _ in 0..reps {
                self.list.Dispatch(
                    s.constants.rsz[0].div_ceil(8),
                    s.constants.rsz[1].div_ceil(8),
                    1,
                );
                self.list.ResourceBarrier(std::slice::from_ref(&all_uav));
            }
            self.list
                .EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            self.list.ResolveQueryData(
                &self.queries,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                2,
                &self.timestamps,
                0,
            );
        }
        barrier(
            &self.list,
            &s.output,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        );
        copy_texture(&self.list, &s.output, &s.back, s.pitch, false);
        barrier(
            &self.list,
            &s.output,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        self.finish();
        let mut data = Vec::new();
        let bytes = read_bytes(&s.back, s.pitch as usize * s.constants.rsz[1] as usize);
        for row in bytes.chunks_exact(s.pitch as usize) {
            data.extend_from_slice(&row[..s.constants.rsz[0] as usize * 8]);
        }
        assert!(
            data.chunks_exact(2)
                .all(|b| u16::from_ne_bytes(b.try_into().unwrap()) & 0x7c00 != 0x7c00),
            "NaN sentinel, Inf, or unwritten pixel"
        );
        let bytes = read_bytes(&self.timestamps, 16);
        let a = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
        let b = u64::from_ne_bytes(bytes[8..].try_into().unwrap());
        (data, b.checked_sub(a).expect("monotonic GPU clock"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

fn compare(f: &mut Fixture) {
    for size in [[1, 1], [7, 5], [9, 11], [65, 37], [848, 480], [1280, 720]] {
        for kind in 0..5 {
            for flags in [
                0,
                F_DEPTH_INVERTED,
                F_DEPTH_INVERTED | 256,
                F_DEPTH_INVERTED | 16,
            ] {
                let scene = f.scene(size, kind, flags);
                let a = f.run(&scene, false, 1).0;
                let b = f.run(&scene, true, 1).0;
                assert_eq!(a.len(), size[0] as usize * size[1] as usize * 8);
                assert!(
                    a == b,
                    "full PREP output mismatch size={size:?} kind={kind} flags={flags:#x}, byte={:?}",
                    a.iter().zip(&b).position(|(a, b)| a != b)
                );
                assert!(
                    a == f.run_path(&scene, 2, 1).0,
                    "fallback PREP differs from frozen oracle size={size:?} kind={kind} flags={flags:#x}"
                );
                println!(
                    "mvfg_prep_exact,{},{},{kind},{flags},{},{}",
                    size[0],
                    size[1],
                    a.len(),
                    blake3::hash(&a)
                );
            }
        }
    }
}

#[test]
#[ignore = "manual physical GPU full-output MVFG PREP A/B; run alone"]
fn tiled_prep_matches_full_readback() {
    compare(&mut Fixture::new());
}

#[test]
#[ignore = "manual startup debug/GBV MVFG PREP A/B; run alone"]
fn tiled_prep_validates_with_debug_gbv() {
    assert!(
        crate::host::d3d12_debug_on() && crate::host::d3d12_gbv_on(),
        "enable debug and GBV before process start"
    );
    let mut f = Fixture::new();
    let queue: ID3D12InfoQueue = f.host.device.cast().expect("startup-enabled debug queue");
    unsafe {
        queue.ClearStoredMessages();
    }
    compare(&mut f);
    let mut failures = Vec::new();
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let mut bytes = 0;
            queue.GetMessage(i, None, &mut bytes).expect("message size");
            let mut storage = vec![0u64; bytes.div_ceil(8)];
            let p = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
            queue.GetMessage(i, Some(p), &mut bytes).expect("message");
            if matches!(
                (*p).Severity,
                D3D12_MESSAGE_SEVERITY_ERROR | D3D12_MESSAGE_SEVERITY_CORRUPTION
            ) {
                failures.push(
                    String::from_utf8_lossy(std::slice::from_raw_parts(
                        (*p).pDescription,
                        (*p).DescriptionByteLength,
                    ))
                    .into_owned(),
                );
            }
        }
    }
    assert!(failures.is_empty(), "PREP debug errors: {failures:?}");
    println!(
        "MVFG PREP: startup-confirmed debug/GBV, no errors/corruption; existing host policy disables state tracking"
    );
}

#[test]
#[ignore = "manual MVFG PREP-only GPU timestamp A/B; debug/GBV off; run alone"]
fn benchmark_tiled_prep_gpu_timestamps() {
    assert!(
        !crate::host::d3d12_debug_on() && !crate::host::d3d12_gbv_on(),
        "timings need debug/GBV off"
    );
    let mut f = Fixture::new();
    let frequency = unsafe { f.queue.GetTimestampFrequency() }.expect("timestamp frequency");
    assert!(frequency > 0);
    for size in [[848, 480], [1280, 720], [1920, 1080]] {
        for kind in [1, 2, 4] {
            let scene = f.scene(size, kind, F_DEPTH_INVERTED);
            let a = f.run(&scene, false, 1).0;
            assert!(
                a == f.run(&scene, true, 1).0,
                "benchmark correctness size={size:?} kind={kind}"
            );
            for tiled in [false, true, true, false] {
                f.run(&scene, tiled, REPS);
            }
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..7 {
                for tiled in if round % 2 == 0 {
                    [false, true, true, false]
                } else {
                    [true, false, false, true]
                } {
                    let ticks = f.run(&scene, tiled, REPS).1;
                    let us = ticks as f64 * 1e6 / frequency as f64 / f64::from(REPS);
                    samples[usize::from(tiled)].push(us);
                    println!(
                        "mvfg_prep_gpu,{},{},{kind},{round},{tiled},{REPS},{ticks},{frequency},{us:.6}",
                        size[0], size[1]
                    );
                }
            }
            for (tiled, values) in samples.iter_mut().enumerate() {
                values.sort_by(f64::total_cmp);
                println!(
                    "mvfg_prep_summary,{},{},{kind},{tiled},median_us={:.6},p95_us={:.6}",
                    size[0],
                    size[1],
                    (values[6] + values[7]) * 0.5,
                    values[13]
                );
            }
        }
    }
    println!(
        "Synthetic MVFG PREP only, identical barriers inside pairs; not whole-game FPS or GTX 1060 evidence"
    );
}

#[test]
#[ignore = "manual same-submission MVFG PREP GPU A/B; debug/GBV off; run alone"]
fn benchmark_tiled_prep_paired_gpu_timestamps() {
    assert!(!crate::host::d3d12_debug_on() && !crate::host::d3d12_gbv_on());
    let mut f = Fixture::new();
    let frequency = unsafe { f.queue.GetTimestampFrequency() }.expect("timestamp frequency");
    for size in [[848, 480], [1280, 720], [1920, 1080]] {
        for (kind, flags) in [
            (0, F_DEPTH_INVERTED),
            (1, F_DEPTH_INVERTED),
            (2, F_DEPTH_INVERTED),
            (4, F_DEPTH_INVERTED),
            (4, F_DEPTH_INVERTED | 16),
        ] {
            let scene = f.scene(size, kind, flags);
            assert!(f.run(&scene, false, 1).0 == f.run(&scene, true, 1).0);
            for _ in 0..3 {
                f.paired_ticks(&scene, [false, true, true, false]);
            }
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                let paths = if round % 2 == 0 {
                    [false, true, true, false]
                } else {
                    [true, false, false, true]
                };
                for (tiled, ticks) in paths.into_iter().zip(f.paired_ticks(&scene, paths)) {
                    let us = ticks as f64 * 1e6 / frequency as f64 / f64::from(REPS);
                    samples[usize::from(tiled)].push(us);
                    println!(
                        "mvfg_paired,{},{},{kind},{flags},{round},{tiled},{REPS},{ticks},{frequency},{us:.6}",
                        size[0], size[1]
                    );
                }
            }
            for (tiled, values) in samples.iter_mut().enumerate() {
                values.sort_by(f64::total_cmp);
                println!(
                    "mvfg_paired_summary,{},{},{kind},{flags},{tiled},median_us={:.6},p95_us={:.6}",
                    size[0],
                    size[1],
                    (values[8] + values[9]) * 0.5,
                    values[17]
                );
            }
        }
    }
    println!("Same-submission synthetic PREP only; no game FPS/GTX 1060 claim");
}
