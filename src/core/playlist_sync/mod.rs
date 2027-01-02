//! The pure playlist-sync engine: the link model, the per-mirror diff and the
//! track matcher. `plan` and `pick_candidate_within` take scalars and return plain
//! data, so every rule is unit tested without a network or a clock. The master
//! wins: a matched track deleted on the mirror comes back, and a track the sync
//! never added is never touched. `store` is the only part that touches the disk.

pub mod store;

use crate::core::source::Source;
use icu_normalizer::ComposingNormalizerBorrowed;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::iter;

/// Duration window for a title match, widened by the sources that report whole seconds.
const DURATION_TOLERANCE_MS: u64 = 2_000;
/// YouTube Music tells whole seconds, and its files are often some seconds longer.
const YOUTUBE_MUSIC_TOLERANCE_MS: u64 = 4_000;

/// One track as a source reports it, reduced to what matching needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncTrack {
  /// The source-native track id, which is what a match is stored by.
  pub key: String,
  pub isrc: Option<String>,
  pub title: String,
  /// The first credited artist only.
  pub artist: String,
  pub other_artists: Vec<String>,
  pub duration_ms: Option<u64>,
}

/// One master playlist and the mirrors it is synced onto.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
  /// A locally generated id, stable across playlist renames.
  pub id: String,
  pub master: Endpoint,
  #[serde(default)]
  pub mirrors: Vec<Mirror>,
}

/// One playlist on one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
  pub source: Source,
  pub playlist_uri: String,
  /// The playlist name as it read when the link was made.
  pub name: String,
}

/// One mirror of a link, with the match cache a re-run reuses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mirror {
  pub endpoint: Endpoint,
  /// Master track key to mirror track key for pairs adopted or added by sync.
  #[serde(default)]
  pub matches: BTreeMap<String, String>,
  /// Search results that can be retried but cannot authorize a removal.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub pending_matches: BTreeMap<String, String>,
  /// The copies that stay of each track in an unfinished removal, so that a retry
  /// does not take one more.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub removing: BTreeMap<String, usize>,
  #[serde(default)]
  pub unmatched: Vec<Unmatched>,
  /// RFC 3339 stamp of the last finished run.
  #[serde(default)]
  pub last_run: Option<String>,
}

/// A master track the last run could not place on a mirror.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct Unmatched {
  pub master_key: String,
  pub title: String,
  pub artist: String,
  pub reason: UnmatchReason,
}

/// Why a master track has no mirror track.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub enum UnmatchReason {
  /// The mirror source returned nothing that is the same recording.
  NoCandidate,
  /// The track cannot be mirrored at all, such as a local file or an episode.
  NotSyncable,
  /// The search itself failed; the message is what the source said.
  SearchFailed(String),
}

/// What one mirror needs in order to catch up with its master.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncPlan {
  /// Master tracks with no match entry: search the mirror for each.
  pub to_resolve: Vec<SyncTrack>,
  /// Matched pairs whose mirror track is absent, one per mirror key: (master key, mirror key).
  pub to_add: Vec<(String, String)>,
  /// Mirror keys to delete, deduped and on the mirror; the caller drops any it matched this run.
  pub to_remove: Vec<String>,
  /// Master keys to forget, whether or not a mirror track is removed with them.
  pub stale: Vec<String>,
}

impl Link {
  /// Unmatched tracks across every mirror, for the sync screen's link row.
  #[cfg_attr(not(feature = "tui"), allow(dead_code))]
  pub fn unmatched_count(&self) -> usize {
    self
      .mirrors
      .iter()
      .map(|mirror| mirror.unmatched.len())
      .sum()
  }

  /// Whether `filter` names this link: its id exactly, or its master name, ignoring case.
  pub fn matches_filter(&self, filter: &str) -> bool {
    let filter = filter.trim();
    self.id == filter || self.master.name.trim().to_lowercase() == filter.to_lowercase()
  }
}

impl Mirror {
  /// An empty mirror at `endpoint`.
  pub fn new(endpoint: Endpoint) -> Self {
    Mirror {
      endpoint,
      matches: BTreeMap::new(),
      pending_matches: BTreeMap::new(),
      removing: BTreeMap::new(),
      unmatched: Vec::new(),
      last_run: None,
    }
  }

  /// Remember that `master_key` resolved to `mirror_key` on this mirror.
  pub fn record_match(&mut self, master_key: &str, mirror_key: &str) {
    self
      .matches
      .insert(master_key.to_string(), mirror_key.to_string());
  }

  /// Forget the match entries a [`SyncPlan`] marked stale.
  pub fn drop_stale(&mut self, stale: &[String]) {
    for master_key in stale {
      self.matches.remove(master_key);
    }
  }

  /// Close a run: replace the unmatched list and stamp `at` as the last run.
  pub fn finish_run(&mut self, unmatched: Vec<Unmatched>, at: String) {
    self.unmatched = unmatched;
    self.removing.clear();
    self.last_run = Some(at);
  }
}

impl Unmatched {
  /// Record `track` as unresolved on a mirror.
  pub fn new(track: &SyncTrack, reason: UnmatchReason) -> Self {
    Unmatched {
      master_key: track.key.clone(),
      title: track.title.clone(),
      artist: track.artist.clone(),
      reason,
    }
  }
}

/// Whether each account sees its own content under this URI, such as the liked
/// songs or a mix. After a switch of the channel, a sync would replace all of it.
pub fn is_personal_list(playlist_uri: &str) -> bool {
  let Some(id) = playlist_uri.strip_prefix("ytmusic:playlist:") else {
    return false;
  };
  matches!(id, "LM" | "SE") || (id.starts_with("RD") && !id.starts_with("RDCLAK"))
}

/// Diff one mirror against its master: what to search, add, remove and forget.
pub fn plan(
  master: &[SyncTrack],
  mirror_keys: &[String],
  matches: &BTreeMap<String, String>,
) -> SyncPlan {
  let present: BTreeSet<&str> = mirror_keys.iter().map(String::as_str).collect();
  let mut planned: BTreeSet<&str> = BTreeSet::new();
  let mut added: BTreeSet<&str> = BTreeSet::new();
  let mut out = SyncPlan::default();

  for track in master {
    if !planned.insert(track.key.as_str()) {
      continue;
    }
    let Some(mirror_key) = matches.get(&track.key) else {
      out.to_resolve.push(track.clone());
      continue;
    };
    if !present.contains(mirror_key.as_str()) && added.insert(mirror_key.as_str()) {
      out.to_add.push((track.key.clone(), mirror_key.clone()));
    }
  }

  let wanted: BTreeSet<&str> = matches
    .iter()
    .filter(|(master_key, _)| planned.contains(master_key.as_str()))
    .map(|(_, mirror_key)| mirror_key.as_str())
    .collect();
  let mut dropped: BTreeSet<&str> = BTreeSet::new();
  for (master_key, mirror_key) in matches {
    if planned.contains(master_key.as_str()) {
      continue;
    }
    out.stale.push(master_key.clone());
    if wanted.contains(mirror_key.as_str())
      || !present.contains(mirror_key.as_str())
      || !dropped.insert(mirror_key.as_str())
    {
      continue;
    }
    out.to_remove.push(mirror_key.clone());
  }

  out
}

/// How far two lengths of one recording can differ when `source` tells one of them.
pub fn duration_tolerance_ms(source: Source) -> u64 {
  match source {
    Source::YouTubeMusic => YOUTUBE_MUSIC_TOLERANCE_MS,
    _ => DURATION_TOLERANCE_MS,
  }
}

/// Index of the candidate that is the same recording as `target`, if any. The same
/// first artist wins, then the same title over one that is the same without its
/// suffix, and then the closest length.
pub fn pick_candidate_within(
  target: &SyncTrack,
  candidates: &[SyncTrack],
  tolerance_ms: u64,
) -> Option<usize> {
  pick(target, candidates, tolerance_ms, false)
}

/// Index of the playlist row that already is `target`. A row with a suffix that
/// `target` does not have can be another song, so only a search can accept it.
pub fn pick_held(target: &SyncTrack, rows: &[SyncTrack], tolerance_ms: u64) -> Option<usize> {
  pick(target, rows, tolerance_ms, true)
}

fn pick(
  target: &SyncTrack,
  candidates: &[SyncTrack],
  tolerance_ms: u64,
  whole_titles: bool,
) -> Option<usize> {
  let wanted_isrc = normalized_isrc_of(target);
  let isrc_hit = wanted_isrc.as_deref().and_then(|isrc| {
    candidates
      .iter()
      .position(|candidate| normalized_isrc_of(candidate).as_deref() == Some(isrc))
  });
  if isrc_hit.is_some() {
    return isrc_hit;
  }

  let title = normalize_title(&target.title);
  if title.is_empty() {
    return None;
  }
  let (stripped, credited) = base_title(target);
  // The short form with the surname that `stripped` does not have.
  let short = normalize_title(&split_title_suffix(&target.title).0);
  let plain = title_without_credits(&target.title);
  let artist = compact_name(&target.artist);
  let rank = |candidate: &SyncTrack| {
    let distance = match (target.duration_ms, candidate.duration_ms) {
      (Some(left), Some(right)) => Some(left.abs_diff(right)),
      _ => None,
    };
    // The cheap check goes first: a link compares each track with each row.
    if distance.is_some_and(|ms| ms > tolerance_ms) {
      return None;
    }
    let has_other_lead = compact_name(&candidate.artist) != artist;
    if has_other_lead
      && !is_credited(&candidate.artist, target)
      && !is_credited(&target.artist, candidate)
    {
      return None;
    }
    let distance = distance.unwrap_or(u64::MAX);
    let listed = normalize_title(&candidate.title);
    if listed == title {
      return Some((has_other_lead, 0, distance));
    }
    let (base, has_credit) = base_title(candidate);
    // Without its length, a longer title can be another edition.
    let can_strip = !whole_titles && distance != u64::MAX;
    let uncredited = title_without_credits(&candidate.title);
    let is_same = listed == stripped
      || listed == short
      || (can_strip && base == stripped)
      || (distance != u64::MAX && [&plain, &stripped, &short].contains(&&uncredited));
    let title_rank = 1 + u8::from(credited != has_credit);
    (is_same && !stripped.is_empty()).then_some((has_other_lead, title_rank, distance))
  };
  let ranked = candidates.iter().enumerate();
  ranked
    .filter_map(|(index, candidate)| Some((rank(candidate)?, index)))
    .min()
    .map(|(_, index)| index)
}

/// The normalized title without its ignorable parts, and whether a collaborator
/// credit was among them. "Einaudi: Experience" is "Experience" for Ludovico Einaudi.
fn base_title(track: &SyncTrack) -> (String, bool) {
  let (title, credited) = split_title_suffix(&track.title);
  let is_surname = |name: &str| {
    let name = normalize_text(name);
    let mut artists = iter::once(&track.artist).chain(&track.other_artists);
    artists.any(|artist| normalize_text(artist).split(' ').next_back() == Some(&name))
  };
  let piece = title.split_once(": ").filter(|(name, _)| is_surname(name));
  let title = piece.map_or(title.as_str(), |(_, piece)| piece);
  (normalize_title(title), credited)
}

/// The normalized title without the brackets that name a guest or a film. Every other
/// label stays, because it can name another recording.
fn title_without_credits(title: &str) -> String {
  let mut kept = String::new();
  let mut rest = title;
  while let Some((before, bracket)) = rest.split_once(['(', '[']) {
    let Some((text, after)) = bracket.split_once([')', ']']) else {
      break;
    };
    let label = normalize_text(text);
    let is_film = label.starts_with("from ") && !names_another_recording(&label);
    kept.push_str(before);
    if !is_film && !is_collaborator_credit(&label) {
      kept.push_str(&format!(" {text} "));
    }
    rest = after;
  }
  normalize_title(&(kept + rest))
}

/// Whether `track` credits this artist, or every artist of a joined name such as
/// "Ann & Bob". One part alone proves nothing: it can be a part of a band name.
fn is_credited(name: &str, track: &SyncTrack) -> bool {
  let credits: Vec<&String> = iter::once(&track.artist)
    .chain(&track.other_artists)
    .collect();
  let whole = compact_name(name);
  if !whole.is_empty() && credits.iter().any(|credit| compact_name(credit) == whole) {
    return true;
  }
  let parts = split_names(name);
  // "Crosby, Stills & Nash" is not "Crosby, Stills, Nash & Young".
  let listed: Vec<String> = credits
    .iter()
    .map(|credit| split_names(credit))
    .filter(|names| names.iter().all(|name| parts.contains(name)))
    .flatten()
    .collect();
  parts.len() > 1 && parts.iter().all(|part| listed.contains(part))
}

/// The names in one name field, each in its [`compact_name`] form.
fn split_names(field: &str) -> Vec<String> {
  let spaced = field.replace([',', '&', '|', '/'], " & ");
  let words: Vec<&str> = spaced.split_whitespace().collect();
  let names = words.split(|word| {
    let word = word.trim_end_matches('.').to_lowercase();
    matches!(word.as_str(), "&" | "feat" | "ft" | "x" | "vs" | "\u{3bb}")
  });
  names
    .map(|name| compact_name(&name.join(" ")))
    .filter(|name| !name.is_empty())
    .collect()
}

/// An artist name without its spaces and without "and", so that "K.K." is "KK".
fn compact_name(name: &str) -> String {
  let normalized = normalize_text(name);
  normalized
    .split(' ')
    .filter(|word| *word != "and")
    .collect()
}

/// The title without trailing annotations, except labels for a different recording.
#[cfg(any(
  test,
  feature = "qobuz",
  feature = "subsonic",
  feature = "youtube",
  feature = "youtube-music"
))]
pub fn strip_title_suffix(title: &str) -> String {
  split_title_suffix(title).0
}

/// The title without its ignorable annotations, and whether a collaborator credit
/// was among them.
fn split_title_suffix(title: &str) -> (String, bool) {
  let mut out = title.trim();
  let mut credited = false;
  loop {
    let dash = || {
      let dash = out.rfind(" - ").filter(|dash| *dash > 0)?;
      Some((dash, &out[dash + 3..]))
    };
    let Some((end, suffix)) = trailing_bracket(out).or_else(dash) else {
      break;
    };
    let suffix = normalize_text(suffix);
    let is_credit = is_collaborator_credit(&suffix);
    if !is_credit && names_another_recording(&suffix) {
      // "Song (feat. Ann) - Bob Remix"
      let (song, label) = out.split_at(end);
      let credit =
        trailing_bracket(song).filter(|(_, text)| is_collaborator_credit(&normalize_text(text)));
      if let Some((open, _)) = credit {
        let song = song[..open].trim_end();
        return (format!("{song} {}", label.trim_start()), true);
      }
      break;
    }
    credited |= is_credit;
    out = out[..end].trim_end();
  }
  (out.to_string(), credited)
}

/// The start and the text of the brackets that end this title.
fn trailing_bracket(title: &str) -> Option<(usize, &str)> {
  let title = title.trim_end();
  let inside = title.strip_suffix([')', ']'])?;
  let open = inside.rfind(['(', '[']).filter(|open| *open > 0)?;
  Some((open, &inside[open + 1..]))
}

/// A credit names people, so a word like "Live" inside it is a name, not a version marker.
fn is_collaborator_credit(suffix: &str) -> bool {
  let mut words = suffix.split_whitespace();
  matches!(words.next(), Some("feat" | "ft" | "featuring" | "with")) && words.next().is_some()
}

fn names_another_recording(suffix: &str) -> bool {
  matches!(suffix, "feat" | "ft" | "featuring" | "with")
    // Only at the start: in "From Film Part 1" the number belongs to the film.
    || matches!(suffix.split(' ').next(), Some("part" | "parts" | "pt"))
    // "Taylor's Version", also in "Taylor's Version - From The Vault"
    || format!("{suffix} ").contains(" s version ")
    || suffix.split_whitespace().any(|word| {
      matches!(
        word,
        "live"
          | "acoustic"
          | "unplugged"
          | "demo"
          | "instrumental"
          | "karaoke"
          | "acapella"
          | "acappella"
          | "cappella"
          | "remix"
          | "mix"
          | "reprise"
          | "commentary"
          | "sped"
          | "slowed"
      )
    })
}

/// Uppercase an ISRC and drop its separators, so `gb-aaa-00-00001` is canonical.
pub fn normalize_isrc(value: &str) -> String {
  value
    .chars()
    .filter(|ch| ch.is_ascii_alphanumeric())
    .map(|ch| ch.to_ascii_uppercase())
    .collect()
}

/// Compose equivalent Unicode spellings, then lowercase and collapse punctuation.
/// "&" and "+" read as "and".
pub fn normalize_text(value: &str) -> String {
  let composed = ComposingNormalizerBorrowed::new_nfc().normalize(value);
  let mut out = String::with_capacity(composed.len());
  let mut pending_space = false;
  for ch in composed.chars() {
    if ch.is_alphanumeric() {
      if pending_space && !out.is_empty() {
        out.push(' ');
      }
      pending_space = false;
      out.extend(ch.to_lowercase());
    } else {
      if matches!(ch, '&' | '+') {
        if !out.is_empty() {
          out.push(' ');
        }
        out.push_str("and");
      }
      pending_space = true;
    }
  }
  out
}

/// [`normalize_text`] for a title, where "pt" reads as "part".
pub fn normalize_title(title: &str) -> String {
  let normalized = normalize_text(title);
  let words = normalized.split(' ');
  let words: Vec<&str> = words
    .map(|word| if word == "pt" { "part" } else { word })
    .collect();
  words.join(" ")
}

/// A track's ISRC in canonical form, with a blank one read as absent.
fn normalized_isrc_of(track: &SyncTrack) -> Option<String> {
  track
    .isrc
    .as_deref()
    .map(normalize_isrc)
    .filter(|isrc| !isrc.is_empty())
}

/// What one run did, per link and in total.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
  pub links: Vec<LinkReport>,
  /// A failure that stopped the whole run, such as a rate limit.
  pub error: Option<String>,
  pub dry_run: bool,
}

/// What one link did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkReport {
  #[cfg_attr(not(feature = "tui"), allow(dead_code))]
  pub id: String,
  /// The master playlist name, which is what the user types after `--link`.
  pub name: String,
  pub added: usize,
  pub removed: usize,
  pub unmatched: usize,
  pub outcome: LinkOutcome,
}

/// How far a link or one of its mirrors got.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LinkOutcome {
  #[default]
  Ran,
  /// Nothing was attempted and nothing is wrong, such as a source not logged in.
  Skipped(SyncReason),
  /// Something the source did answer went wrong; the text is what it said.
  Failed(SyncReason),
}

/// Keep application reasons structured so a saved report follows language changes.
/// Provider errors remain literal; `Display` stays English for CLI output and logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncReason {
  NoMirrors,
  SpotifyNotConnected,
  #[cfg(feature = "qobuz")]
  QobuzNotLoggedIn,
  #[cfg(feature = "subsonic")]
  SubsonicNotConfigured,
  #[cfg(feature = "youtube-music")]
  YouTubeMusicNotSignedIn,
  #[cfg(feature = "youtube-music")]
  YouTubeMusicSignInEnded,
  /// The user switched the account or the channel during the run.
  #[cfg(feature = "youtube-music")]
  YouTubeMusicAccountChanged,
  /// See [`is_personal_list`].
  #[cfg(feature = "youtube-music")]
  PersonalList,
  SourceNotCompiled {
    source: Source,
    feature: &'static str,
  },
  UnsupportedSource(Source),
  /// Two reads of the master differ, so a missing track proves nothing.
  MasterChanged,
  Unreachable {
    source: Source,
    error: String,
  },
  Raw(String),
}

impl SyncReason {
  pub fn render(&self, strings: &crate::core::i18n::Strings) -> String {
    let status = &strings.status.infra;
    match self {
      Self::NoMirrors => strings.screens.no_mirrors.to_string(),
      Self::SpotifyNotConnected => status.sync_spotify_not_connected.to_string(),
      #[cfg(feature = "qobuz")]
      Self::QobuzNotLoggedIn => status.sync_qobuz_not_logged_in.to_string(),
      #[cfg(feature = "subsonic")]
      Self::SubsonicNotConfigured => status.sync_subsonic_not_configured.to_string(),
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusicNotSignedIn => status.sync_ytmusic_not_signed_in.to_string(),
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusicSignInEnded => status.ytmusic_session_ended.to_string(),
      #[cfg(feature = "youtube-music")]
      Self::YouTubeMusicAccountChanged => status.sync_ytmusic_account_changed.to_string(),
      #[cfg(feature = "youtube-music")]
      Self::PersonalList => status.sync_ytmusic_personal_list.to_string(),
      Self::SourceNotCompiled { source, feature } => {
        status.sync_source_not_compiled(strings.sidebar.source_label(*source), feature)
      }
      Self::UnsupportedSource(source) => {
        status.sync_source_unsupported(strings.sidebar.source_label(*source))
      }
      Self::MasterChanged => status.sync_master_changed.to_string(),
      Self::Unreachable { source, error } => {
        status.sync_source_unreachable(strings.sidebar.source_label(*source), error)
      }
      Self::Raw(error) => error.clone(),
    }
  }

  pub fn from_error(error: &anyhow::Error) -> Self {
    // A provider may add context around any error; preserve that entire diagnostic.
    if error.chain().count() == 1 {
      if let Some(reason) = error.downcast_ref::<Self>() {
        return reason.clone();
      }
    }
    Self::Raw(format!("{error:#}"))
  }
}

impl From<String> for SyncReason {
  fn from(error: String) -> Self {
    Self::Raw(error)
  }
}

impl From<&str> for SyncReason {
  fn from(error: &str) -> Self {
    Self::Raw(error.to_string())
  }
}

impl std::fmt::Display for SyncReason {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(&self.render(&crate::core::i18n::EN))
  }
}

impl std::error::Error for SyncReason {}

/// What one mirror did, folded into its link's report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorRun {
  pub added: usize,
  pub removed: usize,
  pub unmatched: usize,
  pub outcome: LinkOutcome,
}

impl SyncReport {
  /// Tracks added across every link.
  pub fn added(&self) -> usize {
    self.links.iter().map(|link| link.added).sum()
  }

  /// Tracks removed across every link.
  pub fn removed(&self) -> usize {
    self.links.iter().map(|link| link.removed).sum()
  }

  /// Master tracks left unplaced across every link.
  pub fn unmatched(&self) -> usize {
    self.links.iter().map(|link| link.unmatched).sum()
  }

  /// Whether the run itself failed or any link did; the CLI's exit signal.
  pub fn failed(&self) -> bool {
    self.error.is_some()
      || self
        .links
        .iter()
        .any(|link| matches!(link.outcome, LinkOutcome::Failed(_)))
  }

  /// The one-line summary a status bar shows.
  pub fn summary(&self) -> String {
    if let Some(error) = &self.error {
      return format!("Playlist sync failed: {error}");
    }
    if self.links.is_empty() {
      return "Playlist sync: no links".to_string();
    }
    let dry = if self.dry_run { " (dry run)" } else { "" };
    format!(
      "Playlist sync{dry}: {} added, {} removed, {} unmatched",
      self.added(),
      self.removed(),
      self.unmatched()
    )
  }

  /// The summary plus one line per link, for the CLI.
  pub fn printable(&self) -> String {
    let mut out = self.summary();
    for link in &self.links {
      out.push('\n');
      out.push_str(&link.line());
    }
    out
  }
}

impl LinkReport {
  /// An untouched report for one link.
  pub fn new(id: &str, name: &str) -> Self {
    LinkReport {
      id: id.to_string(),
      name: name.to_string(),
      ..LinkReport::default()
    }
  }

  /// Fold one mirror in: counts add up, a failure outranks a skip.
  pub fn absorb(&mut self, run: MirrorRun) {
    self.added += run.added;
    self.removed += run.removed;
    self.unmatched += run.unmatched;
    self.note(run.outcome);
  }

  /// Record an outcome for the link itself, keeping the worse of the two.
  pub fn note(&mut self, outcome: LinkOutcome) {
    if outcome.rank() > self.outcome.rank() {
      self.outcome = outcome;
    }
  }

  /// This link's line in the CLI report.
  pub fn line(&self) -> String {
    self.line_with(&crate::core::i18n::EN)
  }

  /// Render both the report and its reason with the current interface language.
  pub fn line_with(&self, strings: &crate::core::i18n::Strings) -> String {
    let screens = &strings.screens;
    match &self.outcome {
      LinkOutcome::Ran => {
        screens.sync_run_totals(&self.name, self.added, self.removed, self.unmatched)
      }
      LinkOutcome::Skipped(why) => screens.sync_run_skipped(&self.name, &why.render(strings)),
      LinkOutcome::Failed(why) => screens.sync_run_failed(&self.name, &why.render(strings)),
    }
  }
}

impl LinkOutcome {
  /// How bad this outcome is; a fold keeps the highest and the first text of that rank.
  fn rank(&self) -> u8 {
    match self {
      LinkOutcome::Ran => 0,
      LinkOutcome::Skipped(_) => 1,
      LinkOutcome::Failed(_) => 2,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn pick_candidate(target: &SyncTrack, candidates: &[SyncTrack]) -> Option<usize> {
    pick_candidate_within(target, candidates, DURATION_TOLERANCE_MS)
  }

  #[test]
  fn a_list_that_follows_the_account_is_no_endpoint() {
    let is_personal = |id: &str| is_personal_list(&format!("ytmusic:playlist:{id}"));
    for id in ["LM", "SE", "RDPN", "RDMM", "RDTMAK5uy_a"] {
      assert!(is_personal(id), "{id}");
    }
    for id in ["PLgym", "RDCLAK5uy_a", "OLAK5uy_a"] {
      assert!(!is_personal(id), "{id}");
    }
    assert!(!is_personal_list("youtube:playlist:LM"));
  }

  #[test]
  fn structured_sync_reasons_keep_english_diagnostics_and_follow_the_display_table() {
    use crate::core::i18n::{EN, ZH_HANS, ZH_HANT};
    let reasons = [
      #[cfg(feature = "qobuz")]
      (SyncReason::QobuzNotLoggedIn, "Qobuz is not logged in"),
      #[cfg(feature = "subsonic")]
      (
        SyncReason::SubsonicNotConfigured,
        "No Subsonic server configured (set behavior.subsonic_url)",
      ),
      (SyncReason::NoMirrors, "no mirrors"),
      (SyncReason::SpotifyNotConnected, "Spotify is not connected"),
      (
        SyncReason::SourceNotCompiled {
          source: Source::Qobuz,
          feature: "qobuz",
        },
        "Qobuz is not compiled into this build (feature `qobuz`)",
      ),
      (
        SyncReason::UnsupportedSource(Source::Local),
        "Local Files playlists cannot be synced",
      ),
      #[cfg(feature = "youtube-music")]
      (
        SyncReason::YouTubeMusicNotSignedIn,
        "YouTube Music is not signed in",
      ),
      #[cfg(feature = "youtube-music")]
      (
        SyncReason::PersonalList,
        "this YouTube Music list belongs to the account and cannot be synced",
      ),
      (
        SyncReason::MasterChanged,
        "the playlist changed during the run, so nothing was removed",
      ),
      (
        SyncReason::Unreachable {
          source: Source::Radio,
          error: "{source}: HTTP 503".into(),
        },
        "Internet Radio unreachable: {source}: HTTP 503",
      ),
      (
        SyncReason::Raw("{source}: provider detail".into()),
        "{source}: provider detail",
      ),
    ];
    for (reason, english) in reasons {
      assert_eq!(reason.to_string(), english);
      assert_eq!(
        SyncReason::from_error(&anyhow::Error::new(reason.clone())),
        reason
      );
      for strings in [&EN, &ZH_HANS, &ZH_HANT] {
        let mut report = LinkReport::new("id", "{reason} 中文");
        report.note(LinkOutcome::Skipped(reason.clone()));
        assert_eq!(
          report.line_with(strings),
          strings
            .screens
            .sync_run_skipped("{reason} 中文", &reason.render(strings))
        );
        assert_eq!(
          report.line(),
          format!("{{reason}} 中文: skipped ({english})")
        );
        report.note(LinkOutcome::Failed(reason.clone()));
        assert_eq!(
          report.line_with(strings),
          strings
            .screens
            .sync_run_failed("{reason} 中文", &reason.render(strings))
        );
      }
    }
    for strings in [&EN, &ZH_HANS, &ZH_HANT] {
      assert_eq!(
        SyncReason::UnsupportedSource(Source::Local).render(strings),
        strings
          .status
          .infra
          .sync_source_unsupported(strings.sidebar.source_label(Source::Local))
      );
      assert_eq!(
        SyncReason::Unreachable {
          source: Source::Radio,
          error: "{source}: HTTP 503".into()
        }
        .render(strings),
        strings.status.infra.sync_source_unreachable(
          strings.sidebar.source_label(Source::Radio),
          "{source}: HTTP 503"
        )
      );
    }
    let wrapped = anyhow::Error::new(SyncReason::NoMirrors).context("provider {detail}");
    assert_eq!(
      SyncReason::from_error(&wrapped).to_string(),
      "provider {detail}: no mirrors"
    );
    let raw = anyhow::anyhow!("{{source}}: HTTP 503").context("provider detail");
    assert_eq!(
      SyncReason::from_error(&raw).to_string(),
      "provider detail: {source}: HTTP 503"
    );
  }

  fn track(key: &str, title: &str, artist: &str, duration_ms: u64) -> SyncTrack {
    SyncTrack {
      key: key.to_string(),
      isrc: None,
      title: title.to_string(),
      artist: artist.to_string(),
      other_artists: Vec::new(),
      duration_ms: Some(duration_ms),
    }
  }

  fn with_isrc(mut track: SyncTrack, isrc: &str) -> SyncTrack {
    track.isrc = Some(isrc.to_string());
    track
  }

  fn without_duration(mut track: SyncTrack) -> SyncTrack {
    track.duration_ms = None;
    track
  }

  fn keys(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
  }

  fn cache(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
      .iter()
      .map(|(master, mirror)| (master.to_string(), mirror.to_string()))
      .collect()
  }

  fn mirror_of(source: Source, uri: &str) -> Mirror {
    Mirror::new(Endpoint {
      source,
      playlist_uri: uri.to_string(),
      name: "Mirror".to_string(),
    })
  }

  #[test]
  fn a_matched_track_present_on_the_mirror_is_a_no_op() {
    let master = vec![track("m1", "Creep", "Radiohead", 238_000)];
    let out = plan(&master, &keys(&["x1"]), &cache(&[("m1", "x1")]));
    assert_eq!(out, SyncPlan::default());
  }

  #[test]
  fn a_matched_track_missing_from_the_mirror_is_added_again() {
    let master = vec![track("m1", "Creep", "Radiohead", 238_000)];
    let out = plan(&master, &keys(&[]), &cache(&[("m1", "x1")]));
    assert_eq!(out.to_add, vec![("m1".to_string(), "x1".to_string())]);
    assert!(out.to_resolve.is_empty());
    assert!(out.to_remove.is_empty());
    assert!(out.stale.is_empty());
  }

  #[test]
  fn a_master_track_with_no_match_entry_goes_to_resolve() {
    let master = vec![track("m1", "Creep", "Radiohead", 238_000)];
    let out = plan(&master, &keys(&["x9"]), &cache(&[]));
    assert_eq!(out.to_resolve, master);
    assert!(out.to_add.is_empty());
    assert!(out.to_remove.is_empty());
    assert!(out.stale.is_empty());
  }

  #[test]
  fn a_dropped_master_track_is_removed_from_the_mirror_and_forgotten() {
    let master = vec![track("m1", "Creep", "Radiohead", 238_000)];
    let out = plan(
      &master,
      &keys(&["x1", "x2", "x9"]),
      &cache(&[("m1", "x1"), ("m2", "x2"), ("m3", "x3")]),
    );
    assert_eq!(out.stale, keys(&["m2", "m3"]));
    assert_eq!(out.to_remove, keys(&["x2"]));
    assert!(out.to_add.is_empty());
    assert!(out.to_resolve.is_empty());
  }

  #[test]
  fn a_duplicate_master_key_is_planned_once() {
    let first = track("m1", "Creep", "Radiohead", 238_000);
    let second = track("m2", "Idioteque", "Radiohead", 290_000);
    let master = vec![first.clone(), first.clone(), second.clone()];

    let out = plan(&master, &keys(&[]), &cache(&[]));
    assert_eq!(out.to_resolve, vec![first, second]);

    let out = plan(&master, &keys(&[]), &cache(&[("m1", "x1"), ("m2", "x2")]));
    assert_eq!(
      out.to_add,
      vec![
        ("m1".to_string(), "x1".to_string()),
        ("m2".to_string(), "x2".to_string()),
      ]
    );
  }

  #[test]
  fn to_add_keeps_master_order() {
    let master = vec![
      track("m3", "Third", "A", 100_000),
      track("m1", "First", "A", 100_000),
      track("m2", "Second", "A", 100_000),
    ];
    let out = plan(
      &master,
      &keys(&[]),
      &cache(&[("m1", "x1"), ("m2", "x2"), ("m3", "x3")]),
    );
    assert_eq!(
      out.to_add,
      vec![
        ("m3".to_string(), "x3".to_string()),
        ("m1".to_string(), "x1".to_string()),
        ("m2".to_string(), "x2".to_string()),
      ]
    );
  }

  #[test]
  fn a_mirror_key_two_master_tracks_share_is_added_once() {
    let master = vec![
      track("m1", "Creep", "Radiohead", 238_000),
      track("m2", "Creep", "Radiohead", 238_000),
    ];
    let out = plan(&master, &keys(&[]), &cache(&[("m1", "x1"), ("m2", "x1")]));
    assert_eq!(out.to_add, vec![("m1".to_string(), "x1".to_string())]);
    assert!(out.to_remove.is_empty());
    assert!(out.stale.is_empty());
  }

  #[test]
  fn a_mirror_track_two_master_tracks_share_survives_one_removal() {
    let master = vec![track("m2", "Creep", "Radiohead", 238_000)];
    let out = plan(
      &master,
      &keys(&["x1"]),
      &cache(&[("m1", "x1"), ("m2", "x1")]),
    );
    assert_eq!(out.stale, keys(&["m1"]));
    assert!(out.to_remove.is_empty());
    assert!(out.to_add.is_empty());

    let out = plan(&[], &keys(&["x1"]), &cache(&[("m1", "x1"), ("m2", "x1")]));
    assert_eq!(out.stale, keys(&["m1", "m2"]));
    assert_eq!(out.to_remove, keys(&["x1"]));
  }

  #[test]
  fn a_mirror_key_listed_twice_is_removed_once() {
    let out = plan(&[], &keys(&["x1", "x1"]), &cache(&[("m1", "x1")]));
    assert_eq!(out.stale, keys(&["m1"]));
    assert_eq!(out.to_remove, keys(&["x1"]));

    let master = vec![track("m1", "Creep", "Radiohead", 238_000)];
    let out = plan(&master, &keys(&["x1", "x1"]), &cache(&[("m1", "x1")]));
    assert_eq!(out, SyncPlan::default());
  }

  #[test]
  fn an_equal_isrc_wins_over_an_earlier_title_match() {
    let target = with_isrc(track("m1", "Creep", "Radiohead", 238_000), "GBAAA0000001");
    let candidates = vec![
      track("x1", "Creep", "Radiohead", 238_000),
      with_isrc(
        track("x2", "Creep (Acoustic)", "Radiohead", 240_000),
        "GBAAA0000001",
      ),
    ];
    assert_eq!(pick_candidate(&target, &candidates), Some(1));
  }

  #[test]
  fn the_first_of_two_equal_isrc_candidates_wins() {
    let target = with_isrc(track("m1", "Creep", "Radiohead", 238_000), "GBAAA0000001");
    let candidates = vec![
      track("x0", "Creep", "Radiohead", 238_000),
      with_isrc(
        track("x1", "Creep (Single)", "Radiohead", 238_000),
        "GBAAA0000001",
      ),
      with_isrc(track("x2", "Creep", "Radiohead", 238_000), "GBAAA0000001"),
    ];
    assert_eq!(pick_candidate(&target, &candidates), Some(1));
  }

  #[test]
  fn an_isrc_with_dashes_spaces_and_lowercase_matches_its_canonical_form() {
    assert_eq!(normalize_isrc(" gb-aaa-00-00001 "), "GBAAA0000001");
    let target = with_isrc(
      track("m1", "Creep", "Radiohead", 238_000),
      "gb-aaa 00-00001",
    );
    let candidates = vec![with_isrc(
      track("x1", "Other", "Nobody", 10_000),
      "GBAAA0000001",
    )];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));
  }

  #[test]
  fn an_empty_isrc_is_treated_as_absent() {
    let target = with_isrc(track("m1", "Creep", "Radiohead", 238_000), "  ");

    let candidates = vec![with_isrc(
      track("x1", "Karma Police", "Radiohead", 260_000),
      "",
    )];
    assert_eq!(pick_candidate(&target, &candidates), None);

    let candidates = vec![with_isrc(track("x1", "Creep", "Radiohead", 238_000), "")];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));
  }

  #[test]
  fn a_differing_isrc_still_allows_a_title_and_artist_match() {
    let target = with_isrc(track("m1", "Creep", "Radiohead", 238_000), "GBAAA0000001");
    let candidates = vec![with_isrc(
      track("x1", "Creep", "Radiohead", 238_000),
      "USZZZ9999999",
    )];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));
  }

  #[test]
  fn a_title_and_artist_match_inside_the_duration_window_is_a_hit() {
    let target = track("m1", "Creep", "Radiohead", 238_000);
    let candidates = vec![
      track("x1", "Creep", "Coldplay", 238_000),
      track("x2", "Creep", "Radiohead", 239_900),
    ];
    assert_eq!(pick_candidate(&target, &candidates), Some(1));
    assert_eq!(pick_candidate(&target, &[]), None);
  }

  #[test]
  fn a_live_version_with_a_longer_duration_does_not_match() {
    let target = track("m1", "Creep", "Radiohead", 238_000);
    assert_eq!(
      pick_candidate(&target, &[track("x1", "Creep", "Radiohead", 258_000)]),
      None
    );

    let mut edge = track("x2", "Creep", "Radiohead", 240_000);
    assert_eq!(pick_candidate(&target, &[edge.clone()]), Some(0));
    edge.duration_ms = Some(240_001);
    assert_eq!(pick_candidate(&target, &[edge]), None);
  }

  #[test]
  fn recording_suffixes_do_not_match_the_studio_recording() {
    let studio = track("studio", "Creep", "Radiohead", 238_000);
    for title in [
      "Creep - Live",
      "Creep (Live)",
      "Creep (LIVE at Wembley)",
      "Creep (2024 Live Version)",
      "Creep - Acoustic",
      "Creep [Acoustic] - Radio Edit",
      "Creep - Wembley Acoustic Version",
      "Creep (Demo)",
      "Creep (Instrumental)",
      "Creep (Remix)",
      "Creep - Extended Mix",
      "Creep - RADIO MIX",
    ] {
      let version = track("master", title, "Radiohead", 238_000);
      assert_eq!(
        pick_candidate(&version, std::slice::from_ref(&studio)),
        None,
        "{title}"
      );
    }
    let live = track("master", "Creep - Live", "Radiohead", 238_000);
    let same = track("mirror", "Creep (Live)", "Radiohead", 238_000);
    assert_eq!(pick_candidate(&live, &[studio, same]), Some(1));
  }

  #[test]
  fn other_title_suffixes_match_the_plain_catalog_title_within_the_duration_window() {
    let studio = track("studio", "Creep", "Radiohead", 238_000);
    let longer = track("longer", "Creep", "Radiohead", 241_000);
    for title in [
      "Creep - Mono",
      "Creep - Single Version",
      "Creep - 2009 Digital Remaster",
      "Creep (Bonus Track)",
      "Creep (Piano Version)",
      "Creep (Livewire)",
      "Creep - Mixtape Edition",
    ] {
      let version = track("master", title, "Radiohead", 238_000);
      assert_eq!(strip_title_suffix(title), "Creep", "{title}");
      assert_eq!(
        pick_candidate(&version, &[longer.clone(), studio.clone()]),
        Some(1),
        "{title}"
      );
    }
  }

  #[test]
  fn canonically_equivalent_titles_and_artists_match_across_catalogues() {
    let target = track("master", "Cafe\u{301}", "Beyonce\u{301}", 180_000);
    let same = track("mirror", "Café", "Beyoncé", 180_000);

    assert_eq!(pick_candidate(&target, &[same]), Some(0));
  }

  #[test]
  fn a_missing_duration_on_either_side_does_not_block_a_match() {
    let target = track("m1", "Creep", "Radiohead", 238_000);
    let candidate = without_duration(track("x1", "Creep", "Radiohead", 0));
    assert_eq!(pick_candidate(&target, &[candidate]), Some(0));

    let blind = without_duration(track("m1", "Creep", "Radiohead", 0));
    let live = track("x1", "Creep", "Radiohead", 258_000);
    assert_eq!(pick_candidate(&blind, &[live]), Some(0));
  }

  #[test]
  fn punctuation_casing_and_unicode_do_not_block_a_match() {
    let target = track("m1", "Don\u{2019}t Stop Me Now!", "Queen", 210_000);
    let candidates = vec![track("x1", "  don't stop me NOW  ", "queen", 210_500)];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));

    let target = track("m2", "J\u{f3}ga", "Bj\u{f6}rk", 305_000);
    let candidates = vec![track("x2", "J\u{d3}GA", "BJ\u{d6}RK", 305_000)];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));
  }

  #[test]
  fn a_feat_suffix_only_the_master_carries_is_forgiven_within_the_duration_window() {
    let target = track("m1", "Nice For What (feat. Big Freedia)", "Drake", 210_000);
    let candidates = vec![track("x1", "Nice For What", "Drake", 210_000)];
    assert_eq!(pick_candidate(&target, &candidates), Some(0));

    let other_edition = vec![track("x1", "Nice For What", "Drake", 240_000)];
    assert_eq!(pick_candidate(&target, &other_edition), None);

    assert_eq!(strip_title_suffix("No Sleep (feat. Bonn)"), "No Sleep");
    assert_eq!(strip_title_suffix("Tsunami - Radio Edit"), "Tsunami");
    assert_eq!(
      strip_title_suffix("Creep - 2011 Remastered Version"),
      "Creep"
    );
    assert_eq!(
      strip_title_suffix("Sooraj Dooba Hain (From \"Roy\") [Remastered]"),
      "Sooraj Dooba Hain"
    );
    assert_eq!(strip_title_suffix("(Untitled)"), "(Untitled)");
  }

  #[test]
  fn a_with_collaborator_suffix_matches_the_plain_catalog_title_without_an_isrc() {
    let studio = track("studio", "I Don't Care", "Ed Sheeran", 219_000);
    for title in [
      "I Don't Care (with Justin Bieber)",
      "I Don't Care [WiTh Justin Bieber]",
    ] {
      let master = track("master", title, "Ed Sheeran", 219_000);
      assert_eq!(
        pick_candidate(&master, std::slice::from_ref(&studio)),
        Some(0),
        "{title}"
      );
    }
  }

  #[test]
  fn a_collaborator_named_live_or_acoustic_is_stripped_like_any_credit() {
    for title in [
      "Creep (with Live)",
      "Creep (feat. Acoustic Guitar)",
      "Creep [with Acoustic Ensemble]",
    ] {
      assert_eq!(strip_title_suffix(title), "Creep", "{title}");
    }
    for title in [
      "Creep (Live)",
      "Creep (Acoustic)",
      "Creep (2024 Live Version)",
    ] {
      assert_eq!(strip_title_suffix(title), title, "{title}");
    }
  }

  #[test]
  fn a_withered_mix_suffix_stays_in_the_title() {
    let title = "I Don't Care (Withered Mix)";
    assert_eq!(strip_title_suffix(title), title);
  }

  #[test]
  fn the_closest_length_wins_among_the_same_titles() {
    let target = track("m1", "Creep", "Radiohead", 238_000);
    let candidates = [
      without_duration(track("x0", "Creep", "Radiohead", 0)),
      track("x1", "Creep", "Radiohead", 239_900),
      track("x2", "Creep", "Radiohead", 238_400),
      track("x3", "Creep (Remastered)", "Radiohead", 238_000),
    ];
    assert_eq!(pick_candidate(&target, &candidates), Some(2));
  }

  #[test]
  fn a_suffix_that_only_the_catalog_carries_is_forgiven_when_the_lengths_are_known() {
    let target = track("m1", "Christmas Eve", "Kelly Clarkson", 180_000);
    let bonus = track(
      "x1",
      "Christmas Eve (Bonus Track)",
      "Kelly Clarkson",
      181_000,
    );
    assert_eq!(
      pick_candidate(&target, std::slice::from_ref(&bonus)),
      Some(0)
    );
    assert_eq!(pick_candidate(&target, &[without_duration(bonus)]), None);
  }

  #[test]
  fn the_edition_with_the_same_kind_of_credit_wins() {
    let target = track("m1", "Dracula (with JENNIE)", "Tame Impala", 209_000);
    let candidates = [
      track("x1", "Dracula", "Tame Impala", 209_000),
      track("x2", "Dracula (feat. JENNIE)", "Tame Impala", 210_000),
    ];
    assert_eq!(pick_candidate(&target, &candidates), Some(1));
  }

  #[test]
  fn a_new_recording_of_the_artist_does_not_match_the_old_one() {
    let old = track("x1", "Love Story", "Taylor Swift", 235_000);
    let new = track(
      "x2",
      "Love Story (Taylor's Version)",
      "Taylor Swift",
      235_000,
    );
    assert_eq!(pick_candidate(&old, std::slice::from_ref(&new)), None);
    assert_eq!(pick_candidate(&new, std::slice::from_ref(&old)), None);
    for title in [
      "Creep (Karaoke Version)",
      "Creep (Acappella Version)",
      "Creep (Reprise)",
      "Creep - Sped Up",
      "Love Story (Taylor's Version - From The Vault)",
    ] {
      assert_eq!(strip_title_suffix(title), title);
    }
  }

  #[test]
  fn a_numbered_part_is_a_different_recording() {
    for (one, two) in [
      ("Song (Part 1)", "Song (Part 2)"),
      ("Song - Pt. 1", "Song (Pt. 2)"),
      ("Song [Parts I-III]", "Song"),
    ] {
      let one = track("m1", one, "Ann", 180_000);
      let two = track("x1", two, "Ann", 181_000);
      assert_eq!(pick_candidate(&one, std::slice::from_ref(&two)), None);
      assert_eq!(pick_candidate(&two, std::slice::from_ref(&one)), None);
    }
  }

  #[test]
  fn a_film_with_a_part_number_is_dropped_like_any_film() {
    let plain = track("x1", "Song", "Ann", 180_000);
    for title in [
      "Song (From \"Film Part - 01\")",
      "Song - From The Film: Sequel, Pt. 2",
    ] {
      assert_eq!(strip_title_suffix(title), "Song");
      let master = track("m1", title, "Ann", 180_000);
      let found = pick_candidate(&master, std::slice::from_ref(&plain));
      assert_eq!(found, Some(0), "{title}");
    }
  }

  #[test]
  fn a_part_number_can_have_two_spellings() {
    let master = track("m1", "Song (Pt. 2)", "Ann", 180_000);
    let candidates = [
      track("x1", "Song (Part 1)", "Ann", 180_000),
      track("x2", "Song, Part 2", "Ann", 181_000),
    ];
    assert_eq!(pick_candidate(&master, &candidates), Some(1));
    assert_eq!(pick_held(&master, &candidates, 2_000), Some(1));
  }

  #[test]
  fn a_credit_can_stand_on_either_side_of_a_named_part() {
    let master = track("m1", "Song (feat. Bob) - Part 1 - Home", "Ann", 180_000);
    let rows = [
      track("x1", "Song (Part 2 - Away) (feat. Bob)", "Ann", 180_000),
      track("x2", "Song (Part 1 - Home) (feat. Bob)", "Ann", 180_000),
    ];
    assert_eq!(pick_candidate(&master, &rows), Some(1));
    assert_eq!(pick_held(&master, &rows, 2_000), Some(1));
  }

  #[test]
  fn a_held_row_can_have_other_credits_but_no_other_label() {
    let held = |wanted: &str, title: &str| {
      let row = track("x1", title, "Ann", 181_000);
      pick_held(&track("m1", wanted, "Ann", 180_000), &[row], 2_000).is_some()
    };
    assert!(held("Song [3m25]", "Song (From The Film Music)"));
    assert!(held(
      "Song (feat. Bob)",
      "Song [From Film: Score] (feat. Cid)"
    ));
    assert!(!held("Song", "Song (Spanish Version)"));
    assert!(!held("Song", "Song (From The Live Session)"));
    assert!(!held("Song", "Song (Remix) (feat. Bob)"));
  }

  fn by(artists: &[&str]) -> SyncTrack {
    let mut song = track("m1", "Song", artists[0], 180_000);
    song.other_artists = keys(&artists[1..]);
    song
  }

  fn is_same(left: &[&str], right: &[&str]) -> bool {
    let one_way = pick_candidate(&by(left), &[by(right)]).is_some();
    assert_eq!(pick_candidate(&by(right), &[by(left)]).is_some(), one_way);
    one_way
  }

  #[test]
  fn a_song_can_name_its_artists_in_another_order() {
    assert!(is_same(
      &["Alan Walker", "Ava Max"],
      &["Ava Max", "Alan Walker"]
    ));
    assert!(is_same(&["Ann", "Bob"], &["Bob"]));
    assert!(is_same(&["K.K.", "Bob"], &["Bob", "KK"]));
    assert!(is_same(&["Vishal-Shekhar"], &["Bob", "Vishal & Shekhar"]));
    assert!(!is_same(&["Ann", "Bob"], &["Cy", "Dan"]));
  }

  #[test]
  fn a_guest_or_a_composer_that_both_songs_share_is_not_enough() {
    assert!(!is_same(
      &["Vienna Orchestra", "Beethoven"],
      &["Berlin Orchestra", "Beethoven"]
    ));
  }

  #[test]
  fn one_name_field_can_hold_every_artist() {
    for joined in [
      "Ann, Bob feat. Cy",
      "Bob & Ann ft Cy",
      "Ann | Bob | Cy",
      "Ann/Bob/Cy",
      "Ann x Bob vs. Cy",
      "Ann \u{39b} Bob /\\ Cy",
    ] {
      assert!(is_same(&[joined], &["Ann", "Bob", "Cy"]), "{joined}");
      assert!(is_same(&[joined], &["Cy & Ann, Bob"]), "{joined}");
      assert!(!is_same(&[joined], &["Ann", "Bob"]), "{joined}");
    }
  }

  #[test]
  fn a_part_of_a_band_name_is_not_the_band() {
    for (band, part) in [
      ("Simon & Garfunkel", "Garfunkel"),
      ("Earth, Wind & Fire", "Fire"),
      ("AC/DC", "DC"),
      ("Lil Nas X", "Lil Nas"),
      ("X Ambassadors", "Ambassadors"),
      ("The Queen Tribute Band", "Queen"),
    ] {
      assert!(is_same(&[band], &[band]), "{band}");
      assert!(is_same(&[band, "Bob"], &["Bob", band]), "{band}");
      assert!(!is_same(&[band], &[part]), "{band}");
      assert!(!is_same(&[band, "Bob"], &[part]), "{band}");
    }
  }

  #[test]
  fn a_band_is_not_the_larger_band_that_holds_its_names() {
    assert!(!is_same(
      &["Crosby, Stills & Nash"],
      &["Crosby, Stills, Nash & Young"]
    ));
    assert!(!is_same(&["Wind & Fire"], &["Bob", "Earth, Wind & Fire"]));
  }

  #[test]
  fn the_same_first_artist_wins_over_a_shared_one() {
    let mut remaster = by(&["Ann"]);
    remaster.title = "Song (Remastered)".to_string();
    let candidates = [by(&["Bob", "Ann"]), remaster];
    assert_eq!(pick_candidate(&by(&["Ann", "Bob"]), &candidates), Some(1));
  }

  #[test]
  fn a_credit_before_a_remix_label_is_dropped() {
    let master = track("m1", "Kygo Jo (feat. Lyng) - Kygo Remix", "Kygo", 153_000);
    let remix = track("x1", "Kygo Jo (Kygo Remix) (feat. Lyng)", "Kygo", 154_000);
    let original = track("x2", "Kygo Jo (feat. Lyng)", "Kygo", 153_000);
    assert_eq!(pick_candidate(&master, &[original, remix]), Some(1));
    assert_eq!(
      strip_title_suffix("Song (feat. Ann) (Bob Remix) [Remastered]"),
      "Song (Bob Remix)"
    );
    assert_eq!(
      strip_title_suffix("Song (Mono) - Bob Remix"),
      "Song (Mono) - Bob Remix"
    );
  }

  #[test]
  fn a_title_can_start_with_the_surname_of_its_artist() {
    let plain = track("m1", "Experience", "Ludovico Einaudi", 315_000);
    let named = track("x1", "Einaudi: Experience", "Ludovico Einaudi", 315_000);
    let other = track("x2", "Remix: Experience", "Ludovico Einaudi", 315_000);
    assert_eq!(pick_candidate(&plain, &[other, named.clone()]), Some(1));
    assert_eq!(pick_candidate(&named, &[plain]), Some(0));
  }

  #[test]
  fn a_held_row_can_keep_the_surname_of_the_master_title() {
    let title = "Einaudi: Experience (Remastered)";
    let master = track("m1", title, "Ludovico Einaudi", 315_000);
    let held = track("x1", "Einaudi: Experience", "Ludovico Einaudi", 315_000);
    assert_eq!(pick_held(&master, &[held], 2_000), Some(0));
  }

  #[test]
  fn an_and_sign_reads_as_the_word() {
    let target = track(
      "m1",
      "Rock & Roll",
      "Joan Jett and the Blackhearts",
      175_000,
    );
    let same = track(
      "x1",
      "Rock and Roll",
      "Joan Jett & the Blackhearts",
      176_000,
    );
    assert_eq!(pick_candidate(&target, &[same]), Some(0));
    assert_eq!(normalize_text("&Me + You"), "and me and you");
  }

  #[test]
  fn a_youtube_music_length_can_differ_more() {
    let target = track("m1", "Highway to Hell", "AC/DC", 206_000);
    let found = [track("x1", "Highway to Hell", "AC/DC", 209_000)];
    let pick = |source| pick_candidate_within(&target, &found, duration_tolerance_ms(source));
    assert_eq!(pick(Source::YouTubeMusic), Some(0));
    assert_eq!(pick(Source::Qobuz), None);
  }

  #[test]
  fn a_blank_title_never_matches() {
    let target = track("m1", "  ", "", 238_000);
    let candidates = vec![track("x1", "", "", 238_000)];
    assert_eq!(pick_candidate(&target, &candidates), None);
  }

  #[test]
  fn normalize_text_lowercases_and_collapses_every_gap() {
    assert_eq!(
      normalize_text("  ***Weird Fishes / Arpeggi***  "),
      "weird fishes arpeggi"
    );
    assert_eq!(normalize_text("!!!"), "");
  }

  #[test]
  fn link_name_filters_ignore_non_ascii_case() {
    let link = Link {
      id: "abcdef123456".to_string(),
      master: Endpoint {
        source: Source::Spotify,
        playlist_uri: "spotify:playlist:1".to_string(),
        name: "Été".to_string(),
      },
      mirrors: Vec::new(),
    };

    assert!(link.matches_filter(" été "));
    assert!(!link.matches_filter("ete"));
  }

  #[test]
  fn record_match_and_drop_stale_maintain_the_match_cache() {
    let mut mirror = mirror_of(Source::Qobuz, "qobuz:playlist:1");
    mirror.record_match("m1", "x1");
    mirror.record_match("m2", "x2");
    mirror.record_match("m1", "x9");
    assert_eq!(mirror.matches, cache(&[("m1", "x9"), ("m2", "x2")]));

    mirror.drop_stale(&keys(&["m2", "absent"]));
    assert_eq!(mirror.matches, cache(&[("m1", "x9")]));
  }

  #[test]
  fn finish_run_replaces_the_unmatched_list_and_stamps_the_run() {
    let mut mirror = mirror_of(Source::Subsonic, "subsonic:playlist:7");
    let missing = track("m1", "Creep", "Radiohead", 238_000);

    mirror.finish_run(
      vec![Unmatched::new(&missing, UnmatchReason::NoCandidate)],
      "2026-09-16T10:00:00Z".to_string(),
    );
    assert_eq!(mirror.unmatched.len(), 1);
    assert_eq!(mirror.unmatched[0].master_key, "m1");
    assert_eq!(mirror.unmatched[0].title, "Creep");
    assert_eq!(mirror.unmatched[0].reason, UnmatchReason::NoCandidate);

    mirror.finish_run(Vec::new(), "2026-09-17T10:00:00Z".to_string());
    assert!(mirror.unmatched.is_empty());
    assert_eq!(mirror.last_run.as_deref(), Some("2026-09-17T10:00:00Z"));
  }

  #[test]
  fn unmatched_count_sums_every_mirror() {
    let missing = track("m1", "Creep", "Radiohead", 238_000);

    let mut first = mirror_of(Source::Qobuz, "qobuz:playlist:1");
    first.finish_run(
      vec![Unmatched::new(&missing, UnmatchReason::NotSyncable)],
      "2026-09-16T10:00:00Z".to_string(),
    );

    let mut second = mirror_of(Source::Subsonic, "subsonic:playlist:7");
    second.finish_run(
      vec![
        Unmatched::new(&missing, UnmatchReason::NoCandidate),
        Unmatched::new(&missing, UnmatchReason::SearchFailed("429".to_string())),
      ],
      "2026-09-16T10:00:00Z".to_string(),
    );

    let link = Link {
      id: "abc".to_string(),
      master: Endpoint {
        source: Source::Spotify,
        playlist_uri: "spotify:playlist:1".to_string(),
        name: "Mine".to_string(),
      },
      mirrors: vec![first, second],
    };
    assert_eq!(link.unmatched_count(), 3);
  }

  #[test]
  fn a_link_report_folds_its_mirrors_and_a_failure_outranks_a_skip() {
    let mut report = LinkReport::new("abc123", "Road Trip");
    assert_eq!(report.id, "abc123");
    assert_eq!(report.outcome, LinkOutcome::Ran);

    report.absorb(MirrorRun {
      added: 2,
      removed: 1,
      unmatched: 3,
      outcome: LinkOutcome::Ran,
    });
    report.absorb(MirrorRun {
      added: 1,
      removed: 0,
      unmatched: 1,
      outcome: LinkOutcome::Skipped("Qobuz is not logged in".into()),
    });
    assert_eq!(report.added, 3);
    assert_eq!(report.removed, 1);
    assert_eq!(report.unmatched, 4);
    assert_eq!(
      report.outcome,
      LinkOutcome::Skipped("Qobuz is not logged in".into())
    );

    report.note(LinkOutcome::Skipped("a later skip".into()));
    assert_eq!(
      report.outcome,
      LinkOutcome::Skipped("Qobuz is not logged in".into())
    );

    report.note(LinkOutcome::Failed("429 rate limited".into()));
    report.note(LinkOutcome::Skipped("too late".into()));
    assert_eq!(
      report.outcome,
      LinkOutcome::Failed("429 rate limited".into())
    );
  }

  #[test]
  fn a_report_line_names_the_counts_a_skip_or_a_failure() {
    let mut ran = LinkReport::new("abc123", "Road Trip");
    ran.absorb(MirrorRun {
      added: 3,
      removed: 1,
      unmatched: 2,
      outcome: LinkOutcome::Ran,
    });
    assert_eq!(ran.line(), "Road Trip: 3 added, 1 removed, 2 unmatched");

    let mut skipped = LinkReport::new("def456", "Focus");
    skipped.note(LinkOutcome::Skipped("Spotify is not connected".into()));
    assert_eq!(skipped.line(), "Focus: skipped (Spotify is not connected)");

    let mut failed = LinkReport::new("ghi789", "Gym");
    failed.note(LinkOutcome::Failed("429 rate limited".into()));
    assert_eq!(failed.line(), "Gym: failed (429 rate limited)");
  }

  #[test]
  fn the_summary_totals_every_link_and_a_run_error_wins() {
    let empty = SyncReport::default();
    assert_eq!(empty.summary(), "Playlist sync: no links");
    assert!(!empty.failed());

    let mut first = LinkReport::new("abc123", "Road Trip");
    first.absorb(MirrorRun {
      added: 3,
      removed: 1,
      unmatched: 2,
      outcome: LinkOutcome::Ran,
    });
    let mut second = LinkReport::new("def456", "Focus");
    second.note(LinkOutcome::Skipped("Qobuz is not logged in".into()));

    let mut report = SyncReport {
      links: vec![first, second],
      error: None,
      dry_run: false,
    };
    assert_eq!(report.added(), 3);
    assert_eq!(report.removed(), 1);
    assert_eq!(report.unmatched(), 2);
    assert_eq!(
      report.summary(),
      "Playlist sync: 3 added, 1 removed, 2 unmatched"
    );
    assert!(!report.failed());
    assert_eq!(
      report.printable(),
      [
        "Playlist sync: 3 added, 1 removed, 2 unmatched",
        "Road Trip: 3 added, 1 removed, 2 unmatched",
        "Focus: skipped (Qobuz is not logged in)",
      ]
      .join("\n")
    );

    report.dry_run = true;
    assert_eq!(
      report.summary(),
      "Playlist sync (dry run): 3 added, 1 removed, 2 unmatched"
    );

    report.links[1].note(LinkOutcome::Failed("the write was refused".into()));
    assert!(report.failed());

    report.error = Some("429 rate limited".to_string());
    assert_eq!(report.summary(), "Playlist sync failed: 429 rate limited");
    assert!(report.failed());
  }

  #[test]
  fn a_link_filter_matches_the_id_exactly_and_the_name_case_insensitively() {
    let link = Link {
      id: "abc123".to_string(),
      master: Endpoint {
        source: Source::Spotify,
        playlist_uri: "spotify:playlist:1".to_string(),
        name: " Road Trip ".to_string(),
      },
      mirrors: Vec::new(),
    };

    assert!(link.matches_filter("abc123"));
    assert!(link.matches_filter("  abc123  "));
    assert!(link.matches_filter("road trip"));
    assert!(link.matches_filter(" ROAD TRIP "));
    assert!(!link.matches_filter("ABC123"));
    assert!(!link.matches_filter("Road"));
    assert!(!link.matches_filter(""));
  }
}
