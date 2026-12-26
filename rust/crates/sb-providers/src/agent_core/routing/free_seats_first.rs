//! `agent-core/routing/free-seats-first.ts`: while a free seat can take work, a paid seat is not
//! chosen.

use std::cell::Cell;

use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_values::common::cost_model::is_free_seat;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seat {
    pub name: String,
    pub model: Option<String>,
}

/// The two lists name entries of `live` by their place there: the original's arrays hold the
/// entries themselves, and a caller tells two equal entries apart by which one it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreeFirstSplit {
    /// The seats that may be chosen now.
    pub chosen: Vec<usize>,
    /// Live paid seats held back because a free seat is live.
    pub held: Vec<usize>,
    /// Says why seats were held back; `None` when none were.
    pub note: Option<String>,
}

fn label(seat: &Seat) -> Value {
    match seat.model.as_deref().filter(|m| !m.is_empty()) {
        Some(model) => Value::from(format!("{}:{model}", seat.name).as_str()),
        None => Value::from(seat.name.as_str()),
    }
}

fn labels<T>(entries: &[&T], seat_of: &impl Fn(&T) -> Seat) -> Value {
    Value::Array(entries.iter().map(|e| label(&seat_of(e))).collect())
}

/// One per choosing component. It remembers whether it last chose paid because the free seats
/// were out, so the switch to paid and the return to free each write one log line.
pub struct FreeSeatsFirst {
    component: String,
    on_paid: Cell<bool>,
}

impl FreeSeatsFirst {
    pub fn new(component: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            on_paid: Cell::new(false),
        }
    }

    /// `configured`: every seat the caller may use, before its health gate. `live`: those that
    /// passed it.
    pub fn split<T>(
        &self,
        configured: &[T],
        live: &[T],
        seat_of: impl Fn(&T) -> Seat,
    ) -> FreeFirstSplit {
        let is_free = |entry: &T| {
            let seat = seat_of(entry);
            is_free_seat(&seat.name, seat.model.as_deref())
        };
        // One pass each, as the two `filter`s: whether a seat is free is asked twice.
        let live_free: Vec<usize> = (0..live.len()).filter(|&i| is_free(&live[i])).collect();
        let live_paid: Vec<usize> = (0..live.len()).filter(|&i| !is_free(&live[i])).collect();
        let entries = |places: &[usize]| places.iter().map(|&i| &live[i]).collect::<Vec<&T>>();
        if !live_free.is_empty() {
            if self.on_paid.get() {
                self.on_paid.set(false);
                let mut meta = Meta::new();
                meta.insert("component", self.component.as_str());
                meta.insert("freeSeats", labels(&entries(&live_free), &seat_of));
                let _ = get_logger_safe().info(
                    "Free seat available again — paid seats held back",
                    Some(meta),
                );
            }
            let note = (!live_paid.is_empty()).then(|| {
                let names: Vec<String> =
                    live_paid.iter().map(|&i| seat_of(&live[i]).name).collect();
                format!(
                    "paid seats held back while a free seat is live ({})",
                    names.join(", ")
                )
            });
            return FreeFirstSplit {
                chosen: live_free,
                held: live_paid,
                note,
            };
        }
        let configured_free: Vec<&T> = configured.iter().filter(|e| is_free(e)).collect();
        let paid_fallback = !configured_free.is_empty() && !live_paid.is_empty();
        if paid_fallback && !self.on_paid.get() {
            self.on_paid.set(true);
            let mut meta = Meta::new();
            meta.insert("component", self.component.as_str());
            meta.insert("freeSeats", labels(&configured_free, &seat_of));
            meta.insert("paidSeats", labels(&entries(&live_paid), &seat_of));
            meta.insert(
                "measured",
                "no free seat passed the health gate (benched by the provider health registry or marked unhealthy)",
            );
            let _ = get_logger_safe()
                .warn("Free seats unavailable — routing to paid seats", Some(meta));
        }
        let note = paid_fallback
            .then(|| "every free seat is benched — paid seats are the fallback".to_owned());
        FreeFirstSplit {
            chosen: (0..live.len()).collect(),
            held: Vec::new(),
            note,
        }
    }
}
