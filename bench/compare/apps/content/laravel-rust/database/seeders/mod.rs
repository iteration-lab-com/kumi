use laravel::db::{self, seeder};

/// What the tests read: 3 authors, 4 tags, 30 articles with three tags each. Articles 1 to 24 are
/// "Amber notes, part N", 25 to 29 "Brisk notes, part N", and article 30 has a title and a first
/// paragraph that must be escaped. Author of article N: (N - 1) % 3 + 1. Tags of article N:
/// (N + k) % 4 + 1 for k = 0, 1, 2.
#[seeder(default)]
pub async fn site() -> laravel::Result<()> {
    db::query!(
        "INSERT INTO authors (id, name, bio) VALUES \
         (1, 'Ada Archer', 'Writes about maps & bridges.'), (2, 'Ben Brook', 'Rides to work.'), (3, 'Cleo Castell', 'Draws plans.')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO tags (id, slug, name) VALUES \
         (1, 'architecture', 'Architecture'), (2, 'bicycles', 'Bicycles'), (3, 'cartography', 'Cartography'), (4, 'design', 'Design')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) \
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 29) \
         SELECT i, 'note-' || i, (i - 1) % 3 + 1, \
                CASE WHEN i <= 24 THEN 'Amber' ELSE 'Brisk' END || ' notes, part ' || i, \
                CASE WHEN i <= 24 THEN 'amber' ELSE 'brisk' END || ' notes, part ' || i, \
                'Summary of note ' || i || '.', \
                'First paragraph of note ' || i || '.' || char(10) || char(10) || 'Second paragraph.' || char(10) || char(10) || 'Third paragraph.', \
                1790000000000 + i * 3600000 \
         FROM n"
    )
    .insert()
    .await?;
    db::query!(
        r#"INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) VALUES
           (30, 'note-30', 3, 'Brisk R&D <notes> "part 30"', 'brisk r&d <notes> "part 30"', 'Summary of note 30.',
            'Costs & benefits: 3 < 5 > 2, as "they" say.' || char(10) || char(10) || 'Second paragraph.', 1790108000000)"#
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO article_tags (tag_id, article_id) \
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 30), k(k) AS (VALUES (0), (1), (2)) \
         SELECT (i + k) % 4 + 1, i FROM n, k"
    )
    .insert()
    .await?;

    Ok(())
}
