//! The one YouTube Music client of the process, with what the app must keep
//! between two calls: the session file, the page tokens and the row identities.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as SyncMutex};

use anyhow::Result;
use tokio::sync::{mpsc, Mutex};
use ytmusic::model::{Continuation, LikeStatus, Track};
use ytmusic::{SetVideoId, YtMusic};

use super::credentials::{self, Stored};
use crate::core::app::{App, LibraryGuard, LockLibrary};
use crate::core::source::Source;
use crate::infra::network::IoEvent;

/// What is known about one list of the account or the catalog.
#[derive(Default)]
struct ListState {
  /// The token of the page that starts at each offset.
  tokens: HashMap<u32, Continuation>,
  /// The identity of each playlist row that a page showed.
  rows: HashMap<u32, SetVideoId>,
}

pub struct Service {
  client: YtMusic,
  /// `None` stores nothing, for tests.
  credentials: Option<PathBuf>,
  /// Rises with each sign-in, sign-out and channel switch.
  account: AtomicU64,
  lists: SyncMutex<HashMap<String, ListState>>,
  /// The track URIs whose rating the server told already.
  rated: SyncMutex<HashSet<String>>,
  /// The changes go out one after the other, in the order of the user.
  changes: mpsc::UnboundedSender<IoEvent>,
  pub(super) sign_in: super::account::SignInSlot,
}

impl Service {
  fn start(app: &Arc<Mutex<App>>, client: YtMusic, credentials: Option<PathBuf>) -> Arc<Self> {
    let (changes, queue) = mpsc::unbounded_channel();
    let service = Arc::new(Self {
      client,
      credentials,
      account: AtomicU64::new(0),
      lists: SyncMutex::default(),
      rated: SyncMutex::default(),
      changes,
      sign_in: Default::default(),
    });
    super::dispatch::spawn_change_worker(app, &service, queue);
    service.keep_session_stored();
    service
  }

  /// A client that talks to a mock server and stores nothing.
  #[cfg(test)]
  pub(crate) fn mock(
    app: &Arc<Mutex<App>>,
    base_url: &str,
    session: Option<ytmusic::auth::Session>,
  ) -> Arc<Self> {
    let client = YtMusic::builder()
      .base_url(base_url)
      .visitor_id(Some("visitor".to_string()))
      .session(session)
      .build()
      .unwrap();
    Self::start(app, client, None)
  }

  pub fn client(&self) -> &YtMusic {
    &self.client
  }

  /// Stores the cookies that the server rotates, until the client is dropped.
  fn keep_session_stored(self: &Arc<Self>) {
    let mut changes = self.client.session_changes();
    let service = Arc::downgrade(self);
    tokio::spawn(async move {
      while changes.changed().await.is_ok() {
        let Some(service) = service.upgrade() else {
          return;
        };
        service.store_session().await;
      }
    });
  }

  pub(super) async fn store_session(&self) {
    let Some(path) = self.credentials.clone() else {
      return;
    };
    let stored = Stored {
      session: self.client.session(),
      visitor_id: self.client.visitor_id(),
    };
    let result = tokio::task::spawn_blocking(move || credentials::write(&path, &stored)).await;
    if let Ok(Err(e)) = result {
      log::warn!("[ytmusic] cannot store the session: {e:#}");
    }
  }

  /// Starts a new account state: the answers of the old one land nowhere.
  pub(super) fn new_account(&self) {
    self.account.fetch_add(1, Ordering::SeqCst);
    self.lists().clear();
    self.rated().clear();
  }

  fn lists(&self) -> std::sync::MutexGuard<'_, HashMap<String, ListState>> {
    self
      .lists
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  fn rated(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
    self
      .rated
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  /// The tracks of `uris` with no known rating. They count as rated from now on.
  pub(super) fn take_unrated(&self, uris: &[String]) -> Vec<String> {
    let mut rated = self.rated();
    uris
      .iter()
      .filter(|uri| rated.insert(uri.to_string()))
      .cloned()
      .collect()
  }

  /// Ask for these ratings again the next time.
  pub(super) fn forget_ratings(&self, uris: &[String]) {
    let mut rated = self.rated();
    for uri in uris {
      rated.remove(uri);
    }
  }

  /// Remember how to read the page of `list` that starts at `offset`. `None`
  /// when no page starts there.
  pub fn remember_page(&self, list: &str, offset: u32, token: Option<Continuation>) {
    let mut lists = self.lists();
    let tokens = &mut lists.entry(list.to_string()).or_default().tokens;
    match token {
      Some(token) => tokens.insert(offset, token),
      None => tokens.remove(&offset),
    };
  }

  /// The last known page of `list` that starts at or before `offset`.
  pub(super) fn nearest_page(&self, list: &str, offset: u32) -> Option<(u32, Continuation)> {
    let lists = self.lists();
    let tokens = lists.get(list)?.tokens.iter();
    tokens
      .filter(|(start, _)| **start <= offset)
      .max_by_key(|(start, _)| **start)
      .map(|(start, token)| (*start, token.clone()))
  }

  pub fn page_token(&self, list: &str, offset: u32) -> Option<Continuation> {
    self.lists().get(list)?.tokens.get(&offset).cloned()
  }

  /// Remember the identities of the playlist rows from `offset` on. The first
  /// page starts the list over.
  pub fn remember_rows<'a>(
    &self,
    playlist: &str,
    offset: u32,
    rows: impl IntoIterator<Item = Option<&'a SetVideoId>>,
  ) {
    let mut lists = self.lists();
    let state = lists.entry(playlist.to_string()).or_default();
    if offset == 0 {
      state.rows.clear();
    }
    for (position, row) in (offset..).zip(rows) {
      match row {
        Some(row) => state.rows.insert(position, row.clone()),
        None => state.rows.remove(&position),
      };
    }
  }

  pub fn row(&self, playlist: &str, position: u32) -> Option<SetVideoId> {
    self.lists().get(playlist)?.rows.get(&position).cloned()
  }

  /// Forget the pages and rows of a list that changed.
  pub fn forget_list(&self, list: &str) {
    self.lists().remove(list);
  }

  pub(super) fn send_change(&self, event: IoEvent) {
    let _ = self.changes.send(event);
  }
}

/// The service of `app`. The first call reads the session file.
pub async fn service(app: &Arc<Mutex<App>>) -> Option<Arc<Service>> {
  if let Some(service) = app.lock().await.youtube_music() {
    return Some(service);
  }
  let opened = tokio::task::spawn_blocking(|| -> Result<(YtMusic, Option<PathBuf>)> {
    let path = crate::core::paths::ytmusic_credentials_path();
    let stored = path.as_deref().map(credentials::read).unwrap_or_default();
    let client = YtMusic::builder()
      .session(stored.session)
      .visitor_id(stored.visitor_id)
      .build()?;
    Ok((client, path))
  })
  .await;
  let mut guard = app.lock().await;
  if let Some(service) = guard.youtube_music() {
    return Some(service);
  }
  match opened
    .map_err(anyhow::Error::from)
    .and_then(|result| result)
  {
    Ok((client, path)) => {
      let service = Service::start(app, client, path);
      guard.set_youtube_music(Arc::clone(&service));
      Some(service)
    }
    Err(e) => {
      super::report_error(&mut guard, &e);
      None
    }
  }
}

/// Take over the ratings that came with `tracks`, unless the user changed one after `epoch`.
pub fn note_likes(app: &mut App, tracks: &[Track], epoch: u64) {
  if app.liked_state_epoch != epoch {
    return;
  }
  let service = app.youtube_music();
  for track in tracks {
    let (Some(id), Some(like)) = (&track.video_id, track.like) else {
      continue;
    };
    let uri = super::map::track_uri(id);
    if let Some(service) = &service {
      service.rated().insert(uri.clone());
    }
    if like == LikeStatus::Liked {
      app.liked_song_ids_set_mut().insert(uri);
    } else {
      app.liked_song_ids_set_mut().remove(&uri);
    }
  }
}

/// One request of the app, bound to the account that it started with.
pub struct Request {
  pub app: Arc<Mutex<App>>,
  pub service: Arc<Service>,
  account: u64,
}

impl Request {
  pub fn new(app: &Arc<Mutex<App>>, service: &Arc<Service>) -> Self {
    Self {
      app: Arc::clone(app),
      service: Arc::clone(service),
      account: service.account.load(Ordering::SeqCst),
    }
  }

  pub fn client(&self) -> &YtMusic {
    &self.service.client
  }

  /// Whether the account is still the one that the request started with.
  pub fn is_current(&self) -> bool {
    self.service.account.load(Ordering::SeqCst) == self.account
  }

  /// Changes with each like and unlike. Read it before a call, for [`note_likes`].
  pub async fn liked_epoch(&self) -> u64 {
    self.app.lock().await.liked_state_epoch
  }

  /// Locks the app with the YouTube Music library in its live fields. `None`
  /// after a sign-out or a channel switch: the answer belongs to nobody then.
  pub async fn library(&self) -> Option<LibraryGuard<'_>> {
    let guard = self.app.lock_library(Source::YouTubeMusic).await;
    self.is_current().then_some(guard)
  }
}

#[cfg(test)]
mod tests {
  use super::super::testing::Mock;
  use super::*;
  use ytmusic::VideoId;

  fn track(id: &str, like: Option<LikeStatus>) -> Track {
    Track {
      video_id: Some(VideoId::new(id).unwrap()),
      like,
      ..Default::default()
    }
  }

  #[tokio::test]
  async fn ratings_are_taken_over_until_the_user_changes_one() {
    let mock = Mock::signed_in(|_, _| Err(400)).await;
    let epoch = mock.request().liked_epoch().await;
    let mut app = mock.app.lock().await;
    app
      .liked_song_ids_set_mut()
      .insert("ytmusic:track:b".to_string());
    let rows = [
      track("a", Some(LikeStatus::Liked)),
      track("b", Some(LikeStatus::Indifferent)),
      track("c", None),
    ];
    note_likes(&mut app, &rows, epoch);
    let liked: Vec<_> = app.liked_song_ids_set().iter().cloned().collect();
    assert_eq!(liked, ["ytmusic:track:a"]);
    let uris = ["a", "b", "c"].map(|id| format!("ytmusic:track:{id}"));
    assert_eq!(mock.service.take_unrated(&uris), [uris[2].clone()]);
    assert!(mock.service.take_unrated(&uris).is_empty());

    app.liked_state_epoch += 1;
    note_likes(&mut app, &[track("c", Some(LikeStatus::Liked))], epoch);
    assert_eq!(app.liked_song_ids_set().len(), 1);
  }

  #[tokio::test]
  async fn a_changed_list_forgets_its_pages_and_rows() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let service = &mock.service;
    let row = SetVideoId::new("row").unwrap();
    service.remember_page("list", 100, Some(Continuation::from_token("next")));
    service.remember_rows("list", 100, [Some(&row), None]);
    assert!(service.page_token("list", 100).is_some());
    assert_eq!(service.row("list", 100), Some(row));
    assert_eq!(service.row("list", 101), None);
    service.forget_list("list");
    assert!(service.page_token("list", 100).is_none());
    assert_eq!(service.row("list", 100), None);
  }

  #[tokio::test]
  async fn a_first_page_drops_the_rows_of_a_longer_list() {
    let mock = Mock::guest(|_, _| Err(400)).await;
    let service = &mock.service;
    let rows = ["a", "b", "c"].map(|id| SetVideoId::new(id).unwrap());
    service.remember_rows("list", 0, rows.iter().map(Some));
    service.remember_rows("list", 0, rows[..1].iter().map(Some));
    assert_eq!(service.row("list", 0).as_ref(), Some(&rows[0]));
    assert_eq!(service.row("list", 2), None);
  }
}
