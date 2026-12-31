CREATE TABLE authors (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  bio TEXT NOT NULL
);

CREATE TABLE articles (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  author_id INTEGER NOT NULL REFERENCES authors (id),
  title TEXT NOT NULL,
  title_key TEXT NOT NULL,
  summary TEXT NOT NULL,
  body TEXT NOT NULL,
  published_ms INTEGER NOT NULL
);
CREATE INDEX articles_author ON articles (author_id, id);
CREATE INDEX articles_title_key ON articles (title_key, id);

CREATE TABLE tags (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL
);

CREATE TABLE article_tags (
  tag_id INTEGER NOT NULL REFERENCES tags (id),
  article_id INTEGER NOT NULL REFERENCES articles (id),
  PRIMARY KEY (tag_id, article_id)
);
CREATE INDEX article_tags_article ON article_tags (article_id, tag_id);
