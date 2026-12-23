// SPDX-License-Identifier: MPL-2.0

//! The mark, drawn dim in the top right of a console's body as a
//! watermark: only where every line beside it leaves it room, so it never
//! covers what the console shows, and not at all on a narrow window.

use screen::{Line, Style};

/// The mark, a line a row: the distribution's name, as the build gives it
/// (`DISTRIBUTION`), in capitals.
pub fn mark() -> String {
    env!("DISTRIBUTION").to_uppercase()
}

/// The narrowest window that shows it.
const NARROWEST: usize = 100;

/// Columns kept clear between what a line shows and the mark.
const GAP: usize = 2;

/// `art` drawn over `body`, the lines between a console's top and foot,
/// in a window `columns` wide: right-aligned with a column spare, on the
/// body's first rows, and only when the window is wide enough and every
/// one of those rows ends, unlit, at least `GAP` columns before it.
pub fn watermark(body: &mut [Line], columns: usize, art: &str) {
    let rows: Vec<&str> = art.lines().collect();
    let width = rows
        .iter()
        .map(|row| row.chars().count())
        .max()
        .unwrap_or(0);
    if width == 0 || columns < NARROWEST || rows.len() > body.len() {
        return;
    }
    let start = columns.saturating_sub(width + 1);
    let fits = body[..rows.len()]
        .iter()
        .all(|line| !line.has_selection() && line.text().trim_end().chars().count() + GAP <= start);
    if !fits {
        return;
    }
    for (line, row) in body.iter_mut().zip(rows) {
        let used = line.text().chars().count();
        let trimmed = line.text().trim_end().chars().count();
        if used > trimmed {
            // Spaces past what the line shows go: the mark takes their place.
            *line = line.cut(trimmed);
        }
        line.push(Style::Plain, &" ".repeat(start - trimmed));
        line.push(Style::Dim, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ART: &str = "/\\\n||\n\\/";

    fn shown(body: &[Line]) -> Vec<String> {
        body.iter().map(Line::text).collect()
    }

    #[test]
    fn the_mark_sits_top_right_beside_short_lines() {
        let mut body = vec![
            Line::new("name  node0"),
            Line::new(""),
            Line::new("ready"),
            Line::new("more"),
        ];
        watermark(&mut body, 120, ART);
        let text = shown(&body);
        assert!(text[0].starts_with("name  node0 "));
        assert_eq!(text[0].chars().count(), 119);
        assert!(text[0].ends_with("/\\"));
        assert!(text[2].ends_with("\\/"));
        assert_eq!(text[3], "more");
    }

    #[test]
    fn the_mark_is_one_dim_line_at_the_right() {
        let mut body = vec![Line::new("node0  ready"), Line::new("more")];
        watermark(&mut body, 120, &mark());
        assert_eq!(body[0].text().chars().count(), 119);
        assert!(body[0].text().ends_with(&mark()));
        assert_eq!(body[1].text(), "more");
    }

    #[test]
    fn the_mark_never_covers_a_line_or_shows_on_a_narrow_window() {
        let long = "x".repeat(116);
        let mut body = vec![Line::new("a"), Line::new(long.as_str()), Line::new("b")];
        watermark(&mut body, 120, ART);
        assert_eq!(shown(&body), ["a", long.as_str(), "b"]);
        let mut body = vec![Line::new("a"), Line::new("b"), Line::new("c")];
        watermark(&mut body, 80, ART);
        assert_eq!(shown(&body), ["a", "b", "c"]);
        let mut body = vec![Line::lit("a"), Line::new("b"), Line::new("c")];
        watermark(&mut body, 120, ART);
        assert_eq!(shown(&body), ["a", "b", "c"]);
        let mut body = vec![Line::new("a")];
        watermark(&mut body, 120, ART);
        assert_eq!(shown(&body), ["a"]);
    }
}
