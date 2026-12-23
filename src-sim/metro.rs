//! Exact Rust/WASM counterpart of sim.js metroTree and metroLoadBlock.
//! Pre-orders CSR adjacency arrays (csr_to, csr_km, csr_cost, csr_tact, csr_from)
//! for cache locality while preserving identical traversal, tie-breaking, and math.
use std::cell::RefCell;

const INF: f64 = 1e30;

#[inline(always)]
fn get<T: Copy>(a: &[T], i: usize) -> T {
    debug_assert!(i < a.len());
    unsafe { *a.get_unchecked(i) }
}

#[inline(always)]
fn set<T>(a: &mut [T], i: usize, v: T) {
    debug_assert!(i < a.len());
    unsafe { *a.get_unchecked_mut(i) = v; }
}

#[inline(always)]
fn js_round_nonneg(v: f64) -> f64 {
    let f = v.floor();
    if v - f >= 0.5 { f + 1.0 } else { f }
}

struct Metro {
    n: usize,
    nn: usize,
    ne: usize,
    block_cap: usize,
    graph_ok: bool,
    skim_cost_ok: bool,
    load_cost_ok: bool,

    // Static graph
    out_start: Vec<i32>,
    out_edge: Vec<i32>,
    in_start: Vec<i32>,
    in_edge: Vec<i32>,
    e_from: Vec<i32>,
    e_to: Vec<i32>,
    e_km: Vec<f32>,
    exits: Vec<i32>,

    // CSR-ordered static & dynamic edge attributes
    csr_to: Vec<i32>,
    csr_km: Vec<f32>,
    csr_from: Vec<i32>,
    skim_cost: Vec<f32>,
    skim_tact: Vec<f32>,
    csr_skim_cost: Vec<f32>,
    csr_skim_tact: Vec<f32>,
    load_cost: Vec<f32>,
    csr_load_cost: Vec<f32>,

    // Per-block I/O
    gt: Vec<f32>,
    tm: Vec<f32>,
    km: Vec<f32>,
    dq: Vec<u16>,
    order: Vec<i32>,
    n_ord: Vec<i32>,
    d_mat: Vec<f32>,
    load: Vec<f32>,
    st_in: Vec<f32>,
    st_out: Vec<f32>,

    // Dijkstra scratch
    dist: Vec<f64>,
    dtm: Vec<f32>,
    dkm: Vec<f32>,
    heap_k: Vec<f64>,
    heap_v: Vec<usize>,

    // Dial load scratch
    pos: Vec<i32>,
    w_node: Vec<f64>,
    w_edge: Vec<f64>,
    x_node: Vec<f64>,
}

impl Metro {
    fn new(n: usize, nn: usize, ne: usize, block_cap: usize) -> Option<Self> {
        let cap = block_cap.max(1);
        let bn = cap.checked_mul(n)?;
        let bnn = cap.checked_mul(nn)?;
        let heap_cap = nn.max(1024);
        Some(Self {
            n,
            nn,
            ne,
            block_cap: cap,
            graph_ok: false,
            skim_cost_ok: false,
            load_cost_ok: false,
            out_start: vec![0; nn + 1],
            out_edge: vec![0; ne],
            in_start: vec![0; nn + 1],
            in_edge: vec![0; ne],
            e_from: vec![0; ne],
            e_to: vec![0; ne],
            e_km: vec![0.0; ne],
            exits: vec![0; n],
            csr_to: vec![0; ne],
            csr_km: vec![0.0; ne],
            csr_from: vec![0; ne],
            skim_cost: vec![0.0; ne],
            skim_tact: vec![0.0; ne],
            csr_skim_cost: vec![0.0; ne],
            csr_skim_tact: vec![0.0; ne],
            load_cost: vec![0.0; ne],
            csr_load_cost: vec![0.0; ne],
            gt: vec![0.0; bn],
            tm: vec![0.0; bn],
            km: vec![0.0; bn],
            dq: vec![0; bnn],
            order: vec![0; bnn],
            n_ord: vec![0; cap],
            d_mat: vec![0.0; bn],
            load: vec![0.0; ne],
            st_in: vec![0.0; n],
            st_out: vec![0.0; n],
            dist: vec![INF; nn],
            dtm: vec![0.0; nn],
            dkm: vec![0.0; nn],
            heap_k: Vec::with_capacity(heap_cap),
            heap_v: Vec::with_capacity(heap_cap),
            pos: vec![-1; nn],
            w_node: vec![0.0; nn],
            w_edge: vec![0.0; ne],
            x_node: vec![0.0; nn],
        })
    }

    fn resize_block(&mut self, block_cap: usize) -> bool {
        let cap = block_cap.max(1);
        if cap <= self.block_cap {
            return true;
        }
        let Some(bn) = cap.checked_mul(self.n) else { return false; };
        let Some(bnn) = cap.checked_mul(self.nn) else { return false; };
        self.block_cap = cap;
        self.gt.resize(bn, 0.0);
        self.tm.resize(bn, 0.0);
        self.km.resize(bn, 0.0);
        self.dq.resize(bnn, 0);
        self.order.resize(bnn, 0);
        self.n_ord.resize(cap, 0);
        self.d_mat.resize(bn, 0.0);
        true
    }

    fn build_graph(&mut self) -> bool {
        self.graph_ok = false;
        self.skim_cost_ok = false;
        self.load_cost_ok = false;
        if self.n > self.nn {
            return false;
        }
        // Validate out_start & out_edge
        if get(&self.out_start, 0) < 0 || get(&self.out_start, self.nn) as usize > self.ne {
            return false;
        }
        for u in 0..self.nn {
            let s = get(&self.out_start, u);
            let e = get(&self.out_start, u + 1);
            if s < 0 || e < s || e as usize > self.ne {
                return false;
            }
        }
        // Validate in_start & in_edge
        if get(&self.in_start, 0) < 0 || get(&self.in_start, self.nn) as usize > self.ne {
            return false;
        }
        for u in 0..self.nn {
            let s = get(&self.in_start, u);
            let e = get(&self.in_start, u + 1);
            if s < 0 || e < s || e as usize > self.ne {
                return false;
            }
        }
        // Validate e_from, e_to
        for e in 0..self.ne {
            let f = get(&self.e_from, e);
            let t = get(&self.e_to, e);
            if f < 0 || f as usize >= self.nn || t < 0 || t as usize >= self.nn {
                return false;
            }
        }
        // Validate exits
        for s in 0..self.n {
            let ex = get(&self.exits, s);
            if ex < 0 || ex as usize >= self.nn {
                return false;
            }
        }
        // Pre-order CSR out attributes
        let out_end = get(&self.out_start, self.nn) as usize;
        for k in 0..out_end {
            let e = get(&self.out_edge, k);
            if e < 0 || e as usize >= self.ne {
                return false;
            }
            let eu = e as usize;
            let to = get(&self.e_to, eu);
            let km = get(&self.e_km, eu);
            set(&mut self.csr_to, k, to);
            set(&mut self.csr_km, k, km);
        }
        // Pre-order CSR in attributes
        let in_end = get(&self.in_start, self.nn) as usize;
        for k in 0..in_end {
            let e = get(&self.in_edge, k);
            if e < 0 || e as usize >= self.ne {
                return false;
            }
            let from = get(&self.e_from, e as usize);
            set(&mut self.csr_from, k, from);
        }
        self.graph_ok = true;
        true
    }

    fn set_skim_costs(&mut self) -> bool {
        if !self.graph_ok {
            return false;
        }
        let out_end = get(&self.out_start, self.nn) as usize;
        for k in 0..out_end {
            let e = get(&self.out_edge, k) as usize;
            let c = get(&self.skim_cost, e);
            let t = get(&self.skim_tact, e);
            set(&mut self.csr_skim_cost, k, c);
            set(&mut self.csr_skim_tact, k, t);
        }
        self.skim_cost_ok = true;
        true
    }

    fn set_load_cost(&mut self) -> bool {
        if !self.graph_ok {
            return false;
        }
        let out_end = get(&self.out_start, self.nn) as usize;
        for k in 0..out_end {
            let e = get(&self.out_edge, k) as usize;
            let c = get(&self.load_cost, e);
            set(&mut self.csr_load_cost, k, c);
        }
        self.load_cost_ok = true;
        true
    }

    #[inline(always)]
    fn heap_push(&mut self, key: f64, val: usize) {
        let mut i = self.heap_k.len();
        self.heap_k.push(key);
        self.heap_v.push(val);
        while i > 0 {
            let p = (i - 1) >> 1;
            let kp = get(&self.heap_k, p);
            if kp <= key {
                break;
            }
            let vp = get(&self.heap_v, p);
            set(&mut self.heap_k, i, kp);
            set(&mut self.heap_v, i, vp);
            i = p;
        }
        set(&mut self.heap_k, i, key);
        set(&mut self.heap_v, i, val);
    }

    #[inline(always)]
    fn heap_pop(&mut self) -> (f64, usize) {
        let rk = get(&self.heap_k, 0);
        let rv = get(&self.heap_v, 0);
        let key = self.heap_k.pop().unwrap();
        let val = self.heap_v.pop().unwrap();
        let n = self.heap_k.len();
        if n > 0 {
            let mut i = 0;
            loop {
                let mut l = (i << 1) + 1;
                if l >= n {
                    break;
                }
                let r = l + 1;
                if r < n && get(&self.heap_k, r) < get(&self.heap_k, l) {
                    l = r;
                }
                let kl = get(&self.heap_k, l);
                if kl >= key {
                    break;
                }
                let vl = get(&self.heap_v, l);
                set(&mut self.heap_k, i, kl);
                set(&mut self.heap_v, i, vl);
                i = l;
            }
            set(&mut self.heap_k, i, key);
            set(&mut self.heap_v, i, val);
        }
        (rk, rv)
    }

    fn solve_skim(&mut self, s0: usize, s1: usize, tpen: f64) -> bool {
        if !self.graph_ok || !self.skim_cost_ok || s0 > s1 || s1 > self.n {
            return false;
        }
        let rows = s1 - s0;
        if rows > self.block_cap {
            return false;
        }
        let n = self.n;
        let nn = self.nn;
        for s in s0..s1 {
            let row = s - s0;
            let pb = row * nn;
            self.dist.fill(INF);
            self.heap_k.clear();
            self.heap_v.clear();
            set(&mut self.dist, s, 0.0);
            set(&mut self.dtm, s, 0.0);
            set(&mut self.dkm, s, 0.0);
            self.heap_push(0.0, s);
            let mut no = 0usize;
            while !self.heap_k.is_empty() {
                let (du, u) = self.heap_pop();
                if du > get(&self.dist, u) {
                    continue;
                }
                set(&mut self.order, pb + no, u as i32);
                no += 1;
                let x = js_round_nonneg(du * 100.0);
                let q = if x > 65535.0 { 65535u16 } else { x as u16 };
                set(&mut self.dq, pb + u, q);
                let k0 = get(&self.out_start, u) as usize;
                let k1 = get(&self.out_start, u + 1) as usize;
                let dtm_u = get(&self.dtm, u) as f64;
                let dkm_u = get(&self.dkm, u) as f64;
                for k in k0..k1 {
                    let v = get(&self.csr_to, k) as usize;
                    let nd = du + (get(&self.csr_skim_cost, k) as f64);
                    if nd < get(&self.dist, v) {
                        set(&mut self.dist, v, nd);
                        set(&mut self.dtm, v, (dtm_u + (get(&self.csr_skim_tact, k) as f64)) as f32);
                        set(&mut self.dkm, v, (dkm_u + (get(&self.csr_km, k) as f64)) as f32);
                        self.heap_push(nd, v);
                    }
                }
            }
            set(&mut self.n_ord, row, no as i32);
            let ob = row * n;
            for t in 0..n {
                let exit = get(&self.exits, t) as usize;
                let de = get(&self.dist, exit);
                let ke = get(&self.dkm, exit);
                if de >= INF || t == s || !(ke > 0.0) {
                    set(&mut self.gt, ob + t, INF as f32);
                    set(&mut self.tm, ob + t, 0.0);
                    set(&mut self.km, ob + t, 0.0);
                } else {
                    set(&mut self.gt, ob + t, (de - tpen) as f32);
                    set(&mut self.tm, ob + t, get(&self.dtm, exit));
                    set(&mut self.km, ob + t, ke);
                }
            }
        }
        true
    }

    fn solve_load(&mut self, s0: usize, s1: usize, th: f64, gap: f64) -> bool {
        if !self.graph_ok || !self.load_cost_ok || s0 > s1 || s1 > self.n {
            return false;
        }
        let rows = s1 - s0;
        if rows > self.block_cap {
            return false;
        }
        let n = self.n;
        let nn = self.nn;
        self.load.fill(0.0);
        self.st_in.fill(0.0);
        self.st_out.fill(0.0);

        for s in s0..s1 {
            let row_idx = s - s0;
            let row = row_idx * n;
            let mut any = false;
            for tt in 0..n {
                let v = get(&self.d_mat, row + tt) as f64;
                if v > 0.0 {
                    let si = (get(&self.st_in, s) as f64) + v;
                    set(&mut self.st_in, s, si as f32);
                    let so = (get(&self.st_out, tt) as f64) + v;
                    set(&mut self.st_out, tt, so as f32);
                    any = true;
                }
            }
            if !any {
                continue;
            }
            let pb = row_idx * nn;
            let no_i = get(&self.n_ord, row_idx);
            if no_i <= 0 || no_i as usize > nn {
                continue;
            }
            let no = no_i as usize;
            for q in 0..no {
                let u = get(&self.order, pb + q) as usize;
                if u >= nn {
                    return false;
                }
                set(&mut self.pos, u, q as i32);
            }
            let root = get(&self.order, pb) as usize;
            set(&mut self.w_node, root, 1.0);
            for q in 0..no {
                let u = get(&self.order, pb + q) as usize;
                let wu = get(&self.w_node, u);
                if !(wu > 0.0) {
                    continue;
                }
                let du = get(&self.dq, pb + u) as i32;
                let k0 = get(&self.out_start, u) as usize;
                let k1 = get(&self.out_start, u + 1) as usize;
                for k in k0..k1 {
                    let v = get(&self.csr_to, k) as usize;
                    if get(&self.pos, v) <= q as i32 {
                        continue;
                    }
                    let c = get(&self.csr_load_cost, k) as f64;
                    if c >= 1e29 {
                        continue;
                    }
                    let g = ((get(&self.dq, pb + v) as i32 - du) as f64) * 0.01 - c;
                    if g < -gap {
                        continue;
                    }
                    let w = if g >= 0.0 { wu } else { wu * (th * g).exp() };
                    let e = get(&self.out_edge, k) as usize;
                    set(&mut self.w_edge, e, w);
                    let wv = get(&self.w_node, v) + w;
                    set(&mut self.w_node, v, wv);
                }
            }
            for tt in 0..n {
                let v = get(&self.d_mat, row + tt) as f64;
                if v > 0.0 {
                    let ex = get(&self.exits, tt) as usize;
                    let xv = get(&self.x_node, ex) + v;
                    set(&mut self.x_node, ex, xv);
                }
            }
            for q in (1..no).rev() {
                let v = get(&self.order, pb + q) as usize;
                let xv = get(&self.x_node, v);
                if !(xv > 0.0) {
                    continue;
                }
                let tot = get(&self.w_node, v);
                if tot > 0.0 {
                    let k0 = get(&self.in_start, v) as usize;
                    let k1 = get(&self.in_start, v + 1) as usize;
                    for k in k0..k1 {
                        let e = get(&self.in_edge, k) as usize;
                        let w = get(&self.w_edge, e);
                        if w > 0.0 {
                            let f = xv * w / tot;
                            let le = (get(&self.load, e) as f64) + f;
                            set(&mut self.load, e, le as f32);
                            let from = get(&self.csr_from, k) as usize;
                            let xf = get(&self.x_node, from) + f;
                            set(&mut self.x_node, from, xf);
                        }
                    }
                }
                set(&mut self.x_node, v, 0.0);
            }
            for q in 0..no {
                let u = get(&self.order, pb + q) as usize;
                set(&mut self.pos, u, -1);
                set(&mut self.w_node, u, 0.0);
                set(&mut self.x_node, u, 0.0);
                let k0 = get(&self.out_start, u) as usize;
                let k1 = get(&self.out_start, u + 1) as usize;
                for k in k0..k1 {
                    let e = get(&self.out_edge, k) as usize;
                    set(&mut self.w_edge, e, 0.0);
                }
            }
        }
        true
    }

    fn ptr(&mut self, id: usize) -> usize {
        match id {
            0 => self.out_start.as_mut_ptr() as usize,
            1 => self.out_edge.as_mut_ptr() as usize,
            2 => self.in_start.as_mut_ptr() as usize,
            3 => self.in_edge.as_mut_ptr() as usize,
            4 => self.e_from.as_mut_ptr() as usize,
            5 => self.e_to.as_mut_ptr() as usize,
            6 => self.e_km.as_mut_ptr() as usize,
            7 => self.exits.as_mut_ptr() as usize,
            8 => self.skim_cost.as_mut_ptr() as usize,
            9 => self.skim_tact.as_mut_ptr() as usize,
            10 => self.load_cost.as_mut_ptr() as usize,
            11 => self.gt.as_mut_ptr() as usize,
            12 => self.tm.as_mut_ptr() as usize,
            13 => self.km.as_mut_ptr() as usize,
            14 => self.dq.as_mut_ptr() as usize,
            15 => self.order.as_mut_ptr() as usize,
            16 => self.n_ord.as_mut_ptr() as usize,
            17 => self.d_mat.as_mut_ptr() as usize,
            18 => self.load.as_mut_ptr() as usize,
            19 => self.st_in.as_mut_ptr() as usize,
            20 => self.st_out.as_mut_ptr() as usize,
            _ => 0,
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<Metro>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn init(n: usize, nn: usize, ne: usize, block_cap: usize) -> i32 {
    if n == 0 || nn == 0 {
        return 0;
    }
    let Some(m) = Metro::new(n, nn, ne, block_cap) else { return 0; };
    STATE.with(|s| *s.borrow_mut() = Some(m));
    1
}

#[no_mangle]
pub extern "C" fn resize_block(block_cap: usize) -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.resize_block(block_cap)),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn build_graph() -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.build_graph()),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn set_skim_costs() -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.set_skim_costs()),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn set_load_cost() -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.set_load_cost()),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn solve_skim(s0: usize, s1: usize, tpen: f64) -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.solve_skim(s0, s1, tpen)),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn solve_load(s0: usize, s1: usize, th: f64, gap: f64) -> i32 {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => i32::from(m.solve_load(s0, s1, th, gap)),
        None => 0,
    })
}

#[no_mangle]
pub extern "C" fn ptr(id: usize) -> usize {
    STATE.with(|s| match s.borrow_mut().as_mut() {
        Some(m) => m.ptr(id),
        None => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skim_and_dial_load_two_parallel_paths() {
        // 3 stations (0, 1, 2), exits at nodes 3, 4, 5.
        // Path A: 0 -> 1 (cost 4, km 2) -> 2 (cost 4, km 2) -> exit 5 (cost 1, km 0) => total 9
        // Path B: 0 -> 2 (cost 10, km 5) -> exit 5 (cost 1, km 0) => total 11 (detour +2 min)
        // Plus exits for 0->3 and 1->4.
        let mut m = Metro::new(3, 6, 6, 3).unwrap();
        // Edges:
        // 0: 0->1, 1: 0->2, 2: 1->2, 3: 0->3, 4: 1->4, 5: 2->5
        m.e_from = vec![0, 0, 1, 0, 1, 2];
        m.e_to = vec![1, 2, 2, 3, 4, 5];
        m.e_km = vec![2.0, 5.0, 2.0, 0.0, 0.0, 0.0];
        m.exits = vec![3, 4, 5];
        m.out_start = vec![0, 3, 5, 6, 6, 6, 6];
        m.out_edge = vec![0, 1, 3, 2, 4, 5];
        m.in_start = vec![0, 0, 1, 3, 4, 5, 6];
        m.in_edge = vec![0, 1, 2, 3, 4, 5];
        assert!(m.build_graph());

        m.skim_cost = vec![4.0, 10.0, 4.0, 1.0, 1.0, 1.0];
        m.skim_tact = vec![3.0, 8.0, 3.0, 0.5, 0.5, 0.5];
        assert!(m.set_skim_costs());
        assert!(m.solve_skim(0, 3, 1.0));

        // Origin 0 -> dest 2: dist[5] = 9.0, minus tpen 1.0 => 8.0; tm = 6.5; km = 4.0
        assert!((m.gt[2] - 8.0).abs() < 1e-6);
        assert!((m.tm[2] - 6.5).abs() < 1e-6);
        assert!((m.km[2] - 4.0).abs() < 1e-6);
        // Origin 0 -> dest 0: INF
        assert!(m.gt[0] >= 1e29);

        // Dial load: 100 trips from 0 to 2, theta = 0.3, gap = 12.0
        m.load_cost = m.skim_cost.clone();
        assert!(m.set_load_cost());
        m.d_mat.fill(0.0);
        m.d_mat[2] = 100.0;
        assert!(m.solve_load(0, 3, 0.3, 12.0));

        // At node 2: edge 2 (1->2, g = 0) weight = 1.0; edge 1 (0->2, g = 8 - 0 - 10 = -2) weight = exp(-0.6)
        let w_detour = (-0.6_f64).exp();
        let p_fast = 1.0 / (1.0 + w_detour);
        let p_detour = w_detour / (1.0 + w_detour);
        assert!((m.st_in[0] - 100.0).abs() < 1e-4);
        assert!((m.st_out[2] - 100.0).abs() < 1e-4);
        assert!((m.load[0] as f64 - 100.0 * p_fast).abs() < 1e-3);
        assert!((m.load[2] as f64 - 100.0 * p_fast).abs() < 1e-3);
        assert!((m.load[1] as f64 - 100.0 * p_detour).abs() < 1e-3);
        assert!((m.load[5] - 100.0).abs() < 1e-4);
    }
}
