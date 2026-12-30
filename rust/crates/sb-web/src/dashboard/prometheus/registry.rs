//! What the exporter takes from `prom-client` 15.1.3: counters, gauges and histograms, and the
//! text of `Registry.metrics()`.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::number::number_to_string;

/// What `inc`, `set` and `observe` throw on a value that is not finite.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[error("Value is not a valid number: {}", number_to_string(*.0))]
pub struct NotANumber(pub f64);

/// Labels in the order the caller's object names them.
pub type Labels<'a> = &'a [(&'static str, &'a str)];
type Owned = Vec<(&'static str, String)>;

fn owned(labels: Labels<'_>) -> Owned {
    let pairs = labels.iter().map(|(k, v)| (*k, (*v).to_owned()));
    pairs.collect()
}

/// `hashObject`: `name:value,` in the order of the sorted names. Two label sets can share one.
fn hash(labels: Labels<'_>) -> String {
    let mut sorted = labels.to_vec();
    sorted.sort_by_key(|(name, _)| *name);
    sorted.iter().map(|(k, v)| format!("{k}:{v},")).collect()
}

/// `getValueAsString`.
fn shown(value: f64) -> String {
    if value.is_nan() {
        "Nan".to_owned()
    } else if value.is_infinite() {
        if value < 0.0 { "-Inf" } else { "+Inf" }.to_owned()
    } else {
        number_to_string(value)
    }
}

fn line(out: &mut String, name: &str, labels: &[(&str, &str)], value: f64) {
    out.push('\n');
    out.push_str(name);
    for (at, (key, text)) in labels.iter().enumerate() {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('"', "\\\"");
        out.push(if at == 0 { '{' } else { ',' });
        out.push_str(&format!("{key}=\"{escaped}\""));
    }
    if !labels.is_empty() {
        out.push('}');
    }
    out.push(' ');
    out.push_str(&shown(value));
}

fn borrowed(labels: &Owned) -> impl Iterator<Item = (&str, &str)> {
    labels.iter().map(|(k, v)| (*k, v.as_str()))
}

#[derive(Clone, Copy)]
pub enum Kind {
    Counter,
    Gauge,
}

/// A counter or a gauge.
pub struct Scalar {
    kind: Kind,
    name: &'static str,
    help: &'static str,
    series: RefCell<LinkedHashMap<String, (Owned, f64)>>,
}

impl Scalar {
    /// `labelled` is whether `labelNames` has entries: without, the series starts at 0.
    pub fn new(kind: Kind, name: &'static str, help: &'static str, labelled: bool) -> Rc<Self> {
        let mut series = LinkedHashMap::new();
        if !labelled {
            series.insert(String::new(), (Vec::new(), 0.0));
        }
        Rc::new(Self {
            kind,
            name,
            help,
            series: RefCell::new(series),
        })
    }

    fn put(&self, labels: Labels<'_>, value: f64, add: bool) {
        let mut series = self.series.borrow_mut();
        match series.get_mut(&hash(labels)) {
            Some(slot) if add => slot.1 += value,
            // `setValue` on a gauge replaces the labels too, in the same place.
            Some(slot) => *slot = (owned(labels), value),
            None => {
                series.insert(hash(labels), (owned(labels), value));
            }
        }
    }

    /// `counter.inc(labels, value)`. `NaN` passes, as it is falsy.
    pub fn inc(&self, labels: Labels<'_>, value: f64) -> Result<(), NotANumber> {
        if value.is_infinite() {
            return Err(NotANumber(value));
        }
        self.put(labels, value, true);
        Ok(())
    }

    /// `gauge.set(labels, value)`.
    pub fn set(&self, labels: Labels<'_>, value: f64) {
        self.put(labels, value, false);
    }

    fn render(&self, out: &mut String) {
        let kind = match self.kind {
            Kind::Counter => "counter",
            Kind::Gauge => "gauge",
        };
        header(out, self.name, self.help, kind);
        for (labels, value) in self.series.borrow().values() {
            let labels: Vec<_> = borrowed(labels).collect();
            line(out, self.name, &labels, *value);
        }
    }
}

fn header(out: &mut String, name: &str, help: &str, kind: &str) {
    out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}"));
}

struct Observed {
    /// The labels of the first observation under this hash.
    labels: Owned,
    buckets: Vec<f64>,
    sum: f64,
    count: f64,
}

pub struct Histogram {
    name: &'static str,
    help: &'static str,
    bounds: &'static [f64],
    series: RefCell<LinkedHashMap<String, Observed>>,
}

impl Histogram {
    pub fn new(name: &'static str, help: &'static str, bounds: &'static [f64]) -> Rc<Self> {
        Rc::new(Self {
            name,
            help,
            bounds,
            series: RefCell::default(),
        })
    }

    pub fn observe(&self, labels: Labels<'_>, value: f64) -> Result<(), NotANumber> {
        if !value.is_finite() {
            return Err(NotANumber(value));
        }
        let key = hash(labels);
        let mut series = self.series.borrow_mut();
        if !series.contains_key(&key) {
            let empty = Observed {
                labels: owned(labels),
                buckets: vec![0.0; self.bounds.len()],
                sum: 0.0,
                count: 0.0,
            };
            series.insert(key.clone(), empty);
        }
        if let Some(observed) = series.get_mut(&key) {
            observed.sum += value;
            observed.count += 1.0;
            let first = self.bounds.iter().position(|bound| value <= *bound);
            if let Some(bucket) = first.and_then(|at| observed.buckets.get_mut(at)) {
                *bucket += 1.0;
            }
        }
        Ok(())
    }

    fn render(&self, out: &mut String) {
        header(out, self.name, self.help, "histogram");
        let bucket = format!("{}_bucket", self.name);
        for observed in self.series.borrow().values() {
            let mut below = 0.0;
            let counts = self.bounds.iter().zip(&observed.buckets);
            let cumulative = counts.map(|(bound, count)| {
                below += count;
                (shown(*bound), below)
            });
            let infinite = ("+Inf".to_owned(), observed.count);
            for (le, count) in cumulative.chain([infinite]) {
                let mut labels = vec![("le", le.as_str())];
                labels.extend(borrowed(&observed.labels));
                line(out, &bucket, &labels, count);
            }
            let labels: Vec<_> = borrowed(&observed.labels).collect();
            line(out, &format!("{}_sum", self.name), &labels, observed.sum);
            let count = format!("{}_count", self.name);
            line(out, &count, &labels, observed.count);
        }
    }
}

pub enum Metric {
    Scalar(Rc<Scalar>),
    Histogram(Rc<Histogram>),
}

/// `register.contentType`.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The metrics in the order they were registered, without their `collect`.
pub fn render(metrics: &[Metric]) -> String {
    let texts: Vec<String> = metrics
        .iter()
        .map(|metric| {
            let mut out = String::new();
            match metric {
                Metric::Scalar(scalar) => scalar.render(&mut out),
                Metric::Histogram(histogram) => histogram.render(&mut out),
            }
            out
        })
        .collect();
    format!("{}\n", texts.join("\n\n"))
}
