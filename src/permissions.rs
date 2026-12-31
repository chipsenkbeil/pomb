//! The catalog of token permissions and the presets that group them.
//!
//! A [`Permission`] names one capability by a stable `group.action` wire name. A [`Preset`] is the
//! set of permissions a scope-like label stands for: each preset holds everything the one below it
//! holds, and `admin` holds every permission a preset can hold. A grant-only permission is in no
//! preset.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

macro_rules! lowest {
    (Grant) => {
        None
    };
    ($preset:ident) => {
        Some(Preset::$preset)
    };
}

macro_rules! catalog {
    ($($variant:ident, $name:literal, $group:literal, $preset:ident, $description:literal;)*) => {
        /// One capability a token can hold.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum Permission {
            $(
                #[doc = $description]
                #[serde(rename = $name)]
                $variant,
            )*
        }

        impl Permission {
            /// Every permission, in catalog order.
            pub const ALL: &'static [Permission] = &[$(Permission::$variant),*];

            /// Returns the permission with wire name `name`.
            #[must_use]
            pub fn named(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|held| held.name() == name)
            }

            /// Returns whether the permission is required: every grant carries it.
            #[must_use]
            pub const fn is_required(self) -> bool {
                matches!(self, Permission::BoardsRead)
            }

            /// Returns `held` with every required permission added.
            #[must_use]
            pub fn with_required(held: &BTreeSet<Permission>) -> BTreeSet<Permission> {
                Self::ALL
                    .iter()
                    .copied()
                    .filter(|permission| permission.is_required())
                    .chain(held.iter().copied())
                    .collect()
            }

            /// Returns the stable wire name, `group.action`.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Permission::$variant => $name,)*
                }
            }

            /// Returns the group, the part of the wire name before the dot.
            #[must_use]
            pub const fn group(self) -> &'static str {
                match self {
                    $(Permission::$variant => $group,)*
                }
            }

            /// Returns a one-line description of what the permission allows.
            #[must_use]
            pub const fn description(self) -> &'static str {
                match self {
                    $(Permission::$variant => $description,)*
                }
            }

            /// Returns the smallest preset that holds this permission, or `None` for a permission
            /// no preset holds.
            #[must_use]
            pub const fn lowest_preset(self) -> Option<Preset> {
                match self {
                    $(Permission::$variant => lowest!($preset),)*
                }
            }
        }
    };
}

catalog! {
    BoardsRead, "boards.read", "boards", Read, "List and get boards, columns, swimlanes, palette, labels, fields, templates and dashboards, and export board data.";
    BoardsCreate, "boards.create", "boards", Lead, "Create a board, blank or from a template, and create, rename and delete dashboards.";
    BoardsConfigure, "boards.configure", "boards", Admin, "Replace a board's config, change its settings and manage its members.";
    BoardsDelete, "boards.delete", "boards", Admin, "Delete a board.";
    ColumnsCreate, "columns.create", "columns", Lead, "Create a column, optionally marked as the done column.";
    ColumnsEdit, "columns.edit", "columns", Lead, "Rename a column and change its WIP limit, description, collapse state, config, done flag or Blocked flag, and set a board's limit mode to refuse (setting it back to warn needs boards.configure).";
    ColumnsReorder, "columns.reorder", "columns", Lead, "Reorder a board's columns.";
    ColumnsDelete, "columns.delete", "columns", Admin, "Delete a column.";
    SwimlanesCreate, "swimlanes.create", "swimlanes", Lead, "Create a swimlane.";
    SwimlanesEdit, "swimlanes.edit", "swimlanes", Lead, "Rename and reorder swimlanes.";
    SwimlanesDelete, "swimlanes.delete", "swimlanes", Admin, "Delete a swimlane.";
    ColorsCreate, "colors.create", "colors", Lead, "Create a palette color.";
    ColorsEdit, "colors.edit", "colors", Lead, "Change a color's label, description, enabled state and default, and reorder the palette.";
    ColorsCopy, "colors.copy", "colors", Admin, "Copy the palette from another board.";
    ColorsDelete, "colors.delete", "colors", Admin, "Delete a palette color.";
    FieldsCreate, "fields.create", "fields", Lead, "Create a custom field.";
    FieldsEdit, "fields.edit", "fields", Lead, "Add options and optional table columns, and change a field's label, required flag, default and position.";
    FieldsRemoveOption, "fields.remove_option", "fields", Admin, "Remove or rename a field's options.";
    FieldsDelete, "fields.delete", "fields", Admin, "Delete a custom field.";
    TemplatesSave, "templates.save", "templates", Lead, "Save a board as a template.";
    TemplatesDelete, "templates.delete", "templates", Admin, "Delete a saved template.";
    LabelsManage, "labels.manage", "labels", Lead, "Highlight labels on a board, color them and add labels no task carries yet.";
    EpicsManage, "epics.manage", "epics", Lead, "Close, reopen or turn an epic back into a plain task.";
    SeatsManage, "seats.manage", "seats", Lead, "Drop a seat from a task and remove a seat from a board.";
    SeatsTake, "seats.take", "seats", Work, "Take a seat on a task and record the holder's verdict.";
    TasksRead, "tasks.read", "tasks", Read, "Read tasks, subtasks and links.";
    TasksCreate, "tasks.create", "tasks", Work, "Create a task or an epic, and turn a subtask into a task.";
    TasksEdit, "tasks.edit", "tasks", Work, "Update a task, tick the boxes in its description, close and reopen an epic, bulk update and restore tasks.";
    TasksMove, "tasks.move", "tasks", Work, "Move a task to another column or position.";
    TasksEditLocked, "tasks.edit_locked", "tasks", Grant, "Move, edit and add a decision note to a task that carries a locking label, which no preset holds. Without it a token still sizes such a task, reorders it within its column and comments on it.";
    TasksClaim, "tasks.claim", "tasks", Work, "Take the owner lease on a task, renew or release it, and watch the task.";
    TasksBin, "tasks.bin", "tasks", Lead, "Move a task to the recycle bin.";
    TasksDelete, "tasks.delete", "tasks", Admin, "Delete a task from the recycle bin for good.";
    BinEmpty, "bin.empty", "bin", Grant, "Empty a board's recycle bin, which deletes every task in it for good and frees the space they use, and which no preset holds.";
    SubtasksEdit, "subtasks.edit", "subtasks", Work, "Create, rename, reorder and set the due date of subtasks.";
    SubtasksCheck, "subtasks.check", "subtasks", Work, "Tick and untick subtasks.";
    SubtasksDelete, "subtasks.delete", "subtasks", Lead, "Delete any subtask, whoever created it, and turn a subtask into a task.";
    OutcomesEditLocked, "outcomes.edit_locked", "outcomes", Admin, "Add, rename, reorder and delete the subtasks of a task in a column that locks its outcomes. Ticking and a subtask's due date stay open without it.";
    LinksWrite, "links.write", "links", Work, "Create task links, and delete the ones you created.";
    LinksDelete, "links.delete", "links", Lead, "Delete any task link, whoever created it, and change a task's umbrella.";
    CommentsRead, "comments.read", "comments", Read, "Read comments.";
    CommentsWrite, "comments.write", "comments", Work, "Create comments, and edit or delete your own.";
    CommentsDecideLocked, "comments.decide_locked", "comments", Grant, "Add a decision note to a task that carries a locking label, which no preset holds. It grants no move or edit of the task.";
    CommentsEditAny, "comments.edit_any", "comments", Admin, "Edit any comment, whoever wrote it.";
    CommentsDelete, "comments.delete", "comments", Admin, "Delete any comment, whoever wrote it.";
    AttachmentsRead, "attachments.read", "attachments", Read, "Download attachments.";
    AttachmentsWrite, "attachments.write", "attachments", Work, "Upload and rename attachments.";
    AttachmentsReplace, "attachments.replace", "attachments", Admin, "Replace an attachment's file, dropping the old bytes.";
    AttachmentsDelete, "attachments.delete", "attachments", Admin, "Delete an attachment.";
    TimeRead, "time.read", "time", Read, "Read time entries and the timer status.";
    TimeWrite, "time.write", "time", Work, "Add a manual entry, log time on a task, and start, stop or retarget the timer.";
    TimeEdit, "time.edit", "time", Admin, "Edit a time entry.";
    TimeDelete, "time.delete", "time", Admin, "Delete a time entry.";
    SettingsRead, "settings.read", "settings", Read, "Read the account settings.";
    SettingsWrite, "settings.write", "settings", Admin, "Change the account settings.";
    NotificationsRead, "notifications.read", "notifications", Read, "Read the account's notifications.";
    RolesRead, "roles.read", "roles", Read, "List the agent roles and read one.";
    FeedsManage, "feeds.manage", "feeds", Admin, "List, create and delete a board's calendar feeds.";
    WebhooksManage, "webhooks.manage", "webhooks", Admin, "List, create, change and delete a board's webhooks, which send its events to other servers.";
    InboundManage, "inbound.manage", "inbound", Admin, "List, create, rotate and delete a board's inbound addresses, which turn forwarded mail into tasks.";
    TokensIssue, "tokens.issue", "tokens", Lead, "Create child tokens that hold no more than this token and expire within hours.";
    RolesGrant, "roles.grant", "roles", Lead, "Create the missing standard roles, and grant, revoke or end a role's tokens on boards this token holds.";
}

/// The wire name of the all grant, which a create request names as its `preset` and a token holding
/// it carries as its `preset`.
pub const ALL_PRESET: &str = "all";

impl Permission {
    /// Returns every permission an all grant holds: the whole catalog except the grant-only
    /// permissions, which no preset holds and only the browser user holds. A permission added to
    /// the catalog later joins the set by itself.
    #[must_use]
    pub fn all_grant() -> BTreeSet<Permission> {
        Self::ALL
            .iter()
            .copied()
            .filter(|permission| permission.lowest_preset().is_some())
            .collect()
    }
}

/// A named set of permissions, each holding everything the one before it holds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Preset {
    /// Every `.read` permission.
    Read,
    /// Read, plus writing tasks, subtasks, links, comments, attachments and time.
    Work,
    /// Work, plus moving tasks to the recycle bin and creating and editing board structure.
    Lead,
    /// Every permission.
    Admin,
}

impl Preset {
    /// Every preset, from the smallest set to the largest.
    pub const ALL: &'static [Preset] = &[Preset::Read, Preset::Work, Preset::Lead, Preset::Admin];

    /// Returns the preset's wire name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Preset::Read => "read",
            Preset::Work => "work",
            Preset::Lead => "lead",
            Preset::Admin => "admin",
        }
    }

    /// Returns the preset with wire name `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|preset| preset.name() == name)
    }

    /// Returns every permission this preset holds.
    #[must_use]
    pub fn permissions(self) -> BTreeSet<Permission> {
        Permission::ALL
            .iter()
            .copied()
            .filter(|permission| self.contains(*permission))
            .collect()
    }

    /// Returns whether this preset holds `permission`.
    #[must_use]
    pub fn contains(self, permission: Permission) -> bool {
        permission
            .lowest_preset()
            .is_some_and(|lowest| self >= lowest)
    }
}

/// The stable key of a standard role, which a role keeps through a rename.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardKey {
    /// The role that shapes a card.
    Planner,
    /// The role that works a task in progress.
    Implementer,
    /// The role that checks a task in review.
    Reviewer,
    /// The role that proves a task in verify.
    Verifier,
    /// The role that ships a task.
    Release,
    /// The role that runs the board's cards.
    Lead,
}

/// One of the six agent roles every account starts from.
#[derive(Copy, Clone, Debug)]
pub struct StandardRole {
    /// The key a role created from this entry carries.
    pub key: StandardKey,
    /// The name a role created from this entry starts with.
    pub name: &'static str,
    /// The one-line text the token picker shows for the role.
    pub description: &'static str,
    /// The permissions the role holds beyond [`STANDARD_BASE`].
    pub extra: &'static [Permission],
}

impl StandardRole {
    /// Returns [`STANDARD_BASE`] plus the role's `extra` permissions.
    #[must_use]
    pub fn permissions(&self) -> BTreeSet<Permission> {
        STANDARD_BASE.iter().chain(self.extra).copied().collect()
    }
}

/// The permissions every standard role holds: reading boards, tasks, comments and attachments, and
/// commenting.
pub const STANDARD_BASE: &[Permission] = &[
    Permission::BoardsRead,
    Permission::TasksRead,
    Permission::CommentsRead,
    Permission::AttachmentsRead,
    Permission::CommentsWrite,
];

/// The six standard roles, from the planner who shapes a card to the lead who runs the board's
/// cards.
pub const STANDARD_ROLES: &[StandardRole] = &[
    StandardRole {
        key: StandardKey::Planner,
        name: "planner",
        description: "Shapes cards: create, edit, outcomes, links",
        extra: &[
            Permission::TasksCreate,
            Permission::TasksEdit,
            Permission::TasksMove,
            Permission::SubtasksEdit,
            Permission::LinksWrite,
            Permission::LabelsManage,
        ],
    },
    StandardRole {
        key: StandardKey::Implementer,
        name: "implementer",
        description: "Takes or releases the owner lease, moves cards, logs time",
        extra: &[
            Permission::TasksClaim,
            Permission::TasksMove,
            Permission::AttachmentsWrite,
            Permission::TimeWrite,
        ],
    },
    StandardRole {
        key: StandardKey::Reviewer,
        name: "reviewer",
        description: "Takes or releases the owner lease, moves cards",
        extra: &[
            Permission::TasksClaim,
            Permission::TasksMove,
            Permission::SeatsTake,
        ],
    },
    StandardRole {
        key: StandardKey::Verifier,
        name: "verifier",
        description: "Ticks outcomes",
        extra: &[
            Permission::TasksClaim,
            Permission::TasksMove,
            Permission::SubtasksCheck,
            Permission::SeatsTake,
        ],
    },
    StandardRole {
        key: StandardKey::Release,
        name: "release",
        description: "Takes or releases the owner lease, moves cards",
        extra: &[Permission::TasksClaim, Permission::TasksMove],
    },
    StandardRole {
        key: StandardKey::Lead,
        name: "lead",
        description: "Plans and runs the board, issues child tokens",
        extra: &[
            Permission::TasksCreate,
            Permission::TasksEdit,
            Permission::TasksMove,
            Permission::TasksClaim,
            Permission::TasksBin,
            Permission::SubtasksEdit,
            Permission::SubtasksCheck,
            Permission::SubtasksDelete,
            Permission::LinksWrite,
            Permission::LinksDelete,
            Permission::LabelsManage,
            Permission::AttachmentsWrite,
            Permission::TimeWrite,
            Permission::ColumnsEdit,
            Permission::SettingsRead,
            Permission::NotificationsRead,
            Permission::RolesRead,
            Permission::TokensIssue,
            Permission::RolesGrant,
            Permission::SeatsManage,
            Permission::SeatsTake,
            Permission::CommentsDecideLocked,
            Permission::EpicsManage,
        ],
    },
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const NAMES: [&str; 62] = [
        "boards.read",
        "boards.create",
        "boards.configure",
        "boards.delete",
        "columns.create",
        "columns.edit",
        "columns.reorder",
        "columns.delete",
        "swimlanes.create",
        "swimlanes.edit",
        "swimlanes.delete",
        "colors.create",
        "colors.edit",
        "colors.copy",
        "colors.delete",
        "fields.create",
        "fields.edit",
        "fields.remove_option",
        "fields.delete",
        "templates.save",
        "templates.delete",
        "labels.manage",
        "epics.manage",
        "seats.manage",
        "seats.take",
        "tasks.read",
        "tasks.create",
        "tasks.edit",
        "tasks.move",
        "tasks.edit_locked",
        "tasks.claim",
        "tasks.bin",
        "tasks.delete",
        "bin.empty",
        "subtasks.edit",
        "subtasks.check",
        "subtasks.delete",
        "outcomes.edit_locked",
        "links.write",
        "links.delete",
        "comments.read",
        "comments.write",
        "comments.decide_locked",
        "comments.edit_any",
        "comments.delete",
        "attachments.read",
        "attachments.write",
        "attachments.replace",
        "attachments.delete",
        "time.read",
        "time.write",
        "time.edit",
        "time.delete",
        "settings.read",
        "settings.write",
        "notifications.read",
        "roles.read",
        "feeds.manage",
        "webhooks.manage",
        "inbound.manage",
        "tokens.issue",
        "roles.grant",
    ];

    fn held(preset: Preset) -> HashSet<&'static str> {
        Permission::ALL
            .iter()
            .filter(|permission| preset.contains(**permission))
            .map(|permission| permission.name())
            .collect()
    }

    #[test]
    fn catalog_should_match_the_name_snapshot() {
        let names: Vec<_> = Permission::ALL
            .iter()
            .map(|permission| permission.name())
            .collect();
        assert_eq!(names, NAMES);
    }

    #[test]
    fn names_should_be_unique_and_prefixed_by_their_group() {
        let unique: HashSet<_> = Permission::ALL
            .iter()
            .map(|permission| permission.name())
            .collect();
        assert_eq!(unique.len(), Permission::ALL.len());
        for permission in Permission::ALL {
            let (group, action) = permission.name().split_once('.').expect("group.action");
            assert_eq!(group, permission.group());
            assert!(!action.is_empty());
            assert!(!permission.description().is_empty());
        }
    }

    #[test]
    fn columns_edit_should_name_the_limit_mode_reach() {
        let description = Permission::ColumnsEdit.description();
        assert!(
            description.contains("limit mode to refuse"),
            "{description}"
        );
        assert!(
            description.contains(Permission::BoardsConfigure.name()),
            "{description}"
        );
    }

    #[test]
    fn admin_should_hold_every_permission_except_the_grant_only_ones() {
        assert_eq!(held(Preset::Admin).len(), Permission::ALL.len() - 3);
    }

    #[test]
    fn decide_locked_should_be_held_by_no_preset() {
        assert_eq!(Permission::CommentsDecideLocked.lowest_preset(), None);
        for preset in Preset::ALL {
            assert!(!preset.contains(Permission::CommentsDecideLocked));
        }
        assert_eq!(
            Permission::named("comments.decide_locked"),
            Some(Permission::CommentsDecideLocked)
        );
    }

    #[test]
    fn bin_empty_should_be_held_by_no_preset() {
        assert_eq!(Permission::BinEmpty.lowest_preset(), None);
        for preset in Preset::ALL {
            assert!(!preset.contains(Permission::BinEmpty));
            assert!(!preset.permissions().contains(&Permission::BinEmpty));
        }
        assert_eq!(Permission::named("bin.empty"), Some(Permission::BinEmpty));
    }

    #[test]
    fn edit_locked_should_be_held_by_no_preset() {
        assert_eq!(Permission::TasksEditLocked.lowest_preset(), None);
        for preset in Preset::ALL {
            assert!(!preset.contains(Permission::TasksEditLocked));
            assert!(!preset.permissions().contains(&Permission::TasksEditLocked));
        }
        assert_eq!(
            Permission::named("tasks.edit_locked"),
            Some(Permission::TasksEditLocked)
        );
    }

    #[test]
    fn presets_should_nest_from_read_to_admin() {
        let sets: Vec<_> = Preset::ALL.iter().map(|preset| held(*preset)).collect();
        for pair in sets.windows(2) {
            assert!(pair[0].is_subset(&pair[1]));
            assert!(pair[0].len() < pair[1].len());
        }
    }

    #[test]
    fn read_should_hold_exactly_the_read_permissions() {
        let reads: HashSet<_> = Permission::ALL
            .iter()
            .map(|p| p.name())
            .filter(|name| name.ends_with(".read"))
            .collect();
        assert_eq!(held(Preset::Read), reads);
        assert_eq!(reads.len(), 8);
    }

    #[test]
    fn read_preset_and_standard_roles_should_hold_roles_read_and_notifications_read() {
        let split = [Permission::RolesRead, Permission::NotificationsRead];
        for preset in Preset::ALL {
            assert!(split.iter().all(|permission| preset.contains(*permission)));
        }
        for role in STANDARD_ROLES {
            let held = role.permissions();
            let reads_settings = held.contains(&Permission::SettingsRead);
            assert!(
                split.iter().all(|permission| held.contains(permission)) == reads_settings,
                "{}",
                role.name
            );
        }
        assert!(
            STANDARD_ROLES
                .iter()
                .any(|role| role.permissions().contains(&Permission::SettingsRead))
        );
    }

    #[test]
    fn work_should_add_exactly_the_write_permissions() {
        let added: HashSet<_> = held(Preset::Work)
            .difference(&held(Preset::Read))
            .copied()
            .collect();
        let expected = HashSet::from([
            "tasks.create",
            "tasks.edit",
            "tasks.move",
            "tasks.claim",
            "seats.take",
            "subtasks.edit",
            "subtasks.check",
            "links.write",
            "comments.write",
            "attachments.write",
            "time.write",
        ]);
        assert_eq!(added, expected);
    }

    #[test]
    fn lead_should_add_exactly_the_bin_and_the_structure_permissions() {
        let added: HashSet<_> = held(Preset::Lead)
            .difference(&held(Preset::Work))
            .copied()
            .collect();
        let expected = HashSet::from([
            "tasks.bin",
            "subtasks.delete",
            "links.delete",
            "boards.create",
            "columns.create",
            "columns.edit",
            "columns.reorder",
            "swimlanes.create",
            "swimlanes.edit",
            "colors.create",
            "colors.edit",
            "fields.create",
            "fields.edit",
            "templates.save",
            "labels.manage",
            "epics.manage",
            "seats.manage",
            "tokens.issue",
            "roles.grant",
        ]);
        assert_eq!(added, expected);
    }

    #[test]
    fn delete_permissions_should_need_admin_except_subtasks_and_links_delete() {
        for preset in [Preset::Read, Preset::Work, Preset::Lead] {
            assert!(
                held(preset).iter().all(|name| !name.ends_with(".delete")
                    || matches!(*name, "subtasks.delete" | "links.delete")),
                "{}",
                preset.name()
            );
        }
        for permission in Permission::ALL {
            if permission.name().ends_with(".delete") {
                let lowest = if matches!(
                    permission,
                    Permission::SubtasksDelete | Permission::LinksDelete
                ) {
                    Preset::Lead
                } else {
                    Preset::Admin
                };
                assert_eq!(permission.lowest_preset(), Some(lowest));
            }
        }
    }

    #[test]
    fn admin_alone_should_hold_the_sensitive_permissions() {
        for name in [
            "boards.configure",
            "colors.copy",
            "fields.remove_option",
            "comments.edit_any",
            "time.edit",
            "settings.write",
            "feeds.manage",
            "webhooks.manage",
            "inbound.manage",
            "outcomes.edit_locked",
        ] {
            assert!(held(Preset::Admin).contains(name), "{name}");
            assert!(!held(Preset::Lead).contains(name), "{name}");
        }
    }

    #[test]
    fn permission_should_round_trip_through_its_wire_name() {
        for permission in Permission::ALL {
            let json = serde_json::to_string(permission).unwrap();
            assert_eq!(json, format!("\"{}\"", permission.name()));
            let back: Permission = serde_json::from_str(&json).unwrap();
            assert_eq!(back, *permission);
        }
        assert!(serde_json::from_str::<Permission>("\"boards.nope\"").is_err());
    }

    #[test]
    fn preset_permissions_should_match_the_contains_filter() {
        for preset in Preset::ALL {
            let filtered: BTreeSet<Permission> = Permission::ALL
                .iter()
                .copied()
                .filter(|permission| preset.contains(*permission))
                .collect();
            assert_eq!(preset.permissions(), filtered);
        }
    }

    #[test]
    fn preset_names_should_be_stable() {
        let names: Vec<_> = Preset::ALL.iter().map(|preset| preset.name()).collect();
        assert_eq!(names, ["read", "work", "lead", "admin"]);
    }

    #[test]
    fn lead_role_should_hold_epics_manage() {
        let lead = STANDARD_ROLES
            .iter()
            .find(|role| role.key == StandardKey::Lead)
            .expect("lead")
            .permissions();
        assert!(lead.contains(&Permission::EpicsManage));
    }

    #[test]
    fn lead_role_should_hold_every_standard_role_permission() {
        let lead = STANDARD_ROLES
            .iter()
            .find(|role| role.name == "lead")
            .expect("lead")
            .permissions();
        for role in STANDARD_ROLES {
            let lacking: Vec<_> = role.permissions().difference(&lead).copied().collect();
            assert!(
                lacking.is_empty(),
                "lead lacks {lacking:?} of {}",
                role.name
            );
        }
    }

    #[test]
    fn each_standard_role_should_hold_exactly_its_listed_permissions_in_the_table() {
        let base = [
            "boards.read",
            "tasks.read",
            "comments.read",
            "attachments.read",
            "comments.write",
        ];
        let listed: [&[&str]; 6] = [
            &[
                "tasks.create",
                "tasks.edit",
                "tasks.move",
                "subtasks.edit",
                "links.write",
                "labels.manage",
            ],
            &[
                "tasks.claim",
                "tasks.move",
                "attachments.write",
                "time.write",
            ],
            &["tasks.claim", "tasks.move", "seats.take"],
            &["tasks.claim", "tasks.move", "subtasks.check", "seats.take"],
            &["tasks.claim", "tasks.move"],
            &[
                "tasks.create",
                "tasks.edit",
                "tasks.move",
                "tasks.claim",
                "tasks.bin",
                "subtasks.edit",
                "subtasks.check",
                "subtasks.delete",
                "links.write",
                "links.delete",
                "labels.manage",
                "attachments.write",
                "time.write",
                "columns.edit",
                "settings.read",
                "notifications.read",
                "roles.read",
                "tokens.issue",
                "roles.grant",
                "seats.manage",
                "seats.take",
                "comments.decide_locked",
                "epics.manage",
            ],
        ];
        assert_eq!(STANDARD_ROLES.len(), listed.len());
        for (role, extra) in STANDARD_ROLES.iter().zip(listed) {
            let expected: HashSet<_> = base.iter().chain(extra).copied().collect();
            let held: HashSet<_> = role
                .permissions()
                .iter()
                .map(|permission| permission.name())
                .collect();
            assert_eq!(held, expected, "{}", role.name);
        }
    }
}
