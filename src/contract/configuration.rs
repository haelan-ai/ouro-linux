// SPDX-License-Identifier: MPL-2.0

//! The configuration contract of one image. A role has one address
//! within a namespace. Only the intake's journal has a single address
//! across the node. None of these names grants a program a role.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Proposal,
    Verdict,
    Expanded,
    Accepted,
    Rule,
    RuleState,
    Applied,
}

use Role::*;

const ROLES: [Role; 7] = [
    Proposal, Verdict, Expanded, Accepted, Rule, RuleState, Applied,
];

/// Immutable once the image's participants have been constructed.
/// The order of the slots is private. Callers address them by role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bindings {
    names: [Option<&'static str>; ROLES.len()],
}

impl Role {
    /// The same patterns label the published schemas and supply the
    /// default wire names. Changing the order of roles has no effect.
    pub const fn pattern(self) -> &'static str {
        match self {
            Proposal => "<namespace>.Proposal.v1.state",
            Verdict => "<namespace>.Verdict.v1.state",
            Expanded => "<namespace>.Expanded.v1.state",
            Accepted => "<namespace>.Accepted.v1.effective",
            Rule => "<namespace>.Rule.v1.definition",
            RuleState => "<namespace>.Rule.v1.condition",
            Applied => "config.Applied.v1.state",
        }
    }
}

pub const CURRENT: Bindings = Bindings {
    names: [None; ROLES.len()],
};

impl Default for Bindings {
    fn default() -> Self {
        CURRENT
    }
}

impl Bindings {
    /// The image supplies these choices together, before opening the store.
    /// Check the completed set so two roles can exchange names atomically.
    pub fn with(mut self, changes: &[(Role, &'static str)]) -> Result<Self, String> {
        for (i, &(role, name)) in changes.iter().enumerate() {
            if changes[..i].iter().any(|&(other, _)| other == role) {
                return Err(format!("{role:?} is bound twice"));
            }
            self.names[role as usize] = Some(name);
        }
        let mut seen = std::collections::BTreeSet::new();
        for role in ROLES {
            let name = self.name(role);
            let local = if role == Applied {
                name.strip_prefix("config.")
                    .ok_or("the apply journal belongs to config")?
            } else {
                name
            };
            let full = format!("config.{local}");
            let valid = crate::names::versioned(&full).is_some_and(|(ns, kind, _, facet)| {
                ns == "config"
                    && crate::names::word(kind, true)
                    && local != crate::names::CONDITIONS
                    && facet.is_none_or(|f| {
                        crate::names::is_namespace(f)
                            && !f.split('.').any(|part| matches!(part, "schema" | "series"))
                    })
            });
            if !valid || !seen.insert(local) {
                return Err(format!(
                    "{role:?} has an invalid or repeated address {name}"
                ));
            }
        }
        Ok(self)
    }

    pub fn name(&self, role: Role) -> &'static str {
        self.names[role as usize].unwrap_or_else(|| {
            role.pattern()
                .strip_prefix("<namespace>.")
                .unwrap_or(role.pattern())
        })
    }

    /// The intake's journal is scoped to config. Every other role is local.
    pub fn role(&self, namespace: &str, ty: &str) -> Option<Role> {
        let local = ty.strip_prefix(namespace)?.strip_prefix('.')?;
        ROLES.into_iter().find(|&role| match role {
            Applied => namespace == "config" && ty == self.name(Applied),
            _ => local == self.name(role),
        })
    }

    pub fn address(&self, namespace: &str, role: Role) -> String {
        match role {
            Applied => {
                assert_eq!(namespace, "config");
                self.name(role).to_owned()
            }
            _ => format!("{namespace}.{}", self.name(role)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_require_distinct_addresses_in_their_own_scope() {
        assert_eq!(CURRENT.with(&[]).unwrap(), CURRENT);
        for bad in [
            "",
            "x",
            "nested.Judgment.v1",
            "Thing.v1.schema",
            "Thing.v1.series.schema",
            "Bad!.v1",
            "lowercase.v1",
            crate::names::CONDITIONS,
            "Other.v2/",
            "Rule.v1.definition",
            "Applied.v1.state",
            "Thing.v1.",
        ] {
            assert!(CURRENT.with(&[(Verdict, bad)]).is_err(), "{bad}");
        }
        assert!(CURRENT.with(&[(Applied, "elsewhere.Entry.v1")]).is_err());
        assert!(CURRENT.with(&[(Rule, "R.v1"), (Rule, "R.v2")]).is_err());
        let changed = CURRENT
            .with(&[(Rule, CURRENT.name(Verdict)), (Verdict, CURRENT.name(Rule))])
            .unwrap();
        for role in ROLES {
            let ns = if role == Applied {
                "config"
            } else {
                "lab.remote"
            };
            let address = changed.address(ns, role);
            assert_eq!(changed.role(ns, &address), Some(role));
            assert_eq!(changed.role("lab", &address), None);
        }
        assert_eq!(changed.role("lab.remote", "lab.remote.Applied.v1"), None);
    }
}
