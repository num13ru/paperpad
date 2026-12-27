#[cfg(test)]
fn example_config() -> Config {
    toml::from_str(include_str!("../../examples/deck-pages.toml")).unwrap()
}

#[test]
fn navigation_precedence() {
    let mut nav = Navigation::new(Book::validate(example_config(), Path::new(".")).unwrap());
    let kitty = Some("net.kovidgoyal.kitty".to_string());
    let now = Instant::now();
    nav.observe(None, now, true, false);
    nav.observe(kitty.clone(), now, true, true);
    nav.observe(kitty.clone(), now, false, true);
    assert!(!nav.tick(now + Duration::from_secs(1)));
    assert_eq!(nav.current, "home");
    assert_eq!(nav.revision, 0);
    nav.navigate(None);
    assert_eq!(nav.current, "dev");
    nav.observe(None, now, false, true);
    assert!(!nav.tick(now + Duration::from_millis(149)));
    assert!(nav.tick(now + Duration::from_millis(150)));
    nav.navigate(Some("home"));
    nav.observe(kitty, now, false, true);
    assert!(!nav.tick(now + Duration::from_secs(2)));
    nav.navigate(None);
    nav.observe(None, now, true, false);
    assert_eq!(nav.current, "dev");
    assert!(nav.navigate(Some("home")));
}

#[test]
fn profile_selection_after_startup() {
    let now = Instant::now();
    let kitty = Some("net.kovidgoyal.kitty".to_string());
    let mut nav = Navigation::new(Book::validate(example_config(), Path::new(".")).unwrap());
    nav.observe(None, now, true, true);
    nav.observe(kitty.clone(), now, false, true);
    assert!(!nav.tick(now + Duration::from_millis(149)));
    assert!(nav.tick(now + Duration::from_millis(150)));
    assert_eq!(nav.current, "dev");
    nav.observe(None, now, true, false);
    nav.observe(None, now, true, true);
    assert_eq!(nav.current, "home");
}

#[test]
fn implicit_home_follows_initial_profile() {
    let mut config = example_config();
    config.default_page = None;
    let mut nav = Navigation::new(Book::validate(config, Path::new(".")).unwrap());
    let kitty = Some("net.kovidgoyal.kitty".to_string());
    nav.observe(kitty, Instant::now(), true, true);
    assert_eq!(nav.current, "dev");
}
use super::{Config, Page, PageConfig, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct Book {
    pages: BTreeMap<String, Arc<Page>>,
    profiles: BTreeMap<String, String>,
    home: String,
    explicit_home: bool,
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

#[derive(PartialEq, Eq)]
pub(super) struct TaskBinding {
    page: String,
    slot: u8,
    grid: (u16, u16),
    span: (u16, u16),
}
impl Book {
    pub fn single(page: Page) -> Self {
        Self {
            pages: [("home".into(), Arc::new(page))].into(),
            home: "home".into(),
            explicit_home: false,
            profiles: BTreeMap::new(),
        }
    }

    pub fn validate(config: Config, dir: &Path) -> Result<Self, String> {
        if config.version != 1 {
            return Err(format!("unsupported deck version {}", config.version));
        }
        let definitions = match (config.keys, config.pages) {
            (Some(_), Some(_)) => return Err("cannot mix keys and pages".into()),
            (None, Some(pages)) => pages,
            (keys, None) => vec![PageConfig {
                id: "home".into(),
                keys: keys.unwrap_or_default(),
            }],
        };
        let first = definitions.first().ok_or("pages cannot be empty")?;
        let explicit_home = config.default_page.is_some();
        let home = config.default_page.unwrap_or_else(|| first.id.clone());
        let mut pages = BTreeMap::new();
        let mut resources = BTreeMap::new();
        for definition in definitions {
            let id = definition.id.clone();
            if !valid(&id) || pages.contains_key(&id) {
                return Err(format!("invalid or duplicate page {id}"));
            }
            let page = definition
                .validate(dir, &config.grid, &mut resources)
                .map_err(|e| format!("page {id}: {e}"))?;
            pages.insert(id, Arc::new(page));
        }
        if !pages.contains_key(&home) {
            return Err(format!("unknown default_page {home}"));
        }
        for (page, layout) in &pages {
            for (slot, button) in &layout.buttons {
                if let Target::Page(id) = &button.target
                    && !pages.contains_key(id)
                {
                    return Err(format!("page {page} slot {slot}: unknown target {id}"));
                }
            }
        }
        let mut profiles = BTreeMap::new();
        for profile in config.profiles {
            if !valid(&profile.bundle_id)
                || !pages.contains_key(&profile.page)
                || profiles
                    .insert(profile.bundle_id.clone(), profile.page)
                    .is_some()
            {
                return Err(format!(
                    "invalid or duplicate profile {}",
                    profile.bundle_id
                ));
            }
        }
        Ok(Self {
            pages,
            profiles,
            home,
            explicit_home,
        })
    }

    fn targets(&self) -> impl Iterator<Item = &Target> {
        self.pages
            .values()
            .flat_map(|p| p.buttons.values().map(|b| &b.target))
    }

    pub fn subscription(&self) -> Subscription {
        let mut bundles: BTreeSet<_> = self.profiles.keys().cloned().collect();
        let mut audio = false;
        for target in self.targets() {
            match target {
                Target::App(id, _) => {
                    bundles.insert(id.clone());
                }
                Target::Mute | Target::Volume(_) => audio = true,
                _ => {}
            }
        }
        Subscription {
            volume: self.targets().any(|t| matches!(t, Target::Volume(_))),
            bundles,
            audio,
            foreground: !self.profiles.is_empty(),
        }
    }
    pub fn tasks(&self) -> BTreeSet<String> {
        self.targets()
            .filter_map(|t| {
                if let Target::Task(id) = t {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn task_bindings(&self, id: &str) -> Vec<TaskBinding> {
        let mut result = Vec::new();
        for (name, page) in &self.pages {
            for (slot, b) in &page.buttons {
                if matches!(&b.target,Target::Task(key) if key==id) {
                    result.push(TaskBinding {
                        page: name.clone(),
                        slot: *slot,
                        grid: (page.columns, page.rows),
                        span: page.span(*slot),
                    })
                }
            }
        }
        result
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Subscription {
    pub volume: bool,
    pub bundles: BTreeSet<String>,
    pub audio: bool,
    pub foreground: bool,
}

#[derive(Debug)]
pub(super) struct Navigation {
    pub book: Arc<Book>,
    pub revision: u64,
    pub subscription_epoch: u64,
    current: String,
    pinned: bool,
    received_snapshot: bool,
    focus: Option<String>,
    due: Option<Instant>,
}

impl Navigation {
    pub fn new(book: Book) -> Self {
        Self {
            current: book.home.clone(),
            book: Arc::new(book),
            pinned: false,
            received_snapshot: false,
            focus: None,
            due: None,
            revision: 0,
            subscription_epoch: 0,
        }
    }
    pub fn page(&self) -> Arc<Page> {
        self.book.pages[&self.current].clone()
    }
    pub fn summary(&self) -> String {
        if self.book.pages.len() == 1 && self.book.profiles.is_empty() {
            return String::new();
        }
        format!(
            "{} ({}) | ",
            self.current,
            if self.pinned { "manual" } else { "auto" }
        )
    }
    fn automatic(&self) -> String {
        self.focus
            .as_ref()
            .and_then(|id| self.book.profiles.get(id))
            .unwrap_or(&self.book.home)
            .clone()
    }
    pub fn navigate(&mut self, destination: Option<&str>) -> bool {
        let next = match destination {
            Some("") => self.book.home.clone(),
            Some(id) if self.book.pages.contains_key(id) => id.to_owned(),
            Some(_) => return false,
            None => self.automatic(),
        };
        self.pinned = destination.is_some();
        self.due = None;
        if self.current != next {
            self.current = next;
            self.revision += 1;
        }
        true
    }
    pub fn observe(&mut self, focus: Option<String>, now: Instant, initial: bool, online: bool) {
        if !online {
            self.focus = None;
            self.due = None;
            return;
        }
        if !self.received_snapshot {
            self.received_snapshot = true;
            if self.book.explicit_home {
                // Remember startup focus for Follow without overriding default_page.
                self.focus = focus;
                return;
            }
        }
        if self.focus != focus || initial {
            self.focus = focus;
            if !self.pinned {
                if initial {
                    self.navigate(None);
                } else {
                    self.due = Some(now + Duration::from_millis(150))
                }
            }
        }
    }
    pub fn tick(&mut self, now: Instant) -> bool {
        self.due.is_some_and(|due| now >= due) && self.navigate(None)
    }
    pub fn replace(&mut self, book: Arc<Book>) {
        let old = self.page();
        let previous = self.current.clone();
        if self.book.subscription() != book.subscription() {
            self.subscription_epoch += 1;
        }
        let recompute = self.book.profiles != book.profiles
            || self.book.home != book.home
            || !book.pages.contains_key(&self.current);
        self.book = book;
        self.pinned &= self.book.pages.contains_key(&self.current);
        if !self.pinned && recompute {
            self.current = self.automatic();
        }
        let new = self.page();
        if self.current != previous || !old.same_bindings(&new) {
            self.revision += 1
        }
    }
}

impl Page {
    fn same_bindings(&self, other: &Self) -> bool {
        self.columns == other.columns
            && self.spans == other.spans
            && self.rows == other.rows
            && self.buttons.len() == other.buttons.len()
            && self
                .buttons
                .iter()
                .all(|(id, b)| other.buttons.get(id).is_some_and(|n| n.target == b.target))
    }
}
