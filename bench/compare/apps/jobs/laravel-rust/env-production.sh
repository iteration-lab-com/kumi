# Sourced by run.sh, run-all-cores.sh and seed.sh: the production environment of the framework's
# deployment guide, as variables. They read PORT, DB, SMTP_HOST and SMTP_PORT.
export APP_ENV=production
export APP_DEBUG=false
# Not a secret: thirty-two zeros. Nothing here sets a cookie or queues a mail for this key to encrypt.
export APP_KEY=base64:MDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDA=
# In production the framework answers only requests for this host.
export APP_URL="http://127.0.0.1:${PORT:-8000}"
export SERVER_HOST=127.0.0.1
export SERVER_PORT="${PORT:-8000}"
export DB_CONNECTION=sqlite
export DATABASE_URL="sqlite://$DB?journal_mode=wal&synchronous=normal&busy_timeout=5000"
export DB_WRITE_CONNECTION=writer
export QUEUE_CONNECTION=database
export MAIL_MAILER=smtp
export MAIL_FROM_ADDRESS=welcome@example.com
