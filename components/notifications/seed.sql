-- Two notifications to look at in development, for user 1.
INSERT INTO notifications (id, user_id, kind, title, link, created_ms, read_ms) VALUES (1, 1, 'welcome', 'Welcome', '', 1790000000000, 1790000000000), (2, 1, 'example', 'This is what a notification looks like', '/notifications', 1790000100000, NULL);
