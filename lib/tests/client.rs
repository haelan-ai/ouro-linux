// SPDX-License-Identifier: MPL-2.0

//! The source in these tests deliberately returns inconsistent replies.
//! The client can check identity and page boundaries locally. Only the
//! system serving the data can decide whether a record may be disclosed.
use ouro::Client;
use ouro::client::{Collection, Invalid, Page, ScopedAddress, Source, Summary};
use ouro::foundation::record::Stored;
use std::collections::VecDeque;

type Row = Stored<Vec<u8>, ()>;
const NS: &str = "garden.beds";
const TRAY: &str = "garden.beds.Tray.v1.state";

fn trays() -> Collection {
    Collection::of(TRAY)
}

fn tray(id: &str) -> Row {
    Row {
        key: ScopedAddress::of(TRAY, id),
        version: 1,
        spec: vec![],
        phase: (),
        finalizers: vec![],
    }
}

fn page(ids: &[&str], next: Option<&str>) -> Page<Row> {
    Page {
        rows: ids.iter().map(|id| tray(id)).collect(),
        next: next.map(|id| tray(id).key.to_string()),
    }
}

#[derive(Default)]
struct Replies {
    found: Option<Row>,
    entries: Vec<Summary>,
    pages: VecDeque<Result<Page<Row>, Invalid>>,
}

impl Source for Replies {
    type Item = Row;
    type Error = Invalid;

    fn lookup(&mut self, _: &ScopedAddress) -> Result<Option<Row>, Invalid> {
        Ok(self.found.take())
    }

    fn scan(&mut self, _: &Collection, _: Option<&str>, _: u32) -> Result<Page<Row>, Invalid> {
        self.pages
            .pop_front()
            .expect("unexpected follow-up request")
    }

    fn discover(&mut self, _: Option<&str>) -> Result<Vec<Summary>, Invalid> {
        Ok(std::mem::take(&mut self.entries))
    }
}

#[test]
fn an_answer_for_another_record_fails_the_read() {
    let mut replies = Replies {
        found: Some(tray("b")),
        ..Replies::default()
    };
    let mut other = tray("a");
    other.key = ouro::client::ScopedAddress::new("garden", &other.key.r#type, &other.key.id);
    replies.pages.push_back(Ok(Page {
        rows: vec![other],
        next: None,
    }));
    let mut reader = Client::new(replies);
    assert_eq!(reader.get(&tray("a").key).unwrap_err(), Invalid::Scope);
    assert_eq!(reader.list(&trays()).unwrap_err(), Invalid::Scope);
}

#[test]
fn catalog_checks_identity_and_preserves_disclosed_counts() {
    let summary = |collection| Summary {
        collection,
        records: 0,
        bytes: Some(0),
    };
    let catalog = |entries| {
        Client::new(Replies {
            entries,
            ..Replies::default()
        })
        .catalog(Some(NS))
    };
    let entry = summary(trays());
    assert_eq!(
        catalog(vec![entry.clone()]).unwrap(),
        std::slice::from_ref(&entry)
    );
    assert_eq!(catalog(vec![entry.clone(), entry]), Err(Invalid::Duplicate));
    for wrong in [
        Collection::of("garden.Tray.v1.state"),
        Collection::new(NS, "garden.Tray.v1.state"),
        Collection::in_namespace(NS),
    ] {
        assert_eq!(catalog(vec![summary(wrong)]), Err(Invalid::Scope));
    }
}

#[test]
fn malformed_pages_cannot_repeat_skip_or_reorder_their_continuation() {
    let start = tray("a").key.to_string();
    for (answer, expected) in [
        (page(&["a"], None), Invalid::Order),
        (page(&["b", "b"], None), Invalid::Order),
        (page(&["c", "b"], None), Invalid::Order),
        (page(&["b", "c", "d"], None), Invalid::Limit),
        (page(&[], Some("a")), Invalid::Cursor),
        (page(&["b"], Some("c")), Invalid::Cursor),
        (page(&["b", "c"], Some("b")), Invalid::Cursor),
    ] {
        let mut reader = Client::new(Replies {
            pages: [Ok(answer)].into(),
            ..Replies::default()
        });
        assert_eq!(
            reader.page(&trays(), Some(&start), 2).unwrap_err(),
            expected
        );
    }
}

#[test]
fn a_failed_continuation_never_passes_for_a_complete_list() {
    for second in [Err(Invalid::Scope), Ok(page(&["a"], None))] {
        let expected = if second.is_err() {
            Invalid::Scope
        } else {
            Invalid::Order
        };
        let mut reader = Client::new(Replies {
            pages: [Ok(page(&["a"], Some("a"))), second].into(),
            ..Replies::default()
        });
        assert_eq!(reader.list(&trays()).unwrap_err(), expected);
    }
}

#[test]
fn byte_budget_distinguishes_exact_fit_from_an_oversized_first_record() {
    // A second, empty record still fits when the first fills the budget
    // exactly. An oversized record always travels alone.
    for (bytes, expected) in [(3, 2), (4, 1)] {
        let mut large = tray("a");
        large.spec.resize(bytes, 0);
        let answer = Page::select([large, tray("b")], &trays(), None, 0, Some(3), |r| {
            r.spec.len()
        });
        assert_eq!(answer.rows.len(), expected);
        assert_eq!(answer.next, (bytes > 3).then(|| tray("a").key.to_string()));
    }
}

#[test]
fn slash_ids_resume_intact_and_unrelated_rows_never_create_a_continuation() {
    let mut pot = tray("other");
    pot.key = ouro::client::ScopedAddress::new(
        pot.key.namespace(),
        "garden.beds.Pot.v1.state",
        &pot.key.id,
    );
    let rows = [tray("branch/a"), tray("branch/a/2"), pot];
    let select = |after: Option<&str>| {
        Page::select(rows.clone(), &trays(), after, 1, None, |_| unreachable!())
    };
    let first = select(None);
    assert_eq!(first.rows[0].key.id, "branch/a");
    assert_eq!(first.next, Some(first.rows[0].key.to_string()));
    let second = select(first.next.as_deref());
    assert_eq!(second.rows[0].key.id, "branch/a/2");
    assert!(second.next.is_none());
}
