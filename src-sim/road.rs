//! Exact sparse CSR + early-stop counterpart of sim.js carTree/carOriginRow.
//! No fast math or reordered sums; bit-for-bit identical to the JS reference.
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

struct Road {
    // Static road graph (CSR + zone connectors + weak components)
    out_start: Vec<i32>,
    out_arc: Vec<i32>,
    csr_to: Vec<i32>,
    arc_from: Vec<i32>,
    start: Vec<i32>,
    nodes: Vec<i32>,
    times: Vec<f64>,
    km: Vec<f64>,
    comp: Vec<i32>,
    csr_km: Vec<f64>,

    // Per-request arc times (raw and CSR-ordered)
    time: Vec<f32>,
    t_p: Vec<f32>,
    time_ok: bool,

    // Per-block sparse inputs/outputs
    origins: Vec<i32>,
    t_start: Vec<i32>,
    t_dest: Vec<i32>,
    dem: Vec<f32>,
    rows_t: Vec<f32>,
    rows_k: Vec<f32>,
    aux: Vec<f32>,
    share: Vec<u8>,
    zx: Vec<f32>,
    zy: Vec<f32>,
    km_c: f64,

    // Dijkstra + early-stop scratch buffers
    dist: Vec<f64>,
    dkm: Vec<f32>,
    pred: Vec<i32>,
    order: Vec<usize>,
    acc: Vec<f64>,
    heap_k: Vec<f64>,
    heap_v: Vec<usize>,
    mark: Vec<i32>,
    dj_s: Vec<i32>,
    stamp: i32,
    n_head: Vec<i32>,
    l_next: Vec<i32>,
    l_dest: Vec<i32>,
    l_t: Vec<f64>,
    d_best: Vec<f64>,
    d_left: Vec<i32>,
    d_min_t: Vec<f64>,
    d_res: Vec<u8>,
    th_k: Vec<f64>,
    th_v: Vec<usize>,
    th_b: Vec<f64>,

    z: usize,
    validated: bool,
}

impl Road {
    fn new(nn: usize, na: usize, z: usize, nc: usize, rows: usize, nt: usize) -> Self {
        let th_cap = nc + nn + 4;
        Self {
            out_start: vec![0; nn + 1],
            out_arc: vec![0; na],
            csr_to: vec![0; na],
            arc_from: vec![0; na],
            start: vec![0; z + 1],
            nodes: vec![0; nc],
            times: vec![0.; nc],
            km: vec![0.; nc],
            comp: vec![0; nn],
            csr_km: vec![0.; na],
            time: vec![0.; na],
            t_p: vec![0.; na],
            time_ok: false,
            origins: vec![0; rows],
            t_start: vec![0; rows + 1],
            t_dest: vec![0; nt],
            dem: vec![0.; nt],
            rows_t: vec![f32::NAN; nt],
            rows_k: vec![f32::NAN; nt],
            aux: vec![0.; na],
            share: vec![0; rows],
            zx: vec![0.; z],
            zy: vec![0.; z],
            km_c: 1.0,
            dist: vec![INF; nn],
            dkm: vec![0.; nn],
            pred: vec![0; nn],
            order: vec![0; nn],
            acc: vec![0.; nn],
            heap_k: vec![0.; na + nc + 4],
            heap_v: vec![0; na + nc + 4],
            mark: vec![0; nn],
            dj_s: vec![0; z],
            stamp: 0,
            n_head: vec![-1; nn],
            l_next: vec![-1; nc],
            l_dest: vec![0; nc],
            l_t: vec![0.; nc],
            d_best: vec![INF; z],
            d_left: vec![0; z],
            d_min_t: vec![INF; z],
            d_res: vec![0; z],
            th_k: vec![0.; th_cap],
            th_v: vec![0; th_cap],
            th_b: vec![0.; th_cap],
            z,
            validated: false,
        }
    }

    fn resize_block(&mut self, rows: usize, nt: usize) -> bool {
        if rows > self.z || nt > self.z.saturating_mul(self.z) {
            return false;
        }
        let extra = (rows as u64) * 8 + (nt as u64) * 16;
        if extra > 96 * 1024 * 1024 {
            return false;
        }
        if rows > self.origins.len() {
            self.origins.resize(rows, 0);
            self.t_start.resize(rows + 1, 0);
            self.share.resize(rows, 0);
        }
        if nt > self.t_dest.len() {
            self.t_dest.resize(nt, 0);
            self.dem.resize(nt, 0.);
            self.rows_t.resize(nt, f32::NAN);
            self.rows_k.resize(nt, f32::NAN);
        }
        true
    }

    fn validate(&self) -> bool {
        let nn = self.dist.len() as i32;
        let na = self.time.len() as i32;
        let nc = self.nodes.len() as i32;
        let ranges = |a: &[i32], end: i32| {
            a.first() == Some(&0) && a.last() == Some(&end) && a.windows(2).all(|p| p[0] >= 0 && p[0] <= p[1])
        };
        ranges(&self.out_start, na)
            && ranges(&self.start, nc)
            && self.out_arc.iter().all(|&i| i >= 0 && i < na)
            && self.csr_to.iter().chain(&self.arc_from).chain(&self.nodes).all(|&i| i >= 0 && i < nn)
            && self.times.iter().chain(&self.km).chain(&self.csr_km).all(|v| v.is_finite() && *v >= 0.)
    }

    fn set_time(&mut self) -> bool {
        if !self.validated {
            if !self.validate() {
                return false;
            }
            self.validated = true;
        }
        if self.time.iter().any(|&t| !t.is_finite() || t <= 0.) {
            self.time_ok = false;
            return false;
        }
        let na = self.time.len();
        for k in 0..na {
            let a = get(&self.out_arc, k) as usize;
            set(&mut self.t_p, k, get(&self.time, a));
        }
        self.time_ok = true;
        true
    }

    #[inline(always)]
    fn push(&mut self, count: &mut usize, key: f64, val: usize) {
        let mut i = *count;
        *count += 1;
        if i >= self.heap_k.len() {
            let next = (i + 1).max(self.heap_k.len() * 2);
            self.heap_k.resize(next, 0.);
            self.heap_v.resize(next, 0);
        }
        while i > 0 {
            let p = (i - 1) >> 1;
            let k = get(&self.heap_k, p);
            if k <= key {
                break;
            }
            let v = get(&self.heap_v, p);
            set(&mut self.heap_k, i, k);
            set(&mut self.heap_v, i, v);
            i = p;
        }
        set(&mut self.heap_k, i, key);
        set(&mut self.heap_v, i, val);
    }

    #[inline(always)]
    fn th_push(&mut self, th_n: &mut usize, key: f64, j: usize, b: f64) {
        let mut i = *th_n;
        *th_n += 1;
        if i >= self.th_k.len() {
            let next = (i + 1).max(self.th_k.len() * 2);
            self.th_k.resize(next, 0.);
            self.th_v.resize(next, 0);
            self.th_b.resize(next, 0.);
        }
        while i > 0 {
            let p = (i - 1) >> 1;
            let k = get(&self.th_k, p);
            if k <= key {
                break;
            }
            let v = get(&self.th_v, p);
            let pb = get(&self.th_b, p);
            set(&mut self.th_k, i, k);
            set(&mut self.th_v, i, v);
            set(&mut self.th_b, i, pb);
            i = p;
        }
        set(&mut self.th_k, i, key);
        set(&mut self.th_v, i, j);
        set(&mut self.th_b, i, b);
    }

    #[inline(always)]
    fn th_pop(&mut self, th_n: &mut usize) {
        *th_n -= 1;
        let n = *th_n;
        if n == 0 {
            return;
        }
        let key = get(&self.th_k, n);
        let val = get(&self.th_v, n);
        let b = get(&self.th_b, n);
        let mut i = 0;
        loop {
            let l = i * 2 + 1;
            if l >= n {
                break;
            }
            let r = l + 1;
            let c = if r < n && get(&self.th_k, r) < get(&self.th_k, l) { r } else { l };
            let ck = get(&self.th_k, c);
            if ck >= key {
                break;
            }
            let cv = get(&self.th_v, c);
            let cb = get(&self.th_b, c);
            set(&mut self.th_k, i, ck);
            set(&mut self.th_v, i, cv);
            set(&mut self.th_b, i, cb);
            i = c;
        }
        set(&mut self.th_k, i, key);
        set(&mut self.th_v, i, val);
        set(&mut self.th_b, i, b);
    }

    fn tree(&mut self, origin: usize, n_dest: usize) -> usize {
        self.dist.fill(INF);
        let mut count = 0usize;
        let mut open = n_dest as i32;
        let mut th_n = 0usize;
        let stamp = self.stamp;

        let s0 = get(&self.start, origin) as usize;
        let s1 = get(&self.start, origin + 1) as usize;
        for k in s0..s1 {
            let v = get(&self.nodes, k) as usize;
            let t = get(&self.times, k);
            if t < get(&self.dist, v) {
                set(&mut self.dist, v, t);
                set(&mut self.dkm, v, get(&self.km, k) as f32);
                set(&mut self.pred, v, -1);
                self.push(&mut count, t, v);
            }
        }

        let mut no = 0usize;
        while count > 0 {
            let u = get(&self.heap_v, 0);
            let du = get(&self.heap_k, 0);
            count -= 1;
            if count > 0 {
                let key = get(&self.heap_k, count);
                let val = get(&self.heap_v, count);
                let mut i = 0;
                loop {
                    let left = i * 2 + 1;
                    if left >= count {
                        break;
                    }
                    let right = left + 1;
                    let child = if right < count && get(&self.heap_k, right) < get(&self.heap_k, left) {
                        right
                    } else {
                        left
                    };
                    let ck = get(&self.heap_k, child);
                    if ck >= key {
                        break;
                    }
                    let cv = get(&self.heap_v, child);
                    set(&mut self.heap_k, i, ck);
                    set(&mut self.heap_v, i, cv);
                    i = child;
                }
                set(&mut self.heap_k, i, key);
                set(&mut self.heap_v, i, val);
            }
            if du > get(&self.dist, u) {
                continue;
            }
            set(&mut self.order, no, u);
            no += 1;

            if get(&self.mark, u) == stamp {
                let mut l = get(&self.n_head, u);
                while l >= 0 {
                    let li = l as usize;
                    let j = get(&self.l_dest, li) as usize;
                    if get(&self.d_res, j) == 0 {
                        let c = du + get(&self.l_t, li);
                        if c < get(&self.d_best, j) {
                            set(&mut self.d_best, j, c);
                            let key = c - get(&self.d_min_t, j);
                            self.th_push(&mut th_n, key, j, c);
                        }
                        let rem = get(&self.d_left, j) - 1;
                        set(&mut self.d_left, j, rem);
                        if rem == 0 {
                            set(&mut self.d_res, j, 1);
                            open -= 1;
                        }
                    }
                    l = get(&self.l_next, li);
                }
            }

            while th_n > 0 && get(&self.th_k, 0) < du {
                let j = get(&self.th_v, 0);
                let b = get(&self.th_b, 0);
                self.th_pop(&mut th_n);
                if get(&self.d_res, j) != 0 || b != get(&self.d_best, j) {
                    continue;
                }
                if du + get(&self.d_min_t, j) > get(&self.d_best, j) {
                    set(&mut self.d_res, j, 1);
                    open -= 1;
                } else {
                    self.th_push(&mut th_n, du, j, b);
                    break;
                }
            }

            if open <= 0 {
                break;
            }

            let e0 = get(&self.out_start, u) as usize;
            let e1 = get(&self.out_start, u + 1) as usize;
            for k in e0..e1 {
                let v = get(&self.csr_to, k) as usize;
                let nd = du + get(&self.t_p, k) as f64;
                if nd < get(&self.dist, v) {
                    let km = (get(&self.dkm, u) as f64 + get(&self.csr_km, k)) as f32;
                    set(&mut self.dist, v, nd);
                    set(&mut self.dkm, v, km);
                    set(&mut self.pred, v, k as i32);
                    self.push(&mut count, nd, v);
                }
            }
        }
        no
    }

    #[inline]
    fn next_stamp(&mut self) -> i32 {
        if self.stamp >= 2_147_480_000 {
            self.mark.fill(0);
            self.dj_s.fill(0);
            self.stamp = 0;
        }
        self.stamp += 1;
        self.stamp
    }

    fn origin_component(&self, o: usize) -> i32 {
        let s0 = get(&self.start, o) as usize;
        let s1 = get(&self.start, o + 1) as usize;
        if s0 == s1 {
            return -1;
        }
        let component = get(&self.comp, get(&self.nodes, s0) as usize);
        for k in (s0 + 1)..s1 {
            if get(&self.comp, get(&self.nodes, k) as usize) != component {
                return -1;
            }
        }
        component
    }

    fn register(
        &mut self,
        q0: usize,
        q1: usize,
        skip: usize,
        component: i32,
        stamp: i32,
        n_d: &mut usize,
        n_l: &mut usize,
    ) {
        for q in q0..q1 {
            let d = get(&self.t_dest, q) as usize;
            if d == skip || get(&self.dj_s, d) == stamp {
                continue;
            }
            let k0 = get(&self.start, d) as usize;
            let k1 = get(&self.start, d + 1) as usize;
            if k0 == k1 {
                continue;
            }
            set(&mut self.dj_s, d, stamp);
            let j = *n_d;
            let first = *n_l;
            let mut mt = INF;
            for k in k0..k1 {
                let nd = get(&self.nodes, k) as usize;
                if component >= 0 && get(&self.comp, nd) != component {
                    continue;
                }
                if get(&self.mark, nd) != stamp {
                    set(&mut self.mark, nd, stamp);
                    set(&mut self.n_head, nd, -1);
                }
                let ct = get(&self.times, k);
                set(&mut self.l_dest, *n_l, j as i32);
                set(&mut self.l_t, *n_l, ct);
                set(&mut self.l_next, *n_l, get(&self.n_head, nd));
                set(&mut self.n_head, nd, *n_l as i32);
                *n_l += 1;
                if ct < mt {
                    mt = ct;
                }
            }
            if *n_l == first {
                continue;
            }
            set(&mut self.d_best, j, INF);
            set(&mut self.d_left, j, (*n_l - first) as i32);
            set(&mut self.d_min_t, j, mt);
            set(&mut self.d_res, j, 0);
            *n_d += 1;
        }
    }

    fn row(&mut self, o: usize, rep: usize, q0: usize, q1: usize) {
        let mem = o != rep;
        let kc = self.km_c;
        for q in q0..q1 {
            let d = get(&self.t_dest, q) as usize;
            if d == o {
                continue;
            }
            if mem && d == rep {
                let dx = get(&self.zx, o) as f64 - get(&self.zx, d) as f64;
                let dy = get(&self.zy, o) as f64 - get(&self.zy, d) as f64;
                let km = (dx * dx + dy * dy).sqrt() * kc * 1.3;
                set(&mut self.rows_t, q, (km / 0.4 + 2.0) as f32);
                set(&mut self.rows_k, q, km as f32);
                continue;
            }
            let mut bt = INF;
            let mut bk = 0.;
            let mut bn: i32 = -1;
            let k0 = get(&self.start, d) as usize;
            let k1 = get(&self.start, d + 1) as usize;
            for k in k0..k1 {
                let nd = get(&self.nodes, k) as usize;
                let v = get(&self.dist, nd) + get(&self.times, k);
                if v < bt {
                    bt = v;
                    bk = get(&self.dkm, nd) as f64 + get(&self.km, k);
                    bn = nd as i32;
                }
            }
            if bn < 0 || bt >= INF {
                continue;
            }
            if mem {
                let dodx = get(&self.zx, o) as f64 - get(&self.zx, d) as f64;
                let dody = get(&self.zy, o) as f64 - get(&self.zy, d) as f64;
                let drdx = get(&self.zx, rep) as f64 - get(&self.zx, d) as f64;
                let drdy = get(&self.zy, rep) as f64 - get(&self.zy, d) as f64;
                let dd = ((dodx * dodx + dody * dody).sqrt() - (drdx * drdx + drdy * drdy).sqrt()) * kc * 1.2;
                bt = (bt * 0.3).max(bt + dd / 0.5);
                bk = (bk * 0.3).max(bk + dd);
            }
            set(&mut self.rows_t, q, bt as f32);
            set(&mut self.rows_k, q, bk as f32);
            let x = get(&self.dem, q) as f64;
            if x > 0. {
                let bnu = bn as usize;
                let acc_v = get(&self.acc, bnu) + x;
                set(&mut self.acc, bnu, acc_v);
            }
        }
    }

    fn back(&mut self, no: usize) {
        for q in (0..no).rev() {
            let node = get(&self.order, q);
            let a = get(&self.acc, node);
            if a > 0. {
                let e = get(&self.pred, node);
                if e >= 0 {
                    let arc = get(&self.out_arc, e as usize) as usize;
                    let aux_v = (get(&self.aux, arc) as f64 + a) as f32;
                    set(&mut self.aux, arc, aux_v);
                    let from = get(&self.arc_from, arc) as usize;
                    let acc_v = get(&self.acc, from) + a;
                    set(&mut self.acc, from, acc_v);
                }
                set(&mut self.acc, node, 0.);
            }
        }
    }

    fn solve_one(&mut self, i: usize) {
        let o = get(&self.origins, i) as usize;
        let q0 = get(&self.t_start, i) as usize;
        let q1 = get(&self.t_start, i + 1) as usize;
        let o0 = get(&self.start, o) as usize;
        let o1 = get(&self.start, o + 1) as usize;
        if o0 == o1 || q0 == q1 {
            return;
        }
        let component = self.origin_component(o);
        let stamp = self.next_stamp();
        let mut n_d = 0usize;
        let mut n_l = 0usize;
        self.register(q0, q1, o, component, stamp, &mut n_d, &mut n_l);
        if n_d == 0 {
            return;
        }
        let no = self.tree(o, n_d);
        self.row(o, o, q0, q1);
        self.back(no);
    }

    fn solve_group(&mut self, i: usize, j: usize) {
        let rp = get(&self.origins, i) as usize;
        let component = self.origin_component(rp);
        let stamp = self.next_stamp();
        let mut n_d = 0usize;
        let mut n_l = 0usize;
        for k in i..j {
            let q0 = get(&self.t_start, k) as usize;
            let q1 = get(&self.t_start, k + 1) as usize;
            self.register(q0, q1, rp, component, stamp, &mut n_d, &mut n_l);
        }
        if n_d == 0 {
            for k in (i + 1)..j {
                let o = get(&self.origins, k) as usize;
                let q0 = get(&self.t_start, k) as usize;
                let q1 = get(&self.t_start, k + 1) as usize;
                for q in q0..q1 {
                    if get(&self.t_dest, q) as usize == rp {
                        self.row(o, rp, q, q + 1);
                    }
                }
            }
            return;
        }
        let no = self.tree(rp, n_d);
        for k in i..j {
            let o = get(&self.origins, k) as usize;
            let q0 = get(&self.t_start, k) as usize;
            let q1 = get(&self.t_start, k + 1) as usize;
            self.row(o, rp, q0, q1);
        }
        self.back(no);
    }

    fn solve(&mut self, n: usize, nt: usize) -> bool {
        if !self.time_ok || n > self.origins.len() || nt > self.t_dest.len() {
            return false;
        }
        if n > 0 && (self.t_start[0] != 0 || self.t_start[n] as usize != nt) {
            return false;
        }
        for i in 0..n {
            let o = self.origins[i];
            if o < 0 || (o as usize) >= self.z {
                return false;
            }
            if self.t_start[i] < 0 || self.t_start[i] > self.t_start[i + 1] {
                return false;
            }
        }
        for q in 0..nt {
            let d = self.t_dest[q];
            if d < 0 || (d as usize) >= self.z {
                return false;
            }
        }

        self.rows_t[..nt].fill(f32::NAN);
        self.rows_k[..nt].fill(f32::NAN);
        self.aux.fill(0.);

        let mut i = 0usize;
        while i < n {
            let mut j = i + 1;
            while j < n && get(&self.share, j) != 0 {
                j += 1;
            }
            if j == i + 1 {
                self.solve_one(i);
            } else {
                self.solve_group(i, j);
            }
            i = j;
        }
        true
    }
}

thread_local! {
    static ROAD: RefCell<Option<Road>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn init(nn: usize, na: usize, z: usize, nc: usize, rows: usize, nt: usize) -> i32 {
    let bytes = (nn as u64) * 76 + (na as u64) * 52 + (nc as u64) * 60 + (z as u64) * 32 + (rows as u64) * 9 + (nt as u64) * 16;
    if nn == 0 || z == 0 || rows > z || bytes > 160 * 1024 * 1024 {
        return 0;
    }
    ROAD.with_borrow_mut(|r| *r = Some(Road::new(nn, na, z, nc, rows, nt)));
    1
}

#[no_mangle]
pub extern "C" fn resize_block(rows: usize, nt: usize) -> i32 {
    ROAD.with_borrow_mut(|r| r.as_mut().is_some_and(|r| r.resize_block(rows, nt)) as i32)
}

#[no_mangle]
pub extern "C" fn set_time() -> i32 {
    ROAD.with_borrow_mut(|r| r.as_mut().is_some_and(|r| r.set_time()) as i32)
}

#[no_mangle]
pub extern "C" fn set_meta(km_c: f64) -> i32 {
    ROAD.with_borrow_mut(|r| {
        let Some(r) = r.as_mut() else { return 0; };
        r.km_c = km_c;
        1
    })
}

#[no_mangle]
pub extern "C" fn ptr(field: u32) -> usize {
    ROAD.with_borrow_mut(|r| {
        let Some(r) = r else { return 0; };
        match field {
            0 => r.out_start.as_mut_ptr() as usize,
            1 => r.out_arc.as_mut_ptr() as usize,
            2 => r.csr_to.as_mut_ptr() as usize,
            3 => r.arc_from.as_mut_ptr() as usize,
            4 => r.start.as_mut_ptr() as usize,
            5 => r.nodes.as_mut_ptr() as usize,
            6 => r.times.as_mut_ptr() as usize,
            7 => r.km.as_mut_ptr() as usize,
            8 => r.comp.as_mut_ptr() as usize,
            9 => r.csr_km.as_mut_ptr() as usize,
            10 => r.time.as_mut_ptr() as usize,
            11 => r.origins.as_mut_ptr() as usize,
            12 => r.t_start.as_mut_ptr() as usize,
            13 => r.t_dest.as_mut_ptr() as usize,
            14 => r.dem.as_mut_ptr() as usize,
            15 => r.rows_t.as_mut_ptr() as usize,
            16 => r.rows_k.as_mut_ptr() as usize,
            17 => r.aux.as_mut_ptr() as usize,
            18 => r.share.as_mut_ptr() as usize,
            19 => r.zx.as_mut_ptr() as usize,
            20 => r.zy.as_mut_ptr() as usize,
            _ => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn solve(rows: usize, nt: usize) -> i32 {
    ROAD.with_borrow_mut(|r| r.as_mut().is_some_and(|r| r.solve(rows, nt)) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diamond_keeps_first_equal_path_and_float_rounding() {
        let mut r = Road::new(4, 4, 3, 3, 1, 3);
        r.out_start.copy_from_slice(&[0, 2, 3, 4, 4]);
        r.out_arc.copy_from_slice(&[0, 1, 2, 3]);
        r.arc_from.copy_from_slice(&[0, 0, 1, 2]);
        r.csr_to.copy_from_slice(&[1, 2, 3, 3]);
        r.time.fill(1.);
        r.csr_km.copy_from_slice(&[0.1, 0.2, 0.3, 0.2]);
        r.start.copy_from_slice(&[0, 1, 2, 3]);
        r.nodes.copy_from_slice(&[0, 3, 2]);
        r.comp.fill(0);
        r.origins.copy_from_slice(&[0]);
        r.t_start.copy_from_slice(&[0, 3]);
        r.t_dest.copy_from_slice(&[0, 1, 2]);
        r.dem.copy_from_slice(&[0., 3.25, 1.1]);
        assert!(r.set_time());
        assert!(r.solve(1, 3));
        assert!(r.rows_t[0].is_nan());
        assert_eq!(r.rows_t[1], 2.);
        assert_eq!(r.rows_t[2], 1.);
        assert_eq!(r.rows_k[1], (0.1_f32 as f64 + 0.3) as f32);
        assert_eq!(r.aux, [3.25, 1.1, 3.25, 0.]);
    }
    #[test]
    fn unreachable_and_reused_scratch_remain_clean() {
        let mut r = Road::new(2, 0, 2, 2, 1, 2);
        r.start.copy_from_slice(&[0, 1, 2]);
        r.nodes.copy_from_slice(&[0, 1]);
        r.comp.copy_from_slice(&[0, 1]);
        r.origins.copy_from_slice(&[0]);
        r.t_start.copy_from_slice(&[0, 2]);
        r.t_dest.copy_from_slice(&[0, 1]);
        r.dem[1] = 100.;
        assert!(r.set_time());
        assert!(r.solve(1, 2));
        assert!(r.rows_t[1].is_nan());
        assert!(r.solve(1, 2));
        assert_eq!(r.acc, [0., 0.]);
        assert!(!r.solve(2, 2));
    }
    #[test]
    fn invalid_graph_and_dynamic_inputs_are_rejected() {
        let mut r = Road::new(2, 1, 2, 2, 1, 1);
        r.out_start.copy_from_slice(&[0, 1, 1]);
        r.start.copy_from_slice(&[0, 1, 2]);
        r.nodes.copy_from_slice(&[0, 1]);
        r.csr_to[0] = 3;
        r.time[0] = 1.;
        assert!(!r.set_time());
        r.csr_to[0] = 1;
        r.time[0] = 0.;
        assert!(!r.set_time());
        r.time[0] = f32::NAN;
        assert!(!r.set_time());
        r.time[0] = 1.;
        assert!(r.set_time());
        r.origins[0] = -1;
        assert!(!r.solve(1, 1));
    }
}
