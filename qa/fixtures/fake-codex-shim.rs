//! Launches the deterministic JavaScript Codex app-server fixture.
//! QA installs this binary as `codex.exe` on an otherwise empty PATH.

fn main() {
    let status =
        std::process::Command::new(std::env::var("TT_QA_NODE").expect("TT_QA_NODE is required"))
            .arg(std::env::var("TT_QA_SCRIPT").expect("TT_QA_SCRIPT is required"))
            .args(std::env::args().skip(1))
            .status()
            .expect("start fake Codex fixture");
    std::process::exit(status.code().unwrap_or(1));
}
