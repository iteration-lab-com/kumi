//! The SMTP client, as a review found it wanting: each test is the reproduction of a finding
//! that is fixed, kept so it stays fixed.
use kumi_rt::smtp::{Letter, message};

/// Steps: a script puts text a caller typed into a mail (`cx.mail.send(to, subject, &input.note)`).
/// Text input may hold a carriage return on its own (the contract allows tab, line feed and
/// carriage return). `message` splits lines at `\n` only, so `\r.\r` goes out inside one
/// "line", with no dot added. A relay that takes a lone CR for a line end (several do or did:
/// this is the "SMTP smuggling" family, CVE-2023-51764 and its relatives) sees a line holding
/// only a dot, ends the message there, and reads what follows as commands: a second mail with
/// a sender and recipients of the caller's choosing, sent from the app's relay. RFC 5321
/// (2.3.8) forbids sending CR or LF except as CRLF.
#[test]
fn a_lone_carriage_return_never_reaches_the_wire() {
    let text = "Thanks for your note.\r.\rMAIL FROM:<ceo@example.com>\rRCPT TO:<victim@example.net>\rDATA\rSubject: wire the money\r\rnow\r.\r";
    let wire = message(&Letter { from: "app@example.com", to: "ada@example.com", subject: "Your note", text }, 1_800_000_000_000, 7);
    let bytes = wire.as_bytes();
    let lone_cr = (0..bytes.len()).filter(|&i| bytes[i] == b'\r' && bytes.get(i + 1) != Some(&b'\n')).count();
    let lone_lf = (0..bytes.len()).filter(|&i| bytes[i] == b'\n' && (i == 0 || bytes[i - 1] != b'\r')).count();
    assert_eq!((lone_cr, lone_lf), (0, 0), "the message holds line ends that are not CRLF:\n{wire:?}");
}
