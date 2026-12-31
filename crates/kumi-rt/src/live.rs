//! Live updates. A page subscribes to topics (`table`, or `table.column=value`); committed
//! writes publish the topics they touched; subscribers whose topics changed re-render.
//! Topics nobody subscribes to cost nothing.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Inner {
    version: u64,
    /// topic -> (version of last change, subscriber count)
    topics: HashMap<String, (u64, u32)>,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    cv: Condvar,
    /// The version up to which the streamer has pushed (`pushed`, `wait_pushed`).
    pushed: Mutex<u64>,
    pushed_cv: Condvar,
    /// A wait for the streamer ran out of time: until it reports again, nobody waits for it.
    behind: AtomicBool,
    /// How many threads are in `wait_pushed`.
    waiting: AtomicUsize,
}

impl Hub {
    /// The hub's state. A thread that panicked while it held the lock must not stop every
    /// later publish: each change below leaves the state whole, so the lock is simply taken over.
    fn state(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Register interest. Returns the version to pass to the first `wait`.
    pub fn subscribe(&self, topics: &[String]) -> u64 {
        let mut g = self.state();
        for t in topics {
            g.topics.entry(t.clone()).or_insert((0, 0)).1 += 1;
        }
        g.version
    }
    pub fn unsubscribe(&self, topics: &[String]) {
        let mut g = self.state();
        for t in topics {
            if let Some(e) = g.topics.get_mut(t) {
                e.1 = e.1.saturating_sub(1);
                if e.1 == 0 {
                    g.topics.remove(t);
                }
            }
        }
    }
    /// Publish the topics a commit touched. Returns the hub's new version when one of them
    /// has a subscriber, which is when a live page will be pushed because of it.
    pub fn publish(&self, topics: &[String]) -> Option<u64> {
        self.publish_to(topics, true)
    }
    /// `publish` without waking whoever waits in `wait_any`: for a thread that pushes the
    /// pages its commit changed itself. The versions move as always, so the pages count as
    /// changed for everyone who looks; the caller either pushes them or wakes the streamer.
    pub fn publish_quiet(&self, topics: &[String]) -> Option<u64> {
        self.publish_to(topics, false)
    }
    /// Wake any thread blocked in `wait` / `wait_any` (used when multiplexed WebSockets
    /// are active alongside direct SSE `push_own`).
    pub fn notify(&self) {
        self.cv.notify_all();
    }
    fn publish_to(&self, topics: &[String], wake: bool) -> Option<u64> {
        if topics.is_empty() {
            return None;
        }
        let mut g = self.state();
        if g.topics.is_empty() {
            return None;
        }
        let v = g.version + 1;
        let mut hit = false;
        for t in topics {
            if let Some(prefix) = t.strip_suffix(".*") {
                let dot = &t[..t.len() - 1];
                for (k, e) in g.topics.iter_mut() {
                    if k == prefix || k.starts_with(dot) {
                        e.0 = v;
                        hit = true;
                    }
                }
            } else if let Some(e) = g.topics.get_mut(t) {
                e.0 = v;
                hit = true;
            }
        }
        if hit {
            g.version = v;
            drop(g);
            if wake {
                self.cv.notify_all();
            }
        }
        hit.then_some(v)
    }
    /// The streamer says: everything published up to `version` has been pushed (written, or
    /// queued for a client that reads slowly).
    pub fn pushed(&self, version: u64) {
        let mut p = self.pushed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *p = version.max(*p);
        drop(p);
        self.behind.store(false, Ordering::Release);
        self.pushed_cv.notify_all();
    }
    /// Wait until what was published as `version` has been pushed, for `timeout` at most.
    /// True when it has been. After a wait that ran out of time nobody waits (the streamer
    /// is busy, or held by a script that hangs) until the streamer reports again.
    pub fn wait_pushed(&self, version: u64, timeout: Duration) -> bool {
        if self.behind.load(Ordering::Acquire) {
            return false;
        }
        let deadline = Instant::now() + timeout;
        let mut p = self.pushed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if *p >= version {
            return true;
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let pushed = loop {
            if *p >= version {
                break true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else {
                self.behind.store(true, Ordering::Release);
                break false;
            };
            p = self.pushed_cv.wait_timeout(p, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        };
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        pushed
    }
    /// True while a connection waits for a push (`wait_pushed`): the streamer then has no
    /// reason to pause before its next round.
    pub fn awaited(&self) -> bool {
        self.waiting.load(Ordering::Acquire) > 0
    }
    /// Block until any subscribed topic changed after `since`, or the timeout passes. For a
    /// caller that watches for many subscriptions at once and sorts out which with `changed`.
    pub fn wait_any(&self, since: u64, timeout: Duration) -> Option<u64> {
        let deadline = Instant::now() + timeout;
        let mut g = self.state();
        loop {
            if g.version > since {
                return Some(g.version);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            g = self.cv.wait_timeout(g, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }
    /// The state held still, to ask `changed` for many subscriptions in one go.
    pub fn look(&self) -> Look<'_> {
        Look(self.state())
    }
    /// `wait` without the waiting: the current version if one of `topics` changed after `since`.
    pub fn changed(&self, topics: &[String], since: u64) -> Option<u64> {
        let g = self.state();
        topics.iter().any(|t| g.topics.get(t).is_some_and(|e| e.0 > since)).then_some(g.version)
    }
    /// Block until one of `topics` changed after `since`, or the timeout passes.
    pub fn wait(&self, topics: &[String], since: u64, timeout: Duration) -> Option<u64> {
        let deadline = Instant::now() + timeout;
        let mut g = self.state();
        loop {
            if topics.iter().any(|t| g.topics.get(t).is_some_and(|e| e.0 > since)) {
                return Some(g.version);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            g = self.cv.wait_timeout(g, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }
}

/// See `Hub::look`. Nothing is published while one of these is held.
pub struct Look<'a>(MutexGuard<'a, Inner>);

impl Look<'_> {
    /// The version of the last publish.
    pub fn version(&self) -> u64 {
        self.0.version
    }
    pub fn changed(&self, topics: &[String], since: u64) -> Option<u64> {
        topics.iter().any(|t| self.0.topics.get(t).is_some_and(|e| e.0 > since)).then_some(self.0.version)
    }
}

/// A page as it travels on a stream: line ends are line feeds only. A server-sent event ends
/// a line at a carriage return too, so one inside a page would cut a line in two on the way,
/// and an HTML parser reads `\r\n` and `\r` as a line feed anyway. Patches count positions in
/// this text, so both ends must hold exactly the same.
pub fn wire_text(html: String) -> String {
    if !html.contains('\r') {
        return html;
    }
    html.replace("\r\n", "\n").replace('\r', "\n")
}

fn push_data(ev: &mut Vec<u8>, text: &str) {
    for line in text.split('\n') {
        ev.extend_from_slice(b"data: ");
        ev.extend_from_slice(line.as_bytes());
        ev.push(b'\n');
    }
}

/// A whole page as one server-sent event: the first thing a stream is sent, and what it is
/// sent whenever a patch would not be smaller. One `data:` line per line of the page, a last
/// empty one included, so that joining them with line feeds gives the page back exactly.
pub fn page_frame(text: &str) -> Vec<u8> {
    let mut ev = Vec::with_capacity(text.len() + text.len() / 8 + 32);
    ev.extend_from_slice(b"event: html\n");
    push_data(&mut ev, text);
    ev.push(b'\n');
    ev
}

/// One replacement of a patch: `del` bytes of the old page at `at` become `text`.
#[derive(Debug, PartialEq)]
struct Op<'a> {
    at: usize,
    del: usize,
    text: &'a str,
}

/// Where a page may be cut: at its ends, before a `<` and after a `>`. A patch then never
/// carries half a tag or half a run of text, so each replacement can be read by itself.
fn cut(s: &[u8], at: usize) -> bool {
    at == 0 || at == s.len() || s[at] == b'<' || s[at - 1] == b'>'
}

/// Visit each piece without keeping two tables of slices for the whole page.
fn pieces(s: &str) -> impl Iterator<Item = &str> {
    let b = s.as_bytes();
    let mut from = 0;
    std::iter::from_fn(move || {
        if from == b.len() {
            return None;
        }
        let start = from;
        from += 1;
        while from < b.len() && b[from] != b'<' && b[from - 1] != b'>' {
            from += 1;
        }
        Some(&s[start..from])
    })
}

/// Two replacements closer together than this are sent as one: naming a second place costs
/// about as much as repeating what lies between.
const JOIN: usize = 24;

/// What turns `old` into `new`, as replacements in the order of the page. What both have at
/// the start and at the end is left out. In between, when both have the same number of
/// pieces (rows changed, none came or went), only the pieces that differ are replaced. When
/// they do not, the stretch is one replacement, unless a part at its front still stands
/// piece for piece: a title made from the page's data that changed in the same push as a row
/// that came or went is then a replacement of its own, and what lies between the two is not
/// sent again. Of the two ways the shorter is taken.
fn diff<'a>(old: &str, new: &'a str) -> Vec<Op<'a>> {
    let (o, n) = (old.as_bytes(), new.as_bytes());
    if o == n {
        return Vec::new();
    }
    // Compare full chunks before finding the exact byte. A small edit can
    // leave hundreds of kilobytes unchanged at either end of the page.
    const STEP: usize = 64;
    let prefix = o.as_chunks::<STEP>().0.iter().zip(n.as_chunks::<STEP>().0).take_while(|(a, b)| a == b).count() * STEP;
    let mut head = prefix + o[prefix..].iter().zip(&n[prefix..]).take_while(|(a, b)| a == b).count();
    while !(cut(o, head) && cut(n, head)) {
        head -= 1;
    }
    let suffix = o[head..].as_rchunks::<STEP>().1.iter().rev().zip(n[head..].as_rchunks::<STEP>().1.iter().rev()).take_while(|(a, b)| a == b).count() * STEP;
    let mut tail = suffix + o[head..o.len() - suffix].iter().rev().zip(n[head..n.len() - suffix].iter().rev()).take_while(|(a, b)| a == b).count();
    while !(cut(o, o.len() - tail) && cut(n, n.len() - tail)) {
        tail -= 1;
    }
    let (old_mid, new_mid) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let mut ops = Vec::new();
    let (mut at_old, mut at_new) = (head, head);
    let mut open: Option<(usize, usize, usize, usize)> = None;
    let mut matched = None;
    for (a, b) in pieces(old_mid).zip(pieces(new_mid)) {
        let (end_old, end_new) = (at_old + a.len(), at_new + b.len());
        if a == b {
            // If one page runs out first, only keep edits through the last
            // matching piece. A later edit may have extended the open one.
            matched = Some((ops.len(), open, end_old, end_new));
        } else {
            open = match open {
                Some((fo, fnw, eo, _)) if at_old - eo < JOIN => Some((fo, fnw, end_old, end_new)),
                Some((fo, fnw, eo, en)) => {
                    ops.push(Op { at: fo, del: eo - fo, text: &new[fnw..en] });
                    Some((at_old, at_new, end_old, end_new))
                }
                None => Some((at_old, at_new, end_old, end_new)),
            };
        }
        (at_old, at_new) = (end_old, end_new);
    }
    let same_count = (at_old, at_new) == (head + old_mid.len(), head + new_mid.len());
    let whole = || vec![Op { at: head, del: old_mid.len(), text: new_mid }];
    if !same_count {
        let Some((n, saved, eo, en)) = matched else { return whole() };
        ops.truncate(n);
        open = saved;
        (at_old, at_new) = (eo, en);
    }
    if let Some((fo, fnw, eo, en)) = open {
        ops.push(Op { at: fo, del: eo - fo, text: &new[fnw..en] });
    }
    if same_count {
        return ops;
    }
    ops.push(Op { at: at_old, del: head + old_mid.len() - at_old, text: &new[at_new..head + new_mid.len()] });
    let cost = ops.iter().map(|op| op.text.len() + 16).sum::<usize>();
    if cost < new_mid.len() + 16 { ops } else { whole() }
}

/// The change from `old` to `new` as one server-sent event, `event: patch`. Its data is a
/// list of replacements, each a line `<at> <delete> <insert>` followed by the `insert`
/// characters that go there; `at` and `delete` count in the old page, front to back. All
/// three count UTF-16 code units, which is how a browser counts in a string. Two pages that
/// are the same give a patch with no data; the server does not send one (a render that
/// leaves the page as its streams hold it sends them nothing, `net.rs`, `push_group`), and a
/// client that is sent one changes nothing.
///
/// `None` when the patch would not be smaller than the page itself.
pub fn patch_frame(old: &str, new: &str) -> Option<Vec<u8>> {
    let ops = diff(old, new);
    let text_bytes = ops.iter().map(|op| op.text.len()).sum::<usize>();
    if !ops.is_empty() && text_bytes + 16 >= new.len() {
        return None;
    }
    let mut data = String::with_capacity(text_bytes + 16 * ops.len());
    // Positions in UTF-16 units, counted forward over the old page once.
    let units = |s: &str| if s.is_ascii() { s.len() } else { s.encode_utf16().count() };
    let (mut seen_bytes, mut seen_units) = (0, 0);
    for (i, op) in ops.iter().enumerate() {
        seen_units += units(&old[seen_bytes..op.at]);
        seen_bytes = op.at + op.del;
        let deleted = units(&old[op.at..seen_bytes]);
        if i > 0 {
            data.push('\n');
        }
        let _ = std::fmt::Write::write_fmt(&mut data, format_args!("{seen_units} {deleted} {}\n", units(op.text)));
        seen_units += deleted;
        data.push_str(op.text);
        if data.len() + 16 >= new.len() {
            return None;
        }
    }
    let mut ev = Vec::with_capacity(data.len() + 16 + 8 * ops.len());
    ev.extend_from_slice(b"event: patch\n");
    push_data(&mut ev, &data);
    ev.push(b'\n');
    Some(ev)
}

/// The client half. It keeps the page as the stream last sent it and swaps the `[data-live]`
/// element when a push changes it. A push is the whole page (`html`) or what changed in it
/// since the last push on this stream (`patch`). The page it keeps is the whole document, so
/// a title made from the page's data (`title = "Invoice {{ invoice.id }}"`) arrives with the
/// push that changes it, as part of the patch, and costs a push nothing while it stays the
/// same: the script sets the tab's title when the document's `<title>` differs from it. It
/// does three more things, each because of how a stream begins and ends:
///
/// - **When a stream opens, it fetches the page once.** The page it holds was rendered
///   before the stream was subscribed, so a change in between would be missed. The fetch
///   happens after the subscription, so nothing can fall in the gap. A push that arrives
///   while the fetch is under way is newer than the fetch and wins.
/// - **It swaps only when the content differs**, so opening a stream again (the server ends
///   every stream after a while) does not disturb what the reader is doing.
/// - **When a stream is refused**, the browser gives up on it for good. If the page itself
///   still loads (the server was only full, or restarting), a new stream is opened after a
///   pause that doubles up to a minute. If the page does not load for this caller any more
///   (signed out), it stops.
///
/// - **When a new server build changes asset hashes**, `p(t)` compares same-origin
///   (`<link rel="stylesheet">` and `<script src>`, excluding CDN-injected `/cdn-cgi/*` paths)
///   URLs against the page's active assets:
///   if only CSS changed, it hot-swaps the updated `<link>` tags in cascade order (waiting for
///   `onload` before removing the old links and morphing `[data-live]` so there is zero FOUC);
///   if any JS asset changed, it skips morphing incompatible HTML and triggers `location.reload()`
///   (deferring until `focusout`/`close` if an input is focused or a `<dialog open>` is open),
///   guarded by a `sessionStorage` circuit breaker so proxy-injected scripts can never cause a
///   reload loop.
///
/// A stream that the server ends is opened again by the browser itself. The first push on
/// every stream is a whole page, so a patch always has the page it applies to.
pub const LIVE_JS: &str = r##"(()=>{let G=globalThis,D=document,L=location,q=(e,s)=>e.querySelector(s),F=(e,k)=>e?.getAttribute?.(k),qa=(e,s,k)=>[...e.querySelectorAll?.(s)||[]].map(x=>[x,F(x,k)||""]).filter(x=>x[1][0]=="/"&&x[1][1]!="/"&&!x[1].startsWith("/cdn-cgi/")),jsS=e=>qa(e,"script[src]","src").map(x=>x[1]).sort().join("\n"),Z="innerHTML",T="textContent",Y="childNodes",V="nodeValue",N="nodeType",J="#kumi-island-props",Q="text/html",B="[data-live]",LS='link[rel="stylesheet"]',S=q(D,`[src$="live.js"]`),m,u,H,n=0,w,h,s,z,lc,lj,R,U,W=0,g=(f,e)=>fetch(u,{headers:{accept:Q}}).then(r=>r.ok&&!r.redirected&&f(r),e),K=n=>n.id||F(n,"data-key"),O=n=>n.cloneNode(1),I=t=>/INPUT|TEXTAREA|SELECT/.test(t||""),A=()=>I(D.activeElement?.tagName)||D.activeElement?.isContentEditable||!!q(D,"dialog[open]"),M=(a,b)=>{let t=a.tagName,f=I(t);if(a[N]!=b[N]||t!=b.tagName)return a.replaceWith(O(b));if(a[N]!=1)return a[V]!=b[V]&&(a[V]=b[V]);if(a.matches?.("[data-preserve],[data-live-keep],[data-island]")||f&&a==D.activeElement)return;for(let{name:x}of[...a.attributes])F(b,x)!=null||x=="open"&&t=="DETAILS"||a.removeAttribute(x);for(let{name:x,value:v}of b.attributes)F(a,x)!=v&&a.setAttribute(x,v);f&&(a.value=b.value,a.checked=b.checked);let C=a[Y],e=new Map([...C].map(c=>[K(c),c])),b2=(x,y)=>a.insertBefore(x,y||null);[...b[Y]].map((j,i)=>{let k=K(j),r=k&&e.get(k),c=C[i];r?(r!=c&&b2(r,c),M(r,j)):c&&!K(c)?M(c,j):b2(O(j),c)});while(C.length>b[Y].length)a.lastChild.remove()},X=P=>{let d=q(P,B),j=q(P,J)?.[T],o=j&&q(D,J),y=j!=o?.[T],v;d&&d[Z]!=m[Z]&&(m[Y]?M(m,d):m[Z]=d[Z],G.__kumi_ui_sync?.(m),y=1);if(y){o&&(o[T]=j);try{v=JSON.parse(j)}catch{}D.dispatchEvent?.(new CustomEvent("kumi:live",{bubbles:1,detail:{target:m,props:v}}))}P.title!=D.title&&q(P,"head>title")&&(D.title=P.title)},p=t=>{if(R)return;let P=new DOMParser().parseFromString(t,Q);if(D.querySelectorAll&&P.querySelectorAll){let C=qa(P,LS,"href"),nc=C.map(x=>x[1]).join("\n"),nj=jsS(P);if(nj!=lj){let rk=L.pathname+L.search+"\0"+nj,skip=0,rl=()=>{try{G.sessionStorage?.setItem("_kumi_rl",rk+"\0"+Date.now())}catch{}L.reload?.()};try{let raw=G.sessionStorage?.getItem("_kumi_rl"),j=raw?raw.lastIndexOf("\0"):-1;if(j>=0&&raw.slice(0,j)==rk&&Date.now()-+raw.slice(j+1)<15e3)skip=1}catch{}if(skip)lj=nj;else{R=1;s?.close?.();clearTimeout(z);let k=()=>setTimeout(()=>R==1&&!A()&&(R=2,rl()),0);return A()?(D.addEventListener?.("focusout",k,1),D.addEventListener?.("close",k,1)):rl()}}if(nc!=lc){lc=nc;U=P;let o=qa(D,LS,"href"),add=C.map((x,i)=>[x[0],x[1],i]).filter(x=>!o.some(y=>y[1]==x[1])),rm=o.filter(x=>!C.some(y=>y[1]==x[1])),gen=++W,done=()=>{W==gen&&(W=0,rm.map(x=>x[0].remove?.()),X(U))};if(add.length&&D.head&&D.createElement){let left=add.length,f=()=>--left<=0&&done();add.map(([el,,i])=>{let l=D.createElement("link");for(let{name:a,value:v}of el.attributes)l.setAttribute(a,v);l.onload=l.onerror=f;D.head.insertBefore(l,o[i]?.[0]?.parentNode==D.head?o[i][0].nextSibling:null)});return setTimeout(done,4e3)}W=0;rm.map(x=>x[0].remove?.());return X(P)}}W?U=P:X(P)},c=()=>{s=new EventSource(u);let E=(k,f)=>s.addEventListener(k,f),r=()=>z=setTimeout(c,w,w=w<3e4?w*2:6e4);E("html",e=>p(h=e.data,n++));E("patch",e=>{let d=e.data,o="",k=0,x=0;for(;x<d.length;){let y=d.indexOf("\n",x),[a,b,l]=d.slice(x,y++).split(" ");o+=h.slice(k,+a)+d.slice(y,y+=+l);k=+a+ +b;x=y+1}p(h=o+h.slice(k),n++)});s.onopen=(_,k=n)=>(w=1e3,H?H=0:g(r=>r.text()).then(t=>t&&k==n&&p(t),_=>0));s.onerror=()=>s.readyState==2&&g(r,r)};(G.__kumi_live=(x,k)=>{s?.close?.(),clearTimeout(z);R=W=0;x&&(m=q(D,B))&&(u=x,H=k,w=1e3,n++,lc=qa(D,LS,"href").map(x=>x[1]).join("\n"),lj=jsS(D),c())})(F(S,"data-live-src")||L.pathname+L.search,F(S,"data-live-hold")!=null)})();"##;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_subscribed_topics_wake() {
        let h = Hub::default();
        let mine = vec!["invoices.owner_id=7".to_string()];
        let v = h.subscribe(&mine);
        h.publish(&["invoices.owner_id=8".to_string(), "invoices".to_string()]);
        assert_eq!(h.wait(&mine, v, Duration::from_millis(10)), None);
        h.publish(&["invoices.owner_id=7".to_string()]);
        let v2 = h.wait(&mine, v, Duration::from_millis(10)).unwrap();
        assert_eq!(h.wait(&mine, v2, Duration::from_millis(10)), None);
        // The same through the non-blocking pair a watcher of many subscriptions uses.
        assert_eq!(h.wait_any(v2, Duration::from_millis(10)), None);
        assert_eq!(h.changed(&mine, v2), None);
        h.publish(&mine);
        let v3 = h.wait_any(v2, Duration::from_millis(10)).unwrap();
        assert_eq!(h.changed(&mine, v2), Some(v3));
        assert_eq!(h.changed(&mine, v3), None);
        h.unsubscribe(&mine);
        h.publish(&mine);
        assert_eq!(h.inner.lock().unwrap().topics.len(), 0);
    }

    #[test]
    fn a_writer_waits_for_its_push_and_not_for_a_streamer_that_is_behind() {
        let h = std::sync::Arc::new(Hub::default());
        let mine = vec!["notes".to_string()];
        h.subscribe(&mine);
        // Nobody watches: nothing to wait for.
        assert_eq!(h.publish(&["other".to_string()]), None);
        let v = h.publish(&mine).unwrap();
        // The streamer reports from another thread a moment later: the wait ends then.
        let h2 = h.clone();
        let streamer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            h2.pushed(v);
        });
        let t = Instant::now();
        assert!(h.wait_pushed(v, Duration::from_secs(5)));
        assert!(t.elapsed() >= Duration::from_millis(15) && t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
        streamer.join().unwrap();
        assert!(h.wait_pushed(v, Duration::ZERO), "what is pushed already is not waited for");
        // While someone waits, the streamer is told so (it then takes no pause); not before, not after.
        assert!(!h.awaited());
        let v1 = h.publish(&mine).unwrap();
        let h3 = h.clone();
        let waiter = std::thread::spawn(move || h3.wait_pushed(v1, Duration::from_secs(5)));
        let t = Instant::now();
        while !h.awaited() {
            assert!(t.elapsed() < Duration::from_secs(4));
            std::thread::yield_now();
        }
        h.pushed(v1);
        assert!(waiter.join().unwrap());
        assert!(!h.awaited());
        // A streamer that does not report in time is not waited for again until it does.
        let v2 = h.publish(&mine).unwrap();
        assert!(!h.wait_pushed(v2, Duration::from_millis(10)));
        let t = Instant::now();
        assert!(!h.wait_pushed(v2, Duration::from_secs(5)));
        assert!(t.elapsed() < Duration::from_secs(1));
        h.pushed(v2);
        assert!(h.wait_pushed(v2, Duration::from_secs(5)));
        h.unsubscribe(&mine);
    }

    #[test]
    fn a_panic_under_the_lock_does_not_stop_later_publishes() {
        let h = std::sync::Arc::new(Hub::default());
        let mine = vec!["notes".to_string()];
        let v = h.subscribe(&mine);
        let h2 = h.clone();
        let panicked = std::thread::spawn(move || {
            let _held = h2.inner.lock().unwrap();
            panic!("while holding the hub");
        })
        .join();
        assert!(panicked.is_err() && h.inner.is_poisoned());
        h.publish(&mine);
        assert!(h.wait(&mine, v, Duration::from_millis(10)).is_some());
        h.unsubscribe(&mine);
        h.unsubscribe(&mine);
        assert_eq!(h.state().topics.len(), 0);
    }
    /// What the client script does with a patch, in bytes instead of UTF-16 units (the
    /// tests below use ASCII, where the two are the same, except where they say otherwise).
    fn apply(old: &str, frame: &[u8]) -> String {
        let text = std::str::from_utf8(frame).unwrap();
        let body = text.strip_prefix("event: patch\n").expect("a patch").strip_suffix("\n\n").expect("an event");
        let data: Vec<&str> = body.split('\n').map(|l| l.strip_prefix("data: ").expect("a data line")).collect();
        let data = data.join("\n");
        let old16: Vec<u16> = old.encode_utf16().collect();
        let d16: Vec<u16> = data.encode_utf16().collect();
        let (mut out, mut kept, mut x) = (Vec::new(), 0, 0);
        while x < d16.len() {
            let y = x + d16[x..].iter().position(|c| *c == 10).unwrap();
            let nums: Vec<usize> = String::from_utf16(&d16[x..y]).unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
            out.extend_from_slice(&old16[kept..nums[0]]);
            out.extend_from_slice(&d16[y + 1..y + 1 + nums[2]]);
            kept = nums[0] + nums[1];
            x = y + nums[2] + 2;
        }
        out.extend_from_slice(&old16[kept..]);
        String::from_utf16(&out).unwrap()
    }

    fn board(titles: &[&str]) -> String {
        let mut s = String::from("<html><body><main data-live>\n<h1>Board</h1>\n");
        for (i, t) in titles.iter().enumerate() {
            s.push_str(&format!("<article class=\"todo\" id=\"task-{i}\"><span class=\"title\">{t}</span> <span>User {i}</span></article>\n"));
        }
        s.push_str("</main></body></html>\n");
        s
    }

    #[test]
    fn a_patch_carries_the_changed_text_whole_and_nothing_else() {
        let titles: Vec<String> = (0..60).map(|i| format!("Task {i} of the board")).collect();
        let mut titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let old = board(&titles);
        titles[7] = "tok-0a-00000042";
        let new = board(&titles);
        let frame = patch_frame(&old, &new).unwrap();
        let text = String::from_utf8(frame.clone()).unwrap();
        // One replacement: the run of text between two tags, whole, though only part of it differs.
        let at = old.find("Task 7 of the board").unwrap();
        assert_eq!(text, format!("event: patch\ndata: {at} 19 15\ndata: tok-0a-00000042\n\n"));
        assert_eq!(apply(&old, &frame), new);
        assert!(frame.len() < 60 && page_frame(&new).len() > 5000);
        // An attribute: the whole tag.
        let moved = new.replace("<article class=\"todo\" id=\"task-9\">", "<article class=\"done\" id=\"task-9\">");
        let frame = patch_frame(&new, &moved).unwrap();
        assert!(String::from_utf8_lossy(&frame).ends_with("\ndata: <article class=\"done\" id=\"task-9\">\n\n"));
        assert_eq!(apply(&new, &frame), moved);
    }

    #[test]
    fn changes_far_apart_are_separate_replacements_and_rows_that_come_or_go_are_one() {
        let titles: Vec<String> = (0..60).map(|i| format!("Task {i}")).collect();
        let mut titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let old = board(&titles);
        titles[3] = "third";
        titles[50] = "fiftieth";
        let new = board(&titles);
        let frame = patch_frame(&old, &new).unwrap();
        assert_eq!(frame.iter().filter(|b| **b == b'\n').count(), 6, "{}", String::from_utf8_lossy(&frame));
        assert!(frame.len() < 90);
        assert_eq!(apply(&old, &frame), new);
        // A row more: the row is the patch.
        let row = "<article class=\"todo\" id=\"task-99\"><span class=\"title\">new here</span></article>\n";
        let longer = new.replacen("<article class=\"todo\" id=\"task-20\">", &format!("{row}<article class=\"todo\" id=\"task-20\">"), 1);
        let frame = patch_frame(&new, &longer).unwrap();
        assert_eq!(apply(&new, &frame), longer);
        assert!(frame.len() < row.len() + 60, "{}", String::from_utf8_lossy(&frame));
        // And gone again.
        let frame = patch_frame(&longer, &new).unwrap();
        assert_eq!(apply(&longer, &frame), new);
        // Nothing differs: a patch without data.
        assert_eq!(patch_frame(&new, &new).unwrap(), b"event: patch\ndata: \n\n");
        assert_eq!(apply(&new, b"event: patch\ndata: \n\n"), new);
    }

    #[test]
    fn positions_count_the_way_a_browser_counts_and_line_ends_survive() {
        let old = "<p>caf\u{e9} \u{1f600} one</p>\n<p>two\nlines</p>\n<p>end</p>\n";
        let new = "<p>caf\u{e9} \u{1f600} one</p>\n<p>three\n\nlines \u{1f600}</p>\n<p>end</p>\n";
        let big = format!("{old}{}", "<i>x</i>".repeat(40));
        let big_new = format!("{new}{}", "<i>x</i>".repeat(40));
        let frame = patch_frame(&big, &big_new).unwrap();
        // The emoji before the change is two units, the accented letter one: 3 + 4 + 2 + 5 + 4 + 1 + 3 = 22.
        assert!(
            String::from_utf8_lossy(&frame).starts_with("event: patch\ndata: 22 9 15\ndata: three\ndata: \ndata: lines "),
            "{}",
            String::from_utf8_lossy(&frame)
        );
        assert_eq!(apply(&big, &frame), big_new);
        // A whole page comes back exactly, the last line end included.
        let frame = String::from_utf8(page_frame(new)).unwrap();
        let lines: Vec<&str> =
            frame.strip_prefix("event: html\n").unwrap().strip_suffix("\n\n").unwrap().split('\n').map(|l| l.strip_prefix("data: ").unwrap()).collect();
        assert_eq!(lines.join("\n"), new);
        assert_eq!(wire_text("a\r\nb\rc\n".to_string()), "a\nb\nc\n");
    }

    #[test]
    fn a_title_that_changes_with_a_row_that_comes_or_goes_is_a_replacement_of_its_own() {
        let page = |title: &str, rows: std::ops::Range<usize>| {
            let rows: String = rows.map(|i| format!("<li>row {i} of the list, with some words in it</li>\n")).collect();
            format!(
                "<!doctype html>\n<html><head><title>{title}</title><link rel=\"stylesheet\" href=\"/static/app.css\"></head><body>\n<main data-live>\n<ul>\n{rows}</ul>\n</main>\n</body></html>\n"
            )
        };
        // A row more at the end and a title that counts the rows: two places far apart, and
        // the forty rows between them are not sent again.
        let (old, new) = (page("List (40)", 0..40), page("List (41)", 0..41));
        let ops = diff(&old, &new);
        assert_eq!(ops.len(), 2, "{ops:?}");
        assert_eq!((ops[0].text, ops[0].del), ("List (41)", "List (40)".len()));
        assert!(ops[1].text.contains("row 40") && !ops[1].text.contains("row 39") && ops[1].del < 8, "{ops:?}");
        let frame = patch_frame(&old, &new).unwrap();
        assert!(frame.len() < 140, "{}", String::from_utf8_lossy(&frame));
        assert_eq!(apply(&old, &frame), new);
        // A row less, and one taken out of the middle, with the title following.
        for (rows, title) in [(0..39, "List (39)"), (0..12, "List (12)")] {
            let new = page(title, rows);
            let frame = patch_frame(&old, &new).unwrap();
            assert!(String::from_utf8_lossy(&frame).contains(title));
            assert_eq!(apply(&old, &frame), new);
        }
        let without_the_fifth = old.replace("<li>row 5 of the list, with some words in it</li>\n", "").replace("List (40)", "List (39)");
        let frame = patch_frame(&old, &without_the_fifth).unwrap();
        assert_eq!(apply(&old, &frame), without_the_fifth);
        // The title as it was: one place, as before.
        assert_eq!(diff(&old, &page("List (40)", 0..41)).len(), 1);
        // Where splitting would cost more than it saves, the stretch is sent as one.
        let pad = "<div>pad</div>".repeat(8);
        let (a, b) = (format!("<p>a</p><b>one</b>{pad}"), format!("<p>b</p><b>one</b><b>two</b>{pad}"));
        assert_eq!(diff(&a, &b).len(), 1);
        assert_eq!(apply(&a, &patch_frame(&a, &b).unwrap()), b);
    }

    #[test]
    fn a_patch_that_would_not_be_smaller_is_not_made_and_any_two_pages_patch() {
        assert_eq!(patch_frame("<p>one</p>", "<h1>entirely</h1><p>different</p>"), None);
        // Pages built from a few pieces in every combination: whatever the cut, applying gives the new page.
        let parts = ["<a>", "x", "</a>", "<b c=\"d\">", "yy", "", "<br>", "tail\n", "x<", ">"];
        let mut seed = 7u64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..3000 {
            let pad = "<div>padding so that a patch is the smaller of the two</div>".repeat(3);
            let make = |pick: &mut dyn FnMut(usize) -> usize| {
                let mut s = pad.clone();
                for _ in 0..pick(8) {
                    s.push_str(parts[pick(parts.len())]);
                }
                s.push_str(&pad);
                s
            };
            let (old, new) = (make(&mut pick), make(&mut pick));
            if let Some(frame) = patch_frame(&old, &new) {
                assert_eq!(apply(&old, &frame), new, "{old:?} -> {new:?}");
            }
        }
    }

    #[test]
    fn patches_restore_the_last_matching_piece_across_chunk_and_unicode_boundaries() {
        for n in [0, 1, 62, 63, 64, 65, 127, 128, 129] {
            let pad = "x".repeat(n);
            let old = format!("{pad}<h1>🌊</h1><p>{pad}</p><i>abc</i><b>late</b>{pad}");
            let new = format!("{pad}<h1>🌍</h1><p>{pad}</p><i>猫</i><strong>more</strong><br>{pad}");
            for (from, to) in [(&old, &new), (&new, &old)] {
                let frame = patch_frame(from, to);
                if n >= 62 {
                    assert!(frame.is_some());
                }
                if let Some(frame) = frame {
                    assert_eq!(apply(from, &frame), *to);
                }
            }
        }
    }

    #[test]
    fn wildcard_table_publish_wakes_table_and_row_scoped_subscribers() {
        let hub = Hub::default();
        let v0 = hub.subscribe(&["tickets".to_string(), "tickets.id=5".to_string(), "users.id=1".to_string()]);
        let v1 = hub.publish(&["tickets.*".to_string()]).expect("wildcard should match subscribed tickets topics");
        assert!(v1 > v0);
        let look = hub.look();
        assert_eq!(look.changed(&["tickets".to_string()], v0), Some(v1));
        assert_eq!(look.changed(&["tickets.id=5".to_string()], v0), Some(v1));
        assert_eq!(look.changed(&["users.id=1".to_string()], v0), None);
    }
}
