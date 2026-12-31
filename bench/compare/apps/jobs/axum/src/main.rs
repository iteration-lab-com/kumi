use compare_axum::{app, db::Db, jobs};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

/// `compare-axum` serves and works off the queue in one process; `compare-axum migrate`
/// only creates the queue's tables in `DB` and exits.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var("DB").unwrap_or_else(|_| "compare.db".into());
    let db = Db::open(&path).await?;
    jobs::migrate(&db).await?;
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        return Ok(());
    }
    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".into());
    let smtp_host = std::env::var("SMTP_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let smtp_port = std::env::var("SMTP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(25);
    let workers = jobs::monitor(db.clone(), jobs::smtp(&smtp_host, smtp_port)).run_with_signal(shutdown());
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("listening on http://{}", listener.local_addr()?);
    let server = async { axum::serve(listener, app(db)).with_graceful_shutdown(async { shutdown().await.ok().unwrap_or(()) }).await };
    // Whichever ends first ends the process: the server on SIGTERM, or the workers on an error of theirs.
    tokio::select! {
        served = server => served?,
        worked = workers => worked?,
    }
    Ok(())
}

async fn shutdown() -> std::io::Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = term.recv() => Ok(()),
        interrupted = tokio::signal::ctrl_c() => interrupted,
    }
}
