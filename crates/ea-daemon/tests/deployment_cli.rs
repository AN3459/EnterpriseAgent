use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_mini_deployment_registers_repository_workspace_across_updates() -> anyhow::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let bundle = root.join("bundle");
    let service_home = root.join("service home");
    let mocks = root.join("mocks");
    let extra = root.join("additional workspace");
    for path in [&bundle, &mocks, &extra] {
        fs::create_dir(path)?;
    }
    let deploy = bundle.join("mac-mini-daemon.sh");
    fs::write(
        &deploy,
        include_bytes!("../../../deploy/mac-mini-daemon.sh"),
    )?;
    let executable = |path: &Path, contents: &str| -> std::io::Result<()> {
        fs::write(path, contents)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    };
    executable(
        &bundle.join("ea-daemon"),
        "#!/bin/bash\nif [[ $1 == set-password ]]; then cat >/dev/null; touch \"$EA_DATA_DIR/enterprise_agent.db\"; fi\n",
    )?;
    executable(&mocks.join("launchctl"), "#!/bin/bash\n[[ $1 != print ]]\n")?;
    executable(
        &mocks.join("curl"),
        "#!/bin/bash\nif [[ $1 == --config ]]; then cat >/dev/null; else echo '{\"auth_required\":true}'; fi\n",
    )?;

    executable(
        &mocks.join("python3"),
        r#"#!/bin/bash
if [[ $1 == -m && $2 == venv ]]; then
    mkdir -p "$3/bin"
    cp "$0" "$3/bin/python3"
else
    exit 0
fi
"#,
    )?;
    executable(&mocks.join("soffice"), "#!/bin/bash\nexit 0\n")?;

    let path = std::env::join_paths([mocks.as_path(), Path::new("/usr/bin"), Path::new("/bin")])?;
    let deploy_with = |args: &[&str]| -> anyhow::Result<String> {
        let output = Command::new("/bin/bash")
            .arg(&deploy)
            .args(args)
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &root)
            .env("EA_DAEMON_HOME", &service_home)
            .env("EA_LAUNCH_AGENTS_DIR", root.join("launch agents"))
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    };
    let repositories = service_home.join("repositories");
    let config_path = service_home.join("daemon.env");
    let workspace_line = format!("EA_WORKSPACE_ROOTS={}\n", repositories.display());

    let install = deploy_with(&["install", "--admin-password", "fixture-password"])?;
    assert!(install.contains(&format!("Repository workspace: {}", repositories.display())));
    assert!(repositories.is_dir());
    let fresh_config = fs::read_to_string(&config_path)?;
    assert!(fresh_config.contains(&workspace_line));
    assert!(fresh_config.contains(&format!("EA_OFFICE_PYTHON={}/office-venv/bin/python3\n",service_home.display())));
    assert!(service_home.join("office-venv/.ea-office-packages").is_file());
    let status = deploy_with(&["status"])?;
    assert!(status.contains("Office Python Runtime: ready"));
    assert!(status.contains("LibreOffice Visual Renderer: ready"));

    // Simulate upgrading a prior deployment with its own configured root.
    fs::remove_dir(&repositories)?;
    let legacy_workspace_line = format!("EA_WORKSPACE_ROOTS={}\n", extra.display());
    fs::write(
        &config_path,
        fresh_config.replace(&workspace_line, &legacy_workspace_line),
    )?;
    deploy_with(&["update"])?;
    assert!(repositories.is_dir());
    let expected_config = fresh_config.replace(
        &workspace_line,
        &format!(
            "EA_WORKSPACE_ROOTS={}:{}\n",
            extra.display(),
            repositories.display()
        ),
    );
    assert_eq!(fs::read_to_string(&config_path)?, expected_config);

    for name in ["api", "frontend"] {
        fs::create_dir(repositories.join(name))?;
        fs::write(repositories.join(name).join("README.md"), name)?;
    }
    deploy_with(&["update", "--workspace-root", repositories.to_str().unwrap()])?;
    assert_eq!(fs::read_to_string(&config_path)?, expected_config);
    for name in ["api", "frontend"] {
        assert_eq!(
            fs::read_to_string(repositories.join(name).join("README.md"))?,
            name
        );
    }
    Ok(())
}

#[tokio::test]
async fn deployment_cli_resets_password_and_applies_runtime_options() -> anyhow::Result<()> {
    let binary = env!("CARGO_BIN_EXE_ea-daemon");
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let repos = temp.path().join("team repos");
    let extra_repos = temp.path().join("extra");
    let gateway_token = "test-gateway-token";
    let password = "new-test-password";
    let reset = |principal: &str| {
        Command::new(binary)
            .args(["set-password", "--principal", principal, "--data-dir"])
            .arg(&data)
            .args(["--password", password])
            .output()
    };
    let good = reset("e1001")?;
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    assert!(!String::from_utf8_lossy(&good.stdout).contains(password));
    assert!(!reset("missing-employee")?.status.success());

    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut daemon = Daemon(
        Command::new(binary)
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--data-dir",
            ])
            .arg(&data)
            .arg("--workspace-root")
            .arg(&repos)
            .arg("--workspace-root")
            .arg(&repos)
            .arg("--allow-private-egress")
            .env("EA_AUTH_TOKEN", gateway_token)
            .env("EA_WORKSPACE_ROOTS", &extra_repos)
            .stdout(Stdio::null())
            .spawn()?,
    );
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "daemon exited during startup"
            );
            if client
                .get(format!("{base}/api/health"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    let health: serde_json::Value = client
        .get(format!("{base}/api/health"))
        .bearer_auth(gateway_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let sandbox = health["shell_sandbox"]
        .as_str()
        .expect("daemon shell sandbox status");
    #[cfg(windows)]
    assert!(matches!(
        sandbox,
        "windows-mxc-processcontainer"
            | "windows-mxc-unavailable"
            | "windows-powershell-unavailable"
    ));
    #[cfg(target_os = "macos")]
    assert_eq!(sandbox, "macos-seatbelt");
    #[cfg(not(any(windows, target_os = "macos")))]
    assert_eq!(sandbox, "unavailable");
    let config: serde_json::Value = client
        .get(format!("{base}/api/config"))
        .bearer_auth(gateway_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(config["allow_private_egress_ips"], true);
    assert_eq!(
        config["workspace_roots"],
        serde_json::json!([extra_repos, repos])
    );
    for (password, expected) in [(password, 200), ("123456", 401)] {
        let response = client
            .post(format!("{base}/api/auth/login"))
            .bearer_auth(gateway_token)
            .json(&serde_json::json!({ "employee_id": "E1001", "password": password }))
            .send()
            .await?;
        assert_eq!(response.status().as_u16(), expected);
    }
    let status = Command::new(binary)
        .arg("status")
        .env("EA_PORT", port.to_string())
        .env("EA_AUTH_TOKEN", gateway_token)
        .output()?;
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let text = String::from_utf8(status.stdout)?;
    assert!(text.contains("active sessions: 0") && text.contains(env!("CARGO_PKG_VERSION")));
    assert!(text.contains(&format!("Shell sandbox: {sandbox}")));
    assert!(!text.contains(gateway_token));
    Ok(())
}
