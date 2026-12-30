//! `plugin_lookup_retries`: the titles that wait for a metadata plugin whose lookup failed or
//! was stopped (docs/decisions.md, A failed metadata lookup is tried again).
//! [`crate::items::needing_metadata`] picks them up once their time has passed.

use crate::{Db, Result};

/// [`record_with_stopped`] for a refresh in which no lookup was stopped.
pub async fn record(
    db: &Db,
    item_id: i64,
    failed: &[String],
    waits_ms: &[i64],
    now: i64,
) -> Result<()> {
    record_with_stopped(db, item_id, failed, &[], waits_ms, now).await
}

/// Stores what a refresh of an item came to, in place of what was stored for it: the item
/// waits for the plugins in `failed`, whose lookups failed, and in `stopped`, whose lookups
/// were stopped before they had an answer, and for no other plugin.
///
/// `waits_ms` is how long it waits after the first failure in a row, after the second and so
/// on, counted from `now` (Unix ms). When a lookup fails after the last of these waits, the
/// item stops waiting for that plugin. A lookup that was stopped is neither a failure nor an
/// answer: the item is due at once, with the failures it had. A plugin or an item that was
/// deleted meanwhile is left out.
pub async fn record_with_stopped(
    db: &Db,
    item_id: i64,
    failed: &[String],
    stopped: &[String],
    waits_ms: &[i64],
    now: i64,
) -> Result<()> {
    let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
    let before: Vec<(String, i64)> = sqlx::query_as(
        "DELETE FROM plugin_lookup_retries WHERE item_id = ? RETURNING plugin_id, failures",
    )
    .bind(item_id)
    .fetch_all(&mut *tx)
    .await?;
    let failures_of = |plugin: &String| {
        before
            .iter()
            .find_map(|(id, failures)| (id == plugin).then_some(*failures))
            .unwrap_or(0)
    };
    let mut waiting = Vec::new();
    for plugin in failed {
        let failures = failures_of(plugin);
        let wait = usize::try_from(failures).ok().and_then(|n| waits_ms.get(n));
        if let Some(wait) = wait {
            waiting.push((plugin, failures + 1, now.saturating_add(*wait)));
        }
    }
    waiting.extend((stopped.iter()).map(|plugin| (plugin, failures_of(plugin), now)));
    for (plugin, failures, next_try_at) in waiting {
        sqlx::query(
            "INSERT INTO plugin_lookup_retries (item_id, plugin_id, failures, next_try_at)
             SELECT i.id, p.id, ?, ? FROM items i, plugins p WHERE i.id = ? AND p.id = ?",
        )
        .bind(failures)
        .bind(next_try_at)
        .bind(item_id)
        .bind(plugin)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Ends the wait of every title that waits for a plugin: their time is `now` (Unix ms).
pub async fn due_now(db: &Db, plugin_id: &str, now: i64) -> Result<()> {
    sqlx::query("UPDATE plugin_lookup_retries SET next_try_at = ? WHERE plugin_id = ?")
        .bind(now)
        .bind(plugin_id)
        .execute(db.pool())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::{ItemMetadata, needing_metadata, set_metadata, upsert_scanned};
    use crate::test_support::{self, scanned};
    use crate::{now_ms, plugins};
    use truckbed_core::model::{ItemKind, LibraryKind};

    const HOUR: i64 = 3_600_000;

    /// What is stored for an item: plugin, failures and next try, in plugin order.
    async fn stored(db: &Db, item_id: i64) -> Vec<(String, i64, i64)> {
        sqlx::query_as(
            "SELECT plugin_id, failures, next_try_at FROM plugin_lookup_retries
             WHERE item_id = ? ORDER BY plugin_id",
        )
        .bind(item_id)
        .fetch_all(db.pool())
        .await
        .unwrap()
    }

    fn row(plugin: &str, failures: i64, next_try_at: i64) -> (String, i64, i64) {
        (plugin.to_owned(), failures, next_try_at)
    }

    fn ids(plugins: &[&str]) -> Vec<String> {
        plugins.iter().map(|id| (*id).to_owned()).collect()
    }

    async fn install(db: &Db, plugins: &[&str]) {
        for id in plugins {
            plugins::upsert(db, id, "1.0.0", "{}").await.unwrap();
        }
    }

    /// A title that has been refreshed.
    async fn refreshed(db: &Db, lib: i64, kind: ItemKind, title: &str) -> i64 {
        let (id, _) = upsert_scanned(db, &scanned(lib, kind, title, title))
            .await
            .unwrap();
        set_metadata(db, id, &ItemMetadata::default())
            .await
            .unwrap();
        id
    }

    /// The titles the next scan refreshes.
    async fn picked(db: &Db, lib: i64) -> Vec<i64> {
        let items = needing_metadata(db, lib).await.unwrap();
        items.iter().map(|i| i.id).collect()
    }

    #[tokio::test]
    async fn a_title_waits_longer_after_every_failure_and_then_no_more() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        install(&db, &["a"]).await;
        let mut now = 1_000;
        for (failures, wait) in (1..).zip([10, 20, 40]) {
            record(&db, heat, &ids(&["a"]), &[10, 20, 40], now)
                .await
                .unwrap();
            now += wait;
            assert_eq!(stored(&db, heat).await, [row("a", failures, now)]);
        }
        record(&db, heat, &ids(&["a"]), &[10, 20, 40], now)
            .await
            .unwrap();
        assert_eq!(stored(&db, heat).await, [], "it stops waiting");
        // Whoever refreshes it by hand starts over.
        record(&db, heat, &ids(&["a"]), &[10, 20, 40], now)
            .await
            .unwrap();
        assert_eq!(stored(&db, heat).await, [row("a", 1, now + 10)]);
    }

    #[tokio::test]
    async fn a_title_is_picked_once_its_time_has_passed() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Shows).await;
        let pilot = refreshed(&db, lib, ItemKind::Episode, "Pilot").await;
        let finale = refreshed(&db, lib, ItemKind::Episode, "Finale").await;
        install(&db, &["a", "b"]).await;
        record(&db, pilot, &ids(&["a", "b"]), &[HOUR], now_ms())
            .await
            .unwrap();
        record(&db, finale, &ids(&["b"]), &[HOUR], now_ms())
            .await
            .unwrap();
        assert_eq!(picked(&db, lib).await, Vec::<i64>::new(), "not yet");

        due_now(&db, "a", now_ms()).await.unwrap();
        assert_eq!(picked(&db, lib).await, [pilot]);
        let item = crate::items::get(&db, pilot).await.unwrap().unwrap();
        assert!(item.metadata_refreshed_at.is_some());

        // Beside the ones never looked up, in the order a refresh needs.
        let (show, _) = upsert_scanned(&db, &scanned(lib, ItemKind::Series, "s", "Show"))
            .await
            .unwrap();
        assert_eq!(picked(&db, lib).await, [show, pilot]);

        let missing = async |since: Option<i64>| {
            sqlx::query("UPDATE items SET missing_since = ? WHERE id = ?")
                .bind(since)
                .bind(pilot)
                .execute(db.pool())
                .await
                .unwrap();
        };
        missing(Some(5)).await;
        assert_eq!(picked(&db, lib).await, [show], "gone from disk");
        missing(None).await;
        assert_eq!(picked(&db, lib).await, [show, pilot], "back");
    }

    #[tokio::test]
    async fn a_refresh_replaces_what_was_stored_for_its_title() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        let other = refreshed(&db, lib, ItemKind::Movie, "Other").await;
        install(&db, &["a", "b", "c"]).await;
        let failed = async |item, plugins: &[&str], now| {
            record(&db, item, &ids(plugins), &[10, 20], now)
                .await
                .unwrap();
        };
        failed(heat, &["a", "b"], 100).await;
        failed(other, &["a"], 100).await;
        assert_eq!(
            stored(&db, heat).await,
            [row("a", 1, 110), row("b", 1, 110)]
        );
        // `a` answered, `b` failed again and `c` for the first time.
        failed(heat, &["b", "c"], 200).await;
        assert_eq!(
            stored(&db, heat).await,
            [row("b", 2, 220), row("c", 1, 210)]
        );
        failed(heat, &[], 300).await;
        assert_eq!(stored(&db, heat).await, []);
        assert_eq!(stored(&db, other).await, [row("a", 1, 110)]);
    }

    /// A lookup that was stopped has the item due at once and changes no count, also after the
    /// last wait.
    #[tokio::test]
    async fn a_stopped_lookup_is_due_at_once_and_counts_as_nothing() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        install(&db, &["a", "b"]).await;
        let refresh = async |failed: &[&str], stopped: &[&str], now| {
            record_with_stopped(&db, heat, &ids(failed), &ids(stopped), &[HOUR, HOUR], now)
                .await
                .unwrap();
            stored(&db, heat).await
        };
        assert_eq!(
            refresh(&["b"], &["a"], 100).await,
            [row("a", 0, 100), row("b", 1, 100 + HOUR)]
        );
        assert_eq!(picked(&db, lib).await, [heat]);
        // Its first failure is still the first.
        assert_eq!(refresh(&["a"], &[], 200).await, [row("a", 1, 200 + HOUR)]);
        assert_eq!(refresh(&["a"], &[], 300).await, [row("a", 2, 300 + HOUR)]);
        assert_eq!(refresh(&[], &["a"], 400).await, [row("a", 2, 400)]);
        assert_eq!(refresh(&["a"], &[], 500).await, [], "it stops waiting");
    }

    /// Each failure counts, also when two are stored at the same moment.
    #[tokio::test]
    async fn failures_stored_at_once_all_count() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        install(&db, &["a"]).await;
        let mut writes = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let db = db.clone();
            writes.spawn(async move { record(&db, heat, &ids(&["a"]), &[10; 8], 100).await });
        }
        for done in writes.join_all().await {
            done.unwrap();
        }
        assert_eq!(stored(&db, heat).await, [row("a", 8, 110)]);
        db.close().await;
    }

    #[tokio::test]
    async fn nothing_waits_for_a_plugin_or_a_title_that_is_gone() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        let gone = refreshed(&db, lib, ItemKind::Movie, "Gone").await;
        install(&db, &["a", "b"]).await;
        for item in [heat, gone] {
            record(&db, item, &ids(&["a", "b"]), &[10, 20], 100)
                .await
                .unwrap();
        }
        sqlx::query("DELETE FROM items WHERE id = ?")
            .bind(gone)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(stored(&db, gone).await, []);
        assert!(plugins::delete(&db, "a").await.unwrap());
        assert_eq!(stored(&db, heat).await, [row("b", 1, 110)]);

        // Removed while it was asked, or while the title was refreshed.
        record(&db, heat, &ids(&["a", "b"]), &[10, 20], 200)
            .await
            .unwrap();
        assert_eq!(stored(&db, heat).await, [row("b", 2, 220)]);
        record(&db, gone, &ids(&["b"]), &[10, 20], 200)
            .await
            .unwrap();
        assert_eq!(stored(&db, gone).await, []);
    }

    #[tokio::test]
    async fn one_plugins_titles_are_made_due() {
        let db = test_support::db().await;
        let lib = test_support::library(&db, LibraryKind::Movies).await;
        let heat = refreshed(&db, lib, ItemKind::Movie, "Heat").await;
        let other = refreshed(&db, lib, ItemKind::Movie, "Other").await;
        install(&db, &["a", "b"]).await;
        for item in [heat, other] {
            record(&db, item, &ids(&["a", "b"]), &[10], 100)
                .await
                .unwrap();
        }
        due_now(&db, "a", 105).await.unwrap();
        for item in [heat, other] {
            assert_eq!(
                stored(&db, item).await,
                [row("a", 1, 105), row("b", 1, 110)]
            );
        }
    }
}
