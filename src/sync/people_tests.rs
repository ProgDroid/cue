//! Nights and presses of a button, against a stand-in Plex and `AniList`.

use super::testing::World;
use super::*;
use crate::db::user_data::set_rating;
use crate::db::{app_meta, rated_titles};
use crate::sync::fake_plex::{Trouble, ANA, BO, CY};

const A: UserId = UserId::OWNER;
const B: UserId = UserId(2);
const C: UserId = UserId(3);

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
    let main = |token| {
        let (pool, hash) = (w.pool.clone(), token_hash(token));
        async move { connections::main_person(&pool, Some(&hash)).await.unwrap() }
    };
    assert_eq!(main("cys").await, None);
    w.plex.set(|f| {
        f.repair();
        f.person(ANA).films.push(("tt9", 1));
    });
    w.night("owner").await;
    assert!(w.rows(A).await.contains(&"plex tt9 watched".into()));
    assert_eq!(main("owner").await.unwrap().user, A);
}

/// The token is replaced while plex.tv has never answered: nobody can tell any more whose
/// plays account 1 has had, but they are its own.
#[actix_web::test]
async fn a_token_replaced_before_plex_tv_ever_answered_is_noticed() {
    let w = World::new().await;
    w.plex_tv_down();
    w.night("owner").await;
    assert_eq!(w.rows(A).await, ANAS);
    w.plex.set(|f| {
        f.tokens.insert("bos".into(), BO.into());
    });
    w.night("bos").await;
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.error(A, Source::Plex).await.as_deref(), Some("plex_tv"));

    w.plex.set(crate::sync::fake_plex::State::repair);
    w.night("nobodys").await;
    let error = w.error(A, Source::Plex).await;
    assert_eq!(error.as_deref(), Some("token_refused"));
    // Known as soon as plex.tv says it is somebody else's, not only after a night.
    w.people("bos").check_token().await.unwrap();
    let lost = w.link(A, Source::Plex).await;
    assert_eq!(lost.error.as_deref(), Some("profile_lost"));
    assert!(lost.failing_since.is_some());
    w.night("bos").await;
    assert_eq!(w.rows(A).await, ANAS);
    let error = w.error(A, Source::Plex).await;
    assert_eq!(error.as_deref(), Some("profile_lost"));
    let people = w.people("bos");
    assert_eq!(
        problem(people.connect_plex(A, None).await),
        Problem::ProfileLost
    );
    // Chosen again, it keeps what it had, a film no longer on Plex included.
    w.plex.set(|f| f.person(ANA).films.clear());
    people.connect_plex(A, Some(ANA)).await.unwrap();
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.error(A, Source::Plex).await, None);
}

/// An open server answers a token it does not know as its owner, Ana.
#[actix_web::test]
async fn on_an_open_server_only_a_token_known_before_is_believed() {
    let w = World::new().await;
    w.plex.set(|f| f.open = true);
    w.night("owner").await;
    assert_eq!(w.rows(A).await, ANAS, "as before the update");
    w.people("owner").connect_plex(A, None).await.unwrap();

    // Her own new token brings nobody else's plays, whatever the server does.
    w.plex.set(|f| {
        f.tokens.insert("ana2".into(), ANA.into());
    });
    w.people("ana2").check_token().await.unwrap();
    // Known to plex.tv as Bo's, but not to the server.
    w.plex.set(|f| {
        f.cloud_tokens.insert("bos".into(), BO.into());
    });
    let people = w.people("bos");
    assert_eq!(problem(people.check_token().await), Problem::OpenServer);
    assert_eq!(problem(people.profiles().await), Problem::OpenServer);
    w.night("bos").await;
    assert_eq!(w.rows(A).await, ANAS);
    assert_eq!(w.rows(B).await, NOTHING);
    let error = w.error(A, Source::Plex).await;
    assert_eq!(error.as_deref(), Some("open_server"));

    // Nor may anybody new be given the main profile there.
    let people = w.people("owner");
    people.disconnect(A, Source::Plex).await.unwrap();
    let refused = people.connect_plex(C, Some(ANA)).await;
    assert_eq!(problem(refused), Problem::OpenServer);
}

#[actix_web::test]
async fn what_cannot_be_stored_is_a_failure_people_see() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(B, Some(BO)).await.unwrap();
    w.night("owner").await;
    let (a, b) = (w.rows(A).await, w.rows(B).await);
    sqlx::query(
        "CREATE TRIGGER full BEFORE INSERT ON watch_state
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    w.night("owner").await;
    for user in [A, B] {
        let error = w.error(user, Source::Plex).await;
        assert_eq!(error.as_deref(), Some("not_stored"), "{user:?}");
    }
    assert_eq!((w.rows(A).await, w.rows(B).await), (a, b));
}

/// The catalogue is stored before the plays, and may be what fails.
#[actix_web::test]
async fn a_catalogue_that_cannot_be_stored_is_a_failure_people_see() {
    let w = World::new().await;
    sqlx::query(
        "CREATE TRIGGER full BEFORE INSERT ON titles
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    w.night("owner").await;
    let error = w.error(A, Source::Plex).await;
    assert_eq!(error.as_deref(), Some("not_stored"));
}

/// The first night starts while plex.tv is down, and learns whose the token is half-way.
#[actix_web::test]
async fn a_night_keeps_its_plays_when_the_main_profile_gets_its_id_meanwhile() {
    let w = World::new().await;
    let people = w.people("owner");
    let hash = token_hash("owner");
    connections::assume_token(&w.pool, &hash).await.unwrap();
    let begun = connections::main_person(&w.pool, Some(&hash)).await;
    let begun = begun.unwrap().unwrap();
    people.check_token().await.unwrap();
    let read = PlexRead {
        records: vec![],
        libraries: "1,2".into(),
    };
    let stored = connections::refresh_plex(&w.pool, &begun, &read, 100).await;
    assert_eq!(stored.unwrap(), Some(0));
    assert_eq!(w.link(A, Source::Plex).await.account, ANA);
    // But not once it has been read since, or is another profile.
    let late = connections::refresh_plex(&w.pool, &begun, &read, 101).await;
    assert_eq!(late.unwrap(), None);
    people.connect_plex(A, Some(CY)).await.unwrap();
    sqlx::query("UPDATE connections SET read_at = NULL")
        .execute(&w.pool)
        .await
        .unwrap();
    let late = connections::refresh_plex(&w.pool, &begun, &read, 102).await;
    assert_eq!(late.unwrap(), None);
    // Nor does a read of another profile count as one of the main profile.
    let cys = w.link(A, Source::Plex).await;
    sqlx::query("UPDATE connections SET account = ?")
        .bind(ANA)
        .execute(&w.pool)
        .await
        .unwrap();
    let late = connections::refresh_plex(&w.pool, &cys, &read, 103).await;
    assert_eq!(late.unwrap(), None);
}

/// The token of somebody in the Plex Home who may not switch to others.
#[actix_web::test]
async fn a_refused_switch_is_no_outage() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(B, Some(BO)).await.unwrap();
    for (status, code) in [
        (401, "switch_refused"),
        (403, "switch_refused"),
        (500, "plex_tv"),
    ] {
        w.plex.set(|f| f.trouble("switch", Trouble::Status(status)));
        w.night("owner").await;
        let error = w.error(B, Source::Plex).await;
        assert_eq!(error.as_deref(), Some(code), "{status}");
    }
}

#[actix_web::test]
async fn a_failure_that_cannot_be_noted_stops_nothing() {
    let w = World::new().await;
    sqlx::query(
        "CREATE TRIGGER full BEFORE UPDATE ON connections
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    w.plex.set(|f| f.trouble("server", Trouble::Status(503)));
    w.night("owner").await;
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_runs")
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(runs, 1, "the failed source is on record");
}

#[actix_web::test]
async fn a_main_profile_without_libraries_is_a_failure() {
    let w = World::new().await;
    w.plex.set(|f| f.person(ANA).shows = vec![("tt2", 5, 10)]);
    w.night("owner").await;
    let before = w.rows(A).await;
    let titles = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM titles")
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    let there = titles().await;
    w.plex.set(|f| f.person(ANA).libraries = vec![]);
    w.night("owner").await;
    assert_eq!(w.rows(A).await, before);
    assert_eq!(titles().await, there, "nor is the catalogue emptied");
    let error = w.error(A, Source::Plex).await;
    assert_eq!(error.as_deref(), Some("no_libraries"));
}

/// A press of the button is slow, and somebody decides otherwise meanwhile.
#[actix_web::test]
async fn a_later_decision_wins_over_a_slow_connect() {
    let w = World::new().await;
    let people = w.people("owner");
    people.connect_plex(B, Some(BO)).await.unwrap();
    w.plex
        .set(|f| f.trouble("resources", Trouble::Slow(Duration::from_millis(400))));
    let change = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        people.disconnect(B, Source::Plex).await.unwrap();
    };
    let (late, ()) = tokio::join!(people.connect_plex(B, None), change);
    assert!(matches!(late, Err(Refused::Changed)), "{late:?}");
    assert_eq!(w.rows(B).await, NOTHING);

    // Two at once: the first to be stored stays.
    let both = tokio::join!(
        people.connect_plex(B, Some(BO)),
        people.connect_plex(B, Some(CY)),
    );
    let stored = [both.0.is_ok(), both.1.is_ok()];
    assert!(stored[0] != stored[1], "{both:?}");
    let kept = if stored[0] { BO } else { CY };
    assert_eq!(w.link(B, Source::Plex).await.account, kept);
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
