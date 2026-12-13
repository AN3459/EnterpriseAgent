CREATE TABLE IF NOT EXISTS project_bots (
 project_id TEXT NOT NULL REFERENCES projects(id), agent_id TEXT NOT NULL REFERENCES department_bots(agent_id),
 PRIMARY KEY(project_id, agent_id)
);
CREATE TABLE IF NOT EXISTS project_copies (
 session_id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id),
 principal_id TEXT NOT NULL, agent_id TEXT NOT NULL, resource_id TEXT NOT NULL,
 revoked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_baselines (
 session_id TEXT NOT NULL REFERENCES project_copies(session_id),
 relative_path TEXT NOT NULL, digest TEXT NOT NULL,
 PRIMARY KEY(session_id, relative_path)
);
CREATE TRIGGER IF NOT EXISTS revoke_project_copy AFTER DELETE ON project_members
BEGIN
 UPDATE project_copies SET revoked=1 WHERE project_id=OLD.project_id AND principal_id=OLD.principal_id;
END;
CREATE TRIGGER IF NOT EXISTS revoke_department_copy AFTER UPDATE OF status ON department_members
WHEN NEW.status='inactive'
BEGIN
 UPDATE project_copies SET revoked=1 WHERE principal_id=NEW.principal_id
 AND project_id IN (SELECT id FROM projects WHERE department_id=NEW.department_id);
END;
CREATE TRIGGER IF NOT EXISTS revoke_project_artifact AFTER DELETE ON project_members
BEGIN
 UPDATE department_artifacts SET revoked=1
 WHERE session_id IN (SELECT session_id FROM project_copies WHERE project_id=OLD.project_id)
 AND OLD.principal_id IN (owner_id,recipient_id);
END;
CREATE VIEW IF NOT EXISTS authorized_project_handoffs AS
 SELECT c.session_id,recipient.principal_id AS recipient_id FROM project_copies c
 JOIN projects p ON p.id=c.project_id AND p.status='active' AND p.repository_resource_id=c.resource_id
 JOIN project_members author ON author.project_id=p.id AND author.principal_id=c.principal_id AND author.role IN ('owner','editor')
 JOIN project_members recipient ON recipient.project_id=p.id AND recipient.role IN ('owner','editor','viewer')
 JOIN project_bots b ON b.project_id=p.id AND b.agent_id=c.agent_id
 WHERE c.revoked=0;
