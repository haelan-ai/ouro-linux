// SPDX-License-Identifier: MPL-2.0

//! Reduction and rounding order for the ARM64 reference. Small differences
//! at a quantization boundary can select different bytes or different experts.

/// Round each square at the input precision. Accumulating the norm in
/// double precision keeps small terms when a stream has a large outlier.
pub(super) fn squares(x: &[f32]) -> f64 {
    x.iter().map(|v| f64::from(v * v)).sum()
}

fn inverse_rms(x: &[f32], epsilon: f32) -> f32 {
    let mean = (squares(x) / x.len() as f64) as f32;
    (mean + epsilon).sqrt().recip()
}

/// The recurrent query and key divide by sqrt(sum(x²) + epsilon).
/// Keep the two scaling steps of the reference. A floor on the length
/// would amplify small signals before they enter the persistent state.
pub(super) fn direction(x: &mut [f32], epsilon: f32) {
    let n = x.len() as f32;
    let scale = inverse_rms(x, epsilon / n);
    let length = n.sqrt().recip();
    for value in x {
        *value = (*value * scale) * length;
    }
}

pub(super) fn rms_norm(out: &mut [f32], x: &[f32], weights: &[f32], epsilon: f32) {
    let scale = inverse_rms(x, epsilon);
    for ((y, v), w) in out.iter_mut().zip(x).zip(weights) {
        *y = (v * scale) * w;
    }
}

/// A smooth limit before squaring in the dense,
/// shared and routed feed-forward layers. Even values below the limit
/// change, which matters when the next projection is quantized.
pub fn squared_relu(x: f32) -> f32 {
    const LIMIT: f32 = 16.;
    // Round the smooth limit once before squaring. A one-ULP shift
    // here can move a whole activation block to a different Q8 scale.
    let positive = LIMIT * (f64::from(x / LIMIT).tanh() as f32).max(0.);
    positive * positive
}

pub(super) fn silu(x: f32) -> f32 {
    x / (1. + exp_vector(-x))
}

/// Work in complete groups of four, keeping the arithmetic loop free
/// of branches. Only normal values can use the polynomial unconditionally.
/// An exceptional group or incomplete tail takes the scalar path.
pub(super) fn silu_slice(values: &mut [f32]) {
    let (groups, tail) = values.split_at_mut(crate::reuse::lanes(values.len()));
    let (blocks, rest) = groups.as_chunks_mut::<64>();
    for block in blocks {
        let mut normal = true;
        for &x in block.iter() {
            normal &= x.abs() <= 87.;
        }
        if normal {
            for x in block {
                *x = *x / (1. + polynomial(-*x));
            }
        } else {
            for x in block {
                *x = silu(*x);
            }
        }
    }
    for x in rest.iter_mut().chain(tail) {
        *x = silu(*x);
    }
}

// Four-element SiLU and softmax on ARM64 use this polynomial on the
// interval around the nearest power of two. Adding and subtracting 1.5 × 2²³
// rounds the exponent to an integer. Outside the normal range use exp
// directly. Coefficients are binary32 encodings to keep each rounding visible.
fn exp_vector(x: f32) -> f32 {
    if !(-87.0..=87.0).contains(&x) {
        return x.exp();
    }
    polynomial(x)
}

#[inline(always)]
fn polynomial(x: f32) -> f32 {
    let n = x.mul_add(std::f32::consts::LOG2_E, 12_582_912.) - 12_582_912.;
    let r = (-n).mul_add(
        f32::from_bits(0x35bfbe8e),
        (-n).mul_add(f32::from_bits(0x3f317200), x),
    );
    let x2 = r * r;
    let c = f32::from_bits;
    let high = r.mul_add(c(0x3c072010), c(0x3d2b9f17));
    let mid = r.mul_add(c(0x3e2aaf33), c(0x3efffedb));
    let tail = x2.mul_add(x2.mul_add(high, mid), r * c(0x3f7ffff6));
    let power = f32::from_bits(((127 + n as i32) as u32) << 23);
    tail.mul_add(power, power)
}

#[test]
fn fidelity_silu_groups_preserve_each_scalar_rounding_and_tail() {
    let mut inputs = (-8192..=8192)
        .map(|i| i as f32 * (87. / 8192.))
        .collect::<Vec<_>>();
    inputs.extend([
        -0.,
        0.,
        f32::from_bits(1),
        -f32::MIN_POSITIVE,
        -87.,
        87.,
        87.00001,
        -87.00001,
        f32::MAX,
        f32::MIN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ]);
    inputs.resize(inputs.len().next_multiple_of(64), 0.);
    for n in [
        0,
        1,
        2,
        3,
        4,
        5,
        7,
        8,
        17,
        63,
        64,
        65,
        inputs.len() - 1,
        inputs.len(),
    ] {
        let mut actual = inputs[..n].to_vec();
        silu_slice(&mut actual);
        for (&x, &y) in inputs.iter().zip(&actual) {
            assert_eq!(y.to_bits(), silu(x).to_bits(), "input {x}");
        }
    }
}

// Scalar sigmoid and recurrent decay use an exponential reduced on
// a 1/32 grid in base two, with a cubic correction in double precision.
pub(super) fn exp_scalar(x: f32) -> f32 {
    if !(-87.0..=87.0).contains(&x) {
        return x.exp();
    }
    let z = f64::from(x) * std::f64::consts::LOG2_E;
    let k = (z * 32.).round_ties_even() / 32.;
    let r = z - k;
    let t = 0.05550361559341535f64.mul_add(r, 0.2402284522445722);
    let p = t.mul_add(r * r, 0.6931471806916203f64.mul_add(r, 1.));
    (k.exp2() * p) as f32
}

pub(super) fn route(scores: &mut [f32], used: usize, normalize: bool) -> Vec<(usize, f32)> {
    softmax(scores);
    let mut chosen = crate::most_likely(scores, used);
    if normalize {
        let sum = chosen.iter().map(|(_, w)| f64::from(*w)).sum::<f64>() as f32;
        for (_, w) in &mut chosen {
            *w /= sum;
        }
    }
    chosen
}

// Reduce each group in binary32, then sum the groups in binary64.
fn softmax(x: &mut [f32]) {
    let max = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);

    let mut sum = 0f64;
    let (groups, tail) = x.as_chunks_mut::<4>();
    for group in groups {
        for v in group.iter_mut() {
            *v = exp_vector(*v - max);
        }
        let [a, b, c, d] = *group;
        sum += f64::from((a + b) + (c + d));
    }
    for v in tail {
        *v = (*v - max).exp();
        sum += f64::from(*v);
    }
    let scale = sum.recip() as f32;
    for v in x {
        *v *= scale;
    }
}

// The cache masks unused positions. Include enough masked entries to
// reduce the last group with the same arithmetic as the full groups.
pub(super) fn attention_softmax(scores: &mut Vec<f32>) {
    let count = scores.len();
    scores.resize(count.next_multiple_of(4), f32::NEG_INFINITY);
    softmax(scores);
    scores.truncate(count);
}

#[test]
fn fidelity_masked_attention_preserves_the_visible_length() {
    for n in 1..=17 {
        let mut scores = vec![-2.; n];
        attention_softmax(&mut scores);
        assert_eq!(scores, vec![1. / n as f32; n]);
    }
    let mut scores = vec![1000., f32::NEG_INFINITY, 1000.];
    attention_softmax(&mut scores);
    assert_eq!(scores, [0.5, 0., 0.5]);
}
