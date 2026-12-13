CREATE TABLE IF NOT EXISTS department_artifacts (
    artifact_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0),
    department_id TEXT NOT NULL REFERENCES departments(id),
    agent_id TEXT NOT NULL REFERENCES department_bots(agent_id),
    owner_id TEXT NOT NULL REFERENCES principals(id),
    recipient_id TEXT NOT NULL REFERENCES principals(id),
    session_id TEXT NOT NULL,
    attachment_id TEXT NOT NULL,
    digest TEXT NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),
    PRIMARY KEY(artifact_id,version)
);
CREATE INDEX IF NOT EXISTS artifact_membership ON department_artifacts(department_id,recipient_id);
CREATE TRIGGER IF NOT EXISTS expire_departing_member_artifacts
AFTER UPDATE OF status ON department_members WHEN NEW.status='inactive'
BEGIN
    UPDATE department_artifacts SET revoked=1
    WHERE department_id=NEW.department_id AND NEW.principal_id IN (owner_id,recipient_id);
END;
