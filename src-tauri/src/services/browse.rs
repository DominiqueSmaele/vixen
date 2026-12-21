//! Looking inside Redis and MongoDB, to see what an app stored while debugging it: Redis's
//! numbered databases (each agent gets its own), their keys and values, and MongoDB's
//! databases, collections and documents. Read only. Both speak their own wire protocol over a
//! local socket, so no client library or command-line tool is needed.

use super::{ServiceManager, Status};
use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// How long Vixen waits for the server before saying so.
const TIMEOUT: Duration = Duration::from_secs(5);
/// How many keys a list shows, and how many items of one value.
const MAX_KEYS: usize = 200;
const MAX_ITEMS: usize = 200;
/// How much of a string value is shown, in bytes.
const MAX_TEXT: usize = 64 * 1024;
/// How much of one item of a list, hash, set, sorted set or stream is read and shown, in bytes.
const MAX_ITEM_TEXT: usize = 4 * 1024;
/// How many documents a page of a collection shows.
pub const PAGE: u64 = 50;
/// MongoDB's own databases, left out of the list.
const MONGO_SYSTEM: &[&str] = &["admin", "config", "local"];

/// One of Redis's numbered databases and how many keys it holds.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RedisDatabase {
    pub index: u32,
    #[ts(type = "number")]
    pub keys: u64,
}

/// A key, its type (string, list, hash, set, zset, stream) and seconds to live (-1: for ever).
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RedisKey {
    /// The key's name as text; bytes that aren't UTF-8 are shown replaced.
    pub name: String,
    /// The key's exact bytes in base64, which opens its value whatever bytes it holds.
    pub key: String,
    pub kind: String,
    #[ts(type = "number")]
    pub ttl: i64,
}

/// The keys that match a pattern; `more` when there were more than the list shows.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RedisKeys {
    pub keys: Vec<RedisKey>,
    pub more: bool,
}

/// A key's value: a string's text, or the rows of a list (index, value), hash (field,
/// value), set (member), sorted set (member, score) or stream (id, fields).
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RedisValue {
    pub kind: String,
    #[ts(type = "number")]
    pub ttl: i64,
    /// Its length: bytes of a string, items of the rest.
    #[ts(type = "number")]
    pub length: u64,
    pub text: Option<String>,
    pub rows: Vec<Vec<String>>,
    /// Only part of it is shown: the first items, or the start of a long string or item.
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MongoDatabase {
    pub name: String,
    #[ts(type = "number")]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MongoCollection {
    pub name: String,
    #[ts(type = "number")]
    pub count: u64,
}

/// A page of a collection's documents, as Extended JSON.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MongoDocuments {
    pub documents: Vec<String>,
    #[ts(type = "number")]
    pub total: u64,
    #[ts(type = "number")]
    pub skip: u64,
}

// ---- Redis's protocol (RESP) --------------------------------------------------------

/// A reply from Redis.
#[derive(Debug, Clone, PartialEq)]
pub enum Resp {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    /// The start of a bulk string longer than Vixen reads.
    Cut(Vec<u8>),
    Array(Option<Vec<Resp>>),
}

impl Resp {
    fn text(&self) -> String {
        match self {
            Resp::Simple(text) | Resp::Error(text) => text.clone(),
            Resp::Integer(number) => number.to_string(),
            Resp::Bulk(Some(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            Resp::Cut(bytes) => format!("{}…", whole_characters(bytes)),
            Resp::Bulk(None) | Resp::Array(None) => String::new(),
            Resp::Array(Some(items)) => items.iter().map(Resp::text).collect::<Vec<_>>().join(" "),
        }
    }

    fn integer(&self) -> i64 {
        match self {
            Resp::Integer(number) => *number,
            other => other.text().trim().parse().unwrap_or(0),
        }
    }

    /// Whether some value in it is only the start of a longer one.
    fn holds_cut(&self) -> bool {
        match self {
            Resp::Cut(_) => true,
            Resp::Array(Some(items)) => items.iter().any(Resp::holds_cut),
            _ => false,
        }
    }

    fn items(self) -> Vec<Resp> {
        match self {
            Resp::Array(Some(items)) => items,
            _ => Vec::new(),
        }
    }
}

/// A command as Redis reads it: an array of bulk strings.
pub fn resp_command(args: &[impl AsRef<[u8]>]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for arg in args {
        let arg = arg.as_ref();
        out.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
        out.extend_from_slice(arg);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// `bytes` as text, without a character the end cut in two.
fn whole_characters(bytes: &[u8]) -> String {
    let whole = match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        _ => bytes,
    };
    String::from_utf8_lossy(whole).into_owned()
}

/// Read one reply, keeping only the first `limit` bytes of each bulk string in it and skipping
/// the rest, so a value of hundreds of megabytes isn't held in memory.
pub fn read_resp(reader: &mut impl BufRead, limit: usize) -> Result<Resp, String> {
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| format!("Redis stopped answering: {e}"))?;
    let line = line.trim_end_matches(['\r', '\n']);
    let (kind, rest) = line.split_at_checked(1).ok_or("Redis closed the connection.")?;
    let length = || rest.parse::<i64>().map_err(|_| format!("Redis answered something Vixen can't read: {line}"));
    match kind {
        "+" => Ok(Resp::Simple(rest.into())),
        "-" => Ok(Resp::Error(rest.into())),
        ":" => Ok(Resp::Integer(length()?)),
        "$" => match usize::try_from(length()?) {
            Err(_) => Ok(Resp::Bulk(None)),
            Ok(size) => {
                let kept = size.min(limit);
                let mut bytes = vec![0; kept];
                reader.read_exact(&mut bytes).map_err(|e| format!("Redis stopped answering: {e}"))?;
                // The rest of the value, and the line break after it.
                let rest = u64::try_from(size - kept + 2).unwrap_or(u64::MAX);
                let skipped = std::io::copy(&mut reader.by_ref().take(rest), &mut std::io::sink()).map_err(|e| format!("Redis stopped answering: {e}"))?;
                if skipped < rest {
                    return Err("Redis stopped answering in the middle of a value.".into());
                }
                Ok(if kept < size { Resp::Cut(bytes) } else { Resp::Bulk(Some(bytes)) })
            }
        },
        "*" => match usize::try_from(length()?) {
            Err(_) => Ok(Resp::Array(None)),
            Ok(count) => (0..count).map(|_| read_resp(reader, limit)).collect::<Result<Vec<_>, _>>().map(|items| Resp::Array(Some(items))),
        },
        _ => Err(format!("Redis answered something Vixen can't read: {line}")),
    }
}

/// `command key rest…`, with the key as the bytes it is.
fn key_command<'a>(command: &'a str, key: &'a [u8], rest: &[&'a str]) -> Vec<&'a [u8]> {
    [command.as_bytes(), key].into_iter().chain(rest.iter().map(|arg| arg.as_bytes())).collect()
}

/// A connection to Redis on `port`, in database `db`.
struct Redis {
    reader: BufReader<TcpStream>,
}

impl Redis {
    fn connect(port: u16, db: Option<u32>) -> Result<Self, String> {
        let stream = connect(port, "Redis")?;
        let mut redis = Redis { reader: BufReader::new(stream) };
        if let Some(db) = db {
            redis.call(&["SELECT", &db.to_string()])?;
        }
        Ok(redis)
    }

    fn call(&mut self, args: &[&str]) -> Result<Resp, String> {
        self.send(args, usize::MAX)
    }

    /// Call `command` on `key`, whose name may hold any bytes, followed by `rest`.
    fn call_key(&mut self, command: &str, key: &[u8], rest: &[&str]) -> Result<Resp, String> {
        self.send(&key_command(command, key, rest), usize::MAX)
    }

    /// Call for some of a value's items, keeping the start of each; `cut` becomes true when one was longer.
    fn call_items(&mut self, command: &str, key: &[u8], rest: &[&str], cut: &mut bool) -> Result<Resp, String> {
        let reply = self.send(&key_command(command, key, rest), MAX_ITEM_TEXT)?;
        *cut |= reply.holds_cut();
        Ok(reply)
    }

    /// Send a command, keeping only the first `limit` bytes of each value in the reply.
    fn send(&mut self, args: &[impl AsRef<[u8]>], limit: usize) -> Result<Resp, String> {
        self.reader.get_mut().write_all(&resp_command(args)).map_err(|e| format!("Vixen couldn't reach Redis: {e}"))?;
        match read_resp(&mut self.reader, limit)? {
            Resp::Error(error) => Err(format!("Redis said: {error}")),
            reply => Ok(reply),
        }
    }
}

fn connect(port: u16, name: &str) -> Result<TcpStream, String> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&address, TIMEOUT).map_err(|e| format!("Vixen couldn't reach {name} on port {port}: {e}. Start it in Services first."))?;
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    Ok(stream)
}

/// The number of keys per database in `INFO keyspace`: `db3:keys=12,expires=0,avg_ttl=0`.
pub fn keyspace(info: &str) -> Vec<(u32, u64)> {
    info.lines()
        .filter_map(|line| {
            let (db, fields) = line.trim().split_once(':')?;
            let index = db.strip_prefix("db")?.parse().ok()?;
            let keys = fields.split(',').find_map(|field| field.strip_prefix("keys="))?.parse().ok()?;
            Some((index, keys))
        })
        .collect()
}

/// Rows of alternating names and values, as HGETALL and ZRANGE … WITHSCORES give them.
fn pairs(items: Vec<Resp>) -> Vec<Vec<String>> {
    items.chunks(2).map(|pair| pair.iter().map(Resp::text).collect()).collect()
}

fn redis_databases(port: u16) -> Result<Vec<RedisDatabase>, String> {
    let mut redis = Redis::connect(port, None)?;
    let count = redis.call(&["CONFIG", "GET", "databases"])?.items().get(1).map_or(16, Resp::integer);
    let counts = keyspace(&redis.call(&["INFO", "keyspace"])?.text());
    let count = u32::try_from(count).unwrap_or(16);
    Ok((0..count).map(|index| RedisDatabase { index, keys: counts.iter().find(|(db, _)| *db == index).map_or(0, |(_, keys)| *keys) }).collect())
}

fn redis_keys(port: u16, db: u32, pattern: &str) -> Result<RedisKeys, String> {
    let mut redis = Redis::connect(port, Some(db))?;
    let pattern = if pattern.trim().is_empty() { "*".to_string() } else { pattern.trim().to_string() };
    let mut names = Vec::new();
    let mut cursor = "0".to_string();
    // SCAN walks the keys without blocking the server, a batch at a time.
    loop {
        let mut reply = redis.call(&["SCAN", &cursor, "MATCH", &pattern, "COUNT", "500"])?.items();
        let batch = if reply.len() == 2 { reply.pop().map(Resp::items).unwrap_or_default() } else { Vec::new() };
        cursor = reply.first().map(Resp::text).unwrap_or_default();
        names.extend(batch.into_iter().filter_map(|name| match name {
            Resp::Bulk(Some(bytes)) => Some(bytes),
            _ => None,
        }));
        if cursor == "0" || cursor.is_empty() || names.len() > MAX_KEYS {
            break;
        }
    }
    names.sort();
    names.dedup();
    let more = names.len() > MAX_KEYS;
    names.truncate(MAX_KEYS);
    let keys = names
        .into_iter()
        .map(|bytes| {
            let kind = redis.call_key("TYPE", &bytes, &[])?.text();
            let ttl = redis.call_key("TTL", &bytes, &[])?.integer();
            Ok(RedisKey { name: String::from_utf8_lossy(&bytes).into_owned(), key: base64::engine::general_purpose::STANDARD.encode(&bytes), kind, ttl })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(RedisKeys { keys, more })
}

/// At least `wanted` items of a hash or set, or all it has, scanned with `command` (HSCAN or
/// SSCAN). One batch isn't enough: a big one can come back with few items, or none.
fn scan_value(redis: &mut Redis, command: &str, key: &[u8], wanted: usize, cut: &mut bool) -> Result<Vec<Resp>, String> {
    let count = MAX_ITEMS.to_string();
    let mut items = Vec::new();
    let mut cursor = "0".to_string();
    loop {
        let mut reply = redis.call_items(command, key, &[&cursor, "COUNT", &count], cut)?.items();
        let batch = if reply.len() == 2 { reply.pop().map(Resp::items).unwrap_or_default() } else { Vec::new() };
        cursor = reply.first().map(Resp::text).unwrap_or_default();
        items.extend(batch);
        if cursor == "0" || cursor.is_empty() || items.len() >= wanted {
            return Ok(items);
        }
    }
}

fn redis_value(port: u16, db: u32, key: &[u8]) -> Result<RedisValue, String> {
    let mut redis = Redis::connect(port, Some(db))?;
    let kind = redis.call_key("TYPE", key, &[])?.text();
    let ttl = redis.call_key("TTL", key, &[])?.integer();
    let last = (MAX_ITEMS - 1).to_string();
    let mut cut_item = false;
    let count = MAX_ITEMS.to_string();
    let length = |reply: Resp| u64::try_from(reply.integer()).unwrap_or(0);
    let (length, text, rows) = match kind.as_str() {
        "none" => return Err("That key is gone: it may have expired. Refresh the list.".into()),
        "string" => {
            // Only the start is fetched: a string can hold 512 MB.
            let length = length(redis.call_key("STRLEN", key, &[])?);
            let end = (MAX_TEXT - 1).to_string();
            let start = match redis.call_key("GETRANGE", key, &["0", &end])? {
                Resp::Bulk(Some(bytes)) | Resp::Cut(bytes) => bytes,
                _ => Vec::new(),
            };
            (length, Some(whole_characters(&start)), Vec::new())
        }
        "list" => {
            let length = length(redis.call_key("LLEN", key, &[])?);
            let items = redis.call_items("LRANGE", key, &["0", &last], &mut cut_item)?.items();
            (length, None, items.iter().enumerate().map(|(index, item)| vec![index.to_string(), item.text()]).collect())
        }
        "hash" => {
            let length = length(redis.call_key("HLEN", key, &[])?);
            let mut seen = std::collections::HashSet::new();
            let mut rows = pairs(scan_value(&mut redis, "HSCAN", key, 2 * MAX_ITEMS, &mut cut_item)?);
            // A scan may give a field twice.
            rows.retain(|row| seen.insert(row.first().cloned()));
            rows.truncate(MAX_ITEMS);
            (length, None, rows)
        }
        "set" => {
            let length = length(redis.call_key("SCARD", key, &[])?);
            let mut members: Vec<Vec<String>> = scan_value(&mut redis, "SSCAN", key, MAX_ITEMS, &mut cut_item)?.iter().map(|member| vec![member.text()]).collect();
            members.sort();
            members.dedup();
            members.truncate(MAX_ITEMS);
            (length, None, members)
        }
        "zset" => {
            let length = length(redis.call_key("ZCARD", key, &[])?);
            (length, None, pairs(redis.call_items("ZRANGE", key, &["0", &last, "WITHSCORES"], &mut cut_item)?.items()))
        }
        "stream" => {
            let length = length(redis.call_key("XLEN", key, &[])?);
            let entries = redis.call_items("XRANGE", key, &["-", "+", "COUNT", &count], &mut cut_item)?.items();
            let rows = entries
                .into_iter()
                .map(|entry| {
                    let mut parts = entry.items().into_iter();
                    let id = parts.next().map(|id| id.text()).unwrap_or_default();
                    let fields = pairs(parts.next().map(Resp::items).unwrap_or_default()).iter().map(|pair| pair.join("=")).collect::<Vec<_>>().join(" ");
                    vec![id, fields]
                })
                .collect();
            (length, None, rows)
        }
        other => return Err(format!("Vixen can't show a {other} value yet. Open Redis in TablePlus to see it.")),
    };
    let cut = match &text {
        Some(_) => length > u64::try_from(MAX_TEXT).unwrap_or(u64::MAX),
        None => u64::try_from(rows.len()).unwrap_or(u64::MAX) < length || cut_item,
    };
    Ok(RedisValue { kind, ttl, length, text, rows, cut })
}

// ---- MongoDB's protocol (OP_MSG with BSON) -----------------------------------------

/// Fields as a BSON document, in their order (a command's name has to come first): whole
/// numbers as 32-bit (64-bit when they don't fit), the rest as doubles.
pub fn bson_document(fields: &[(&str, &Value)]) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (name, value) in fields {
        let (kind, bytes): (u8, Vec<u8>) = match value {
            Value::Null => (0x0A, Vec::new()),
            Value::Bool(flag) => (0x08, vec![u8::from(*flag)]),
            Value::Number(number) => match (number.as_i64(), number.as_f64()) {
                (Some(whole), _) => i32::try_from(whole).map_or_else(|_| (0x12, whole.to_le_bytes().to_vec()), |small| (0x10, small.to_le_bytes().to_vec())),
                (None, Some(real)) => (0x01, real.to_le_bytes().to_vec()),
                _ => return Err("MongoDB can't take that number.".into()),
            },
            Value::String(text) => {
                let mut bytes = i32::try_from(text.len() + 1).map_err(|e| e.to_string())?.to_le_bytes().to_vec();
                bytes.extend_from_slice(text.as_bytes());
                bytes.push(0);
                (0x02, bytes)
            }
            Value::Object(fields) => (0x03, bson_document(&fields.iter().map(|(name, value)| (name.as_str(), value)).collect::<Vec<_>>())?),
            Value::Array(items) => {
                let keys: Vec<String> = (0..items.len()).map(|index| index.to_string()).collect();
                (0x04, bson_document(&keys.iter().map(String::as_str).zip(items).collect::<Vec<_>>())?)
            }
        };
        body.push(kind);
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(&bytes);
    }
    let mut document = i32::try_from(body.len() + 5).map_err(|e| e.to_string())?.to_le_bytes().to_vec();
    document.extend_from_slice(&body);
    document.push(0);
    Ok(document)
}

/// A document read from BSON with its fields in the order MongoDB keeps them, which
/// `serde_json`'s map would sort.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Value(Value),
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
}

impl Serialize for Node {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};
        match self {
            Node::Value(value) => value.serialize(serializer),
            Node::Object(fields) => {
                let mut map = serializer.serialize_map(Some(fields.len()))?;
                for (name, value) in fields {
                    map.serialize_entry(name, value)?;
                }
                map.end()
            }
            Node::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
        }
    }
}

impl Node {
    fn into_value(self) -> Value {
        match self {
            Node::Value(value) => value,
            Node::Object(fields) => Value::Object(fields.into_iter().map(|(name, value)| (name, value.into_value())).collect()),
            Node::Array(items) => Value::Array(items.into_iter().map(Node::into_value).collect()),
        }
    }
}

/// Reads BSON from a slice, as Extended JSON (relaxed): ids, dates and binary keep their kind.
struct Bson<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bson<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(count).filter(|end| *end <= self.bytes.len()).ok_or("MongoDB sent a document Vixen can't read.")?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| "MongoDB sent a document Vixen can't read.".to_string())
    }

    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    fn cstring(&mut self) -> Result<String, String> {
        let end = self.bytes[self.at..].iter().position(|byte| *byte == 0).ok_or("MongoDB sent a document Vixen can't read.")?;
        let text = String::from_utf8_lossy(self.take(end)?).into_owned();
        self.at += 1;
        Ok(text)
    }

    fn string(&mut self) -> Result<String, String> {
        let length = usize::try_from(self.i32()?).map_err(|_| "MongoDB sent a document Vixen can't read.")?;
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into_owned())
    }

    fn document(&mut self) -> Result<Vec<(String, Node)>, String> {
        let start = self.at;
        let length = usize::try_from(self.i32()?).map_err(|_| "MongoDB sent a document Vixen can't read.")?;
        let end = start.checked_add(length).filter(|end| *end <= self.bytes.len()).ok_or("MongoDB sent a document Vixen can't read.")?;
        let mut fields = Vec::new();
        while self.at + 1 < end {
            let kind = self.take(1)?[0];
            let name = self.cstring()?;
            fields.push((name, self.value(kind)?));
        }
        self.at = end;
        Ok(fields)
    }

    fn value(&mut self, kind: u8) -> Result<Node, String> {
        Ok(match kind {
            0x03 => Node::Object(self.document()?),
            0x04 => Node::Array(self.document()?.into_iter().map(|(_, value)| value).collect()),
            0x0F => {
                let _length = self.i32()?;
                let code = self.string()?;
                let scope = self.document()?;
                Node::Object(vec![("$code".into(), Node::Value(json!(code))), ("$scope".into(), Node::Object(scope))])
            }
            kind => Node::Value(self.scalar(kind)?),
        })
    }

    fn scalar(&mut self, kind: u8) -> Result<Value, String> {
        let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        Ok(match kind {
            0x01 => double(f64::from_le_bytes(self.array()?)),
            0x02 | 0x0D | 0x0E => json!(self.string()?),
            0x05 => {
                let length = usize::try_from(self.i32()?).map_err(|_| "MongoDB sent a document Vixen can't read.")?;
                let subtype = self.take(1)?[0];
                let data = self.take(length)?;
                json!({ "$binary": { "base64": base64::engine::general_purpose::STANDARD.encode(data), "subType": format!("{subtype:02x}") } })
            }
            0x06 => json!({ "$undefined": true }),
            0x07 => json!({ "$oid": hex(self.take(12)?) }),
            0x08 => json!(self.take(1)?[0] != 0),
            0x09 => {
                let millis = i64::from_le_bytes(self.array()?);
                jiff::Timestamp::from_millisecond(millis).map_or_else(|_| json!({ "$date": { "$numberLong": millis.to_string() } }), |at| json!({ "$date": at.to_string() }))
            }
            0x0A => Value::Null,
            0x0B => json!({ "$regularExpression": { "pattern": self.cstring()?, "options": self.cstring()? } }),
            0x10 => json!(self.i32()?),
            0x11 => {
                let increment = u32::from_le_bytes(self.array()?);
                let seconds = u32::from_le_bytes(self.array()?);
                json!({ "$timestamp": { "t": seconds, "i": increment } })
            }
            0x12 => json!(i64::from_le_bytes(self.array()?)),
            0x13 => json!({ "$numberDecimal": decimal128(u128::from_le_bytes(self.array()?)) }),
            0xFF => json!({ "$minKey": 1 }),
            0x7F => json!({ "$maxKey": 1 }),
            other => return Err(format!("MongoDB sent a kind of value Vixen can't read (0x{other:02x}).")),
        })
    }
}

/// A double as Extended JSON: JSON has no NaN or infinity, so those are spelled out.
fn double(number: f64) -> Value {
    if number.is_finite() {
        json!(number)
    } else if number.is_nan() {
        json!({ "$numberDouble": "NaN" })
    } else {
        json!({ "$numberDouble": if number > 0.0 { "Infinity" } else { "-Infinity" } })
    }
}

/// A BSON Decimal128 (IEEE 754 decimal, binary integer encoding) written as MongoDB writes it:
/// `1.50`, `-0.001`, `1.2E+40`, `NaN`, `Infinity`.
fn decimal128(bits: u128) -> String {
    const BIAS: i64 = 6176;
    let sign = if bits >> 127 == 1 { "-" } else { "" };
    match (bits >> 122) & 0x1F {
        0x1F => return "NaN".into(),
        0x1E => return format!("{sign}Infinity"),
        _ => {}
    }
    let (exponent, coefficient) = if (bits >> 125) & 0b11 == 0b11 {
        // This form can only hold coefficients too big to be valid, which count as zero.
        ((bits >> 111) & 0x3FFF, 0)
    } else {
        ((bits >> 113) & 0x3FFF, bits & ((1 << 113) - 1))
    };
    let coefficient = if coefficient >= 10u128.pow(34) { 0 } else { coefficient };
    let exponent = i64::try_from(exponent).unwrap_or(0) - BIAS;
    let digits = coefficient.to_string();
    let count = i64::try_from(digits.len()).unwrap_or(1);
    let adjusted = exponent + count - 1;
    if exponent <= 0 && adjusted >= -6 {
        // Plain notation, with the point where the exponent puts it.
        let after = usize::try_from(-exponent).unwrap_or(0);
        if after == 0 {
            format!("{sign}{digits}")
        } else if digits.len() > after {
            let (whole, fraction) = digits.split_at(digits.len() - after);
            format!("{sign}{whole}.{fraction}")
        } else {
            format!("{sign}0.{}{digits}", "0".repeat(after - digits.len()))
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        format!("{sign}{first}{point}E{}{adjusted}", if adjusted >= 0 { "+" } else { "" })
    }
}

/// Read one BSON document, its fields in order.
fn read_document(bytes: &[u8]) -> Result<Node, String> {
    Bson { bytes, at: 0 }.document().map(Node::Object)
}

/// Send one command to MongoDB on `port` in database `db` and read its reply, failing with
/// what MongoDB said when it isn't `ok`. The command's name comes first in `command`.
fn mongo(port: u16, db: &str, command: &[(&str, Value)]) -> Result<Node, String> {
    const OP_MSG: i32 = 2013;
    let database = json!(db);
    let document = bson_document(&command.iter().map(|(name, value)| (*name, value)).chain([("$db", &database)]).collect::<Vec<_>>())?;
    let length = i32::try_from(16 + 4 + 1 + document.len()).map_err(|e| e.to_string())?;
    let mut message = Vec::new();
    for field in [length, 1, 0, OP_MSG] {
        message.extend_from_slice(&field.to_le_bytes());
    }
    message.extend_from_slice(&0u32.to_le_bytes());
    message.push(0);
    message.extend_from_slice(&document);
    let mut stream = connect(port, "MongoDB")?;
    stream.write_all(&message).map_err(|e| format!("Vixen couldn't reach MongoDB: {e}"))?;
    let mut size = [0; 4];
    stream.read_exact(&mut size).map_err(|e| format!("MongoDB stopped answering: {e}"))?;
    let size = usize::try_from(i32::from_le_bytes(size)).map_err(|e| e.to_string())?;
    let mut reply = vec![0; size.saturating_sub(4)];
    stream.read_exact(&mut reply).map_err(|e| format!("MongoDB stopped answering: {e}"))?;
    // The header's other 12 bytes, the flags, then one section of kind 0: the reply.
    let body = reply.get(17..).ok_or("MongoDB sent an answer Vixen can't read.")?;
    let answer = read_document(body)?;
    let field = |name: &str| match &answer {
        Node::Object(fields) => fields.iter().find(|(field, _)| field == name).map(|(_, value)| value.clone().into_value()),
        _ => None,
    };
    if field("ok").as_ref().and_then(Value::as_f64) == Some(1.0) {
        Ok(answer)
    } else {
        Err(format!("MongoDB said: {}", field("errmsg").as_ref().and_then(Value::as_str).unwrap_or("something went wrong")))
    }
}

/// A field of a reply.
fn field<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    match node {
        Node::Object(fields) => fields.iter().find(|(field, _)| field == name).map(|(_, value)| value),
        _ => None,
    }
}

/// The documents of a cursor's first batch.
fn first_batch(answer: &Node) -> Vec<Node> {
    match field(answer, "cursor").and_then(|cursor| field(cursor, "firstBatch")) {
        Some(Node::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

/// A count or size MongoDB sent, as an int32, an int64 or a double.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "sizes as doubles are whole, positive and far below u64::MAX")]
fn whole(node: Option<&Node>) -> u64 {
    match node {
        Some(Node::Value(value)) => value.as_u64().or_else(|| value.as_f64().map(|real| real.max(0.0).round() as u64)).unwrap_or(0),
        _ => 0,
    }
}

fn text(node: Option<&Node>) -> Option<String> {
    match node {
        Some(Node::Value(Value::String(text))) => Some(text.clone()),
        _ => None,
    }
}

fn count(port: u16, db: &str, collection: &str) -> Result<u64, String> {
    Ok(whole(field(&mongo(port, db, &[("count", json!(collection))])?, "n")))
}

fn mongo_databases(port: u16) -> Result<Vec<MongoDatabase>, String> {
    let answer = mongo(port, "admin", &[("listDatabases", json!(1)), ("nameOnly", json!(false))])?;
    let listed = match field(&answer, "databases") {
        Some(Node::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    let mut databases: Vec<MongoDatabase> = listed
        .iter()
        .filter_map(|database| Some(MongoDatabase { name: text(field(database, "name"))?, size: whole(field(database, "sizeOnDisk")) }))
        .filter(|database| !MONGO_SYSTEM.contains(&database.name.as_str()))
        .collect();
    databases.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(databases)
}

fn mongo_collections(port: u16, db: &str) -> Result<Vec<MongoCollection>, String> {
    let answer = mongo(port, db, &[("listCollections", json!(1)), ("nameOnly", json!(true))])?;
    let mut names: Vec<String> = first_batch(&answer).iter().filter_map(|collection| text(field(collection, "name"))).collect();
    names.sort();
    names.into_iter().map(|name| Ok(MongoCollection { count: count(port, db, &name)?, name })).collect()
}

fn mongo_documents(port: u16, db: &str, collection: &str, skip: u64) -> Result<MongoDocuments, String> {
    let total = count(port, db, collection)?;
    // Sorted, so pages follow on from each other: the order a collection is stored in can change between them.
    let answer = mongo(port, db, &[("find", json!(collection)), ("sort", json!({ "_id": 1 })), ("skip", json!(skip)), ("limit", json!(PAGE)), ("batchSize", json!(PAGE))])?;
    let documents = first_batch(&answer).iter().map(|document| serde_json::to_string_pretty(document).unwrap_or_default()).collect();
    Ok(MongoDocuments { documents, total, skip })
}

// ---- The commands -------------------------------------------------------------------

impl ServiceManager {
    /// The port of the service `id`, which must be a `kind` and running.
    fn browsable(&self, id: &str, kind: &str) -> Result<u16, String> {
        let instance = self.instance(id)?;
        if instance.kind() != kind {
            return Err(format!("{} can't be browsed that way.", instance.name()));
        }
        if self.status(&instance) != Status::Running {
            return Err(format!("Start {} first, then browse it.", instance.name()));
        }
        Ok(self.service_config(&instance).port)
    }

    async fn blocking<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        tokio::task::spawn_blocking(job).await.map_err(|e| e.to_string())?
    }

    pub async fn redis_databases(&self, id: &str) -> Result<Vec<RedisDatabase>, String> {
        let port = self.browsable(id, "redis")?;
        Self::blocking(move || redis_databases(port)).await
    }

    pub async fn redis_keys(&self, id: &str, db: u32, pattern: String) -> Result<RedisKeys, String> {
        let port = self.browsable(id, "redis")?;
        Self::blocking(move || redis_keys(port, db, &pattern)).await
    }

    /// The value of the key whose bytes are `key`, in base64 as the key list gives them.
    pub async fn redis_value(&self, id: &str, db: u32, key: String) -> Result<RedisValue, String> {
        let port = self.browsable(id, "redis")?;
        let key = base64::engine::general_purpose::STANDARD.decode(key).map_err(|_| "Vixen doesn't know that key. Refresh the list.".to_string())?;
        Self::blocking(move || redis_value(port, db, &key)).await
    }

    pub async fn mongo_databases(&self, id: &str) -> Result<Vec<MongoDatabase>, String> {
        let port = self.browsable(id, "mongodb")?;
        Self::blocking(move || mongo_databases(port)).await
    }

    pub async fn mongo_collections(&self, id: &str, db: String) -> Result<Vec<MongoCollection>, String> {
        let port = self.browsable(id, "mongodb")?;
        Self::blocking(move || mongo_collections(port, &db)).await
    }

    pub async fn mongo_documents(&self, id: &str, db: String, collection: String, skip: u64) -> Result<MongoDocuments, String> {
        let port = self.browsable(id, "mongodb")?;
        Self::blocking(move || mongo_documents(port, &db, &collection, skip)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }

    /// One BSON document as JSON.
    fn read_bson(bytes: &[u8]) -> Result<Map<String, Value>, String> {
        Ok(object(read_document(bytes)?.into_value()))
    }

    #[test]
    fn redis_replies_are_read_as_it_sends_them() {
        let mut reply: &[u8] = b"*3\r\n$5\r\nhello\r\n:42\r\n*2\r\n+OK\r\n$-1\r\n";
        let read = read_resp(&mut reply, usize::MAX).unwrap();
        assert_eq!(read, Resp::Array(Some(vec![Resp::Bulk(Some(b"hello".to_vec())), Resp::Integer(42), Resp::Array(Some(vec![Resp::Simple("OK".into()), Resp::Bulk(None)]))])));
        let mut error: &[u8] = b"-WRONGTYPE Operation against a key\r\n";
        assert_eq!(read_resp(&mut error, usize::MAX).unwrap(), Resp::Error("WRONGTYPE Operation against a key".into()));
        let mut binary: &[u8] = b"$4\r\na\r\nb\r\n";
        assert_eq!(read_resp(&mut binary, usize::MAX).unwrap().text(), "a\r\nb", "a value with line breaks in it is read by its length");
        let mut cut: &[u8] = b"$10\r\nabc";
        assert!(read_resp(&mut cut, usize::MAX).is_err());
        assert_eq!(resp_command(&["GET", "a b"]), b"*2\r\n$3\r\nGET\r\n$3\r\na b\r\n", "a key with a space stays one argument");
        assert_eq!(key_command("TYPE", b"key\xe9", &[]), [b"TYPE".as_slice(), b"key\xe9"], "a key that isn't UTF-8 goes as its bytes");
        assert_eq!(resp_command(&key_command("TTL", b"\xff", &[])), b"*2\r\n$3\r\nTTL\r\n$1\r\n\xff\r\n");
    }

    #[test]
    fn a_long_value_is_read_only_as_far_as_it_is_shown_and_the_next_reply_still_reads() {
        let mut replies: &[u8] = b"*2\r\n$10\r\n0123456789\r\n$2\r\nok\r\n+NEXT\r\n";
        let read = read_resp(&mut replies, 4).unwrap();
        assert!(read.holds_cut());
        assert_eq!(read, Resp::Array(Some(vec![Resp::Cut(b"0123".to_vec()), Resp::Bulk(Some(b"ok".to_vec()))])));
        assert_eq!(read.text(), "0123… ok");
        assert_eq!(read_resp(&mut replies, usize::MAX).unwrap(), Resp::Simple("NEXT".into()));
        let mut short: &[u8] = b"$10\r\n0123";
        assert!(read_resp(&mut short, 4).is_err(), "a reply that ends early fails");
    }

    #[test]
    fn text_cut_in_the_middle_of_a_character_drops_that_character() {
        assert_eq!(whole_characters("touché".as_bytes()), "touché");
        assert_eq!(whole_characters(&"touché".as_bytes()[..6]), "touch");
        assert_eq!(whole_characters(b"a\xffb"), "a\u{fffd}b", "bytes that aren't UTF-8 in the middle are shown replaced");
    }

    #[test]
    fn the_keyspace_says_how_many_keys_each_database_holds() {
        let info = "# Keyspace\r\ndb0:keys=12,expires=1,avg_ttl=0\r\ndb3:keys=4,expires=0,avg_ttl=0\r\n";
        assert_eq!(keyspace(info), [(0, 12), (3, 4)]);
    }

    #[test]
    fn bson_goes_out_and_comes_back_as_the_same_json() {
        let document =
            object(json!({ "find": "orders", "limit": 50, "big": 5_000_000_000_i64, "price": 9.5, "paid": true, "note": null, "tags": ["a", "b"], "filter": { "shop": "x" } }));
        let bytes = bson_document(&document.iter().map(|(name, value)| (name.as_str(), value)).collect::<Vec<_>>()).unwrap();
        assert_eq!(read_bson(&bytes).unwrap(), document);
    }

    #[test]
    fn ids_dates_and_binary_read_as_extended_json() {
        let mut body = Vec::new();
        body.push(0x07);
        body.extend_from_slice(b"_id\0");
        body.extend_from_slice(&[0x65, 0x7f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2a]);
        body.push(0x09);
        body.extend_from_slice(b"at\0");
        body.extend_from_slice(&1_766_000_000_000_i64.to_le_bytes());
        body.push(0x05);
        body.extend_from_slice(b"blob\0");
        body.extend_from_slice(&2_i32.to_le_bytes());
        body.push(0);
        body.extend_from_slice(b"hi");
        let mut document = i32::try_from(body.len() + 5).unwrap().to_le_bytes().to_vec();
        document.extend_from_slice(&body);
        document.push(0);

        let read = Value::Object(read_bson(&document).unwrap());
        assert_eq!(read["_id"], json!({ "$oid": "657f0000000000000000002a" }));
        assert_eq!(read["at"], json!({ "$date": "2025-12-17T19:33:20Z" }));
        assert_eq!(read["blob"], json!({ "$binary": { "base64": "aGk=", "subType": "00" } }));
        assert!(read_bson(&document[..document.len() - 4]).is_err(), "a cut document fails instead of reading past its end");
    }

    #[test]
    fn decimals_and_numbers_json_has_no_room_for_read_as_mongodb_writes_them() {
        // The exponent sits above the 113 bits of the coefficient, biased by 6176.
        let decimal = |negative: bool, exponent: i64, coefficient: u128| {
            let biased = u128::try_from(exponent + 6176).unwrap();
            decimal128((u128::from(negative) << 127) | (biased << 113) | coefficient)
        };
        assert_eq!(decimal(false, 0, 1), "1");
        assert_eq!(decimal(false, -2, 150), "1.50");
        assert_eq!(decimal(true, -3, 1), "-0.001");
        assert_eq!(decimal(false, -9, 12), "1.2E-8");
        assert_eq!(decimal(false, 39, 12), "1.2E+40");
        assert_eq!(decimal(false, 3, 1), "1E+3");
        assert_eq!(decimal(false, 0, 0), "0");
        assert_eq!(decimal128(0x7C << 120), "NaN");
        assert_eq!(decimal128((0xF8 << 120) | (1 << 127)), "-Infinity");
        assert_eq!(double(f64::NAN), json!({ "$numberDouble": "NaN" }));
        assert_eq!(double(f64::NEG_INFINITY), json!({ "$numberDouble": "-Infinity" }));
        assert_eq!(double(2.5), json!(2.5));
    }

    #[test]
    fn a_document_keeps_its_fields_in_the_order_mongodb_sent_them() {
        let (zebra, apple, nested) = (json!(1), json!("a"), json!({ "y": 2, "b": 3 }));
        let bytes = bson_document(&[("zebra", &zebra), ("apple", &apple), ("nested", &nested)]).unwrap();
        let text = serde_json::to_string(&read_document(&bytes).unwrap()).unwrap();
        assert!(text.starts_with(r#"{"zebra":1,"apple":"a","nested":{"#), "{text}");
        let command = bson_document(&[("count", &json!("orders")), ("$db", &json!("shop"))]).unwrap();
        assert_eq!(&command[5..11], b"count\0", "a command's name goes first, as MongoDB needs");
    }
}
