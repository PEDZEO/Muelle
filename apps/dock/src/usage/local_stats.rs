//! Aggregate local OpenCode activity in the short-lived usage worker.
//! The query returns only three numbers; never return prompt or response text.
use chrono::{Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CString, c_char, c_void},
    path::Path,
    ptr,
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    pub tokens: i64,
    pub steps: i64,
    retry: i64,
}
impl Totals {
    pub fn compact(&self) -> String {
        match self.tokens {
            n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
            n if n >= 1000 => format!("{:.1}k", n as f64 / 1e3),
            n => n.to_string(),
        }
    }
    pub fn remaining(&self) -> Option<i64> {
        let left = self.retry.saturating_sub(Utc::now().timestamp_millis());
        (left > 0).then(|| (left - 1) / 60000 + 1)
    }
}
#[link(name = "winsqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        file: *const c_char,
        db: *mut *mut c_void,
        flags: i32,
        vfs: *const c_char,
    ) -> i32;
    fn sqlite3_close(db: *mut c_void) -> i32;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        len: i32,
        stmt: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> i32;
    fn sqlite3_step(stmt: *mut c_void) -> i32;
    fn sqlite3_column_int64(stmt: *mut c_void, col: i32) -> i64;
    fn sqlite3_finalize(stmt: *mut c_void) -> i32;
}

pub(super) fn today(path: &Path) -> Option<Totals> {
    let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0)?;
    let start = Local
        .from_local_datetime(&midnight)
        .earliest()?
        .timestamp_millis();
    read(path, start)
}

fn read(path: &Path, start: i64) -> Option<Totals> {
    let file = CString::new(path.to_str()?).ok()?;
    let mut db = ptr::null_mut();
    // SAFETY: NUL-terminated UTF-8, SQLITE_OPEN_READONLY, default VFS. A failed
    // open can also allocate a database handle; close it in either case.
    let rc = unsafe { sqlite3_open_v2(file.as_ptr(), &mut db, 1, ptr::null()) };
    if db.is_null() {
        return None;
    }
    let mut result = None;
    if rc == 0 {
        for (table, role) in [
            ("session_message", "type='assistant'"),
            ("message", "json_extract(data,'$.role')='assistant'"),
        ] {
            let sql=format!("SELECT sum(coalesce(json_extract(data,'$.tokens.total'),
              coalesce(json_extract(data,'$.tokens.input'),0)+coalesce(json_extract(data,'$.tokens.output'),0)+
              coalesce(json_extract(data,'$.tokens.reasoning'),0)+coalesce(json_extract(data,'$.tokens.cache.read'),0)+
              coalesce(json_extract(data,'$.tokens.cache.write'),0))),
              count(json_extract(data,'$.tokens')),
              max(time_updated+coalesce(json_extract(data,'$.error.data.retryAfterMs'),json_extract(data,'$.error.retryAfterMs')))
              FROM {table} WHERE time_created>={start} AND {role}");
            let Ok(query) = CString::new(sql) else { break };
            let mut stmt = ptr::null_mut();
            // SAFETY: Single constant SELECT with an integer date. The three
            // columns are read only after SQLITE_ROW, before finalizing.
            unsafe {
                if sqlite3_prepare_v2(db, query.as_ptr(), -1, &mut stmt, ptr::null_mut()) != 0 {
                    continue;
                }
                if sqlite3_step(stmt) == 100 {
                    result = Some(Totals {
                        tokens: sqlite3_column_int64(stmt, 0),
                        steps: sqlite3_column_int64(stmt, 1),
                        retry: sqlite3_column_int64(stmt, 2),
                    });
                }
                sqlite3_finalize(stmt);
            }
            break;
        }
    }
    // SAFETY: All prepared statements have been finalized.
    unsafe {
        sqlite3_close(db);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_totals_keep_counts_out_of_percentages() {
        let stats = Totals {
            tokens: 74_600_000,
            steps: 699,
            retry: 0,
        };
        assert_eq!(stats.compact(), "74.6M");
        assert_eq!(stats.remaining(), None);
    }
    #[test]
    #[ignore = "Uses a disposable fixture supplied by the test runner"]
    fn read_stats_fixture() -> anyhow::Result<()> {
        let file = std::env::var("MUELLE_STATS_TEST")?;
        let totals = read(Path::new(&file), 1000);
        assert_eq!(
            totals.map(|t| (t.tokens, t.steps, t.retry)),
            Some((51, 2, 62000))
        );
        Ok(())
    }
}
