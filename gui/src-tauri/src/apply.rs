// SPDX-License-Identifier: MPL-2.0

//! Changing a node: an edit of one namespace's config, signed with the
//! organization's signer and sent through the node's one way in, the
//! config intake, exactly as `ouro`'s console sends an edit.

use std::time::Duration;

use config::yaml::Value;
use serde::Serialize;
use store::client::{Decision, Edit};

use crate::read::{apart, connect_for};

/// Owners have a few seconds each to give their verdicts.
const WAIT: Duration = Duration::from_secs(60);

/// How an apply went: taken whole, or refused, each refusal with the
/// document it names (none for one about the whole apply) and why.
#[derive(Serialize)]
pub struct Applied {
    applied: bool,
    awaiting_publication: bool,
    refusals: Vec<(String, String)>,
}

/// Applies `text`, the whole of `namespace`'s config as edited from `base`,
/// the config as it was read: what the edit took out is deleted, and the
/// apply is based on `base`, so a change made since is refused, never
/// undone.
#[tauri::command]
pub async fn apply(
    node: String,
    namespace: String,
    base: String,
    text: String,
) -> Result<Applied, String> {
    apart(move || {
        config::parse(&text).map_err(|why| format!("the edit: {why}"))?;
        let signer = signer_of(&node)?;
        let documents = config::replacing(&base, &text)?;
        let mut client = connect_for(&node, WAIT)?;
        client.sign_as(&signer).map_err(|err| err.to_string())?;
        let decision = client
            .submit_documents(
                &documents,
                Some(Edit {
                    namespace: Some(&namespace),
                    base: &base,
                }),
                None,
            )
            .map_err(|err| err.to_string())?;
        let (applied, awaiting_publication, verdicts) = match decision {
            Decision::Accepted(rows) => (true, false, rows),
            Decision::AwaitingPublication(rows) => (true, true, rows),
            Decision::Refused(rows) => (false, false, rows),
        };
        Ok(Applied {
            applied,
            awaiting_publication,
            refusals: verdicts
                .into_iter()
                .filter_map(|verdict| Some((verdict.document, verdict.rejection?)))
                .collect(),
        })
    })
    .await
}

/// The document one intent of `kind`, such as `lab.Ask.v1.action`, is sent as,
/// with `spec`, its fields each a line of text.
pub(crate) fn document_of(kind: &str, spec: &[(String, String)]) -> Result<String, String> {
    store::names::versioned(kind).ok_or_else(|| format!("{kind} isn't a kind's versioned name"))?;
    let fields = spec
        .iter()
        .map(|(field, text)| (field.clone(), Value::Scalar(text.clone())))
        .collect();
    Ok(config::record_document(kind, Value::Map(fields)))
}

/// The signer of the organization `node` is filed in: its admin signer,
/// read through the holder when the organization is sealed.
pub(crate) fn signer_of(node: &str) -> Result<pki::Credentials, String> {
    let (organization, _) = host::nodes::find(node)?;
    let name = organization
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if host::organization::locked(&organization) {
        return Err(format!(
            "{name} is sealed and locked, and its signer with it: unlock it on Nodes first"
        ));
    }
    let file = organization.join("admin.signer.pki");
    if !host::organization::exists(&file) {
        return Err(format!(
            "{name} has no signer yet: {} organization signer admin makes one",
            host::NAME
        ));
    }
    let bytes =
        host::organization::read(&file).map_err(|err| format!("{}: {err}", file.display()))?;
    pki::Credentials::decode(&bytes)
        .ok_or_else(|| format!("{}: not a signer's credentials", file.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn intent_keeps_the_exact_published_facet() {
        let ty = "lab.north.Check.v3.check";
        let text = super::document_of(ty, &[("target".into(), "west".into())]).unwrap();
        let documents = config::parse(&text).unwrap();
        assert_eq!(documents[0].r#type(), ty);
    }

    /// A turn's words reach the node as written: the document an intent is
    /// sent as reads back to the same spec, whatever a person pasted.
    #[test]
    fn an_intents_fields_read_back_as_written() {
        let words = "First line\n\n  indented\n- not an item\n# not a comment\nkey: value\n\"double\" and 'single'\n";
        let spec = vec![
            ("agent".to_owned(), "operator".to_owned()),
            ("text".to_owned(), words.to_owned()),
            ("conversation".to_owned(), "2a4f0c9e1b7d3a65".to_owned()),
        ];
        let text = super::document_of("lab.tools.Ask.v1", &spec).unwrap();
        let documents = config::parse(&text).unwrap();
        assert_eq!(documents.len(), 1);
        let document = &documents[0];
        assert_eq!(
            (
                document.namespace.as_str(),
                document.kind.as_str(),
                document.version.as_str()
            ),
            ("lab.tools", "Ask", "v1")
        );
        for (field, value) in &spec {
            assert_eq!(
                document
                    .spec
                    .get(field)
                    .and_then(config::yaml::Value::as_str),
                Some(value.as_str()),
                "{field}"
            );
        }
    }
}
