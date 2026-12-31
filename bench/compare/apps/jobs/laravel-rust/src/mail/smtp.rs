//! A mail transport that speaks SMTP: one message per connection, no TLS and no sign-in, plain
//! text only. The framework bundles no SMTP transport and gives this trait for adding one.
use laravel::mail::{Email, SentMessage, Transport};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

pub struct SmtpTransport {
    pub host: String,
    pub port: u16,
}

impl Transport for SmtpTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let stream = TcpStream::connect((self.host.as_str(), self.port)).await?;
        let mut server = BufReader::new(stream);

        expect(&mut server, "220").await?;
        command(&mut server, "EHLO localhost", "250").await?;
        command(&mut server, &format!("MAIL FROM:<{}>", email.from().email()), "250").await?;
        for recipient in email.to().iter().chain(email.cc()).chain(email.bcc()) {
            command(&mut server, &format!("RCPT TO:<{}>", recipient.email()), "250").await?;
        }
        command(&mut server, "DATA", "354").await?;
        server.get_mut().write_all(message(email).as_bytes()).await?;
        expect(&mut server, "250").await?;
        command(&mut server, "QUIT", "221").await?;

        Ok(SentMessage::new(email.id()))
    }
}

/// The message as it goes over the wire: its headers, an empty line, the text, and the final dot.
fn message(email: &Email) -> String {
    let addresses = |list: &[laravel::mail::Address]| list.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let mut out = format!("From: {}\r\nTo: {}\r\n", email.from(), addresses(email.to()));
    if !email.cc().is_empty() {
        out.push_str(&format!("Cc: {}\r\n", addresses(email.cc())));
    }
    out.push_str(&format!("Subject: {}\r\nMessage-ID: <{}@localhost>\r\n", encoded(email.subject()), email.id()));
    for (name, value) in email.headers() {
        out.push_str(&format!("{name}: {}\r\n", encoded(value)));
    }
    out.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n");
    for line in email.text().unwrap_or_default().lines() {
        // A line that starts with a dot gets a second one, so that it is not read as the end.
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str(".\r\n");
    out
}

/// A header's text: as it is when it is ASCII, as an encoded word (RFC 2047, base64) otherwise.
fn encoded(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return text.to_owned();
    }
    let mut out = String::from("=?UTF-8?B?");
    for chunk in text.as_bytes().chunks(3) {
        let bits = chunk.iter().fold(0_u32, |bits, byte| bits << 8 | u32::from(*byte)) << (8 * (3 - chunk.len()));
        for place in 0..4 {
            if place <= chunk.len() {
                out.push(ALPHABET[(bits >> (18 - 6 * place) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out.push_str("?=");
    out
}

async fn command(server: &mut BufReader<TcpStream>, line: &str, code: &str) -> laravel::Result<()> {
    server.get_mut().write_all(format!("{line}\r\n").as_bytes()).await?;

    expect(server, code).await
}

/// Read one answer, which may have several lines (`250-` and then `250 `), and check its code.
async fn expect(server: &mut BufReader<TcpStream>, code: &str) -> laravel::Result<()> {
    loop {
        let mut line = String::new();
        if server.read_line(&mut line).await? == 0 {
            return Err(laravel::Error::msg("the mail server closed the connection"));
        }
        if !line.starts_with(code) {
            return Err(laravel::Error::msg(format!("the mail server answered `{}`, expected {code}", line.trim_end())));
        }
        if line.as_bytes().get(3) != Some(&b'-') {
            return Ok(());
        }
    }
}
