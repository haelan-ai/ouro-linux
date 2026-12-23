// SPDX-License-Identifier: MPL-2.0

use std::{os::unix::net::UnixListener, thread};

use super::*;

#[test]
fn requests_read_back_as_written() {
    let entry = |sequence, token, position, top, temperature| Entry {
        sequence,
        token,
        position,
        top,
        temperature,
    };
    for request in [
        Request::Load {
            parts: vec![(1, 2)],
            context: 0,
            sequences: 2,
        },
        Request::LoadMapped {
            parts: vec![(3, 4)],
            context: 0,
            sequences: 2,
        },
        Request::Load {
            parts: vec![(1 << 20, 2_019_377_696)],
            context: 2048,
            sequences: 1,
        },
        Request::Load {
            parts: vec![(1 << 20, 38_200_000_000), (40_000_000_000, 21_800_000_000)],
            context: 8192,
            sequences: 4,
        },
        Request::LoadMapped {
            parts: vec![(3, 38_200_000_000), (4, 21_800_000_000)],
            context: 16384,
            sequences: 2,
        },
        Request::Forward {
            sequence: 0,
            token: 128_000,
            position: 7,
            top: 0,
            temperature: 0.0,
        },
        Request::Forward {
            sequence: 3,
            token: 9,
            position: 3,
            top: 64,
            temperature: 0.7,
        },
        Request::Logits { sequence: 2 },
        Request::Capture {
            sequence: 4,
            tokens: vec![1, 9, 6],
        },
        Request::Restore {
            sequence: 3,
            tokens: vec![2, 3],
        },
        Request::Prefill {
            sequence: 1,
            start: 12,
            top: 64,
            temperature: 0.0,
            tokens: vec![128_000, 9, 4, 77],
        },
        Request::Step { tokens: vec![] },
        Request::Sequences { count: 3 },
        Request::Step {
            tokens: vec![entry(0, 5, 100, 64, 0.0), entry(2, 7, 31, 1, 0.7)],
        },
    ] {
        assert_eq!(Request::decode(&request.encode()), Some(request));
    }
    assert_eq!(Request::decode(&[]), None);
    assert_eq!(Request::decode(&[2, 0, 0]), None);
    assert_eq!(Request::decode(&[9; 9]), None);
    let mut prefix = Request::Capture {
        sequence: 0,
        tokens: vec![1, 2],
    }
    .encode();
    prefix.pop();
    assert_eq!(Request::decode(&prefix), None);
    // A prefill whose count doesn't match its tokens isn't read.
    let mut prefill = Request::Prefill {
        sequence: 0,
        start: 0,
        top: 1,
        temperature: 0.0,
        tokens: vec![1, 2],
    }
    .encode();
    prefill.truncate(prefill.len() - 4);
    assert_eq!(Request::decode(&prefill), None);
    // Nor a step whose count doesn't match its entries.
    let mut step = Request::Step {
        tokens: vec![entry(0, 1, 2, 3, 0.0)],
    }
    .encode();
    step.pop();
    assert_eq!(Request::decode(&step), None);
    let loaded = Loaded {
        vocabulary: 151_936,
        context: 8192,
        sequences: 3,
        batch: 256,
        bytes_per_sequence: 800 << 20,
    };
    assert_eq!(Loaded::decode(&loaded.encode()), Some(loaded));
    assert_eq!(Loaded::decode(&[0; 8]), None);
}

#[test]
fn the_gpu_must_honor_an_explicit_context_and_return_a_usable_automatic_size() {
    let mut loaded = Loaded {
        vocabulary: 3,
        context: 24_576,
        sequences: 2,
        batch: 4,
        bytes_per_sequence: 1 << 20,
    };
    assert!(loaded.check_context(0).is_ok());
    assert!(loaded.check_context(24_576).is_ok());
    assert!(loaded.check_context(16_384).is_err());
    assert!(loaded.check_context(32_768).is_err());
    for unusable in [0, 1] {
        loaded.context = unusable;
        assert!(loaded.check_context(0).is_err());
    }
}

#[test]
fn a_model_loads_runs_and_checks_prefixes_over_the_socket() {
    let path = std::env::temp_dir().join(format!("offload-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    // A helper with a vocabulary of 3 and two sequences, whose logits are
    // the token, the position and their sum, plus 10 for sequence 1; it
    // refuses position 99.
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut last = [Vec::new(), Vec::new()];
        let mut prefix = None;
        let logits = |sequence: u32, token: u32, position: u32| {
            [token, position, token + position].map(|n| (n + 10 * sequence) as f32)
        };
        while let Some(message) = receive(&mut stream).unwrap() {
            let result = match Request::decode(&message) {
                Some(Request::Load { context, .. } | Request::LoadMapped { context, .. }) => {
                    Ok(Loaded {
                        vocabulary: 3,
                        context,
                        sequences: 2,
                        batch: 4,
                        bytes_per_sequence: 1 << 20,
                    }
                    .encode())
                }
                Some(Request::Forward { position: 99, .. }) => Err("too far".to_owned()),
                Some(Request::Forward {
                    sequence,
                    token,
                    position,
                    top,
                    temperature,
                }) => {
                    let logits = logits(sequence, token, position);
                    last[sequence as usize] = logits.to_vec();
                    if top == 0 {
                        Ok(logits.iter().flat_map(|l| l.to_le_bytes()).collect())
                    } else {
                        Ok(select(&logits, top as usize, temperature).encode())
                    }
                }
                Some(Request::Logits { sequence }) => Ok(last[sequence as usize]
                    .iter()
                    .flat_map(|l| l.to_le_bytes())
                    .collect()),
                Some(Request::Capture { sequence, tokens }) => {
                    prefix = Some((tokens, last[sequence as usize].clone()));
                    Ok(vec![1])
                }
                Some(Request::Restore { sequence: 99, .. }) => Ok(vec![2]),
                Some(Request::Restore { sequence, tokens }) => {
                    if let Some((ids, logits)) = &prefix
                        && *ids == tokens
                    {
                        last[sequence as usize] = logits.clone();
                        Ok(vec![1])
                    } else {
                        Ok(vec![0])
                    }
                }
                Some(Request::Prefill {
                    sequence,
                    start,
                    top,
                    temperature,
                    tokens,
                }) => {
                    let token = *tokens.last().unwrap();
                    let logits = logits(sequence, token, start + tokens.len() as u32 - 1);
                    last[sequence as usize] = logits.to_vec();
                    Ok(select(&logits, top as usize, temperature).encode())
                }
                Some(Request::Step { tokens }) => Ok(steps(
                    &tokens
                        .iter()
                        .map(|e| {
                            let logits = logits(e.sequence, e.token, e.position);
                            last[e.sequence as usize] = logits.to_vec();
                            select(&logits, e.top as usize, e.temperature)
                        })
                        .collect::<Vec<_>>(),
                )),
                Some(Request::Sequences { count }) => Ok(Loaded {
                    vocabulary: 3,
                    context: 16,
                    sequences: count.min(2),
                    batch: 4,
                    bytes_per_sequence: 1 << 20,
                }
                .encode()),
                None => Err("what?".to_owned()),
            };
            send(&mut stream, &answer(&result)).unwrap();
        }
    });
    let mut model = Offloaded::load(&path, &[(0, 10)], 16, 4).unwrap();
    assert_eq!(
        (
            model.vocabulary,
            model.context,
            model.sequences,
            model.batch
        ),
        (3, 16, 2, 4)
    );
    assert_eq!(model.forward(0, 2, 5).unwrap(), [2.0, 5.0, 7.0]);
    assert_eq!(model.forward(0, 1, 99).unwrap_err(), "too far");
    let top = model.top(0, 2, 5, 2, 1.0).unwrap();
    assert_eq!(top.candidates, [(2, 7.0), (1, 5.0)]);
    assert_eq!(model.logits(0).unwrap(), [2.0, 5.0, 7.0]);
    // The last of three from position 4 is at 6.
    let top = model.prefill(1, &[0, 1, 2], 4, 1, 0.0).unwrap();
    assert_eq!(top.candidates, [(2, 18.0)]);
    assert!(model.capture_prefix(1, &[0, 1, 2]).unwrap());
    assert!(!model.restore_prefix(0, &[0, 1]).unwrap());
    assert_eq!(model.logits(0).unwrap(), [2.0, 5.0, 7.0]);
    assert!(model.restore_prefix(0, &[0, 1, 2]).unwrap());
    assert_eq!(model.logits(0).unwrap(), model.logits(1).unwrap());
    assert!(model.restore_prefix(99, &[0, 1, 2]).is_err());
    // A step answers each sequence's, in order.
    let tops = model
        .step(&[
            Entry {
                sequence: 1,
                token: 1,
                position: 7,
                top: 1,
                temperature: 0.0,
            },
            Entry {
                sequence: 0,
                token: 1,
                position: 6,
                top: 1,
                temperature: 0.0,
            },
        ])
        .unwrap();
    assert_eq!(tops[0].candidates, [(2, 18.0)]);
    assert_eq!(tops[1].candidates, [(2, 7.0)]);
    assert_eq!(model.logits(1).unwrap(), [11.0, 17.0, 18.0]);
    // Fewer, then more than fit.
    assert_eq!(model.sequences(1).unwrap(), 1);
    assert_eq!(model.sequences(5).unwrap(), 2);
    assert_eq!(model.sequences, 2);
    assert!(Offloaded::load(Path::new("/nonexistent.sock"), &[(0, 1)], 1, 1).is_err());
}

#[test]
fn the_top_are_the_likeliest_ties_to_the_lower_token() {
    let logits = [1.0, 3.0, 2.0, 3.0, -1.0, 0.5];
    let top = select(&logits, 3, 0.0);
    assert_eq!(top.candidates, [(1, 3.0), (3, 3.0), (2, 2.0)]);
    assert_eq!((top.max, top.sum), (3.0, 0.0));
    // More asked than there are: all of them, in order.
    assert_eq!(select(&logits, 99, 0.0).candidates.len(), logits.len());
    assert_eq!(select(&logits, 0, 0.0).candidates, []);
}

#[test]
fn the_sum_gives_the_whole_softmax() {
    let logits: Vec<f32> = (0..1000).map(|i| ((i * 37) % 101) as f32 / 10.0).collect();
    let temperature = 0.7;
    let top = select(&logits, 64, temperature);
    // Each candidate's probability, from the sum, is the full softmax's.
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
    let total: f64 = logits.iter().map(|&l| ((l as f64 - max) / 0.7).exp()).sum();
    for &(token, logit) in &top.candidates {
        let want = ((logits[token as usize] as f64 - max) / 0.7).exp() / total;
        let got = ((logit - top.max) / temperature).exp() / top.sum;
        assert!(
            (f64::from(got) - want).abs() < 1e-6,
            "{token}: {got} vs {want}"
        );
    }
    assert_eq!(Top::decode(&top.encode()), Some(top));
    assert_eq!(Top::decode(&[1, 0, 0, 0]), None);
}
