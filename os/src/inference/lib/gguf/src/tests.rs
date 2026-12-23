// SPDX-License-Identifier: MPL-2.0

use super::*;

/// Writes a GGUF file's header the way the spec lays it out.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new(version: u32, tensors: u64, pairs: u64) -> Self {
        let mut w = Writer::default();
        w.bytes.extend(MAGIC);
        w.u32(version);
        w.u64(tensors);
        w.u64(pairs);
        w
    }

    fn u32(&mut self, n: u32) -> &mut Self {
        self.bytes.extend(n.to_le_bytes());
        self
    }

    fn u64(&mut self, n: u64) -> &mut Self {
        self.bytes.extend(n.to_le_bytes());
        self
    }

    fn string(&mut self, s: &str) -> &mut Self {
        self.u64(s.len() as u64);
        self.bytes.extend(s.as_bytes());
        self
    }

    fn tensor(&mut self, name: &str, dimensions: &[u64], code: u32, offset: u64) -> &mut Self {
        self.string(name).u32(dimensions.len() as u32);
        for &d in dimensions {
            self.u64(d);
        }
        self.u32(code).u64(offset)
    }
}

/// A small model's header: metadata of every kind a model uses, and two
/// tensors.
fn model() -> Vec<u8> {
    let mut w = Writer::new(3, 2, 6);
    w.string("general.architecture").u32(8).string("llama");
    w.string("llama.block_count").u32(4).u32(2);
    w.string("llama.rope.freq_base").u32(6);
    w.bytes.extend(10000f32.to_le_bytes());
    w.string("tokenizer.ggml.tokens").u32(9).u32(8).u64(3);
    w.string("<s>").string("</s>").string("hello");
    w.string("tokenizer.ggml.add_bos_token").u32(7);
    w.bytes.push(1);
    w.string("general.file_type")
        .u32(11)
        .bytes
        .extend((-1i64).to_le_bytes());
    w.tensor("token_embd.weight", &[64, 3], 8, 0);
    w.tensor("output_norm.weight", &[64], 0, 224);
    w.bytes
}

#[test]
fn reads_a_header() {
    let bytes = model();
    let header = read(&bytes[..]).unwrap();
    assert_eq!(header.version, 3);
    assert_eq!(header.metadata.len(), 6);
    assert_eq!(
        header.get("general.architecture").unwrap().as_str(),
        Some("llama")
    );
    assert_eq!(header.get("llama.block_count").unwrap().as_u64(), Some(2));
    assert_eq!(
        header.get("llama.rope.freq_base").unwrap().as_f64(),
        Some(10000.0)
    );
    let tokens = header
        .get("tokenizer.ggml.tokens")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(tokens[2], Value::String("hello".into()));
    assert_eq!(
        header.get("tokenizer.ggml.add_bos_token"),
        Some(&Value::Bool(true))
    );
    assert_eq!(header.get("general.file_type").unwrap().as_u64(), None);
    assert_eq!(header.get("missing"), None);

    let embedding = header.tensor("token_embd.weight").unwrap();
    assert_eq!(embedding.r#type, Type::Q8_0);
    assert_eq!(embedding.weights(), 192);
    assert_eq!(embedding.size(), Some(6 * 34));
    let norm = header.tensor("output_norm.weight").unwrap();
    assert_eq!(
        (norm.r#type, norm.offset, norm.size()),
        (Type::F32, 224, Some(256))
    );

    // The data starts at the first multiple of 32 after the header.
    assert_eq!(header.data, (bytes.len() as u64).next_multiple_of(32));
    assert!(header.data >= bytes.len() as u64);
}

#[test]
fn reads_version_2() {
    let mut bytes = model();
    bytes[4] = 2;
    assert_eq!(read(&bytes[..]).unwrap().version, 2);
}

#[test]
fn follows_the_files_alignment() {
    let mut w = Writer::new(3, 1, 1);
    w.string("general.alignment").u32(4).u32(256);
    w.tensor("a", &[8], 0, 256);
    let header = read(&w.bytes[..]).unwrap();
    assert_eq!(header.data, 256);

    let mut w = Writer::new(3, 1, 1);
    w.string("general.alignment").u32(4).u32(256);
    w.tensor("a", &[8], 0, 32);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Offset(name)) if name == "a"));

    let mut w = Writer::new(3, 0, 1);
    w.string("general.alignment").u32(4).u32(48);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Alignment(48))));
}

#[test]
fn keeps_tensors_of_types_it_cant_read() {
    let mut w = Writer::new(3, 1, 0);
    w.tensor("blk.0.ffn_down.weight", &[256, 2], 2, 0);
    let header = read(&w.bytes[..]).unwrap();
    let tensor = &header.tensors[0];
    assert_eq!(tensor.r#type, Type::Other(2));
    assert_eq!(tensor.size(), None);
}

#[test]
fn refuses_what_isnt_a_valid_header() {
    let mut bytes = model();
    bytes[0] = b'g';
    assert!(matches!(read(&bytes[..]), Err(Error::Magic)));

    for version in [1, 4] {
        let mut bytes = model();
        bytes[4] = version;
        assert!(matches!(read(&bytes[..]), Err(Error::Version(v)) if v == version.into()));
    }

    let mut w = Writer::new(3, 0, 1);
    w.string("key").u32(13);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Value(13))));

    let mut w = Writer::new(3, 0, 1);
    w.u64(2).bytes.extend([0xff, 0xfe]);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Utf8)));

    let mut w = Writer::new(3, 0, 1);
    w.u64(u64::MAX);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Length(u64::MAX))));

    let w = Writer::new(3, u64::MAX, 0);
    assert!(matches!(read(&w.bytes[..]), Err(Error::Length(u64::MAX))));

    for dimensions in [&[][..], &[1, 2, 3, 4, 5], &[4, 0], &[u64::MAX, 2]] {
        let mut w = Writer::new(3, 1, 0);
        w.tensor("t", dimensions, 0, 0);
        assert!(matches!(read(&w.bytes[..]), Err(Error::Dimensions(name)) if name == "t"));
    }

    // Cut short anywhere, it is an I/O error, never a panic.
    let bytes = model();
    for end in 0..bytes.len() {
        assert!(matches!(
            read(&bytes[..end]),
            Err(Error::Io(_)) | Err(Error::Magic)
        ));
    }
}

#[test]
fn converts_half_floats_exactly() {
    for (bits, value) in [
        (0x0000, 0.0),
        (0x3c00, 1.0),
        (0xc000, -2.0),
        (0x3555, 0.333_251_95),
        (0x7bff, 65504.0),
        (0x0001, 5.960_464_5e-8),
        (0x03ff, 6.097_555e-5),
        (0x0400, 6.103_515_6e-5),
        (0x7c00, f32::INFINITY),
        (0xfc00, f32::NEG_INFINITY),
    ] {
        assert_eq!(half(bits), value, "{bits:#06x}");
    }
    assert!(half(0x8000) == 0.0 && half(0x8000).is_sign_negative());
    assert!(half(0x8001) < 0.0);
    assert!(half(0x7e00).is_nan());
}

#[test]
fn dequantizes() {
    let mut out = [0.0; 2];
    let bytes: Vec<u8> = [1.5f32, -0.25]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    Type::F32.dequantize(&bytes, &mut out).unwrap();
    assert_eq!(out, [1.5, -0.25]);

    Type::F16
        .dequantize(&[0x00, 0x3c, 0x00, 0xc0], &mut out)
        .unwrap();
    assert_eq!(out, [1.0, -2.0]);

    // Two blocks: scale 0.5 over -128..=-97, then scale -2 over 0..32.
    let mut bytes = vec![0x00, 0x38];
    bytes.extend((-128i8..-96).map(|q| q as u8));
    bytes.extend([0x00, 0xc0]);
    bytes.extend(0u8..32);
    let mut out = [0.0; 64];
    Type::Q8_0.dequantize(&bytes, &mut out).unwrap();
    assert_eq!(out[0], -64.0);
    assert_eq!(out[31], -48.5);
    assert_eq!(out[32], 0.0);
    assert_eq!(out[63], -62.0);
}

#[test]
fn dequantizes_only_whole_blocks_it_knows() {
    let mut out = [0.0; 32];
    assert!(matches!(
        Type::Q8_0.dequantize(&[0; 33], &mut out),
        Err(Error::Size)
    ));
    assert!(matches!(
        Type::Q8_0.dequantize(&[0; 34], &mut out[..16]),
        Err(Error::Size)
    ));
    assert!(matches!(
        Type::F16.dequantize(&[0; 63], &mut out),
        Err(Error::Size)
    ));
    assert!(matches!(
        Type::Other(2).dequantize(&[0; 18], &mut out),
        Err(Error::Unsupported(Type::Other(2)))
    ));
    assert_eq!(Type::Q8_0.size(33), None);
    assert_eq!(Type::F16.size(3), Some(6));
}

#[test]
fn reads_signed_integers_as_unsigned_only_when_not_negative() {
    assert_eq!(Value::I32(7).as_u64(), Some(7));
    assert_eq!(Value::I8(-1).as_u64(), None);
    assert_eq!(Value::String("7".into()).as_u64(), None);
    assert_eq!(Value::F32(0.5).as_f64(), Some(0.5));
}

#[test]
fn writes_what_it_reads() {
    let metadata = vec![
        (
            "general.architecture".to_string(),
            Value::String("llama".into()),
        ),
        ("llama.block_count".to_string(), Value::U32(2)),
        (
            "tokenizer.ggml.scores".to_string(),
            Value::Array(vec![Value::F32(-1.5), Value::F32(0.0)]),
        ),
        ("tokenizer.ggml.merges".to_string(), Value::Array(vec![])),
        ("general.file_type".to_string(), Value::I64(-3)),
        ("flag".to_string(), Value::Bool(true)),
    ];
    let norm: Vec<u8> = [1.0f32, 2.0, 3.0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let mut q8 = vec![0x00, 0x3c];
    q8.extend(1u8..=32);
    let tensors = [
        Data {
            name: "output_norm.weight",
            dimensions: &[3],
            r#type: Type::F32,
            bytes: &norm,
        },
        Data {
            name: "token_embd.weight",
            dimensions: &[32, 1],
            r#type: Type::Q8_0,
            bytes: &q8,
        },
    ];
    let mut file = Vec::new();
    write(&mut file, &metadata, &tensors).unwrap();

    let header = read(&file[..]).unwrap();
    assert_eq!(header.metadata, metadata);
    assert_eq!(header.data % ALIGNMENT, 0);
    for data in &tensors {
        let tensor = header.tensor(data.name).unwrap();
        assert_eq!(
            (&tensor.dimensions[..], tensor.r#type),
            (data.dimensions, data.r#type)
        );
        let start = (header.data + tensor.offset) as usize;
        let size = tensor.size().unwrap() as usize;
        assert_eq!(&file[start..start + size], data.bytes);
    }
    let embedding = header.tensor("token_embd.weight").unwrap();
    let start = (header.data + embedding.offset) as usize;
    let mut out = [0.0; 32];
    Type::Q8_0
        .dequantize(&file[start..start + 34], &mut out)
        .unwrap();
    assert_eq!(out[31], 32.0);
}

#[test]
fn dequantizes_k_quants() {
    // Q4_K: d 1, dmin 0.5; block 0's scale 2 and minimum 3, block 1's 4
    // and 1; every weight's nibbles 5 (low) and 9 (high).
    let mut block = vec![0u8; 144];
    block[0..2].copy_from_slice(&[0x00, 0x3c]);
    block[2..4].copy_from_slice(&[0x00, 0x38]);
    block[4] = 2;
    block[5] = 4;
    block[8] = 3;
    block[9] = 1;
    for q in &mut block[16..] {
        *q = 0x95;
    }
    let mut out = vec![0.0; 256];
    Type::Q4_K.dequantize(&block, &mut out).unwrap();
    assert_eq!(out[0], 2.0 * 5.0 - 0.5 * 3.0);
    assert_eq!(out[32], 4.0 * 9.0 - 0.5 * 1.0);
    // Blocks 2 and up have scale and minimum 0 here.
    assert_eq!(out[64], 0.0);

    // Q6_K: d 1, every scale 1 except the first, 2; low bits 1, high bits
    // 2 (so 1 | 2 << 4 = 33, minus 32: 1).
    let mut block = vec![0u8; 210];
    for b in &mut block[..128] {
        *b = 0x11;
    }
    for b in &mut block[128..192] {
        *b = 0b1010_1010;
    }
    for s in &mut block[192..208] {
        *s = 1;
    }
    block[192] = 2;
    block[208..210].copy_from_slice(&[0x00, 0x3c]);
    let mut out = vec![0.0; 256];
    Type::Q6_K.dequantize(&block, &mut out).unwrap();
    assert_eq!(out[0], 2.0);
    assert_eq!(out[16], 1.0);
    assert!(out.iter().all(|&w| w == 1.0 || w == 2.0));
    assert_eq!(Type::Q4_K.size(512), Some(288));
    assert_eq!(Type::Q6_K.size(255), None);
}

#[test]
fn rounds_to_half_and_back() {
    // Every half that isn't NaN comes back as itself.
    for bits in 0..=u16::MAX {
        let value = half(bits);
        if !value.is_nan() {
            assert_eq!(to_half(value), bits, "{bits:#06x}");
        }
    }
    assert_eq!(to_half(1.0), 0x3c00);
    assert_eq!(to_half(-2.0), 0xc000);
    assert_eq!(to_half(65504.0), 0x7bff);
    // Past the largest half, halfway to the next power of two, is infinity.
    assert_eq!(to_half(65520.0), 0x7c00);
    assert_eq!(to_half(f32::NAN) & 0x7c00, 0x7c00);
    // The smallest subnormal, 2^-24, and below half of it, zero.
    assert_eq!(to_half(f32::from_bits(0x3380_0000)), 0x0001);
    assert_eq!(to_half(1e-8), 0);
    // Ties go to even: 1 + 2^-11 is halfway between 1 and 1 + 2^-10.
    assert_eq!(to_half(1.0 + 1.0 / 2048.0), 0x3c00);
    assert_eq!(to_half(1.0 + 3.0 / 2048.0), 0x3c02);
    // Each other value goes to the nearer half.
    for i in 0..10_000 {
        let value = (i as f32 - 5000.0) * 0.0137;
        let back = half(to_half(value));
        assert!(
            (back - value).abs() <= value.abs() / 1024.0 + 1e-7,
            "{value}"
        );
    }
}

/// A file split in parts reads as one, each tensor at its place with the
/// parts laid back to back in their order, whatever order they come in.
#[test]
fn reads_a_file_split_in_parts() {
    let split = |no: u16| {
        vec![
            (
                "general.architecture".to_string(),
                Value::String("llama".into()),
            ),
            ("split.no".to_string(), Value::U16(no)),
            ("split.count".to_string(), Value::U16(2)),
        ]
    };
    let one: Vec<u8> = (0..8u8).collect();
    let two: Vec<u8> = (100..116u8).collect();
    let mut first = Vec::new();
    write(
        &mut first,
        &split(0),
        &[Data {
            name: "a",
            dimensions: &[8],
            r#type: Type::Other(24),
            bytes: &one,
        }],
    )
    .unwrap();
    let mut second = Vec::new();
    write(
        &mut second,
        &split(1),
        &[Data {
            name: "b",
            dimensions: &[16],
            r#type: Type::Other(24),
            bytes: &two,
        }],
    )
    .unwrap();
    let header = read_parts(vec![
        (&second[..], second.len() as u64),
        (&first[..], first.len() as u64),
    ])
    .unwrap();
    let flat: Vec<u8> = first.iter().chain(&second).copied().collect();
    for (name, bytes) in [("a", &one), ("b", &two)] {
        let tensor = header.tensor(name).unwrap();
        let start = (header.data + tensor.offset) as usize;
        assert_eq!(&flat[start..start + bytes.len()], &bytes[..]);
    }
    assert_eq!(header.get("split.no").and_then(Value::as_u64), Some(0));
    // A part missing, or one too many, isn't a whole.
    assert!(read_parts(vec![(&second[..], second.len() as u64)]).is_err());
    // One file is one part.
    let whole = read_parts(vec![(&first[..], first.len() as u64)]);
    assert!(whole.is_err(), "its split.count says 2");
}

#[test]
fn mxfp4_uses_one_shared_exponent_and_two_halves_per_block() {
    let mut w = Writer::new(3, 1, 0);
    w.tensor("experts", &[32, 2], 39, 0);
    let header = read(&w.bytes[..]).unwrap();
    let tensor = &header.tensors[0];
    assert_eq!(tensor.r#type, Type::MXFP4);
    assert_eq!(tensor.r#type.code(), 39);
    assert_eq!(tensor.size(), Some(34));
    assert_eq!(tensor.r#type.size(31), None);

    let mut bytes = [0; 34];
    for (block, exponent) in bytes.chunks_exact_mut(17).zip([127, 126]) {
        block[0] = exponent;
        for (i, pair) in block[1..].iter_mut().enumerate() {
            *pair = ((15 - i) << 4 | i) as u8;
        }
    }
    let levels = [
        0., 0.5, 1., 1.5, 2., 3., 4., 6., 0., -0.5, -1., -1.5, -2., -3., -4., -6.,
    ];
    let mut out = [0.; 64];
    tensor.r#type.dequantize(&bytes, &mut out).unwrap();
    for (block, scale) in out.chunks_exact(32).zip([1., 0.5]) {
        for i in 0..16 {
            assert_eq!(block[i], levels[i] * scale);
            assert_eq!(block[31 - i], levels[i] * scale);
        }
    }
    assert!(tensor.r#type.dequantize(&bytes[..33], &mut out).is_err());
    assert!(tensor.r#type.dequantize(&bytes, &mut out[..63]).is_err());
    for e in 0..=255 {
        bytes[0] = e;
        bytes[1] = 1;
        tensor.r#type.dequantize(&bytes, &mut out).unwrap();
        assert_eq!(out[0], 2_f64.powi(i32::from(e) - 128) as f32);
    }
}

#[test]
fn reads_bfloat16() {
    let mut out = [0.0; 2];
    Type::BF16
        .dequantize(&[0x80, 0x3f, 0x00, 0xc0], &mut out)
        .unwrap();
    assert_eq!(out, [1.0, -2.0]);
}

/// A model's parameters are those it computes through, as its name counts
/// them: no per-layer embedding table, no layer it doesn't run; and of a
/// mixture of experts, only those a token goes through are active.
#[test]
fn counts_parameters_as_the_model_s_name_does() {
    let tensor = |name: &str, weights: u64| Tensor {
        name: name.to_owned(),
        dimensions: vec![weights],
        r#type: Type::F32,
        offset: 0,
    };
    let header = Header {
        version: 3,
        metadata: vec![
            ("general.architecture".into(), Value::String("moe".into())),
            ("moe.block_count".into(), Value::U32(3)),
            ("moe.nextn_predict_layers".into(), Value::U32(1)),
            ("moe.expert_count".into(), Value::U32(8)),
            ("moe.expert_used_count".into(), Value::U32(2)),
        ],
        tensors: vec![
            tensor("token_embd.weight", 100),
            tensor("output.weight", 100),
            tensor("per_layer_token_embd.weight", 5000),
            tensor("blk.0.attn_q.weight", 10),
            tensor("blk.0.ffn_up_exps.weight", 800),
            tensor("blk.1.ffn_up_exps.weight", 800),
            tensor("blk.1.ffn_up_shexp.weight", 20),
            // The layer that only predicts ahead: not run.
            tensor("blk.2.attn_q.weight", 999),
        ],
        data: 0,
    };
    let counted = header.parameters();
    assert_eq!(counted.total, 100 + 100 + 10 + 800 + 800 + 20);
    assert_eq!(counted.active, 100 + 10 + 200 + 200 + 20);
}
