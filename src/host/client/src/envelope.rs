// SPDX-License-Identifier: MPL-2.0

//! Envelopes: what a person sends to many nodes at once, kept as files in
//! `~/.cli/envelopes/<name>`, plain block YAML, never signed at rest.
//! The file says what the person decides: the `audience` (`members:`, all
//! or a list of member names; `except:`, names; `where:`, facts a member
//! publishes, such as `board: spark`), the `waves` (`size`, a count of
//! members at a time or `all`, and the `soak` each member's readiness must
//! hold for before the next wave), and the `documents`, a list of config
//! documents, applied on each node as one batch. cli makes the node's
//! form of it (the `envelope` library's): a header, signed by the
//! organization's config signer, that names the members, the waves and
//! the soak, the serial after the fleet's newest and the headers it
//! follows, and the content, the documents, by their SHA-256.
//!
//! The audience is resolved when the envelope is signed (decision 30):
//! names and `where:` facts become the member names the header lists, so a
//! member that joins later isn't covered by them; only `members: all`,
//! with no `where:`, reaches every member, later ones too.

use config::yaml::{self, Value};

/// An envelope as its file says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub name: String,
    pub audience: Audience,
    pub waves: Waves,
    /// The documents, as YAML documents separated by `---`, as `apply`
    /// takes a file; empty for an upgrade.
    pub documents: String,
    /// The releases it upgrades members to, instead of documents: each
    /// entry names the members it's for and the release, as the
    /// organization filed it.
    pub upgrade: Vec<Upgrade>,
}

/// One entry of an envelope's `upgrade:`: which members, and to what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upgrade {
    pub members: Members,
    /// A filed release: its board, for the newest, `board-version`, or a
    /// file's name.
    pub release: String,
}

/// The members an upgrade entry is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Members {
    /// One member, by name, which wins over its board.
    Named(String),
    /// Every member that booted a release of this board, as its booted
    /// release says (`boot.Release.v1.state/booted`, `image=`).
    Board(String),
}

/// Who an envelope is for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Audience {
    /// Member names, or `None` for all of them.
    pub members: Option<Vec<String>>,
    /// Members left out, by name.
    pub except: Vec<String>,
    /// Facts a member publishes, each `name: value`, all of which must
    /// hold: checked when it's signed, so the members they pick are named
    /// by key, and a member that joins later isn't covered.
    pub facts: Vec<(String, String)>,
}

/// How an envelope spreads: `size` members at a time, in the order its
/// content fixes, or `None` for every member at once; each member's
/// readiness holding for `soak` before the next wave goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waves {
    pub size: Option<usize>,
    pub soak: String,
}

impl Envelope {
    /// Reads `name`'s file, `text`.
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let documents = yaml::parse(text)?;
        let [(_, top)] = documents.as_slice() else {
            return Err(
                "an envelope is one YAML document: audience, waves and documents".to_owned(),
            );
        };
        let Value::Map(fields) = top else {
            return Err("expected audience:, waves: and documents:".to_owned());
        };
        if let Some((key, _)) = fields.iter().find(|(key, _)| {
            !matches!(key.as_str(), "audience" | "waves" | "documents" | "upgrade")
        }) {
            return Err(format!(
                "`{key}` isn't part of an envelope: audience, waves and documents or upgrade are"
            ));
        }
        // An upgrade's audience is the members it names, as resolved when
        // it's signed.
        let audience = match (top.get("audience"), top.get("upgrade")) {
            (Some(_), Some(_)) => {
                return Err("an upgrade names its members itself: no audience beside it".to_owned());
            }
            (Some(audience), None) => read_audience(audience)?,
            (None, Some(_)) => Audience::default(),
            (None, None) => {
                return Err("`audience` is required: members: all reaches every member".to_owned());
            }
        };
        let waves = match top.get("waves") {
            Some(waves) => read_waves(waves)?,
            None => {
                return Err(
                    "`waves` is required: size (a count of members, or all) and soak (such as 10m)"
                        .to_owned(),
                );
            }
        };
        let upgrade = match top.get("upgrade") {
            Some(upgrade) => read_upgrade(upgrade)?,
            None => Vec::new(),
        };
        let documents = match (top.get("documents"), upgrade.is_empty()) {
            (Some(_), false) => {
                return Err("an envelope carries documents or an upgrade, not both".to_owned());
            }
            (None, false) => String::new(),
            (Some(Value::List(items)), true) if !items.is_empty() => {
                let documents = items
                    .iter()
                    .map(yaml::render)
                    .collect::<Vec<_>>()
                    .join("---\n");
                config::parse(&documents).map_err(|why| format!("documents: {why}"))?;
                documents
            }
            (Some(Value::List(_)), true) => return Err("`documents` lists nothing".to_owned()),
            _ => {
                return Err(
                    "`documents` is required, a list of config documents, or `upgrade`, releases for members"
                        .to_owned(),
                );
            }
        };
        Ok(Self {
            name: name.to_owned(),
            audience,
            waves,
            documents,
            upgrade,
        })
    }
}

fn read_audience(value: &Value) -> Result<Audience, String> {
    let Value::Map(fields) = value else {
        return Err("`audience` takes members:, except: and where:".to_owned());
    };
    let names = |value: &Value, field: &str| -> Result<Vec<String>, String> {
        match value {
            Value::List(items) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("`audience.{field}` lists member names"))
                })
                .collect(),
            _ => Err(format!("`audience.{field}` is a list of member names")),
        }
    };
    let mut audience = Audience::default();
    let mut said_members = false;
    for (key, value) in fields {
        match key.as_str() {
            "members" => {
                said_members = true;
                audience.members = match value {
                    Value::Scalar(all) if all == "all" => None,
                    value => Some(names(value, "members")?),
                };
            }
            "except" => audience.except = names(value, "except")?,
            "where" => {
                let Value::Map(facts) = value else {
                    return Err("`audience.where` takes facts, each name: value".to_owned());
                };
                for (fact, value) in facts {
                    let value = value
                        .as_str()
                        .ok_or_else(|| format!("`audience.where.{fact}` is one value"))?;
                    audience.facts.push((fact.clone(), value.to_owned()));
                }
            }
            other => {
                return Err(format!(
                    "`audience.{other}` isn't one: members, except and where are"
                ));
            }
        }
    }
    if !said_members {
        return Err("`audience.members` is required: all, or a list of member names".to_owned());
    }
    Ok(audience)
}

/// `upgrade:`, a map: each key a member's name or `board=<board>`, each
/// value a filed release.
fn read_upgrade(value: &Value) -> Result<Vec<Upgrade>, String> {
    let Value::Map(entries) = value else {
        return Err(
            "`upgrade` maps members to releases: a member's name or board=<board>, then a release"
                .to_owned(),
        );
    };
    if entries.is_empty() {
        return Err("`upgrade` lists nothing".to_owned());
    }
    let mut upgrade: Vec<Upgrade> = Vec::new();
    for (key, value) in entries {
        let release = value
            .as_str()
            .filter(|release| !release.is_empty())
            .ok_or_else(|| {
                format!("`upgrade.{key}` names one release, as the organization filed it")
            })?
            .to_owned();
        let members = match key.strip_prefix("board=") {
            Some(board) if !board.is_empty() => Members::Board(board.to_owned()),
            Some(_) => return Err("`upgrade.board=` names a board".to_owned()),
            None => Members::Named(key.clone()),
        };
        if upgrade.iter().any(|known| known.members == members) {
            return Err(format!("`upgrade.{key}` is given twice"));
        }
        upgrade.push(Upgrade { members, release });
    }
    Ok(upgrade)
}

fn read_waves(value: &Value) -> Result<Waves, String> {
    let text = |field: &str| {
        value
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("`waves.{field}` is required"))
    };
    let size = match text("size")? {
        "all" => None,
        size => Some(
            size.parse()
                .ok()
                .filter(|size: &usize| *size > 0)
                .ok_or("`waves.size` is a count of members, 1 or more, or all")?,
        ),
    };
    let soak = text("soak")?.to_owned();
    (config::duration::DURATION.check)(&soak).map_err(|why| format!("`waves.soak`: {why}"))?;
    Ok(Waves { size, soak })
}

/// The members in waves: `members` in the order the content fixes
/// (`envelope::order`, by its digest), `size` at a time, or all at once.
pub fn waves(
    content: envelope::Digest,
    members: &[String],
    size: Option<usize>,
) -> Vec<Vec<String>> {
    let order = envelope::order(content, members);
    match size {
        None => vec![order],
        Some(size) => order.chunks(size.max(1)).map(<[String]>::to_vec).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETWORK: &str = "audience:\n  members: all\n  where:\n    board: spark\nwaves:\n  size: 1\n  soak: 10m\ndocuments:\n  - api:\n      namespace: network\n      kind: Link\n      version: v1\n      facet: configuration\n    spec:\n      name: eth0\n      up: true\n      mtu: 9000\n";

    #[test]
    fn an_envelope_reads_as_its_file_says() {
        let envelope = Envelope::parse("network", NETWORK).unwrap();
        assert_eq!(envelope.audience.members, None);
        assert_eq!(
            envelope.audience.facts,
            [("board".to_owned(), "spark".to_owned())]
        );
        assert_eq!(
            envelope.waves,
            Waves {
                size: Some(1),
                soak: "10m".to_owned()
            }
        );
        let all = Envelope::parse("x", &NETWORK.replace("size: 1", "size: all")).unwrap();
        assert_eq!(all.waves.size, None);
        assert_eq!(
            config::parse(&envelope.documents).unwrap()[0].id(),
            "network.Link.v1.configuration/eth0"
        );

        let refused = |text: &str| Envelope::parse("x", text).unwrap_err();
        assert!(refused("documents:\n  - api:\n      namespace: network\n").contains("audience"));
        assert!(
            refused("audience:\n  members: all\nwaves:\n  size: all\n  soak: 1m\ndocuments:\n")
                .contains("documents")
        );
        assert!(refused("audience:\n  everyone: yes\n").contains("audience.everyone"));
        assert!(refused(&NETWORK.replace("size: 1", "size: 0")).contains("waves.size"));
        assert!(refused(&NETWORK.replace("  soak: 10m\n", "")).contains("waves.soak"));
        assert!(
            refused(&NETWORK.replace("waves:\n  size: 1\n  soak: 10m\n", ""))
                .contains("`waves` is required")
        );
    }

    #[test]
    fn an_upgrade_maps_members_and_boards_to_releases() {
        let text = "waves:\n  size: 1\n  soak: 10m\nupgrade:\n  rosey: jetson-cuda\n  board=spark: spark\n";
        let envelope = Envelope::parse("upgrade", text).unwrap();
        assert!(envelope.documents.is_empty());
        assert_eq!(
            envelope.upgrade,
            [
                Upgrade {
                    members: Members::Named("rosey".to_owned()),
                    release: "jetson-cuda".to_owned()
                },
                Upgrade {
                    members: Members::Board("spark".to_owned()),
                    release: "spark".to_owned()
                },
            ]
        );
        let refused = |text: &str| Envelope::parse("x", text).unwrap_err();
        assert!(refused(&format!("{text}documents:\n  - api: x\n")).contains("not both"));
        assert!(refused(&format!("audience:\n  members: all\n{text}")).contains("no audience"));
        assert!(refused(&text.replace("board=spark", "board=")).contains("names a board"));
    }

    #[test]
    fn waves_are_a_size_at_a_time_in_the_contents_order() {
        let members: Vec<String> = (1..=5).map(|n| format!("spark-{n:02}")).collect();
        let content = envelope::Digest::of(b"documents");
        let waves = waves(content, &members, Some(2));
        assert_eq!(waves.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 1]);
        assert_eq!(waves.concat(), envelope::order(content, &members));
        assert_eq!(
            super::waves(content, &members, None),
            [envelope::order(content, &members)]
        );
    }
}
