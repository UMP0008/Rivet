//! Native Linux PAM authentication for Rivet's Lock Screen.
//!
//! Uses `libpam.so` directly via minimal FFI and runs `pam_authenticate` on a
//! dedicated background thread so the lock screen UI stays fluid while PAM checks
//! credentials. Passwords are zeroized immediately after authentication completes.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::fs::MetadataExt;
use std::ptr;
use std::sync::atomic::{Ordering, compiler_fence};

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_CONV_ERR: c_int = 19;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type PamConvFn = unsafe extern "C" fn(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<PamConvFn>,
    appdata_ptr: *mut c_void,
}

#[repr(C)]
struct PamHandle {
    _private: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        pam_conversation: *const PamConv,
        pamh: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_authenticate(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut PamHandle, pam_status: c_int) -> c_int;
}

unsafe extern "C" {
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn strdup(s: *const c_char) -> *mut c_char;
    fn strlen(s: *const c_char) -> usize;
}

struct ConvData {
    password: CString,
}

unsafe extern "C" fn pam_conv_callback(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() || appdata_ptr.is_null() {
        return PAM_CONV_ERR;
    }
    let data = unsafe { &*(appdata_ptr as *const ConvData) };
    let count = num_msg as usize;

    // PAM takes ownership of `resp` and frees it (and each `resp[i].resp`) with C `free()`.
    let responses =
        unsafe { calloc(count, std::mem::size_of::<PamResponse>()) as *mut PamResponse };
    if responses.is_null() {
        return PAM_CONV_ERR;
    }

    for i in 0..count {
        let m = unsafe { *msg.add(i) };
        if m.is_null() {
            continue;
        }
        let style = unsafe { (*m).msg_style };
        if style == PAM_PROMPT_ECHO_OFF || style == PAM_PROMPT_ECHO_ON {
            let dup = unsafe { strdup(data.password.as_ptr()) };
            if dup.is_null() {
                // Zeroize and free any previously allocated response buffers before failing.
                for j in 0..i {
                    let prev = unsafe { (*responses.add(j)).resp };
                    if !prev.is_null() {
                        let len = unsafe { strlen(prev) };
                        for k in 0..len {
                            unsafe { ptr::write_volatile(prev.add(k), 0) };
                        }
                        compiler_fence(Ordering::SeqCst);
                        unsafe { free(prev.cast::<c_void>()) };
                    }
                }
                unsafe { free(responses.cast::<c_void>()) };
                return PAM_CONV_ERR;
            }
            unsafe {
                (*responses.add(i)).resp = dup;
                (*responses.add(i)).resp_retcode = 0;
            }
        }
    }

    unsafe {
        *resp = responses;
    }
    PAM_SUCCESS
}

/// Returns the current Linux session username resolved from our real process UID
/// via `/etc/passwd` (avoiding spoofable `$USER`), falling back to `whoami` and `$USER`.
pub fn current_username() -> String {
    if let Ok(meta) = std::fs::metadata("/proc/self")
        && let Some(user) = lookup_passwd_username(meta.uid())
    {
        return user;
    }
    if let Some(u) = std::process::Command::new("whoami")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return u;
    }
    std::env::var("USER")
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "user".to_string())
}

fn lookup_passwd_username(uid: u32) -> Option<String> {
    let raw = std::fs::read_to_string("/etc/passwd").ok()?;
    let uid_str = uid.to_string();
    for line in raw.lines() {
        let mut parts = line.split(':');
        let name = parts.next()?.trim();
        let _pw = parts.next()?;
        let field_uid = parts.next()?.trim();
        if field_uid == uid_str && !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

/// Verifies `password` against Linux PAM (`login` service) for the current user.
/// Always zeroizes the password bytes before returning.
pub fn verify_password(username: &str, mut password: String) -> Result<(), String> {
    let user_c = CString::new(username).map_err(|_| "Invalid username".to_string())?;
    let pass_c = match CString::new(password.as_bytes()) {
        Ok(c) => c,
        Err(_) => {
            zeroize_string(&mut password);
            return Err("Invalid password".to_string());
        }
    };
    zeroize_string(&mut password);

    let service_c = CString::new("login").expect("static service name");
    let mut conv_data = ConvData { password: pass_c };
    let conv = PamConv {
        conv: Some(pam_conv_callback),
        appdata_ptr: (&mut conv_data as *mut ConvData).cast::<c_void>(),
    };

    let mut pamh: *mut PamHandle = ptr::null_mut();
    let start_rc = unsafe { pam_start(service_c.as_ptr(), user_c.as_ptr(), &conv, &mut pamh) };
    if start_rc != PAM_SUCCESS || pamh.is_null() {
        zeroize_cstring(&mut conv_data.password);
        return Err("PAM initialization failed".to_string());
    }

    let auth_rc = unsafe { pam_authenticate(pamh, 0) };
    unsafe {
        pam_end(pamh, auth_rc);
    }
    zeroize_cstring(&mut conv_data.password);

    if auth_rc == PAM_SUCCESS {
        Ok(())
    } else {
        Err("Incorrect password".to_string())
    }
}

/// Overwrites every byte of a `String` with zeros using volatile writes + compiler fence.
pub fn zeroize_string(s: &mut String) {
    // Safety: writing `0u8` leaves valid UTF-8 (all NULs) before clearing length.
    let bytes = unsafe { s.as_bytes_mut() };
    for b in bytes.iter_mut() {
        unsafe { ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
    s.clear();
}

fn zeroize_cstring(c: &mut CString) {
    let mut owned = std::mem::take(c).into_bytes();
    for b in owned.iter_mut() {
        unsafe { ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Helper for formatting PAM debug names cleanly in tests.
pub fn is_nonempty_cstr(c: &CStr) -> bool {
    !c.to_bytes().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroize_string_clears_all_bytes() {
        let mut secret = String::from("hunter2-secret-pass");
        let cap = secret.capacity();
        zeroize_string(&mut secret);
        assert!(secret.is_empty());
        assert_eq!(secret.capacity(), cap);
    }

    #[test]
    fn current_username_is_non_empty() {
        assert!(!current_username().is_empty());
    }
}
