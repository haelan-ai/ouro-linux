// SPDX-License-Identifier: MPL-2.0

//! One ordered encoding for the records in a release and in a checkpoint.
//! Each tag or length is part of the evidence that the host verifies.
use crate::{Address, Record, Shape, Value};

#[derive(Default)]
pub(super) struct Encoding(pub(super) Vec<u8>);

impl Encoding {
    pub(super) fn size(&mut self, len: usize) {
        self.0.extend((len as u64).to_be_bytes());
    }

    // A length precedes every string. Without it the pairs ("ab", "c") and ("a",
    // "bc") would produce the same bytes.
    pub(super) fn text(&mut self, text: &str) {
        self.size(text.len());
        self.0.extend(text.as_bytes());
    }

    pub(super) fn address(&mut self, address: &Address) {
        self.text(&address.type_name);
        self.text(&address.id);
    }

    // Bind the same description records that a reader can inspect.
    pub(super) fn record(&mut self, record: Record) {
        // Fields and references live in ordered maps. Their iteration order is
        // deterministic across runs. Explicit tags also keep a text value such as
        // "true" distinct from the flag true.
        self.address(&record.address);
        self.size(record.fields.len());
        for (field, value) in record.fields {
            self.text(&field);
            match value {
                Value::Text(s) => {
                    self.text("text");
                    self.text(&s);
                }
                Value::Flag(b) => {
                    self.text("flag");
                    self.0.push(u8::from(b));
                }
                Value::Count(n) => {
                    self.text("count");
                    self.0.extend(n.to_be_bytes());
                }
                Value::Members(items) => {
                    self.text("members");
                    self.size(items.len());
                    for key in items {
                        self.address(&key);
                    }
                }
                Value::References(items) => {
                    self.text("references");
                    self.size(items.len());
                    for (label, key) in items {
                        self.text(&label);
                        self.address(&key);
                    }
                }
                Value::Counters(items) => {
                    // Match the published declaration exactly. Renaming a
                    // rate or making a field optional changes the plan.
                    self.text("counters");
                    self.size(items.len());
                    for (field, counter) in items {
                        self.text(&field);
                        self.0.extend(counter.min.to_be_bytes());
                        self.0.extend(counter.max.to_be_bytes());
                        self.0.push(u8::from(counter.optional));
                        self.0.push(u8::from(counter.sensitive));
                        self.0.push(u8::from(counter.rate.is_some()));
                        if let Some(name) = counter.rate {
                            self.text(&name);
                        }
                    }
                }
                Value::Layout(items) => {
                    self.text("layout");
                    self.size(items.len());
                    for (name, shape) in items {
                        self.text(&name);
                        self.text(match shape {
                            Shape::Text => "text",
                            Shape::Flag => "flag",
                            Shape::Count => "count",
                            Shape::Members => "members",
                            Shape::References => "references",
                            Shape::Layout => "layout",
                            Shape::Counters => "counters",
                        });
                    }
                }
            }
        }
    }
}

// Read one bounded slice at a time. Never reserve space from a length
// in a checkpoint. Each map or set must use the writer's canonical order.
pub(super) struct Decoder<'a>(pub(super) &'a [u8]);

impl<'a> Decoder<'a> {
    pub(super) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (first, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(first)
    }

    fn flag(&mut self) -> Option<bool> {
        match self.take(1)? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    pub(super) fn size(&mut self) -> Option<usize> {
        let n = usize::try_from(self.number()?).ok()?;
        (n <= self.0.len()).then_some(n)
    }

    pub(super) fn text(&mut self) -> Option<&'a str> {
        let n = self.size()?;
        std::str::from_utf8(self.take(n)?).ok()
    }

    fn address(&mut self) -> Option<Address> {
        Some(Address::new(self.text()?, self.text()?))
    }

    fn map<V>(
        &mut self,
        value: fn(&mut Self) -> Option<V>,
    ) -> Option<std::collections::BTreeMap<String, V>> {
        let mut items = std::collections::BTreeMap::new();
        for _ in 0..self.size()? {
            let name = self.text()?;
            if items
                .last_key_value()
                .is_some_and(|(last, _): (&String, &V)| last.as_str() >= name)
            {
                return None;
            }
            items.insert(name.to_owned(), value(self)?);
        }
        Some(items)
    }

    pub(super) fn record(&mut self) -> Option<Record> {
        Some(Record {
            address: self.address()?,
            fields: self.map(Self::value)?,
        })
    }

    fn value(&mut self) -> Option<Value> {
        Some(match self.text()? {
            "text" => Value::Text(self.text()?.into()),
            "flag" => Value::Flag(self.flag()?),
            "count" => Value::Count(self.number()?),
            "members" => {
                let mut keys = std::collections::BTreeSet::new();
                for _ in 0..self.size()? {
                    let key = self.address()?;
                    if keys.last().is_some_and(|last| last >= &key) {
                        return None;
                    }
                    keys.insert(key);
                }
                Value::Members(keys)
            }
            "references" => Value::References(self.map(Self::address)?),
            "counters" => Value::Counters(self.map(|input| {
                Some(crate::Counter {
                    min: input.number()?,
                    max: input.number()?,
                    optional: input.flag()?,
                    sensitive: input.flag()?,
                    rate: if input.flag()? {
                        Some(input.text()?.into())
                    } else {
                        None
                    },
                })
            })?),
            "layout" => Value::Layout(self.map(|input| {
                Some(match input.text()? {
                    "text" => Shape::Text,
                    "flag" => Shape::Flag,
                    "count" => Shape::Count,
                    "members" => Shape::Members,
                    "references" => Shape::References,
                    "layout" => Shape::Layout,
                    "counters" => Shape::Counters,
                    _ => return None,
                })
            })?),
            _ => return None,
        })
    }
}
