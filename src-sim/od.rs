//! Exact Rust/WASM counterpart of sim.js odOrigin.
//! Flattens station access lists (zl) into contiguous typed arrays for cache locality
//! and eliminates JS object property lookups in the inner OD loop.
use std::cell::RefCell;

const INF: f64 = 1e30;
const HW: usize = 0;
const SH: usize = 2;
const LZ: usize = 4;
const NPK: usize = 6;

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
fn add_f32(a: &mut [f32], i: usize, v: f64) {
    let cur = get(a, i) as f64;
    set(a, i, (cur + v) as f32);
}

struct OdState {
    // Dimensions
    z: usize,
    nz: usize,
    b: usize,
    n_st: usize,
    bg_nb: usize,

    // Static OD basis
    od_start: Vec<i32>,
    od_dest: Vec<i32>,
    t0: Vec<f32>,
    t1: Vec<f32>,
    t2: Vec<f32>,
    t3: Vec<f32>,
    t4: Vec<f32>,
    t5: Vec<f32>,
    host_z: Vec<i32>,
    nx: Vec<f32>,
    ny: Vec<f32>,
    blocks: Vec<i32>,
    pk_o: Vec<i32>,
    pk_r: Vec<i32>,
    ck_r: Vec<i32>,

    // Flattened station access (acc)
    has_acc: bool,
    acc_nz: usize,
    z_cov: Vec<f32>,
    zl_start: Vec<i32>,
    zl_s: Vec<i32>,
    zl_w: Vec<f32>,
    zl_p: Vec<f32>,
    has_feed: bool,
    z_feed_s: Vec<i32>,
    z_feed_d: Vec<f32>,

    // Per-solve dynamic inputs
    co: [f64; NPK],
    cr: [f64; NPK],
    params_f64: [f64; 38],
    params_i32: [i32; 16],
    fare_tab: Vec<f64>,
    fare_tab_len: usize,
    sk_t: Vec<f32>,
    sk_k: Vec<f32>,
    z_j: Vec<f32>,
    fac_we: Vec<f32>,
    habit: Vec<f32>,
    hub_eligible: Vec<u8>,

    // Metro skim matrices (N * N)
    gt_s: Vec<f32>,
    tm_s: Vec<f32>,
    km_s: Vec<f32>,

    // Background transit network (optional)
    bg_g: Vec<f32>,
    bg_a: Vec<f32>,
    bg_f: Vec<f32>,
    bg_km: Vec<f32>,
    bg_zs: Vec<i32>,
    bg_zg: Vec<f32>,
    bg_zt: Vec<f32>,

    // Scratch (kept inside WASM, never transferred)
    choices: Vec<i8>,
    ch_w: Vec<f32>,
    st_c: Vec<f64>,

    // Outputs
    car_dem: Vec<f32>,
    has_car: Vec<u8>,
    s_out: [f64; 13],
    p_t: [f64; NPK],
    p_m: [f64; NPK],
    z_trips: Vec<f32>,
    z_metro: Vec<f32>,
    z_access: Vec<f32>,
    z_cw: Vec<f32>,
    z_ct: Vec<f32>,
    des_tot: Vec<f32>,
    des_metro: Vec<f32>,
    z_dest: Vec<f32>,
    z_dest_m: Vec<f32>,
    f_in: Vec<f32>,
    f_in_m: Vec<f32>,
    f_out: Vec<f32>,
    f_out_m: Vec<f32>,
    f_p: Vec<f32>,
    f_pm: Vec<f32>,
    ds: Vec<f32>,
    z_bg_r: Vec<f32>,
    z_bg_f: Vec<f32>,
    bg_ds: Vec<f32>,
    bg_s: [f64; 4],
}

impl OdState {
    fn new(z: usize, nz: usize, b: usize, n_od: usize, n_skim: usize, n_ck: usize) -> Self {
        let f = nz.saturating_sub(z);
        let _ = n_ck;
        Self {
            z,
            nz,
            b,
            n_st: 0,
            bg_nb: 0,
            od_start: vec![0; z + 1],
            od_dest: vec![0; n_od],
            t0: vec![0.; n_od],
            t1: vec![0.; n_od],
            t2: vec![0.; n_od],
            t3: vec![0.; n_od],
            t4: vec![0.; n_od],
            t5: vec![0.; n_od],
            host_z: vec![0; nz],
            nx: vec![0.; nz],
            ny: vec![0.; nz],
            blocks: vec![0; z],
            pk_o: vec![0; n_od],
            pk_r: vec![0; n_od],
            ck_r: vec![0; n_od],
            has_acc: false,
            acc_nz: 0,
            z_cov: Vec::new(),
            zl_start: Vec::new(),
            zl_s: Vec::new(),
            zl_w: Vec::new(),
            zl_p: Vec::new(),
            has_feed: false,
            z_feed_s: Vec::new(),
            z_feed_d: Vec::new(),
            co: [0.; NPK],
            cr: [0.; NPK],
            params_f64: [0.; 38],
            params_i32: [0; 16],
            fare_tab: vec![0.; 64],
            fare_tab_len: 1,
            sk_t: vec![0.; n_skim],
            sk_k: vec![0.; n_skim],
            z_j: vec![0.; z],
            fac_we: vec![0.; f],
            habit: vec![0.; z],
            hub_eligible: vec![0; f],
            gt_s: Vec::new(),
            tm_s: Vec::new(),
            km_s: Vec::new(),
            bg_g: Vec::new(),
            bg_a: Vec::new(),
            bg_f: Vec::new(),
            bg_km: Vec::new(),
            bg_zs: Vec::new(),
            bg_zg: Vec::new(),
            bg_zt: Vec::new(),
            choices: Vec::new(),
            ch_w: Vec::new(),
            st_c: vec![0.; 64],
            car_dem: vec![0.; n_skim],
            has_car: vec![0; z],
            s_out: [0.; 13],
            p_t: [0.; NPK],
            p_m: [0.; NPK],
            z_trips: vec![0.; z],
            z_metro: vec![0.; z],
            z_access: vec![0.; z],
            z_cw: vec![0.; z],
            z_ct: vec![0.; z],
            des_tot: vec![0.; b * b],
            des_metro: vec![0.; b * b],
            z_dest: vec![0.; NPK * z],
            z_dest_m: vec![0.; NPK * z],
            f_in: vec![0.; f],
            f_in_m: vec![0.; f],
            f_out: vec![0.; f],
            f_out_m: vec![0.; f],
            f_p: vec![0.; NPK * f],
            f_pm: vec![0.; NPK * f],
            ds: Vec::new(),
            z_bg_r: Vec::new(),
            z_bg_f: Vec::new(),
            bg_ds: Vec::new(),
            bg_s: [0.; 4],
        }
    }

    fn set_acc(&mut self, has_acc: bool, acc_nz: usize, total_zl: usize, has_feed: bool) -> bool {
        self.has_acc = has_acc;
        self.acc_nz = acc_nz;
        self.has_feed = has_feed;
        if !has_acc {
            return true;
        }
        if acc_nz > self.nz + 4096 || total_zl > 2_000_000 {
            return false;
        }
        if self.z_cov.len() != acc_nz {
            self.z_cov.resize(acc_nz, 0.);
            self.zl_start.resize(acc_nz + 1, 0);
        }
        if self.zl_s.len() < total_zl {
            self.zl_s.resize(total_zl, 0);
            self.zl_w.resize(total_zl, 0.);
            self.zl_p.resize(total_zl, 0.);
        }
        if has_feed && self.z_feed_s.len() != self.z {
            self.z_feed_s.resize(self.z, -1);
            self.z_feed_d.resize(self.z, 0.);
        }
        true
    }

    fn set_dynamic_sizes(&mut self, n_st: usize, bg_nb: usize, fare_len: usize, ch_len: usize) -> bool {
        if n_st > 4096 || bg_nb > 1024 || fare_len == 0 || fare_len > 4096 {
            return false;
        }
        self.n_st = n_st;
        let nn = n_st * n_st;
        if nn > 0 && self.gt_s.len() != nn {
            self.gt_s.resize(nn, 0.);
            self.tm_s.resize(nn, 0.);
            self.km_s.resize(nn, 0.);
            self.ds.resize(nn, 0.);
        }
        self.bg_nb = bg_nb;
        if bg_nb > 0 {
            let bn = bg_nb * bg_nb;
            if self.bg_g.len() != bn {
                self.bg_g.resize(bn, 0.);
                self.bg_a.resize(bn, 0.);
                self.bg_f.resize(bn, 0.);
                self.bg_km.resize(bn, 0.);
                self.bg_ds.resize(bn, 0.);
            }
            if self.bg_zs.len() != self.z * 3 {
                self.bg_zs.resize(self.z * 3, -1);
                self.bg_zg.resize(self.z * 3, 0.);
                self.bg_zt.resize(self.z * 3, 0.);
                self.z_bg_r.resize(self.z, 0.);
                self.z_bg_f.resize(self.z, 0.);
            }
        }
        if self.fare_tab.len() < fare_len {
            self.fare_tab.resize(fare_len, 0.);
        }
        self.fare_tab_len = fare_len;
        if ch_len > 0 && self.choices.len() != ch_len {
            self.choices.resize(ch_len, -2);
            self.ch_w.resize(ch_len, 0.);
        }
        true
    }

    fn solve(&mut self) -> bool {
        let z = self.z;
        let b_dim = self.b;
        let n_st = self.n_st;
        let bg_nb = self.bg_nb;

        // Unpack scalar params
        let km_per_cell = self.params_f64[0];
        let cpk = self.params_f64[1];
        let park = self.params_f64[2];
        let vot = self.params_f64[3];
        let car_access = self.params_f64[4];
        let walk_w = self.params_f64[5];
        let occ = self.params_f64[6];
        let theta = self.params_f64[7];
        let fare_flat = self.params_f64[8];
        let fare_km0 = self.params_f64[9];
        let fare_step = self.params_f64[10];
        let fare_inc = self.params_f64[11];
        let fare_cap = self.params_f64[12];
        let bg_share = self.params_f64[13];
        let bg_speed = self.params_f64[14];
        let bg_wait = self.params_f64[15];
        let bg_fare = self.params_f64[16];
        let road_keep = self.params_f64[17];
        let bg_road = self.params_f64[18];
        let bg_slow = self.params_f64[19];
        let st_th = self.params_f64[20];
        let st_gap = self.params_f64[21];
        let per_min = self.params_f64[22];
        let cap_sh = self.params_f64[23];
        let cap_lz = self.params_f64[24];
        let hab_asc = self.params_f64[25];
        let hab_lite = self.params_f64[26];
        let hub_asc = self.params_f64[27];
        let bg_max = self.params_f64[28];
        let hf_km = self.params_f64[29];
        let hf_k = self.params_f64[30];
        let hf_min = self.params_f64[31];
        let m_asc = self.params_f64[32];
        let service_raw = self.params_f64[33];
        let service = if service_raw > 0. { service_raw } else { 1. };
        let fd_km = self.params_f64[34];
        let fd_k = self.params_f64[35];
        let fd_min = self.params_f64[36];
        let fd_per_km = self.params_f64[37];

        let fac_w = self.params_i32[0] != 0;
        let od_ok = self.params_i32[1] != 0;
        let acc_ok = self.params_i32[2] != 0;
        let pred_mode = self.params_i32[3] != 0;
        let has_habit = self.params_i32[4] != 0;
        let has_hf = self.params_i32[5] != 0;
        let has_feeder = self.params_i32[8] != 0;
        let hf_per_km = f64::from_bits(((self.params_i32[7] as u32 as u64) << 32) | (self.params_i32[6] as u32 as u64));

        let fare_tab_n = self.fare_tab_len - 1;
        let has_acc = self.has_acc && n_st > 0;
        let use_feed = has_acc && has_hf && self.has_feed;

        // Zero outputs
        self.car_dem.fill(0.);
        self.has_car.fill(0);
        self.s_out = [0.; 13];
        self.p_t = [0.; NPK];
        self.p_m = [0.; NPK];
        self.f_in.fill(0.);
        self.f_in_m.fill(0.);
        self.f_out.fill(0.);
        self.f_out_m.fill(0.);
        if n_st > 0 {
            self.ds.fill(0.);
            self.choices.fill(-2);
        }
        if bg_nb > 0 {
            self.bg_s = [0.; 4];
        }
        if !pred_mode {
            self.z_trips.fill(0.);
            self.z_metro.fill(0.);
            self.z_access.fill(0.);
            self.z_cw.fill(0.);
            self.z_ct.fill(0.);
            self.des_tot.fill(0.);
            self.des_metro.fill(0.);
            self.z_dest.fill(0.);
            self.z_dest_m.fill(0.);
            self.f_p.fill(0.);
            self.f_pm.fill(0.);
            if bg_nb > 0 {
                self.z_bg_r.fill(0.);
                self.z_bg_f.fill(0.);
                self.bg_ds.fill(0.);
            }
        }

        let mut c_o = [0.0f64; NPK];
        let mut c_r = [0.0f64; NPK];
        let mut ch_a = [0usize; 3];
        let mut ch_b = [0usize; 3];
        let mut ch_p = [0.0f64; 3];

        for i in 0..z {
            let k0 = get(&self.od_start, i) as usize;
            let k1 = get(&self.od_start, i + 1) as usize;
            for k in k0..k1 {
                let j = get(&self.od_dest, k) as usize;
                if j >= z && !od_ok {
                    continue;
                }
                let fw = if j >= z && fac_w { get(&self.fac_we, j - z) as f64 } else { 1.0 };
                let mut f1 = 0.0f64;
                let mut f2 = 0.0f64;

                let v0 = get(&self.t0, k) as f64;
                if v0 != 0. { let a = v0 * self.co[0] * fw; let b = v0 * self.cr[0] * fw; c_o[0] = a; c_r[0] = b; f1 += a; f2 += b; } else { c_o[0] = 0.; c_r[0] = 0.; }
                let v1 = get(&self.t1, k) as f64;
                if v1 != 0. { let a = v1 * self.co[1] * fw; let b = v1 * self.cr[1] * fw; c_o[1] = a; c_r[1] = b; f1 += a; f2 += b; } else { c_o[1] = 0.; c_r[1] = 0.; }
                let v2 = get(&self.t2, k) as f64;
                if v2 != 0. { let a = v2 * self.co[2] * fw; let b = v2 * self.cr[2] * fw; c_o[2] = a; c_r[2] = b; f1 += a; f2 += b; } else { c_o[2] = 0.; c_r[2] = 0.; }
                let v3 = get(&self.t3, k) as f64;
                if v3 != 0. { let a = v3 * self.co[3] * fw; let b = v3 * self.cr[3] * fw; c_o[3] = a; c_r[3] = b; f1 += a; f2 += b; } else { c_o[3] = 0.; c_r[3] = 0.; }
                let v4 = get(&self.t4, k) as f64;
                if v4 != 0. { let a = v4 * self.co[4] * fw; let b = v4 * self.cr[4] * fw; c_o[4] = a; c_r[4] = b; f1 += a; f2 += b; } else { c_o[4] = 0.; c_r[4] = 0.; }
                let v5 = get(&self.t5, k) as f64;
                if v5 != 0. { let a = v5 * self.co[5] * fw; let b = v5 * self.cr[5] * fw; c_o[5] = a; c_r[5] = b; f1 += a; f2 += b; } else { c_o[5] = 0.; c_r[5] = 0.; }

                for dir in 0..2 {
                    let is_out = dir == 0;
                    let (o, d, f0, comp) = if is_out { (i, j, f1, &c_o) } else { (j, i, f2, &c_r) };
                    if f0 <= 0. {
                        continue;
                    }
                    let ho = get(&self.host_z, o) as usize;
                    let hd = get(&self.host_z, d) as usize;
                    let pi = (if is_out { get(&self.pk_o, k) } else { get(&self.pk_r, k) }) as usize;
                    let mut ct = (get(&self.sk_t, pi) as f64).abs();
                    let mut ck = (get(&self.sk_k, pi) as f64).abs();
                    if !(ct > 0.) || ct >= INF {
                        let dx = get(&self.nx, d) as f64 - get(&self.nx, o) as f64;
                        let dy = get(&self.ny, d) as f64 - get(&self.ny, o) as f64;
                        let straight = (dx * dx + dy * dy).sqrt() * km_per_cell * 1.3;
                        ct = straight / 16. * 60. + 3.;
                        ck = straight;
                    }
                    let car_money = ck * cpk + park;
                    let mut gt_car = ct + car_access + car_money / vot * 60.;
                    let mut road_f = 1.0f64;
                    let mut t_bg = 0.0f64;
                    if bg_share > 0. {
                        if bg_road >= 0. {
                            t_bg = ct * bg_slow + bg_wait;
                            road_f = 1. - bg_share * (1. - bg_road);
                        } else {
                            let dx = get(&self.nx, d) as f64 - get(&self.nx, o) as f64;
                            let dy = get(&self.ny, d) as f64 - get(&self.ny, o) as f64;
                            let dk = (dx * dx + dy * dy).sqrt() * km_per_cell * 1.25;
                            t_bg = dk / bg_speed * 60. + bg_wait;
                            road_f = 1. - bg_share;
                        }
                        gt_car = (1. - bg_share) * gt_car + bg_share * (t_bg + bg_fare / vot * 60.);
                    }

                    let mut s_b = 0.0f64;
                    let mut t_bg_l = 0.0f64;
                    let mut bg_pair: i32 = -1;
                    let mut bg_ff = 0.0f64;
                    let mut bg_km = 0.0f64;
                    if bg_nb > 0 {
                        let bo = ho * 3;
                        let bd2 = hd * 3;
                        let mut best = INF;
                        for a in 0..3 {
                            let sa = get(&self.bg_zs, bo + a);
                            if sa < 0 { break; }
                            let sau = sa as usize;
                            let bzg_o = get(&self.bg_zg, bo + a) as f64;
                            for b in 0..3 {
                                let sb = get(&self.bg_zs, bd2 + b);
                                if sb < 0 { break; }
                                if sa == sb { continue; }
                                let idx = sau * bg_nb + (sb as usize);
                                let v = get(&self.bg_g, idx) as f64;
                                if v >= INF { continue; }
                                let w = v + bzg_o + get(&self.bg_zg, bd2 + b) as f64;
                                if w < best {
                                    best = w;
                                    bg_pair = idx as i32;
                                    t_bg_l = get(&self.bg_a, idx) as f64 + get(&self.bg_zt, bo + a) as f64 + get(&self.bg_zt, bd2 + b) as f64;
                                }
                            }
                        }
                        if bg_pair >= 0 {
                            s_b = bg_max / (1. + (theta * (best - gt_car)).exp());
                            if s_b > 0.002 {
                                gt_car = (1. - s_b) * gt_car + s_b * best;
                                road_f *= 1. - s_b;
                                let bp = bg_pair as usize;
                                bg_ff = get(&self.bg_f, bp) as f64;
                                bg_km = get(&self.bg_km, bp) as f64;
                            } else {
                                s_b = 0.;
                                bg_pair = -1;
                            }
                        }
                    }

                    let hb = if has_habit { (get(&self.habit, ho) as f64 + get(&self.habit, hd) as f64) * 0.5 } else { 0. };
                    if hb > 0. {
                        road_f *= 1. - hab_lite * hb;
                    }

                    let mut m_time = 0.0f64;
                    let mut fare = 0.0f64;
                    let mut m_km = 0.0f64;
                    let mut bs: i32 = -1;
                    let mut n_ch = 0usize;
                    let mut q = 0.0f64;
                    let mut p_mc = 0.0f64;
                    let mut q_h = 0.0f64;
                    let mut f_m = 0.0f64;
                    let mut f_s = 0usize;
                    let mut f_t = 0usize;
                    let mut f_time = 0.0f64;
                    let mut f_fare = 0.0f64;
                    let mut f_km = 0.0f64;
                    let mut r_sh = 0.0f64;
                    let mut r_m = 0.0f64;
                    let mut r_s = 0usize;
                    let mut r_t = 0usize;
                    let mut r_time = 0.0f64;
                    let mut r_fare = 0.0f64;
                    let mut r_km = 0.0f64;
                    let hub_t = if j >= z && get(&self.hub_eligible, j - z) != 0 { comp[5] } else { 0. };
                    let mut gt_best = gt_car;
                    let mut ind = 0.0f64;
                    let mut ind_sh = 0.0f64;
                    let mut ind_lz = 0.0f64;

                    if has_acc && (acc_ok || (o < z && d < z)) {
                        let fo = get(&self.z_cov, o) as f64;
                        let fd = get(&self.z_cov, d) as f64;
                        let lo0 = get(&self.zl_start, o) as usize;
                        let lo1 = get(&self.zl_start, o + 1) as usize;
                        let ld0 = get(&self.zl_start, d) as usize;
                        let ld1 = get(&self.zl_start, d + 1) as usize;
                        let n_lo = lo1 - lo0;
                        let n_ld = ld1 - ld0;
                        if fo > 0. && fd > 0. && n_lo > 0 && n_ld > 0 {
                            let pair = if is_out { k } else { get(&self.ck_r, k) as usize };
                            let cb = pair * 3;
                            if get(&self.choices, cb) == -2 {
                                if n_lo == 1 && n_ld == 1 {
                                    let sa = get(&self.zl_s, lo0) as usize;
                                    let sb = get(&self.zl_s, ld0) as usize;
                                    let pa = get(&self.zl_p, lo0) as f64;
                                    let pb = get(&self.zl_p, ld0) as f64;
                                    if sa != sb && (get(&self.gt_s, sa * n_st + sb) as f64) < INF && pa * pb > 0. {
                                        set(&mut self.choices, cb, 0);
                                        set(&mut self.choices, cb + 1, -1);
                                        set(&mut self.choices, cb + 2, -1);
                                        set(&mut self.ch_w, cb, 1.0);
                                    } else {
                                        set(&mut self.choices, cb, -1);
                                        set(&mut self.choices, cb + 1, -1);
                                        set(&mut self.choices, cb + 2, -1);
                                    }
                                } else {
                                    let need = n_lo * n_ld;
                                    if self.st_c.len() < need {
                                        self.st_c.resize(need.max(64), 0.);
                                    }
                                    let mut cmin = INF;
                                    let mut idx = 0usize;
                                    for a in 0..n_lo {
                                        let sa = get(&self.zl_s, lo0 + a) as usize;
                                        let wa = get(&self.zl_w, lo0 + a) as f64;
                                        let row = sa * n_st;
                                        for b in 0..n_ld {
                                            let sb = get(&self.zl_s, ld0 + b) as usize;
                                            if sa == sb {
                                                set(&mut self.st_c, idx, INF);
                                            } else {
                                                let g = get(&self.gt_s, row + sb) as f64;
                                                if g >= INF {
                                                    set(&mut self.st_c, idx, INF);
                                                } else {
                                                    let w = walk_w * (wa + get(&self.zl_w, ld0 + b) as f64) + g;
                                                    set(&mut self.st_c, idx, w);
                                                    if w < cmin { cmin = w; }
                                                }
                                            }
                                            idx += 1;
                                        }
                                    }
                                    let (mut c0, mut c1, mut c2): (i8, i8, i8) = (-1, -1, -1);
                                    let (mut w0, mut w1, mut w2) = (0.0f64, 0.0f64, 0.0f64);
                                    if cmin < INF {
                                        let lim = cmin + st_gap;
                                        idx = 0;
                                        for a in 0..n_lo {
                                            let pa = get(&self.zl_p, lo0 + a) as f64;
                                            for b in 0..n_ld {
                                                let wc = get(&self.st_c, idx);
                                                idx += 1;
                                                if wc > lim { continue; }
                                                let pb = get(&self.zl_p, ld0 + b) as f64;
                                                let w = pa * pb * (-st_th * (wc - cmin)).exp();
                                                let code = ((a << 3) | b) as i8;
                                                if w > w0 { c2 = c1; w2 = w1; c1 = c0; w1 = w0; c0 = code; w0 = w; }
                                                else if w > w1 { c2 = c1; w2 = w1; c1 = code; w1 = w; }
                                                else if w > w2 { c2 = code; w2 = w; }
                                            }
                                        }
                                    }
                                    let sw = w0 + w1 + w2;
                                    if c0 >= 0 && sw > 0. {
                                        set(&mut self.choices, cb, c0);
                                        set(&mut self.choices, cb + 1, c1);
                                        set(&mut self.choices, cb + 2, c2);
                                        set(&mut self.ch_w, cb, (w0 / sw) as f32);
                                        set(&mut self.ch_w, cb + 1, (w1 / sw) as f32);
                                        set(&mut self.ch_w, cb + 2, (w2 / sw) as f32);
                                    } else {
                                        set(&mut self.choices, cb, -1);
                                        set(&mut self.choices, cb + 1, -1);
                                        set(&mut self.choices, cb + 2, -1);
                                    }
                                }
                            }
                            let mut gt_m = 0.0f64;
                            let mut sum_p = 0.0f64;
                            for qq in 0..3 {
                                let code = get(&self.choices, cb + qq);
                                if code < 0 { continue; }
                                let a = (code as usize) >> 3;
                                let b = (code as usize) & 7;
                                let sa = get(&self.zl_s, lo0 + a) as usize;
                                let sb = get(&self.zl_s, ld0 + b) as usize;
                                let wa = get(&self.zl_w, lo0 + a) as f64;
                                let wb = get(&self.zl_w, ld0 + b) as f64;
                                let w = get(&self.ch_w, cb + qq) as f64;
                                let ix = sa * n_st + sb;
                                let km = get(&self.km_s, ix) as f64;
                                let mut fr = fare_flat;
                                let mut fare_n = 0usize;
                                if fare_inc > 0. && km > fare_km0 {
                                    let fn_f = ((km - fare_km0) / fare_step - 1e-9).ceil();
                                    if fn_f > 0. {
                                        fare_n = fn_f as usize;
                                        fr += (fare_n as f64) * fare_inc;
                                        if fare_cap > 0. && fr > fare_cap { fr = fare_cap; }
                                    }
                                }
                                let f_idx = if fare_n > fare_tab_n { fare_tab_n } else { fare_n };
                                gt_m += w * (walk_w * (wa + wb) + get(&self.gt_s, ix) as f64 + get(&self.fare_tab, f_idx));
                                m_km += w * km;
                                fare += w * fr;
                                m_time += w * (wa + wb + get(&self.tm_s, ix) as f64);
                                ch_a[n_ch] = sa;
                                ch_b[n_ch] = sb;
                                ch_p[n_ch] = w;
                                n_ch += 1;
                                sum_p += w;
                            }
                            if n_ch > 0 {
                                bs = ch_a[0] as i32;
                                if sum_p > 0. && (sum_p - 1.).abs() > 1e-9 {
                                    gt_m /= sum_p;
                                    m_km /= sum_p;
                                    fare /= sum_p;
                                    m_time /= sum_p;
                                    for qq in 0..n_ch { ch_p[qq] /= sum_p; }
                                }
                                p_mc = 1. / (1. + (theta * (gt_m - gt_car - hab_asc * hb - m_asc)).exp());
                                q = fo * fd * p_mc;
                                q_h = if hub_t > 0. && hub_asc > 0. {
                                    fo * fd / (1. + (theta * (gt_m - gt_car - hab_asc * hb - m_asc - hub_asc)).exp())
                                } else {
                                    q
                                };
                                if gt_m < gt_best { gt_best = gt_m; }
                                if comp[SH] > 0. || comp[LZ] > 0. {
                                    let x = theta * (gt_car - gt_m);
                                    let gain = fo * fd * (if x > 30. { x } else { x.exp().ln_1p() }) / theta;
                                    let r = gain * per_min;
                                    ind_sh = comp[SH] * cap_sh.min(r);
                                    ind_lz = comp[LZ] * cap_lz.min(r);
                                    ind = ind_sh + ind_lz;
                                }
                            }
                        }

                        if hub_t > 0. && use_feed {
                            let (zc, zh) = if is_out { (o, d) } else { (d, o) };
                            let fc = get(&self.z_cov, zc) as f64;
                            let fh = get(&self.z_cov, zh) as f64;
                            let lh0 = get(&self.zl_start, zh) as usize;
                            let lh1 = get(&self.zl_start, zh + 1) as usize;
                            let sf = if zc < z { get(&self.z_feed_s, zc) } else { -1 };
                            if fc < 1. && fh > 0. && lh1 > lh0 && sf >= 0 {
                                let sfu = sf as usize;
                                let dk = get(&self.z_feed_d, zc) as f64;
                                let feed = hf_k * ((hf_km - dk) / (hf_km - 1.)).clamp(0., 1.);
                                let mut bh: i32 = -1;
                                let mut best_h = INF;
                                let mut bw_h = 0.0f64;
                                if feed > 0. {
                                    for b in lh0..lh1 {
                                        let sb = get(&self.zl_s, b) as usize;
                                        if sb == sfu { continue; }
                                        let g2 = get(&self.gt_s, if is_out { sfu * n_st + sb } else { sb * n_st + sfu }) as f64;
                                        if g2 >= INF { continue; }
                                        let wb = get(&self.zl_w, b) as f64;
                                        let w = walk_w * wb + g2;
                                        if w < best_h { best_h = w; bh = sb as i32; bw_h = wb; }
                                    }
                                }
                                if bh >= 0 {
                                    let bhu = bh as usize;
                                    let (a2, b2) = if is_out { (sfu, bhu) } else { (bhu, sfu) };
                                    let f_min = hf_min + hf_per_km * dk;
                                    let ix2 = a2 * n_st + b2;
                                    f_km = get(&self.km_s, ix2) as f64;
                                    f_fare = fare_flat;
                                    let mut f_n = 0usize;
                                    if fare_inc > 0. && f_km > fare_km0 {
                                        let fn_f = ((f_km - fare_km0) / fare_step - 1e-9).ceil();
                                        if fn_f > 0. {
                                            f_n = fn_f as usize;
                                            f_fare += (f_n as f64) * fare_inc;
                                            if fare_cap > 0. && f_fare > fare_cap { f_fare = fare_cap; }
                                        }
                                    }
                                    let f_idx = if f_n > fare_tab_n { fare_tab_n } else { f_n };
                                    let gt_f = best_h + f_min + get(&self.fare_tab, f_idx);
                                    let p_f = 1. / (1. + (theta * (gt_f - gt_car - hab_asc * hb - m_asc - hub_asc)).exp());
                                    f_m = hub_t * (1. - fc) * feed * fh * p_f;
                                    f_s = a2;
                                    f_t = b2;
                                    f_time = bw_h + f_min + get(&self.tm_s, ix2) as f64;
                                    if gt_f < gt_best { gt_best = gt_f; }
                                }
                            }
                        }

                        // 通勤接驳只补足居住端步行未覆盖的需求，枢纽旅客已另算。
                        if has_feeder && has_acc && self.has_feed && f0 - hub_t > 0. {
                            let (zc, zh) = if is_out { (o, d) } else { (d, o) };
                            let fc = get(&self.z_cov, zc) as f64;
                            let fh = get(&self.z_cov, zh) as f64;
                            let lh0 = get(&self.zl_start, zh) as usize;
                            let lh1 = get(&self.zl_start, zh + 1) as usize;
                            let sf = if zc < z { get(&self.z_feed_s, zc) } else { -1 };
                            if fc < 1. && fh > 0. && lh1 > lh0 && sf >= 0 {
                                let sfu = sf as usize;
                                let dk = get(&self.z_feed_d, zc) as f64;
                                let denom = if fd_km - 1. > 0.5 { fd_km - 1. } else { 0.5 };
                                let feed = fd_k * ((fd_km - dk) / denom).clamp(0., 1.);
                                let mut bh: i32 = -1;
                                let mut best_r = INF;
                                let mut bw_r = 0.0f64;
                                if feed > 0. {
                                    for b in lh0..lh1 {
                                        let sb = get(&self.zl_s, b) as usize;
                                        if sb == sfu { continue; }
                                        let g2 = get(&self.gt_s, if is_out { sfu * n_st + sb } else { sb * n_st + sfu }) as f64;
                                        if g2 >= INF { continue; }
                                        let wb = get(&self.zl_w, b) as f64;
                                        let w = walk_w * wb + g2;
                                        if w < best_r { best_r = w; bh = sb as i32; bw_r = wb; }
                                    }
                                }
                                if bh >= 0 {
                                    let bhu = bh as usize;
                                    let (a2, b2) = if is_out { (sfu, bhu) } else { (bhu, sfu) };
                                    let ix2 = a2 * n_st + b2;
                                    r_km = get(&self.km_s, ix2) as f64;
                                    r_fare = fare_flat;
                                    let mut r_n = 0usize;
                                    if fare_inc > 0. && r_km > fare_km0 {
                                        let rn_f = ((r_km - fare_km0) / fare_step - 1e-9).ceil();
                                        if rn_f > 0. {
                                            r_n = rn_f as usize;
                                            r_fare += (r_n as f64) * fare_inc;
                                            if fare_cap > 0. && r_fare > fare_cap { r_fare = fare_cap; }
                                        }
                                    }
                                    let r_idx = if r_n > fare_tab_n { fare_tab_n } else { r_n };
                                    let r_min = fd_min + fd_per_km * dk;
                                    let gt_r = best_r + r_min + get(&self.fare_tab, r_idx);
                                    r_sh = (1. - fc) * fh * feed / (1. + (theta * (gt_r - gt_car - hab_asc * hb - m_asc)).exp());
                                    r_m = (f0 - hub_t) * r_sh;
                                    r_s = a2;
                                    r_t = b2;
                                    r_time = bw_r + r_min + get(&self.tm_s, ix2) as f64;
                                    if gt_r < gt_best { gt_best = gt_r; }
                                }
                            }
                        }
                    }

                    // 停运时段的出行回到非地铁方式，步行进站、枢纽接驳、居民接驳和诱增需求都遵循这个比例。
                    if service < 1. {
                        q *= service; q_h *= service; p_mc *= service;
                        f_m *= service; r_sh *= service; r_m *= service;
                    }
                    let metro_b = (f0 - hub_t) * q + hub_t * q_h;
                    let ind_m = ind * p_mc;
                    let f_tot = f0 + ind;
                    let m_w = metro_b + ind_m;
                    let metro = m_w + f_m + r_m;
                    if bs >= 0 && m_w > 0. {
                        for qq in 0..n_ch {
                            add_f32(&mut self.ds, ch_a[qq] * n_st + ch_b[qq], m_w * ch_p[qq]);
                        }
                    }
                    if f_m > 0. {
                        add_f32(&mut self.ds, f_s * n_st + f_t, f_m);
                    }
                    if r_m > 0. {
                        add_f32(&mut self.ds, r_s * n_st + r_t, r_m);
                    }
                    let car = f_tot - metro;
                    let on_road = car + metro * road_keep;
                    if on_road > 0. {
                        add_f32(&mut self.car_dem, pi, on_road / occ * road_f);
                        set(&mut self.has_car, ho, 1);
                    }
                    self.s_out[0] += f_tot;
                    self.s_out[1] += metro;
                    self.s_out[2] += car;
                    let mut t_car = if bg_share > 0. {
                        (1. - bg_share) * (ct + car_access) + bg_share * t_bg
                    } else {
                        ct + car_access
                    };
                    if s_b > 0. {
                        t_car = (1. - s_b) * t_car + s_b * t_bg_l;
                        let nb = car * s_b;
                        if !pred_mode {
                            add_f32(&mut self.z_bg_r, ho, nb * (1. - bg_ff));
                            add_f32(&mut self.z_bg_f, ho, nb * bg_ff);
                            add_f32(&mut self.bg_ds, bg_pair as usize, nb);
                        }
                        self.bg_s[0] += nb;
                        self.bg_s[1] += nb * bg_ff;
                        self.bg_s[2] += nb * bg_km;
                    }
                    self.s_out[3] += car * t_car + m_w * m_time + f_m * f_time + r_m * r_time;
                    self.s_out[4] += car * t_car;
                    self.s_out[5] += m_w * m_time + f_m * f_time + r_m * r_time;
                    self.s_out[6] += m_w * fare + f_m * f_fare + r_m * r_fare;
                    self.s_out[7] += car * ck;
                    self.s_out[8] += on_road / occ * ck * road_f;
                    let cw = comp[HW] / f0;
                    if cw > 0. {
                        let mb = f0 * q;
                        let rb = f0 * r_sh;
                        let tc = ((f0 - mb - rb) * t_car + mb * m_time + rb * r_time) * cw;
                        self.s_out[9] += comp[HW];
                        self.s_out[10] += tc;
                        if !pred_mode {
                            add_f32(&mut self.z_cw, ho, comp[HW]);
                            add_f32(&mut self.z_ct, ho, tc);
                        }
                    }
                    let (c0, c1, c2, c3, c4, c5) = (comp[0], comp[1], comp[2], comp[3], comp[4], comp[5]);
                    let q_r = q + r_sh;
                    let p5_q = if hub_t > 0. { q_h } else { q_r };
                    if c0 != 0. { self.p_t[0] += c0; self.p_m[0] += c0 * q_r; }
                    if c1 != 0. { self.p_t[1] += c1; self.p_m[1] += c1 * q_r; }
                    if c2 != 0. { self.p_t[2] += c2; self.p_m[2] += c2 * q_r; }
                    if c3 != 0. { self.p_t[3] += c3; self.p_m[3] += c3 * q_r; }
                    if c4 != 0. { self.p_t[4] += c4; self.p_m[4] += c4 * q_r; }
                    if c5 != 0. { self.p_t[5] += c5; self.p_m[5] += c5 * p5_q + f_m; }
                    if ind > 0. {
                        self.p_t[SH] += ind_sh;
                        self.p_t[LZ] += ind_lz;
                        self.p_m[SH] += ind_sh * p_mc;
                        self.p_m[LZ] += ind_lz * p_mc;
                        self.s_out[11] += ind;
                        self.s_out[12] += ind_m;
                    }
                    if !pred_mode {
                        add_f32(&mut self.z_trips, ho, f_tot);
                        add_f32(&mut self.z_metro, ho, metro);
                        if o < z && d < z {
                            let zjd = get(&self.z_j, d) as f64;
                            add_f32(&mut self.z_access, o, zjd * (-gt_best / 30.).exp());
                        }
                        let key = (get(&self.blocks, ho) as usize) * b_dim + (get(&self.blocks, hd) as usize);
                        add_f32(&mut self.des_tot, key, f_tot);
                        add_f32(&mut self.des_metro, key, metro);
                        if is_out {
                            if d < z {
                                if c0 != 0. { add_f32(&mut self.z_dest, d, c0); add_f32(&mut self.z_dest_m, d, c0 * q_r); }
                                if c1 != 0. { add_f32(&mut self.z_dest, z + d, c1); add_f32(&mut self.z_dest_m, z + d, c1 * q_r); }
                                if c2 != 0. { add_f32(&mut self.z_dest, 2 * z + d, c2); add_f32(&mut self.z_dest_m, 2 * z + d, c2 * q_r); }
                                if c3 != 0. { add_f32(&mut self.z_dest, 3 * z + d, c3); add_f32(&mut self.z_dest_m, 3 * z + d, c3 * q_r); }
                                if c4 != 0. { add_f32(&mut self.z_dest, 4 * z + d, c4); add_f32(&mut self.z_dest_m, 4 * z + d, c4 * q_r); }
                                if c5 != 0. { add_f32(&mut self.z_dest, 5 * z + d, c5); add_f32(&mut self.z_dest_m, 5 * z + d, c5 * p5_q + f_m); }
                                if ind > 0. {
                                    add_f32(&mut self.z_dest, SH * z + d, ind_sh);
                                    add_f32(&mut self.z_dest, LZ * z + d, ind_lz);
                                    add_f32(&mut self.z_dest_m, SH * z + d, ind_sh * p_mc);
                                    add_f32(&mut self.z_dest_m, LZ * z + d, ind_lz * p_mc);
                                }
                            } else {
                                let fi = d - z;
                                let fb = fi * NPK;
                                add_f32(&mut self.f_in, fi, f_tot);
                                add_f32(&mut self.f_in_m, fi, metro);
                                if c0 != 0. { add_f32(&mut self.f_p, fb, c0); add_f32(&mut self.f_pm, fb, c0 * q_r); }
                                if c1 != 0. { add_f32(&mut self.f_p, fb + 1, c1); add_f32(&mut self.f_pm, fb + 1, c1 * q_r); }
                                if c2 != 0. { add_f32(&mut self.f_p, fb + 2, c2); add_f32(&mut self.f_pm, fb + 2, c2 * q_r); }
                                if c3 != 0. { add_f32(&mut self.f_p, fb + 3, c3); add_f32(&mut self.f_pm, fb + 3, c3 * q_r); }
                                if c4 != 0. { add_f32(&mut self.f_p, fb + 4, c4); add_f32(&mut self.f_pm, fb + 4, c4 * q_r); }
                                if c5 != 0. { add_f32(&mut self.f_p, fb + 5, c5); add_f32(&mut self.f_pm, fb + 5, c5 * p5_q + f_m); }
                                if ind > 0. {
                                    add_f32(&mut self.f_p, fb + SH, ind_sh);
                                    add_f32(&mut self.f_p, fb + LZ, ind_lz);
                                    add_f32(&mut self.f_pm, fb + SH, ind_sh * p_mc);
                                    add_f32(&mut self.f_pm, fb + LZ, ind_lz * p_mc);
                                }
                            }
                        } else if o >= z {
                            let fi = o - z;
                            add_f32(&mut self.f_out, fi, f_tot);
                            add_f32(&mut self.f_out_m, fi, metro);
                        }
                    } else if is_out && d >= z {
                        let fi = d - z;
                        add_f32(&mut self.f_in, fi, f_tot);
                        add_f32(&mut self.f_in_m, fi, metro);
                    } else if !is_out && o >= z {
                        let fi = o - z;
                        add_f32(&mut self.f_out, fi, f_tot);
                        add_f32(&mut self.f_out_m, fi, metro);
                    }
                }
            }
        }
        true
    }
}

thread_local! {
    static OD: RefCell<Option<OdState>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn init_basis(z: usize, nz: usize, b: usize, n_od: usize, n_skim: usize, n_ck: usize) -> i32 {
    if z == 0 || nz < z || b == 0 {
        return 0;
    }
    OD.with_borrow_mut(|o| *o = Some(OdState::new(z, nz, b, n_od, n_skim, n_ck)));
    1
}

#[no_mangle]
pub extern "C" fn set_acc(has_acc: i32, acc_nz: usize, total_zl: usize, has_feed: i32) -> i32 {
    OD.with_borrow_mut(|o| o.as_mut().is_some_and(|s| s.set_acc(has_acc != 0, acc_nz, total_zl, has_feed != 0)) as i32)
}

#[no_mangle]
pub extern "C" fn set_dynamic_sizes(n_st: usize, bg_nb: usize, fare_len: usize, ch_len: usize) -> i32 {
    OD.with_borrow_mut(|o| o.as_mut().is_some_and(|s| s.set_dynamic_sizes(n_st, bg_nb, fare_len, ch_len)) as i32)
}

#[no_mangle]
pub extern "C" fn ptr(field: u32) -> usize {
    OD.with_borrow_mut(|o| {
        let Some(s) = o else { return 0; };
        match field {
            // Basis (0..14)
            0 => s.od_start.as_mut_ptr() as usize,
            1 => s.od_dest.as_mut_ptr() as usize,
            2 => s.t0.as_mut_ptr() as usize,
            3 => s.t1.as_mut_ptr() as usize,
            4 => s.t2.as_mut_ptr() as usize,
            5 => s.t3.as_mut_ptr() as usize,
            6 => s.t4.as_mut_ptr() as usize,
            7 => s.t5.as_mut_ptr() as usize,
            8 => s.host_z.as_mut_ptr() as usize,
            9 => s.nx.as_mut_ptr() as usize,
            10 => s.ny.as_mut_ptr() as usize,
            11 => s.blocks.as_mut_ptr() as usize,
            12 => s.pk_o.as_mut_ptr() as usize,
            13 => s.pk_r.as_mut_ptr() as usize,
            14 => s.ck_r.as_mut_ptr() as usize,
            // Acc (15..21)
            15 => s.z_cov.as_mut_ptr() as usize,
            16 => s.zl_start.as_mut_ptr() as usize,
            17 => s.zl_s.as_mut_ptr() as usize,
            18 => s.zl_w.as_mut_ptr() as usize,
            19 => s.zl_p.as_mut_ptr() as usize,
            20 => s.z_feed_s.as_mut_ptr() as usize,
            21 => s.z_feed_d.as_mut_ptr() as usize,
            // Dynamic inputs (22..42)
            22 => s.co.as_mut_ptr() as usize,
            23 => s.cr.as_mut_ptr() as usize,
            24 => s.params_f64.as_mut_ptr() as usize,
            25 => s.params_i32.as_mut_ptr() as usize,
            26 => s.fare_tab.as_mut_ptr() as usize,
            27 => s.sk_t.as_mut_ptr() as usize,
            28 => s.sk_k.as_mut_ptr() as usize,
            29 => s.z_j.as_mut_ptr() as usize,
            30 => s.fac_we.as_mut_ptr() as usize,
            31 => s.habit.as_mut_ptr() as usize,
            32 => s.hub_eligible.as_mut_ptr() as usize,
            33 => s.gt_s.as_mut_ptr() as usize,
            34 => s.tm_s.as_mut_ptr() as usize,
            35 => s.km_s.as_mut_ptr() as usize,
            36 => s.bg_g.as_mut_ptr() as usize,
            37 => s.bg_a.as_mut_ptr() as usize,
            38 => s.bg_f.as_mut_ptr() as usize,
            39 => s.bg_km.as_mut_ptr() as usize,
            40 => s.bg_zs.as_mut_ptr() as usize,
            41 => s.bg_zg.as_mut_ptr() as usize,
            42 => s.bg_zt.as_mut_ptr() as usize,
            // Outputs (50..74)
            50 => s.car_dem.as_mut_ptr() as usize,
            51 => s.has_car.as_mut_ptr() as usize,
            52 => s.s_out.as_mut_ptr() as usize,
            53 => s.p_t.as_mut_ptr() as usize,
            54 => s.p_m.as_mut_ptr() as usize,
            55 => s.z_trips.as_mut_ptr() as usize,
            56 => s.z_metro.as_mut_ptr() as usize,
            57 => s.z_access.as_mut_ptr() as usize,
            58 => s.z_cw.as_mut_ptr() as usize,
            59 => s.z_ct.as_mut_ptr() as usize,
            60 => s.des_tot.as_mut_ptr() as usize,
            61 => s.des_metro.as_mut_ptr() as usize,
            62 => s.z_dest.as_mut_ptr() as usize,
            63 => s.z_dest_m.as_mut_ptr() as usize,
            64 => s.f_in.as_mut_ptr() as usize,
            65 => s.f_in_m.as_mut_ptr() as usize,
            66 => s.f_out.as_mut_ptr() as usize,
            67 => s.f_out_m.as_mut_ptr() as usize,
            68 => s.f_p.as_mut_ptr() as usize,
            69 => s.f_pm.as_mut_ptr() as usize,
            70 => s.ds.as_mut_ptr() as usize,
            71 => s.z_bg_r.as_mut_ptr() as usize,
            72 => s.z_bg_f.as_mut_ptr() as usize,
            73 => s.bg_ds.as_mut_ptr() as usize,
            74 => s.bg_s.as_mut_ptr() as usize,
            _ => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn solve() -> i32 {
    OD.with_borrow_mut(|o| o.as_mut().is_some_and(|s| s.solve()) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic_mode_choice_and_pred_mode_match() {
        let mut s = OdState::new(2, 2, 1, 1, 2, 2);
        s.od_start.copy_from_slice(&[0, 1, 1]);
        s.od_dest.copy_from_slice(&[1]);
        s.t0.copy_from_slice(&[100.]);
        s.host_z.copy_from_slice(&[0, 1]);
        s.nx.copy_from_slice(&[0., 10.]);
        s.ny.copy_from_slice(&[0., 0.]);
        s.blocks.copy_from_slice(&[0, 0]);
        s.pk_o.copy_from_slice(&[0]);
        s.pk_r.copy_from_slice(&[1]);
        s.ck_r.copy_from_slice(&[1]);
        s.co[0] = 1.0;
        s.cr[0] = 0.5;
        s.sk_t.copy_from_slice(&[20., 20.]);
        s.sk_k.copy_from_slice(&[5., 5.]);
        s.z_j.copy_from_slice(&[10., 20.]);
        s.params_f64[0] = 0.25; // kmPerCell
        s.params_f64[1] = 1.0; // cpk
        s.params_f64[2] = 2.0; // park
        s.params_f64[3] = 30.0; // vot
        s.params_f64[4] = 5.0; // carAccess
        s.params_f64[5] = 2.0; // walkW
        s.params_f64[6] = 1.3; // occ
        s.params_f64[7] = 0.1; // theta
        s.params_f64[8] = 2.0; // fareFlat
        s.params_f64[20] = 0.2; // stTh
        s.params_f64[21] = 12.0; // stGap
        s.fare_tab[0] = 4.0;
        assert!(s.set_acc(true, 2, 2, false));
        s.z_cov.copy_from_slice(&[1., 1.]);
        s.zl_start.copy_from_slice(&[0, 1, 2]);
        s.zl_s.copy_from_slice(&[0, 1]);
        s.zl_w.copy_from_slice(&[3., 3.]);
        s.zl_p.copy_from_slice(&[1., 1.]);
        assert!(s.set_dynamic_sizes(2, 0, 1, 6));
        s.gt_s.copy_from_slice(&[0., 10., 10., 0.]);
        s.tm_s.copy_from_slice(&[0., 8., 8., 0.]);
        s.km_s.copy_from_slice(&[0., 4., 4., 0.]);
        s.params_i32[2] = 1; // accOk
        s.params_i32[3] = 0; // full mode
        assert!(s.solve());
        let s_full = s.s_out;
        let ds_full = s.ds.clone();
        s.params_i32[3] = 1; // pred mode
        assert!(s.solve());
        assert_eq!(s.s_out, s_full);
        assert_eq!(s.ds, ds_full);
        assert!(s_full[1] > 0. && s_full[2] > 0.);
    }
}
