//! `Headers`: a list in the order given, read by name without case.

use crate::net::thrown::Thrown;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Headers(Vec<(String, String)>);

/// A string as WebIDL makes a `ByteString` of it.
pub(crate) fn byte_string(text: &str) -> Result<(), Thrown> {
    match text
        .encode_utf16()
        .enumerate()
        .find(|(_, unit)| *unit > 255)
    {
        None => Ok(()),
        Some((at, unit)) => Err(Thrown::type_error(format!(
            "Cannot convert argument to a ByteString because the character at index {at} has a \
             value of {unit} which is greater than 255."
        ))),
    }
}

/// What joins the values of a repeated name.
fn joint(name: &str) -> &'static str {
    if name.eq_ignore_ascii_case("cookie") {
        "; "
    } else {
        ", "
    }
}

/// The whitespace `Headers` cuts from the ends of a value.
fn trim_value(value: &str) -> &str {
    value.trim_matches(['\t', '\n', '\r', ' '])
}

impl Headers {
    pub fn new() -> Self {
        Self::default()
    }

    /// `headers.append` for a name and a value already known to be valid.
    pub fn push(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.0.push((name.into(), value.into()));
    }

    /// `new Headers(init)`: refuses what `append` refuses, and combines a repeated name under
    /// its first spelling.
    pub fn from_init(init: &[(String, String)]) -> Result<Self, Thrown> {
        let mut headers = Self::new();
        for (name, value) in init {
            let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
            let value = trim_value(value);
            if name.is_empty() || !name.chars().all(token) {
                return Err(Thrown::type_error(format!(
                    "Headers.append: \"{name}\" is an invalid header name."
                )));
            }
            if value.contains(['\0', '\r', '\n']) {
                return Err(Thrown::type_error(format!(
                    "Headers.append: \"{value}\" is an invalid header value."
                )));
            }
            headers.append(name, value);
        }
        Ok(headers)
    }

    /// `headers.get(name)`: every value of the name, joined.
    pub fn get(&self, name: &str) -> Option<String> {
        let values = self.all(name);
        (!values.is_empty()).then(|| values.join(joint(name)))
    }

    /// What iterating a `Headers` gives: names in lower case and sorted, the values of a name
    /// joined, each `set-cookie` by itself.
    pub fn entries(&self) -> Vec<(String, String)> {
        let mut names: Vec<String> = self.0.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .flat_map(|name| {
                let values = if name == "set-cookie" {
                    self.all(&name).into_iter().map(str::to_owned).collect()
                } else {
                    vec![self.all(&name).join(joint(&name))]
                };
                values.into_iter().map(move |value| (name.clone(), value))
            })
            .collect()
    }

    /// Each value of the name by itself, as `getSetCookie` gives them.
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    /// `headers.set`: in the place of the first of the name.
    pub(crate) fn set(&mut self, name: &str, value: &str) {
        match self
            .0
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some((_, existing)) => value.clone_into(existing),
            None => self.push(name, value),
        }
    }

    /// `headers.append`: joined to the name's first value.
    pub(crate) fn append(&mut self, name: &str, value: &str) {
        match self
            .0
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some((_, existing)) => {
                existing.push_str(joint(name));
                existing.push_str(value);
            }
            None => self.push(name, value),
        }
    }

    pub(crate) fn remove_exactly(&mut self, name: &str) {
        self.0.retain(|(n, _)| n != name);
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    /// An object's order: names that are array indices first, by number.
    pub(crate) fn index_names_first(&mut self) {
        let index = |name: &str| {
            name.parse::<u32>()
                .ok()
                .filter(|n| *n != u32::MAX && n.to_string() == name)
        };
        self.0
            .sort_by_key(|(name, _)| index(name).map_or((1, 0), |n| (0, n)));
    }

    /// The same list with every value trimmed, as `new Headers(headers)` makes it.
    pub(crate) fn normalised(&self) -> Self {
        let trimmed =
            |(name, value): &(String, String)| (name.clone(), trim_value(value).to_owned());
        Self(self.0.iter().map(trimmed).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }
}
