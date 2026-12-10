use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use dashmap::DashMap;
use ea_policy::SentinelPolicy;
use ea_protocol::{ApprovalCategory, SecurityPreset};
use parking_lot::Mutex;
use tokio::sync::oneshot;
use xai_grok_egress_proxy::{
    Decider, Decision, EgressProxy, EgressProxyHandle, EgressProxyOptions, HeaderInjector,
    ProxyCredential,
};
use xai_grok_sandbox::command::{CallId, CommandTag};
use xai_grok_sandbox::{WebsiteAction, WebsiteOrigin, WebsitePolicy};

use crate::SandboxError;

pub type EgressApprovalHook = Arc<
    dyn Fn(String, ApprovalCategory, String, String, String) -> oneshot::Receiver<bool>
        + Send
        + Sync,
>;

/// Combines host environment headers (`EA_BROKER_HEADER_<HOST>=Header: Value`) with
/// per-agent Service Account / Bot Secret headers injected at proxy boundary.
#[derive(Default)]
pub struct CompositeHeaderInjector {
    by_host: HashMap<String, Vec<(String, String)>>,
}

impl CompositeHeaderInjector {
    pub fn from_env_and_extra(extra: HashMap<String, Vec<(String, String)>>) -> Self {
        let mut by_host: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (k, v) in std::env::vars() {
            if let Some(host_key) = k.strip_prefix("EA_BROKER_HEADER_")
                && let Some((hdr_name, hdr_val)) = v.split_once(':')
            {
                let host = host_key.to_ascii_lowercase().replace('_', ".");
                by_host
                    .entry(host)
                    .or_default()
                    .push((hdr_name.trim().to_string(), hdr_val.trim().to_string()));
            }
        }
        for (host, pairs) in extra {
            by_host
                .entry(host.to_ascii_lowercase())
                .or_default()
                .extend(pairs);
        }
        Self { by_host }
    }
}

impl HeaderInjector for CompositeHeaderInjector {
    fn extra_headers(&self, origin: &WebsiteOrigin) -> Vec<(String, String)> {
        self.by_host
            .get(&origin.hostname().to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }
}

struct SentinelEgressDecider {
    policy: Arc<SentinelPolicy>,
    approval_hook: Mutex<Option<EgressApprovalHook>>,
    pending_holds: DashMap<String, ()>,
}

#[async_trait]
impl Decider for SentinelEgressDecider {
    async fn decide(&self, origin: &WebsiteOrigin, _call: Option<&CommandTag>) -> Decision {
        if self.policy.preset() == SecurityPreset::FullAuto
            || self.policy.is_egress_allowed(origin.hostname())
        {
            return Decision::Allow;
        }
        if self.approval_hook.lock().is_some() {
            return Decision::Ask;
        }
        Decision::Deny
    }

    async fn hold(
        &self,
        origin: &WebsiteOrigin,
        call: Option<&CommandTag>,
    ) -> oneshot::Receiver<bool> {
        let hook_opt = self.approval_hook.lock().clone();
        if let Some(hook) = hook_opt {
            let approval_id = format!(
                "egress_{}_{}",
                origin.hostname(),
                call.map(|c| c.to_string()).unwrap_or_else(|| "session".to_string())
            );
            self.pending_holds.insert(approval_id.clone(), ());
            let origin_str = format!("{}://{}:{}", origin.scheme(), origin.hostname(), origin.port());
            return hook(
                approval_id,
                ApprovalCategory::NetworkEgress,
                format!("Outbound network request to {}", origin.hostname()),
                format!(
                    "A sandboxed command requested outbound network access to `{origin_str}`."
                ),
                origin.hostname().to_string(),
            );
        }
        let (_tx, rx) = oneshot::channel();
        rx
    }
}

pub struct EgressProxyBridge {
    handle: EgressProxyHandle,
    decider: Arc<SentinelEgressDecider>,
}

impl EgressProxyBridge {
    pub async fn start(
        policy: Arc<SentinelPolicy>,
        allow_private_ips: bool,
    ) -> Result<Self, SandboxError> {
        Self::start_with_headers(policy, allow_private_ips, HashMap::new()).await
    }

    /// Starts a host-side egress proxy configured with per-session / per-Team-Bot injected HTTP headers.
    pub async fn start_with_headers(
        policy: Arc<SentinelPolicy>,
        allow_private_ips: bool,
        extra_headers: HashMap<String, Vec<(String, String)>>,
    ) -> Result<Self, SandboxError> {
        let decider = Arc::new(SentinelEgressDecider {
            policy,
            approval_hook: Mutex::new(None),
            pending_holds: DashMap::new(),
        });

        let options = EgressProxyOptions {
            allow_private_ips,
            header_injector: Arc::new(CompositeHeaderInjector::from_env_and_extra(extra_headers)),
            ..EgressProxyOptions::default()
        };

        let handle = EgressProxy::start_with(
            WebsitePolicy::new(WebsiteAction::Allow, std::iter::empty(), std::iter::empty()),
            decider.clone(),
            options,
        )
            .await
            .map_err(|e| SandboxError::Proxy(e.to_string()))?;

        Ok(Self { handle, decider })
    }

    pub fn set_approval_hook(&self, hook: EgressApprovalHook) {
        *self.decider.approval_hook.lock() = Some(hook);
    }

    pub fn address(&self) -> SocketAddr {
        self.handle.address()
    }

    pub fn mint_call_credential(&self, call_id: &str) -> Result<ProxyCredential, SandboxError> {
        let tag = CommandTag::for_call(&CallId::tool(call_id));
        self.handle
            .mint_call_credential(&tag)
            .map_err(|e| SandboxError::Proxy(e.to_string()))
    }

    pub fn revoke_credential(&self, cred: &ProxyCredential) {
        let _ = self.handle.revoke_credential(cred);
    }
}
