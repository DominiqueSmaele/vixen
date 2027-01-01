//! What stands out in a request's database queries: the same query run over and over, which is
//! often one query per row where one for all would do, and queries that took long. Worked out
//! once, when the report comes in, for both the user's Requests view and the agents' tools.

use super::Query;
use serde::Serialize;
use std::collections::HashMap;

/// From how many times in one request the same query counts as repeated.
pub const REPEATED_FROM: usize = 3;
/// From how many milliseconds a query counts as slow.
pub const SLOW_FROM_MS: f64 = 100.0;
/// First words of statements that only steer the connection: a request may well run many.
const STEERING: &[&str] = &["begin", "start", "commit", "rollback", "savepoint", "release", "set", "pragma", "show"];

/// What stands out in one request's queries. Queries are named by their place in the report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Findings {
    /// The queries run `REPEATED_FROM` times or more, the most repeated first.
    pub repeated: Vec<Repeated>,
    /// The queries that took `SLOW_FROM_MS` or more.
    pub slow: Vec<usize>,
}

/// One query a request ran several times, apart from the values in it.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct Repeated {
    /// The query with `?` for each value.
    pub sql: String,
    /// How long all of them took together.
    pub duration_ms: f64,
    /// Where they are among the request's queries, counted from 0.
    pub queries: Vec<usize>,
}

/// What stands out in `queries`.
pub fn find(queries: &[Query]) -> Findings {
    let mut groups: HashMap<(&str, String), Vec<usize>> = HashMap::new();
    for (index, query) in queries.iter().enumerate() {
        let sql = shape(&query.sql);
        let first = sql.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default().to_ascii_lowercase();
        if !sql.is_empty() && !STEERING.contains(&first.as_str()) {
            groups.entry((&query.connection, sql)).or_default().push(index);
        }
    }
    let mut repeated: Vec<Repeated> = groups
        .into_iter()
        .filter(|(_, places)| places.len() >= REPEATED_FROM)
        .map(|((_, sql), places)| Repeated { sql, duration_ms: places.iter().filter_map(|place| queries[*place].duration_ms).sum(), queries: places })
        .collect();
    repeated.sort_by_key(|group| (std::cmp::Reverse(group.queries.len()), group.queries[0]));
    let slow = queries.iter().enumerate().filter(|(_, query)| query.duration_ms.is_some_and(|ms| ms >= SLOW_FROM_MS)).map(|(index, _)| index).collect();
    Findings { repeated, slow }
}

/// `sql` with `?` for each text and number in it, one `?` for a list of them, and single
/// spaces: what two runs of one query have in common. Quoted names stay as they are. Comments to
/// the end of a line go, as that's where reporters put the values of a query with placeholders.
fn shape(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.trim().chars().peekable();
    while let Some(c) = chars.next() {
        // A digit inside a name, such as `address2`, or in a placeholder, such as `$1`, is no value.
        let in_name = out.chars().next_back().is_some_and(|last| last.is_alphanumeric() || matches!(last, '_' | '$' | ':' | '@'));
        if c == '\'' {
            while let Some(inside) = chars.next() {
                if inside == '\\' || (inside == '\'' && chars.peek() == Some(&'\'')) {
                    chars.next();
                } else if inside == '\'' {
                    break;
                }
            }
            push_value(&mut out);
        } else if c == '-' && chars.peek() == Some(&'-') {
            while chars.next_if(|next| *next != '\n').is_some() {}
        } else if c == '"' || c == '`' {
            out.push(c);
            for inside in chars.by_ref() {
                out.push(inside);
                if inside == c {
                    break;
                }
            }
        } else if c.is_ascii_digit() && !in_name {
            while chars.next_if(|next| next.is_ascii_alphanumeric() || *next == '.').is_some() {}
            push_value(&mut out);
        } else if c == '?' {
            push_value(&mut out);
        } else if c.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Add a value's `?`, unless it only makes a list of values longer.
fn push_value(out: &mut String) {
    let before = out.trim_end();
    if let Some(list) = before.strip_suffix(',').map(str::trim_end)
        && list.ends_with('?')
    {
        out.truncate(list.len());
    } else {
        out.push('?');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(sql: &str, duration_ms: f64) -> Query {
        Query { sql: sql.into(), duration_ms: Some(duration_ms), connection: "mysql".into() }
    }

    #[test]
    fn queries_that_differ_only_in_their_values_have_one_shape() {
        assert_eq!(shape("select * from users where id = 12"), "select * from users where id = ?");
        assert_eq!(shape("select *\n  from users\twhere name = 'O''Brien \\' 7' and age > 1.5"), "select * from users where name = ? and age > ?");
        assert_eq!(shape("select * from users where id in (1, 2,3)"), shape("select * from users where id in (9)"));
        assert_eq!(shape("insert into tags values (?, ?)"), "insert into tags values (?)");
        assert_eq!(shape("select address2, \"it's 5\", `b'1` from t1 where id = $1"), "select address2, \"it's 5\", `b'1` from t1 where id = $1", "names stay");
        assert_ne!(shape("select * from users where id = 1"), shape("select * from orders where id = 1"));
        assert_eq!(shape("select 'never closed"), "select ?", "cut off in the middle of a text");
        assert_eq!(shape("select * from orders where id = %(id)s  -- {'id': 7, 'note': \"it's\"}"), "select * from orders where id = %(id)s", "as Python's reporter sends it");
        assert_eq!(shape("select 1 -- why\nfrom t"), "select ? from t");
        assert_eq!(shape("select 'één'"), "select ?");
    }

    #[test]
    fn a_query_per_row_is_found_with_its_place_and_total_time() {
        let mut queries = vec![query("select * from orders", 2.0)];
        queries.extend((1..=3).map(|id| query(&format!("select * from users where id = {id}"), 1.5)));
        let found = find(&queries);
        assert_eq!(found.repeated, [Repeated { sql: "select * from users where id = ?".into(), duration_ms: 4.5, queries: vec![1, 2, 3] }]);
        assert!(found.slow.is_empty());
        assert!(find(&queries[..3]).repeated.is_empty(), "twice is no pattern");
    }

    #[test]
    fn transactions_and_other_databases_are_not_repeats() {
        let steering: Vec<Query> = (0..9).map(|number| query(["BEGIN", "COMMIT;", "savepoint trans2"][number % 3], 0.1)).collect();
        assert!(find(&steering).repeated.is_empty());
        let elsewhere: Vec<Query> = (0..3).map(|number| Query { connection: format!("shard{number}"), ..query("select 1", 0.1) }).collect();
        assert!(find(&elsewhere).repeated.is_empty());
    }

    #[test]
    fn the_most_repeated_query_comes_first_and_slow_ones_are_named() {
        let mut queries: Vec<Query> = (0..3).map(|id| query(&format!("select a from a where id = {id}"), 1.0)).collect();
        queries.extend((0..5).map(|id| query(&format!("select b from b where id = {id}"), 1.0)));
        queries.push(query("select sleep(1)", SLOW_FROM_MS));
        queries.push(Query { duration_ms: None, ..query("select c", 0.0) });
        let found = find(&queries);
        assert_eq!(found.repeated.iter().map(|group| group.queries.len()).collect::<Vec<_>>(), [5, 3]);
        assert_eq!(found.slow, [8]);
    }
}
