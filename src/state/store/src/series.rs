// SPDX-License-Identifier: MPL-2.0

//! The recent past of measurements: for each state record, each field its
//! type's schema marks `value: measurement` gets a point, the time and the
//! value, each time it changes, kept in memory only and answered at the
//! type's address plus `.series` (`network.Link.v1.state.series/eth0`).
//! Nobody writes a series: the store keeps it from what it saw written.
//!
//! Times count on the steady clock and are turned into wall time only as
//! a series is read, so a clock step, as time sync makes after boot, can't
//! reorder or stretch one. Points are whole seconds: a second change within
//! one second replaces that second's point. How far back and how many
//! points in all are the store program's declaration's (`Bound`), and with
//! no bound nothing is kept. The oldest point goes first when either is
//! passed, whatever field it belongs to, and its value stays as its field's
//! starting value, so every series begins with the value its field had at
//! its start.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::Key;

/// The type a series is read at: a state type's, with this after it.
pub const SUFFIX: &str = ".series";

/// The type a read of `type` is held to: a series's, its state type's; a
/// series's schema, its state type's schema; any other, itself. So reading
/// a series takes the same `r` as reading the state.
pub fn read_as(r#type: &str) -> String {
    match r#type
        .strip_suffix(".schema")
        .and_then(|t| t.strip_suffix(SUFFIX))
    {
        Some(state) => format!("{state}.schema"),
        None => r#type.strip_suffix(SUFFIX).unwrap_or(r#type).to_owned(),
    }
}

/// The longest value kept, in bytes: a measurement is a reading, and one
/// longer than this is not kept.
pub const LONGEST: usize = 64;

/// How far back a series reaches, and the most points kept in all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bound {
    pub window: Duration,
    pub points: usize,
}

/// One field of one record: its key and the field's name.
type Line = Arc<(Key, String)>;

/// A field's value at a moment: a second on the steady clock, and the value
/// from then on, none when it was unset or its record went.
struct Point {
    second: u64,
    line: Line,
    value: Option<String>,
}

/// What a field holds now, and where its line is in the points.
#[derive(Default)]
struct Held {
    /// The value in force: none while unset.
    now: Option<String>,
    /// Its newest point, by sequence number, while it has one.
    newest: Option<u64>,
    /// The value its oldest dropped point set, and when: what held before
    /// its first point kept.
    start: Option<(u64, Option<String>)>,
}

/// Every measurement's recent past.
pub struct Series {
    origin: Instant,
    bound: Option<Bound>,
    points: VecDeque<Point>,
    /// The sequence number of the oldest point kept.
    first: u64,
    held: BTreeMap<Line, Held>,
    /// Whether the bound on points has already dropped one inside the
    /// window, which is said once.
    said: bool,
}

impl Default for Series {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            bound: None,
            points: VecDeque::new(),
            first: 0,
            held: BTreeMap::new(),
            said: false,
        }
    }
}

/// A field's points as read, oldest first: each its time in Unix seconds and
/// its value, none where it was unset or its record went.
pub type Points = Vec<(u64, Option<String>)>;

/// A series as read: its window, and each field's points, oldest first,
/// each its time in Unix seconds and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub window: Duration,
    pub fields: Vec<(String, Points)>,
}

impl Series {
    /// Bounds what is kept; with none set, nothing is.
    pub fn bound(&mut self, bound: Bound) {
        self.bound = Some(bound);
    }

    /// The second `at` falls in, on the steady clock.
    fn second(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.origin).as_secs()
    }

    /// The record at `key` holds `values`, each measurement field's, none
    /// where it's unset; a value too long is left out and changes nothing.
    pub fn record(&mut self, at: Instant, key: &Key, values: &[(String, Option<String>)]) {
        if self.bound.is_none() {
            return;
        }
        let second = self.second(at);
        for (field, value) in values {
            if value.as_ref().is_some_and(|value| value.len() > LONGEST) {
                continue;
            }
            self.point(
                second,
                Arc::new((key.clone(), field.clone())),
                value.clone(),
            );
        }
        self.trim(second);
    }

    /// The record at `key` went: each of its fields gets a last point with
    /// no value, so a reader sees its line end.
    pub fn ended(&mut self, at: Instant, key: &Key) {
        if self.bound.is_none() {
            return;
        }
        let second = self.second(at);
        // Its own record's lines alone, which sort together.
        let lines: Vec<Line> = self
            .held
            .range(Arc::new((key.clone(), String::new()))..)
            .take_while(|(line, _)| line.0 == *key)
            .filter(|(_, held)| held.now.is_some())
            .map(|(line, _)| Arc::clone(line))
            .collect();
        for line in lines {
            self.point(second, line, None);
        }
        self.trim(second);
    }

    fn point(&mut self, second: u64, line: Line, value: Option<String>) {
        // An unset field it never held a line of starts none.
        if value.is_none() && !self.held.contains_key(&line) {
            return;
        }
        let held = self.held.entry(Arc::clone(&line)).or_default();
        if held.now == value {
            return;
        }
        held.now = value.clone();
        // The same second: its point takes the newer value, unless that is
        // what the line held before the point, when there was no change
        // after all and the point goes, so no two points in a row hold one
        // value.
        let (newest, start) = (held.newest, held.start.clone());
        if let Some(newest) = newest
            && let at = (newest - self.first) as usize
            && self
                .points
                .get(at)
                .is_some_and(|point| point.second == second)
        {
            let before = (0..at)
                .rev()
                .find(|&earlier| self.points[earlier].line == line);
            let held_before = match before {
                Some(earlier) => Some(self.points[earlier].value.clone()),
                None => start.map(|(_, value)| value),
            };
            if held_before.as_ref() == Some(&value) {
                self.points.remove(at);
                for other in self.held.values_mut() {
                    if let Some(later) = other.newest.as_mut()
                        && *later > newest
                    {
                        *later -= 1;
                    }
                }
                if let Some(held) = self.held.get_mut(&line) {
                    held.newest = before.map(|earlier| self.first + earlier as u64);
                }
            } else {
                self.points[at].value = value;
            }
            return;
        }
        let held = self.held.entry(Arc::clone(&line)).or_default();
        held.newest = Some(self.first + self.points.len() as u64);
        self.points.push_back(Point {
            second,
            line,
            value,
        });
    }

    /// Drops the oldest points past the window or past the most kept.
    fn trim(&mut self, now: u64) {
        let Some(bound) = self.bound else { return };
        let window = bound.window.as_secs();
        while let Some(oldest) = self.points.front() {
            let old = oldest.second + window < now;
            let over = self.points.len() > bound.points;
            if !old && !over {
                break;
            }
            if !old && !self.said {
                self.said = true;
                eprintln!(
                    "state: the series keep {} points, which hold {}s, not the {window}s asked",
                    bound.points,
                    now - oldest.second
                );
            }
            let point = self.points.pop_front().expect("a front");
            let seq = self.first;
            self.first += 1;
            if let Some(held) = self.held.get_mut(&point.line) {
                held.start = Some((point.second, point.value.clone()));
                // Its last point gone past the window, or its line ended:
                // the field's entry goes too, so churning records leave
                // nothing behind. Pushed out by the bound on points inside
                // the window, it keeps its value as the start.
                if held.newest == Some(seq) {
                    held.newest = None;
                    if point.value.is_none() || old {
                        self.held.remove(&point.line);
                    }
                }
            }
        }
    }

    /// The series of the record at `key`, read at `now` on the steady
    /// clock, `wall` by the wall clock: none with no points and no
    /// `record`, else each field it holds a line of; `record` is whether
    /// the record is there now.
    pub fn read(
        &mut self,
        now: Instant,
        wall: SystemTime,
        key: &Key,
        record: bool,
    ) -> Option<Answer> {
        self.read_where(now, wall, key, record, |_| true)
    }

    /// Filter before building the answer or calculating how much fits.
    /// A value kept under an older schema cannot disclose itself through
    /// the returned fields or shorten the visible time window.
    pub(super) fn read_where(
        &mut self,
        now: Instant,
        wall: SystemTime,
        key: &Key,
        record: bool,
        visible: impl Fn(&str) -> bool,
    ) -> Option<Answer> {
        let bound = self.bound?;
        let now = self.second(now);
        self.trim(now);
        let wall = wall
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let unix = |second: u64| wall.saturating_sub(now.saturating_sub(second));
        let begins = now.saturating_sub(bound.window.as_secs());
        let mut fields: Vec<(String, Points)> = Vec::new();
        for (line, held) in self.held.range(Arc::new((key.clone(), String::new()))..) {
            if line.0 != *key {
                break;
            }
            if !visible(&line.1) {
                continue;
            }
            let mut points = Vec::new();
            if let Some((second, value)) = &held.start {
                points.push((unix((*second).max(begins)), value.clone()));
            }
            fields.push((line.1.clone(), points));
        }
        for point in &self.points {
            if point.line.0 == *key
                && let Some((_, points)) = fields.iter_mut().find(|(name, _)| *name == point.line.1)
            {
                points.push((unix(point.second), point.value.clone()));
            }
        }
        let mut answer = Answer {
            window: bound.window,
            fields,
        };
        // Held to a page, as every record is: past it, the oldest points
        // go, and the window says how far back what's left reaches. Each
        // point's bytes are counted as it's written, so cutting is one pass.
        let mut bytes = answer.to_bytes().len();
        while bytes > crate::PAGE {
            let cost = |(at, value): &(u64, Option<String>)| {
                24 + at.to_string().len() + value.as_ref().map_or(0, |value| 14 + value.len())
            };
            let mut all: Vec<(u64, usize, usize)> = answer
                .fields
                .iter()
                .enumerate()
                .flat_map(|(field, (_, points))| {
                    points
                        .iter()
                        .map(move |point| (point.0, field, cost(point)))
                })
                .collect();
            all.sort_unstable();
            let mut cut = vec![0usize; answer.fields.len()];
            let mut reach = wall;
            for (at, field, size) in all {
                if bytes <= crate::PAGE * 9 / 10 {
                    reach = at;
                    break;
                }
                bytes = bytes.saturating_sub(size);
                cut[field] += 1;
            }
            for (field, (_, points)) in answer.fields.iter_mut().enumerate() {
                points.drain(..cut[field].min(points.len()));
            }
            answer.window = Duration::from_secs(wall.saturating_sub(reach));
            // Counted short, the next pass cuts the rest.
            bytes = answer.to_bytes().len();
        }
        (record || !answer.fields.is_empty()).then_some(answer)
    }

    /// How many points are kept, in all.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Whether none are.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

impl Answer {
    /// As a record's spec: `window`, then `fields`, a list of points for
    /// each field, each its `at` and its `value`, a point with no value
    /// leaving `value` out.
    pub fn to_bytes(&self) -> Vec<u8> {
        use yaml::Value;
        let text = |value: String| Value::Scalar(value);
        let fields = self
            .fields
            .iter()
            .map(|(name, points)| {
                let points = points
                    .iter()
                    .map(|(at, value)| {
                        let mut point = vec![("at".to_owned(), text(at.to_string()))];
                        if let Some(value) = value {
                            point.push(("value".to_owned(), text(value.clone())));
                        }
                        Value::Map(point)
                    })
                    .collect();
                (name.clone(), Value::List(points))
            })
            .collect();
        let answer = Value::Map(vec![
            ("window".to_owned(), text(duration(self.window))),
            ("fields".to_owned(), Value::Map(fields)),
        ]);
        yaml::render(&answer).into_bytes()
    }
}

/// A duration as a declaration gives one: whole hours, minutes or seconds.
pub fn duration(of: Duration) -> String {
    let seconds = of.as_secs();
    match seconds {
        s if s > 0 && s.is_multiple_of(3600) => format!("{}h", s / 3600),
        s if s > 0 && s.is_multiple_of(60) => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// The schema of `type`'s series, from its state's `shape` (the fields as
/// its published schema describes them): `window`, and `fields`, each
/// measurement field a list of points, each with `at` in Unix seconds and
/// `value`, its unit and description the state field's.
pub fn schema(r#type: &str, shape: &yaml::Value) -> String {
    use yaml::Value;
    let text = |value: &str| Value::Scalar(value.to_owned());
    let field = |name: &str, kind: &str, description: &str| {
        vec![
            ("name".to_owned(), text(name)),
            ("type".to_owned(), text(kind)),
            ("description".to_owned(), text(description)),
        ]
    };
    let state = r#type.strip_suffix(SUFFIX).unwrap_or(r#type);
    let mut lines = Vec::new();
    for measured in crate::described::series(shape) {
        let mut value = field(
            "value",
            "text",
            measured
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("its value"),
        );
        if let Some(unit) = measured.get("unit").and_then(Value::as_str) {
            value.push(("unit".to_owned(), text(unit)));
        }
        let mut at = field("at", "integer", "when the field took this value");
        at.push(("unit".to_owned(), text("unix-seconds")));
        let name = measured
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mut line = field(
            name,
            "list",
            "its points, oldest first: the first is the value it held as the window began; a point with no value is where it was unset or its record went",
        );
        line.push((
            "items".to_owned(),
            Value::Map(vec![
                ("type".to_owned(), text("map")),
                (
                    "fields".to_owned(),
                    Value::List(vec![Value::Map(at), Value::Map(value)]),
                ),
            ]),
        ));
        lines.push(Value::Map(line));
    }
    let mut fields = field(
        "fields",
        "map",
        "each measurement field's points, by its name",
    );
    fields.push(("fields".to_owned(), Value::List(lines)));
    let schema = Value::Map(vec![
        ("class".to_owned(), text("state")),
        (
            "description".to_owned(),
            text(&format!(
                "the recent past of {state}'s measurements, which the store keeps in memory from what it saw written, gone at a reboot"
            )),
        ),
        ("type".to_owned(), text("map")),
        (
            "fields".to_owned(),
            Value::List(vec![
                Value::Map(field("window", "text", "how far back the series reaches")),
                Value::Map(fields),
            ]),
        ),
    ]);
    yaml::render(&schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> Key {
        Key::new("network", "network.Link.v1.state", "eth0")
    }

    fn values(rx: Option<&str>) -> Vec<(String, Option<String>)> {
        vec![("rx".to_owned(), rx.map(str::to_owned))]
    }

    fn kept(window: u64, points: usize) -> (Series, Instant) {
        let mut series = Series::default();
        series.bound(Bound {
            window: Duration::from_secs(window),
            points,
        });
        let origin = series.origin;
        (series, origin)
    }

    fn at(origin: Instant, second: u64) -> Instant {
        origin + Duration::from_secs(second)
    }

    /// The points of `field`, as read at second `now` with the wall clock
    /// at `wall` then.
    fn read(series: &mut Series, origin: Instant, now: u64, wall: u64) -> Option<Answer> {
        series.read(
            at(origin, now),
            UNIX_EPOCH + Duration::from_secs(wall),
            &link(),
            false,
        )
    }

    fn points(answer: &Answer) -> Vec<(u64, Option<&str>)> {
        answer.fields[0]
            .1
            .iter()
            .map(|(at, value)| (*at, value.as_deref()))
            .collect()
    }

    #[test]
    fn a_series_is_read_with_its_state_types_permission() {
        assert_eq!(
            read_as("network.Link.v1.state.series"),
            "network.Link.v1.state"
        );
        assert_eq!(
            read_as("network.Link.v1.state.series.schema"),
            "network.Link.v1.state.schema"
        );
        assert_eq!(read_as("network.Link.v1.state"), "network.Link.v1.state");
        let granted = ["r:network.Link".to_owned()];
        let state = pki::Class::State;
        assert!(pki::may(
            &granted,
            'r',
            &read_as("network.Link.v1.state.series"),
            state
        ));
        assert!(!pki::may(
            &granted,
            'r',
            &read_as("storage.Disk.v1.state.series"),
            state
        ));
    }

    #[test]
    fn a_change_makes_a_point_and_no_change_none() {
        let (mut series, origin) = kept(3600, 100);
        series.record(at(origin, 0), &link(), &values(Some("1")));
        series.record(at(origin, 5), &link(), &values(Some("1")));
        series.record(at(origin, 9), &link(), &values(Some("2")));
        let answer = read(&mut series, origin, 10, 1_000).unwrap();
        assert_eq!(points(&answer), [(990, Some("1")), (999, Some("2"))]);
    }

    #[test]
    fn a_second_change_in_one_second_replaces_its_point() {
        let (mut series, origin) = kept(3600, 100);
        series.record(at(origin, 3), &link(), &values(Some("1")));
        series.record(at(origin, 3), &link(), &values(Some("2")));
        let answer = read(&mut series, origin, 3, 1_000).unwrap();
        assert_eq!(points(&answer), [(1_000, Some("2"))]);
        assert_eq!(series.len(), 1);
    }

    #[test]
    fn a_value_back_within_its_second_leaves_no_two_equal_points_in_a_row() {
        let (mut series, origin) = kept(3600, 100);
        // A at second 10, B at 11, and A again at 11.
        series.record(at(origin, 10), &link(), &values(Some("A")));
        series.record(at(origin, 11), &link(), &values(Some("B")));
        series.record(at(origin, 11), &link(), &values(Some("A")));
        let answer = read(&mut series, origin, 12, 1_000).unwrap();
        assert_eq!(points(&answer), [(998, Some("A"))]);
        assert_eq!(series.len(), 1);
        // Another line's points stay where they were, and the line goes on.
        let other = Key::new("network", "network.Link.v1.state", "eth1");
        series.record(at(origin, 12), &other, &values(Some("X")));
        series.record(at(origin, 13), &link(), &values(Some("C")));
        let answer = read(&mut series, origin, 13, 1_000).unwrap();
        assert_eq!(points(&answer), [(997, Some("A")), (1_000, Some("C"))]);
        // Back within the second to what the point before held, with that
        // point dropped by the bound: the start stands for it.
        let (mut series, origin) = kept(5, 100);
        series.record(at(origin, 0), &link(), &values(Some("A")));
        series.record(at(origin, 20), &link(), &values(Some("B")));
        series.record(at(origin, 20), &link(), &values(Some("A")));
        let answer = read(&mut series, origin, 20, 1_000).unwrap();
        let shown = points(&answer);
        assert!(
            shown.windows(2).all(|pair| pair[0].1 != pair[1].1),
            "{shown:?}"
        );
    }

    #[test]
    fn a_record_that_goes_ends_its_line() {
        let (mut series, origin) = kept(3600, 100);
        series.record(at(origin, 0), &link(), &values(Some("1")));
        series.ended(at(origin, 4), &link());
        let answer = read(&mut series, origin, 4, 1_000).unwrap();
        assert_eq!(points(&answer), [(996, Some("1")), (1_000, None)]);
    }

    #[test]
    fn a_clock_step_neither_reorders_nor_stretches_a_series() {
        let (mut series, origin) = kept(3600, 100);
        series.record(at(origin, 0), &link(), &values(Some("1")));
        series.record(at(origin, 30), &link(), &values(Some("2")));
        // Read before time sync, the wall clock near 1970; and after it,
        // stepped years on: the same order, the same 30 s apart.
        let early = read(&mut series, origin, 40, 100).unwrap();
        let late = read(&mut series, origin, 40, 1_766_000_000).unwrap();
        let (before, after) = (points(&early), points(&late));
        assert_eq!(before, [(60, Some("1")), (90, Some("2"))]);
        assert_eq!(after[1].0 - after[0].0, 30);
        assert!(after[0].0 < after[1].0);
    }

    #[test]
    fn the_bound_drops_the_oldest_and_keeps_its_value_as_the_start() {
        // Past the most points: the oldest goes, whatever field.
        let (mut series, origin) = kept(3600, 2);
        series.record(at(origin, 0), &link(), &values(Some("1")));
        series.record(at(origin, 1), &link(), &values(Some("2")));
        series.record(at(origin, 2), &link(), &values(Some("3")));
        assert_eq!(series.len(), 2);
        let answer = read(&mut series, origin, 2, 1_000).unwrap();
        assert_eq!(
            points(&answer),
            [(998, Some("1")), (999, Some("2")), (1_000, Some("3"))]
        );
        // Inside the window, the earlier change gone past it begins the
        // series; once the last point is past it, the field's entry goes.
        let (mut series, origin) = kept(60, 100);
        series.record(at(origin, 0), &link(), &values(Some("7")));
        series.record(at(origin, 100), &link(), &values(Some("8")));
        let answer = read(&mut series, origin, 120, 1_000).unwrap();
        assert_eq!(points(&answer), [(940, Some("7")), (980, Some("8"))]);
        assert_eq!(read(&mut series, origin, 200, 1_000), None);
        assert_eq!(series.len(), 0);
    }

    #[test]
    fn churning_records_leave_nothing_behind() {
        let (mut series, origin) = kept(60, 1_000);
        for id in 0..100 {
            let key = Key::new("network", "network.Link.v1.state", &format!("veth{id}"));
            series.record(at(origin, id), &key, &values(Some("1")));
            series.ended(at(origin, id), &key);
            // Unset and never held: no entry.
            series.record(at(origin, id), &key, &values(None));
        }
        series.record(at(origin, 500), &link(), &values(Some("2")));
        assert_eq!(series.held.len(), 1, "only eth0's line is left");
        assert_eq!(series.len(), 1);
    }

    #[test]
    fn an_answer_is_held_to_a_page() {
        let (mut series, origin) = kept(1 << 30, 1 << 20);
        let long = "9".repeat(LONGEST);
        for second in 0..200_000u64 {
            let value = format!("{second}{}", &long[..LONGEST - 6]);
            series.record(at(origin, second), &link(), &values(Some(&value)));
        }
        let answer = read(&mut series, origin, 200_000, 2_000_000).unwrap();
        assert!(answer.to_bytes().len() <= crate::PAGE);
        assert!(answer.window < Duration::from_secs(200_000));
    }

    #[test]
    fn nothing_is_kept_without_a_bound_or_past_the_longest_value() {
        let mut series = Series::default();
        let origin = series.origin;
        series.record(at(origin, 0), &link(), &values(Some("1")));
        assert!(series.is_empty());
        let (mut series, origin) = kept(3600, 100);
        series.record(
            at(origin, 0),
            &link(),
            &values(Some(&"x".repeat(LONGEST + 1))),
        );
        assert!(series.is_empty());
        assert_eq!(read(&mut series, origin, 1, 1_000), None);
    }
}
