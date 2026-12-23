// SPDX-License-Identifier: MPL-2.0

//! Discover observations from schemas already visible to the caller.
//! A field's role, its eligibility for graphing and the inclusion of its
//! record in a known-good mark answer three separate questions. None
//! of these decisions grants access to the underlying record.

use crate::{described, names};
use std::collections::BTreeSet;

/// A controller can declare the exact value that confirms a condition
/// on a completed observation. The record's source identifies the input.
pub const CONFIRMS: &str = "confirms";
pub const OBSERVATION: &str = "observation";
pub const REVISION: &str = "revision";

/// An empty set of measurements is meaningful. It means that a writer
/// described the record and none of its fields are moving readings.
#[derive(Debug, PartialEq, Eq)]
pub struct Observation<'a> {
    pub ty: &'a str,
    pub marked: bool,
    /// May supply observations to expressions, waits and node selectors.
    pub input: bool,
    /// Exclude these fields from drift comparisons, independently of graphing.
    pub samples: BTreeSet<String>,
    /// Every measured quantity, including masked readings.
    pub measurements: BTreeSet<String>,
    /// Only fields whose whole value is suitable for a public series.
    pub series: BTreeSet<String>,
}

/// Read a schema from a permission-filtered snapshot. Only an exact
/// schema record describes a collection. Generated series and namespace
/// schemas do not themselves contribute telemetry.
pub fn discover<'a>(
    namespace: &str,
    schema: &'a str,
    id: &str,
    spec: &[u8],
) -> Option<Observation<'a>> {
    let ty = schema.strip_suffix(".schema")?;
    if id != "default" || !names::is_type(ty) || names::namespace(ty) != namespace {
        return None;
    }
    let docs = yaml::parse(std::str::from_utf8(spec).ok()?).ok()?;
    let [(_, shape)] = docs.as_slice() else {
        return None;
    };
    // Snapshots, including older captures, can omit prose and display
    // metadata. Ambiguous field declarations still cannot supply a role.
    let entries = unique(shape)?;
    if shape.get("class")?.as_str()? != "state" || shape.get("lifetime").is_some() {
        return None;
    }
    if let Some(fields) = shape.get("fields") {
        let yaml::Value::List(fields) = fields else {
            return None;
        };
        let mut names = BTreeSet::new();
        for field in fields {
            unique(field)?;
            if field.get("compare").is_some() && described::comparison(field).is_none() {
                return None;
            }
            if !names.insert(field.get("name")?.as_str()?) {
                return None;
            }
        }
    }
    let field_names = |fields: Vec<&yaml::Value>| {
        fields
            .into_iter()
            .filter_map(|field| field.get("name")?.as_str().map(str::to_owned))
            .collect()
    };
    Some(Observation {
        ty,
        marked: !entries.contains("mark"),
        input: !entries.contains("reference"),
        samples: described::samples(shape),
        measurements: field_names(described::measured(shape)),
        series: field_names(described::series(shape)),
    })
}

/// A preview needs one observation for the same versioned subject.
/// Consider only readable schema records and never guess between two
/// eligible sources. An explicit request binding is a separate relation.
pub fn companion<'a>(
    subject: &crate::Collection,
    catalog: impl IntoIterator<Item = &'a crate::Collection>,
    mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>, String>,
) -> Result<Option<&'a str>, String> {
    let mut found = None;
    for schema in catalog {
        let Some(ty) = schema.r#type.strip_suffix(".schema") else {
            continue;
        };
        if schema.namespace() != subject.namespace()
            || ty == subject.r#type
            || !names::is_type(ty)
            || names::namespace(ty) != subject.namespace()
            || names::family(ty) != names::family(&subject.r#type)
            || found == Some(ty)
        {
            continue;
        }
        if let Some(spec) = read(&schema.r#type)?
            && discover(schema.namespace(), &schema.r#type, "default", &spec)
                .is_some_and(|o| o.input)
        {
            if found.is_some() {
                return Err(format!(
                    "{} has more than one observation for the preview",
                    subject.r#type
                ));
            }
            found = Some(ty);
        }
    }
    Ok(found)
}

#[cfg(test)]
#[test]
fn preview_needs_one_declared_source_in_the_same_subject() {
    use crate::Collection;
    let c = |name| Collection::new("lab.remote", name);
    let subject = c("lab.remote.Link.v2.configuration");
    let mut schemas = vec![
        c("lab.remote.Link.v2.state.schema"),
        c("lab.remote.Link.v2.reading.schema"),
        c("lab.remote.Link.v20.state.schema"),
        c("lab.remote.Link.v2.configuration.schema"),
        c("lab.remote.Link.v2.extra"),
        Collection::new("lab", "lab.remote.Link.v2.reading.schema"),
    ];
    let read = |schema: &str| match schema {
        "lab.remote.Link.v2.state.schema" => Ok(Some(b"class: secret\n".to_vec())),
        "lab.remote.Link.v2.reading.schema" | "lab.remote.Link.v2.other.schema" => {
            Ok(Some(b"class: state\n".to_vec()))
        }
        _ => panic!("unrelated schema {schema}"),
    };
    assert_eq!(
        companion(&subject, &schemas, read).unwrap(),
        Some("lab.remote.Link.v2.reading")
    );
    assert_eq!(companion(&subject, &schemas, |_| Ok(None)).unwrap(), None);
    schemas.push(c("lab.remote.Link.v2.other.schema"));
    assert!(companion(&subject, &schemas, read).is_err());
    assert!(companion(&subject, schemas.iter().rev(), read).is_err());
}

/// Join observations to their exact declarations in the same readable
/// snapshot. The order of publication has no bearing on membership.
pub fn select(
    records: &[crate::Record],
    include: impl Fn(&Observation<'_>) -> bool,
) -> impl Iterator<Item = &crate::Record> {
    let kept: BTreeSet<_> = records
        .iter()
        .filter_map(|record| {
            let k = &record.key;
            let observation = discover(k.namespace(), &k.r#type, &k.id, &record.spec)?;
            include(&observation).then_some((k.namespace(), observation.ty))
        })
        .collect();
    records
        .iter()
        .filter(move |r| kept.contains(&(r.key.namespace(), r.key.r#type.as_str())))
}

fn unique(value: &yaml::Value) -> Option<BTreeSet<&str>> {
    let yaml::Value::Map(fields) = value else {
        return None;
    };
    let mut seen = BTreeSet::new();
    fields
        .iter()
        .all(|(key, _)| seen.insert(key.as_str()))
        .then_some(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_comparisons() {
        let mut report = String::from("reading\tcomparison\tmasked\tsample\tseries\n");
        for reading in [false, true] {
            let value = if reading { "measurement" } else { "fact" };
            for policy in ["default", "change", "sample"] {
                let compare = match policy {
                    "default" => String::new(),
                    name => format!("    compare: {name}\n"),
                };
                for masked in [false, true] {
                    let mask = if masked { "    sensitive: true\n" } else { "" };
                    let schema = format!(
                        "class: state\ndescription: a stem\nfields:\n  - name: height\n    type: integer\n    min: 0\n    max: 100\n    value: {value}\n{compare}{mask}    description: measured height\n"
                    );
                    described::published(&schema).unwrap();
                    let observation = discover(
                        "garden",
                        "garden.Stem.v1.state.schema",
                        "default",
                        schema.as_bytes(),
                    )
                    .unwrap();
                    let sample = observation.samples.contains("height");
                    let series = observation.series.contains("height");
                    assert_eq!(observation.measurements.contains("height"), reading);
                    assert_eq!(
                        sample,
                        policy == "sample" || (policy == "default" && reading)
                    );
                    assert_eq!(series, reading && !masked);
                    report.push_str(&format!(
                        "{reading}\t{policy}\t{masked}\t{sample}\t{series}\n"
                    ));
                }
            }
        }
        if let Some(out) = std::env::var_os("FIELDS_OUT") {
            std::fs::write(out, report).unwrap();
        }
    }

    #[test]
    fn only_a_single_exact_declaration_can_supply_a_role() {
        let ns = "lab.remote";
        let name = "lab.remote.Gauge.v1.telemetry.schema";
        let state = b"class: state\n";
        let known = discover(ns, name, "default", state).unwrap();
        assert!(known.marked && known.measurements.is_empty() && known.series.is_empty());
        assert!(discover("lab", name, "default", state).is_none());
        assert!(discover(ns, name, "other", state).is_none());
        for ty in [
            "lab.remote.schema",
            "lab.remote.Gauge.v1.telemetry",
            "lab.remote.Gauge.v1.series.schema",
            "lab.remote.Gauge.v1.schema.schema",
        ] {
            assert!(discover(ns, ty, "default", state).is_none());
        }
        for body in [
            "class: state\nclass: secret\n",
            "class: state\nlifetime: 5\n",
            "class: state\n---\nclass: state\n",
            "class: state\nfields: reading\n",
            "class: state\nfields:\n  - name: reading\n    value: measurement\n    value: fact\n",
            "class: state\nfields:\n  - name: reading\n  - name: reading\n",
        ] {
            assert!(
                discover(ns, name, "default", body.as_bytes()).is_none(),
                "{body}"
            );
        }
    }

    #[test]
    fn a_measurement_that_contains_a_private_value_stays_off_the_graph() {
        for nested in [
            "fields:\n      - name: private\n        sensitive: true",
            "items:\n      sensitive: true",
            "items:\n      fields:\n        - name: private\n          sensitive: true",
        ] {
            let doc = format!(
                "class: state\nfields:\n  - name: depth\n    value: measurement\n    {nested}\n  - name: rate\n    value: measurement\n"
            );
            let obs = discover("lab", "lab.Gauge.v1.schema", "default", doc.as_bytes()).unwrap();
            assert!(obs.measurements.contains("depth"));
            assert!(!obs.series.contains("depth"));
            assert!(obs.series.contains("rate"));
        }
    }
}
