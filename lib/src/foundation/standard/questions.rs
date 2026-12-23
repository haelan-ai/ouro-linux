// SPDX-License-Identifier: MPL-2.0

//! A question guides interpretation. Answering one question never supplies
//! the answer to another, even when both answers concern the same record.
use super::super::Category::{Question, View};
use super::facets::{ACTION, CHECK, CONFIGURATION, STATE, TELEMETRY};
use super::rules::{GRANT, INTAKE, TRACE};

crate::library! { pub QUESTIONS in "foundation" {
    ADMISSION: "admission", 1, View, "Which proposal was accepted or refused, and why?", [INTAKE.key];
    DELEGATION: "delegation", 1, View, "Who acted for whom and with which grant?", [GRANT.key];
    AUDIT: "audit", 1, View, "Which changes and refusals followed a cause?", [TRACE.key];
    EVIDENCE: "evidence", 1, View, "Which observations support a finding?", [TRACE.key];
    ACTUAL: "actual", 1, Question, "What is? Consider observations and their sources.", [EVIDENCE.key, STATE.key, TELEMETRY.key];
    POSSIBLE: "possible", 1, Question, "What could be? Consider proposals and experiments.", [CHECK.key, ACTION.key];
    PURPOSE: "purpose", 1, Question, "What ought to be? People choose and evaluate objectives.", [CONFIGURATION.key];
    PERMITTED: "permitted", 1, Question, "What may be done? Check the applicable authority.", [ADMISSION.key, DELEGATION.key];
}}
