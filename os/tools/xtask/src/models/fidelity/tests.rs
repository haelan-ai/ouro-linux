// SPDX-License-Identifier: MPL-2.0

use super::*;

// Build both parts from the same tiny file as the board fixture. No
// downloaded vocabulary is needed for these direct ID comparisons.
fn split(bytes: &[u8], folder: &str) -> Result<Vec<PathBuf>> {
    let header = gguf::read(bytes)?;
    let dir = std::env::var_os("FIDELITY_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/fidelity")
                .join(format!(
                    "test-{}-{:?}",
                    std::process::id(),
                    std::time::SystemTime::now()
                ))
        });
    let dir = dir.join(folder);
    fs::create_dir_all(&dir)?;
    let (a, b) = header.tensors.split_at(header.tensors.len() / 2);
    let mut paths = vec![];
    for (index, tensors) in [a, b].into_iter().enumerate() {
        let mut metadata = if index == 0 {
            header.metadata.clone()
        } else {
            Vec::new()
        };
        metadata.extend([
            ("split.no".into(), Value::U16(index as u16)),
            ("split.count".into(), Value::U16(2)),
            (
                "split.tensors.count".into(),
                Value::I32(header.tensors.len() as i32),
            ),
        ]);
        let data: Vec<_> = tensors
            .iter()
            .map(|t| {
                let start = (header.data + t.offset) as usize;
                gguf::Data {
                    name: &t.name,
                    dimensions: &t.dimensions,
                    r#type: t.r#type,
                    bytes: &bytes[start..start + t.size().unwrap() as usize],
                }
            })
            .collect();
        let path = dir.join(format!("tiny-0000{}-of-00002.gguf", index + 1));
        gguf::write(fs::File::create_new(&path)?, &metadata, &data)?;
        paths.push(path);
    }
    Ok(paths)
}

#[test]
fn qwen4_split_matches_every_resident_block_and_rejects_misplaced_parts() -> Result {
    use transformer::hybrid::Storage;
    let mut bytes = Vec::new();
    fixture::write_hybrid(&mut bytes, 16, 2, &[])?;
    let header = gguf::read(&bytes[..])?;
    let mut resident = Transformer::with_threads(&header, bytes.clone(), 32, 1)?;
    let paths = split(&bytes, "random")?;
    let (joined, parts) = Parts::open(&paths)?;
    let boundary = paths[0].metadata()?.len() as usize;
    assert!(parts.read(boundary - 1..boundary + 1).is_err());
    let mut streamed = Hybrid::load(&joined, parts.length, 32, parts, 1)?;
    // Beyond two four-token blocks, the attention index must choose.
    for (position, token) in [1, 3, 4, 7, 5, 3, 6, 2, 8, 5, 9, 3].into_iter().enumerate() {
        let mut expected = Vec::new();
        let logits = resident.forward_observed(token, position, |i, v| {
            assert_eq!(i, expected.len());
            expected.push(v.to_vec());
        });
        let mut count = 0;
        let actual = streamed.step(token, |i, v| {
            assert_eq!(i, count);
            assert_eq!(v, expected[i]);
            count += 1;
        })?;
        assert_eq!(count, 8);
        assert_eq!(actual, logits);
        assert!(actual.iter().all(|x| x.is_finite()));
    }
    assert!(Parts::open(&paths[..1]).is_err());
    assert!(Parts::open(&[paths[1].clone(), paths[0].clone()]).is_err());
    assert!(Parts::open(&[paths[0].clone(), paths[0].clone()]).is_err());
    // Truncate inside the first part's last tensor. The second file
    // must never supply bytes to complete it.
    fs::OpenOptions::new()
        .write(true)
        .open(&paths[0])?
        .set_len((boundary - 64) as u64)?;
    assert!(Parts::open(&paths).is_err());
    Ok(())
}

#[test]
fn qwen4_known_scores_follow_the_reference_after_a_tie() -> Result {
    let mut bytes = Vec::new();
    fixture::write_hybrid(&mut bytes, 4, 2, &[])?;
    let header = gguf::read(&bytes[..])?;
    // Vanishing projections leave all four streams unchanged. A zero
    // head gate gives sigmoid(0) = 1/2. Each signed unit row projects
    // 64 normalized components to approximately +32 or -32.
    bytes[header.data as usize..].fill(0);
    for tensor in &header.tensors {
        let at = (header.data + tensor.offset) as usize;
        let weights = &mut bytes[at..at + tensor.size().unwrap() as usize];
        match tensor.name.as_str() {
            "output_hc_norm.weight" => {
                for x in weights.chunks_exact_mut(4) {
                    x.copy_from_slice(&1f32.to_le_bytes());
                }
            }
            "token_embd.weight" | "output.weight" => {
                let signs = if tensor.name == "token_embd.weight" {
                    [1i8, -1, 0, 0]
                } else {
                    [1, 1, -1, 0]
                };
                for (row, sign) in weights.chunks_exact_mut(68).zip(signs) {
                    for block in row.chunks_exact_mut(34) {
                        block[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
                        block[2..].fill(sign as u8);
                    }
                }
            }
            _ => {}
        }
    }
    let paths = split(&bytes, "known")?;
    let load = || -> Result<_> {
        let (header, parts) = Parts::open(&paths)?;
        Ok(Engine::load(&header, parts)?.0)
    };
    let mut trace = [
        Prediction {
            layers: vec![vec![1.; 256]; 8],
            logits: vec![32., 32.125, -32., 0.],
            next: 1,
        },
        Prediction {
            layers: vec![vec![-1.; 256]; 8],
            logits: vec![-32., -32., 32., 0.],
            next: 2,
        },
    ];
    assert_eq!(replay(&mut load()?, &[0], &trace, 2)?, Verdict::NearTie);
    assert_eq!(replay(&mut load()?, &[0], &trace[..1], 2)?, Verdict::Reject);
    // A small earlier difference should survive in the failure message
    // without changing the verdict or the first out-of-bound location.
    trace[0].layers[2][9] = 1.001;
    assert_eq!(replay(&mut load()?, &[0], &trace, 2)?, Verdict::NearTie);
    trace[1].layers[3][127] = 0.;
    let message = replay(&mut load()?, &[0], &trace, 2)
        .unwrap_err()
        .to_string();
    assert!(message.contains("layer 3 residual index 127"), "{message}");
    assert!(
        message.contains("step 0, layer 2, peak index 9"),
        "{message}"
    );
    assert!(message.contains("step 1, input 1"), "{message}");
    Ok(())
}

#[test]
fn adapter_emits_measured_ids_and_all_scores() -> Result {
    // Exercise the real writer without loading a model or the reference
    // library. Greedy ties select the first maximum on both sides.
    let program = format!(
        "__name__ = 'fixture'\n{}\n{}",
        include_str!("reference.py"),
        r#"
for prefix in (b"l_last-", b"l_out-"):
    assert residual_index(prefix + b"0", prefix) == 0
    assert residual_index(prefix + b"39", prefix) == 39
    for suffix in (b"0 (reshaped)", b"1 (view)", b"", b"-1", b"01", b"1 "):
        assert residual_index(prefix + suffix, prefix) is None
assert residual_index(b"l_out-0", b"l_last-") is None
seen = []
def predict(token, capture):
    seen.append((token, capture))
    return [struct.pack("<ff", -1., 3.)], [1., 5., 5.]

trace(sys.stdout.buffer, [0, 2], 3, 2, predict)
assert seen == [(0, False), (2, True), (1, True)]
"#
    );
    let output = Command::new("python3")
        .args(["-I", "-B", "-c", &program])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let shape = Shape {
        vocabulary: 3,
        layers: 1,
        width: 2,
        context: 4,
    };
    let trace = parse(&output.stdout, &[0, 2], shape, 2)?;
    for prediction in trace {
        assert_eq!(prediction.next, 1);
        assert_eq!(prediction.logits, [1., 5., 5.]);
        assert_eq!(prediction.layers[0], [-1., 3.]);
    }
    Ok(())
}

#[test]
fn qwen4_failed_final_read_discards_partial_history() -> Result {
    use std::{cell::Cell, ops::Range};
    use transformer::hybrid::Storage;

    struct Fault<'a> {
        bytes: &'a [u8],
        output: usize,
        fail: &'a Cell<bool>,
    }
    impl Storage for Fault<'_> {
        fn read(&self, range: Range<usize>) -> gguf::Result<Vec<u8>> {
            if range.start == self.output && self.fail.replace(false) {
                return Err(gguf::Error::Io(std::io::Error::other(
                    "interrupted output read",
                )));
            }
            Ok(self.bytes[range].to_vec())
        }
    }

    let mut bytes = Vec::new();
    fixture::write_hybrid(&mut bytes, 16, 2, &[])?;
    let header = gguf::read(&bytes[..])?;
    let output = (header.data + header.tensor("output.weight").unwrap().offset) as usize;
    let fail = Cell::new(false);
    let storage = Fault {
        bytes: &bytes,
        output,
        fail: &fail,
    };
    let mut decoder = Hybrid::load(&header, bytes.len(), 16, storage, 1)?;
    let first = decoder.step(3, |_, _| {})?.to_owned();
    fail.set(true);
    let mut seen = 0;
    assert!(decoder.step(5, |_, _| seen += 1).is_err());
    assert_eq!(seen, 8);
    assert!(decoder.logits().iter().all(|&v| v == 0.));
    assert_eq!(decoder.step(3, |_, _| {})?, first);
    Ok(())
}

#[test]
fn all_pinned_parts_are_required_before_qualification() -> Result {
    let paths = split_fixture_paths()?;
    let directory = paths[0].parent().unwrap();
    let pins = [
        ("local/tiny-00001-of-00002.gguf", "first"),
        ("local/tiny-00002-of-00002.gguf", "second"),
    ];
    let digest = |p: &std::path::Path| -> Result<String> {
        if p == paths[0] {
            Ok("first".into())
        } else {
            Ok("second".into())
        }
    };
    assert_eq!(pinned(directory, &pins, digest)?, paths);
    assert!(pinned(directory, &pins, |_| Ok("first".into())).is_err());
    assert!(
        pinned(
            directory,
            &[pins[0], ("local/missing.gguf", "second")],
            digest
        )
        .is_err()
    );
    assert!(pinned(directory, &[], digest).is_err());
    assert!(paths.iter().all(|p| p.is_file()));
    Ok(())
}

fn split_fixture_paths() -> Result<Vec<PathBuf>> {
    let mut bytes = Vec::new();
    fixture::write_hybrid(&mut bytes, 4, 2, &[])?;
    split(&bytes, "pins")
}

/// Transport and replay exercise. This synthetic trace comes from the tiny
/// resident Rust model. It cannot qualify that implementation or CUDA.
#[test]
fn qwen4_replays_a_pinned_suite_from_partition_extents() -> Result {
    use std::io::Write;
    use transformer::{
        argmax,
        fidelity::{bundle, suite},
        hybrid::Storage,
    };

    let mut bytes = vec![];
    fixture::write_hybrid(&mut bytes, 16, 2, &[])?;
    let paths = split(&bytes, "partition")?;
    let path = paths[0].with_file_name("models.img");
    let mut disk = fs::File::create_new(&path)?;
    let mut inputs = Vec::new();
    for part in &paths {
        disk.write_all(&[42; 137])?;
        let offset = disk.metadata()?.len();
        let data = fs::read(part)?;
        disk.write_all(&data)?;
        inputs.push((fs::File::open(&path)?, offset, data.len() as u64));
    }
    let (header, parts) = Parts::extents(inputs)?;
    let weights = hybrid::Weights::read(&header, parts.length, 64, &mut |r| parts.read(r))?;
    let shape = Shape::hybrid(&weights, 16)?;
    let mut model = Transformer::with_threads(&gguf::read(&bytes[..])?, bytes, 64, 1)?;
    let mut scores = Vec::new();
    let first = "a".repeat(64);
    let second = "b".repeat(64);
    let pins = [first.as_str(), second.as_str()];
    let artifact = bundle::encode(&pins, |_| {
        // One prefill token, then 32 reference predictions.
        let mut frame = b"OFR1".to_vec();
        for word in [16u32, 2, 1, 7, STEPS as u32] {
            frame.extend(word.to_le_bytes());
        }
        model.forward(1, 0);
        let mut token = 7u32;
        for position in 1..=STEPS {
            frame.extend(token.to_le_bytes());
            frame.extend((shape.layers as u32).to_le_bytes());
            let logits = model.forward_observed(token, position, |layer, residual| {
                frame.extend((layer as u32).to_le_bytes());
                frame.extend((residual.len() as u32).to_le_bytes());
                frame.extend(residual.iter().flat_map(|v| v.to_le_bytes()));
            });
            token = argmax(logits);
            frame.extend(token.to_le_bytes());
            frame.extend(logits.iter().flat_map(|v| v.to_le_bytes()));
            scores.push(logits.to_vec());
        }
        Ok(frame)
    })?;
    struct Replay<'a> {
        scores: &'a [Vec<f32>],
        seen: usize,
        fault: bool,
    }
    impl fidelity::Engine for Replay<'_> {
        fn step(
            &mut self,
            _: u32,
            position: usize,
            _: &mut dyn FnMut(usize, &[f32]),
        ) -> Result<Vec<f32>> {
            if position == 0 {
                assert_eq!(self.seen % STEPS, 0);
                return Ok(vec![]);
            }
            let mut v = self.scores[self.seen].clone();
            self.seen += 1;
            if self.fault && self.seen == 2 {
                v[0] = f32::NAN;
            }
            Ok(v)
        }
    }
    let replay = |fault| {
        let frames = bundle::decode(&artifact, &pins)?;
        suite::run(
            frames,
            shape,
            |_| vec![1, 7],
            || Ok(Hybrid::load(&header, parts.length, 64, parts.clone(), 1)?),
            &mut Replay {
                scores: &scores,
                seen: 0,
                fault,
            },
            |_, _, _| Ok(()),
        )
    };
    let mut result = replay(false)?;
    assert_eq!(result.verdict(true), Verdict::Agree);
    assert_eq!(result.verdict(false), Verdict::Reject);
    result.gpu.predictions -= 1;
    assert_eq!(result.verdict(true), Verdict::Reject);
    let error = replay(true).unwrap_err().to_string();
    assert!(
        error.contains("GPU prompt 1") && error.contains("nonfinite"),
        "{error}"
    );
    Ok(())
}

#[test]
fn nano_residual_follows_reference_stream_order() {
    use fidelity::nano_residual;
    let streams = [vec![1., 4.], vec![2., 5.], vec![3., 6.]];
    assert_eq!(nano_residual(&streams), [1., 2., 3., 4., 5., 6.]);
    assert!(nano_residual(&streams[..2]).is_empty());
    assert!(nano_residual(&[vec![1.], vec![2., 3.], vec![]]).is_empty());
}
