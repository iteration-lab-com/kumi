-- The words of __table__.__field__, for searching: an index on the table itself, which the
-- database keeps in step with every change.
CREATE INDEX __table___search ON __table__ USING GIN (to_tsvector('simple', COALESCE(__field__, '')));
