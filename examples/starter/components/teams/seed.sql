-- A team to look at in development: user 1 owns it, user 2 is a member.
INSERT INTO teams (id, name, created_by, created_ms) VALUES (1, 'Example team', 1, 1790000000000);
INSERT INTO team_members (id, team_id, user_id, role, joined_ms) VALUES (1, 1, 1, 'owner', 1790000000000), (2, 1, 2, 'member', 1790000000000);
