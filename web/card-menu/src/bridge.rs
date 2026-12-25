use js_sys::{Array, Function, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, console};

/// The helper object the page hands the module, which holds every page action the menu runs.
#[derive(Clone)]
pub(crate) struct Bridge(JsValue);

impl Bridge {
    /// Wraps the helper object the page passed to the module.
    #[must_use]
    pub(crate) fn new(helpers: JsValue) -> Self {
        Self(helpers)
    }

    /// Calls the helper `name` with `args` and returns what it answers.
    fn call_value(&self, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let list = Array::new();
        for arg in args {
            list.push(arg);
        }
        Reflect::get(&self.0, &JsValue::from_str(name))
            .and_then(|helper| helper.dyn_into::<Function>())
            .and_then(|helper| helper.apply(&self.0, &list))
    }

    /// Calls the helper `name` with `args`, and logs a failure to the console.
    fn call(&self, name: &str, args: &[JsValue]) {
        if let Err(error) = self.call_value(name, args) {
            let what = JsValue::from_str(&format!("card menu helper {name} failed"));
            console::error_2(&what, &error);
        }
    }

    /// Opens `menu` at the point, after closing the other floating menus.
    pub(crate) fn place_menu(&self, menu: &Element, x: f64, y: f64) {
        self.call("placeMenu", &[menu.clone().into(), x.into(), y.into()]);
    }

    /// Closes every floating menu.
    pub(crate) fn hide_floating_menus(&self) {
        self.call("hideFloatingMenus", &[]);
    }

    /// Opens the submenu beside `button`, and fills it by calling `build` with the submenu.
    pub(crate) fn open_submenu(&self, button: &Element, build: &JsValue) {
        self.call("openSubmenu", &[button.clone().into(), build.clone()]);
    }

    /// Closes the submenu and empties it.
    pub(crate) fn hide_submenu(&self) {
        self.call("hideSubmenu", &[]);
    }

    /// Closes the submenu and then every floating menu.
    pub(crate) fn close_menus(&self) {
        self.hide_submenu();
        self.hide_floating_menus();
    }

    /// Starts loading the epics the task `task_id` may join, and returns the promise of the list.
    ///
    /// # Errors
    ///
    /// Returns an error if the helper is missing, throws, or answers anything but a promise.
    pub(crate) fn epic_choices(&self, task_id: &str) -> Result<Promise, JsValue> {
        self.call_value("epicChoices", &[task_id.into()])?
            .dyn_into::<Promise>()
    }

    /// Returns whether the page already holds its list of epics.
    pub(crate) fn epics_loaded(&self) -> bool {
        self.call_value("epicsLoaded", &[])
            .is_ok_and(|loaded| loaded.is_truthy())
    }

    /// Fills `container` with one button per choice, made by `make_button`, and a New epic row.
    pub(crate) fn append_epic_choices(
        &self,
        container: &Element,
        choices: &JsValue,
        make_button: &JsValue,
        current: Option<&str>,
        on_new: &JsValue,
    ) {
        self.call(
            "appendEpicChoices",
            &[
                container.clone().into(),
                choices.clone(),
                make_button.clone(),
                current.map_or(JsValue::UNDEFINED, JsValue::from),
                on_new.clone(),
            ],
        );
    }

    /// Creates an epic called `name`, and calls `link` with its id once it exists.
    pub(crate) fn create_epic_then(&self, name: &str, link: &JsValue) {
        self.call("createEpicThen", &[name.into(), link.clone()]);
    }

    /// Links the card to the epic and refreshes the card on the board.
    pub(crate) fn add_card_to_epic(&self, card: &Element, epic_id: &str) {
        self.call("addCardToEpic", &[card.clone().into(), epic_id.into()]);
    }

    /// Starts the timer on the card's task.
    pub(crate) fn start_timer(&self, card: &Element) {
        self.call("startTimer", &[card.clone().into()]);
    }

    /// Moves a task to the place `body` names, asking before it passes a WIP limit.
    pub(crate) fn move_task(&self, task_id: &str, body: &JsValue) {
        self.call("move", &[task_id.into(), body.clone()]);
    }

    /// Opens the Move task popover at the card.
    pub(crate) fn move_advanced(&self, card: &Element) {
        self.call("moveAdvanced", &[card.clone().into()]);
    }

    /// Gives the card the color with the id, value and label.
    pub(crate) fn recolor(&self, card: &Element, color_id: &str, value: &str, label: &str) {
        self.call(
            "recolor",
            &[
                card.clone().into(),
                color_id.into(),
                value.into(),
                label.into(),
            ],
        );
    }

    /// Makes a copy of a task from `body`, asking before it passes a WIP limit.
    pub(crate) fn copy_here(&self, body: &JsValue) {
        self.call("copyHere", std::slice::from_ref(body));
    }

    /// Opens the grouping date dialog for the card at the point.
    pub(crate) fn grouping_date(&self, card: &Element, x: f64, y: f64) {
        self.call("groupingDate", &[card.clone().into(), x.into(), y.into()]);
    }

    /// Opens the Copy task dialog for the card.
    pub(crate) fn copy_dialog(&self, card: &Element) {
        self.call("copyDialog", &[card.clone().into()]);
    }

    /// Copies the card's task address to the clipboard.
    pub(crate) fn task_url(&self, card: &Element) {
        self.call("taskUrl", &[card.clone().into()]);
    }

    /// Turns the card's task into an epic.
    pub(crate) fn make_epic(&self, card: &Element) {
        self.call("makeEpic", &[card.clone().into()]);
    }

    /// Asks before it deletes the card's task.
    pub(crate) fn delete_card(&self, card: &Element) {
        self.call("deleteCard", &[card.clone().into()]);
    }

    /// Shows a toast with `message`.
    pub(crate) fn toast(&self, message: &str) {
        self.call("toast", &[message.into()]);
    }
}
