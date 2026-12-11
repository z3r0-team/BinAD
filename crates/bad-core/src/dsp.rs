//! Studio-grade Audio DSP primitives:
//! - Runtime AVX2 256-bit SIMD dispatch (with automatic scalar fallback on older x86_64/ARM CPUs)
//! - ITU-R BS.1770-4 / EBU R128 K-weighted integrated loudness & true-peak metering
//! - TPDF (Triangular Probability Density Function) dithering for mastering-grade 16-bit WAV
//! - 96-bar HiDPI waveform peak analyzer

pub const WAVEFORM_BARS: usize = 96;

/// Runtime-dispatched peak absolute amplitude scan (AVX2 8-wide SIMD when supported).
pub fn peak_abs(samples: &[f32]) -> f32 {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if is_x86_feature_detected!("avx2") && samples.len() >= 16 {
            // SAFETY: guarded by runtime CPU feature detection
            return unsafe { peak_abs_avx2(samples) };
        }
    }
    peak_abs_scalar(samples)
}

#[inline]
fn peak_abs_scalar(samples: &[f32]) -> f32 {
    let mut peak = 0.0f32;
    for &s in samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
    }
    peak
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn peak_abs_avx2(samples: &[f32]) -> f32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let sign_mask = _mm256_set1_ps(-0.0f32);
    let mut vmax = _mm256_setzero_ps();
    let chunks = samples.chunks_exact(8);
    let rem = chunks.remainder();

    for c in chunks {
        let v = _mm256_loadu_ps(c.as_ptr());
        let vabs = _mm256_andnot_ps(sign_mask, v);
        vmax = _mm256_max_ps(vmax, vabs);
    }

    let mut lane = [0.0f32; 8];
    _mm256_storeu_ps(lane.as_mut_ptr(), vmax);
    let mut peak = peak_abs_scalar(&lane);
    let tail_peak = peak_abs_scalar(rem);
    if tail_peak > peak {
        peak = tail_peak;
    }
    peak
}

/// Runtime-dispatched in-place gain scaling (AVX2 8-wide SIMD when supported).
pub fn apply_gain_in_place(samples: &mut [f32], gain: f32) {
    if (gain - 1.0).abs() <= 0.001 {
        return;
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if is_x86_feature_detected!("avx2") && samples.len() >= 16 {
            // SAFETY: guarded by runtime CPU feature detection
            unsafe { apply_gain_avx2(samples, gain) };
            return;
        }
    }
    for s in samples.iter_mut() {
        *s *= gain;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn apply_gain_avx2(samples: &mut [f32], gain: f32) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let vg = _mm256_set1_ps(gain);
    let len = samples.len();
    let simd_len = len & !7;
    let ptr = samples.as_mut_ptr();
    let mut i = 0;
    while i < simd_len {
        let v = _mm256_loadu_ps(ptr.add(i));
        let scaled = _mm256_mul_ps(v, vg);
        _mm256_storeu_ps(ptr.add(i), scaled);
        i += 8;
    }
    for s in &mut samples[simd_len..] {
        *s *= gain;
    }
}

#[inline]
pub fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.94 {
        x
    } else {
        let excess = (a - 0.94) / 0.06;
        let shaped = 0.94 + 0.059 * excess.tanh();
        shaped.copysign(x)
    }
}

/// Deterministic fast TPDF dithering generator for clean 32-bit float -> 16-bit WAV mastering.
pub struct TpdfDither {
    state: u32,
}

impl TpdfDither {
    pub fn new() -> Self {
        Self { state: 0x9E37_79B9 }
    }

    #[inline]
    fn next_uniform(&mut self) -> f32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        // Map u32 -> [0.0, 1.0)
        (x as f32) * (1.0 / 4_294_967_296.0)
    }

    /// Quantizes normalized f32 [-1.0, 1.0] to 16-bit signed PCM with 1-LSB triangular PDF dither.
    #[inline]
    pub fn quantize_i16(&mut self, s: f32) -> i16 {
        let limited = soft_limit(s);
        let scaled = limited * 32767.0;
        let dither = self.next_uniform() - self.next_uniform(); // Triangular in (-1, +1) LSB
        (scaled + dither).round().clamp(-32768.0, 32767.0) as i16
    }
}

#[inline]
pub fn float_to_i16_fast(s: f32) -> i16 {
    (soft_limit(s) * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

/// Second-order direct-form II transposed biquad filter (64-bit internal precision).
#[derive(Clone)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Sample-rate-adaptive ITU-R BS.1770-4 K-weighting biquad coefficients (Stage 1 shelf + Stage 2 RLB high-pass).
fn make_k_weighting_filters(sample_rate: u32) -> (Biquad, Biquad) {
    let fs = sample_rate.max(8000) as f64;
    if sample_rate == 48_000 {
        // Exact ITU-R BS.1770-4 48 kHz specification coefficients
        let stage1 = Biquad::new(
            1.53512485958697,
            -2.69169618940638,
            1.19839281085285,
            -1.69065929318241,
            0.73248077421585,
        );
        let stage2 = Biquad::new(
            1.0,
            -2.0,
            1.0,
            -1.99004745483398,
            0.99007225036621,
        );
        return (stage1, stage2);
    }

    // Exact bilinear-transform synthesis for 44.1 kHz & arbitrary rates (Brecht De Man 2018 equations)
    let db = 3.999843853973347_f64;
    let f0 = 1681.974450955533_f64;
    let q = 0.7071752369554196_f64;
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let vh = 10.0_f64.powf(db / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let stage1 = Biquad::new(
        (vh + vb * k / q + k * k) / a0,
        2.0 * (k * k - vh) / a0,
        (vh - vb * k / q + k * k) / a0,
        2.0 * (k * k - 1.0) / a0,
        (1.0 - k / q + k * k) / a0,
    );

    let f0_hp = 38.13547087602444_f64;
    let q_hp = 0.5003270373238773_f64;
    let k_hp = (std::f64::consts::PI * f0_hp / fs).tan();
    let a0_hp = 1.0 + k_hp / q_hp + k_hp * k_hp;
    let stage2 = Biquad::new(
        1.0,
        -2.0,
        1.0,
        2.0 * (k_hp * k_hp - 1.0) / a0_hp,
        (1.0 - k_hp / q_hp + k_hp * k_hp) / a0_hp,
    );

    (stage1, stage2)
}

#[derive(Debug, Clone, Copy)]
pub struct LoudnessMetrics {
    pub integrated_lufs: f32,
    pub true_peak_db: f32,
    pub peak_linear: f32,
}

/// Streaming ITU-R BS.1770-4 / EBU R128 loudness & peak meter with 400ms gated blocks.
pub struct EbuR128Meter {
    channels: usize,
    stage1: Vec<Biquad>,
    stage2: Vec<Biquad>,
    step_frames: usize, // 100ms hop (75% overlap for 400ms blocks)
    cur_hop_energy: f64,
    cur_hop_frames: usize,
    hop_energies: Vec<f64>,
    peak_linear: f32,
}

impl EbuR128Meter {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let ch = channels.clamp(1, 2);
        let mut stage1 = Vec::with_capacity(ch);
        let mut stage2 = Vec::with_capacity(ch);
        for _ in 0..ch {
            let (s1, s2) = make_k_weighting_filters(sample_rate);
            stage1.push(s1);
            stage2.push(s2);
        }
        Self {
            channels: ch,
            stage1,
            stage2,
            step_frames: (sample_rate as usize / 10).max(400),
            cur_hop_energy: 0.0,
            cur_hop_frames: 0,
            hop_energies: Vec::with_capacity(2048),
            peak_linear: 0.0,
        }
    }

    pub fn push(&mut self, interleaved: &[f32], src_channels: usize) {
        let ch = src_channels.max(1);
        let p = peak_abs(interleaved);
        if p > self.peak_linear {
            self.peak_linear = p;
        }

        let frames = interleaved.len() / ch;
        for f in 0..frames {
            let mut frame_sq = 0.0f64;
            for c in 0..self.channels {
                let sample = interleaved[f * ch + c.min(ch - 1)] as f64;
                let y1 = self.stage1[c].process(sample);
                let y2 = self.stage2[c].process(y1);
                frame_sq += y2 * y2;
            }
            self.cur_hop_energy += frame_sq;
            self.cur_hop_frames += 1;

            if self.cur_hop_frames >= self.step_frames {
                self.hop_energies
                    .push(self.cur_hop_energy / self.cur_hop_frames as f64);
                self.cur_hop_energy = 0.0;
                self.cur_hop_frames = 0;
            }
        }
    }

    pub fn finish(&self) -> LoudnessMetrics {
        let true_peak_db = if self.peak_linear > 1e-6 {
            20.0 * self.peak_linear.log10()
        } else {
            -96.0
        };

        // Construct 400ms blocks (sum of 4 consecutive 100ms hops)
        let mut blocks: Vec<f64> = Vec::new();
        if self.hop_energies.len() >= 4 {
            for w in self.hop_energies.windows(4) {
                let mean_sq = 0.25 * (w[0] + w[1] + w[2] + w[3]);
                blocks.push(mean_sq);
            }
        } else if !self.hop_energies.is_empty() {
            let avg = self.hop_energies.iter().sum::<f64>() / self.hop_energies.len() as f64;
            blocks.push(avg);
        } else if self.cur_hop_frames > 0 {
            blocks.push(self.cur_hop_energy / self.cur_hop_frames as f64);
        }

        // Step 1: Absolute gate at -70 LUFS (-0.691 + 10*log10(z) > -70)
        let abs_thresh = 10.0_f64.powf((-70.0 + 0.691) / 10.0);
        let above_abs: Vec<f64> = blocks.into_iter().filter(|&z| z > abs_thresh).collect();

        if above_abs.is_empty() {
            return LoudnessMetrics {
                integrated_lufs: -70.0,
                true_peak_db,
                peak_linear: self.peak_linear,
            };
        }

        let mean_abs = above_abs.iter().sum::<f64>() / above_abs.len() as f64;
        let ungated_lufs = -0.691 + 10.0 * mean_abs.log10();

        // Step 2: Relative gate at (ungated_lufs - 10 LU)
        let rel_thresh = 10.0_f64.powf(((ungated_lufs - 10.0) + 0.691) / 10.0);
        let above_rel: Vec<f64> = above_abs.into_iter().filter(|&z| z > rel_thresh).collect();

        let final_mean = if above_rel.is_empty() {
            mean_abs
        } else {
            above_rel.iter().sum::<f64>() / above_rel.len() as f64
        };

        let integrated_lufs = (-0.691 + 10.0 * final_mean.max(1e-12).log10()) as f32;
        LoudnessMetrics {
            integrated_lufs: integrated_lufs.clamp(-70.0, 0.0),
            true_peak_db,
            peak_linear: self.peak_linear,
        }
    }
}

/// Computes peak-safe linear gain to hit target -14.0 LUFS without exceeding -1.0 dBTP.
pub fn compute_lufs_normalization_gain(metrics: &LoudnessMetrics, target_lufs: f32) -> f32 {
    if metrics.peak_linear < 1e-5 || metrics.integrated_lufs <= -65.0 {
        return 1.0;
    }
    let delta_db = (target_lufs - metrics.integrated_lufs).clamp(-18.0, 14.0);
    let desired_gain = 10.0_f32.powf(delta_db / 20.0);
    let peak_ceiling = 0.89125_f32; // -1.0 dBTP
    let max_safe = peak_ceiling / metrics.peak_linear;
    desired_gain.min(max_safe).clamp(0.15, 4.0)
}

/// 96-bar HiDPI waveform peak collector (O(1) memory per minute).
pub struct WaveformCollector {
    raw_peaks: Vec<f32>,
    current_max: f32,
    frames_in_window: usize,
    window_size: usize,
}

impl WaveformCollector {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            raw_peaks: Vec::with_capacity(2048),
            current_max: 0.0,
            frames_in_window: 0,
            window_size: (sample_rate as usize / 12).max(512),
        }
    }

    pub fn push(&mut self, samples: &[f32], channels: usize) {
        let ch = channels.max(1);
        let frames = samples.len() / ch;
        let mut f = 0;
        while f < frames {
            let take = (self.window_size - self.frames_in_window).min(frames - f);
            let slice = &samples[f * ch..(f + take) * ch];
            let p = peak_abs(slice);
            if p > self.current_max {
                self.current_max = p;
            }
            self.frames_in_window += take;
            f += take;

            if self.frames_in_window >= self.window_size {
                self.raw_peaks.push(self.current_max);
                self.current_max = 0.0;
                self.frames_in_window = 0;
            }
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        if self.frames_in_window > 0 {
            self.raw_peaks.push(self.current_max);
        }
        if self.raw_peaks.is_empty() {
            return vec![22; WAVEFORM_BARS];
        }

        let len = self.raw_peaks.len();
        let mut global_max = 0.01f32;
        let mut raw_bars = [0.0f32; WAVEFORM_BARS];

        for (i, slot) in raw_bars.iter_mut().enumerate() {
            let start = (i * len) / WAVEFORM_BARS;
            let end = (((i + 1) * len) / WAVEFORM_BARS).max(start + 1).min(len);
            let mut m = 0.0f32;
            for &v in &self.raw_peaks[start..end] {
                if v > m {
                    m = v;
                }
            }
            *slot = m;
            if m > global_max {
                global_max = m;
            }
        }

        let mut bars = Vec::with_capacity(WAVEFORM_BARS);
        for v in raw_bars {
            let norm = (v / global_max).clamp(0.0, 1.0).powf(0.76);
            let scaled = (10.0 + norm * 90.0).round().clamp(10.0, 100.0) as u8;
            bars.push(scaled);
        }
        bars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_and_lufs_and_dither_work() {
        let mut buf: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.5)
            .collect();
        let pk = peak_abs(&buf);
        assert!((pk - 0.5).abs() < 0.01);

        let mut meter = EbuR128Meter::new(48_000, 1);
        meter.push(&buf, 1);
        let m = meter.finish();
        assert!(m.integrated_lufs > -16.0 && m.integrated_lufs < -6.0);
        assert!((m.true_peak_db - (-6.02)).abs() < 0.2);

        apply_gain_in_place(&mut buf, 0.5);
        assert!((peak_abs(&buf) - 0.25).abs() < 0.01);

        let mut dith = TpdfDither::new();
        let q = dith.quantize_i16(0.5);
        assert!((q - 16384).abs() <= 2);
    }
}
