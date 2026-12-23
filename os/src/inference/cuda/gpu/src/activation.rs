// SPDX-License-Identifier: MPL-2.0

//! Positive square after a smooth limit of 16, followed by Q8_0 conversion.
//! The input stays on the device until every activation has a definite
//! binary32 rounding. Only ambiguous blocks go through the scalar functions.

use std::io;

use cuda::{Arg, Buffer, Context, Function};
use transformer::{q8_0, squared_relu};

use crate::model::Kernels;

const WIDTH: usize = 32;

pub struct SmoothSquare {
    kernel: Function,
    // One count and at most one index per warp, even if every lane
    // straddles a midpoint. No input can overflow the list.
    repairs: Buffer,
}

impl SmoothSquare {
    pub fn new(context: &Context, kernels: &Kernels, capacity: usize) -> cuda::Result<Self> {
        Ok(Self {
            kernel: kernels.function("smooth_square_q8")?,
            repairs: Buffer::new(context, (capacity / WIDTH + 1) * 4)?,
        })
    }

    /// For z = 2(x/16) in (0, 20), the kernel evaluates tanh(z/2) as
    /// y/(2+y) with y = expm1(z). The reduced argument r = z - k ln 2
    /// has |r| < 0.35. FMA reduction with k <= 29 errs by at most
    /// 29 * 2^-54 + 2^-55. The degree-14 series tail is bounded by
    /// exp(0.35) * 0.35^15 / 15! < 2e-19. Each term passes through at
    /// most 15 binary64 roundings, including the stored coefficient.
    /// Their absolute error is below 16 * 2^-53 * (exp(0.35)-1).
    ///
    /// For k >= 1 the reduction contributes at most exp(0.35) times
    /// its error. The combined absolute error is then below 3.2e-15,
    /// amplified by 2^k / y < 5 in relative terms. For k = 0 reduction
    /// is exact and the series terms are positive. Including the final
    /// FMA, sum and division, the relative error is below 2e-14.
    /// Allow 2^-45 for the host's binary64 tanh (a platform assumption),
    /// together strictly inside 2^-44 of the GPU result. If the outward
    /// endpoints round differently, redo the whole block on the host.
    /// A single uncertain peak could otherwise alter all 32 codes.
    pub fn quantize(
        &self,
        input: &Buffer,
        len: usize,
        codes: &Buffer,
        scales: &Buffer,
    ) -> io::Result<usize> {
        let blocks = len / WIDTH;
        if len == 0
            || !len.is_multiple_of(WIDTH)
            || len > u32::MAX as usize
            || len > input.len() / 4
            || len > codes.len()
            || blocks > scales.len() / 4
            || blocks >= self.repairs.len() / 4
            || std::ptr::eq(input, codes)
            || std::ptr::eq(input, scales)
            || std::ptr::eq(codes, scales)
        {
            return Err(io::Error::other("invalid activation buffers or shape"));
        }
        self.repairs.write(0, &[0; 4]).map_err(io::Error::other)?;
        cuda::launch(
            self.kernel,
            (blocks as u32).div_ceil(4),
            128,
            0,
            &[
                Arg::Pointer(input.at(0)),
                Arg::Pointer(codes.at(0)),
                Arg::Pointer(scales.at(0)),
                Arg::Pointer(self.repairs.at(0)),
                Arg::U32(blocks as u32),
            ],
        )
        .map_err(io::Error::other)?;
        let mut count = [0; 4];
        self.repairs.read(0, &mut count).map_err(io::Error::other)?;
        let count = u32::from_le_bytes(count) as usize;
        if count == 0 {
            return Ok(0);
        }
        if count > blocks {
            return Err(io::Error::other("invalid activation repair count"));
        }
        let mut ids = vec![0; count * 4];
        self.repairs.read(4, &mut ids).map_err(io::Error::other)?;
        for &id in ids.as_chunks::<4>().0 {
            let block = u32::from_le_bytes(id) as usize;
            if block >= blocks {
                return Err(io::Error::other("invalid activation repair index"));
            }
            let mut values = [0.; WIDTH];
            input
                .read_floats(block * WIDTH * 4, &mut values)
                .map_err(io::Error::other)?;
            let (scale, bytes) = q8_0(&values.map(squared_relu));
            let bytes = bytes.as_chunks::<WIDTH>().0[0].map(|v| v as u8);
            codes
                .write(block * WIDTH, &bytes)
                .map_err(io::Error::other)?;
            scales
                .write_floats(block * 4, &scale)
                .map_err(io::Error::other)?;
        }
        Ok(count)
    }

    /// Check the bytes themselves. A test of the next matrix product
    /// alone can miss a wrong byte when its weight or scale is zero.
    pub fn check(&self, context: &Context) -> io::Result<()> {
        let mut x = [0f32; 9 * WIDTH];
        // With a peak input of one, these give 1.5 and 2.5 after scaling.
        x[..3].copy_from_slice(&[1., f32::from_bits(0x3dde49a5), f32::from_bits(0x3e0f7cd0)]);
        x[WIDTH..WIDTH + 7].copy_from_slice(&[
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.,
            159.,
            160.,
            f32::MAX,
        ]);
        x[2 * WIDTH] = 1e-20;
        x[3 * WIDTH] = f32::from_bits(1);
        for (i, v) in x[4 * WIDTH..7 * WIDTH].iter_mut().enumerate() {
            *v = (i as f32 - 17.) * 1.375;
        }
        // Either side of a rounding midpoint near tanh(u) = u - u³/3.
        // Both lanes must cause just one repair, in the last partial CTA.
        x[8 * WIDTH] = f32::from_bits(0x3bb89ba2);
        x[8 * WIDTH + 1] = f32::from_bits(0x3bb89ba3);
        let input = Buffer::new(context, x.len() * 4).map_err(io::Error::other)?;
        let codes = Buffer::new(context, x.len()).map_err(io::Error::other)?;
        let scales = Buffer::new(context, x.len() / WIDTH * 4).map_err(io::Error::other)?;
        input.write_floats(0, &x).map_err(io::Error::other)?;
        for (len, repairs) in [(x.len(), 1), (WIDTH, 0)] {
            let count = self.quantize(&input, len, &codes, &scales)?;
            let mut bytes = vec![0; len];
            let mut factors = vec![0.; len / WIDTH];
            codes.read(0, &mut bytes).map_err(io::Error::other)?;
            scales
                .read_floats(0, &mut factors)
                .map_err(io::Error::other)?;
            let expected = q8_0(&x.map(squared_relu)[..len]);
            if count != repairs
                || factors
                    .into_iter()
                    .map(f32::to_bits)
                    .ne(expected.0.into_iter().map(f32::to_bits))
                || bytes.iter().map(|&b| b as i8).ne(expected.1)
            {
                return Err(io::Error::other(format!(
                    "smooth square Q8_0 differs for {len} inputs ({count} repairs)"
                )));
            }
        }
        Ok(())
    }
}
