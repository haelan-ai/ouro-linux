// SPDX-License-Identifier: MPL-2.0

use super::*;
use gguf::{Data, Header, Type, Value};

/// Two heads, zero queries and keys, identity values and output. Attention
/// averages the entire sequence, so a later token must change the first.
fn fixture(pooling: u32) -> (Header, Vec<u8>) {
    let metadata = [
        ("general.architecture", Value::String("bert".into())),
        ("bert.embedding_length", Value::U32(4)),
        ("bert.context_length", Value::U32(2)),
        ("bert.attention.head_count", Value::U32(2)),
        ("bert.block_count", Value::U32(1)),
        ("bert.feed_forward_length", Value::U32(5)),
        ("bert.attention.layer_norm_epsilon", Value::F32(1e-6)),
        ("bert.pooling_type", Value::U32(pooling)),
        (
            "tokenizer.ggml.tokens",
            Value::Array(vec![Value::String("a".into()), Value::String("b".into())]),
        ),
    ]
    .map(|(k, v)| (k.to_owned(), v));
    let mut tensors = Vec::new();
    let mut insert = |name: String, dimensions: &[u64], values: &[f32]| {
        let bytes: Vec<_> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        tensors.push((name, dimensions.to_vec(), bytes));
    };
    insert(
        "embeddings.word_embeddings.weight".into(),
        &[4, 2],
        &[1., 0., 0., 0., 0., 1., 0., 0.],
    );
    insert(
        "embeddings.position_embeddings.weight".into(),
        &[4, 2],
        &[0.; 8],
    );
    insert(
        "embeddings.token_type_embeddings.weight".into(),
        &[4, 1],
        &[0.; 4],
    );
    for name in [
        "embeddings.LayerNorm",
        "encoder.layer.0.attention.output.LayerNorm",
        "encoder.layer.0.output.LayerNorm",
    ] {
        insert(format!("{name}.weight"), &[4], &[1.; 4]);
        insert(format!("{name}.bias"), &[4], &[0.; 4]);
    }
    for (name, width, rows, identity) in [
        ("attention.self.query", 4, 4, false),
        ("attention.self.key", 4, 4, false),
        ("attention.self.value", 4, 4, true),
        ("attention.output.dense", 4, 4, true),
        ("intermediate.dense", 4, 5, false),
        ("output.dense", 5, 4, false),
    ] {
        let mut weights = vec![0.; width * rows];
        if identity {
            for i in 0..width {
                weights[i * width + i] = 1.;
            }
        }
        insert(
            format!("encoder.layer.0.{name}.weight"),
            &[width as u64, rows as u64],
            &weights,
        );
        insert(
            format!("encoder.layer.0.{name}.bias"),
            &[rows as u64],
            &vec![0.; rows],
        );
    }
    let table = tensors
        .iter()
        .map(|(name, dimensions, bytes)| Data {
            name,
            dimensions,
            bytes,
            r#type: Type::F32,
        })
        .collect::<Vec<_>>();
    let mut bytes = Vec::new();
    gguf::write(&mut bytes, &metadata, &table).unwrap();
    (gguf::read(bytes.as_slice()).unwrap(), bytes)
}

fn close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }
}

#[test]
fn both_heads_see_the_full_sequence_before_pooling() {
    let (header, bytes) = fixture(2);
    let model = Encoder::new(&header, Arc::new(bytes)).unwrap();
    let mut observed = Vec::new();
    let first = model
        .trace(&[0, 1], |index, rows| {
            assert_eq!(observed.len(), index);
            assert_eq!(rows.len(), 8);
            observed.push(rows.to_vec());
        })
        .unwrap();
    assert_eq!(observed.len(), 2);
    let unit = 6f32.sqrt().recip();
    close(&first, &[2. * unit, 0., -unit, -unit]);
    assert_ne!(first, model.embed(&[0]).unwrap());
    close(
        &model.embed(&[1, 0]).unwrap(),
        &[0., 2. * unit, -unit, -unit],
    );
    assert_eq!(first, model.embed(&[0, 1]).unwrap());
    let (header, bytes) = fixture(1);
    let model = Encoder::new(&header, Arc::new(bytes)).unwrap();
    close(&model.embed(&[0, 1]).unwrap(), &[0.5, 0.5, -0.5, -0.5]);
}

#[test]
fn distinct_heads_normalize_their_own_scores() {
    let (header, mut bytes) = fixture(2);
    for projection in ["query", "key"] {
        let name = format!("encoder.layer.0.attention.self.{projection}.weight");
        let start = (header.data + header.tensor(&name).unwrap().offset) as usize;
        for i in 0..4 {
            let offset = start + 4 * (4 * i + i);
            bytes[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
    }
    let model = Encoder::new(&header, Arc::new(bytes)).unwrap();
    let inputs = [1., 0., 0., 0., 0., 0., 2., 0.];
    let output = model.layers[0]
        .attend(&model.file, &inputs, model.head)
        .unwrap();
    // The first query has a zero second head. The second query has a
    // zero first head. Each zero head averages the two input values.
    let probability = |x: f32| 1. / (1. + (-x / 2f32.sqrt()).exp());
    close(
        &output,
        &[
            probability(1.),
            0.,
            1.,
            0.,
            0.5,
            0.,
            2. * probability(4.),
            0.,
        ],
    );
}

#[test]
fn invalid_input_never_reaches_the_observer() {
    let (header, bytes) = fixture(2);
    let model = Encoder::new(&header, Arc::new(bytes)).unwrap();
    for ids in [&[][..], &[0, 0, 0], &[0, 2], &[u32::MAX]] {
        assert!(
            model
                .trace(ids, |_, _| panic!("invalid input accepted"))
                .is_err()
        );
    }
    assert!(pool(&[0.; 4], 4, 2).is_err());
    assert!(pool(&[f32::NAN; 4], 4, 1).is_err());
}

#[test]
fn corrupt_or_ambiguous_weights_fail_at_load() {
    let (header, bytes) = fixture(2);
    let invalid = |change: fn(&mut Header)| {
        let mut bad = header.clone();
        change(&mut bad);
        assert!(Encoder::new(&bad, Arc::new(bytes.clone())).is_err());
    };
    invalid(|h| h.tensors[0].dimensions.swap(0, 1));
    invalid(|h| h.tensors[1].offset = h.tensors[0].offset);
    invalid(|h| h.tensors[0].offset = u64::MAX - 31);
    invalid(|h| h.tensors[0].r#type = Type::F16);
    invalid(|h| h.tensors[0].name = h.tensors[1].name.clone());
    invalid(|h| h.metadata.push(h.metadata[1].clone()));
    invalid(|h| h.metadata[1].1 = Value::U64(u64::MAX));
    invalid(|h| h.metadata[3].1 = Value::U32(3));
    invalid(|h| h.metadata[6].1 = Value::F32(f32::NAN));
    invalid(|h| h.metadata[7].1 = Value::U32(0));
    let mut corrupt = bytes;
    let start = header.data as usize;
    corrupt[start..start + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert!(Encoder::new(&header, Arc::new(corrupt)).is_err());
}

#[test]
fn gaussian_activation_keeps_both_tails() {
    let inputs = [-8., -3., -1., 0., 1., 3., 8.];
    close(
        &inputs.map(gelu),
        &[0., -0.004049694, -0.15865526, 0., 0.8413448, 2.9959502, 8.],
    );
}
