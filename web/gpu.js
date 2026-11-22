// WebGPU calibration sweep (the Phase 1 compute shader). Every cell is a full 0-100 km/h launch simulation, the same
// algorithm as twin_core::launch_time, in f32 on the GPU. The page compares it with the Rust/WASM sweep.

const WGSL = `@group(0) @binding(0) var<storage,read> u: array<f32>;
@group(0) @binding(1) var<storage,read_write> o: array<f32>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>){
 let nx=u32(u[0]); let ny=u32(u[1]); let i=id.x; if(i>=nx*ny){return;}
 var p=array<f32,5>(u[8],u[9],u[10],u[11],u[12]);
 let fx=f32(i%nx)/f32(nx-1u); let fy=f32(i/nx)/f32(ny-1u);
 p[u32(u[2])]=u[4]+(u[5]-u[4])*fx; p[u32(u[3])]=u[6]+(u[7]-u[6])*fy;
 let pb=96.0*(3.3+0.72)*p[0]/1000.0; let m=p[4];
 var v=0.0; var t=0.0;
 loop{ if(v>=27.78||t>=30.0){break;}
  let w=v/0.35*9.0; var tq=p[1]+p[2]; let pm=tq*w/1000.0;
  if(pm/0.92>pb&&pm>0.0){tq=tq*pb*0.92/pm;} if(v*3.6>=p[3]){tq=0.0;}
  var f=tq*9.0/0.35; f=min(f,1.05*m*9.81); f=f-(0.4032*v*v+0.011*m*9.81);
  v=max(0.0,v+f/m*0.005); t=t+0.005; if(tq==0.0&&f<=0.0){t=30.0;break;} }
 o[i]=t; }`;

let dev = null, pipe = null, name = '';

/** Returns the adapter description, or null when WebGPU is not available in this browser. */
export async function gpuInit() {
  if (dev) return name;
  if (!navigator.gpu) return null;
  try {
    const ad = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
    if (!ad) return null;
    dev = await ad.requestDevice();
    const inf = ad.info || {};
    name = [inf.vendor, inf.architecture, inf.description].filter(Boolean).join(' ') || 'WebGPU adapter';
    pipe = dev.createComputePipeline({ layout: 'auto', compute: { module: dev.createShaderModule({ code: WGSL }), entryPoint: 'main' } });
    return name;
  } catch {
    dev = null;
    return null;
  }
}

/** `base`: [BMS_I_DIS_MAX, MCUF_TQ_MAX, MCUR_TQ_MAX, VCU_V_MAX, mass]; `ranges`: [min,max] per index. */
export async function gpuSweep(base, ax, ay, n, ranges) {
  const u = new Float32Array(16);
  u.set([n, n, ax, ay, ranges[ax][0], ranges[ax][1], ranges[ay][0], ranges[ay][1], ...base]);
  const cells = n * n, B = GPUBufferUsage;
  const ub = dev.createBuffer({ size: 64, usage: B.STORAGE | B.COPY_DST });
  const ob = dev.createBuffer({ size: cells * 4, usage: B.STORAGE | B.COPY_SRC });
  const rb = dev.createBuffer({ size: cells * 4, usage: B.MAP_READ | B.COPY_DST });
  dev.queue.writeBuffer(ub, 0, u);
  const bg = dev.createBindGroup({ layout: pipe.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: ub } }, { binding: 1, resource: { buffer: ob } }] });
  const en = dev.createCommandEncoder(), ps = en.beginComputePass();
  ps.setPipeline(pipe); ps.setBindGroup(0, bg); ps.dispatchWorkgroups(Math.ceil(cells / 64)); ps.end();
  en.copyBufferToBuffer(ob, 0, rb, 0, cells * 4);
  dev.queue.submit([en.finish()]);
  await rb.mapAsync(GPUMapMode.READ);
  const r = new Float32Array(rb.getMappedRange().slice(0));
  rb.unmap(); ub.destroy(); ob.destroy(); rb.destroy();
  return r;
}

/** Largest absolute difference between two sweeps, in seconds (ignores cells that never reach 100 km/h in both). */
export function maxDiff(a, b) {
  let m = 0;
  for (let i = 0; i < a.length; i++) if (!(a[i] >= 30 && b[i] >= 30)) m = Math.max(m, Math.abs(a[i] - b[i]));
  return m;
}
