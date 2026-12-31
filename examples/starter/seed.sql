

-- Development rows of the component `accounts` (version 5), added by `kumi add`. They are this app's now.
-- Two accounts to sign in with in development: ada@dev.example and grace@dev.example, both
-- with the password `kumi-demo` (the hash is what `kumi password kumi-demo` prints).
-- Ada is an admin, so the pages for admins open in development without a step by hand; Grace
-- is a user. A seed file is loaded by `kumi serve` and by the tests, never by a server you
-- deploy.
INSERT INTO users (id, email, name, role, password_hash, verified_ms, created_ms) VALUES (1, 'ada@dev.example', 'Ada', 'admin', '$scrypt$ln=4,r=8,p=1$HISkVdE4ovBXwnE61RJ5VA$uBxkTM4xeDMVBgmUuBVVfM7lZ1h6eqsy+mt/NBBNilM', 1790000000000, 1790000000000), (2, 'grace@dev.example', 'Grace', 'user', '$scrypt$ln=4,r=8,p=1$HISkVdE4ovBXwnE61RJ5VA$uBxkTM4xeDMVBgmUuBVVfM7lZ1h6eqsy+mt/NBBNilM', 1790000000000, 1790000000000);

-- Development rows of the component `teams` (version 2), added by `kumi add`. They are this app's now.
-- A team to look at in development: user 1 owns it, user 2 is a member.
INSERT INTO teams (id, name, created_by, created_ms) VALUES (1, 'Example team', 1, 1790000000000);
INSERT INTO team_members (id, team_id, user_id, role, joined_ms) VALUES (1, 1, 1, 'owner', 1790000000000), (2, 1, 2, 'member', 1790000000000);

-- Development rows of the component `notifications` (version 3), added by `kumi add`. They are this app's now.
-- Two notifications to look at in development, for user 1.
INSERT INTO notifications (id, user_id, kind, title, link, created_ms, read_ms) VALUES (1, 1, 'welcome', 'Welcome', '', 1790000000000, 1790000000000), (2, 1, 'example', 'This is what a notification looks like', '/notifications', 1790000100000, NULL);

-- Development rows of the component `feature-flags` (version 1), added by `kumi add`. They are this app's now.
-- A flag to look at in development: off for everyone, on for user 1.
INSERT INTO feature_flags (id, name, scope, subject_id, enabled, updated_ms) VALUES (1, 'example', 'all', 0, 0, 1790000000000), (2, 'example', 'user', 1, 1, 1790000000000);
-- Rows for `kumi serve` and for property tests.
