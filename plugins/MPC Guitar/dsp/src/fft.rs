//! Fixed-size, allocation-free radix-2 complex FFT used by the convolver.
//!
//! The size is fixed at twice the convolution partition so every buffer can
//! live in fixed storage. Twiddles are computed once (in prepare or when an IR
//! is prepared), never on the audio thread.

use core::ops::{Add, AddAssign, Mul, Sub};

use crate::{PARTITION, cos, sin};

/// FFT length: one partition of history plus one partition of new input
/// (overlap-save).
pub const FFT_SIZE: usize = 2 * PARTITION;
const _: () = assert!(FFT_SIZE.is_power_of_two());

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
}

impl Add for Complex {
    type Output = Self;
    #[inline(always)]
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
}

impl AddAssign for Complex {
    #[inline(always)]
    fn add_assign(&mut self, o: Self) {
        self.re += o.re;
        self.im += o.im;
    }
}

impl Sub for Complex {
    type Output = Self;
    #[inline(always)]
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

#[repr(C)]
pub struct Fft {
    twiddles: [Complex; FFT_SIZE / 2],
    reverse: [u16; FFT_SIZE],
}

impl Fft {
    pub fn new() -> Self {
        let mut fft = Self {
            twiddles: [Complex::ZERO; FFT_SIZE / 2],
            reverse: [0; FFT_SIZE],
        };
        fft.init();
        fft
    }

    /// Fill the tables in place (the DSP state is too large to build by value
    /// comfortably and is zero-initialised first).
    pub fn init(&mut self) {
        for (k, w) in self.twiddles.iter_mut().enumerate() {
            let angle = -2.0 * core::f64::consts::PI * k as f64 / FFT_SIZE as f64;
            // Computed in f64 so the table itself adds no measurable error.
            *w = unsafe { Complex::new(cos(angle) as f32, sin(angle) as f32) };
        }
        let bits = FFT_SIZE.trailing_zeros();
        for (i, r) in self.reverse.iter_mut().enumerate() {
            *r = ((i as u32).reverse_bits() >> (32 - bits)) as u16;
        }
    }

    /// In-place forward transform, X[k] = sum x[n] e^(-2 pi i k n / N).
    pub fn forward(&self, buf: &mut [Complex; FFT_SIZE]) {
        for (i, &j) in self.reverse.iter().enumerate() {
            let j = j as usize;
            if j > i {
                buf.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= FFT_SIZE {
            let half = size / 2;
            let step = FFT_SIZE / size;
            for chunk in buf.chunks_exact_mut(size) {
                let (low, high) = chunk.split_at_mut(half);
                for (j, (a, b)) in low.iter_mut().zip(high.iter_mut()).enumerate() {
                    let t = *b * self.twiddles[j * step];
                    *b = *a - t;
                    *a += t;
                }
            }
            size *= 2;
        }
    }

    /// In-place inverse transform WITHOUT the 1/N scale (callers fold it into
    /// precomputed spectra).
    pub fn inverse_unscaled(&self, buf: &mut [Complex; FFT_SIZE]) {
        for v in buf.iter_mut() {
            *v = v.conj();
        }
        self.forward(buf);
        for v in buf.iter_mut() {
            *v = v.conj();
        }
    }
}
