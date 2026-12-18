use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{ColumnRow, ColumnStage};
use crate::permissions::StandardKey;

/// The board config bag key that holds the column rules.
pub const CONFIG_KEY: &str = "column_rules";

/// The label that locks a task when a board stores no list of its own.
const DEFAULT_LOCKED_LABEL: &str = "needs:human";

/// The most labels, sections or field keys one list may hold.
const MAX_ITEMS: usize = 20;

/// The most characters one label, section or field key may hold.
const MAX_ITEM_CHARS: usize = 100;

/// What a board enforces about its columns and its locked tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ColumnRules {
    /// Labels that lock a task: a token without `tasks.edit_locked` cannot move, edit or otherwise
    /// write a task that carries one, and the owner's browser session can. Absent means
    /// `["needs:human"]`, and an empty list locks nothing.
    #[serde(default = "default_locked_labels")]
    pub locked_labels: Vec<String>,
    /// The entry rule of each column, by column id. A column with no entry takes any task.
    #[serde(default)]
    pub columns: BTreeMap<String, EntryRule>,
    /// Where each agent role may move a task: by role id, then by the id of the column the task
    /// leaves, the ids of the columns it may enter. A token issued as a role is held to it on
    /// every move. A role or a column with no entry is not limited, and neither is the owner's
    /// browser session or a token with no role. Absent means the standard moves of the standard
    /// roles, and an empty map limits no role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_moves: Option<RoleMoves>,
    /// Role ids refused every move out of a column the rules give them no entry for.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub closed_roles: BTreeSet<String>,
    /// Rules that strip labels from a task when it moves between columns. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub label_moves: Vec<LabelMove>,
}

/// One rule that strips labels from a task when it changes column.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelMove {
    /// Ids of the columns a task leaves for the rule to apply. Empty means any column.
    #[serde(default)]
    pub from: Vec<String>,
    /// Ids of the columns a task enters for the rule to apply. Empty means any column, unless
    /// `into_done` is set.
    #[serde(default)]
    pub to: Vec<String>,
    /// Whether entering any column the board marks Done also applies the rule.
    #[serde(default)]
    pub into_done: bool,
    /// The labels to strip: a label, or a prefix ending in `*` such as `needs:*`. The match
    /// ignores case and surrounding space.
    #[serde(default)]
    pub strip: Vec<String>,
}

/// The ids of the columns each role may move a task into, by role id, then by the id of the
/// column it leaves.
pub type RoleMoves = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// The columns of a board and the id of the one it marks as Blocked.
#[derive(Copy, Clone, Debug)]
pub struct ColumnLayout<'a> {
    /// The columns of the board.
    pub columns: &'a [ColumnRow],
    /// The id of the Blocked column, if the board marks one.
    pub blocked: Option<&'a str>,
}

/// What a task must have to enter one column, or to be edited while it sits there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EntryRule {
    /// Markdown headings the description must hold, each with text under it. The match ignores
    /// case, heading level and a trailing colon.
    #[serde(default)]
    pub sections: Vec<String>,
    /// The fewest outcomes (subtasks) the task must hold.
    #[serde(default)]
    pub outcomes_min: Option<u32>,
    /// The most outcomes (subtasks) the task may hold.
    #[serde(default)]
    pub outcomes_max: Option<u32>,
    /// Keys of the board fields the task must have a value for.
    #[serde(default)]
    pub fields: Vec<String>,
    /// Keys of the board fields the task must have no value for. A blank text, an empty list, a
    /// null and a false checkbox count as no value. A write refuses a task that
    /// holds a value for one of them, which covers creating a task here, moving, restoring or
    /// converting one in, answering a question that moves one here, and bulk moves of those. A
    /// field edit is refused only when it sets a forbidden field the task did not already hold,
    /// so a task that held the value before may still be edited. A waiting task that holds a
    /// forbidden field stays in Waiting when its blockers clear.
    #[serde(default)]
    pub forbidden_fields: Vec<String>,
    /// Whether the outcomes (subtasks) of a task sitting here are locked: adding, renaming,
    /// reordering and deleting them needs `outcomes.edit_locked`. Ticking and a subtask's due
    /// date stay open.
    #[serde(default)]
    pub outcomes_locked: bool,
}

/// Returns the locked labels of a board that stores none.
#[must_use]
fn default_locked_labels() -> Vec<String> {
    vec![DEFAULT_LOCKED_LABEL.to_string()]
}

impl Default for ColumnRules {
    fn default() -> Self {
        Self {
            locked_labels: default_locked_labels(),
            columns: BTreeMap::new(),
            role_moves: None,
            closed_roles: BTreeSet::new(),
            label_moves: Vec::new(),
        }
    }
}

impl EntryRule {
    /// Reports whether the rule asks for nothing.
    fn is_empty(&self) -> bool {
        self.sections.is_empty()
            && self.outcomes_min.is_none()
            && self.outcomes_max.is_none()
            && self.fields.is_empty()
            && self.forbidden_fields.is_empty()
            && !self.outcomes_locked
    }
}

impl ColumnRules {
    /// Reads the rules out of a board's config bag, falling back to the defaults when the bag
    /// holds none or holds something unreadable.
    #[must_use]
    pub fn from_config(config_json: &str) -> Self {
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(config_json)
            .ok()
            .and_then(|mut bag| bag.remove(CONFIG_KEY))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Removes `field_key` from every entry rule, dropping a rule that then asks for nothing.
    fn drop_field(&mut self, field_key: &str) {
        for rule in self.columns.values_mut() {
            rule.fields.retain(|key| key != field_key);
            rule.forbidden_fields.retain(|key| key != field_key);
        }
        self.columns.retain(|_, rule| !rule.is_empty());
    }

    /// Returns the rules as the value to store under [`CONFIG_KEY`].
    #[must_use]
    pub fn to_config_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// Returns the entry rule of `column_id`, if the column has one.
    #[must_use]
    pub fn rule_for(&self, column_id: &str) -> Option<&EntryRule> {
        self.columns.get(column_id)
    }

    /// Reports whether any of `labels` locks a task. Labels match ignoring case and surrounding
    /// space.
    #[must_use]
    pub fn locks(&self, labels: &[String]) -> bool {
        labels.iter().any(|label| {
            let label = label.trim().to_lowercase();
            self.locked_labels
                .iter()
                .any(|locked| locked.trim().to_lowercase() == label)
        })
    }

    /// Renames the label `old` to `new` in the locked labels and in the labels each label move
    /// strips, and returns whether any list changed. Entries match ignoring surrounding space,
    /// and also ignoring case when `fold_case` is set, which the caller sets once no task keeps
    /// another spelling of `old`. A prefix pattern ending in `*` stays as written.
    pub fn rename_label(&mut self, old: &str, new: &str, fold_case: bool) -> bool {
        let mut changed = rename_in(&mut self.locked_labels, old, new, fold_case);
        for rule in &mut self.label_moves {
            changed |= rename_in(&mut rule.strip, old, new, fold_case);
        }
        changed
    }

    /// Drops the label from the locked labels and from the labels each label move strips, and
    /// returns whether any list changed. Entries match as [`ColumnRules::rename_label`] does, and
    /// a prefix pattern ending in `*` stays as written.
    pub fn remove_label(&mut self, label: &str, fold_case: bool) -> bool {
        let mut changed = remove_in(&mut self.locked_labels, label, fold_case);
        for rule in &mut self.label_moves {
            changed |= remove_in(&mut rule.strip, label, fold_case);
        }
        changed
    }

    /// Returns the labels of `labels` that a move from column `from` to column `to` strips, in
    /// their order. `to_is_done` says whether the board marks `to` as a Done column. A rule that
    /// lists no `from` applies to any column the task leaves, and a rule applies to the column it
    /// enters when `to` lists it, or `into_done` is set and it is a Done column, or both lists are
    /// empty and `into_done` is off.
    #[must_use]
    pub fn strips(&self, from: &str, to: &str, to_is_done: bool, labels: &[String]) -> Vec<String> {
        let patterns: Vec<String> = self
            .label_moves
            .iter()
            .filter(|rule| rule.from.is_empty() || rule.from.iter().any(|id| id == from))
            .filter(|rule| {
                let listed = rule.to.iter().any(|id| id == to);
                if rule.into_done {
                    listed || to_is_done
                } else {
                    listed || rule.to.is_empty()
                }
            })
            .flat_map(|rule| rule.strip.iter())
            .map(|pattern| pattern.trim().to_lowercase())
            .collect();
        labels
            .iter()
            .filter(|label| {
                let label = label.trim().to_lowercase();
                patterns
                    .iter()
                    .any(|pattern| match pattern.strip_suffix('*') {
                        Some(prefix) => label.starts_with(prefix),
                        None => label == *pattern,
                    })
            })
            .cloned()
            .collect()
    }

    /// Returns the label move rules with every column id that is not in `column_ids` removed. A
    /// rule whose `from` list loses all its columns, or whose `to` list does without `into_done`
    /// set, is dropped, so it never widens to any column.
    #[must_use]
    pub fn label_moves_within(&self, column_ids: &BTreeSet<&str>) -> Vec<LabelMove> {
        self.label_moves
            .iter()
            .filter_map(|rule| {
                let keep = |ids: &[String]| -> Vec<String> {
                    ids.iter()
                        .filter(|id| column_ids.contains(id.as_str()))
                        .cloned()
                        .collect()
                };
                let from = keep(&rule.from);
                let to = keep(&rule.to);
                let emptied = (from.is_empty() && !rule.from.is_empty())
                    || (to.is_empty() && !rule.to.is_empty() && !rule.into_done);
                (!emptied).then(|| LabelMove {
                    from,
                    to,
                    ..rule.clone()
                })
            })
            .collect()
    }

    /// Returns the ids of the columns a token issued as role `role_id`, which stands for the
    /// `standard` role if it stands for one, may move a task into from column `from`, or
    /// [`None`] when the board does not limit that move. A board that stores no moves of its own
    /// gives the standard roles the standard moves, wherever `columns` holds the stages they name.
    #[must_use]
    pub fn role_targets(
        &self,
        role_id: &str,
        standard: Option<StandardKey>,
        from: &str,
        layout: ColumnLayout<'_>,
    ) -> Option<BTreeSet<String>> {
        match &self.role_moves {
            Some(moves) => moves.get(role_id)?.get(from).cloned(),
            None => standard_targets(standard, from, layout),
        }
    }

    /// Reports whether the rules refuse role `role_id` every move out of a column they give it no
    /// entry for.
    #[must_use]
    pub fn is_closed(&self, role_id: &str) -> bool {
        self.closed_roles.contains(role_id)
    }

    /// Returns the moves in force for each of `roles`, given as an id and the standard role it
    /// stands for: what the board stores, or the standard moves when it stores none.
    #[must_use]
    pub fn effective_role_moves(
        &self,
        roles: &[(&str, Option<StandardKey>)],
        layout: ColumnLayout<'_>,
    ) -> RoleMoves {
        let mut moves = RoleMoves::new();
        for (role_id, standard) in roles {
            for column in layout.columns {
                if let Some(targets) = self.role_targets(role_id, *standard, &column.id, layout) {
                    moves
                        .entry((*role_id).to_string())
                        .or_default()
                        .insert(column.id.clone(), targets);
                }
            }
        }
        moves
    }

    /// Returns the rules cleaned up: every list trimmed and deduplicated, and a column whose rule
    /// asks for nothing dropped.
    ///
    /// # Errors
    ///
    /// Returns the reason when a column id or a field key is not one of the board's, a field is
    /// both required and forbidden in one column, a list
    /// holds too many items or an item is too long, the fewest outcomes exceed the most, or a role
    /// move names a role that is not one of the account's, or a label move names an unknown
    /// column, strips no label, names no `from` or `to` column and not `into_done`, or is one of
    /// more than 20.
    pub fn validated(
        mut self,
        column_ids: &BTreeSet<&str>,
        field_keys: &BTreeSet<&str>,
        role_ids: &BTreeSet<&str>,
    ) -> Result<Self, String> {
        self.locked_labels = clean_list("locked_labels", &self.locked_labels)?;
        let mut columns = BTreeMap::new();
        for (column_id, mut rule) in self.columns {
            if !column_ids.contains(column_id.as_str()) {
                return Err(format!("unknown column \"{column_id}\""));
            }
            rule.sections = clean_list("sections", &rule.sections)?;
            rule.fields = clean_list("fields", &rule.fields)?;
            rule.forbidden_fields = clean_list("forbidden_fields", &rule.forbidden_fields)?;
            if let Some(key) = rule
                .fields
                .iter()
                .chain(&rule.forbidden_fields)
                .find(|key| !field_keys.contains(key.as_str()))
            {
                return Err(format!("unknown field \"{key}\""));
            }
            if let Some(key) = rule
                .fields
                .iter()
                .find(|key| rule.forbidden_fields.contains(key))
            {
                return Err(format!(
                    "field \"{key}\" is both required and forbidden for column \"{column_id}\""
                ));
            }
            if let (Some(min), Some(max)) = (rule.outcomes_min, rule.outcomes_max)
                && min > max
            {
                return Err(format!(
                    "outcomes_min {min} is above outcomes_max {max} for column \"{column_id}\""
                ));
            }
            if !rule.is_empty() {
                columns.insert(column_id, rule);
            }
        }
        self.columns = columns;
        self.role_moves = self
            .role_moves
            .map(|moves| clean_role_moves(moves, column_ids, role_ids))
            .transpose()?;
        if let Some(role_id) = self
            .closed_roles
            .iter()
            .find(|role_id| !role_ids.contains(role_id.as_str()))
        {
            return Err(format!("unknown role \"{role_id}\""));
        }
        if self.label_moves.len() > MAX_ITEMS {
            return Err(format!("label_moves holds at most {MAX_ITEMS} entries"));
        }
        for rule in &mut self.label_moves {
            rule.from = clean_list("label_moves from", &rule.from)?;
            rule.to = clean_list("label_moves to", &rule.to)?;
            rule.strip = clean_list("label_moves strip", &rule.strip)?;
            if let Some(id) = rule
                .from
                .iter()
                .chain(&rule.to)
                .find(|id| !column_ids.contains(id.as_str()))
            {
                return Err(format!("unknown column \"{id}\""));
            }
            if rule.strip.is_empty() {
                return Err("a label move needs at least one label to strip".to_string());
            }
            if rule.from.is_empty() && rule.to.is_empty() && !rule.into_done {
                return Err(
                    "a label move needs a from column, a to column or into_done".to_string()
                );
            }
        }
        Ok(self)
    }
}

/// A standard role, the stage it moves tasks out of and the stages it may move them into.
struct StandardMove {
    /// The standard role that holds the move.
    role: StandardKey,
    /// The stage the role moves a task out of.
    from: Stage,
    /// The stages the role may move it into.
    to: &'static [Stage],
}

/// A step of the pull model, which a board's columns stand in for.
#[derive(Copy, Clone)]
enum Stage {
    /// A column whose stage is In Progress.
    InProgress,
    /// A column whose stage is Review.
    Review,
    /// A column whose stage is Verify.
    Verify,
    /// A column whose stage is Release.
    Release,
    /// A column whose stage is Ready.
    Ready,
    /// The column the board marks as Blocked.
    Blocked,
    /// A column that stamps completion.
    Done,
}

impl Stage {
    /// Reports whether `column` is this stage on a board laid out as `layout`.
    fn is(self, column: &ColumnRow, layout: ColumnLayout<'_>) -> bool {
        match self {
            Self::InProgress => column.stage == Some(ColumnStage::InProgress),
            Self::Review => column.stage == Some(ColumnStage::Review),
            Self::Verify => column.stage == Some(ColumnStage::Verify),
            Self::Release => column.stage == Some(ColumnStage::Release),
            Self::Ready => column.stage == Some(ColumnStage::Ready),
            Self::Blocked => layout.blocked == Some(column.id.as_str()),
            Self::Done => column.is_done,
        }
    }
}

/// The moves the standard roles hold on a board that stores none: each role may send a task
/// onward, back to Ready or to Blocked, and no further.
const STANDARD_MOVES: &[StandardMove] = &[
    StandardMove {
        role: StandardKey::Implementer,
        from: Stage::InProgress,
        to: &[Stage::Review, Stage::Ready, Stage::Blocked],
    },
    StandardMove {
        role: StandardKey::Reviewer,
        from: Stage::Review,
        to: &[Stage::Verify, Stage::Ready, Stage::Blocked],
    },
    StandardMove {
        role: StandardKey::Verifier,
        from: Stage::Verify,
        to: &[Stage::Release, Stage::Ready, Stage::Blocked],
    },
    StandardMove {
        role: StandardKey::Release,
        from: Stage::Release,
        to: &[Stage::Done, Stage::Ready, Stage::Blocked],
    },
];

/// Returns the columns the standard role `key` may move a task into from `from`, or
/// [`None`] when the role stands for no standard role, or no column of the board holds the stage
/// it works.
/// Out of another column the role may pull a task into its own stage, or send it to Ready or
/// Blocked, so two permitted moves never add up to one it may not make.
fn standard_targets(
    key: Option<StandardKey>,
    from: &str,
    layout: ColumnLayout<'_>,
) -> Option<BTreeSet<String>> {
    let standard = STANDARD_MOVES
        .iter()
        .find(|standard| Some(standard.role) == key)?;
    let leaving_own_stage = layout
        .columns
        .iter()
        .find(|column| column.id == from)
        .map(|column| standard.from.is(column, layout))?;
    if !layout
        .columns
        .iter()
        .any(|column| standard.from.is(column, layout))
    {
        return None;
    }
    let onward: &[Stage] = if leaving_own_stage {
        standard.to
    } else {
        &[standard.from, Stage::Ready, Stage::Blocked]
    };
    let targets: BTreeSet<String> = layout
        .columns
        .iter()
        .filter(|column| column.id != from)
        .filter(|column| onward.iter().any(|stage| stage.is(column, layout)))
        .map(|column| column.id.clone())
        .collect();
    (!targets.is_empty()).then_some(targets)
}

/// Returns `moves` without the role that has no entry, refusing a role or a column that is not
/// among `role_ids` and `column_ids`.
fn clean_role_moves(
    moves: RoleMoves,
    column_ids: &BTreeSet<&str>,
    role_ids: &BTreeSet<&str>,
) -> Result<RoleMoves, String> {
    let mut clean = RoleMoves::new();
    for (role_id, by_column) in moves {
        if !role_ids.contains(role_id.as_str()) {
            return Err(format!("unknown role \"{role_id}\""));
        }
        let named = by_column
            .iter()
            .flat_map(|(from, targets)| std::iter::once(from).chain(targets));
        for column_id in named {
            if !column_ids.contains(column_id.as_str()) {
                return Err(format!("unknown column \"{column_id}\""));
            }
        }
        if !by_column.is_empty() {
            clean.insert(role_id, by_column);
        }
    }
    Ok(clean)
}

/// Trims and dedupes `items`, refusing too many or an over-long one, naming the list `name`.
fn clean_list(name: &str, items: &[String]) -> Result<Vec<String>, String> {
    let mut clean: Vec<String> = Vec::new();
    for item in items {
        let item = item.trim();
        if item.is_empty() || clean.iter().any(|seen| seen == item) {
            continue;
        }
        if item.chars().count() > MAX_ITEM_CHARS {
            return Err(format!(
                "{name} entries are at most {MAX_ITEM_CHARS} characters"
            ));
        }
        clean.push(item.to_string());
    }
    if clean.len() > MAX_ITEMS {
        return Err(format!("{name} holds at most {MAX_ITEMS} entries"));
    }
    Ok(clean)
}

/// Drops each entry of `list` that names `label` and returns whether the list changed.
fn remove_in(list: &mut Vec<String>, label: &str, fold_case: bool) -> bool {
    let key = |label: &str| label.trim().to_lowercase();
    let names_label = |entry: &String| {
        !entry.trim().ends_with('*')
            && if fold_case {
                key(entry) == key(label)
            } else {
                entry.trim() == label.trim()
            }
    };
    let before = list.len();
    list.retain(|entry| !names_label(entry));
    list.len() != before
}

/// Replaces each entry of `list` that names `old` with `new`, dropping a replacement that
/// `list` already holds, and returns whether the list changed.
fn rename_in(list: &mut Vec<String>, old: &str, new: &str, fold_case: bool) -> bool {
    let key = |label: &str| label.trim().to_lowercase();
    let same = |a: &str, b: &str| {
        if fold_case {
            key(a) == key(b)
        } else {
            a.trim() == b.trim()
        }
    };
    let new_key = key(new);
    let names_old = |entry: &String| !entry.trim().ends_with('*') && same(entry, old);
    if !list.iter().any(names_old) {
        return false;
    }
    let mut renamed: Vec<String> = Vec::with_capacity(list.len());
    for entry in list.drain(..) {
        let entry = if names_old(&entry) {
            new.to_string()
        } else {
            entry
        };
        let repeats = key(&entry) == new_key && renamed.iter().any(|kept| key(kept) == new_key);
        if !repeats {
            renamed.push(entry);
        }
    }
    *list = renamed;
    true
}

/// Returns `config_json` with `field_key` removed from every entry rule, or [`None`] when no rule
/// names the field.
#[must_use]
pub fn config_without_field(config_json: &str, field_key: &str) -> Option<String> {
    let mut bag: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(config_json).ok()?;
    let mut rules: ColumnRules = serde_json::from_value(bag.get(CONFIG_KEY)?.clone()).ok()?;
    if !rules.columns.values().any(|rule| {
        rule.fields
            .iter()
            .chain(&rule.forbidden_fields)
            .any(|key| key == field_key)
    }) {
        return None;
    }
    rules.drop_field(field_key);
    bag.insert(CONFIG_KEY.to_string(), rules.to_config_value());
    serde_json::to_string(&bag).ok()
}

/// How a description holds one section.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Section {
    /// When no heading carries the section's name.
    Missing,
    /// The heading is there with nothing under it.
    Empty,
    /// Text or a subheading follows the heading.
    Filled,
}

/// Lists, as sentences, what keeps a task from meeting `rule`: `description` is its markdown,
/// `outcomes` the number of subtasks and `fields` its custom field values.
#[must_use]
pub fn violations(
    rule: &EntryRule,
    description: &str,
    outcomes: usize,
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Vec<String> {
    let mut found = Vec::new();
    for name in &rule.sections {
        match section_in(description, name) {
            Section::Missing => found.push(format!("the description needs a \"{name}\" section")),
            Section::Empty => found.push(format!("the \"{name}\" section is empty")),
            Section::Filled => {}
        }
    }
    if let Some(min) = rule.outcomes_min
        && outcomes < min as usize
    {
        found.push(format!(
            "the task needs at least {min} outcomes and has {outcomes}"
        ));
    }
    if let Some(max) = rule.outcomes_max
        && outcomes > max as usize
    {
        found.push(format!(
            "the task may have at most {max} outcomes and has {outcomes}"
        ));
    }
    for key in &rule.fields {
        if fields.get(key).is_none_or(is_blank) {
            found.push(format!("the field \"{key}\" needs a value"));
        }
    }
    for key in &rule.forbidden_fields {
        if fields
            .get(key)
            .is_some_and(|value| !is_blank(value) && *value != serde_json::Value::Bool(false))
        {
            found.push(format!("the field \"{key}\" must have no value"));
        }
    }
    found
}

/// Reports whether a field value holds nothing: null, blank text or an empty list.
#[must_use]
fn is_blank(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(text) => text.trim().is_empty(),
        serde_json::Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

/// Reports how `description` holds the section `name`.
#[must_use]
fn section_in(description: &str, name: &str) -> Section {
    let wanted = name.trim().to_lowercase();
    let mut found = Section::Missing;
    let mut open_level = None;
    let mut fence = false;
    for line in description.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
        }
        let heading = if fence { None } else { heading_of(trimmed) };
        match (heading, open_level) {
            (Some((level, text)), _) if open_level.is_none_or(|open| level <= open) => {
                open_level = (text.to_lowercase() == wanted).then_some(level);
                if open_level.is_some() && found == Section::Missing {
                    found = Section::Empty;
                }
            }
            (None, Some(_)) if !trimmed.is_empty() => return Section::Filled,
            (Some(_), Some(_)) => return Section::Filled,
            _ => {}
        }
    }
    found
}

/// Returns the level and text of a markdown heading line, [`None`] for any other line.
#[must_use]
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let text = &line[level..];
    if !text.is_empty() && !text.starts_with(char::is_whitespace) {
        return None;
    }
    Some((
        level,
        text.trim()
            .trim_end_matches('#')
            .trim_end()
            .trim_end_matches(':'),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> EntryRule {
        EntryRule {
            sections: vec!["Done when".to_string()],
            ..EntryRule::default()
        }
    }

    fn none() -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }

    mod violations {
        use super::*;

        #[test]
        fn should_name_a_missing_section() {
            let found = violations(&rule(), "just text", 0, &none());
            assert_eq!(found, vec!["the description needs a \"Done when\" section"]);
        }

        #[test]
        fn should_accept_a_filled_section_at_any_level_and_case() {
            let found = violations(&rule(), "intro\n\n### done WHEN:\n- ships\n", 0, &none());
            assert!(found.is_empty(), "{found:?}");
        }

        #[test]
        fn should_refuse_an_empty_section() {
            let found = violations(&rule(), "## Done when\n\n## Notes\ntext", 0, &none());
            assert_eq!(found, vec!["the \"Done when\" section is empty"]);
        }

        #[test]
        fn should_count_a_subheading_as_part_of_its_section() {
            let found = violations(&rule(), "## Done when\n### Detail\ntext", 0, &none());
            assert!(found.is_empty(), "{found:?}");
        }

        #[test]
        fn should_ignore_a_heading_inside_a_fence() {
            let found = violations(&rule(), "```\n## Done when\ntext\n```", 0, &none());
            assert_eq!(found.len(), 1);
        }

        #[test]
        fn should_check_the_outcome_range() {
            let rule = EntryRule {
                outcomes_min: Some(2),
                outcomes_max: Some(3),
                ..EntryRule::default()
            };
            assert_eq!(violations(&rule, "", 1, &none()).len(), 1);
            assert!(violations(&rule, "", 2, &none()).is_empty());
            assert_eq!(violations(&rule, "", 4, &none()).len(), 1);
        }

        #[test]
        fn should_require_a_value_for_each_field() {
            let rule = EntryRule {
                fields: vec!["owner".to_string(), "points".to_string()],
                ..EntryRule::default()
            };
            let mut values = none();
            values.insert("owner".to_string(), serde_json::json!("  "));
            values.insert("points".to_string(), serde_json::json!(0));
            let found = violations(&rule, "", 0, &values);
            assert_eq!(found, vec!["the field \"owner\" needs a value"]);
        }

        #[test]
        fn should_name_each_forbidden_field_that_holds_a_value() {
            let rule = EntryRule {
                forbidden_fields: vec![
                    "action".to_string(),
                    "owner".to_string(),
                    "notes".to_string(),
                    "tags".to_string(),
                    "absent".to_string(),
                    "flag".to_string(),
                    "done".to_string(),
                ],
                ..EntryRule::default()
            };
            let mut values = none();
            values.insert("flag".to_string(), serde_json::json!(false));
            values.insert("done".to_string(), serde_json::json!(true));
            values.insert("action".to_string(), serde_json::json!("decision"));
            values.insert("owner".to_string(), serde_json::json!("  "));
            values.insert("notes".to_string(), serde_json::Value::Null);
            values.insert("tags".to_string(), serde_json::json!(["a"]));
            let found = violations(&rule, "", 0, &values);
            assert_eq!(
                found,
                vec![
                    "the field \"action\" must have no value",
                    "the field \"tags\" must have no value",
                    "the field \"done\" must have no value",
                ]
            );
        }
    }

    mod validated {
        use super::*;

        fn known<'a>(items: &[&'a str]) -> BTreeSet<&'a str> {
            items.iter().copied().collect()
        }

        fn rules_for(column: &str, rule: EntryRule) -> ColumnRules {
            ColumnRules {
                columns: BTreeMap::from([(column.to_string(), rule)]),
                ..ColumnRules::default()
            }
        }

        #[test]
        fn should_trim_dedupe_and_drop_an_empty_rule() {
            let rules = ColumnRules {
                locked_labels: vec![" hold ".to_string(), "hold".to_string()],
                columns: BTreeMap::from([("c1".to_string(), EntryRule::default())]),
                ..ColumnRules::default()
            };
            let rules = rules
                .validated(&known(&["c1"]), &known(&[]), &known(&[]))
                .unwrap();
            assert_eq!(rules.locked_labels, vec!["hold"]);
            assert!(rules.columns.is_empty());
        }

        #[test]
        fn should_refuse_an_unknown_column() {
            let rules = rules_for("nope", rule());
            let error = rules
                .validated(&known(&["c1"]), &known(&[]), &known(&[]))
                .unwrap_err();
            assert!(error.contains("unknown column"), "{error}");
        }

        #[test]
        fn should_refuse_an_unknown_field() {
            let rules = rules_for(
                "c1",
                EntryRule {
                    fields: vec!["ghost".to_string()],
                    ..EntryRule::default()
                },
            );
            let error = rules
                .validated(&known(&["c1"]), &known(&[]), &known(&[]))
                .unwrap_err();
            assert!(error.contains("unknown field"), "{error}");
        }

        #[test]
        fn should_refuse_a_field_both_required_and_forbidden() {
            let rules = rules_for(
                "c1",
                EntryRule {
                    fields: vec!["owner".to_string()],
                    forbidden_fields: vec!["owner".to_string()],
                    ..EntryRule::default()
                },
            );
            let error = rules
                .validated(&known(&["c1"]), &known(&["owner"]), &known(&[]))
                .unwrap_err();
            assert!(error.contains("both required and forbidden"), "{error}");
        }

        #[test]
        fn should_refuse_a_min_above_the_max() {
            let rules = rules_for(
                "c1",
                EntryRule {
                    outcomes_min: Some(3),
                    outcomes_max: Some(2),
                    ..EntryRule::default()
                },
            );
            assert!(
                rules
                    .validated(&known(&["c1"]), &known(&[]), &known(&[]))
                    .is_err()
            );
        }

        #[test]
        fn should_refuse_a_role_move_naming_an_unknown_role_or_column() {
            let moves = |role: &str, from: &str, to: &str| ColumnRules {
                role_moves: Some(RoleMoves::from([(
                    role.to_string(),
                    BTreeMap::from([(from.to_string(), BTreeSet::from([to.to_string()]))]),
                )])),
                ..ColumnRules::default()
            };
            let columns = known(&["c1", "c2"]);
            let roles = known(&["r1"]);
            let valid = moves("r1", "c1", "c2").validated(&columns, &known(&[]), &roles);
            assert!(valid.is_ok());
            for bad in [
                moves("r2", "c1", "c2"),
                moves("r1", "nope", "c2"),
                moves("r1", "c1", "nope"),
            ] {
                assert!(bad.validated(&columns, &known(&[]), &roles).is_err());
            }
        }

        #[test]
        fn closed_role_should_be_refused_a_move_out_of_an_unlisted_column() {
            let rules = ColumnRules {
                role_moves: Some(RoleMoves::new()),
                closed_roles: BTreeSet::from(["r1".to_string()]),
                ..ColumnRules::default()
            };
            assert!(rules.is_closed("r1"));
            assert!(!rules.is_closed("r2"));
            let kept = rules
                .clone()
                .validated(&known(&[]), &known(&[]), &known(&["r1"]))
                .unwrap();
            assert_eq!(kept.closed_roles, rules.closed_roles);
            assert!(
                rules
                    .validated(&known(&[]), &known(&[]), &known(&["r2"]))
                    .is_err()
            );
        }

        #[test]
        fn open_role_should_still_move_out_of_an_unlisted_column() {
            let rules = ColumnRules {
                role_moves: Some(RoleMoves::new()),
                ..ColumnRules::default()
            };
            assert!(!rules.is_closed("r1"));
            let read: ColumnRules = serde_json::from_str("{}").expect("rules");
            assert!(read.closed_roles.is_empty());
            let written = serde_json::to_value(&read).expect("json");
            assert!(written.get("closed_roles").is_none());
        }

        #[test]
        fn should_drop_a_role_with_no_moves_and_keep_an_empty_map() {
            let rules = ColumnRules {
                role_moves: Some(RoleMoves::from([("r1".to_string(), BTreeMap::new())])),
                ..ColumnRules::default()
            };
            let rules = rules
                .validated(&known(&[]), &known(&[]), &known(&["r1"]))
                .unwrap();
            assert_eq!(rules.role_moves, Some(RoleMoves::new()));
        }

        #[test]
        fn should_refuse_too_many_or_too_long_entries() {
            let many = ColumnRules {
                locked_labels: (0..=MAX_ITEMS).map(|n| format!("l{n}")).collect(),
                ..ColumnRules::default()
            };
            assert!(
                many.validated(&known(&[]), &known(&[]), &known(&[]))
                    .is_err()
            );
            let long = ColumnRules {
                locked_labels: vec!["x".repeat(MAX_ITEM_CHARS + 1)],
                ..ColumnRules::default()
            };
            assert!(
                long.validated(&known(&[]), &known(&[]), &known(&[]))
                    .is_err()
            );
        }
    }

    mod rename_label {
        use super::*;

        fn labels(items: &[&str]) -> Vec<String> {
            items.iter().map(|item| (*item).to_string()).collect()
        }

        #[test]
        fn should_follow_a_lock_and_a_strip_ignoring_case_and_leave_a_prefix_pattern() {
            let mut rules = ColumnRules {
                locked_labels: labels(&[" Hold ", "other"]),
                label_moves: vec![LabelMove {
                    into_done: true,
                    strip: labels(&["hold", "hold*", "keep"]),
                    ..LabelMove::default()
                }],
                ..ColumnRules::default()
            };
            assert!(rules.rename_label("hold", "frozen", true));
            assert_eq!(rules.locked_labels, labels(&["frozen", "other"]));
            assert_eq!(
                rules.label_moves[0].strip,
                labels(&["frozen", "hold*", "keep"])
            );
        }

        #[test]
        fn should_report_no_change_for_a_label_no_list_names() {
            let mut rules = ColumnRules::default();
            assert!(!rules.rename_label("absent", "x", true));
            assert_eq!(rules, ColumnRules::default());
        }

        #[test]
        fn should_not_repeat_a_name_a_list_already_holds() {
            let mut rules = ColumnRules {
                locked_labels: labels(&["old", "new"]),
                ..ColumnRules::default()
            };
            assert!(rules.rename_label("old", "new", false));
            assert_eq!(rules.locked_labels, labels(&["new"]));
        }

        #[test]
        fn should_drop_a_lock_and_a_strip_and_leave_a_prefix_pattern() {
            let mut rules = ColumnRules {
                locked_labels: labels(&[" Hold ", "other"]),
                label_moves: vec![LabelMove {
                    into_done: true,
                    strip: labels(&["hold", "hold*", "keep"]),
                    ..LabelMove::default()
                }],
                ..ColumnRules::default()
            };
            assert!(rules.remove_label("hold", true));
            assert_eq!(rules.locked_labels, labels(&["other"]));
            assert_eq!(rules.label_moves[0].strip, labels(&["hold*", "keep"]));
            assert!(!rules.remove_label("hold", true));
        }

        #[test]
        fn should_keep_another_spelling_of_a_removed_label_unless_it_folds_case() {
            let mut rules = ColumnRules {
                locked_labels: labels(&["Hold"]),
                ..ColumnRules::default()
            };
            assert!(!rules.remove_label("hold", false));
            assert_eq!(rules.locked_labels, labels(&["Hold"]));
            assert!(rules.remove_label("hold", true));
            assert!(rules.locked_labels.is_empty());
        }

        #[test]
        fn should_leave_another_spelling_alone_unless_it_folds_case() {
            let mut rules = ColumnRules {
                locked_labels: labels(&["Hold"]),
                ..ColumnRules::default()
            };
            assert!(!rules.rename_label("hold", "frozen", false));
            assert_eq!(rules.locked_labels, labels(&["Hold"]));
            assert!(rules.rename_label("hold", "frozen", true));
            assert_eq!(rules.locked_labels, labels(&["frozen"]));
        }
    }

    mod label_moves {
        use super::*;

        #[must_use]
        fn known<'a>(items: &[&'a str]) -> BTreeSet<&'a str> {
            items.iter().copied().collect()
        }

        #[must_use]
        fn with(rule: LabelMove) -> ColumnRules {
            ColumnRules {
                label_moves: vec![rule],
                ..ColumnRules::default()
            }
        }

        #[must_use]
        fn labels(items: &[&str]) -> Vec<String> {
            items.iter().map(|item| (*item).to_string()).collect()
        }

        #[test]
        fn label_moves_within_should_drop_a_rule_that_loses_all_its_columns() {
            let rules = ColumnRules {
                label_moves: vec![
                    LabelMove {
                        from: labels(&["gone"]),
                        strip: labels(&["x"]),
                        ..LabelMove::default()
                    },
                    LabelMove {
                        from: labels(&["gone", "a"]),
                        into_done: true,
                        strip: labels(&["y"]),
                        ..LabelMove::default()
                    },
                    LabelMove {
                        to: labels(&["gone"]),
                        into_done: true,
                        strip: labels(&["z"]),
                        ..LabelMove::default()
                    },
                ],
                ..ColumnRules::default()
            };
            let kept = rules.label_moves_within(&known(&["a"]));
            assert_eq!(kept.len(), 2);
            assert_eq!(kept[0].from, labels(&["a"]));
            assert!(kept[1].to.is_empty() && kept[1].into_done);
        }

        #[test]
        fn label_moves_should_validate() {
            let columns = known(&["a", "b"]);
            let check = |rule: LabelMove| with(rule).validated(&columns, &known(&[]), &known(&[]));
            let strip = labels(&["Needs:*", " hold "]);
            let good = LabelMove {
                from: labels(&["a"]),
                strip: strip.clone(),
                ..LabelMove::default()
            };
            let stored = check(good).unwrap();
            assert_eq!(stored.label_moves[0].strip, labels(&["Needs:*", "hold"]));
            let unknown = LabelMove {
                to: labels(&["nope"]),
                strip: strip.clone(),
                ..LabelMove::default()
            };
            assert!(check(unknown).is_err());
            let empty = LabelMove {
                from: labels(&["a"]),
                ..LabelMove::default()
            };
            assert!(check(empty).is_err());
            let unscoped = LabelMove {
                strip: strip.clone(),
                ..LabelMove::default()
            };
            assert!(check(unscoped).is_err());
            let many = ColumnRules {
                label_moves: vec![
                    LabelMove {
                        into_done: true,
                        strip: strip.clone(),
                        ..LabelMove::default()
                    };
                    MAX_ITEMS + 1
                ],
                ..ColumnRules::default()
            };
            assert!(many.validated(&columns, &known(&[]), &known(&[])).is_err());
            let long = LabelMove {
                into_done: true,
                strip: vec!["x".repeat(MAX_ITEM_CHARS + 1)],
                ..LabelMove::default()
            };
            assert!(check(long).is_err());
        }
    }

    mod standard_moves {
        use super::*;

        fn unstaged(id: &str, name: &str, is_done: bool) -> ColumnRow {
            serde_json::from_value(serde_json::json!({
                "id": id, "board_id": "b", "name": name, "position": 0,
                "wip_limit": null, "is_done": is_done,
            }))
            .unwrap()
        }

        fn staged(id: &str, name: &str, stage: ColumnStage) -> ColumnRow {
            ColumnRow {
                stage: Some(stage),
                ..unstaged(id, name, false)
            }
        }

        fn column(id: &str, name: &str, is_done: bool) -> ColumnRow {
            ColumnRow {
                stage: ColumnStage::from_legacy_name(name),
                ..unstaged(id, name, is_done)
            }
        }

        fn board() -> Vec<ColumnRow> {
            vec![
                column("ready", "Ready", false),
                column("wip", "In Progress", false),
                column("rev", "In Review", false),
                column("ver", "Verify", false),
                column("rel", "Release", false),
                column("blk", "Blocked", false),
                column("done", "Done", true),
            ]
        }

        fn targets(
            role: Option<StandardKey>,
            from: &str,
            columns: &[ColumnRow],
        ) -> Option<Vec<String>> {
            let layout = ColumnLayout {
                columns,
                blocked: Some("blk"),
            };
            ColumnRules::default()
                .role_targets("id", role, from, layout)
                .map(|set| set.into_iter().collect())
        }

        #[test]
        fn should_stop_an_implementer_short_of_done() {
            let found = targets(Some(StandardKey::Implementer), "wip", &board()).unwrap();
            assert_eq!(found, vec!["blk", "ready", "rev"]);
        }

        #[test]
        fn should_send_a_verifier_on_to_release() {
            let found = targets(Some(StandardKey::Verifier), "ver", &board()).unwrap();
            assert!(found.contains(&"rel".to_string()));
            assert!(!found.contains(&"done".to_string()));
        }

        #[test]
        fn should_not_limit_a_role_that_stands_for_no_standard_role() {
            assert_eq!(targets(None, "wip", &board()), None);
        }

        #[test]
        fn should_not_limit_other_roles() {
            assert_eq!(targets(Some(StandardKey::Lead), "wip", &board()), None);
            assert_eq!(targets(Some(StandardKey::Planner), "ready", &board()), None);
        }

        #[test]
        fn should_limit_a_role_out_of_every_other_column() {
            let found = targets(Some(StandardKey::Implementer), "ready", &board()).unwrap();
            assert_eq!(found, vec!["blk", "wip"]);
            let found = targets(Some(StandardKey::Implementer), "blk", &board()).unwrap();
            assert_eq!(found, vec!["ready", "wip"]);
        }

        #[test]
        fn should_apply_only_where_the_stages_exist() {
            let columns = vec![column("a", "Todo", false), column("b", "Doing", false)];
            assert_eq!(targets(Some(StandardKey::Implementer), "b", &columns), None);
            let columns = vec![
                column("wip", "in progress", false),
                column("x", "Other", false),
            ];
            assert_eq!(
                targets(Some(StandardKey::Implementer), "wip", &columns),
                None
            );
        }

        #[test]
        fn should_keep_the_standard_moves_for_a_renamed_staged_column() {
            let columns = vec![
                staged("ready", "Up next", ColumnStage::Ready),
                staged("wip", "Doing", ColumnStage::InProgress),
                staged("rev", "Peer check", ColumnStage::Review),
                column("blk", "Blocked", false),
            ];
            let found = targets(Some(StandardKey::Implementer), "wip", &columns).unwrap();
            assert_eq!(found, vec!["blk", "ready", "rev"]);
        }

        #[test]
        fn should_not_limit_a_board_whose_columns_have_no_stage() {
            let columns = vec![
                unstaged("ready", "Ready", false),
                unstaged("wip", "In Progress", false),
                unstaged("rev", "Review", false),
                unstaged("ver", "Verify", false),
                unstaged("rel", "Release", false),
                unstaged("done", "Done", true),
            ];
            for role in [
                StandardKey::Implementer,
                StandardKey::Reviewer,
                StandardKey::Verifier,
                StandardKey::Release,
            ] {
                assert_eq!(targets(Some(role), "wip", &columns), None);
            }
        }

        #[test]
        fn should_prefer_the_moves_the_board_stores() {
            let rules = ColumnRules {
                role_moves: Some(RoleMoves::new()),
                ..ColumnRules::default()
            };
            let columns = board();
            let layout = ColumnLayout {
                columns: &columns,
                blocked: Some("blk"),
            };
            let found = rules.role_targets("id", Some(StandardKey::Implementer), "wip", layout);
            assert_eq!(found, None);
        }
    }

    mod from_config {
        use super::*;

        #[test]
        fn should_default_when_the_bag_holds_no_rules() {
            assert_eq!(ColumnRules::from_config("{}"), ColumnRules::default());
            assert_eq!(
                ColumnRules::default().locked_labels,
                vec!["needs:human".to_string()]
            );
        }

        #[test]
        fn should_round_trip_through_the_bag() {
            let rules = ColumnRules {
                locked_labels: Vec::new(),
                columns: BTreeMap::from([("c1".to_string(), rule())]),
                role_moves: Some(RoleMoves::from([(
                    "r1".to_string(),
                    BTreeMap::from([("c1".to_string(), BTreeSet::from(["c2".to_string()]))]),
                )])),
                closed_roles: BTreeSet::from(["r1".to_string()]),
                label_moves: vec![LabelMove {
                    from: vec!["c1".to_string()],
                    into_done: true,
                    strip: vec!["needs:*".to_string()],
                    ..LabelMove::default()
                }],
            };
            let bag = serde_json::json!({ CONFIG_KEY: rules.to_config_value() });
            assert_eq!(ColumnRules::from_config(&bag.to_string()), rules);
        }
    }

    mod config_without_field {
        use super::*;

        #[test]
        fn should_drop_the_key_and_an_emptied_rule() {
            let rules = ColumnRules {
                locked_labels: Vec::new(),
                columns: BTreeMap::from([
                    (
                        "c1".to_string(),
                        EntryRule {
                            fields: vec!["owner".to_string()],
                            ..EntryRule::default()
                        },
                    ),
                    ("c2".to_string(), rule()),
                ]),
                ..ColumnRules::default()
            };
            let bag = serde_json::json!({ CONFIG_KEY: rules.to_config_value() });
            let config = config_without_field(&bag.to_string(), "owner").expect("changed");
            let stored = ColumnRules::from_config(&config);
            assert_eq!(stored.columns, BTreeMap::from([("c2".to_string(), rule())]));
        }

        #[test]
        fn should_drop_a_key_a_rule_only_forbids() {
            let rules = ColumnRules {
                locked_labels: Vec::new(),
                columns: BTreeMap::from([
                    (
                        "c1".to_string(),
                        EntryRule {
                            forbidden_fields: vec!["owner".to_string()],
                            ..EntryRule::default()
                        },
                    ),
                    ("c2".to_string(), rule()),
                ]),
                ..ColumnRules::default()
            };
            let bag = serde_json::json!({ CONFIG_KEY: rules.to_config_value() });
            let config = config_without_field(&bag.to_string(), "owner").expect("changed");
            let stored = ColumnRules::from_config(&config);
            assert_eq!(stored.columns, BTreeMap::from([("c2".to_string(), rule())]));
        }

        #[test]
        fn should_return_none_when_no_rule_names_the_key() {
            let bag = serde_json::json!({ CONFIG_KEY: ColumnRules::default().to_config_value() });
            assert_eq!(config_without_field(&bag.to_string(), "owner"), None);
            assert_eq!(config_without_field("{}", "owner"), None);
        }
    }

    mod strips {
        use super::*;

        fn labels(items: &[&str]) -> Vec<String> {
            items.iter().map(|item| (*item).to_string()).collect()
        }

        fn rules(rule: LabelMove) -> ColumnRules {
            ColumnRules {
                label_moves: vec![rule],
                ..ColumnRules::default()
            }
        }

        #[test]
        fn strips_should_match_case_and_prefixes() {
            let rules = rules(LabelMove {
                from: vec!["a".to_string()],
                strip: labels(&[" Needs:* ", "Blocked"]),
                ..LabelMove::default()
            });
            let held = labels(&["NEEDS:human", "needs:planner", "blocked", "bug", "needsx"]);
            assert_eq!(
                rules.strips("a", "b", false, &held),
                labels(&["NEEDS:human", "needs:planner", "blocked"])
            );
        }

        #[test]
        fn should_apply_only_to_a_listed_source_and_target() {
            let rules = rules(LabelMove {
                from: vec!["a".to_string()],
                to: vec!["b".to_string()],
                strip: labels(&["x"]),
                ..LabelMove::default()
            });
            let held = labels(&["x"]);
            assert_eq!(rules.strips("a", "b", false, &held), held);
            assert!(rules.strips("c", "b", false, &held).is_empty());
            assert!(rules.strips("a", "c", true, &held).is_empty());
        }

        #[test]
        fn should_apply_into_done_and_to_any_column_when_none_is_listed() {
            let held = labels(&["x"]);
            let into_done = rules(LabelMove {
                into_done: true,
                strip: labels(&["x"]),
                ..LabelMove::default()
            });
            assert_eq!(into_done.strips("a", "d", true, &held), held);
            assert!(into_done.strips("a", "b", false, &held).is_empty());
            let anywhere = rules(LabelMove {
                strip: labels(&["x"]),
                ..LabelMove::default()
            });
            assert_eq!(anywhere.strips("a", "b", false, &held), held);
            assert!(
                ColumnRules::default()
                    .strips("a", "b", true, &held)
                    .is_empty()
            );
        }
    }

    mod outcomes_locked {
        use super::*;

        #[test]
        fn outcomes_locked_should_round_trip_in_column_rules() {
            let rules = ColumnRules {
                columns: BTreeMap::from([(
                    "c1".to_string(),
                    EntryRule {
                        outcomes_locked: true,
                        ..EntryRule::default()
                    },
                )]),
                ..ColumnRules::default()
            };
            let ids = BTreeSet::from(["c1"]);
            let stored = rules
                .validated(&ids, &BTreeSet::new(), &BTreeSet::new())
                .expect("valid");
            assert!(stored.columns["c1"].outcomes_locked);
            let bag = serde_json::json!({ CONFIG_KEY: stored.to_config_value() });
            let read = ColumnRules::from_config(&bag.to_string());
            assert_eq!(read, stored);
            assert!(read.rule_for("c1").is_some_and(|rule| rule.outcomes_locked));
        }

        #[test]
        fn should_default_off_when_absent() {
            let read: EntryRule = serde_json::from_str("{}").expect("rule");
            assert!(!read.outcomes_locked);
        }
    }
}
