#!/usr/bin/env python3
"""The mail sink of the jobs app (SPEC.md, "What the harness measures"): an SMTP server that takes every message.

    python3 sink.py PORT OUT

It listens on 127.0.0.1:PORT, speaks plain SMTP (no TLS, no sign-in), answers at once and sends
nothing on. For every message it appends one JSON line to OUT:

    {"ms": arrival (Unix milliseconds, when the text had arrived, before the answer),
     "mail_from": envelope sender, "rcpt_to": [envelope recipients],
     "from": From header, "to": To header, "subject": Subject, "x_account": X-Account or null,
     "body": the text, with line ends as "\\n" and none at the end}

Headers and text are decoded the way a mail reader would (encoded words, quoted-printable,
base64), so how a mail library chose to encode a message does not matter here.
Python 3 standard library only.
"""

import email
import email.policy
import json
import socketserver
import sys
import threading
import time


def parse(raw, mail_from, rcpt_to, ms):
    """One received message as the line the sink records."""
    m = email.message_from_bytes(raw, policy=email.policy.default)
    part = m.get_body(preferencelist=("plain",)) if m.is_multipart() else m
    try:
        body = part.get_content() if part is not None else ""
    except (LookupError, ValueError):
        body = raw.split(b"\r\n\r\n", 1)[-1].decode("utf-8", "replace")
    if isinstance(body, bytes):
        body = body.decode("utf-8", "replace")
    header = lambda name: None if m[name] is None else str(m[name]).strip()
    return {
        "ms": ms,
        "mail_from": mail_from,
        "rcpt_to": rcpt_to,
        "from": header("From"),
        "to": header("To"),
        "subject": header("Subject"),
        "x_account": header("X-Account"),
        "body": body.replace("\r\n", "\n").rstrip("\n"),
    }


def angle(arg):
    """`<a@b.c> SIZE=10` -> `a@b.c`."""
    arg = arg.strip()
    if arg.startswith("<") and ">" in arg:
        return arg[1 : arg.index(">")]
    return arg.split(" ")[0]


class Session(socketserver.StreamRequestHandler):
    def reply(self, text):
        self.wfile.write(text.encode() + b"\r\n")
        self.wfile.flush()

    def handle(self):
        mail_from, rcpt_to = None, []
        try:
            self.reply("220 sink ESMTP")
            while True:
                line = self.rfile.readline()
                if not line:
                    return
                command = line.decode("utf-8", "replace").rstrip("\r\n")
                verb, _, arg = command.partition(" ")
                verb = verb.upper()
                if verb in ("EHLO", "LHLO"):
                    self.reply("250-sink\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250 SIZE 10485760")
                elif verb == "HELO":
                    self.reply("250 sink")
                elif verb == "MAIL":
                    mail_from, rcpt_to = angle(arg.partition(":")[2]), []
                    self.reply("250 ok")
                elif verb == "RCPT":
                    rcpt_to.append(angle(arg.partition(":")[2]))
                    self.reply("250 ok")
                elif verb == "DATA":
                    self.reply("354 end with a dot on a line of its own")
                    lines = []
                    while True:
                        data = self.rfile.readline()
                        if not data:
                            return
                        if data in (b".\r\n", b".\n"):
                            break
                        lines.append(data[1:] if data.startswith(b".") else data)
                    ms = time.time_ns() // 1_000_000
                    self.server.record(parse(b"".join(lines), mail_from, rcpt_to, ms))
                    mail_from, rcpt_to = None, []
                    self.reply("250 taken")
                elif verb in ("RSET", "NOOP"):
                    if verb == "RSET":
                        mail_from, rcpt_to = None, []
                    self.reply("250 ok")
                elif verb == "QUIT":
                    self.reply("221 bye")
                    return
                else:
                    self.reply("502 not here")
        except OSError:
            return


class Sink(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True
    request_queue_size = 1024

    def __init__(self, port, out):
        super().__init__(("127.0.0.1", port), Session)
        self.out = open(out, "a", buffering=1)
        self.lock = threading.Lock()

    def record(self, message):
        line = json.dumps(message, ensure_ascii=False) + "\n"
        with self.lock:
            self.out.write(line)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__.split("\n\n")[1])
    with Sink(int(sys.argv[1]), sys.argv[2]) as server:
        server.serve_forever(poll_interval=0.2)


if __name__ == "__main__":
    main()
