// SPDX-License-Identifier: MPL-2.0

//! Text mutations, for fuzzing parsers: each takes a text that parses and
//! breaks it a little, where parsers tend to go wrong: indentation, the
//! characters YAML gives meaning to, expressions half written, lines out of
//! place, the end cut off.

use crate::rng::Rng;

/// Pieces YAML and expressions give meaning to.
const TOKENS: &[&str] = &[
    ":",
    ": ",
    " ",
    "  ",
    "\t",
    "\n",
    "\r\n",
    "- ",
    "-",
    "---\n",
    "...\n",
    "#",
    " #",
    "\"",
    "'",
    "\\",
    "|",
    "|\n",
    ">",
    "${",
    "}",
    "$${",
    "${a/b#c}",
    "${x.Y.v1.state/a#b}",
    "&a",
    "*a",
    "!!str",
    "[",
    "]",
    "{",
    "}",
    "?",
    ",",
    "%",
    "@",
    "`",
    "é",
    "\u{feff}",
    "\u{0}",
    "name: ",
    "spec:\n",
    "api:\n",
    "  - ",
    "key:\n",
    "\n  ",
    "\n    ",
];

/// `text` with one to four mutations.
pub fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for _ in 0..=rng.below(4) {
        let at = rng.below(chars.len() + 1);
        match rng.below(7) {
            // Insert a token.
            0 | 1 => {
                let token: Vec<char> = rng.pick(TOKENS).chars().collect();
                chars.splice(at..at, token);
            }
            // Delete a run.
            2 => {
                let end = (at + 1 + rng.below(8)).min(chars.len());
                if at < end {
                    chars.drain(at..end);
                }
            }
            // Repeat a run.
            3 => {
                let end = (at + 1 + rng.below(16)).min(chars.len());
                let run: Vec<char> = chars.get(at..end).unwrap_or_default().to_vec();
                chars.splice(at..at, run);
            }
            // Indent or dedent a line.
            4 => {
                let start = chars[..at]
                    .iter()
                    .rposition(|&c| c == '\n')
                    .map_or(0, |n| n + 1);
                if rng.one_in(2) {
                    chars.insert(start, ' ');
                } else if chars.get(start) == Some(&' ') {
                    chars.remove(start);
                }
            }
            // Swap two lines.
            5 => {
                let text: String = chars.iter().collect();
                let mut lines: Vec<&str> = text.split('\n').collect();
                let (a, b) = (rng.below(lines.len()), rng.below(lines.len()));
                lines.swap(a, b);
                chars = lines.join("\n").chars().collect();
            }
            // Cut the end off.
            _ => chars.truncate(at),
        }
    }
    chars.into_iter().collect()
}
