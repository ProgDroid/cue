//! Nights and presses of a button, against a stand-in Plex and `AniList`.

use super::*;
use crate::db::user_data::set_rating;
use crate::db::{app_meta, init_pool, rated_titles, users};
use crate::sync::fake_anilist::FakeAniList;
use crate::sync::fake_plex::{FakePlex, Trouble, ANA, BO, CY};
use crate::sync::plex::PlexClient;
use crate::sync::{CatalogueSource, SyncRunner};

const A: UserId = UserId::OWNER;
const B: UserId = UserId(2);
const C: UserId = UserId(3);

/// Accounts A, B and C, a Plex whose token is Ana's, and `AniList`.
struct World {
    pool: SqlitePool,
    dir: tempfile::TempDir,
    plex: FakePlex,
    lists: FakeAniList,
}

impl World {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        for name in ["Bo", "Cy"] {
            users::create(&pool, name, "h").await.unwrap();
        }
        // Fresh, so nobody fetches the real one.
        std::fs::write(
            dir.path().join("anime-list-full.json"),
            r#"[{"anilist_id":1,"imdb_id":["tt21"]},{"anilist_id":2,"imdb_id":["tt22"]}]"#,
        )
        .unwrap();
        Self {
            pool,
            dir,
            plex: FakePlex::start(),
            lists: FakeAniList::start(),
        }
    }

    /// cue as it runs with this `PLEX_TOKEN`.
    fn people(&self, token: &str) -> People {
        let url = self.plex.url.clone();
        let plex = PlexHome::new(url.clone(), token.into()).with_cloud(url);
        let data_dir = self.dir.path().to_path_buf();
        People {
            anilist: AniList::at(self.lists.url.clone()),
            ..People::new(self.pool.clone(), data_dir, Some(plex), None)
        }
    }

    /// One nightly sync, as the server does it.
    async fn night(&self, token: &str) {
        let plex = PlexClient::new(self.plex.url.clone(), token.into());
        let runner = SyncRunner::new(
            self.pool.clone(),
            vec![Arc::new(plex) as Arc<dyn CatalogueSource>],
            None,
            None,
            Some(Arc::new(self.people(token))),
            None,
        );
        assert!(runner.try_start());
        while runner.is_running() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// What one person has from outside, in short.
    async fn rows(&self, user: UserId) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT source || ' ' || imdb_id || ' ' || status
                 FROM watch_state WHERE user_id = ?1
             UNION ALL SELECT 'rating ' || imdb_id || ' ' || rating || ' ' || source
                 FROM user_ratings WHERE user_id = ?1
             ORDER BY 1",
        )
        .bind(user)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn link(&self, user: UserId, source: Source) -> Connection {
        let link = connections::of(&self.pool, user, source).await.unwrap();
        link.unwrap()
    }

    async fn error(&self, user: UserId, source: Source) -> Option<String> {
        self.link(user, source).await.error
    }

    /// Account 1 as an older version left it: a watched film that is no longer on Plex,
    /// and a finished show that has gained an episode.
    async fn history(&self) {
        for sql in [
            "INSERT INTO watch_state VALUES (1, 'tt90', 'plex', 'watched', 5)",
            "INSERT INTO watch_state VALUES (1, 'tt2', 'plex', 'watched', 60)",
            "INSERT INTO plex_shows VALUES (1, 'tt2', 70, 11, 10)",
        ] {
            sqlx::query(sql).execute(&self.pool).await.unwrap();
        }
        self.plex
            .set(|f| f.person(ANA).shows = vec![("tt2", 10, 11)]);
    }

    /// Make plex.tv unreachable, and leave the Plex server alone.
    fn plex_tv_down(&self) {
        self.plex.set(|f| {
            for step in ["users", "switch", "owner", "whoami", "resources"] {
                f.trouble(step, Trouble::Status(503));
            }
        });
    }
}

fn problem<T: std::fmt::Debug>(r: Result<T, Refused>) -> Problem {
    match r {
        Err(Refused::Problem(p)) => p,
        other => panic!("{other:?}"),
    }
}

const NOTHING: [&str; 0] = [];
const ANAS: [&str; 2] = ["plex tt2 watched", "plex tt4 watched"];
const BOS: [&str; 1] = ["plex tt1 watched"];
const CYS: [&str; 2] = ["plex tt2 in_progress", "plex tt3 watched"];

#[actix_web::test]
async fn everybody_gets_their_own() {
    let w = World::new().await;
    let people = w.people("owner");
    w.lists.list("ana", 7, &[(1, "COMPLETED", 80)]);
    w.lists.list("bo", 8, &[(2, "CURRENT", 30)]);
    let played = people.connect_plex(B, Some(BO)).await.unwrap();
    assert_eq!(played, Played { films: 1, shows: 0 });
    let listed = people.connect_anilist(A, "ana").await.unwrap();
    assert_eq!(
        listed,
        Listed {
            titles: 1,
            scores: 1
        }
    );
    people.connect_anilist(B, "bo").await.unwrap();
    let expected = |plex: &[&str], anilist: [&str; 2]| {
        let mut all: Vec<String> = plex
            .iter()
            .chain(&anilist)
            .map(ToString::to_string)
            .collect();
        all.sort();
        all
    };
    let a = ["anilist tt21 watched", "rating tt21 8 anilist"];
    let b = ["anilist tt22 in_progress", "rating tt22 3 anilist"];
    assert_eq!(w.rows(A).await, a, "the plays come at night");
    assert_eq!(w.rows(B).await, expected(&BOS, b));

    w.plex.set(|f| f.person(BO).films.push(("tt5", 1)));
    w.lists.list("bo", 8, &[(2, "COMPLETED", 60)]);
    w.night("owner").await;
    assert_eq!(w.rows(A).await, expected(&ANAS, a));
    let b = ["anilist tt22 watched", "rating tt22 6 anilist"];
    let bos = ["plex tt1 watched", "plex tt5 watched"];
    assert_eq!(w.rows(B).await, expected(&bos, b));
    assert_eq!(w.rows(C).await, NOTHING);
}

#[actix_web::test]
async fn one_failure_stops_nobody() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(B, Some(BO)).await.unwrap();
    people.connect_plex(C, Some(CY)).await.unwrap();
    w.lists.list("bo", 8, &[(2, "COMPLETED", 60)]);
    people.connect_anilist(B, "bo").await.unwrap();
    let before = w.rows(B).await;
    w.plex.set(|f| {
        f.person(BO).shared = false;
        f.person(BO).films.push(("tt5", 1));
        f.person(CY).films.push(("tt6", 1));
    });
    w.lists.set(|s| s.broken = Some((500, "oops")));
    w.night("owner").await;
    assert_eq!(w.rows(B).await, before);
    assert!(w.rows(C).await.contains(&"plex tt6 watched".into()));
    let failing = w.link(B, Source::Plex).await;
    assert_eq!(failing.error.as_deref(), Some("not_shared"));
    assert!(failing.failing_since.is_some());
    let list = w.error(B, Source::Anilist).await;
    assert_eq!(list.as_deref(), Some("anilist_down"));
    for user in [A, C] {
        assert_eq!(w.error(user, Source::Plex).await, None);
    }

    w.plex.set(|f| f.person(BO).shared = true);
    w.lists.set(|s| s.broken = None);
    w.night("owner").await;
    assert!(w.rows(B).await.contains(&"plex tt5 watched".into()));
    let well = w.link(B, Source::Plex).await;
    assert_eq!((well.error, well.failing_since), (None, None));
    assert_eq!(w.error(B, Source::Anilist).await, None);
}

#[actix_web::test]
async fn a_night_does_not_believe_what_a_press_of_the_button_does() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(C, Some(CY)).await.unwrap();
    w.lists.list("cy", 9, &[(2, "CURRENT", 60)]);
    people.connect_anilist(C, "cy").await.unwrap();
    let before = w.rows(C).await;

    w.plex.set(|f| f.person(CY).libraries = vec!["1"]);
    for (list, code) in [
        (vec![], "empty_list"),
        (vec![(2, "CURRENT", 0)], "no_scores"),
    ] {
        w.lists.list("cy", 9, &list);
        w.night("owner").await;
        assert_eq!(w.rows(C).await, before);
        let error = w.error(C, Source::Anilist).await;
        assert_eq!(error.as_deref(), Some(code));
        let error = w.error(C, Source::Plex).await;
        assert_eq!(error.as_deref(), Some("library_missing"));
    }
    // The name now leads to somebody else.
    w.lists.list("cy", 10, &[(1, "COMPLETED", 90)]);
    w.night("owner").await;
    assert_eq!(w.rows(C).await, before);
    let error = w.error(C, Source::Anilist).await;
    assert_eq!(error.as_deref(), Some("wrong_person"));

    people.connect_plex(C, None).await.unwrap();
    w.lists.list("cy", 9, &[]);
    people.connect_anilist(C, "cy").await.unwrap();
    assert_eq!(w.rows(C).await, ["plex tt3 watched"]);
    w.night("owner").await;
    for source in [Source::Plex, Source::Anilist] {
        assert_eq!(w.error(C, source).await, None);
    }
}

#[actix_web::test]
async fn reading_again_on_the_first_day_loses_nothing() {
    let w = World::new().await;
    w.history().await;
    let state = || async {
        crate::db::watch_state::load(&w.pool, A, None)
            .await
            .unwrap()
    };
    let before = state().await;
    assert!(before["tt2"].new_episodes);
    let people = w.people("owner");

    // Until plex.tv has said whose the token is, nothing is touched.
    w.plex_tv_down();
    assert_eq!(problem(people.connect_plex(A, None).await), Problem::PlexTv);
    assert_eq!(
        problem(people.connect_plex(B, Some(ANA)).await),
        Problem::PlexTv
    );
    assert_eq!(problem(people.profiles().await), Problem::PlexTv);
    assert_eq!(state().await, before);

    w.plex.set(crate::sync::fake_plex::State::repair);
    // The main profile is not free, though account 1 has not been read yet. A list that
    // happens to be called like a profile does not count.
    w.lists.list(BO, 9, &[]);
    people.connect_anilist(C, BO).await.unwrap();
    let owners: Vec<_> = people.profiles().await.unwrap();
    let owners: Vec<_> = owners.iter().map(|(p, u)| (p.id.as_str(), *u)).collect();
    assert_eq!(owners, [(ANA, Some(A)), (BO, None), (CY, None)]);
    let taken = people.connect_plex(B, Some(ANA)).await;
    assert!(matches!(taken, Err(Refused::Taken)), "{taken:?}");

    for profile in [None, Some(ANA)] {
        people.connect_plex(A, profile).await.unwrap();
        let after = state().await;
        assert_eq!(after["tt90"], before["tt90"], "gone from Plex");
        assert_eq!(after["tt2"], before["tt2"], "with a new episode");
        assert_eq!(after.len(), before.len() + 1, "and the film Ana has played");
    }
    assert_eq!(w.link(A, Source::Plex).await.label, "Ana");
}

#[actix_web::test]
async fn plex_tv_down_does_not_stop_the_main_profile() {
    for asked_before in [false, true] {
        let w = World::new().await;
        let people = w.people("owner");
        if asked_before {
            people.connect_plex(B, Some(BO)).await.unwrap();
        }
        w.plex_tv_down();
        w.night("owner").await;
        assert_eq!(w.rows(A).await, ANAS, "asked before: {asked_before}");
        assert_eq!(w.error(A, Source::Plex).await, None);
        if asked_before {
            assert_eq!(w.error(B, Source::Plex).await.as_deref(), Some("plex_tv"));
            assert_eq!(w.rows(B).await, BOS);
        } else {
            assert_eq!(w.link(A, Source::Plex).await.account, "");
            w.plex.set(crate::sync::fake_plex::State::repair);
            w.night("owner").await;
            assert_eq!(w.link(A, Source::Plex).await.account, ANA);
        }
    }
}

#[actix_web::test]
async fn a_new_token_brings_account_1_nothing_of_somebody_elses() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(C, Some(CY)).await.unwrap();
    w.night("owner").await;
    assert_eq!(w.rows(A).await, ANAS);

    // plex.tv is silent: the new token could be anybody's.
    w.plex.set(|f| {
        f.tokens.insert("bos".into(), BO.into());
        f.person(BO).films.push(("tt7", 1));
    });
    w.plex_tv_down();
    w.night("bos").await;
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.error(A, Source::Plex).await.as_deref(), Some("plex_tv"));
    let films: Vec<String> = sqlx::query_scalar("SELECT imdb_id FROM titles ORDER BY imdb_id")
        .fetch_all(&w.pool)
        .await
        .unwrap();
    assert!(films.contains(&"tt7".into()), "the library still syncs");

    // It is Bo's, whom nobody has: still nothing. A is reached by switching instead.
    w.plex.set(crate::sync::fake_plex::State::repair);
    w.night("bos").await;
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.error(A, Source::Plex).await, None);
    assert!(w.plex.calls().contains(&format!("switch {ANA}")));

    // Now B has that profile, which is the main one.
    let played = w.people("bos").connect_plex(B, Some(BO)).await.unwrap();
    assert_eq!(played, Played { films: 2, shows: 0 });
    w.plex.set(|f| f.person(BO).films.push(("tt8", 1)));
    w.night("bos").await;
    let bos = ["plex tt1 watched", "plex tt7 watched", "plex tt8 watched"];
    assert_eq!(w.rows(B).await, bos);
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.rows(C).await, CYS);
}

#[actix_web::test]
async fn the_old_token_coming_back_feeds_account_1_again() {
    let w = World::new().await;
    w.night("owner").await;
    w.plex.set(|f| {
        f.tokens.insert("cys".into(), CY.into());
    });
    w.plex_tv_down();
    w.night("cys").await;
    assert_eq!(connections::main_person(&w.pool).await.unwrap(), None);
    w.plex.set(|f| {
        f.repair();
        f.person(ANA).films.push(("tt9", 1));
    });
    w.night("owner").await;
    assert!(w.rows(A).await.contains(&"plex tt9 watched".into()));
    assert_eq!(
        connections::main_person(&w.pool)
            .await
            .unwrap()
            .unwrap()
            .user,
        A
    );
}

#[actix_web::test]
async fn a_dead_token_is_named_for_everybody() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(B, Some(BO)).await.unwrap();
    w.night("owner").await;
    let (a, b) = (w.rows(A).await, w.rows(B).await);
    w.plex.set(|f| f.tokens.clear());
    w.night("owner").await;
    for user in [A, B] {
        let link = w.link(user, Source::Plex).await;
        assert_eq!(link.error.as_deref(), Some("token_refused"), "{user:?}");
        assert!(link.failing_since.is_some());
    }
    w.plex
        .set(|f| drop(f.tokens.insert("owner".into(), ANA.into())));
    w.plex.set(|f| f.trouble("server", Trouble::Status(503)));
    w.night("owner").await;
    for user in [A, B] {
        let error = w.error(user, Source::Plex).await;
        assert_eq!(error.as_deref(), Some("plex_server"), "{user:?}");
    }
    assert_eq!((w.rows(A).await, w.rows(B).await), (a, b));
}

#[actix_web::test]
async fn nobody_gets_the_main_profiles_plays_when_nobody_has_it() {
    let w = World::new().await;
    let people = w.people("owner");
    people.disconnect(A, Source::Plex).await.unwrap();
    people.connect_plex(B, Some(BO)).await.unwrap();
    w.night("owner").await;
    assert_eq!(w.rows(A).await, NOTHING);
    assert_eq!(w.rows(B).await, BOS);
    // And then somebody else may have it.
    people.connect_plex(C, Some(ANA)).await.unwrap();
    assert_eq!(w.rows(C).await, ANAS);
}

#[actix_web::test]
async fn who_cannot_be_connected() {
    let w = World::new().await;
    let people = w.people("owner");
    let nothing = people.connect_plex(B, None).await;
    assert!(matches!(nothing, Err(Refused::NotConnected)));
    let nobody = people.connect_plex(UserId(99), Some(BO)).await;
    assert!(matches!(nobody, Err(Refused::NoSuchUser)));
    let gone = people.connect_plex(B, Some("999")).await;
    assert_eq!(problem(gone), Problem::ProfileGone);
    let unknown = people.connect_anilist(B, "nobody").await;
    assert_eq!(problem(unknown), Problem::NoSuchList);

    // A PIN is in the way of a switch, and the main profile takes none.
    w.plex.set(|f| {
        f.person(ANA).pin = true;
        f.person(BO).pin = true;
    });
    let locked = people.connect_plex(B, Some(BO)).await;
    assert_eq!(problem(locked), Problem::HasPin);
    people.connect_plex(A, Some(ANA)).await.unwrap();

    let without = People::new(w.pool.clone(), w.dir.path().into(), None, None);
    for refused in [
        without.connect_plex(B, Some(BO)).await.err(),
        without.profiles().await.err(),
    ] {
        assert!(matches!(refused, Some(Refused::NotSetUp)), "{refused:?}");
    }
    assert!(connections::of(&w.pool, B, Source::Plex)
        .await
        .unwrap()
        .is_none());
}

#[actix_web::test]
async fn a_disconnect_during_a_read_wins() {
    for fails in [false, true] {
        let w = World::new().await;
        let people = w.people("owner");
        people.connect_plex(B, Some(BO)).await.unwrap();
        w.plex.set(|f| {
            f.person(BO).shared = !fails;
            f.trouble("resources", Trouble::Slow(Duration::from_millis(400)));
        });
        let change = async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            people.disconnect(B, Source::Plex).await.unwrap();
        };
        tokio::join!(people.sync_all(), change);
        let reads = w.plex.calls();
        let reads = reads.iter().filter(|c| *c == "resources 102").count();
        assert_eq!(reads, 2, "the read was under way");
        assert_eq!(w.rows(B).await, NOTHING, "fails: {fails}");
        let link = connections::of(&w.pool, B, Source::Plex).await.unwrap();
        assert_eq!(link, None);
    }
}

#[actix_web::test]
async fn a_slow_read_gives_up_but_not_a_slow_write() {
    let w = World::new().await;
    let mut people = w.people("owner");
    people.check_token().await.unwrap();
    people.patience = Duration::from_millis(1_000);
    w.plex
        .set(|f| f.trouble("resources", Trouble::Slow(Duration::from_secs(5))));
    let slow = people.connect_plex(B, Some(BO)).await;
    assert_eq!(problem(slow), Problem::TooSlow);
    assert_eq!(w.rows(B).await, NOTHING);
    w.plex.set(crate::sync::fake_plex::State::repair);

    // A sync is writing for longer than anybody waits for a read.
    let mut busy = w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM app_meta WHERE key = 'x'")
        .execute(&mut *busy)
        .await
        .unwrap();
    let release = async {
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        busy.commit().await.unwrap();
    };
    let (stored, ()) = tokio::join!(people.connect_plex(B, Some(BO)), release);
    assert_eq!(stored.unwrap(), Played { films: 1, shows: 0 });
    assert_eq!(w.rows(B).await, BOS);
}

#[actix_web::test]
async fn the_anilist_name_moves_once() {
    let w = World::new().await;
    w.lists.list("ana", 7, &[(1, "COMPLETED", 80)]);
    let people = w.people("owner");
    people.move_anilist_name(None).await;
    people.move_anilist_name(Some("ana")).await;
    let link = w.link(A, Source::Anilist).await;
    assert_eq!((link.account.as_str(), link.read_at), ("ana", None));
    w.night("owner").await;
    assert_eq!(w.link(A, Source::Anilist).await.checked_id, Some(7));
    assert!(w.rows(A).await.contains(&"rating tt21 8 anilist".into()));

    // Disconnected, it does not come back with the next start.
    people.disconnect(A, Source::Anilist).await.unwrap();
    people.move_anilist_name(Some("ana")).await;
    let link = connections::of(&w.pool, A, Source::Anilist).await.unwrap();
    assert_eq!(link, None);

    // Nor does it replace a name that is there, or need account 1.
    let w = World::new().await;
    w.lists.list("own", 7, &[]);
    let people = w.people("owner");
    people.connect_anilist(A, "own").await.unwrap();
    people.move_anilist_name(Some("ana")).await;
    assert_eq!(w.link(A, Source::Anilist).await.account, "own");
    let w = World::new().await;
    sqlx::query("DELETE FROM users WHERE id = 1")
        .execute(&w.pool)
        .await
        .unwrap();
    w.people("owner").move_anilist_name(Some("ana")).await;
    assert_eq!(connections::all(&w.pool).await.unwrap().len(), 0);
}

#[actix_web::test]
async fn a_missing_id_list_is_not_anilists_fault() {
    let w = World::new().await;
    w.lists.list("bo", 8, &[(2, "COMPLETED", 60)]);
    let people = w.people("owner");
    people.connect_anilist(B, "bo").await.unwrap();
    let before = w.rows(B).await;
    std::fs::write(w.dir.path().join("anime-list-full.json"), "not json").unwrap();
    let refused = people.connect_anilist(C, "bo").await;
    assert_eq!(problem(refused), Problem::IdMapDown);
    people.sync_all().await;
    let error = w.error(B, Source::Anilist).await;
    assert_eq!(error.as_deref(), Some("id_map_down"));
    assert_eq!(w.rows(B).await, before);
}

struct OneEmbedder;

#[async_trait::async_trait]
impl Embedder for OneEmbedder {
    async fn embed(&self, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|_| vec![1.0]).collect())
    }
}

#[actix_web::test]
async fn for_you_learns_from_a_new_list_at_once() {
    let w = World::new().await;
    w.lists.list("bo", 8, &[(2, "COMPLETED", 60)]);
    let mut people = w.people("owner");
    people.embedder = Some(Arc::new(OneEmbedder));
    set_rating(&w.pool, B, "tt21", 9).await.unwrap();
    people.connect_anilist(B, "bo").await.unwrap();
    let model = crate::services::embeddings::EMBED_MODEL;
    for _ in 0..400 {
        if rated_titles::load_all(&w.pool, model).await.unwrap().len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let vectors = rated_titles::load_all(&w.pool, model).await.unwrap();
    assert_eq!(vectors.len(), 1);
    // What is known of the token never holds the token.
    people.check_token().await.unwrap();
    let hash = app_meta::get(&w.pool, "plex.token_hash").await.unwrap();
    assert_eq!(hash, Some(token_hash("owner")));
}
