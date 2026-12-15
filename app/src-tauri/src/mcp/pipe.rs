//! The named pipe AI apps reach the server through. Only the current user can open it, and
//! only from this PC. Each client gets its own thread; the pipe is created before the first
//! client connects, so a start that fails (name taken, no rights) is reported at once.

use super::{protocol, winsec, Host};
use std::fs::File;
use std::io::BufReader;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};

const BUFFER: u32 = 64 * 1024;

/// Set once this process has created a pipe, so later starts (access turned off and on again)
/// do not demand to be the first instance while old connections may still be open.
static CREATED_ONCE: AtomicBool = AtomicBool::new(false);

/// A running server. `stop` ends the accept loop; clients already connected keep their
/// connection until they close it, but every request they send is checked against the
/// current access setting, so turning access off stops them at once.
pub struct PipeServer {
    stop: Arc<AtomicBool>,
    name: String,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The security descriptor of the pipe: one entry, full access for this user, nobody else.
struct UserOnly {
    descriptor: PSECURITY_DESCRIPTOR,
    attributes: SECURITY_ATTRIBUTES,
}

// SAFETY: the descriptor is plain memory owned by this struct and never mutated after creation.
unsafe impl Send for UserOnly {}

impl UserOnly {
    fn new() -> Result<Self, String> {
        let sid = winsec::current_user_sid()?;
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})").encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; on success the system allocates `descriptor`, freed in Drop.
        let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) };
        if ok == 0 {
            return Err("could not build the pipe's access rules".into());
        }
        Ok(Self {
            descriptor,
            attributes: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
        })
    }
}

impl Drop for UserOnly {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.descriptor) };
    }
}

fn create_instance(name: &[u16], access: &UserOnly, first: bool) -> Result<HANDLE, String> {
    let open_mode = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    // SAFETY: `name` is NUL-terminated and `access` outlives the call.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            255,
            BUFFER,
            BUFFER,
            0,
            &access.attributes,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        // SAFETY: reads the thread's last error.
        let code = unsafe { GetLastError() };
        return Err(format!("could not create the pipe (Windows error {code})"));
    }
    Ok(h)
}

/// Waits for a client on this instance. False if the wait failed.
fn wait_for_client(h: HANDLE) -> bool {
    // SAFETY: `h` is a valid pipe handle owned by the caller.
    unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED }
}

/// A handle that is closed when dropped, for an instance nobody connected to.
struct Owned(HANDLE);
unsafe impl Send for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: closes a handle this struct owns.
        unsafe { CloseHandle(self.0) };
    }
}

fn serve_client(host: Arc<dyn Host>, connected: Owned) {
    let handle = connected.0;
    std::mem::forget(connected); // the File below owns the handle from here
    // SAFETY: the handle is valid and now owned by the File, which closes it on drop.
    let file = unsafe { File::from_raw_handle(handle as RawHandle) };
    let _ = protocol::serve(&*host, BufReader::new(&file), &file);
    // SAFETY: tells the client the connection is over before the handle closes.
    unsafe { DisconnectNamedPipe(handle) };
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Creates the pipe `name` and starts accepting clients.
pub fn start(host: Arc<dyn Host>, name: &str) -> Result<PipeServer, String> {
    let access = UserOnly::new()?;
    let wide = to_wide(name);
    let first = !CREATED_ONCE.swap(true, Ordering::SeqCst);
    let mut instance = Owned(create_instance(&wide, &access, first)?);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_loop = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("recallos-mcp-pipe".into())
        .spawn(move || loop {
            if !wait_for_client(instance.0) || stop_loop.load(Ordering::SeqCst) {
                return; // `instance` closes on the way out
            }
            // Make the next instance first, so a client arriving now finds the pipe.
            let next = match create_instance(&wide, &access, false) {
                Ok(h) => Owned(h),
                Err(_) => return,
            };
            let connected = std::mem::replace(&mut instance, next);
            let host = Arc::clone(&host);
            // If the thread cannot start, the closure is dropped and with it the handle.
            let _ = std::thread::Builder::new()
                .name("recallos-mcp-client".into())
                .spawn(move || serve_client(host, connected));
        })
        .map_err(|e| format!("could not start the pipe thread: {e}"))?;
    Ok(PipeServer { stop, name: name.to_string(), thread: Some(thread) })
}

impl PipeServer {
    /// Stops accepting clients and closes the listening pipe.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let Some(t) = self.thread.take() else { return };
        // The accept loop is blocked in ConnectNamedPipe: a throwaway connection wakes it. If it
        // is between two clients there may be no free instance for a moment (the open then
        // fails), so keep trying until the loop has seen the stop flag and ended.
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !t.is_finished() && std::time::Instant::now() < give_up {
            let _ = std::fs::OpenOptions::new().read(true).write(true).open(&self.name);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if t.is_finished() {
            let _ = t.join();
        }
        // Otherwise the thread is left to end on its own with the process: never hang the app.
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::McpAccess;
    use crate::mcp::tests::TestHost;
    use std::io::{BufRead, Write};

    fn unique_name() -> String {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        winsec::pipe_name_for(&format!("test-{}-{n}", std::process::id()))
    }

    fn connect(name: &str) -> File {
        for _ in 0..50 {
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(name) {
                return f;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("could not connect to {name}");
    }

    fn ask(f: &File, line: &str) -> serde_json::Value {
        (&*f).write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        BufReader::new(f).read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    #[test]
    fn a_client_can_talk_to_the_server_over_the_pipe() {
        let host = Arc::new(TestHost::new(McpAccess::ReadWrite));
        let name = unique_name();
        let server = start(host.clone(), &name).unwrap();
        let c = connect(&name);
        let r = ask(&c, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"pipe-test"}}}"#);
        assert_eq!(r["result"]["serverInfo"]["name"], "recallos");
        let r = ask(&c, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"save_memory","arguments":{"text":"over the pipe"}}}"#);
        assert_eq!(r["result"]["isError"], false);
        let src: String = host.conn.lock().unwrap().query_row("SELECT source_app FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(src, "pipe-test (MCP)");
        drop(c);
        server.stop();
    }

    #[test]
    fn two_clients_can_be_connected_at_once() {
        let host = Arc::new(TestHost::new(McpAccess::ReadOnly));
        let name = unique_name();
        let server = start(host, &name).unwrap();
        let a = connect(&name);
        let b = connect(&name);
        assert_eq!(ask(&a, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)["id"], 1);
        assert_eq!(ask(&b, r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#)["id"], 9);
        drop((a, b));
        server.stop();
    }

    #[test]
    fn stopping_closes_the_pipe() {
        let host = Arc::new(TestHost::new(McpAccess::ReadOnly));
        let name = unique_name();
        start(host, &name).unwrap().stop();
        assert!(std::fs::OpenOptions::new().read(true).write(true).open(&name).is_err());
    }

    #[test]
    fn a_notification_is_answered_with_an_empty_line() {
        let host = Arc::new(TestHost::new(McpAccess::ReadOnly));
        let name = unique_name();
        let server = start(host, &name).unwrap();
        let c = connect(&name);
        (&c).write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n").unwrap();
        let mut reply = String::new();
        BufReader::new(&c).read_line(&mut reply).unwrap();
        assert_eq!(reply, "\n");
        drop(c);
        server.stop();
    }

    #[test]
    fn the_first_instance_of_a_name_cannot_be_taken_over() {
        let access = UserOnly::new().unwrap();
        let wide = to_wide(&unique_name());
        let first = Owned(create_instance(&wide, &access, true).unwrap());
        assert!(create_instance(&wide, &access, true).is_err(), "FILE_FLAG_FIRST_PIPE_INSTANCE refuses a second creator");
        drop(first);
    }

    /// Compare the live pipe's sole trustee directly. SDDL can abbreviate
    /// the same user as an alias (e.g. LA on a hosted Windows runner).
    fn assert_user_only(f: &File) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSidToSidW, GetSecurityInfo, SE_KERNEL_OBJECT,
        };
        use windows_sys::Win32::Security::{
            EqualSid, GetAce, GetSecurityDescriptorControl, ACCESS_ALLOWED_ACE,
            ACL, DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED,
        };
        use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;

        let sid = to_wide(&winsec::current_user_sid().unwrap());
        // SAFETY: the live handle supplies a system-validated ACL. Its ACE
        // and SID are borrowed only while the descriptor is alive.
        unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let mut acl: *mut ACL = std::ptr::null_mut();
            let r = GetSecurityInfo(
                f.as_raw_handle() as HANDLE,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut sd,
            );
            assert_eq!(r, 0, "GetSecurityInfo failed");
            let mut control = 0;
            let mut revision = 0;
            assert_ne!(GetSecurityDescriptorControl(sd, &mut control, &mut revision), 0);
            assert_ne!(control & SE_DACL_PROTECTED, 0, "must not inherit permissions");
            assert!(!acl.is_null());
            assert_eq!((*acl).AceCount, 1);
            let mut raw = std::ptr::null_mut();
            assert_ne!(GetAce(acl, 0, &mut raw), 0);
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!((*ace).Header.AceType, ACCESS_ALLOWED_ACE_TYPE as u8);
            let mut expected = std::ptr::null_mut();
            assert_ne!(ConvertStringSidToSidW(sid.as_ptr(), &mut expected), 0);
            let same = EqualSid(std::ptr::addr_of_mut!((*ace).SidStart).cast(), expected);
            LocalFree(expected);
            LocalFree(sd);
            assert_ne!(same, 0, "the only trustee must be the current user");
        }
    }

    #[test]
    fn stopping_right_after_a_connection_never_hangs() {
        // The accept loop may still be creating its next instance when stop arrives.
        for _ in 0..40 {
            let host = Arc::new(TestHost::new(McpAccess::ReadOnly));
            let name = unique_name();
            let server = start(host, &name).unwrap();
            let c = connect(&name);
            drop(c);
            let began = std::time::Instant::now();
            server.stop();
            assert!(began.elapsed() < std::time::Duration::from_secs(4), "stop took {:?}", began.elapsed());
        }
    }

    #[test]
    fn the_pipe_grants_access_to_this_user_only() {
        let host = Arc::new(TestHost::new(McpAccess::ReadOnly));
        let name = unique_name();
        let server = start(host, &name).unwrap();
        let c = connect(&name);
        assert_user_only(&c);
        drop(c);
        server.stop();
    }
}
