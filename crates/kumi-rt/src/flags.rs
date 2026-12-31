//! Feature flags a script asks about without a query: `cx.flags.on("new-checkout")`.
//!
//! The flags are rows of a table of the app (a script names it: `flags = "feature_flags"`
//! under `[effects]`): a name, who it is for (`all`, a `user`, a `team`), and whether it is
//! on. A server keeps the table in memory. It reads it at start and again whenever it
//! changed, which it learns the way live pages learn of a change: on SQLite from the commit
//! of the connection that wrote, on PostgreSQL from the database's notification, which
//! reaches every server on the database a moment after the commit. Asking is then a look
//! into a map, and a script that asks five flags pays for none of them.
//!
//! Outside a server (a test, the property test) nothing is kept: each call reads the table
//! through its own connection before it begins, so an example's seed decides its flags.
//!
//! What a flag is for a caller: the row for them (`user`, then `team`) when there is one,
//! otherwise the row for `all`, otherwise off. A flag nobody made is off.
use crate::db::{Conn, DbError, Val};
use crate::server::Shared;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

/// One flag: for everyone, and for the users and teams that have a row of their own.
#[derive(Debug, Default, Clone, PartialEq)]
struct Flag {
    all: bool,
    users: HashMap<i64, bool>,
    teams: HashMap<i64, bool>,
}

/// The flags as one call sees them: the table as it was when the call began (in a test) or
/// when the server last read it.
#[derive(Debug, Default, Clone)]
pub struct Flags(Arc<HashMap<String, Flag>>);

impl Flags {
    /// Whether the flag is on for everyone.
    pub fn on(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(|f| f.all)
    }
    /// Whether the flag is on for this user: their own row when there is one, otherwise
    /// what holds for everyone.
    pub fn on_for_user(&self, name: &str, user_id: i64) -> bool {
        self.0.get(name).is_some_and(|f| f.users.get(&user_id).copied().unwrap_or(f.all))
    }
    /// Whether the flag is on for this team: its own row when there is one, otherwise what
    /// holds for everyone.
    pub fn on_for_team(&self, name: &str, team_id: i64) -> bool {
        self.0.get(name).is_some_and(|f| f.teams.get(&team_id).copied().unwrap_or(f.all))
    }
    /// From rows of `(name, scope, subject_id, enabled)`. A scope that is none of the three
    /// is passed over.
    pub fn from_rows(rows: &[Vec<Val>]) -> Flags {
        let mut flags: HashMap<String, Flag> = HashMap::new();
        for row in rows {
            let (Some(Val::Text(name)), Some(Val::Text(scope)), Some(Val::Int(subject)), Some(Val::Int(enabled))) =
                (row.first(), row.get(1), row.get(2), row.get(3))
            else {
                continue;
            };
            let flag = flags.entry(name.clone()).or_default();
            match scope.as_str() {
                "all" => flag.all = *enabled != 0,
                "user" => {
                    flag.users.insert(*subject, *enabled != 0);
                }
                "team" => {
                    flag.teams.insert(*subject, *enabled != 0);
                }
                _ => {}
            }
        }
        Flags(Arc::new(flags))
    }
}

/// The columns a flags table has, in the order they are read.
pub const COLUMNS: [&str; 4] = ["name", "scope", "subject_id", "enabled"];

/// Read the whole table.
pub fn read(conn: &mut dyn Conn, table: &str) -> Result<Flags, DbError> {
    conn.query(&format!("SELECT name, scope, subject_id, enabled FROM {table}"), &[]).map(|rows| Flags::from_rows(&rows))
}

/// How a server reads its table again: kept with the table, so that only an app that declares
/// one refers to that code.
type ReadAgain = fn(&Shared) -> bool;

/// The table a server of this app keeps, what it last read of it, and how it reads it again.
static KEPT: OnceLock<(&'static str, RwLock<Flags>, ReadAgain)> = OnceLock::new();

/// Called by a generated `main` before the server starts, for an app whose scripts ask flags.
pub fn declare(table: &'static str) {
    let _ = KEPT.set((table, RwLock::new(Flags::default()), Shared::read_flags));
}

/// The table a server of this app keeps in memory, when it keeps one.
pub fn kept() -> Option<&'static str> {
    KEPT.get().map(|(table, _, _)| *table)
}

/// Read the kept table again on a connection of the server's (`Shared::read_flags`).
pub(crate) fn read_again(s: &Shared) -> bool {
    KEPT.get().is_none_or(|(_, _, read)| read(s))
}

/// Read the kept table again (at start, and when it changed). `false` when it could not be
/// read: what is in memory stays, and the next change reads it again.
pub fn refresh(conn: &mut dyn Conn) -> bool {
    let Some((table, held, _)) = KEPT.get() else { return true };
    match read(conn, table) {
        Ok(flags) => {
            *held.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = flags;
            true
        }
        Err(_) => false,
    }
}

/// The flags for one call. In a server: what is in memory, one clone of a pointer. Anywhere
/// else: the table, read through the call's connection before the call begins; a table
/// that cannot be read has no flag on.
pub fn load(conn: &mut dyn Conn, table: &str) -> Flags {
    match KEPT.get() {
        Some((_, held, _)) => held.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone(),
        None => read(conn, table).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, scope: &str, subject: i64, enabled: i64) -> Vec<Val> {
        vec![Val::Text(name.into()), Val::Text(scope.into()), Val::Int(subject), Val::Int(enabled)]
    }

    #[test]
    fn a_row_of_ones_own_wins_over_the_one_for_everyone_and_nothing_is_off() {
        let flags = Flags::from_rows(&[
            row("checkout", "all", 0, 1),
            row("checkout", "user", 7, 0),
            row("beta", "all", 0, 0),
            row("beta", "user", 7, 1),
            row("beta", "team", 3, 1),
            row("odd", "planet", 1, 1),
            vec![Val::Text("short".into())],
        ]);
        assert!(flags.on("checkout") && !flags.on("beta") && !flags.on("nobody made this") && !flags.on("odd"));
        // On for everyone, off for user 7.
        assert!(flags.on_for_user("checkout", 8) && !flags.on_for_user("checkout", 7));
        // Off for everyone, on for user 7 and for team 3; a user's row says nothing about a team of that number.
        assert!(flags.on_for_user("beta", 7) && !flags.on_for_user("beta", 3) && flags.on_for_team("beta", 3) && !flags.on_for_team("beta", 7));
        assert!(!flags.on_for_user("nobody made this", 7) && !flags.on_for_team("nobody made this", 3));
    }
}
