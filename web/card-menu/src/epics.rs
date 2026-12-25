use std::cell::RefCell;

use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::{Element, MouseEvent, console};

use crate::bridge::Bridge;
use crate::submenu::{self, FOR_ATTR, MOVE_FOR};
use crate::{Act, MENU_ID, Session, TASK_ATTR, bridge, closest, document, is_shown, session};

/// Value of the submenu's `data-for` attribute while the Add to epic submenu is open.
const EPIC_FOR: &str = "epic";

/// Class the shared submenu element carries while it lists epics.
const EPICS_CLASS: &str = "card-sub--epics";

/// Attribute of a submenu row that names its kind.
const SUB_ATTR: &str = "data-card-sub";

/// Attribute of an epic row, and of a card's epic tag, that names the epic.
const EPIC_ATTR: &str = "data-epic-id";

/// Selector of the epic tag a card in an epic carries.
const TAG_SELECTOR: &str = ".card-epic-tag";

/// Selector of an epic row in the submenu.
const ROW_SELECTOR: &str = "[data-card-sub=\"epic\"]";

/// Toast shown when the list of epics does not load.
const LOAD_FAILED: &str = "Could not load epics.";

thread_local! {
    /// What the open menu knows about the Add to epic submenu.
    static STATE: RefCell<State> = const { RefCell::new(State::new()) };
}

/// The hover and load state of the open menu.
struct State {
    /// The item the pointer was last over.
    hovered: Option<Act>,
    /// Whether a hover has already tried to load the list since the menu opened.
    tried: bool,
    /// Whether a list is on its way.
    loading: bool,
}

impl State {
    /// Returns the state of a menu that has just opened.
    #[must_use]
    const fn new() -> Self {
        Self {
            hovered: None,
            tried: false,
            loading: false,
        }
    }
}

/// Forgets the hover state when a menu opens.
pub(crate) fn reset() {
    STATE.with_borrow_mut(|state| {
        state.hovered = None;
        state.tried = false;
    });
}

/// Follows the pointer over a menu item, and opens or closes the epic submenu to match.
pub(crate) fn hover(bridge: &Bridge, session: &Session, item: &Element, act: Option<Act>) {
    STATE.with_borrow_mut(|state| state.hovered = act);
    if act == Some(Act::AddToEpic) {
        if submenu::shown_kind().as_deref() == Some(EPIC_FOR) {
            return;
        }
        if STATE.with_borrow(|state| state.tried) && !bridge.epics_loaded() {
            return;
        }
        STATE.with_borrow_mut(|state| state.tried = true);
        open(bridge, session, item);
    } else if act != Some(Act::Move)
        && matches!(submenu::shown_kind().as_deref(), Some(MOVE_FOR | EPIC_FOR))
    {
        bridge.hide_submenu();
    }
}

/// Loads the epic list for the card and opens the submenu beside `button` when it arrives.
pub(crate) fn open(bridge: &Bridge, session: &Session, button: &Element) {
    // One load at a time, and the page starts the request
    if STATE.with_borrow(|state| state.loading) {
        return;
    }
    let task_id = session.card.get_attribute(TASK_ATTR).unwrap_or_default();
    let promise = match bridge.epic_choices(&task_id) {
        Ok(promise) => promise,
        Err(error) => return console::error_1(&error),
    };
    STATE.with_borrow_mut(|state| state.loading = true);

    // The answer clears the loading flag and either opens the list or logs the failure
    let (bridge, card, button) = (bridge.clone(), session.card.clone(), button.clone());
    let on_choices = Closure::once(move |choices: JsValue| {
        STATE.with_borrow_mut(|state| state.loading = false);
        show(&bridge, &card, &button, &choices);
    });
    let on_error = Closure::once(|error: JsValue| {
        STATE.with_borrow_mut(|state| state.loading = false);
        console::error_1(&error);
    });
    let _chained = promise.then2(&on_choices, &on_error);
    on_choices.forget();
    on_error.forget();
}

/// Adds the card to the epic whose row was clicked.
pub(crate) fn on_pick(event: MouseEvent) {
    let (Some(row), Some(bridge), Some(session)) =
        (closest(&event, ROW_SELECTOR), bridge(), session())
    else {
        return;
    };
    let Some(epic_id) = row.get_attribute(EPIC_ATTR) else {
        return;
    };
    bridge.close_menus();
    bridge.add_card_to_epic(&session.card, &epic_id);
}

/// Opens the submenu with the loaded `choices`, unless the menu has moved on since the load began.
fn show(bridge: &Bridge, card: &Element, button: &Element, choices: &JsValue) {
    // The list may arrive after the menu closed, reopened on another card, or lost the pointer
    let same_card = session().is_some_and(|now| now.card == *card);
    let elsewhere =
        STATE.with_borrow(|state| state.hovered.is_some_and(|act| act != Act::AddToEpic));
    if !same_card || !is_shown(MENU_ID) || elsewhere {
        return;
    }

    // A list that did not load shows a toast and opens nothing
    if !choices.is_truthy() {
        bridge.toast(LOAD_FAILED);
        return;
    }

    // The page builds the rows, and the submenu opens beside the item
    let (helpers, owner, choices) = (bridge.clone(), card.clone(), choices.clone());
    let build = Closure::once_into_js(move |submenu: Element| {
        if let Err(error) = fill(&helpers, &owner, &submenu, &choices) {
            console::error_1(&error);
        }
    });
    bridge.open_submenu(button, &build);
}

/// Fills `submenu` with the epic rows for `card`, and a row that makes a new epic.
fn fill(
    bridge: &Bridge,
    card: &Element,
    submenu: &Element,
    choices: &JsValue,
) -> Result<(), JsValue> {
    // Mark the submenu as the epic list
    submenu.set_attribute(FOR_ATTR, EPIC_FOR)?;
    submenu.class_list().add_1(EPICS_CLASS)?;

    // The card's own epic is read from its tag, and each row is built here
    let current = card
        .query_selector(TAG_SELECTOR)?
        .and_then(|tag| tag.get_attribute(EPIC_ATTR));
    let make_row =
        Closure::<dyn Fn(String, String) -> JsValue>::new(|label: String, epic_id: String| {
            match epic_row(&label, &epic_id) {
                Ok(row) => row.into(),
                Err(error) => {
                    console::error_1(&error);
                    JsValue::UNDEFINED
                }
            }
        });

    // The page appends the rows and the New epic row, and the creator stays alive with the menu
    let on_new = new_epic_closure(bridge, card);
    bridge.append_epic_choices(
        submenu,
        choices,
        make_row.as_ref(),
        current.as_deref(),
        on_new.as_ref(),
    );
    submenu::keep(Box::new(on_new));
    Ok(())
}

/// Builds the button of one epic row.
fn epic_row(label: &str, epic_id: &str) -> Result<Element, JsValue> {
    let row = document()?.create_element("button")?;
    row.set_attribute("type", "button")?;
    row.set_attribute(SUB_ATTR, EPIC_FOR)?;
    row.set_attribute(EPIC_ATTR, epic_id)?;
    row.set_text_content(Some(label));
    Ok(row)
}

/// Builds the function the New epic row calls with a name, which makes the epic and adds the card.
fn new_epic_closure(bridge: &Bridge, card: &Element) -> Closure<dyn Fn(String)> {
    let (bridge, card) = (bridge.clone(), card.clone());
    Closure::<dyn Fn(String)>::new(move |name: String| {
        bridge.close_menus();
        let (helpers, owner) = (bridge.clone(), card.clone());
        let link = Closure::<dyn Fn(String)>::new(move |epic_id: String| {
            helpers.add_card_to_epic(&owner, &epic_id);
        })
        .into_js_value();
        bridge.create_epic_then(&name, &link);
    })
}
