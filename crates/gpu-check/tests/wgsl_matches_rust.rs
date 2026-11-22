//! The WebGPU calibration-sweep kernel the browser runs (web/gpu.js) must compute what twin_core::launch_time computes.
//! Runs the exact WGSL source on this machine's GPU through wgpu (Vulkan/Metal/DX12). Ignored by default since it
//! needs a GPU: cargo test -p gpu-check -- --ignored --nocapture
use wgpu::util::DeviceExt;

fn wgsl_from_web() -> String {
    let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/gpu.js")).unwrap();
    let start = js.find("const WGSL = `").expect("WGSL in web/gpu.js") + "const WGSL = `".len();
    let end = start + js[start..].find('`').unwrap();
    js[start..end].to_string()
}

const RANGES: [(f32, f32); 5] = [(50.0, 800.0), (0.0, 400.0), (0.0, 500.0), (30.0, 250.0), (1500.0, 3000.0)];

fn run_gpu(base: [f32; 5], ax: usize, ay: usize, n: u32) -> (Vec<f32>, String) {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })
            .await
            .expect("a GPU adapter");
        let name = format!("{} ({:?})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor::default()).await.expect("device");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(wgsl_from_web().into()) });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None, layout: None, module: &shader, entry_point: Some("main"), compilation_options: Default::default(), cache: None,
        });
        let mut u = [0f32; 16];
        u[..8].copy_from_slice(&[n as f32, n as f32, ax as f32, ay as f32, RANGES[ax].0, RANGES[ax].1, RANGES[ay].0, RANGES[ay].1]);
        u[8..13].copy_from_slice(&base);
        let cells = (n * n) as u64;
        let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&u), usage: wgpu::BufferUsages::STORAGE });
        let ob = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: cells * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let rb = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: cells * 4, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ub.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: ob.as_entire_binding() }],
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(cells.div_ceil(64) as u32, 1, 1);
        }
        enc.copy_buffer_to_buffer(&ob, 0, &rb, 0, cells * 4);
        queue.submit([enc.finish()]);
        let slice = rb.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let view = slice.get_mapped_range().expect("mapped range");
        let out: Vec<f32> = bytemuck::cast_slice(&view).to_vec();
        (out, name)
    })
}

#[test]
#[ignore = "needs a GPU"]
fn the_browser_gpu_kernel_matches_the_rust_model() {
    let base = [600.0f32, 250.0, 350.0, 180.0, 2150.0];
    let n = 64u32;
    for (ax, ay) in [(0usize, 2usize), (1, 3), (4, 0)] {
        let t0 = std::time::Instant::now();
        let (gpu, name) = run_gpu(base, ax, ay, n);
        let el = t0.elapsed();
        let mut worst = 0f64;
        let mut both_unreached = 0;
        for j in 0..n {
            for i in 0..n {
                let mut q = base.map(|x| x as f64);
                q[ax] = RANGES[ax].0 as f64 + (RANGES[ax].1 - RANGES[ax].0) as f64 * i as f64 / (n - 1) as f64;
                q[ay] = RANGES[ay].0 as f64 + (RANGES[ay].1 - RANGES[ay].0) as f64 * j as f64 / (n - 1) as f64;
                let want = twin_core::launch_time(q[0], q[1], q[2], q[3], q[4]);
                let got = gpu[(j * n + i) as usize] as f64;
                if want >= 30.0 && got >= 30.0 {
                    both_unreached += 1;
                    continue;
                }
                worst = worst.max((want - got).abs());
            }
        }
        println!("axes {ax},{ay} on {name}: {} cells in {:?}, worst difference {:.1} ms, {both_unreached} cells never reach 100 km/h", n * n, el, worst * 1000.0);
        assert!(worst < 0.02, "GPU (f32) and Rust (f64) must agree within 20 ms; worst {worst} s");
    }
}
