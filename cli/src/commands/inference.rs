// SPDX-License-Identifier: MPL-2.0

//! Follow one signed check through its original admission receipt.
//! The model, reference frames and comparisons stay off the terminal.

use crate::arguments::{Node, Signer};
use config::yaml::{Value, render};
use std::{
    thread,
    time::{Duration, Instant},
};

const RPC: Duration = Duration::from_secs(30);

fn valid_pin(pin: &str) -> bool {
    pin.len() == 64 && pin.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn document(model: &str, trace: &str, digest: &str) -> Result<String, String> {
    if model.is_empty()
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("expected a configured model name".into());
    }
    if !trace
        .strip_prefix("https://")
        .is_some_and(|s| !s.is_empty() && !s.starts_with('/'))
        || trace.contains(['@', '?', '#', '\\'])
        || !trace.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("use a direct public HTTPS URL without credentials, query or fragment".into());
    }
    if !valid_pin(digest) {
        return Err("the reference SHA-256 must be 64 lowercase hexadecimal digits".into());
    }
    let scalar = |name: &str, text: &str| (name.to_owned(), Value::Scalar(text.to_owned()));
    Ok(render(&Value::Map(vec![
        (
            "api".into(),
            Value::Map(vec![
                scalar("namespace", "inference"),
                scalar("kind", "Verify"),
                scalar("version", "v1"),
                scalar("facet", "check"),
            ]),
        ),
        (
            "spec".into(),
            Value::Map(vec![
                scalar("model", model),
                scalar("trace", trace),
                scalar("sha256", digest),
            ]),
        ),
    ])))
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn finished(spec: &[u8], model: &str, digest: &str) -> Result<String, String> {
    let missing = "incomplete or inconsistent inference verification evidence";
    let read = store::Read::declaration(spec).ok_or(missing)?;
    let field = |name| read.get(name).and_then(Value::as_str).ok_or(missing);
    let Some(Value::List(parts)) = read.get("parts") else {
        return Err(missing.into());
    };
    let pins = parts
        .iter()
        .map(|v| v.as_str().filter(|p| valid_pin(p)).ok_or(missing))
        .collect::<Result<Vec<_>, _>>()?;
    if pins.is_empty() {
        return Err(missing.into());
    }
    if field("phase")? != "done"
        || field("model")? != model
        || field("sha256")? != digest
        || field("cpu")? != "128"
        || field("gpu")? != "128"
    {
        return Err(missing.into());
    }
    let count = |name| {
        field(name)?
            .parse::<u32>()
            .ok()
            .filter(|&n| n <= 128)
            .ok_or(missing)
    };
    let cpu = count("cpu-ties")?;
    let gpu = count("gpu-ties")?;
    let verdict = match (field("verdict")?, cpu + gpu) {
        ("agree", 0) => "all winners agreed".to_owned(),
        ("near-tie", 1..) => format!("near ties on CPU {cpu}, CUDA {gpu}"),
        _ => return Err(missing.into()),
    };
    let error = |name| {
        field(name)?
            .parse::<f64>()
            .ok()
            .filter(|v| (0.0..=0.02).contains(v))
            .ok_or(missing)
    };
    Ok(format!(
        "{model} passed, {verdict}\nReference SHA-256 {digest}\nGGUF parts in order\n  {}\nMaximum relative error across 128 predictions per engine\n  CPU residuals {:.6}, CPU logits {:.6}, CUDA logits {:.6}",
        pins.join("\n  "),
        error("layer-error")?,
        error("cpu-error")?,
        error("gpu-error")?
    ))
}

fn progress(spec: &[u8], model: &str, digest: &str) -> Result<Option<String>, String> {
    let read = store::Read::of(spec);
    match read.get("phase") {
        Some("running") => {
            eprintln!(
                "{}",
                printable(read.get("activity").unwrap_or("starting verification"))
            );
            Ok(None)
        }
        Some("failed") => Err(printable(
            read.get("reason").unwrap_or("verification failed"),
        )),
        Some("done") => finished(spec, model, digest).map(Some),
        _ => Err("unknown verification report phase".into()),
    }
}

pub(super) fn verify(
    node: &Node,
    signer: &Signer,
    model: &str,
    trace: &str,
    digest: &str,
) -> Result<(), String> {
    let document = document(model, trace, digest)?;
    let credentials = signer
        .credentials_for(node)?
        .ok_or("verification needs a signer")?;
    let tracking = host::requests::submit(&node.endpoint(), &document, &credentials, RPC)
        .map_err(|e| e.to_string())?;
    drop(credentials);
    let key = tracking.result();
    eprintln!("Following {key}");
    // Executing a check grants no right to inspect its question. The
    // result alone is readable, still bound to the original receipt.
    let started = Instant::now();
    let mut last = None;
    loop {
        match tracking.report(RPC)? {
            Some(record) if last != Some(record.version) => {
                if let Some(summary) = progress(&record.spec, model, digest)? {
                    println!("{summary}");
                    return Ok(());
                }
                last = Some(record.version);
            }
            Some(_) => {}
            // Admission may precede the first publication. Bound only
            // that wait. Silence cannot tell us how the job ended.
            None if last.is_none() && started.elapsed() < RPC => {}
            None => return Err("verification report unavailable, result unknown".into()),
        }
        thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inference_verify_follows_only_the_disclosed_report() {
        let read = |s: &str| progress(s.as_bytes(), "q", "pin");
        assert_eq!(
            read("phase: running\nactivity: fetching reference\n"),
            Ok(None)
        );
        assert_eq!(
            read("phase: failed\nreason: bad hash\n"),
            Err("bad hash".into())
        );
        for spec in ["", "phase: unknown\n", "phase: done\n"] {
            assert!(read(spec).is_err());
        }
    }

    #[test]
    fn inference_verify_builds_one_check_and_rejects_credentials() {
        let hash = "f".repeat(64);
        let text = document("qwen4-35b-a3b", "https://example.org/q.oqv", &hash).unwrap();
        let docs = config::parse(&text).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].r#type(), "inference.Verify.v1.check");
        for bad in [
            "http://example.org/t",
            "https://u:p@h/t",
            "https://h/t?k",
            "https://h/\nt",
        ] {
            assert!(document("model", bad, &hash).is_err());
        }
        assert!(document("m", "https://h/t", "abc").is_err());
    }

    #[test]
    fn inference_verify_needs_consistent_complete_evidence() {
        let report = "phase: done\nmodel: q\nsha256: pin\nparts:\n  - aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n  - bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\ncpu: 128\ngpu: 128\ncpu-ties: 0\ngpu-ties: 0\nverdict: agree\nlayer-error: 0\ncpu-error: 0.02\ngpu-error: 0.01\n";
        let check = |s: &str| finished(s.as_bytes(), "q", "pin");
        assert!(check(report).is_ok());
        for (from, to) in [
            ("128", "127"),
            ("0.01", "NaN"),
            ("0.02", "0.021"),
            ("pin", "other"),
            ("parts:", "undisclosed:"),
            ("cpu: 128", "cpu: 128\ncpu: 0"),
            ("done", "running"),
            ("agree", "near-tie"),
        ] {
            assert!(check(&report.replace(from, to)).is_err());
        }
        assert!(
            check(
                &report
                    .replace("agree", "near-tie")
                    .replace("cpu-ties: 0", "cpu-ties: 1")
            )
            .is_ok()
        );
    }
}
