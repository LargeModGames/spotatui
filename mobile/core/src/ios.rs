//! The C entry points of the iOS app, and the lock screen and Control Center controls.

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, class, msg_send};
use objc2_foundation::{NSData, NSMutableDictionary, NSNumber, NSSize, NSString};
use objc2_media_player::{
  MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyAlbumTitle,
  MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration,
  MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
  MPNowPlayingInfoPropertyPlaybackRate, MPRemoteCommand, MPRemoteCommandCenter,
  MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
};
use spotatui::{MediaCommand, MediaState};
use std::ffi::{CStr, CString, c_char};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

/// How long the controls wait for a cover.
const COVER_LIMIT: Duration = Duration::from_secs(10);

/// The URL of the last cover that downloaded and its image, so a new position does not get it again.
static COVER: Mutex<Option<(String, Arc<[u8]>)>> = Mutex::new(None);
/// The newest shown state and when it came, so a cover that downloads late goes onto it.
static SHOWN: Mutex<Option<(MediaState, Instant)>> = Mutex::new(None);
static COMMANDS: Once = Once::new();

/// What the lock screen shows, moved to the main queue.
struct NowPlaying {
  title: String,
  artist: String,
  album: String,
  duration: f64,
  elapsed: f64,
  rate: f64,
  cover: Option<Arc<[u8]>>,
}

/// Shows the core's track on the lock screen and in Control Center, or removes it.
/// A cover that is not cached downloads in its own task, then goes onto the newest state that still has its URL.
pub(crate) fn show_media(state: Option<&MediaState>) {
  COMMANDS.call_once(|| DispatchQueue::main().exec_async(register_commands));
  *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) =
    state.map(|state| (state.clone(), Instant::now()));
  let Some(state) = state else {
    return DispatchQueue::main().exec_async(|| set_now_playing(None));
  };
  let url = state.artwork_url.clone();
  let cached = url.as_deref().and_then(cached_cover);
  let missing = cached.is_none();
  publish(state, cached, Duration::ZERO);
  let Some(url) = url.filter(|_| missing) else {
    return;
  };
  tokio::spawn(async move {
    let Some(image) = download_cover(&url).await else {
      return;
    };
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((state, at)) = shown.as_ref()
      && state.artwork_url.as_deref() == Some(url.as_str())
    {
      publish(state, Some(image), at.elapsed());
    }
  });
}

/// Puts `state` on the lock screen, its position moved on by `late` while it plays.
fn publish(state: &MediaState, cover: Option<Arc<[u8]>>, late: Duration) {
  let late = if state.playing {
    late.as_secs_f64()
  } else {
    0.0
  };
  let shown = NowPlaying {
    title: state.title.clone(),
    artist: state.artists.join(", "),
    album: state.album.clone(),
    duration: state.duration_ms as f64 / 1000.0,
    elapsed: state.position_ms as f64 / 1000.0 + late,
    rate: if state.playing { 1.0 } else { 0.0 },
    cover,
  };
  DispatchQueue::main().exec_async(move || set_now_playing(Some(shown)));
}

fn cached_cover(url: &str) -> Option<Arc<[u8]>> {
  COVER
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
    .as_ref()
    .filter(|(last, _)| last == url)
    .map(|(_, image)| image.clone())
}

/// Downloads the cover at `url` and caches it; a failure is not cached, so the next state tries again.
async fn download_cover(url: &str) -> Option<Arc<[u8]>> {
  let image = download(url)
    .await
    .inspect_err(|e| log::warn!("media controls: no cover: {e}"))
    .ok()?;
  *COVER.lock().unwrap_or_else(PoisonError::into_inner) = Some((url.to_string(), image.clone()));
  Some(image)
}

async fn download(url: &str) -> reqwest::Result<Arc<[u8]>> {
  let client = reqwest::Client::builder().timeout(COVER_LIMIT).build()?;
  let response = client.get(url).send().await?.error_for_status()?;
  Ok(Arc::from(response.bytes().await?.as_ref()))
}

fn set_now_playing(shown: Option<NowPlaying>) {
  // SAFETY: the default center lives as long as the app.
  let center = unsafe { MPNowPlayingInfoCenter::defaultCenter() };
  let Some(shown) = shown else {
    // SAFETY: nil removes the shown track.
    return unsafe { center.setNowPlayingInfo(None) };
  };
  let info = NSMutableDictionary::<NSString, AnyObject>::new();
  // SAFETY: the keys are constants of the MediaPlayer framework, each with a value of its documented type.
  unsafe {
    info.insert(MPMediaItemPropertyTitle, &*NSString::from_str(&shown.title));
    info.insert(
      MPMediaItemPropertyArtist,
      &*NSString::from_str(&shown.artist),
    );
    info.insert(
      MPMediaItemPropertyAlbumTitle,
      &*NSString::from_str(&shown.album),
    );
    info.insert(
      MPMediaItemPropertyPlaybackDuration,
      &*NSNumber::new_f64(shown.duration),
    );
    info.insert(
      MPNowPlayingInfoPropertyElapsedPlaybackTime,
      &*NSNumber::new_f64(shown.elapsed),
    );
    info.insert(
      MPNowPlayingInfoPropertyPlaybackRate,
      &*NSNumber::new_f64(shown.rate),
    );
    if let Some(artwork) = shown.cover.as_deref().and_then(artwork) {
      info.insert(MPMediaItemPropertyArtwork, &*artwork);
    }
    center.setNowPlayingInfo(Some(&**info));
  }
}

/// The cover as lock screen artwork, or `None` for an image that UIKit cannot read.
fn artwork(bytes: &[u8]) -> Option<Retained<MPMediaItemArtwork>> {
  let data = NSData::with_bytes(bytes);
  // SAFETY: imageWithData: returns nil for data that is not an image.
  let image: Option<Retained<AnyObject>> =
    unsafe { msg_send![class!(UIImage), imageWithData: &*data] };
  let image = image?;
  // SAFETY: `size` of a UIImage is a CGSize.
  let size: NSSize = unsafe { msg_send![&*image, size] };
  // The objc2 binding of this initializer takes an AppKit image, so the iOS one is sent by hand.
  let handler: RcBlock<dyn Fn(NSSize) -> *mut AnyObject> =
    RcBlock::new(move |_: NSSize| Retained::as_ptr(&image).cast_mut());
  // SAFETY: the block returns the image that it owns, so the image lives as long as the artwork.
  Some(unsafe {
    msg_send![MPMediaItemArtwork::alloc(), initWithBoundsSize: size, requestHandler: &*handler]
  })
}

/// Sends the buttons of the lock screen, Control Center and headphones to the core.
fn register_commands() {
  // SAFETY: the shared center and its commands live as long as the app.
  unsafe {
    let center = MPRemoteCommandCenter::sharedCommandCenter();
    on(&center.playCommand(), |_| Some(MediaCommand::Play));
    on(&center.pauseCommand(), |_| Some(MediaCommand::Pause));
    on(&center.togglePlayPauseCommand(), |_| {
      Some(MediaCommand::Toggle)
    });
    on(&center.nextTrackCommand(), |_| Some(MediaCommand::Next));
    on(&center.previousTrackCommand(), |_| {
      Some(MediaCommand::Previous)
    });
    on(&center.changePlaybackPositionCommand(), seek);
  }
}

fn on(command: &MPRemoteCommand, to_core: fn(&MPRemoteCommandEvent) -> Option<MediaCommand>) {
  let handler: RcBlock<dyn Fn(NonNull<MPRemoteCommandEvent>) -> MPRemoteCommandHandlerStatus> =
    RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
      // SAFETY: MediaPlayer passes an event that is valid during the call.
      match to_core(unsafe { event.as_ref() }) {
        Some(command) => {
          crate::send_media_command(command);
          MPRemoteCommandHandlerStatus::Success
        }
        None => MPRemoteCommandHandlerStatus::CommandFailed,
      }
    });
  // SAFETY: the command keeps the handler for as long as the app runs.
  unsafe {
    command.setEnabled(true);
    command.addTargetWithHandler(&handler);
  }
}

fn seek(event: &MPRemoteCommandEvent) -> Option<MediaCommand> {
  let event = event.downcast_ref::<MPChangePlaybackPositionCommandEvent>()?;
  // SAFETY: a getter of the event.
  let seconds = unsafe { event.positionTime() };
  Some(MediaCommand::SeekTo((seconds * 1000.0) as u64))
}

/// Starts the core and returns its launch URL. On a failure it returns null
/// and puts the message in `error`. `spotatui_free` releases each string.
///
/// # Safety
/// `files` and `cache` are NUL-terminated UTF-8 paths and `error` is a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotatui_start(
  files: *const c_char,
  cache: *const c_char,
  error: *mut *mut c_char,
) -> *mut c_char {
  // SAFETY: the caller's contract above.
  let dirs = unsafe {
    crate::Dirs {
      files: CStr::from_ptr(files).to_string_lossy().into_owned(),
      cache: CStr::from_ptr(cache).to_string_lossy().into_owned(),
    }
  };
  match crate::start(&dirs) {
    Ok(url) => c_string(url),
    Err(e) => {
      // SAFETY: the caller's contract above.
      unsafe { *error = c_string(format!("{e:#}")) };
      std::ptr::null_mut()
    }
  }
}

/// Hands the cookies of the sign-in web view to the core. Returns null, or the
/// message of the failure for `spotatui_free`.
///
/// # Safety
/// Both arguments are NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotatui_sign_in_youtube_music(
  cookies: *const c_char,
  user_agent: *const c_char,
) -> *mut c_char {
  // SAFETY: the caller's contract above.
  let (cookies, user_agent) = unsafe {
    (
      CStr::from_ptr(cookies).to_string_lossy(),
      CStr::from_ptr(user_agent).to_string_lossy(),
    )
  };
  let user_agent = Some(user_agent.into_owned()).filter(|agent| !agent.is_empty());
  match spotatui::sign_in_youtube_music(&cookies, user_agent) {
    Ok(()) => std::ptr::null_mut(),
    Err(e) => c_string(format!("{e:#}")),
  }
}

/// Ends a `spotatui_sign_in_youtube_music` that still waits; that call then returns an error.
#[unsafe(no_mangle)]
pub extern "C" fn spotatui_cancel_youtube_music_sign_in() {
  spotatui::cancel_youtube_music_sign_in();
}

/// Releases a string that this file returned.
///
/// # Safety
/// `string` is null or a pointer from this file that was not released before.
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
