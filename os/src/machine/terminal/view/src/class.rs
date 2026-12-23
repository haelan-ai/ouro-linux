// SPDX-License-Identifier: MPL-2.0

//! What a type is, by who writes it and how long it lives: an intent, what
//! a person applies, kept until replaced or for its lifetime; state, what
//! the node writes; or a secret, what the node hands out once.
//!
//! The node publishes every type's class in its schema, `<type>.schema`,
//! whose first line is `class: intent|state|secret`, with
//! `lifetime: <seconds>` for an intent that has one. A config kind's schema,
//! an intent kept until replaced, goes on with its fields.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    /// Kept until replaced, or for its lifetime, as the node writes it.
    Intent(Option<String>),
    State,
    Secret,
}

impl Class {
    /// The class `schema`, a type's published schema if it has one, says.
    pub fn of(schema: Option<&[u8]>) -> Self {
        let Some(schema) = schema else {
            return Self::State;
        };
        // A published schema is YAML, as the store writes it.
        let read = store::Read::of(schema);
        let field = |name: &str| read.get(name).map(str::to_owned);
        match field("class").as_deref() {
            Some("state") => Self::State,
            Some("secret") => Self::Secret,
            _ => Self::Intent(field("lifetime")),
        }
    }

    pub fn is_intent(&self) -> bool {
        matches!(self, Self::Intent(_))
    }

    /// Where the class is listed: intents first, since they are what a
    /// person changes, then state, then secrets.
    pub fn rank(&self) -> u8 {
        match self {
            Self::Intent(_) => 0,
            Self::State => 1,
            Self::Secret => 2,
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Intent(None) => write!(f, "intent"),
            Self::Intent(Some(lifetime)) => match lifetime.parse::<u64>() {
                Ok(seconds) => write!(f, "intent, kept {}", span(seconds)),
                Err(_) => write!(f, "intent, kept {lifetime}"),
            },
            Self::State => write!(f, "state"),
            Self::Secret => write!(f, "secret"),
        }
    }
}

/// `seconds` in the largest whole unit: `1 h`, `90 s`.
pub fn span(seconds: u64) -> String {
    match seconds {
        s if s >= 86_400 && s % 86_400 == 0 => format!("{} d", s / 86_400),
        s if s >= 3_600 && s % 3_600 == 0 => format!("{} h", s / 3_600),
        s if s >= 60 && s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schema_says_the_class_or_makes_it_an_intent() {
        assert_eq!(Class::of(None), Class::State);
        assert_eq!(Class::of(Some(b"type: map\n")), Class::Intent(None));
        assert_eq!(Class::of(Some(b"class: state\n")), Class::State);
        assert_eq!(Class::of(Some(b"class: secret\n")), Class::Secret);
        let reboot = Class::of(Some(b"class: intent\nlifetime: 3600\ntype: map\n"));
        assert_eq!(reboot, Class::Intent(Some("3600".to_owned())));
        assert_eq!(reboot.to_string(), "intent, kept 1 h");
        assert_eq!(span(90), "90 s");
        // One form: text that isn't the published YAML says no class.
        assert_eq!(Class::of(Some(b"class=state\n")), Class::Intent(None));
    }
}
