// SPDX-License-Identifier: MPL-2.0

//! GGUF, the model file format of llama.cpp and ggml: one file holding a
//! model's metadata (its architecture, sizes and tokenizer) and its
//! weights, as tensors aligned so the file can be mapped and read in place.
//!
//! A file is a header, then the tensor data. The header is the magic
//! `GGUF`, a version, the metadata as typed key-value pairs, and a table
//! giving each tensor's name, dimensions, type and offset into the data.
//! The data starts at the first multiple of the alignment after the
//! header: `general.alignment` if the metadata sets it, else 32. All
//! numbers are little-endian. Versions 2 and 3 share this layout; version
//! 1, with 32-bit counts, is long gone.
//!
//! `read` reads the header; the tensors are then read from `data` +
//! `Tensor::offset`, and `Type::dequantize` turns their bytes into `f32`.
//! `write` writes a whole file, as tools that convert models do.

#[cfg(test)]
mod tests;

use std::{
    fmt,
    io::{self, Read, Write},
};

/// The bytes a file starts with.
pub const MAGIC: [u8; 4] = *b"GGUF";

/// The alignment of the tensor data when the metadata sets none.
pub const ALIGNMENT: u64 = 32;

/// The most dimensions a tensor has in ggml.
const DIMENSIONS: u32 = 4;

/// Longest string read, so a damaged length can't ask for all of memory.
/// The longest in real files are chat templates, a few KiB.
const STRING: u64 = 1 << 24;

/// Most items in a metadata array or the tensor table. A tokenizer's token
/// list, the longest, holds a few hundred thousand.
const ITEMS: u64 = 1 << 24;

/// Why a file couldn't be read.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The file doesn't start with `GGUF`.
    Magic,
    /// A version this reader doesn't know.
    Version(u32),
    /// A metadata value of an unknown type.
    Value(u32),
    /// A string that isn't UTF-8.
    Utf8,
    /// A string or array longer than any real file holds.
    Length(u64),
    /// A tensor with no dimensions, more than ggml allows, or a zero one.
    Dimensions(String),
    /// `general.alignment` isn't a power of two.
    Alignment(u64),
    /// A tensor whose offset isn't a multiple of the alignment.
    Offset(String),
    /// Bytes for `Type::dequantize` that don't hold whole blocks, or don't
    /// fit the output.
    Size,
    /// A tensor type `Type::dequantize` can't read yet.
    Unsupported(Type),
    /// Parts of a split file that aren't one whole: why.
    Parts(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(err) => write!(f, "{err}"),
            Error::Magic => write!(f, "not a GGUF file"),
            Error::Version(version) => write!(f, "GGUF version {version} isn't supported"),
            Error::Value(code) => write!(f, "unknown metadata value type {code}"),
            Error::Utf8 => write!(f, "a string isn't UTF-8"),
            Error::Length(length) => write!(f, "a length of {length} is too long"),
            Error::Dimensions(name) => write!(f, "tensor {name} has invalid dimensions"),
            Error::Alignment(alignment) => {
                write!(f, "alignment {alignment} isn't a power of two")
            }
            Error::Offset(name) => write!(f, "tensor {name} isn't aligned"),
            Error::Size => write!(f, "the bytes don't match the number of weights"),
            Error::Unsupported(r#type) => write!(f, "{type} weights can't be read yet"),
            Error::Parts(why) => write!(f, "the file's parts: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Error::Io(err)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A metadata value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    F32(f32),
    F64(f64),
    Bool(bool),
    String(String),
    Array(Vec<Value>),
}

impl Value {
    /// The value's type, as the file numbers them.
    fn code(&self) -> u32 {
        match self {
            Value::U8(_) => 0,
            Value::I8(_) => 1,
            Value::U16(_) => 2,
            Value::I16(_) => 3,
            Value::U32(_) => 4,
            Value::I32(_) => 5,
            Value::F32(_) => 6,
            Value::Bool(_) => 7,
            Value::String(_) => 8,
            Value::Array(_) => 9,
            Value::U64(_) => 10,
            Value::I64(_) => 11,
            Value::F64(_) => 12,
        }
    }

    /// An integer of any width, if it isn't negative.
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Value::U8(n) => Some(n.into()),
            Value::U16(n) => Some(n.into()),
            Value::U32(n) => Some(n.into()),
            Value::U64(n) => Some(n),
            Value::I8(n) => n.try_into().ok(),
            Value::I16(n) => n.try_into().ok(),
            Value::I32(n) => n.try_into().ok(),
            Value::I64(n) => n.try_into().ok(),
            _ => None,
        }
    }

    /// A float of either width.
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::F32(n) => Some(n.into()),
            Value::F64(n) => Some(n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(values) => Some(values),
            _ => None,
        }
    }
}

/// How a tensor's weights are stored: ggml's type, by its number, under
/// ggml's own names.
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    F32,
    F16,
    /// Blocks of 32 weights: an `f16` scale, then 32 `i8`s it multiplies.
    Q8_0,
    /// Super-blocks of 256 weights in 8 blocks of 32, each with a 6-bit
    /// scale and minimum, under an `f16` scale for each: 4 bits a weight.
    Q4_K,
    /// Super-blocks of 256 weights in 16 blocks of 16, each with an 8-bit
    /// scale, under an `f16` scale: 6 bits a weight.
    Q6_K,
    /// bfloat16: an `f32`'s top 16 bits.
    BF16,
    /// One E8M0 scale shared by 32 four-bit E2M1 weights.
    MXFP4,
    /// Any other ggml type; its tensors are listed but not read.
    Other(u32),
}

impl Type {
    fn code(self) -> u32 {
        match self {
            Type::F32 => 0,
            Type::F16 => 1,
            Type::Q8_0 => 8,
            Type::Q4_K => 12,
            Type::Q6_K => 14,
            Type::BF16 => 30,
            Type::MXFP4 => 39,
            Type::Other(code) => code,
        }
    }

    fn from_code(code: u32) -> Type {
        match code {
            0 => Type::F32,
            1 => Type::F16,
            8 => Type::Q8_0,
            12 => Type::Q4_K,
            14 => Type::Q6_K,
            30 => Type::BF16,
            39 => Type::MXFP4,
            code => Type::Other(code),
        }
    }

    /// Weights in one block, and the block's size in bytes.
    fn block(self) -> Option<(usize, usize)> {
        match self {
            Type::F32 => Some((1, 4)),
            Type::F16 => Some((1, 2)),
            Type::Q8_0 => Some((32, 34)),
            Type::Q4_K => Some((256, 144)),
            Type::Q6_K => Some((256, 210)),
            Type::BF16 => Some((1, 2)),
            Type::MXFP4 => Some((32, 17)),
            Type::Other(_) => None,
        }
    }

    /// How many weights a block of this type holds, if this reader knows
    /// the type.
    pub fn block_weights(self) -> Option<usize> {
        self.block().map(|(per, _)| per)
    }

    /// Bytes `weights` weights take, if this reader knows the type.
    pub fn size(self, weights: u64) -> Option<u64> {
        let (per, bytes) = self.block()?;
        let (per, bytes) = (per as u64, bytes as u64);
        weights
            .is_multiple_of(per)
            .then_some(weights / per)?
            .checked_mul(bytes)
    }

    /// Turns `bytes` of weights of this type into `out`, one `f32` each:
    /// `out` sets how many.
    pub fn dequantize(self, bytes: &[u8], out: &mut [f32]) -> Result<()> {
        let (per, size) = self.block().ok_or(Error::Unsupported(self))?;
        if !out.len().is_multiple_of(per) || bytes.len() != out.len() / per * size {
            return Err(Error::Size);
        }
        let blocks = bytes.chunks_exact(size).zip(out.chunks_exact_mut(per));
        match self {
            Type::F32 => {
                for (b, o) in blocks {
                    o[0] = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
            }
            Type::F16 => {
                for (b, o) in blocks {
                    o[0] = half(u16::from_le_bytes([b[0], b[1]]));
                }
            }
            Type::Q8_0 => {
                for (b, o) in blocks {
                    let scale = half(u16::from_le_bytes([b[0], b[1]]));
                    for (q, w) in b[2..].iter().zip(o) {
                        *w = scale * f32::from(*q as i8);
                    }
                }
            }
            Type::Q4_K => {
                for (b, o) in blocks {
                    q4_k(b, o);
                }
            }
            Type::Q6_K => {
                for (b, o) in blocks {
                    q6_k(b, o);
                }
            }
            Type::BF16 => {
                for (b, o) in blocks {
                    o[0] = f32::from_bits(u32::from(u16::from_le_bytes([b[0], b[1]])) << 16);
                }
            }
            Type::MXFP4 => {
                for (b, o) in blocks {
                    let (scale, weights) = mxfp4(b.try_into().expect("one MXFP4 block"));
                    for (dst, weight) in o.iter_mut().zip(weights) {
                        *dst = scale * f32::from(weight);
                    }
                }
            }
            Type::Other(_) => unreachable!(),
        }
        Ok(())
    }
}

/// One GGML MXFP4 block as integers and their common multiplier. E2M1
/// includes halves, so the integers count half units. Each byte pairs
/// positions i and i + 16, with the earlier weight in the low nibble.
#[inline]
pub fn mxfp4(block: &[u8; 17]) -> (f32, [i8; 32]) {
    const HALF_UNITS: [i8; 16] = [0, 1, 2, 3, 4, 6, 8, 12, 0, -1, -2, -3, -4, -6, -8, -12];
    // 2^(exponent - 127) / 2. The first two results are subnormal.
    let scale = f32::from_bits(match block[0] {
        0 => 1 << 21,
        1 => 1 << 22,
        e => u32::from(e - 1) << 23,
    });
    let mut weights = [0; 32];
    for (i, &pair) in block[1..].iter().enumerate() {
        weights[i] = HALF_UNITS[usize::from(pair & 15)];
        weights[i + 16] = HALF_UNITS[usize::from(pair >> 4)];
    }
    (scale, weights)
}

/// One Q4_K super-block, 144 bytes, as 256 weights, the way ggml lays it
/// out: the scale `d` and the minimum's scale `dmin`, both `f16`; 12 bytes
/// packing eight 6-bit scales and eight 6-bit minimums; then 128 bytes of
/// 4-bit weights, each 32 bytes holding two blocks, low nibbles first.
fn q4_k(block: &[u8], out: &mut [f32]) {
    let d = half(u16::from_le_bytes([block[0], block[1]]));
    let dmin = half(u16::from_le_bytes([block[2], block[3]]));
    let scales = &block[4..16];
    let quants = &block[16..144];
    // The j-th block's 6-bit scale and minimum.
    let scale_min = |j: usize| -> (f32, f32) {
        let (scale, min) = if j < 4 {
            (scales[j] & 63, scales[j + 4] & 63)
        } else {
            (
                (scales[j + 4] & 0xf) | ((scales[j - 4] >> 6) << 4),
                (scales[j + 4] >> 4) | ((scales[j] >> 6) << 4),
            )
        };
        (d * f32::from(scale), dmin * f32::from(min))
    };
    for (pair, (q, o)) in quants
        .chunks_exact(32)
        .zip(out.chunks_exact_mut(64))
        .enumerate()
    {
        let (low_scale, low_min) = scale_min(2 * pair);
        let (high_scale, high_min) = scale_min(2 * pair + 1);
        let (low, high) = o.split_at_mut(32);
        for ((&q, l), h) in q.iter().zip(low).zip(high) {
            *l = low_scale * f32::from(q & 0xf) - low_min;
            *h = high_scale * f32::from(q >> 4) - high_min;
        }
    }
}

/// One Q6_K super-block, 210 bytes, as 256 weights, the way ggml lays it
/// out: 128 bytes of each weight's low 4 bits, 64 of its high 2, sixteen
/// signed 8-bit scales, then the `f16` scale; weights are offset by 32.
fn q6_k(block: &[u8], out: &mut [f32]) {
    let d = half(u16::from_le_bytes([block[208], block[209]]));
    for half_block in 0..2 {
        let low = &block[64 * half_block..][..64];
        let high = &block[128 + 32 * half_block..][..32];
        let scales = &block[192 + 8 * half_block..][..8];
        let o = &mut out[128 * half_block..][..128];
        for l in 0..32 {
            let is = l / 16;
            let q = |low: u8, shift: u8| -> f32 {
                f32::from((low | (((high[l] >> shift) & 3) << 4)) as i8 - 32)
            };
            let scale = |k: usize| d * f32::from(scales[is + k] as i8);
            o[l] = scale(0) * q(low[l] & 0xf, 0);
            o[l + 32] = scale(2) * q(low[l + 32] & 0xf, 2);
            o[l + 64] = scale(4) * q(low[l] >> 4, 4);
            o[l + 96] = scale(6) * q(low[l + 32] >> 4, 6);
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::F32 => write!(f, "F32"),
            Type::F16 => write!(f, "F16"),
            Type::Q8_0 => write!(f, "Q8_0"),
            Type::Q4_K => write!(f, "Q4_K"),
            Type::Q6_K => write!(f, "Q6_K"),
            Type::BF16 => write!(f, "BF16"),
            Type::MXFP4 => write!(f, "MXFP4"),
            Type::Other(code) => write!(f, "ggml type {code}"),
        }
    }
}

/// An IEEE 754 half-precision float's bits as an `f32`, exactly.
pub fn half(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exponent = u32::from(bits >> 10) & 0x1f;
    let fraction = u32::from(bits) & 0x3ff;
    let bits = match exponent {
        // Zero, or subnormal: the fraction times 2^-24, which f32 holds
        // exactly.
        0 => {
            let magnitude = fraction as f32 * f32::from_bits(0x3380_0000);
            return if sign == 0 { magnitude } else { -magnitude };
        }
        // Infinity, or NaN with its payload kept.
        0x1f => sign | 0x7f80_0000 | fraction << 13,
        // Rebias the exponent from 15 to 127.
        _ => sign | (exponent + 112) << 23 | fraction << 13,
    };
    f32::from_bits(bits)
}

/// An `f32` as the nearest IEEE 754 half-precision float's bits, ties to
/// even, as hardware rounds: too large for a half is infinity, too small
/// zero.
pub fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let fraction = bits & 0x7f_ffff;
    if exponent == 0xff {
        // Infinity, or NaN kept a NaN.
        return sign | 0x7c00 | if fraction == 0 { 0 } else { 0x200 };
    }
    // Rebias from 127 to 15.
    let rebiased = exponent - 112;
    if rebiased >= 0x1f {
        return sign | 0x7c00;
    }
    // Keep `kept` of the 24 significant bits, rounding off the rest.
    let round = |significand: u32, dropped: u32| -> u32 {
        let kept = significand >> dropped;
        let rest = significand & ((1 << dropped) - 1);
        let halfway = 1 << (dropped - 1);
        kept + u32::from(rest > halfway || (rest == halfway && kept & 1 == 1))
    };
    if rebiased <= 0 {
        // A subnormal half: the significand times 2^-24.
        if rebiased < -10 {
            return sign;
        }
        let significand = fraction | 0x80_0000;
        return sign | round(significand, (14 - rebiased) as u32) as u16;
    }
    // A carry out of the fraction moves the exponent up, as it should.
    sign | (((rebiased as u32) << 10) + round(fraction, 13)) as u16
}

/// One entry in the tensor table.
#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    pub name: String,
    /// Fastest-varying first, as ggml orders them: a matrix of `rows` rows
    /// of `columns` weights is `[columns, rows]`.
    pub dimensions: Vec<u64>,
    pub r#type: Type,
    /// Where its bytes start, from the start of the tensor data.
    pub offset: u64,
}

impl Tensor {
    /// How many weights it holds.
    pub fn weights(&self) -> u64 {
        self.dimensions.iter().product()
    }

    /// How many bytes it takes, if this reader knows its type.
    pub fn size(&self) -> Option<u64> {
        self.r#type.size(self.weights())
    }
}

/// Everything before the tensor data.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub version: u32,
    /// In file order; keys are unique in a valid file.
    pub metadata: Vec<(String, Value)>,
    pub tensors: Vec<Tensor>,
    /// Where the tensor data starts, from the start of the file.
    pub data: u64,
}

/// A model's parameters, as its name counts them (`qwen4-35b-a3b`: 35B,
/// 3B active): the weights it computes through, not tables it only looks
/// a row up in for each token, nor layers it doesn't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameters {
    /// Every weight it computes through: no per-layer embedding table
    /// (`per_layer_token_embd`, which Gemma 3n's effective count leaves
    /// out too), and no layer past those it runs (`nextn_predict_layers`,
    /// the last of `block_count`, which only predict tokens ahead).
    pub total: u64,
    /// Those a token is computed through: of a mixture of experts, only
    /// the share of each expert tensor its `expert_used_count` of
    /// `expert_count` take; and no input embedding, a row of which is
    /// read, unless the output shares it.
    pub active: u64,
}

impl Header {
    /// Its parameters, counted from its tensors and metadata (`Parameters`).
    pub fn parameters(&self) -> Parameters {
        let architecture = self
            .get("general.architecture")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let number = |key: &str| {
            self.get(&format!("{architecture}.{key}"))
                .and_then(Value::as_u64)
        };
        let run = number("block_count")
            .map(|blocks| blocks.saturating_sub(number("nextn_predict_layers").unwrap_or(0)));
        let experts = number("expert_count")
            .zip(number("expert_used_count"))
            .filter(|(count, _)| *count > 0);
        let tied = !self.tensors.iter().any(|t| t.name == "output.weight");
        let mut counted = Parameters {
            total: 0,
            active: 0,
        };
        for tensor in &self.tensors {
            let layer = tensor
                .name
                .strip_prefix("blk.")
                .and_then(|rest| rest.split('.').next())
                .and_then(|n| n.parse::<u64>().ok());
            if run.zip(layer).is_some_and(|(run, layer)| layer >= run)
                || tensor.name == "per_layer_token_embd.weight"
            {
                continue;
            }
            let weights = tensor.weights();
            counted.total += weights;
            counted.active += match experts {
                Some((count, used)) if tensor.name.contains("_exps.") => weights * used / count,
                _ if tensor.name == "token_embd.weight" && !tied => 0,
                _ => weights,
            };
        }
        counted
    }

    /// The metadata value under `key`, such as `general.architecture`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.metadata.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The tensor called `name`, such as `blk.0.attn_q.weight`.
    pub fn tensor(&self, name: &str) -> Option<&Tensor> {
        self.tensors.iter().find(|t| t.name == name)
    }
}

/// Reads a file split into parts (`gguf-split`'s `split.no` of
/// `split.count`), from each part's start, given with its length in bytes,
/// in any order: as one header over the parts laid back to back in their
/// order, so each tensor's place is in that one flat space. The metadata
/// is the first part's; a file in one part reads as `read` reads it.
pub fn read_parts<R: Read>(parts: Vec<(R, u64)>) -> Result<Header> {
    let mut read_ones = Vec::with_capacity(parts.len());
    for (reader, length) in parts {
        let header = read(reader)?;
        let no = header.get("split.no").and_then(Value::as_u64).unwrap_or(0);
        read_ones.push((no, header, length));
    }
    read_ones.sort_by_key(|(no, _, _)| *no);
    join(read_ones)
}

/// Join headers for a reader whose byte ranges are already in physical
/// order. Never sort the headers independently of that reader.
pub fn ordered_parts(parts: Vec<(Header, u64)>) -> Result<Header> {
    let count = parts.len();
    let mut ordered = Vec::with_capacity(count);
    for (header, length) in parts {
        let no = match header.get("split.no") {
            None if count == 1 => 0,
            value => value
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::Parts("missing or invalid split.no".into()))?,
        };
        ordered.push((no, header, length));
    }
    join(ordered)
}

fn join(read_ones: Vec<(u64, Header, u64)>) -> Result<Header> {
    let count = read_ones.len() as u64;
    for (at, (no, header, _)) in read_ones.iter().enumerate() {
        let says = header
            .get("split.count")
            .and_then(Value::as_u64)
            .unwrap_or(1);
        if *no != at as u64 || says != count {
            return Err(Error::Parts(format!(
                "part {no} of {says} where {count} parts, numbered from 0, were given"
            )));
        }
    }
    let mut iter = read_ones.into_iter();
    let (_, mut first, mut before) = iter.next().ok_or(Error::Parts("none".to_owned()))?;
    let data = first.data;
    for (_, header, length) in iter {
        for mut tensor in header.tensors {
            // Its place in the flat space, from the first part's data.
            tensor.offset = before
                .checked_add(header.data)
                .and_then(|at| at.checked_add(tensor.offset))
                .and_then(|at| at.checked_sub(data))
                .ok_or(Error::Size)?;
            first.tensors.push(tensor);
        }
        before = before.checked_add(length).ok_or(Error::Size)?;
    }
    Ok(first)
}

/// Reads a file's header from its start.
pub fn read(reader: impl Read) -> Result<Header> {
    let mut r = Reader {
        inner: reader,
        at: 0,
    };
    let mut magic = [0; 4];
    r.bytes(&mut magic)?;
    if magic != MAGIC {
        return Err(Error::Magic);
    }
    let version = r.u32()?;
    if !(2..=3).contains(&version) {
        return Err(Error::Version(version));
    }
    let tensors = r.count()?;
    let pairs = r.count()?;

    let mut metadata = Vec::with_capacity(pairs.min(1024) as usize);
    for _ in 0..pairs {
        let key = r.string()?;
        let code = r.u32()?;
        let value = r.value(code)?;
        metadata.push((key, value));
    }

    let mut table = Vec::with_capacity(tensors.min(1024) as usize);
    for _ in 0..tensors {
        let name = r.string()?;
        let count = r.u32()?;
        if count == 0 || count > DIMENSIONS {
            return Err(Error::Dimensions(name));
        }
        let mut dimensions = Vec::with_capacity(count as usize);
        for _ in 0..count {
            dimensions.push(r.u64()?);
        }
        let weights = dimensions
            .iter()
            .try_fold(1u64, |product, &d| product.checked_mul(d).filter(|_| d > 0));
        if weights.is_none() {
            return Err(Error::Dimensions(name));
        }
        let r#type = Type::from_code(r.u32()?);
        let offset = r.u64()?;
        table.push(Tensor {
            name,
            dimensions,
            r#type,
            offset,
        });
    }

    let header = Header {
        version,
        metadata,
        tensors: table,
        data: 0,
    };
    let alignment = match header.get("general.alignment") {
        Some(value) => value.as_u64().unwrap_or(0),
        None => ALIGNMENT,
    };
    if !alignment.is_power_of_two() {
        return Err(Error::Alignment(alignment));
    }
    if let Some(tensor) = header
        .tensors
        .iter()
        .find(|t| !t.offset.is_multiple_of(alignment))
    {
        return Err(Error::Offset(tensor.name.clone()));
    }
    Ok(Header {
        data: r.at.next_multiple_of(alignment),
        ..header
    })
}

/// Reads the header's little-endian fields, counting bytes read so the
/// tensor data's start can be found.
struct Reader<R> {
    inner: R,
    at: u64,
}

impl<R: Read> Reader<R> {
    fn bytes(&mut self, buf: &mut [u8]) -> Result<()> {
        self.inner.read_exact(buf)?;
        self.at += buf.len() as u64;
        Ok(())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut buf = [0; N];
        self.bytes(&mut buf)?;
        Ok(buf)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    /// A count of items, within what a real file holds.
    fn count(&mut self) -> Result<u64> {
        let count = self.u64()?;
        if count > ITEMS {
            return Err(Error::Length(count));
        }
        Ok(count)
    }

    fn string(&mut self) -> Result<String> {
        let length = self.u64()?;
        if length > STRING {
            return Err(Error::Length(length));
        }
        let mut buf = vec![0; length as usize];
        self.bytes(&mut buf)?;
        String::from_utf8(buf).map_err(|_| Error::Utf8)
    }

    fn value(&mut self, code: u32) -> Result<Value> {
        Ok(match code {
            0 => Value::U8(u8::from_le_bytes(self.array()?)),
            1 => Value::I8(i8::from_le_bytes(self.array()?)),
            2 => Value::U16(u16::from_le_bytes(self.array()?)),
            3 => Value::I16(i16::from_le_bytes(self.array()?)),
            4 => Value::U32(self.u32()?),
            5 => Value::I32(i32::from_le_bytes(self.array()?)),
            6 => Value::F32(f32::from_le_bytes(self.array()?)),
            7 => Value::Bool(self.array::<1>()?[0] != 0),
            8 => Value::String(self.string()?),
            9 => {
                let code = self.u32()?;
                let count = self.count()?;
                let mut values = Vec::with_capacity(count.min(1024) as usize);
                for _ in 0..count {
                    values.push(self.value(code)?);
                }
                Value::Array(values)
            }
            10 => Value::U64(self.u64()?),
            11 => Value::I64(i64::from_le_bytes(self.array()?)),
            12 => Value::F64(f64::from_le_bytes(self.array()?)),
            code => return Err(Error::Value(code)),
        })
    }
}

/// A tensor to write: its name, dimensions (fastest-varying first), type,
/// and bytes.
pub struct Data<'a> {
    pub name: &'a str,
    pub dimensions: &'a [u64],
    pub r#type: Type,
    pub bytes: &'a [u8],
}

/// Writes a whole file, version 3: the metadata, the tensor table, and
/// each tensor's bytes, aligned to `ALIGNMENT`.
pub fn write(out: impl Write, metadata: &[(String, Value)], tensors: &[Data]) -> io::Result<()> {
    let mut w = io::BufWriter::new(out);
    let mut at = 0u64;
    let mut put = |w: &mut io::BufWriter<_>, bytes: &[u8]| {
        at += bytes.len() as u64;
        w.write_all(bytes)
    };
    put(&mut w, &MAGIC)?;
    put(&mut w, &3u32.to_le_bytes())?;
    put(&mut w, &(tensors.len() as u64).to_le_bytes())?;
    put(&mut w, &(metadata.len() as u64).to_le_bytes())?;
    for (key, value) in metadata {
        put(&mut w, &encode_string(key))?;
        put(&mut w, &value.code().to_le_bytes())?;
        put(&mut w, &encode(value))?;
    }
    let mut offset = 0u64;
    for tensor in tensors {
        put(&mut w, &encode_string(tensor.name))?;
        put(&mut w, &(tensor.dimensions.len() as u32).to_le_bytes())?;
        for d in tensor.dimensions {
            put(&mut w, &d.to_le_bytes())?;
        }
        put(&mut w, &tensor.r#type.code().to_le_bytes())?;
        put(&mut w, &offset.to_le_bytes())?;
        offset = (offset + tensor.bytes.len() as u64).next_multiple_of(ALIGNMENT);
    }
    let padding = |w: &mut io::BufWriter<_>, at: u64| {
        w.write_all(&vec![0; (at.next_multiple_of(ALIGNMENT) - at) as usize])
    };
    padding(&mut w, at)?;
    for tensor in tensors {
        w.write_all(tensor.bytes)?;
        padding(&mut w, tensor.bytes.len() as u64)?;
    }
    w.flush()
}

fn encode_string(s: &str) -> Vec<u8> {
    let mut bytes = (s.len() as u64).to_le_bytes().to_vec();
    bytes.extend(s.as_bytes());
    bytes
}

/// A value's bytes, without its type.
fn encode(value: &Value) -> Vec<u8> {
    match value {
        Value::U8(n) => n.to_le_bytes().to_vec(),
        Value::I8(n) => n.to_le_bytes().to_vec(),
        Value::U16(n) => n.to_le_bytes().to_vec(),
        Value::I16(n) => n.to_le_bytes().to_vec(),
        Value::U32(n) => n.to_le_bytes().to_vec(),
        Value::I32(n) => n.to_le_bytes().to_vec(),
        Value::U64(n) => n.to_le_bytes().to_vec(),
        Value::I64(n) => n.to_le_bytes().to_vec(),
        Value::F32(n) => n.to_le_bytes().to_vec(),
        Value::F64(n) => n.to_le_bytes().to_vec(),
        Value::Bool(b) => vec![u8::from(*b)],
        Value::String(s) => encode_string(s),
        Value::Array(values) => {
            // Arrays hold one type; an empty one says U8.
            let code = values.first().map_or(0, Value::code);
            let mut bytes = code.to_le_bytes().to_vec();
            bytes.extend((values.len() as u64).to_le_bytes());
            for value in values {
                bytes.extend(encode(value));
            }
            bytes
        }
    }
}
