'use strict';
// 本地性能遥测（纯内存，不写文件）：仅在本地开发地址生效，将跳月 / 月结 / 预测各阶段耗时推送到本地 HTTP 日志服务
(function (CM) {
  const URL = 'http://127.0.0.1:43127/log';
  const enabled = typeof fetch === 'function' && typeof location !== 'undefined' &&
    (location.hostname === 'localhost' || location.hostname === '127.0.0.1' || location.protocol === 'file:');
  const entries = [];
  let queue = [], timer = 0, retryAfter = 0;

  function flush() {
    timer = 0;
    if (!enabled || !queue.length) { queue = []; return; }
    const now = Date.now();
    if (now < retryAfter) return;
    const batch = queue;
    queue = [];
    try {
      fetch(URL, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(batch),
        keepalive: true,
      }).catch(function () { retryAfter = Date.now() + 5000; });
    } catch (e) { retryAfter = Date.now() + 5000; }
  }

  function record(kind, data) {
    const entry = Object.assign({ kind: kind, at: Math.round(performance.now()) }, data);
    entries.push(entry);
    if (entries.length > 300) entries.shift();
    if (!enabled) return;
    queue.push(entry);
    if (!timer) timer = setTimeout(flush, 60);
  }

  function newStats() {
    return {
      iters: 0, skimMs: 0, skimN: 0, odMs: 0, odN: 0, loadMs: 0, loadN: 0,
      carMs: 0, carN: 0, carSkip: 0, lsMs: 0,
      odBasisSent: 0, odAccSent: 0,
    };
  }

  function roundObj(o) {
    const out = {};
    for (const k in o) {
      const v = o[k];
      out[k] = typeof v === 'number' && !Number.isInteger(v) ? Math.round(v * 10) / 10 : v;
    }
    return out;
  }

  CM.PerfLog = { enabled: enabled, entries: entries, record: record, newStats: newStats, roundObj: roundObj, flush: flush };
})(window.CM || (window.CM = {}));
