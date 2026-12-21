//! Two people in one database. The compiler makes every caller name a person; only these
//! tests can tell whether the SQL listens.

use sqlx::SqlitePool;

use super::{
    catalogue::{fetch_catalogue, fetch_title},
    connections::{self, Connection, ListRead, PlexRead, Problem, Source},
    init_pool,
    user_data::{clear_rating, import_ratings, replace_anilist_ratings, set_rating},
    users::UserId,
    watch_state::{
        load, record_streaming, replace_anilist, replace_plex, set_manual, Mark, WatchState,
    },
};
use crate::import::imdb_ratings::{RatedTitle, RatingImport};
use crate::models::{TitleKind, WatchStatus};
use crate::sync::anilist_ratings::SyncedRating;
use crate::sync::WatchRecord;

const A: UserId = UserId::OWNER;
const B: UserId = UserId(2);
const DAY: i64 = 86_400;
/// After anything `set_manual` or `set_rating` writes, whenever this runs.
const LATER: i64 = i64::MAX / 4;

fn url(dir: &tempfile::TempDir) -> String {
    let db = dir.path().join("test.db");
    format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"))
}

/// A database with accounts A and B, and titles tt1 to tt4.
async fn two_accounts() -> (SqlitePool, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let pool = init_pool(&url(&dir)).await.unwrap();
    sqlx::query("INSERT INTO users (id, is_admin, must_change) VALUES (2, 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    for n in 1..=4 {
        sqlx::query(
            "INSERT INTO titles (imdb_id, title, year, type, added_at)
             VALUES (?, 'T', 2020, 'series', '2020-01-01 00:00:00')",
        )
        .bind(format!("tt{n}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    (pool, dir)
}

fn play(key: &str, played: i64, episodes: i64, played_at: i64) -> WatchRecord {
    WatchRecord {
        key: key.into(),
        played,
        episodes: Some(episodes),
        played_at,
        film: false,
    }
}

fn synced(key: &str, rating: i64) -> SyncedRating {
    SyncedRating {
        key: key.into(),
        rating,
        updated_at: 1_600_000_000,
        title: RatedTitle {
            title: key.into(),
            year: 2012,
            kind: TitleKind::Series,
            genres: String::new(),
        },
    }
}

fn imported(key: &str, rating: i64) -> RatingImport {
    RatingImport {
        imdb_id: key.into(),
        rating,
        rated_at: Some("2019-01-01".into()),
        title: None,
    }
}

/// Both connections of one person, which `give_everything` made.
async fn links(pool: &SqlitePool, user: UserId) -> (Connection, Connection) {
    let of = |source| async move { connections::of(pool, user, source).await.unwrap().unwrap() };
    (of(Source::Plex).await, of(Source::Anilist).await)
}

fn plays(records: &[WatchRecord]) -> PlexRead {
    PlexRead {
        records: records.to_vec(),
        libraries: "1".into(),
    }
}

fn list(states: &[(String, Mark, i64)], ratings: Vec<SyncedRating>) -> ListRead {
    ListRead {
        owner: 77,
        states: states.to_vec(),
        ratings,
    }
}

/// Something from every source: tt1 finished on Plex with a new episode and tt4 started,
/// tt2 marked and rated by hand, tt3 on `AniList`.
async fn give_everything(pool: &SqlitePool, user: UserId) {
    for source in ["plex", "anilist"] {
        sqlx::query("INSERT OR REPLACE INTO connections (user_id, source, account, label) VALUES (?1, ?2, ?1, '')")
            .bind(user)
            .bind(source)
            .execute(pool)
            .await
            .unwrap();
    }
    for (episodes, now) in [(10, 100), (11, 200)] {
        let scan = [play("tt1", 10, episodes, 60), play("tt4", 1, 5, 60)];
        replace_plex(pool, user, &scan, now).await.unwrap();
    }
    set_manual(pool, user, "tt2", WatchStatus::InProgress)
        .await
        .unwrap();
    set_rating(pool, user, "tt2", 9).await.unwrap();
    replace_anilist(pool, user, &[("tt3".into(), Mark::Watched, 5)])
        .await
        .unwrap();
    replace_anilist_ratings(pool, user, &[synced("tt3", 8)])
        .await
        .unwrap();
}

/// Everything stored about one person, row by row.
async fn rows(pool: &SqlitePool, user: UserId) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT 'rating ' || imdb_id || ' ' || rating || ' ' || rated_at || ' ' || source
             FROM user_ratings WHERE user_id = ?1
         UNION ALL SELECT 'mark ' || imdb_id || ' ' || source || ' ' || status || ' ' || at
             FROM watch_state WHERE user_id = ?1
         UNION ALL SELECT 'plex ' || imdb_id || ' ' || COALESCE(arrived_at, '-') || ' '
                 || episodes || ' ' || played
             FROM plex_shows WHERE user_id = ?1
         UNION ALL SELECT 'link ' || source || ' ' || account || ' ' || COALESCE(read_at, '-')
                 || ' ' || COALESCE(error, '-')
             FROM connections WHERE user_id = ?1
         ORDER BY 1",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Everything one person is shown.
async fn shown(pool: &SqlitePool, user: UserId) -> serde_json::Value {
    let mut states: Vec<(String, WatchState)> =
        load(pool, user, None).await.unwrap().into_iter().collect();
    states.sort_by(|a, b| a.0.cmp(&b.0));
    let mut details = Vec::new();
    for id in 1..=4 {
        details.push(fetch_title(pool, user, id).await.unwrap());
    }
    serde_json::json!({
        "states": format!("{states:?}"),
        "catalogue": fetch_catalogue(pool, user).await.unwrap(),
        "details": details,
    })
}

/// Run one write for B, with A holding something from every source, and check that A
/// keeps every row and sees the same.
macro_rules! b_never_changes_a {
    ($($name:ident: |$pool:ident| $write:block)+) => {$(
        #[tokio::test]
        async fn $name() {
            let ($pool, _dir) = two_accounts().await;
            give_everything(&$pool, A).await;
            give_everything(&$pool, B).await;
            let before = (rows(&$pool, A).await, shown(&$pool, A).await);
            let b_before = rows(&$pool, B).await;
            assert_eq!(before.0.len(), 10, "{:?}", before.0);
            $write
            assert_ne!(rows(&$pool, B).await, b_before, "the write did nothing");
            assert_eq!((rows(&$pool, A).await, shown(&$pool, A).await), before);
        }
    )+};
}

b_never_changes_a! {
    bs_rating_leaves_a_alone: |pool| {
        set_rating(&pool, B, "tt2", 3).await.unwrap();
    }
    bs_cleared_rating_leaves_a_alone: |pool| {
        clear_rating(&pool, B, "tt2").await.unwrap();
    }
    bs_mark_leaves_a_alone: |pool| {
        set_manual(&pool, B, "tt2", WatchStatus::Unseen).await.unwrap();
        set_manual(&pool, B, "tt1", WatchStatus::Watched).await.unwrap();
    }
    bs_import_leaves_a_alone: |pool| {
        import_ratings(&pool, B, &[imported("tt2", 2), imported("tt3", 2)]).await.unwrap();
    }
    bs_plex_scan_leaves_a_alone: |pool| {
        let scan = [play("tt1", 3, 12, 900), play("tt4", 1, 2, 900)];
        replace_plex(&pool, B, &scan, 1_000).await.unwrap();
    }
    bs_empty_plex_scan_leaves_a_alone: |pool| {
        replace_plex(&pool, B, &[], 1_000).await.unwrap();
    }
    bs_anilist_leaves_a_alone: |pool| {
        let list = [("tt3".into(), Mark::Dropped, 900), ("tt2".into(), Mark::Watched, LATER)];
        replace_anilist(&pool, B, &list).await.unwrap();
    }
    bs_empty_anilist_leaves_a_alone: |pool| {
        replace_anilist(&pool, B, &[]).await.unwrap();
    }
    bs_anilist_ratings_leave_a_alone: |pool| {
        replace_anilist_ratings(&pool, B, &[synced("tt3", 2), synced("tt4", 2)]).await.unwrap();
    }
    bs_empty_anilist_ratings_leave_a_alone: |pool| {
        replace_anilist_ratings(&pool, B, &[]).await.unwrap();
    }
    bs_refreshes_leave_a_alone: |pool| {
        let (plex, anilist) = links(&pool, B).await;
        let read = plays(&[play("tt1", 3, 12, 900)]);
        assert!(connections::refresh_plex(&pool, &plex, &read, 1_000).await.unwrap().is_some());
        let read = list(&[("tt3".into(), Mark::Dropped, 900)], vec![synced("tt3", 2)]);
        assert!(connections::refresh_anilist(&pool, &anilist, &read, 1_000).await.unwrap().is_some());
    }
    bs_new_connections_leave_a_alone: |pool| {
        let read = plays(&[play("tt1", 3, 12, 900)]);
        connections::connect_plex(&pool, B, Some("2"), ("20", "x"), &read, 1_000).await.unwrap();
        let read = list(&[("tt3".into(), Mark::Dropped, 900)], vec![synced("tt3", 2)]);
        // The very list A follows.
        connections::connect_anilist(&pool, B, Some("2"), "1", &read, 1_000).await.unwrap();
    }
    bs_disconnected_plex_leaves_a_alone: |pool| {
        connections::disconnect(&pool, B, Source::Plex).await.unwrap();
    }
    bs_disconnected_anilist_leaves_a_alone: |pool| {
        connections::disconnect(&pool, B, Source::Anilist).await.unwrap();
    }
    bs_failures_leave_a_alone: |pool| {
        let (plex, anilist) = links(&pool, B).await;
        for c in [&plex, &anilist] {
            connections::note_failure(&pool, c, Problem::PlexTv, 1_000).await.unwrap();
        }
    }
}

#[tokio::test]
async fn the_same_title_has_a_rating_for_each_person() {
    let (pool, _dir) = two_accounts().await;
    set_rating(&pool, A, "tt1", 9).await.unwrap();
    set_rating(&pool, B, "tt1", 3).await.unwrap();
    for (user, rating) in [(A, 9), (B, 3)] {
        assert_eq!(
            fetch_title(&pool, user, 1).await.unwrap().unwrap().rating,
            Some(rating)
        );
        assert_eq!(
            fetch_catalogue(&pool, user).await.unwrap()[0].rating,
            Some(rating)
        );
    }
}

/// The other direction: B gets the same rows whatever A has.
#[tokio::test]
async fn what_a_has_never_changes_bs_result() {
    let mut results = Vec::new();
    for a_has_rows in [false, true] {
        let (pool, _dir) = two_accounts().await;
        if a_has_rows {
            give_everything(&pool, A).await;
            set_rating(&pool, A, "tt4", 10).await.unwrap();
        }
        // A finished tt1. B is partway through and has not played it since the last sync,
        // which is also how a finished show that gained episodes looks.
        for now in [300, 400] {
            replace_plex(&pool, B, &[play("tt1", 10, 12, 50)], now)
                .await
                .unwrap();
        }
        replace_anilist(&pool, B, &[("tt3".into(), Mark::InProgress, 7)])
            .await
            .unwrap();
        // Ratings A made by hand must not count as B's own.
        let n = replace_anilist_ratings(&pool, B, &[synced("tt2", 6), synced("tt3", 7)])
            .await
            .unwrap();
        assert_eq!(n, 2, "a_has_rows = {a_has_rows}");
        import_ratings(&pool, B, &[imported("tt4", 5)])
            .await
            .unwrap();
        let states = load(&pool, B, None).await.unwrap();
        assert_eq!(
            states["tt1"],
            WatchState {
                status: WatchStatus::InProgress,
                new_episodes: false
            },
            "a_has_rows = {a_has_rows}"
        );
        results.push((rows(&pool, B).await, shown(&pool, B).await));
    }
    assert_eq!(results[0], results[1]);
}

#[tokio::test]
async fn one_persons_plex_arrival_is_not_anothers() {
    let (pool, _dir) = two_accounts().await;
    let finished = [play("tt1", 10, 10, 60)];
    replace_plex(&pool, A, &finished, 100).await.unwrap();
    replace_plex(&pool, B, &finished, 100).await.unwrap();
    replace_plex(&pool, A, &[play("tt1", 10, 11, 60)], 200)
        .await
        .unwrap();
    assert!(load(&pool, A, None).await.unwrap()["tt1"].new_episodes);
    assert!(!load(&pool, B, None).await.unwrap()["tt1"].new_episodes);
    // A service adding an episode is news to both.
    record_streaming(&pool, &[("tt1".into(), 10 * DAY)])
        .await
        .unwrap();
    for user in [A, B] {
        assert!(load(&pool, user, None).await.unwrap()["tt1"].new_episodes);
        assert!(load(&pool, user, Some("tt1")).await.unwrap()["tt1"].new_episodes);
    }
}

/// For you learns from these descriptions, and they are shared.
#[tokio::test]
async fn an_import_does_not_redescribe_what_somebody_else_rated() {
    let (pool, _dir) = two_accounts().await;
    let described = |title: &str| RatingImport {
        title: Some(RatedTitle {
            title: title.into(),
            ..synced("tt90", 9).title
        }),
        ..imported("tt90", 9)
    };
    let title = || {
        sqlx::query_scalar::<_, String>("SELECT title FROM rated_titles WHERE imdb_id = 'tt90'")
            .fetch_one(&pool)
    };
    for (user, sent, stored) in [
        (A, "Heat", "Heat"),
        (B, "Calor", "Heat"),
        // Nor the first person's, now that both rated it.
        (A, "Hitze", "Heat"),
    ] {
        import_ratings(&pool, user, &[described(sent)])
            .await
            .unwrap();
        assert_eq!(title().await.unwrap(), stored, "{user:?} sent {sent}");
    }
    // Alone with it, a person's newer export still corrects the text.
    clear_rating(&pool, B, "tt90").await.unwrap();
    import_ratings(&pool, A, &[described("Hitze")])
        .await
        .unwrap();
    assert_eq!(title().await.unwrap(), "Hitze");
}

#[tokio::test]
async fn a_write_without_an_owner_fails() {
    let (pool, _dir) = two_accounts().await;
    for sql in [
        "INSERT INTO user_ratings (imdb_id, rating) VALUES ('tt1', 5)",
        "INSERT INTO watch_state (imdb_id, source, status, at) VALUES ('tt1', 'plex', 'watched', 1)",
        "INSERT INTO plex_shows (imdb_id, episodes, played) VALUES ('tt1', 1, 1)",
        "INSERT INTO connections (source, account, label) VALUES ('plex', '5', '')",
    ] {
        let err = sqlx::query(sql).execute(&pool).await.unwrap_err();
        assert!(err.to_string().contains("user_id"), "{sql}: {err}");
    }
}

/// The database as the release before accounts left it, then upgraded.
#[tokio::test]
async fn accounts_migration_gives_everything_to_account_1() {
    let dir = tempfile::tempdir().unwrap();
    let opts: sqlx::sqlite::SqliteConnectOptions = url(&dir).parse().unwrap();
    let old = SqlitePool::connect_with(opts.create_if_missing(true))
        .await
        .unwrap();
    sqlx::migrate!("./migrations")
        .run_to(14, &old)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO user_ratings (imdb_id, rating, rated_at, source) VALUES
            ('tt1', 9, '2026-05-01 10:00:00', 'user'),
            ('tt2', 7, '2019-03-04 05:06:07', 'anilist')",
        "INSERT INTO watch_state (imdb_id, source, status, at) VALUES
            ('tt3', 'manual', 'in_progress', 11),
            ('tt4', 'plex', 'watched', 22),
            ('tt5', 'anilist', 'dropped', 33),
            ('tt6', 'plex', 'watched', 22)",
        // All four values, streaming only, and counts with no arrival.
        "INSERT INTO show_episodes
            (imdb_id, streaming_at, plex_at, plex_episodes, plex_played) VALUES
            ('tt4', 1000000, 44, 11, 10),
            ('tt1', 3000000000, NULL, NULL, NULL),
            ('tt6', NULL, NULL, 5, 5)",
    ] {
        sqlx::query(sql).execute(&old).await.unwrap();
    }
    old.close().await;

    let pool = init_pool(&url(&dir)).await.unwrap();
    let state = |status, new_episodes| WatchState {
        status,
        new_episodes,
    };
    // What release 0014 answered for these rows, by its own rules.
    let expected = [
        ("tt1", state(WatchStatus::Watched, true)),
        ("tt2", state(WatchStatus::Watched, false)),
        ("tt3", state(WatchStatus::InProgress, false)),
        ("tt4", state(WatchStatus::Watched, true)),
        ("tt5", state(WatchStatus::Watched, false)),
        ("tt6", state(WatchStatus::Watched, false)),
    ];
    assert_eq!(
        load(&pool, A, None).await.unwrap(),
        expected.map(|(k, s)| (k.to_string(), s)).into()
    );
    assert_eq!(
        rows(&pool, A).await,
        [
            // Still fed by the server's token, whoever's that is.
            "link plex  - -",
            "mark tt3 manual in_progress 11",
            "mark tt4 plex watched 22",
            "mark tt5 anilist dropped 33",
            "mark tt6 plex watched 22",
            "plex tt4 44 11 10",
            "plex tt6 - 5 5",
            "rating tt1 9 2026-05-01 10:00:00 user",
            "rating tt2 7 2019-03-04 05:06:07 anilist",
        ]
    );
    let streaming: Vec<(String, i64)> =
        sqlx::query_as("SELECT imdb_id, streaming_at FROM show_episodes ORDER BY imdb_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        streaming,
        [("tt1".into(), 3_000_000_000), ("tt4".into(), 1_000_000)]
    );
    // It is nobody's yet, and an admin's once claimed.
    let owner: (i64, Option<String>, Option<String>, bool, bool) =
        sqlx::query_as("SELECT id, name, password_hash, is_admin, must_change FROM users")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(owner, (1, None, None, true, false));
}
