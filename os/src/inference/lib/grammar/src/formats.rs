// SPDX-License-Identifier: MPL-2.0

//! The formats a schema read from what a node publishes names, which can't
//! carry its checks: whether text could still become a value of one, so a
//! model writing one can't wander into text that will never pass (a
//! matcher only learns a format refuses a value at the closing quote, and
//! a model that can't close its text writes on until it runs out of room),
//! and whether it's a whole one. A schema from a `Shape` carries its own
//! (`Check::prefix` and `Check::check`); each format config's kinds use is
//! here by its name, through `config::schema::begins`, and one that isn't
//! is checked only at its end.

/// Whether `text` could begin a value of `format`, or `None` if the format
/// isn't one known here.
pub fn could_begin(format: &str, text: &str) -> Option<bool> {
    use config::schema::begins;
    Some(match format {
        "ipv4" => begins::ipv4(text),
        "ipv4-prefix" => begins::ipv4_prefix(text),
        "default-or-ipv4-prefix" => begins::default_or_ipv4_prefix(text),
        "ipv4-or-domain" => begins::ipv4_or_domain(text),
        "hostname" => begins::label(text),
        "domain" => begins::domain(text),
        "sha256" => begins::hex(text, 64),
        "placement" => begins::one_of(text, &["cpu", "gpu"]),
        "duration" => (config::duration::DURATION.prefix)(text),
        "url" => {
            let scheme = ["http://", "https://"];
            !text.contains(char::is_whitespace)
                && scheme
                    .iter()
                    .any(|s| s.starts_with(text) || text.starts_with(s))
        }
        _ => return None,
    })
}

/// Whether `text` is a whole value of `format`, or `None` if the format
/// isn't one known here: for schemas read from what a node publishes,
/// which name their formats but can't carry their checks.
pub fn is_whole(format: &str, text: &str) -> Option<bool> {
    let ipv4 = |text: &str| text.parse::<std::net::Ipv4Addr>().is_ok();
    let prefix = |text: &str| {
        text.split_once('/').is_some_and(|(address, length)| {
            ipv4(address) && !length.is_empty() && length.parse::<u8>().is_ok_and(|n| n <= 32)
        })
    };
    let label = |text: &str| config::schema::label(text).is_ok();
    let domain = |text: &str| config::schema::domain(text).is_ok();
    Some(match format {
        "ipv4" => ipv4(text),
        "ipv4-prefix" => prefix(text),
        "default-or-ipv4-prefix" => text == "default" || prefix(text),
        "ipv4-or-domain" => ipv4(text) || domain(text),
        "hostname" => label(text),
        "domain" => domain(text),
        "sha256" => text.len() == 64 && could_begin("sha256", text) == Some(true),
        "placement" => text == "cpu" || text == "gpu",
        "duration" => config::duration::seconds(text).is_some(),
        "url" => {
            could_begin("url", text) == Some(true)
                && ["http://", "https://"]
                    .iter()
                    .any(|s| text.strip_prefix(s).is_some_and(|rest| !rest.is_empty()))
        }
        _ => return None,
    })
}
