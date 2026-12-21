//! "For you" ranking: pure scoring plus a cached service.
//!
//! The scoring half is pure (no I/O, no async): a mean-centred, normalised
//! vector set and per-candidate top-k scoring against the user's ratings.
//! [`ForYouService`] wraps it with I/O: it takes embeddings from the shared
//! [`VectorStore`] and ratings from `SQLite`, ranks in `spawn_blocking`, and caches
//! one vector set for everybody and a ranking per person, keyed on a data fingerprint.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::Serialize;
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex;

use crate::db::rated_titles;
use crate::db::users::{self, UserId};
use crate::db::watch_state::{self, DISLIKED_MAX};
use crate::services::embeddings::EMBED_MODEL;
use crate::services::similarity::{centroid, dot};
use crate::services::vector_store::VectorStore;

/// Number of nearest positives averaged into `pos(c)`.
pub const FOR_YOU_K: usize = 5;
/// Weight of the nearest-negative penalty.
pub const FOR_YOU_LAMBDA: f32 = 0.5;
/// Share of the ranking decided by the public score; the rest is similarity to the
/// user's likes. Measured on real ratings, see `deferred-followups.md`, Sort orders (a).
pub const FOR_YOU_SCORE_SHARE: f32 = 0.25;
/// Most positives kept (highest weight, then most recent).
pub const MAX_POSITIVES: usize = 300;
/// Most negatives kept (highest weight, then most recent).
pub const MAX_NEGATIVES: usize = 100;
/// Fewer positives than this yields no recommendations.
pub const MIN_BASIS: usize = 3;

/// Embeddings, mean-centred and re-normalised: the catalogue's first, then those of
/// rated titles outside it, which only serve as positives and negatives.
#[derive(Debug, Clone, Default)]
pub struct VectorSet {
    /// How many leading entries are catalogue titles, the only ones ever ranked.
    pub candidates: usize,
    /// Public-score z-score per catalogue id, see [`quality`]; unscored titles are absent.
    pub quality: HashMap<i64, f32>,
    pub ids: Vec<i64>,
    pub index: HashMap<i64, usize>,
    pub vecs: Vec<Vec<f32>>,
}

impl VectorSet {
    /// Keep only vectors of the catalogue's most common length, subtract the
    /// catalogue's mean vector, re-normalise, and drop zero-norm (or non-finite)
    /// results and duplicate ids. `rated` ids must not collide with catalogue ids.
    #[must_use]
    pub fn build(raw: Vec<(i64, Vec<f32>)>, rated: Vec<(i64, Vec<f32>)>) -> Self {
        let mut by_len: HashMap<usize, usize> = HashMap::new();
        for (_, v) in &raw {
            *by_len.entry(v.len()).or_default() += 1;
        }
        // Most common length; ties go to the longer one so the result is deterministic.
        let Some(len) = by_len
            .into_iter()
            .filter(|(len, _)| *len > 0)
            .max_by_key(|&(len, count)| (count, len))
            .map(|(len, _)| len)
        else {
            return Self::default();
        };
        let kept: Vec<(i64, Vec<f32>)> = raw.into_iter().filter(|(_, v)| v.len() == len).collect();
        let vectors: Vec<Vec<f32>> = kept.iter().map(|(_, v)| v.clone()).collect();
        let mean = centroid(&vectors);

        let mut set = Self::default();
        for (id, v) in kept {
            set.push_centred(id, v, &mean);
        }
        set.candidates = set.ids.len();
        for (id, v) in rated.into_iter().filter(|(_, v)| v.len() == len) {
            set.push_centred(id, v, &mean);
        }
        set
    }

    fn push_centred(&mut self, id: i64, mut v: Vec<f32>, mean: &[f32]) {
        if self.index.contains_key(&id) {
            return;
        }
        for (x, m) in v.iter_mut().zip(mean) {
            *x -= m;
        }
        let norm = dot(&v, &v).sqrt();
        if !norm.is_finite() || norm <= f32::EPSILON {
            return;
        }
        for x in &mut v {
            *x /= norm;
        }
        self.index.insert(id, self.ids.len());
        self.ids.push(id);
        self.vecs.push(v);
    }
}

/// One user rating. `title_id` is the catalogue id, or minus the `rated_titles` id
/// for a title outside the catalogue.
#[derive(Debug, Clone)]
pub struct Rated {
    pub title_id: i64,
    pub rating: i64,
    /// `YYYY-MM-DD HH:MM:SS`; compares lexicographically.
    pub rated_at: String,
}

/// Ranked recommendation ids plus the number of positives they are based on.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ForYouResult {
    pub ids: Vec<i64>,
    pub basis: usize,
}

/// `(title_id, weight)` pairs for the capped positive and negative sets.
#[derive(Debug, Default)]
pub(crate) struct Basis {
    pub positives: Vec<(i64, f32)>,
    pub negatives: Vec<(i64, f32)>,
    /// Positives before capping (`|P|`).
    pub positive_count: usize,
}

/// `steps / 4` for a rating distance of 1..=4 (0.25..=1.0).
fn weight(steps: i64) -> f32 {
    f32::from(u8::try_from(steps).unwrap_or(0)) / 4.0
}

/// Sort by weight descending, then `rated_at` descending (most recent first), and cap.
fn capped(mut items: Vec<(i64, f32, &str)>, cap: usize) -> Vec<(i64, f32)> {
    items.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.2.cmp(a.2)));
    items.truncate(cap);
    items.into_iter().map(|(id, w, _)| (id, w)).collect()
}

/// Split ratings into weighted, capped positives (7-10) and negatives (1-4).
/// Ratings of titles missing from `set` and ratings of 5-6 are ignored.
pub(crate) fn select_basis(set: &VectorSet, ratings: &[Rated]) -> Basis {
    let mut pos: Vec<(i64, f32, &str)> = Vec::new();
    let mut neg: Vec<(i64, f32, &str)> = Vec::new();
    for r in ratings {
        if !set.index.contains_key(&r.title_id) {
            continue;
        }
        let at = r.rated_at.as_str();
        match r.rating {
            7..=10 => pos.push((r.title_id, weight(r.rating - 6), at)),
            1..=4 => neg.push((r.title_id, weight(5 - r.rating), at)),
            _ => {}
        }
    }
    let positive_count = pos.len();
    Basis {
        positives: capped(pos, MAX_POSITIVES),
        negatives: capped(neg, MAX_NEGATIVES),
        positive_count,
    }
}

/// `score(c) = pos(c) - lambda * neg(c)` for a normalised candidate vector `c`.
///
/// `pos`: weighted mean cosine of the `k = min(FOR_YOU_K, |P|)` positives with the
/// highest plain cosine (selection ignores weights). `neg`: the highest plain cosine
/// to any negative, times that negative's weight (0 when there are none).
pub(crate) fn candidate_score(
    c: &[f32],
    positives: &[(&[f32], f32)],
    negatives: &[(&[f32], f32)],
) -> f32 {
    let mut cos: Vec<(f32, f32)> = positives.iter().map(|(v, w)| (dot(c, v), *w)).collect();
    let k = FOR_YOU_K.min(cos.len());
    let pos = if k == 0 {
        0.0
    } else {
        if k < cos.len() {
            cos.select_nth_unstable_by(k - 1, |a, b| b.0.total_cmp(&a.0));
        }
        let (sum_wc, sum_w) = cos[..k]
            .iter()
            .fold((0.0_f32, 0.0_f32), |(swc, sw), (cs, w)| {
                (swc + w * cs, sw + w)
            });
        sum_wc / sum_w
    };
    let neg = negatives
        .iter()
        .map(|(v, w)| (dot(c, v), *w))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(0.0, |(cs, w)| cs * w);
    FOR_YOU_LAMBDA.mul_add(-neg, pos)
}

/// Rank every candidate (catalogue titles in `set`, not in `excluded`) for the ratings.
///
/// Similarity to what the user likes, plus `FOR_YOU_SCORE_SHARE` of public score. Fewer
/// than `MIN_BASIS` positives yields no ids. A rated candidate (a show with more to
/// watch) is scored against the other ratings only: it would always match itself.
#[must_use]
#[allow(clippy::implicit_hasher)] // fixed interface: callers always pass the default hasher
pub fn rank(set: &VectorSet, ratings: &[Rated], excluded: &HashSet<i64>) -> ForYouResult {
    let sel = select_basis(set, ratings);
    if sel.positive_count < MIN_BASIS {
        return ForYouResult {
            ids: Vec::new(),
            basis: sel.positive_count,
        };
    }
    let vec_of = |&(id, w): &(i64, f32)| (set.vecs[set.index[&id]].as_slice(), w);
    let positives: Vec<(&[f32], f32)> = sel.positives.iter().map(vec_of).collect();
    let negatives: Vec<(&[f32], f32)> = sel.negatives.iter().map(vec_of).collect();

    // Similarity is standardised over the whole catalogue, like `quality`, so the
    // share means the same whatever the user has rated or watched.
    let similarity: Vec<(i64, f32)> = set
        .ids
        .iter()
        .zip(&set.vecs)
        .take(set.candidates)
        .map(|(id, v)| (*id, candidate_score(v, &positives, &negatives)))
        .collect();
    let (mean, sd) = mean_sd(similarity.iter().map(|(_, s)| f64::from(*s)));
    #[allow(clippy::cast_possible_truncation)] // cosine-sized
    let (mean, sd) = (mean as f32, sd as f32);
    let mut scored: Vec<(i64, f32)> = similarity
        .into_iter()
        .filter(|(id, _)| !excluded.contains(id))
        .map(|(id, s)| {
            let others = |basis: &[(i64, f32)]| -> Vec<(&[f32], f32)> {
                basis.iter().filter(|b| b.0 != id).map(vec_of).collect()
            };
            let in_basis = sel
                .positives
                .iter()
                .chain(&sel.negatives)
                .any(|b| b.0 == id);
            let s = if in_basis {
                let c = &set.vecs[set.index[&id]];
                candidate_score(c, &others(&sel.positives), &others(&sel.negatives))
            } else {
                s
            };
            let quality = set.quality.get(&id).copied().unwrap_or(0.0);
            let z = (s - mean) / sd;
            (
                id,
                z.mul_add(1.0 - FOR_YOU_SCORE_SHARE, FOR_YOU_SCORE_SHARE * quality),
            )
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ForYouResult {
        ids: scored.into_iter().map(|(id, _)| id).collect(),
        basis: sel.positive_count,
    }
}

/// Mean and standard deviation; a zero deviation is returned as 1 so that dividing
/// by it leaves equal values at z = 0.
#[allow(clippy::cast_precision_loss)] // counts are catalogue-sized
fn mean_sd(values: impl Iterator<Item = f64> + Clone) -> (f64, f64) {
    let n = values.clone().count().max(1) as f64;
    let mean = values.clone().sum::<f64>() / n;
    let sd = (values.map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt();
    (mean, if sd > f64::EPSILON { sd } else { 1.0 })
}

/// How well the public rates each title, from `(id, score, AniList score)` rows.
///
/// The mean of its z-scores within each source, since `AniList` runs higher. Titles
/// with neither (0 counts as unscored) are left out, which ranks them as average.
#[must_use]
#[allow(clippy::cast_possible_truncation)] // z-scores are small
pub fn quality(rows: &[(i64, Option<f64>, Option<f64>)]) -> HashMap<i64, f32> {
    let scored = |s: Option<f64>| s.filter(|v| *v > 0.0);
    let (m1, sd1) = mean_sd(rows.iter().filter_map(|r| scored(r.1)));
    let (m2, sd2) = mean_sd(rows.iter().filter_map(|r| scored(r.2)));
    rows.iter()
        .filter_map(|&(id, a, b)| {
            let a = scored(a).map(|v| (v - m1) / sd1);
            let b = scored(b).map(|v| (v - m2) / sd2);
            let z = match (a, b) {
                (Some(a), Some(b)) => f64::midpoint(a, b),
                (a, b) => a.or(b)?,
            };
            Some((id, z as f32))
        })
        .collect()
}

/// Cache key for the vector set: changes whenever embeddings, titles or syncs do.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VectorKey {
    embeddings: i64,
    max_embedded_id: i64,
    titles: i64,
    last_sync_id: i64,
    rated_embeddings: i64,
    max_rated_id: i64,
}

/// Cache key for a ranked result: the vector key plus one person's ratings and watch state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResultKey {
    vectors: VectorKey,
    ratings: i64,
    rating_sum: i64,
    last_rated_at: String,
    /// Rows, and sums that move with any change of status or time.
    watch_state: (i64, i64, i64),
    plex_arrivals: i64,
    streaming_arrivals: i64,
}

#[derive(Default)]
struct Cache {
    vectors: Option<(VectorKey, Arc<VectorSet>)>,
    results: HashMap<UserId, (ResultKey, ForYouResult)>,
}

/// Computes and caches "For you" rankings.
///
/// Cheap cache-key queries run on every call; embeddings are reloaded only when the
/// vector key changes and the ranking is recomputed only when the result key changes.
#[derive(Default)]
pub struct ForYouService {
    vectors: Arc<VectorStore>,
    cache: Mutex<Cache>,
    computations: AtomicUsize,
    vector_builds: AtomicUsize,
}

impl ForYouService {
    #[must_use]
    pub fn new(vectors: Arc<VectorStore>) -> Self {
        Self {
            vectors,
            ..Self::default()
        }
    }

    /// Compute and cache everybody's ranking ahead of their first request: reading the
    /// vectors from a cold disk took 35 s on the live server. Forgets the people who
    /// are gone.
    pub async fn warm(&self, pool: &SqlitePool) {
        let started = std::time::Instant::now();
        let people = match users::ids(pool).await {
            Ok(ids) => ids,
            Err(e) => {
                tracing::error!("preparing for-you failed: {e:#}");
                return;
            }
        };
        self.cache
            .lock()
            .await
            .results
            .retain(|user, _| people.contains(user));
        let mut ready = 0;
        for user in &people {
            match self.get(pool, *user).await {
                Ok(_) => ready += 1,
                Err(e) => tracing::error!("preparing for-you for account {} failed: {e:#}", user.0),
            }
        }
        let elapsed = started.elapsed();
        tracing::info!(
            "for-you ready in {elapsed:.1?} for {ready} of {} accounts",
            people.len()
        );
    }

    /// Number of times a ranking was computed (test hook).
    #[cfg(test)]
    pub fn computations(&self) -> usize {
        self.computations.load(Ordering::Relaxed)
    }

    /// Number of times the vector set was rebuilt (test hook).
    #[cfg(test)]
    pub fn vector_builds(&self) -> usize {
        self.vector_builds.load(Ordering::Relaxed)
    }

    /// The ranked recommendations for `user`, from the current catalogue and their data.
    ///
    /// # Errors
    /// Returns an error if a query fails or a background task panics.
    pub async fn get(&self, pool: &SqlitePool, user: UserId) -> anyhow::Result<ForYouResult> {
        // One lock for the whole call: concurrent requests share a single computation.
        let mut cache = self.cache.lock().await;
        let key = result_key(pool, user).await?;

        if let Some((k, r)) = cache.results.get(&user) {
            if *k == key {
                return Ok(r.clone());
            }
        }

        let set = match &cache.vectors {
            Some((k, set)) if *k == key.vectors => Arc::clone(set),
            _ => {
                let raw = self.vectors.get(pool).await?;
                let rated = rated_titles::load_all(pool, EMBED_MODEL).await?;
                let rated = rated.into_iter().map(|(id, v)| (-id, v)).collect();
                // Scores only change in a sync, and the key holds the last one. (AniList
                // scores land just after it; a request in between waits a day for them.)
                let scores: Vec<(i64, Option<f64>, Option<f64>)> =
                    sqlx::query_as("SELECT id, score, anilist_score FROM titles")
                        .fetch_all(pool)
                        .await?;
                let set = Arc::new(
                    tokio::task::spawn_blocking(move || {
                        let mut set = VectorSet::build(raw.to_vec(), rated);
                        set.quality = quality(&scores);
                        set
                    })
                    .await?,
                );
                self.vector_builds.fetch_add(1, Ordering::Relaxed);
                cache.vectors = Some((key.vectors.clone(), Arc::clone(&set)));
                set
            }
        };

        let (ratings, excluded) = load_user_state(pool, user).await?;
        let result = tokio::task::spawn_blocking(move || rank(&set, &ratings, &excluded)).await?;
        self.computations.fetch_add(1, Ordering::Relaxed);
        cache.results.insert(user, (key, result.clone()));
        drop(cache);
        Ok(result)
    }
}

/// The cache-key query, run on every `GET /api/for-you`: `?1` is the embedding model and
/// `?2` the person, whose own rows are all it may read of any personal table. Its `title_embeddings`
/// and `rated_titles` subqueries must stay answerable from an index: see
/// `db::embeddings::tests::embedding_queries_never_read_the_vector_rows`.
pub(crate) const RESULT_KEY_SQL: &str = "SELECT
            (SELECT COUNT(*) FROM title_embeddings WHERE model = ?1),
            (SELECT COALESCE(MAX(title_id), 0) FROM title_embeddings WHERE model = ?1),
            (SELECT COUNT(*) FROM titles),
            (SELECT COALESCE(MAX(id), 0) FROM sync_runs),
            (SELECT COUNT(*) FROM user_ratings WHERE user_id = ?2),
            (SELECT COALESCE(SUM(rating), 0) FROM user_ratings WHERE user_id = ?2),
            (SELECT COALESCE(MAX(rated_at), '') FROM user_ratings WHERE user_id = ?2),
            (SELECT COUNT(*) FROM watch_state WHERE user_id = ?2),
            (SELECT COALESCE(SUM(at), 0) FROM watch_state WHERE user_id = ?2),
            (SELECT COALESCE(SUM(at * unicode(status)), 0) FROM watch_state WHERE user_id = ?2),
            (SELECT COALESCE(SUM(arrived_at), 0) FROM plex_shows WHERE user_id = ?2),
            (SELECT COALESCE(SUM(streaming_at), 0) FROM show_episodes),
            (SELECT COUNT(*) FROM rated_titles WHERE model = ?1),
            (SELECT COALESCE(MAX(id), 0) FROM rated_titles WHERE model = ?1)";

async fn result_key(pool: &SqlitePool, user: UserId) -> anyhow::Result<ResultKey> {
    let row = sqlx::query(RESULT_KEY_SQL)
        .bind(EMBED_MODEL)
        .bind(user)
        .fetch_one(pool)
        .await?;
    let n = |i: usize| row.try_get::<i64, _>(i);
    Ok(ResultKey {
        vectors: VectorKey {
            embeddings: n(0)?,
            max_embedded_id: n(1)?,
            titles: n(2)?,
            last_sync_id: n(3)?,
            rated_embeddings: n(12)?,
            max_rated_id: n(13)?,
        },
        ratings: n(4)?,
        rating_sum: n(5)?,
        last_rated_at: row.try_get(6)?,
        watch_state: (n(7)?, n(8)?, n(9)?),
        plex_arrivals: n(10)?,
        streaming_arrivals: n(11)?,
    })
}

/// Every rating that can have a vector (see [`Rated`]), and the ids to exclude: titles
/// with nothing left to watch, and those the user disliked.
async fn load_user_state(
    pool: &SqlitePool,
    user: UserId,
) -> anyhow::Result<(Vec<Rated>, HashSet<i64>)> {
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT t.id, r.rating, r.rated_at
         FROM user_ratings r JOIN titles t ON t.imdb_id = r.imdb_id
         WHERE r.user_id = ?1
         UNION ALL
         SELECT -o.id, r.rating, r.rated_at
         FROM user_ratings r JOIN rated_titles o ON o.imdb_id = r.imdb_id
         WHERE r.user_id = ?1
           AND NOT EXISTS (SELECT 1 FROM titles t WHERE t.imdb_id = r.imdb_id)",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    let states = watch_state::load(pool, user, None).await?;
    let keyed: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, imdb_id FROM titles WHERE imdb_id IS NOT NULL")
            .fetch_all(pool)
            .await?;
    let mut excluded: HashSet<i64> = keyed
        .into_iter()
        .filter(|(_, key)| states.get(key).is_some_and(|s| !s.to_watch()))
        .map(|(id, _)| id)
        .collect();
    excluded.extend(rows.iter().filter(|r| r.1 <= DISLIKED_MAX).map(|r| r.0));
    let ratings = rows
        .into_iter()
        .map(|(title_id, rating, rated_at)| Rated {
            title_id,
            rating,
            rated_at,
        })
        .collect();
    Ok((ratings, excluded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::similarity::cosine;

    /// A set of already-normalised vectors, bypassing centring.
    fn raw_set(items: Vec<(i64, Vec<f32>)>) -> VectorSet {
        let mut s = VectorSet::default();
        for (id, v) in items {
            s.index.insert(id, s.ids.len());
            s.ids.push(id);
            s.vecs.push(v);
        }
        s.candidates = s.ids.len();
        s
    }

    fn rated(title_id: i64, rating: i64, rated_at: &str) -> Rated {
        Rated {
            title_id,
            rating,
            rated_at: rated_at.to_string(),
        }
    }

    /// Unit vector at cosine `x` to `[1, 0]`.
    fn at_cos(x: f32) -> Vec<f32> {
        vec![x, x.mul_add(-x, 1.0).sqrt()]
    }

    #[test]
    fn vector_set_skips_mismatched_lengths() {
        let s = VectorSet::build(
            vec![
                (1, vec![1.0, 0.0]),
                (2, vec![0.0, 1.0]),
                (3, vec![1.0, 0.0, 0.0]),
            ],
            vec![],
        );
        assert!(!s.index.contains_key(&3));
        assert!(s.index.contains_key(&1) && s.index.contains_key(&2));
    }

    #[test]
    fn vector_set_drops_zero_norm_after_centring() {
        // Identical vectors centre to zero and are all dropped.
        let s = VectorSet::build(vec![(1, vec![1.0, 2.0]), (2, vec![1.0, 2.0])], vec![]);
        assert_eq!(s.ids, Vec::<i64>::new());
    }

    #[test]
    fn vector_set_is_unit_length() {
        let s = VectorSet::build(
            vec![
                (1, vec![3.0, 1.0]),
                (2, vec![1.0, 5.0]),
                (3, vec![0.0, 0.0]),
            ],
            vec![],
        );
        for v in &s.vecs {
            assert!((dot(v, v) - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn centring_separates_vectors_that_share_a_common_component() {
        // Raw cosines all ~0.99; after centring 1 and 2 point opposite ways.
        let s = VectorSet::build(
            vec![
                (1, vec![10.0, 1.0]),
                (2, vec![10.0, -1.0]),
                (3, vec![10.0, 0.0]),
            ],
            vec![],
        );
        let (a, b) = (&s.vecs[s.index[&1]], &s.vecs[s.index[&2]]);
        assert!(cosine(a, b) < -0.9);
    }

    #[test]
    fn rated_titles_share_the_catalogue_centring_without_moving_it() {
        let catalogue = || vec![(1, vec![3.0, 1.0]), (2, vec![1.0, 3.0])];
        let alone = VectorSet::build(catalogue(), vec![]);
        // Same vector as title 1, plus one of the wrong length.
        let with = VectorSet::build(
            catalogue(),
            vec![(-7, vec![3.0, 1.0]), (-8, vec![1.0, 2.0, 3.0])],
        );
        assert_eq!(with.vecs[..2], alone.vecs[..]);
        assert_eq!(with.vecs[with.index[&-7]], with.vecs[with.index[&1]]);
        assert!(!with.index.contains_key(&-8));
    }

    #[test]
    fn rated_titles_are_never_candidates() {
        let set = VectorSet::build(
            vec![(1, vec![3.0, 1.0]), (2, vec![1.0, 3.0])],
            vec![
                (-7, vec![3.0, 1.0]),
                (-8, vec![3.0, 1.1]),
                (-9, vec![3.0, 1.2]),
            ],
        );
        let at = "2026-01-01 00:00:00";
        let ratings = [rated(-7, 9, at), rated(-8, 9, at), rated(-9, 9, at)];
        // Not listed as excluded: the set itself must keep them out.
        let r = rank(&set, &ratings, &HashSet::new());
        assert_eq!(r.ids, vec![1, 2]);
        assert_eq!(r.basis, 3);
    }

    #[test]
    fn quality_averages_the_z_scores_of_the_sources_a_title_has() {
        let q = quality(&[
            (1, Some(4.0), None),
            (2, Some(8.0), Some(9.0)),
            (3, None, Some(7.0)),
            (4, None, None),
            (5, Some(0.0), None), // 0 means unscored
        ]);
        // Scores 4 and 8 are z -1 and +1; AniList 7 and 9 likewise.
        let close = |id: i64, want: f32| (q[&id] - want).abs() < 1e-6;
        assert!(close(1, -1.0) && close(2, 1.0) && close(3, -1.0), "{q:?}");
        assert!(!q.contains_key(&4) && !q.contains_key(&5));
    }

    #[test]
    fn quality_is_neutral_when_every_score_is_the_same() {
        let q = quality(&[(1, Some(7.0), None), (2, Some(7.0), None)]);
        assert_eq!(q, HashMap::from([(1, 0.0), (2, 0.0)]));
    }

    /// Ranks two candidates, 4 more similar to the likes than 5, with the given quality.
    fn rank_two(quality_4: f32, quality_5: f32) -> Vec<i64> {
        let mut set = VectorSet::default();
        for (id, v) in [(4, at_cos(0.9)), (5, at_cos(0.1))] {
            set.index.insert(id, set.ids.len());
            set.ids.push(id);
            set.vecs.push(v);
        }
        set.candidates = 2;
        for id in [-1, -2, -3] {
            set.index.insert(id, set.ids.len());
            set.ids.push(id);
            set.vecs.push(vec![1.0, 0.0]);
        }
        set.quality = HashMap::from([(4, quality_4), (5, quality_5)]);
        let at = "2026-01-01 00:00:00";
        let ratings = [rated(-1, 9, at), rated(-2, 9, at), rated(-3, 9, at)];
        rank(&set, &ratings, &HashSet::new()).ids
    }

    #[test]
    fn public_score_counts_for_a_quarter() {
        // Two candidates sit at similarity z +1 and -1, so the score's pull is
        // exactly balanced at quality -3 and +3 when its share is 25%.
        assert_eq!(rank_two(-2.9, 2.9), vec![4, 5]);
        assert_eq!(rank_two(-3.1, 3.1), vec![5, 4]);
    }

    #[test]
    fn basis_below_three_returns_no_ids() {
        let set = raw_set(vec![
            (1, vec![1.0, 0.0]),
            (2, vec![0.0, 1.0]),
            (3, at_cos(0.5)),
        ]);
        let ratings = [
            rated(1, 9, "2026-01-01 00:00:00"),
            rated(2, 7, "2026-01-02 00:00:00"),
        ];
        let r = rank(&set, &ratings, &HashSet::from([1, 2]));
        assert_eq!(r.ids, Vec::<i64>::new());
        assert_eq!(r.basis, 2);
    }

    #[test]
    fn ratings_for_unknown_titles_are_ignored() {
        let set = raw_set(vec![
            (1, vec![1.0, 0.0]),
            (2, vec![0.0, 1.0]),
            (3, at_cos(0.5)),
        ]);
        let ratings = [
            rated(1, 9, "2026-01-01 00:00:00"),
            rated(2, 9, "2026-01-02 00:00:00"),
            rated(99, 9, "2026-01-03 00:00:00"),
        ];
        let r = rank(&set, &ratings, &HashSet::from([1, 2]));
        assert_eq!(r.basis, 2);
        assert_eq!(r.ids, Vec::<i64>::new());
    }

    #[test]
    fn neighbours_are_selected_by_cosine_not_weight() {
        let c = [1.0_f32, 0.0];
        let near = at_cos(0.9);
        let far = at_cos(0.3);
        let mut positives: Vec<(&[f32], f32)> = (0..5).map(|_| (near.as_slice(), 0.25)).collect();
        positives.push((far.as_slice(), 1.0));
        // Weighted-cos selection would pick the far one (1.0*0.3 > 0.25*0.9).
        let score = candidate_score(&c, &positives, &[]);
        assert!((score - 0.9).abs() < 1e-5, "score = {score}");
    }

    #[test]
    fn pos_is_weighted_mean_of_selected_cosines() {
        let c = [1.0_f32, 0.0];
        let (a, b) = (at_cos(0.8), at_cos(0.4));
        let score = candidate_score(&c, &[(&a, 1.0), (&b, 0.25)], &[]);
        let expected = 0.25_f32.mul_add(0.4, 0.8) / 1.25;
        assert!((score - expected).abs() < 1e-5);
    }

    #[test]
    fn neg_uses_highest_cosine_negative_times_its_weight() {
        let c = [1.0_f32, 0.0];
        let (p, n1, n2) = (at_cos(0.5), at_cos(0.9), at_cos(0.8));
        // Closest negative (cos 0.9) has weight 0.25 -> neg = 0.225, not 1.0*0.8.
        let score = candidate_score(&c, &[(&p, 1.0)], &[(&n1, 0.25), (&n2, 1.0)]);
        let expected = FOR_YOU_LAMBDA.mul_add(-(0.9 * 0.25), 0.5);
        assert!((score - expected).abs() < 1e-5, "score = {score}");
    }

    #[test]
    fn disliked_neighbour_penalises() {
        // Three likes at x; candidates 10 and 11 are equally close to them.
        // 10 is also near the rating-1 title 4 (along y), so it ranks second.
        let set = raw_set(vec![
            (1, vec![1.0, 0.0, 0.0]),
            (2, vec![1.0, 0.0, 0.0]),
            (3, vec![1.0, 0.0, 0.0]),
            (4, vec![0.0, 1.0, 0.0]),
            (10, vec![0.8, 0.6, 0.0]),
            (11, vec![0.8, 0.0, 0.6]),
        ]);
        let ratings = [
            rated(1, 10, "2026-01-01 00:00:00"),
            rated(2, 10, "2026-01-02 00:00:00"),
            rated(3, 10, "2026-01-03 00:00:00"),
            rated(4, 1, "2026-01-04 00:00:00"),
        ];
        let r = rank(&set, &ratings, &HashSet::from([1, 2, 3, 4]));
        assert_eq!(r.ids, vec![11, 10]);
        assert_eq!(r.basis, 3);
    }

    #[test]
    fn excluded_titles_never_appear() {
        let set = raw_set(vec![
            (1, vec![1.0, 0.0]),
            (2, vec![1.0, 0.0]),
            (3, vec![1.0, 0.0]),
            (4, at_cos(0.9)),
            (5, at_cos(0.8)),
            (6, at_cos(0.7)),
        ]);
        let ratings = [
            rated(1, 9, "2026-01-01 00:00:00"),
            rated(2, 9, "2026-01-02 00:00:00"),
            rated(3, 9, "2026-01-03 00:00:00"),
        ];
        // 1-3 are rated; 5 is watched.
        let r = rank(&set, &ratings, &HashSet::from([1, 2, 3, 5]));
        assert_eq!(r.ids, vec![4, 6]);
    }

    /// A show rated 10 and still being watched ranks on its likeness to the other likes.
    #[test]
    fn a_rated_candidate_is_not_compared_with_itself() {
        let x = vec![1.0, 0.0, 0.0];
        let set = raw_set(vec![
            (1, x.clone()),
            (2, x.clone()),
            (3, x),
            (4, vec![0.0, 1.0, 0.0]),        // unlike every other like
            (5, vec![0.15, 0.0, 0.988_686]), // a little like three of them
        ]);
        let ratings: Vec<Rated> = [1, 2, 3, 4]
            .map(|id| rated(id, 10, "2026-01-01 00:00:00"))
            .into();
        // Matching itself would give 4 a quarter of 1.0, ahead of 5.
        assert_eq!(rank(&set, &ratings, &[1, 2, 3].into()).ids, vec![5, 4]);
    }

    #[test]
    fn ties_break_by_id() {
        let set = raw_set(vec![
            (1, vec![1.0, 0.0]),
            (2, vec![1.0, 0.0]),
            (3, vec![1.0, 0.0]),
            (30, at_cos(0.6)),
            (10, at_cos(0.6)),
            (20, at_cos(0.6)),
        ]);
        let ratings = [
            rated(1, 9, "2026-01-01 00:00:00"),
            rated(2, 9, "2026-01-02 00:00:00"),
            rated(3, 9, "2026-01-03 00:00:00"),
        ];
        let r = rank(&set, &ratings, &HashSet::from([1, 2, 3]));
        assert_eq!(r.ids, vec![10, 20, 30]);
    }

    #[test]
    fn caps_positives_at_300_by_weight_then_recency() {
        // Ids 1..=299 rated 9 (w 0.75). Ids 300 and 301 rated 7 (w 0.5): 300 is
        // older, so it is the one dropped.
        let set = raw_set((1..=301).map(|i| (i, vec![1.0, 0.0])).collect());
        let mut ratings: Vec<Rated> = (1..=299)
            .map(|i| rated(i, 9, "2026-03-01 00:00:00"))
            .collect();
        ratings.push(rated(300, 7, "2020-01-01 00:00:00"));
        ratings.push(rated(301, 7, "2026-01-01 00:00:00"));
        let sel = select_basis(&set, &ratings);
        assert_eq!(sel.positives.len(), MAX_POSITIVES);
        assert!(sel.positives.iter().any(|(id, _)| *id == 301));
        assert!(!sel.positives.iter().any(|(id, _)| *id == 300));
        assert_eq!(sel.positive_count, 301);
    }

    #[test]
    fn caps_negatives_at_100_and_ignores_neutral_ratings() {
        let set = raw_set((1..=103).map(|i| (i, vec![1.0, 0.0])).collect());
        let mut ratings: Vec<Rated> = (1..=101)
            .map(|i| rated(i, 4, "2026-01-01 00:00:00"))
            .collect();
        ratings.push(rated(102, 1, "2026-01-01 00:00:00"));
        ratings.push(rated(103, 5, "2026-01-01 00:00:00"));
        let sel = select_basis(&set, &ratings);
        assert_eq!(sel.negatives.len(), MAX_NEGATIVES);
        assert_eq!(sel.negatives[0], (102, 1.0));
        assert_eq!(sel.positives, Vec::<(i64, f32)>::new());
    }

    #[test]
    fn weights_follow_the_rating_formula() {
        let set = raw_set((1..=4).map(|i| (i, vec![1.0, 0.0])).collect());
        let ratings = [
            rated(1, 7, "2026-01-01 00:00:00"),
            rated(2, 10, "2026-01-01 00:00:00"),
            rated(3, 4, "2026-01-01 00:00:00"),
            rated(4, 1, "2026-01-01 00:00:00"),
        ];
        let sel = select_basis(&set, &ratings);
        assert_eq!(sel.positives, vec![(2, 1.0), (1, 0.25)]);
        assert_eq!(sel.negatives, vec![(4, 1.0), (3, 0.25)]);
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use crate::db::{embeddings, init_pool, rated_titles, user_data};
    use crate::import::imdb_ratings::{RatedTitle, RatingImport};
    use crate::models::{TitleKind, WatchStatus};
    use crate::services::embeddings::EMBED_MODEL;
    use crate::sync::WatchRecord;
    use sqlx::SqlitePool;

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    /// Insert a title with an embedding; returns its id.
    async fn seed(pool: &SqlitePool, imdb: &str, vector: &[f32]) -> i64 {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO titles (imdb_id, title, year, type) VALUES (?, 'T', 2020, 'movie') RETURNING id",
        )
        .bind(imdb)
        .fetch_one(pool)
        .await
        .unwrap();
        embeddings::upsert(pool, id, vector, EMBED_MODEL)
            .await
            .unwrap();
        id
    }

    /// Three liked titles, two candidates (closer first).
    async fn seed_catalogue(pool: &SqlitePool) {
        for (imdb, v) in [
            ("tt1", [1.0, 0.0, 0.0]),
            ("tt2", [0.9, 0.1, 0.0]),
            ("tt3", [0.9, -0.1, 0.0]),
            ("tt4", [0.8, 0.05, 0.0]),
            ("tt5", [0.0, 1.0, 0.0]),
        ] {
            seed(pool, imdb, &v).await;
        }
        for imdb in ["tt1", "tt2", "tt3"] {
            user_data::set_rating(pool, UserId::OWNER, imdb, 9)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn result_cache_hits_until_a_rating_changes() {
        let (pool, _dir) = fresh_pool().await;
        seed_catalogue(&pool).await;
        let svc = ForYouService::default();
        let first = svc.get(&pool, UserId::OWNER).await.unwrap();
        let second = svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(first, second);
        assert_eq!(first.basis, 3);
        assert_eq!(svc.computations(), 1);

        user_data::set_rating(&pool, UserId::OWNER, "tt1", 8)
            .await
            .unwrap();
        svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(svc.computations(), 2);
        // A rating change never rebuilds the vector set.
        assert_eq!(svc.vector_builds(), 1);

        // Watching a title also invalidates the result.
        watch_state::set_manual(&pool, UserId::OWNER, "tt4", WatchStatus::Watched)
            .await
            .unwrap();
        let after_watch = svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(svc.computations(), 3);
        assert_eq!(after_watch.ids.len(), 1);
    }

    #[tokio::test]
    async fn what_is_left_to_watch_is_ranked_unless_disliked() {
        let (pool, _dir) = fresh_pool().await;
        seed_catalogue(&pool).await;
        let id = |imdb: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>("SELECT id FROM titles WHERE imdb_id = ?")
                    .bind(imdb)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        let svc = ForYouService::default();
        let tt1 = id("tt1").await;
        assert!(!svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt1));

        // Rated 9 and being watched again: back in.
        watch_state::set_manual(&pool, UserId::OWNER, "tt1", WatchStatus::InProgress)
            .await
            .unwrap();
        assert!(svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt1));
        // Finished again, within the same second.
        watch_state::set_manual(&pool, UserId::OWNER, "tt1", WatchStatus::Watched)
            .await
            .unwrap();
        assert!(!svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt1));

        // Watched, then an episode arrives: back in, and the cache notices.
        let tt4 = id("tt4").await;
        watch_state::set_manual(&pool, UserId::OWNER, "tt4", WatchStatus::Watched)
            .await
            .unwrap();
        assert!(!svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt4));
        watch_state::record_streaming(&pool, &[("tt4".into(), i64::from(u32::MAX))])
            .await
            .unwrap();
        assert!(svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt4));

        // Disliked: out, even while in progress.
        user_data::set_rating(&pool, UserId::OWNER, "tt5", 4)
            .await
            .unwrap();
        watch_state::set_manual(&pool, UserId::OWNER, "tt5", WatchStatus::InProgress)
            .await
            .unwrap();
        let tt5 = id("tt5").await;
        assert!(!svc
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids
            .contains(&tt5));
    }

    /// A rated title outside the catalogue, not embedded yet.
    async fn rate_outside(pool: &SqlitePool, user: UserId, imdb: &str, rating: i64) {
        user_data::import_ratings(
            pool,
            user,
            &[RatingImport {
                imdb_id: imdb.into(),
                rating,
                rated_at: None,
                title: Some(RatedTitle {
                    title: imdb.into(),
                    year: 2000,
                    kind: TitleKind::Movie,
                    genres: String::new(),
                }),
            }],
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn learns_from_ratings_outside_the_catalogue() {
        let (pool, _dir) = fresh_pool().await;
        let far = seed(&pool, "tt1", &[0.0, 1.0]).await;
        let near = seed(&pool, "tt2", &[1.0, 0.0]).await;
        for imdb in ["tt91", "tt92", "tt93"] {
            rate_outside(&pool, UserId::OWNER, imdb, 9).await;
        }
        let svc = ForYouService::default();
        // No vectors yet, so nothing to learn from.
        assert_eq!(svc.get(&pool, UserId::OWNER).await.unwrap().basis, 0);

        for t in rated_titles::missing_for_model(&pool, EMBED_MODEL)
            .await
            .unwrap()
        {
            rated_titles::set_vector(&pool, t.id, &[1.0, 0.1], EMBED_MODEL)
                .await
                .unwrap();
        }
        let r = svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(r.basis, 3, "embedding them refreshes the cached result");
        assert_eq!(r.ids, vec![near, far]);

        // Once a title joins the catalogue its rating counts once, via the catalogue.
        let joined = seed(&pool, "tt91", &[1.0, 0.1]).await;
        let r = svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(r.basis, 3);
        assert!(!r.ids.contains(&joined), "already rated");
    }

    #[tokio::test]
    async fn equally_similar_titles_rank_by_public_score() {
        let (pool, _dir) = fresh_pool().await;
        seed_catalogue(&pool).await;
        let plain = seed(&pool, "tt7", &[0.5, 0.5, 0.0]).await;
        let acclaimed = seed(&pool, "tt8", &[0.5, 0.5, 0.0]).await;
        let anime = seed(&pool, "tt9", &[0.5, 0.5, 0.0]).await;
        sqlx::query(
            "UPDATE titles SET score = CASE id WHEN ?1 THEN 5.0 WHEN ?2 THEN 9.0 END,
                 anilist_score = CASE id WHEN ?3 THEN 8.0 WHEN ?1 THEN 6.0 END",
        )
        .bind(plain)
        .bind(acclaimed)
        .bind(anime)
        .execute(&pool)
        .await
        .unwrap();
        let ids = ForYouService::default()
            .get(&pool, UserId::OWNER)
            .await
            .unwrap()
            .ids;
        let pos = |id| ids.iter().position(|i| *i == id).unwrap();
        assert!(pos(acclaimed) < pos(plain));
        assert!(pos(anime) < pos(plain), "AniList counts too");
    }

    #[tokio::test]
    async fn vector_cache_rebuilds_after_new_embeddings() {
        let (pool, _dir) = fresh_pool().await;
        seed_catalogue(&pool).await;
        let svc = ForYouService::default();
        svc.get(&pool, UserId::OWNER).await.unwrap();
        svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(svc.vector_builds(), 1);

        seed(&pool, "tt6", &[0.5, 0.5, 0.0]).await;
        let r = svc.get(&pool, UserId::OWNER).await.unwrap();
        assert_eq!(svc.vector_builds(), 2);
        assert_eq!(r.ids.len(), 3);
    }

    const A: UserId = UserId::OWNER;
    const B: UserId = UserId(2);

    /// A likes what lies along x (tt1 to tt3), B what lies along y (tt5 to tt7). Returns
    /// the ids of two titles nobody has touched, along x and along y.
    async fn opposite_tastes(pool: &SqlitePool) -> (i64, i64) {
        sqlx::query("INSERT INTO users (id, is_admin, must_change) VALUES (2, 0, 0)")
            .execute(pool)
            .await
            .unwrap();
        seed_catalogue(pool).await;
        seed(pool, "tt6", &[0.1, 0.9, 0.0]).await;
        seed(pool, "tt7", &[-0.1, 0.9, 0.0]).await;
        for imdb in ["tt5", "tt6", "tt7"] {
            user_data::set_rating(pool, B, imdb, 9).await.unwrap();
        }
        let x = seed(pool, "tt8", &[0.8, 0.1, 0.0]).await;
        let y = seed(pool, "tt9", &[0.1, 0.8, 0.0]).await;
        (x, y)
    }

    async fn id_of(pool: &SqlitePool, imdb: &str) -> i64 {
        sqlx::query_scalar("SELECT id FROM titles WHERE imdb_id = ?")
            .bind(imdb)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn each_person_gets_their_own_ranking() {
        let (pool, _dir) = fresh_pool().await;
        let (x, y) = opposite_tastes(&pool).await;
        watch_state::set_manual(&pool, A, "tt4", WatchStatus::Watched)
            .await
            .unwrap();
        // A title outside the catalogue is described once, but only B rated it.
        rate_outside(&pool, B, "tt91", 9).await;
        let outside = rated_titles::missing_for_model(&pool, EMBED_MODEL)
            .await
            .unwrap();
        rated_titles::set_vector(&pool, outside[0].id, &[0.0, 1.0, 0.0], EMBED_MODEL)
            .await
            .unwrap();
        let svc = ForYouService::default();
        let mut lists = Vec::new();
        for (user, basis) in [(A, 3), (B, 4)] {
            let r = svc.get(&pool, user).await.unwrap();
            assert_eq!(r.basis, basis, "{user:?}");
            lists.push(r.ids);
        }
        let first = |ids: &[i64], a, b| {
            let pos = |id| ids.iter().position(|i| *i == id).unwrap();
            pos(a) < pos(b)
        };
        assert!(first(&lists[0], x, y), "{lists:?}");
        assert!(first(&lists[1], y, x), "{lists:?}");
        // What one has seen stays on the other's list.
        for (imdb, seen_by) in [("tt4", 0), ("tt1", 0), ("tt5", 1)] {
            let id = id_of(&pool, imdb).await;
            assert!(!lists[seen_by].contains(&id), "{imdb}: {lists:?}");
            assert!(lists[1 - seen_by].contains(&id), "{imdb}: {lists:?}");
        }
        assert_eq!(svc.vector_builds(), 1, "the vectors are shared");
    }

    /// Everything that can change one person's list: a rating, a mark, and an episode
    /// noticed on their Plex.
    async fn change_everything(pool: &SqlitePool, user: UserId, svc: &ForYouService) -> usize {
        let mut seen = 0;
        let mut look = svc.computations();
        let scan = |episodes| WatchRecord {
            key: "tt4".into(),
            played: 10,
            episodes: Some(episodes),
            played_at: 60,
            film: false,
        };
        for step in 0..4 {
            match step {
                0 => user_data::set_rating(pool, user, "tt2", 7).await.unwrap(),
                1 => watch_state::set_manual(pool, user, "tt9", WatchStatus::Watched)
                    .await
                    .unwrap(),
                n => {
                    // The second scan has one episode more, which only moves `arrived_at`.
                    watch_state::replace_plex(pool, user, &[scan(8 + n)], 100 * n)
                        .await
                        .unwrap();
                }
            }
            svc.get(pool, A).await.unwrap();
            seen += usize::from(svc.computations() > look);
            look = svc.computations();
        }
        seen
    }

    #[tokio::test]
    async fn another_persons_change_does_not_recompute_mine() {
        let (pool, _dir) = fresh_pool().await;
        opposite_tastes(&pool).await;
        let svc = ForYouService::default();
        let before = svc.get(&pool, A).await.unwrap();
        assert_eq!(change_everything(&pool, B, &svc).await, 0);
        // The changes above fall within one second, so give B a later rating date too.
        sqlx::query("UPDATE user_ratings SET rated_at = '2999-01-01' WHERE user_id = 2")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(svc.get(&pool, A).await.unwrap(), before);
        assert_eq!(svc.computations(), 1);
        // The same changes, made by A, each count.
        assert_eq!(change_everything(&pool, A, &svc).await, 4);
    }

    #[tokio::test]
    async fn warm_prepares_everyone_and_forgets_the_removed() {
        let (pool, _dir) = fresh_pool().await;
        opposite_tastes(&pool).await;
        let svc = ForYouService::default();
        svc.warm(&pool).await;
        assert_eq!(svc.computations(), 2);
        svc.get(&pool, A).await.unwrap();
        svc.get(&pool, B).await.unwrap();
        assert_eq!(svc.computations(), 2, "both were ready");

        sqlx::query("DELETE FROM users WHERE id = 2")
            .execute(&pool)
            .await
            .unwrap();
        svc.warm(&pool).await;
        let kept: Vec<UserId> = svc.cache.lock().await.results.keys().copied().collect();
        assert_eq!(kept, [A]);
    }
}
