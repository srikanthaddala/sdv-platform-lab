// Harness driver. Runs a scenario entirely inside the JS engine and returns sampled states as JSON.
function __run(m, seconds, dt, every, setup) {
  mode = m; S.lp = 0;
  if (setup) (0, eval)(setup);
  const n = Math.round(seconds / dt), out = [];
  for (let i = 1; i <= n; i++) {
    step(dt);
    if (i % every === 0) out.push({
      t: S.t, v: S.v, soc: S.soc, Tcell: S.Tcell, TinvF: S.TinvF, TinvR: S.TinvR, Tcool: S.Tcool,
      I: S.I, V: S.V, P: S.P, tF: S.tF, tR: S.tR, regen: S.regen, bar: S.bar, odo: S.odo, Pchg: S.Pchg,
      socShown: S.socShown, limiter: S.limiter, dtc: dtcs.map(d => d.code + ':' + d.status).join(',')
    });
  }
  return JSON.stringify(out);
}
function __impact(q) { return JSON.stringify(impact(q).map(r => r[2])); }
function __defaults() { return JSON.stringify(DEFQ); }
function __stepN(m, n, dt, setup) { mode = m; S.lp = 0; if (setup) (0, eval)(setup); for (let i = 0; i < n; i++) step(dt); }
function __uds(e, q) { __now = globalThis.__NOW || 0; return JSON.stringify(uds(e, q)); }
function __ids() { return JSON.stringify(ids.map(x => x.msg)); }
