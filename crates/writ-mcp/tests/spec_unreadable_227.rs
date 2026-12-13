//! Finding 227 (0.4.7 item 10), MCP surface: the `writ_seal` tool on a spec
//! whose record exists but cannot be read returns the 218 message naming the
//! file and the error, not "spec not found". Ignored with 227 until Amis
//! lands item 10.
//!
//! The MCP server runs the writ binary (`run_writ`); `writ_seal` sends
//! `seal -s <summary> --agent <id> --spec <id> --paths <files>`, so the test
//! sends exactly that through the public `run_writ` (the tool method itself
//! is private to the crate). The binary is `WRIT_BIN_UNDER_TEST`, else the
//! workspace's `target/debug/writ` (built by `cargo test` for writ-cli or
//! `cargo build -p writ-cli`); the test says so and stops when neither exists.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use writ_mcp::WritMcpServer;

fn writ_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WRIT_BIN_UNDER_TEST") {
        return Some(PathBuf::from(p)).filter(|p| p.exists());
    }
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/writ");
    p.exists().then_some(p)
}

fn result_text(result: &rmcp::model::CallToolResult) -> String {
    let val = serde_json::to_value(&result.content).unwrap();
    val.as_array().unwrap()[0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn run(bin: &Path, dir: &Path, args: &[&str]) {
    let out = Command::new(bin)
        .args(args)
        .current_dir(dir)
        .env("WRIT_AGENT_ID", "alpha")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "writ {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[ignore = "finding 227: writ_seal on an unreadable spec record says 'spec not found' (0.4.7 item 10, Amis)"]
fn f227_mcp_seal_names_the_unreadable_record_and_its_error() {
    let Some(bin) = writ_bin() else {
        eprintln!("no writ binary: set WRIT_BIN_UNDER_TEST or build writ-cli");
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("writ-m227-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    run(&bin, &dir, &["init", "-y", "--bare", "--no-git"]);
    run(
        &bin,
        &dir,
        &["spec", "add", "--id", "s", "--title", "s", "--claim"],
    );
    std::fs::write(dir.join(".writ/specs/s.json"), "{not json\n").unwrap();
    std::fs::write(dir.join("f.txt"), "work\n").unwrap();

    let server = WritMcpServer::new(
        bin.to_string_lossy().into_owned(),
        dir.to_string_lossy().into_owned(),
    );
    let res = server
        .run_writ(&[
            "seal", "-s", "work", "--agent", "alpha", "--spec", "s", "--paths", "f.txt",
        ])
        .unwrap();
    let t = result_text(&res);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !t.contains("spec not found"),
        "227: not 'spec not found' for a record that exists: {t}"
    );
    assert!(
        t.contains("s.json") && t.contains("could not be read"),
        "227: the 218 message names the file and says it could not be read: {t}"
    );
}
