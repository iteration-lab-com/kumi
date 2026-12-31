import nodemailer, { type Transporter } from "nodemailer";

let current: Transporter | undefined;

/** The SMTP server named in SMTP_HOST and SMTP_PORT: no TLS and no sign-in. Nodemailer's defaults otherwise. */
export function mailer(): Transporter {
  return (current ??= nodemailer.createTransport({ host: process.env.SMTP_HOST || "127.0.0.1", port: Number(process.env.SMTP_PORT || 25), secure: false }));
}

/** Send through another transport: the tests keep mail in memory. */
export function setMailer(other: Transporter) {
  current = other;
}
