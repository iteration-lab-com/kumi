-- The words of __table__.__field__, for searching: a full-text table of its own, which holds
-- a copy of the text under the row's id. The job search___table__/sync keeps it in step.
CREATE VIRTUAL TABLE __table___search USING fts5(__field__);
