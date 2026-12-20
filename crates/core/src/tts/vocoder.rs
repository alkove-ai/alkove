use std::f64::consts::PI;

use super::Meta;

// seconds: half the fade between pulses and noise, and the window over which a fricative's spectrum is averaged
const RAMP: f64 = 0.004;
const STILL: f64 = 0.060;

struct Fft {
    n: usize,
    rev: Vec<usize>,
    tw: Vec<(f64, f64)>,
}

impl Fft {
    fn new(n: usize) -> Fft {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let tw = (0..n / 2).map(|k| ((2.0 * PI * k as f64 / n as f64).cos(), -(2.0 * PI * k as f64 / n as f64).sin())).collect();
        Fft { n, rev, tw }
    }

    // unscaled; inverse when `inv`
    fn run(&self, re: &mut [f64], im: &mut [f64], inv: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for s in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = self.tw[k * step];
                    let wi = if inv { -wi } else { wi };
                    let (a, b) = (s + k, s + k + len / 2);
                    let (tr, ti) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

fn lifter(size: usize, first: usize) -> Vec<f64> {
    let mut s: Vec<f64> = (0..size).map(|i| 1.0 / (1.0 + (first + i) as f64 / 4.0)).collect();
    if first == 0 {
        s[0] = 2.0;
    }
    s
}

fn hann(n: usize) -> Vec<f64> {
    (0..n).map(|k| 0.5 - 0.5 * (2.0 * PI * k as f64 / n as f64).cos()).collect()
}

// the rows of `x`, each `width` wide, averaged over time by a Hann window of `over` rows (an odd number); fewer rows than that: their mean
fn averaged(x: &[f64], width: usize, over: usize) -> Vec<f64> {
    let rows = x.len() / width;
    let reach = over / 2;
    let w: Vec<f64> = (1..=over).map(|k| 0.5 - 0.5 * (2.0 * PI * k as f64 / (over + 1) as f64).cos()).collect();
    let mut out = vec![0f64; x.len()];
    for (t, row) in out.chunks_mut(width).enumerate() {
        let (from, to) = if rows < over { (0, rows) } else { (t.saturating_sub(reach), (t + reach + 1).min(rows)) };
        let weight = |r: usize| if rows < over { 1.0 } else { w[r + reach - t] };
        let total: f64 = (from..to).map(weight).sum();
        for r in from..to {
            let k = weight(r) / total;
            row.iter_mut().zip(&x[r * width..]).for_each(|(o, v)| *o += k * v);
        }
    }
    out
}

// 1 where the frame is unvoiced, by sample, with ramps of `reach` samples on each side of the change
fn unvoiced(voiced: &[bool], hop: usize, reach: usize) -> Vec<f64> {
    let n = voiced.len() * hop;
    let w: Vec<f64> = hann(2 * reach + 2)[1..].to_vec();
    let total: f64 = w.iter().sum();
    let mut sums = vec![0f64; w.len() + 1];
    for (k, x) in w.iter().enumerate() {
        sums[k + 1] = sums[k] + x / total;
    }
    let mut out = vec![0f64; n];
    for (f, _) in voiced.iter().enumerate().filter(|(_, v)| !**v) {
        // the share of the window that falls in frame f, the first and last frames held beyond the ends
        let (a, b) = (if f == 0 { isize::MIN / 2 } else { (f * hop) as isize }, if f + 1 == voiced.len() { isize::MAX / 2 } else { ((f + 1) * hop) as isize });
        let (from, to) = ((f * hop).saturating_sub(reach), ((f + 1) * hop + reach).min(n));
        for (i, o) in out.iter_mut().enumerate().take(to).skip(from) {
            let first = i as isize - reach as isize;
            let cut = |x: isize| sums[x.saturating_sub(first).clamp(0, w.len() as isize) as usize];
            *o += cut(b) - cut(a);
        }
    }
    out
}

pub(super) struct Vocoder {
    sr: f64,
    hop: usize,
    limit: f64,
    causal: Vec<f64>,
    anti: Vec<f64>,
    noise: Vec<f64>,
    harmonic: (Fft, usize, Vec<f64>),
    shaped: (Fft, usize, Vec<f64>),
}

impl Vocoder {
    pub(super) fn new(m: &Meta) -> Vocoder {
        Vocoder {
            sr: m.sample_rate as f64,
            hop: m.hop,
            limit: m.harmonic_limit,
            causal: lifter(m.cep_causal, 0),
            anti: lifter(m.cep_anti, 1),
            noise: lifter(m.noise_cep, 0),
            harmonic: (Fft::new(m.synth_fft), m.synth_hop, hann(m.synth_fft)),
            shaped: (Fft::new(m.noise_fft), m.noise_hop, hann(m.noise_fft)),
        }
    }

    pub(super) fn heads(&self) -> (usize, usize) {
        (self.causal.len() + self.anti.len() + self.hop / self.harmonic.1, self.noise.len() + self.hop / self.shaped.1)
    }

    // band-limited pulses of unit power, pitch interpolated in the log domain between frames
    fn pulses(&self, f0: &[f32]) -> Vec<f64> {
        let (hop, frames) = (self.hop, f0.len());
        let mut knots: Vec<f64> = f0.iter().map(|&f| (f as f64).max(1.0).ln()).collect();
        knots.push(knots[frames - 1]);
        let mut acc = 0.0;
        (0..frames * hop)
            .map(|i| {
                let p = i as f64 / hop as f64;
                let low = p.floor() as usize;
                let w = p - low as f64;
                let freq = (knots[low] * (1.0 - w) + knots[low + 1] * w).exp();
                acc += freq / self.sr;
                let th = 2.0 * PI * acc;
                let th = th - 2.0 * PI * (th / (2.0 * PI)).floor();
                let harmonics = (self.limit * self.sr / freq).max(1.0);
                let whole = harmonics.floor();
                let den = 2.0 * (th / 2.0).sin();
                let core = if den.abs() < 1e-7 { whole } else { ((whole + 0.5) * th).sin() / den - 0.5 };
                ((core + (harmonics - whole) * ((whole + 1.0) * th).cos()) * (2.0 / harmonics).sqrt()) as f32 as f64
            })
            .collect()
    }

    // the source's STFT times each frame's response (cepstrum `ceps(t, buffer)` written into a zeroed buffer), back to samples; within each of `still`'s spans of frames, the response's power is averaged over `over` frames
    fn shape(fft: &(Fft, usize, Vec<f64>), source: &[f64], still: &[(usize, usize)], over: usize, mut ceps: impl FnMut(usize, &mut [f64])) -> Vec<f64> {
        let (f, hop, win) = fft;
        let n = f.n;
        let (s, half) = (source.len(), n / 2);
        let l = s + half;
        let frames = 1 + l / hop;
        let mut ola = vec![0f64; l + n];
        let mut env = vec![0f64; l + n];
        let (mut re, mut im) = (vec![0f64; n], vec![0f64; n]);
        let (mut cr, mut ci) = (vec![0f64; n], vec![0f64; n]);
        let mut response = |t: usize, cr: &mut [f64], ci: &mut [f64]| {
            cr.fill(0.0);
            ci.fill(0.0);
            ceps(t, cr);
            f.run(cr, ci, false);
            cr[..=half].iter_mut().for_each(|x| *x = x.clamp(-14.0, 6.0).exp());
        };
        let stilled: Vec<(usize, Vec<f64>)> = still
            .iter()
            .map(|&(a, b)| {
                let mut power = Vec::with_capacity((b - a) * (half + 1));
                for t in a..b {
                    response(t, &mut cr, &mut ci);
                    power.extend(cr[..=half].iter().map(|x| x * x));
                }
                (a, averaged(&power, half + 1, over))
            })
            .collect();
        for t in 0..frames {
            response(t, &mut cr, &mut ci);
            if let Some((a, power)) = stilled.iter().find(|(a, p)| t >= *a && (t - a) * (half + 1) < p.len()) {
                let row = &power[(t - a) * (half + 1)..];
                cr[..=half].iter_mut().zip(row).for_each(|(m, p)| *m = p.sqrt());
            }
            for k in 0..n {
                let u = (t * hop + k) as isize - half as isize;
                re[k] = if u >= 0 && (u as usize) < s { source[u as usize] * win[k] } else { 0.0 };
                im[k] = 0.0;
            }
            f.run(&mut re, &mut im, false);
            for b in 0..=half {
                let (mag, ph) = (cr[b], ci[b]);
                let (gr, gi) = (mag * ph.cos(), mag * ph.sin());
                let (a, c) = (re[b] * gr - im[b] * gi, re[b] * gi + im[b] * gr);
                re[b] = a;
                im[b] = c;
            }
            im[0] = 0.0;
            im[half] = 0.0;
            for b in 1..half {
                re[n - b] = re[b];
                im[n - b] = -im[b];
            }
            f.run(&mut re, &mut im, true);
            for k in 0..n {
                ola[t * hop + k] += re[k] / n as f64 * win[k];
                env[t * hop + k] += win[k] * win[k];
            }
        }
        (0..s).map(|i| if env[i + half] > 1e-11 { ola[i + half] / env[i + half] } else { 0.0 }).collect()
    }

    /// The two heads over `f0.len()` frames (harmonic [frames][hh], noise [frames][nh]) and the pitch in Hz -> samples; `noise` one per sample, or none.
    /// Two corrections of what the networks ask, which crackles in the fricatives: unvoiced frames are excited by noise, not by pulses, and within each span of `still` the spectrum moves slowly.
    pub(super) fn run(&self, h: &[f32], nz: &[f32], f0: &[f32], voiced: &[bool], still: &[(usize, usize)], noise: Option<&[f32]>) -> Vec<f32> {
        let frames = f0.len();
        let (hh, nh) = self.heads();
        let (nc, na) = (self.causal.len(), self.anti.len());
        let steps = self.hop / self.harmonic.1;
        let n = self.harmonic.0.n;
        let mut source = self.pulses(f0);
        if let Some(noise) = noise {
            let breath = unvoiced(voiced, self.hop, (RAMP * self.sr) as usize);
            for ((x, u), b) in source.iter_mut().zip(breath).zip(noise.iter().rev()) {
                *x = *x * (1.0 - u).max(0.0).sqrt() + *b as f64 * u.sqrt();
            }
        }
        let over = |hop: usize| ((STILL * self.sr / hop as f64).round() as usize | 1).max(3);
        let spans = |steps: usize| -> Vec<(usize, usize)> { still.iter().map(|&(a, b)| (a * steps, b * steps)).collect() };
        let mut wave = Self::shape(&self.harmonic, &source, &spans(steps), over(self.harmonic.1), |j, buf| {
            let s = j.min(steps * frames - 1);
            let (here, next) = (s / steps, ((s + 1) / steps).min(frames - 1));
            let (a, b) = (&h[here * hh..], &h[next * hh..]);
            for k in 0..nc {
                buf[k] = 0.5 * (a[k] as f64 + b[k] as f64) * self.causal[k];
            }
            buf[0] += h[(s / steps) * hh + nc + na + s % steps] as f64;
            for k in 0..na {
                buf[n - 1 - k] = 0.5 * (a[nc + k] as f64 + b[nc + k] as f64) * self.anti[k];
            }
        });
        if let Some(noise) = noise {
            let steps = self.hop / self.shaped.1;
            let nc = self.noise.len();
            let src: Vec<f64> = noise.iter().map(|&x| x as f64).collect();
            let shaped = Self::shape(&self.shaped, &src, &spans(steps), over(self.shaped.1), |j, buf| {
                let s = j.min(steps * frames - 1);
                let a = &nz[(s / steps) * nh..];
                for k in 0..nc {
                    buf[k] = a[k] as f64 * self.noise[k];
                }
                buf[0] += a[nc + s % steps] as f64;
            });
            for (w, x) in wave.iter_mut().zip(shaped) {
                *w += x;
            }
        }
        wave.into_iter().map(|x| x as f32).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averaging_keeps_a_steady_spectrum_and_the_mean_of_a_short_one() {
        let steady = vec![2.0; 3 * 20];
        assert!(averaged(&steady, 3, 5).iter().all(|x| (x - 2.0).abs() < 1e-12));
        assert_eq!(averaged(&[1.0, 10.0, 3.0, 30.0], 2, 5), [2.0, 20.0, 2.0, 20.0]);
        let mut jump = vec![0.0; 21];
        jump[10] = 1.0;
        let got = averaged(&jump, 1, 5);
        assert!((got.iter().sum::<f64>() - 1.0).abs() < 1e-12 && got[10] < 0.5 && got[7] == 0.0);
    }

    #[test]
    fn breath_fills_the_unvoiced_frames_and_nothing_else() {
        let u = unvoiced(&[true, false, false, true, false], 256, 96);
        assert_eq!(u.len(), 5 * 256);
        assert!(u[..256 - 97].iter().all(|&x| x == 0.0));
        assert!(u[256 + 97..3 * 256 - 97].iter().all(|&x| (x - 1.0).abs() < 1e-12));
        assert!((u[256] - 0.5).abs() < 0.02 && (u[5 * 256 - 1] - 1.0).abs() < 1e-12);
        assert!(u.windows(2).all(|w| (w[1] - w[0]).abs() < 0.02));
        assert!(unvoiced(&[true; 3], 256, 96).iter().all(|&x| x == 0.0));
    }
}
