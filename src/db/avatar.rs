use redb::ReadableTable;

use super::usage::{txn_count_usage, txn_refuse_over_bytes};
use super::{
    ACCOUNT_SETTINGS, AVATARS, Db, DbContext, DbResult, WriteTxn, settings_or_default,
    txn_read_one, txn_refuse_stranded, write_one,
};
use crate::models::{AccountId, Avatar, AvatarKind, Settings};

impl Db {
    /// Returns the bytes of `account`'s uploaded avatar image, absent without one.
    pub fn avatar_image(&self, account: &AccountId) -> DbResult<Option<Vec<u8>>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let table = txn
            .open_table(AVATARS)
            .context("Failed to open the avatars table")?;
        let image = table
            .get(account.as_str())
            .context("Failed to read the avatar row")?
            .map(|guard| guard.value().to_vec());
        Ok(image)
    }

    /// Stores `image` as `account`'s avatar and makes the image what the avatar shows. The bytes
    /// count against the account's stored-bytes quota, and an image the quota has no room for is
    /// refused. Returns the settings it wrote.
    pub fn set_avatar_image(&self, account: &AccountId, image: &[u8]) -> DbResult<Settings> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_refuse_stranded(&txn, account)
            .context_with_cause("Failed to check that the account is not stranded")?;
        let held = txn
            .open_table(AVATARS)
            .context("Failed to open the avatars table")?
            .get(account.as_str())
            .context("Failed to read the avatar row")?
            .map_or(0, |guard| guard.value().len() as u64);
        let added = image.len() as u64;
        txn_refuse_over_bytes(&txn, account.as_str(), added, held)
            .context_with_cause("Failed to check the stored bytes quota")?;
        txn_count_usage(&txn, account.as_str(), added, held)
            .context("Failed to count the stored bytes")?;
        txn.open_table(AVATARS)
            .context("Failed to open the avatars table")?
            .insert(account.as_str(), image)
            .context("Failed to write the avatar row")?;
        let mut settings = txn_read_one::<Settings>(&txn, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the account settings row")?
            .unwrap_or_default();
        settings.avatar.kind = AvatarKind::Image;
        settings.avatar.image_version = settings.avatar.image_version.saturating_add(1);
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &settings)
            .context("Failed to write the account settings row")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(settings)
    }

    /// Edits `account`'s settings with `edit` and stores them with `avatar` as the text avatar in
    /// one write, and deletes the uploaded image, taking its bytes off the account. The avatar
    /// keeps the stored image version, so a later upload never reuses a version a browser cached.
    pub fn update_settings_with_text_avatar<R>(
        &self,
        account: &AccountId,
        avatar: Avatar,
        edit: impl FnOnce(&mut Settings) -> R,
    ) -> DbResult<R> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_refuse_stranded(&txn, account)
            .context_with_cause("Failed to check that the account is not stranded")?;
        let stored = txn_read_one::<Settings>(&txn, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the account settings row")?;
        let mut settings = settings_or_default(stored.clone());
        let edited = edit(&mut settings);
        settings.avatar = Avatar {
            image_version: stored
                .as_ref()
                .map_or(0, |stored| stored.avatar.image_version),
            ..avatar
        };
        settings
            .check_caps(stored.as_ref())
            .context("Failed to check the settings text caps")?;
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &settings)
            .context("Failed to write the account settings row")?;
        txn_drop_avatar_image(&txn, account).context("Failed to remove the avatar image")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(edited)
    }
}

/// Removes the uploaded avatar image of `account` inside an open write transaction, and takes its
/// bytes off the account.
fn txn_drop_avatar_image(txn: &WriteTxn<'_>, account: &AccountId) -> DbResult<()> {
    let removed = txn
        .open_table(AVATARS)
        .context("Failed to open the avatars table")?
        .remove(account.as_str())
        .context("Failed to remove the avatar row")?
        .map_or(0, |guard| guard.value().len() as u64);
    txn_count_usage(txn, account.as_str(), 0, removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::support::{db_with_member, leave_room};
    use crate::db::{QuotaExceeded, Stranded, in_chain};
    use crate::models::{BreakActivity, Quota};

    #[test]
    fn set_avatar_image_should_return_the_settings_it_wrote() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("avatar.redb").to_str().expect("utf8")).expect("db");
        let account = db.create_user("admin").expect("admin");
        let before = db.settings(&account).expect("settings");

        let written = db.set_avatar_image(&account, b"image").expect("image");

        assert_eq!(written.avatar.kind, AvatarKind::Image);
        assert_eq!(
            written.avatar.image_version,
            before.avatar.image_version + 1
        );
    }

    #[test]
    fn set_avatar_image_should_carry_the_account_gone_text_under_its_context() {
        // Open a database that holds only the admin account
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("avatar.redb").to_str().expect("utf8")).expect("db");
        db.create_user("admin").expect("admin");
        let ghost = AccountId::new("no-such-account");

        // Store an avatar for an account that does not exist
        let error = db
            .set_avatar_image(&ghost, b"image")
            .expect_err("a deleted account");

        // The message leads with its cause's text, and the cause stays in the chain
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to check that the account is not stranded: {}",
                Stranded::AccountGone
            )
        );
        let chain: &(dyn std::error::Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&Stranded::AccountGone));
    }

    #[test]
    fn set_avatar_image_should_carry_the_stored_bytes_text_under_its_context() {
        // Fill a member's storage
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("avatar.redb"));
        leave_room(&db, &member, 0);

        // Store an avatar image for the member
        let error = db
            .set_avatar_image(&member, b"image")
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::StoredMibPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!("Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn std::error::Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn update_settings_with_text_avatar_should_carry_the_account_gone_text_under_its_context() {
        // Open a database that holds only the admin account
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("avatar.redb").to_str().expect("utf8")).expect("db");
        db.create_user("admin").expect("admin");
        let ghost = AccountId::new("no-such-account");

        // Save a text avatar for an account that does not exist
        let error = db
            .update_settings_with_text_avatar(&ghost, Avatar::default(), |_| ())
            .expect_err("a deleted account");

        // The message leads with its cause's text, and the cause stays in the chain
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to check that the account is not stranded: {}",
                Stranded::AccountGone
            )
        );
        let chain: &(dyn std::error::Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&Stranded::AccountGone));
    }

    #[test]
    fn a_text_avatar_should_save_over_a_stored_setting_past_a_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("avatar.redb").to_str().expect("utf8")).expect("db");
        let account = db.create_user("admin").expect("admin");
        let stored = Settings {
            break_activities: vec![BreakActivity {
                id: "act-old".to_string(),
                name: "Walk".to_string(),
                description: "d".repeat(300),
                daily_goal: 1,
                daily_limit: None,
            }],
            ..Settings::default()
        };
        let txn = db.db.begin_write().expect("write");
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &stored).expect("settings");
        txn.commit().expect("commit");
        db.set_avatar_image(&account, b"image").expect("image");

        let mut edited = db.settings(&account).expect("settings");
        edited.dismissed_hints.push("members".to_string());
        let text = Avatar {
            text: "AB".to_string(),
            ..Avatar::default()
        };
        db.update_settings_with_text_avatar(&account, text, |settings| *settings = edited)
            .expect("the stored text past the cap stays savable");

        let kept = db.settings(&account).expect("settings");
        assert_eq!(kept.avatar.kind, AvatarKind::Text);
        assert_eq!(kept.avatar.text, "AB");
        assert_eq!(kept.avatar.image_version, 1);
        assert_eq!(kept.dismissed_hints, vec!["members".to_string()]);
        assert!(db.avatar_image(&account).expect("read").is_none());
    }
}
