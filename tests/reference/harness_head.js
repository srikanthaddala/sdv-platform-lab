// Harness stubs for DOM, time and randomness. Not part of the Phase 1 source.
let __rnd = 0.5; Math.random = () => __rnd;
let __now = 0; Date.now = () => __now;
// Component table injected by the Rust test (globalThis.__COMP) so DIDs use the real logical addresses.
const CM = new Proxy({}, { get: (_, k) => (globalThis.__COMP && globalThis.__COMP[k]) || { sn: String(k), n: String(k), la: 0 } });
function drawIds() {}
