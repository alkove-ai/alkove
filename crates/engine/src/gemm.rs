// out[i][j] = sum over k of a(i, k) * b[k][j] from 0.0, one product after another in k order: the same bits for any tile, lane or target.
#![allow(clippy::needless_range_loop)]

#[cfg(target_arch = "x86_64")]
use crate::simd::F32x8;
use crate::simd::{F32x4, Lanes};

pub static ZERO: f32 = 0.0;
// columns per panel of `run8`'s b, the layout `matmul` packs in its scratch
pub const PANEL: usize = 8;

// row i of a for one segment of k: element kk at p + kk * s (s = 0 and p = &ZERO for a row of zeros)
#[derive(Clone, Copy)]
pub struct Row {
    pub p: *const f32,
    pub s: isize,
}

pub const NO_ROW: Row = Row { p: &ZERO as *const f32, s: 0 };

// the AVX2 kernel: the lanes are columns, so the width leaves every sum's order as it was
#[inline(always)]
fn wide() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

// columns per panel of `pack`
pub fn panel() -> usize {
    if wide() {
        2 * PANEL
    } else {
        PANEL
    }
}

// b repacked when the model loads: columns by panels, each panel contiguous over k, zeros past n
pub fn pack(b: &[f32], k: usize, n: usize, ldb: usize, c0: usize) -> Vec<f32> {
    pack_by(b, k, n, ldb, c0, panel())
}

fn pack_by(b: &[f32], k: usize, n: usize, ldb: usize, c0: usize, w: usize) -> Vec<f32> {
    let panels = n.div_ceil(w);
    let mut out = vec![0f32; panels * k * w];
    for q in 0..panels {
        for kk in 0..k {
            for l in 0..w {
                let j = q * w + l;
                if j < n {
                    out[(q * k + kk) * w + l] = b[kk * ldb + c0 + j];
                }
            }
        }
    }
    out
}

// where out[i][j] goes: one element at a time, or a whole row of contiguous columns
pub trait Out {
    unsafe fn put(&self, i: usize, j: usize, v: f32);
    fn row(&self, _i: usize) -> Option<*mut f32> {
        None
    }
}

impl<F: Fn(usize, usize, f32) + ?Sized> Out for F {
    #[inline(always)]
    unsafe fn put(&self, i: usize, j: usize, v: f32) {
        self(i, j, v)
    }
}

// row i's columns contiguous from row(i)
pub struct Contig<F: Fn(usize) -> *mut f32>(pub F);

impl<F: Fn(usize) -> *mut f32> Out for Contig<F> {
    #[inline(always)]
    unsafe fn put(&self, i: usize, j: usize, v: f32) {
        *(self.0)(i).add(j) = v
    }
    #[inline(always)]
    fn row(&self, i: usize) -> Option<*mut f32> {
        Some((self.0)(i))
    }
}

// k runs over segments (one for a matrix, one per tap for a convolution); each gives the rows of a and where it starts in k
pub trait Source {
    fn segs(&self) -> usize;
    // fills rows[r] for rows i0 + r, returns the segment's first k and its length
    unsafe fn seg(&self, s: usize, i0: usize, rows: &mut [Row]) -> (usize, usize);
}

// R rows by P panels of V vectors: acc[r][p][h] holds columns ((q0 + p) * V + h) * L::N onwards
#[inline(always)]
unsafe fn tile<L: Lanes, const R: usize, const P: usize, const V: usize>(k: usize, rows: &[Row; R], b: [*const f32; P], acc: &mut [[[L; V]; P]; R]) {
    let w = V * L::N;
    for kk in 0..k {
        if R == 1 {
            let a = L::splat(*rows[0].p.offset(kk as isize * rows[0].s));
            for p in 0..P {
                for h in 0..V {
                    acc[0][p][h] = a.mul_add(L::load(b[p].add(kk * w + L::N * h)), acc[0][p][h]);
                }
            }
            continue;
        }
        let mut bv = [[L::splat(0.0); V]; P];
        for p in 0..P {
            for h in 0..V {
                bv[p][h] = L::load(b[p].add(kk * w + L::N * h));
            }
        }
        for r in 0..R {
            let a = L::splat(*rows[r].p.offset(kk as isize * rows[r].s));
            for p in 0..P {
                for h in 0..V {
                    acc[r][p][h] = a.mul_add(bv[p][h], acc[r][p][h]);
                }
            }
        }
    }
}

// four rows that are four consecutive elements: one load for the four, then each lane broadcast
#[inline(always)]
unsafe fn tile4<L: Lanes, const P: usize, const V: usize>(k: usize, row: Row, b: [*const f32; P], acc: &mut [[[L; V]; P]; 4]) {
    let w = V * L::N;
    for kk in 0..k {
        let mut bv = [[L::splat(0.0); V]; P];
        for p in 0..P {
            for h in 0..V {
                bv[p][h] = L::load(b[p].add(kk * w + L::N * h));
            }
        }
        let lanes = L::four(row.p.offset(kk as isize * row.s));
        for r in 0..4 {
            for p in 0..P {
                for h in 0..V {
                    acc[r][p][h] = lanes[r].mul_add(bv[p][h], acc[r][p][h]);
                }
            }
        }
    }
}

pub const SEGS: usize = 16;

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn panels<L: Lanes, const R: usize, const P: usize, const V: usize>(segs: &[(usize, usize, [Row; R])], i0: usize, q0: usize, b: *const f32, k: usize, n: usize, out: &impl Out) {
    let w = V * L::N;
    let mut acc = [[[L::splat(0.0); V]; P]; R];
    for (k0, len, rows) in segs {
        if *len == 0 {
            continue;
        }
        let mut bp = [b; P];
        for (p, x) in bp.iter_mut().enumerate() {
            *x = b.add(((q0 + p) * k + k0) * w);
        }
        if R == 4 && (1..4).all(|r| rows[r].p == rows[0].p.wrapping_add(r) && rows[r].s == rows[0].s) {
            tile4::<L, P, V>(*len, rows[0], bp, &mut *(&mut acc as *mut [[[L; V]; P]; R] as *mut [[[L; V]; P]; 4]));
        } else {
            tile::<L, R, P, V>(*len, rows, bp, &mut acc);
        }
    }
    let mut lanes = [0f32; 8];
    for r in 0..R {
        let row = out.row(i0 + r);
        for p in 0..P {
            for h in 0..V {
                let j0 = (q0 + p) * w + L::N * h;
                match row {
                    Some(o) if j0 + L::N <= n => acc[r][p][h].store(o.add(j0)),
                    _ => {
                        acc[r][p][h].store(lanes.as_mut_ptr());
                        for (l, &x) in lanes[..L::N].iter().enumerate() {
                            if j0 + l < n {
                                out.put(i0 + r, j0 + l, x);
                            }
                        }
                    }
                }
            }
        }
    }
}

// the rows of every segment once per tile of rows, then every panel of columns against them
#[inline(always)]
unsafe fn rows<L: Lanes, const R: usize, const V: usize, S: Source>(src: &S, i0: usize, b: *const f32, k: usize, n: usize, out: &impl Out) {
    let count = src.segs();
    assert!(count <= SEGS, "more than {SEGS} segments");
    let mut segs = [(0usize, 0usize, [NO_ROW; R]); SEGS];
    for (s, seg) in segs.iter_mut().enumerate().take(count) {
        let (k0, len) = src.seg(s, i0, &mut seg.2);
        seg.0 = k0;
        seg.1 = len;
    }
    let segs = &segs[..count];
    let total = n.div_ceil(V * L::N);
    let mut q = 0;
    if R == 1 {
        while q + 4 <= total {
            panels::<L, R, 4, V>(segs, i0, q, b, k, n, out);
            q += 4;
        }
    }
    // 16 accumulators where there are 32 registers
    if cfg!(target_arch = "aarch64") && R == 4 {
        while q + 2 <= total {
            panels::<L, R, 2, V>(segs, i0, q, b, k, n, out);
            q += 2;
        }
    }
    while q < total {
        panels::<L, R, 1, V>(segs, i0, q, b, k, n, out);
        q += 1;
    }
}

#[inline(always)]
unsafe fn span<L: Lanes, const V: usize, S: Source>(src: &S, i0: usize, i1: usize, b: &[f32], k: usize, n: usize, out: &impl Out) {
    let mut i = i0;
    while i < i1 {
        match i1 - i {
            1 => rows::<L, 1, V, S>(src, i, b.as_ptr(), k, n, out),
            2 => rows::<L, 2, V, S>(src, i, b.as_ptr(), k, n, out),
            3 => rows::<L, 3, V, S>(src, i, b.as_ptr(), k, n, out),
            _ => rows::<L, 4, V, S>(src, i, b.as_ptr(), k, n, out),
        }
        i += (i1 - i).min(4);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn span_avx2<const V: usize, S: Source>(src: &S, i0: usize, i1: usize, b: &[f32], k: usize, n: usize, out: &impl Out) {
    span::<F32x8, V, S>(src, i0, i1, b, k, n, out)
}

// b packed by panels of w columns
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(target_arch = "x86_64"), allow(unused_variables))]
#[inline(never)]
unsafe fn span_by<S: Source>(src: &S, i0: usize, i1: usize, b: &[f32], k: usize, n: usize, out: &impl Out, w: usize) {
    #[cfg(target_arch = "x86_64")]
    if wide() {
        return if w == PANEL { span_avx2::<1, S>(src, i0, i1, b, k, n, out) } else { span_avx2::<2, S>(src, i0, i1, b, k, n, out) };
    }
    span::<F32x4, 2, S>(src, i0, i1, b, k, n, out)
}

// below this many products a part costs less than handing it to another thread
const MIN_PAR: usize = 1 << 16;
const MIN_ROWS: usize = 8;

pub struct Apart<T>(pub T);

// Safety: the parts write disjoint rows of the output and only read the rest.
unsafe impl<T> Sync for Apart<T> {}

impl<T> Apart<T> {
    // through a method, so that a closure captures the whole wrapper and not its fields
    pub fn get(&self) -> &T {
        &self.0
    }
}

// Safety: every row the source hands out is readable over its segment; b is `pack` of a k by n matrix.
pub unsafe fn run<S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: impl Out) {
    run_by(src, m, b, k, n, out, panel());
}

// as `run`, b packed by panels of PANEL columns
pub unsafe fn run8<S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: impl Out) {
    run_by(src, m, b, k, n, out, PANEL);
}

unsafe fn run_by<S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: impl Out, w: usize) {
    debug_assert_eq!(b.len(), n.div_ceil(w) * k * w);
    let threads = crate::pool::threads().min(m / MIN_ROWS);
    if threads > 1 && m * k * n >= MIN_PAR {
        // parts of four rows, taken as threads free up: a slower core takes fewer
        let step = 4;
        let ctx = Apart((src, &out, b));
        let part = |p: usize| {
            let &(src, out, b) = ctx.get();
            span_by(src, p * step, ((p + 1) * step).min(m), b, k, n, out, w)
        };
        crate::pool::run(threads, m.div_ceil(step), &part);
        return;
    }
    span_by(src, 0, m, b, k, n, &out, w);
}

// rows anywhere, one segment: row i is rows(i)
pub struct Rows<F: Fn(usize) -> Row> {
    pub rows: F,
    pub k: usize,
}

impl<F: Fn(usize) -> Row> Source for Rows<F> {
    fn segs(&self) -> usize {
        1
    }

    #[inline(always)]
    unsafe fn seg(&self, _: usize, i0: usize, rows: &mut [Row]) -> (usize, usize) {
        for (r, row) in rows.iter_mut().enumerate() {
            *row = (self.rows)(i0 + r);
        }
        (0, self.k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_give_the_same_bits() {
        let (m, k, n) = (37usize, 96usize, 144usize);
        let a: Vec<f32> = (0..m * k).map(|i| ((i * 7919 % 1000) as f32 - 500.0) * 1e-3).collect();
        let b: Vec<f32> = (0..k * n).map(|i| ((i * 104_729 % 997) as f32 - 498.0) * 1e-3).collect();
        let packed = pack(&b, k, n, n, 0);
        let src = Rows { rows: |i: usize| Row { p: unsafe { a.as_ptr().add(i * k) }, s: 1 }, k };
        let mut outs = Vec::new();
        for t in [1, 4] {
            crate::pool::set_threads(t);
            let mut out = vec![0f32; m * n];
            let o = Apart(out.as_mut_ptr());
            unsafe { run(&src, m, &packed, k, n, |i, j, v| *o.get().add(i * n + j) = v) };
            outs.push(out.iter().map(|v| v.to_bits()).collect::<Vec<u32>>());
        }
        crate::pool::set_threads(1);
        assert_eq!(outs[0], outs[1]);
    }

    #[test]
    fn every_width_gives_the_same_bits() {
        let (m, k, n) = (13usize, 70usize, 37usize);
        let a: Vec<f32> = (0..m * k).map(|i| ((i * 7919 % 1000) as f32 - 500.0) * 1e-3).collect();
        let b: Vec<f32> = (0..k * n).map(|i| ((i * 104_729 % 997) as f32 - 498.0) * 1e-3).collect();
        let src = Rows { rows: |i: usize| Row { p: unsafe { a.as_ptr().add(i * k) }, s: 1 }, k };
        let narrow = pack_by(&b, k, n, n, 0, PANEL);
        type Out<'a> = &'a dyn Fn(usize, usize, f32);
        let bits = |f: &dyn Fn(Out)| {
            let mut out = vec![0f32; m * n];
            let o = Apart(out.as_mut_ptr());
            f(&|i, j, v| unsafe { *o.get().add(i * n + j) = v });
            out.iter().map(|v| v.to_bits()).collect::<Vec<u32>>()
        };
        let want = bits(&|out| unsafe { span::<F32x4, 2, _>(&src, 0, m, &narrow, k, n, &out) });
        assert_eq!(bits(&|out| unsafe { run(&src, m, &pack(&b, k, n, n, 0), k, n, out) }), want);
        assert_eq!(bits(&|out| unsafe { run8(&src, m, &narrow, k, n, out) }), want);
        let mut contig = vec![0f32; m * n];
        let o = Apart(contig.as_mut_ptr());
        unsafe { run(&src, m, &pack(&b, k, n, n, 0), k, n, Contig(|i| o.get().add(i * n))) };
        assert_eq!(contig.iter().map(|v| v.to_bits()).collect::<Vec<u32>>(), want);
    }

    #[test]
    #[ignore]
    fn speed() {
        for (m, k, n) in [(1usize, 192usize, 768usize), (1, 768, 192), (4, 192, 768), (117, 128, 384), (33, 48, 144)] {
            let a: Vec<f32> = (0..m * k).map(|i| (i % 7) as f32 * 0.1).collect();
            let b: Vec<f32> = (0..k * n).map(|i| (i % 5) as f32 * 0.01).collect();
            let packed = pack(&b, k, n, n, 0);
            let mut out = vec![0f32; m * n];
            let src = Rows { rows: |i: usize| Row { p: unsafe { a.as_ptr().add(i * k) }, s: 1 }, k };
            let reps = (200_000_000 / (m * k * n)).max(1);
            let t = std::time::Instant::now();
            for _ in 0..reps {
                {
                    let o = Apart(out.as_mut_ptr());
                    unsafe { run(&src, m, &packed, k, n, |i, j, v| *o.get().add(i * n + j) = v) };
                }
            }
            let s = t.elapsed().as_secs_f64();
            let mut axpy = vec![0f32; m * n];
            let t2 = std::time::Instant::now();
            for _ in 0..reps {
                for i in 0..m {
                    let o = &mut axpy[i * n..(i + 1) * n];
                    o.fill(0.0);
                    for kk in 0..k {
                        let x = a[i * k + kk];
                        for (ov, &bv) in o.iter_mut().zip(&b[kk * n..(kk + 1) * n]) {
                            *ov += x * bv;
                        }
                    }
                }
            }
            let s2 = t2.elapsed().as_secs_f64();
            assert_eq!(out, axpy);
            let g = (m * k * n * reps) as f64;
            println!("{m}x{k}x{n}: tiled {:.1} GMAC/s, axpy {:.1} GMAC/s", g / s / 1e9, g / s2 / 1e9);
        }
    }
}
