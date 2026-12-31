//! Kumi runtime. Everything a transaction script can touch at run time lives here:
//! the database driver seam, HTTP, sessions, the outbox and job queue, live updates,
//! and the helpers generated code calls. No proc-macros.
#![forbid(unsafe_code)]

pub mod apikey;
pub mod cache;
pub mod calls;
#[doc(hidden)]
pub mod checksum;
mod cpus;
pub mod crypto;
pub mod csv;
#[cfg(not(kumi_split_cold))]
pub mod dash;
pub mod db;
pub mod errors;
pub mod etag;
pub mod files;
pub mod flags;
pub mod fmt;
pub mod gate;
pub mod gzip;
pub mod html;
mod html_entities;
pub mod http;
pub mod json;
pub mod jwt;
pub mod list;
pub mod live;
pub mod log;
pub mod multipart;
pub mod nested;
pub mod net;
mod order;
pub mod otp;
pub mod outbound;
pub mod password;
pub mod postgres;
pub mod ratelimit;
pub mod regex;
pub mod replay;
#[cfg(not(kumi_split_cold))]
pub mod replay_run;
pub mod run;
pub mod sched;
pub mod server;
#[cfg(not(kumi_split_cold))]
pub mod setup;
pub mod sha;
pub mod signals;
pub mod smtp;
pub mod sqlite;
pub mod stream;
pub mod sysschema;
#[cfg(not(kumi_release))]
pub mod test;
pub mod time;
pub mod tls;
pub mod tx;
pub mod ui;
pub mod webhook;
pub mod worker;
pub mod ws;

/// What generated code gets in scope. Script bodies do not: they get [`script`].
pub mod prelude {
    pub use crate::crypto::Crypto;
    pub use crate::db::{Conn, DbError, Row, Val};
    pub use crate::files::{File as UploadedFile, PresignedUpload, public_url as public_file_url, url as file_url};
    pub use crate::fmt::{Url, base64_decode, base64_encode, date, datetime, money, pg_vector, url_decode, url_encode};
    pub use crate::html::{Html, HtmlNode};
    pub use crate::http::{Fields, Req, Resp};
    pub use crate::json::Json;
    pub use crate::regex::{Regex, RegexMatch};
    pub use crate::run::{
        Actor, ApiKey, AppEnv, CookieChange, Cookies, Effects, Env, Job, Jobs, Mail, Mailbox, Outcome, RequestMeta, Rng, Secrets, Session, SessionChange,
    };
    pub use crate::stream::EventStream;
    pub use crate::time::{Date, DateTime, LocalDateTime, tz_offset_mins};
    pub use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
}

/// What a script's `body.rs` can name, besides the types generated from its own spec and
/// the handful of standard types that generated code imports by name next to this module
/// (`Option`, `Result`, `String`, `Vec`, `BTreeMap` and `BTreeSet`).
///
/// `HashMap` and `HashSet` are the standard ones with a hasher that starts from the same state
/// in every process ([`SameOrder`]), so that a body which walks one gives the same result
/// wherever and whenever it runs: a call is decided by its input, its clock and its seed.
///
/// A body is compiled in a module without a prelude, so those lists are all there is: no
/// `std`, no `core`, no runtime module. Left out on purpose: `Box` and `Drop` (no code that
/// runs later, no recursive types), `AsRef` (its targets include file-system paths), and
/// every type that does input or output.
pub mod script {
    pub use crate::__script_vec as vec;
    pub use crate::crypto::Crypto;
    pub use crate::csv::Csv;
    pub use crate::db::DbError;
    // Under a name of its own: `File` means the standard library's to whoever reads a body,
    // and a body has no such thing.
    pub use crate::files::{File as UploadedFile, PresignedUpload, public_url as public_file_url, url as file_url};
    // What a script that answers a file returns.
    pub use crate::files::FileAnswer;
    // The traits come without a name: they are there so that `HashMap::new()` and
    // `HashSet::with_capacity(n)` mean what a body expects, and for nothing else.
    pub use crate::fmt::{Url, base64_decode, base64_encode, date, datetime, money, pg_vector, url_decode, url_encode};
    pub use crate::html::{Html, HtmlNode};
    pub use crate::json::Json;
    pub use crate::jwt::{VerifiedJwt, verify_jwt, verify_jwt_with_leeway, verify_rs256_jwt, verify_rs256_jwt_with_leeway};
    pub use crate::otp::{jwt_claims_unverified, sha256_base64url, totp, totp_secret};
    pub use crate::outbound::{HttpAnswer, json_text};
    pub use crate::regex::{Regex, RegexMatch};
    pub use crate::run::{Actor, ApiKey, AppEnv, Cookies, Mail, RequestMeta, Rng, Secrets};
    pub use crate::sha::{hmac_sha256_hex, sha256_hex};
    pub use crate::stream::EventStream;
    pub use crate::time::{Date, DateTime, LocalDateTime, tz_offset_mins};
    pub use crate::{HashMap, HashSet, NewHashMap as _, NewHashSet as _};
    pub use std::cmp::{Ordering, Reverse};
    pub use std::f64::consts::{E, FRAC_PI_2, FRAC_PI_4, LN_2, LN_10, PI, SQRT_2, TAU};
    pub use std::prelude::rust_2024::{
        Clone, Copy, Debug, Default, DoubleEndedIterator, Eq, ExactSizeIterator, Extend, Fn, FnMut, FnOnce, From, FromIterator, Hash, Into, IntoIterator,
        Iterator, Ord, PartialEq, PartialOrd, Sized, ToOwned, ToString, TryFrom, TryInto, derive, drop,
    };
    pub use std::{format, matches};

    // The compiler finds its built-in macros in every module, prelude or not. A body's module
    // gets a macro that does not expand under each of those names: a few it imports by name,
    // which replaces the built-in one, the rest through the glob, which makes the name
    // ambiguous. Either way a call does not compile.
    pub use crate::__script_no_macro as assert;
    pub use crate::__script_no_macro as cfg;
    pub use crate::__script_no_macro as cfg_select;
    pub use crate::__script_no_macro as column;
    pub use crate::__script_no_macro as compile_error;
    pub use crate::__script_no_macro as concat;
    pub use crate::__script_no_macro as concat_bytes;
    pub use crate::__script_no_macro as const_format_args;
    pub use crate::__script_no_macro as env;
    pub use crate::__script_no_macro as file;
    pub use crate::__script_no_macro as format_args;
    pub use crate::__script_no_macro as include;
    pub use crate::__script_no_macro as include_bytes;
    pub use crate::__script_no_macro as include_str;
    pub use crate::__script_no_macro as line;
    pub use crate::__script_no_macro as log_syntax;
    pub use crate::__script_no_macro as module_path;
    pub use crate::__script_no_macro as option_env;
    pub use crate::__script_no_macro as panic;
    pub use crate::__script_no_macro as pattern_type;
    pub use crate::__script_no_macro as stringify;
    pub use crate::__script_no_macro as trace_macros;
    pub use crate::__script_no_macro as unreachable;
}

/// The hasher of a script body's `HashMap` and `HashSet`: the standard library's default
/// algorithm, started from a fixed state instead of from numbers drawn per process. With the
/// standard `RandomState` the order in which a map is walked differs from one process to the
/// next, and with it the output of any body that walks one: the same call replayed, or tried
/// again after a serialization failure, could answer differently.
///
/// The order is the same for the same compiled code. It is not promised across versions of
/// the compiler; a body that needs an order to rely on sorts, or uses `BTreeMap`.
///
/// What is given up: the standard hasher's keys are secret, so that nobody can choose map
/// keys that all land in one bucket. Here the state is known. A body that builds a map from
/// many values a caller chose is as exposed to that as a program in a language without
/// seeded hashing; inputs have declared maximum sizes, and rows come through the database.
#[derive(Clone, Copy, Debug, Default)]
pub struct SameOrder;

impl std::hash::BuildHasher for SameOrder {
    type Hasher = std::hash::DefaultHasher;
    fn build_hasher(&self) -> std::hash::DefaultHasher {
        std::hash::DefaultHasher::new()
    }
}

/// `HashMap` as script bodies see it.
pub type HashMap<K, V> = std::collections::HashMap<K, V, SameOrder>;
/// `HashSet` as script bodies see it.
pub type HashSet<T> = std::collections::HashSet<T, SameOrder>;

/// `HashMap::new()` and `HashMap::with_capacity(n)` for a body's `HashMap`: the standard
/// library defines them only for its own hasher.
pub trait NewHashMap {
    fn new() -> Self;
    fn with_capacity(capacity: usize) -> Self;
}

impl<K, V> NewHashMap for HashMap<K, V> {
    fn new() -> Self {
        Self::with_hasher(SameOrder)
    }
    fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_and_hasher(capacity, SameOrder)
    }
}

/// `HashSet::new()` and `HashSet::with_capacity(n)` for a body's `HashSet`.
pub trait NewHashSet {
    fn new() -> Self;
    fn with_capacity(capacity: usize) -> Self;
}

impl<T> NewHashSet for HashSet<T> {
    fn new() -> Self {
        Self::with_hasher(SameOrder)
    }
    fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_and_hasher(capacity, SameOrder)
    }
}

/// `vec!` for script bodies. Re-exporting `std::vec` would bring the module of that name
/// along with the macro; this brings the macro only.
#[doc(hidden)]
#[macro_export]
macro_rules! __script_vec {
    ($($t:tt)*) => { ::std::vec![$($t)*] };
}

/// What a script body gets in place of a built-in macro it may not call.
#[doc(hidden)]
#[macro_export]
macro_rules! __script_no_macro {
    ($($t:tt)*) => {
        ::core::compile_error!("this macro is not available in a script body; the macros a script may call are format!, vec! and matches!")
    };
}
