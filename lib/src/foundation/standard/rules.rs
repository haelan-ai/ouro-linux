// SPDX-License-Identifier: MPL-2.0

//! The records describe the laws. The interpreter enforces them independently.
use super::super::Category::Rule;

crate::library! { pub RULES in "foundation" {
    DESCRIBE: "description", 1, Rule("Check every record against an admitted schema."), "Each part describes itself.", [];
    GRANT: "grant", 1, Rule("Check the exact grant at every step of a delegation."), "Each part holds only what it was given.", [DESCRIBE.key];
    INTAKE: "intake", 1, Rule("Only admission can issue a change for the Engine to consume."), "There is one way in.", [GRANT.key];
    RECORD: "record", 1, Rule("Represent systems, definitions, decisions and outcomes as data."), "Everything is a record.", [INTAKE.key];
    MEASURE: "measured", 1, Rule("Compare the supplied image to the host's expected digest before bootstrap."), "What runs is measured.", [RECORD.key];
    TRACE: "trace", 1, Rule("Keep the credential chain, proposal and decision in order."), "Everything is traceable.", [MEASURE.key];
}}
