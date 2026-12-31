-- A flag to look at in development: off for everyone, on for user 1.
INSERT INTO feature_flags (id, name, scope, subject_id, enabled, updated_ms) VALUES (1, 'example', 'all', 0, 0, 1790000000000), (2, 'example', 'user', 1, 1, 1790000000000);
