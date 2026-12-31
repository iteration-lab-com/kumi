//! Ending one user's sessions: whose were ended, and the button that ends them. The button
//! is a POST and is recorded in the audit trail, as every change the dashboard makes.
use super::data::record;
use super::ui::{self, e};
use super::{Cx, Fail, Fields};
use crate::db::Val;
use crate::http::Resp;
use crate::run::SESSION_ENDS;

/// Rows shown.
const LIST: usize = 200;

pub fn page(cx: &Cx) -> Resp {
    if !cx.s.ends.on() {
        let body = "<h1>Sessions</h1><p>This app does not end sessions per user, so there is nothing to show and no button here. A session lasts \
                    until its cookie runs out (30 days) or the user signs out; changing <code>KUMI_SECRET</code> ends every session at once.</p>\
                    <p>To end one user's sessions: a script calls <code>cx.session.end_all(user_id)</code>, or the server is started with \
                    <code>KUMI_SESSION_ENDS=1</code>, which brings this button without a script. Either way the server then checks every \
                    session cookie against the users listed here.</p>";
        return ui::page(cx, "sessions", "Sessions", body);
    }
    let rows = cx.read(|conn| Ok(conn.query(&format!("SELECT user_id, not_before_ms FROM {SESSION_ENDS} ORDER BY not_before_ms DESC LIMIT {LIST}"), &[])?));
    let rows = match rows {
        Ok(rows) => rows,
        Err(f) => return ui::problem(cx, f.status(), f.text()),
    };
    let mut h = format!("<h1>Sessions</h1>{}", ui::done(cx));
    h.push_str(
        "<p>Ending a user's sessions signs them out everywhere: every session cookie they were given before now stops counting, on this \
         server at once and on every other server of this database within moments, and the live pages opened as them end. They can sign \
         in again. A user is the id a script signs in with.</p>",
    );
    h.push_str(&format!(
        "<form method=\"post\" action=\"/_kumi/sessions/end\">{}<label>User id <input name=\"id\" type=\"number\" min=\"1\" required></label> \
         <button class=\"danger\">End this user's sessions</button></form>",
        ui::csrf(cx)
    ));
    if rows.is_empty() {
        h.push_str(&ui::empty("No user's sessions were ended in the last 30 days."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th>User id</th><th>Sessions from before this no longer count</th></tr>");
        for r in &rows {
            if let (Some(Val::Int(user)), Some(Val::Int(at))) = (r.first(), r.get(1)) {
                h.push_str(&format!("<tr><td>{}</td><td>{}</td></tr>", e(&user.to_string()), ui::when(cx.now_ms, *at)));
            }
        }
        h.push_str("</table></div>");
    }
    ui::page(cx, "sessions", "Sessions", &h)
}

pub fn end(cx: &Cx, form: &Fields) -> Resp {
    let done = (|| {
        if !cx.s.ends.on() {
            return Err(Fail::Refused(
                "this app does not end sessions per user: the server would not check what this button writes. Start it with KUMI_SESSION_ENDS=1, or have a script call cx.session.end_all.".into(),
            ));
        }
        // A user is the id a script signs in with, a whole number from 1: nothing else has sessions to end.
        let id = form.int("id").filter(|id| *id >= 1).ok_or_else(|| Fail::Refused("the form names no user id: a whole number from 1.".into()))?;
        // A session begun in this very millisecond ends with the rest.
        let at = cx.now_ms + 1;
        cx.write(|conn| {
            crate::run::end_sessions(conn, at, &[id])?;
            record(conn, cx, "sessions.end", SESSION_ENDS, &format!("{{\"user_id\":{id}}}"), None, Some(&format!("{{\"not_before_ms\":{at}}}")))?;
            Ok(())
        })?;
        // Over on this server before the page that says so is sent.
        cx.s.sessions_ended(&[id], at);
        Ok(())
    })();
    match done {
        Ok(()) => Resp::redirect("/_kumi/sessions?done=sessions_ended"),
        Err(f) => ui::problem_at(cx, f.status(), f.text(), "/_kumi/sessions", "Back to Sessions"),
    }
}
