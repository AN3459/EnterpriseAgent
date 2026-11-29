//! Call attribution tags, host/port splitting, and clock traits extracted from `xai-grok-sandbox`.

use std::sync::atomic::{AtomicI64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallKind {
    Tool,
    ShellInit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CallId {
    kind: CallKind,
    id: String,
}

impl CallId {
    const SHELL_INIT_PREFIX: &str = "shell-init:";
    const TOOL_PREFIX: &str = "tool:";

    pub fn tool(id: impl Into<String>) -> CallId {
        CallId {
            kind: CallKind::Tool,
            id: id.into(),
        }
    }

    pub fn shell_init(label: impl Into<String>) -> CallId {
        CallId {
            kind: CallKind::ShellInit,
            id: label.into(),
        }
    }

    pub fn parse(spelling: &str) -> CallId {
        if let Some(id) = spelling.strip_prefix(Self::TOOL_PREFIX) {
            return CallId::tool(id);
        }
        match spelling.strip_prefix(Self::SHELL_INIT_PREFIX) {
            Some(label) => CallId::shell_init(label),
            None => CallId::tool(spelling),
        }
    }

    pub fn kind(&self) -> CallKind {
        self.kind
    }

    pub fn as_str(&self) -> &str {
        &self.id
    }
}

impl std::fmt::Display for CallId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            CallKind::Tool
                if self.id.starts_with(Self::SHELL_INIT_PREFIX)
                    || self.id.starts_with(Self::TOOL_PREFIX) =>
            {
                write!(f, "{}{}", Self::TOOL_PREFIX, self.id)
            }
            CallKind::Tool => f.write_str(&self.id),
            CallKind::ShellInit => write!(f, "{}{}", Self::SHELL_INIT_PREFIX, self.id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CommandTag(String);

impl CommandTag {
    const PREFIX: &str = "grok-";

    pub fn for_call(call: &CallId) -> CommandTag {
        CommandTag(format!("{}{call}", Self::PREFIX))
    }

    pub fn call_id(&self) -> Option<CallId> {
        self.0.strip_prefix(Self::PREFIX).map(CallId::parse)
    }
}

impl std::fmt::Display for CommandTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for CommandTag {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

pub mod grants {
    use super::{AtomicI64, Ordering};

    pub trait Clock: Send + Sync {
        fn now_unix(&self) -> i64;
    }

    pub struct SystemClock;

    impl Clock for SystemClock {
        fn now_unix(&self) -> i64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        }
    }

    pub struct FixedClock(AtomicI64);

    impl FixedClock {
        pub fn at(unix: i64) -> FixedClock {
            FixedClock(AtomicI64::new(unix))
        }

        pub fn advance(&self, seconds: i64) {
            self.0.fetch_add(seconds, Ordering::SeqCst);
        }
    }

    impl Clock for FixedClock {
        fn now_unix(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    pub fn split_host_port(value: &str) -> (&str, Option<&str>) {
        if let Some(rest) = value.strip_prefix('[') {
            return match rest.split_once(']') {
                Some((host, "")) => (host, None),
                Some((host, tail)) => match tail.strip_prefix(':') {
                    Some(port) => (host, Some(port)),
                    None => (value, None),
                },
                None => (value, None),
            };
        }
        match value.split_once(':') {
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (value, None),
        }
    }
}
