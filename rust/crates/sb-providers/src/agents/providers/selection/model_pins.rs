//! `agents/providers/selection/model-pins.ts`: MODEL_PINS at the doors that build a provider.

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelPin;

use super::conversation_hold::seat_model_key;
use crate::agents::providers::provider_identity::provider_record_key;

thread_local! {
    static PINS: RefCell<Option<Rc<Vec<ModelPin>>>> = const { RefCell::new(None) };
}

/// The returned function removes these pins unless others have replaced them.
pub fn install_model_pins(configured: Rc<Vec<ModelPin>>) -> Box<dyn Fn()> {
    PINS.set(Some(configured.clone()));
    Box::new(move || {
        let mine = PINS.with_borrow(|pins| {
            pins.as_ref()
                .is_some_and(|pins| Rc::ptr_eq(pins, &configured))
        });
        if mine {
            PINS.set(None);
        }
    })
}

/// The model a pinned seat runs when `requested` is asked for: the request if it is one of the
/// seat's pins, else its first pin. `None`: the seat is free.
pub fn pin_for(seat: &str, requested: Option<&str>) -> Option<String> {
    let pins = PINS.with_borrow(Clone::clone)?;
    let key = provider_record_key(seat);
    let own: Vec<&str> = pins
        .iter()
        .filter(|pin| provider_record_key(&pin.seat) == key)
        .map(|pin| pin.model.as_str())
        .collect();
    if let Some(requested) = requested
        && own
            .iter()
            .any(|model| seat_model_key(&key, model) == seat_model_key(&key, requested))
    {
        return Some(requested.to_owned());
    }
    own.first().map(|model| (*model).to_owned())
}
