//! Forward-mode dual numbers over a fixed number of local unknowns, for
//! behavioural devices that stamp their exact Jacobian.

use std::ops::{Add, Div, Mul, Neg, Sub};

/// A value and its derivatives with respect to the local unknowns.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dual<const N: usize> {
    /// Value.
    pub v: f64,
    /// Derivatives.
    pub d: [f64; N],
}

impl<const N: usize> Dual<N> {
    pub(crate) fn c(v: f64) -> Self {
        Self { v, d: [0.0; N] }
    }
    pub(crate) fn var(v: f64, k: usize) -> Self {
        let mut d = [0.0; N];
        d[k] = 1.0;
        Self { v, d }
    }
    pub(crate) fn map(self, f: f64, df: f64) -> Self {
        let mut d = self.d;
        for x in &mut d {
            *x *= df;
        }
        Self { v: f, d }
    }
    pub(crate) fn exp_lim(self, max: f64) -> Self {
        if self.v <= max {
            let e = self.v.exp();
            self.map(e, e)
        } else {
            let e = max.exp();
            self.map(e * (1.0 + self.v - max), e)
        }
    }
    pub(crate) fn sqrt(self) -> Self {
        let s = self.v.sqrt();
        self.map(s, 0.5 / s)
    }
    /// Logistic `1 / (1 + exp(−x))`.
    pub(crate) fn sigmoid(self) -> Self {
        let s = if self.v >= 0.0 {
            1.0 / (1.0 + (-self.v).exp())
        } else {
            let e = self.v.exp();
            e / (1.0 + e)
        };
        self.map(s, s * (1.0 - s))
    }
}

impl<const N: usize> Add for Dual<N> {
    type Output = Self;
    fn add(mut self, o: Self) -> Self {
        self.v += o.v;
        for (a, b) in self.d.iter_mut().zip(o.d) {
            *a += b;
        }
        self
    }
}
impl<const N: usize> Sub for Dual<N> {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self + -o
    }
}
impl<const N: usize> Neg for Dual<N> {
    type Output = Self;
    fn neg(self) -> Self {
        self.map(-self.v, -1.0)
    }
}
impl<const N: usize> Mul for Dual<N> {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        let mut d = [0.0; N];
        for (k, x) in d.iter_mut().enumerate() {
            *x = self.d[k] * o.v + self.v * o.d[k];
        }
        Self { v: self.v * o.v, d }
    }
}
impl<const N: usize> Div for Dual<N> {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        let mut d = [0.0; N];
        let o2 = o.v * o.v;
        for (k, x) in d.iter_mut().enumerate() {
            *x = (self.d[k] * o.v - self.v * o.d[k]) / o2;
        }
        Self { v: self.v / o.v, d }
    }
}
impl<const N: usize> Mul<f64> for Dual<N> {
    type Output = Self;
    fn mul(self, k: f64) -> Self {
        self.map(self.v * k, k)
    }
}
impl<const N: usize> Add<f64> for Dual<N> {
    type Output = Self;
    fn add(mut self, k: f64) -> Self {
        self.v += k;
        self
    }
}

impl<const N: usize> Dual<N> {
    /// `ln(1 + exp(x / s)) · s`: a smooth `max(x, 0)` rounded over `s`.
    pub(crate) fn softplus(self, s: f64) -> Self {
        let z = self.v / s;
        if z > 30.0 {
            return self;
        }
        let e = z.exp();
        self.map(s * e.ln_1p(), e / (1.0 + e))
    }
    /// `self` raised to a constant power (`self` > 0).
    pub(crate) fn powf(self, p: f64) -> Self {
        let y = self.v.powf(p);
        self.map(y, p * y / self.v)
    }
}
