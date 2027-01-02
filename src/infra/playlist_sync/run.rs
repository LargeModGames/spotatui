//! One sync run: load the store, walk the links, and bring every mirror up to
//! date through the engine's plan.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use tokio::sync::{Mutex, OnceCell};

use super::{PlaylistRead, SyncClient, SyncClients};
use crate::core::app::App;
use crate::core::playlist_sync::store;
use crate::core::playlist_sync::{
  duration_tolerance_ms, pick_held, plan, Endpoint, Link, LinkOutcome, LinkReport, Mirror,
  MirrorRun, SyncPlan, SyncReason, SyncReport, SyncTrack, UnmatchReason, Unmatched,
};
use crate::core::source::Source;
use crate::infra::network::requests;

/// Mutable state one run threads through its links.
struct RunState<'a> {
  app: &'a Arc<Mutex<App>>,
  /// The store, for the checkpoint saves between batches.
  path: PathBuf,
  /// One RFC 3339 stamp for the whole run.
  now: String,
  dry_run: bool,
  /// Whether tracks the last run found no candidate for are searched again.
  retry_unmatched: bool,
  /// Set when a rate limit stopped the run; no further link is started.
  stop: Option<String>,
  /// What this run wrote, by playlist URI.
  written: Mutex<BTreeMap<String, Written>>,
  /// What the links in the other direction know, by mirror URI.
  opposed: BTreeMap<String, Opposed>,
  /// The keys that the earlier links keep on the master of this link, or put back.
  expected: BTreeSet<String>,
}

/// The state of every link that copies one mirror of a link to its master.
#[derive(Default)]
struct Opposed {
  /// Master key and mirror key of each pair, also of one that waits for its add.
  pairs: Vec<(String, String)>,
  /// The master keys that an earlier link paired. That link decides about removals.
  decided: Option<BTreeSet<String>>,
}

/// The changes of this run to one playlist. A later read can miss them for a while.
#[derive(Default)]
struct Written {
  added: Vec<SyncTrack>,
  /// The removed keys, with the copies that stay on the playlist.
  removed: BTreeMap<String, usize>,
}

impl RunState<'_> {
  /// The playlist with every change of this run.
  async fn read<C: SyncClient>(&self, client: &C, uri: &str) -> Result<PlaylistRead> {
    let mut read = client.read_playlist(uri).await?;
    if let Some(written) = self.written.lock().await.get(uri) {
      let mut left = written.removed.clone();
      read.tracks.retain(|track| match left.get_mut(&track.key) {
        Some(0) => false,
        Some(copies) => {
          *copies -= 1;
          true
        }
        None => true,
      });
      let listed = keys_in(&read.tracks);
      let missing = written
        .added
        .iter()
        .filter(|track| !listed.contains(track.key.as_str()));
      let missing: Vec<SyncTrack> = missing.cloned().collect();
      read.tracks.extend(missing);
    }
    Ok(read)
  }
}

/// What the links onto the master of `links[index]` know, by the URI of their master.
fn opposed_links(links: &[Link], index: usize) -> BTreeMap<String, Opposed> {
  let mut opposed: BTreeMap<String, Opposed> = BTreeMap::new();
  for (position, other) in links.iter().enumerate() {
    for mirror in &other.mirrors {
      if mirror.endpoint.playlist_uri != links[index].master.playlist_uri {
        continue;
      }
      let known = opposed
        .entry(other.master.playlist_uri.clone())
        .or_default();
      let pairs = mirror.matches.iter().chain(&mirror.pending_matches);
      known
        .pairs
        .extend(pairs.map(|(a, b)| (b.clone(), a.clone())));
      if position < index {
        let decided = known.decided.get_or_insert_default();
        decided.extend(mirror.matches.values().cloned());
      }
    }
  }
  opposed
}

/// Every link in the store, or the one `filter` names.
pub(crate) async fn run_all<C: SyncClients>(
  clients: &C,
  app: &Arc<Mutex<App>>,
  path: &Path,
  filter: Option<&str>,
  dry_run: bool,
  retry_unmatched: bool,
) -> SyncReport {
  let mut report = SyncReport {
    dry_run,
    ..Default::default()
  };

  let loaded = {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || store::load(&path)).await
  };
  let mut file = match loaded {
    Ok(Ok(file)) => file,
    Ok(Err(e)) => {
      report.error = Some(format!("{e:#}"));
      return report;
    }
    Err(e) => {
      report.error = Some(e.to_string());
      return report;
    }
  };
  app.lock().await.set_playlist_sync_links(file.links.clone());

  let selected: Vec<usize> = match filter {
    Some(filter) => {
      let filter = filter.trim();
      match file.links.iter().position(|link| link.id == filter) {
        Some(index) => vec![index],
        None => file
          .links
          .iter()
          .enumerate()
          .filter(|(_, link)| link.matches_filter(filter))
          .map(|(index, _)| index)
          .collect(),
      }
    }
    None => (0..file.links.len()).collect(),
  };
  if selected.is_empty() {
    if let Some(filter) = filter {
      report.error = Some(format!("no link matches \"{filter}\""));
    }
    return report;
  }

  log::info!(
    "playlist sync: {} of {} links, dry_run={dry_run}",
    selected.len(),
    file.links.len()
  );
  let mut state = RunState {
    app,
    path: path.to_owned(),
    now: chrono::Utc::now().to_rfc3339(),
    dry_run,
    retry_unmatched,
    stop: None,
    written: Mutex::default(),
    opposed: BTreeMap::new(),
    expected: BTreeSet::new(),
  };

  for index in selected {
    log::info!("playlist sync: link {} starts", file.links[index].id);
    state.opposed = opposed_links(&file.links, index);
    let decided = state
      .opposed
      .values()
      .filter_map(|known| known.decided.as_ref());
    state.expected = decided.flatten().cloned().collect();
    let entry = sync_link(clients, &mut state, &mut file.links[index]).await;
    log::info!("playlist sync: {}", entry.line());
    report.links.push(entry);

    if !dry_run {
      let synced = file.links[index].clone();
      let path = path.to_owned();
      let saved = tokio::task::spawn_blocking(move || save_synced_link(&path, synced)).await;
      match saved {
        Ok(Ok(links)) => app.lock().await.set_playlist_sync_links(links),
        Ok(Err(e)) => {
          report.error = Some(format!("{e:#}"));
          break;
        }
        Err(e) => {
          report.error = Some(e.to_string());
          break;
        }
      }
    }

    if let Some(text) = &state.stop {
      report.error = Some(text.clone());
      break;
    }
  }

  report
}

/// Splice one synced link into a fresh load of the store, so a link added or
/// removed while the run was working survives; answers the links as saved.
fn save_synced_link(path: &Path, mut synced: Link) -> Result<Vec<Link>> {
  let mut current = store::load(path)?;
  let Some(slot) = current.links.iter_mut().find(|link| link.id == synced.id) else {
    return Ok(current.links);
  };
  for mirror in slot.mirrors.drain(..) {
    if !synced
      .mirrors
      .iter()
      .any(|known| known.endpoint.playlist_uri == mirror.endpoint.playlist_uri)
    {
      synced.mirrors.push(mirror);
    }
  }
  *slot = synced;
  store::save(path, &current)?;
  Ok(current.links)
}

/// Adopt the mirror source's playlist that already links to the master, or the one
/// with its name, or create one; store the link, publish it, and answer the link id
/// and whether a playlist was adopted.
pub(crate) async fn link_mirror<C: SyncClients>(
  clients: &C,
  app: &Arc<Mutex<App>>,
  path: &Path,
  master: Endpoint,
  mirror: Source,
) -> Result<(String, bool)> {
  let client = clients
    .open(&Endpoint {
      source: mirror,
      playlist_uri: String::new(),
      name: master.name.clone(),
    })
    .await?;
  let owned = path.to_owned();
  let file = tokio::task::spawn_blocking(move || store::load(&owned))
    .await
    .context("playlist sync task failed")??;
  let mut found = None;
  if let Some(known) = file.master_of(&master.playlist_uri, mirror) {
    // The names can differ, for example after a rename.
    found = client.find_playlist(known).await?;
  }
  if found.is_none() {
    found = client.find_playlist(&master.name).await?;
  }
  let (playlist_uri, adopted) = match found {
    Some(uri) => (uri, true),
    None => (client.create_playlist(&master.name).await?, false),
  };
  log::info!(
    "playlist sync: {} mirror {} {playlist_uri}",
    mirror.label(),
    if adopted { "adopted" } else { "created" }
  );
  let endpoint = Endpoint {
    source: mirror,
    playlist_uri,
    name: master.name.clone(),
  };
  let owned = path.to_owned();
  let (id, links) = tokio::task::spawn_blocking(move || -> Result<(String, Vec<Link>)> {
    let mut file = store::load(&owned)?;
    let id = file.link(master, endpoint);
    store::save(&owned, &file)?;
    Ok((id, file.links))
  })
  .await
  .context("playlist sync task failed")??;
  app.lock().await.set_playlist_sync_links(links);
  Ok((id, adopted))
}

/// Drop the link with `id` from the store and publish the rest.
pub(crate) async fn remove_link(app: &Arc<Mutex<App>>, path: &Path, id: &str) -> Result<()> {
  let owned = path.to_owned();
  let id = id.to_string();
  let links = tokio::task::spawn_blocking(move || -> Result<Vec<Link>> {
    let mut file = store::load(&owned)?;
    if !file.remove_link(&id) {
      bail!("no link with id {id}");
    }
    store::save(&owned, &file)?;
    Ok(file.links)
  })
  .await
  .context("playlist sync task failed")??;
  app.lock().await.set_playlist_sync_links(links);
  Ok(())
}

/// The master of one link, as this run read it.
struct Master<C> {
  client: C,
  endpoint: Endpoint,
  read: PlaylistRead,
  /// Whether a second read gave the same list.
  confirmed: OnceCell<bool>,
}

impl<C: SyncClient> Master<C> {
  /// Read the list again before a removal: one short answer must not empty a mirror.
  async fn confirm(&self, state: &RunState<'_>) -> Result<bool> {
    let read_again = || async {
      let again = state
        .read(&self.client, &self.endpoint.playlist_uri)
        .await?;
      Ok(again.same_entries(&self.read))
    };
    self.confirmed.get_or_try_init(read_again).await.copied()
  }
}

/// One link: read the master once, then bring every mirror up to date.
async fn sync_link<C: SyncClients>(
  clients: &C,
  state: &mut RunState<'_>,
  link: &mut Link,
) -> LinkReport {
  let mut report = LinkReport::new(&link.id, &link.master.name);
  if link.mirrors.is_empty() {
    report.note(LinkOutcome::Skipped(SyncReason::NoMirrors));
    return report;
  }

  let client = match clients.open(&link.master).await {
    Ok(client) => client,
    Err(e) => {
      report.note(LinkOutcome::Skipped(SyncReason::from_error(&e)));
      return report;
    }
  };
  let read = match state.read(&client, &link.master.playlist_uri).await {
    Ok(read) => read,
    Err(e) => {
      report.note(classify(link.master.source, &e, &mut state.stop));
      return report;
    }
  };

  let master = Master {
    client,
    endpoint: link.master.clone(),
    read,
    confirmed: OnceCell::new(),
  };

  for index in 0..link.mirrors.len() {
    let mirror_client = match clients.open(&link.mirrors[index].endpoint).await {
      Ok(client) => client,
      Err(e) => {
        report.note(LinkOutcome::Skipped(SyncReason::from_error(&e)));
        continue;
      }
    };
    let run = sync_mirror(&mirror_client, state, link, index, &master).await;
    report.absorb(run);
    if state.stop.is_some() {
      return report;
    }
  }

  report
}

/// Resolves per progress line, per batch of adds, and per checkpoint save.
const BATCH: usize = 10;

/// One mirror while a run brings it up to date.
struct MirrorWork<'a, C> {
  client: &'a C,
  endpoint: Endpoint,
  master: &'a [SyncTrack],
  /// The keys on the mirror, with the ones this run added.
  on_mirror: Vec<String>,
  /// Master key to mirror key, for every pair known until now.
  pairs: BTreeMap<String, String>,
  /// The pairs whose track the mirror does not hold yet.
  pending: BTreeMap<String, String>,
  /// The mirror tracks this run paired, by key.
  resolved: BTreeMap<String, SyncTrack>,
  unmatched: Vec<Unmatched>,
  /// Whether this run removes nothing from the mirror.
  keeps_all: bool,
  /// See [`Mirror::removing`].
  removing: BTreeMap<String, usize>,
  /// See [`RunState::expected`].
  expected: &'a BTreeSet<String>,
  added: usize,
  /// Every write happens only in the state of this run.
  dry_run: bool,
  /// See [`RunState::written`].
  written: &'a Mutex<BTreeMap<String, Written>>,
}

impl<C: SyncClient> MirrorWork<'_, C> {
  fn pair(&mut self, master_key: &str, found: SyncTrack) {
    self
      .pending
      .insert(master_key.to_string(), found.key.clone());
    self.pairs.insert(master_key.to_string(), found.key.clone());
    self.resolved.insert(found.key.clone(), found);
  }

  /// What these pairs still ask for, without a removal that is not safe.
  fn writes(&self, pairs: &BTreeMap<String, String>) -> SyncPlan {
    // A track that an earlier link still has to put back counts as present.
    let expected = self.expected.iter().map(|key| SyncTrack {
      key: key.clone(),
      ..Default::default()
    });
    let master: Vec<SyncTrack> = self.master.iter().cloned().chain(expected).collect();
    let mut writes = plan(&master, &self.on_mirror, pairs);
    writes.to_remove.retain(|key| {
      // An earlier removal that lost its answer can have taken its copy already.
      let is_taken = |left: &usize| self.copies(key) <= *left;
      !self.keeps_all && !self.removing.get(key).is_some_and(is_taken)
    });
    writes
  }

  /// Send every planned add and record the pairs that landed, also when a later
  /// batch fails.
  async fn flush(&mut self, mirror: &mut Mirror) -> Result<()> {
    let result = self.send_adds(mirror).await;
    record_resolutions(mirror, &mut self.pending, &self.on_mirror);
    result
  }

  /// Add what the mirror does not hold yet, in master order.
  async fn send_adds(&mut self, mirror: &mut Mirror) -> Result<()> {
    let writes = plan(self.master, &self.on_mirror, &self.pairs);
    let rows = add_rows(self.master, &writes.to_add, &self.resolved);
    for chunk in rows.chunks(BATCH) {
      let refused = match self.dry_run {
        true => Vec::new(),
        false => self.client.add(&self.endpoint.playlist_uri, chunk).await?,
      };
      let landed = chunk.iter().filter(|row| !refused.contains(&row.key));
      let mut written = self.written.lock().await;
      let written = written
        .entry(self.endpoint.playlist_uri.clone())
        .or_default();
      for row in landed {
        self.on_mirror.push(row.key.clone());
        written.removed.remove(&row.key);
        written.added.push(row.clone());
      }
      self.added += chunk.len() - refused.len();
      self.give_up(mirror, &refused);
    }
    Ok(())
  }

  /// Forget the pairs of the refused tracks, so a later run looks for another version.
  fn give_up(&mut self, mirror: &mut Mirror, refused: &[String]) {
    for track in self.master {
      if !self
        .pairs
        .get(&track.key)
        .is_some_and(|key| refused.contains(key))
      {
        continue;
      }
      self.pairs.remove(&track.key);
      self.pending.remove(&track.key);
      mirror.matches.remove(&track.key);
      self
        .unmatched
        .push(Unmatched::new(track, UnmatchReason::NoCandidate));
    }
  }

  async fn remove(&self, keys: &[String]) -> Result<()> {
    let uri = &self.endpoint.playlist_uri;
    if !self.dry_run {
      self.client.remove(uri, keys).await?;
    }
    let mut written = self.written.lock().await;
    let written = written.entry(uri.clone()).or_default();
    written.added.retain(|row| !keys.contains(&row.key));
    let left = keys.iter().map(|key| (key.clone(), self.copies_left(key)));
    written.removed.extend(left);
    Ok(())
  }

  /// The copies of a track that stay on the mirror after its removal.
  fn copies_left(&self, key: &str) -> usize {
    match self.endpoint.source {
      Source::Spotify => 0,
      _ => self.copies(key).saturating_sub(1),
    }
  }

  fn copies(&self, key: &str) -> usize {
    self.on_mirror.iter().filter(|held| *held == key).count()
  }

  fn finished(&self, removed: usize, outcome: LinkOutcome) -> MirrorRun {
    MirrorRun {
      added: self.added,
      removed,
      unmatched: self.unmatched.len(),
      outcome,
    }
  }

  fn stopped(&self, e: &anyhow::Error, stop: &mut Option<String>) -> MirrorRun {
    self.finished(0, classify(self.endpoint.source, e, stop))
  }
}

/// One mirror: plan, resolve in batches, write each batch as it lands, and
/// close the run on its match cache. `index` names the mirror inside `link`,
/// so a checkpoint can save the whole link between batches.
async fn sync_mirror<C: SyncClient>(
  client: &C,
  state: &mut RunState<'_>,
  link: &mut Link,
  index: usize,
  source: &Master<C>,
) -> MirrorRun {
  let mut master = source.read.tracks.clone();
  let endpoint = link.mirrors[index].endpoint.clone();
  let opposed = state
    .opposed
    .remove(&endpoint.playlist_uri)
    .unwrap_or_default();
  let read = match state.read(client, &endpoint.playlist_uri).await {
    Ok(read) => read,
    Err(e) => {
      return MirrorRun {
        outcome: classify(endpoint.source, &e, &mut state.stop),
        ..Default::default()
      }
    }
  };
  let mirror = &link.mirrors[index];
  let master_keys = keys_in(&source.read.tracks);
  // Forget pending pairs whose master track left before the mirror acquired it.
  let mut pending = mirror.pending_matches.clone();
  pending.retain(|key, _| master_keys.contains(key.as_str()) && !mirror.matches.contains_key(key));
  let held = keys_in(&read.tracks);
  let mut pairs = mirror.matches.clone();
  if !read.lost.is_empty() {
    // A lost entry can be a paired track. The same id would only be lost again.
    pairs.retain(|_, key| held.contains(key.as_str()));
  }
  pairs.extend(pending.clone());
  let is_held = |pairs: &BTreeMap<String, String>, master_key: &str| {
    let mirror_key = pairs.get(master_key);
    mirror_key.is_some_and(|key| held.contains(key.as_str()))
  };
  // A pair of the other direction that both sides hold stands in for one that lost its track.
  for (master_key, mirror_key) in opposed.pairs {
    if master_keys.contains(master_key.as_str())
      && held.contains(mirror_key.as_str())
      && !is_held(&pairs, &master_key)
    {
      pending.insert(master_key.clone(), mirror_key.clone());
      pairs.insert(master_key, mirror_key);
    }
  }
  if let Some(decided) = &opposed.decided {
    // The earlier link still has to take these tracks from the master: they left the mirror.
    master.retain(|track| !decided.contains(&track.key) || is_held(&pairs, &track.key));
  }
  // Any missing key can be the one that a newly lost entry stands for.
  let lost_a_track = source.read.lost.iter().any(|entry| {
    let is_known = |known: &Unmatched| known.master_key == entry.key;
    !mirror.unmatched.iter().any(is_known)
  });
  let mut work = MirrorWork {
    client,
    endpoint,
    master: &master,
    on_mirror: read.keys(),
    pairs,
    pending,
    resolved: BTreeMap::new(),
    unmatched: source
      .read
      .not_syncable
      .iter()
      .chain(&source.read.lost)
      .map(|track| Unmatched::new(track, UnmatchReason::NotSyncable))
      .collect(),
    keeps_all: lost_a_track || opposed.decided.is_some(),
    removing: mirror.removing.clone(),
    expected: &state.expected,
    added: 0,
    dry_run: state.dry_run,
    written: &state.written,
  };

  // Pair what the mirror already holds before any search is paid for.
  let tolerance = duration_tolerance_ms(link.master.source)
    .max(duration_tolerance_ms(link.mirrors[index].endpoint.source));
  let mut to_resolve = Vec::new();
  for track in plan(&master, &work.on_mirror, &work.pairs).to_resolve {
    match pick_held(&track, &read.tracks, tolerance) {
      Some(found) => work.pair(&track.key, read.tracks[found].clone()),
      None => to_resolve.push(track),
    }
  }

  if !state.retry_unmatched {
    // A startup run keeps last time's "no candidate" verdicts; a manual run searches again.
    let held: Vec<Unmatched> = link.mirrors[index]
      .unmatched
      .iter()
      .filter(|entry| entry.reason == UnmatchReason::NoCandidate)
      .filter(|entry| to_resolve.iter().any(|track| track.key == entry.master_key))
      .cloned()
      .collect();
    to_resolve.retain(|track| !held.iter().any(|entry| entry.master_key == track.key));
    work.unmatched.extend(held);
  }

  // Cached matches the mirror lost come back before any search is paid for.
  if let Err(e) = work.flush(&mut link.mirrors[index]).await {
    return work.stopped(&e, &mut state.stop);
  }

  let total = to_resolve.len();
  for (done, track) in (1..).zip(to_resolve.iter()) {
    match client.resolve(track, tolerance).await {
      Ok(Some(found)) => work.pair(&track.key, found),
      Ok(None) => work
        .unmatched
        .push(Unmatched::new(track, UnmatchReason::NoCandidate)),
      Err(e) => {
        if ends_the_mirror(&e) {
          // Keep the searches this run paid for, so the next run resumes past them.
          record_resolutions(&mut link.mirrors[index], &mut work.pending, &work.on_mirror);
          return work.stopped(&e, &mut state.stop);
        }
        work.unmatched.push(Unmatched::new(
          track,
          UnmatchReason::SearchFailed(format!("{e:#}")),
        ));
      }
    }
    if done % BATCH != 0 || done == total {
      continue;
    }
    {
      let mut app = state.app.lock().await;
      let message = app
        .strings()
        .status
        .infra
        .sync_progress(&work.endpoint.name, done, total);
      app.set_status_message(message, 8);
    }
    if let Err(e) = work.flush(&mut link.mirrors[index]).await {
      return work.stopped(&e, &mut state.stop);
    }
    if let Err(e) = checkpoint(state, link).await {
      log::warn!("playlist sync: checkpoint failed: {e:#}");
    }
  }

  if let Err(e) = work.flush(&mut link.mirrors[index]).await {
    return work.stopped(&e, &mut state.stop);
  }
  let writes = work.writes(&link.mirrors[index].matches);
  let mut removed = 0;
  if !writes.stale.is_empty() {
    // An unfinished run records nothing, so a new lost entry protects the mirror again.
    match source.confirm(state).await {
      Ok(true) => {}
      Ok(false) => return work.finished(0, LinkOutcome::Skipped(SyncReason::MasterChanged)),
      Err(e) => {
        let outcome = classify(source.endpoint.source, &e, &mut state.stop);
        return work.finished(0, outcome);
      }
    }
    if !writes.to_remove.is_empty() {
      let removing: Vec<_> = writes
        .to_remove
        .iter()
        .map(|key| (key.clone(), work.copies_left(key)))
        .filter(|(_, left)| *left > 0)
        .collect();
      if !removing.is_empty() {
        // On the disk before the removal, so that a quit between them is safe too.
        link.mirrors[index].removing.extend(removing);
        if let Err(e) = checkpoint(state, link).await {
          return work.stopped(&e, &mut state.stop);
        }
      }
      if let Err(e) = work.remove(&writes.to_remove).await {
        return work.stopped(&e, &mut state.stop);
      }
    }
    removed = writes.to_remove.len();
    link.mirrors[index].drop_stale(&writes.stale);
  }
  let run = work.finished(removed, LinkOutcome::Ran);
  let mirror = &mut link.mirrors[index];
  mirror.finish_run(work.unmatched, state.now.clone());
  run
}

fn keys_in(tracks: &[SyncTrack]) -> BTreeSet<&str> {
  tracks.iter().map(|track| track.key.as_str()).collect()
}

/// Claim pairs observed on the mirror or sent in a successful add batch.
/// Keep the other resolutions for retry even if a later batch failed.
fn record_resolutions(
  mirror: &mut Mirror,
  pending: &mut BTreeMap<String, String>,
  on_mirror: &[String],
) {
  pending.retain(|master_key, mirror_key| {
    if on_mirror.contains(mirror_key) {
      mirror.record_match(master_key, mirror_key);
      false
    } else {
      true
    }
  });
  mirror.pending_matches.clone_from(pending);
}

/// Save the link as it stands and publish the links. A dry run saves nothing.
async fn checkpoint(state: &RunState<'_>, link: &Link) -> Result<()> {
  if state.dry_run {
    return Ok(());
  }
  let path = state.path.clone();
  let synced = link.clone();
  let links = tokio::task::spawn_blocking(move || save_synced_link(&path, synced))
    .await
    .context("playlist sync task failed")??;
  state.app.lock().await.set_playlist_sync_links(links);
  Ok(())
}

/// The rows to send a mirror: this run's candidate when it resolved one, else
/// the master track under the mirror's key.
fn add_rows(
  master: &[SyncTrack],
  to_add: &[(String, String)],
  resolved: &BTreeMap<String, SyncTrack>,
) -> Vec<SyncTrack> {
  let mut by_key: BTreeMap<&str, &SyncTrack> = BTreeMap::new();
  for track in master {
    by_key.entry(track.key.as_str()).or_insert(track);
  }

  let mut rows = Vec::with_capacity(to_add.len());
  for (master_key, mirror_key) in to_add {
    if let Some(found) = resolved.get(mirror_key) {
      rows.push(found.clone());
      continue;
    }
    if let Some(track) = by_key.get(master_key.as_str()) {
      rows.push(SyncTrack {
        key: mirror_key.clone(),
        ..(*track).clone()
      });
    }
  }
  rows
}

/// Whether every later call of this run to the same source fails too.
fn ends_the_mirror(e: &anyhow::Error) -> bool {
  #[cfg(feature = "youtube-music")]
  if let Some(SyncReason::YouTubeMusicSignInEnded | SyncReason::YouTubeMusicAccountChanged) =
    e.downcast_ref()
  {
    return true;
  }
  requests::is_rate_limited_error(e)
}

/// How a failed client call ends this mirror: a rate limit stops the run, an
/// unreachable source is a skip, anything else is a failure.
fn classify(source: Source, e: &anyhow::Error, stop: &mut Option<String>) -> LinkOutcome {
  if requests::is_rate_limited_error(e) {
    let text = format!("{e:#}");
    *stop = Some(text.clone());
    return LinkOutcome::Failed(text.into());
  }
  if let Some(reason @ SyncReason::Unreachable { .. }) = e.downcast_ref() {
    return LinkOutcome::Skipped(reason.clone());
  }
  if requests::is_transient_network_error(e) {
    return LinkOutcome::Skipped(SyncReason::Unreachable {
      source,
      error: e.to_string(),
    });
  }
  LinkOutcome::Failed(SyncReason::from_error(e))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::core::playlist_sync::Endpoint;
  use crate::core::user_config::UserConfig;
  use crate::infra::network::IoEvent;
  use anyhow::{anyhow, Result};
  use std::collections::VecDeque;
  use std::path::PathBuf;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use tempfile::TempDir;

  /// Scripted reads and resolutions, recording every write.
  #[derive(Default)]
  struct FakeClient {
    tracks: Vec<SyncTrack>,
    not_syncable: Vec<SyncTrack>,
    lost: Vec<SyncTrack>,
    /// The mirror candidate per master key; a missing key resolves to nothing.
    hits: BTreeMap<String, SyncTrack>,
    read_error: Option<String>,
    /// What the first reads answer in the place of `tracks`.
    first_reads: std::sync::Mutex<VecDeque<Result<Vec<SyncTrack>, String>>>,
    reads: AtomicUsize,
    /// The error `resolve` answers with, per master key.
    search_errors: BTreeMap<String, String>,
    searched: std::sync::Mutex<Vec<String>>,
    added: std::sync::Mutex<Vec<Vec<SyncTrack>>>,
    removed: std::sync::Mutex<Vec<Vec<String>>>,
    created: std::sync::Mutex<Vec<String>>,
    /// Playlists this source already has, by exact name.
    existing: BTreeMap<String, String>,
    /// The add call, counted from one, from which every add fails.
    fail_add_from: Option<usize>,
    /// The keys that an add refuses.
    refuses: Vec<String>,
    on_remove: OnRemove,
    quit: tokio::sync::Notify,
    /// A file that each read makes unreadable, so that no link can be saved.
    breaks: Option<PathBuf>,
  }

  /// What follows on a removal.
  #[derive(Clone, Copy, Default)]
  enum OnRemove {
    #[default]
    Answer,
    LostAnswer,
    Quit,
  }

  impl FakeClient {
    fn added_rows(&self) -> Vec<Vec<SyncTrack>> {
      self.added.lock().unwrap().clone()
    }

    fn added_keys(&self) -> Vec<Vec<String>> {
      self
        .added_rows()
        .iter()
        .map(|rows| rows.iter().map(|row| row.key.clone()).collect())
        .collect()
    }

    fn removed_keys(&self) -> Vec<Vec<String>> {
      self.removed.lock().unwrap().clone()
    }

    fn searched_keys(&self) -> Vec<String> {
      self.searched.lock().unwrap().clone()
    }

    fn created_names(&self) -> Vec<String> {
      self.created.lock().unwrap().clone()
    }
  }

  impl SyncClient for Arc<FakeClient> {
    async fn find_playlist(&self, wanted: &str) -> Result<Option<String>> {
      let mut existing = self.existing.iter();
      let found = existing.find(|(name, uri)| *name == wanted || *uri == wanted);
      Ok(found.map(|(_, uri)| uri.clone()))
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
      self.created.lock().unwrap().push(name.to_string());
      let count = self.created.lock().unwrap().len();
      Ok(format!("fake:playlist:{count}"))
    }

    async fn read_playlist(&self, _playlist_uri: &str) -> Result<PlaylistRead> {
      self.reads.fetch_add(1, Ordering::SeqCst);
      if let Some(file) = &self.breaks {
        std::fs::write(file, "links: [").unwrap();
      }
      if let Some(text) = &self.read_error {
        return Err(anyhow!("{text}"));
      }
      let first = self.first_reads.lock().unwrap().pop_front();
      Ok(PlaylistRead {
        tracks: first
          .unwrap_or_else(|| Ok(self.tracks.clone()))
          .map_err(anyhow::Error::msg)?,
        not_syncable: self.not_syncable.clone(),
        lost: self.lost.clone(),
      })
    }

    async fn resolve(&self, target: &SyncTrack, tolerance_ms: u64) -> Result<Option<SyncTrack>> {
      self.searched.lock().unwrap().push(target.key.clone());
      if let Some(text) = self.search_errors.get(&target.key) {
        return Err(anyhow!("{text}"));
      }
      let is_within = |hit: &&SyncTrack| {
        let lengths = hit.duration_ms.zip(target.duration_ms);
        lengths.is_none_or(|(hit, wanted)| hit.abs_diff(wanted) <= tolerance_ms)
      };
      Ok(self.hits.get(&target.key).filter(is_within).cloned())
    }

    async fn add(&self, _playlist_uri: &str, tracks: &[SyncTrack]) -> Result<Vec<String>> {
      let call = self.added.lock().unwrap().len() + 1;
      if self.fail_add_from.is_some_and(|from| call >= from) {
        return Err(anyhow!("the mirror refused the write"));
      }
      self.added.lock().unwrap().push(tracks.to_vec());
      let keys = tracks.iter().map(|track| track.key.clone());
      Ok(keys.filter(|key| self.refuses.contains(key)).collect())
    }

    async fn remove(&self, _playlist_uri: &str, keys: &[String]) -> Result<()> {
      self.removed.lock().unwrap().push(keys.to_vec());
      match self.on_remove {
        OnRemove::Answer => Ok(()),
        OnRemove::LostAnswer => Err(anyhow!("the answer was lost")),
        OnRemove::Quit => {
          self.quit.notify_one();
          std::future::pending().await
        }
      }
    }
  }

  /// Opens the client registered for an endpoint's playlist URI.
  struct FakeClients {
    by_uri: BTreeMap<String, Arc<FakeClient>>,
  }

  impl SyncClients for FakeClients {
    type Client = Arc<FakeClient>;

    async fn open(&self, endpoint: &Endpoint) -> Result<Arc<FakeClient>> {
      let label = endpoint.source.label();
      self
        .by_uri
        .get(&endpoint.playlist_uri)
        .cloned()
        .ok_or_else(|| anyhow!("{label} is not compiled into this build"))
    }
  }

  fn test_app() -> (Arc<Mutex<App>>, std::sync::mpsc::Receiver<IoEvent>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let app = App::new(tx, UserConfig::new(), None);
    (Arc::new(Mutex::new(app)), rx)
  }

  fn track(key: &str, title: &str) -> SyncTrack {
    SyncTrack {
      key: key.to_string(),
      isrc: None,
      title: title.to_string(),
      artist: "Radiohead".to_string(),
      other_artists: Vec::new(),
      duration_ms: Some(238_000),
    }
  }

  fn endpoint(source: Source, uri: &str, name: &str) -> Endpoint {
    Endpoint {
      source,
      playlist_uri: uri.to_string(),
      name: name.to_string(),
    }
  }

  fn mirror_at(uri: &str, matches: &[(&str, &str)]) -> Mirror {
    Mirror {
      matches: matches
        .iter()
        .map(|(master, mirror)| (master.to_string(), mirror.to_string()))
        .collect(),
      ..Mirror::new(endpoint(Source::Qobuz, uri, "Mirror"))
    }
  }

  fn link_at(id: &str, name: &str, master_uri: &str, mirrors: Vec<Mirror>) -> Link {
    Link {
      id: id.to_string(),
      master: endpoint(Source::Spotify, master_uri, name),
      mirrors,
    }
  }

  fn fake(tracks: Vec<SyncTrack>) -> FakeClient {
    FakeClient {
      tracks,
      ..Default::default()
    }
  }

  fn hits(pairs: Vec<(&str, SyncTrack)>) -> BTreeMap<String, SyncTrack> {
    pairs
      .into_iter()
      .map(|(master_key, found)| (master_key.to_string(), found))
      .collect()
  }

  fn fake_clients(clients: Vec<(&str, FakeClient)>) -> FakeClients {
    FakeClients {
      by_uri: clients
        .into_iter()
        .map(|(uri, client)| (uri.to_string(), Arc::new(client)))
        .collect(),
    }
  }

  fn seeded_store(dir: &TempDir, links: Vec<Link>) -> PathBuf {
    let path = dir.path().join("playlist_sync.yml");
    let file = store::PlaylistSyncFile {
      links,
      ..Default::default()
    };
    store::save(&path, &file).unwrap();
    path
  }

  fn saved_mirror(path: &Path, link: usize, mirror: usize) -> Mirror {
    store::load(path).unwrap().links[link].mirrors[mirror].clone()
  }

  #[tokio::test]
  async fn a_legacy_cache_requires_reconfirmation_before_removing_mirror_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let master = "spotify:playlist:1";
    let mirror = "qobuz:playlist:1";
    let path = dir.path().join("playlist_sync.yml");
    let file = store::PlaylistSyncFile {
      version: 1,
      links: vec![link_at(
        "aaa",
        "Master",
        master,
        vec![mirror_at(
          mirror,
          &[("old", "manual"), ("m1", "observed"), ("m2", "added")],
        )],
      )],
    };
    store::save(&path, &file).unwrap();
    let clients = fake_clients(vec![
      (master, fake(vec![track("m1", "One"), track("m2", "Two")])),
      (
        mirror,
        fake(vec![track("observed", "One"), track("manual", "Manual")]),
      ),
    ]);

    let dry_run = run_all(&clients, &app, &path, None, true, true).await;
    let report = run_all(&clients, &app, &path, None, false, true).await;
    assert!(!report.failed());
    assert!(clients.by_uri[mirror].removed_keys().is_empty());
    assert_eq!(dry_run.links[0].removed, 0);
    assert_eq!(clients.by_uri[mirror].added_keys(), vec![vec!["added"]]);
    assert!(clients.by_uri[mirror].searched_keys().is_empty());
    assert!(saved_mirror(&path, 0, 0).pending_matches.is_empty());

    let clients = fake_clients(vec![
      (master, fake(Vec::new())),
      (
        mirror,
        fake(vec![
          track("observed", "One"),
          track("added", "Two"),
          track("manual", "Manual"),
        ]),
      ),
    ]);
    let report = run_all(&clients, &app, &path, None, false, true).await;
    assert!(!report.failed());
    assert_eq!(
      clients.by_uri[mirror].removed_keys(),
      vec![vec!["observed", "added"]]
    );
  }

  #[tokio::test]
  async fn a_run_resolves_adds_and_removes_in_one_pass() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[("m_gone", "x_old")])],
      )],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("foreign", "Theirs"), track("x_old", "Dropped")],
          hits: hits(vec![
            ("m1", track("x1", "Alpha")),
            ("m2", track("x2", "Beta")),
          ]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.added_keys(), vec![vec!["x1", "x2"]]);
    assert_eq!(mirror.removed_keys(), vec![vec!["x_old"]]);
    assert_eq!(
      (report.added(), report.removed(), report.unmatched()),
      (2, 1, 0)
    );
    assert_eq!(
      report.summary(),
      "Playlist sync: 2 added, 1 removed, 0 unmatched"
    );
    assert_eq!(
      saved_mirror(&path, 0, 0).matches,
      BTreeMap::from([
        ("m1".to_string(), "x1".to_string()),
        ("m2".to_string(), "x2".to_string()),
      ])
    );
    assert_eq!(app.lock().await.playlist_sync_links().len(), 1);
  }

  /// Two pairs on the mirror, and a master that gives `first_reads` before both tracks.
  async fn run_with_master_reads(
    first_reads: Vec<Result<Vec<SyncTrack>, String>>,
  ) -> (SyncReport, FakeClients, Mirror) {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let (master, mirror) = ("spotify:playlist:1", "qobuz:playlist:1");
    let pairs = mirror_at(mirror, &[("m1", "x1"), ("m2", "x2")]);
    let path = seeded_store(&dir, vec![link_at("aaa", "Road Trip", master, vec![pairs])]);
    let clients = fake_clients(vec![
      (
        master,
        FakeClient {
          first_reads: std::sync::Mutex::new(first_reads.into()),
          ..fake(vec![track("m1", "Alpha"), track("m2", "Beta")])
        },
      ),
      (
        mirror,
        fake(vec![track("x1", "Alpha"), track("x2", "Beta")]),
      ),
    ]);
    let report = run_all(&clients, &app, &path, None, false, true).await;
    (report, clients, saved_mirror(&path, 0, 0))
  }

  #[tokio::test]
  async fn a_short_first_read_of_the_master_removes_nothing_and_keeps_the_pairs() {
    let (report, clients, saved) = run_with_master_reads(vec![Ok(Vec::new())]).await;
    assert!(clients.by_uri["qobuz:playlist:1"].removed_keys().is_empty());
    assert_eq!(saved.matches.len(), 2);
    assert_eq!(
      report.links[0].outcome,
      LinkOutcome::Skipped(SyncReason::MasterChanged)
    );
  }

  #[tokio::test]
  async fn a_failed_second_read_of_the_master_removes_nothing() {
    let short = vec![track("m1", "Alpha")];
    let (report, clients, saved) =
      run_with_master_reads(vec![Ok(short), Err("HTTP 500".to_string())]).await;
    assert!(clients.by_uri["qobuz:playlist:1"].removed_keys().is_empty());
    assert_eq!(saved.matches.len(), 2);
    assert!(report.failed());
  }

  #[tokio::test]
  async fn two_equal_reads_of_the_master_remove_a_track() {
    let short = || Ok(vec![track("m1", "Alpha")]);
    let (report, clients, saved) = run_with_master_reads(vec![short(), short()]).await;
    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.removed_keys(), vec![vec!["x2"]]);
    assert_eq!(saved.matches.len(), 1);
    assert_eq!(report.removed(), 1);
  }

  #[tokio::test]
  async fn a_master_entry_that_loses_its_track_leaves_the_mirror_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let (master, mirror) = ("spotify:playlist:1", "qobuz:playlist:1");
    let pairs = mirror_at(mirror, &[("m1", "x1"), ("m2", "x2")]);
    let path = seeded_store(&dir, vec![link_at("aaa", "Road Trip", master, vec![pairs])]);
    let run = |tracks: Vec<SyncTrack>| {
      let clients = fake_clients(vec![
        (
          master,
          FakeClient {
            lost: vec![track("row2", "Song deleted")],
            ..fake(tracks)
          },
        ),
        (
          mirror,
          fake(vec![track("x1", "Alpha"), track("x2", "Beta")]),
        ),
      ]);
      let (app, path) = (&app, &path);
      async move {
        run_all(&clients, app, path, None, false, true).await;
        clients.by_uri[mirror].removed_keys()
      }
    };

    assert!(run(vec![track("m1", "Alpha")]).await.is_empty());
    let saved = saved_mirror(&path, 0, 0);
    assert_eq!(saved.matches.keys().collect::<Vec<_>>(), ["m1"]);
    assert_eq!(saved.unmatched[0].master_key, "row2");

    assert_eq!(run(Vec::new()).await, vec![vec!["x1"]]);
  }

  #[tokio::test]
  async fn a_lost_master_entry_stays_new_until_a_run_drops_its_pair() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let pairs = mirror_at(QOBUZ, &[("m1", "x1"), ("m2", "x2")]);
    let path = seeded_store(
      &dir,
      vec![link_at("aaa", "Road Trip", SPOTIFY, vec![pairs])],
    );
    let short = || vec![track("m1", "Alpha")];
    let edited = || vec![track("m1", "Alpha"), track("m3", "Gamma")];
    for first_reads in [vec![Ok(short()), Ok(edited())], Vec::new()] {
      let clients = fake_clients(vec![
        (
          SPOTIFY,
          FakeClient {
            first_reads: std::sync::Mutex::new(first_reads.into()),
            lost: vec![track("row2", "Song deleted")],
            ..fake(short())
          },
        ),
        (QOBUZ, fake(vec![track("x1", "Alpha"), track("x2", "Beta")])),
      ]);
      run_all(&clients, &app, &path, None, false, true).await;
      assert!(clients.by_uri[QOBUZ].removed_keys().is_empty());
    }
    assert_eq!(saved_mirror(&path, 0, 0).matches.len(), 1);
  }

  #[tokio::test]
  async fn a_mirror_with_a_lost_entry_gets_another_version_of_the_missing_track() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let (master, mirror) = ("spotify:playlist:1", "qobuz:playlist:1");
    let pairs = mirror_at(mirror, &[("m1", "x1"), ("m2", "x2")]);
    let path = seeded_store(&dir, vec![link_at("aaa", "Road Trip", master, vec![pairs])]);
    let clients = fake_clients(vec![
      (
        master,
        fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
      ),
      (
        mirror,
        FakeClient {
          lost: vec![track("row2", "Song deleted")],
          hits: hits(vec![("m2", track("x9", "Beta"))]),
          ..fake(vec![track("x1", "Alpha")])
        },
      ),
    ]);

    run_all(&clients, &app, &path, None, false, true).await;

    assert_eq!(clients.by_uri[mirror].added_keys(), vec![vec!["x9"]]);
    assert_eq!(saved_mirror(&path, 0, 0).matches["m2"], "x9");
  }

  const SPOTIFY: &str = "spotify:playlist:1";
  const QOBUZ: &str = "qobuz:playlist:1";

  /// Two links between the same playlists, one per direction. No fake shows a write
  /// in a later read, like a server that answers with an older list.
  async fn run_both_ways(
    spotify: FakeClient,
    qobuz: FakeClient,
    pairs: &[(&str, &str)],
    back: &[(&str, &str)],
  ) -> (FakeClients, Vec<Link>) {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let mut links = vec![
      link_at("aaa", "Road Trip", SPOTIFY, vec![mirror_at(QOBUZ, pairs)]),
      link_at("bbb", "Road Trip", QOBUZ, vec![mirror_at(SPOTIFY, back)]),
    ];
    links[1].master.source = Source::Qobuz;
    links[1].mirrors[0].endpoint.source = Source::Spotify;
    let path = seeded_store(&dir, links);
    let clients = fake_clients(vec![(SPOTIFY, spotify), (QOBUZ, qobuz)]);
    run_all(&clients, &app, &path, None, false, true).await;
    (clients, store::load(&path).unwrap().links)
  }

  #[tokio::test]
  async fn a_removed_track_does_not_come_back_through_the_opposed_link() {
    let (clients, links) = run_both_ways(
      fake(vec![track("m1", "Alpha")]),
      fake(vec![track("x1", "Alpha"), track("x2", "Beta")]),
      &[("m1", "x1"), ("m2", "x2")],
      &[("x1", "m1"), ("x2", "m2")],
    )
    .await;
    assert_eq!(clients.by_uri[QOBUZ].removed_keys(), vec![vec!["x2"]]);
    assert!(clients.by_uri[SPOTIFY].added_keys().is_empty());
    assert_eq!(links[1].mirrors[0].matches.len(), 1);
  }

  #[tokio::test]
  async fn a_restored_track_is_not_removed_through_the_opposed_link() {
    let (clients, links) = run_both_ways(
      fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
      fake(vec![track("x1", "Alpha")]),
      &[("m1", "x1"), ("m2", "x2")],
      &[("x1", "m1"), ("x2", "m2")],
    )
    .await;
    assert_eq!(clients.by_uri[QOBUZ].added_keys(), vec![vec!["x2"]]);
    assert!(clients.by_uri[SPOTIFY].removed_keys().is_empty());
    assert_eq!(links[1].mirrors[0].matches.len(), 2);
  }

  #[tokio::test]
  async fn a_pair_of_the_opposed_link_stands_for_both_directions() {
    let spotify = fake(vec![track("m1", "Alpha")]);
    let qobuz = FakeClient {
      hits: hits(vec![("m1", track("x9", "Alpha"))]),
      ..fake(vec![track("x1", "Alpha (feat. Beta)")])
    };
    let (clients, links) = run_both_ways(spotify, qobuz, &[], &[("x1", "m1")]).await;
    assert!(clients.by_uri[QOBUZ].searched_keys().is_empty());
    assert!(clients.by_uri[QOBUZ].added_keys().is_empty());
    assert_eq!(links[0].mirrors[0].matches["m1"], "x1");
  }

  #[tokio::test]
  async fn a_refill_that_fails_on_the_first_link_takes_nothing_from_its_master() {
    let fails = FakeClient {
      fail_add_from: Some(1),
      ..Default::default()
    };
    let refuses = FakeClient {
      refuses: vec!["x1".to_string(), "x2".to_string()],
      ..Default::default()
    };
    for (qobuz, pairs_left) in [(fails, 2), (refuses, 0)] {
      let (clients, links) = run_both_ways(
        fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
        qobuz,
        &[("m1", "x1"), ("m2", "x2")],
        &[("x1", "m1"), ("x2", "m2")],
      )
      .await;
      assert!(clients.by_uri[SPOTIFY].removed_keys().is_empty());
      assert_eq!(links[1].mirrors[0].matches.len(), pairs_left);
    }
  }

  #[tokio::test]
  async fn a_removal_that_waits_is_not_undone_through_the_opposed_link() {
    let short = || Ok(vec![track("m1", "Alpha")]);
    let second_reads = [Ok(Vec::new()), Err("HTTP 500".to_string())];
    for second in second_reads {
      let spotify = FakeClient {
        first_reads: std::sync::Mutex::new(vec![short(), second].into()),
        ..fake(vec![track("m1", "Alpha")])
      };
      let (clients, links) = run_both_ways(
        spotify,
        fake(vec![track("x1", "Alpha"), track("x2", "Beta")]),
        &[("m1", "x1"), ("m2", "x2")],
        &[("x1", "m1"), ("x2", "m2")],
      )
      .await;
      assert!(clients.by_uri[QOBUZ].removed_keys().is_empty());
      assert!(clients.by_uri[SPOTIFY].added_keys().is_empty());
      assert!(clients.by_uri[SPOTIFY].searched_keys().is_empty());
      assert_eq!(links[0].mirrors[0].matches.len(), 2);
    }
  }

  #[tokio::test]
  async fn a_track_of_an_unclear_add_is_paired_in_the_other_direction() {
    let spotify = FakeClient {
      hits: hits(vec![("x1", track("m9", "Alpha"))]),
      ..fake(vec![track("m1", "Alpha - 2011 Remaster")])
    };
    let qobuz = FakeClient {
      first_reads: std::sync::Mutex::new(vec![Ok(Vec::new())].into()),
      hits: hits(vec![("m1", track("x1", "Alpha"))]),
      fail_add_from: Some(1),
      ..fake(vec![track("x1", "Alpha")])
    };
    let (clients, links) = run_both_ways(spotify, qobuz, &[], &[]).await;
    assert!(clients.by_uri[SPOTIFY].added_keys().is_empty());
    assert_eq!(links[1].mirrors[0].matches["x1"], "m1");
  }

  #[tokio::test]
  async fn a_version_on_both_sides_stands_in_for_a_pair_that_lost_its_track() {
    let (clients, links) = run_both_ways(
      fake(vec![track("m1", "Alpha")]),
      fake(vec![track("x9", "Alpha (Remaster)")]),
      &[("m1", "x1")],
      &[("x9", "m1")],
    )
    .await;
    assert!(clients.by_uri[QOBUZ].added_keys().is_empty());
    assert_eq!(links[0].mirrors[0].matches["m1"], "x9");
  }

  /// Two links in a row, from the first playlist to the middle one and on to the third.
  /// The first link has to remove "x2" from the middle one. Answers what goes from the third.
  async fn removed_from_the_third_playlist(source: Source, middle: FakeClient) -> Vec<Vec<String>> {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let (first, second, third) = ("a:playlist:1", "b:playlist:1", "c:playlist:1");
    let mut links = vec![
      link_at(
        "aaa",
        "Road Trip",
        first,
        vec![mirror_at(second, &[("m1", "x1"), ("m2", "x2")])],
      ),
      link_at(
        "bbb",
        "Road Trip",
        second,
        vec![mirror_at(third, &[("x1", "q1"), ("x2", "q2")])],
      ),
    ];
    links[0].mirrors[0].endpoint.source = source;
    let path = seeded_store(&dir, links);
    let clients = fake_clients(vec![
      (first, fake(vec![track("m1", "Alpha")])),
      (second, middle),
      (third, fake(vec![track("q1", "Alpha"), track("q2", "Beta")])),
    ]);
    run_all(&clients, &app, &path, None, false, true).await;
    clients.by_uri[third].removed_keys()
  }

  #[tokio::test]
  async fn a_copy_that_stays_after_a_removal_still_counts_for_the_next_link() {
    let twice = || {
      fake(vec![
        track("x2", "Beta"),
        track("x1", "Alpha"),
        track("x2", "Beta"),
      ])
    };
    let after_one_copy = removed_from_the_third_playlist(Source::Qobuz, twice()).await;
    assert!(after_one_copy.is_empty());
    // Spotify removes every copy.
    let after_all_copies = removed_from_the_third_playlist(Source::Spotify, twice()).await;
    assert_eq!(after_all_copies, vec![vec!["q2"]]);
  }

  #[tokio::test]
  async fn a_refill_that_fails_on_one_link_takes_nothing_from_the_next_mirror() {
    let cleared = FakeClient {
      fail_add_from: Some(1),
      ..Default::default()
    };
    let removed = removed_from_the_third_playlist(Source::Qobuz, cleared).await;
    assert!(removed.is_empty(), "{removed:?}");
  }

  #[tokio::test]
  async fn a_retry_of_an_unclear_removal_leaves_the_copy_of_the_user() {
    for unclear in [OnRemove::LostAnswer, OnRemove::Quit] {
      let dir = tempfile::tempdir().unwrap();
      let (app, _rx) = test_app();
      let pairs = mirror_at(QOBUZ, &[("m2", "x2"), ("m3", "x3")]);
      let path = seeded_store(
        &dir,
        vec![link_at("aaa", "Road Trip", SPOTIFY, vec![pairs])],
      );
      let run = |keys: &[&str], on_remove: OnRemove| {
        let qobuz = FakeClient {
          on_remove,
          ..fake(keys.iter().map(|key| track(key, key)).collect())
        };
        let clients = fake_clients(vec![(SPOTIFY, fake(Vec::new())), (QOBUZ, qobuz)]);
        let (app, path) = (&app, &path);
        async move {
          let qobuz = &clients.by_uri[QOBUZ];
          tokio::select! {
            _ = run_all(&clients, app, path, None, false, true) => {}
            _ = qobuz.quit.notified() => {}
          }
          qobuz.removed_keys()
        }
      };

      let both = vec![vec!["x2", "x3"]];
      assert_eq!(run(&["x2", "x2", "x3", "x3"], unclear).await, both);
      // The first removal took one copy of "x2" only.
      assert_eq!(run(&["x2", "x3", "x3"], unclear).await, vec![vec!["x3"]]);
      assert!(run(&["x2", "x3"], OnRemove::Answer).await.is_empty());
      let saved = saved_mirror(&path, 0, 0);
      assert!(saved.matches.is_empty() && saved.removing.is_empty());
    }
  }

  #[tokio::test]
  async fn no_copy_is_removed_when_its_note_cannot_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let pairs = mirror_at(QOBUZ, &[("m2", "x2")]);
    let path = seeded_store(
      &dir,
      vec![link_at("aaa", "Road Trip", SPOTIFY, vec![pairs])],
    );
    let qobuz = FakeClient {
      breaks: Some(path.clone()),
      ..fake(vec![track("x2", "Beta"), track("x2", "Beta")])
    };
    let clients = fake_clients(vec![(SPOTIFY, fake(Vec::new())), (QOBUZ, qobuz)]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    assert!(clients.by_uri[QOBUZ].removed_keys().is_empty());
    assert!(report.error.is_some());
  }

  #[tokio::test]
  async fn a_run_with_nothing_to_remove_reads_each_list_once() {
    let (_, clients, _) = run_with_master_reads(Vec::new()).await;
    for client in clients.by_uri.values() {
      assert_eq!(client.reads.load(Ordering::SeqCst), 1);
    }
  }

  #[tokio::test]
  async fn additions_keep_master_order_and_skip_keys_already_on_the_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        fake(vec![
          track("m3", "Third"),
          track("m1", "First"),
          track("m2", "Second"),
        ]),
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("x1", "First")],
          hits: hits(vec![
            ("m3", track("x3", "Third")),
            ("m1", track("x1", "First")),
            ("m2", track("x2", "Second")),
          ]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.added_keys(), vec![vec!["x3", "x2"]]);
    assert!(mirror.removed_keys().is_empty());
    assert_eq!(report.added(), 2);
  }

  #[tokio::test]
  async fn a_track_the_mirror_already_holds_is_paired_and_never_added_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(vec![track("m1", "Alpha")])),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("x1", "Alpha")],
          hits: hits(vec![("m1", track("x1", "Alpha"))]),
          ..Default::default()
        },
      ),
    ]);

    let first = run_all(&clients, &app, &path, None, false, true).await;
    let second = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert!(mirror.added_keys().is_empty());
    assert!(mirror.searched_keys().is_empty());
    assert_eq!((first.added(), second.added()), (0, 0));
    assert_eq!(
      saved_mirror(&path, 0, 0).matches,
      BTreeMap::from([("m1".to_string(), "x1".to_string())])
    );
  }

  #[tokio::test]
  async fn a_cached_match_absent_from_the_mirror_is_added_from_the_master_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[("m1", "x1")])],
      )],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(vec![track("m1", "Alpha")])),
      ("qobuz:playlist:1", fake(Vec::new())),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    let rows = mirror.added_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0].key, "x1");
    assert_eq!(rows[0][0].title, "Alpha");
    assert!(mirror.searched_keys().is_empty());
    assert_eq!(report.added(), 1);
  }

  #[tokio::test]
  async fn a_removal_is_dropped_when_another_master_track_still_wants_that_key() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[("m_old", "x1")])],
      )],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(vec![track("m_new", "Alpha")])),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("x1", "Alpha")],
          hits: hits(vec![("m_new", track("x1", "Alpha"))]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert!(mirror.added_keys().is_empty());
    assert!(mirror.removed_keys().is_empty());
    assert_eq!(
      saved_mirror(&path, 0, 0).matches,
      BTreeMap::from([("m_new".to_string(), "x1".to_string())])
    );
    assert_eq!((report.added(), report.removed()), (0, 0));
  }

  #[tokio::test]
  async fn a_dry_run_counts_what_an_earlier_link_changes_for_a_later_one() {
    for dry_run in [true, false] {
      let dir = tempfile::tempdir().unwrap();
      let (app, _rx) = test_app();
      let first = mirror_at("qobuz:playlist:1", &[("m_gone", "x_old")]);
      let second = mirror_at("qobuz:playlist:2", &[("x_old", "y_old")]);
      let mut onward = link_at("bbb", "Onward", "qobuz:playlist:1", vec![second]);
      onward.master.source = Source::Qobuz;
      let road = link_at("aaa", "Road Trip", "spotify:playlist:1", vec![first]);
      let path = seeded_store(&dir, vec![road, onward]);
      let clients = fake_clients(vec![
        ("spotify:playlist:1", fake(vec![track("m1", "Alpha")])),
        (
          "qobuz:playlist:1",
          FakeClient {
            hits: hits(vec![("m1", track("x1", "Alpha"))]),
            ..fake(vec![track("x_old", "Dropped")])
          },
        ),
        (
          "qobuz:playlist:2",
          FakeClient {
            hits: hits(vec![("x1", track("y1", "Alpha"))]),
            ..fake(vec![track("y_old", "Dropped")])
          },
        ),
      ]);

      let report = run_all(&clients, &app, &path, None, dry_run, true).await;

      assert_eq!((report.added(), report.removed()), (2, 2), "{dry_run}");
    }
  }

  #[tokio::test]
  async fn a_dry_run_writes_nothing_to_the_mirror_or_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[("m_gone", "x_old")])],
      )],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("x_old", "Dropped")],
          hits: hits(vec![
            ("m1", track("x1", "Alpha")),
            ("m2", track("x2", "Beta")),
          ]),
          ..Default::default()
        },
      ),
    ]);
    let before = std::fs::read_to_string(&path).unwrap();

    let report = run_all(&clients, &app, &path, None, true, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert!(mirror.added_keys().is_empty());
    assert!(mirror.removed_keys().is_empty());
    assert_eq!((report.added(), report.removed()), (2, 1));
    assert_eq!(
      report.summary(),
      "Playlist sync (dry run): 2 added, 1 removed, 0 unmatched"
    );
  }

  #[tokio::test]
  async fn a_failed_mirror_fails_its_link_but_keeps_what_its_sibling_resolved() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![
          mirror_at("qobuz:playlist:1", &[]),
          mirror_at("qobuz:playlist:2", &[]),
        ],
      )],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(vec![track("m1", "Alpha")])),
      (
        "qobuz:playlist:1",
        FakeClient {
          hits: hits(vec![("m1", track("x1", "Alpha"))]),
          ..Default::default()
        },
      ),
      (
        "qobuz:playlist:2",
        FakeClient {
          read_error: Some("the mirror said no".to_string()),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    assert_eq!(
      saved_mirror(&path, 0, 0).matches,
      BTreeMap::from([("m1".to_string(), "x1".to_string())])
    );
    assert!(saved_mirror(&path, 0, 1).matches.is_empty());
    assert_eq!(report.links[0].added, 1);
    assert!(matches!(report.links[0].outcome, LinkOutcome::Failed(_)));
    assert!(report.failed());
  }

  #[tokio::test]
  async fn a_rate_limit_stops_the_run_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![
        link_at(
          "aaa",
          "Road Trip",
          "spotify:playlist:1",
          vec![mirror_at("qobuz:playlist:1", &[])],
        ),
        link_at(
          "bbb",
          "Dinner",
          "spotify:playlist:2",
          vec![mirror_at("qobuz:playlist:2", &[])],
        ),
      ],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        fake(vec![track("m0", "Zero"), track("m1", "Alpha")]),
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          hits: hits(vec![("m0", track("x0", "Zero"))]),
          search_errors: [("m1".to_string(), "429 Too Many Requests".to_string())]
            .into_iter()
            .collect(),
          ..Default::default()
        },
      ),
      ("spotify:playlist:2", fake(vec![track("m2", "Beta")])),
      (
        "qobuz:playlist:2",
        FakeClient {
          hits: hits(vec![("m2", track("x2", "Beta"))]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    assert_eq!(report.links.len(), 1);
    assert!(report
      .error
      .as_deref()
      .is_some_and(|text| text.contains("429")));
    assert!(report.failed());
    assert!(clients.by_uri["qobuz:playlist:2"].added_keys().is_empty());
    let mirror = saved_mirror(&path, 0, 0);
    assert!(mirror.matches.is_empty());
    assert_eq!(
      mirror.pending_matches,
      BTreeMap::from([("m0".to_string(), "x0".to_string())])
    );
  }

  #[tokio::test]
  async fn tracks_already_on_the_mirror_are_paired_without_a_search() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        fake(vec![track("m1", "Alpha"), track("m2", "Beta")]),
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          tracks: vec![track("x1", "Alpha")],
          hits: hits(vec![("m2", track("x2", "Beta"))]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.searched_keys(), vec!["m2"]);
    assert_eq!(mirror.added_keys(), vec![vec!["x2"]]);
    assert_eq!(report.added(), 1);
    assert_eq!(
      saved_mirror(&path, 0, 0).matches,
      BTreeMap::from([
        ("m1".to_string(), "x1".to_string()),
        ("m2".to_string(), "x2".to_string()),
      ])
    );
  }

  #[tokio::test]
  async fn another_edition_on_the_mirror_does_not_stand_in_for_the_song() {
    for (wanted, held) in [
      ("Song", "Song (Spanish Version)"),
      ("Song (Part 2)", "Song (Part 1)"),
      ("Cupid", "Cupid (Twin Ver.)"),
    ] {
      let dir = tempfile::tempdir().unwrap();
      let (app, _rx) = test_app();
      let link = link_at("aaa", "Road Trip", SPOTIFY, vec![mirror_at(QOBUZ, &[])]);
      let path = seeded_store(&dir, vec![link]);
      let clients = fake_clients(vec![
        (SPOTIFY, fake(vec![track("m1", wanted)])),
        (
          QOBUZ,
          FakeClient {
            hits: hits(vec![("m1", track("x2", wanted))]),
            ..fake(vec![track("x1", held)])
          },
        ),
      ]);

      run_all(&clients, &app, &path, None, false, true).await;

      let mirror = &clients.by_uri[QOBUZ];
      assert_eq!(mirror.searched_keys(), ["m1"], "{wanted}");
      assert_eq!(mirror.added_keys(), vec![vec!["x2"]], "{wanted}");
      assert_eq!(saved_mirror(&path, 0, 0).matches["m1"], "x2");
    }
  }

  #[tokio::test]
  async fn a_youtube_music_master_widens_the_search_on_the_mirror() {
    for (source, added) in [(Source::YouTubeMusic, 1), (Source::Qobuz, 0)] {
      let dir = tempfile::tempdir().unwrap();
      let (app, _rx) = test_app();
      let mut link = link_at("aaa", "Road Trip", QOBUZ, vec![mirror_at(SPOTIFY, &[])]);
      link.master.source = source;
      link.mirrors[0].endpoint.source = Source::Spotify;
      let path = seeded_store(&dir, vec![link]);
      let longer = SyncTrack {
        duration_ms: Some(241_000),
        ..track("m1", "Alpha")
      };
      let clients = fake_clients(vec![
        (QOBUZ, fake(vec![longer])),
        (
          SPOTIFY,
          FakeClient {
            hits: hits(vec![("m1", track("x1", "Alpha"))]),
            ..Default::default()
          },
        ),
      ]);

      let report = run_all(&clients, &app, &path, None, false, true).await;

      assert_eq!((report.added(), report.unmatched()), (added, 1 - added));
    }
  }

  #[tokio::test]
  async fn a_failed_add_keeps_the_batches_that_landed_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let master: Vec<SyncTrack> = (1..=25)
      .map(|n| track(&format!("m{n}"), &format!("Song {n}")))
      .collect();
    let found: Vec<(String, SyncTrack)> = (1..=25)
      .map(|n| {
        (
          format!("m{n}"),
          track(&format!("x{n}"), &format!("Song {n}")),
        )
      })
      .collect();
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(master)),
      (
        "qobuz:playlist:1",
        FakeClient {
          hits: found.into_iter().collect(),
          fail_add_from: Some(2),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.added_keys().len(), 1);
    assert_eq!(report.links[0].added, 10);
    assert!(report.failed());
    let saved = saved_mirror(&path, 0, 0);
    let expected = |range: std::ops::RangeInclusive<usize>| {
      range
        .map(|n| (format!("m{n}"), format!("x{n}")))
        .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(saved.matches, expected(1..=10));
    assert_eq!(saved.pending_matches, expected(11..=20));
  }

  #[tokio::test]
  async fn a_refused_track_is_sent_once_and_its_pair_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let (master, mirror) = ("spotify:playlist:1", "qobuz:playlist:1");
    let pairs = mirror_at(mirror, &[("m0", "gone")]);
    let path = seeded_store(&dir, vec![link_at("aaa", "Master", master, vec![pairs])]);
    let names: Vec<(String, String)> = (0..=12)
      .map(|n| (format!("m{n}"), format!("Song {n}")))
      .collect();
    let clients = fake_clients(vec![
      (
        master,
        fake(names.iter().map(|(key, title)| track(key, title)).collect()),
      ),
      (
        mirror,
        FakeClient {
          hits: names[1..]
            .iter()
            .map(|(key, title)| (key.clone(), track(&key.replace('m', "x"), title)))
            .collect(),
          refuses: vec!["gone".to_string(), "x3".to_string()],
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let sent = clients.by_uri[mirror].added_keys().concat();
    assert_eq!(sent.len(), 13);
    assert_eq!(report.added(), 11);
    let saved = saved_mirror(&path, 0, 0);
    assert_eq!(saved.matches.len(), 11);
    assert!(saved.pending_matches.is_empty());
    let unmatched: Vec<_> = saved
      .unmatched
      .iter()
      .map(|entry| (entry.master_key.as_str(), &entry.reason))
      .collect();
    let refused = &UnmatchReason::NoCandidate;
    assert_eq!(unmatched, [("m0", refused), ("m3", refused)]);
  }

  #[tokio::test]
  async fn a_failed_add_does_not_claim_a_later_manual_mirror_row() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let master = "spotify:playlist:1";
    let mirror = "qobuz:playlist:1";
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Master",
        master,
        vec![mirror_at(mirror, &[])],
      )],
    );
    let first = fake_clients(vec![
      (master, fake(vec![track("m1", "Song")])),
      (
        mirror,
        FakeClient {
          hits: hits(vec![("m1", track("x1", "Song"))]),
          fail_add_from: Some(1),
          ..Default::default()
        },
      ),
    ]);
    let failed = run_all(&first, &app, &path, None, false, true).await;
    assert!(failed.failed());
    assert_eq!(failed.added(), 0);

    let retry = fake_clients(vec![
      (master, fake(Vec::new())),
      (mirror, fake(vec![track("x1", "Song")])),
    ]);
    let report = run_all(&retry, &app, &path, None, false, true).await;
    assert!(!report.failed());
    let removals = retry.by_uri[mirror].removed_keys();
    assert!(removals.is_empty(), "removed manual rows: {removals:?}");
    let saved = saved_mirror(&path, 0, 0);
    assert!(saved.matches.is_empty());
    assert!(saved.pending_matches.is_empty());
  }

  #[tokio::test]
  async fn a_retry_adds_a_pending_match_without_searching_again() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let master_uri = "spotify:playlist:1";
    let mirror_uri = "qobuz:playlist:1";
    let mut mirror = mirror_at(mirror_uri, &[]);
    mirror.pending_matches.insert("m1".into(), "x1".into());
    let path = seeded_store(
      &dir,
      vec![link_at("aaa", "Master", master_uri, vec![mirror])],
    );
    let clients = fake_clients(vec![
      (master_uri, fake(vec![track("m1", "Song")])),
      (mirror_uri, fake(Vec::new())),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    assert!(!report.failed());
    assert!(clients.by_uri[mirror_uri].searched_keys().is_empty());
    assert_eq!(clients.by_uri[mirror_uri].added_keys(), vec![vec!["x1"]]);
    let saved = saved_mirror(&path, 0, 0);
    assert_eq!(saved.matches, BTreeMap::from([("m1".into(), "x1".into())]));
    assert!(saved.pending_matches.is_empty());
  }

  #[tokio::test]
  async fn a_startup_run_keeps_a_no_candidate_verdict_and_a_manual_run_searches_again() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let mut mirror = mirror_at("qobuz:playlist:1", &[]);
    mirror.finish_run(
      vec![Unmatched::new(
        &track("m1", "Alpha"),
        UnmatchReason::NoCandidate,
      )],
      "2026-09-17T10:00:00Z".to_string(),
    );
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror],
      )],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(vec![track("m1", "Alpha")])),
      (
        "qobuz:playlist:1",
        FakeClient {
          hits: hits(vec![("m1", track("x1", "Alpha"))]),
          ..Default::default()
        },
      ),
    ]);

    let startup = run_all(&clients, &app, &path, None, false, false).await;
    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert!(mirror.searched_keys().is_empty());
    assert!(mirror.added_keys().is_empty());
    assert_eq!(startup.unmatched(), 1);
    assert_eq!(saved_mirror(&path, 0, 0).unmatched.len(), 1);

    let manual = run_all(&clients, &app, &path, None, false, true).await;
    assert_eq!(mirror.searched_keys(), vec!["m1"]);
    assert_eq!(mirror.added_keys(), vec![vec!["x1"]]);
    assert_eq!(manual.unmatched(), 0);
    assert!(saved_mirror(&path, 0, 0).unmatched.is_empty());
  }

  #[tokio::test]
  async fn adds_land_in_batches_and_survive_a_rate_limit_after_two_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let master: Vec<SyncTrack> = (1..=25)
      .map(|n| track(&format!("m{n}"), &format!("Song {n}")))
      .collect();
    let found: Vec<(String, SyncTrack)> = (1..=25)
      .map(|n| {
        (
          format!("m{n}"),
          track(&format!("x{n}"), &format!("Song {n}")),
        )
      })
      .collect();
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(master)),
      (
        "qobuz:playlist:1",
        FakeClient {
          hits: found.into_iter().collect(),
          search_errors: [("m22".to_string(), "429 Too Many Requests".to_string())]
            .into_iter()
            .collect(),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    let batches: Vec<usize> = mirror.added_keys().iter().map(Vec::len).collect();
    assert_eq!(batches, vec![10, 10]);
    assert_eq!(mirror.added_keys()[1][0], "x11");
    assert_eq!(report.links[0].added, 20);
    assert!(report.failed());
    let saved = saved_mirror(&path, 0, 0);
    assert_eq!(saved.matches.len(), 20);
    assert_eq!(
      saved.pending_matches,
      BTreeMap::from([("m21".into(), "x21".into())])
    );
  }

  #[test]
  fn the_save_keeps_a_link_removed_and_a_mirror_added_while_the_run_worked() {
    let dir = tempfile::tempdir().unwrap();
    let path = seeded_store(
      &dir,
      vec![
        link_at(
          "aaa",
          "Road Trip",
          "spotify:playlist:1",
          vec![mirror_at("qobuz:playlist:1", &[])],
        ),
        link_at("bbb", "Dinner", "spotify:playlist:2", Vec::new()),
      ],
    );
    let mut synced = store::load(&path).unwrap().links[0].clone();
    synced.mirrors[0].record_match("m1", "x1");

    let mut meanwhile = store::load(&path).unwrap();
    meanwhile.remove_link("bbb");
    meanwhile.links[0]
      .mirrors
      .push(mirror_at("qobuz:playlist:9", &[]));
    store::save(&path, &meanwhile).unwrap();

    let links = save_synced_link(&path, synced).unwrap();

    assert_eq!(links.len(), 1);
    assert_eq!(links[0].mirrors.len(), 2);
    assert_eq!(
      saved_mirror(&path, 0, 0)
        .matches
        .get("m1")
        .map(String::as_str),
      Some("x1")
    );
    assert_eq!(
      saved_mirror(&path, 0, 1).endpoint.playlist_uri,
      "qobuz:playlist:9"
    );

    let gone = link_at("bbb", "Dinner", "spotify:playlist:2", Vec::new());
    assert_eq!(save_synced_link(&path, gone).unwrap().len(), 1);
  }

  #[tokio::test]
  async fn an_unopenable_master_and_an_unreachable_mirror_are_skipped_not_failed() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let mut orphan = link_at(
      "aaa",
      "Orphan",
      "qobuz:playlist:missing",
      vec![mirror_at("qobuz:playlist:3", &[])],
    );
    orphan.master.source = Source::Qobuz;
    let path = seeded_store(
      &dir,
      vec![
        orphan,
        link_at(
          "bbb",
          "Road Trip",
          "spotify:playlist:2",
          vec![
            mirror_at("qobuz:playlist:2", &[]),
            mirror_at("qobuz:playlist:3", &[]),
          ],
        ),
      ],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:2", fake(vec![track("m1", "Alpha")])),
      (
        "qobuz:playlist:2",
        FakeClient {
          read_error: Some("error sending request for url (https://mirror.example)".to_string()),
          ..Default::default()
        },
      ),
      (
        "qobuz:playlist:3",
        FakeClient {
          hits: hits(vec![("m1", track("x1", "Alpha"))]),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    assert_eq!(report.links.len(), 2);
    let LinkOutcome::Skipped(missing) = &report.links[0].outcome else {
      panic!("a master that cannot be opened skips its link");
    };
    assert!(missing.to_string().contains("not compiled into this build"));
    let LinkOutcome::Skipped(unreachable) = &report.links[1].outcome else {
      panic!("an unreachable mirror skips its link, never fails it");
    };
    assert!(unreachable.to_string().contains("unreachable"));
    assert_eq!(report.links[1].added, 1);
    assert!(!report.failed());
  }

  #[tokio::test]
  async fn a_link_filter_runs_only_the_link_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![
        link_at(
          "aaa",
          "Road Trip",
          "spotify:playlist:1",
          vec![mirror_at("qobuz:playlist:1", &[])],
        ),
        link_at(
          "bbb",
          "Dinner",
          "spotify:playlist:2",
          vec![mirror_at("qobuz:playlist:2", &[])],
        ),
      ],
    );
    let clients = fake_clients(vec![
      ("spotify:playlist:1", fake(Vec::new())),
      ("qobuz:playlist:1", fake(Vec::new())),
      ("spotify:playlist:2", fake(Vec::new())),
      ("qobuz:playlist:2", fake(Vec::new())),
    ]);

    let by_name = run_all(&clients, &app, &path, Some("  road TRIP "), false, true).await;
    assert_eq!(by_name.links.len(), 1);
    assert_eq!(by_name.links[0].id, "aaa");

    let by_id = run_all(&clients, &app, &path, Some("bbb"), false, true).await;
    assert_eq!(by_id.links.len(), 1);
    assert_eq!(by_id.links[0].name, "Dinner");

    let missing = run_all(&clients, &app, &path, Some("nope"), false, true).await;
    assert!(missing.links.is_empty());
    assert_eq!(missing.error.as_deref(), Some("no link matches \"nope\""));
  }

  #[tokio::test]
  async fn an_exact_link_id_takes_precedence_over_another_links_name() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let id = "abc123def456";
    let path = seeded_store(
      &dir,
      vec![
        link_at("xyz123def456", id, "spotify:playlist:1", Vec::new()),
        link_at(id, "Road Trip", "spotify:playlist:2", Vec::new()),
      ],
    );
    let filter = format!(" {id} ");

    let report = run_all(
      &fake_clients(Vec::new()),
      &app,
      &path,
      Some(&filter),
      true,
      true,
    )
    .await;

    let ids: Vec<_> = report.links.iter().map(|link| link.id.as_str()).collect();
    assert_eq!(ids, [id]);
  }

  #[tokio::test]
  async fn a_not_syncable_track_a_missing_candidate_and_a_failed_search_are_all_unmatched() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![link_at(
        "aaa",
        "Road Trip",
        "spotify:playlist:1",
        vec![mirror_at("qobuz:playlist:1", &[])],
      )],
    );
    let clients = fake_clients(vec![
      (
        "spotify:playlist:1",
        FakeClient {
          tracks: vec![track("m1", "Alpha"), track("m2", "Beta")],
          not_syncable: vec![track("spotify:local:ns", "A local file")],
          ..Default::default()
        },
      ),
      (
        "qobuz:playlist:1",
        FakeClient {
          search_errors: [("m2".to_string(), "boom".to_string())]
            .into_iter()
            .collect(),
          ..Default::default()
        },
      ),
    ]);

    let report = run_all(&clients, &app, &path, None, false, true).await;

    let mirror = &clients.by_uri["qobuz:playlist:1"];
    assert_eq!(mirror.searched_keys(), vec!["m1", "m2"]);
    let saved = saved_mirror(&path, 0, 0);
    let reasons: Vec<UnmatchReason> = saved
      .unmatched
      .iter()
      .map(|entry| entry.reason.clone())
      .collect();
    assert_eq!(
      reasons,
      vec![
        UnmatchReason::NotSyncable,
        UnmatchReason::NoCandidate,
        UnmatchReason::SearchFailed("boom".to_string()),
      ]
    );
    assert_eq!(report.unmatched(), 3);
  }

  #[tokio::test]
  async fn linking_creates_the_mirror_playlist_stores_the_link_and_publishes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(&dir, Vec::new());
    let clients = fake_clients(vec![("", FakeClient::default())]);

    let (id, adopted) = link_mirror(
      &clients,
      &app,
      &path,
      endpoint(Source::Spotify, "spotify:playlist:1", "Road Trip"),
      Source::Qobuz,
    )
    .await
    .unwrap();

    assert!(!adopted);
    assert_eq!(id.len(), 12);
    assert_eq!(clients.by_uri[""].created_names(), vec!["Road Trip"]);
    let file = store::load(&path).unwrap();
    assert_eq!(file.links.len(), 1);
    assert_eq!(file.links[0].id, id);
    assert_eq!(file.links[0].master.playlist_uri, "spotify:playlist:1");
    assert_eq!(
      file.links[0].mirrors[0].endpoint,
      endpoint(Source::Qobuz, "fake:playlist:1", "Road Trip")
    );
    assert_eq!(app.lock().await.playlist_sync_links().len(), 1);
  }

  #[tokio::test]
  async fn linking_adopts_an_existing_playlist_with_the_masters_name() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(&dir, Vec::new());
    let clients = fake_clients(vec![(
      "",
      FakeClient {
        existing: BTreeMap::from([("Road Trip".to_string(), "fake:playlist:kept".to_string())]),
        ..Default::default()
      },
    )]);

    let (_, adopted) = link_mirror(
      &clients,
      &app,
      &path,
      endpoint(Source::Spotify, "spotify:playlist:1", "Road Trip"),
      Source::Qobuz,
    )
    .await
    .unwrap();

    assert!(adopted);
    assert!(clients.by_uri[""].created_names().is_empty());
    let file = store::load(&path).unwrap();
    assert_eq!(
      file.links[0].mirrors[0].endpoint.playlist_uri,
      "fake:playlist:kept"
    );
  }

  #[tokio::test]
  async fn the_way_back_finds_the_first_playlist_under_another_name() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let first = link_at("aaa", "Love <3", SPOTIFY, vec![mirror_at(QOBUZ, &[])]);
    let path = seeded_store(&dir, vec![first]);
    let owned = |uri: &str| FakeClient {
      existing: BTreeMap::from([("Love <3".to_string(), uri.to_string())]),
      ..Default::default()
    };
    let master = || endpoint(Source::Qobuz, QOBUZ, "Love ‹3");

    // The playlist of somebody else takes no songs.
    let other = fake_clients(vec![("", owned("spotify:playlist:9"))]);
    let (id, adopted) = link_mirror(&other, &app, &path, master(), Source::Spotify)
      .await
      .unwrap();
    assert!(!adopted);
    remove_link(&app, &path, &id).await.unwrap();

    let own = fake_clients(vec![("", owned(SPOTIFY))]);
    let (_, adopted) = link_mirror(&own, &app, &path, master(), Source::Spotify)
      .await
      .unwrap();
    assert!(adopted);
    assert!(own.by_uri[""].created_names().is_empty());
    let mirror = saved_mirror(&path, 1, 0);
    assert_eq!(mirror.endpoint.playlist_uri, SPOTIFY);
  }

  #[tokio::test]
  async fn linking_the_same_master_twice_appends_a_second_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(&dir, Vec::new());
    let clients = fake_clients(vec![("", FakeClient::default())]);
    let master = endpoint(Source::Spotify, "spotify:playlist:1", "Road Trip");

    let (first, _) = link_mirror(&clients, &app, &path, master.clone(), Source::Qobuz)
      .await
      .unwrap();
    let (second, _) = link_mirror(&clients, &app, &path, master, Source::Subsonic)
      .await
      .unwrap();

    assert_eq!(first, second);
    let file = store::load(&path).unwrap();
    assert_eq!(file.links.len(), 1);
    let uris: Vec<&str> = file.links[0]
      .mirrors
      .iter()
      .map(|mirror| mirror.endpoint.playlist_uri.as_str())
      .collect();
    assert_eq!(uris, ["fake:playlist:1", "fake:playlist:2"]);
  }

  #[tokio::test]
  async fn removing_a_link_forgets_it_and_an_unknown_id_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = test_app();
    let path = seeded_store(
      &dir,
      vec![
        link_at("aaa", "Road Trip", "spotify:playlist:1", Vec::new()),
        link_at("bbb", "Dinner", "spotify:playlist:2", Vec::new()),
      ],
    );

    remove_link(&app, &path, "aaa").await.unwrap();

    let ids: Vec<String> = store::load(&path)
      .unwrap()
      .links
      .iter()
      .map(|link| link.id.clone())
      .collect();
    assert_eq!(ids, ["bbb"]);
    assert_eq!(app.lock().await.playlist_sync_links().len(), 1);
    assert!(remove_link(&app, &path, "aaa").await.is_err());
  }
}
