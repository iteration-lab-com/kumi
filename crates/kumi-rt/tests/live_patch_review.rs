//! Live pages on the wire, end to end through the browser's own script (fourth review,
//! 2026-12-05). The server's frames (`live::page_frame`, `live::patch_frame`) for runs of
//! generated pages are written out as the stream a browser would get, read by a
//! server-sent-events reader written here from the standard, and handed to the script the
//! server gives browsers (`live::LIVE_JS`), run in Node. After every event the page the
//! script holds must be the page the server rendered, to the character.
//!
//! The pages are made to be hard on the patch format: text that holds what a patch is made
//! of (`12 3 4` on a line of its own, `event: patch`, `data: `), lines that begin with a
//! space or a colon, empty lines, carriage returns, `<` and `>` inside attributes, text that
//! looks like tags, attributes of thousands of characters, and characters that are two
//! units to a browser and four bytes to the server.
//!
//!   cargo test -p kumi-rt --test live_patch_review -- --nocapture
mod fuzzkit;
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use fuzzkit::{below, pick};
use kumi_rt::json;
use kumi_rt::live::{LIVE_JS, page_frame, patch_frame, wire_text};
use kumi_rt::run::Rng;
use std::process::Command;

const PIECES: &[&str] = &[
    "<tr><td>Design</td><td>10</td></tr>",
    "<p>plain text</p>",
    "\n",
    "\n\n",
    "12 3 4\n",
    "\n0 0 0\n",
    "7 2 5\nabcde",
    "event: patch\n",
    "data: not a field\n",
    ": a comment line\n",
    " a line that begins with a space\n",
    "  \n",
    "retry: 1\n",
    "id: 9\n",
    "<a title=\"a > b < c\" href=\"/x?a=1&amp;b=2\">link</a>",
    "<input value='>>> <<<'>",
    "1 &lt; 2 and 3 &gt; 2",
    "</main><main data-live>",
    "<!-- a > comment < -->",
    "<script>if (a < b && c > d) { x = \"</p>\"; }</script>",
    "\u{1F600}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
    "caf\u{e9} na\u{ef}ve \u{65e5}\u{672c}",
    "\u{2028}\u{2029}\u{feff}",
    "a\r\nb\rc",
    "<td>",
    "</td>",
    ">",
    "<",
    "><",
    "",
];

fn a_piece(rng: &mut Rng) -> String {
    match below(rng, 14) {
        0 => format!("<div class=\"{}\">", "x".repeat(1 + below(rng, 6000))),
        1 => format!("<td>{}</td>", below(rng, 100_000)),
        2 => "\u{1F600}".repeat(1 + below(rng, 40)),
        _ => pick(rng, PIECES).to_string(),
    }
}

/// A page, and the pages it becomes: rows change, come and go, the title changes, nothing changes.
fn a_run_of_pages(rng: &mut Rng) -> Vec<String> {
    let mut rows: Vec<String> = (0..below(rng, 30)).map(|_| a_piece(rng)).collect();
    let mut title = format!("Invoice {}", below(rng, 100));
    let mut pages = Vec::new();
    for _ in 0..2 + below(rng, 8) {
        pages.push(format!("<html><head><title>{title}</title></head><body><main data-live>{}</main></body></html>", rows.concat()));
        for _ in 0..below(rng, 4) {
            let at = below(rng, rows.len() + 1);
            match below(rng, 6) {
                0 if at < rows.len() => rows[at] = a_piece(rng),
                1 if at < rows.len() => {
                    rows.remove(at);
                }
                2 => rows.insert(at, a_piece(rng)),
                3 => title = format!("Invoice {}", below(rng, 100)),
                4 if at < rows.len() => rows[at].push_str(&a_piece(rng)),
                _ => {}
            }
        }
        // Sometimes nothing is left of the page, or all of its rows are new.
        match below(rng, 24) {
            0 => rows.clear(),
            1 => rows = (0..1 + below(rng, 12)).map(|_| a_piece(rng)).collect(),
            _ => {}
        }
    }
    pages
}

/// What Node runs: a reader of server-sent events as the standard describes it (lines, the
/// fields `event` and `data`, one space after the colon dropped, an event at every empty
/// line, its data lines joined by line feeds, no event without a data line), the script
/// with stand-ins for the page, and the comparison.
const HARNESS: &str = r#"
const fs = require('fs');
const stream = fs.readFileSync(process.env.STREAM);
const expected = JSON.parse(fs.readFileSync(process.env.EXPECTED, 'utf8'));
let parsed = null;
globalThis.document = { title: '', querySelector: (q) => (q === '[data-live]' ? { innerHTML: '' } : null) };
globalThis.location = { pathname: '/page', search: '' };
globalThis.DOMParser = class { parseFromString(text) { parsed = text; return { title: '', querySelector: () => null }; } };
let source;
globalThis.EventSource = class { constructor() { this.handlers = {}; source = this; } addEventListener(name, f) { this.handlers[name] = f; } };
globalThis.fetch = () => new Promise(() => {});
globalThis.setTimeout = () => {};
eval(process.env.LIVE_JS);
if (stream.includes(13)) { console.error('the stream holds a carriage return'); process.exit(1); }
const text = new TextDecoder('utf-8', { fatal: true }).decode(stream);
let name = '', data = null, events = 0, run = 0, at = 0;
for (const line of text.split('\n')) {
  if (line === '') {
    if (data !== null) {
      if (name === 'run') { run++; at = 0; parsed = null; }
      else {
        source.handlers[name]({ data: data.join('\n') });
        const want = expected[run - 1][at++];
        if (parsed !== want) {
          const k = [...Array(Math.max(parsed.length, want.length)).keys()].find((i) => parsed[i] !== want[i]);
          console.error(`run ${run}, event ${at} (${name}): the script holds another page than the server rendered; they part at unit ${k}: ` + JSON.stringify(parsed.slice(Math.max(0, k - 30), k + 30)) + ' against ' + JSON.stringify(want.slice(Math.max(0, k - 30), k + 30)));
          process.exit(1);
        }
        events++;
      }
    }
    name = ''; data = null;
    continue;
  }
  if (line.startsWith(':')) continue;
  const colon = line.indexOf(':');
  const field = colon < 0 ? line : line.slice(0, colon);
  let value = colon < 0 ? '' : line.slice(colon + 1);
  if (value.startsWith(' ')) value = value.slice(1);
  if (field === 'event') name = value;
  else if (field === 'data') (data = data || []).push(value);
}
const all = expected.reduce((n, pages) => n + pages.length, 0);
if (events !== all) { console.error(`${events} events were read, and ${all} pages were sent`); process.exit(1); }
console.log('ok ' + events);
"#;

#[test]
fn the_browsers_script_holds_the_page_the_server_rendered_after_every_push() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-live-patch-{}", std::process::id())));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut stream, mut expected, mut patches, mut wholes) = (Vec::new(), String::from("["), 0, 0);
    let runs = fuzzkit::cases(400);
    let mut rng = Rng::new(fuzzkit::seed());
    for run in 0..runs {
        // A new stream begins with the whole page; `run` here stands for that.
        stream.extend_from_slice(b"event: run\ndata: \n\n");
        expected.push_str(if run == 0 { "[" } else { ",[" });
        let mut held: Option<String> = None;
        for (i, page) in a_run_of_pages(&mut rng).into_iter().enumerate() {
            let text = wire_text(page);
            let frame = match held.as_deref().and_then(|old| patch_frame(old, &text)) {
                Some(patch) => {
                    patches += 1;
                    patch
                }
                None => {
                    wholes += 1;
                    page_frame(&text)
                }
            };
            stream.extend_from_slice(&frame);
            if i > 0 {
                expected.push(',');
            }
            json::str_into(&mut expected, &text);
            held = Some(text);
        }
        expected.push(']');
    }
    expected.push(']');
    assert!(patches > runs && wholes >= runs, "{patches} patches and {wholes} whole pages: the generator makes too few of one");
    std::fs::write(dir.join("stream"), &stream).unwrap();
    std::fs::write(dir.join("expected.json"), &expected).unwrap();
    let run = Command::new("node")
        .arg("-e")
        .arg(HARNESS)
        .env("LIVE_JS", LIVE_JS)
        .env("STREAM", dir.join("stream"))
        .env("EXPECTED", dir.join("expected.json"))
        .output();
    let out = match run {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: Node is not installed, so the browser's script was not run on the generated pages ({e})");
            return;
        }
    };
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.trim() == format!("ok {}", patches + wholes), "seed {}: {said}", fuzzkit::seed());
    println!("{runs} runs of pages: {patches} patches and {wholes} whole pages, each applied by the browser's script and compared");
}
