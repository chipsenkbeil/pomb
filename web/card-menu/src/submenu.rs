use std::any::Any;
use std::cell::RefCell;

use js_sys::Reflect;
use leptos::mount;
use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, HtmlElement, console};

use crate::bridge::Bridge;
use crate::{
    COLOR_ATTR, COLUMN_ATTR, COLUMN_KEY, DONE_SELECTOR, LANE_ATTR, LANE_KEY, LIST_SELECTOR,
    SUBMENU_ID, SWATCH_BG_ATTR, SWATCH_ID_ATTR, SWATCH_LABEL_ATTR, SWATCH_VALUE_ATTR, Session,
    TASK_ATTR, document, elements,
};

/// Attribute that tells which submenu the shared submenu element holds.
pub(crate) const FOR_ATTR: &str = "data-for";

/// Value of [`FOR_ATTR`] while the Move submenu is open.
pub(crate) const MOVE_FOR: &str = "move";

/// Class the shared submenu element carries while it lists colors.
const COLOR_CLASS: &str = "card-sub--color";

/// Selector of the cards in a list.
const CARD_SELECTOR: &str = ".task-card";

/// Selector of the column headers in board order.
const HEADER_SELECTOR: &str = "#column-headers-row .columnHeader";

/// Selector of the color swatches the board page carries.
const COLOR_SELECTOR: &str = "#board-colors span[data-id]";

/// Fallback background of a color row whose swatch names none.
const FALLBACK_BACKGROUND: &str = "#fff";

/// Markup of the Move right icon.
const RIGHT_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 8h11M9.5 4l4 4-4 4"/></svg>"#;

/// Markup of the Move to top icon.
const TOP_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M8 14V5M4.5 8.5L8 5l3.5 3.5M3 2h10"/></svg>"#;

/// Markup of the Move to bottom icon.
const BOTTOM_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2v9M4.5 7.5L8 11l3.5-3.5M3 14h10"/></svg>"#;

/// Markup of the Move advanced icon.
const ADVANCED_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M9 2.5h4.5V7M13.5 2.5L7.5 8.5"/><path d="M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3"/></svg>"#;

thread_local! {
    /// The mounted view of the submenu now open, dropped when the next one opens.
    static MOUNTED: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
}

/// A way the Move submenu moves a card.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum MoveKind {
    /// To the next column on the right.
    Right,
    /// To the top of the same column.
    Top,
    /// To the bottom of the same column.
    Bottom,
    /// Through the Move task popover.
    Advanced,
}

impl MoveKind {
    /// Returns the `data-card-sub` value of the row.
    #[must_use]
    fn attr(self) -> &'static str {
        match self {
            Self::Right => "move-right",
            Self::Top => "move-top",
            Self::Bottom => "move-bottom",
            Self::Advanced => "move-advanced",
        }
    }

    /// Returns the text of the row.
    #[must_use]
    fn label(self) -> &'static str {
        match self {
            Self::Right => "Move right",
            Self::Top => "Move to top",
            Self::Bottom => "Move to bottom",
            Self::Advanced => "Move advanced",
        }
    }

    /// Returns the markup of the row's icon.
    #[must_use]
    fn icon(self) -> &'static str {
        match self {
            Self::Right => RIGHT_ICON,
            Self::Top => TOP_ICON,
            Self::Bottom => BOTTOM_ICON,
            Self::Advanced => ADVANCED_ICON,
        }
    }
}

/// One row of the Move submenu.
struct MoveRow {
    /// What the row does.
    kind: MoveKind,
    /// The column a Move right row moves to.
    column_id: Option<String>,
}

/// One row of the Color submenu.
struct ColorRow {
    /// The id of the color, which the server stores on the task.
    id: String,
    /// The value the card carries as a class suffix.
    value: String,
    /// The text of the row.
    label: String,
    /// The background of the row.
    background: String,
    /// Whether the card wears this color now.
    current: bool,
}

/// Returns what the open submenu holds, `None` while it is hidden.
#[must_use]
pub(crate) fn shown_kind() -> Option<String> {
    let submenu = document().ok()?.get_element_by_id(SUBMENU_ID)?;
    if submenu.has_attribute("hidden") {
        return None;
    }
    submenu.get_attribute(FOR_ATTR)
}

/// Opens the Move submenu beside `button` unless it is already open.
pub(crate) fn open_move_unless_shown(bridge: &Bridge, session: &Session, button: &Element) {
    if shown_kind().as_deref() != Some(MOVE_FOR) {
        open_move(bridge, session, button);
    }
}

/// Keeps `value` alive until the next submenu opens.
pub(crate) fn keep(value: Box<dyn Any>) {
    MOUNTED.with(|slot| *slot.borrow_mut() = Some(value));
}

/// Opens the Move submenu beside `button`.
pub(crate) fn open_move(bridge: &Bridge, session: &Session, button: &Element) {
    let rows = match move_rows(&session.card) {
        Ok(rows) => rows,
        Err(error) => return console::error_1(&error),
    };
    let helpers = bridge.clone();
    let card = session.card.clone();
    let build = Closure::once_into_js(move |submenu: Element| {
        if let Err(error) = submenu.set_attribute(FOR_ATTR, MOVE_FOR) {
            console::error_1(&error);
        }
        mount_view(&submenu, move || {
            rows.into_iter()
                .map(|row| move_button(helpers.clone(), card.clone(), row))
                .collect_view()
        });
    });
    bridge.open_submenu(button, &build);
}

/// Opens the Color submenu beside `button`.
pub(crate) fn open_color(bridge: &Bridge, session: &Session, button: &Element) {
    let rows = match color_rows(&session.card) {
        Ok(rows) => rows,
        Err(error) => return console::error_1(&error),
    };
    let helpers = bridge.clone();
    let card = session.card.clone();
    let build = Closure::once_into_js(move |submenu: Element| {
        if let Err(error) = submenu.class_list().add_1(COLOR_CLASS) {
            console::error_1(&error);
        }
        mount_view(&submenu, move || {
            rows.into_iter()
                .map(|row| color_button(helpers.clone(), card.clone(), row))
                .collect_view()
        });
    });
    bridge.open_submenu(button, &build);
}

/// Mounts `view` into `submenu` and keeps its handle until the next submenu opens.
fn mount_view<F, V>(submenu: &Element, view: F)
where
    F: FnOnce() -> V + 'static,
    V: IntoView + 'static,
{
    let Ok(parent) = submenu.clone().dyn_into::<HtmlElement>() else {
        return;
    };
    keep(Box::new(mount::mount_to(parent, view)));
}

/// Lists the rows of the Move submenu for `card`.
fn move_rows(card: &Element) -> Result<Vec<MoveRow>, JsValue> {
    let mut rows = Vec::new();
    if card.closest(DONE_SELECTOR)?.is_none() {
        let headers = elements(HEADER_SELECTOR)?;
        let current = column_of(card);
        let next = current
            .as_deref()
            .and_then(|id| {
                headers
                    .iter()
                    .position(|header| header.get_attribute(COLUMN_ATTR).as_deref() == Some(id))
            })
            .and_then(|index| headers.get(index + 1));
        if let Some(header) = next {
            rows.push(MoveRow {
                kind: MoveKind::Right,
                column_id: header.get_attribute(COLUMN_ATTR),
            });
        }
        rows.push(MoveRow {
            kind: MoveKind::Top,
            column_id: None,
        });
        rows.push(MoveRow {
            kind: MoveKind::Bottom,
            column_id: None,
        });
    }
    rows.push(MoveRow {
        kind: MoveKind::Advanced,
        column_id: None,
    });
    Ok(rows)
}

/// Lists the rows of the Color submenu for `card`.
fn color_rows(card: &Element) -> Result<Vec<ColorRow>, JsValue> {
    let worn = card.get_attribute(COLOR_ATTR);
    let rows = elements(COLOR_SELECTOR)?
        .iter()
        .map(|swatch| {
            let value = swatch.get_attribute(SWATCH_VALUE_ATTR).unwrap_or_default();
            let label = swatch
                .get_attribute(SWATCH_LABEL_ATTR)
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| value.clone());
            let background = swatch
                .get_attribute(SWATCH_BG_ATTR)
                .filter(|background| !background.is_empty())
                .unwrap_or_else(|| FALLBACK_BACKGROUND.to_owned());
            ColorRow {
                id: swatch.get_attribute(SWATCH_ID_ATTR).unwrap_or_default(),
                current: worn.as_deref() == Some(value.as_str()),
                value,
                label,
                background,
            }
        })
        .collect();
    Ok(rows)
}

/// Builds one Move submenu button.
fn move_button(bridge: Bridge, card: Element, row: MoveRow) -> impl IntoView {
    let MoveRow { kind, column_id } = row;
    let sub = kind.attr();
    let label = kind.label();
    let icon = kind.icon();
    let column_attr = column_id.clone();
    view! {
        <button
            type="button"
            data-card-sub=sub
            data-column-id=column_attr
            on:click=move |_| {
                bridge.close_menus();
                if let Err(error) = run_move(&bridge, &card, kind, column_id.as_deref()) {
                    console::error_1(&error);
                }
            }
        >
            <span class="menu-item-icon" aria-hidden="true" inner_html=icon></span>
            {label}
        </button>
    }
}

/// Builds one Color submenu button.
fn color_button(bridge: Bridge, card: Element, row: ColorRow) -> impl IntoView {
    let ColorRow {
        id,
        value,
        label,
        background,
        current,
    } = row;
    let (color_id, color_value, color_label) = (id.clone(), value.clone(), label.clone());
    let text = label.clone();
    view! {
        <button
            type="button"
            data-card-sub="color"
            data-color-id=id
            data-color-value=value
            data-color-label=label
            class=("card-color-current", current)
            style:background-color=background
            on:click=move |_| {
                bridge.close_menus();
                bridge.recolor(&card, &color_id, &color_value, &color_label);
            }
        >
            {text}
        </button>
    }
}

/// Runs the move a Move submenu row names for `card`.
fn run_move(
    bridge: &Bridge,
    card: &Element,
    kind: MoveKind,
    column_id: Option<&str>,
) -> Result<(), JsValue> {
    // The advanced move is a page dialog and needs no target
    if kind == MoveKind::Advanced {
        bridge.move_advanced(card);
        return Ok(());
    }

    // Pick the target column, and the list of it in the card's own swimlane when it has one
    let own_column = column_of(card);
    let Some(column) = column_id.or(own_column.as_deref()) else {
        return Ok(());
    };
    let own_lane = card
        .closest(LIST_SELECTOR)?
        .and_then(|list| non_empty(&list, LANE_ATTR));
    let lists: Vec<Element> = elements(LIST_SELECTOR)?
        .into_iter()
        .filter(|list| list.get_attribute(COLUMN_ATTR).as_deref() == Some(column))
        .collect();
    let target = lists
        .iter()
        .find(|list| own_lane.is_some() && non_empty(list, LANE_ATTR) == own_lane)
        .or(lists.first());
    let lane = target.map_or(own_lane, |list| non_empty(list, LANE_ATTR));

    // Build the request body: Top goes to position 0, Bottom to the end of the list
    let body = js_sys::Object::new();
    Reflect::set(&body, &COLUMN_KEY.into(), &column.into())?;
    Reflect::set(
        &body,
        &LANE_KEY.into(),
        &lane.map_or(JsValue::NULL, JsValue::from),
    )?;
    if kind != MoveKind::Right {
        let count = match (target, kind) {
            (Some(list), MoveKind::Bottom) => list.query_selector_all(CARD_SELECTOR)?.length(),
            _ => 0,
        };
        Reflect::set(&body, &"position".into(), &count.into())?;
    }
    let task_id = card.get_attribute(TASK_ATTR).unwrap_or_default();
    bridge.move_task(&task_id, &body);
    Ok(())
}

/// Returns the id of the column whose list holds `card`.
#[must_use]
fn column_of(card: &Element) -> Option<String> {
    let list = card.closest(LIST_SELECTOR).ok().flatten()?;
    list.get_attribute(COLUMN_ATTR)
}

/// Returns the attribute `name` of `element` unless it is missing or empty.
#[must_use]
fn non_empty(element: &Element, name: &str) -> Option<String> {
    element
        .get_attribute(name)
        .filter(|value| !value.is_empty())
}
