//! The C entry points of the iOS app.

use std::ffi::{CStr, CString, c_char};

/// Starts the core with its default system locale.
///
/// # Safety
/// `files` and `cache` are NUL-terminated UTF-8 paths and `error` is a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotatui_start(
  files: *const c_char,
  cache: *const c_char,
  error: *mut *mut c_char,
) -> *mut c_char {
  // SAFETY: the caller's contract above and the static empty locale.
  unsafe { spotatui_start_with_locale(files, cache, c"".as_ptr(), error) }
}

/// Starts the core and returns its launch URL. On a failure it returns null
/// and puts the message in `error`. `spotatui_free` releases each string.
///
/// # Safety
/// `files`, `cache` and `locale` are NUL-terminated UTF-8 strings and `error` is a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotatui_start_with_locale(
  files: *const c_char,
  cache: *const c_char,
  locale: *const c_char,
  error: *mut *mut c_char,
) -> *mut c_char {
  // SAFETY: the caller's contract above.
  let dirs = unsafe {
    crate::Dirs {
      files: CStr::from_ptr(files).to_string_lossy().into_owned(),
      cache: CStr::from_ptr(cache).to_string_lossy().into_owned(),
    }
  };
  // SAFETY: the caller supplies a NUL-terminated locale tag.
  let locale = unsafe { CStr::from_ptr(locale) }
    .to_string_lossy()
    .into_owned();
  match crate::start(&dirs, locale) {
    Ok(url) => c_string(url),
    Err(e) => {
      // SAFETY: the caller's contract above.
      unsafe { *error = c_string(format!("{e:#}")) };
      std::ptr::null_mut()
    }
  }
}

/// Releases a launch URL or startup error.
///
/// # Safety
/// `string` is null or a pointer from one of the start functions that was not released before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotatui_free(string: *mut c_char) {
  if !string.is_null() {
    // SAFETY: the caller's contract above.
    drop(unsafe { CString::from_raw(string) });
  }
}

fn c_string(text: String) -> *mut c_char {
  CString::new(text.replace('\0', ""))
    .unwrap_or_default()
    .into_raw()
}
