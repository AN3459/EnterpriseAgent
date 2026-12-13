//! Scoped HTTP connections never register tools in the legacy Hub.
//! A trusted provisioner supplies the token out of band after verifying the
//! provider account. Only a live, exact server binding can consume it.
use crate::{McpHub, http::HttpMcpClient, store::department_hosts};
use ea_protocol::{McpTransportSpec, now_ms};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

pub struct DepartmentHttp {
    client: HttpMcpClient,
    actions: HashSet<String>,
    expires_at_ms: i64,
}

impl McpHub {
    pub async fn connect_department_http(
        &self,
        department: &str,
        server_id: &str,
        verified_account: &str,
        token: String,
        expires_at_ms: i64,
    ) -> anyhow::Result<DepartmentHttp> {
        let record = self
            .store
            .department_record(department, server_id)?
            .filter(|r| r.enabled && r.account_identity.as_deref() == Some(verified_account))
            .ok_or_else(|| anyhow::anyhow!("Department binding unavailable"))?;
        department_hosts(&record.spec)?;
        let McpTransportSpec::Http { url, headers } = record.spec else {
            anyhow::bail!("Unsupported department adapter");
        };
        anyhow::ensure!(
            !verified_account.is_empty()
                && expires_at_ms > now_ms()
                && !token.is_empty()
                && token.bytes().all(|b| b.is_ascii_graphic()),
            "Invalid service credential"
        );
        let client = HttpMcpClient::connect(
            server_id,
            &url,
            &headers,
            Some(token),
            Duration::from_secs(5),
            Duration::from_secs(30),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Department connection failed"))?;
        let catalog = client
            .list_tools()
            .await
            .map_err(|_| anyhow::anyhow!("Department discovery failed"))?;
        let mut actions = HashSet::new();
        for item in catalog["tools"].as_array().into_iter().flatten() {
            let Some(name) = item["name"].as_str() else {
                continue;
            };
            anyhow::ensure!(actions.insert(name.to_owned()), "Ambiguous department tool");
        }
        anyhow::ensure!(!actions.is_empty(), "Empty department catalog");
        Ok(DepartmentHttp {
            client,
            actions,
            expires_at_ms,
        })
    }
}

impl DepartmentHttp {
    pub fn supports(&self, action: &str) -> bool {
        self.expires_at_ms > now_ms() && self.actions.contains(action)
    }

    /// Adapter contract for resource-scoped tools. Routing fields are separate
    /// from the approved payload and are never supplied by the model.
    pub async fn submit(
        &self,
        action: &str,
        resource: &str,
        request: &str,
        payload: Value,
    ) -> anyhow::Result<Value> {
        anyhow::ensure!(
            self.supports(action) && payload.is_object(),
            "Unavailable department action"
        );
        let args = json!({"resource_id":resource,"request_id":request,"payload":payload});
        let result = self
            .client
            .call_tool(action, args, None)
            .await
            .map_err(|_| anyhow::anyhow!("Unknown department action result"))?;
        anyhow::ensure!(
            result.is_object()
                && result
                    .get("isError")
                    .is_none_or(|v| v.as_bool() == Some(false))
                && result["content"].is_array(),
            "Unconfirmed department action"
        );
        Ok(result)
    }
}
