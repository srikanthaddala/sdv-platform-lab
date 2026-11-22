// Harness stubs for DOM and randomness. Not part of the Phase 1 source.
let __rnd = 0.5; Math.random = () => __rnd;
const CM = new Proxy({}, { get: (_, k) => ({ sn: String(k), n: String(k) }) });
function drawIds() {}
