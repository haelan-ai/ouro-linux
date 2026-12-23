// SPDX-License-Identifier: MPL-2.0

//! Submit the documents once, reporting the owner's decision and whether
//! the history entry has been published as separate observations.

use host::endpoint::Endpoint;

/// Signs every apply `node` makes as `signer`, if one is named.
pub(crate) fn sign(
    node: &mut store::client::Client,
    signer: Option<&platform::pki::Credentials>,
) -> Result<(), String> {
    if let Some(signer) = signer {
        node.sign_as(signer).map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// Applies the documents in `file`, and says what each owner made of them.
pub(crate) fn apply(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    memory: Option<&str>,
    text: &str,
    replace: bool,
) -> Result<(), String> {
    let mut node = endpoint.connect(None).map_err(|err| err.to_string())?;
    sign(&mut node, signer)?;
    // To replace, the deletions are worked out from the config as read, and
    // the apply is based on it, so a change made since is never undone.
    let applied = if replace {
        // Against the documents' namespace, the unit an edit is made in, or
        // all config when they span several.
        let namespaces: std::collections::BTreeSet<String> = config::parse(text)
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|document| document.namespace)
            .collect();
        let namespace = (namespaces.len() == 1)
            .then(|| namespaces.first().cloned())
            .flatten();
        let current = node
            .config(namespace.as_deref())
            .map_err(|err| err.to_string())?;
        let text = config::replacing(&current, text)?;
        node.submit_documents(
            &text,
            Some(store::client::Edit {
                namespace: namespace.as_deref(),
                base: &current,
            }),
            memory,
        )
        .map(|decision| (decision, text))
    } else {
        node.submit_documents(text, None, memory)
            .map(|decision| (decision, text.to_owned()))
    };
    let (decision, text) = applied.map_err(|err| err.to_string())?;
    let store::client::Decision::Refused(verdicts) = decision else {
        if matches!(decision, store::client::Decision::AwaitingPublication(_)) {
            eprintln!("{}", store::client::PENDING);
        }
        let documents = config::parse(&text)?;
        for document in &documents {
            if document.delete {
                println!("deleted {}", document.id());
            } else if documents.len() == 1
                && document.name.is_none()
                && let Some(id) = decision.request_id(&document.r#type())
            {
                // The node can assign an ID after the caller has sent the
                // text. It locates the current record. Continuous tracking
                // also needs the receipt from the original admission.
                println!("applied {}", store::Key::of(&document.r#type(), id));
            } else {
                println!("applied {}", document.id());
            }
        }
        return Ok(());
    };
    let why: Vec<String> = verdicts
        .iter()
        .filter_map(|v| {
            let rejection = v.rejection.as_deref()?;
            Some(match v.document.as_str() {
                "" => rejection.to_owned(),
                document => format!("{document}: {rejection}"),
            })
        })
        .collect();
    let why = why.join("\n  ");
    Err(format!(
        "the node refused it:\n  {why}{}",
        host::signer::unsigned(signer.is_some(), &why)
    ))
}
