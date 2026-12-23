// SPDX-License-Identifier: MPL-2.0

//! `cli config diff`, `config revert` and `config sign`, at a terminal:
//! what they print and ask. What they read and work out is the library's
//! (`host::history`), which the drill player calls too.

use std::{
    io::{BufRead, Write},
    time::Duration,
};

use host::history::{self, History, Revert, Reverting, render};
pub use host::history::{APPLIED, already, refused};

use crate::endpoint::Endpoint;

/// Reads the node's history, with the config after each change `used`
/// names from it, and with `marked`, what the newest mark observed.
fn read(
    endpoint: &Endpoint,
    used: &dyn Fn(&History) -> Vec<u64>,
    marked: bool,
) -> Result<History, String> {
    history::read_with(endpoint, used, marked).map_err(|err| crate::get::explain(&err))
}

/// Where a command that asks says what it does, asks, and reads the
/// answer: standard out, standard error and standard in, at a terminal.
pub type Terminal<'a> = (&'a mut dyn Write, &'a mut dyn Write, &'a mut dyn BufRead);

/// What `config revert` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reverted {
    /// The config was as it was after the change already.
    Already,
    /// The person said no.
    Declined,
    /// The node took it, as a new change.
    Applied,
}

/// `cli config revert`: puts the config back as it was after change
/// `number`, or the newest known-good mark, as one apply of every
/// namespace that differs, based on the config as read, so a change made
/// since is never overwritten. It shows what will change and asks first,
/// unless `yes`. The node records it as a new change; nothing in the
/// history is rewritten. It says what it does on `out`, asks on `err` and
/// reads the answer from `input`.
pub fn revert(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    number: Option<u64>,
    yes: bool,
    (out, err, input): Terminal,
) -> Result<Reverted, String> {
    let revert = match history::prepare_revert(endpoint, number)? {
        Reverting::Already(target) => {
            say(out, &already(target))?;
            return Ok(Reverted::Already);
        }
        Reverting::To(revert) => revert,
    };
    if !confirm(&revert, yes, (&mut *out, &mut *err, &mut *input))? {
        return Ok(Reverted::Declined);
    }
    match revert.approve().apply(signer)? {
        None => {
            say(out, APPLIED)?;
            Ok(Reverted::Applied)
        }
        Some(why) => Err(refused(&why, signer.is_some())),
    }
}

/// Writes `text` on `out`.
fn say(out: &mut dyn Write, text: &str) -> Result<(), String> {
    out.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Shows what `revert` puts back, document by document, and asks whether to
/// apply it, unless `yes`: `config revert`'s table and question, which
/// `drill stop` asks too.
pub fn confirm(revert: &Revert, yes: bool, (out, err, input): Terminal) -> Result<bool, String> {
    say(out, &revert.preview())?;
    if yes {
        return Ok(true);
    }
    say(err, "apply it? [y/N] ")?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    if !matches!(answer.trim(), "y" | "yes") {
        say(out, "nothing applied\n")?;
        return Ok(false);
    }
    Ok(true)
}

/// `cli config sign`: signs off the config a break-glass apply left
/// unsigned. The node says which namespaces' kept config is unsigned, a
/// `unsigned=<namespace>` line each in `config.Saved.v1.state`;
/// each one's applied config is shown, and, once confirmed, applied again
/// exactly as it reads, signed, based on that same text, so nothing changes
/// but who vouches for it. The history records the sign-off as a change.
/// With `all`, every namespace's, signed or not: a new signer vouching for
/// the whole config, as after a signer is replaced.
pub fn sign(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    yes: bool,
    all: bool,
) -> Result<(), String> {
    let mut node = endpoint
        .connect_once(Some(Duration::from_secs(10)))
        .map_err(|err| err.to_string())?;
    if all {
        let whole = node.config(None).map_err(|err| err.to_string())?;
        let mut namespaces: Vec<String> = config::parse(&whole)
            .map_err(|err| format!("the node's config doesn't read: {err}"))?
            .iter()
            .map(|document| document.namespace.clone())
            .collect();
        namespaces.sort();
        namespaces.dedup();
        if namespaces.is_empty() {
            println!("nothing to sign: the node holds no applied config");
            return Ok(());
        }
        return sign_again(&mut node, &namespaces, signer, yes, "as applied now");
    }
    let saved = node
        .get(&store::Key::only("config.Saved.v1.state"))
        .map_err(|err| err.to_string())?
        .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
        .unwrap_or_default();
    let read = store::Read::of(saved.as_bytes());
    let unsigned: Vec<&str> = read.all("unsigned").collect();
    if unsigned.is_empty() {
        println!("nothing to sign: the node's kept config is all signed");
        return Ok(());
    }
    let unsigned: Vec<String> = unsigned.into_iter().map(str::to_owned).collect();
    sign_again(
        &mut node,
        &unsigned,
        signer,
        yes,
        "unsigned since break-glass recovery",
    )
}

/// Shows each of `namespaces`' applied config, said to be `why`, and once
/// confirmed applies it again exactly as it reads, signed by `signer`,
/// based on that same text.
fn sign_again(
    node: &mut store::client::Client,
    namespaces: &[String],
    signer: Option<&platform::pki::Credentials>,
    yes: bool,
    why: &str,
) -> Result<(), String> {
    let signer = signer.ok_or(concat!(
        "signing needs a signer: --signer FILE or ",
        env!("CLI_VARIABLE"),
        "_SIGNER; ",
        env!("CLI"),
        " organization signer NAME makes one"
    ))?;
    let mut configs = Vec::new();
    for namespace in namespaces {
        let text = node
            .config(Some(namespace))
            .map_err(|err| err.to_string())?;
        println!("{namespace}, {why}:");
        for line in text.lines() {
            println!("    {line}");
        }
        println!();
        configs.push((namespace.to_owned(), text));
    }
    if !yes {
        eprint!("sign it, as it is? [y/N] ");
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|err| err.to_string())?;
        if !matches!(answer.trim(), "y" | "yes") {
            println!("nothing signed");
            return Ok(());
        }
    }
    crate::sign(node, Some(signer))?;
    node.set_timeout(None);
    for (namespace, text) in configs {
        let (active, verdicts) = node
            .apply_with_parent(&text, Some(&namespace), &text)
            .map_err(|err| err.to_string())?;
        if !active {
            let why = verdicts
                .iter()
                .filter_map(|verdict| verdict.rejection.clone())
                .collect::<Vec<_>>()
                .join("\n  ");
            return Err(format!(
                "the node refused {namespace}'s, and it stays unsigned:\n  {why}"
            ));
        }
        println!("signed {namespace}'s config");
    }
    Ok(())
}

/// Reads the store and prints the difference.
pub fn run(endpoint: &Endpoint, from: Option<u64>, to: Option<u64>) -> Result<(), String> {
    // Against the newest mark, the state it observed is compared too.
    let history = read(
        endpoint,
        &|history| history.compared(from, to),
        from.is_none(),
    )?;
    print!("{}", render(&history, from, to)?);
    Ok(())
}

/// `config revert` as it prints, asks and refuses, against a node in the
/// test process whose history is written as the node's would be: pinned
/// before its logic moved into the library, so the move changes none of it.
#[cfg(test)]
mod revert_pins {
    use std::io::Cursor;

    use config::{
        owner::Owner,
        schema::{self, Described, Field, Kind, Namespace, Shape},
    };
    use std::collections::BTreeSet;

    use host::history::{BLOB, CHANGE, HISTORY, TREE};
    use store::{Collection, Key};

    use super::*;

    static SPEC: Shape = Shape::Map(&[Field {
        name: "servers",
        shape: Shape::List(&Shape::Check(&schema::IPV4)),
        required: false,
        description: "the servers to ask",
    }]);

    const EXAMPLE: Namespace = Namespace::new("example", "a test's namespace");

    /// A history record as the test writes it: its text as it is.
    const RECORD: Described = Described::new("history.<kind>.v1", "a test's history record", &[]);

    fn owner() -> Owner {
        Owner::new(
            &EXAMPLE,
            &[const { Kind::new("example.Thing.v1", "a test's kind", &SPEC) }],
        )
    }

    fn thing(server: &str) -> String {
        format!(
            "api:\n  namespace: example\n  kind: Thing\n  version: v1\nspec:\n  servers:\n    - {server}\n"
        )
    }

    /// A node with `example` config applied twice, each apply a change in
    /// its history, 1 and 2, and `more` history records besides.
    fn node(name: &str, more: &[(&str, &str, &str)]) -> harness::node::Node {
        let mut node = harness::node::start(name, owner(), |_| Ok(()), &Default::default());
        let mut blobs = Vec::new();
        for server in ["10.0.2.3", "10.0.2.9"] {
            let (active, verdicts) = node.client.apply(&thing(server)).unwrap();
            assert!(active, "{verdicts:?}");
            let record = node
                .store
                .list(&Collection::of("example.Thing.v1"))
                .pop()
                .unwrap();
            blobs.push(String::from_utf8(record.spec).unwrap());
        }
        let mut records = vec![
            (BLOB, "b1", blobs[0].as_str()),
            (BLOB, "b2", blobs[1].as_str()),
            (TREE, "t1", "example.Thing.v1=b1\n"),
            (TREE, "t2", "example.Thing.v1=b2\n"),
            (
                CHANGE,
                "1",
                "tree: t1\ntime: 0\nrequester: admin\nadded: example.Thing.v1\n",
            ),
            (
                CHANGE,
                "2",
                "tree: t2\ntime: 0\nrequester: admin\nchanged: example.Thing.v1\n",
            ),
        ];
        records.extend_from_slice(more);
        let writer = node.store.writer();
        let types: BTreeSet<&str> = records.iter().map(|(r#type, ..)| *r#type).collect();
        let claims: Vec<Collection> = types
            .iter()
            .map(|r#type| Collection::new(HISTORY, r#type))
            .collect();
        node.store
            .claim_described(writer, &claims, &RECORD.published(&[], &[]))
            .unwrap();
        for (r#type, id, text) in records {
            node.store
                .create(
                    writer,
                    Key::new(HISTORY, r#type, id),
                    RECORD.write_text(text.to_owned()).unwrap(),
                )
                .unwrap();
        }
        node
    }

    /// What `config revert` printed, asked and returned, given `answer`.
    fn revert_on(
        node: &harness::node::Node,
        number: Option<u64>,
        yes: bool,
        answer: &str,
    ) -> (String, String, Result<(), String>) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut input = Cursor::new(answer.as_bytes().to_vec());
        let result = revert(
            &Endpoint::Socket(node.socket.clone()),
            None,
            number,
            yes,
            (&mut out, &mut err, &mut input),
        );
        (
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
            // What it did is new since the pins: they hold what it says.
            result.map(drop),
        )
    }

    fn servers(node: &mut harness::node::Node) -> String {
        node.client.config(Some("example")).unwrap()
    }

    const TABLE: &str = "back to the config after #1:\n   Thing  servers: 10.0.2.9 → 10.0.2.3\n";

    #[test]
    fn a_revert_shows_asks_and_applies() {
        let mut node = node("revert-applies", &[]);
        let (out, err, result) = revert_on(&node, Some(1), false, "y\n");
        assert_eq!(result, Ok(()));
        assert_eq!(
            out,
            format!("{TABLE}applied: the node records it as a new change\n")
        );
        assert_eq!(err, "apply it? [y/N] ");
        assert!(
            servers(&mut node).contains("10.0.2.3"),
            "{}",
            servers(&mut node)
        );
    }

    fn prepared(node: &harness::node::Node) -> Revert {
        let endpoint = Endpoint::Socket(node.socket.clone());
        let Reverting::To(review) = history::prepare_revert(&endpoint, Some(1)).unwrap() else {
            panic!("the two versions of the config should differ");
        };
        assert_eq!(review.endpoint(), &endpoint);
        assert_eq!(review.preview(), TABLE);
        review
    }

    #[test]
    fn a_revert_cannot_replace_an_edit_made_while_the_question_is_open() {
        let mut node = node("revert-stale", &[]);
        let review = prepared(&node);
        assert!(node.client.apply(&thing("10.0.2.4")).unwrap().0);
        assert_eq!(review.preview(), TABLE);
        let refusal = review.approve().apply(None).unwrap().unwrap();
        assert!(refusal.contains("older config"), "{refusal}");
        assert_eq!(servers(&mut node), thing("10.0.2.4"));

        // The history writer has not yet recorded the intervening edit.
        // A new review cannot show #2 as the live configuration.
        let (out, err, result) = revert_on(&node, Some(1), true, "");
        assert!(matches!(result, Err(why) if why.contains("differs from change #2")));
        assert!(out.is_empty() && err.is_empty());
        assert_eq!(servers(&mut node), thing("10.0.2.4"));
    }

    #[test]
    fn concurrent_previews_cannot_refresh_one_anothers_parent() {
        let mut node = node("revert-pair", &[]);
        let first = prepared(&node);
        let second = prepared(&node);
        assert_eq!(second.approve().apply(None), Ok(None));
        let refusal = first.approve().apply(None).unwrap().unwrap();
        assert!(refusal.contains("older config"), "{refusal}");
        assert_eq!(servers(&mut node), thing("10.0.2.3"));
    }

    #[test]
    fn a_revert_answered_no_applies_nothing() {
        let mut node = node("revert-no", &[]);
        let (out, err, result) = revert_on(&node, Some(1), false, "n\n");
        assert_eq!(result, Ok(()));
        assert_eq!(out, format!("{TABLE}nothing applied\n"));
        assert_eq!(err, "apply it? [y/N] ");
        assert!(servers(&mut node).contains("10.0.2.9"));
    }

    #[test]
    fn a_revert_with_yes_asks_nothing() {
        let mut node = node("revert-yes", &[]);
        let (out, err, result) = revert_on(&node, Some(1), true, "");
        assert_eq!(result, Ok(()));
        assert_eq!(
            out,
            format!("{TABLE}applied: the node records it as a new change\n")
        );
        assert_eq!(err, "");
        assert!(servers(&mut node).contains("10.0.2.3"));
    }

    #[test]
    fn a_revert_to_where_the_config_is_says_so() {
        let node = node("revert-already", &[]);
        let (out, err, result) = revert_on(&node, Some(2), false, "");
        assert_eq!(result, Ok(()));
        assert_eq!(out, "the config is as it was after #2 already\n");
        assert_eq!(err, "");
    }

    #[test]
    fn a_revert_refuses_what_it_cant_do() {
        let node = node(
            "revert-refuses",
            &[
                (BLOB, "b3", "servers:\n  - 10.0.2.4\n"),
                (TREE, "t3", "example.Thing.v1=b2\nother.Thing.v1=b3\n"),
                (
                    CHANGE,
                    "3",
                    "tree: t3\ntime: 0\nrequester: admin\nadded: other.Thing.v1\n",
                ),
            ],
        );
        let (out, _, result) = revert_on(&node, Some(9), false, "");
        assert_eq!(
            result,
            Err("the node has no change #9 yet: its newest is #3".to_owned())
        );
        assert_eq!(out, "");
        let (_, _, result) = revert_on(&node, None, false, "");
        assert_eq!(
            result,
            Err(concat!(
                "the node hasn't been marked good yet: name a change, such as ",
                env!("CLI"),
                " config revert 3"
            )
            .to_owned())
        );
    }

    #[test]
    fn a_revert_to_before_a_namespaces_first_document_takes_it_out() {
        let mut node = node(
            "revert-empties",
            &[
                (TREE, "t0", ""),
                (CHANGE, "0", "tree: t0\ntime: 0\nrequester: admin\n"),
            ],
        );
        let (out, err, result) = revert_on(&node, Some(0), true, "");
        assert_eq!(result, Ok(()));
        assert_eq!(
            out,
            "back to the config after #0:\n   Thing  removed\napplied: the node records it as a new change\n"
        );
        assert_eq!(err, "");
        assert!(
            !servers(&mut node).contains("servers"),
            "{}",
            servers(&mut node)
        );
    }

    #[test]
    fn a_revert_wont_guess_from_a_change_not_all_on_the_node() {
        let mut node = node(
            "revert-partial",
            &[
                (TREE, "t0", "example.Thing.v1=gone\n"),
                (CHANGE, "0", "tree: t0\ntime: 0\nrequester: admin\n"),
            ],
        );
        let (out, _, result) = revert_on(&node, Some(0), true, "");
        assert_eq!(
            result,
            Err(
                "change #0's config isn't all on the node any more, so it can't be put back"
                    .to_owned()
            )
        );
        assert_eq!(out, "");
        assert!(servers(&mut node).contains("10.0.2.9"));
    }
}
