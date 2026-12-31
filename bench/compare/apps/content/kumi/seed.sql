INSERT INTO authors (id, name, bio) VALUES (1, 'Ada Archer', 'Writes about maps & bridges.'), (2, 'Ben Brook', 'Rides to work.');
INSERT INTO tags (id, slug, name) VALUES (1, 'architecture', 'Architecture'), (2, 'bicycles', 'Bicycles'), (3, 'cartography', 'Cartography');
INSERT INTO articles (id, slug, author_id, title, title_key, summary, body, published_ms) VALUES
  (1, 'amber-harbour-notes-1', 1, 'Amber harbour notes, part 1', 'amber harbour notes, part 1', 'A first summary.', 'One paragraph.

Another paragraph.', 1790003600000),
  (2, 'brisk-meadow-notes-2', 2, 'Brisk meadow notes, part 2', 'brisk meadow notes, part 2', 'A second summary.', 'One paragraph.', 1790007200000),
  (3, 'calm-r-d-notes-3', 1, 'Calm R&D <notes> "part 3"', 'calm r&d <notes> "part 3"', 'A third summary.', 'Costs & benefits: 3 < 5 > 2.', 1790010800000);
INSERT INTO article_tags (tag_id, article_id) VALUES (1, 1), (2, 1), (3, 1), (1, 2), (2, 2), (3, 2), (1, 3), (2, 3), (3, 3);
