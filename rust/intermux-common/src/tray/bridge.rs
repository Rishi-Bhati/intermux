//! One request to a bridge started just for it. The bridge is what the window uses, so the user's
//! saved routes, Recently removed and choices stay right when the tray changes a route.
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// A bridge finishes a change it started within 110 s, a password prompt included.
pub const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: String,
    pub message: String,
}

impl Failure {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The reply to request 1 among the bridge's output lines; events are skipped.
pub fn parse(stdout: &[u8]) -> Result<Value, Failure> {
    let reply = String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|message| message["id"] == 1);
    match reply {
        Some(message) if message["error"].is_object() => {
            let error = &message["error"];
            Err(Failure::new(
                error["code"].as_str().unwrap_or_default(),
                error["message"]
                    .as_str()
                    .unwrap_or("InterMux reported an error."),
            ))
        }
        Some(message) => Ok(message["result"].clone()),
        None => Err(Failure::new("no_reply", "InterMux did not answer.")),
    }
}

/// Starts `command`, sends one request and waits for the answer. Blocking: call it off the UI
/// thread. After `timeout` the bridge is left to finish on its own, never killed mid-change.
pub fn call(
    mut command: Command,
    op: &str,
    args: Value,
    timeout: Duration,
) -> Result<Value, Failure> {
    let cannot = |e: std::io::Error| {
        Failure::new("no_bridge", format!("InterMux could not be started: {e}"))
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(cannot)?;
    let mut line = json!({"v": 1, "id": 1, "op": op, "args": args}).to_string();
    line.push('\n');
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = stdin.write_all(line.as_bytes());
        // The end of the input tells the bridge to exit once the request is done.
        drop(stdin);
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = child.wait();
        let _ = tx.send(out);
    });
    let out = rx
        .recv_timeout(timeout)
        .map_err(|_| Failure::new("timeout", "InterMux did not answer in time."))?;
    parse(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let ok = b"{\"v\":1,\"event\":\"refresh\",\"data\":{}}\n{\"v\":1,\"id\":1,\"result\":{\"a\":2}}\n";
        assert_eq!(parse(ok), Ok(json!({"a": 2})));
        let failed =
            b"{\"v\":1,\"id\":1,\"error\":{\"code\":\"needs_restart\",\"message\":\"x\"}}\n";
        assert_eq!(parse(failed), Err(Failure::new("needs_restart", "x")));
        assert_eq!(parse(b"garbage\n").unwrap_err().code, "no_reply");
    }

    #[cfg(unix)]
    #[test]
    fn round_trip_with_a_real_process() {
        let mut echo = Command::new("sh");
        echo.args([
            "-c",
            r#"read l; case "$l" in *'"op":"move_app"'*) echo '{"v":1,"id":1,"result":true}';; esac; cat"#,
        ]);
        assert_eq!(
            call(echo, "move_app", json!({}), TIMEOUT),
            Ok(Value::Bool(true))
        );
        let mut slow = Command::new("sh");
        slow.args(["-c", "sleep 1"]);
        let late = call(slow, "x", json!({}), Duration::from_millis(50));
        assert_eq!(late.unwrap_err().code, "timeout");
        let missing = call(Command::new("/nonexistent/x"), "x", json!({}), TIMEOUT);
        assert_eq!(missing.unwrap_err().code, "no_bridge");
    }
}
