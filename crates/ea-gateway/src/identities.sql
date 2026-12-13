CREATE TABLE IF NOT EXISTS service_identities (
 identity_id TEXT PRIMARY KEY,department_id TEXT NOT NULL REFERENCES departments(id),
 provider TEXT NOT NULL, external_ref TEXT NOT NULL, display_label TEXT NOT NULL,
 default_mailbox INTEGER NOT NULL DEFAULT 0,
 status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','disabled')),
 revision INTEGER NOT NULL DEFAULT 1,UNIQUE(identity_id,department_id),UNIQUE(provider,external_ref)
);
CREATE UNIQUE INDEX IF NOT EXISTS default_mailbox ON service_identities(department_id)
 WHERE default_mailbox=1 AND status='active';
CREATE TABLE IF NOT EXISTS department_connectors (
 connector_id TEXT PRIMARY KEY,identity_id TEXT NOT NULL,department_id TEXT NOT NULL,
 mcp_server_id TEXT NOT NULL UNIQUE REFERENCES mcp_servers(id),
 status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','disabled')),revision INTEGER NOT NULL DEFAULT 1,
 FOREIGN KEY(identity_id,department_id) REFERENCES service_identities(identity_id,department_id)
);
CREATE TABLE IF NOT EXISTS connector_ceiling (
 connector_id TEXT NOT NULL REFERENCES department_connectors(connector_id),
 action TEXT NOT NULL,resource_scope TEXT NOT NULL,may_write INTEGER NOT NULL,
 PRIMARY KEY(connector_id,action,resource_scope)
);
CREATE TABLE IF NOT EXISTS connector_grants (
 grant_id TEXT PRIMARY KEY,connector_id TEXT NOT NULL,agent_id TEXT NOT NULL REFERENCES department_bots(agent_id),
 action TEXT NOT NULL,resource_scope TEXT NOT NULL,approval_policy TEXT NOT NULL CHECK(approval_policy IN('required','read_only')),
 expires_at_ms INTEGER NOT NULL,revision INTEGER NOT NULL DEFAULT 1,leader_only INTEGER NOT NULL DEFAULT 0,
 status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','revoked')),
 FOREIGN KEY(connector_id,action,resource_scope) REFERENCES connector_ceiling(connector_id,action,resource_scope)
);
CREATE TABLE IF NOT EXISTS delegation_grants (
 delegation_id TEXT PRIMARY KEY,grant_id TEXT NOT NULL REFERENCES connector_grants(grant_id),
 principal_id TEXT NOT NULL REFERENCES principals(id),approver_id TEXT NOT NULL REFERENCES principals(id),
 task_id TEXT NOT NULL,trigger_source TEXT NOT NULL,expires_at_ms INTEGER NOT NULL,revision INTEGER NOT NULL DEFAULT 1,
 status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','revoked'))
);
CREATE TABLE IF NOT EXISTS connector_approvals (
 approval_id TEXT PRIMARY KEY,approver_id TEXT NOT NULL REFERENCES principals(id),
 digest TEXT NOT NULL, expires_at_ms INTEGER NOT NULL, used_at_ms INTEGER
);
CREATE TABLE IF NOT EXISTS connector_receipts (
 request_id TEXT PRIMARY KEY,principal_id TEXT NOT NULL,department_id TEXT NOT NULL,agent_id TEXT NOT NULL,
 task_id TEXT NOT NULL,identity_id TEXT NOT NULL,connector_id TEXT NOT NULL,action TEXT NOT NULL,
 resource_scope TEXT NOT NULL,approval_id TEXT,digest TEXT NOT NULL,status TEXT NOT NULL,
 receipt_hash TEXT,created_at_ms INTEGER NOT NULL
);
