use std::collections::HashSet;

use rusqlite::{Connection, named_params, params_from_iter};

use crate::content::{EdgeEndpoint, GraphNode};
use crate::primitives::{EndpointKind, Error, Result};
use crate::{KnowledgeCardId, QuestionCardId, UserId};

pub const MAX_GRAPH_DEPTH: u32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchHit {
    KnowledgeCard(KnowledgeCardId),
    QuestionCard(QuestionCardId),
}

fn fts_phrase(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

fn like_pattern(query: &str) -> String {
    let mut escaped = String::with_capacity(query.len());
    for character in query.chars() {
        match character {
            '%' | '_' | '\\' => {
                escaped.push('\\');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }
    format!("%{escaped}%")
}

fn status_condition(published_only: bool) -> &'static str {
    if published_only {
        " AND status = 'published'"
    } else {
        ""
    }
}

fn fts_status_condition(published_only: bool, alias: &str) -> String {
    if published_only {
        format!(" AND {alias}.status = 'published'")
    } else {
        String::new()
    }
}

pub fn search_knowledge_cards_visible(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
) -> Result<Vec<KnowledgeCardId>> {
    let limit = i64::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
    let sql = if query.chars().count() >= 3 {
        format!(
            "SELECT k.id FROM knowledge_cards_fts
             JOIN knowledge_cards k ON k.rowid = knowledge_cards_fts.rowid
             WHERE knowledge_cards_fts MATCH :query{}
             ORDER BY knowledge_cards_fts.rank LIMIT :limit",
            fts_status_condition(published_only, "k")
        )
    } else {
        format!(
            "SELECT id FROM knowledge_cards
             WHERE (title LIKE :query ESCAPE '\\' OR subject LIKE :query ESCAPE '\\'
                OR search_text LIKE :query ESCAPE '\\')
             {}
             ORDER BY id LIMIT :limit",
            status_condition(published_only)
        )
    };
    let parameter = if query.chars().count() >= 3 {
        fts_phrase(query)
    } else {
        like_pattern(query)
    };
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        named_params! { ":query": parameter, ":limit": limit },
        |row| row.get(0),
    )?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn search_knowledge_cards(
    connection: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeCardId>> {
    search_knowledge_cards_visible(connection, query, limit, false)
}

pub fn search_question_cards_visible(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
) -> Result<Vec<QuestionCardId>> {
    let limit = i64::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
    let sql = if query.chars().count() >= 3 {
        format!(
            "SELECT q.id FROM question_cards_fts
             JOIN question_cards q ON q.rowid = question_cards_fts.rowid
             WHERE question_cards_fts MATCH :query{}
             ORDER BY question_cards_fts.rank LIMIT :limit",
            fts_status_condition(published_only, "q")
        )
    } else {
        format!(
            "SELECT id FROM question_cards
             WHERE (subject LIKE :query ESCAPE '\\'
                OR search_text LIKE :query ESCAPE '\\')
             {}
             ORDER BY id LIMIT :limit",
            status_condition(published_only)
        )
    };
    let parameter = if query.chars().count() >= 3 {
        fts_phrase(query)
    } else {
        like_pattern(query)
    };
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        named_params! { ":query": parameter, ":limit": limit },
        |row| row.get(0),
    )?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

pub fn search_question_cards(
    connection: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<QuestionCardId>> {
    search_question_cards_visible(connection, query, limit, false)
}

pub fn search_cards_visible(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
) -> Result<Vec<SearchHit>> {
    let per_type = limit.clamp(1, 1000);
    let mut hits: Vec<SearchHit> =
        search_knowledge_cards_visible(connection, query, per_type, published_only)?
            .into_iter()
            .map(SearchHit::KnowledgeCard)
            .collect();
    hits.extend(
        search_question_cards_visible(connection, query, per_type, published_only)?
            .into_iter()
            .map(SearchHit::QuestionCard),
    );
    Ok(hits)
}

pub fn search_cards(connection: &Connection, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    search_cards_visible(connection, query, limit, false)
}

/// Walks typed edges in both directions, one breadth-first SQL query per depth.
/// Visited keys are tracked in Rust so each node is returned once at its
/// shortest depth, without enumerating every simple path in a dense graph.
pub fn graph_neighbors(
    connection: &Connection,
    from: &EdgeEndpoint,
    max_depth: u32,
) -> Result<Vec<GraphNode>> {
    graph_neighbors_filtered(connection, from, max_depth, |_| true)
}

/// Same traversal as `graph_neighbors`, but only expands into endpoints the
/// caller can see. Filtering happens at each frontier so hidden nodes cannot
/// bridge visible ones.
pub fn graph_neighbors_filtered<F>(
    connection: &Connection,
    from: &EdgeEndpoint,
    max_depth: u32,
    visible: F,
) -> Result<Vec<GraphNode>>
where
    F: Fn(&EdgeEndpoint) -> bool,
{
    if max_depth > MAX_GRAPH_DEPTH {
        return Err(Error::GraphDepthTooLarge(max_depth, MAX_GRAPH_DEPTH));
    }

    let start_key = from.key();
    let mut visited: HashSet<String> = HashSet::from([start_key.clone()]);
    let mut frontier = vec![start_key];
    let mut nodes: Vec<GraphNode> = Vec::new();

    for depth in 1..=max_depth {
        if frontier.is_empty() {
            break;
        }
        let placeholders = frontier
            .iter()
            .map(|_| "(?)")
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "WITH frontier(key) AS (VALUES {placeholders})
             SELECT DISTINCT
                 CASE WHEN e.from_key = f.key THEN e.to_key ELSE e.from_key END,
                 CASE WHEN e.from_key = f.key THEN e.to_kind ELSE e.from_kind END,
                 CASE WHEN e.from_key = f.key THEN e.to_id ELSE e.from_id END,
                 CASE WHEN e.from_key = f.key THEN e.to_option_key ELSE e.from_option_key END
             FROM edges e
             JOIN frontier f ON e.from_key = f.key OR e.to_key = f.key"
        );

        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(
            params_from_iter(frontier.iter().map(String::as_str)),
            |row| {
                let key: String = row.get(0)?;
                let kind: EndpointKind = row.get(1)?;
                let id: String = row.get(2)?;
                let option_key: Option<String> = row.get(3)?;
                Ok((
                    key,
                    GraphNode {
                        endpoint: EdgeEndpoint::from_db_parts(kind, &id, option_key.as_deref())?,
                        depth,
                    },
                ))
            },
        )?;
        let discovered = rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;

        let mut next_frontier: Vec<String> = Vec::new();
        for (key, node) in discovered {
            if !visible(&node.endpoint) {
                continue;
            }
            if visited.insert(key.clone()) {
                nodes.push(node);
                next_frontier.push(key);
            }
        }
        frontier = next_frontier;
    }

    nodes.sort_by(|left, right| {
        left.depth
            .cmp(&right.depth)
            .then_with(|| left.endpoint.key().cmp(&right.endpoint.key()))
    });
    Ok(nodes)
}

// ---------------------------------------------------------------------------
// Viewer-scoped search (permissions v2)
// ---------------------------------------------------------------------------
//
// The condition below is the SQL form of the contract's read rule: a row is
// readable when it is public or when the caller owns it. It is appended to the
// full-text branch and the LIKE branch alike, so a private row can never be
// returned by either one.

fn viewer_condition(alias: &str) -> String {
    format!("(?{alias} IS NULL OR visibility = 'public' OR owner_user_id = ?{alias})")
}

fn viewer_condition_qualified(alias: &str, placeholder: &str) -> String {
    format!(
        "(?{placeholder} IS NULL OR {alias}visibility = 'public' OR {alias}owner_user_id = ?{placeholder})"
    )
}

/// Knowledge cards this viewer may read, matching `query`.
pub fn search_knowledge_cards_for(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
    viewer: Option<&UserId>,
) -> Result<Vec<KnowledgeCardId>> {
    let limit = i64::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
    let sql = if query.chars().count() >= 3 {
        format!(
            "SELECT k.id FROM knowledge_cards_fts
             JOIN knowledge_cards k ON k.rowid = knowledge_cards_fts.rowid
             WHERE knowledge_cards_fts MATCH ?1{}
               AND {}
             ORDER BY knowledge_cards_fts.rank LIMIT ?2",
            fts_status_condition(published_only, "k"),
            viewer_condition_qualified("k.", "3")
        )
    } else {
        format!(
            "SELECT id FROM knowledge_cards
             WHERE (title LIKE ?1 ESCAPE '\\' OR subject LIKE ?1 ESCAPE '\\'
                OR search_text LIKE ?1 ESCAPE '\\')
             {}
               AND {}
             ORDER BY id LIMIT ?2",
            status_condition(published_only),
            viewer_condition("3")
        )
    };
    let parameter = if query.chars().count() >= 3 {
        fts_phrase(query)
    } else {
        like_pattern(query)
    };
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(rusqlite::params![parameter, limit, viewer], |row| {
        row.get(0)
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Question cards this viewer may read, matching `query`.
pub fn search_question_cards_for(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionCardId>> {
    let limit = i64::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
    let sql = if query.chars().count() >= 3 {
        format!(
            "SELECT q.id FROM question_cards_fts
             JOIN question_cards q ON q.rowid = question_cards_fts.rowid
             WHERE question_cards_fts MATCH ?1{}
               AND {}
             ORDER BY question_cards_fts.rank LIMIT ?2",
            fts_status_condition(published_only, "q"),
            viewer_condition_qualified("q.", "3")
        )
    } else {
        format!(
            "SELECT id FROM question_cards
             WHERE (subject LIKE ?1 ESCAPE '\\'
                OR search_text LIKE ?1 ESCAPE '\\')
             {}
               AND {}
             ORDER BY id LIMIT ?2",
            status_condition(published_only),
            viewer_condition("3")
        )
    };
    let parameter = if query.chars().count() >= 3 {
        fts_phrase(query)
    } else {
        like_pattern(query)
    };
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(rusqlite::params![parameter, limit, viewer], |row| {
        row.get(0)
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Both card kinds this viewer may read, matching `query`.
pub fn search_cards_for(
    connection: &Connection,
    query: &str,
    limit: usize,
    published_only: bool,
    viewer: Option<&UserId>,
) -> Result<Vec<SearchHit>> {
    let per_type = limit.clamp(1, 1000);
    let mut hits: Vec<SearchHit> =
        search_knowledge_cards_for(connection, query, per_type, published_only, viewer)?
            .into_iter()
            .map(SearchHit::KnowledgeCard)
            .collect();
    hits.extend(
        search_question_cards_for(connection, query, per_type, published_only, viewer)?
            .into_iter()
            .map(SearchHit::QuestionCard),
    );
    Ok(hits)
}
