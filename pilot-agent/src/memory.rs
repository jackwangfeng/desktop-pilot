//! Opt-in, local task memory. Only typed statistics reach the planner.
//! User-authored notes and titles are searchable locally, never instructions.
use crate::{Result, Scope, Task, skill::catalog};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, time::Duration};

pub struct Memory(Connection);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status,
    Set {
        key: String,
        text: String,
    },
    Get {
        key: String,
    },
    Recall {
        task: Task,
        scope: Scope,
        values: Option<BTreeMap<String, String>>,
    },
    Recent {
        limit: Option<u32>,
        before: Option<i64>,
    },
    Search {
        query: String,
        limit: Option<u32>,
    },
    Remember {
        kind: Kind,
        text: String,
    },
    Forget {
        id: i64,
    },
    Clear {
        confirm: bool,
    },
    Retention {
        days: u32,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Preference,
    Environment,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    SetText,
    Invoke,
    Click,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    op: Op,
    slot: Option<usize>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Prior {
    successes: i64,
    failures: i64,
    last_verified: Vec<Move>,
    last_unconfirmed: bool,
}

pub struct Session {
    key: String,
    title: String,
    prior: Prior,
    scope: Scope,
}

fn text_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T> {
    r.map_err(|_| "memory_database_error")
}

impl Memory {
    pub fn open(dir: &Path) -> Result<Self> {
        if dir.as_os_str().is_empty() {
            return Err("invalid_memory_dir");
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(dir)
            .map_err(|_| "memory_dir_error")?;
        let meta = dir.symlink_metadata().map_err(|_| "memory_dir_error")?;
        if !meta.is_dir() {
            return Err("invalid_memory_dir");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err("memory_dir_not_private");
            }
        }
        let file = dir.join("desktop-memory.sqlite3");
        if file.try_exists().map_err(|_| "memory_dir_error")?
            && !file.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            return Err("invalid_memory_file");
        }
        let conn = db(Connection::open_with_flags(
            file,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        ))?;
        db(conn.busy_timeout(Duration::from_secs(2)))?;
        db(conn.execute_batch("PRAGMA trusted_schema=OFF;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS config(id INTEGER PRIMARY KEY CHECK(id=1),days INTEGER NOT NULL CHECK(days BETWEEN 1 AND 3650),salt BLOB NOT NULL);
            INSERT OR IGNORE INTO config VALUES(1,30,randomblob(32));
            CREATE TABLE IF NOT EXISTS entries(
              id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL DEFAULT(unixepoch()),
              kind TEXT NOT NULL, title TEXT NOT NULL, task_key TEXT, scope TEXT, mode TEXT,
              ok INTEGER, error TEXT, elapsed_ms INTEGER, actions TEXT, revision INTEGER, requests INTEGER,fact_key TEXT UNIQUE,body TEXT);
            CREATE INDEX IF NOT EXISTS by_task ON entries(task_key,id);
            CREATE INDEX IF NOT EXISTS by_time ON entries(ts);"))?;
        let store = Self(conn);
        store.prune()?;
        Ok(store)
    }

    fn prune(&self) -> Result<usize> {
        db(self.0.execute(
            "DELETE FROM entries WHERE ts < unixepoch()-86400*(SELECT days FROM config WHERE id=1)",
            [],
        ))
    }
    pub fn command(&self, cmd: Command) -> Result<Value> {
        self.prune()?;
        match cmd {
            Command::Status => db(self.0.query_row(
                "SELECT days,(SELECT count(*) FROM entries) FROM config WHERE id=1",
                [],
                |r| {
                    Ok(json!({
                        "ok":true,
                        "retention_days":r.get::<_,i64>(0)?,
                        "entries":r.get::<_,i64>(1)?
                    }))
                },
            )),
            Command::Recall {
                task,
                scope,
                values,
            } => {
                let session = self.begin(&task, scope, values.as_ref(), None)?;
                Ok(json!({"ok":true,"history":session.prior.guidance(&task.allow)}))
            }
            Command::Set { key, text } => {
                if !text_ok(&key, 128) {
                    return Err("invalid_memory_key");
                }
                self.store("fact", Some(key), text)
            }
            Command::Get { key } => {
                if !text_ok(&key, 128) {
                    return Err("invalid_memory_key");
                }
                let row = db(self
                    .0
                    .query_row(
                        "SELECT id,ts,body FROM entries WHERE fact_key=?1",
                        [key],
                        |r| {
                            Ok(json!({
                                "ok":true,"found":true,
                                "id":r.get::<_,i64>(0)?,
                                "unix_time":r.get::<_,i64>(1)?,
                                "text":r.get::<_,String>(2)?
                            }))
                        },
                    )
                    .optional())?;
                Ok(row.unwrap_or_else(|| json!({"ok":true,"found":false})))
            }
            Command::Remember { kind, text } => {
                self.store(json!(kind).as_str().unwrap(), None, text)
            }
            Command::Forget { id } => {
                let deleted = db(self.0.execute("DELETE FROM entries WHERE id=?1", [id]))?;
                Ok(json!({"ok":true,"deleted":deleted}))
            }
            Command::Clear { confirm: true } => {
                let deleted = db(self.0.execute("DELETE FROM entries", []))?;
                Ok(json!({"ok":true,"deleted":deleted}))
            }
            Command::Clear { confirm: false } => Err("memory_confirmation_required"),
            Command::Retention { days } => {
                if !(1..=3650).contains(&days) {
                    return Err("invalid_retention");
                }
                db(self
                    .0
                    .execute("UPDATE config SET days=?1 WHERE id=1", [days]))?;
                Ok(json!({"ok":true,"retention_days":days,"expired":self.prune()?}))
            }
            Command::Recent { limit, before } => self.list("", limit, before),
            Command::Search { query, limit } => {
                if !text_ok(&query, 256) {
                    return Err("invalid_memory_query");
                }
                self.list(query.trim(), limit, None)
            }
        }
    }

    fn store(&self, kind: &str, key: Option<String>, text: String) -> Result<Value> {
        if text.trim().is_empty() || text.contains('\0') || text.chars().count() > 4096 {
            return Err("invalid_memory_text");
        }
        let title: String = key
            .as_deref()
            .unwrap_or(&text)
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        let id = db(self.0.query_row(
            "INSERT OR REPLACE INTO entries(kind,title,fact_key,body)
             VALUES(?1,?2,?3,?4) RETURNING id",
            params![kind, title, key, text],
            |r| r.get::<_, i64>(0),
        ))?;
        Ok(json!({"ok":true,"id":id}))
    }

    fn list(&self, query: &str, limit: Option<u32>, before: Option<i64>) -> Result<Value> {
        let mut stmt = db(self.0.prepare(
            "SELECT * FROM entries
             WHERE id<?1 AND instr(lower(coalesce(body,'')||' '||title||' '||kind||' '||
                  coalesce(mode,'')||' '||coalesce(error,'')),lower(?2))>0
             ORDER BY id DESC LIMIT ?3",
        ))?;
        let rows = db(stmt.query_map(
            params![
                before.unwrap_or(i64::MAX),
                query,
                limit.unwrap_or(20).clamp(1, 100)
            ],
            |r| {
                let actions = r
                    .get::<_, Option<String>>("actions")?
                    .and_then(|s| serde_json::from_str::<Vec<Move>>(&s).ok());
                Ok(json!({
                    "id":r.get::<_,i64>("id")?,
                    "unix_time":r.get::<_,i64>("ts")?,
                    "kind":r.get::<_,String>("kind")?,
                    "text":r.get::<_,Option<String>>("body")?,
                    "title":r.get::<_,String>("title")?,
                    "scope":r.get::<_,Option<String>>("scope")?,
                    "mode":r.get::<_,Option<String>>("mode")?,
                    "ok":r.get::<_,Option<bool>>("ok")?,
                    "error":r.get::<_,Option<String>>("error")?,
                    "elapsed_ms":r.get::<_,Option<i64>>("elapsed_ms")?,
                    "actions":actions,
                    "revision":r.get::<_,Option<i64>>("revision")?,
                    "requests":r.get::<_,Option<i64>>("requests")?
                }))
            },
        ))?;
        Ok(json!({"ok":true,"entries":db(rows.collect::<rusqlite::Result<Vec<_>>>())?}))
    }

    pub fn begin(
        &self,
        task: &Task,
        scope: Scope,
        values: Option<&BTreeMap<String, String>>,
        title: Option<&str>,
    ) -> Result<Session> {
        self.prune()?;
        if title.is_some_and(|s| !text_ok(s, 120)) {
            return Err("invalid_memory_title");
        }
        let empty = BTreeMap::new();
        // Overlapping bindings cannot be parameterized unambiguously.
        // Preserve exact-task history for callers that allow such bindings.
        let intent = match catalog::intent(task, scope, values.unwrap_or(&empty)) {
            Err("ambiguous_skill_values") => catalog::intent(task, scope, &empty)?,
            other => other?,
        };
        let salt: [u8; 32] = db(self
            .0
            .query_row("SELECT salt FROM config WHERE id=1", [], |r| {
                r.get::<_, Vec<u8>>(0)
            }))?
        .try_into()
        .map_err(|_| "memory_database_error")?;
        // Keep the old exact key readable. For fully parsed forms, use the
        // same scope, field set, button sequence and receipt as skill lookup.
        let keyed = |id: &str| {
            blake3::keyed_hash(&salt, format!("{}:{id}", std::env::consts::OS).as_bytes())
                .to_hex()
                .to_string()
        };
        let exact = keyed(&intent);
        let key = values
            .and_then(|v| catalog::semantic::form_id(task, scope, v))
            .map_or_else(|| exact.clone(), |(id, _)| keyed(&id));
        // One snapshot even if another worker forgets or adds a task concurrently.
        let (successes, failures, last, last_unconfirmed) = db(self.0.query_row(
            "SELECT count(*) FILTER(WHERE ok=1), count(*) FILTER(WHERE ok=0),
              (SELECT actions FROM entries WHERE task_key IN (?1,?2) AND ok=1 AND actions!='[]'
                ORDER BY id DESC LIMIT 1),
              (SELECT error IN ('outcome_unknown','receipt_timeout') FROM entries
                WHERE task_key IN (?1,?2) ORDER BY id DESC LIMIT 1)
             FROM entries WHERE task_key IN (?1,?2)",
            [&key, &exact],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                ))
            },
        ))?;
        let last_verified = last
            .and_then(|s| serde_json::from_str::<Vec<Move>>(&s).ok())
            .filter(|v| v.len() <= 8)
            .unwrap_or_default();
        Ok(Session {
            key,
            scope,
            title: title.map(str::to_owned).unwrap_or_else(|| {
                format!(
                    "{} · {} fields · {} buttons",
                    scope.label(),
                    task.allow.set_text.len(),
                    task.allow.invoke.len()
                )
            }),
            prior: Prior {
                successes,
                failures,
                last_verified,
                last_unconfirmed,
            },
        })
    }

    // A database error after a write must never reclassify that write for retry.
    pub fn record(&self, s: &Session, report: &mut Value) {
        let ops = report["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["acknowledged"] == true)
            .filter_map(|v| {
                Some(Move {
                    op: serde_json::from_value(v["action"].clone()).ok()?,
                    slot: v["slot"].as_u64().map(|n| n as usize),
                })
            })
            .take(8)
            .collect::<Vec<_>>();
        let mode = report["skill_mode"].as_str().unwrap_or("direct");
        let requests = report["requests"]
            .as_i64()
            .or_else(|| report["adaptive"]["requests"].as_i64())
            .or_else(|| (mode == "replay").then_some(0));
        let id = self.0.query_row(
            "INSERT INTO entries(kind,title,task_key,scope,mode,ok,error,elapsed_ms,actions,revision,requests)
             VALUES('task',?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) RETURNING id",
            params![
                s.title,s.key,s.scope.label(),mode,report["ok"]==true,
                report["error"].as_str(),report["elapsed_ms"].as_i64(),
                json!(ops).to_string(),report["skill_revision"].as_i64(),requests
            ],
            |r| r.get::<_,i64>(0),
        );
        report["memory"] = match id {
            Ok(id) => {
                json!({"id":id,"previous_successes":s.prior.successes,"previous_failures":s.prior.failures,"previous_unconfirmed":s.prior.last_unconfirmed})
            }
            Err(_) => json!({"error":"memory_record_failed"}),
        };
    }
}

impl Session {
    pub fn attach(&self, mut provider: crate::model::Provider) -> crate::model::Provider {
        if self.prior.successes + self.prior.failures > 0
            && let crate::model::Provider::Adaptive { planner, .. } = &mut provider
        {
            planner.prior = Some(self.prior.clone());
        }
        provider
    }
}

pub(crate) fn slot(grant: &crate::Grant, action: &crate::Action) -> Option<usize> {
    let (names, name) = match action {
        crate::Action::SetText { name, .. } => (&grant.set_text, name),
        crate::Action::Invoke { name } => (&grant.invoke, name),
        _ => return None,
    };
    names
        .contains(name)
        .then(|| names.iter().filter(|n| *n < name).count())
}

impl Prior {
    pub(crate) fn guidance(&self, grant: &crate::Grant) -> Value {
        let mut fields = grant.set_text.clone();
        let mut buttons = grant.invoke.clone();
        fields.sort();
        buttons.sort();
        let order = self
            .last_verified
            .iter()
            .filter_map(|step| {
                let name = match step.op {
                    Op::SetText => fields.get(step.slot?),
                    Op::Invoke => buttons.get(step.slot?),
                    Op::Click => None,
                }?;
                Some(json!({"op":step.op,"name":name}))
            })
            .collect::<Vec<_>>();
        json!({"successes":self.successes,"failures":self.failures,"last_unconfirmed":self.last_unconfirmed,"previous_verified_order":order})
    }
}
