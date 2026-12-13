#![cfg(unix)]

use std::{
    fs::{self, File, FileTimes},
    net::TcpListener,
    process::{Child, Command},
    time::{Duration, SystemTime},
};

use serde_json::Value;

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn health_keeps_the_running_binary_version_after_a_rebuild() {
    let workspace = tempfile::tempdir().unwrap();
    let binary = workspace.path().join("ea-daemon");
    fs::copy(env!("CARGO_BIN_EXE_ea-daemon"), &binary).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut daemon = Daemon(
        Command::new(&binary)
            .args(["serve", "--host", "127.0.0.1", "--port"])
            .arg(address.port().to_string())
            .arg("--data-dir")
            .arg(workspace.path().join("data"))
            .env("EA_AUTH_TOKEN", "health-test")
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let health_url = format!("http://{address}/api/health");
    let before: Value = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "Daemon exited early"
            );
            if let Ok(response) = client.get(&health_url).bearer_auth("health-test").send().await {
                break response.error_for_status().unwrap().json().await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Daemon should be reachable");
    assert_eq!(before["pid"], daemon.0.id());
    let running_mtime = before["binary_mtime_ms"].as_i64().unwrap();

    // Cargo replaces the same release path while the old process is still serving.
    let replacement = workspace.path().join("rebuild");
    fs::copy(&binary, &replacement).unwrap();
    File::open(&replacement)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(30)))
        .unwrap();
    fs::rename(replacement, binary).unwrap();

    let after: Value = client
        .get(health_url)
        .bearer_auth("health-test")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["binary_mtime_ms"], running_mtime);
}
