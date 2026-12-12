// Copied into each road worker; only standard worker globals are used.
function roadKernelWorker(module, G) {
  const e = new WebAssembly.Instance(module, {}).exports;
  const fixed = ['outStart', 'outArc', 'csrTo', 'arcFrom', 'start', 'nodes', 'times', 'km', 'comp', 'csrKm'];
  let rowsCap = Math.min(G.Z, Math.max(16, Math.ceil(G.Z / 32)));
  let ntCap = Math.max(256, rowsCap * Math.min(G.Z, 256));
  if (!e.init(G.nN, G.nA, G.Z, G.nodes.length, rowsCap, ntCap)) throw Error('Road kernel capacity');
  for (let i = 0; i < fixed.length; i++) {
    const src = G[fixed[i]];
    new src.constructor(e.memory.buffer, e.ptr(i), src.length).set(src);
  }
  let buf = null, vTime, vOrigins, vTStart, vTDest, vDem, vRowsT, vRowsK, vAux;
  function refreshViews() {
    buf = e.memory.buffer;
    vTime = new Float32Array(buf, e.ptr(10), G.nA);
    vOrigins = new Int32Array(buf, e.ptr(11), rowsCap);
    vTStart = new Int32Array(buf, e.ptr(12), rowsCap + 1);
    vTDest = new Int32Array(buf, e.ptr(13), ntCap);
    vDem = new Float32Array(buf, e.ptr(14), ntCap);
    vRowsT = new Float32Array(buf, e.ptr(15), ntCap);
    vRowsK = new Float32Array(buf, e.ptr(16), ntCap);
    vAux = new Float32Array(buf, e.ptr(17), G.nA);
  }
  refreshViews();
  return {
    setTime(time) {
      if (buf !== e.memory.buffer) refreshViews();
      vTime.set(time);
      if (!e.set_time()) throw Error('Road kernel time');
    },
    solve(m) {
      const n = m.origins.length, nt = m.tDest.length;
      if (n > rowsCap || nt > ntCap) {
        rowsCap = Math.max(rowsCap, n);
        ntCap = Math.max(ntCap, nt);
        if (!e.resize_block(rowsCap, ntCap)) throw Error('Road kernel block capacity');
        refreshViews();
      } else if (buf !== e.memory.buffer) {
        refreshViews();
      }
      vOrigins.set(m.origins);
      vTStart.set(m.tStart);
      vTDest.set(m.tDest);
      vDem.set(m.dem);
      if (!e.solve(n, nt)) throw Error('Road kernel input');
      if (buf !== e.memory.buffer) refreshViews();
      return { rowsT: vRowsT.slice(0, nt), rowsK: vRowsK.slice(0, nt), aux: vAux.slice() };
    },
  };
}
