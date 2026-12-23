// SPDX-License-Identifier: MPL-2.0

//! One declaration binds each source to its count and its rate. Linux
//! supplies the position in rtnl_link_stats64. The Foundation supplies
//! the unit. Neither decides which values may leave the node.

use super::{FACT, Marks, SHAREABLE, SHOWN, YES, field};
use config::foundation::{INTERRUPTS, PACKETS};
use config::schema::{Mark, Observed, Shape};

pub(crate) enum Source {
    /// Zero-based index of a native-endian u64 in rtnl_link_stats64.
    Statistic(usize),
    Interrupts,
}

pub(crate) struct Counter {
    pub source: Source,
    pub name: &'static str,
    pub rate: &'static str,
}

/// Keep the ABI selector, both published fields and the export policy
/// next to one another. A derived rate receives no automatic export grant.
macro_rules! link {
    (facts [$($fact:expr,)*]
     marks [$($mark:expr,)*]
     counters [$($name:literal, $source:expr, $unit:expr, $help:literal, $sharing:expr;)+]) => {
        pub(crate) const COUNTERS: &[Counter] = &[
            $(Counter { source: $source, name: $name, rate: concat!($name, "_per_second") },)+
        ];

        pub const LINK: &[Observed] = &[
            $($fact,)*
            $(
                Observed::counter($name, $unit, $help),
                Observed::rate(concat!($name, "_per_second"), $name,
                    concat!($help, " per second, rounded to the nearest whole number over the last sample interval")),
            )+
        ];

        pub const LINK_MARKS: Marks = &[
            $($mark,)*
            $(($name, SHAREABLE, $sharing),)+
        ];
    }
}

use Source::{Interrupts, Statistic};

link! {
    facts [
        field(
            "carrier",
            Shape::Integer { min: 0, max: 1 },
            FACT,
            "1 while the link has a signal, such as a cable plugged in",
        ),
        field(
            "index",
            Shape::Integer {
                min: 1,
                max: i32::MAX as i64,
            },
            FACT,
            "the kernel's number for the link",
        ),
        field("mac", Shape::Text, FACT, "its hardware address"),
        field(
            "mtu",
            // The kernel's own range: an unsigned 32-bit number; loopback's
            // is 65536.
            Shape::Integer {
                min: 0,
                max: u32::MAX as i64,
            },
            FACT,
            "the largest packet it sends, in bytes",
        ),
        field("name", Shape::Text, FACT, "its name, such as eth0"),
        field("up", Shape::Bool, FACT, "whether it is up"),
        field(
            "speed",
            Shape::Integer {
                min: 1,
                max: u32::MAX as i64,
            },
            FACT,
            "the speed it runs at, in Mb/s, as its driver reports it; left out when the kernel doesn't know, as for a virtual link or one with no signal",
        ),
    ]
    marks [
        ("carrier", SHAREABLE, YES),
        ("index", SHAREABLE, YES),
        ("mac", SHAREABLE, "stand-in mac"),
        ("mtu", SHAREABLE, YES),
        ("name", SHAREABLE, "stand-in link"),
        ("up", SHAREABLE, YES),
        ("speed", SHAREABLE, YES),
        // How a console shows a link: a row of its table.
        ("up", SHOWN, YES),
        ("up", Mark::Good, "true"),
        ("up", Mark::Bad, "false"),
        ("carrier", SHOWN, YES),
        ("speed", SHOWN, YES),
        ("mtu", SHOWN, YES),
        ("mac", SHOWN, YES),
    ]
    counters [
        "rx_packets", Statistic(0), PACKETS, "packets received", YES;
        "tx_packets", Statistic(1), PACKETS, "packets sent", YES;
        "rx_missed_errors", Statistic(15), PACKETS, "packets the device missed for want of a free receive buffer", YES;
        "rx_fifo_errors", Statistic(14), PACKETS, "packets lost to the device's receive FIFO overflowing", YES;
        "rx_over_errors", Statistic(11), PACKETS, "packets lost to the device's receive ring overflowing", YES;
        "rx_dropped", Statistic(6), PACKETS, "packets received but dropped by the kernel, such as for want of memory", YES;
        "interrupts", Interrupts, INTERRUPTS, "interrupts summed across CPUs for lines named for this link", YES;
    ]
}
