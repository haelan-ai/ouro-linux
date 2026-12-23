// SPDX-License-Identifier: MPL-2.0

use super::{Candidate, Embedding, Error, Rerank};
use std::collections::BTreeMap;

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

// Keep first occurrence order so cached and direct scoring sum in exactly
// the same order. Document frequencies always belong to the current read.
pub(super) struct Counts {
    length: usize,
    terms: Vec<(String, usize)>,
}
impl Counts {
    pub(super) fn new(text: &str) -> Self {
        let mut counts = BTreeMap::new();
        let mut length = 0;
        for word in words(text) {
            length += 1;
            let next = counts.len();
            counts.entry(word).or_insert((next, 0_usize)).1 += 1;
        }
        let mut terms = vec![Default::default(); counts.len()];
        for (word, (position, count)) in counts {
            terms[position] = (word, count);
        }
        Self { length, terms }
    }

    pub(super) fn postings(&self) -> usize {
        self.terms.len()
    }
}

// Only terms actually requested need document frequencies. A repeated query
// word counts once. All passages contribute to the corpus length and size.
pub(super) struct Terms {
    indices: BTreeMap<String, usize>,
    documents: Vec<usize>,
    length: usize,
    count: usize,
}
impl Terms {
    pub(super) fn new(text: &str) -> Result<Self, Error> {
        let mut indices = BTreeMap::new();
        for word in words(text) {
            let i = indices.len();
            indices.entry(word).or_insert(i);
            if indices.len() > 128 {
                return Err(Error::Capacity);
            }
        }
        Ok(Self {
            documents: vec![0; indices.len()],
            indices,
            length: 0,
            count: 0,
        })
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    pub(super) fn indexed(&mut self, counts: &Counts) -> (usize, Vec<(usize, usize)>) {
        self.length += counts.length;
        self.count += 1;
        let mut found = Vec::new();
        for (term, count) in &counts.terms {
            if let Some(&i) = self.indices.get(term) {
                self.documents[i] += 1;
                found.push((i, *count));
            }
        }
        (counts.length, found)
    }

    pub(super) fn observe(&mut self, text: &str) -> (usize, Vec<(usize, usize)>) {
        let mut length = 0;
        let mut counts = [0; 128];
        let mut found = Vec::new();
        for term in words(text) {
            length += 1;
            if let Some(&i) = self.indices.get(&term) {
                if counts[i] == 0 {
                    self.documents[i] += 1;
                    found.push(i);
                }
                counts[i] += 1;
            }
        }
        self.length += length;
        self.count += 1;
        (length, found.into_iter().map(|i| (i, counts[i])).collect())
    }

    fn bm25(&self, passage: &Candidate<'_>) -> f64 {
        if passage.frequencies.is_empty() {
            return 0.0;
        }
        let n = self.count as f64;
        let mean = self.length as f64 / n;
        let length = passage.words as f64;
        const K1: f64 = 1.2;
        const B: f64 = 0.75;
        let pivot = K1 * (1.0 - B + B * length / mean);
        passage
            .frequencies
            .iter()
            .map(|&(i, count)| {
                let df = self.documents[i] as f64;
                let idf = ((n - df + 0.5) / (df + 0.5)).ln_1p();
                let tf = count as f64;
                idf * tf * (K1 + 1.0) / (tf + pivot)
            })
            .sum()
    }
}

pub(super) fn validate(v: &Embedding) -> Result<(), Error> {
    if !(1..=16384).contains(&v.values.len())
        || v.values.iter().any(|x| !x.is_finite())
        || v.values.iter().all(|x| *x == 0.0)
    {
        return Err(Error::Model);
    }
    Ok(())
}

// f64 intermediates cover products of all finite f32 coordinates, including
// subnormals, over the entire accepted dimension range.
pub(super) fn cosine(q: &Embedding, v: &Embedding) -> Result<f64, Error> {
    if q.model != v.model || q.values.len() != v.values.len() {
        return Err(Error::Model);
    }
    validate(v)?;
    let (mut dot, mut qq, mut vv) = (0.0, 0.0, 0.0);
    for (&a, &b) in q.values.iter().zip(&v.values) {
        let (a, b) = (f64::from(a), f64::from(b));
        dot += a * b;
        qq += a * a;
        vv += b * b;
    }
    Ok((dot / (qq.sqrt() * vv.sqrt())).clamp(-1.0, 1.0))
}

// Use the same rank for equal scores. Each pass sorts only indices so
// reordering one modality cannot bias another or change the final tie order.
fn fuse(pool: &mut [Candidate<'_>], get: impl Fn(&Candidate<'_>) -> Option<f64>) {
    let mut order: Vec<_> = pool
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((i, get(p)?)))
        .collect();
    order.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    let mut last = None;
    let mut contribution = 0.0;
    for (at, (i, score)) in order.into_iter().enumerate() {
        if last != Some(score) {
            last = Some(score);
            contribution = 1.0 / (60.0 + (at + 1) as f64);
        }
        pool[i].score += contribution;
    }
}

pub(super) fn order(
    pool: &mut Vec<Candidate<'_>>,
    terms: &Terms,
    query: &str,
    limit: usize,
    rerank: Option<&mut Rerank<'_>>,
) -> Result<(), Error> {
    for p in pool.iter_mut() {
        p.bm25 = terms.bm25(p);
    }
    if pool.iter().any(|p| p.cosine.is_some()) {
        fuse(pool, |p| (p.bm25 > 0.0).then_some(p.bm25));
        fuse(pool, |p| p.cosine);
    } else {
        for p in pool.iter_mut() {
            p.score = p.bm25;
        }
    }
    pool.sort_by(|a, b| b.score.total_cmp(&a.score));
    if let Some(model) = rerank {
        pool.truncate((limit * 4).clamp(32, 128));
        for p in pool.iter_mut() {
            let value = model(query, p.passage())?;
            if !value.is_finite() {
                return Err(Error::Model);
            }
            // A signed zero is the same score for a stable tie.
            p.score = if value == 0.0 { 0.0 } else { value };
            p.reranked = Some(value);
        }
        pool.sort_by(|a, b| b.score.total_cmp(&a.score));
    }
    pool.truncate(limit);
    Ok(())
}
