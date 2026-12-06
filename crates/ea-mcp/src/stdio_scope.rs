//! Host isolation for programs configured by non-system-admin Agents.
use std::path::Path;

use tokio::process::Command;

pub(crate) fn is_available() -> bool {
    cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file()
}

#[cfg(target_os = "macos")]
pub(crate) fn command(
    data_dir: &Path,
    id: &str,
    executable: &str,
    args: &[String],
    filesystem: bool,
) -> anyhow::Result<Command> {
    use std::path::PathBuf;

    let sandbox = Path::new("/usr/bin/sandbox-exec");
    anyhow::ensure!(sandbox.is_file(), "Isolated Stdio is unavailable");
    let data_dir = data_dir.canonicalize()?;
    let scratch = data_dir.join("mcp-runtime").join(id);
    std::fs::create_dir_all(&scratch)?;
    let scratch = scratch.canonicalize()?;
    anyhow::ensure!(
        scratch.starts_with(&data_dir),
        "Invalid Stdio scratch directory"
    );
    let executable = if Path::new(executable).components().count() > 1 {
        PathBuf::from(executable).canonicalize()?
    } else {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .map(|dir| dir.join(executable))
            .find(|path| path.is_file())
            .ok_or_else(|| anyhow::anyhow!("Stdio command not found"))?
    };

    let escaped = |path: &Path| -> String {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    };
    let home = escaped(&scratch);
    let data = escaped(&data_dir);
    let mut profile = format!(
        r#"(version 1)
(deny default)
(allow process-exec process-fork signal sysctl-read mach-lookup ipc-posix-shm*)
(allow file-read-metadata)
(allow file-read* (subpath "/System") (subpath "/Library/Apple") (subpath "/usr")
    (subpath "/bin") (subpath "/sbin") (subpath "/opt/homebrew") (subpath "/private/etc")
    (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom") (subpath "{home}"))
(allow file-write* (subpath "{home}") (literal "/dev/null"))
(allow network-outbound (remote ip "*:*") (literal "/private/var/run/mDNSResponder"))
"#
    );
    // Toolchains can live in scoped home directories, for example asdf or nvm installs.
    // Grant the resolved tool's actual executable and private installation assets.
    let resolved = executable.canonicalize()?;
    let home_path = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(home_path) = home_path.as_ref() {
        for root in [
            ".nvm/versions",
            ".local/share/uv/tools",
            ".asdf/installs",
            ".volta/tools",
            ".cargo/bin",
        ] {
            let root = home_path.join(root);
            if resolved.starts_with(&root) {
                profile.push_str(&format!(
                    "(allow file-read* (subpath \"{}\"))\n",
                    escaped(&root)
                ));
            }
        }
    }
    profile.push_str(&format!(
        "(allow file-read* (literal \"{}\"))\n",
        escaped(&resolved)
    ));
    for arg in args {
        let path = Path::new(arg);
        if path.is_absolute()
            && let Ok(path) = path.canonicalize()
        {
            if path.is_file() {
                profile.push_str(&format!(
                    "(allow file-read* (literal \"{}\"))\n",
                    escaped(&path)
                ));
            } else if filesystem
                && path.is_dir()
                && !path.starts_with(&data_dir)
                && !data_dir.starts_with(&path)
            {
                profile.push_str(&format!(
                    "(allow file-read* file-write* (subpath \"{}\"))\n",
                    escaped(&path)
                ));
            }
        }
    }
    profile.push_str(&format!(
        "(deny file-read* file-write* (require-all (subpath \"{data}\") (require-not (subpath \"{home}\"))))"
    ));
    let mut command = Command::new(sandbox);
    command
        .arg("-p")
        .arg(profile)
        .arg(executable)
        .args(args)
        .current_dir(&scratch);
    Ok(command)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn command(
    _data_dir: &Path,
    _id: &str,
    _executable: &str,
    _args: &[String],
    _filesystem: bool,
) -> anyhow::Result<Command> {
    anyhow::bail!("This host does not provide isolated Stdio execution")
}
