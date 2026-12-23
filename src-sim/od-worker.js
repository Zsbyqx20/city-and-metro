// Copied into each OD worker; only standard worker globals are used.
function odKernelWorker(module) {
  const e = new WebAssembly.Instance(module, {}).exports;
  const BASIS_KEYS = ['odStart', 'odDest', 't0', 't1', 't2', 't3', 't4', 't5', 'hostZ', 'nx', 'ny', 'blocks', 'pkO', 'pkR', 'ckR'];
  const OUT_MAP = {
    carDem: 50, hasCar: 51, S: 52, pT: 53, pM: 54, zTrips: 55, zMetro: 56, zAccess: 57, zCW: 58, zCT: 59,
    desTot: 60, desMetro: 61, zDest: 62, zDestM: 63, fIn: 64, fInM: 65, fOut: 66, fOutM: 67, fP: 68, fPM: 69,
    DS: 70, zBgR: 71, zBgF: 72, bgDS: 73, bgS: 74,
  };
  const f64Tmp = new Float64Array(1);
  const i32Tmp = new Int32Array(f64Tmp.buffer);
  let basisId = 0, accId = -1, nSkim = 0, kmPerCell = 0.25, Z = 0, F = 0;

  function flattenAcc(acc) {
    if (!acc) return null;
    const nz = acc.zCov.length, zl = acc.zl;
    const zlStart = new Int32Array(nz + 1);
    let tot = 0;
    for (let i = 0; i < nz; i++) { const L = zl[i]; if (L) tot += L.length; zlStart[i + 1] = tot; }
    const zlS = new Int32Array(tot), zlW = new Float32Array(tot), zlP = new Float32Array(tot);
    let w = 0;
    for (let i = 0; i < nz; i++) {
      const L = zl[i];
      if (!L) continue;
      for (let q = 0; q < L.length; q++) {
        const a = L[q];
        zlS[w] = a.s; zlW[w] = a.w; zlP[w] = a.p == null ? 1 : a.p; w++;
      }
    }
    return { zCov: acc.zCov, zlStart, zlS, zlW, zlP, zFeedS: acc.zFeedS || null, zFeedD: acc.zFeedD || null };
  }

  return {
    flattenAcc,
    setBasis(id, data, skLen) {
      Z = data.Z; F = data.NZ - Z; kmPerCell = data.kmPerCell; nSkim = skLen;
      const nOd = data.odDest.length;
      const nCk = Math.max(nOd, data.ckR ? data.ckR.reduce((m, v) => (v >= m ? v + 1 : m), nOd) : nOd);
      if (!e.init_basis(Z, data.NZ, data.B, nOd, nSkim, nCk)) throw Error('OD kernel basis');
      const buf = e.memory.buffer;
      for (let i = 0; i < BASIS_KEYS.length; i++) {
        const src = data[BASIS_KEYS[i]];
        if (src && src.length) new src.constructor(buf, e.ptr(i), src.length).set(src);
      }
      basisId = id;
      accId = -1;
    },
    solve(id, curAccId, flatAcc, input, outputSpec, chLen, work) {
      if (id !== basisId || (input.skT && input.skT.length !== nSkim)) return null;
      if (curAccId !== accId) {
        if (!flatAcc) {
          if (!e.set_acc(0, 0, 0, 0)) throw Error('OD kernel acc');
        } else {
          const hasFeed = !!(flatAcc.zFeedS && flatAcc.zFeedD && flatAcc.zFeedS.length === Z);
          if (!e.set_acc(1, flatAcc.zCov.length, flatAcc.zlS.length, hasFeed ? 1 : 0)) throw Error('OD kernel acc');
          const buf = e.memory.buffer;
          if (flatAcc.zCov.length) new Float32Array(buf, e.ptr(15), flatAcc.zCov.length).set(flatAcc.zCov);
          new Int32Array(buf, e.ptr(16), flatAcc.zlStart.length).set(flatAcc.zlStart);
          if (flatAcc.zlS.length) {
            new Int32Array(buf, e.ptr(17), flatAcc.zlS.length).set(flatAcc.zlS);
            new Float32Array(buf, e.ptr(18), flatAcc.zlW.length).set(flatAcc.zlW);
            new Float32Array(buf, e.ptr(19), flatAcc.zlP.length).set(flatAcc.zlP);
          }
          if (hasFeed) {
            new Int32Array(buf, e.ptr(20), Z).set(flatAcc.zFeedS);
            new Float32Array(buf, e.ptr(21), Z).set(flatAcc.zFeedD);
          }
        }
        accId = curAccId;
      }
      const N = input.N || 0, bgNB = input.bgNB || 0, fareTab = input.fareTab;
      if (!e.set_dynamic_sizes(N, bgNB, fareTab.length, chLen || 0)) throw Error('OD kernel dyn');
      const buf = e.memory.buffer;
      new Float64Array(buf, e.ptr(22), 6).set(input.co);
      new Float64Array(buf, e.ptr(23), 6).set(input.cr);
      const pf = new Float64Array(buf, e.ptr(24), 38);
      const HF = input.hubFeed, FD = input.feeder;
      pf[0] = kmPerCell; pf[1] = input.cpk; pf[2] = input.park; pf[3] = input.vot;
      pf[4] = input.carAccess; pf[5] = input.walkW; pf[6] = input.occ; pf[7] = input.theta;
      pf[8] = input.fareFlat; pf[9] = input.fareKm0; pf[10] = input.fareStep; pf[11] = input.fareInc; pf[12] = input.fareCap;
      pf[13] = input.bgShare || 0; pf[14] = input.bgSpeed || 1; pf[15] = input.bgWait || 0; pf[16] = input.bgFare || 0;
      pf[17] = input.roadKeep || 0; pf[18] = input.bgRoad != null ? input.bgRoad : -1; pf[19] = input.bgSlow || 1;
      pf[20] = input.stTheta || 0.2; pf[21] = input.stGap || 12;
      pf[22] = input.perMin; pf[23] = input.capSh; pf[24] = input.capLz;
      pf[25] = input.habAsc || 0; pf[26] = input.habLite || 0; pf[27] = input.hubAsc || 0; pf[28] = input.bgMax || 0;
      pf[29] = HF ? HF.km : 0; pf[30] = HF ? HF.k : 0; pf[31] = HF ? HF.min : 0;
      pf[32] = input.mAsc || 0; pf[33] = input.service == null ? 1 : input.service;
      pf[34] = FD ? FD.km : 0; pf[35] = FD ? FD.k : 0; pf[36] = FD ? FD.min : 0; pf[37] = FD ? FD.perKm : 0;
      const pi = new Int32Array(buf, e.ptr(25), 16);
      pi[0] = input.facW ? 1 : 0;
      pi[1] = input.odOk ? 1 : 0;
      pi[2] = input.accOk ? 1 : 0;
      pi[3] = input.predMode ? 1 : 0;
      pi[4] = input.habit && input.habit.length === Z ? 1 : 0;
      pi[5] = HF ? 1 : 0;
      pi[8] = FD ? 1 : 0;
      f64Tmp[0] = HF ? HF.perKm : 0;
      pi[6] = i32Tmp[0]; pi[7] = i32Tmp[1];
      new Float64Array(buf, e.ptr(26), fareTab.length).set(fareTab);
      if (nSkim) {
        new Float32Array(buf, e.ptr(27), nSkim).set(input.skT);
        new Float32Array(buf, e.ptr(28), nSkim).set(input.skK);
      }
      new Float32Array(buf, e.ptr(29), Z).set(input.zJ);
      if (F && input.facWe && input.facWe.length) new Float32Array(buf, e.ptr(30), F).set(input.facWe);
      if (pi[4]) new Float32Array(buf, e.ptr(31), Z).set(input.habit);
      if (F && input.hubEligible && input.hubEligible.length) new Uint8Array(buf, e.ptr(32), F).set(input.hubEligible);
      if (N > 0 && input.gtS) {
        const nn = N * N;
        new Float32Array(buf, e.ptr(33), nn).set(input.gtS);
        new Float32Array(buf, e.ptr(34), nn).set(input.tmS);
        new Float32Array(buf, e.ptr(35), nn).set(input.kmS);
      }
      if (bgNB > 0) {
        const bn = bgNB * bgNB;
        new Float32Array(buf, e.ptr(36), bn).set(input.bgG);
        new Float32Array(buf, e.ptr(37), bn).set(input.bgA);
        new Float32Array(buf, e.ptr(38), bn).set(input.bgF);
        new Float32Array(buf, e.ptr(39), bn).set(input.bgKM);
        new Int32Array(buf, e.ptr(40), Z * 3).set(input.bgZs);
        new Float32Array(buf, e.ptr(41), Z * 3).set(input.bgZg);
        new Float32Array(buf, e.ptr(42), Z * 3).set(input.bgZt);
      }
      if (!e.solve()) throw Error('OD kernel solve');
      const outBuf = e.memory.buffer, out = {}, transfer = [];
      for (const spec of outputSpec) {
        const key = spec[0];
        if (!spec[1]) { out[key] = null; continue; }
        const len = spec[2], pid = OUT_MAP[key];
        let a = work[key];
        if (!a || a.constructor.name !== spec[1] || a.length !== len) a = new globalThis[spec[1]](len);
        if (len > 0) a.set(new a.constructor(outBuf, e.ptr(pid), len));
        out[key] = a; transfer.push(a.buffer);
      }
      return { out, transfer };
    },
  };
}
