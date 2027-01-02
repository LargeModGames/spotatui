//! Short-lived, account-local playlist pages shared by the table and player.
//! A playlist sync always reads the server, but can leave its result here too.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::OnceCell;
use tokio::time::Instant;
use ytmusic::model::{Continuation, Page, Track};
use ytmusic::{PlaylistId, YtMusic};

use super::{lock, map, songs::playlist_tracks};

const MAX_LISTS: usize = 4;
const MAX_PAGES: usize = 12;
// No longer than the time a local like wins over a server rating.
const LIFETIME: Duration = Duration::from_secs(60);
type Part = (Page<Track>, Option<u32>);
type Slot = Arc<OnceCell<Part>>;

/// More pages than any real list has.
const MAX_LIST_PAGES: usize = 1000;

/// The page tokens that a reader of a list already followed.
#[derive(Default)]
pub(crate) struct PageTokens(HashSet<Continuation>);

impl PageTokens {
  /// False for a token that came before: the list ends there.
  pub(crate) fn is_new(&mut self, token: &Continuation) -> bool {
    self.0.len() < MAX_LIST_PAGES && self.0.insert(token.clone())
  }

  /// Reads that need the complete list must fail on a cycle. In particular,
  /// a partial list cannot establish that a song is absent or has only one copy.
  pub(crate) fn visit(&mut self, token: &Continuation) -> ytmusic::Result<()> {
    if !self.is_new(token) {
      return Err(ytmusic::Error::Shape("repeated playlist page"));
    }
    Ok(())
  }
}

#[derive(Default)]
pub(super) struct Recent(VecDeque<Arc<Playlist>>);

impl Recent {
  pub fn get(&mut self, id: &PlaylistId) -> Arc<Playlist> {
    if crate::core::playlist_sync::is_personal_list(&map::playlist_uri(id)) {
      return Playlist::new(id.clone());
    }
    self.0.retain(|list| list.opened.elapsed() < LIFETIME);
    let list = self
      .0
      .iter()
      .position(|p| p.id == *id)
      .and_then(|at| self.0.remove(at))
      .unwrap_or_else(|| Playlist::new(id.clone()));
    self.0.push_front(Arc::clone(&list));
    self.0.truncate(MAX_LISTS);
    list
  }

  pub fn forget(&mut self, uri: &str) {
    self.0.retain(|list| map::playlist_uri(&list.id) != uri);
  }
}

/// An old request can finish after invalidation. It only fills its own slot,
/// which no new reader can reach after an edit or a change of account.
pub(crate) struct Playlist {
  id: PlaylistId,
  opened: Instant,
  pages: Mutex<HashMap<Option<Continuation>, Slot>>,
}

impl Playlist {
  pub(super) fn new(id: PlaylistId) -> Arc<Self> {
    Arc::new(Self {
      id,
      opened: Instant::now(),
      pages: Mutex::default(),
    })
  }

  fn slot(&self, token: Option<Continuation>) -> Slot {
    let mut pages = lock(&self.pages);
    if let Some(slot) = pages.get(&token) {
      return Arc::clone(slot);
    }
    let slot = Arc::default();
    if pages.len() < MAX_PAGES {
      pages.insert(token, Arc::clone(&slot));
    }
    slot
  }

  pub(super) fn requested(&self, token: &Option<Continuation>) -> bool {
    lock(&self.pages).contains_key(token)
  }

  pub(super) fn cached(&self, token: &Option<Continuation>) -> Option<Part> {
    let pages = lock(&self.pages);
    pages.get(token)?.get().cloned()
  }

  /// Concurrent readers share the call. A failed or cancelled read is retryable.
  pub(super) async fn read(
    &self,
    client: &YtMusic,
    token: Option<Continuation>,
  ) -> ytmusic::Result<Part> {
    self
      .slot(token.clone())
      .get_or_try_init(|| async {
        match token {
          Some(next) => Ok((client.playlist_next(&next).await?, None)),
          None => playlist_tracks(client, &self.id).await,
        }
      })
      .await
      .cloned()
  }

  /// Opening a pasted link or saving a playlist already fetched its first rows.
  pub(super) fn remember_first(&self, page: Page<Track>, count: Option<u32>) {
    let _ = self.slot(None).set((page, count));
  }

  /// A complete sync read includes disabled and duplicate entries in server order.
  pub(crate) fn remember_complete(&self, items: Vec<Track>) {
    if items.len() <= MAX_PAGES * 100 {
      let count = items.len() as u32;
      self.remember_first(Page { items, next: None }, Some(count));
    }
  }
}
