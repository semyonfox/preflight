/// RBJ cookbook biquad, transposed direct form II
#[derive(Debug, Clone, Copy)]
pub(super) struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    /// 2nd-order Butterworth (Q = 1/√2) high-pass
    pub(super) fn highpass(cutoff_hz: f64, sample_rate: f64) -> Self {
        let rate = sample_rate.max(1.0);
        // keep the cutoff under nyquist so silly rates don't produce nan
        let w = std::f64::consts::TAU * cutoff_hz.min(rate * 0.45) / rate;
        let edge = 1.0 + w.cos();
        Self::new(w, [edge / 2.0, -edge, edge / 2.0])
    }

    pub(super) fn lowpass(cutoff_hz: f64, sample_rate: f64) -> Self {
        let w = std::f64::consts::TAU * (cutoff_hz / sample_rate).min(0.49);
        let edge = 1.0 - w.cos();
        Self::new(w, [edge / 2.0, edge, edge / 2.0])
    }

    fn new(w: f64, b: [f64; 3]) -> Self {
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Self {
            b: b.map(|b| b / a0),
            a: [-2.0 * w.cos() / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    pub(super) fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}
