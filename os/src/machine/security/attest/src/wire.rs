// SPDX-License-Identifier: MPL-2.0

//! The evidence and its verdict as the store's API carries them: its
//! `trust.v1` and `node.v1` messages, to and from this library's own
//! [`Evidence`](crate::Evidence) and [`Verified`](crate::Verified). The
//! store carries them and never reads them, so the conversion is here,
//! beside what checks them.

impl From<store::api::trust::Evidence> for crate::Evidence {
    fn from(evidence: store::api::trust::Evidence) -> Self {
        let key = evidence.key.clone();
        crate::Evidence {
            quote: tpm::Quote {
                attest: evidence.attest,
                r: evidence.r,
                s: evidence.s,
                key: evidence.key,
            },
            firmware_log: evidence.firmware_log,
            ima_log: evidence.ima_log,
            history: evidence.history.map(|c| tpm::Quote {
                attest: c.attest,
                r: c.r,
                s: c.s,
                key: key.clone(),
            }),
            checkpoint: evidence.checkpoint.map(|c| tpm::Quote {
                attest: c.attest,
                r: c.r,
                s: c.s,
                key: key.clone(),
            }),
            shown: evidence
                .shown
                .and_then(|text| release::Shown::decode(&String::from_utf8_lossy(&text)).ok()),
        }
    }
}

impl From<crate::Evidence> for store::api::trust::Evidence {
    fn from(evidence: crate::Evidence) -> Self {
        store::api::trust::Evidence {
            attest: evidence.quote.attest,
            r: evidence.quote.r,
            s: evidence.quote.s,
            key: evidence.quote.key,
            firmware_log: evidence.firmware_log,
            ima_log: evidence.ima_log,
            history: evidence.history.map(|c| store::api::trust::Certificate {
                attest: c.attest,
                r: c.r,
                s: c.s,
            }),
            checkpoint: evidence.checkpoint.map(|c| store::api::trust::Certificate {
                attest: c.attest,
                r: c.r,
                s: c.s,
            }),
            shown: evidence.shown.map(|shown| shown.encode().into_bytes()),
        }
    }
}

impl From<crate::Verified> for store::api::trust::Verified {
    fn from(verified: crate::Verified) -> Self {
        store::api::trust::Verified {
            key: verified.key,
            image: verified.image.map(Vec::from),
            recovered: verified.recovered,
            locked: verified.locked,
            history: verified.history.map(Vec::from),
            checkpoint: verified.checkpoint.map(Vec::from),
            release: verified.release.clone().and_then(Result::ok),
            unvouched: verified.release.and_then(Result::err),
        }
    }
}

impl From<store::api::trust::Verified> for crate::Verified {
    fn from(verified: store::api::trust::Verified) -> Self {
        let digest = |bytes: Option<Vec<u8>>| bytes.and_then(|b| b.try_into().ok());
        crate::Verified {
            key: verified.key,
            image: digest(verified.image),
            recovered: verified.recovered,
            locked: verified.locked,
            programs: Vec::new(),
            history: digest(verified.history),
            checkpoint: digest(verified.checkpoint),
            release: match (verified.release, verified.unvouched) {
                (Some(name), _) => Some(Ok(name)),
                (None, Some(why)) => Some(Err(why)),
                (None, None) => None,
            },
        }
    }
}

impl From<store::api::node::Attestation> for crate::Evidence {
    fn from(answer: store::api::node::Attestation) -> Self {
        let key = answer.key.clone();
        crate::Evidence {
            quote: tpm::Quote {
                attest: answer.attest,
                r: answer.r,
                s: answer.s,
                key: answer.key,
            },
            firmware_log: answer.firmware_log,
            ima_log: answer.ima_log,
            history: match (answer.history_attest, answer.history_r, answer.history_s) {
                (Some(attest), Some(r), Some(s)) => Some(tpm::Quote {
                    attest,
                    r,
                    s,
                    key: key.clone(),
                }),
                _ => None,
            },
            checkpoint: match (
                answer.checkpoint_attest,
                answer.checkpoint_r,
                answer.checkpoint_s,
            ) {
                (Some(attest), Some(r), Some(s)) => Some(tpm::Quote {
                    attest,
                    r,
                    s,
                    key: key.clone(),
                }),
                _ => None,
            },
            shown: answer
                .shown
                .and_then(|text| release::Shown::decode(&String::from_utf8_lossy(&text)).ok()),
        }
    }
}
