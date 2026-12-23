// SPDX-License-Identifier: MPL-2.0

//! Submit one action with authenticated requester details. A running answer
//! acknowledges the request. The resulting receipt follows this admission
//! even if another connection later finds different work at the same address.
use super::*;
use protocol::request::Reply;

impl Intake {
    pub(super) fn ask(
        &self,
        number: u64,
        document: &Document,
        application: Application,
        submission: Option<(&str, Option<&Base>)>,
    ) -> (bool, Vec<Verdict>, Option<Reservation>) {
        let caller = application.caller();
        let r#type = document.r#type();
        let verdict = |rejection: Option<String>| {
            vec![Verdict {
                document: document.id(),
                rejection,
            }]
        };
        if let Some(permissions) = &caller.permissions
            && !pki::may(permissions, 'x', &r#type, pki::Class::Intent)
        {
            store::audit::refused(&self.store, &caller.requester, &r#type, 'x', permissions);
            return (
                false,
                verdict(Some(unpermitted(permissions, document, 'x'))),
                None,
            );
        }
        // In order of asking: the time, then the apply.
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        // A direct request needs space for its receipt in both the
        // verdict and the intent field. An envelope has its own history.
        if let Some((body, base)) = submission {
            let preview = Preview {
                caller,
                signer: None,
                base,
                body,
            };
            if let Err(why) = preview.request(&self.store, &r#type, since, number) {
                return (false, verdict(Some(why.to_owned())), None);
            }
        }
        let kind = store::Collection::new(&document.namespace, &r#type);
        let predicate = crate::handoff::quiesces(&kind);
        let receipt =
            match application.reserve_for(&kind, since, number, document.spec.clone(), predicate) {
                Ok(receipt) => receipt,
                Err(err) => {
                    return (
                        false,
                        verdict(Some(format!("asking for {type} failed: {err}"))),
                        None,
                    );
                }
            };
        let deadline = Instant::now() + self.timeout;
        loop {
            match self.store.response_to(&receipt) {
                Ok(Some((Reply::Failed, record))) => {
                    let read = store::Read::of(&record.spec);
                    let why = read.get("reason").unwrap_or("its owner refused it");
                    return (false, verdict(Some(why.to_owned())), None);
                }
                Ok(Some((Reply::Running | Reply::Acknowledged | Reply::Done, _))) => {
                    return (
                        true,
                        vec![Verdict {
                            document: receipt.request().to_string(),
                            rejection: None,
                        }],
                        Some(receipt),
                    );
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
                Ok(None) | Err(_) => {
                    self.store.withdraw(&receipt);
                    return (
                        false,
                        verdict(Some("its owner gave no answer in time".to_owned())),
                        None,
                    );
                }
            }
        }
    }
}
