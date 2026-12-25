//! `Headers`: a list in the order given, read by name without case.

use crate::net::thrown::Thrown;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Headers(Vec<(String, String)>);

/// The whitespace `Headers` cuts from the ends of a value.
pub(crate) fn trim_value(value: &str) -> &str {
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
            if value
                .chars()
                .any(|c| c == '\0' || c == '\r' || c == '\n' || u32::from(c) > 0xff)
            {
                return Err(Thrown::type_error(format!(
                    "Headers.append: \"{value}\" is an invalid header value."
                )));
            }
            match headers
                .0
                .iter_mut()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                Some((_, existing)) => {
                    existing.push_str(", ");
                    existing.push_str(value);
                }
                None => headers.push(name.clone(), value),
            }
        }
        Ok(headers)
    }

    /// `headers.get(name)`: every value of the name, joined.
    pub fn get(&self, name: &str) -> Option<String> {
        let values = self.all(name);
        (!values.is_empty()).then(|| values.join(", "))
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
                existing.push_str(", ");
                existing.push_str(value);
            }
            None => self.push(name, value),
        }
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }
}
