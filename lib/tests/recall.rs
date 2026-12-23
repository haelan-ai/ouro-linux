// SPDX-License-Identifier: MPL-2.0

use ouro::client::{
    ScopedAddress,
    archive::{Archive, Entry},
    recall::{Embedding, Encoder, Error, Field, Index, Prepared, hybrid, passages, rank},
    search::{Query, Scope},
};
use std::cell::Cell;

fn key(id: &str) -> ScopedAddress {
    ScopedAddress::of("garden.Sample.v1.state", id)
}

fn field<'a>(key: &'a ScopedAddress, text: &'a str) -> Field<'a> {
    Field {
        key,
        field: "note",
        text,
        version: Some(4),
    }
}

#[test]
fn passages_reconstruct_even_when_a_word_is_longer_than_a_window() {
    for text in [
        String::new(),
        "🌱".repeat(512),
        format!("{}{}", "a".repeat(1023), "🌱".repeat(500)),
        "éxample 寒い\t🌱 \r\n ".repeat(250),
    ] {
        let mut next = 0;
        for span in passages(&text) {
            assert_eq!(span.start, next);
            assert!((1..=1024).contains(&span.len()));
            assert!(text.get(span.clone()).is_some());
            next = span.end;
        }
        assert_eq!(next, text.len());
    }
    let text = format!("{} café {}", "t".repeat(830), "a".repeat(401));
    assert_eq!(
        &text[passages(&text).next().unwrap()],
        format!("{} café ", "t".repeat(830))
    );
}

#[test]
fn bm25_includes_nonmatches_in_the_denominator_and_counts_each_query_term_once() {
    let (a, b, c) = (key("a"), key("b"), key("c"));
    let rows = [
        field(&a, "plum pip"),
        field(&b, "Plum-plum"),
        field(&c, "café pip"),
    ];
    let hits = rank(rows, "PLUM plum", 10).unwrap();
    assert_eq!(hits, rank(rows, "plum", 10).unwrap());
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].key, b);
    let idf = (4.0_f64 / 2.5).ln();
    assert!((hits[0].score - idf * 4.4 / 3.2).abs() < 1e-12);
    assert!((hits[1].score - idf).abs() < 1e-12);
    assert_eq!(hits[1].score, hits[1].bm25);
    assert_eq!(rank(rows, "CAFÉ plum", 3).unwrap()[0].key, c);
    let tied = rank(rows, "pip", 2).unwrap();
    assert_eq!(tied[0].key, a);
    assert_eq!(tied[1].key, c);
}

#[test]
fn fresh_read_checks_even_unreturned_bytes_and_revision() {
    let a = key("a");
    let long = format!("orchard {}", "🌱".repeat(400));
    let row = field(&a, &long);
    let mut hit = rank([row], "orchard", 1).unwrap().remove(0);
    assert_eq!(hit.excerpt(row), Some(&long[..hit.end]));
    let changed = format!("{long}.");
    assert!(hit.excerpt(field(&a, &changed)).is_none());
    assert!(
        hit.excerpt(Field {
            version: None,
            ..row
        })
        .is_none()
    );
    assert!(
        hit.excerpt(Field {
            version: Some(5),
            ..row
        })
        .is_none()
    );
    hit.start = 1;
    assert!(hit.excerpt(row).is_none());
}

// A fixture whose query vector points along the first axis.
struct Vectors<F>(F);
impl<F: FnMut(&str) -> Option<Embedding>> Encoder for Vectors<F> {
    fn query(&mut self, _: &str) -> Result<Embedding, Error> {
        Ok(vector(2.0, 0.0))
    }
    fn passage(&mut self, text: &str) -> Result<Option<Embedding>, Error> {
        Ok((self.0)(text))
    }
}
fn vector(x: f32, y: f32) -> Embedding {
    Embedding {
        model: [1; 32],
        values: vec![x, y],
    }
}

#[test]
fn index_reuses_only_unchanged_disclosed_occurrences_and_preserves_scores() {
    let (a, b, c) = (key("a"), key("b"), key("c"));
    let long = "first dry 水 water dry ".repeat(105);
    let rows = [
        field(&a, &long),
        field(&b, "rain water"),
        field(&c, "no words overlap"),
    ];
    let mut index = Index::new(Some([1; 32]));
    let calls = Cell::new(0);
    let mut encoder = Vectors(|text: &str| {
        calls.set(calls.get() + 1);
        Some(vector(1., text.len() as f32))
    });
    index.refresh(rows, Some(&mut encoder)).unwrap();
    let expected = passages(&long).count() + 2;
    assert_eq!(calls.get(), expected);
    index.refresh(rows, Some(&mut encoder)).unwrap();
    assert_eq!(calls.get(), expected);
    for mask in 0..8 {
        let visible: Vec<_> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (mask & (1 << i) != 0).then_some(*r))
            .collect();
        let query = "water dry 水 first dry";
        let word_hits = index.rank(visible.clone(), query, 8, None, None).unwrap();
        assert_eq!(word_hits.hits, rank(visible.clone(), query, 8).unwrap());
        let actual = index
            .rank(visible.clone(), query, 8, Some(vector(2., 0.)), None)
            .unwrap();
        let direct = hybrid(visible, query, 8, Some(&mut encoder), None).unwrap();
        assert_eq!(actual.hits, direct.hits);
        assert_eq!(actual.pending, 0);
    }
    calls.set(0);
    // Changing the projection need not advance the record revision.
    let revised = [field(&a, "water now"), rows[2]];
    index.refresh(revised, Some(&mut encoder)).unwrap();
    assert_eq!(calls.get(), 1);
    let query = || Some(vector(1., 0.));
    let cold = index
        .rank([rows[0], rows[1]], "unrelated", 8, query(), None)
        .unwrap();
    assert_eq!(cold.pending, expected - 1);
    assert!(cold.hits.is_empty());
    let bumped = Field {
        version: Some(5),
        ..revised[0]
    };
    assert_eq!(
        index
            .rank([bumped], "water", 8, query(), None)
            .unwrap()
            .pending,
        1
    );
    index.forget(&a);
    let found = index.rank(revised, "now", 8, query(), None).unwrap();
    assert_eq!(found.pending, 1);
    assert_eq!(found.hits.iter().filter(|h| h.cosine.is_some()).count(), 1);
}

#[test]
fn index_refuses_wrong_spaces_and_discards_failed_openings() {
    let k = key("x");
    let row = field(&k, "leaf");
    let mut index = Index::new(Some([1; 32]));
    let mut model = Vectors(|_: &str| Some(vector(2., 3.)));
    let prepare = |model: &mut dyn Encoder| Prepared::new(row, Some([1; 32]), Some(model)).unwrap();
    index.replace(prepare(&mut model)).unwrap();
    let wrong = Embedding {
        model: [9; 32],
        values: vec![1., 2.],
    };
    assert!(matches!(
        index.rank([row], "x", 2, Some(wrong), None),
        Err(Error::Model)
    ));
    let wrong = Prepared::new(row, Some([9; 32]), None).unwrap();
    assert_eq!(index.replace(wrong), Err(Error::Model));
    let pending = |idx: &Index| {
        idx.rank([row], "x", 2, Some(vector(1., 0.)), None)
            .unwrap()
            .pending
    };
    assert_eq!(pending(&index), 1);
    index.replace(prepare(&mut model)).unwrap();
    assert_eq!(pending(&index), 0);
    assert_eq!(
        index.refresh([row, row], Some(&mut model)),
        Err(Error::Query)
    );
    assert_eq!(pending(&index), 1);
    let mut invalid = Vectors(|_: &str| Some(vector(f32::NAN, 0.)));
    assert_eq!(index.refresh([row], Some(&mut invalid)), Err(Error::Model));
    assert_eq!(pending(&index), 1);
    index
        .refresh([row], Some(&mut Vectors(|_: &str| None)))
        .unwrap();
    assert_eq!(pending(&index), 1);
    index.refresh([row], Some(&mut model)).unwrap();
    assert_eq!(pending(&index), 0);
}

#[test]
fn a_cached_archive_never_confers_access_or_crosses_sources() {
    let entry = |id: &str| Entry {
        key: key(id),
        fields: [
            ("note".into(), id.into()),
            ("label".into(), "not selected".into()),
        ]
        .into(),
    };
    let archive = Archive::new("one", vec![entry("public"), entry("private")]).unwrap();
    let other = Archive::new("two", vec![entry("public")]).unwrap();
    let allow = Cell::new(true);
    let reader = archive.reader(|k| allow.get() && k.id == "public");
    let select = Query {
        field: Some("note".into()),
        ..Default::default()
    };
    let mut index = Index::new(Some([1; 32]));
    let mut model = Vectors(|text: &str| {
        assert_eq!(text, "public");
        Some(vector(1., 0.))
    });
    reader
        .index(&mut index, &select, &[], Some(&mut model))
        .unwrap();
    let q = Query {
        text: Some("unrelated".into()),
        ..select
    };
    let query = || Some(vector(1., 0.));
    let result = reader.indexed(&index, &q, &[], 5, query()).unwrap();
    let hit = &result.hits[0];
    assert_eq!(reader.excerpt(hit), Some("public"));
    let elsewhere = other
        .reader(|_| true)
        .indexed(&index, &q, &[], 5, query())
        .unwrap();
    assert_eq!(elsewhere.pending, 1);
    assert!(elsewhere.hits.is_empty());
    allow.set(false);
    let result = reader.indexed(&index, &q, &[], 5, query()).unwrap();
    assert!(result.hits.is_empty());
    assert_eq!(result.pending, 0);
    assert_eq!(reader.excerpt(hit), None);
    reader
        .index(&mut index, &Query::default(), &[], Some(&mut model))
        .unwrap();
    allow.set(true);
    assert_eq!(
        reader.indexed(&index, &q, &[], 5, query()).unwrap().pending,
        1
    );
}

#[test]
fn filters_precede_scoring_and_providers_and_revocation_applies_to_saved_hits() {
    let sample = |id: &str, tray: &str, note: &str| Entry {
        key: key(id),
        fields: [("tray".into(), tray.into()), ("note".into(), note.into())].into(),
    };
    let keep = sample("a", "one", "red");
    let only = Archive::new("bench", vec![keep.clone()]).unwrap();
    let other = Archive::new("elsewhere", vec![keep.clone()]).unwrap();
    let all = Archive::new(
        "bench",
        vec![
            sample("b", "one", "red red red"),
            keep.clone(),
            sample("c", "two", "red"),
        ],
    )
    .unwrap();
    let allow = Cell::new(true);
    let reader = all.reader(|k| k.id != "b" && allow.get());
    let mut q = Query {
        text: Some("red".into()),
        field: Some("/note".into()),
        ..Query::default()
    };
    let exact = [("tray", "one")];
    assert_eq!(reader.entries().count(), 2);
    let expected = only.reader(|_| true).recall(&q, &[], 4).unwrap();
    let mut encoder = Vectors(|text: &str| {
        assert_eq!(text, "red");
        None
    });
    let ranked = reader
        .hybrid(&q, &exact, 4, Some(&mut encoder), None)
        .unwrap();
    assert_eq!(ranked.hits, expected);
    assert_eq!(ranked.pending, 1);
    let mut seen = Vec::new();
    let mut rerank = |query: &str, text: &str| {
        assert_eq!(query, "red");
        seen.push(text.to_owned());
        Ok(0.0)
    };
    reader
        .hybrid(&q, &exact, 4, None, Some(&mut rerank))
        .unwrap();
    assert_eq!(seen, ["red"]);
    let hit = &ranked.hits[0];
    assert_eq!(reader.excerpt(hit), Some("red"));
    assert_eq!(other.reader(|_| true).excerpt(hit), None);
    assert_eq!(
        hit.excerpt(Field {
            version: None,
            ..field(&keep.key, "red")
        }),
        None
    );
    q.id = Some("c".into());
    assert!(reader.recall(&q, &exact, 4).unwrap().is_empty());
    q.id = None;
    q.value = Some("one".into());
    assert!(reader.recall(&q, &exact, 4).unwrap().is_empty());
    q.scope = Scope::History;
    assert_eq!(reader.recall(&q, &exact, 4), Err(Error::Query));
    allow.set(false);
    assert_eq!(reader.entries().count(), 0);
    assert_eq!(reader.excerpt(hit), None);
}

#[test]
fn vector_only_passages_can_surface_and_pending_passages_stay_searchable() {
    let (a, b, c) = (key("a"), key("b"), key("c"));
    let rows = [
        field(&a, "fruit fruit"),
        field(&b, "plum"),
        field(&c, "fruit here"),
    ];
    let mut encoder = Vectors(|text: &str| match text {
        "plum" => Some(vector(3.0, 4.0)),
        "fruit fruit" => Some(vector(-1.0, 0.0)),
        _ => None,
    });
    let r = hybrid(rows, "fruit", 3, Some(&mut encoder), None).unwrap();
    assert_eq!(r.pending, 1);
    assert_eq!(r.hits[0].key, a);
    assert_eq!(r.hits[0].score, 1. / 61. + 1. / 62.);
    assert_eq!(r.hits[0].cosine, Some(-1.));
    assert_eq!(r.hits[1].key, b);
    assert_eq!(r.hits[1].bm25, 0.);
    assert_eq!(r.hits[1].cosine, Some(0.6));
    assert_eq!(r.hits[2].key, c);
    assert_eq!(r.hits[2].cosine, None);
    let mut rerank = |_: &str, t: &str| Ok(if t == "plum" { 2. } else { 1. });
    let r = hybrid(rows, "fruit", 1, Some(&mut encoder), Some(&mut rerank)).unwrap();
    assert_eq!(r.hits.len(), 1);
    assert_eq!(r.hits[0].key, b);
    assert_eq!(r.hits[0].reranked, Some(2.));
}

#[test]
fn equal_scores_preserve_input_order_through_both_rankings() {
    let (a, b) = (key("a"), key("b"));
    let rows = [field(&b, "fruit pear"), field(&a, "fruit plum")];
    let mut encoder = Vectors(|_: &str| Some(vector(1., 0.)));
    let r = hybrid(rows, "fruit", 2, Some(&mut encoder), None).unwrap();
    for h in r.hits {
        assert_eq!(h.score, 2. / 61.);
    }
    let mut rerank = |_: &str, t: &str| Ok(if t.ends_with("pear") { -0.0 } else { 0.0 });
    let r = hybrid(rows, "fruit", 2, Some(&mut encoder), Some(&mut rerank)).unwrap();
    assert_eq!(r.hits[0].key, b);
    assert_eq!(r.hits[1].key, a);
}

#[test]
fn invalid_provider_output_and_excess_work_fail_closed() {
    let a = key("a");
    let row = field(&a, "fruit");
    for v in [
        Embedding {
            model: [2; 32],
            ..vector(1., 0.)
        },
        Embedding {
            model: [1; 32],
            values: vec![2.],
        },
        vector(f32::NAN, 0.),
        vector(0., 0.),
    ] {
        let mut one = Some(v);
        let mut encoder = Vectors(|_: &str| one.take());
        assert!(matches!(
            hybrid([row], "fruit", 1, Some(&mut encoder), None),
            Err(Error::Model)
        ));
    }
    assert!(matches!(
        hybrid([row], "fruit", 1, None, Some(&mut |_, _| Ok(f64::INFINITY))),
        Err(Error::Model)
    ));
    assert_eq!(rank([row], "fruit", 0), Err(Error::Query));
    assert_eq!(rank([row], "fruit", 129), Err(Error::Query));
    assert_eq!(rank([row], &"a".repeat(4097), 1), Err(Error::Query));
    let many = (0..129)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(rank([row], &many, 1), Err(Error::Capacity));
    let mut calls = 0;
    let mut rerank = |_: &str, _: &str| {
        calls += 1;
        Ok(1.)
    };
    let text = "fruit ".repeat(9000);
    let r = hybrid([field(&a, &text)], "fruit", 1, None, Some(&mut rerank)).unwrap();
    assert_eq!(r.hits.len(), 1);
    assert_eq!(calls, 32);
}
