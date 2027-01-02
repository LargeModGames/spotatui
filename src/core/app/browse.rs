use super::*;

/// One tile of the "Browse all" page: a genre, a mood or another page of shelves.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct BrowseCategory {
  /// `spotify:page:<id>` or `ytmusic:page:<id>`.
  pub uri: String,
  pub title: String,
  /// The tile color as `#rrggbb`.
  pub color: Option<String>,
  pub image_url: Option<String>,
}

/// One card of a browse page: a playlist, an album, or a page below this one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct BrowseItem {
  /// `spotify:playlist:<id>`, `spotify:album:<id>` or `spotify:page:<id>`, or the same with `ytmusic:`.
  pub uri: String,
  pub name: String,
  /// A playlist's description or an album's artists.
  pub subtitle: Option<String>,
  pub image_url: Option<String>,
}

/// One titled row of a browse page.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct BrowseShelf {
  pub title: String,
  pub items: Vec<BrowseItem>,
}

/// An opened browse page.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub struct BrowsePage {
  /// `spotify:page:<id>` or `ytmusic:page:<id>`.
  pub uri: String,
  pub title: String,
  /// The page color as `#rrggbb`.
  pub color: Option<String>,
  pub shelves: Vec<BrowseShelf>,
}

/// What a frontend shows for Browse; compared on every display pass, so every writer is caught.
#[derive(Clone, Default, PartialEq)]
pub struct BrowseView {
  /// False without a Spotify session.
  pub available: bool,
  pub categories_loading: bool,
  /// `None` until the first fetch lands.
  pub categories: Option<Arc<Vec<BrowseCategory>>>,
  /// The page a fetch runs for.
  pub page_loading: Option<String>,
  /// The page whose last fetch failed.
  pub page_failed: Option<String>,
  /// The page of the last fetch that landed.
  pub page: Option<Arc<BrowsePage>>,
}

impl App {
  /// Fetch the "Browse all" tiles once; a running fetch or loaded tiles stop it.
  pub(crate) fn fetch_browse_categories(&mut self) {
    if !self.browse_categories_loading && self.browse_categories.is_none() {
      self.browse_categories_loading = true;
      self.dispatch(IoEvent::GetBrowseCategories);
    }
  }

  /// End a fetch, or a dropped one; `None` keeps the tiles already shown.
  pub(crate) fn end_browse_categories_fetch(&mut self, categories: Option<Vec<BrowseCategory>>) {
    self.browse_categories_loading = false;
    if let Some(categories) = categories {
      if self.browse_categories.as_deref() != Some(&categories) {
        self.browse_categories = Some(Arc::new(categories));
      }
    }
  }

  #[cfg_attr(not(feature = "youtube-music"), allow(dead_code))]
  pub(crate) fn browse_category(&self, uri: &str) -> Option<&BrowseCategory> {
    self
      .browse_categories
      .as_deref()?
      .iter()
      .find(|category| category.uri == uri)
  }

  /// Fetch one page; a second call for the uri that already loads does nothing.
  pub(crate) fn open_browse_page(&mut self, uri: String) {
    if self.browse_page_loading.as_deref() != Some(uri.as_str()) {
      self.browse_page_generation += 1;
      self.browse_page_loading = Some(uri.clone());
      self.browse_page_failed = None;
      self.dispatch(IoEvent::GetBrowsePage(uri, self.browse_page_generation));
    }
  }

  /// Whether no later open replaced the open of `generation`.
  pub(crate) fn browse_page_is_current(&self, generation: u64) -> bool {
    self.browse_page_generation == generation
  }

  /// End the fetch of one open; false for an open that a later one replaced, whose answer is dropped.
  pub(crate) fn end_browse_page_fetch(
    &mut self,
    generation: u64,
    page: Option<BrowsePage>,
  ) -> bool {
    if !self.browse_page_is_current(generation) {
      return false;
    }
    let uri = self.browse_page_loading.take();
    match page {
      Some(page) => {
        if self.browse_page.as_deref() != Some(&page) {
          self.browse_page = Some(Arc::new(page));
        }
      }
      None => self.browse_page_failed = uri,
    }
    true
  }

  /// Bump Browse when anything its view reads changed.
  pub(super) fn note_browse_changes(&mut self) {
    let view = &self.browse_view;
    if view.available == self.catalog_available()
      && view.categories_loading == self.browse_categories_loading
      && view.categories == self.browse_categories
      && view.page_loading == self.browse_page_loading
      && view.page_failed == self.browse_page_failed
      && view.page == self.browse_page
    {
      return;
    }
    self.browse_view = BrowseView {
      available: self.catalog_available(),
      categories_loading: self.browse_categories_loading,
      categories: self.browse_categories.clone(),
      page_loading: self.browse_page_loading.clone(),
      page_failed: self.browse_page_failed.clone(),
      page: self.browse_page.clone(),
    };
    self.display_revisions.bump(DisplayDomain::Browse);
  }

  /// The Browse view the Browse revision counted.
  #[cfg(any(test, feature = "gui"))]
  pub(crate) fn browse_view(&self) -> &BrowseView {
    &self.browse_view
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::mpsc::{channel, Receiver};

  fn app_with_events() -> (App, Receiver<IoEvent>) {
    let (tx, rx) = channel();
    (App::new(tx, UserConfig::new(), Some(SystemTime::now())), rx)
  }

  fn categories() -> Vec<BrowseCategory> {
    vec![BrowseCategory {
      uri: "spotify:page:music".to_string(),
      title: "Music".to_string(),
      color: Some("#dc148c".to_string()),
      image_url: None,
    }]
  }

  fn page(uri: &str) -> BrowsePage {
    BrowsePage {
      uri: uri.to_string(),
      title: "Music".to_string(),
      color: None,
      shelves: Vec::new(),
    }
  }

  fn fetches(rx: &Receiver<IoEvent>) -> usize {
    rx.try_iter()
      .filter(|event| {
        matches!(
          event,
          IoEvent::GetBrowseCategories | IoEvent::GetBrowsePage(..)
        )
      })
      .count()
  }

  /// Opens `uri` and returns the count of that open.
  fn open(app: &mut App, uri: &str) -> u64 {
    app.open_browse_page(uri.to_string());
    app.browse_page_generation
  }

  #[test]
  fn the_categories_are_fetched_once_and_not_again_after_they_landed() {
    let (mut app, rx) = app_with_events();

    app.fetch_browse_categories();
    app.fetch_browse_categories();
    assert_eq!(fetches(&rx), 1);

    app.end_browse_categories_fetch(Some(categories()));
    app.fetch_browse_categories();
    assert_eq!(fetches(&rx), 0);
    assert_eq!(app.browse_categories.as_deref(), Some(&categories()));
  }

  #[test]
  fn a_failed_categories_fetch_keeps_the_tiles_and_can_be_asked_again() {
    let (mut app, rx) = app_with_events();
    app.fetch_browse_categories();

    app.end_browse_categories_fetch(None);
    assert!(!app.browse_categories_loading);
    app.fetch_browse_categories();
    assert_eq!(fetches(&rx), 2);

    app.end_browse_categories_fetch(Some(categories()));
    app.end_browse_categories_fetch(None);
    assert_eq!(app.browse_categories.as_deref(), Some(&categories()));
  }

  #[test]
  fn opening_the_page_that_already_loads_does_not_fetch_it_twice() {
    let (mut app, rx) = app_with_events();

    let generation = open(&mut app, "spotify:page:a");
    assert_eq!(open(&mut app, "spotify:page:a"), generation);

    assert!(matches!(
      rx.try_recv(),
      Ok(IoEvent::GetBrowsePage(uri, sent)) if uri == "spotify:page:a" && sent == generation
    ));
    assert_eq!(fetches(&rx), 0);
  }

  #[test]
  fn a_page_answer_for_a_uri_that_no_longer_loads_is_dropped() {
    let (mut app, rx) = app_with_events();
    let a = open(&mut app, "spotify:page:a");
    let b = open(&mut app, "spotify:page:b");
    assert_eq!(fetches(&rx), 2);

    app.end_browse_page_fetch(a, Some(page("spotify:page:a")));
    assert_eq!(app.browse_page, None);
    assert_eq!(app.browse_page_loading.as_deref(), Some("spotify:page:b"));

    app.end_browse_page_fetch(b, Some(page("spotify:page:b")));
    assert_eq!(app.browse_page.as_deref(), Some(&page("spotify:page:b")));
    assert_eq!(app.browse_page_loading, None);
  }

  #[test]
  fn the_first_answer_for_a_page_opened_again_is_dropped() {
    let (mut app, rx) = app_with_events();
    let first = open(&mut app, "spotify:page:a");
    open(&mut app, "spotify:page:b");
    let third = open(&mut app, "spotify:page:a");
    assert_eq!(fetches(&rx), 3);

    app.end_browse_page_fetch(first, None);
    assert_eq!(app.browse_page_loading.as_deref(), Some("spotify:page:a"));
    open(&mut app, "spotify:page:a");
    assert_eq!(fetches(&rx), 0);

    app.end_browse_page_fetch(third, Some(page("spotify:page:a")));
    assert_eq!(app.browse_page.as_deref(), Some(&page("spotify:page:a")));
    assert_eq!(app.browse_page_loading, None);
  }

  #[test]
  fn a_failed_page_fetch_keeps_the_page_already_shown_and_can_be_asked_again() {
    let (mut app, rx) = app_with_events();
    let a = open(&mut app, "spotify:page:a");
    app.end_browse_page_fetch(a, Some(page("spotify:page:a")));
    let b = open(&mut app, "spotify:page:b");

    app.end_browse_page_fetch(b, None);

    assert_eq!(app.browse_page.as_deref(), Some(&page("spotify:page:a")));
    assert_eq!(app.browse_page_loading, None);
    assert_eq!(app.browse_page_failed.as_deref(), Some("spotify:page:b"));
    open(&mut app, "spotify:page:b");
    assert_eq!(fetches(&rx), 3);
    assert_eq!(app.browse_page_failed, None);
  }

  #[test]
  fn published_shelves_share_data_and_equal_responses_stay_quiet() {
    let mut app = App::default();
    let shelves = crate::core::test_helpers::discover_shelves();
    app.end_discover_fetch(Some(shelves.clone()));
    app.end_browse_categories_fetch(Some(categories()));
    assert!(app.end_browse_page_fetch(0, Some(page("spotify:page:a"))));
    app.note_display_changes();
    let initial = app.display_revisions();
    app.end_discover_fetch(Some(shelves));
    app.end_browse_categories_fetch(Some(categories()));
    assert!(app.end_browse_page_fetch(0, Some(page("spotify:page:a"))));
    app.note_display_changes();
    for domain in [DisplayDomain::Discover, DisplayDomain::Browse] {
      assert_eq!(app.display_revisions().get(domain), initial.get(domain));
    }
    assert!(Arc::ptr_eq(
      app.discover_shelves.as_ref().unwrap(),
      app.discover_view.shelves.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
      app.browse_categories.as_ref().unwrap(),
      app.browse_view.categories.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
      app.browse_page.as_ref().unwrap(),
      app.browse_view.page.as_ref().unwrap()
    ));
    assert!(app.end_browse_page_fetch(0, Some(page("spotify:page:b"))));
    app.note_display_changes();
    assert_eq!(
      app.display_revisions().get(DisplayDomain::Browse),
      initial.get(DisplayDomain::Browse) + 1
    );
  }

  #[test]
  fn the_browse_revision_moves_only_when_its_view_changed() {
    let (mut app, _rx) = app_with_events();
    let revision = |app: &App| app.display_revisions().get(DisplayDomain::Browse);
    app.note_display_changes();
    let start = revision(&app);
    assert!(app.browse_view().available);

    app.note_display_changes();
    assert_eq!(revision(&app), start);

    app.fetch_browse_categories();
    app.note_display_changes();
    assert_eq!(revision(&app), start + 1);
    assert!(app.browse_view().categories_loading);

    app.end_browse_categories_fetch(Some(categories()));
    let generation = open(&mut app, "spotify:page:a");
    app.note_display_changes();
    assert_eq!(revision(&app), start + 2);
    assert_eq!(app.browse_view().categories.as_deref(), Some(&categories()));
    assert_eq!(
      app.browse_view().page_loading.as_deref(),
      Some("spotify:page:a")
    );

    app.end_browse_page_fetch(generation, Some(page("spotify:page:a")));
    app.note_display_changes();
    assert_eq!(revision(&app), start + 3);
    assert_eq!(
      app.browse_view().page.as_deref(),
      Some(&page("spotify:page:a"))
    );
    assert_eq!(app.browse_view().page_loading, None);
  }
}
