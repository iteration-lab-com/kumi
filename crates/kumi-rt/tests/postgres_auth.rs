//! How the PostgreSQL driver lets a server sign it in, and what a server does to pooled
//! connections when it restarts.
//!
//! The first half needs no PostgreSQL: a few lines here play a server that asks for the
//! password in the ways a real one can, and the test looks at what the driver sent. The second
//! half starts a throwaway cluster (its own data folder, a port of its own, removed afterwards) and
//! skips, saying so, when PostgreSQL is not installed.
//!
//!   cargo test -p kumi-rt --test postgres_auth -- --nocapture
// Tables of cases pair a name with a function; a type alias for each would hide what a row is.
#![allow(clippy::type_complexity)]
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::postgres::{Auth, Config, PgConn};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- a server that is not one

/// What the pretend server does after the client's start-up message.
enum Step {
    /// Send a message: type byte and body.
    Send(u8, Vec<u8>),
    /// Read one message from the client and keep it.
    Take,
    /// Send bytes as they are.
    Raw(Vec<u8>),
    /// Send a message made from what was taken so far.
    Answer(fn(&[Vec<u8>]) -> (u8, Vec<u8>)),
}

fn auth_request(code: i32, rest: &[u8]) -> Step {
    let mut body = code.to_be_bytes().to_vec();
    body.extend_from_slice(rest);
    Step::Send(b'R', body)
}

const OK: i32 = 0;
const CLEARTEXT: i32 = 3;
const MD5: i32 = 5;
const SASL: i32 = 10;

fn ready() -> Step {
    Step::Send(b'Z', b"I".to_vec())
}

thread_local! {
    /// For each pretend server of this test: the name it was given and the port it listens on.
    static PORTS: std::cell::RefCell<std::collections::HashMap<u16, u16>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Listen on `port`, play `steps` to the one client that connects, then collect whatever
/// else it sends for a moment. Returns the messages taken from the client and those extra bytes.
fn pretend(port: u16, steps: Vec<Step>) -> std::thread::JoinHandle<(Vec<Vec<u8>>, Vec<u8>)> {
    // `port` only names the server within its test: the socket takes whatever port is free,
    // and `sign_in` looks the real one up. A fixed port in the range the system hands out to
    // outgoing connections is taken, now and then, by any busy program on the machine.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let real = listener.local_addr().unwrap().port();
    PORTS.with(|p| p.borrow_mut().insert(port, real));
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut len = [0u8; 4];
        sock.read_exact(&mut len).unwrap();
        let mut startup = vec![0u8; u32::from_be_bytes(len) as usize - 4];
        sock.read_exact(&mut startup).unwrap();
        let mut taken: Vec<Vec<u8>> = Vec::new();
        for step in steps {
            let step = match step {
                Step::Answer(make) => {
                    let (tag, body) = make(&taken);
                    Step::Send(tag, body)
                }
                other => other,
            };
            match step {
                Step::Send(tag, body) => {
                    let mut m = vec![tag];
                    m.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
                    m.extend_from_slice(&body);
                    sock.write_all(&m).unwrap();
                }
                Step::Raw(bytes) => sock.write_all(&bytes).unwrap(),
                Step::Answer(_) => {}
                Step::Take => {
                    let mut head = [0u8; 5];
                    if sock.read_exact(&mut head).is_err() {
                        break;
                    }
                    let mut body = vec![0u8; u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize - 4];
                    sock.read_exact(&mut body).unwrap();
                    let mut m = vec![head[0]];
                    m.extend_from_slice(&body);
                    taken.push(m);
                }
            }
        }
        // Anything the client still sends, until it hangs up. Where it has hung up already,
        // some systems refuse to change the socket (macOS answers "invalid argument"): then
        // nothing more can come, and there is nothing to wait for.
        let mut extra = Vec::new();
        let mut buf = [0u8; 1024];
        if sock.set_read_timeout(Some(Duration::from_millis(500))).is_ok() {
            while let Ok(n) = sock.read(&mut buf) {
                if n == 0 {
                    break;
                }
                extra.extend_from_slice(&buf[..n]);
            }
        }
        (taken, extra)
    })
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

const PASSWORD: &str = "correct horse battery";

/// Connect to the pretend server on `port` with the URL's settings `query`.
fn sign_in(port: u16, password: bool, query: &str) -> Result<PgConn, String> {
    let port = PORTS.with(|p| p.borrow().get(&port).copied()).unwrap_or(port);
    let secret = if password { format!(":{}", PASSWORD.replace(' ', "%20")) } else { String::new() };
    let cfg = Config::parse(&format!("postgres://app{secret}@127.0.0.1:{port}/shop?connect_timeout=5{query}")).unwrap();
    PgConn::connect(&cfg).map_err(|e| e.0)
}

#[test]
fn a_server_that_asks_for_the_password_in_clear_text_does_not_get_it() {
    let server = pretend(2, vec![auth_request(CLEARTEXT, &[])]);
    let err = sign_in(2, true, "").err().expect("refused");
    let (_, sent) = server.join().unwrap();
    // Before, the password was simply sent. Now nothing follows the start-up message.
    assert!(!contains(&sent, PASSWORD.as_bytes()), "the password went out: {:?}", String::from_utf8_lossy(&sent));
    assert!(!contains(&sent, b"p"), "an answer went out: {sent:?}");
    assert!(err.contains("asks for the password in clear text") && err.contains("It was not sent"), "{err}");
    assert!(err.contains("auth=password") && err.contains("scram-sha-256") && !err.contains(PASSWORD), "{err}");
}

#[test]
fn a_server_that_asks_for_an_md5_answer_does_not_get_one() {
    let server = pretend(3, vec![auth_request(MD5, b"salt")]);
    let err = sign_in(3, true, "").err().expect("refused");
    let (_, sent) = server.join().unwrap();
    assert!(sent.is_empty(), "an answer went out: {:?}", String::from_utf8_lossy(&sent));
    assert!(err.contains("asks for an MD5 answer") && err.contains("auth=md5"), "{err}");
}

#[test]
fn a_server_that_asks_for_nothing_is_not_trusted_with_a_password_in_the_url() {
    // Whoever answers at the database's address can say "you are in" and then serve what it likes.
    let server = pretend(4, vec![auth_request(OK, &[]), ready()]);
    let err = sign_in(4, true, "").err().expect("refused");
    server.join().unwrap();
    assert!(err.contains("let the app in without asking for the password") && err.contains("auth=any"), "{err}");
    // Without a password in the URL there is nothing to prove: trust is what was asked for.
    let server = pretend(4, vec![auth_request(OK, &[]), ready()]);
    assert!(sign_in(4, false, "").is_ok());
    server.join().unwrap();
    // And the URL can say that it is meant.
    let server = pretend(4, vec![auth_request(OK, &[]), ready()]);
    assert!(sign_in(4, true, "&auth=any").is_ok());
    server.join().unwrap();
}

#[test]
fn the_url_can_allow_the_weaker_methods_one_step_at_a_time() {
    // auth=password: the password is sent when asked for.
    let server = pretend(5, vec![auth_request(CLEARTEXT, &[]), Step::Take, auth_request(OK, &[]), ready()]);
    assert!(sign_in(5, true, "&auth=password").is_ok());
    let (taken, _) = server.join().unwrap();
    assert_eq!(taken[0], [b"p".as_slice(), PASSWORD.as_bytes(), &[0]].concat());
    // auth=md5: an MD5 answer is given, and clear text is still refused.
    let server = pretend(5, vec![auth_request(MD5, b"salt"), Step::Take, auth_request(OK, &[]), ready()]);
    assert!(sign_in(5, true, "&auth=md5").is_ok());
    let (taken, _) = server.join().unwrap();
    assert!(
        taken[0].starts_with(b"pmd5") && taken[0].len() == 1 + 35 + 1 && !contains(&taken[0], PASSWORD.as_bytes()),
        "{:?}",
        String::from_utf8_lossy(&taken[0])
    );
    let server = pretend(5, vec![auth_request(CLEARTEXT, &[])]);
    let err = sign_in(5, true, "&auth=md5").err().expect("refused");
    assert!(server.join().unwrap().1.is_empty());
    assert!(err.contains("allows nothing weaker than an MD5 answer") && err.contains("auth=password"), "{err}");
    // Being let in without an exchange needs auth=any, whatever else is allowed.
    let server = pretend(5, vec![auth_request(OK, &[]), ready()]);
    assert!(sign_in(5, true, "&auth=password").err().expect("refused").contains("auth=any"));
    server.join().unwrap();
    assert_eq!(Config::parse("postgres://a:b@h/d?auth=scram-sha-256").unwrap().auth, Auth::Scram);
}

#[test]
fn starting_scram_and_then_asking_for_less_is_refused() {
    // The server offers SCRAM, takes the client's first message, and then asks for the
    // password in clear text after all.
    let server = pretend(6, vec![auth_request(SASL, b"SCRAM-SHA-256\0\0"), Step::Take, auth_request(CLEARTEXT, &[])]);
    let err = sign_in(6, true, "").err().expect("refused");
    let (taken, sent) = server.join().unwrap();
    assert!(taken[0].starts_with(b"pSCRAM-SHA-256\0") && !contains(&taken[0], PASSWORD.as_bytes()));
    assert!(sent.is_empty() && err.contains("clear text"), "{err}");
    // Or says "you are in" without finishing the exchange that proves it knows the password.
    let server = pretend(6, vec![auth_request(SASL, b"SCRAM-SHA-256\0\0"), Step::Take, auth_request(OK, &[]), ready()]);
    let err = sign_in(6, true, "").err().expect("refused");
    server.join().unwrap();
    assert!(err.contains("skipped the end of SCRAM"), "{err}");
}

#[test]
fn a_server_that_has_not_signed_the_client_in_cannot_make_it_work_or_wait() {
    // A message announced as a gigabyte: refused when its length arrives, not waited for.
    let mut huge = vec![b'R'];
    huge.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    let server = pretend(7, vec![Step::Raw(huge)]);
    let t = Instant::now();
    let err = sign_in(7, true, "").err().expect("refused");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(err.contains("announced a message of 1073741824 bytes"), "{err}");
    server.join().unwrap();
    // SCRAM with five million rounds of hashing asked for: refused before the first one.
    fn first(taken: &[Vec<u8>]) -> (u8, Vec<u8>) {
        let text = String::from_utf8_lossy(&taken[0]).into_owned();
        let nonce = text.rsplit("r=").next().unwrap_or_default();
        let mut body = 11i32.to_be_bytes().to_vec();
        body.extend_from_slice(format!("r={nonce}serverpart,s=c2FsdA==,i=5000000").as_bytes());
        (b'R', body)
    }
    let server = pretend(7, vec![auth_request(SASL, b"SCRAM-SHA-256\0\0"), Step::Take, Step::Answer(first)]);
    let t = Instant::now();
    let err = sign_in(7, true, "").err().expect("refused");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(err.contains("5000000 SCRAM iterations") && err.contains("at most 1000000"), "{err}");
    let (_, sent) = server.join().unwrap();
    assert!(sent.is_empty(), "nothing is answered: {:?}", String::from_utf8_lossy(&sent));
}

// ---------------------------------------------------------------- a real cluster

fn pg_bin() -> Option<PathBuf> {
    let has = |dir: &PathBuf| dir.join("initdb").is_file() && dir.join("pg_ctl").is_file();
    // `KUMI_PG_BIN` names the folder outright, as it does for the kumi command.
    if let Some(dir) = std::env::var_os("KUMI_PG_BIN").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir)).filter(has);
    }
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for pattern in ["/usr/lib/postgresql", "/opt/homebrew/opt", "/usr/local/opt"] {
        if let Ok(entries) = std::fs::read_dir(pattern) {
            let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
            found.sort();
            candidates.extend(found);
        }
    }
    candidates.into_iter().rev().find(|dir| dir.join("initdb").is_file() && dir.join("pg_ctl").is_file())
}

const ADMIN_PASSWORD: &str = "s3cret pass";

/// A cluster whose users are signed in each in a different way.
struct Cluster {
    bin: PathBuf,
    dir: PathBuf,
    /// Where the server listens: a port that was free when the cluster was started.
    port: u16,
}

impl Cluster {
    /// `None` when PostgreSQL is not installed.
    fn start() -> Option<Cluster> {
        let Some(bin) = pg_bin() else {
            println!("skipped: PostgreSQL is not installed, so sign-in and restarts were not tested against a server");
            return None;
        };
        let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-auth-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir);
        let pwfile = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-auth-{}-pwfile", std::process::id())));
        std::fs::write(&pwfile, ADMIN_PASSWORD).unwrap();
        let out = Command::new(bin.join("initdb"))
            .arg("-D")
            .arg(&dir)
            .args(["-U", "kumi", "--auth=scram-sha-256", "--encoding=UTF8", "--locale=C", "--no-sync"])
            .arg(format!("--pwfile={}", pwfile.display()))
            .output()
            .expect("run initdb");
        let _ = std::fs::remove_file(&pwfile);
        assert!(out.status.success(), "initdb failed: {}", String::from_utf8_lossy(&out.stderr));
        std::fs::write(
            dir.join("pg_hba.conf"),
            "host all md5user 127.0.0.1/32 md5\nhost all plainuser 127.0.0.1/32 password\nhost all trusted 127.0.0.1/32 trust\nhost all all 127.0.0.1/32 scram-sha-256\n",
        )
        .unwrap();
        // PostgreSQL has to be told its port: one that was free a moment ago, and another
        // when somebody else took it first.
        let mut c = Cluster { bin, dir, port: 0 };
        for tries in 1.. {
            c.port = TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).expect("a free port");
            let started = c.try_ctl(&["-w", "-o", &c.options(), "start"]);
            if started.is_ok() {
                break;
            }
            assert!(tries < 5, "{}", started.unwrap_err());
        }
        Some(c)
    }

    /// The server's settings, its port among them.
    fn options(&self) -> String {
        format!("-p {} -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c fsync=off -c max_connections=60", self.port)
    }

    fn try_ctl(&self, args: &[&str]) -> Result<(), String> {
        let out =
            Command::new(self.bin.join("pg_ctl")).arg("-D").arg(&self.dir).arg("-l").arg(self.dir.join("server.log")).args(args).output().expect("run pg_ctl");
        if out.status.success() {
            return Ok(());
        }
        Err(format!("pg_ctl {args:?} failed: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    fn ctl(&self, args: &[&str]) {
        self.try_ctl(args).unwrap_or_else(|e| panic!("{e}"));
    }

    fn url(&self, user: &str, password: Option<&str>, query: &str) -> String {
        let secret = password.map(|p| format!(":{}", p.replace(' ', "%20"))).unwrap_or_default();
        format!("postgres://{user}{secret}@127.0.0.1:{}/postgres{query}", self.port)
    }

    fn connect(&self, user: &str, password: Option<&str>, query: &str) -> Result<PgConn, String> {
        PgConn::connect(&Config::parse(&self.url(user, password, query)).unwrap()).map_err(|e| e.0)
    }

    fn admin(&self) -> PgConn {
        self.connect("kumi", Some(ADMIN_PASSWORD), "").unwrap_or_else(|e| panic!("connect as the admin: {e}"))
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let _ = Command::new(self.bin.join("pg_ctl")).arg("-D").arg(&self.dir).args(["-m", "immediate", "stop"]).output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn one(c: &mut dyn Conn, sql: &str) -> Val {
    c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).remove(0).remove(0)
}

fn sign_in_against_a_real_server(pg: &Cluster) {
    let mut admin = pg.admin();
    assert_eq!(one(&mut admin, "SELECT current_user::text"), Val::Text("kumi".into()));
    admin
        .batch(
            "SET password_encryption = 'md5'; CREATE ROLE md5user LOGIN PASSWORD 'old style'; \
             SET password_encryption = 'scram-sha-256'; CREATE ROLE plainuser LOGIN PASSWORD 'in the clear'; CREATE ROLE trusted LOGIN PASSWORD 'unused'",
        )
        .unwrap();
    // The server's choice of a weaker method is refused, with the way to allow it.
    let err = pg.connect("md5user", Some("old style"), "").err().expect("refused");
    assert!(err.contains("asks for an MD5 answer") && err.contains("auth=md5"), "{err}");
    let err = pg.connect("plainuser", Some("in the clear"), "").err().expect("refused");
    assert!(err.contains("clear text") && err.contains("auth=password"), "{err}");
    let err = pg.connect("trusted", Some("unused"), "").err().expect("refused");
    assert!(err.contains("without asking for the password") && err.contains("auth=any"), "{err}");
    // With the setting, each works; and a wrong password is still the server's to refuse.
    assert_eq!(one(&mut pg.connect("md5user", Some("old style"), "?auth=md5").unwrap(), "SELECT current_user::text"), Val::Text("md5user".into()));
    assert_eq!(one(&mut pg.connect("plainuser", Some("in the clear"), "?auth=password").unwrap(), "SELECT current_user::text"), Val::Text("plainuser".into()));
    assert_eq!(one(&mut pg.connect("trusted", Some("unused"), "?auth=any").unwrap(), "SELECT current_user::text"), Val::Text("trusted".into()));
    assert_eq!(one(&mut pg.connect("trusted", None, "").unwrap(), "SELECT current_user::text"), Val::Text("trusted".into()));
    assert!(pg.connect("md5user", Some("wrong"), "?auth=md5").err().unwrap().contains("SQLSTATE 28P01"));
    // auth=md5 does not stretch to clear text; any setting still takes SCRAM.
    assert!(pg.connect("plainuser", Some("in the clear"), "?auth=md5").err().unwrap().contains("auth=password"));
    assert!(pg.connect("kumi", Some(ADMIN_PASSWORD), "?auth=any").is_ok());
    assert!(pg.connect("kumi", Some("wrong"), "").err().unwrap().contains("SQLSTATE 28P01"));
}

/// A connection the server closed while it waited is noticed without a round trip, and one
/// that failed before the server acknowledged anything says so.
fn a_dead_connection_is_noticed(pg: &Cluster) {
    let mut admin = pg.admin();
    let kill = |admin: &mut PgConn, c: &PgConn| {
        assert_eq!(one(admin, &format!("SELECT pg_terminate_backend({})", c.backend_pid())), Val::Int(1));
        std::thread::sleep(Duration::from_millis(200));
    };
    // Looked at before use: alive, then closed by the server.
    let mut c = pg.admin();
    assert!(c.checkout(true) && c.checkout(true) && !c.broken());
    assert_eq!(one(&mut c, "SELECT 1"), Val::Int(1));
    kill(&mut admin, &c);
    assert!(!c.checkout(true) && c.broken());
    // Not looked at (it was used a moment ago): the first statement of the next call fails,
    // and the connection knows that nothing of that call was acknowledged.
    let mut c = pg.admin();
    assert_eq!(one(&mut c, "SELECT 1"), Val::Int(1));
    kill(&mut admin, &c);
    assert!(c.checkout(false) && !c.untouched());
    c.begin(true).unwrap();
    assert!(c.exec("CREATE TABLE never_made (id INT)", &[]).is_err());
    assert!(c.broken() && c.untouched(), "nothing ran: the call may be run again elsewhere");
    assert_eq!(one(&mut admin, "SELECT COUNT(*) FROM pg_class WHERE relname = 'never_made'"), Val::Int(0));
    // Died in the middle of a call, after a statement was acknowledged: not the same thing.
    let mut c = pg.admin();
    assert!(c.checkout(false));
    c.begin(true).unwrap();
    assert_eq!(one(&mut c, "SELECT 2"), Val::Int(2));
    kill(&mut admin, &c);
    assert!(c.query("SELECT 3", &[]).is_err());
    assert!(c.broken() && !c.untouched());
}

mod served {
    //! A small app written by hand the way generated code is written, for the restart case.
    use kumi_rt::db::Val;
    use kumi_rt::http::{Fields, Req, Resp};
    use kumi_rt::run::{Actor, Effects, Env, Mail, finish};
    use kumi_rt::server::{App, Handled, Route, Seg};

    fn fail(env: &mut Env, e: kumi_rt::db::DbError) -> Handled {
        let _ = env.conn.rollback();
        eprintln!("served: {e}");
        Handled { resp: Resp::json(500, "{\"error\":\"internal\"}".into()), session: None, cookies: Vec::new(), queued: false, code: Some("internal") }
    }

    /// Store a note and queue a mail about it, which the worker then delivers.
    fn add(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let body = Fields::from_req(req).ok().and_then(|f| f.text("body").ok().flatten()).unwrap_or_default();
        let stored = (|| {
            env.conn.begin(true)?;
            let id = env.conn.insert("INSERT INTO notes (body) VALUES (?1) RETURNING id", &[Val::Text(body.clone())])?;
            let mails = vec![Mail::new("owner@example.com", &format!("Note {id}"), &body)];
            finish(env, &Effects { mails, jobs: Vec::new(), session: None, ..Effects::default() })?;
            Ok::<i64, kumi_rt::db::DbError>(id)
        })();
        match stored {
            Ok(id) => Handled { resp: Resp::json(200, format!("{{\"id\":{id}}}")), session: None, cookies: Vec::new(), queued: true, code: None },
            Err(e) => fail(env, e),
        }
    }

    /// Count the notes, slowly enough that requests sent together each need a connection.
    fn count(env: &mut Env, _req: &Req, _actor: Option<Actor>) -> Handled {
        let counted = (|| {
            env.conn.begin(false)?;
            let rows = env.conn.query("SELECT COUNT(*), pg_sleep(0.15)::text FROM notes", &[])?;
            env.conn.commit()?;
            Ok::<_, kumi_rt::db::DbError>(rows)
        })();
        match counted {
            Ok(rows) => {
                Handled { resp: Resp::json(200, format!("{{\"notes\":{:?}}}", rows[0][0])), session: None, cookies: Vec::new(), queued: false, code: None }
            }
            Err(e) => fail(env, e),
        }
    }

    pub static APP: App = App {
        name: "pgpool",
        database: "postgres",
        schema: "CREATE TABLE notes (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, body TEXT NOT NULL);",
        migrations: &[],
        routes: &[
            Route { method: "POST", path: &[Seg::Lit("notes")], script: "notes/add", actor: "public", doc: "", handle: add, live: None, shared: false },
            Route { method: "GET", path: &[Seg::Lit("count")], script: "notes/count", actor: "public", doc: "", handle: count, live: None, shared: false },
        ],
        jobs: &[],
        watch: &[],
        statics: &[],
        error_page: None,
    };
}

/// Not a test of its own: the restart case starts this test binary again with
/// `KUMI_PG_AUTH_SERVE` set, and then this function is the server.
#[test]
#[ignore = "the server side of the restart case"]
fn serve_child() {
    if std::env::var("KUMI_PG_AUTH_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&served::APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

struct Served {
    child: std::process::Child,
    addr: String,
    log: PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.log);
    }
}

fn serve(db: &str) -> Served {
    use std::io::BufRead;
    let log = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-auth-{}.log", std::process::id())));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "serve_child", "--ignored", "--nocapture"])
        .env("KUMI_PG_AUTH_SERVE", "1")
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        // `together` needs ten calls at once, and on two CPUs a server runs eight by default.
        .env("KUMI_CONCURRENCY", "16")
        .env("KUMI_DB", db)
        .env_remove("KUMI_SEED")
        .env_remove("KUMI_MAIL")
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .expect("start the server");
    let out = std::io::BufReader::new(child.stdout.take().unwrap());
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(line) if line.contains("listening on http://") => {
                return Served { child, addr: line.rsplit("http://").next().unwrap().trim().to_string(), log };
            }
            Ok(_) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
            }
        }
    }
}

/// One request on its own connection: the status.
fn request(addr: &str, method: &str, path: &str, body: &str) -> u16 {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    c.write_all(
        format!(
            "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .unwrap();
    let mut text = String::new();
    let _ = c.read_to_string(&mut text);
    text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Ten requests at once, so the pool ends up holding ten connections.
fn together(addr: &str) -> Vec<u16> {
    std::thread::scope(|scope| {
        let all: Vec<_> = (0..10).map(|_| scope.spawn(move || request(addr, "GET", "/count", ""))).collect();
        all.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

fn a_restart_of_the_database_costs_no_request(pg: &Cluster) {
    let mut admin = pg.admin();
    admin.batch("CREATE SCHEMA pool").unwrap();
    let s = serve(&pg.url("kumi", Some(ADMIN_PASSWORD), "?options=-c%20search_path%3Dpool"));
    let pooled = |admin: &mut PgConn| one(admin, "SELECT COUNT(*) FROM pg_stat_activity WHERE application_name = 'kumi' AND state = 'idle'");
    assert_eq!(request(&s.addr, "POST", "/notes", r#"{"body":"before"}"#), 200);
    assert_eq!(together(&s.addr), vec![200; 10]);
    assert!(matches!(pooled(&mut admin), Val::Int(n) if n >= 10), "{:?}", pooled(&mut admin));
    drop(admin);

    // The database restarts under the running server. Every pooled connection is dead now.
    pg.ctl(&["-w", "-m", "fast", "restart"]);
    let mut admin = pg.admin();
    // Before, each dead connection cost one request a 500. Now none does: a write, with mail
    // for the worker, and then as many requests as there were connections, one by one and together.
    assert_eq!(request(&s.addr, "POST", "/notes", r#"{"body":"after the restart"}"#), 200);
    let one_by_one: Vec<u16> = (0..12).map(|_| request(&s.addr, "GET", "/count", "")).collect();
    assert_eq!(one_by_one, vec![200; 12]);
    assert_eq!(together(&s.addr), vec![200; 10]);
    // The worker did not have to work its way through the dead connections either: the mail
    // the write queued is delivered at once.
    let until = Instant::now() + Duration::from_secs(5);
    while one(&mut admin, "SELECT COUNT(*) FROM pool.kumi_outbox WHERE sent_ms IS NULL") != Val::Int(0) {
        assert!(Instant::now() < until, "the worker did not recover: {}", std::fs::read_to_string(&s.log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(one(&mut admin, "SELECT COUNT(*) FROM pool.notes"), Val::Int(2));

    // Connections that die a moment after they were used are not looked at first (that is
    // only done after a pause). The call that finds one dead is run again on a new one.
    assert_eq!(together(&s.addr), vec![200; 10]);
    one(&mut admin, "SELECT COUNT(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE application_name = 'kumi' AND pid <> pg_backend_pid()");
    assert_eq!(together(&s.addr), vec![200; 10]);
    assert_eq!(request(&s.addr, "POST", "/notes", r#"{"body":"after the kill"}"#), 200);
    assert_eq!(one(&mut admin, "SELECT COUNT(*) FROM pool.notes"), Val::Int(3));
    let log = std::fs::read_to_string(&s.log).unwrap_or_default();
    assert!(!log.contains("connection lost") && !log.contains("\"source\":\"worker\""), "{log}");
}

#[test]
fn against_a_real_server() {
    let Some(pg) = Cluster::start() else { return };
    let cases: &[(&str, fn(&Cluster))] = &[
        ("sign_in_against_a_real_server", sign_in_against_a_real_server),
        ("a_dead_connection_is_noticed", a_dead_connection_is_noticed),
        ("a_restart_of_the_database_costs_no_request", a_restart_of_the_database_costs_no_request),
    ];
    let mut failed = Vec::new();
    for (name, case) in cases {
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&pg)));
        println!("postgres case {name} ... {} ({} ms)", if result.is_ok() { "ok" } else { "FAILED" }, started.elapsed().as_millis());
        if result.is_err() {
            failed.push(*name);
        }
    }
    drop(pg);
    assert!(failed.is_empty(), "failed cases: {failed:?}");
}
