mod bridge;
mod epics;
mod submenu;

use std::cell::{OnceCell, RefCell};

use js_sys::Reflect;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::convert::FromWasmAbi;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, KeyboardEvent, MouseEvent};

use crate::bridge::Bridge;

/// Id of the server-rendered card menu.
const MENU_ID: &str = "card-ctx-menu";

/// Id of the submenu that sits beside the card menu.
pub(crate) const SUBMENU_ID: &str = "card-ctx-submenu";

/// Attribute that names the action of a card menu item.
const ACT_ATTR: &str = "data-card-act";

/// Selector of a card menu item.
const ACT_SELECTOR: &str = "[data-card-act]";

/// Selector of the card menu item that edits the grouping date.
const GROUPING_SELECTOR: &str = "#card-ctx-menu [data-card-act=\"grouping-date\"]";

/// Selector of the column a finished card sits in.
pub(crate) const DONE_SELECTOR: &str = "[data-done-column=\"true\"]";

/// Selector of any floating menu.
const POPUP_SELECTOR: &str = ".menu-pop";

/// Selector of the lists that hold cards.
pub(crate) const LIST_SELECTOR: &str = ".task-list";

/// Attribute of a card that names its task.
pub(crate) const TASK_ATTR: &str = "data-task-id";

/// Attribute of a card that holds its task name.
const NAME_ATTR: &str = "data-task-name";

/// Attribute of a card that holds the value of its color.
pub(crate) const COLOR_ATTR: &str = "data-color-value";

/// Attribute of a card, list or column header that names its column.
pub(crate) const COLUMN_ATTR: &str = "data-column-id";

/// Attribute of a task list that names its swimlane.
pub(crate) const LANE_ATTR: &str = "data-swimlane-id";

/// Attribute of a color swatch that holds the value cards carry.
pub(crate) const SWATCH_VALUE_ATTR: &str = "data-value";

/// Attribute of a color swatch that holds the id the server stores.
pub(crate) const SWATCH_ID_ATTR: &str = "data-id";

/// Attribute of a color swatch that holds its label.
pub(crate) const SWATCH_LABEL_ATTR: &str = "data-label";

/// Attribute of a color swatch that holds its background.
pub(crate) const SWATCH_BG_ATTR: &str = "data-bg";

/// Key of the column in a request body.
pub(crate) const COLUMN_KEY: &str = "column_id";

/// Key of the swimlane in a request body.
pub(crate) const LANE_KEY: &str = "swimlane_id";

/// Selector of the color swatches the board page carries.
const SWATCH_SELECTOR: &str = "#board-colors span[data-value]";

/// Suffix the name of a copied task gets.
const COPY_SUFFIX: &str = " (copy)";

thread_local! {
    /// The helper object the page handed over when it mounted the module.
    static BRIDGE: OnceCell<Bridge> = const { OnceCell::new() };

    /// The card the open menu belongs to.
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

/// The card an open menu belongs to and the point the menu opened at.
#[derive(Clone)]
pub(crate) struct Session {
    /// The card that was right-clicked.
    pub(crate) card: Element,
    /// Horizontal client position of the right-click.
    x: f64,
    /// Vertical client position of the right-click.
    y: f64,
}

/// An action of the card menu.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Act {
    Timer,
    Move,
    Color,
    AddToEpic,
    MakeEpic,
    GroupingDate,
    CopyHere,
    Copy,
    TaskUrl,
    Delete,
}

impl Act {
    /// Returns the action a `data-card-act` value names, if it names one.
    #[must_use]
    fn parse(value: &str) -> Option<Self> {
        match value {
            "timer" => Some(Self::Timer),
            "move" => Some(Self::Move),
            "color" => Some(Self::Color),
            "add-to-epic" => Some(Self::AddToEpic),
            "make-epic" => Some(Self::MakeEpic),
            "grouping-date" => Some(Self::GroupingDate),
            "copy-here" => Some(Self::CopyHere),
            "copy" => Some(Self::Copy),
            "task-url" => Some(Self::TaskUrl),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

/// Stores the page's helper object and wires the menu's listeners, once.
///
/// # Errors
///
/// Returns an error if the module is already mounted, or if the page has no card menu.
#[wasm_bindgen]
pub fn mount(helpers: JsValue) -> Result<(), JsValue> {
    BRIDGE
        .with(|cell| cell.set(Bridge::new(helpers)))
        .map_err(|_| JsValue::from_str("the card menu is already mounted"))?;
    let page = document()?;
    let menu = page
        .get_element_by_id(MENU_ID)
        .ok_or_else(|| JsValue::from_str("the page has no card menu"))?;
    listen(&menu, "click", on_click)?;
    listen(&menu, "mouseover", on_hover)?;
    let submenu = page
        .get_element_by_id(SUBMENU_ID)
        .ok_or_else(|| JsValue::from_str("the page has no card submenu"))?;
    listen(&submenu, "click", epics::on_pick)?;
    listen(&page, "keydown", on_key)?;
    listen(&page, "click", on_click_away)
}

/// Opens the card menu for `card` at the point.
///
/// # Errors
///
/// Returns an error if the module is not mounted, or if the page has no card menu.
#[wasm_bindgen]
pub fn open_menu(card: Element, x: f64, y: f64) -> Result<(), JsValue> {
    let bridge = bridge().ok_or_else(|| JsValue::from_str("the card menu is not mounted"))?;
    let page = document()?;
    let menu = page
        .get_element_by_id(MENU_ID)
        .ok_or_else(|| JsValue::from_str("the page has no card menu"))?;
    bridge.hide_floating_menus();
    if let Some(item) = page.query_selector(GROUPING_SELECTOR)? {
        let finished = card.closest(DONE_SELECTOR)?.is_some();
        item.dyn_into::<HtmlElement>()?.set_hidden(!finished);
    }
    SESSION.with(|slot| *slot.borrow_mut() = Some(Session { card, x, y }));
    epics::reset();
    bridge.place_menu(&menu, x, y);
    Ok(())
}

/// Returns the page's document.
pub(crate) fn document() -> Result<Document, JsValue> {
    web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("the page has no document"))
}

/// Returns the elements the page holds for `selector`, in document order.
pub(crate) fn elements(selector: &str) -> Result<Vec<Element>, JsValue> {
    let found = document()?.query_selector_all(selector)?;
    Ok((0..found.length())
        .filter_map(|index| found.item(index))
        .filter_map(|node| node.dyn_into::<Element>().ok())
        .collect())
}

/// Returns the helper object, once the page has mounted the module.
#[must_use]
fn bridge() -> Option<Bridge> {
    BRIDGE.with(|cell| cell.get().cloned())
}

/// Returns the open menu's card and point, once a menu has opened.
#[must_use]
fn session() -> Option<Session> {
    SESSION.with(|slot| slot.borrow().clone())
}

/// Adds `handler` as a `kind` listener on `target` for the life of the page.
fn listen<E>(target: &EventTarget, kind: &str, handler: fn(E)) -> Result<(), JsValue>
where
    E: FromWasmAbi + 'static,
{
    let closure = Closure::<dyn FnMut(E)>::new(handler);
    target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())?;
    closure.forget();
    Ok(())
}

/// Returns the nearest element at or above the event's target that matches `selector`.
#[must_use]
fn closest(event: &Event, selector: &str) -> Option<Element> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    target.closest(selector).ok().flatten()
}

/// Returns the action of a card menu item.
#[must_use]
fn act_of(item: &Element) -> Option<Act> {
    item.get_attribute(ACT_ATTR).as_deref().and_then(Act::parse)
}

/// Returns whether the element is on the page and not hidden.
#[must_use]
fn is_shown(id: &str) -> bool {
    document()
        .ok()
        .and_then(|page| page.get_element_by_id(id))
        .is_some_and(|element| !element.has_attribute("hidden"))
}

/// Runs the action of the clicked menu item.
fn on_click(event: MouseEvent) {
    let (Some(button), Some(bridge), Some(session)) =
        (closest(&event, ACT_SELECTOR), bridge(), session())
    else {
        return;
    };
    let Some(act) = act_of(&button) else {
        return;
    };
    let card = &session.card;
    match act {
        Act::Move => submenu::open_move(&bridge, &session, &button),
        Act::Color => submenu::open_color(&bridge, &session, &button),
        Act::AddToEpic => epics::open(&bridge, &session, &button),
        Act::Timer => {
            bridge.close_menus();
            bridge.start_timer(card);
        }
        Act::MakeEpic => {
            bridge.close_menus();
            bridge.make_epic(card);
        }
        Act::GroupingDate => {
            bridge.close_menus();
            bridge.grouping_date(card, session.x, session.y);
        }
        Act::CopyHere => {
            bridge.close_menus();
            if let Err(error) = copy_here(&bridge, card) {
                web_sys::console::error_1(&error);
            }
        }
        Act::Copy => {
            bridge.close_menus();
            bridge.copy_dialog(card);
        }
        Act::TaskUrl => {
            bridge.close_menus();
            bridge.task_url(card);
        }
        Act::Delete => {
            bridge.close_menus();
            bridge.delete_card(card);
        }
    }
}

/// Follows the hovered item, and opens the Move or Add to epic submenu over its item.
fn on_hover(event: MouseEvent) {
    let (Some(item), Some(bridge), Some(session)) =
        (closest(&event, ACT_SELECTOR), bridge(), session())
    else {
        return;
    };
    let act = act_of(&item);
    epics::hover(&bridge, &session, &item, act);
    if act == Some(Act::Move) {
        submenu::open_move_unless_shown(&bridge, &session, &item);
    }
}

/// Closes the menu and its submenu on Escape.
fn on_key(event: KeyboardEvent) {
    if event.key() == "Escape"
        && (is_shown(MENU_ID) || is_shown(SUBMENU_ID))
        && let Some(bridge) = bridge()
    {
        bridge.close_menus();
    }
}

/// Closes the menu when a click lands outside every floating menu.
fn on_click_away(event: MouseEvent) {
    if (is_shown(MENU_ID) || is_shown(SUBMENU_ID))
        && closest(&event, POPUP_SELECTOR).is_none()
        && let Some(bridge) = bridge()
    {
        bridge.close_menus();
    }
}

/// Makes a copy of the card's task at the end of its own column.
fn copy_here(bridge: &Bridge, card: &Element) -> Result<(), JsValue> {
    // The card must sit in a list, which names the column and swimlane of the copy
    let Some(list) = card.closest(LIST_SELECTOR)? else {
        bridge.toast("Could not copy task.");
        return Ok(());
    };

    // Find the id of the swatch that matches the card's color
    let worn = card.get_attribute(COLOR_ATTR);
    let color_id = worn.and_then(|value| {
        elements(SWATCH_SELECTOR)
            .ok()?
            .into_iter()
            .find(|swatch| {
                swatch.get_attribute(SWATCH_VALUE_ATTR).as_deref() == Some(value.as_str())
            })
            .and_then(|swatch| swatch.get_attribute(SWATCH_ID_ATTR))
    });

    // Build the request body the page posts
    let name = card.get_attribute(NAME_ATTR).unwrap_or_default() + COPY_SUFFIX;
    let lane = list
        .get_attribute(LANE_ATTR)
        .filter(|lane| !lane.is_empty());
    let body = js_sys::Object::new();
    let column = list
        .get_attribute(COLUMN_ATTR)
        .map_or(JsValue::UNDEFINED, JsValue::from);
    Reflect::set(&body, &COLUMN_KEY.into(), &column)?;
    Reflect::set(
        &body,
        &LANE_KEY.into(),
        &lane.map_or(JsValue::NULL, JsValue::from),
    )?;
    Reflect::set(&body, &"name".into(), &name.into())?;
    Reflect::set(
        &body,
        &"color_id".into(),
        &color_id.map_or(JsValue::NULL, JsValue::from),
    )?;
    bridge.copy_here(&body);
    Ok(())
}
