//! The builders, one per `z.` function and method the app calls.

use std::sync::Mutex;

use crate::json::{Value, array_index};
use crate::{JsString, Regex};

use super::issue::{Refinement, template};

// A schema is declared once and held for the life of the process, so what it keeps is
// shareable between threads.
pub(super) type Test = dyn Fn(&Value) -> bool + Send + Sync;
pub(super) type Look = dyn Fn(&Value, &mut Refinement) + Send + Sync;
pub(super) type Change = dyn Fn(Value, &mut Refinement) -> Value + Send + Sync;

/// A condition a value of some type is held to after it has been read.
pub(super) enum Check {
    Greater {
        bound: f64,
        inclusive: bool,
    },
    Less {
        bound: f64,
        inclusive: bool,
    },
    Integer,
    MinLength(f64),
    MaxLength(f64),
    ExactLength(f64),
    /// `.regex()`: the expression and how it prints itself.
    Matches {
        regex: Box<Mutex<Regex>>,
        printed: String,
        format: &'static str,
    },
    StartsWith(String),
    Url,
    Ipv6,
    Trim,
    Refine(Box<Test>),
    SuperRefine(Box<Look>),
}

pub(super) struct Checked {
    pub(super) check: Check,
    pub(super) message: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Catchall {
    Strip,
    Strict,
    Loose,
}

pub(super) enum Node {
    String,
    Number {
        coerce: bool,
    },
    Boolean,
    Unknown,
    /// `z.literal` and `z.enum`: the values that pass.
    OneOf(Vec<Value>),
    Object {
        shape: Vec<(String, Schema)>,
        catchall: Catchall,
    },
    Array(Box<Schema>),
    Record(Box<Schema>, Box<Schema>),
    Union(Vec<Schema>),
    Discriminated {
        key: String,
        options: Vec<Schema>,
    },
    Optional(Box<Schema>),
    Nullable(Box<Schema>),
    Default(Box<Schema>, Value),
    Prefault(Box<Schema>, Value),
    Pipe(Box<Schema>, Box<Schema>),
    Transform(Box<Change>),
}

/// How a schema takes a property that is not there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Absent {
    /// `optin: "optional"`.
    Optional,
    /// `optin: "defaulted"`: it has a value of its own to give.
    Defaulted,
}

/// A zod schema.
pub struct Schema {
    pub(super) node: Node,
    pub(super) checks: Vec<Checked>,
}

fn of(node: Node) -> Schema {
    Schema {
        node,
        checks: Vec::new(),
    }
}

/// The expression of `z.iso.datetime({ offset: true })`.
const ISO_DATETIME_OFFSET: &str = r"^(?:(?:\d\d[2468][048]|\d\d[13579][26]|\d\d0[48]|[02468][048]00|[13579][26]00)-02-29|\d{4}-(?:(?:0[13578]|1[02])-(?:0[1-9]|[12]\d|3[01])|(?:0[469]|11)-(?:0[1-9]|[12]\d|30)|(?:02)-(?:0[1-9]|1\d|2[0-8])))T(?:(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d+)?(?:Z|([+-](?:[01]\d|2[0-3]):[0-5]\d)))$";

/// `z.string()`.
pub fn string() -> Schema {
    of(Node::String)
}

/// `z.number()`.
pub fn number() -> Schema {
    of(Node::Number { coerce: false })
}

/// `z.coerce.number()`.
pub fn coerce_number() -> Schema {
    of(Node::Number { coerce: true })
}

/// `z.boolean()`.
pub fn boolean() -> Schema {
    of(Node::Boolean)
}

/// `z.unknown()`.
pub fn unknown() -> Schema {
    of(Node::Unknown)
}

/// `z.literal(value)`.
pub fn literal(value: impl Into<Value>) -> Schema {
    of(Node::OneOf(vec![value.into()]))
}

/// The entries as the properties of a JavaScript object made from them: a key written again
/// keeps its place and takes the later value, and keys that read as array indices come first,
/// in number order.
fn as_properties<T>(entries: impl IntoIterator<Item = (JsString, T)>) -> Vec<(JsString, T)> {
    let mut out: Vec<(JsString, T)> = Vec::new();
    for (key, value) in entries {
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => out.push((key, value)),
        }
    }
    // Stable, so the other keys stay as they were written.
    out.sort_by_key(|(key, _)| array_index(key).map_or((1, 0), |index| (0, index)));
    out
}

/// `z.enum([...])`: the list is read as an object of its values.
pub fn enumeration<V: Into<Value>>(values: impl IntoIterator<Item = V>) -> Schema {
    let named = values.into_iter().map(|value| {
        let value: Value = value.into();
        let name = match &value {
            Value::String(s) => s.clone(),
            other => JsString::from(template(other).unwrap_or_default()),
        };
        (name, value)
    });
    let values = as_properties(named).into_iter().map(|(_, v)| v).collect();
    of(Node::OneOf(values))
}

fn properties(shape: impl IntoIterator<Item = (String, Schema)>) -> Vec<(String, Schema)> {
    let named = shape
        .into_iter()
        .map(|(key, schema)| (JsString::from(key.as_str()), schema));
    // The keys were made from text, so they read back as they were.
    as_properties(named)
        .into_iter()
        .map(|(key, schema)| (key.to_string_lossy(), schema))
        .collect()
}

fn shaped<K: Into<String>>(
    shape: impl IntoIterator<Item = (K, Schema)>,
    catchall: Catchall,
) -> Schema {
    let shape = properties(shape.into_iter().map(|(k, v)| (k.into(), v)));
    of(Node::Object { shape, catchall })
}

/// `z.object({...})`: keys it does not name are dropped.
pub fn object<K: Into<String>>(shape: impl IntoIterator<Item = (K, Schema)>) -> Schema {
    shaped(shape, Catchall::Strip)
}

/// `z.object({...}).strict()`.
pub fn strict_object<K: Into<String>>(shape: impl IntoIterator<Item = (K, Schema)>) -> Schema {
    shaped(shape, Catchall::Strict)
}

/// `z.looseObject({...})`.
pub fn loose_object<K: Into<String>>(shape: impl IntoIterator<Item = (K, Schema)>) -> Schema {
    shaped(shape, Catchall::Loose)
}

/// `z.array(element)`.
pub fn array(element: Schema) -> Schema {
    of(Node::Array(Box::new(element)))
}

/// `z.record(key, value)` with a key that is a string.
pub fn record(key: Schema, value: Schema) -> Schema {
    of(Node::Record(Box::new(key), Box::new(value)))
}

/// `z.union([...])`.
pub fn union(options: impl IntoIterator<Item = Schema>) -> Schema {
    of(Node::Union(options.into_iter().collect()))
}

/// `z.discriminatedUnion(key, [...])`.
pub fn discriminated_union(
    key: impl Into<String>,
    options: impl IntoIterator<Item = Schema>,
) -> Schema {
    of(Node::Discriminated {
        key: key.into(),
        options: options.into_iter().collect(),
    })
}

/// `z.preprocess(change, schema)`.
pub fn preprocess(
    change: impl Fn(Value) -> Value + Send + Sync + 'static,
    schema: Schema,
) -> Schema {
    let change = of(Node::Transform(Box::new(move |value, _| change(value))));
    change.pipe(schema)
}

/// `z.transform(change)`: whatever it is given goes to `change`.
pub fn transform(
    change: impl Fn(Value, &mut Refinement) -> Value + Send + Sync + 'static,
) -> Schema {
    of(Node::Transform(Box::new(change)))
}

const IPV4: &str = "^(?:(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])\\.){3}(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])$";

/// `z.ipv4()`.
pub fn ipv4() -> Schema {
    string().format(IPV4, "", "ipv4")
}

/// `z.ipv6()`.
pub fn ipv6() -> Schema {
    string().with(Check::Ipv6)
}

impl Schema {
    fn with(mut self, check: Check) -> Self {
        self.checks.push(Checked {
            check,
            message: None,
        });
        self
    }

    /// The message of the check added last: `.min(1, "...")`, `.refine(f, "...")`. An empty
    /// one counts as none, as it does for zod.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        let message = message.into();
        if let Some(last) = self.checks.last_mut()
            && !message.is_empty()
        {
            last.message = Some(message);
        }
        self
    }

    fn is_number(&self) -> bool {
        matches!(self.node, Node::Number { .. })
    }

    /// `.min(bound)`: of a number's value, of a string's or an array's length.
    #[must_use]
    pub fn min(self, bound: impl Into<f64>) -> Self {
        let bound = bound.into();
        if self.is_number() {
            self.with(Check::Greater {
                bound,
                inclusive: true,
            })
        } else {
            self.with(Check::MinLength(bound))
        }
    }

    /// `.max(bound)`.
    #[must_use]
    pub fn max(self, bound: impl Into<f64>) -> Self {
        let bound = bound.into();
        if self.is_number() {
            self.with(Check::Less {
                bound,
                inclusive: true,
            })
        } else {
            self.with(Check::MaxLength(bound))
        }
    }

    /// `.length(n)`.
    #[must_use]
    pub fn length(self, n: impl Into<f64>) -> Self {
        self.with(Check::ExactLength(n.into()))
    }

    /// `.int()`.
    #[must_use]
    pub fn int(self) -> Self {
        self.with(Check::Integer)
    }

    /// `.positive()`.
    #[must_use]
    pub fn positive(self) -> Self {
        self.with(Check::Greater {
            bound: 0.0,
            inclusive: false,
        })
    }

    /// `.nonnegative()`.
    #[must_use]
    pub fn nonnegative(self) -> Self {
        self.with(Check::Greater {
            bound: 0.0,
            inclusive: true,
        })
    }

    fn format(self, source: &str, flags: &str, format: &'static str) -> Self {
        match Regex::new(source, flags) {
            Ok(regex) => {
                let printed = format!("/{}/{flags}", regex.source());
                self.with(Check::Matches {
                    regex: Box::new(Mutex::new(regex)),
                    printed,
                    format,
                })
            }
            // The schema's own expressions are literals, so this is a mistake in the code that
            // declares it; nothing then passes.
            Err(_) => self.with(Check::Refine(Box::new(|_| false))),
        }
    }

    /// `z.iso.datetime({ offset: true })`.
    #[must_use]
    pub fn iso_datetime_offset(self) -> Self {
        self.format(ISO_DATETIME_OFFSET, "", "datetime")
    }

    /// `.regex(/source/flags)`; `source` is what stands between the slashes.
    #[must_use]
    pub fn regex(self, source: &str, flags: &str) -> Self {
        self.format(source, flags, "regex")
    }

    /// `.startsWith(prefix)`.
    #[must_use]
    pub fn starts_with(self, prefix: impl Into<String>) -> Self {
        self.with(Check::StartsWith(prefix.into()))
    }

    /// `.url()`.
    #[must_use]
    pub fn url(self) -> Self {
        self.with(Check::Url)
    }

    /// `.trim()`.
    #[must_use]
    pub fn trim(self) -> Self {
        self.with(Check::Trim)
    }

    /// `.refine(test)`.
    #[must_use]
    pub fn refine(self, test: impl Fn(&Value) -> bool + Send + Sync + 'static) -> Self {
        self.with(Check::Refine(Box::new(test)))
    }

    /// `.superRefine(look)`.
    #[must_use]
    pub fn super_refine(
        self,
        look: impl Fn(&Value, &mut Refinement) + Send + Sync + 'static,
    ) -> Self {
        self.with(Check::SuperRefine(Box::new(look)))
    }

    /// `.optional()`.
    #[must_use]
    pub fn optional(self) -> Self {
        of(Node::Optional(Box::new(self)))
    }

    /// `.nullable()`.
    #[must_use]
    pub fn nullable(self) -> Self {
        of(Node::Nullable(Box::new(self)))
    }

    /// `.nullish()`.
    #[must_use]
    pub fn nullish(self) -> Self {
        self.nullable().optional()
    }

    /// `.default(value)`.
    #[must_use]
    pub fn default_value(self, value: impl Into<Value>) -> Self {
        of(Node::Default(Box::new(self), value.into()))
    }

    /// `.prefault(value)`.
    #[must_use]
    pub fn prefault(self, value: impl Into<Value>) -> Self {
        of(Node::Prefault(Box::new(self), value.into()))
    }

    /// `.transform(change)`: `change` may add issues, and then gives any value.
    #[must_use]
    pub fn transform(
        self,
        change: impl Fn(Value, &mut Refinement) -> Value + Send + Sync + 'static,
    ) -> Self {
        self.pipe(transform(change))
    }

    /// `.pipe(next)`.
    #[must_use]
    pub fn pipe(self, next: Schema) -> Self {
        of(Node::Pipe(Box::new(self), Box::new(next)))
    }

    /// `.extend({...})` of an object: a key named again keeps its place.
    #[must_use]
    pub fn extend<K: Into<String>>(mut self, more: impl IntoIterator<Item = (K, Schema)>) -> Self {
        if let Node::Object { shape, .. } = &mut self.node {
            let more = more.into_iter().map(|(k, v)| (k.into(), v));
            *shape = properties(std::mem::take(shape).into_iter().chain(more));
        }
        self
    }

    /// `_zod.optin`.
    pub(super) fn absent_in(&self) -> Option<Absent> {
        match &self.node {
            Node::Optional(inner) => Some(match inner.absent_in() {
                Some(Absent::Defaulted) => Absent::Defaulted,
                _ => Absent::Optional,
            }),
            Node::Nullable(inner) => inner.absent_in(),
            Node::Default(..) | Node::Prefault(..) => Some(Absent::Defaulted),
            Node::Transform(_) => Some(Absent::Optional),
            Node::Pipe(first, _) => first.absent_in(),
            Node::Union(options) => {
                let held: Vec<_> = options.iter().map(Schema::absent_in).collect();
                if held.contains(&Some(Absent::Defaulted)) {
                    Some(Absent::Defaulted)
                } else {
                    held.into_iter().flatten().next()
                }
            }
            _ => None,
        }
    }

    /// `_zod.optout === "optional"`.
    pub(super) fn may_be_absent(&self) -> bool {
        match &self.node {
            Node::Optional(_) => true,
            Node::Nullable(inner) => inner.may_be_absent(),
            Node::Pipe(_, last) => last.may_be_absent(),
            Node::Union(options) => options.iter().any(Schema::may_be_absent),
            _ => false,
        }
    }

    /// The values a discriminator property of this object schema can take.
    pub(super) fn discriminator(&self, key: &str) -> Vec<Value> {
        let Node::Object { shape, .. } = &self.node else {
            return Vec::new();
        };
        match shape.iter().find(|(k, _)| k == key).map(|(_, s)| &s.node) {
            Some(Node::OneOf(values)) => values.clone(),
            _ => Vec::new(),
        }
    }
}
