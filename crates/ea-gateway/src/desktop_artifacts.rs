//! Validated report bytes. Never accept a host path or a model-supplied filename.
use anyhow::{Result, ensure};
pub fn report(bytes: &[u8]) -> Result<String> {
    ensure!(bytes.len() <= 1024 * 1024);
    let mut rows = std::str::from_utf8(bytes)?.lines();
    ensure!(rows.next() == Some("week,quality"));
    let mut count = 0;
    for row in rows {
        let (week, quality) = row
            .split_once(',')
            .ok_or_else(|| anyhow::anyhow!("format"))?;
        ensure!(
            week.is_ascii()
                && week.len() == 8
                && week[0..4].bytes().all(|b| b.is_ascii_digit())
                && &week[4..6] == "-W"
                && week[6..].bytes().all(|b| b.is_ascii_digit())
                && (1..=53).contains(&week[6..].parse::<u8>()?)
        );
        ensure!(
            quality.len() <= 3
                && quality.bytes().all(|b| b.is_ascii_digit())
                && quality.parse::<u8>()? <= 100
        );
        count += 1;
    }
    ensure!(count > 0);
    Ok(blake3::hash(bytes).to_hex().to_string())
}
#[test]
fn csv_content_contract() {
    assert!(report(b"week,quality\n2026-W04,93\n").is_ok());
    for x in [
        "week,quality\n2026-W04,=1",
        "week,quality\n2026-W54,78",
        "week,quality",
        "week,quality\n2026-W41,101",
    ] {
        assert!(report(x.as_bytes()).is_err())
    }
}
