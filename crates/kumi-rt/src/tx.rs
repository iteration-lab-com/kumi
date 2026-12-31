//! A script's transaction when it opens late: at the script's first query instead of before
//! the body runs. Generated code uses this for scripts that may do slow work that needs no
//! database (hashing a password, a request to another server), so that no transaction is open
//! while that work goes on.
//!
//! The rule it keeps for requests a script waits for (`outbound::Http`): **a transaction
//! never waits on the network.** Before such a request goes out, the transaction the script
//! has open is ended. That is only allowed while it has written nothing, so ending it loses
//! nothing; what the script does afterwards runs in a new transaction. Everything a script
//! writes is therefore still one transaction, the one after its last such request.
use crate::db::{Conn, DbError};
use std::cell::RefCell;
use std::rc::Rc;

pub struct Tx<'a> {
    conn: &'a mut dyn Conn,
    /// What `begin` is asked for: the script declares writes, mail, jobs or stored requests.
    write: bool,
    /// The call runs for a queued job: its connection holds the job's claim.
    job: bool,
    /// Script opted into PostgreSQL `READ COMMITTED` isolation (`isolation = "read committed"`).
    read_committed: bool,
    open: bool,
    wrote: bool,
}

/// One `Tx`, shared by the capabilities of one call (`cx.db`, `cx.http`). A call runs on one
/// thread, so this is not `Send` and does not need to be.
pub type Shared<'a> = Rc<RefCell<Tx<'a>>>;

impl<'a> Tx<'a> {
    pub fn share(conn: &'a mut dyn Conn, write: bool, job: bool) -> Shared<'a> {
        Self::share_with_isolation(conn, write, job, false)
    }

    pub fn share_with_isolation(conn: &'a mut dyn Conn, write: bool, job: bool, read_committed: bool) -> Shared<'a> {
        Rc::new(RefCell::new(Tx { conn, write, job, read_committed, open: false, wrote: false }))
    }

    /// The connection, for one statement. Opens the transaction when none is open. `writes`
    /// says that the statement changes rows.
    pub fn conn(&mut self, writes: bool) -> Result<&mut dyn Conn, DbError> {
        self.begin()?;
        self.wrote |= writes;
        Ok(&mut *self.conn)
    }

    fn begin(&mut self) -> Result<(), DbError> {
        if !self.open {
            if self.read_committed {
                self.conn.begin_read_committed(self.write)?;
            } else {
                self.conn.begin(self.write)?;
            }
            self.open = true;
        }
        Ok(())
    }

    /// Before the end of a successful call: a transaction is open for what the call queued,
    /// also when the body ran no query.
    pub fn ensure_open(&mut self) -> Result<(), DbError> {
        self.begin()
    }

    /// Before a request goes out that the script waits for. Ends the open transaction, which
    /// must not have written anything: it is rolled back, and since it only read, that
    /// changes nothing. An error means the request must not be made.
    pub fn close_for_network(&mut self) -> Result<(), DbError> {
        if self.wrote {
            return Err(DbError(AFTER_WRITE.to_string()));
        }
        if self.open {
            self.open = false;
            self.conn.rollback()?;
        }
        if self.job {
            // A job's claim is renewed by every transaction it opens, and a claim that is not
            // renewed for a while is taken for a dead worker's. Renew it now, in a transaction
            // of its own, so that the wait for the answer starts from a fresh claim.
            self.conn.begin(true)?;
            self.conn.commit()?;
        }
        Ok(())
    }
}

/// What a script is told when it asks for an answer from another server after it has written.
pub const AFTER_WRITE: &str = "cx.http: a request the script waits for was made after the script had already written to the database. A transaction never waits on the network: make the request before the first query that writes (queries that only read may come first), or store it with post_json_later, which sends it after the commit";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Val;
    use crate::sqlite::Sqlite;

    #[test]
    fn a_transaction_that_only_read_is_ended_for_the_network_and_one_that_wrote_is_not() {
        let mut c = Sqlite::memory();
        c.batch("CREATE TABLE t (n INTEGER NOT NULL); INSERT INTO t VALUES (1)").unwrap();
        {
            let tx = Tx::share(&mut c, true, false);
            // Nothing open: nothing to end.
            tx.borrow_mut().close_for_network().unwrap();
            assert_eq!(tx.borrow_mut().conn(false).unwrap().query("SELECT n FROM t", &[]).unwrap(), vec![vec![Val::Int(1)]]);
            assert!(tx.borrow().open);
            // It only read: ended, and the next statement opens a new one.
            tx.borrow_mut().close_for_network().unwrap();
            assert!(!tx.borrow().open);
            tx.borrow_mut().conn(true).unwrap().exec("UPDATE t SET n = 2", &[]).unwrap();
            // It wrote: the request is refused and the transaction stays as it is.
            let refused = tx.borrow_mut().close_for_network().unwrap_err();
            assert!(refused.0.contains("after the script had already written"), "{refused}");
            assert!(tx.borrow().open);
            tx.borrow_mut().ensure_open().unwrap();
        }
        c.commit().unwrap();
        assert_eq!(c.query("SELECT n FROM t", &[]).unwrap(), vec![vec![Val::Int(2)]]);
    }
}
