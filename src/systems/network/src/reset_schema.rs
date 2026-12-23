// SPDX-License-Identifier: MPL-2.0

//! The reset request and its answer, shared with readers on the host.
use config::schema::{Described, Field, Nature, Observed, Shape};
use std::time::Duration;

config::foundation::kind! { "network.Reset.v1" { action => pub RESET, result => pub RESET_RESULT } }
/// How long the store keeps one.
pub const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// A reset's fields, published with its class.
pub static SHAPE: Shape = Shape::Map(&[Field {
    name: "link",
    shape: Shape::Text,
    required: true,
    description: "the link to reset, such as eth0",
}]);
/// What a reset does, in a line.
pub const DESCRIPTION: &str = "takes a link down and brings it up again, so its driver starts the device's hardware again, then waits for its carrier; what it saw, the link's counters before among it, is in network.Reset.v1.result";

/// A reset's answer, `network.Reset.v1.result/<id>`, and each field it may
/// hold.
pub const RESET_STATE: Described = Described::new_answer(
    RESET_RESULT,
    "what taking a link down and up again did: its counters before, and whether and how soon its signal came back",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while the link goes down and up, then done with what it saw, or failed",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "carrier",
            shape: Shape::Integer { min: 0, max: 1 },
            nature: Nature::Fact,
            description: "1 if the link's signal came back after the reset, 0 if not",
        },
        Observed {
            name: "waited",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "how long the signal took to come back, in milliseconds, or how long it waited",
        },
        Observed {
            name: "before-rx_packets",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets the link had received",
        },
        Observed {
            name: "before-tx_packets",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets the link had sent",
        },
        Observed {
            name: "before-rx_missed_errors",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets the link had missed, its device's buffer full",
        },
        Observed {
            name: "before-rx_fifo_errors",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets lost to its device's receive queue overflowing",
        },
        Observed {
            name: "before-rx_over_errors",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets lost to its device's receive ring overflowing",
        },
        Observed {
            name: "before-rx_dropped",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, packets the kernel had dropped on receiving",
        },
        Observed {
            name: "before-interrupts",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "before the reset, interrupts the link had raised, on every CPU",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
);
