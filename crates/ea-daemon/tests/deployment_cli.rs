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
