use laravel::db::{self, AnyTransaction};

/// The tables of ../../schema.sql, statement for statement. A deployed server is handed a database
/// that already has them; the tests build theirs from this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    db::query!(
        tx,
        "CREATE TABLE authors (
           id INTEGER PRIMARY KEY,
           name TEXT NOT NULL,
           bio TEXT NOT NULL
         )"
    )
    .statement()
    .await?;

    db::query!(
        tx,
        "CREATE TABLE articles (
           id INTEGER PRIMARY KEY,
           slug TEXT NOT NULL UNIQUE,
           author_id INTEGER NOT NULL REFERENCES authors (id),
           title TEXT NOT NULL,
           title_key TEXT NOT NULL,
           summary TEXT NOT NULL,
           body TEXT NOT NULL,
           published_ms INTEGER NOT NULL
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX articles_author ON articles (author_id, id)").statement().await?;
    db::query!(tx, "CREATE INDEX articles_title_key ON articles (title_key, id)").statement().await?;

    db::query!(
        tx,
        "CREATE TABLE tags (
           id INTEGER PRIMARY KEY,
           slug TEXT NOT NULL UNIQUE,
           name TEXT NOT NULL
         )"
    )
    .statement()
    .await?;

    db::query!(
        tx,
        "CREATE TABLE article_tags (
           tag_id INTEGER NOT NULL REFERENCES tags (id),
           article_id INTEGER NOT NULL REFERENCES articles (id),
           PRIMARY KEY (tag_id, article_id)
         )"
    )
    .statement()
    .await?;
    db::query!(tx, "CREATE INDEX article_tags_article ON article_tags (article_id, tag_id)").statement().await?;

    Ok(())
}
