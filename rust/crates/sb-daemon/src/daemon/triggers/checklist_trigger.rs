//! `daemon/triggers/checklist-trigger.ts`: a scheduled item fires once for each occurrence, an
//! item without a schedule once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    ChecklistItem, ChecklistTriggerDef, ITrigger, TriggerMetadata, TriggerState, TriggerStateStore,
    TriggerType,
};
use sb_js::number::{number_to_string, to_number};
use sb_js::{JsString, js_join};
use sb_rt::date_now;
use sha2::{Digest, Sha256};

use super::cron_trigger::cron_thrown;
use super::trigger_utils::{CATCH_UP_WINDOW_MS, floor_to_minute, is_occurrence_due};
use crate::croner::Cron;

/// The keys of `lastFiredMinute`: an item's index, or an unscheduled item's text.
#[derive(PartialEq, Eq, Hash)]
enum FiredKey {
    Index(usize),
    Text(JsString),
}

#[derive(Default)]
struct State {
    /// Items are told apart by identity, as the original tells its objects.
    items: Vec<Rc<ChecklistItem>>,
    item_crons: HashMap<usize, Rc<Cron>>,
    /// The previous look at each scheduled item.
    item_last_checked: HashMap<usize, f64>,
    checked_before_last_look: HashMap<usize, f64>,
    last_fired_minute: HashMap<FiredKey, f64>,
    due_items: Vec<Rc<ChecklistItem>>,
    /// What the last fire marked done, and the look-back it had, should it not become work.
    consumed_by_last_fire: Vec<Rc<ChecklistItem>>,
    consumed_look_back: HashMap<usize, f64>,
}

pub struct ChecklistTrigger {
    metadata: RefCell<TriggerMetadata>,
    original_action: JsString,
    timezone: Option<String>,
    state: RefCell<State>,
    state_store: RefCell<Option<Rc<dyn TriggerStateStore>>>,
}

fn scheduled(item: &ChecklistItem) -> Option<&str> {
    item.schedule.as_deref().filter(|s| !s.is_empty())
}

/// The state key of an unscheduled item's mark; hashed, since item text is free.
fn fired_key(text: &JsString) -> String {
    let digest = Sha256::digest(text.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("fired:{hex}")
}

fn index_of(items: &[Rc<ChecklistItem>], item: &Rc<ChecklistItem>) -> Option<usize> {
    items.iter().position(|other| Rc::ptr_eq(other, item))
}

impl ChecklistTrigger {
    pub fn new(def: &ChecklistTriggerDef, timezone: Option<&str>) -> Result<Self, AppError> {
        let trigger = ChecklistTrigger {
            metadata: RefCell::new(TriggerMetadata {
                name: def.base.name.clone(),
                description: def.base.action.clone(),
                r#type: TriggerType::Checklist,
                cooldown_seconds: def.base.cooldown,
            }),
            original_action: def.base.action.clone(),
            // `timezone ?? Intl.DateTimeFormat().resolvedOptions().timeZone`
            timezone: timezone.or(sb_js::date::system_zone().0).map(str::to_owned),
            state: RefCell::new(State {
                items: def.items.iter().cloned().map(Rc::new).collect(),
                ..State::default()
            }),
            state_store: RefCell::new(None),
        };
        trigger.build_cron_map()?;
        Ok(trigger)
    }

    fn build_cron_map(&self) -> Result<(), AppError> {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        state.item_crons.clear();
        state.item_last_checked.clear();
        let built_at = date_now();
        for (i, item) in state.items.iter().enumerate() {
            if let Some(schedule) = scheduled(item).filter(|_| !item.checked) {
                let cron = Cron::new(schedule, self.timezone.as_deref()).map_err(cron_thrown)?;
                state.item_crons.insert(i, Rc::new(cron));
                state.item_last_checked.insert(i, built_at);
            }
        }
        Ok(())
    }

    /// The summary of the due items.
    fn summary(&self, due: &[Rc<ChecklistItem>]) -> JsString {
        let list: Vec<JsString> = due
            .iter()
            .map(|item| {
                let mut line = JsString::from(format!("[{}] ", item.priority));
                line.push(&item.text);
                line
            })
            .collect();
        let mut out = JsString::from("Checklist items due: ");
        out.push(&js_join(&list, ", "));
        out.push_str(". Action: ");
        out.push(&self.original_action);
        out
    }

    fn restore_fired_items(&self) -> Result<(), AppError> {
        let Some(store) = self.state_store.borrow().clone() else {
            return Ok(());
        };
        let items = self.state.borrow().items.clone();
        for item in items {
            if item.checked || scheduled(&item).is_some() {
                continue;
            }
            if let Some(fired) = store.get(&fired_key(&item.text))? {
                self.state
                    .borrow_mut()
                    .last_fired_minute
                    .insert(FiredKey::Text(item.text.clone()), to_number(&fired));
            }
        }
        Ok(())
    }

    // --- Checklist hot reload (`updateItems`), which nothing calls. ---

    /// Replaces the items, for a HEARTBEAT.md that changed.
    pub fn update_items(&self, items: Vec<ChecklistItem>) -> Result<(), AppError> {
        {
            let mut state = self.state.borrow_mut();
            state.items = items.into_iter().map(Rc::new).collect();
            state.last_fired_minute.clear();
        }
        self.restore_fired_items()?;
        self.build_cron_map()?;
        self.state.borrow_mut().due_items.clear();
        Ok(())
    }

    // --- End of hot reload. ---
}

impl ITrigger for ChecklistTrigger {
    fn metadata(&self) -> TriggerMetadata {
        self.metadata.borrow().clone()
    }

    fn should_fire(&self, now: f64) -> Result<bool, AppError> {
        let minute = floor_to_minute(now);
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        state.due_items.clear();
        state.checked_before_last_look.clear();
        for (i, item) in state.items.iter().enumerate() {
            if item.checked || state.last_fired_minute.get(&FiredKey::Index(i)) == Some(&minute) {
                continue;
            }
            if scheduled(item).is_some() {
                let Some(cron) = state.item_crons.get(&i) else {
                    continue;
                };
                let since = state.item_last_checked.get(&i).copied().unwrap_or(now);
                state.checked_before_last_look.insert(i, since);
                state.item_last_checked.insert(i, now);
                if is_occurrence_due(cron, since, now, CATCH_UP_WINDOW_MS).map_err(cron_thrown)? {
                    state.due_items.push(Rc::clone(item));
                }
            } else if !state
                .last_fired_minute
                .contains_key(&FiredKey::Text(item.text.clone()))
            {
                state.due_items.push(Rc::clone(item));
            }
        }
        Ok(!state.due_items.is_empty())
    }

    fn on_fired(&self, now: f64) -> Result<(), AppError> {
        let minute = floor_to_minute(now);
        let due = self.state.borrow().due_items.clone();
        let store = self.state_store.borrow().clone();
        for item in &due {
            let mut state = self.state.borrow_mut();
            if let Some(i) = index_of(&state.items, item) {
                state.last_fired_minute.insert(FiredKey::Index(i), minute);
            }
            if scheduled(item).is_none() {
                state
                    .last_fired_minute
                    .insert(FiredKey::Text(item.text.clone()), minute);
                drop(state);
                // Durably: a mark held in memory fired the item again on every restart.
                if let Some(store) = &store {
                    store.set(&fired_key(&item.text), &number_to_string(minute))?;
                }
            }
        }
        if !due.is_empty() {
            let summary = self.summary(&due);
            self.metadata.borrow_mut().description = summary;
        }
        let mut state = self.state.borrow_mut();
        state.consumed_look_back = state.checked_before_last_look.clone();
        state.consumed_by_last_fire = due;
        Ok(())
    }

    fn on_submit_failed(&self, _now: f64) -> Result<(), AppError> {
        let consumed = self.state.borrow().consumed_by_last_fire.clone();
        let store = self.state_store.borrow().clone();
        for item in consumed {
            let mut state = self.state.borrow_mut();
            if let Some(i) = index_of(&state.items, &item) {
                state.last_fired_minute.remove(&FiredKey::Index(i));
                let look_back = state.consumed_look_back.get(&i).copied();
                if let Some(at) = look_back.filter(|_| scheduled(&item).is_some()) {
                    state.item_last_checked.insert(i, at);
                }
            }
            if scheduled(&item).is_none() {
                state
                    .last_fired_minute
                    .remove(&FiredKey::Text(item.text.clone()));
                drop(state);
                if let Some(store) = &store {
                    store.delete(&fired_key(&item.text))?;
                }
            }
        }
        Ok(())
    }

    fn preview_fire_description(&self, _now: f64) -> Option<Result<JsString, AppError>> {
        let due = self.state.borrow().due_items.clone();
        Some(Ok(if due.is_empty() {
            self.metadata.borrow().description.clone()
        } else {
            self.summary(&due)
        }))
    }

    fn due_items(&self) -> Option<Vec<ChecklistItem>> {
        let state = self.state.borrow();
        Some(state.due_items.iter().map(|i| (**i).clone()).collect())
    }

    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        let state = self.state.borrow();
        let mut earliest: Option<f64> = None;
        for (i, item) in state.items.iter().enumerate() {
            if item.checked || scheduled(item).is_none() {
                continue;
            }
            let Some(cron) = state.item_crons.get(&i) else {
                continue;
            };
            let next = cron.next_run(date_now()).map_err(cron_thrown)?;
            if let Some(next) = next.filter(|n| earliest.is_none_or(|e| *n < e)) {
                earliest = Some(next);
            }
        }
        Ok(earliest)
    }

    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }

    fn attach_state_store(&self, store: Rc<dyn TriggerStateStore>) -> Result<(), AppError> {
        *self.state_store.borrow_mut() = Some(store);
        self.restore_fired_items()
    }

    fn dispose(&self) -> Option<sb_contracts::LocalFuture<'_, Result<(), AppError>>> {
        Some(Box::pin(std::future::ready(Ok(()))))
    }
}
