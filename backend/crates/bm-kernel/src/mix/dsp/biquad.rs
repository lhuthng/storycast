//! RBJ Audio EQ Cookbook biquad filters.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub(super) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn from_raw(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn clamped_omega(freq: f64, sample_rate: u32) -> (f64, f64, f64) {
        let sr = (sample_rate.max(1)) as f64;
        let f = freq.clamp(1.0, sr * 0.499);
        let w0 = 2.0 * PI * f / sr;
        (w0, w0.sin(), w0.cos())
    }

    pub(super) fn highpass(freq: f64, q: f64, sample_rate: u32) -> Self {
        let (_w0, sin_w0, cos_w0) = Self::clamped_omega(freq, sample_rate);
        let alpha = sin_w0 / (2.0 * q.max(0.05));
        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        Self::from_raw(b0, b1, b2, a0, a1, a2)
    }

    pub(super) fn lowpass(freq: f64, q: f64, sample_rate: u32) -> Self {
        let (_w0, sin_w0, cos_w0) = Self::clamped_omega(freq, sample_rate);
        let alpha = sin_w0 / (2.0 * q.max(0.05));
        let b0 = (1.0 - cos_w0) * 0.5;
        let b1 = 1.0 - cos_w0;
        let b2 = (1.0 - cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        Self::from_raw(b0, b1, b2, a0, a1, a2)
    }

    pub(super) fn peaking_eq(freq: f64, q: f64, gain_db: f64, sample_rate: u32) -> Self {
        let (_w0, sin_w0, cos_w0) = Self::clamped_omega(freq, sample_rate);
        let a = 10.0_f64.powf(gain_db / 40.0);
        let alpha = sin_w0 / (2.0 * q.max(0.05));
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        Self::from_raw(b0, b1, b2, a0, a1, a2)
    }

    pub(super) fn low_shelf(freq: f64, slope: f64, gain_db: f64, sample_rate: u32) -> Self {
        let (_w0, sin_w0, cos_w0) = Self::clamped_omega(freq, sample_rate);
        let a = 10.0_f64.powf(gain_db / 40.0);
        let s = slope.clamp(0.1, 1.0);
        let alpha = sin_w0 * 0.5 * ((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).max(0.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::from_raw(b0, b1, b2, a0, a1, a2)
    }

    pub(super) fn high_shelf(freq: f64, slope: f64, gain_db: f64, sample_rate: u32) -> Self {
        let (_w0, sin_w0, cos_w0) = Self::clamped_omega(freq, sample_rate);
        let a = 10.0_f64.powf(gain_db / 40.0);
        let s = slope.clamp(0.1, 1.0);
        let alpha = sin_w0 * 0.5 * ((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).max(0.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::from_raw(b0, b1, b2, a0, a1, a2)
    }

    #[inline]
    pub(super) fn tick(&mut self, x: f64) -> f64 {
        // Direct Form II transposed for numerical stability.
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub(super) fn process_in_place(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.tick(*s as f64) as f32;
        }
    }
}
