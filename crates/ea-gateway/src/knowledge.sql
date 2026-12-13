CREATE TABLE IF NOT EXISTS knowledge_entries (
 id TEXT PRIMARY KEY,
 department_id TEXT NOT NULL REFERENCES departments(id),
 agent_id TEXT NOT NULL REFERENCES department_bots(agent_id),
 scope_kind TEXT NOT NULL CHECK(scope_kind IN ('department','project')),
 scope_id TEXT NOT NULL,
 topic TEXT NOT NULL,
 content TEXT NOT NULL,
 source_ref TEXT NOT NULL,
 version INTEGER NOT NULL,
 valid_until INTEGER NOT NULL,
 proposer_id TEXT NOT NULL REFERENCES principals(id),
 reviewer_id TEXT REFERENCES principals(id),
 state TEXT NOT NULL CHECK(state IN ('pending','published','superseded','revoked')),
 supersedes TEXT REFERENCES knowledge_entries(id),
 digest TEXT NOT NULL,
 UNIQUE(agent_id,scope_kind,scope_id,topic,version)
);
CREATE UNIQUE INDEX IF NOT EXISTS published_knowledge ON knowledge_entries(agent_id,scope_kind,scope_id,topic)
 WHERE state='published';
CREATE INDEX IF NOT EXISTS knowledge_by_agent ON knowledge_entries(agent_id,state,valid_until);
CREATE VIEW IF NOT EXISTS session_knowledge AS
 SELECT s.session_id,m.principal_id,k.*
 FROM sessions s
 JOIN department_members m ON m.department_id=json_extract(s.meta_ext_json,'$.department_id')
   AND m.principal_id=json_extract(s.meta_ext_json,'$.caller_id') AND m.status='active'
 JOIN departments d ON d.id=m.department_id AND d.status='active'
 JOIN department_bots b ON b.department_id=d.id AND b.agent_id=json_extract(s.meta_ext_json,'$.agent_id') AND b.status='active'
 JOIN knowledge_entries k ON k.department_id=d.id AND k.agent_id=b.agent_id AND k.state='published'
 WHERE (k.scope_kind='department' AND k.scope_id=d.id) OR
 (k.scope_kind='project' AND k.scope_id=json_extract(s.meta_ext_json,'$.project_id')
  AND EXISTS(SELECT 1 FROM project_copies c
    JOIN projects p ON p.id=c.project_id AND p.status='active' AND p.department_id=d.id AND p.repository_resource_id=c.resource_id
    JOIN project_members pm ON pm.project_id=p.id AND pm.principal_id=m.principal_id AND pm.role IN ('owner','editor','viewer')
    JOIN project_bots pb ON pb.project_id=p.id AND pb.agent_id=b.agent_id
    WHERE c.session_id=s.session_id AND c.project_id=k.scope_id AND c.revoked=0 AND c.principal_id=pm.principal_id AND c.agent_id=b.agent_id));
