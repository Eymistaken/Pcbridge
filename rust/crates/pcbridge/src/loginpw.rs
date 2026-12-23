//! Checks the user's own login password through PAM.
//!
//! Creating or replacing the remote password hands out remote access, so it
//! first asks for the password of the account pcbridge runs as. Not through
//! sudo: a user without sudo rights must still manage their own access, and
//! `NOPASSWD` or sudo's 15-minute cache would skip the question. The PAM
//! service is `login`, which every supported distribution has; unlike `su` it
//! does not start with `pam_rootok`. A wrong answer goes through the login
//! screen's own delay and lockout.
//!
//! This guards pcbridge's own paths. It is no boundary against someone who
//! already has a shell as the user: `config.toml` is the user's own file.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::ptr;

use libloading::{Library, Symbol};

use crate::paths::uid;

const SUCCESS: c_int = 0;
const BUFFER_ERROR: c_int = 5;
const PROMPT_HIDDEN: c_int = 1;
const PROMPT_SHOWN: c_int = 2;

/// The account pcbridge runs as.
#[must_use]
pub fn user() -> String {
    let id = uid().to_string();
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let mut lines = passwd
        .lines()
        .map(|line| line.split(':').collect::<Vec<_>>());
    let name = lines.find(|line| line.get(2) == Some(&id.as_str()));
    // An account from LDAP or systemd-homed is not in the file.
    let known = || std::env::var("USER").or_else(|_| std::env::var("LOGNAME"));
    name.map_or_else(|| known().unwrap_or(id.clone()), |line| line[0].to_owned())
}

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

type Converse =
    extern "C" fn(c_int, *const *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conversation {
    converse: Converse,
    data: *mut c_void,
}

struct Answers {
    user: CString,
    password: CString,
}

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn strdup(text: *const c_char) -> *mut c_char;
}

/// Gives PAM the name and the password. PAM frees the answers, so they have to
/// come from malloc.
extern "C" fn answer(
    count: c_int,
    messages: *const *const Message,
    responses: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    let Ok(count) = usize::try_from(count) else {
        return BUFFER_ERROR;
    };
    // SAFETY: PAM passes `count` messages, a place for the answers and the
    // pointer given to pam_start, which outlives the call.
    unsafe {
        let answers = &*data.cast::<Answers>();
        let block = calloc(count.max(1), size_of::<Response>()).cast::<Response>();
        if block.is_null() {
            return BUFFER_ERROR;
        }
        for index in 0..count {
            let text: &CStr = match (**messages.add(index)).style {
                PROMPT_HIDDEN => &answers.password,
                PROMPT_SHOWN => &answers.user,
                _ => continue,
            };
            (*block.add(index)).text = strdup(text.as_ptr());
        }
        *responses = block;
    }
    SUCCESS
}

fn library() -> Result<Library, String> {
    // SAFETY: loading libpam runs no code of its own.
    unsafe { Library::new("libpam.so.0").or_else(|_| Library::new("libpam.so")) }.map_err(|error| {
        format!(
            "libpam is not available ({error}); the login password cannot be checked, so the \
             remote password was not changed."
        )
    })
}

/// Whether `password` is the login password of this account; an error when PAM
/// is missing. An empty one is refused here: with `nullok` an account without
/// a password would pass with nothing typed.
pub fn verify(password: &str) -> Result<bool, String> {
    if password.is_empty() {
        return Ok(false);
    }
    let (Ok(password), Ok(user)) = (CString::new(password), CString::new(user())) else {
        return Ok(false);
    };
    let pam = library()?;
    let mut answers = Answers { user, password };
    let conversation = Conversation {
        converse: answer,
        data: ptr::from_mut(&mut answers).cast(),
    };
    type Start = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        *const Conversation,
        *mut *mut c_void,
    ) -> c_int;
    type Step = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    let missing = |error: libloading::Error| format!("libpam is not usable: {error}");
    // SAFETY: the signatures are those of security/pam_appl.h, and everything
    // PAM is given lives until pam_end.
    unsafe {
        let start: Symbol<Start> = pam.get(b"pam_start\0").map_err(missing)?;
        let authenticate: Symbol<Step> = pam.get(b"pam_authenticate\0").map_err(missing)?;
        let end: Symbol<Step> = pam.get(b"pam_end\0").map_err(missing)?;
        let mut handle = ptr::null_mut();
        if start(
            c"login".as_ptr(),
            answers.user.as_ptr(),
            &conversation,
            &mut handle,
        ) != SUCCESS
        {
            return Ok(false);
        }
        let result = authenticate(handle, 0);
        end(handle, result);
        Ok(result == SUCCESS)
    }
}
