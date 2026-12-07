// Weight-only INT8. Each weight rounds to f32 before the activation multiply-add.
use crate::format::Int8;
use crate::gemm::{row_parts, segments, Output, Row, Source, NO_ROW, SEGS};
#[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
use crate::simd::F32x16 as Vector;
#[cfg(not(all(target_arch = "x86_64", any(target_feature = "avx2", target_feature = "avx512f"))))]
use crate::simd::F32x4 as Vector;
#[cfg(all(target_arch = "x86_64", target_feature = "avx2", not(target_feature = "avx512f")))]
use crate::simd::F32x8 as Vector;

const LANES: usize = size_of::<Vector>() / size_of::<f32>();

// The last panel is compact too. No padding bytes are read from the next row.
fn panel_width(remaining: usize) -> usize {
    if remaining >= 4 * LANES {
        4 * LANES
    } else if remaining >= 2 * LANES {
        2 * LANES
    } else {
        remaining.min(LANES)
    }
}

enum Params {
    Columns { scale: Vec<f32>, zero: Option<Vec<i8>> },
    // A valid .alk descriptor can change channel within k. Retain its original indexing.
    General { scale: Vec<f32>, zero: Vec<i8>, inner: usize, ldb: usize, c0: usize },
}

pub struct Matrix {
    codes: Vec<i8>,
    params: Params,
}

impl Matrix {
    pub fn pack(w: &Int8, k: usize, n: usize, ldb: usize, c0: usize) -> Self {
        let channels = w.scale.len();
        let mut codes = Vec::with_capacity(k * n);
        if channels != 1 && !ldb.is_multiple_of(channels * w.inner) {
            for i in 0..k {
                let start = i * ldb + c0;
                codes.extend_from_slice(&w.codes[start..start + n]);
            }
            return Self { codes, params: Params::General { scale: w.scale.clone(), zero: w.zero.to_vec(), inner: w.inner, ldb, c0 } };
        }

        let mut col = 0;
        while col < n {
            let width = panel_width(n - col);
            for i in 0..k {
                let start = i * ldb + c0 + col;
                codes.extend_from_slice(&w.codes[start..start + width]);
            }
            col += width;
        }

        let channel = |j: usize| ((c0 + j) / w.inner) % channels;
        let padded = n.next_multiple_of(LANES);
        let mut scale = vec![0.; padded];
        for (j, s) in scale[..n].iter_mut().enumerate() {
            *s = w.scale[channel(j)];
        }
        let zero = (0..n).any(|j| w.zero[channel(j)] != 0).then(|| {
            let mut z = vec![0; padded];
            for (j, v) in z[..n].iter_mut().enumerate() {
                *v = w.zero[channel(j)];
            }
            z
        });
        Self { codes, params: Params::Columns { scale, zero } }
    }

    pub unsafe fn run(&self, src: &impl Source, m: usize, k: usize, n: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
        match &self.params {
            Params::Columns { scale, zero } => {
                let b = Columns { codes: &self.codes, scale, zero: zero.as_deref().unwrap_or_default(), k, n };
                if zero.is_some() {
                    b.run::<true>(src, m, out);
                } else {
                    b.run::<false>(src, m, out);
                }
            }
            Params::General { scale, zero, inner, ldb, c0 } => {
                row_parts(m, k, n, |start, end| {
                    for i in start..end {
                        let mut segs = [(0, 0, [NO_ROW]); SEGS];
                        let count = segments(src, i, &mut segs);
                        let row = (out.row)(i);
                        for j in 0..n {
                            let mut sum = 0.;
                            for &(k0, len, [a]) in &segs[..count] {
                                for kk in 0..len {
                                    let ch = (((k0 + kk) * ldb + c0 + j) / inner) % scale.len();
                                    let w = (i32::from(self.codes[(k0 + kk) * n + j]) - i32::from(zero[ch])) as f32 * scale[ch];
                                    sum = crate::simd::madd(*a.p.offset(kk as isize * a.s), w, sum);
                                }
                            }
                            *row.add(j * out.stride) = sum;
                        }
                    }
                });
            }
        }
    }
}

struct Columns<'a> {
    codes: &'a [i8],
    scale: &'a [f32],
    zero: &'a [i8],
    k: usize,
    n: usize,
}

impl Columns<'_> {
    unsafe fn run<const ZERO_POINT: bool>(&self, src: &impl Source, m: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
        row_parts(m, self.k, self.n, |mut i, end| {
            while i < end {
                match end - i {
                    1 => self.rows::<1, ZERO_POINT>(src, i, out),
                    2 => self.rows::<2, ZERO_POINT>(src, i, out),
                    3 => self.rows::<3, ZERO_POINT>(src, i, out),
                    _ => self.rows::<4, ZERO_POINT>(src, i, out),
                }
                i += (end - i).min(4);
            }
        });
    }

    unsafe fn rows<const R: usize, const Z: bool>(&self, src: &impl Source, i: usize, out: &Output<impl Fn(usize) -> *mut f32>) {
        let mut segs = [(0, 0, [NO_ROW; R]); SEGS];
        let count = segments(src, i, &mut segs);
        let destinations: [_; R] = std::array::from_fn(|r| (out.row)(i + r));
        self.panels::<R, Z>(&segs[..count], destinations, out.stride);
    }

    unsafe fn panels<const R: usize, const Z: bool>(&self, segs: &[(usize, usize, [Row; R])], dst: [*mut f32; R], stride: usize) {
        let mut col = 0;
        while col < self.n {
            let width = panel_width(self.n - col);
            match width {
                w if w == 4 * LANES => self.tile::<R, 4, Z, false>(segs, col, width, &dst, stride),
                w if w == 2 * LANES => self.tile::<R, 2, Z, false>(segs, col, width, &dst, stride),
                LANES => self.tile::<R, 1, Z, false>(segs, col, width, &dst, stride),
                _ => self.tile::<R, 1, Z, true>(segs, col, width, &dst, stride),
            }
            col += width;
        }
    }

    #[inline(always)]
    unsafe fn tile<const R: usize, const V: usize, const Z: bool, const TAIL: bool>(&self, segs: &[(usize, usize, [Row; R])], col: usize, width: usize, dst: &[*mut f32; R], stride: usize) {
        let mut acc = [[Vector::splat(0.); V]; R];
        let scale: [_; V] = std::array::from_fn(|v| Vector::load(self.scale.as_ptr().add(col + v * LANES)));
        let zero: [_; V] = std::array::from_fn(|v| if Z { Vector::load_i8(self.zero.as_ptr().add(col + v * LANES)) } else { Vector::splat(0.) });
        let panel = self.codes.as_ptr().add(col * self.k);
        for &(k0, len, rows) in segs {
            for kk in 0..len {
                let data = panel.add((k0 + kk) * width);
                let q = load_codes::<V, TAIL>(data, width);
                let weights: [_; V] = std::array::from_fn(|v| {
                    // Both signed bytes and their difference are exactly representable in f32.
                    let centered = if Z { q[v].sub(zero[v]) } else { q[v] };
                    centered.mul(scale[v])
                });
                for (r, a) in rows.iter().enumerate() {
                    let x = Vector::splat(*a.p.offset(kk as isize * a.s));
                    for v in 0..V {
                        acc[r][v] = x.mul_add(weights[v], acc[r][v]);
                    }
                }
            }
        }
        for (r, sums) in acc.iter().enumerate() {
            let row = dst[r];
            for (v, sum) in sums.iter().enumerate() {
                let dst = row.add((col + v * LANES) * stride);
                if !TAIL && stride == 1 {
                    sum.store(dst);
                } else {
                    let mut lanes = [0.; LANES];
                    sum.store(lanes.as_mut_ptr());
                    for (l, &x) in lanes.iter().take(width).enumerate() {
                        *dst.add(l * stride) = x;
                    }
                }
            }
        }
    }
}

#[inline(always)]
unsafe fn load_codes<const V: usize, const TAIL: bool>(p: *const i8, width: usize) -> [Vector; V] {
    #[cfg(target_arch = "aarch64")]
    if V >= 2 {
        // Widen eight adjacent codes together, then convert their two halves to f32.
        let mut result = [Vector::splat(0.); V];
        for (i, pair) in result.chunks_exact_mut(2).enumerate() {
            pair.copy_from_slice(&Vector::load_i8_pair(p.add(8 * i)));
        }
        return result;
    }
    std::array::from_fn(|v| if TAIL { load_tail(p, width) } else { Vector::load_i8(p.add(v * LANES)) })
}

#[inline(always)]
unsafe fn load_tail(p: *const i8, width: usize) -> Vector {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f", target_feature = "avx512bw", target_feature = "avx512vl"))]
    return Vector::load_partial_i8(p, width);
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512f", target_feature = "avx512bw", target_feature = "avx512vl")))]
    {
        let mut buf = [0i8; LANES];
        std::ptr::copy_nonoverlapping(p, buf.as_mut_ptr(), width);
        Vector::load_i8(buf.as_ptr())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemm::{Apart, Rows};

    #[test]
    fn packed_codes_match_expanded_weights() {
        // A group starting in the middle of a row, with a short SIMD tail.
        let (k, ldb, c0) = (13, 80, 3);
        let codes: Vec<i8> = (0..k * ldb).map(|i| (i * 73 + 128) as i8).collect();
        for (channels, inner, symmetric) in [(ldb, 1, true), (ldb, 1, false), (k, ldb, false), (8, 2, false), (1, 10, false)] {
            let scale = (0..channels).map(|i| (1 + i % 11) as f32 * 0.000731).collect();
            let zero: Vec<i8> = (0..channels).map(|i| if symmetric { 0 } else { (i * 67 + 127) as i8 }).collect();
            let w = Int8 { codes: &codes, scale, zero: &zero, inner };
            for n in [1, LANES - 1, LANES, 2 * LANES + 1, 4 * LANES + 3] {
                let matrix = Matrix::pack(&w, k, n, ldb, c0);
                assert_eq!(matrix.codes.len(), k * n);
                for m in [1, 2, 3, 4, 7] {
                    let a: Vec<f32> = (0..m * k).map(|i| ((i * 11 % 31) as f32 - 15.) * 0.0197).collect();
                    let src = Rows { rows: |i| Row { p: a.as_ptr().wrapping_add(i * k), s: 1 }, k };
                    let mut got = vec![123.; m * n * 2];
                    let mut want = got.clone();
                    let p = Apart(got.as_mut_ptr());
                    unsafe { matrix.run(&src, m, k, n, &Output { row: |i| p.get().add(i * n * 2), stride: 2 }) };
                    for i in 0..m {
                        for j in 0..n {
                            let mut sum = 0.;
                            for kk in 0..k {
                                let idx = kk * ldb + c0 + j;
                                let ch = (idx / inner) % channels;
                                let weight = (i32::from(codes[idx]) - i32::from(zero[ch])) as f32 * w.scale[ch];
                                sum = crate::simd::madd(a[i * k + kk], weight, sum);
                            }
                            want[2 * (i * n + j)] = sum;
                        }
                    }
                    assert!(got.iter().zip(want).all(|(a, b)| a.to_bits() == b.to_bits()), "{m}x{k}x{n} channels={channels} inner={inner}");
                }
            }
        }
    }
}
