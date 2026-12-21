CREATE TABLE proposals (
  id TEXT PRIMARY KEY, body TEXT NOT NULL,
  created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE installs (
  seq INTEGER PRIMARY KEY, proposal TEXT NOT NULL REFERENCES proposals(id),
  state TEXT NOT NULL CHECK(state IN ('pending','applied','undoing','undone','rolledBack')),
  journal TEXT NOT NULL, created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX single_writer ON installs((1)) WHERE state IN ('pending','undoing');
PRAGMA user_version=2;
