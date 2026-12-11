//! Hybrid search: sqlite-vec KNN + FTS5 BM25, fused with Reciprocal Rank Fusion (k = 60).
//! Wikilinks of the returned chunks are resolved at query time (SPEC q4).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use sqlx::types::Json;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};
use vos_core::{Error, Link, LinkTarget, Result, SearchResponse, SearchResult};
use vos_ingest::EmbeddingService;
use vos_ingest::pipeline::embedding_to_blob;

const RRF_K: f32 = 60.0;
const HIT_COLUMNS: &str = "c.id, c.project_id, c.source_path, c.heading_path, c.chunk_idx, c.chunk_text, c.tags";

#[derive(Debug, Clone, FromRow)]
struct Hit {
    id: String,
    project_id: String,
    source_path: String,
    heading_path: Option<String>,
    chunk_idx: i32,
    chunk_text: String,
    tags: Option<Json<Vec<String>>>,
}

#[derive(Debug, FromRow)]
struct LinkRow {
    source_chunk_id: String,
    project_id: String,
    target_path: String,
    target_heading: Option<String>,
    link_text: Option<String>,
    embed: bool,
}

/// A chunk of a note that a link may point at.
#[derive(Debug, Clone, FromRow)]
struct Candidate {
    id: String,
    source_path: String,
    heading_path: Option<String>,
}

pub struct Search {
    pool: SqlitePool,
    embedder: Arc<dyn EmbeddingService>,
}

impl Search {
    pub fn new(pool: SqlitePool, embedder: Arc<dyn EmbeddingService>) -> Self {
        Self { pool, embedder }
    }

    /// Search `projects` (`None` = all projects; `Some(empty)` finds nothing).
    pub async fn search(&self, query: &str, projects: Option<&[String]>, limit: usize) -> Result<SearchResponse> {
        let start = std::time::Instant::now();
        let query = query.trim();
        if query.is_empty() {
            return Err(Error::Validation("query must not be empty".into()));
        }
        let limit = limit.clamp(1, 100);
        let candidates = (limit * 3).max(20);

        let mut hits: HashMap<String, Hit> = HashMap::new();
        let vector = self.vector_search(query, projects, candidates).await?;
        let bm25 = self.bm25_search(query, projects, candidates).await?;
        let lists: Vec<Vec<String>> = [vector, bm25]
            .into_iter()
            .map(|list| list.into_iter().map(|h| { let id = h.id.clone(); hits.insert(id.clone(), h); id }).collect())
            .collect();

        let mut ranked: Vec<(Hit, f32)> =
            rrf(&lists).into_iter().take(limit).filter_map(|(id, score)| hits.remove(&id).map(|h| (h, score))).collect();
        let ids: Vec<String> = ranked.iter().map(|(h, _)| h.id.clone()).collect();
        let mut links = self.links(&ids).await?;

        let results: Vec<SearchResult> = ranked
            .drain(..)
            .map(|(h, score)| SearchResult {
                links: links.remove(&h.id).unwrap_or_default(),
                chunk_id: h.id,
                project_id: h.project_id,
                source_path: h.source_path,
                heading_path: h.heading_path,
                chunk_idx: h.chunk_idx,
                chunk_text: h.chunk_text,
                tags: h.tags.map(|t| t.0).unwrap_or_default(),
                score,
            })
            .collect();
        Ok(SearchResponse { total: results.len(), results, query_time_ms: start.elapsed().as_millis() as u64 })
    }

    /// Nearest chunks by embedding. `project_id` is the vec0 partition key: one KNN query per
    /// project, merged by distance, so a small project is never crowded out by a large one.
    async fn vector_search(&self, query: &str, projects: Option<&[String]>, k: usize) -> Result<Vec<Hit>> {
        let blob = embedding_to_blob(&self.embedder.embed(query).await?);
        let sql = |partition: &str| {
            format!(
                "SELECT {HIT_COLUMNS}, v.distance FROM (SELECT rowid, distance FROM chunks_vec
                   WHERE embedding MATCH ?1 AND k = ?2 {partition}) v
                 JOIN chunks c ON c.rid = v.rowid ORDER BY v.distance"
            )
        };
        let mut scored: Vec<(f64, Hit)> = Vec::new();
        match projects {
            None => {
                for row in sqlx::query(&sql("")).bind(&blob).bind(k as i64).fetch_all(&self.pool).await? {
                    scored.push(scored_row(&row)?);
                }
            }
            Some(ids) => {
                let sql = sql("AND project_id = ?3");
                for id in ids {
                    for row in sqlx::query(&sql).bind(&blob).bind(k as i64).bind(id).fetch_all(&self.pool).await? {
                        scored.push(scored_row(&row)?);
                    }
                }
            }
        }
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(scored.into_iter().take(k).map(|(_, h)| h).collect())
    }

    /// BM25 over the content words of the query (OR). A chunk qualifies only when it contains at
    /// least half of those words, so one shared word with a long question is not a keyword hit:
    /// otherwise such weak matches would outrank strong vector matches in the fusion.
    async fn bm25_search(&self, query: &str, projects: Option<&[String]>, limit: usize) -> Result<Vec<Hit>> {
        let terms = fts_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut qb = QueryBuilder::<Sqlite>::new("WITH matched(rid) AS (");
        for (i, term) in terms.iter().enumerate() {
            qb.push(if i == 0 { "" } else { " UNION ALL " });
            qb.push("SELECT rowid FROM chunks_fts WHERE chunks_fts MATCH ").push_bind(term.clone());
        }
        qb.push(format!(
            "), qualified AS (SELECT rid FROM matched GROUP BY rid HAVING COUNT(*) >= {}) \
             SELECT {HIT_COLUMNS} FROM chunks_fts JOIN chunks c ON c.rid = chunks_fts.rowid \
             WHERE c.rid IN (SELECT rid FROM qualified) AND chunks_fts MATCH ",
            terms.len().div_ceil(2)
        ));
        qb.push_bind(terms.join(" OR "));
        if let Some(ids) = projects {
            qb.push(" AND c.project_id IN (");
            let mut sep = qb.separated(", ");
            for id in ids {
                sep.push_bind(id.clone());
            }
            if ids.is_empty() {
                sep.push("NULL");
            }
            qb.push(")");
        }
        qb.push(" ORDER BY bm25(chunks_fts) LIMIT ").push_bind(limit as i64);
        Ok(qb.build_query_as().fetch_all(&self.pool).await?)
    }

    /// Links of the given chunks, each resolved Obsidian-style: `[[note]]` matches `note.md`
    /// anywhere in the project (case-insensitive; an explicit `folder/note` must match the path's
    /// end; shortest path wins), `#Heading` picks the chunk under that heading.
    async fn links(&self, chunk_ids: &[String]) -> Result<HashMap<String, Vec<Link>>> {
        let mut out: HashMap<String, Vec<Link>> = HashMap::new();
        if chunk_ids.is_empty() {
            return Ok(out);
        }
        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT l.source_chunk_id, c.project_id, l.target_path, l.target_heading, l.link_text, l.embed
             FROM chunk_links l JOIN chunks c ON c.id = l.source_chunk_id WHERE l.source_chunk_id IN (",
        );
        let mut sep = qb.separated(", ");
        for id in chunk_ids {
            sep.push_bind(id.clone());
        }
        qb.push(") ORDER BY l.rowid");
        let rows: Vec<LinkRow> = qb.build_query_as().fetch_all(&self.pool).await?;

        let mut candidates: HashMap<(String, String), Vec<Candidate>> = HashMap::new();
        for row in rows {
            let wanted = normalize_target(&row.target_path);
            let note = wanted.rsplit('/').next().unwrap_or_default().to_string();
            let key = (row.project_id.clone(), note.clone());
            if !candidates.contains_key(&key) {
                let found = sqlx::query_as(
                    "SELECT id, source_path, heading_path FROM chunks WHERE project_id = ? AND note = ?
                     ORDER BY length(source_path), source_path, chunk_idx",
                )
                .bind(&row.project_id)
                .bind(&note)
                .fetch_all(&self.pool)
                .await?;
                candidates.insert(key.clone(), found);
            }
            let resolved = resolve(&candidates[&key], &wanted, row.target_heading.as_deref());
            out.entry(row.source_chunk_id).or_default().push(Link {
                target: row.target_path,
                heading: row.target_heading,
                alias: row.link_text,
                embed: row.embed,
                resolved,
            });
        }
        Ok(out)
    }
}

fn scored_row(row: &sqlx::sqlite::SqliteRow) -> Result<(f64, Hit)> {
    use sqlx::Row;
    Ok((row.try_get("distance")?, Hit::from_row(row)?))
}

/// Reciprocal Rank Fusion: `score(d) = Σ 1 / (k + rank(d))` over the ranked lists, best first.
fn rrf(lists: &[Vec<String>]) -> Vec<(String, f32)> {
    let mut scores: HashMap<&str, f32> = HashMap::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            *scores.entry(id).or_default() += 1.0 / (RRF_K + rank as f32 + 1.0);
        }
    }
    let mut fused: Vec<(String, f32)> = scores.into_iter().map(|(id, s)| (id.to_string(), s)).collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fused
}

/// English and Russian function words. The tokenizer has no stopword list, so without this filter
/// "how", "is" or "как" in a question would match nearly every chunk in that language and the BM25
/// side of the fusion would outvote the vector ranking, especially across languages.
const STOPWORDS: &[&str] = &[
    "a", "about", "after", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been", "before",
    "being", "between", "both", "but", "by", "can", "could", "did", "do", "does", "doing", "during", "each",
    "for", "from", "had", "has", "have", "having", "he", "her", "here", "him", "his", "how", "i", "if", "in",
    "into", "is", "it", "its", "just", "me", "more", "most", "my", "no", "nor", "not", "of", "off", "on",
    "once", "only", "or", "other", "our", "out", "over", "own", "same", "she", "should", "so", "some", "such",
    "than", "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "through", "to",
    "too", "under", "until", "up", "very", "was", "we", "were", "what", "when", "where", "which", "while", "who",
    "whom", "why", "will", "with", "would", "you", "your",
    "а", "без", "бы", "был", "была", "были", "было", "быть", "в", "вам", "вас", "весь", "во", "вот", "все",
    "всё", "всех", "вы", "где", "да", "даже", "для", "до", "его", "ее", "её", "ей", "если", "есть", "ещё",
    "еще", "же", "за", "и", "из", "или", "им", "их", "к", "как", "какая", "какие", "какой", "какую", "когда",
    "кто", "ли", "либо", "мне", "мы", "на", "над", "нам", "нас", "не", "него", "нее", "неё", "нет", "ни",
    "них", "но", "ну", "о", "об", "он", "она", "они", "оно", "от", "по", "под", "при", "про", "с", "со",
    "так", "также", "там", "те", "то", "того", "тоже", "только", "том", "ты", "у", "уже", "чем", "что",
    "чтобы", "чья", "чей", "эта", "эти", "это", "этот", "я",
];

/// The query's distinct content words (stopwords dropped), each quoted as an FTS5 phrase so no
/// FTS syntax gets through. Empty when nothing searchable is left: the vector side alone ranks.
fn fts_terms(text: &str) -> Vec<String> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+").expect("valid regex"));
    let mut seen = HashSet::new();
    WORD.find_iter(text)
        .map(|m| m.as_str())
        .filter(|w| {
            let lower = w.to_lowercase();
            !STOPWORDS.contains(&lower.as_str()) && seen.insert(lower)
        })
        .map(|w| format!("\"{w}\""))
        .take(32)
        .collect()
}

/// Lower-cased link target without a trailing `.md` and without leading `./` or `/`.
fn normalize_target(target: &str) -> String {
    let t = target.trim().trim_start_matches("./").trim_start_matches('/').to_lowercase();
    t.strip_suffix(".md").map(str::to_string).unwrap_or(t)
}

/// Pick the chunk a link points at among the chunks of notes with the target's file name
/// (ordered by path length, then chunk index).
fn resolve(candidates: &[Candidate], wanted: &str, heading: Option<&str>) -> Option<LinkTarget> {
    let matches_path = |path: &str| {
        let p = path.to_lowercase();
        let p = p.strip_suffix(".md").unwrap_or(&p);
        p == wanted || p.ends_with(&format!("/{wanted}"))
    };
    let path = &candidates.iter().find(|c| matches_path(&c.source_path))?.source_path;
    let in_note = candidates.iter().filter(|c| &c.source_path == path);
    let innermost = |c: &Candidate| {
        c.heading_path.as_deref().and_then(|h| h.rsplit(" > ").next()).map(|h| h.trim_start_matches('#').trim().to_lowercase())
    };
    let chosen = heading
        .map(|h| h.trim().to_lowercase())
        .and_then(|h| in_note.clone().find(|c| innermost(c).as_deref() == Some(h.as_str())))
        .or_else(|| in_note.clone().next())?;
    Some(LinkTarget { chunk_id: chosen.id.clone(), source_path: chosen.source_path.clone(), heading_path: chosen.heading_path.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_fts_queries() {
        let terms = |q: &str| fts_terms(q).join(" ");
        assert_eq!(terms("sqlite vec"), "\"sqlite\" \"vec\"");
        assert_eq!(terms("\"drop\" (x*) NEAR ^col:y"), "\"drop\" \"x\" \"NEAR\" \"col\" \"y\"");
        assert_eq!(terms("база данных"), "\"база\" \"данных\"");
        assert!(fts_terms("  -- ** ").is_empty());
        // function words never become keyword hits; repeats count once
        assert_eq!(terms("How do we undo a broken release? Release!"), "\"undo\" \"broken\" \"release\"");
        assert_eq!(terms("как часто делаются копии"), "\"часто\" \"делаются\" \"копии\"");
        assert!(fts_terms("what is it").is_empty());
    }

    #[tokio::test]
    async fn keyword_hits_need_half_of_the_content_words() {
        let pool = crate::db::connect_in_memory().await.unwrap();
        sqlx::query("INSERT INTO projects (id, name, vault_path) VALUES ('p', 'p', '/v')").execute(&pool).await.unwrap();
        for (id, text) in [("release", "Copy the database before a release."), ("rollback", "Undo a broken release by restoring the previous binary.")] {
            sqlx::query("INSERT INTO chunks (id, project_id, source_path, note, source_hash, chunk_idx, chunk_text) VALUES (?, 'p', ?, ?, 'h', 0, ?)")
                .bind(id)
                .bind(format!("{id}.md"))
                .bind(id)
                .bind(text)
                .execute(&pool)
                .await
                .unwrap();
        }
        let search = Search::new(pool, Arc::new(vos_ingest::HashEmbedder::new(vos_core::EMBEDDING_DIM)));
        let ids = |hits: Vec<Hit>| hits.into_iter().map(|h| h.id).collect::<Vec<_>>();
        // 3 content words: a chunk sharing only "release" is not a keyword hit
        assert_eq!(ids(search.bm25_search("how do we undo a broken release", None, 10).await.unwrap()), vec!["rollback"]);
        // short keyword queries still match on one word of two
        let mut both = ids(search.bm25_search("release notes", None, 10).await.unwrap());
        both.sort();
        assert_eq!(both, vec!["release", "rollback"]);
        assert!(search.bm25_search("what is it", None, 10).await.unwrap().is_empty());
    }

    #[test]
    fn rrf_rewards_agreement() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let fused = rrf(&[ids(&["a", "b", "c"]), ids(&["c", "a", "d"])]);
        let order: Vec<&str> = fused.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(order, vec!["a", "c", "b", "d"]);
        assert!((fused[0].1 - (1.0 / 61.0 + 1.0 / 62.0)).abs() < 1e-6);
    }

    #[test]
    fn resolves_links_obsidian_style() {
        let c = |id: &str, path: &str, hp: Option<&str>| Candidate {
            id: id.to_string(),
            source_path: path.to_string(),
            heading_path: hp.map(str::to_string),
        };
        let candidates = vec![
            c("1", "db.md", None),
            c("2", "db.md", Some("# Db > ## Schema")),
            c("3", "archive/db.md", Some("## Bar Schema")),
        ];
        let r = |wanted: &str, heading: Option<&str>| resolve(&candidates, wanted, heading).map(|t| t.chunk_id);
        assert_eq!(r("db", None).as_deref(), Some("1"), "shortest path, first chunk");
        assert_eq!(r("db", Some("schema")).as_deref(), Some("2"), "heading match is case-insensitive");
        assert_eq!(r("archive/db", None).as_deref(), Some("3"));
        assert_eq!(r("archive/db", Some("Schema")).as_deref(), Some("3"), "falls back to the note's first chunk");
        assert_eq!(r("other/db", None), None);
        assert_eq!(normalize_target("./Notes/DB.md"), "notes/db");
    }
}
