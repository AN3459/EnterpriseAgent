//! Request identity is independent of the thread allocated by a first send.
use super::*;

pub(super) struct Identity<'a> {
    key: &'a str,
    version: u8,
    digest: String,
    origin: Value,
}

fn conflict() -> BotRouterError {
    BotRouterError::Conflict {
        reason_code: "request_key_conflict".into(),
    }
}

impl<'a> Identity<'a> {
    pub(super) fn new(
        req: &'a BotMessageSendRequest,
        scope: &CallerScope,
        dept: &str,
        sender: &str,
        project: Option<&str>,
    ) -> Result<Option<Self>, BotRouterError> {
        let version = req.request_version.unwrap_or(1);
        let key = req.request_key.as_deref().unwrap_or_default().trim();
        if !(1..=2).contains(&version) || key.len() > 256 || (version == 2 && key.is_empty()) {
            return Err(BotRouterError::AttachmentError(
                "Invalid request key or version".into(),
            ));
        }
        if key.is_empty() {
            return Ok(None);
        }
        // A typed escalation must never be mistaken for an ordinary v1 retry.
        let version = if req.dispute_kind.is_some() {
            2
        } else {
            version
        };
        let origin = json!([
            1,
            dept,
            project,
            if scope.is_service {
                "service"
            } else {
                "principal"
            },
            scope.actor_id,
            sender,
            req.sender_session_id
        ]);
        // Hash the requested selector, including "latest", never the current head of a file.
        let artifacts = req
            .artifacts
            .iter()
            .map(|a| json!([a.path.trim(), a.version, a.entry_id, a.digest, a.commit_sha]))
            .collect::<Vec<_>>();
        // Preserve existing v1/v2 digests when the legacy override is absent.
        let digest = sha256_hex(
            json!([
                if req.action_required == Some(true) {
                    2
                } else {
                    1
                },
                req.target.trim(),
                req.kind,
                req.body,
                req.reply_to_message_id,
                req.task_id,
                artifacts
            ])
            .to_string()
            .as_bytes(),
        );
        let digest = match req.dispute_kind {
            None => digest,
            Some(kind) => sha256_hex(json!([digest, kind]).to_string().as_bytes()),
        };
        Ok(Some(Self {
            key,
            version,
            digest,
            origin,
        }))
    }

    fn scope_key(&self, cid: Option<&str>) -> String {
        json!([self.origin, cid.unwrap_or("_new")]).to_string()
    }

    pub(super) fn replay(
        &self,
        tx: &Connection,
        cid: Option<&str>,
        sender: &str,
        scope: &CallerScope,
        dept: &str,
        project: Option<&str>,
    ) -> Result<Option<BotMessageSendResult>, BotRouterError> {
        let mapped=tx.query_row("SELECT message_id,request_version,request_digest FROM bot_message_requests WHERE scope_key=? AND request_key=?",
            params![self.scope_key(cid),self.key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u8>(1)?,r.get::<_,String>(2)?))).optional().map_err(storage)?;
        // Old thread-only keys carry no trustworthy digest or first-send provenance.
        let id = if let Some((id, version, digest)) = mapped {
            if (cid.is_none() || self.version == 2 || version == 2) && digest != self.digest {
                return Err(conflict());
            }
            if digest != self.digest {
                tracing::info!("Legacy thread request key reused with changed content");
            }
            id
        } else if let Some(cid) = cid {
            let ids = tx
                .prepare(
                    "SELECT message_id FROM bot_messages WHERE conversation_id=? AND sender_id=?
                AND trim(request_key, char(9,10,11,12,13,32))=? LIMIT 2",
                )
                .map_err(storage)?
                .query_map(params![cid, sender, self.key], |r| r.get::<_, String>(0))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            if ids.is_empty() {
                return Ok(None);
            }
            if ids.len() != 1
                || self.version != 1
                || tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM bot_message_requests WHERE message_id=?)",
                        [&ids[0]],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(storage)?
            {
                return Err(conflict());
            }
            ids[0].clone()
        } else {
            return Ok(None);
        };
        let result=tx.query_row(
            "SELECT m.conversation_id,m.seq,d.delivery_id,d.target_agent_id,d.target_job_code,COALESCE(d.status,m.status),m.collab_root_id,m.work_id
             FROM bot_messages m JOIN bot_conversations c USING(conversation_id)
             LEFT JOIN bot_deliveries d ON d.message_id=m.message_id
             WHERE m.message_id=?1 AND m.sender_id=?2 AND c.department_id=?3 AND NULLIF(c.project_id,'') IS ?4
             AND (d.caller_principal_id=?5 OR (d.delivery_id IS NULL AND EXISTS(
                 SELECT 1 FROM bot_messages p WHERE p.message_id=m.reply_to_message_id AND p.sender_id=?5
                 AND p.sender_type IN ('human','principal') AND p.conversation_id=m.conversation_id)))
             AND (m.sender_type IN ('human','principal') OR EXISTS(
                 SELECT 1 FROM bot_conversation_members b WHERE b.conversation_id=m.conversation_id
                 AND b.agent_id=m.sender_id AND b.left_at_ms IS NULL AND b.visible_from_seq<=m.seq))
             AND NOT EXISTS(SELECT 1 FROM message_artifacts a LEFT JOIN shared_entries e USING(entry_id)
                  LEFT JOIN shared_versions v ON v.entry_id=a.entry_id AND v.version=a.version
                  WHERE a.message_id=m.message_id AND (e.revoked IS NOT 0 OR v.revoked IS NOT 0 OR v.digest<>a.digest OR v.expires_at_ms<=?6))",
            params![id,sender,dept,project,scope.actor_id,now_ms()],|r|{
                let did:Option<String>=r.get(2)?;
                Ok(BotMessageSendResult{
                    collab_root_id:r.get(6)?,work_id:r.get(7)?,
                    destination_kind:Some(if did.is_some(){"bot"}else{"thread"}.into()),
                    conversation_id:r.get(0)?, message_id:id.clone(), seq:r.get(1)?,
                    delivery_id:did.unwrap_or_default(),target_agent_id:r.get::<_,Option<String>>(3)?.unwrap_or_default(),
                    target_job_code:r.get::<_,Option<String>>(4)?.unwrap_or_else(||"human".into()),status:r.get(5)?,deduplicated:true
                })
            }).optional().map_err(storage)?.ok_or_else(||BotRouterError::TargetNotFound("Receipt unavailable".into()))?;
        if !result.target_agent_id.is_empty() {
            authorize_bot_tx(
                tx,
                dept,
                project,
                &result.target_agent_id,
                &scope.actor_id,
                true,
            )?;
        }
        Ok(Some(result))
    }

    pub(super) fn register(
        &self,
        tx: &Connection,
        first: bool,
        cid: &str,
        mid: &str,
        now: i64,
    ) -> Result<(), BotRouterError> {
        for scope in std::iter::once(Some(cid)).chain(first.then_some(None)) {
            tx.execute("INSERT INTO bot_message_requests(scope_key,request_key,request_version,request_digest,message_id,created_at_ms)
                VALUES(?,?,?,?,?,?)",params![self.scope_key(scope),self.key,self.version,self.digest,mid,now]).map_err(storage)?;
        }
        Ok(())
    }
}
