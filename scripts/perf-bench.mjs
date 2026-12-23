#!/usr/bin/env node
// 性能基准：固定场景测量启动、进图、月结/快进、建设预测、2D/3D 渲染与静止功耗。
// 用法：node scripts/perf-bench.mjs --help
// 结果默认写入 perf-results/bench-latest.json（已 gitignore）；可使用 --out 或 --no-save 调整。
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { spawn, execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const DEFAULT_OUT = 'perf-results/bench-latest.json';
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

function parseArgs(argv) {
  const opts = {
    maps: ['gz'], months: [1, 12], lines: 4, width: 1440, height: 900, dpr: 1,
    dist: false, software: process.env.CM_SWIFTSHADER === '1', render: true, out: DEFAULT_OUT, browser: null, timeout: 600,
  };
  for (let i = 0; i < argv.length; i++) {
    const raw = argv[i], eq = raw.indexOf('=');
    const key = eq >= 0 ? raw.slice(0, eq) : raw, inline = eq >= 0 ? raw.slice(eq + 1) : undefined;
    const value = () => {
      if (inline !== undefined) return inline;
      if (++i >= argv.length) throw Error('Missing value for ' + key);
      return argv[i];
    };
    switch (key) {
      case '-h': case '--help': opts.help = true; break;
      case '--maps': opts.maps = value().split(',').map(s => s.trim()).filter(Boolean); break;
      case '--months': opts.months = value().split(',').map(v => Number(v)).filter(v => Number.isInteger(v) && v > 0); break;
      case '--lines': opts.lines = Math.max(0, Number(value()) || 0); break;
      case '--width': opts.width = Number(value()) || opts.width; break;
      case '--height': opts.height = Number(value()) || opts.height; break;
      case '--dpr': opts.dpr = Number(value()) || 1; break;
      case '--out': opts.out = value(); break;
      case '--no-save': opts.out = null; break;
      case '--browser': opts.browser = value(); break;
      case '--dist': opts.dist = true; break;
      case '--gpu': opts.software = false; break;
      case '--swiftshader': opts.software = true; break;
      case '--no-render': opts.render = false; break;
      case '--timeout': opts.timeout = Math.max(10, Number(value()) || opts.timeout); break;
      default: throw Error('Unknown option: ' + raw);
    }
  }
  if (!opts.help && (!opts.maps.length || !opts.months.length)) throw Error('--maps and --months must not be empty');
  return opts;
}

function usage() {
  return [
    'Usage: node scripts/perf-bench.mjs [options]',
    '',
    '  --maps gz,tk,ld,pa   maps to measure (default: gz)',
    '  --months 1,12        fast-forward steps, in months (default: 1 then 12)',
    '  --lines 4            fixture lines built before simulation (default: 4)',
    '  --width 1440 --height 900 --dpr 1',
    '  --browser PATH       Chromium executable (or CM_BROWSER env)',
    '  --dist               measure the built dist/ directory instead of source',
    '  --swiftshader        force SwiftShader software rendering (default uses host GPU)',
    '  --no-render          skip 2D/3D drag and idle rendering measurements',
    '  --out PATH           write JSON here (default: perf-results/bench-latest.json)',
    '  --no-save            print summary only, do not write JSON',
    '  --timeout 600        per-scenario timeout in seconds',
    '',
    'Startup is measured once per browser launch; each map gets a fresh page load.',
    'The default path uses the host GPU for representative numbers; pass --swiftshader for repeatable software rendering.',
  ].join('\n');
}

async function findBrowser(explicit) {
  const candidates = [explicit, process.env.CM_BROWSER];
  candidates.push(
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
    '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    'C:/Program Files/Google/Chrome/Application/chrome.exe',
    'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
  );
  const cacheRoots = [
    process.env.PLAYWRIGHT_BROWSERS_PATH,
    process.platform === 'darwin' && path.join(os.homedir(), 'Library/Caches/ms-playwright'),
    path.join(os.homedir(), '.cache/ms-playwright'),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'ms-playwright'),
  ].filter(Boolean);
  const rels = process.platform === 'darwin'
    ? ['chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing',
      'chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing',
      'chrome-mac/Chromium.app/Contents/MacOS/Chromium']
    : process.platform === 'win32'
      ? ['chrome-win/chrome.exe']
      : ['chrome-linux/chrome', 'chrome-linux64/chrome'];
  for (const root of cacheRoots) {
    let entries;
    try { entries = await fs.readdir(root); } catch { continue; }
    const dirs = entries.filter(n => /^chromium-\d+$/.test(n)).sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]));
    for (const dir of dirs) for (const rel of rels) candidates.push(path.join(root, dir, rel));
  }
  for (const file of candidates.filter(Boolean)) {
    try { await fs.access(file); return file; } catch { /* try next candidate */ }
  }
  throw Error('No Chromium browser found. Set CM_BROWSER or pass --browser PATH.');
}

async function startServer(root) {
  const types = {
    '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8',
    '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8', '.txt': 'text/plain; charset=utf-8',
    '.png': 'image/png', '.webp': 'image/webp', '.svg': 'image/svg+xml', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg',
    '.ico': 'image/x-icon', '.bin': 'application/octet-stream', '.wasm': 'application/wasm',
  };
  const server = http.createServer(async (req, res) => {
    try {
      if (req.method !== 'GET' && req.method !== 'HEAD') { res.writeHead(405); res.end(); return; }
      const u = new URL(req.url || '/', 'http://127.0.0.1');
      let rel = decodeURIComponent(u.pathname);
      if (rel === '/') rel = '/index.html';
      const file = path.resolve(root, '.' + rel);
      if (file !== root && !file.startsWith(root + path.sep)) { res.writeHead(403); res.end(); return; }
      const info = await fs.stat(file);
      if (!info.isFile()) { res.writeHead(404); res.end(); return; }
      const headers = { 'Content-Type': types[path.extname(file).toLowerCase()] || 'application/octet-stream', 'Content-Length': info.size, 'Cache-Control': 'no-store' };
      if (req.method === 'HEAD') { res.writeHead(200, headers); res.end(); return; }
      res.writeHead(200, headers);
      res.end(await fs.readFile(file));
    } catch { res.writeHead(404); res.end(); }
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  return { server, url: 'http://127.0.0.1:' + server.address().port + '/' };
}

async function launchBrowser(browserPath, profileDir, opts) {
  const flags = [
    '--remote-debugging-port=0', '--user-data-dir=' + profileDir, '--no-first-run', '--no-default-browser-check',
    '--disable-extensions', '--disable-sync', '--disable-dev-shm-usage', '--mute-audio', '--hide-scrollbars',
    '--disable-background-timer-throttling', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding',
    '--window-size=' + opts.width + ',' + opts.height,
  ];
  if (process.env.CM_HEADFUL !== '1') flags.push('--headless=new');
  if (opts.software) flags.push('--use-angle=swiftshader', '--enable-unsafe-swiftshader');
  const child = spawn(browserPath, flags, { stdio: 'ignore', windowsHide: true });
  let port = 0;
  for (let i = 0; i < 200 && !port; i++) {
    try { port = Number((await fs.readFile(path.join(profileDir, 'DevToolsActivePort'), 'utf8')).split('\n')[0]); } catch { await delay(100); }
  }
  if (!port) { child.kill(); throw Error('Browser did not expose a DevTools port'); }
  const target = await (await fetch('http://127.0.0.1:' + port + '/json/new?about:blank', { method: 'PUT' })).json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let seq = 0;
  const waiting = new Map(), errors = [];
  ws.onclose = () => { for (const w of waiting.values()) { clearTimeout(w.timer); w.reject(Error('Browser closed')); } waiting.clear(); };
  ws.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.id) {
      const w = waiting.get(m.id);
      if (w) { clearTimeout(w.timer); waiting.delete(m.id); m.error ? w.reject(Error(JSON.stringify(m.error))) : w.resolve(m.result); }
    } else if (m.method === 'Runtime.exceptionThrown') {
      errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
    } else if (m.method === 'Runtime.consoleAPICalled' && m.params.type === 'error') {
      errors.push(m.params.args.map(a => a.description || a.value).join(' '));
    }
  };
  const send = (method, params = {}, timeoutMs = 60000) => new Promise((resolve, reject) => {
    const id = ++seq, timer = setTimeout(() => { waiting.delete(id); reject(Error('CDP timeout: ' + method)); }, timeoutMs);
    waiting.set(id, { resolve, reject, timer });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const close = async () => {
    try { await Promise.race([send('Browser.close', {}, 2000), delay(1500)]); } catch { /* already closed */ }
    try { ws.close(); } catch { /* ignore */ }
    child.kill();
  };
  return { child, ws, send, errors, close };
}

const STARTUP_SCRIPT = `(() => {
  const b = window.__bench = { startMenuAt: null, bootGoneAt: null };
  const tick = () => {
    if (b.startMenuAt == null && document.querySelector('.start-menu')) b.startMenuAt = performance.now();
    if (b.bootGoneAt == null && !document.getElementById('boot')) b.bootGoneAt = performance.now();
    if (b.startMenuAt == null || b.bootGoneAt == null) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
})();`;

const INSTRUMENT_SCRIPT = `(() => {
  CM.Settings.set('sound', false); CM.Settings.set('autosave', false);
  CM.PerfLog.enabled = false; CM.PerfLog.entries.length = 0;
  window.__benchLT = [];
  try {
    if (window.__benchLTObs) window.__benchLTObs.disconnect();
    window.__benchLTObs = new PerformanceObserver(list => { for (const e of list.getEntries()) window.__benchLT.push({ start: e.startTime, dur: e.duration }); });
    window.__benchLTObs.observe({ entryTypes: ['longtask'] });
  } catch (e) { /* longtask observer unavailable */ }
  window.__benchLongStats = () => {
    let total = 0, max = 0; for (const e of window.__benchLT) { total += e.dur; if (e.dur > max) max = e.dur; }
    return { count: window.__benchLT.length, totalMs: total, maxMs: max };
  };
  const R = CM.R;
  if (!R.__benchWrapped) {
    R.__benchWrapped = true; R.__benchPaints = [];
    const orig = R.render;
    R.render = function (dt, ui) { const t = performance.now(); const out = orig.call(this, dt, ui); R.__benchPaints.push({ t: t, dur: performance.now() - t }); return out; };
  }
  window.__benchPaintStats = function () {
    const P = R.__benchPaints || [];
    if (!P.length) return { samples: 0 };
    const iv = [], ds = [];
    for (let i = 1; i < P.length; i++) iv.push(P[i].t - P[i - 1].t);
    for (const p of P) ds.push(p.dur);
    const pct = (a, p) => { if (!a.length) return 0; const s = a.slice().sort((x, y) => x - y); return s[Math.min(s.length - 1, Math.ceil(s.length * p) - 1)]; };
    const span = P[P.length - 1].t - P[0].t, sum = a => a.reduce((s, v) => s + v, 0);
    return {
      samples: P.length, spanMs: span, fps: span > 0 ? (P.length - 1) / (span / 1000) : 0,
      intervalMeanMs: iv.length ? sum(iv) / iv.length : 0, intervalP50Ms: pct(iv, 0.5), intervalP95Ms: pct(iv, 0.95), intervalMaxMs: pct(iv, 1),
      renderMeanMs: ds.length ? sum(ds) / ds.length : 0, renderP50Ms: pct(ds, 0.5), renderP95Ms: pct(ds, 0.95), renderMaxMs: pct(ds, 1),
    };
  };
  window.__benchClear = () => { R.__benchPaints.length = 0; window.__benchLT.length = 0; };
  window.__benchLoadMap = function (code, seed, timeoutMs) {
    return new Promise(resolve => {
      const t0 = performance.now(); let done = false;
      const finish = extra => { if (done) return; done = true; clearInterval(poll); clearTimeout(timer); resolve(Object.assign({ ok: true, ms: performance.now() - t0, map: code, clock: CM.game ? [CM.game.clock.y, CM.game.clock.m, CM.game.clock.d] : null, ym: CM.game ? CM.game.ym() : null, view: CM.Settings.get('mapView') }, extra)); };
      const fail = why => { if (done) return; done = true; clearInterval(poll); clearTimeout(timer); resolve({ ok: false, ms: performance.now() - t0, error: why }); };
      const poll = setInterval(() => {
        const g = CM.game;
        if (g && g.settlementError) fail(g.settlementError.message || String(g.settlementError));
        else if (g && g.mapId === code && !CM.isLoading() && !g.pending) finish({ mode: g.mode, stations: g.compiled ? g.compiled.stations.length : 0 });
      }, 20);
      const timer = setTimeout(() => fail('timeout'), timeoutMs || 600000);
      try { if (CM.ui.closeScreen) CM.ui.closeScreen(); if (CM.ui.closePanel) CM.ui.closePanel(true); CM.newGame({ map: code, mode: 'free', seed: seed }); }
      catch (e) { fail(e.message); }
    });
  };
  window.__benchUsed = [];
  window.__benchAddLine = function (commit) {
    const g = CM.game, M = CM.Metro, c = g.city;
    if (!window.__benchCandidates) {
      const W = c.W, H = c.H, cx = W / 2, cy = H / 2, list = [];
      for (let y = 6; y < H - 6; y += 6) for (let x = 6; x < W - 6; x += 6) list.push([x, y, (x - cx) * (x - cx) + (y - cy) * (y - cy)]);
      list.sort((a, b) => a[2] - b[2]); window.__benchCandidates = list;
    }
    const used = window.__benchUsed;
    for (const [x, y] of window.__benchCandidates) {
      let near = false; for (const u of used) if (Math.abs(u[0] - x) < 4 && Math.abs(u[1] - y) < 4) { near = true; break; }
      if (near) continue;
      for (const pts of [[[x, y], [x + 4, y]], [[x, y], [x, y + 4]]]) {
        if (!pts.every(([a, b]) => M.checkSite(c, a, b, 'underground').ok)) continue;
        if (g.draft) g.cancelDraft();
        const res = g.edit(net => {
          const line = M.newLine(net);
          const ids = pts.map(([a, b]) => M.addStation(net, a, b, { size: 'M', type: 'underground' }, c));
          const seg = M.addSegment(net, line, ids[0], ids[1], [], 'underground');
          if (!seg || !seg.id) throw Error(seg && seg.error || 'segment');
          return { line: line, ids: ids, pts: pts };
        });
        if (!res || res.error) { if (g.draft) g.cancelDraft(); continue; }
        if (commit) {
          if (!g.canConfirm().ok) { g.cancelDraft(); continue; }
          const conf = g.confirmDraft();
          if (!conf.ok) { g.cancelDraft(); continue; }
        }
        used.push(pts[0], pts[1]);
        return { ok: true, pts: pts, line: res.line, ids: res.ids };
      }
    }
    return { ok: false, reason: 'no-buildable-site' };
  };
  window.__benchBuildFixture = async function (count) {
    const g = CM.game, t0 = performance.now(); let built = 0, points = [];
    for (let i = 0; i < count; i++) {
      const r = window.__benchAddLine(true);
      if (!r.ok) break;
      built++; points.push(r.pts);
      while (g.pending || g.jumping) await new Promise(res => setTimeout(res, 20));
      if (g.settlementError) break;
    }
    return { built: built, ms: performance.now() - t0, points: points, stations: g.compiled ? g.compiled.stations.length : 0, routes: g.compiled && g.compiled.routes ? g.compiled.routes.length : 0, lines: Object.keys(g.net.lines || {}).length, segments: Object.keys(g.net.segments || {}).length, graph: g.model && g.model.road ? { nN: g.model.road.nN, nA: g.model.road.nA, Z: g.model.Z } : null };
  };
  window.__benchJump = function (months, timeoutMs) {
    return new Promise(resolve => {
      const g = CM.game; CM.PerfLog.entries.length = 0;
      const t0 = performance.now(); let done = false;
      const finish = extra => {
        if (done) return; done = true; clearTimeout(timer); clearInterval(poll); g.off('jumpDone', onDone);
        resolve(Object.assign({ ok: true, months: months, ms: performance.now() - t0, entries: CM.PerfLog.entries.slice() }, extra));
      };
      const onDone = r => finish({ report: r ? { failed: !!r.failed, from: r.from, to: r.to } : null, ym: g.ym() });
      const timer = setTimeout(() => finish({ ok: false, timeout: true, error: g.settlementError ? String(g.settlementError.message || g.settlementError) : null }), timeoutMs || 600000);
      const poll = setInterval(() => {
        if (g.settlementError) finish({ ok: false, error: String(g.settlementError.message || g.settlementError) });
        else if (!g.jumping && !g.pending) finish({ ym: g.ym() });
      }, 250);
      g.on('jumpDone', onDone);
      try { if (!g.startJump(months)) finish({ ok: false, error: 'startJump returned false', ym: g.ym() }); }
      catch (e) { finish({ ok: false, error: e.message }); }
    });
  };
  window.__benchPrediction = function (timeoutMs) {
    return new Promise(resolve => {
      const g = CM.game; CM.PerfLog.entries.length = 0;
      if (g.draft) g.cancelDraft();
      const added = window.__benchAddLine(false);
      if (!added.ok) { resolve({ ok: false, error: added.reason }); return; }
      const t0 = performance.now(); let done = false;
      const finish = extra => {
        if (done) return; done = true; clearInterval(poll); clearTimeout(timer); g.off('prediction', onPred);
        const res = g.draft && g.draft.pred && g.draft.pred.result;
        const out = Object.assign({ ok: true, ms: performance.now() - t0, entries: CM.PerfLog.entries.slice(), lines: res && res.lines ? res.lines.length : null, valid: res ? !!res.valid : null, stable: res ? !!res.stable : null, state: g.draft && g.draft.pred ? g.draft.pred.state : null }, extra);
        if (g.draft) g.cancelDraft();
        resolve(out);
      };
      const onPred = () => {
        const st = g.draft && g.draft.pred ? g.draft.pred.state : null;
        if (st === 'done' || st === 'same') finish();
      };
      const timer = setTimeout(() => finish({ ok: false, timeout: true }), timeoutMs || 600000);
      const poll = setInterval(onPred, 100);
      g.on('prediction', onPred);
      try { g.requestPrediction(); } catch (e) { finish({ ok: false, error: e.message }); }
      onPred();
    });
  };
  return true;
})();`;

async function metricsOf(send) {
  const r = await send('Performance.getMetrics');
  const out = {};
  for (const m of r.metrics) out[m.name] = m.value;
  return out;
}

function metricDelta(a, b) {
  const sec = k => Math.round(((b[k] || 0) - (a[k] || 0)) * 1e6) / 1e3;
  const out = {
    taskMs: sec('TaskDuration'), scriptMs: sec('ScriptDuration'), layoutMs: sec('LayoutDuration'),
    recalcStyleMs: sec('RecalcStyleDuration'), jsHeapMb: Math.round((b.JSHeapUsedSize || 0) / 104857.6) / 10,
    nodes: b.Nodes || 0,
  };
  return out;
}

const round = (v, digits = 2) => {
  const p = Math.pow(10, digits);
  return typeof v === 'number' && Number.isFinite(v) ? Math.round(v * p) / p : v;
};

function summarizeMap(m) {
  const jumps = (m.jumps || []).map(j => (j.months + 'mo:' + (j.ok ? Math.round(j.ms) + 'ms' : 'FAIL'))).join(' ');
  const r2 = m.render && m.render['2d'];
  const pan = r2 && r2.pan && r2.pan.samples ? (round(r2.pan.fps, 1) + 'fps/' + round(r2.pan.renderMeanMs, 2) + 'ms') : '-';
  const idle = r2 && r2.idle ? r2.idle.paints + 'paints' : '-';
  return [m.map, 'load=' + (m.load.ok ? Math.round(m.load.ms) + 'ms' : 'FAIL'), 'fixture=' + (m.fixture.built || 0) + 'L/' + (m.fixture.routes || 0) + 'R', 'jump[' + jumps + ']', 'predict=' + (m.prediction.ok ? Math.round(m.prediction.ms) + 'ms' : 'skip'), '2Dpan=' + pan, '2Didle=' + idle, 'heap=' + (m.heap ? round(m.heap.jsHeapMb, 1) + 'MB' : '-')].join('  ');
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) { console.log(usage()); return; }
  const serveRoot = opts.dist ? path.resolve(ROOT, 'dist') : ROOT;
  try { await fs.access(path.join(serveRoot, 'index.html')); } catch { throw Error('No index.html under ' + serveRoot + (opts.dist ? ' (run node scripts/build.mjs first)' : '')); }
  const browserPath = await findBrowser(opts.browser);
  const profileDir = await fs.mkdtemp(path.join(os.tmpdir(), 'city-metro-bench-'));
  const { server, url } = await startServer(serveRoot);
  const browser = await launchBrowser(browserPath, path.join(profileDir, 'profile'), opts);
  const result = {
    schema: 1, startedAt: new Date().toISOString(), options: { ...opts, out: opts.out ? path.resolve(opts.out) : null },
    environment: {
      node: process.version, platform: process.platform, arch: process.arch, osRelease: os.release(),
      cpu: (os.cpus()[0] || {}).model || null, cores: os.cpus().length, totalMemoryMb: Math.round(os.totalmem() / 1048576),
      browser: browserPath, headless: process.env.CM_HEADFUL !== '1', software: opts.software,
      viewport: [opts.width, opts.height], dpr: opts.dpr,
      git: (() => { try { return { commit: execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: ROOT, encoding: 'utf8' }).trim(), dirty: !!execFileSync('git', ['status', '--porcelain'], { cwd: ROOT, encoding: 'utf8' }).trim() }; } catch { return null; } })(),
    },
    maps: [], errors: [],
  };
  const send = browser.send;
  const evaluate = async (expression, timeoutMs = 60000) => {
    const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }, timeoutMs);
    if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result ? r.result.value : undefined;
  };
  const until = async (expression, timeoutMs = 120000, interval = 50) => {
    const deadline = Date.now() + timeoutMs; let last;
    while (Date.now() < deadline) {
      try { if (await evaluate(expression)) return true; } catch (e) { last = e; }
      await delay(interval);
    }
    throw Error('Wait failed: ' + expression + (last ? ' (' + last.message + ')' : ''));
  };
  const scenarioTimeout = opts.timeout * 1000 + 30000;
  try {
    await send('Runtime.enable'); await send('Page.enable'); await send('Network.enable'); await send('Performance.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', { source: STARTUP_SCRIPT });
    await send('Network.setCacheDisabled', { cacheDisabled: true });
    await send('Emulation.setDeviceMetricsOverride', { width: opts.width, height: opts.height, deviceScaleFactor: opts.dpr, mobile: false });
    let browserInfo;
    try { browserInfo = await send('Browser.getVersion'); result.environment.browserVersion = browserInfo.product; result.environment.userAgent = browserInfo.userAgent; } catch { /* optional */ }

    for (let mapIndex = 0; mapIndex < opts.maps.length; mapIndex++) {
      const mapCode = opts.maps[mapIndex];
      await send('Page.navigate', { url });
      await until("document.readyState === 'complete' && !!window.CM?.ui && !!document.querySelector('.start-menu') && !document.getElementById('boot') && !!window.__bench && window.__bench.startMenuAt != null && window.__bench.bootGoneAt != null", scenarioTimeout);
      if (mapIndex === 0) {
        const startupMetrics = await metricsOf(send);
        const startup = await evaluate(`(() => {
          const nav = performance.getEntriesByType('navigation')[0] || {};
          const paint = performance.getEntriesByType('paint') || [];
          const fcp = paint.find(p => p.name === 'first-contentful-paint');
          const res = performance.getEntriesByType('resource') || [];
          let scriptBytes = 0, encoded = 0, transfer = 0, scriptCount = 0;
          const top = [];
          for (const r of res) {
            const name = r.name || '', decoded = r.decodedBodySize || 0, enc = r.encodedBodySize || 0, xfer = r.transferSize || 0;
            encoded += enc; transfer += xfer;
            if (/\\.js(?:\\?|$)/.test(name)) { scriptCount++; scriptBytes += decoded; }
            top.push({ path: name.replace(location.origin, ''), decoded: decoded, transfer: xfer });
          }
          top.sort((a, b) => b.decoded - a.decoded);
          return {
            domContentLoadedMs: nav.domContentLoadedEventEnd || null, loadMs: nav.loadEventEnd || null, responseEndMs: nav.responseEnd || null,
            fcpMs: fcp ? fcp.startTime : null, startMenuMs: window.__bench.startMenuAt, bootGoneMs: window.__bench.bootGoneAt,
            resources: { count: res.length, scriptCount: scriptCount, scriptDecodedBytes: scriptBytes, encodedBytes: encoded, transferBytes: transfer, top: top.slice(0, 8) },
            heapMb: Math.round((performance.memory && performance.memory.usedJSHeapSize || 0) / 104857.6) / 10,
          };
        })()`);
        startup.cdpHeapMb = Math.round((startupMetrics.JSHeapUsedSize || 0) / 104857.6) / 10;
        result.startup = startup;
      }
      await evaluate(INSTRUMENT_SCRIPT);
      const mapResult = { map: mapCode, load: null, fixture: null, jumps: [], prediction: null, render: {}, heap: null };

      // 进图
      const m0 = await metricsOf(send), t0 = Date.now();
      const load = await evaluate('window.__benchLoadMap(' + JSON.stringify(mapCode) + ',19900101,' + scenarioTimeout + ')', scenarioTimeout);
      const m1 = await metricsOf(send);
      mapResult.load = { ...load, wallMs: Date.now() - t0, cpu: metricDelta(m0, m1) };
      if (!load.ok) { mapResult.error = load.error || 'load failed'; result.maps.push(mapResult); console.log(summarizeMap(mapResult)); continue; }
      await evaluate("CM.ui.closeScreen(); CM.ui.closePanel(true); CM.game.setSpeed(0); CM.ui.toasts.replaceChildren(); CM.ui.clearCelebrations(); CM.tools.setTool('select'); CM.Settings.set('mapView','2d'); CM.ui.applyMapView(); true");
      await until('CM.R.cam.view===0 && CM.R.cam.t===CM.R.cam.view', 8000).catch(() => {});
      await delay(300);

      // 固定线路夹具
      const fx = await evaluate('window.__benchBuildFixture(' + opts.lines + ')', scenarioTimeout);
      mapResult.fixture = fx;
      await until('!CM.game.pending && !CM.game.jumping', scenarioTimeout, 30);
      mapResult.heapAfterFixture = metricDelta(m0, await metricsOf(send));

      // 快进 / 月结
      for (const months of opts.months) {
        await until('!CM.game.pending && !CM.game.jumping && !CM.game.model.refreshing', scenarioTimeout, 30);
        const a = await metricsOf(send), start = Date.now();
        const jump = await evaluate('window.__benchJump(' + months + ',' + scenarioTimeout + ')', scenarioTimeout);
        const b = await metricsOf(send);
        mapResult.jumps.push({ ...jump, wallMs: Date.now() - start, cpu: metricDelta(a, b) });
      }

      // 建设预测（草案加一条线但不确认）
      await until('!CM.game.pending && !CM.game.jumping && !CM.game.model.refreshing && (CM.game.model.trafficReady ? CM.game.model.trafficReady() : true)', scenarioTimeout, 50);
      const pa = await metricsOf(send), pstart = Date.now();
      const prediction = await evaluate('window.__benchPrediction(' + scenarioTimeout + ')', scenarioTimeout);
      const pb = await metricsOf(send);
      mapResult.prediction = { ...prediction, wallMs: Date.now() - pstart, cpu: metricDelta(pa, pb) };
      await until('!CM.game.pending && !CM.game.jumping', scenarioTimeout, 30);

      // 渲染与静止功耗
      if (opts.render) {
        const measureMode = async mode => {
          const out = { available: false };
          if (mode === '3d') {
            await evaluate("CM.Settings.set('mapView','3d'); CM.ui.applyMapView(); true");
            try {
              await until('CM.R.cam.view===1 && CM.R.is3D() && !CM.R.scenePaused && CM.R.v3 && CM.R.v3.shown', 15000, 100);
              out.available = true;
            } catch {
              out.reason = await evaluate("document.querySelector('.scene-error')?.innerText || (CM.R.scenePaused ? 'scene paused' : '3D not ready')").catch(() => '3D not ready');
              return out;
            }
          } else {
            await evaluate("CM.Settings.set('mapView','2d'); CM.ui.applyMapView(); true");
            await until('CM.R.cam.view===0 && CM.R.cam.t===CM.R.cam.view', 8000).catch(() => {});
            out.available = true;
          }
          await evaluate(`(() => {
            CM.game.setSpeed(0); CM.ui.closePanel(true); CM.ui.closeScreen(); CM.ui.toasts.replaceChildren(); CM.ui.clearCelebrations(); CM.tools.setTool('select');
            const R = CM.R, c = R.cam, s = CM.game.compiled && CM.game.compiled.stations && CM.game.compiled.stations[0];
            c.cx = s ? s.x : CM.CFG.W / 2; c.cy = s ? s.y : CM.CFG.H / 2; c.zoom = c.tz = 40; c.anchor = null; c.fly = null;
            R.clampCam(); R.computeTransform();
            return true;
          })()`);
          await delay(1500);
          const renderSettings = await evaluate("({fpsCap:CM.Settings.get('fpsCap'),dprCap:CM.Settings.get('dprCap'),resolution:CM.Settings.get('resolution'),mapView:CM.Settings.get('mapView'),dpr:CM.R.dpr,canvas:[CM.R.cv.width,CM.R.cv.height]})");
          const camBefore = await evaluate('({cx:CM.R.cam.cx,cy:CM.R.cam.cy,zoom:CM.R.cam.zoom})');
          await evaluate('window.__benchClear(); true');
          const pt = await evaluate(`(() => {
            const c = CM.R.cv, r = c.getBoundingClientRect();
            for (const p of [[0.5,0.55],[0.5,0.5],[0.4,0.6],[0.6,0.5],[0.5,0.7]]) {
              const x = r.left + r.width * p[0], y = r.top + r.height * p[1];
              if (document.elementFromPoint(x, y) === c) return { x: x, y: y };
            }
            return null;
          })()`);
          if (!pt) { out.reason = 'no visible map point'; return out; }
          const steps = 90, spanMs = 1800;
          await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: pt.x, y: pt.y, button: 'left', buttons: 1, clickCount: 1 });
          for (let i = 1; i <= steps; i++) {
            const k = i / steps, dx = Math.round(150 * Math.sin(k * Math.PI * 2) + 80 * k), dy = Math.round(70 * Math.sin(k * Math.PI * 4) + 40 * k);
            await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: pt.x + dx, y: pt.y + dy, button: 'left', buttons: 1 });
            await delay(spanMs / steps);
          }
          await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: pt.x, y: pt.y, button: 'left', buttons: 0, clickCount: 1 });
          await delay(120);
          const pan = await evaluate('window.__benchPaintStats()');
          const long = await evaluate('window.__benchLongStats()');
          const camAfter = await evaluate('({cx:CM.R.cam.cx,cy:CM.R.cam.cy,zoom:CM.R.cam.zoom})');
          out.settings = renderSettings;
          out.pan = { ...pan, longTasks: long, cameraBefore: camBefore, cameraAfter: camAfter, moved: Math.hypot(camAfter.cx - camBefore.cx, camAfter.cy - camBefore.cy) > 0.01 || Math.abs(camAfter.zoom - camBefore.zoom) > 0.01 };

          // 静止：关闭输入和动画后等待脏帧清空，再观察 2 秒
          await evaluate('window.__benchClear(); CM.game.setSpeed(0); CM.ui.closePanel(true); CM.ui.closeScreen(); true');
          await delay(1200);
          const before = await evaluate('({frame:CM.R.frame, paints:CM.R.__benchPaints.length, now:performance.now(), dirty:CM.R.dirtyFrames||0})');
          await delay(2000);
          const after = await evaluate('({frame:CM.R.frame, paints:CM.R.__benchPaints.length, now:performance.now(), long:window.__benchLongStats()})');
          const sec = (after.now - before.now) / 1000;
          out.idle = { seconds: sec, paints: after.frame - before.frame, paintsPerSec: sec > 0 ? (after.frame - before.frame) / sec : 0, longTasks: after.long, dirtyFramesAtStart: before.dirty };
          return out;
        };
        mapResult.render['2d'] = await measureMode('2d');
        mapResult.render['3d'] = await measureMode('3d');
      }
      const endMetrics = await metricsOf(send);
      mapResult.heap = { jsHeapMb: Math.round((endMetrics.JSHeapUsedSize || 0) / 104857.6) / 10, nodes: endMetrics.Nodes || 0, documents: endMetrics.Documents || 0 };
      result.maps.push(mapResult);
      console.log(summarizeMap(mapResult));
    }
    if (browser.errors.length) result.errors = [...new Set(browser.errors)];
  } catch (error) {
    result.error = error && error.stack || String(error);
    result.errors = [...new Set(browser.errors || [])];
    throw error;
  } finally {
    await browser.close().catch(() => {});
    server.closeAllConnections?.(); await new Promise(resolve => server.close(resolve)).catch(() => {});
    try {
      if (path.dirname(profileDir) === path.resolve(os.tmpdir()) && path.basename(profileDir).startsWith('city-metro-bench-') && !(await fs.lstat(profileDir)).isSymbolicLink()) await fs.rm(profileDir, { recursive: true, force: true, maxRetries: 6, retryDelay: 100 });
    } catch { /* ignore cleanup errors */ }
    if (opts.out) {
      const out = path.resolve(ROOT, opts.out);
      await fs.mkdir(path.dirname(out), { recursive: true });
      await fs.writeFile(out, JSON.stringify(result, null, 2) + '\n');
      console.log('Wrote ' + out);
    }
  }
  if (result.errors.length) throw Error('Page errors during benchmark:\n' + result.errors.slice(0, 5).join('\n'));
  console.log('Done: ' + result.maps.length + ' map(s)');
}

main().catch(error => { console.error(error && error.stack || error); process.exitCode = 1; });
