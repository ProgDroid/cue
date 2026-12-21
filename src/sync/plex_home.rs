//! Other people's Plex profiles, reached with the server's own token.
//!
//! plex.tv can switch to any profile of the token owner's Plex Home and hands out a token
//! for it, as Plex's own apps do. It is used for one read and then forgotten, so nothing
//! that opens somebody's Plex is ever stored.
//!
//! A play stored for the wrong person stays for good, so every read first makes sure whose
//! it is, and any doubt is a failure.

use reqwest::StatusCode;

use super::plex::{status_of, NoLibraries, PlexClient};
use crate::db::connections::{PlexRead, Problem};

const CLOUD: &str = "https://plex.tv";
/// Nobody's token. A server that accepts it would answer anything as its owner.
const MADE_UP_TOKEN: &str = "cue-made-this-up";

/// A person's place in the Plex Home of whoever owns the server's token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Their id at plex.tv.
    pub id: String,
    pub name: String,
    /// Switching to it takes a PIN.
    pub pin: bool,
    /// The server's own token belongs to it, so reading it takes no switch.
    pub main: bool,
}

pub struct PlexHome {
    http: reqwest::Client,
    cloud: String,
    server_url: String,
    token: String,
}

/// An answer in XML, which is what plex.tv gives here.
struct Answer(String);

impl Answer {
    /// The first of each element's `attributes`, for every element called `tag`.
    fn each<const N: usize>(
        &self,
        tag: &str,
        attributes: [&str; N],
    ) -> Result<Vec<[Option<String>; N]>, Problem> {
        let doc = self.parse()?;
        Ok(doc
            .descendants()
            .filter(|n| n.has_tag_name(tag))
            .map(|n| attributes.map(|a| n.attribute(a).map(str::to_string)))
            .collect())
    }

    /// An attribute of the outermost element, which must be there.
    fn outer(&self, attribute: &str) -> Result<String, Problem> {
        let doc = self.parse()?;
        let value = doc.root_element().attribute(attribute);
        value.map(str::to_string).ok_or_else(|| {
            tracing::warn!("an answer from plex.tv had no {attribute}");
            Problem::PlexTv
        })
    }

    fn parse(&self) -> Result<roxmltree::Document<'_>, Problem> {
        roxmltree::Document::parse(&self.0).map_err(|e| {
            tracing::warn!("an answer from plex.tv is not XML: {e}");
            Problem::PlexTv
        })
    }
}

fn first_name([title, username]: [Option<String>; 2]) -> Option<String> {
    title.or(username).filter(|n| !n.trim().is_empty())
}

/// What a failed read with the server's own token means.
#[must_use]
pub fn owner_problem(e: &anyhow::Error) -> Problem {
    if e.is::<NoLibraries>() {
        Problem::NoLibraries
    } else if status_of(e) == Some(StatusCode::UNAUTHORIZED) {
        Problem::TokenRefused
    } else {
        Problem::PlexServer
    }
}

impl PlexHome {
    #[must_use]
    pub fn new(server_url: String, token: String) -> Self {
        Self {
            http: crate::http::client(crate::http::SYNC_TIMEOUT),
            cloud: CLOUD.into(),
            server_url,
            token,
        }
    }

    /// Ask a stand-in for plex.tv.
    #[cfg(test)]
    #[must_use]
    pub fn with_cloud(mut self, url: String) -> Self {
        self.cloud = url;
        self
    }

    /// The server's own token.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    fn server(&self, token: &str) -> PlexClient {
        PlexClient::new(self.server_url.clone(), token.into())
    }

    /// The id this server has at plex.tv. It answers that to anybody.
    async fn machine_id(&self) -> Result<String, Problem> {
        match self.server(&self.token).machine_id().await {
            Ok(Some(id)) => Ok(id),
            Ok(None) => Err(Problem::PlexServer),
            Err(e) => {
                tracing::warn!("the Plex server did not say which one it is: {e:#}");
                Err(Problem::PlexServer)
            }
        }
    }

    /// Ask plex.tv. `Err(status)` when it refuses.
    async fn ask(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        machine: &str,
    ) -> Result<Result<Answer, StatusCode>, Problem> {
        let unreachable = |e: reqwest::Error| {
            tracing::warn!("plex.tv did not answer: {e:#}");
            Problem::PlexTv
        };
        let resp = self
            .http
            .request(method, format!("{}{path}", self.cloud))
            .header("X-Plex-Token", token)
            .header("X-Plex-Product", "cue")
            // The same every time, so that Plex takes cue for one device and not a new one
            // each night.
            .header("X-Plex-Client-Identifier", format!("cue-{machine}"))
            .header("Accept", "application/xml")
            .send()
            .await
            .map_err(unreachable)?;
        let status = resp.status();
        if !status.is_success() {
            tracing::warn!("plex.tv answered {status} to {path}");
            return Ok(Err(status));
        }
        resp.text()
            .await
            .map(|body| Ok(Answer(body)))
            .map_err(unreachable)
    }

    /// Ask plex.tv something with the server's own token.
    async fn ask_as_owner(
        &self,
        method: reqwest::Method,
        path: &str,
        machine: &str,
    ) -> Result<Answer, Problem> {
        self.ask(method, path, &self.token, machine)
            .await?
            .map_err(|status| {
                if status == StatusCode::UNAUTHORIZED {
                    Problem::TokenRefused
                } else {
                    Problem::PlexTv
                }
            })
    }

    async fn owner(&self, machine: &str) -> Result<Profile, Problem> {
        let me = self
            .ask_as_owner(reqwest::Method::GET, "/api/v2/user", machine)
            .await?;
        let name = first_name([me.outer("title").ok(), me.outer("username").ok()]);
        Ok(Profile {
            id: me.outer("id")?,
            name: name.unwrap_or_else(|| "Main profile".into()),
            pin: false,
            main: true,
        })
    }

    /// Whose token the server's own is.
    ///
    /// # Errors
    /// `TokenRefused`, `PlexTv` or `PlexServer`.
    pub async fn token_owner(&self) -> Result<Profile, Problem> {
        self.owner(&self.machine_id().await?).await
    }

    async fn home(&self, machine: &str) -> Result<Vec<Profile>, Problem> {
        let users = self
            .ask_as_owner(reqwest::Method::GET, "/api/home/users", machine)
            .await?;
        let users = users.each("User", ["id", "title", "username", "protected"])?;
        Ok(users
            .into_iter()
            .filter_map(|[id, title, username, protected]| {
                let id = id?;
                Some(Profile {
                    name: first_name([title, username]).unwrap_or_else(|| id.clone()),
                    pin: matches!(protected.as_deref(), Some("1" | "true")),
                    main: false,
                    id,
                })
            })
            .collect())
    }

    /// Everybody in the Plex Home, the owner of the server's token among them.
    ///
    /// # Errors
    /// `TokenRefused`, `PlexTv` or `PlexServer`.
    pub async fn profiles(&self) -> Result<Vec<Profile>, Problem> {
        let machine = self.machine_id().await?;
        let owner = self.owner(&machine).await?;
        let mut all = self.home(&machine).await?;
        match all.iter_mut().find(|p| p.id == owner.id) {
            Some(p) => p.main = true,
            // Somebody without a Plex Home still has a profile.
            None => all.insert(0, owner),
        }
        Ok(all)
    }

    /// Read what the owner of the server's token has played.
    ///
    /// # Errors
    /// `TokenRefused`, `PlexServer` or `NoLibraries`.
    pub async fn read_main(&self) -> Result<PlexRead, Problem> {
        let read = self.server(&self.token).plays().await.map_err(|e| {
            tracing::warn!("reading the main Plex profile failed: {e:#}");
            owner_problem(&e)
        })?;
        if read.libraries.is_empty() {
            return Err(Problem::NoLibraries);
        }
        Ok(read)
    }

    /// Read what the person with this id has played. `seen` is the libraries that must be
    /// there again, `None` to accept what is there.
    ///
    /// # Errors
    /// Whatever keeps cue from being sure that it is all of it, and theirs.
    pub async fn read(&self, id: &str, seen: Option<&str>) -> Result<PlexRead, Problem> {
        let machine = self.machine_id().await?;
        self.refuses_strangers().await?;

        let home = self.home(&machine).await?;
        let Some(profile) = home.iter().find(|p| p.id == id) else {
            return Err(Problem::ProfileGone);
        };
        if profile.pin {
            return Err(Problem::HasPin);
        }
        let switched = format!("/api/home/users/{id}/switch");
        let token = self
            .ask(reqwest::Method::POST, &switched, &self.token, &machine)
            .await?
            .map_err(|status| match status {
                // The list above accepted the token, so it is the switch that is refused.
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Problem::SwitchRefused,
                _ => Problem::PlexTv,
            })?
            .outer("authenticationToken")?;

        let as_them = |path| self.ask(reqwest::Method::GET, path, &token, &machine);
        let me = as_them("/api/v2/user")
            .await?
            .map_err(|_| Problem::PlexTv)?;
        if me.outer("id")? != id {
            tracing::error!("plex.tv switched to somebody else than asked; nothing is read");
            return Err(Problem::WrongPerson);
        }
        let key = as_them("/api/v2/resources?includeHttps=1")
            .await?
            .map_err(|_| Problem::PlexTv)?
            .each("resource", ["clientIdentifier", "accessToken"])?
            .into_iter()
            .find_map(|[server, key]| key.filter(|_| server.as_deref() == Some(&machine)))
            .ok_or(Problem::NotShared)?;

        let read = self.server(&key).plays().await.map_err(|e| {
            tracing::warn!("reading a Plex profile failed: {e:#}");
            match status_of(&e) {
                Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => Problem::NotShared,
                _ => Problem::PlexServer,
            }
        })?;
        if read.libraries.is_empty() {
            return Err(Problem::NoLibraries);
        }
        let there: Vec<&str> = read.libraries.split(',').collect();
        if seen.is_some_and(|s| {
            s.split(',')
                .any(|key| !key.is_empty() && !there.contains(&key))
        }) {
            return Err(Problem::LibraryMissing);
        }
        Ok(read)
    }

    /// Make sure the server turns a made-up token away. One that lets the local network in
    /// without a sign-in may take any token it does not know for its owner's.
    ///
    /// # Errors
    /// `OpenServer`, or `PlexServer` if it does not answer.
    pub async fn refuses_strangers(&self) -> Result<(), Problem> {
        let Err(e) = self.server(MADE_UP_TOKEN).sections().await else {
            return Err(Problem::OpenServer);
        };
        if let Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) = status_of(&e) {
            return Ok(());
        }
        tracing::warn!("asking the Plex server with a made-up token failed: {e:#}");
        Err(Problem::PlexServer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::fake_plex::{FakePlex, Person, Trouble, ANA, BO, CY};
    use crate::sync::WatchRecord;

    fn home(fake: &FakePlex) -> PlexHome {
        PlexHome::new(fake.url.clone(), "owner".into()).with_cloud(fake.url.clone())
    }

    fn keys(records: &[WatchRecord]) -> Vec<(&str, i64)> {
        records.iter().map(|r| (r.key.as_str(), r.played)).collect()
    }

    #[actix_web::test]
    async fn each_profile_gives_its_own_plays() {
        let fake = FakePlex::start();
        let plex = home(&fake);
        for (id, expected) in [
            (BO, vec![("tt1", 1), ("tt2", 0)]),
            (CY, vec![("tt3", 2), ("tt2", 5)]),
        ] {
            let read = plex.read(id, Some("1,2")).await.unwrap();
            assert_eq!(keys(&read.records), expected, "{id}");
            assert_eq!(read.libraries, "1,2");
        }
        let main = plex.read_main().await.unwrap();
        assert_eq!(keys(&main.records), [("tt4", 1), ("tt2", 10)]);
    }

    #[actix_web::test]
    async fn the_token_owner_is_the_main_profile() {
        let fake = FakePlex::start();
        let plex = home(&fake);
        let profile = |id: &str, name: &str, pin, main| Profile {
            id: id.into(),
            name: name.into(),
            pin,
            main,
        };
        fake.set(|f| f.person(CY).pin = true);
        let all = [
            profile(ANA, "Ana", false, true),
            profile(BO, "Bo", false, false),
            profile(CY, "Cy", true, false),
        ];
        assert_eq!(plex.profiles().await.unwrap(), all);
        assert_eq!(plex.token_owner().await.unwrap().id, ANA);

        // Without a Plex Home, there is still the owner.
        fake.set(|f| f.home_listed = false);
        let alone = [profile(ANA, "Ana", false, true)];
        assert_eq!(plex.profiles().await.unwrap(), alone);
    }

    #[actix_web::test]
    async fn nothing_is_read_in_doubt() {
        type Case = (
            &'static str,
            fn(&mut crate::sync::fake_plex::State),
            Problem,
        );
        let cases: Vec<Case> = vec![
            ("an open server", |f| f.open = true, Problem::OpenServer),
            (
                "somebody else's token",
                |f| f.whoami = Some(CY.into()),
                Problem::WrongPerson,
            ),
            (
                "no access to this server",
                |f| f.person(BO).shared = false,
                Problem::NotShared,
            ),
            (
                "a key the server refuses",
                |f| f.trouble("library", Trouble::Status(401)),
                Problem::NotShared,
            ),
            (
                "no libraries",
                |f| f.person(BO).libraries = vec![],
                Problem::NoLibraries,
            ),
            (
                "one library fewer",
                |f| f.person(BO).libraries = vec!["1"],
                Problem::LibraryMissing,
            ),
            (
                "gone",
                |f| f.people.retain(|p: &Person| p.id != BO),
                Problem::ProfileGone,
            ),
            ("a PIN", |f| f.person(BO).pin = true, Problem::HasPin),
            ("a dead token", |f| f.tokens.clear(), Problem::TokenRefused),
            (
                "a broken server",
                |f| f.trouble("library", Trouble::Status(500)),
                Problem::PlexServer,
            ),
            (
                "a server that is off",
                |f| f.trouble("identity", Trouble::Status(503)),
                Problem::PlexServer,
            ),
        ];
        for (what, break_it, problem) in cases {
            let fake = FakePlex::start();
            fake.set(break_it);
            let read = home(&fake).read(BO, Some("1,2")).await;
            assert_eq!(read, Err(problem), "{what}");
            if problem != Problem::PlexServer {
                let calls = fake.calls();
                let listed = calls.iter().any(|c| c.starts_with("list server-"));
                assert!(
                    !listed || problem == Problem::LibraryMissing,
                    "{what}: {calls:?}"
                );
            }
        }
    }

    #[actix_web::test]
    async fn every_answer_of_plex_tv_has_to_make_sense() {
        for step in ["users", "switch", "whoami", "resources"] {
            for trouble in [Trouble::Status(500), Trouble::Status(429), Trouble::Garbage] {
                let fake = FakePlex::start();
                fake.set(|f| f.trouble(step, trouble));
                let read = home(&fake).read(BO, None).await;
                assert_eq!(read, Err(Problem::PlexTv), "{step} {trouble:?}");
                assert!(!fake.calls().iter().any(|c| c.starts_with("list ")));
            }
        }
        // Refused with their token: the server's own still works.
        for step in ["whoami", "resources"] {
            let fake = FakePlex::start();
            fake.set(|f| f.trouble(step, Trouble::Status(401)));
            let read = home(&fake).read(BO, None).await;
            assert_eq!(read, Err(Problem::PlexTv), "{step}");
        }
        let nowhere = PlexHome::new("http://127.0.0.1:1".into(), "owner".into());
        assert_eq!(nowhere.token_owner().await, Err(Problem::PlexServer));
        assert_eq!(nowhere.read_main().await, Err(Problem::PlexServer));
    }

    #[actix_web::test]
    async fn a_library_that_is_gone_is_accepted_when_asked_to() {
        let fake = FakePlex::start();
        fake.set(|f| f.person(BO).libraries = vec!["1"]);
        let read = home(&fake).read(BO, None).await.unwrap();
        assert_eq!(read.libraries, "1");
        assert_eq!(keys(&read.records), [("tt1", 1)]);
    }

    #[actix_web::test]
    async fn the_main_profile_fails_by_name_too() {
        let fake = FakePlex::start();
        fake.set(|f| f.tokens.clear());
        assert_eq!(home(&fake).read_main().await, Err(Problem::TokenRefused));
        assert_eq!(home(&fake).profiles().await, Err(Problem::TokenRefused));
        let fake = FakePlex::start();
        fake.set(|f| f.person(ANA).libraries = vec![]);
        assert_eq!(home(&fake).read_main().await, Err(Problem::NoLibraries));
    }

    #[actix_web::test]
    async fn plex_sees_one_device() {
        let fake = FakePlex::start();
        for _ in 0..2 {
            home(&fake).read(BO, None).await.unwrap();
        }
        home(&fake).read(CY, None).await.unwrap();
        assert_eq!(fake.devices(), ["cue-machine-1"]);
    }
}
