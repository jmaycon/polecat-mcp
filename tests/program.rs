//! The program itself, started with environment variables as a container starts it.

use std::{
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

fn polecat(settings: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_polecat-mcp"));
    command.env_clear().stdout(Stdio::null()).stderr(Stdio::piped()).envs(settings.iter().copied());
    command
}

#[test]
fn it_starts_with_one_token_and_reports_its_health() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let listen = format!("0.0.0.0:{port}");
    // Compose passes settings that are not set as empty.
    let empty = ["POLECAT_TOKENS", "POLECAT_CRAWL4AI", "POLECAT_CRAWL4AI_TOKEN", "POLECAT_USER_AGENT", "POLECAT_ALLOW_HOSTS", "POLECAT_DENY_HOSTS"];
    let mut settings = vec![("POLECAT_LISTEN", listen.as_str()), ("POLECAT_TOKEN", "0123456789abcdef")];
    settings.extend(empty.map(|name| (name, "")));
    let healthy = || polecat(&settings).arg("--health").output().unwrap().status.success();
    assert!(!healthy());
    let mut server = polecat(&settings).spawn().unwrap();
    let well = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        healthy()
    });
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(well);
}

#[test]
fn it_refuses_unsafe_or_wrong_settings_and_says_why() {
    let token = ("POLECAT_TOKEN", "0123456789abcdef");
    let all = ("POLECAT_LISTEN", "0.0.0.0:0");
    for (settings, why) in [
        (vec![], "set POLECAT_TOKEN"),
        (vec![("POLECAT_TOKEN", "short")], "shorter than 16"),
        (vec![("POLECAT_OPEN", "true"), all], "only on a loopback address"),
        (vec![("POLECAT_OPEN", "true"), token], "not both"),
        (vec![("POLECAT_TOKENS", "/missing")], "cannot read /missing"),
        (vec![token, ("POLECAT_PASSAGES", "99")], "99 is not in 1..=20"),
        (vec![token, ("POLECAT_HOST_DELAY", "-1")], "give 0 to 3600 seconds"),
        (vec![token, ("POLECAT_CRAWL4AI", "nonsense")], "address of Crawl4AI is not valid"),
    ] {
        let output = polecat(&settings).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && said.contains(why), "{settings:?}: {said}");
        assert!(!said.contains(token.1), "{said}");
    }
}
