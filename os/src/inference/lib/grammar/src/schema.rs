// SPDX-License-Identifier: MPL-2.0

//! What a matcher holds a value to: a config kind's schema, from its
//! `Shape` compiled into a plugin or from the `.schema` it publishes, and
//! the shapes an agent's turns take besides: fixed choices, fields in
//! order, and tool calls.

use config::{
    schema::{Field, Shape},
    yaml::Value,
};

/// What a JSON value must look like.
pub enum Schema {
    /// Text, in a format if it names one.
    Text(Option<Format>),
    /// One of these texts.
    Choice(Vec<String>),
    Bool,
    /// A whole number in `min..=max`.
    Integer {
        min: i64,
        max: i64,
    },
    /// A list, each item of the schema given.
    List(Box<Schema>),
    /// An object with these fields and no others; written in this order,
    /// if `ordered`.
    Map {
        fields: Vec<Property>,
        ordered: bool,
    },
    /// A tool call: `{"name": <a tool's>, "parameters": <its parameters>}`,
    /// in that order, the parameters under the key the model's format
    /// names them by (Qwen's say `arguments`).
    Call {
        /// The names, as a choice.
        names: Box<Schema>,
        /// Each tool's parameters.
        tools: Vec<Schema>,
        /// The parameters' key.
        key: &'static str,
    },
}

/// One field of an object.
pub struct Property {
    pub name: String,
    pub schema: Schema,
    pub required: bool,
}

/// A text format: its name, such as `ipv4`, and its check, where it's
/// known; without one, only how it can begin is checked (`formats.rs`).
pub struct Format {
    pub name: String,
    pub check: Option<Accepts>,
    /// Whether text could still become a value, where it's known.
    pub prefix: Option<fn(&str) -> bool>,
}

/// A format's check: whether it accepts text, or why not.
pub type Accepts = fn(&str) -> Result<(), String>;

/// What every read gives for a sensitive value, and what an apply takes as
/// "keep the value in force": the store's mask.
pub use config::schema::MASK;

impl Schema {
    /// The schema a config `Shape` gives.
    pub fn from_shape(shape: &Shape) -> Schema {
        match shape {
            Shape::Text => Schema::Text(None),
            // A sensitive value is never the model's to write: only the
            // mask, which an apply takes as the value in force.
            Shape::Sensitive => Schema::Choice(vec![MASK.to_owned()]),
            Shape::Bool => Schema::Bool,
            Shape::Integer { min, max } => Schema::Integer {
                min: *min,
                max: *max,
            },
            Shape::Choice(choices) => {
                Schema::Choice(choices.iter().map(|c| (*c).to_owned()).collect())
            }
            Shape::Check(check) => Schema::Text(Some(Format {
                name: check.format.to_owned(),
                check: Some(check.check),
                prefix: Some(check.prefix),
            })),
            Shape::List(item) => Schema::List(Box::new(Schema::from_shape(item))),
            Shape::Map(fields) => Schema::Map {
                fields: fields.iter().map(property).collect(),
                ordered: false,
            },
        }
    }

    /// The schema a kind publishes, as `config::schema::render` writes it.
    pub fn from_published(value: &Value) -> Result<Schema, String> {
        let text = |key: &str| match value.get(key) {
            Some(Value::Scalar(text)) => Ok(text.as_str()),
            _ => Err(format!("a published schema without `{key}`")),
        };
        let integer = |key: &str| {
            text(key)?
                .parse::<i64>()
                .map_err(|_| format!("a published schema's `{key}` isn't a number"))
        };
        if matches!(value.get("sensitive"), Some(Value::Scalar(s)) if s == "true") {
            return Ok(Schema::Choice(vec![MASK.to_owned()]));
        }
        // A closed set, published as its values: held to them exactly.
        if let Some(Value::List(choices)) = value.get("choices") {
            return Ok(Schema::Choice(
                choices
                    .iter()
                    .map(|choice| match choice {
                        Value::Scalar(text) => Ok(text.clone()),
                        _ => Err("a published choice isn't text".to_owned()),
                    })
                    .collect::<Result<_, _>>()?,
            ));
        }
        Ok(match text("type")? {
            "text" => Schema::Text(text("format").ok().map(|name| Format {
                name: name.to_owned(),
                check: None,
                prefix: None,
            })),
            "bool" => Schema::Bool,
            "integer" => Schema::Integer {
                min: integer("min")?,
                max: integer("max")?,
            },
            "list" => Schema::List(Box::new(Schema::from_published(
                value
                    .get("items")
                    .ok_or("a published list without `items`")?,
            )?)),
            "map" => {
                let Some(Value::List(fields)) = value.get("fields") else {
                    return Err("a published map without `fields`".to_owned());
                };
                let fields = fields
                    .iter()
                    .map(|field| {
                        let Some(Value::Scalar(name)) = field.get("name") else {
                            return Err("a published field without `name`".to_owned());
                        };
                        Ok(Property {
                            name: name.clone(),
                            schema: Schema::from_published(field)?,
                            required: matches!(field.get("required"), Some(Value::Scalar(r)) if r == "true"),
                        })
                    })
                    .collect::<Result<_, String>>()?;
                Schema::Map {
                    fields,
                    ordered: false,
                }
            }
            other => return Err(format!("a published schema of unknown type `{other}`")),
        })
    }

    /// A call to one of `tools`: each a name, and its parameters' schema.
    pub fn call(tools: Vec<(String, Schema)>) -> Schema {
        Schema::call_as(tools, "parameters")
    }

    /// A call, its parameters under `key`.
    pub fn call_as(tools: Vec<(String, Schema)>, key: &'static str) -> Schema {
        // A tool whose parameters no value can satisfy, such as a choice
        // of nothing, can't be called: begun, it could never be finished.
        let (names, tools) = tools
            .into_iter()
            .filter(|(_, schema)| schema.satisfiable())
            .unzip();
        Schema::Call {
            names: Box::new(Schema::Choice(names)),
            tools,
            key,
        }
    }
}

impl Schema {
    /// Whether some value is this schema's.
    pub fn satisfiable(&self) -> bool {
        match self {
            Schema::Choice(choices) => !choices.is_empty(),
            Schema::Integer { min, max } => min <= max,
            Schema::Map { fields, .. } => fields
                .iter()
                .all(|field| !field.required || field.schema.satisfiable()),
            Schema::Call { tools, .. } => tools.iter().any(Schema::satisfiable),
            Schema::Text(_) | Schema::Bool | Schema::List(_) => true,
        }
    }
}

fn property(field: &Field) -> Property {
    Property {
        name: field.name.to_owned(),
        schema: Schema::from_shape(&field.shape),
        required: field.required,
    }
}
