// SPDX-License-Identifier: MPL-2.0

//! A terminal invocation asks one question. The reader checks the address,
//! the allowed direction and any continuation. The terminal decides how to
//! show a disclosed answer. Following a destination takes another invocation.

use crate::arguments::{Navigate, Relationships, Subject};
use platform::screen;
use std::{fmt::Write, time::Duration};
use store::client::{
    Client,
    navigation::{self, Batch, Direction, Point, address},
};

pub(super) fn run(question: Navigate) -> Result<(), String> {
    let answer = match question {
        Navigate::Get(subject) => read(subject, false),
        Navigate::Describe(subject) => read(subject, true),
        Navigate::Links(page) => follow(page, Direction::Links),
        Navigate::References(page) => follow(page, Direction::References),
        Navigate::Members(page) => follow(page, Direction::Members),
        Navigate::History(page) => follow(page, Direction::History),
        Navigate::Why(page) => follow(page, Direction::Why),
    };
    // Errors and record bodies can both include text a writer supplied.
    let text = answer.map_err(|error| screen::printable(&error))?;
    print!("{}", screen::printable(&text));
    Ok(())
}

fn connect(subject: &Subject) -> Result<Client, String> {
    subject
        .node
        .endpoint()
        .connect(Some(Duration::from_secs(10)))
        .map_err(|error| error.to_string())
}

fn read(subject: Subject, describe: bool) -> Result<String, String> {
    let root = &subject.address;
    navigation::validate_read(root, describe)?;
    let Some(record) = navigation::read(&mut connect(&subject)?, root, describe)? else {
        let kind = if describe { "schema" } else { "record" };
        return Err(format!("no visible {kind} for {}", address(root)));
    };
    // A description has an address and revision of its own. Print the
    // identity the reader verified, even when asked through a document.
    let mut text = format!(
        "{}  (revision {})\n{}",
        address(&Point::Record(record.key)).escape_debug(),
        record.version,
        String::from_utf8_lossy(&record.spec)
    );
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn follow(page: Relationships, direction: Direction) -> Result<String, String> {
    let root = &page.subject.address;
    let after = page.after.as_deref();
    navigation::validate(root, direction, after, page.limit)?;
    let mut reader = connect(&page.subject)?;
    navigation::follow(&mut reader, direction, root, after, page.limit).map(render)
}

/// A reverse lookup finds a statement in the other record. Keep the
/// arrow pointing the way the writer made that statement. Each field
/// occupies one line so its contents cannot impersonate a continuation.
fn render(page: Batch) -> String {
    let mut text = String::new();
    for edge in page.rows {
        let role = edge.role.as_str();
        write!(
            text,
            "{}  [{} · {role}] → {}",
            address(&edge.source).escape_debug(),
            edge.field.escape_debug(),
            address(&edge.target).escape_debug()
        )
        .unwrap();
        if let Some(field) = edge.target_field {
            write!(text, "  (field {})", field.escape_debug()).unwrap();
        }
        text.push('\n');
    }
    if text.is_empty() {
        text.push_str("No visible relationships.\n");
    }
    if let Some(token) = page.next {
        writeln!(
            text,
            "\nMore results. Repeat the command with --after {token}"
        )
        .unwrap();
    }
    text
}

pub(super) fn search(q: crate::arguments::Search) -> Result<(), String> {
    let scope = match q.scope.as_str() {
        "live" => 0,
        "history" => 1,
        "both" => 2,
        _ => return Err("unknown search scope".into()),
    };
    if q.change.is_some() && scope != 1 {
        return Err("--change requires --scope history".into());
    }
    let mut client = q
        .node
        .endpoint()
        .connect(Some(Duration::from_secs(40)))
        .map_err(|err| screen::printable(&err.to_string()))?;
    let page = client
        .search(store::api::store::SearchRequest {
            scope,
            change: q.change,
            namespace: q.namespace,
            kind: q.kind,
            id: q.id,
            field: q.field,
            value: q.value,
            text: q.text,
            skip: q.skip,
            limit: q.limit,
        })
        .map_err(|err| screen::printable(&err.to_string()))?;
    let mut text = String::new();
    for hit in page.hits {
        let key = hit.key.ok_or("missing search address")?;
        let source = match (hit.version, hit.change) {
            (Some(v), None) => format!("revision {v}"),
            (None, Some(n)) => format!(
                "change {n} {} {}{}",
                hit.hash,
                hit.section,
                if hit.set_aside { " (set aside)" } else { "" }
            ),
            _ => return Err("invalid search source".into()),
        };
        writeln!(
            text,
            "{} +{}  {source}",
            store::Key::from(key).field(&hit.path),
            hit.offset
        )
        .unwrap();
    }
    if let Some(next) = page.next {
        writeln!(text, "More matches available with --skip {next}").unwrap();
    }
    print!("{}", screen::printable(&text));
    if !page.complete {
        return Err("Search coverage incomplete. Some sources were unavailable or exceeded the search budget.".into());
    }
    Ok(())
}
