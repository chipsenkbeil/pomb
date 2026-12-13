use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};

use super::usage::{OverQuota, txn_store_task};
use super::{
    COLUMNS, Db, DbContext, DbResult, NewTaskPlacement, TASKS, WipCheck, task_in, txn_read_one,
};
use crate::models::{Actor, ColumnRow, TaskRow};

impl Db {
    /// Makes the copy of each repeating task whose latest instance at or before `now` has none
    /// yet, and returns how many it made.
    ///
    /// A copy takes the task's name, description, size, color, labels, members, estimates and
    /// swimlane, sits at the bottom of the schedule's start column (the task's own column when
    /// none is set or it is gone), and is due at the instance. Instances missed while the server
    /// was down give one copy, for the latest. A copy and the stamp on its task are one write, so
    /// an instance is never made twice. A task whose copy fails is logged and left for the next
    /// run.
    ///
    /// # Errors
    ///
    /// Returns the database error when the tasks cannot be read.
    pub fn create_repeat_copies(&self, now: i64) -> DbResult<u64> {
        let Some(now) = DateTime::from_timestamp(now, 0) else {
            return Ok(0);
        };
        let mut made = 0;
        for task in self
            .all_tasks()
            .context("Failed to list the tasks for repeat copies")?
        {
            if task.due_repeat.is_none() || task.due_at.is_none() {
                continue;
            }
            match self.create_repeat_copy(&task.id, now) {
                Ok(true) => made += 1,
                Ok(false) => {}
                Err(error) => eprintln!(
                    "pomb: could not create the repeat copy of task {}: {error}",
                    task.id
                ),
            }
        }
        Ok(made)
    }

    /// Makes the copy of task `id` that is due at `now`, if there is one, and returns whether it
    /// did.
    fn create_repeat_copy(&self, id: &str, now: DateTime<Utc>) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to open the write transaction for a repeat copy")?;
        let Some(mut task) = task_in(
            &txn.open_table(TASKS)
                .context("Failed to open the tasks for a repeat copy")?,
            id,
        )
        .context("Failed to read the repeating task")?
        else {
            return Ok(false);
        };
        let (Some(schedule), Some(due_at)) = (&task.due_repeat, &task.due_at) else {
            return Ok(false);
        };
        let Some(instance) = schedule.latest_through(due_at, now) else {
            return Ok(false);
        };
        let made = task
            .repeat_last_at
            .as_deref()
            .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok());
        if made.is_some_and(|made| instance <= made) {
            return Ok(false);
        }
        let Some(own) = txn_read_one::<ColumnRow>(&txn, COLUMNS, &task.column_id)
            .context("Failed to read the column of the repeating task")?
        else {
            return Ok(false);
        };
        let start = match &schedule.start_column_id {
            Some(start) => txn_read_one::<ColumnRow>(&txn, COLUMNS, start)
                .context("Failed to read the start column of the repeat")?
                .filter(|column| column.board_id == own.board_id),
            None => None,
        };
        let column_id = start.map_or_else(|| task.column_id.clone(), |column| column.id);
        let created = Self::txn_insert_task(
            &txn,
            Self::repeat_copy_row(&task, &column_id, instance),
            NewTaskPlacement::Bottom,
            Actor::SYSTEM,
            WipCheck::Force,
        )
        .context("Failed to store the repeat copy")?;
        if created.is_err() {
            return Ok(false);
        }
        task.repeat_last_at = Some(instance.to_rfc3339_opts(SecondsFormat::AutoSi, true));
        txn_store_task(
            &txn,
            &mut txn
                .open_table(TASKS)
                .context("Failed to open the tasks to stamp the repeating task")?,
            &task,
            OverQuota::Allow,
            Actor::SYSTEM,
        )
        .context("Failed to stamp the repeating task")?;
        txn.commit().context("Failed to commit the repeat copy")?;
        Ok(true)
    }

    /// Returns the copy of `task` that is due at `instance` and starts in `column_id`, with no
    /// repeat of its own.
    fn repeat_copy_row(
        task: &TaskRow,
        column_id: &str,
        instance: DateTime<FixedOffset>,
    ) -> TaskRow {
        let mut copy = Self::new_task_row(
            column_id,
            task.swimlane_id.as_deref(),
            &task.name,
            task.size,
            task.color_id.as_deref(),
        );
        copy.description.clone_from(&task.description);
        copy.labels.clone_from(&task.labels);
        copy.member_ids.clone_from(&task.member_ids);
        copy.estimate_hours = task.estimate_hours;
        copy.points = task.points;
        copy.due_at = Some(instance.to_rfc3339_opts(SecondsFormat::AutoSi, true));
        copy
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::db::support::set_task_due;
    use crate::db::{BoardCopy, CopyTasks};
    use crate::models::{AccountId, InstanceMode, RepeatKind, RepeatSchedule};

    /// Unix seconds of 2030-01-12T12:00:00Z, two days after the due date of the tasks below.
    const JAN_12: i64 = 1_894_449_600;
    /// Seconds in a day.
    const DAY_SECS: i64 = 86_400;
    /// Seconds in an hour.
    const HOUR_SECS: i64 = 3_600;
    /// The due date of the repeating tasks below.
    const DUE: &str = "2030-01-10T10:00:00Z";

    /// An open database with a board, its first column and a start column.
    struct Fixture {
        /// Keeps the database directory alive.
        dir: TempDir,
        /// The database.
        db: Db,
        /// The board's owner.
        admin: AccountId,
        /// The board.
        board: String,
        /// The column a repeating task sits in.
        column: String,
        /// The column copies start in.
        start: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("repeat.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let board = db.create_board(&admin, "Board").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let start = db.create_column(&board, "Start", None).expect("column");
        Fixture {
            dir,
            db,
            admin,
            board,
            column,
            start,
        }
    }

    fn daily(end_date: Option<&str>, start: Option<&str>) -> RepeatSchedule {
        RepeatSchedule {
            end_date: end_date.map(str::to_string),
            start_column_id: start.map(str::to_string),
            ..RepeatSchedule::every(RepeatKind::Daily, 1)
        }
    }

    fn repeating(db: &Db, column: &str, repeat: RepeatSchedule) -> String {
        let id = db
            .create_task(column, None, "Water", 2, None)
            .expect("task");
        set_task_due(db, &id, Some(DUE), Some(repeat)).expect("due");
        id
    }

    fn copies(db: &Db, original: &str) -> Vec<TaskRow> {
        db.all_tasks()
            .expect("tasks")
            .into_iter()
            .filter(|task| task.id != original && task.name == "Water")
            .collect()
    }

    #[test]
    fn repeat_copy_should_land_in_the_start_column() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, Some(&fx.start)));
        fx.db
            .update_task(&id, None, Some("Both pots"), None, None)
            .expect("update");
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        let made = copies(&fx.db, &id);
        assert_eq!(made.len(), 1);
        let copy = &made[0];
        assert_eq!(copy.column_id, fx.start);
        assert_eq!(copy.name, "Water");
        assert_eq!(copy.description, "Both pots");
        assert_eq!(copy.size, 2);
        assert_eq!(copy.due_at.as_deref(), Some("2030-01-12T10:00:00Z"));
        assert!(copy.due_repeat.is_none());
        let original = fx.db.task(&id).expect("read").expect("task");
        assert_eq!(
            original.repeat_last_at.as_deref(),
            Some("2030-01-12T10:00:00Z")
        );
    }

    #[test]
    fn repeat_copy_should_carry_labels_estimate_members_and_swimlane() {
        let fx = fixture();
        let lane = fx.db.create_swimlane(&fx.board, "Home").expect("lane");
        let id = fx
            .db
            .create_task(&fx.column, Some(&lane), "Water", 2, None)
            .expect("task");
        set_task_due(&fx.db, &id, Some(DUE), Some(daily(None, None))).expect("due");
        fx.db
            .set_task_labels(&id, &["plants".to_string()])
            .expect("labels");
        fx.db.set_task_estimate(&id, Some(1.5)).expect("estimate");
        let color = fx.db.list_colors(&fx.board).expect("colors")[0].id.clone();
        fx.db
            .apply_task_change(&id, Actor::SYSTEM, |row| {
                row.points = Some(3.0);
                row.color_id = Some(color.clone());
                row.description = "Both pots".to_string();
                ((), true)
            })
            .expect("fields");
        fx.db
            .set_task_members(&id, &[fx.admin.as_str().to_string()])
            .expect("members");
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        let copy = &copies(&fx.db, &id)[0];
        assert_eq!(copy.swimlane_id.as_deref(), Some(lane.as_str()));
        assert_eq!(copy.labels, ["plants"]);
        assert_eq!(copy.estimate_hours, Some(1.5));
        assert_eq!(copy.points, Some(3.0));
        assert_eq!(copy.color_id.as_deref(), Some(color.as_str()));
        assert_eq!(copy.description, "Both pots");
        assert_eq!(copy.member_ids, [fx.admin.as_str()]);
    }

    #[test]
    fn repeat_copy_should_fall_back_to_the_task_column_when_the_start_column_is_gone() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, Some("gone")));
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        assert_eq!(copies(&fx.db, &id)[0].column_id, fx.column);
    }

    #[test]
    fn repeat_copy_should_stop_after_the_end_date() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(Some("2030-01-10"), None));
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 0);
        assert!(copies(&fx.db, &id).is_empty());
    }

    #[test]
    fn repeat_copy_should_be_made_for_the_end_date_instance_and_no_later_one() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(Some("2030-01-11"), None));
        assert_eq!(
            fx.db
                .create_repeat_copies(JAN_12 + 5 * DAY_SECS)
                .expect("copies"),
            1
        );
        let made = copies(&fx.db, &id);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].due_at.as_deref(), Some("2030-01-11T10:00:00Z"));
    }

    #[test]
    fn repeat_copy_should_be_created_once_across_a_reopen() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, None));
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        let Fixture { dir, db, .. } = fx;
        drop(db);
        let reopened =
            Db::connect(dir.path().join("repeat.redb").to_str().expect("utf8")).expect("reopen");
        assert_eq!(reopened.create_repeat_copies(JAN_12).expect("copies"), 0);
        assert_eq!(copies(&reopened, &id).len(), 1);
        assert_eq!(
            reopened
                .create_repeat_copies(JAN_12 + DAY_SECS)
                .expect("copies"),
            1
        );
    }

    #[test]
    fn repeat_copy_should_skip_missed_occurrences() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, None));
        assert_eq!(
            fx.db
                .create_repeat_copies(JAN_12 + 4 * DAY_SECS)
                .expect("copies"),
            1
        );
        let made = copies(&fx.db, &id);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].due_at.as_deref(), Some("2030-01-16T10:00:00Z"));
    }

    #[test]
    fn repeat_copy_should_wait_for_the_time_of_day_of_the_instance() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, None));
        let before_ten = JAN_12 - 3 * HOUR_SECS;
        assert_eq!(fx.db.create_repeat_copies(before_ten).expect("copies"), 1);
        assert_eq!(
            copies(&fx.db, &id)[0].due_at.as_deref(),
            Some("2030-01-11T10:00:00Z")
        );
    }

    #[test]
    fn repeat_copy_should_not_be_made_before_the_first_later_instance() {
        let fx = fixture();
        let id = repeating(&fx.db, &fx.column, daily(None, None));
        let same_day = JAN_12 - 2 * DAY_SECS;
        assert_eq!(fx.db.create_repeat_copies(same_day).expect("copies"), 0);
        assert!(copies(&fx.db, &id).is_empty());
    }

    #[test]
    fn repeat_copy_should_land_in_a_start_column_at_its_limit() {
        let fx = fixture();
        fx.db.set_column_wip(&fx.start, Some(1)).expect("limit");
        fx.db
            .create_task(&fx.start, None, "Held", 1, None)
            .expect("held");
        let id = repeating(&fx.db, &fx.column, daily(None, Some(&fx.start)));
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        assert_eq!(copies(&fx.db, &id)[0].column_id, fx.start);
    }

    #[test]
    fn latest_through_should_refuse_a_due_date_that_is_not_rfc_3339() {
        let now = DateTime::from_timestamp(JAN_12, 0).expect("time");
        assert!(
            daily(None, None)
                .latest_through("not a date", now)
                .is_none()
        );
    }

    #[test]
    fn repeat_copy_should_stay_for_the_next_run_when_the_board_is_full() {
        let fx = fixture();
        let member = fx.db.create_user("bob").expect("member");
        fx.db.apply_mode(InstanceMode::Multi).expect("mode");
        let board = fx.db.create_board(&member, "Second").expect("board");
        let column = fx.db.create_column(&board, "Todo", None).expect("column");
        let id = repeating(&fx.db, &column, daily(None, None));
        let held = fx.db.board_tasks(&board).expect("tasks").len();
        fx.db
            .update_instance_settings(|settings| {
                settings.quotas.tasks_per_board = held as u32;
            })
            .expect("quota");
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 0);
        assert!(copies(&fx.db, &id).is_empty());
        let original = fx.db.task(&id).expect("read").expect("task");
        assert!(original.repeat_last_at.is_none());

        fx.db
            .update_instance_settings(|settings| {
                settings.quotas.tasks_per_board = held as u32 + 1;
            })
            .expect("quota");
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
    }

    #[test]
    fn repeat_copy_should_not_be_made_again_for_a_copied_board() {
        let fx = fixture();
        repeating(&fx.db, &fx.column, daily(None, None));
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 1);
        let copy = BoardCopy {
            tasks: CopyTasks::Keep,
            wip: WipCheck::Force,
        };
        fx.db
            .copy_board_by(&fx.admin, &fx.board, "Copy", copy, "", Actor::SYSTEM)
            .expect("copy")
            .expect("board");
        assert_eq!(fx.db.create_repeat_copies(JAN_12).expect("copies"), 0);
    }
}
