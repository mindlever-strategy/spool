//! Windows helpers shared by the app and the `recallos-mcp` bridge (which includes this file
//! with `#[path]`, so it does not link the whole app): who the current user is, who owns a
//! process, and the name of the per-user pipe.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_INFORMATION};

/// The user-SID string of the owner of an access token, e.g. `S-1-5-21-...`.
fn token_user_sid(token: HANDLE) -> Result<String, String> {
    // SAFETY: plain Win32 calls with buffers sized by the first call; the SID string the system
    // allocates is copied and freed before returning.
    unsafe {
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len);
        if len == 0 {
            return Err("could not read the user of this process".into());
        }
        // u64 backing so the buffer is aligned for TOKEN_USER.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
            return Err("could not read the user of this process".into());
        }
        let user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut wide: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut wide) == 0 || wide.is_null() {
            return Err("could not read the user of this process".into());
        }
        let mut n = 0;
        while *wide.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(wide, n));
        LocalFree(wide.cast());
        Ok(s)
    }
}

/// The SID of the user running this process.
pub fn current_user_sid() -> Result<String, String> {
    // SAFETY: the token handle is closed on every path.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err("could not open this process's token".into());
        }
        let r = token_user_sid(token);
        CloseHandle(token);
        r
    }
}

/// The SID of the user a process (by id) runs as. Used by the bridge (which includes this file)
/// to check who is on the other end of the pipe; the app itself does not call it.
#[allow(dead_code)]
pub fn process_owner_sid(pid: u32) -> Result<String, String> {
    // SAFETY: both handles are closed on every path.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid);
        if process.is_null() {
            return Err("could not open the process on the other end of the pipe".into());
        }
        let mut token: HANDLE = null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if opened == 0 {
            return Err("could not read who owns the process on the other end of the pipe".into());
        }
        let r = token_user_sid(token);
        CloseHandle(token);
        r
    }
}

/// Name of the pipe for one user. The user's SID is in it, so two users on one PC never share a pipe.
pub fn pipe_name_for(sid: &str) -> String {
    format!(r"\\.\pipe\recallos-mcp-{sid}")
}

pub fn pipe_name() -> Result<String, String> {
    Ok(pipe_name_for(&current_user_sid()?))
}
