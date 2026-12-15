//! Server-selected department directories. Stable digests keep arbitrary
//! directory identifiers from being interpreted as path components.
use crate::GatewayState;
use ea_protocol::SessionMeta;
use std::path::PathBuf;

pub(crate) struct WorkspaceResolver<'a>(pub &'a GatewayState);

impl WorkspaceResolver<'_> {
    pub fn department(
        &self,
        dept: &str,
        agent: &str,
        principal: &str,
        session: &str,
        create: bool,
    ) -> anyhow::Result<(PathBuf, bool)> {
        let state = self.0;
        let is_bot_collab_worker = session.starts_with("bcw_");
        anyhow::ensure!(
            state.departments.active_member(dept, agent, principal)
                || (is_bot_collab_worker
                    && state.departments.active_service_actor(dept, agent, principal)),
            "Department access denied"
        );
        let policy = state.departments.workspace_policy(dept, agent)?;
        if policy == "shared" {
            let profile = state
                .agent_store
                .get(agent)?
                .ok_or_else(|| anyhow::anyhow!("Missing team Bot"))?;
            return state.resolve_team_bot_shared_workspace(&profile);
        }
        anyhow::ensure!(policy == "isolated", "Unsupported workspace policy");
        let mut root = dunce::canonicalize(&state.data_dir)?;
        for part in ["workspaces".into(), "department_private".into()]
            .into_iter()
            .chain(
                [dept, agent, principal, session]
                    .into_iter()
                    .map(|v| blake3::hash(v.as_bytes()).to_hex().to_string()),
            )
        {
            root.push(part);
            if create {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                if let Err(error) = builder.create(&root)
                    && error.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(error.into());
                }
            }
            anyhow::ensure!(
                std::fs::symlink_metadata(&root)?.file_type().is_dir()
                    && dunce::canonicalize(&root)? == root,
                "Unsafe department workspace"
            );
        }
        Ok((root, true))
    }

    pub fn readable(
        &self,
        caller: &ea_protocol::PrincipalRecord,
        session: Option<&str>,
        cwd: Option<&std::path::Path>,
    ) -> Option<SessionMeta> {
        if session.is_none() && cwd.is_none() {
            return None;
        }
        self.0.session_store.list().ok()?.into_iter().find(|meta| {
            session.is_none_or(|sid| sid == meta.session_id)
                && cwd.is_none_or(|path| path == meta.cwd)
                && meta.department_id.is_some()
                && self.0.can_read_session(caller, meta)
                && self.check(meta)
        })
    }

    pub fn check(&self, meta: &SessionMeta) -> bool {
        let Some(dept) = meta.department_id.as_deref() else {
            return true;
        };
        if meta.session_id.starts_with("gw_") && meta.caller_id.is_none() {
            if meta.source_repo_cwd.is_some() {
                return false;
            }
            let Ok(rooms_root) = dunce::canonicalize(self.0.data_dir.join("workspaces").join("rooms")) else {
                return false;
            };
            let Ok(cwd_canon) = dunce::canonicalize(&meta.cwd) else {
                return false;
            };
            return cwd_canon.starts_with(&rooms_root) && cwd_canon != rooms_root;
        }
        let (Some(agent), Some(principal)) = (meta.agent_id.as_deref(), meta.caller_id.as_deref())
        else {
            return false;
        };
        self.department(dept, agent, principal, &meta.session_id, false)
            .is_ok_and(|(expected, _)| expected == meta.cwd && meta.source_repo_cwd.is_none())
    }
}
