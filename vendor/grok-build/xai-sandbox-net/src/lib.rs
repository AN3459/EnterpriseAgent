//! Minimal network policy and call-attribution types extracted from `xai-grok-sandbox`
//! so `xai-grok-egress-proxy` runs without process-global config or `nono` coupling.

pub mod command;
pub mod network_policy;

pub use network_policy::{
    ChildNetworkPolicy, NETWORK_POLICY_SNAPSHOT_VERSION, NetworkPolicySnapshot,
    NetworkPolicySnapshotError, WebsiteAction, WebsiteOrigin, WebsiteOriginError, WebsitePolicy,
};
