//! The dashboard's page shell, its one stylesheet and its few lines of script, and the small
//! helpers every page formats with. All text that did not come from this file goes through `e`.
use super::Cx;
use crate::http::Resp;
use std::sync::OnceLock;

/// One stylesheet for every page: system fonts, light and dark from the same variables.
pub const CSS: &str = concat!(
    ":root{color-scheme:light dark;--bg:#fff;--fg:#16181d;--dim:#646b76;--line:#e2e5e9;--soft:#f4f5f7;--acc:#1f4fd0;--bad:#b42318;--warn:#8a5600;--ok:#17723c;--badbg:#fdecea;--warnbg:#fcf1d9;--okbg:#e3f4e9}",
    "@media(prefers-color-scheme:dark){:root{--bg:#111316;--fg:#e4e7eb;--dim:#959ca8;--line:#2a2e35;--soft:#1a1d21;--acc:#8fb2ff;--bad:#ff9189;--warn:#eebf63;--ok:#75d49b;--badbg:#3a1a18;--warnbg:#33270d;--okbg:#12301f}}",
    "*{box-sizing:border-box}",
    "body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.45 system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;-webkit-text-size-adjust:100%}",
    "a{color:var(--acc);text-decoration:none}a:hover{text-decoration:underline}",
    "header{display:flex;gap:1rem;align-items:center;padding:0 1rem;border-bottom:1px solid var(--line);overflow-x:auto;white-space:nowrap}",
    "header b{font-size:15px}nav{display:flex;gap:.15rem}",
    "nav a{padding:.7rem .5rem;color:var(--dim);border-bottom:2px solid transparent}nav a:hover{color:var(--fg);text-decoration:none}",
    "nav a[aria-current]{color:var(--fg);border-color:var(--acc)}",
    "main{padding:1rem;max-width:84rem;margin:0 auto}",
    "h1{font-size:1.25rem;margin:0 0 .15rem}h2{font-size:1rem;margin:1.5rem 0 .5rem}",
    ".sub{color:var(--dim);margin:0 0 1rem}.dim{color:var(--dim)}.bad{color:var(--bad)}",
    ".scroll{overflow-x:auto;border:1px solid var(--line);border-radius:6px}",
    "table{border-collapse:collapse;width:100%}",
    "th,td{padding:.35rem .6rem;text-align:left;vertical-align:top;border-bottom:1px solid var(--line);white-space:nowrap;max-width:26rem;overflow:hidden;text-overflow:ellipsis}",
    "tr:last-child td{border-bottom:0}",
    "th{font-weight:600;font-size:12px;color:var(--dim);background:var(--soft)}th a{color:inherit}th small{display:block;font-weight:400}",
    ".n{text-align:right;font-variant-numeric:tabular-nums}.w{white-space:normal;overflow-wrap:anywhere;min-width:14rem}",
    "code,pre,textarea,.m{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12.5px}",
    "pre{margin:.4rem 0;padding:.6rem;background:var(--soft);border-radius:6px;white-space:pre-wrap;overflow-wrap:anywhere}",
    ".cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(9.5rem,1fr));gap:.6rem;margin:0 0 1rem}",
    ".card{border:1px solid var(--line);border-radius:6px;padding:.55rem .7rem;color:inherit;display:block}a.card:hover{border-color:var(--acc);text-decoration:none}",
    ".card b{display:block;font-size:1.35rem;font-variant-numeric:tabular-nums;line-height:1.25}.card span{color:var(--dim);font-size:12px}",
    ".b{display:inline-block;padding:0 .45rem;border-radius:99px;font-size:12px;background:var(--soft);color:var(--dim)}",
    ".b.ok{background:var(--okbg);color:var(--ok)}.b.bad{background:var(--badbg);color:var(--bad)}.b.warn{background:var(--warnbg);color:var(--warn)}",
    ".empty{padding:1.5rem;text-align:center;color:var(--dim);border:1px dashed var(--line);border-radius:6px}",
    ".msg{padding:.5rem .7rem;border-radius:6px;margin:0 0 1rem;background:var(--soft)}.msg.ok{background:var(--okbg);color:var(--ok)}.msg.bad{background:var(--badbg);color:var(--bad)}",
    ".bar{display:flex;flex-wrap:wrap;gap:.4rem;align-items:center;margin:0 0 .75rem}",
    "input,select,textarea,button{font:inherit;color:inherit;background:var(--bg);border:1px solid var(--line);border-radius:5px;padding:.3rem .5rem;max-width:100%}",
    "input[type=checkbox]{vertical-align:-2px}textarea{width:100%;resize:vertical;display:block}",
    "button{cursor:pointer;background:var(--soft)}button.go{background:var(--acc);border-color:var(--acc);color:var(--bg)}button.del{color:var(--bad)}",
    "td form{display:inline}td button{padding:0 .45rem}",
    "[hidden]{display:none}",
    "td.ed{cursor:pointer}td.ed:hover{background:var(--soft)}",
    "td.ed-ok{background:var(--okbg);transition:background .8s ease-out}",
    "td.ed-err{background:var(--badbg)}",
    ".ed-in{width:100%;min-width:6rem;padding:.15rem .35rem;margin:-.15rem -.35rem;border-color:var(--acc);font:inherit}",
    ".f{display:grid;grid-template-columns:minmax(8rem,15rem) minmax(0,1fr);gap:.6rem .9rem;max-width:56rem;margin:0 0 1rem}",
    ".f label b{display:block;overflow-wrap:anywhere}.f small{color:var(--dim)}.f input[type=text]{width:100%}",
    ".pager{display:flex;flex-wrap:wrap;gap:.75rem;align-items:center;margin:.6rem 0;color:var(--dim)}",
    "details{margin:.5rem 0}summary{cursor:pointer;color:var(--dim)}",
    "footer{color:var(--dim);font-size:12px;padding:.5rem 1rem 1.5rem;max-width:84rem;margin:0 auto}",
    "@media(max-width:600px){main{padding:.75rem}.f{grid-template-columns:minmax(0,1fr);gap:.2rem}.f>div{margin-bottom:.5rem}th,td{max-width:16rem}}",
);

/// Auto-refresh (`[data-refresh]`) and inline table-cell editing (`table[data-t] td.ed`).
/// Auto-refresh pauses while the tab is hidden, while something inside has focus, and while
/// a `<details>` inside is open. Inline edits post form-encoded to `/_kumi/data/cell`,
/// update the cell on 200, and surface any refusal without reloading the table.
pub const JS: &str = concat!(
    "(()=>{const q='[data-refresh]',m=document.querySelector(q);",
    "if(m){const go=async()=>{if(!document.hidden&&!m.querySelector(':focus,details[open]')){try{const r=await fetch(location.href,{headers:{accept:'text/html'}});if(r.ok){const d=new DOMParser().parseFromString(await r.text(),'text/html').querySelector(q);if(d)m.innerHTML=d.innerHTML}}catch(e){}}setTimeout(go,m.dataset.refresh*1000)};setTimeout(go,m.dataset.refresh*1000)}",
    "const tbl=document.querySelector('table[data-t][data-csrf]');if(!tbl)return;",
    "const errEl=document.getElementById('ed-err');",
    "const showErr=t=>{if(!errEl)return;errEl.textContent=t||'';errEl.hidden=!t};",
    "tbl.addEventListener('dblclick',ev=>{",
    "const td=ev.target.closest('td.ed');if(!td||td.querySelector('input'))return;",
    "const tr=td.closest('tr[data-k]');if(!tr)return;",
    "const orig=td.dataset.raw??'',origNull=td.dataset.null==='1',origText=td.textContent;",
    "const inp=document.createElement('input');inp.className='ed-in';inp.value=orig;",
    "td.textContent='';td.appendChild(inp);inp.focus();inp.select();",
    "let done=false;",
    "const restore=()=>{td.textContent=origText;if(origNull)td.classList.add('dim');else td.classList.remove('dim')};",
    "const save=async()=>{if(done)return;done=true;const val=inp.value;",
    "if(!origNull&&val===orig){restore();return}",
    "const p=new URLSearchParams(tr.dataset.k);p.set('csrf',tbl.dataset.csrf);p.set('t',tbl.dataset.t);p.set('col',td.dataset.col);p.set('v',val);",
    "try{const r=await fetch('/_kumi/data/cell',{method:'POST',headers:{'content-type':'application/x-www-form-urlencoded'},body:p.toString()});",
    "const d=await r.json();if(!r.ok||!d.ok){restore();td.classList.add('ed-err');setTimeout(()=>td.classList.remove('ed-err'),1200);showErr('Not saved. '+(d.error||r.statusText));return}",
    "showErr('');td.dataset.raw=d.raw||'';if(d.null){td.dataset.null='1';td.classList.add('dim');td.textContent='NULL'}else{delete td.dataset.null;td.classList.remove('dim');td.textContent=d.display}",
    "if(!d.unchanged){td.classList.add('ed-ok');setTimeout(()=>td.classList.remove('ed-ok'),900)}",
    "}catch(e){restore();showErr('Could not reach the server.')}};",
    "inp.addEventListener('keydown',e=>{if(e.key==='Enter'){e.preventDefault();save()}else if(e.key==='Escape'){done=true;restore()}});",
    "inp.addEventListener('blur',save);",
    "})})();",
);

/// `s` HTML-escaped.
pub fn e(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    crate::fmt::esc(&mut out, s);
    out
}

/// `s` for use inside a URL.
pub fn u(s: &str) -> String {
    crate::fmt::url(s)
}

/// A short checksum of a file the pages link to, so a new build is not served from a cache.
fn version(body: &str) -> String {
    crate::sha::hex(&crate::sha::sha256(body.as_bytes()))[..10].to_string()
}

const NAV: &[(&str, &str, &str)] = &[
    ("overview", "/_kumi/", "Overview"),
    ("data", "/_kumi/data", "Data"),
    ("scripts", "/_kumi/scripts", "Scripts"),
    ("jobs", "/_kumi/jobs", "Jobs"),
    ("mail", "/_kumi/mail", "Mail"),
    ("logs", "/_kumi/logs", "Logs"),
    ("migrations", "/_kumi/migrations", "Migrations"),
    ("sessions", "/_kumi/sessions", "Sessions"),
    ("audit", "/_kumi/audit", "Audit"),
];

/// A page of the dashboard. `nav` is the key of the section it belongs to; `refresh` asks for
/// the element marked `data-refresh` to be kept fresh.
pub fn page_with(cx: &Cx, status: u16, nav: &str, title: &str, refresh: bool, body: &str) -> Resp {
    static VERSIONS: OnceLock<(String, String)> = OnceLock::new();
    let (css, js) = VERSIONS.get_or_init(|| (version(CSS), version(JS)));
    let mut h = String::with_capacity(body.len() + 1400);
    h.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><link rel=\"icon\" href=\"data:,\"><title>");
    h.push_str(&e(title));
    h.push_str(" · ");
    h.push_str(&e(cx.s.app.name));
    h.push_str(&format!("</title><link rel=\"stylesheet\" href=\"/_kumi/dash.css?v={css}\">"));
    if refresh {
        h.push_str(&format!("<script src=\"/_kumi/dash.js?v={js}\" defer></script>"));
    }
    h.push_str("</head><body><header><b>");
    h.push_str(&e(cx.s.app.name));
    h.push_str("</b><nav>");
    for (key, href, label) in NAV {
        let current = if *key == nav { " aria-current=\"page\"" } else { "" };
        h.push_str(&format!("<a href=\"{href}\"{current}>{label}</a>"));
    }
    h.push_str("</nav></header><main>");
    h.push_str(body);
    h.push_str("</main><footer>");
    h.push_str(&match &cx.actor {
        Some(a) => format!("Signed in as #{} {}.", a.id, e(&a.role)),
        None => "Development mode: open to anyone on this machine.".to_string(),
    });
    h.push_str(" Times are UTC.</footer></body></html>");
    let mut resp = Resp::html(status, h);
    resp.headers.push(("cache-control".into(), "no-store".into()));
    resp
}

pub fn page(cx: &Cx, nav: &str, title: &str, body: &str) -> Resp {
    page_with(cx, 200, nav, title, false, body)
}

/// A page that says what went wrong, with a way back.
pub fn problem(cx: &Cx, status: u16, message: &str) -> Resp {
    problem_at(cx, status, message, "/_kumi/", "Back to the overview")
}

/// The same, with the way back leading to the page the request came from.
pub fn problem_at(cx: &Cx, status: u16, message: &str, back: &str, label: &str) -> Resp {
    let title = match status {
        403 => "Refused",
        404 => "Not found",
        405 => "Wrong method",
        409 => "Nothing was changed",
        500 => "Something failed",
        _ => "That did not work",
    };
    let body = format!("<h1>{title}</h1><p class=\"msg bad\">{}</p><p><a href=\"{back}\">{label}</a></p>", e(message));
    page_with(cx, status, "", title, false, &body)
}

/// The hidden field every form carries (see `Cx::token`).
pub fn csrf(cx: &Cx) -> String {
    format!("<input type=\"hidden\" name=\"csrf\" value=\"{}\">", cx.token())
}

/// A one-button form: a POST to `action` with the given hidden fields.
pub fn button(cx: &Cx, action: &str, fields: &[(&str, &str)], label: &str, class: &str) -> String {
    let mut h = format!("<form method=\"post\" action=\"{action}\">{}", csrf(cx));
    for (k, v) in fields {
        h.push_str(&format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", e(k), e(v)));
    }
    h.push_str(&format!("<button class=\"{class}\">{label}</button></form>"));
    h
}

/// What a finished action says on the page it returns to, by the code in `?done=`. Fixed
/// texts only, so a link cannot put words into the dashboard's mouth.
pub fn done(cx: &Cx) -> String {
    let text = match cx.query.get("done") {
        Some("inserted") => "Row added.",
        Some("updated") => "Row saved.",
        // Not a change, so not in the colour of one.
        Some("unchanged") => return "<p class=\"msg\">Nothing was changed: the form held what the row already has.</p>".to_string(),
        Some("deleted") => "Row deleted.",
        Some("retried") => "Queued to run again.",
        Some("job_deleted") => "Job deleted.",
        Some("scheduled") => "Queued to run now.",
        Some("schedule_paused") => "Schedule paused.",
        Some("schedule_resumed") => "Schedule resumed.",
        Some("mail_retried") => "Queued to be sent again.",
        Some("sessions_ended") => "That user's sessions are ended.",
        _ => return String::new(),
    };
    format!("<p class=\"msg ok\">{text}</p>")
}

pub fn empty(text: &str) -> String {
    format!("<p class=\"empty\">{}</p>", e(text))
}

pub fn badge(class: &str, text: &str) -> String {
    format!("<span class=\"b {class}\">{}</span>", e(text))
}

/// `1234567` as `1,234,567`.
pub fn num(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Microseconds as `850 µs`, `1.2 ms`, `34 ms` or `2.31 s`.
pub fn duration(micros: i64) -> String {
    match micros {
        m if m < 1000 => format!("{m} µs"),
        m if m < 10_000 => format!("{:.1} ms", m as f64 / 1000.0),
        m if m < 1_000_000 => format!("{} ms", m / 1000),
        m => format!("{:.2} s", m as f64 / 1_000_000.0),
    }
}

/// Unix milliseconds as `2026-12-03 10:17:42`.
pub fn stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!("{} {:02}:{:02}:{:02}", crate::fmt::date(ms), secs / 3600, secs % 3600 / 60, secs % 60)
}

/// How far `ms` is from `now`, in words: `12 s ago`, `in 5 min`, or the date beyond two days.
pub fn relative(now: i64, ms: i64) -> String {
    let (gap, past) = ((now - ms).abs() / 1000, ms <= now);
    let span = match gap {
        0..=1 => return "just now".to_string(),
        g if g < 90 => format!("{g} s"),
        g if g < 5400 => format!("{} min", (g + 30) / 60),
        g if g < 172_800 => format!("{} h", (g + 1800) / 3600),
        _ => return crate::fmt::datetime(ms),
    };
    if past { format!("{span} ago") } else { format!("in {span}") }
}

/// A time as a table cell reads best: how long ago, with the exact time on hover.
pub fn when(now: i64, ms: i64) -> String {
    format!("<time datetime=\"{}Z\" title=\"{} UTC\">{}</time>", stamp(ms).replace(' ', "T"), stamp(ms), relative(now, ms))
}

/// `text` cut to `max` characters, with an ellipsis when something was cut.
pub fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_durations_and_times() {
        assert_eq!((num(0), num(999), num(1000), num(-1234567)), ("0".into(), "999".into(), "1,000".into(), "-1,234,567".into()));
        assert_eq!((duration(850), duration(1234), duration(34_900), duration(2_310_000)), ("850 µs".into(), "1.2 ms".into(), "34 ms".into(), "2.31 s".into()));
        assert_eq!(stamp(1_796_256_000_000 + 3_723_000), "2026-12-03 01:02:03");
        let now = 1_796_256_000_000;
        assert_eq!(relative(now, now - 500), "just now");
        assert_eq!(relative(now, now - 42_000), "42 s ago");
        assert_eq!(relative(now, now + 300_000), "in 5 min");
        assert_eq!(relative(now, now - 7_200_000), "2 h ago");
        assert_eq!(relative(now, now - 400_000_000), "2026-11-28 08:53");
        assert_eq!((clip("héllo", 3), clip("héllo", 5)), ("hél…".into(), "héllo".into()));
        assert!(when(now, now - 42_000).contains("datetime=\"2026-12-02T23:59:18Z\""));
    }

    #[test]
    fn the_stylesheet_and_script_stay_small() {
        // Page weight is part of the pitch: notice when these grow.
        assert!(CSS.len() < 6000, "{}", CSS.len());
        assert!(JS.len() < 3000, "{}", JS.len());
        assert_eq!(e("<a href=\"x\">&'"), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
    }
}
