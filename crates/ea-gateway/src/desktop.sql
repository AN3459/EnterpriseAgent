CREATE TABLE IF NOT EXISTS computer_policy_revisions(
 revision INTEGER PRIMARY KEY AUTOINCREMENT, parent INTEGER NOT NULL, actor TEXT NOT NULL,
 operation TEXT NOT NULL, reason TEXT NOT NULL, at_ms INTEGER NOT NULL, rules TEXT NOT NULL,
 UNIQUE(actor,operation));
CREATE TABLE IF NOT EXISTS computer_policy_bindings(
 scope TEXT NOT NULL, target TEXT NOT NULL, revision INTEGER NOT NULL REFERENCES computer_policy_revisions,
 rule TEXT NOT NULL, PRIMARY KEY(scope,target));
CREATE TABLE IF NOT EXISTS computer_decisions(
 id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, revision TEXT NOT NULL, decision TEXT NOT NULL, at_ms INTEGER NOT NULL);
