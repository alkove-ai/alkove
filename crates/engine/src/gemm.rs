// out[i][j] = sum over k of a(i, k) * b[k][j] from 0.0, one product after another in k order: the same bits for any tile, lane or target.
#![allow(clippy::needless_range_loop)]

#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
use crate::simd::F32x4 as Vector;
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
use crate::simd::F32x8 as Vector;

pub static ZERO: f32 = 0.0;
const LANES: usize = core::mem::size_of::<Vector>() / core::mem::size_of::<f32>();
pub const PANEL: usize = 2 * LANES;
// Dynamic matmul's scratch space is reserved by the model writer in panels of eight.
pub const SCRATCH_PANEL: usize = 8;

// row i of a for one segment of k: element kk at p + kk * s (s = 0 and p = &ZERO for a row of zeros)
#[derive(Clone, Copy)]
pub struct Row {
    pub p: *const f32,
    pub s: isize,
}

pub const NO_ROW: Row = Row { p: &ZERO as *const f32, s: 0 };

// b repacked when the model loads: columns by panels, each panel contiguous over k, zeros past n
pub fn pack(b: &[f32], k: usize, n: usize, ldb: usize, c0: usize) -> Vec<f32> {
    let panels = n.div_ceil(PANEL);
    let mut out = vec![0f32; panels * k * PANEL];
    for q in 0..panels {
        for kk in 0..k {
            for l in 0..PANEL {
                let j = q * PANEL + l;
                if j < n {
                    out[(q * k + kk) * PANEL + l] = b[kk * ldb + c0 + j];
                }
            }
        }
    }
    out
}

pub enum Packed {
    Float(Vec<f32>),
    I8(crate::gemm_i8::Matrix),
}

impl Packed {
    pub fn new(weight: &crate::format::Weight, k: usize, n: usize, ldb: usize, c0: usize) -> Self {
        if k == 0 || n == 0 {
            return Self::Float(Vec::new());
        }
        match weight {
            crate::format::Weight::Float(w) => Self::Float(pack(w, k, n, ldb, c0)),
            crate::format::Weight::I8(w) => Self::I8(crate::gemm_i8::Matrix::pack(w, k, n, ldb, c0)),
        }
    }

    pub unsafe fn run(&self, src: &impl Source, m: usize, k: usize, n: usize, out: Output<impl Fn(usize) -> *mut f32>) {
        match self {
            Self::Float(b) => run(src, m, b, k, n, out),
            Self::I8(b) => b.run(src, m, k, n, &out),
        }
    }
}

// k runs over segments (one for a matrix, one per tap for a convolution); each gives the rows of a and where it starts in k
pub trait Source {
    fn segs(&self) -> usize;
    // fills rows[r] for rows i0 + r, returns the segment's first k and its length
    unsafe fn seg(&self, s: usize, i0: usize, rows: &mut [Row]) -> (usize, usize);
}

// R rows by P panels, each panel holding V vectors of output columns.
#[inline(always)]
unsafe fn tile<const R: usize, const P: usize, const V: usize>(k: usize, rows: &[Row; R], b: [*const f32; P], acc: &mut [[[Vector; V]; P]; R]) {
    for kk in 0..k {
        if R == 1 {
            let a = Vector::splat(*rows[0].p.offset(kk as isize * rows[0].s));
            for p in 0..P {
                for h in 0..V {
                    acc[0][p][h] = a.mul_add(Vector::load(b[p].add(kk * (V * LANES) + LANES * h)), acc[0][p][h]);
                }
            }
            continue;
        }
        let mut bv = [[Vector::splat(0.0); V]; P];
        for p in 0..P {
            for h in 0..V {
                bv[p][h] = Vector::load(b[p].add(kk * (V * LANES) + LANES * h));
            }
        }
        for r in 0..R {
            let a = Vector::splat(*rows[r].p.offset(kk as isize * rows[r].s));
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
unsafe fn tile4<const R: usize, const P: usize, const V: usize>(k: usize, row: Row, b: [*const f32; P], acc: &mut [[[Vector; V]; P]; R]) {
    for kk in 0..k {
        let mut bv = [[Vector::splat(0.0); V]; P];
        for p in 0..P {
            for h in 0..V {
                bv[p][h] = Vector::load(b[p].add(kk * (V * LANES) + LANES * h));
            }
        }
        let lanes = Vector::four_rows(row.p.offset(kk as isize * row.s));
        for r in 0..4 {
            for p in 0..P {
                for h in 0..V {
                    acc[r][p][h] = lanes[r].mul_add(bv[p][h], acc[r][p][h]);
                }
            }
        }
    }
}

// Each output row starts at row(i); adjacent columns are stride floats apart.
pub struct Output<F> {
    pub row: F,
    pub stride: usize,
}

pub const SEGS: usize = 16;

#[inline(always)]
unsafe fn panels<const R: usize, const P: usize, const V: usize>(segs: &[(usize, usize, [Row; R])], i0: usize, q0: usize, b: *const f32, k: usize, n: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
    let mut acc = [[[Vector::splat(0.0); V]; P]; R];
    for (k0, len, rows) in segs {
        if *len == 0 {
            continue;
        }
        let mut bp = [b; P];
        for (p, x) in bp.iter_mut().enumerate() {
            *x = b.add(((q0 + p) * k + k0) * (V * LANES));
        }
        if R == 4 && (1..4).all(|r| rows[r].p == rows[0].p.wrapping_add(r) && rows[r].s == rows[0].s) {
            tile4::<R, P, V>(*len, rows[0], bp, &mut acc);
        } else {
            tile::<R, P, V>(*len, rows, bp, &mut acc);
        }
    }
    for r in 0..R {
        let row = (out.row)(i0 + r);
        for p in 0..P {
            for h in 0..V {
                let col = ((q0 + p) * V + h) * LANES;
                let value = acc[r][p][h];
                if out.stride == 1 && col + LANES <= n {
                    value.store(row.add(col));
                } else {
                    let mut lanes = [0f32; LANES];
                    value.store(lanes.as_mut_ptr());
                    for (l, &x) in lanes.iter().take(n.saturating_sub(col)).enumerate() {
                        *row.add((col + l) * out.stride) = x;
                    }
                }
            }
        }
    }
}

pub(super) unsafe fn segments<const R: usize>(src: &impl Source, i0: usize, segs: &mut [(usize, usize, [Row; R]); SEGS]) -> usize {
    let count = src.segs();
    assert!(count <= SEGS, "more than {SEGS} segments");
    for (s, seg) in segs.iter_mut().enumerate().take(count) {
        let (k0, len) = src.seg(s, i0, &mut seg.2);
        seg.0 = k0;
        seg.1 = len;
    }
    count
}

// the rows of every segment once per tile of rows, then every panel of columns against them
#[inline(always)]
unsafe fn rows<const R: usize, const V: usize, S: Source>(src: &S, i0: usize, b: *const f32, k: usize, n: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
    let mut segs = [(0usize, 0usize, [NO_ROW; R]); SEGS];
    let count = segments(src, i0, &mut segs);
    let segs = &segs[..count];
    let total = n.div_ceil(V * LANES);
    let mut q = 0;
    if R == 1 {
        while q + 4 <= total {
            panels::<R, 4, V>(segs, i0, q, b, k, n, out);
            q += 4;
        }
    }
    // 16 accumulators where there are 32 registers
    if cfg!(target_arch = "aarch64") && R == 4 {
        while q + 2 <= total {
            panels::<R, 2, V>(segs, i0, q, b, k, n, out);
            q += 2;
        }
    }
    while q < total {
        panels::<R, 1, V>(segs, i0, q, b, k, n, out);
        q += 1;
    }
}

unsafe fn span<const V: usize, S: Source>(src: &S, i0: usize, i1: usize, b: &[f32], k: usize, n: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
    let mut i = i0;
    while i < i1 {
        match i1 - i {
            1 => rows::<1, V, S>(src, i, b.as_ptr(), k, n, out),
            2 => rows::<2, V, S>(src, i, b.as_ptr(), k, n, out),
            3 => rows::<3, V, S>(src, i, b.as_ptr(), k, n, out),
            _ => rows::<4, V, S>(src, i, b.as_ptr(), k, n, out),
        }
        i += (i1 - i).min(4);
    }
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
pub unsafe fn run<S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: Output<impl Fn(usize) -> *mut f32>) {
    run_packed::<2, _>(src, m, b, k, n, out);
}

pub unsafe fn run_scratch<S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: Output<impl Fn(usize) -> *mut f32>) {
    run_packed::<{ SCRATCH_PANEL / LANES }, _>(src, m, b, k, n, out);
}

unsafe fn run_packed<const V: usize, S: Source>(src: &S, m: usize, b: &[f32], k: usize, n: usize, out: Output<impl Fn(usize) -> *mut f32>) {
    let width = V * LANES;
    debug_assert_eq!(b.len(), n.div_ceil(width) * k * width);
    row_parts(m, k, n, |start, end| span::<V, _>(src, start, end, b, k, n, &out));
}

// The caller guarantees disjoint output rows and read-only inputs for concurrent parts.
pub(super) unsafe fn row_parts(m: usize, k: usize, n: usize, rows: impl Fn(usize, usize)) {
    let threads = crate::pool::threads().min(m / MIN_ROWS);
    if threads > 1 && m * k * n >= MIN_PAR {
        let rows = Apart(rows);
        crate::pool::run(threads, m.div_ceil(4), &|p| (rows.get())(4 * p, (4 * (p + 1)).min(m)));
    } else {
        rows(0, m);
    }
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
            unsafe { run(&src, m, &packed, k, n, Output { row: |i| o.get().add(i * n), stride: 1 }) };
            outs.push(out.iter().map(|v| v.to_bits()).collect::<Vec<u32>>());
        }
        crate::pool::set_threads(1);
        assert_eq!(outs[0], outs[1]);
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
                    unsafe { run(&src, m, &packed, k, n, Output { row: |i| o.get().add(i * n), stride: 1 }) };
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
                            *ov = crate::simd::madd(x, bv, *ov);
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
