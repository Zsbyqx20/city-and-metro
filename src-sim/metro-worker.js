// Copied into each skim worker; only standard worker globals are used.
function metroKernelWorker(module, net) {
  const e = new WebAssembly.Instance(module, {}).exports;
  const N = net.N, nn = net.nNodes, nE = net.nE;
  let blockCap = Math.max(1, Math.ceil(N / 16) + 1);
  if (!e.init(N, nn, nE, blockCap)) throw Error('Metro kernel init');
  const fixed = [
    net.outStart, net.outEdge, net.inStart, net.inEdge,
    net.eFrom, net.eTo, net.eKm, net.exits,
  ];
  for (let i = 0; i < fixed.length; i++) {
    const src = fixed[i];
    new src.constructor(e.memory.buffer, e.ptr(i), src.length).set(src);
  }
  if (!e.build_graph()) throw Error('Metro kernel graph');

  let buf = null;
  let vSkimCost, vSkimTAct, vLoadCost, vGt, vTm, vKm, vDq, vOrder, vNOrd, vD, vLoad, vStIn, vStOut;
  function refreshViews() {
    buf = e.memory.buffer;
    vSkimCost = new Float32Array(buf, e.ptr(8), nE);
    vSkimTAct = new Float32Array(buf, e.ptr(9), nE);
    vLoadCost = new Float32Array(buf, e.ptr(10), nE);
    vGt = new Float32Array(buf, e.ptr(11), blockCap * N);
    vTm = new Float32Array(buf, e.ptr(12), blockCap * N);
    vKm = new Float32Array(buf, e.ptr(13), blockCap * N);
    vDq = new Uint16Array(buf, e.ptr(14), blockCap * nn);
    vOrder = new Int32Array(buf, e.ptr(15), blockCap * nn);
    vNOrd = new Int32Array(buf, e.ptr(16), blockCap);
    vD = new Float32Array(buf, e.ptr(17), blockCap * N);
    vLoad = new Float32Array(buf, e.ptr(18), nE);
    vStIn = new Float32Array(buf, e.ptr(19), N);
    vStOut = new Float32Array(buf, e.ptr(20), N);
  }
  refreshViews();

  function ensureBlock(rows) {
    if (rows > blockCap) {
      blockCap = rows;
      if (!e.resize_block(blockCap)) throw Error('Metro kernel block capacity');
      refreshViews();
    } else if (buf !== e.memory.buffer) {
      refreshViews();
    }
  }

  return {
    setSkimCosts(cost, tAct) {
      if (buf !== e.memory.buffer) refreshViews();
      vSkimCost.set(cost);
      vSkimTAct.set(tAct);
      if (!e.set_skim_costs()) throw Error('Metro kernel skim costs');
    },
    setLoadCost(cost) {
      if (buf !== e.memory.buffer) refreshViews();
      vLoadCost.set(cost);
      if (!e.set_load_cost()) throw Error('Metro kernel load cost');
    },
    solveSkim(s0, s1, tpen, old) {
      const rows = s1 - s0;
      ensureBlock(rows);
      if (!e.solve_skim(s0, s1, tpen)) throw Error('Metro kernel skim solve');
      if (buf !== e.memory.buffer) refreshViews();
      const fit = old && old.dq && old.dq.length === rows * nn;
      const P16 = nn < 65535 && nE < 65535 ? Uint16Array : Int32Array;
      const dq = fit ? old.dq : new P16(rows * nn);
      const order = fit ? old.order : new P16(rows * nn);
      const nOrd = fit ? old.nOrd : new Int32Array(rows);
      dq.set(vDq.subarray(0, rows * nn));
      order.set(vOrder.subarray(0, rows * nn));
      nOrd.set(vNOrd.subarray(0, rows));
      return {
        gt: vGt.slice(0, rows * N),
        tm: vTm.slice(0, rows * N),
        km: vKm.slice(0, rows * N),
        dq,
        order,
        nOrd,
      };
    },
    solveLoad(s0, s1, D, dq, order, nOrd, th, gap) {
      const rows = s1 - s0;
      ensureBlock(rows);
      vD.set(D, 0);
      vDq.set(dq, 0);
      vOrder.set(order, 0);
      vNOrd.set(nOrd, 0);
      if (!e.solve_load(s0, s1, th, gap)) throw Error('Metro kernel load solve');
      if (buf !== e.memory.buffer) refreshViews();
      return {
        load: vLoad.slice(),
        stIn: vStIn.slice(),
        stOut: vStOut.slice(),
      };
    },
  };
}
