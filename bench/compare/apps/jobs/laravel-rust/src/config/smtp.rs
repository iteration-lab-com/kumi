use laravel::config::Section;

/// The mail server the `smtp` mailer hands its messages to.
#[derive(Debug, Clone, Section)]
pub struct Smtp {
    #[env("SMTP_HOST", default = "127.0.0.1")]
    pub host: String,
    #[env("SMTP_PORT", default = 25)]
    pub port: u16,
}
