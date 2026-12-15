//! `recallos-mcp`: the program AI apps launch to reach RecallOS.
//!
//! Claude Desktop and Claude Code start MCP servers as programs and talk to them over
//! stdin/stdout. The library lives in the running RecallOS app, so this bridge only relays: each
//! line from the AI app goes to RecallOS over the current user's named pipe, and the one line
//! that comes back goes to the AI app. It never opens the library itself, and never starts the
//! app (an app started from inside another app's sandbox would open a different data folder).
//! Nothing but protocol messages is ever written to stdout; messages for people go to stderr.

#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
#[path = "../mcp/winsec.rs"]
mod winsec;

use std::io::{self, BufRead, Write};

/// Sends each line of `input` to the app and writes the app's one-line answer to `output`.
/// An empty answer (the app's acknowledgement of a notification) is not forwarded.
fn relay(
    input: &mut impl BufRead,
    to_app: &mut impl Write,
    from_app: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<()> {
    let mut line = String::new();
    let mut answer = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(()); // the AI app closed its end: done
        }
        let msg = line.trim_end_matches(['\r', '\n']);
        if msg.trim().is_empty() {
            continue;
        }
        to_app.write_all(msg.as_bytes())?;
        to_app.write_all(b"\n")?;
        to_app.flush()?;
        answer.clear();
        if from_app.read_line(&mut answer)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "RecallOS closed the connection",
            ));
        }
        let reply = answer.trim_end_matches(['\r', '\n']);
        if !reply.is_empty() {
            output.write_all(reply.as_bytes())?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(windows)]
fn connect(name: &str, wait: std::time::Duration) -> io::Result<std::fs::File> {
    let started = std::time::Instant::now();
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(name) {
            Ok(f) => return Ok(f),
            // 2 = no such pipe (the app is not running), 231 = every instance is busy for a moment.
            Err(e) if matches!(e.raw_os_error(), Some(2) | Some(231)) && started.elapsed() < wait => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Refuses a pipe that another user's program could have created under the same name.
#[cfg(windows)]
fn check_server_is_ours(pipe: &std::fs::File) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let mut pid = 0u32;
    // SAFETY: the handle is a valid pipe handle for the duration of the call.
    let ok = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) };
    if ok == 0 {
        return Err("could not tell which program is on the other end of the pipe".into());
    }
    if winsec::process_owner_sid(pid)? != winsec::current_user_sid()? {
        return Err("the pipe belongs to a program run by a different user, so it was not used".into());
    }
    Ok(())
}

#[cfg(windows)]
fn pair(reader: &mut impl BufRead, writer: &mut impl Write) -> Result<(), &'static str> {
    let denied = "Re-pair this client in RecallOS Settings and replace the old command.";
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2
        || args[0] != "--connection"
        || args[1].len() != 32
        || !args[1].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(denied);
    }
    let secret = keyring::Entry::new("com.recallos.app.mcp", &args[1])
        .map_err(|_| denied)?
        .get_password()
        .map_err(|_| denied)?;
    let msg = serde_json::json!({"jsonrpc":"2.0","id":0,"method":"recallos/pair","params":{"secret":secret}});
    writeln!(writer, "{msg}")
        .and_then(|_| writer.flush())
        .map_err(|_| denied)?;
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|_| denied)?;
    let answer: serde_json::Value = serde_json::from_str(&line).map_err(|_| denied)?;
    if answer["id"] != 0 || !answer["result"].is_object() {
        return Err(denied);
    }
    Ok(())
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    let name = match winsec::pipe_name() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("recallos-mcp: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pipe = match connect(&name, std::time::Duration::from_secs(5)) {
        Ok(p) => p,
        Err(e) if e.raw_os_error() == Some(2) || e.raw_os_error() == Some(231) => {
            eprintln!(
                "recallos-mcp: RecallOS isn't running, or AI app access is off in its Settings. \
                 Start RecallOS from the Start menu, check Settings, AI apps, and try again."
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("recallos-mcp: could not open the connection to RecallOS: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = check_server_is_ours(&pipe) {
        eprintln!("recallos-mcp: {e}");
        return ExitCode::FAILURE;
    }
    let mut reader = io::BufReader::new(&pipe);
    let mut writer = &pipe;
    if let Err(e) = pair(&mut reader, &mut writer) {
        eprintln!("recallos-mcp: {e}");
        return ExitCode::FAILURE;
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let result = relay(&mut stdin.lock(), &mut writer, &mut reader, &mut stdout.lock());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("recallos-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("recallos-mcp only works on Windows.");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run(input: &str, app_says: &str) -> (io::Result<()>, String, String) {
        let mut to_app = Vec::new();
        let mut out = Vec::new();
        let r = relay(
            &mut Cursor::new(input.to_string()),
            &mut to_app,
            &mut Cursor::new(app_says.to_string()),
            &mut out,
        );
        (r, String::from_utf8(to_app).unwrap(), String::from_utf8(out).unwrap())
    }

    #[test]
    fn each_request_line_goes_to_the_app_and_its_answer_comes_back() {
        let (r, sent, out) = run("{\"id\":1}\n{\"id\":2}\n", "{\"result\":1}\n{\"result\":2}\n");
        assert!(r.is_ok());
        assert_eq!(sent, "{\"id\":1}\n{\"id\":2}\n");
        assert_eq!(out, "{\"result\":1}\n{\"result\":2}\n");
    }

    #[test]
    fn an_empty_answer_to_a_notification_is_not_forwarded() {
        let (r, sent, out) = run(
            "{\"method\":\"notifications/initialized\"}\n{\"id\":1}\n",
            "\n{\"result\":1}\n",
        );
        assert!(r.is_ok());
        assert_eq!(sent.lines().count(), 2);
        assert_eq!(out, "{\"result\":1}\n");
    }

    #[test]
    fn blank_input_lines_and_crlf_are_tidied() {
        let (r, sent, out) = run("\n  \n{\"id\":1}\r\n", "{\"result\":1}\r\n");
        assert!(r.is_ok());
        assert_eq!(sent, "{\"id\":1}\n");
        assert_eq!(out, "{\"result\":1}\n");
    }

    #[test]
    fn a_closed_app_connection_is_an_error_not_a_hang() {
        let (r, _, out) = run("{\"id\":1}\n", "");
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(out, "");
    }

    #[test]
    fn nothing_but_the_apps_answers_reaches_stdout() {
        let (_, _, out) = run("{\"id\":1}\n", "{\"result\":\"ok\"}\n");
        assert!(out.lines().all(|l| l.starts_with('{')));
    }
}
