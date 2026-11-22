// SDV Platform Lab web client. The same Rust physics runs here (WASM) or on the gateway; the page only draws it.
const dbg = (m) => window.__dbg && window.__dbg(m);
dbg('module running');
import init, { WasmTwin } from './pkg/sdv_wasm.js';
import { createBench } from './bench3d.js';
import { gpuInit, gpuSweep, maxDiff } from './gpu.js';

const $ = (s) => document.querySelector(s);
const $$ = (s) => [...document.querySelectorAll(s)];
const clamp = (x, a, b) => Math.max(a, Math.min(b, x));

/** Build a DOM node. Text is always set as text, never as HTML, because gateway data is untrusted. */
function h(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === false || v == null) continue;
    if (k === 'class') e.className = v;
    else if (k === 'text') e.textContent = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? '' : v);
  }
  for (const c of kids.flat()) if (c != null) e.append(c.nodeType ? c : document.createTextNode(String(c)));
  return e;
}
const fmt = (v) => typeof v === 'number' ? (Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(Math.abs(v) >= 10 ? 1 : 2)) : String(v);

// ---------------------------------------------------------------- backends

class LocalBackend {
  constructor(wasm) { this.t = new wasm(1); this.kind = 'local'; this.acc = 0; this.mode = 'cycle'; }
  command(c) { const r = this.t.command(JSON.stringify(c)); if (r !== 'ok') console.warn('command', c, r); return r === 'ok'; }
  advance(wallDt, factor) {
    this.acc += wallDt * factor;
    const n = Math.min(Math.floor(this.acc / 0.02), 2500);
    this.acc -= n * 0.02;
    if (this.acc > 1) this.acc = 0;
    if (n > 0) this.t.step(n, 0.02);
  }
  snapshot() {
    const state = JSON.parse(this.t.state());
    return {
      t: state.t, state, mode: this.mode, signals: JSON.parse(this.t.signals()), dtcs: JSON.parse(this.t.dtcs()),
      events: JSON.parse(this.t.events()).reverse().slice(0, 20), faults: JSON.parse(this.t.faults()), links: [], hash: this.t.hash(),
    };
  }
  params() { return JSON.parse(this.t.params()); }
  impact() { return JSON.parse(this.t.impact()); }
  setMode(m) { this.mode = m; this.t.set_mode(m); }
}

class GatewayBackend {
  constructor(base) {
    this.kind = 'gateway'; this.base = base.replace(/\/$/, ''); this.snap = null; this.cachedParams = []; this.cachedImpact = [];
    this.ws = new WebSocket(this.base.replace(/^http/, 'ws') + '/ws');
    this.ws.onmessage = (m) => {
      const v = JSON.parse(m.data);
      if (v.type === 'state') this.snap = v;
      else if (v.type === 'uds' && this.onUds) this.onUds(v);
      else if (v.type === 'attack' && this.onAttack) this.onAttack(v.outcome);
    };
    this.ready = new Promise((res, rej) => { this.ws.onopen = res; this.ws.onerror = () => rej(new Error('cannot reach gateway')); });
  }
  send(o) { if (this.ws.readyState === 1) this.ws.send(JSON.stringify(o)); }
  command(c) { this.send(c); return true; }
  advance() {}
  snapshot() { return this.snap; }
  async refresh() {
    try {
      this.cachedParams = await (await fetch(this.base + '/api/v1/params')).json();
      this.cachedImpact = await (await fetch(this.base + '/api/v1/impact')).json();
    } catch { /* keep the previous values */ }
  }
  params() { return this.cachedParams; }
  impact() { return this.cachedImpact; }
  setMode(m) { this.send({ cmd: 'set_mode', mode: m }); }
}

// ---------------------------------------------------------------- state

const S = { be: null, wasm: null, running: true, factor: 5, tab: 'sig', platform: null, manual: { thr: 0.3, brk: 0, steer: 0 }, hist: [], histT: 0, heat: null, sweepTwin: null };
const ECU_NAME = {};

// ---------------------------------------------------------------- views

function drawImpact() {
  const rows = S.be.impact();
  $('#imp').replaceChildren(...rows.flatMap((r) => {
    const d = r.value - r.default, rel = r.default ? d / r.default : 0, good = d * r.better > 0;
    const val = r.name === '0-100 km/h' && r.value >= 30 ? 'not reached' : `${fmt(r.value)} ${r.unit}`;
    return [h('span', { text: r.name }), h('b', { text: val }),
      Math.abs(rel) < 0.005 ? h('i', { class: 'mut', text: '—' }) : h('i', { class: good ? 'ok' : 'bad', text: `${d > 0 ? '+' : ''}${(rel * 100).toFixed(0)} %` })];
  }));
}

function drawParams() {
  const by = {};
  for (const p of S.be.params()) (by[p.ecu] ||= []).push(p);
  const out = [];
  for (const [ecu, list] of Object.entries(by)) {
    out.push(h('div', { class: 'ecu', text: ECU_NAME[ecu] || ecu }));
    for (const p of list) {
      const val = h('b', { text: String(p.value) });
      out.push(h('table', { class: 'cal' }, h('tbody', {}, h('tr', {},
        h('td', {}, h('div', { class: 'nm', text: p.name }), h('div', { class: 'd', text: `${p.desc} · ${p.min}–${p.max} ${p.unit} · ${p.addr}` }),
          h('input', { type: 'range', min: p.min, max: p.max, step: p.step, value: p.value, 'aria-label': p.name,
            oninput: (e) => { val.textContent = e.target.value; },
            onchange: (e) => { setParam(p.name, +e.target.value); } })),
        h('td', { class: 'n' }, val, ` ${p.unit}`, h('br'),
          h('button', { class: 'sm', disabled: p.value === p.default, text: 'Reset', onclick: () => setParam(p.name, p.default) }))))));
    }
  }
  $('#params').replaceChildren(...out);
}

async function setParam(name, value) {
  S.be.command({ cmd: 'param', name, value });
  if (S.be.refresh) await S.be.refresh();
  drawParams(); drawImpact(); drawA2L();
}

function drawFaults() {
  const FAULTS = [['cell_hot', 'Cell overtemperature (BMS)', 'Adds 30 kW heat in the pack; BMS_T_DERATE limits power. Lower the pump duty to reach the DTC.'],
    ['inv_oc', 'Rear inverter overcurrent', 'Rear axle goes to limp mode, front carries all torque'],
    ['wss', 'Front-left wheel-speed sensor lost', 'ESC disables regen, friction braking only'],
    ['link_r', 'Rear zone Ethernet link down', 'gw-zcr link lost: rear motor and BMS unreachable']];
  $('#faults').replaceChildren(...FAULTS.map(([k, n, d]) => h('label', { class: 'fault' },
    h('span', { class: 'sw' }, h('input', { type: 'checkbox', 'data-f': k, onchange: (e) => S.be.command({ cmd: 'fault', key: k, on: e.target.checked }) }), h('span')),
    h('span', {}, h('b', { text: n }), h('br'), h('span', { class: 'note', text: d })))));
}

function drawDtcs(snap) {
  $('#dtcb').replaceChildren(...(snap.dtcs.length ? snap.dtcs.map((d) => h('tr', {},
    h('td', { class: 'm', 'data-l': 'DTC', text: d.code }), h('td', { 'data-l': 'ECU', text: ECU_NAME[d.ecu] || d.ecu }), h('td', { 'data-l': 'Description', text: d.desc }),
    h('td', { class: d.active ? 'bad' : 'mut', 'data-l': 'Status', text: `0x${d.status.toString(16).padStart(2, '0')} ${d.active ? 'active' : 'stored'}` })))
    : [h('tr', {}, h('td', { colspan: 4, class: 'mut', text: 'Fault memory empty' }))]));
}

function drawVss(snap) {
  const rows = S.platform.signals.map((s) => {
    const v = snap.signals[s.path];
    return h('tr', {}, h('td', { class: 'm', text: s.path }), h('td', { class: 'n', text: v === undefined ? '—' : `${fmt(v)} ${s.unit}`.trim() }), h('td', { text: ECU_NAME[s.ecu] || s.ecu }));
  });
  $('#vssb').replaceChildren(...rows);
}

function drawScope() {
  const c = $('#scope'), W = c.clientWidth, H = c.clientHeight;
  if (!W) return;
  const d = devicePixelRatio || 1;
  c.width = W * d; c.height = H * d;
  const g = c.getContext('2d'); g.scale(d, d);
  const cs = getComputedStyle(document.body), col = (n) => cs.getPropertyValue(n).trim() || '#888';
  g.strokeStyle = col('--rule'); g.fillStyle = col('--mut'); g.font = '12px system-ui,sans-serif'; g.lineWidth = 1;
  for (let i = 0; i <= 4; i++) { const y = 12 + (H - 36) * i / 4; g.beginPath(); g.moveTo(40, y); g.lineTo(W - 8, y); g.stroke(); g.fillText(String(200 - i * 50), 6, y + 4); }
  g.fillText('−60 s', 40, H - 8); g.fillText('now', W - 34, H - 8);
  for (const [c2, f] of [['--teal', (h2) => h2[0]], ['--amb', (h2) => h2[1]], ['--bad', (h2) => h2[2]]]) {
    g.strokeStyle = col(c2); g.lineWidth = 2; g.beginPath();
    S.hist.forEach((p, i) => { const x = 40 + (W - 48) * i / 239, y = 12 + (H - 36) * (1 - clamp(f(p), 0, 200) / 200); i ? g.lineTo(x, y) : g.moveTo(x, y); });
    g.stroke();
  }
}

function drawSecurity(snap) {
  const local = S.be.kind === 'local';
  $('#secnote').textContent = local ? 'Link protection and attacks run on the gateway. Choose "Gateway" as the source and start sdv-gateway.' : '';
  $$('[data-a]').forEach((b) => { b.disabled = local; });
  $('#secb').replaceChildren(...(snap.links || []).map((l) => h('tr', {},
    h('td', { text: `${ECU_NAME[l.a] || l.a} – ${ECU_NAME[l.b] || l.b}` }), h('td', { text: l.phy }), h('td', { text: l.protection }),
    h('td', {}, h('span', { class: 'sw' }, h('input', { type: 'checkbox', checked: l.on, 'aria-label': `Protection ${l.id}`,
      onchange: (e) => S.be.send({ cmd: 'link', id: l.id, on: e.target.checked }) }), h('span'))),
    h('td', { class: 'n', text: l.verified }), h('td', { class: 'n ' + (l.rejected ? 'bad' : ''), text: l.rejected }))));
  const sev = { high: 'bad', warn: 'amb', info: 'mut' };
  $('#ids').replaceChildren(...((snap.events || []).length ? snap.events.map((e) => h('div', {}, h('span', { class: sev[e.sev] || 'mut', text: e.sev.toUpperCase() }), ' ', h('span', { class: 'mut mono', text: `${e.t.toFixed(1)} s` }), ' ', e.msg))
    : [h('div', { class: 'mut', text: 'No events yet.' })]));
}

async function drawA2L() {
  try { $('#a2l').textContent = await (await fetch('generated/platform.a2l')).text(); }
  catch { $('#a2l').textContent = 'Run `cargo run -p xtask -- web` to copy the generated files next to this page.'; }
}

// ---------------------------------------------------------------- diagnostics console

function logc(cls, txt) {
  const el = $('#dcon');
  el.append(h('div', { class: cls, text: txt }));
  while (el.childElementCount > 200) el.firstElementChild.remove();
  el.scrollTop = el.scrollHeight;
}

function sendUds(hex) {
  const ecu = $('#dtgt').value;
  if (S.be.kind !== 'gateway') { logc('mut', 'UDS runs on the gateway. Choose "Gateway" as the source.'); return; }
  S.be.send({ cmd: 'uds', ecu, hex });
}

let lastSeed = null;
function setupDiag() {
  $('#dtgt').replaceChildren(...S.platform.components.map((c) => h('option', { value: c.id, text: `${c.sn} · 0x${c.la.toString(16).toUpperCase().padStart(4, '0')}` })));
  $('#dform').onsubmit = (e) => { e.preventDefault(); const v = $('#din').value.trim(); if (v) sendUds(v); $('#din').value = ''; };
  const QB = [['10 03', 'Extended session'], ['22 F1 90', 'Read VIN'], ['22 40 01', 'Live DID 0x4001'], ['19 02 FF', 'Read DTCs'], ['14 FF FF FF', 'Clear DTCs'], ['27 01', 'Request seed'], ['key', 'Send key'], ['31 01 02 03', 'Cell balancing'], ['10 02', 'Programming session'], ['11 01', 'ECU reset'], ['3E 00', 'Tester present']];
  $('#dqb').replaceChildren(...QB.map(([c, l]) => h('button', { class: 'sm', text: l, onclick: () => {
    if (c === 'key') {
      if (lastSeed === null) { logc('mut', 'Request a seed first (27 01).'); return; }
      const k = ((lastSeed ^ 0xA5C3F00F) >>> 0).toString(16).padStart(8, '0');
      sendUds('27 02 ' + k.match(/../g).join(' '));
    } else sendUds(c);
  } })));
}

function onUds(v) {
  logc('', `→ ${$('#dtgt').selectedOptions[0]?.textContent.split(' ')[0] || ''}  ${v.request}`);
  logc(v.response && !v.response.startsWith('7F') ? 'ok' : 'bad', `← ${v.response ?? '—'}   ${v.meaning}`);
  if (v.response && v.response.startsWith('67 01')) { const b = v.response.split(' ').slice(2).map((x) => parseInt(x, 16)); if (b.length === 4) lastSeed = ((b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]) >>> 0; }
}

// ---------------------------------------------------------------- sweep (always runs locally in WASM)

const SW = [['BMS_I_DIS_MAX', 'Discharge current A', 50, 800], ['MCUF_TQ_MAX', 'Front torque Nm', 0, 400], ['MCUR_TQ_MAX', 'Rear torque Nm', 0, 500], ['VCU_V_MAX', 'Top speed limit km/h', 30, 250], ['MASS', 'Vehicle mass kg', 1500, 3000]];

function sweepTwin() {
  // A scratch twin carrying the current calibration, so the sweep varies two parameters around the live ones.
  const t = new S.wasm(1);
  for (const p of S.be.params()) t.command(JSON.stringify({ cmd: 'param', name: p.name, value: p.value }));
  return t;
}

async function runSweep() {
  const ax = +$('#gx').value, ay = +$('#gy').value, n = +$('#gn').value, backend = $('#gb').value;
  if (ax === ay) { $('#ginfo').textContent = 'Pick two different parameters.'; return; }
  const parts = [];
  let r = null, rw = null, rg = null;
  if (backend !== 'gpu') {
    const t = sweepTwin();
    const t0 = performance.now();
    rw = t.sweep(ax, ay, n);
    parts.push(`Rust WASM (one thread) ${(performance.now() - t0).toFixed(0)} ms`);
    r = rw;
  }
  if (backend !== 'wasm') {
    const gname = await gpuInit();
    if (gname) {
      const P = Object.fromEntries(S.be.params().map((p) => [p.name, p.value]));
      const base = [P.BMS_I_DIS_MAX, P.MCUF_TQ_MAX, P.MCUR_TQ_MAX, P.VCU_V_MAX, 2150];
      const t0 = performance.now();
      rg = await gpuSweep(base, ax, ay, n, SW.map((s) => [s[2], s[3]]));
      parts.push(`WebGPU on ${gname} ${(performance.now() - t0).toFixed(0)} ms`);
      r = r || rg;
    } else {
      parts.push('WebGPU is not available in this browser');
      if (!r) { $('#ginfo').textContent = parts.join(' · '); return; }
    }
  }
  if (rw && rg) parts.push(`largest difference GPU (f32) vs Rust (f64): ${(maxDiff(rw, rg) * 1000).toFixed(1)} ms`);
  S.heat = { r, n, ax, ay };
  S.lastSweep = { wasm: rw, gpu: rg };
  drawHeat();
  const ok = [...r].filter((x) => x < 30);
  $('#ginfo').textContent = `${(n * n).toLocaleString()} launch simulations: ${parts.join(' · ')}. Fastest ${ok.length ? Math.min(...ok).toFixed(2) : '—'} s. Dark is quicker, grey never reaches 100 km/h.`;
}

function drawHeat() {
  const c = $('#heat'), W = c.clientWidth, H = c.clientHeight;
  if (!W) return;
  const d = devicePixelRatio || 1;
  c.width = W * d; c.height = H * d;
  const g = c.getContext('2d'); g.scale(d, d);
  const cs = getComputedStyle(document.body);
  g.fillStyle = cs.getPropertyValue('--mut'); g.font = '12px system-ui,sans-serif';
  if (!S.heat) { g.fillText('Run a sweep to fill this map.', 20, 30); return; }
  const { r, n, ax, ay } = S.heat, L = 52, B = 34, pw = W - L - 10, ph = H - B - 10, cw = pw / n, ch = ph / n;
  const ok = [...r].filter((x) => x < 30), lo = Math.min(...ok, 30), hi = Math.max(...ok, lo + 0.1);
  for (let j = 0; j < n; j++) for (let i = 0; i < n; i++) {
    const t = r[j * n + i];
    if (t >= 30) g.fillStyle = 'rgba(128,128,128,.35)';
    else { const k = (t - lo) / (hi - lo); g.fillStyle = `hsl(184,${55 + k * 10}%,${18 + k * 62}%)`; }
    g.fillRect(L + i * cw, 10 + ph - (j + 1) * ch, Math.ceil(cw) + 0.5, Math.ceil(ch) + 0.5);
  }
  g.fillStyle = cs.getPropertyValue('--mut');
  g.fillText(SW[ax][2], L, H - 18); g.textAlign = 'right'; g.fillText(SW[ax][3], W - 10, H - 18); g.textAlign = 'center'; g.fillText(SW[ax][1], L + pw / 2, H - 4);
  g.textAlign = 'right'; g.fillText(SW[ay][3], L - 6, 20); g.fillText(SW[ay][2], L - 6, 10 + ph); g.textAlign = 'left';
  const P = Object.fromEntries(S.be.params().map((p) => [p.name, p.value]));
  const cur = [P.BMS_I_DIS_MAX, P.MCUF_TQ_MAX, P.MCUR_TQ_MAX, P.VCU_V_MAX, 2150];
  const cx = L + pw * (cur[ax] - SW[ax][2]) / (SW[ax][3] - SW[ax][2]), cy = 10 + ph * (1 - (cur[ay] - SW[ay][2]) / (SW[ay][3] - SW[ay][2]));
  g.strokeStyle = cs.getPropertyValue('--bad'); g.lineWidth = 2; g.beginPath(); g.arc(cx, cy, 7, 0, 7); g.stroke();
}

function onHeatClick(e) {
  if (!S.heat) return;
  const rc = $('#heat').getBoundingClientRect(), L = 52, pw = rc.width - L - 10, ph = rc.height - 44;
  const fx = (e.clientX - rc.left - L) / pw, fy = 1 - (e.clientY - rc.top - 10) / ph;
  if (fx < 0 || fx > 1 || fy < 0 || fy > 1) return;
  const { r, n, ax, ay } = S.heat, i = Math.min(n - 1, fx * n | 0), j = Math.min(n - 1, fy * n | 0);
  const val = (a, k) => SW[a][2] + (SW[a][3] - SW[a][2]) * k / (n - 1), t = r[j * n + i], P = Object.fromEntries(S.be.params().map((p) => [p.name, p]));
  for (const [a, k] of [[ax, i], [ay, j]]) {
    const name = SW[a][0]; if (name === 'MASS') continue;
    const p = P[name]; S.be.command({ cmd: 'param', name, value: clamp(Math.round(val(a, k) / p.step) * p.step, p.min, p.max) });
  }
  (S.be.refresh ? S.be.refresh() : Promise.resolve()).then(() => { drawParams(); drawImpact(); drawHeat(); });
  $('#ginfo').textContent = `Applied ${SW[ax][1]} ${val(ax, i).toFixed(0)}, ${SW[ay][1]} ${val(ay, j).toFixed(0)} → 0–100 km/h ${t >= 30 ? 'not reached' : t.toFixed(2) + ' s'}.`;
}

// ---------------------------------------------------------------- developer tab

function drawDev() {
  const gw = S.be.kind === 'gateway' ? S.be.base : 'http://localhost:8080';
  const host = (() => { try { return new URL(gw).hostname; } catch { return 'localhost'; } })();
  const rows = [['Live signals (VSS)', 'COVESA VSS 4.x → Eclipse KUKSA databroker (gRPC)', `${host}:55555`], ['Diagnostics', 'ISO 14229 UDS on ISO 13400 DoIP', `${host}:13400 (TCP + UDP)`],
    ['Measurement & calibration', 'ASAM XCP 1.5 on UDP, A2L', `${host}:5555 (UDP)`], ['Telemetry / remote diagnostics', 'MQTT', `vehicle/XSDV0PLAT00000042/telemetry`], ['CAN-FD', 'SocketCAN + AUTOSAR SecOC', 'vcan0 (--can vcan0)'],
    ['REST + WebSocket', 'JSON', `${gw}/api/v1 · ${gw.replace(/^http/, 'ws')}/ws`]];
  $('#epb').replaceChildren(...rows.map((r) => h('tr', {}, h('td', { 'data-l': 'Interface', text: r[0] }), h('td', { 'data-l': 'Standard', text: r[1] }), h('td', { class: 'm', 'data-l': 'Endpoint', text: r[2] }))));
  $('#files').replaceChildren(...['platform.a2l', 'platform.dbc', 'vss.json', 'platform.json'].map((f) => h('div', {}, h('a', { href: `generated/${f}`, text: `generated/${f}` }))));
}

// ---------------------------------------------------------------- wiring

function tabTo(t) {
  S.tab = t;
  $$('#tabs button').forEach((b) => b.classList.toggle('on', b.dataset.t === t));
  $$('section.band').forEach((s) => { s.hidden = s.id !== 't-' + t; });
  if (t === 'gpu') drawHeat();
  if (t === 'dev') drawDev();
  if (t === 'diag') $('#diagnote').textContent = S.be.kind === 'gateway' ? '' : 'UDS runs on the gateway. Choose "Gateway" as the source and start sdv-gateway.';
}

function wireControls() {
  $('#tabs').onclick = (e) => { const b = e.target.closest('button'); if (b) tabTo(b.dataset.t); };
  $('#modes').onclick = (e) => {
    const b = e.target.closest('button'); if (!b) return;
    S.be.setMode(b.dataset.m);
    $$('#modes button').forEach((x) => x.classList.toggle('on', x === b));
    $('#manual').hidden = b.dataset.m !== 'manual';
    if (b.dataset.m === 'manual') pushManual();
  };
  $('#run').onclick = (e) => {
    S.running = !S.running;
    e.target.textContent = S.running ? 'Running' : 'Paused'; e.target.classList.toggle('on', S.running); e.target.setAttribute('aria-pressed', S.running);
    if (S.be.kind === 'gateway') S.be.send({ cmd: 'pause', on: !S.running });
  };
  $('#spd').onchange = (e) => { S.factor = +e.target.value; if (S.be.kind === 'gateway') S.be.send({ cmd: 'factor', value: S.factor }); };
  for (const [id, k] of [['#uthr', 'thr'], ['#ubrk', 'brk'], ['#ustr', 'steer']]) $(id).oninput = (e) => { S.manual[k] = +e.target.value; pushManual(); };
  $('#resetAll').onclick = async () => { for (const p of S.be.params()) if (p.value !== p.default) S.be.command({ cmd: 'reset_param', name: p.name }); if (S.be.refresh) await S.be.refresh(); drawParams(); drawImpact(); };
  $('#grun').onclick = runSweep;
  $('#heat').addEventListener('click', onHeatClick);
  new ResizeObserver(drawHeat).observe($('#heat'));
  new ResizeObserver(drawScope).observe($('#scope'));
  $$('[data-a]').forEach((b) => { b.onclick = () => { if (S.be.kind === 'gateway') S.be.send({ cmd: 'attack', kind: b.dataset.a }); }; });
  $('#backend').onchange = switchBackend;
  $('#gx').replaceChildren(...SW.map((s, i) => h('option', { value: i, text: 'X: ' + s[1] })));
  $('#gy').replaceChildren(...SW.map((s, i) => h('option', { value: i, text: 'Y: ' + s[1] })));
  $('#gx').value = 0; $('#gy').value = 2;
  $('#dform').addEventListener('submit', (e) => e.preventDefault());
}

function pushManual() { S.be.command({ cmd: 'drive', thr: S.manual.thr, brk: S.manual.brk, steer: S.manual.steer }); }

async function switchBackend() {
  const kind = $('#backend').value;
  $('#gwurl').hidden = kind !== 'gateway';
  if (kind === 'local') { S.be = new LocalBackend(S.wasm); $('#conn').textContent = 'local'; $('#conn').className = 'tag t'; await afterBackend(); return; }
  const url = $('#gwurl').value.trim() || location.origin;
  $('#gwurl').value = url;
  $('#conn').textContent = 'connecting…'; $('#conn').className = 'tag';
  try {
    const be = new GatewayBackend(url);
    await be.ready;
    be.onUds = onUds;
    be.onAttack = (o) => { $('#attackout').textContent = `${o.landed ? 'LANDED' : 'BLOCKED'}${o.blocked_by ? ' by ' + o.blocked_by : ''}${o.detected ? ' · detected' : ' · not detected'}: ${o.detail}`; };
    S.be = be; await be.refresh();
    be.send({ cmd: 'factor', value: S.factor });
    $('#conn').textContent = 'gateway'; $('#conn').className = 'tag t';
    await afterBackend();
  } catch (e) {
    $('#conn').textContent = String(e.message || e); $('#conn').className = 'tag r';
    $('#backend').value = 'local'; $('#gwurl').hidden = true;
  }
}

async function afterBackend() {
  drawParams(); drawImpact(); drawFaults(); drawA2L(); tabTo(S.tab);
  S.hist = [];
}

// ---------------------------------------------------------------- loop

let prev = performance.now(), uiAcc = 0, refreshAcc = 0;
function loop(now) {
  const dt = Math.min(0.1, (now - prev) / 1000); prev = now;
  if (S.be) {
    if (S.running) S.be.advance(dt, S.factor);
    if (S.bench && S.snap) S.bench.paint(dt, S.snap.state, S.steerRatio || 15);
    uiAcc += dt;
    if (uiAcc >= 0.1) {
      uiAcc = 0;
      const snap = S.be.snapshot();
      if (snap) updateUi(snap);
    }
  }
  requestAnimationFrame(loop);
}

function updateUi(snap) {
  S.snap = snap;
  if ((S.uiTicks = (S.uiTicks || 0) + 1) % 10 === 1) { S.steerRatio = (S.be.params().find((p) => p.name === 'EPS_RACK_RATIO') || {}).value || 15; drawInspector(); }
  if (S.bench && S.running) pulseTraffic(snap);
  const s = snap.state;
  $('#kv').textContent = (s.v * 3.6).toFixed(0); $('#kp').textContent = s.p.toFixed(0);
  $('#ks').textContent = (s.soc_shown * 100).toFixed(1); $('#kt').textContent = s.t_cell.toFixed(1);
  const kl = $('#kl'); kl.textContent = s.limiter; kl.className = /BMS|MCU|VCU|limp|off/.test(s.limiter) ? 'amb' : '';
  $('#clock').textContent = `t = ${snap.t.toFixed(1)} s · state ${snap.hash}`;
  if (snap.t - S.histT >= 0.25 || snap.t < S.histT) { S.histT = snap.t; S.hist.push([s.v * 3.6, s.p, s.t_cell]); if (S.hist.length > 240) S.hist.shift(); }
  drawScope(); drawDtcs(snap);
  if (S.tab === 'sig') drawVss(snap);
  if (S.tab === 'sec') drawSecurity(snap);
  $$('[data-f]').forEach((i) => { if (document.activeElement !== i) i.checked = !!snap.faults[i.dataset.f]; });
  if (S.be.kind === 'gateway' && (refreshAcc += 0.1) >= 2) { refreshAcc = 0; S.be.refresh().then(() => { if (document.activeElement?.type !== 'range') { drawParams(); } drawImpact(); }); }
}

// ---------------------------------------------------------------- self test (used by the headless check)

async function selfTest() {
  const out = [];
  const check = (name, ok, detail = '') => out.push(`${ok ? 'PASS' : 'FAIL'} ${name}${detail ? ' ' + detail : ''}`);
  const t = new S.wasm(1);
  t.step(17200, 0.02);
  check('drive cycle hash equals the native run', t.hash() === 'e88c9dd1378be692', t.hash());
  const imp = JSON.parse(t.impact());
  check('0-100 km/h at default calibration is plausible', imp[0].value > 3 && imp[0].value < 8, imp[0].value.toFixed(3) + ' s');
  const bad = t.command(JSON.stringify({ cmd: 'param', name: 'VCU_V_MAX', value: 9999 }));
  check('out-of-range calibration is rejected', bad !== 'ok', bad);
  const sw = t.sweep(0, 2, 16);
  check('sweep returns 256 cells', sw.length === 256 && sw.every((x) => x > 0));
  check('3D bench (three.js, WebGL) is running', !!S.bench);
  if (S.bench) { const p = S.bench.probe(); check('3D scene draws pixels', p.drawn > 0.05 * p.total, `${p.drawn}/${p.total} pixels on ${p.renderer}`); }
  const g = await gpuInit();
  if (g) {
    const P = Object.fromEntries(JSON.parse(t.params()).map((p) => [p.name, p.value]));
    const rg = await gpuSweep([P.BMS_I_DIS_MAX, P.MCUF_TQ_MAX, P.MCUR_TQ_MAX, P.VCU_V_MAX, 2150], 0, 2, 16, SW.map((s) => [s[2], s[3]]));
    const d = maxDiff(sw, rg);
    check('WebGPU sweep matches the Rust sweep within 20 ms', d < 0.02, (d * 1000).toFixed(2) + ' ms on ' + g);
  } else out.push('SKIP WebGPU not available in this browser');
  document.title = 'SELFTEST ' + (out.every((l) => l.startsWith('PASS')) ? 'PASS' : 'FAIL');
  const pre = h('pre', { id: 'selftest', text: out.join('\n') });
  document.body.prepend(pre);
}

// ---------------------------------------------------------------- start

async function start() {
  await init();
  S.wasm = WasmTwin;
  S.platform = await (await fetch('platform.json')).json();
  try { S.bench = createBench($('#c3'), $('#bench'), $('#tip'), S.platform, selectComponent); } catch (e) { S.bench = null; dbg('3D bench failed: ' + e); }
  if (!S.bench) { $('#bench').hidden = true; dbg('3D bench off (three.js not loaded)'); } else dbg('3D bench on');
  for (const c of S.platform.components) ECU_NAME[c.id] = c.sn;
  wireControls(); setupDiag();
  if (new URLSearchParams(location.search).has('selftest')) await selfTest();
  const gw = new URLSearchParams(location.search).get('gateway');
  if (gw) { $('#backend').value = 'gateway'; $('#gwurl').value = gw; }
  await switchBackend();
  const q = new URLSearchParams(location.search);
  if (q.get("tab")) tabTo(q.get("tab"));
  if (q.has("autosweep")) runSweep();
  requestAnimationFrame(loop);
}
try { await start(); } catch (e) { document.body.prepend(h("pre", { class: "bad", text: "Failed to start: " + e })); }

// ---------------------------------------------------------------- 3D bench traffic and component inspector

const PATHS = [
  [['bms', 'zcr', 'gw', 'hpc'], 0x14c3cc], [['mcuf', 'zcf', 'gw', 'hpc'], 0x14c3cc], [['mcur', 'zcr', 'gw', 'hpc'], 0x14c3cc],
  [['esc', 'zcf'], 0xf0a54b], [['eps', 'zcf'], 0xf0a54b], [['tms', 'zcf'], 0xf0a54b], [['obc', 'zcr'], 0xf0a54b],
  [['hpc', 'gw', 'tcu'], 0x8fb3ff], [['adas', 'zcf', 'gw', 'hpc'], 0x14c3cc],
];
let pulseIdx = 0;
function pulseTraffic(snap) {
  // Two packets per UI tick, cycling through the bus paths; the rear zone goes quiet when its link is down.
  for (let k = 0; k < 2; k++) {
    const [path, col] = PATHS[pulseIdx++ % PATHS.length];
    if (snap.faults && snap.faults.link_r && path.includes('zcr')) continue;
    S.bench.pulse(path, col);
  }
}

function selectComponent(id) {
  S.selected = id;
  if (S.bench) S.bench.select(id);
  drawInspector();
}

function drawInspector() {
  const c = S.platform.components.find((x) => x.id === (S.selected || 'bms'));
  if (!c) return;
  const link = S.platform.links.find((l) => l.b === c.id && l.a !== 'tester');
  const dtcs = (S.snap?.dtcs || []).filter((d) => d.ecu === c.id);
  const params = S.be ? S.be.params().filter((p) => p.ecu === c.id) : [];
  $('#insp').replaceChildren(
    h('h2', { text: c.name }),
    h('div', { class: 'note', text: c.role }),
    h('div', { class: 'kv' },
      h('span', { text: 'DoIP logical address' }), h('span', { class: 'mono', text: '0x' + c.la.toString(16).toUpperCase().padStart(4, '0') }),
      h('span', { text: 'IP address' }), h('span', { class: 'mono', text: c.ip || 'CAN-FD only' }),
      h('span', { text: 'Uplink' }), h('span', { text: link ? `${link.phy} to ${ECU_NAME[link.a] || link.a} (${link.sec})` : 'Backbone root' }),
      h('span', { text: 'Calibration' }), h('span', { text: params.length ? params.map((p) => p.name).join(', ') : 'none' }),
      h('span', { text: 'DTCs' }), h('span', { class: dtcs.some((d) => d.active) ? 'bad' : '', text: dtcs.length ? dtcs.map((d) => `${d.code} ${d.active ? 'active' : 'stored'}`).join(', ') : 'none' })));
}
