CREATE TABLE departments(
 id TEXT PRIMARY KEY, directory_key TEXT UNIQUE, name TEXT NOT NULL,
 owner_principal_id TEXT NOT NULL REFERENCES principals(id),
 leader_agent_id TEXT UNIQUE REFERENCES agents(id),
 status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft','active','disabled')),
 revision INTEGER NOT NULL DEFAULT 1, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
 CHECK(status!='active' OR leader_agent_id IS NOT NULL)
);
CREATE TABLE department_members(
 department_id TEXT NOT NULL REFERENCES departments(id), principal_id TEXT NOT NULL REFERENCES principals(id),
 role TEXT NOT NULL CHECK(role IN ('admin','member')), status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','inactive')),
 source TEXT NOT NULL DEFAULT 'manual', is_primary INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(department_id,principal_id)
);
CREATE UNIQUE INDEX primary_department ON department_members(principal_id) WHERE is_primary=1 AND status='active';
CREATE TABLE department_bots(
 agent_id TEXT PRIMARY KEY REFERENCES agents(id), department_id TEXT NOT NULL REFERENCES departments(id),
 job_code TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','retiring','archived')),
 workspace_policy TEXT NOT NULL DEFAULT 'isolated', queue_visibility TEXT NOT NULL DEFAULT 'own', revision INTEGER NOT NULL DEFAULT 1
);
CREATE TRIGGER department_bot_type BEFORE INSERT ON department_bots
WHEN NOT EXISTS(SELECT 1 FROM agents WHERE id=NEW.agent_id AND kind='team_bot')
BEGIN SELECT RAISE(ABORT,'invalid department bot'); END;
CREATE TRIGGER department_leader BEFORE UPDATE OF leader_agent_id,status ON departments
WHEN NEW.leader_agent_id IS NOT NULL AND NOT EXISTS(
 SELECT 1 FROM department_bots WHERE department_id=NEW.id AND agent_id=NEW.leader_agent_id AND status='active')
BEGIN SELECT RAISE(ABORT,'invalid department leader'); END;
CREATE TRIGGER protect_leader BEFORE UPDATE ON department_bots
WHEN (NEW.status!='active' OR NEW.department_id!=OLD.department_id)
 AND EXISTS(SELECT 1 FROM departments WHERE leader_agent_id=OLD.agent_id)
BEGIN SELECT RAISE(ABORT,'replace leader first'); END;
CREATE TABLE projects(
 id TEXT PRIMARY KEY,department_id TEXT NOT NULL REFERENCES departments(id),
 owner_principal_id TEXT NOT NULL REFERENCES principals(id),repository_resource_id TEXT NOT NULL,status TEXT NOT NULL
);
CREATE TABLE project_members(
 project_id TEXT NOT NULL REFERENCES projects(id),principal_id TEXT NOT NULL REFERENCES principals(id),
 role TEXT NOT NULL,PRIMARY KEY(project_id,principal_id)
);
CREATE TABLE group_seats(
 group_id TEXT NOT NULL REFERENCES agents(id),seat_id TEXT NOT NULL,seat_kind TEXT NOT NULL CHECK(seat_kind IN ('professional','group_boro')),
 agent_id TEXT NOT NULL,legacy_member_id TEXT,PRIMARY KEY(group_id,seat_id),UNIQUE(group_id,legacy_member_id)
);
CREATE TABLE org_migration_map(
 source_key TEXT PRIMARY KEY,legacy_value TEXT NOT NULL,candidate_id TEXT,decision TEXT NOT NULL DEFAULT 'pending',
 decided_by TEXT REFERENCES principals(id),decided_at_ms INTEGER
);
CREATE TABLE org_audit(
 department_id TEXT NOT NULL,revision INTEGER NOT NULL,actor TEXT NOT NULL,action TEXT NOT NULL,
 before_id TEXT,after_id TEXT,reason TEXT NOT NULL,created_at_ms INTEGER NOT NULL,PRIMARY KEY(department_id,revision)
);
CREATE TABLE IF NOT EXISTS org_retirements(
 agent_id TEXT PRIMARY KEY,stage TEXT NOT NULL,actor TEXT NOT NULL,updated_at_ms INTEGER NOT NULL
);

-- Synchronize the group roster even when an administrator edits the group indirectly.
CREATE VIEW org_group_members AS
 SELECT g.id AS group_id, a.id AS legacy_member_id,
 CASE WHEN a.kind='team_bot' THEN 'professional' ELSE 'group_boro' END AS seat_kind,
 CASE WHEN a.kind='team_bot' THEN a.id ELSE 'group_boro:'||g.id END AS agent_id
 FROM agents g JOIN json_each(g.profile_json,'$.member_agent_ids') m JOIN agents a ON a.id=m.value
 WHERE g.kind='group' AND (a.kind='team_bot' OR (a.kind='personal' AND
 (lower(json_extract(a.profile_json,'$.handle'))='boro' OR lower(json_extract(a.profile_json,'$.avatar_shape'))='boro')));
CREATE TRIGGER add_group_seats AFTER INSERT ON agents WHEN NEW.kind='group'
BEGIN
 INSERT OR IGNORE INTO group_seats SELECT group_id,agent_id,seat_kind,agent_id,legacy_member_id FROM org_group_members WHERE group_id=NEW.id;
END;
CREATE TRIGGER update_group_seats AFTER UPDATE OF profile_json ON agents WHEN NEW.kind='group'
BEGIN
 DELETE FROM group_seats WHERE group_id=NEW.id;
 INSERT OR IGNORE INTO group_seats SELECT group_id,agent_id,seat_kind,agent_id,legacy_member_id FROM org_group_members WHERE group_id=NEW.id;
END;
CREATE TRIGGER remove_group_seats BEFORE DELETE ON agents WHEN OLD.kind='group'
BEGIN
 DELETE FROM group_seats WHERE group_id=OLD.id;
END;
INSERT OR IGNORE INTO group_seats SELECT group_id,agent_id,seat_kind,agent_id,legacy_member_id FROM org_group_members;
