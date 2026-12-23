// SPDX-License-Identifier: MPL-2.0

//! Verify model execution through the same API that a person
//! uses.

use crate::models;
use lab::has;
use std::thread;
use std::time::{Duration, Instant};

/// Applies the test model through apid, as `inference.Model.v1.configuration/stories`
/// naming its SHA-256, and waits for the inference plugin to load it from
/// the models partition, where `test_disk` put it.
pub(super) fn model_over_apid(
    client: &mut store::client::Client,
    connect: &(dyn Fn() -> std::result::Result<store::client::Client, String> + Sync),
) -> std::result::Result<(), String> {
    let sha256 = models::ready()
        .and_then(|gguf| models::sha256(&gguf))
        .map_err(|err| format!("the test model: {err}"))?;
    let document = format!(
        "api:\n  namespace: inference\n  kind: Model\n  version: v1\n  facet: configuration\nspec:\n  name: stories\n  sha256: {sha256}\n  conversations: 2\n"
    );
    match client.apply(&document) {
        Ok((true, _)) => {}
        other => {
            return Err(format!(
                "applying the test model through apid got {other:?}"
            ));
        }
    }
    let key = store::Key::new("inference", "inference.Model.v1.state", "stories");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = client
            .get(&key)
            .map_err(|err| format!("reading the model's state through api: {err}"))?
            .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
            .unwrap_or_default();
        if has(&state, "phase", "loaded") {
            if !has(&state, "sha256", &sha256) {
                return Err(format!("the loaded model's state is {state:?}"));
            }
            break;
        }
        if has(&state, "phase", "failed") || Instant::now() > deadline {
            return Err(format!("the test model wasn't loaded: {state:?}"));
        }
        thread::sleep(Duration::from_millis(200));
    }
    let conditions = client
        .conditions(Some("inference"))
        .map_err(|err| format!("reading the conditions through api: {err}"))?;
    if !conditions.iter().any(|c| c.name == "loaded" && c.status) {
        return Err(format!("inference/loaded isn't true: {conditions:?}"));
    }

    // Asked for a story, the node streams the very tokens the model gives
    // here on the host.
    let prompt = "Once upon a time";
    let expected = models::continuation(prompt, 24).map_err(|err| err.to_string())?;
    let request = store::api::inference::GenerateRequest {
        model: "stories".into(),
        prompt: prompt.into(),
        tokens: 24,
        ..Default::default()
    };
    let mut streamed = Vec::new();
    client
        .generate(request, |token| {
            streamed.extend(token.text);
            true
        })
        .map_err(|err| format!("generating through api: {err}"))?;
    if streamed != expected {
        return Err(format!(
            "the node wrote {:?}, not {:?}",
            String::from_utf8_lossy(&streamed),
            String::from_utf8_lossy(&expected)
        ));
    }
    println!("xtask: the node streamed the story the model tells here; now its seats");
    seats(connect, prompt, &expected, &sha256)
}

/// Two seats at the test model, which holds two conversations, each driven
/// greedily (fed the prompt, then the likeliest token each time) and taking
/// turns token by token, come to the story Generate told, `expected`: they
/// don't disturb each other. Taken back to the prompt's end, a seat tells
/// it again. A third waits, saying for whom, until one closes; and a feed
/// past what a seat holds, past the vocabulary or past the context is
/// refused in its own words.
fn seats(
    connect: &(dyn Fn() -> std::result::Result<store::client::Client, String> + Sync),
    prompt: &str,
    expected: &[u8],
    sha256: &str,
) -> std::result::Result<(), String> {
    let open = |waiting: &mut dyn FnMut(&str)| {
        connect()?
            .seat("stories", waiting)
            .map_err(|err| format!("opening a seat through api: {err}"))
    };
    // The model's places, as its state says them, follow every seat in
    // and out: none held as the seats start (Generate's given back, and
    // nothing else here holds the test model), both held, then none.
    println!("xtask: seats: the test model's places, none held");
    in_use(connect, 0)?;
    let mut first = open(&mut |_| {})?;
    println!("xtask: seats: one open");
    let mut second = open(&mut |_| {})?;
    println!("xtask: seats: two open");
    in_use(connect, 2)?;
    let vocabulary = first.vocabulary.clone();
    // The seat says which file it runs, and where: the test model's, on
    // the CPU.
    if (vocabulary.sha256.as_str(), vocabulary.placement.as_str()) != (sha256, "cpu") {
        return Err(format!(
            "a seat says it runs {} on {:?}, not {sha256} on the cpu",
            vocabulary.sha256, vocabulary.placement
        ));
    }
    let mut given: Vec<u32> = vocabulary.begin.into_iter().collect();
    given.extend(
        first
            .encode(&[(prompt, false)])
            .map_err(|err| format!("encoding through a seat: {err}"))?,
    );
    let story = |ids: &[u32]| -> Vec<u8> {
        ids[given.len()..]
            .iter()
            .flat_map(|&id| vocabulary.pieces[id as usize].clone())
            .collect()
    };
    let ends = |id: u32| id == vocabulary.end || Some(id) == vocabulary.begin;
    // Each seat's tokens, and how many of them it has been fed.
    let mut told = [(given.clone(), 0), (given.clone(), 0)];
    for step in 0..24 {
        for (seat, (ids, fed)) in [&mut first, &mut second].into_iter().zip(&mut told) {
            if ids.last().is_some_and(|&id| ends(id)) {
                continue;
            }
            ids.push(greedy(seat, ids, fed)?);
        }
        // An encode between steps changes nothing the seat holds: the first
        // seat's story goes on as the second's does.
        if step % 8 == 7 {
            first
                .encode(&[("between the steps", true)])
                .map_err(|err| format!("encoding between steps: {err}"))?;
        }
    }
    for (ids, _) in &mut told {
        if ids.last().is_some_and(|&id| ends(id)) {
            ids.pop();
        }
        if story(ids) != expected {
            return Err(format!(
                "a seat told {:?}, not {:?}",
                String::from_utf8_lossy(&story(ids)),
                String::from_utf8_lossy(expected)
            ));
        }
    }
    println!("xtask: seats: both told Generate's story");
    let mut again = (given.clone(), given.len() - 1);
    for _ in 0..24 {
        let next = greedy(&mut first, &again.0, &mut again.1)?;
        if ends(next) {
            break;
        }
        again.0.push(next);
    }
    if story(&again.0) != expected {
        return Err(format!(
            "taken back, a seat told {:?}",
            String::from_utf8_lossy(&story(&again.0))
        ));
    }

    // Both places are held: a third seat waits, and says so.
    let (said, heard) = std::sync::mpsc::channel();
    println!("xtask: seats: taken back, the first told it again");
    let third = thread::scope(|scope| {
        let third = scope.spawn(move || {
            open(&mut |why| {
                let _ = said.send(why.to_owned());
            })
        });
        let why = heard
            .recv_timeout(Duration::from_secs(20))
            .map_err(|_| "a third seat didn't say it waits".to_owned())?;
        if !(why.starts_with("stories is busy with a seat by ")
            && why.ends_with(": this starts once one ends"))
        {
            return Err(format!("a third seat waited saying {why:?}"));
        }
        drop(first);
        third
            .join()
            .map_err(|_| "the third seat's thread panicked".to_owned())?
    })?;

    // What the second seat holds: all it was fed.
    let held = told[1].1 as u32;
    let size = vocabulary.pieces.len() as u32;
    let context = vocabulary.context;
    println!("xtask: seats: a third waited, saying for whom, and opened once the first closed");
    let refused =
        |mut seat: store::client::Seat, position: u32, ids: &[u32], words: String| match seat
            .feed(position, ids, 1)
        {
            Err(err) if err.to_string().contains(&words) => Ok(()),
            other => Err(format!("a feed at {position} got {other:?}, not {words:?}")),
        };
    refused(
        second,
        held + 1,
        &[1],
        format!("the seat holds {held} tokens: feed at {held} or before"),
    )?;
    refused(
        third,
        0,
        &[size],
        format!("the model's vocabulary has {size} tokens: {size} isn't one"),
    )?;
    // Opened once those two are refused, so it has a place.
    refused(
        open(&mut |_| {})?,
        0,
        &vec![1; context as usize + 1],
        format!(
            "the model's context is {context} tokens: this feed would end at {}",
            context + 1
        ),
    )?;
    // Every seat gone, each by its own way out: the places are back.
    in_use(connect, 0)?;
    println!("xtask: seats: refused in their own words, and every place given back");
    Ok(())
}

/// Waits up to ten seconds for the test model's state to say `want` of
/// its places are held (`in-use=`).
fn in_use(
    connect: &(dyn Fn() -> std::result::Result<store::client::Client, String> + Sync),
    want: u32,
) -> std::result::Result<(), String> {
    let key = store::Key::new("inference", "inference.Model.v1.state", "stories");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = connect()?
            .get(&key)
            .map_err(|err| format!("reading the model's state: {err}"))?
            .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
            .unwrap_or_default();
        let held: Option<u32> = lab::value(&state, "in-use").and_then(|n| n.parse().ok());
        if held == Some(want) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "the test model's state says in-use={held:?}, not {want}: {state:?}"
            ));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// One greedy step: feeds `seat` what of `ids` it hasn't been `fed`, and
/// gives the likeliest token to come next.
fn greedy(
    seat: &mut store::client::Seat,
    ids: &[u32],
    fed: &mut usize,
) -> std::result::Result<u32, String> {
    let next = seat
        .feed(*fed as u32, &ids[*fed..], 1)
        .map_err(|err| format!("feeding a seat through api: {err}"))?;
    *fed = ids.len();
    match next.candidates.first() {
        Some(best) => Ok(best.id),
        None => Err("a seat answered no candidate".to_owned()),
    }
}

/// Sends the machine 200 applies of `config` broken a little at a time,
/// as a fuzzer would, through apid. Each goes to a namespace no plugin
/// owns, so none can change the machine: the intake must read each, refuse
/// it with a reason, and keep answering.
pub(super) fn fuzz(
    client: &mut store::client::Client,
    config: &str,
) -> std::result::Result<(), String> {
    let target = config.replace("namespace: network", "namespace: fuzz");
    let mut rng = harness::rng::Rng::new(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos() as u64),
    );
    for n in 0..200 {
        let text = harness::mutate::mutate(&mut rng, &target);
        match client.apply(&text) {
            Ok((false, verdicts)) if verdicts.iter().any(|v| v.rejection.is_some()) => {}
            other => {
                return Err(format!(
                    "fuzzed apply {n} got {other:?}, not a refusal with a reason: {text:?}"
                ));
            }
        }
    }
    Ok(())
}
