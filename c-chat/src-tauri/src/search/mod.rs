// Global search (sidebar search bar): one query, three result sections —
// friends, groups and chat history (messages).
//
// Everything is a plain SQLite `LIKE '%q%'` scan with escaped wildcards: the
// account database of a desktop chat app is far too small to justify an FTS
// index, and LIKE keeps the feature migration-free. Section sizes are capped
// so a pathological query (single common character) can never flood the UI.
// (The plugin facet was removed with the plugin subsystem,
// docs/PLUGIN_EXCISION.md.)

use std::collections::HashSet;

use serde::Serialize;

use crate::db::Database;

/// Per-section caps. Messages get more headroom because chat history is the
/// primary search target; the others are short lists anyway.
const FRIEND_LIMIT: usize = 8;
const GROUP_LIMIT: usize = 8;
const MESSAGE_LIMIT: usize = 30;

/// Characters kept around the matched term in a message snippet.
const SNIPPET_BEFORE: usize = 48;
const SNIPPET_AFTER: usize = 96;

#[derive(Debug, Serialize)]
pub struct FriendHit {
    pub peer_id: String,
    pub username: String,
    pub avatar_type: String,
    pub avatar_data: String,
    pub online: bool,
}

#[derive(Debug, Serialize)]
pub struct GroupHit {
    pub id: i64,
    pub name: String,
    pub topic: String,
    pub member_count: i64,
}

#[derive(Debug, Serialize)]
pub struct MessageHit {
    /// Local message row id — lets the frontend jump straight to the row.
    pub id: i64,
    pub chat_id: String,
    pub chat_type: String,
    pub sender_username: String,
    /// Content type ("text", "image", "plugin:…/card", …) so the UI can badge
    /// non-text rows instead of pretending they are plain text.
    pub content_type: String,
    /// Bounded excerpt around the first match; the frontend bolds the query
    /// inside it.
    pub snippet: String,
    pub timestamp: String,
}

#[derive(Debug, Serialize)]
pub struct GlobalSearchResults {
    pub friends: Vec<FriendHit>,
    pub groups: Vec<GroupHit>,
    pub messages: Vec<MessageHit>,
}

/// Escape a user query for use inside a `LIKE … ESCAPE '\'` pattern: the
/// caller wraps it in `%…%`, so any literal `%`/`_`/`\` in the query must
/// lose its wildcard meaning first.
fn escape_like(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 8);
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Case-insensitive substring search over char slices. Char-wise (not
/// byte-wise) because Unicode lowercasing can change a string's length
/// (e.g. 'İ' → "i̇"), which would misalign byte offsets; comparing the
/// original chars one by one can never panic or shift.
fn find_ci(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    'outer: for i in 0..=hay.len() - needle.len() {
        for (j, nc) in needle.iter().enumerate() {
            let a = hay[i + j].to_lowercase().next().unwrap_or(hay[i + j]);
            let b = nc.to_lowercase().next().unwrap_or(*nc);
            if a != b {
                continue 'outer;
            }
        }
        return Some(i);
    }
    None
}

/// Build a bounded excerpt around the first case-insensitive occurrence of
/// `needle` in `hay`. Ellipses mark a truncated head/tail; a missing match
/// (caller passed a different string) degrades to a plain head slice.
fn snippet_around(hay: &str, needle: &str) -> String {
    let hay_chars: Vec<char> = hay.chars().collect();
    let total = hay_chars.len();
    if needle.is_empty() || total <= SNIPPET_BEFORE + SNIPPET_AFTER {
        return hay.to_string();
    }
    let n_chars: Vec<char> = needle.chars().collect();
    let Some(at) = find_ci(&hay_chars, &n_chars) else {
        return format!("{}…", hay_chars.into_iter().take(SNIPPET_AFTER).collect::<String>());
    };
    let start = at.saturating_sub(SNIPPET_BEFORE);
    let end = (at + n_chars.len() + SNIPPET_AFTER).min(total);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&hay_chars[start..end]);
    if end < total {
        out.push('…');
    }
    out
}

fn search_friends(db: &Database, pattern: &str, online: &HashSet<String>) -> Vec<FriendHit> {
    let mut hits = db
        .query_all(
            "SELECT peer_id, username, avatar_type, avatar_data
             FROM friends
             WHERE is_accepted = 1 AND (username LIKE ?1 ESCAPE '\\' OR peer_id LIKE ?1 ESCAPE '\\')
             ORDER BY username COLLATE NOCASE
             LIMIT ?2",
            &[&pattern, &(FRIEND_LIMIT as i64).to_string()],
            |r| {
                Ok(FriendHit {
                    peer_id: r.get(0)?,
                    username: r.get(1)?,
                    avatar_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    avatar_data: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    online: false,
                })
            },
        )
        .unwrap_or_default();
    for f in &mut hits {
        f.online = online.contains(&f.peer_id);
    }
    hits
}

fn search_groups(db: &Database, pattern: &str) -> Vec<GroupHit> {
    db.query_all(
        "SELECT g.id, g.name, g.topic,
                (SELECT COUNT(*) FROM group_members m WHERE m.group_id = g.id)
         FROM groups g
         WHERE g.disbanded = 0 AND (g.name LIKE ?1 ESCAPE '\\' OR g.topic LIKE ?1 ESCAPE '\\')
         ORDER BY g.name COLLATE NOCASE
         LIMIT ?2",
        &[&pattern, &(GROUP_LIMIT as i64).to_string()],
        |r| {
            Ok(GroupHit {
                id: r.get(0)?,
                name: r.get(1)?,
                topic: r.get(2)?,
                member_count: r.get(3)?,
            })
        },
    )
    .unwrap_or_default()
}

fn search_messages(db: &Database, pattern: &str, query: &str) -> Vec<MessageHit> {
    db.query_all(
        "SELECT id, chat_id, chat_type, sender_username, content_type, content, file_name, timestamp
         FROM messages
         WHERE is_recalled = 0
           AND (content LIKE ?1 ESCAPE '\\' OR file_name LIKE ?1 ESCAPE '\\')
         ORDER BY id DESC
         LIMIT ?2",
        &[&pattern, &(MESSAGE_LIMIT as i64).to_string()],
        |r| {
            let content: String = r.get(5)?;
            let file_name: Option<String> = r.get(6)?;
            // Prefer the body; file rows without a caption fall back to the
            // transfer's file name (also a searchable target).
            let hay = if content.is_empty() {
                file_name.unwrap_or_default()
            } else {
                content
            };
            Ok(MessageHit {
                id: r.get(0)?,
                chat_id: r.get(1)?,
                chat_type: r.get(2)?,
                sender_username: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                content_type: r.get(4)?,
                snippet: snippet_around(&hay, query),
                timestamp: r.get(7)?,
            })
        },
    )
    .unwrap_or_default()
}

/// Full global search. `online` is the app's live connected-peer set (friend
/// rows carry a presence dot, same as the sidebar list).
pub fn global_search(db: &Database, online: &HashSet<String>, query: &str) -> GlobalSearchResults {
    let query = query.trim();
    if query.is_empty() {
        return GlobalSearchResults {
            friends: Vec::new(),
            groups: Vec::new(),
            messages: Vec::new(),
        };
    }
    let pattern = format!("%{}%", escape_like(query));
    GlobalSearchResults {
        friends: search_friends(db, &pattern, online),
        groups: search_groups(db, &pattern),
        messages: search_messages(db, &pattern, query),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> Database {
        let dir = std::env::temp_dir().join(format!(
            "cchat-search-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("test.db")).unwrap()
    }

    fn insert_friend(db: &Database, peer_id: &str, username: &str, accepted: bool) {
        db.execute(
            "INSERT INTO friends (peer_id, username, public_key, is_accepted, is_incoming)
             VALUES (?1, ?2, x'00', ?3, 0)",
            &[&peer_id, &username, &(if accepted { 1 } else { 0 })],
        )
        .unwrap();
    }

    fn insert_message(db: &Database, chat_id: &str, content: &str, recalled: bool) -> i64 {
        db.insert(
            "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username, content, content_type, is_recalled)
             VALUES (?1, 'direct', 'PEER', 'Alice', ?2, 'text', ?3)",
            &[&chat_id, &content, &(if recalled { 1 } else { 0 })],
        )
        .unwrap()
    }

    #[test]
    fn escapes_like_wildcards() {
        assert_eq!(escape_like("a%b"), "a\\%b");
        assert_eq!(escape_like("under_score"), "under\\_score");
        assert_eq!(escape_like("back\\slash"), "back\\\\slash");
        assert_eq!(escape_like("plain"), "plain");
    }

    #[test]
    fn snippet_centers_on_match_and_respects_char_boundaries() {
        // Match in the middle: both ends get an ellipsis, the needle survives.
        let hay = format!("{}needle{}", "A".repeat(60), "B".repeat(200));
        let s = snippet_around(&hay, "needle");
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains("needle"));

        // Match at the very start: nothing to elide on the left — no leading
        // ellipsis, but the right side still gets one.
        let s = snippet_around(&"x".repeat(200), "x");
        assert!(!s.starts_with('…') && s.ends_with('…'));

        // Chinese: must not panic slicing mid-glyph, and the match survives.
        let zh = "前".repeat(200);
        let s = snippet_around(&zh, "前");
        assert!(s.contains('前'));
        assert!(s.ends_with('…'));

        // Short strings pass through untouched.
        assert_eq!(snippet_around("hello", "ell"), "hello");
    }

    #[test]
    fn friend_search_matches_name_and_id_skips_unaccepted() {
        let db = temp_db();
        insert_friend(&db, "PEER_ALICE", "Alice", true);
        insert_friend(&db, "PEER_BOB", "Bob", true);
        insert_friend(&db, "PEER_PENDING", "Alice Pending", false);

        let mut online = HashSet::new();
        online.insert("PEER_ALICE".to_string());

        let res = global_search(&db, &online, "alice");
        assert_eq!(res.friends.len(), 1);
        assert_eq!(res.friends[0].peer_id, "PEER_ALICE");
        assert!(res.friends[0].online);

        // Searching by peer id fragment works too.
        let res = global_search(&db, &online, "PEER_BO");
        assert_eq!(res.friends.len(), 1);
        assert_eq!(res.friends[0].username, "Bob");
        assert!(!res.friends[0].online);
    }

    #[test]
    fn like_wildcards_in_query_are_literal() {
        let db = temp_db();
        insert_friend(&db, "P1", "aXb", true);
        insert_friend(&db, "P2", "a_b", true);

        // "%" would match BOTH rows as a wildcard; escaped it matches nothing
        // (neither username contains a literal percent sign).
        let res = global_search(&db, &HashSet::new(), "%");
        assert!(res.friends.is_empty());
        // "_" as a literal finds the underscore NAME only — it must NOT act
        // as a single-char wildcard and also catch "aXb".
        let res = global_search(&db, &HashSet::new(), "_");
        assert_eq!(res.friends.len(), 1);
        assert_eq!(res.friends[0].peer_id, "P2");
        // The literal underscore name is still findable.
        let res = global_search(&db, &HashSet::new(), "a_b");
        assert_eq!(res.friends.len(), 1);
        assert_eq!(res.friends[0].peer_id, "P2");
    }

    #[test]
    fn message_search_orders_newest_first_and_skips_recalled() {
        let db = temp_db();
        let old = insert_message(&db, "CHAT", "hello world old", false);
        let new = insert_message(&db, "CHAT", "hello world new", false);
        insert_message(&db, "CHAT", "hello world hidden", true);

        let res = global_search(&db, &HashSet::new(), "hello world");
        assert_eq!(res.messages.len(), 2);
        assert_eq!(res.messages[0].id, new);
        assert_eq!(res.messages[1].id, old);
        assert!(res.messages.iter().all(|m| m.snippet.contains("hello world")));
    }

    #[test]
    fn empty_and_blank_queries_return_empty_sections() {
        let db = temp_db();
        insert_friend(&db, "P", "Alice", true);
        insert_message(&db, "C", "hello", false);

        for q in ["", "   ", "\t"] {
            let res = global_search(&db, &HashSet::new(), q);
            assert!(res.friends.is_empty());
            assert!(res.messages.is_empty());
        }
    }

    // plugin_search_matches_localized_names_and_ids — removed with the
    // plugin facet (被测行为已不存在: the plugins table is inert legacy
    // schema and no longer surfaces in global search; see
    // docs/PLUGIN_EXCISION.md).

    #[test]
    fn group_search_matches_name_and_topic() {
        let db = temp_db();
        db.execute(
            "INSERT INTO groups (name, announcement, secret, topic, owner_peer_id, my_role, disbanded)
             VALUES ('项目组', '', x'00', 'topic_alpha', 'me', 'owner', 0)",
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO groups (name, announcement, secret, topic, owner_peer_id, my_role, disbanded)
             VALUES ('已解散', '', x'00', 'topic_beta', 'me', 'owner', 1)",
            &[],
        )
        .unwrap();

        let res = global_search(&db, &HashSet::new(), "项目");
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].name, "项目组");

        // A trailing underscore is a literal (no wildcard match on topic_),
        // while the full topic still hits.
        let res = global_search(&db, &HashSet::new(), "topic_alpha");
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].topic, "topic_alpha");

        // Disbanded groups never surface.
        assert!(global_search(&db, &HashSet::new(), "已解散").groups.is_empty());
    }
}
