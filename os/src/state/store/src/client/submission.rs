// SPDX-License-Identifier: MPL-2.0

//! A submitted change can be refused, accepted or left without an
//! answer. Start with Client::submit. Follow direct and delegated callers
//! through dispatch, then follow a single accepted request in outcome.
//! Signing and transport belong here. The decision rules live in Ouro.
mod outcome;
#[cfg(test)]
mod tests;
use super::{Client, Error, Result, config_api};
use crate::Verdict;
pub use outcome::{Acceptance, Observation, Receipt};
use protocol::client::submission;
pub use protocol::client::submission::{Decision, Failure, PENDING};
use std::io;

// Older nodes compare the configuration text. Recover that text only
// when it still describes the original edit. A fresh read must never
// turn a stale review into permission to overwrite a newer change.
fn legacy_parent(expected: Option<&str>, current: String) -> Result<String> {
    if expected.is_some_and(|parent| parent != crate::parent(&current)) {
        return Err(Error::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the configuration changed during review. Review the change again.",
        )));
    }
    Ok(current)
}

/// The one namespace `documents` are all of, as each document's `api`
/// names it, or `None` when they span several or name none.
fn only_namespace(documents: &str) -> Option<String> {
    let mut found: Option<&str> = None;
    for line in documents.lines() {
        if let Some(namespace) = line.strip_prefix("  namespace: ").map(str::trim) {
            match found {
                Some(seen) if seen != namespace => return None,
                _ => found = Some(namespace),
            }
        }
    }
    found.map(str::to_owned)
}

/// One apply config kept across a reboot, as [`Client::restore_config`] puts it
/// back: its documents, which namespace its parent is (all of it when
/// unset), its parent's hash, its signature and its signer's certificate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub documents: String,
    pub namespace: Option<String>,
    pub parent: Option<String>,
    pub signature: Option<Vec<u8>>,
    pub certificate: Option<String>,
    /// An envelope's header, when the apply was one: what the signature is
    /// over, naming `documents`, its content, by SHA-256.
    pub envelope: Option<String>,
}

/// The exact text the caller saw before editing. A missing namespace
/// means the text covers the entire configuration.
pub struct Edit<'a> {
    pub namespace: Option<&'a str>,
    pub base: &'a str,
}

/// A complete response or evidence about where delivery stopped.
pub type Submission = std::result::Result<Decision<Vec<Verdict>>, Failure<Error>>;
type Prepared = tonic::Request<config_api::ApplyRequest>;

fn verdicts(reply: config_api::Applied) -> Vec<Verdict> {
    reply.verdicts.into_iter().map(Into::into).collect()
}

fn decode(reply: config_api::Applied) -> Result<Decision<Vec<Verdict>>> {
    let pending = reply.awaiting_publication;
    if !reply.committed && reply.receipt.is_some() {
        return Err(Error::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "a refusal cannot include an admission",
        )));
    }
    Decision::reported(reply.committed, pending, verdicts(reply)).ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "the node reported conflicting decisions about acceptance or publication",
        ))
    })
}

// Preserve a structured refusal and the error kind for callers that
// handle timeouts. A lost response can follow a real write.
impl From<Failure<Error>> for Error {
    fn from(failure: Failure<Error>) -> Self {
        match failure {
            Failure::NotSent(error) | Failure::Unknown(error @ Error::Store(_)) => error,
            Failure::Unknown(Error::Io(error)) => {
                Error::Io(io::Error::new(error.kind(), Failure::Unknown(error)))
            }
        }
    }
}

fn report(answer: Submission) -> Result<(bool, Vec<Verdict>)> {
    Ok(match answer? {
        Decision::Accepted(rows) => (true, rows),
        Decision::AwaitingPublication(_) => return Err(Error::Io(io::Error::other(PENDING))),
        Decision::Refused(rows) => (false, rows),
    })
}

impl Client {
    /// A positive decision can be the first acknowledgment of an action.
    /// Use [Self::submit_request] to retain proof of which admission to follow.
    /// An address alone locates whichever record occupies it now.
    pub fn submit(&mut self, documents: &str) -> Submission {
        self.submit_documents(documents, None, None)
    }

    /// Name the configuration the caller edited and the proposal that
    /// led to the change, independently. Preserve the original bytes.
    pub fn submit_documents(
        &mut self,
        documents: &str,
        edit: Option<Edit<'_>>,
        memory: Option<&str>,
    ) -> Submission {
        self.direct(config_api::ApplyRequest {
            documents: documents.to_owned(),
            parent: edit.as_ref().map(|original| crate::parent(original.base)),
            parent_namespace: edit.and_then(|original| original.namespace.map(str::to_owned)),
            memory: memory.map(str::to_owned),
            ..Default::default()
        })
    }

    fn direct(&mut self, request: config_api::ApplyRequest) -> Submission {
        let prepared = self.prepare(request);
        self.dispatch(prepared, decode)
    }

    // The sole invocation of Config.Apply on this connection. Even if
    // preparation needed a read, failure there means zero submissions.
    fn dispatch<A>(
        &self,
        prepared: Result<Prepared>,
        interpret: impl FnOnce(config_api::Applied) -> Result<Decision<A, Vec<Verdict>>>,
    ) -> std::result::Result<Decision<A, Vec<Verdict>>, Failure<Error>> {
        let mut config = self.config.clone();
        submission::submit(prepared, |request| {
            let reply = self.call(async move { config.apply(request).await })?;
            interpret(reply)
        })
    }

    /// Applies config documents, given as text: each is routed to the
    /// plugin that owns its namespace, which validates it. Returns whether
    /// they all became active, and each one's verdict.
    pub fn apply(&mut self, documents: &str) -> Result<(bool, Vec<Verdict>)> {
        report(self.submit(documents))
    }

    /// Apply with a link to a proposal, given as `<type>[/<id>]`.
    /// The caller must be able to read that record.
    pub fn apply_from(&mut self, documents: &str, memory: &str) -> Result<(bool, Vec<Verdict>)> {
        report(self.submit_documents(documents, None, Some(memory)))
    }

    /// [`Client::apply_with_parent`] and [`Client::apply_from`] at once: an
    /// edit of `parent`, the config read for `namespace`, refused if that
    /// changed since, applying the proposal of the agent's memory `memory`.
    pub fn apply_with_parent_from(
        &mut self,
        documents: &str,
        namespace: Option<&str>,
        parent: &str,
        memory: &str,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.submit_documents(
            documents,
            Some(Edit {
                namespace,
                base: parent,
            }),
            Some(memory),
        ))
    }

    /// Like [`Client::apply`], signed: `signature`, ECDSA P-256 over
    /// `documents` exactly as given, in DER, by the key of `signer`, a
    /// certificate in PEM the node's config CA issued. A node whose anchors
    /// name a config CA takes no config without it, and a signed apply
    /// names its parent ([`Client::apply_with_parent`]) but for kinds
    /// whose owner marks them permanent, such as revocations.
    pub fn apply_signed(
        &mut self,
        documents: &str,
        signature: &[u8],
        signer: &str,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.direct(config_api::ApplyRequest {
            documents: documents.to_owned(),
            signature: Some(signature.to_vec()),
            signer: Some(signer.to_owned()),
            ..Default::default()
        }))
    }

    /// An envelope: its `header` (the `envelope` library's form), signed by
    /// `signer`, a certificate the node's config CA issued, and `content`,
    /// the text the header names by its SHA-256. The node checks the
    /// signature and the signer's permissions as on any apply, and that
    /// the serial follows the one it holds.
    pub fn apply_envelope(
        &mut self,
        header: &str,
        content: &str,
        signature: &[u8],
        signer: &str,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.direct(config_api::ApplyRequest {
            documents: content.to_owned(),
            signature: Some(signature.to_vec()),
            signer: Some(signer.to_owned()),
            envelope: Some(header.to_owned()),
            ..Default::default()
        }))
    }

    /// Like [`Client::apply`], for documents edited from `parent`, the
    /// config [`Client::config`] gave for `namespace`: refused, and nothing
    /// changes, if the applied config is no longer `parent`, so an edit
    /// never replaces a change made since it was read. A client that signs
    /// (`sign_as`) signs the parent with the documents.
    pub fn apply_with_parent(
        &mut self,
        documents: &str,
        namespace: Option<&str>,
        parent: &str,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.submit_documents(
            documents,
            Some(Edit {
                namespace,
                base: parent,
            }),
            None,
        ))
    }

    /// One apply as it was kept: its parent already hashed
    /// (`store::parent`), and its signature, over what [`crate::signed`]
    /// makes of them, with its signer's certificate; as a replay of a
    /// captured apply sends it.
    pub fn apply_kept(
        &mut self,
        documents: &str,
        namespace: Option<&str>,
        parent: Option<&str>,
        signed: Option<(&[u8], &str)>,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.direct(config_api::ApplyRequest {
            documents: documents.to_owned(),
            parent: parent.map(str::to_owned),
            parent_namespace: namespace.map(str::to_owned),
            signature: signed.map(|(signature, _)| signature.to_vec()),
            signer: signed.map(|(_, signer)| signer.to_owned()),
            ..Default::default()
        }))
    }

    /// Puts back the config kept across a reboot, in one step: `kept`,
    /// each apply as it was kept, in order, with its parent already hashed
    /// (`store::parent`) and its signature, over what [`crate::signed`]
    /// makes of them, with its signer's certificate. The intake checks each
    /// signature on its own, merges them, and owners judge the config they
    /// make together. Config's alone, at boot.
    pub fn restore_config(&mut self, kept: &[Kept]) -> Result<(bool, Vec<Verdict>)> {
        let request = config_api::KeptApplies {
            applies: kept
                .iter()
                .map(|apply| config_api::ApplyRequest {
                    documents: apply.documents.clone(),
                    parent: apply.parent.clone(),
                    parent_namespace: apply.namespace.clone(),
                    signature: apply.signature.clone(),
                    signer: apply.certificate.clone(),
                    memory: None,
                    envelope: apply.envelope.clone(),
                })
                .collect(),
        };
        // Restore can install a valid remainder while reporting rejected
        // entries. It has its own RPC and never passes for an atomic edit.
        let mut config = self.config.clone();
        let applied = submission::submit(Ok(request), |prepared| {
            let reply = self.call(async move { config.restore(prepared).await })?;
            Ok(if reply.committed {
                Decision::Accepted(verdicts(reply))
            } else {
                Decision::Refused(verdicts(reply))
            })
        });
        report(applied)
    }

    /// Signs every apply this client makes from now on as `credentials`,
    /// whose key is ECDSA P-256 and whose certificate the node's config CA
    /// issued, as ouro's signers are.
    pub fn sign_as(&mut self, credentials: &pki::Credentials) -> Result<()> {
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        let der = release::der(&credentials.key)
            .ok_or_else(|| Error::Io(std::io::Error::other("the signer's key is malformed")))?;
        let key = rustls::crypto::aws_lc_rs::sign::any_ecdsa_type(&PrivateKeyDer::Pkcs8(
            PrivatePkcs8KeyDer::from(der),
        ))
        .map_err(|err| Error::Io(std::io::Error::other(format!("the signer's key: {err}"))))?;
        let signer = key
            .choose_scheme(&[rustls::SignatureScheme::ECDSA_NISTP256_SHA256])
            .ok_or_else(|| {
                Error::Io(std::io::Error::other("the signer's key isn't ECDSA P-256"))
            })?;
        self.sign_with(
            move |documents| signer.sign(documents).unwrap_or_default(),
            &credentials.certificate,
        );
        Ok(())
    }

    /// Signs every apply this client makes from now on, unless one is
    /// signed already: `sign` gives the signature over the documents, by the
    /// key of `certificate`, in PEM.
    pub fn sign_with(
        &mut self,
        sign: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static,
        certificate: &str,
    ) {
        self.signer = Some((Box::new(sign), certificate.to_owned()));
    }

    /// Applies `documents`, an intent, for someone, as a delegate
    /// (`delegate=yes`) may: judged by the requester and permissions that
    /// `on_behalf` recorded (apid's grant for a call, the intake's in an
    /// ask), or for the node, the delegate's own declared ones; the intent
    /// records who asked, through this program. Config can't be applied
    /// this way.
    pub fn apply_for(
        &mut self,
        documents: &str,
        on_behalf: &crate::server::OnBehalf,
    ) -> Result<(bool, Vec<Verdict>)> {
        report(self.submit_for(documents, on_behalf))
    }

    /// A delegate presents the original requester's evidence. Keep this
    /// separate from direct edits so a signer's credentials, parent and
    /// permission metadata cannot cross from one form into the other.
    pub fn submit_for(
        &mut self,
        documents: &str,
        on_behalf: &crate::server::OnBehalf,
    ) -> Submission {
        let prepared = self.delegated(documents, on_behalf);
        self.dispatch(prepared, decode)
    }

    fn delegated(&self, documents: &str, on_behalf: &crate::server::OnBehalf) -> Result<Prepared> {
        let text = |value: String| {
            value
                .parse::<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>()
                .map_err(|_| Error::Io(io::Error::other("a grant or intent isn't text")))
        };
        let mut request = tonic::Request::new(config_api::ApplyRequest {
            documents: documents.to_owned(),
            ..Default::default()
        });
        request
            .metadata_mut()
            .insert(crate::server::ON_BEHALF, text(on_behalf.text())?);
        // As the agent it reads as, if any: held to its lines too.
        if let Some(agent) = self.agent() {
            request
                .metadata_mut()
                .insert(crate::server::AGENT, text(agent)?);
        }
        Ok(request)
    }

    /// Whether the node runs a release from before applies named their
    /// parent by its hash and signed it: one without the store's `Types`
    /// call, which came after. Asked once.
    fn older_release(&mut self) -> bool {
        if let Some(older) = self.older {
            return older;
        }
        let older = matches!(
            self.types(Some("")),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::Unsupported
        );
        self.older = Some(older);
        older
    }

    fn prepare(&mut self, mut request: config_api::ApplyRequest) -> Result<Prepared> {
        // A node a release behind reads `parent` as the config text an edit
        // was made from, and checks a signature over the documents alone:
        // it gets the apply in that form, so it still takes one.
        if request.signature.is_none() && self.signer.is_some() && self.older_release() {
            if request.parent.is_some() || request.parent_namespace.is_some() {
                let config = self.config(request.parent_namespace.as_deref())?;
                request.parent = Some(legacy_parent(request.parent.as_deref(), config)?);
            }
            if let Some((sign, certificate)) = &self.signer {
                request.signature = Some(sign(request.documents.as_bytes()));
                request.signer = Some(certificate.clone());
            }
        }
        if request.signature.is_none() && self.signer.is_some() {
            // A signed apply names its parent, inside what's signed, so it
            // can't be replayed onto a later config: the config as it reads
            // now, when the caller read none.
            // The namespace is the unit an edit is made against: the
            // documents' own, or all config when they span several.
            if request.parent.is_none() {
                if request.parent_namespace.is_none() {
                    request.parent_namespace = only_namespace(&request.documents);
                }
                let config = self.config(request.parent_namespace.as_deref())?;
                request.parent = Some(crate::parent(&config));
            }
            if let Some((sign, certificate)) = &self.signer {
                let signed = crate::signed(
                    request.parent.as_deref(),
                    request.parent_namespace.as_deref(),
                    &request.documents,
                );
                request.signature = Some(sign(signed.as_bytes()));
                request.signer = Some(certificate.clone());
            }
        }
        let mut request = tonic::Request::new(request);
        if let Some(permissions) = &self.permissions {
            let value = permissions
                .parse()
                .map_err(|_| Error::Io(io::Error::other("a permission isn't text")))?;
            request
                .metadata_mut()
                .insert(crate::server::PERMISSIONS, value);
        }
        Ok(request)
    }
}
