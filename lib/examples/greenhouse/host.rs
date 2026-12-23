// SPDX-License-Identifier: MPL-2.0

//! The host is the code that starts Ouro. In this example it also plays
//! the release approver and supplies all the simulated participants.
//! Its image is the compiled greenhouse executable on disk.
use ouro::{
    Address, Cause, Change, Engine, Event, Identity, Key, Launch, Refusal, Right, Value,
    VerifiedImage,
};
use std::{env, fs};

pub fn start() -> Result<Launch, Refusal> {
    // 1. The Makefile hashes the executable before starting it. Read
    // that expectation as 32 bytes and reject an incomplete argument.
    let digest = env::args().nth(1).expect("run make greenhouse");
    let mut expected = [0; 32];
    if digest.len() != 64 || !digest.is_ascii() {
        return Err(Refusal::ImageMismatch);
    }
    for (i, byte) in expected.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[2 * i..2 * i + 2], 16)
            .map_err(|_| Refusal::ImageMismatch)?;
    }
    // 2. Check the bytes found at this executable's path. A successful
    // match is needed to build the release. It says nothing about who
    // chose the expected value or whether the running machine is honest.
    let bytes = fs::read(env::current_exe().expect("example path")).expect("read example image");
    let image = VerifiedImage::check(&bytes, expected)?;

    // Compare two permission sets while both can borrow this program.
    super::upgrade::handoff(&image, &digest);

    // 3. In this simulation the same process both measures and approves
    // the composition. A deployment needs an independently authenticated
    // expectation. Keep the publication grant separate from the proposal.
    let plan = super::light::plan()?;
    let approved = plan.measure(&image);
    let permits = [Key::new("garden.light", "pulses", 1)];
    let checked = plan.verify(image, approved, &permits)?;

    // 4. Verification sealed the inputs. The Ring must still admit every
    // declaration, enrollment and grant before we get a running system.
    Engine::launch(checked)
}

// Each arm formats one primitive shape. A record can carry a new unit
// or subject without requiring a new branch here.
fn display(value: &Value) -> String {
    match value {
        Value::Text(s) => s.clone(),
        Value::Flag(b) => b.to_string(),
        Value::Count(n) => n.to_string(),
        Value::Counters(counters) => counters
            .iter()
            .map(|(field, counter)| {
                let presence = if counter.optional {
                    "optional"
                } else {
                    "required"
                };
                let visibility = if counter.sensitive {
                    "sensitive"
                } else {
                    "ordinary"
                };
                let rate = counter.rate.as_deref().unwrap_or("none");
                format!(
                    "{field} ({} through {}, {presence}, {visibility}, rate {rate})",
                    counter.min, counter.max
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::Layout(fields) => fields
            .iter()
            .map(|(name, shape)| format!("{name} ({shape:?})"))
            .collect::<Vec<_>>()
            .join(", "),
        Value::References(refs) => refs
            .iter()
            .map(|(label, to)| {
                if label == &to.to_string() {
                    label.clone()
                } else {
                    format!("{label} = {to}")
                }
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::Members(keys) => keys
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

pub fn show(title: &str, engine: &Engine, actor: &Identity, root: &Address) {
    println!("\n{title}");
    // Filter for this reader first. Only then follow membership links.
    let view = engine.ring(&[actor]).view().below(root);
    for record in view
        .get(root)
        .into_iter()
        .chain(view.records().filter(|r| r.address() != root))
    {
        println!("  {}", record.address());
        for (name, value) in record.fields() {
            if let Value::Members(to) = value {
                for address in to {
                    println!("    -> {address}");
                }
            } else {
                println!("    {name} = {}", display(value));
            }
        }
    }
}

fn describe(right: &Right) -> String {
    match right {
        Right::Claim(collection) => format!("claim {collection}"),
        Right::Publish(k) => format!("publish {}", k.address()),
        Right::See(k) => format!("see {k}"),
        Right::Sensitive(k, name) => format!("read sensitive field {name} at {k}"),
        Right::Inspect(k) => format!("inspect {k}"),
        Right::Link(a, b) => format!("see the link from {a} to {b}"),
        Right::Track(k) => format!("track {k}"),
        Right::History(k) => format!("read accepted changes to {k}"),
        Right::Remove(k) => format!("withdraw and remove {k}"),
        Right::Finalize(k) => format!("register and complete cleanup for {k}"),
        Right::Operate(k) => format!("operate {k}"),
    }
}

pub fn audit(events: &[Event]) {
    println!("\nDecisions, read by the steward");
    // The private event stream includes failed requests. Describe the
    // credential chain, then the outcome, then the attempted change.
    for event in events {
        let actor = match &event.cause {
            Cause::Release => "release".into(),
            Cause::Call(ids) => ids
                .iter()
                .map(|id| id.as_deref().unwrap_or("unknown"))
                .collect::<Vec<_>>()
                .join(" → "),
        };
        let result = match event.decision {
            Ok(()) => "accepted".into(),
            Err(reason) => format!("refused ({reason:?})"),
        };
        let request = match &event.change {
            Change::Configure(settings) => {
                format!("configure {} settings together", settings.len())
            }
            Change::Ask(input) => format!("ask {}", input.address),
            Change::Answer { request, reply, .. } => format!("answer {request} with {reply:?}"),
            Change::Advance(to) => format!("advance to tick {to}, expired {:?}", event.expired),
            Change::Edit {
                record,
                expected,
                via,
            } => {
                let operation = expected.as_ref().map_or("create".into(), |v| {
                    format!("replace version {}", v.number())
                });
                let route = via.as_ref().map_or("direct", |a| &a.id);
                format!("{operation} {} ({route})", record.address)
            }
            Change::Hold(v) => format!(
                "register cleanup for {} version {}",
                v.address(),
                v.number()
            ),
            Change::Finish(v) => {
                format!("finish cleanup for {} version {}", v.address(), v.number())
            }
            Change::Withdraw(v) => format!("withdraw {} version {}", v.address(), v.number()),
            Change::Remove(v) => format!("remove {} version {}", v.address(), v.number()),
            Change::Put { record, via } => {
                let route = via.as_ref().map_or("direct", |a| &a.id);
                let fields = record
                    .fields
                    .iter()
                    .map(|(name, value)| format!("{name}={}", display(value)))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{route:<12} {} {fields}", record.address)
            }
            Change::Grant(name, right) => format!("grant {name} permission to {}", describe(right)),
            Change::Revoke(name, right) => {
                format!("withdraw {name}'s permission to {}", describe(right))
            }
            Change::Claim(collection) => format!("claim {collection}"),
            Change::Relinquish(collection) => format!("yield {collection}"),
            Change::Publish(items) => format!("publish {} definitions", items.len()),
            Change::Enroll(name) => format!("enroll {name}"),
            Change::Recover { collection, .. } => format!("recover {collection}"),
            Change::Define(schema) => format!("define {}", schema.type_name),
        };
        let claim = event
            .claim
            .as_ref()
            .map(|c| format!(" (writer generation {})", c.generation))
            .unwrap_or_default();
        println!("  {actor:<10} {result:<18} {request}{claim}");
    }
}
