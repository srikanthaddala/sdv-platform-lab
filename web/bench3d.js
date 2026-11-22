// 3D bench: the bare skateboard with its components and harness, ported from the Phase 1 lab. Needs three.js 0.128
// (global THREE, loaded by index.html); without it the bench stays hidden and nothing else is affected.

// Visual-only data: box sizes and colours. Positions come from spec/platform.yaml (`pos`).
const LOOK = {
  hpc: { s: [0.42, 0.1, 0.34], col: 0x34444a }, gw: { s: [0.3, 0.08, 0.24], col: 0x3b4f55 }, vcu: { s: [0.3, 0.08, 0.24], col: 0x3b4f55 },
  zcf: { s: [0.26, 0.08, 0.22], col: 0x3b4f55 }, zcr: { s: [0.26, 0.08, 0.22], col: 0x3b4f55 }, bms: { s: [2.3, 0.16, 1.36], col: 0x1f5c62 },
  mcuf: { col: 0x56656b }, mcur: { col: 0x56656b }, esc: { s: [0.22, 0.12, 0.18], col: 0x7a3b36 }, eps: { col: 0x6b7378 },
  obc: { s: [0.28, 0.14, 0.3], col: 0x4a5a60 }, tms: { s: [0.06, 0.36, 1.0], col: 0x5f7d84 }, tcu: { s: [0.28, 0.06, 0.2], col: 0x3b4f55 },
  adas: { s: [0.06, 0.12, 0.24], col: 0x222a2e },
};
const LINK_COL = { '1000BASE-T1': 0x0b8d95, '100BASE-T1': 0x5fb7bc, 'CAN-FD': 0xd08a2a };

export function createBench(canvas, host, tip, platform, onSelect) {
  if (!window.THREE) return null;
  const T = window.THREE;
  const CM = Object.fromEntries(platform.components.map((c) => [c.id, c]));
  const rend = new T.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'high-performance' });
  rend.setPixelRatio(Math.min(devicePixelRatio, 2));
  const scene = new T.Scene();
  const cam = new T.PerspectiveCamera(38, 1, 0.1, 100);
  cam.position.set(4.4, 3.1, 4.6);
  const ctl = T.OrbitControls ? new T.OrbitControls(cam, canvas) : null;
  if (ctl) { ctl.target.set(0.1, 0.35, 0); ctl.enableDamping = true; ctl.maxPolarAngle = 1.45; ctl.minDistance = 2.5; ctl.maxDistance = 12; ctl.update(); }
  scene.add(new T.HemisphereLight(0xffffff, 0x445055, 0.85));
  const dl = new T.DirectionalLight(0xffffff, 0.85); dl.position.set(3, 6, 4); scene.add(dl);
  const grid = new T.GridHelper(10, 40, 0x7f9196, 0x7f9196); grid.material.opacity = 0.22; grid.material.transparent = true; scene.add(grid);
  const pick = [], byId = {};
  const reg = (m, id) => { m.userData.id = id; pick.push(m); (byId[id] = byId[id] || []).push(m); return m; };
  const mat = (c) => new T.MeshStandardMaterial({ color: c, metalness: 0.35, roughness: 0.55 });
  const box = (s, p, c, id) => { const m = new T.Mesh(new T.BoxGeometry(...s), mat(c)); m.position.set(...p); scene.add(m); if (id) reg(m, id); return m; };
  // frame rails and cross members, floor plates
  [-0.55, 0.55].forEach((z) => box([4.5, 0.08, 0.09], [0, 0.42, z], 0x80888c));
  [-1.95, -0.95, 0.95, 1.95].forEach((x) => box([0.08, 0.07, 1.2], [x, 0.42, 0], 0x80888c));
  box([1.3, 0.03, 1.0], [0.25, 0.74, 0], 0x9aa4a8); box([0.8, 0.03, 0.6], [-1.1, 0.78, -0.35], 0x9aa4a8);
  for (const c of platform.components) {
    const look = LOOK[c.id] || {};
    if (look.s) {
      const m = box(look.s, c.pos, look.col, c.id);
      if (c.id === 'bms') {
        m.add(new T.LineSegments(new T.EdgesGeometry(m.geometry), new T.LineBasicMaterial({ color: 0x9fd3d6 })));
        for (let i = 1; i < 6; i++) box([0.01, 0.17, 1.3], [-1.15 + i * 0.383, 0.3, 0], 0x9fd3d6);
      }
    }
  }
  for (const id of ['mcuf', 'mcur']) {
    const c = CM[id]; if (!c) continue;
    const g = new T.CylinderGeometry(0.19, 0.19, 0.5, 28); g.rotateX(Math.PI / 2);
    const m = new T.Mesh(g, mat(LOOK[id].col)); m.position.set(...c.pos); scene.add(m); reg(m, id);
    reg(box([0.32, 0.12, 0.3], [c.pos[0] + (c.pos[0] > 0 ? -0.12 : 0.12), 0.6, 0], 0x2f3a3e), id);
    const sg = new T.CylinderGeometry(0.03, 0.03, 1.5, 10); sg.rotateX(Math.PI / 2);
    const sh = new T.Mesh(sg, mat(0x5c6468)); sh.position.set(c.pos[0], 0.35, 0); scene.add(sh);
  }
  if (CM.eps) { const rg = new T.CylinderGeometry(0.045, 0.045, 1.35, 12); rg.rotateX(Math.PI / 2); const rack = new T.Mesh(rg, mat(LOOK.eps.col)); rack.position.set(...CM.eps.pos); scene.add(rack); reg(rack, 'eps'); }
  const wheels = [];
  for (const [x, z] of [[1.45, 0.85], [1.45, -0.85], [-1.45, 0.85], [-1.45, -0.85]]) {
    const grp = new T.Group(); grp.position.set(x, 0.35, z); scene.add(grp);
    const tg = new T.CylinderGeometry(0.35, 0.35, 0.25, 36); tg.rotateX(Math.PI / 2);
    const tyre = new T.Mesh(tg, mat(0x1d2124)); tyre.material.roughness = 0.9;
    const rmg = new T.CylinderGeometry(0.22, 0.22, 0.26, 10); rmg.rotateX(Math.PI / 2);
    const rim = new T.Mesh(rmg, mat(0xaab3b7));
    const spin = new T.Group(); spin.add(tyre, rim); grp.add(spin);
    const dg = new T.CylinderGeometry(0.19, 0.19, 0.03, 24); dg.rotateX(Math.PI / 2);
    const disc = new T.Mesh(dg, mat(0x8a8f92)); disc.position.z = z > 0 ? -0.17 : 0.17; grp.add(disc);
    const cal = new T.Mesh(new T.BoxGeometry(0.1, 0.16, 0.07), mat(0x9b2c2c)); cal.position.set(0.12, 0.12, z > 0 ? -0.17 : 0.17); grp.add(cal);
    reg(cal, 'esc'); reg(disc, 'esc');
    wheels.push({ grp, spin, front: x > 0 });
  }
  // harness: one curve per link between known components
  const curves = {};
  for (const l of platform.links) {
    const A = CM[l.a], B = CM[l.b]; if (!A || !B) continue;
    const a = new T.Vector3(...A.pos), b = new T.Vector3(...B.pos);
    if (l.b === 'bms') b.y = 0.4;
    if (l.b === 'mcuf' || l.b === 'mcur') b.y = 0.62;
    const mid = a.clone().lerp(b, 0.5); mid.y = Math.max(a.y, b.y) + 0.22;
    const cv = new T.QuadraticBezierCurve3(a, mid, b);
    curves[`${l.a}-${l.b}`] = cv;
    scene.add(new T.Line(new T.BufferGeometry().setFromPoints(cv.getPoints(24)), new T.LineBasicMaterial({ color: LINK_COL[l.phy] || 0x888888 })));
  }
  const pool = [];
  for (let i = 0; i < 48; i++) { const m = new T.Mesh(new T.SphereGeometry(0.028, 10, 8), new T.MeshBasicMaterial({ color: 0x14c3cc })); m.visible = false; scene.add(m); pool.push({ m, live: false }); }
  // picking
  const ray = new T.Raycaster(), mv = new T.Vector2();
  const hit = (e) => { const r = canvas.getBoundingClientRect(); mv.x = (e.clientX - r.left) / r.width * 2 - 1; mv.y = -(e.clientY - r.top) / r.height * 2 + 1; ray.setFromCamera(mv, cam); const h = ray.intersectObjects(pick, false)[0]; return h ? h.object.userData.id : null; };
  let down = null;
  canvas.addEventListener('pointerdown', (e) => { down = [e.clientX, e.clientY]; });
  canvas.addEventListener('pointerup', (e) => { if (down && Math.hypot(e.clientX - down[0], e.clientY - down[1]) < 6) { const id = hit(e); if (id) onSelect(id); } down = null; });
  canvas.addEventListener('pointermove', (e) => {
    if (e.pointerType !== 'mouse') return;
    const id = hit(e), r = host.getBoundingClientRect();
    if (id) { tip.style.display = 'block'; tip.textContent = CM[id].name; tip.style.left = (e.clientX - r.left + 12) + 'px'; tip.style.top = (e.clientY - r.top + 12) + 'px'; canvas.style.cursor = 'pointer'; }
    else { tip.style.display = 'none'; canvas.style.cursor = 'grab'; }
  });
  canvas.addEventListener('pointerleave', () => { tip.style.display = 'none'; });
  const size = () => { const w = host.clientWidth, h = host.clientHeight; if (!w || !h) return; rend.setSize(w, h, false); cam.aspect = w / h; cam.updateProjectionMatrix(); };
  new ResizeObserver(size).observe(host); size();
  let sel = 'bms';
  return {
    /** Render once and count drawn pixels (a self-test that WebGL really draws the scene). */
    probe() {
      size();
      rend.render(scene, cam);
      const gl = rend.getContext(), w = gl.drawingBufferWidth, h = gl.drawingBufferHeight;
      const px = new Uint8Array(w * h * 4);
      gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, px);
      let n = 0;
      for (let i = 3; i < px.length; i += 4) if (px[i] > 0) n++;
      return { drawn: n, total: w * h, renderer: gl.getParameter(gl.RENDERER) };
    },
    select(id) { sel = id; },
    /** Send a packet along a path of component ids, e.g. ['bms','zcr','gw','hpc']. */
    pulse(path, color = 0x14c3cc) {
      for (let i = 0; i < path.length - 1; i++) {
        const k1 = `${path[i]}-${path[i + 1]}`, k2 = `${path[i + 1]}-${path[i]}`;
        const cv = curves[k1] || curves[k2]; if (!cv) continue;
        const p = pool.find((q) => !q.live); if (!p) return;
        p.live = true; p.cv = cv; p.rev = !curves[k1]; p.u = -i * 0.9; p.m.material.color.setHex(color);
      }
    },
    paint(dt, s, steerRatio) {
      for (const w of wheels) { w.spin.rotation.z = -s.wrot; if (w.front) w.grp.rotation.y = s.steer * 450 / steerRatio * Math.PI / 180; }
      for (const p of pool) {
        if (!p.live) continue;
        p.u += dt * 2.2;
        if (p.u > 1) { p.live = false; p.m.visible = false; continue; }
        if (p.u < 0) { p.m.visible = false; continue; }
        p.m.visible = true; p.m.position.copy(p.cv.getPoint(p.rev ? 1 - p.u : p.u));
      }
      const hot = Math.max(0, Math.min(1, (s.t_cell - 30) / 25));
      if (byId.bms) byId.bms[0].material.color.setRGB(0.12 + hot * 0.7, 0.36 - hot * 0.12, 0.38 - hot * 0.3);
      for (const id in byId) for (const m of byId[id]) if (m.material.emissive) m.material.emissive.setHex(id === sel ? 0x05343a : 0x000000);
      if (ctl) ctl.update();
      rend.render(scene, cam);
    },
  };
}
