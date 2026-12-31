use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ratatui::layout::Rect;
use ratatui::widgets::TableState;

use crate::backend::WingetBackend;
use crate::config::Config;
use crate::models::{
    OpResult, Operation, Package, PackageDetail, PackagePin, PinFilter, SortDir, SortField,
    SourceFilter,
};
use crate::theme::Theme;

/// Stores UI layout regions for mouse hit-testing
#[derive(Debug, Default, Clone)]
pub struct LayoutRegions {
    pub tab_bar: Rect,
    pub search_bar: Rect,
    pub package_list: Rect,
    pub detail_panel: Rect,
    /// Y offset where the first data row starts in the package list (after header + border)
    pub list_content_y: u16,
    /// Tab click regions: (start_x, end_x, mode)
    pub tab_regions: Vec<(u16, u16, AppMode)>,
}

/// Which panel currently has keyboard focus
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusZone {
    PackageList,
    DetailPanel,
}

impl FocusZone {
    pub fn toggle(self) -> Self {
        match self {
            Self::PackageList => Self::DetailPanel,
            Self::DetailPanel => Self::PackageList,
        }
    }
}

/// Messages sent from background tasks back to the UI
#[derive(Debug)]
pub enum AppMessage {
    PackagesLoaded {
        generation: u64,
        packages: Vec<Package>,
    },
    DetailLoaded {
        generation: u64,
        detail: PackageDetail,
    },
    OperationComplete(OpResult),
    StatusUpdate(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppMode {
    Search,
    Installed,
    Upgrades,
}

impl AppMode {
    pub fn package_column_percentages(self) -> &'static [u16] {
        match self {
            Self::Search => &[19, 24, 12, 20, 12, 13],
            Self::Installed => &[16, 20, 10, 16, 9, 12, 8, 9],
            Self::Upgrades => &[16, 18, 10, 9, 14, 10, 13, 10],
        }
    }

    pub fn cycle(&self) -> Self {
        match self {
            Self::Search => Self::Installed,
            Self::Installed => Self::Upgrades,
            Self::Upgrades => Self::Search,
        }
    }

    pub fn cycle_back(&self) -> Self {
        match self {
            Self::Search => Self::Upgrades,
            Self::Installed => Self::Search,
            Self::Upgrades => Self::Installed,
        }
    }

    #[allow(dead_code)]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Search => "Search",
            Self::Installed => "Installed",
            Self::Upgrades => "Upgrades",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Search,
    /// Inline prompt for typing a specific version before installing
    VersionInput,
    /// In-memory filtering for Installed/Upgrades views using the existing list.
    LocalFilter,
}

/// Confirmation dialog state
#[derive(Debug, Clone)]
pub struct ConfirmDialog {
    pub message: String,
    pub operation: Operation,
}

#[derive(Clone)]
struct CachedView {
    packages: Option<Vec<Package>>,
    filtered_packages: Option<Vec<Package>>,
    selected: usize,
    selected_packages: HashSet<usize>,
    local_filter: String,
    search_query: String,
    source_filter: SourceFilter,
    pin_filter: PinFilter,
    sort_field: SortField,
    sort_dir: SortDir,
    group_by_publisher: bool,
    table_offset: usize,
    detail_scroll: usize,
    focus: FocusZone,
}

pub struct App {
    pub theme: Theme,
    pub mode: AppMode,
    pub input_mode: InputMode,
    pub focus: FocusZone,
    pub source_filter: SourceFilter,
    pub pin_filter: PinFilter,
    pub search_query: String,
    pub local_filter: String,
    pub packages: Vec<Package>,
    pub filtered_packages: Vec<Package>,
    pub selected: usize,
    pub detail: Option<PackageDetail>,
    pub detail_loading: bool,
    pub status_message: String,
    pub loading: bool,
    pub confirm: Option<ConfirmDialog>,
    /// Version string being edited in the VersionInput prompt
    pub version_input: String,
    pub show_help: bool,
    /// Scroll offset for the help overlay (in rendered lines)
    pub help_scroll: u16,
    /// Maximum scroll offset for the help overlay; updated each render frame
    pub help_max_scroll: u16,
    pub should_quit: bool,
    pub layout: LayoutRegions,
    /// Sort field for the package list table.
    pub sort_field: SortField,
    /// Sort direction for the package list table.
    pub sort_dir: SortDir,
    /// Cluster the Installed/Upgrades lists by publisher; the active sort
    /// still orders packages within each publisher.
    pub group_by_publisher: bool,
    /// Persistent table widget state (preserves viewport offset across frames)
    pub table_state: TableState,
    /// Scroll offset of the detail panel (in rendered lines)
    pub detail_scroll: usize,
    /// Total rendered line count of the detail panel (set during rendering)
    pub detail_content_lines: usize,
    /// Tick counter for animations (spinner, etc.)
    pub tick: usize,
    /// Incremented on each view refresh; stale results are discarded
    pub view_generation: u64,
    /// Incremented on each detail load; stale results are discarded
    pub detail_generation: u64,
    /// Cache of package details to avoid repeated winget show calls
    pub detail_cache: HashMap<String, PackageDetail>,
    view_cache: HashMap<AppMode, CachedView>,
    has_loaded_view: bool,
    /// Indices into filtered_packages that are selected for batch operations
    pub selected_packages: HashSet<usize>,
    /// A high-signal status message to restore after the next list refresh completes.
    pub post_refresh_status: Option<String>,
    pub backend: Arc<dyn WingetBackend>,
    pub message_tx: tokio::sync::mpsc::UnboundedSender<AppMessage>,
    pub message_rx: tokio::sync::mpsc::UnboundedReceiver<AppMessage>,
}

/// Compare two package version strings numerically, component by component.
///
/// Version strings are split on `.`, `-`, and `+`. Each component is compared
/// numerically when both sides parse as `u64`; otherwise lexicographically.
/// This avoids the lexicographic pitfall where `"10.0"` sorts before `"2.0"`.
#[derive(Debug, Clone, Eq, PartialEq)]
struct VersionPart {
    num: Option<u64>,
    src: String,
}

impl Ord for VersionPart {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.num, other.num) {
            (Some(left), Some(right)) => left.cmp(&right),
            _ => self.src.cmp(&other.src),
        }
    }
}

impl PartialOrd for VersionPart {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn version_key(v: &str) -> Vec<VersionPart> {
    v.split(['.', '-', '+'])
        .map(|part| VersionPart {
            num: part.parse::<u64>().ok(),
            src: part.to_string(),
        })
        .collect()
}

fn size_key(size: &str) -> u64 {
    let Some((amount, unit)) = size.split_once(' ') else {
        return 0;
    };
    let Ok(amount) = amount.parse::<f64>() else {
        return 0;
    };
    let multiplier = match unit {
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => return 0,
    };
    (amount * multiplier) as u64
}

/// Identity of a listed package, used to keep the cursor and batch marks on
/// the same packages when the list is re-filtered or re-sorted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PackageKey {
    id: String,
    version: String,
    scope: &'static str,
    source: String,
}

impl PackageKey {
    fn of(pkg: &Package) -> Self {
        Self {
            id: pkg.id.clone(),
            version: pkg.version.clone(),
            scope: pkg.install_scope.label(),
            source: pkg.source.clone(),
        }
    }
}

#[cfg(test)]
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    version_key(a).cmp(&version_key(b))
}

impl App {
    fn annotate_pins(packages: &mut [Package], pins: Vec<PackagePin>) {
        let pin_map: HashMap<String, _> = pins
            .into_iter()
            .map(|pin| (pin.id, pin.pin_state))
            .collect();
        for pkg in packages {
            if let Some(pin_state) = pin_map.get(&pkg.id) {
                pkg.pin_state = pin_state.clone();
            }
        }
    }

    pub fn new(backend: Arc<dyn WingetBackend>, cfg: Config) -> Self {
        let (message_tx, message_rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            theme: Theme::from_name(cfg.theme),
            mode: cfg.default_view,
            input_mode: InputMode::Normal,
            focus: FocusZone::PackageList,
            source_filter: cfg.default_source,
            pin_filter: cfg.default_pin_filter,
            search_query: String::new(),
            local_filter: String::new(),
            packages: Vec::new(),
            filtered_packages: Vec::new(),
            selected: 0,
            detail: None,
            detail_loading: false,
            status_message: "Loading...".to_string(),
            loading: false,
            confirm: None,
            version_input: String::new(),
            show_help: false,
            help_scroll: 0,
            help_max_scroll: 0,
            should_quit: false,
            layout: LayoutRegions::default(),
            sort_field: cfg.default_sort_field,
            sort_dir: cfg.default_sort_dir,
            group_by_publisher: cfg.default_group_by_publisher,
            table_state: TableState::default(),
            detail_scroll: 0,
            detail_content_lines: 0,
            tick: 0,
            view_generation: 0,
            detail_generation: 0,
            detail_cache: HashMap::new(),
            view_cache: HashMap::new(),
            has_loaded_view: false,
            selected_packages: HashSet::new(),
            post_refresh_status: None,
            backend,
            message_tx,
            message_rx,
        }
    }

    pub fn apply_filter(&mut self) {
        if !sort_available(self.sort_field, self.mode) {
            self.sort_field = SortField::None;
            self.sort_dir = SortDir::Asc;
        }

        // Remember which packages the cursor and the batch marks point at, so
        // they can follow those packages to their new rows after re-filtering
        // or re-sorting instead of staying on stale row numbers.
        let cursor_key = self.selected_package().map(PackageKey::of);
        let marked_keys: HashSet<PackageKey> = self
            .selected_packages
            .iter()
            .filter_map(|&idx| self.filtered_packages.get(idx))
            .map(PackageKey::of)
            .collect();

        // When a source filter is active, winget already filters server-side
        // (and omits the Source column), so accept all returned packages.
        // Backfill the source field when winget omitted it (single-source query).
        self.filtered_packages = self.packages.clone();
        if let Some(src) = self.source_filter.as_arg() {
            for pkg in &mut self.filtered_packages {
                if pkg.source.is_empty() {
                    pkg.source = src.to_string();
                }
            }
        }
        if self.mode != AppMode::Search && !self.local_filter.is_empty() {
            let query = self.local_filter.to_lowercase();
            self.filtered_packages.retain(|pkg| {
                pkg.name.to_lowercase().contains(&query) || pkg.id.to_lowercase().contains(&query)
            });
        }
        if self.mode != AppMode::Search {
            self.filtered_packages
                .retain(|pkg| self.pin_filter.matches(&pkg.pin_state));
        }
        // Apply sort if a field is selected.
        // sort_by_cached_key computes the key exactly once per element (O(N))
        // rather than on every comparison (O(N log N)), avoiding repeated heap
        // allocations from to_lowercase() for Name and Id sorts.
        match self.sort_field {
            SortField::None => {}
            SortField::Name => {
                self.filtered_packages
                    .sort_by_cached_key(|p| p.name.to_lowercase());
                if self.sort_dir == SortDir::Desc {
                    self.filtered_packages.reverse();
                }
            }
            SortField::Id => {
                self.filtered_packages
                    .sort_by_cached_key(|p| p.id.to_lowercase());
                if self.sort_dir == SortDir::Desc {
                    self.filtered_packages.reverse();
                }
            }
            SortField::Version => {
                self.filtered_packages
                    .sort_by_cached_key(|pkg| version_key(&pkg.version));
                if self.sort_dir == SortDir::Desc {
                    self.filtered_packages.reverse();
                }
            }
            SortField::Publisher => {
                self.filtered_packages
                    .sort_by_cached_key(|p| p.publisher.to_lowercase());
                if self.sort_dir == SortDir::Desc {
                    self.filtered_packages.reverse();
                }
            }
            SortField::Size => {
                if self.sort_dir == SortDir::Asc {
                    self.filtered_packages
                        .sort_by_cached_key(|p| (p.size.is_empty(), size_key(&p.size)));
                } else {
                    self.filtered_packages
                        .sort_by_cached_key(|p| (p.size.is_empty(), Reverse(size_key(&p.size))));
                }
            }
            SortField::InstallDate => {
                // Dates are `YYYY-MM-DD`, so string order is date order.
                // Packages without a known date stay last in both directions.
                if self.sort_dir == SortDir::Asc {
                    self.filtered_packages.sort_by_cached_key(|p| {
                        (p.install_date.is_empty(), p.install_date.clone())
                    });
                } else {
                    self.filtered_packages.sort_by_cached_key(|p| {
                        (p.install_date.is_empty(), Reverse(p.install_date.clone()))
                    });
                }
            }
        }
        // Grouping is a stable sort on publisher, so the sort above still
        // orders packages within each publisher. Unknown publishers go last.
        // A descending Publisher sort also orders the groups Z to A.
        if self.group_by_publisher && self.mode != AppMode::Search {
            if self.sort_field == SortField::Publisher && self.sort_dir == SortDir::Desc {
                self.filtered_packages.sort_by_cached_key(|p| {
                    (p.publisher.is_empty(), Reverse(p.publisher.to_lowercase()))
                });
            } else {
                self.filtered_packages
                    .sort_by_cached_key(|p| (p.publisher.is_empty(), p.publisher.to_lowercase()));
            }
        }
        // Keep the cursor on the same package when it is still listed;
        // otherwise keep the row number, clamped to the new list.
        if let Some(idx) = cursor_key.and_then(|key| {
            self.filtered_packages
                .iter()
                .position(|pkg| PackageKey::of(pkg) == key)
        }) {
            self.selected = idx;
        } else if self.selected >= self.filtered_packages.len() {
            self.selected = self.filtered_packages.len().saturating_sub(1);
        }
        // Re-map batch marks to the new row numbers. Marked packages that are
        // no longer listed (e.g. hidden by a filter) are dropped, so a batch
        // operation never acts on packages the user cannot see.
        self.selected_packages = if marked_keys.is_empty() {
            HashSet::new()
        } else {
            self.filtered_packages
                .iter()
                .enumerate()
                .filter(|(_, pkg)| marked_keys.contains(&PackageKey::of(pkg)))
                .map(|(idx, _)| idx)
                .collect()
        };
        // Sync the table viewport so the selected row is always visible.
        // This matters when the list shrinks (e.g. filter change, source switch)
        // and the old viewport offset would be past the end of the new list.
        self.ensure_selection_visible();
    }

    pub fn selected_package(&self) -> Option<&Package> {
        self.filtered_packages.get(self.selected)
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.filtered_packages.is_empty() {
            return;
        }
        let len = self.filtered_packages.len() as isize;
        let new = (self.selected as isize + delta).rem_euclid(len);
        self.selected = new as usize;
        self.ensure_selection_visible();
    }

    /// Number of package rows visible in the rendered package table.
    pub fn package_list_viewport_rows(&self) -> usize {
        // Border top + top padding + header row + border bottom.
        self.layout.package_list.height.saturating_sub(4) as usize
    }

    /// Adjust the table viewport offset so the selected row is visible.
    pub fn ensure_selection_visible(&mut self) {
        let viewport_rows = self.package_list_viewport_rows();
        if viewport_rows == 0 {
            return;
        }
        let offset = self.table_state.offset();
        if self.selected < offset {
            *self.table_state.offset_mut() = self.selected;
        } else if self.selected >= offset + viewport_rows {
            *self.table_state.offset_mut() = self.selected - viewport_rows + 1;
        }
    }

    /// Scroll the detail panel by `delta` lines, clamped to valid range.
    pub fn scroll_detail(&mut self, delta: isize) {
        let viewport = self.layout.detail_panel.height.saturating_sub(3) as usize;
        let max = self.detail_content_lines.saturating_sub(viewport);
        self.detail_scroll = (self.detail_scroll as isize + delta).clamp(0, max as isize) as usize;
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
    }

    /// Advance through sort states:
    /// None → Name → ID → Version → Publisher → Size → Installed → None,
    /// skipping fields the current view has no data for.
    pub fn cycle_sort(&mut self) {
        let (mut next_field, mut next_dir) = next_sort_state(self.sort_field, self.sort_dir);
        while !sort_available(next_field, self.mode) {
            (next_field, next_dir) = next_sort_state(next_field, next_dir);
        }
        self.sort_field = next_field;
        self.sort_dir = next_dir;
        self.apply_filter();
        let label = match self.sort_field {
            SortField::None => "Sort: none".to_string(),
            f => format!("Sort: {}{}", f, self.sort_dir.indicator()),
        };
        self.set_status(label);
    }

    /// Toggle clustering the Installed/Upgrades list by publisher.
    pub fn toggle_group_by_publisher(&mut self) {
        if self.mode == AppMode::Search {
            self.set_status("Grouping by publisher is available in Installed and Upgrades");
            return;
        }
        self.group_by_publisher = !self.group_by_publisher;
        self.apply_filter();
        self.set_status(if self.group_by_publisher {
            "Group: publisher"
        } else {
            "Group: none"
        });
    }
}

/// Whether `mode` shows the column needed to sort by `field`. Search results
/// carry no publisher, size or install date, and only Installed shows the
/// install date.
pub fn sort_available(field: SortField, mode: AppMode) -> bool {
    match mode {
        AppMode::Search => !matches!(
            field,
            SortField::Publisher | SortField::Size | SortField::InstallDate
        ),
        AppMode::Upgrades => field != SortField::InstallDate,
        AppMode::Installed => true,
    }
}

/// The sort state after `(field, dir)` in the `S` key cycle.
fn next_sort_state(field: SortField, dir: SortDir) -> (SortField, SortDir) {
    match (field, dir) {
        (SortField::None, _) => (SortField::Name, SortDir::Asc),
        (SortField::Name, SortDir::Asc) => (SortField::Name, SortDir::Desc),
        (SortField::Name, SortDir::Desc) => (SortField::Id, SortDir::Asc),
        (SortField::Id, SortDir::Asc) => (SortField::Id, SortDir::Desc),
        (SortField::Id, SortDir::Desc) => (SortField::Version, SortDir::Asc),
        (SortField::Version, SortDir::Asc) => (SortField::Version, SortDir::Desc),
        (SortField::Version, SortDir::Desc) => (SortField::Publisher, SortDir::Asc),
        (SortField::Publisher, SortDir::Asc) => (SortField::Publisher, SortDir::Desc),
        (SortField::Publisher, SortDir::Desc) => (SortField::Size, SortDir::Asc),
        (SortField::Size, SortDir::Asc) => (SortField::Size, SortDir::Desc),
        (SortField::Size, SortDir::Desc) => (SortField::InstallDate, SortDir::Asc),
        (SortField::InstallDate, SortDir::Asc) => (SortField::InstallDate, SortDir::Desc),
        (SortField::InstallDate, SortDir::Desc) => (SortField::None, SortDir::Asc),
    }
}

impl App {
    pub fn cycle_pin_filter(&mut self) {
        self.pin_filter = self.pin_filter.cycle();
        self.apply_filter();
        self.ensure_selection_visible();
        self.set_status(self.pin_filter.to_string());
    }

    pub fn spinner(&self) -> char {
        const FRAMES: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[self.tick % FRAMES.len()]
    }

    fn ensure_detail_hint(detail: &mut PackageDetail) {
        if !detail.description.is_empty()
            || !detail.publisher.is_empty()
            || !detail.homepage.is_empty()
            || !detail.license.is_empty()
        {
            return;
        }

        let source = if detail.source.is_empty() {
            "the configured winget sources"
        } else if detail.source.eq_ignore_ascii_case("local") {
            "local install records"
        } else {
            "the package manifest"
        };

        detail.description =
            format!("Additional metadata is not available from {source} for this package.");
    }

    pub fn cache_current_view(&mut self) {
        self.view_cache.insert(
            self.mode,
            CachedView {
                packages: self.has_loaded_view.then(|| self.packages.clone()),
                filtered_packages: self.has_loaded_view.then(|| self.filtered_packages.clone()),
                selected: self.selected,
                selected_packages: if self.has_loaded_view {
                    self.selected_packages.clone()
                } else {
                    HashSet::new()
                },
                local_filter: self.local_filter.clone(),
                search_query: self.search_query.clone(),
                source_filter: self.source_filter.clone(),
                pin_filter: self.pin_filter,
                sort_field: self.sort_field,
                sort_dir: self.sort_dir,
                group_by_publisher: self.group_by_publisher,
                table_offset: self.table_state.offset(),
                detail_scroll: self.detail_scroll,
                focus: self.focus,
            },
        );
    }

    /// Restore a mode's previous data and UI state. Returns true when its package
    /// data is cached and does not need to be loaded again.
    pub fn restore_cached_view(&mut self, mode: AppMode) -> Option<bool> {
        let cache = self.view_cache.get(&mode).cloned()?;
        let has_data = cache.packages.is_some() && cache.filtered_packages.is_some();
        self.packages = cache.packages.unwrap_or_default();
        self.filtered_packages = cache.filtered_packages.unwrap_or_default();
        self.selected = cache
            .selected
            .min(self.filtered_packages.len().saturating_sub(1));
        self.selected_packages = if has_data {
            cache.selected_packages
        } else {
            HashSet::new()
        };
        self.local_filter = cache.local_filter;
        self.search_query = cache.search_query;
        self.source_filter = cache.source_filter;
        self.pin_filter = cache.pin_filter;
        self.sort_field = cache.sort_field;
        self.sort_dir = cache.sort_dir;
        self.group_by_publisher = cache.group_by_publisher;
        *self.table_state.offset_mut() = cache.table_offset;
        self.detail_scroll = cache.detail_scroll;
        self.focus = cache.focus;
        self.has_loaded_view = has_data;
        Some(has_data)
    }

    pub fn invalidate_cached_views(&mut self) {
        for view in self.view_cache.values_mut() {
            view.packages = None;
            view.filtered_packages = None;
            view.selected_packages.clear();
        }
        self.has_loaded_view = false;
    }

    pub fn discard_cached_view(&mut self, mode: AppMode) {
        self.view_cache.remove(&mode);
    }

    pub fn refresh_view(&mut self) {
        self.has_loaded_view = false;
        self.view_generation += 1;
        let generation = self.view_generation;
        let backend = self.backend.clone();
        let tx = self.message_tx.clone();
        let mode = self.mode;
        let query = self.search_query.clone();
        let source_arg = self.source_filter.as_arg();

        tokio::spawn(async move {
            let result = match mode {
                AppMode::Search => {
                    if query.is_empty() {
                        Ok(Vec::new())
                    } else {
                        backend.search(&query, source_arg).await
                    }
                }
                AppMode::Installed => backend.list_installed(source_arg).await,
                AppMode::Upgrades => backend.list_upgrades(source_arg).await,
            };

            match result {
                Ok(mut packages) => {
                    if mode != AppMode::Search {
                        match backend.list_pins().await {
                            Ok(pins) => Self::annotate_pins(&mut packages, pins),
                            Err(e) => {
                                let _ = tx.send(AppMessage::StatusUpdate(format!(
                                    "Pin info unavailable: {}",
                                    e
                                )));
                            }
                        }
                    }
                    let _ = tx.send(AppMessage::PackagesLoaded {
                        generation,
                        packages,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e.to_string()));
                }
            }
        });
    }

    pub fn load_detail(&mut self, id: &str) {
        // Always increment generation to invalidate any in-flight detail requests.
        self.detail_generation += 1;

        // Return cached detail immediately if available
        if let Some(cached) = self.detail_cache.get(id) {
            self.detail = Some(cached.clone());
            self.detail_loading = false;
            return;
        }

        // Determine if this package can be looked up via `winget show --exact`.
        // Truncated IDs, ARP entries, and MSIX sideloads have no manifest so the
        // call would always fail. Show a local detail stub instead.
        let is_truncated = id.ends_with('…') || id.ends_with("...");
        let is_local = id.starts_with("ARP\\") || id.starts_with("MSIX\\");
        let pkg_source_empty = self
            .filtered_packages
            .iter()
            .find(|p| p.id == id)
            .is_some_and(|p| p.source.is_empty());

        if is_truncated || is_local || pkg_source_empty {
            if let Some(pkg) = self.filtered_packages.iter().find(|p| p.id == id) {
                let kind = if is_truncated {
                    "Package ID was truncated by winget"
                } else if id.starts_with("ARP\\") {
                    "Installed via Windows registry (Add/Remove Programs)"
                } else if id.starts_with("MSIX\\") {
                    "Installed as an MSIX/AppX package"
                } else {
                    "Installed locally (not from a winget source)"
                };
                let detail = PackageDetail {
                    id: pkg.id.clone(),
                    name: pkg.name.clone(),
                    version: pkg.version.clone(),
                    source: if pkg.source.is_empty() {
                        "local".to_string()
                    } else {
                        pkg.source.clone()
                    },
                    pin_state: pkg.pin_state.clone(),
                    description: format!(
                        "{}\n\n\
                         This package has no manifest in any configured winget source. \
                         Detailed metadata (publisher, homepage, license) is not available.\n\n\
                         To manage this package, use its original installer or \
                         the Windows Settings > Apps panel.",
                        kind
                    ),
                    ..PackageDetail::default()
                };
                self.detail_cache.insert(id.to_string(), detail.clone());
                self.detail = Some(detail);
            }
            self.detail_loading = false;
            return;
        }

        // Pre-populate from Package list data for instant feedback
        if let Some(pkg) = self.filtered_packages.iter().find(|p| p.id == id) {
            self.detail = Some(PackageDetail {
                id: pkg.id.clone(),
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                source: pkg.source.clone(),
                pin_state: pkg.pin_state.clone(),
                ..PackageDetail::default()
            });
        }

        self.detail_loading = true;
        let generation = self.detail_generation;
        let backend = self.backend.clone();
        let tx = self.message_tx.clone();
        let id = id.to_string();

        tokio::spawn(async move {
            match backend.show(&id).await {
                Ok(detail) => {
                    let _ = tx.send(AppMessage::DetailLoaded { generation, detail });
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e.to_string()));
                }
            }
        });
    }

    pub fn execute_operation(&self, op: Operation) {
        let backend = self.backend.clone();
        let tx = self.message_tx.clone();

        tokio::spawn(async move {
            let result = match &op {
                Operation::Install { id, version } => backend.install(id, version.as_deref()).await,
                Operation::Uninstall { id, source, scope } => {
                    backend.uninstall(id, source.as_deref(), *scope).await
                }
                Operation::Upgrade { id, scope } => backend.upgrade(id, *scope).await,
                Operation::Pin { id } => backend.pin(id).await,
                Operation::Unpin { id } => backend.unpin(id).await,
                Operation::BatchUpgrade { packages } => {
                    // Execute sequentially to avoid Windows Installer conflicts
                    let total = packages.len();
                    let mut failures: Vec<String> = Vec::new();
                    for (i, package) in packages.iter().enumerate() {
                        let _ = tx.send(AppMessage::StatusUpdate(format!(
                            "Upgrading {}/{}: {} (scope: {})...",
                            i + 1,
                            total,
                            package.id,
                            package.scope.label()
                        )));
                        if let Err(e) = backend.upgrade(&package.id, package.scope).await {
                            failures.push(format!("{}: {}", package.id, e));
                        }
                    }
                    if failures.is_empty() {
                        Ok(format!("All {} packages upgraded successfully", total))
                    } else {
                        Err(anyhow::anyhow!(
                            "{}/{} succeeded, {} failed: {}",
                            total - failures.len(),
                            total,
                            failures.len(),
                            failures.join("; ")
                        ))
                    }
                }
                Operation::BatchUninstall { packages } => {
                    let total = packages.len();
                    let mut failures: Vec<String> = Vec::new();
                    for (i, package) in packages.iter().enumerate() {
                        let _ = tx.send(AppMessage::StatusUpdate(format!(
                            "Uninstalling {}/{}: {} (scope: {})...",
                            i + 1,
                            total,
                            package.id,
                            package.scope.label()
                        )));
                        if let Err(e) = backend
                            .uninstall(&package.id, package.source.as_deref(), package.scope)
                            .await
                        {
                            failures.push(format!("{}: {}", package.id, e));
                        }
                    }
                    if failures.is_empty() {
                        Ok(format!("All {} packages uninstalled successfully", total))
                    } else {
                        Err(anyhow::anyhow!(
                            "{}/{} succeeded, {} failed: {}",
                            total - failures.len(),
                            total,
                            failures.len(),
                            failures.join("; ")
                        ))
                    }
                }
            };

            let op_result = match result {
                Ok(msg) => OpResult {
                    operation: op,
                    success: true,
                    message: msg,
                },
                Err(e) => OpResult {
                    operation: op,
                    success: false,
                    message: e.to_string(),
                },
            };

            let _ = tx.send(AppMessage::OperationComplete(op_result));
        });
    }

    /// Export the currently visible package list to a CSV file in the working directory.
    pub fn export_list_csv(&self) -> Result<String, String> {
        if self.filtered_packages.is_empty() {
            return Err("Nothing to export: list is empty".to_string());
        }

        let filename = match self.mode {
            AppMode::Installed => "winget-installed.csv",
            AppMode::Upgrades => "winget-upgrades.csv",
            AppMode::Search => "winget-search.csv",
        };

        let file = std::fs::File::create(filename)
            .map_err(|e| format!("Cannot create {filename}: {e}"))?;
        let mut writer = std::io::BufWriter::new(file);
        let include_available = self.mode == AppMode::Upgrades;
        self.write_csv(&mut writer, include_available)
            .map_err(|e| format!("Cannot write {filename}: {e}"))?;

        Ok(filename.to_string())
    }

    fn write_csv(
        &self,
        writer: &mut dyn std::io::Write,
        include_available: bool,
    ) -> std::io::Result<()> {
        let header = if include_available {
            "Name,Id,Version,Source,Publisher,EstimatedSize,AvailableVersion"
        } else {
            "Name,Id,Version,Source,Publisher,EstimatedSize"
        };
        writeln!(writer, "{header}")?;

        for pkg in &self.filtered_packages {
            write!(
                writer,
                "{},{},{},{},{},{}",
                csv_escape(&pkg.name),
                csv_escape(&pkg.id),
                csv_escape(&pkg.version),
                csv_escape(&pkg.source),
                csv_escape(&pkg.publisher),
                csv_escape(&pkg.size),
            )?;
            if include_available {
                write!(writer, ",{}", csv_escape(&pkg.available_version))?;
            }
            writeln!(writer)?;
        }
        Ok(())
    }

    /// Process all pending background-task messages.
    ///
    /// Returns `true` if at least one message was processed (i.e. app state
    /// changed and the UI should be redrawn).
    pub fn process_messages(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.message_rx.try_recv() {
            changed = true;
            match msg {
                AppMessage::PackagesLoaded {
                    generation,
                    packages,
                } => {
                    // Discard stale results from a previous view/search
                    if generation < self.view_generation {
                        continue;
                    }
                    // Remember the currently selected package so we can
                    // re-anchor the cursor after the list is replaced.
                    let prev_id = self.selected_package().map(|p| p.id.clone());
                    self.packages = packages;
                    self.apply_filter();
                    self.has_loaded_view = true;
                    // Restore cursor to the same package (if it is still present)
                    // so that pressing 'r' to refresh does not jump the cursor.
                    if let Some(id) = prev_id {
                        if let Some(idx) = self.filtered_packages.iter().position(|p| p.id == id) {
                            self.selected = idx;
                            self.ensure_selection_visible();
                        }
                    }
                    self.loading = false;
                    let count = self.filtered_packages.len();
                    if let Some(status) = self.post_refresh_status.take() {
                        self.set_status(status);
                    } else {
                        self.set_status(format!(
                            "{count} package{} found",
                            if count == 1 { "" } else { "s" }
                        ));
                    }
                    // Auto-load detail for the (restored) selected package
                    if let Some(pkg) = self.selected_package() {
                        let id = pkg.id.clone();
                        self.load_detail(&id);
                    }
                }
                AppMessage::DetailLoaded { generation, detail } => {
                    // Discard stale detail from a previous selection
                    if generation < self.detail_generation {
                        continue;
                    }
                    // Merge: if winget show returned empty fields, keep pre-populated data
                    let mut merged = if let Some(existing) = &self.detail {
                        detail.merge_over(existing)
                    } else {
                        detail
                    };
                    // `winget show` returns the latest manifest version, not the
                    // installed version.  Restore the installed version from the
                    // package list so the detail pane shows the correct value.
                    if let Some(pkg) = self.filtered_packages.iter().find(|p| p.id == merged.id) {
                        if !pkg.version.is_empty() {
                            merged.version = pkg.version.clone();
                        }
                    }
                    Self::ensure_detail_hint(&mut merged);
                    // Cache for instant retrieval on revisit
                    if !merged.id.is_empty() {
                        self.detail_cache.insert(merged.id.clone(), merged.clone());
                    }
                    self.detail = Some(merged);
                    self.detail_loading = false;
                }
                AppMessage::OperationComplete(result) => {
                    // Invalidate cache for the affected package(s)
                    match &result.operation {
                        Operation::Install { id, .. }
                        | Operation::Uninstall { id, .. }
                        | Operation::Upgrade { id, .. }
                        | Operation::Pin { id }
                        | Operation::Unpin { id } => {
                            self.detail_cache.remove(id);
                        }
                        Operation::BatchUpgrade { packages } => {
                            for package in packages {
                                self.detail_cache.remove(&package.id);
                            }
                            self.selected_packages.clear();
                        }
                        Operation::BatchUninstall { packages } => {
                            for package in packages {
                                self.detail_cache.remove(&package.id);
                            }
                            self.selected_packages.clear();
                        }
                    }
                    let status = if result.success {
                        let detail = result.message.trim();
                        if detail.is_empty() {
                            format!("{} — done", result.operation)
                        } else {
                            format!("{} — {}", result.operation, detail)
                        }
                    } else {
                        format!("{} — failed: {}", result.operation, result.message)
                    };
                    self.set_status(status.clone());
                    self.loading = false;
                    // Refresh after successful mutations, or after a batch-upgrade
                    // attempt where some items may still have changed state.
                    if result.success
                        || matches!(
                            result.operation,
                            Operation::BatchUpgrade { .. } | Operation::BatchUninstall { .. }
                        )
                        || matches!(
                            result.operation,
                            Operation::Uninstall {
                                scope: crate::models::InstallScope::Both,
                                ..
                            }
                        )
                    {
                        self.invalidate_cached_views();
                        self.post_refresh_status = Some(status);
                        self.loading = true;
                        self.refresh_view();
                    }
                }
                AppMessage::Error(msg) => {
                    self.post_refresh_status = None;
                    self.set_status(format!("Error: {msg}"));
                    self.loading = false;
                    self.detail_loading = false;
                    if let Some(detail) = &mut self.detail {
                        Self::ensure_detail_hint(detail);
                    }
                }
                AppMessage::StatusUpdate(msg) => {
                    self.set_status(msg);
                }
            }
        }
        changed
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use anyhow::Result;
    use async_trait::async_trait;

    use super::*;
    use crate::backend::WingetBackend;
    use crate::models::{Package, PackageDetail, PackagePin, PinState, Source};

    /// Minimal backend that records `show` calls
    struct SpyBackend {
        show_calls: std::sync::Mutex<Vec<String>>,
        uninstall_calls: std::sync::Mutex<Vec<crate::models::UninstallTarget>>,
        upgrade_calls: std::sync::Mutex<Vec<crate::models::UpgradeTarget>>,
    }

    impl SpyBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                show_calls: std::sync::Mutex::new(Vec::new()),
                uninstall_calls: std::sync::Mutex::new(Vec::new()),
                upgrade_calls: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn show_calls(&self) -> Vec<String> {
            self.show_calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl WingetBackend for SpyBackend {
        async fn search(&self, _: &str, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(vec![])
        }
        async fn list_installed(&self, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(vec![])
        }
        async fn list_upgrades(&self, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(vec![])
        }
        async fn show(&self, id: &str) -> Result<PackageDetail> {
            self.show_calls.lock().unwrap().push(id.to_string());
            Ok(PackageDetail::default())
        }
        async fn install(&self, _: &str, _: Option<&str>) -> Result<String> {
            Ok(String::new())
        }
        async fn uninstall(
            &self,
            id: &str,
            source: Option<&str>,
            scope: crate::models::InstallScope,
        ) -> Result<String> {
            self.uninstall_calls
                .lock()
                .unwrap()
                .push(crate::models::UninstallTarget {
                    id: id.to_string(),
                    source: source.map(str::to_string),
                    scope,
                });
            Ok(String::new())
        }
        async fn upgrade(&self, id: &str, scope: crate::models::InstallScope) -> Result<String> {
            self.upgrade_calls
                .lock()
                .unwrap()
                .push(crate::models::UpgradeTarget {
                    id: id.to_string(),
                    scope,
                });
            Ok(String::new())
        }
        async fn list_pins(&self) -> Result<Vec<PackagePin>> {
            Ok(vec![])
        }
        async fn pin(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }
        async fn unpin(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }
        async fn list_sources(&self) -> Result<Vec<Source>> {
            Ok(vec![])
        }
    }

    fn make_app(backend: Arc<dyn WingetBackend>) -> App {
        App::new(backend, crate::config::Config::default())
    }

    fn pkg(id: &str) -> Package {
        Package {
            id: id.to_string(),
            name: id.to_string(),
            version: "1.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: "winget".to_string(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }
    }

    #[tokio::test]
    async fn single_and_batch_upgrades_pass_each_scope_to_backend() {
        use crate::models::{InstallScope, UpgradeTarget};

        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let targets = vec![
            UpgradeTarget {
                id: "Machine.App".into(),
                scope: InstallScope::Machine,
            },
            UpgradeTarget {
                id: "User.App".into(),
                scope: InstallScope::User,
            },
            UpgradeTarget {
                id: "Unknown.App".into(),
                scope: InstallScope::Unknown,
            },
            UpgradeTarget {
                id: "Both.App".into(),
                scope: InstallScope::Both,
            },
        ];
        for operation in [
            Operation::Upgrade {
                id: targets[0].id.clone(),
                scope: targets[0].scope,
            },
            Operation::BatchUpgrade {
                packages: targets.clone(),
            },
        ] {
            app.execute_operation(operation);
            loop {
                let message =
                    tokio::time::timeout(std::time::Duration::from_secs(5), app.message_rx.recv())
                        .await
                        .expect("operation completes")
                        .expect("channel open");
                if let AppMessage::OperationComplete(result) = message {
                    assert!(result.success);
                    break;
                }
            }
        }
        let calls = spy.upgrade_calls.lock().unwrap();
        assert_eq!(calls[0], targets[0]);
        assert_eq!(calls[1..], targets);
    }

    #[tokio::test]
    async fn single_and_batch_uninstalls_pass_each_scope_to_backend() {
        use crate::models::{InstallScope, UninstallTarget};

        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let targets = vec![
            UninstallTarget {
                id: "Machine.App".into(),
                source: Some("winget".into()),
                scope: InstallScope::Machine,
            },
            UninstallTarget {
                id: "User.App".into(),
                source: Some("msstore".into()),
                scope: InstallScope::User,
            },
            UninstallTarget {
                id: "Unknown.App".into(),
                source: None,
                scope: InstallScope::Unknown,
            },
            UninstallTarget {
                id: "Both.App".into(),
                source: Some("winget".into()),
                scope: InstallScope::Both,
            },
        ];

        app.execute_operation(Operation::Uninstall {
            id: "Single.App".into(),
            source: None,
            scope: InstallScope::Machine,
        });
        loop {
            let message =
                tokio::time::timeout(std::time::Duration::from_secs(5), app.message_rx.recv())
                    .await
                    .expect("operation completes")
                    .expect("channel open");
            if let AppMessage::OperationComplete(result) = message {
                assert!(result.success);
                break;
            }
        }

        app.execute_operation(Operation::BatchUninstall {
            packages: targets.clone(),
        });
        loop {
            let message =
                tokio::time::timeout(std::time::Duration::from_secs(5), app.message_rx.recv())
                    .await
                    .expect("operation completes")
                    .expect("channel open");
            if let AppMessage::OperationComplete(result) = message {
                assert!(result.success);
                break;
            }
        }

        let calls = spy.uninstall_calls.lock().unwrap();
        assert_eq!(calls.len(), 5);
        assert_eq!(
            calls[0],
            crate::models::UninstallTarget {
                id: "Single.App".into(),
                source: None,
                scope: InstallScope::Machine,
            }
        );
        assert_eq!(calls[1..], targets);
    }

    #[tokio::test]
    async fn failed_batch_uninstall_invalidates_caches_and_refreshes() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        let target = crate::models::UninstallTarget {
            id: "Package.App".into(),
            source: Some("winget".into()),
            scope: crate::models::InstallScope::Machine,
        };
        app.mode = AppMode::Installed;
        app.packages = vec![pkg(&target.id)];
        app.filtered_packages = app.packages.clone();
        app.has_loaded_view = true;
        app.detail_cache.insert(
            target.id.clone(),
            PackageDetail {
                id: target.id.clone(),
                ..PackageDetail::default()
            },
        );
        app.selected_packages.insert(0);
        app.cache_current_view();
        let previous_generation = app.view_generation;

        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::BatchUninstall {
                    packages: vec![target.clone()],
                },
                success: false,
                message: format!("0/1 succeeded, 1 failed: {}: partial failure", target.id),
            }))
            .unwrap();
        app.process_messages();

        assert!(!app.detail_cache.contains_key(&target.id));
        assert!(app.selected_packages.is_empty());
        assert!(app
            .view_cache
            .get(&app.mode)
            .is_some_and(|view| view.packages.is_none() && view.filtered_packages.is_none()));
        assert!(app.loading);
        assert_eq!(app.view_generation, previous_generation + 1);
        assert!(app.status_message.contains("partial failure"));
    }

    /// Simulate receiving a PackagesLoaded message synchronously (bypasses tokio channel).
    fn deliver_packages(app: &mut App, packages: Vec<Package>) {
        let gen = app.view_generation;
        app.message_tx
            .send(AppMessage::PackagesLoaded {
                generation: gen,
                packages,
            })
            .unwrap();
        app.process_messages();
    }

    #[tokio::test]
    async fn packages_loaded_preserves_selection_by_id() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);

        // Load an initial list; select the second package (index 1 = VS Code)
        app.view_generation = 1;
        deliver_packages(
            &mut app,
            vec![
                pkg("Google.Chrome"),
                pkg("Microsoft.VisualStudioCode"),
                pkg("7zip.7zip"),
            ],
        );
        app.selected = 1;
        assert_eq!(
            app.selected_package().unwrap().id,
            "Microsoft.VisualStudioCode"
        );

        // Simulate refresh: list comes back re-ordered (Chrome is now at index 1)
        app.view_generation = 2;
        deliver_packages(
            &mut app,
            vec![
                pkg("7zip.7zip"),
                pkg("Google.Chrome"),
                pkg("Microsoft.VisualStudioCode"),
            ],
        );

        // Cursor must follow VS Code to its new index (2), not stay at index 1
        assert_eq!(
            app.selected, 2,
            "cursor should follow the package to its new position"
        );
        assert_eq!(
            app.selected_package().unwrap().id,
            "Microsoft.VisualStudioCode",
            "selected package must remain VS Code after refresh"
        );
    }

    #[tokio::test]
    async fn packages_loaded_keeps_bounds_when_selected_package_disappears() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);

        // Select the last package (index 2 = 7zip)
        app.view_generation = 1;
        deliver_packages(
            &mut app,
            vec![
                pkg("Google.Chrome"),
                pkg("Microsoft.VisualStudioCode"),
                pkg("7zip.7zip"),
            ],
        );
        app.selected = 2;

        // After refresh, 7zip is gone (e.g. it was uninstalled)
        app.view_generation = 2;
        deliver_packages(
            &mut app,
            vec![pkg("Google.Chrome"), pkg("Microsoft.VisualStudioCode")],
        );

        // selected must be clamped to the last valid index
        assert!(
            app.selected < app.filtered_packages.len(),
            "selection must remain in bounds after package disappears"
        );
    }

    #[test]
    fn load_detail_skips_truncated_id() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let truncated = "MSIX\\bsky.app-C52C8C38_1.0.0.0_neutr\u{2026}";
        app.load_detail(truncated);
        // No show call should have been enqueued
        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for truncated id"
        );
        assert!(
            !app.detail_loading,
            "should not be loading for truncated id"
        );
    }

    #[test]
    fn load_detail_skips_ascii_dot_truncated_id() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        // winget produces "..." ASCII truncation on some terminals
        let truncated = "Microsoft.Sysinternals.R...";
        app.load_detail(truncated);
        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for ASCII-dot truncated id"
        );
        assert!(
            !app.detail_loading,
            "should not be loading for ASCII-dot truncated id"
        );
    }

    #[tokio::test]
    async fn load_detail_proceeds_for_normal_id() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        app.load_detail("Google.Chrome");
        // detail_generation was incremented — an async fetch was started
        assert_eq!(
            app.detail_generation, 1,
            "generation should advance for a normal id"
        );
    }

    // ── AppMode ───────────────────────────────────────────────────────────────

    #[test]
    fn app_mode_cycle_forward() {
        assert_eq!(AppMode::Search.cycle(), AppMode::Installed);
        assert_eq!(AppMode::Installed.cycle(), AppMode::Upgrades);
        assert_eq!(AppMode::Upgrades.cycle(), AppMode::Search);
    }

    #[test]
    fn app_mode_cycle_back() {
        assert_eq!(AppMode::Search.cycle_back(), AppMode::Upgrades);
        assert_eq!(AppMode::Installed.cycle_back(), AppMode::Search);
        assert_eq!(AppMode::Upgrades.cycle_back(), AppMode::Installed);
    }

    #[test]
    fn app_mode_label() {
        assert_eq!(AppMode::Search.label(), "Search");
        assert_eq!(AppMode::Installed.label(), "Installed");
        assert_eq!(AppMode::Upgrades.label(), "Upgrades");
    }

    // ── move_selection ────────────────────────────────────────────────────────

    fn make_packages(n: usize) -> Vec<Package> {
        (0..n)
            .map(|i| Package {
                id: format!("Pkg.{i}"),
                name: format!("Package {i}"),
                version: "1.0".to_string(),
                publisher: String::new(),
                size: String::new(),
                install_date: String::new(),
                source: "winget".to_string(),
                available_version: String::new(),
                install_scope: Default::default(),
                pin_state: PinState::None,
            })
            .collect()
    }

    #[test]
    fn move_selection_forward_one() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(5);
        app.filtered_packages = app.packages.clone();
        app.selected = 0;
        app.move_selection(1);
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn move_selection_backward_one() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(5);
        app.filtered_packages = app.packages.clone();
        app.selected = 3;
        app.move_selection(-1);
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn move_selection_wraps_past_end() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(3);
        app.filtered_packages = app.packages.clone();
        app.selected = 2; // last item
        app.move_selection(1);
        assert_eq!(app.selected, 0, "should wrap to first item");
    }

    #[test]
    fn move_selection_wraps_past_start() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(3);
        app.filtered_packages = app.packages.clone();
        app.selected = 0;
        app.move_selection(-1);
        assert_eq!(app.selected, 2, "should wrap to last item");
    }

    #[test]
    fn move_selection_empty_list_is_noop() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.selected = 0;
        app.move_selection(1);
        assert_eq!(app.selected, 0);
        app.move_selection(-1);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn move_selection_large_delta_wraps_correctly() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(5);
        app.filtered_packages = app.packages.clone();
        app.selected = 1;
        // -20 from index 1 in a list of 5 → 1 + (-20) = -19 → rem_euclid(5) = 1
        app.move_selection(-20);
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn ensure_selection_visible_scrolls_viewport_down() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(20);
        app.filtered_packages = app.packages.clone();
        app.layout.package_list.height = 8; // 4 visible rows after border/padding/header
        app.selected = 9;
        *app.table_state.offset_mut() = 0;

        app.ensure_selection_visible();

        assert_eq!(app.table_state.offset(), 6);
    }

    #[test]
    fn move_selection_scrolls_when_next_row_is_below_rendered_viewport() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(20);
        app.filtered_packages = app.packages.clone();
        app.layout.package_list.height = 8; // 4 visible rows: indices 0..=3
        app.selected = 3;
        *app.table_state.offset_mut() = 0;

        app.move_selection(1);

        assert_eq!(app.selected, 4);
        assert_eq!(
            app.table_state.offset(),
            1,
            "moving one row below the rendered viewport should scroll down"
        );
    }

    #[test]
    fn ensure_selection_visible_scrolls_viewport_up() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(20);
        app.filtered_packages = app.packages.clone();
        app.layout.package_list.height = 8; // 5 visible rows after header/borders
        app.selected = 2;
        *app.table_state.offset_mut() = 5; // selection is above the visible window

        app.ensure_selection_visible();

        assert_eq!(app.table_state.offset(), 2);
    }

    #[test]
    fn ensure_selection_visible_already_visible_is_noop() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(20);
        app.filtered_packages = app.packages.clone();
        app.layout.package_list.height = 8; // 5 visible rows after header/borders
        app.selected = 3;
        *app.table_state.offset_mut() = 2; // row 3 is within [2, 6]

        app.ensure_selection_visible();

        assert_eq!(app.table_state.offset(), 2);
    }

    // ── selected_package ──────────────────────────────────────────────────────

    #[test]
    fn selected_package_returns_none_on_empty_list() {
        let spy = SpyBackend::new();
        let app = make_app(spy as Arc<dyn WingetBackend>);
        assert!(app.selected_package().is_none());
    }

    #[test]
    fn selected_package_returns_correct_package() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.filtered_packages = make_packages(3);
        app.selected = 1;
        assert_eq!(app.selected_package().unwrap().id, "Pkg.1");
    }

    // ── view cache ───────────────────────────────────────────────────────────

    #[test]
    fn cache_and_restore_round_trips_loaded_view_state() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(3);
        app.filtered_packages = app.packages.clone();
        app.has_loaded_view = true;
        app.selected = 2;
        app.selected_packages.insert(1);
        app.local_filter = "chrome".into();
        app.sort_field = SortField::Name;
        app.sort_dir = SortDir::Desc;
        app.focus = FocusZone::DetailPanel;

        app.cache_current_view();

        // Mutate live state after caching to prove restore pulls from the cache,
        // not from whatever is currently on `app`.
        app.packages.clear();
        app.filtered_packages.clear();
        app.has_loaded_view = false;
        app.selected = 0;
        app.selected_packages.clear();
        app.local_filter.clear();
        app.sort_field = SortField::None;
        app.sort_dir = SortDir::Asc;
        app.focus = FocusZone::PackageList;

        let has_data = app.restore_cached_view(AppMode::Installed);

        assert_eq!(has_data, Some(true));
        assert_eq!(app.packages.len(), 3);
        assert_eq!(app.filtered_packages.len(), 3);
        assert!(app.has_loaded_view);
        assert_eq!(app.selected, 2);
        assert!(app.selected_packages.contains(&1));
        assert_eq!(app.local_filter, "chrome");
        assert_eq!(app.sort_field, SortField::Name);
        assert_eq!(app.sort_dir, SortDir::Desc);
        assert_eq!(app.focus, FocusZone::DetailPanel);
    }

    #[test]
    fn restore_cached_view_returns_none_when_mode_never_cached() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        assert_eq!(app.restore_cached_view(AppMode::Upgrades), None);
    }

    #[test]
    fn restore_cached_view_clamps_selection_to_shrunk_filtered_list() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(5);
        app.filtered_packages = app.packages.clone();
        app.has_loaded_view = true;
        app.selected = 4;
        app.cache_current_view();

        // Simulate the cached list shrinking by re-caching with fewer rows but
        // leaving `selected` at its old (now out-of-range) value.
        app.filtered_packages = make_packages(2);
        app.view_cache
            .get_mut(&AppMode::Installed)
            .unwrap()
            .filtered_packages = Some(app.filtered_packages.clone());
        app.view_cache
            .get_mut(&AppMode::Installed)
            .unwrap()
            .selected = 4;

        app.restore_cached_view(AppMode::Installed);
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn invalidate_cached_views_clears_data_but_keeps_filters() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(3);
        app.filtered_packages = app.packages.clone();
        app.has_loaded_view = true;
        app.selected_packages.insert(0);
        app.local_filter = "chrome".into();
        app.cache_current_view();

        app.invalidate_cached_views();

        assert!(!app.has_loaded_view);
        let cached = app.view_cache.get(&AppMode::Installed).unwrap();
        assert!(cached.packages.is_none());
        assert!(cached.filtered_packages.is_none());
        assert!(cached.selected_packages.is_empty());
        // Non-data UI state (filters) must survive invalidation.
        assert_eq!(cached.local_filter, "chrome");
    }

    #[test]
    fn discard_cached_view_removes_entry_entirely() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.has_loaded_view = true;
        app.cache_current_view();
        assert!(app.view_cache.contains_key(&AppMode::Installed));

        app.discard_cached_view(AppMode::Installed);

        assert!(!app.view_cache.contains_key(&AppMode::Installed));
        assert_eq!(app.restore_cached_view(AppMode::Installed), None);
    }

    // ── spinner ───────────────────────────────────────────────────────────────

    #[test]
    fn spinner_returns_valid_braille_char() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        const FRAMES: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        for tick in 0..20 {
            app.tick = tick;
            assert!(
                FRAMES.contains(&app.spinner()),
                "spinner tick={tick} returned unexpected char"
            );
        }
    }

    fn make_package(name: &str, id: &str, version: &str) -> Package {
        Package {
            name: name.to_string(),
            id: id.to_string(),
            version: version.to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: "winget".to_string(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }
    }

    #[test]
    fn spinner_cycles_every_ten_ticks() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.tick = 0;
        let first = app.spinner();
        app.tick = 10;
        assert_eq!(
            app.spinner(),
            first,
            "spinner should return to the same frame every 10 ticks"
        );
    }

    // ── apply_filter ──────────────────────────────────────────────────────────

    #[test]
    fn apply_filter_clamps_selection_when_list_shrinks() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = make_packages(5);
        app.filtered_packages = app.packages.clone();
        app.selected = 4;
        app.packages = make_packages(2);
        app.apply_filter();
        assert!(
            app.selected < 2,
            "selection should be within new list bounds"
        );
    }

    #[test]
    fn apply_filter_resets_stale_viewport_offset_when_list_shrinks() {
        // Regression: if the user was scrolled deep in a long list and a filter
        // reduced the list to fewer items, the old table_state offset would be
        // past the end of the new list, causing the selection to appear off-screen.
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        // Simulate a layout where 4 rows are visible (height=8: border*2+padding+header=4).
        app.layout.package_list.height = 8;
        // Start with 100 packages, user scrolled to the bottom (selected=95, offset=92).
        app.packages = make_packages(100);
        app.filtered_packages = app.packages.clone();
        app.selected = 95;
        *app.table_state.offset_mut() = 92;
        // Apply a local filter that reduces to only 10 packages.
        app.packages = make_packages(10);
        app.apply_filter();
        // selected should be clamped to last index = 9.
        assert_eq!(app.selected, 9, "selection should be clamped to last index");
        // The viewport offset must be ≤ selected so the selected row is visible.
        assert!(
            app.table_state.offset() <= app.selected,
            "stale viewport offset ({}) must be synced down to show selected row ({})",
            app.table_state.offset(),
            app.selected
        );
    }

    /// Packages named so that Name order is the reverse of winget's order.
    fn make_reverse_named_packages(n: usize) -> Vec<Package> {
        let mut packages = make_packages(n);
        for (i, pkg) in packages.iter_mut().enumerate() {
            pkg.name = format!("Package {}", n - i);
        }
        packages
    }

    fn marked_ids(app: &App) -> Vec<String> {
        let mut ids: Vec<String> = app
            .selected_packages
            .iter()
            .map(|&idx| app.filtered_packages[idx].id.clone())
            .collect();
        ids.sort();
        ids
    }

    #[test]
    fn apply_filter_keeps_multi_select_on_same_packages() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(3);
        app.filtered_packages = app.packages.clone();
        app.selected_packages = [0, 1, 2].iter().cloned().collect();
        app.apply_filter();
        assert_eq!(marked_ids(&app), ["Pkg.0", "Pkg.1", "Pkg.2"]);
    }

    #[test]
    fn changing_sort_keeps_cursor_on_same_package() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_reverse_named_packages(5);
        app.apply_filter();
        app.selected = 1;
        assert_eq!(app.selected_package().unwrap().id, "Pkg.1");

        app.cycle_sort(); // Name ascending reverses the list

        assert_eq!(app.sort_field, SortField::Name);
        assert_eq!(app.selected_package().unwrap().id, "Pkg.1");
        assert_eq!(app.selected, 3);
    }

    #[test]
    fn changing_sort_keeps_multi_select_on_same_packages() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_reverse_named_packages(5);
        app.apply_filter();
        app.selected_packages = [0, 3].into_iter().collect();

        app.cycle_sort();

        assert_eq!(marked_ids(&app), ["Pkg.0", "Pkg.3"]);
        assert_eq!(app.selected_packages, [4, 1].into_iter().collect());
    }

    #[test]
    fn changing_sort_keeps_mark_on_one_source_of_same_package() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(1);
        let mut other = app.packages[0].clone();
        other.source = "msstore".to_string();
        app.packages.push(other);
        app.apply_filter();
        app.selected_packages = [1].into_iter().collect();

        app.cycle_sort();

        let marked: Vec<&str> = app
            .selected_packages
            .iter()
            .map(|&idx| app.filtered_packages[idx].source.as_str())
            .collect();
        assert_eq!(marked, ["msstore"]);
    }

    #[test]
    fn local_filter_drops_marks_on_hidden_packages() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(12);
        app.apply_filter();
        app.selected_packages = [1, 2].into_iter().collect();

        app.local_filter = "Package 1".to_string(); // matches 1, 10, 11
        app.apply_filter();

        assert_eq!(marked_ids(&app), ["Pkg.1"]);
    }

    #[test]
    fn apply_filter_clamps_cursor_when_selected_package_is_hidden() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(12);
        app.apply_filter();
        app.selected = 5;

        app.local_filter = "Package 1".to_string(); // matches 1, 10, 11
        app.apply_filter();

        assert_eq!(app.selected, 2);
    }

    #[test]
    fn cycling_pin_filter_keeps_cursor_on_visible_package() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = make_packages(4);
        app.packages[0].pin_state = PinState::Pinned;
        app.packages[2].pin_state = PinState::Pinned;
        app.apply_filter();
        app.selected = 2;

        app.cycle_pin_filter(); // Pinned only: Pkg.0, Pkg.2

        assert_eq!(app.selected_package().unwrap().id, "Pkg.2");
    }

    #[test]
    fn apply_filter_backfills_source_when_server_omits_it() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.source_filter = SourceFilter::Winget;
        app.packages = vec![Package {
            name: "Pkg One".to_string(),
            id: "Pkg.One".to_string(),
            version: "1.0.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: String::new(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.apply_filter();

        assert_eq!(app.filtered_packages[0].source, "winget");
    }

    #[test]
    fn apply_filter_no_sort_preserves_order() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("Zebra", "Z.Zebra", "1.0"),
            make_package("Apple", "A.Apple", "2.0"),
        ];
        app.apply_filter();
        assert_eq!(app.filtered_packages[0].name, "Zebra");
        assert_eq!(app.filtered_packages[1].name, "Apple");
    }

    #[test]
    fn apply_filter_sort_by_name_asc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("Zebra", "Z.Zebra", "1.0"),
            make_package("Apple", "A.Apple", "2.0"),
            make_package("Mango", "M.Mango", "1.5"),
        ];
        app.sort_field = crate::models::SortField::Name;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        let names: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["Apple", "Mango", "Zebra"]);
    }

    #[test]
    fn apply_filter_sort_by_name_desc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("Zebra", "Z.Zebra", "1.0"),
            make_package("Apple", "A.Apple", "2.0"),
            make_package("Mango", "M.Mango", "1.5"),
        ];
        app.sort_field = crate::models::SortField::Name;
        app.sort_dir = crate::models::SortDir::Desc;
        app.apply_filter();
        let names: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["Zebra", "Mango", "Apple"]);
    }

    #[test]
    fn apply_filter_sort_by_id_asc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("Z App", "Z.App", "1.0"),
            make_package("A App", "A.App", "1.0"),
        ];
        app.sort_field = crate::models::SortField::Id;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        assert_eq!(app.filtered_packages[0].id, "A.App");
        assert_eq!(app.filtered_packages[1].id, "Z.App");
    }

    #[test]
    fn apply_filter_sort_by_id_desc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("A App", "A.App", "1.0"),
            make_package("Z App", "Z.App", "1.0"),
            make_package("M App", "M.App", "1.0"),
        ];
        app.sort_field = crate::models::SortField::Id;
        app.sort_dir = crate::models::SortDir::Desc;
        app.apply_filter();
        assert_eq!(app.filtered_packages[0].id, "Z.App");
        assert_eq!(app.filtered_packages[1].id, "M.App");
        assert_eq!(app.filtered_packages[2].id, "A.App");
    }

    #[test]
    fn apply_filter_sort_by_version_asc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("B", "B.B", "2.0"),
            make_package("A", "A.A", "1.0"),
            make_package("C", "C.C", "3.0"),
        ];
        app.sort_field = crate::models::SortField::Version;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        let versions: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.version.as_str())
            .collect();
        assert_eq!(versions, ["1.0", "2.0", "3.0"]);
    }

    #[test]
    fn apply_filter_sort_by_publisher_asc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        let mut first = make_package("Z Publisher", "Z.App", "1.0");
        first.publisher = "Zeta Inc".to_string();
        let mut second = make_package("A Publisher", "A.App", "1.0");
        second.publisher = "Acme Corp".to_string();
        app.packages = vec![first, second];
        app.sort_field = crate::models::SortField::Publisher;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        assert_eq!(app.filtered_packages[0].publisher, "Acme Corp");
        assert_eq!(app.filtered_packages[1].publisher, "Zeta Inc");
    }

    #[test]
    fn search_view_does_not_keep_unavailable_publisher_or_size_sort() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Search;
        app.sort_field = crate::models::SortField::Publisher;
        app.sort_dir = crate::models::SortDir::Desc;

        app.apply_filter();

        assert_eq!(app.sort_field, crate::models::SortField::None);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
    }

    #[test]
    fn apply_filter_sort_by_size_uses_numeric_values_and_keeps_unknowns_last() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        let mut smaller = make_package("Small", "Small.App", "1.0");
        smaller.size = "950 MiB".to_string();
        let mut larger = make_package("Large", "Large.App", "1.0");
        larger.size = "1.2 GiB".to_string();
        let unknown = make_package("Unknown", "Unknown.App", "1.0");
        app.packages = vec![larger, unknown, smaller];
        app.sort_field = crate::models::SortField::Size;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        let sizes: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.size.as_str())
            .collect();
        assert_eq!(sizes, ["950 MiB", "1.2 GiB", ""]);

        app.sort_dir = crate::models::SortDir::Desc;
        app.apply_filter();
        let sizes: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.size.as_str())
            .collect();
        assert_eq!(sizes, ["1.2 GiB", "950 MiB", ""]);
    }

    fn dated(name: &str, date: &str) -> Package {
        let mut pkg = make_package(name, &format!("{name}.App"), "1.0");
        pkg.install_date = date.to_string();
        pkg
    }

    fn listed_names(app: &App) -> Vec<&str> {
        app.filtered_packages
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }

    #[test]
    fn apply_filter_sort_by_install_date_keeps_unknowns_last() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            dated("Mid", "2024-03-15"),
            dated("Unknown", ""),
            dated("Old", "2019-12-31"),
            dated("New", "2025-01-02"),
        ];
        app.sort_field = SortField::InstallDate;
        app.sort_dir = SortDir::Asc;
        app.apply_filter();
        assert_eq!(listed_names(&app), ["Old", "Mid", "New", "Unknown"]);

        app.sort_dir = SortDir::Desc;
        app.apply_filter();
        assert_eq!(listed_names(&app), ["New", "Mid", "Old", "Unknown"]);
    }

    #[test]
    fn cycle_sort_reaches_install_date_only_in_installed_view() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.sort_field = SortField::Size;
        app.sort_dir = SortDir::Desc;
        app.cycle_sort();
        assert_eq!(
            (app.sort_field, app.sort_dir),
            (SortField::InstallDate, SortDir::Asc)
        );
        assert_eq!(app.status_message, "Sort: Installed ↑");
        app.cycle_sort();
        assert_eq!(
            (app.sort_field, app.sort_dir),
            (SortField::InstallDate, SortDir::Desc)
        );
        app.cycle_sort();
        assert_eq!(app.sort_field, SortField::None);

        app.mode = AppMode::Upgrades;
        app.sort_field = SortField::Size;
        app.sort_dir = SortDir::Desc;
        app.cycle_sort();
        assert_eq!(app.sort_field, SortField::None);

        app.mode = AppMode::Search;
        app.sort_field = SortField::Version;
        app.sort_dir = SortDir::Desc;
        app.cycle_sort();
        assert_eq!(app.sort_field, SortField::None);
    }

    #[test]
    fn install_date_sort_is_dropped_outside_installed_view() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Upgrades;
        app.sort_field = SortField::InstallDate;
        app.sort_dir = SortDir::Desc;
        app.apply_filter();
        assert_eq!(
            (app.sort_field, app.sort_dir),
            (SortField::None, SortDir::Asc)
        );
    }

    fn published(name: &str, publisher: &str) -> Package {
        let mut pkg = make_package(name, &format!("{name}.App"), "1.0");
        pkg.publisher = publisher.to_string();
        pkg
    }

    #[test]
    fn group_by_publisher_clusters_and_keeps_sort_within_groups() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            published("Zed", "Microsoft"),
            published("Nameless", ""),
            published("Git", "The Git Development Community"),
            published("Code", "microsoft"),
            published("Edge", "Microsoft"),
        ];
        app.sort_field = SortField::Name;
        app.sort_dir = SortDir::Asc;
        app.group_by_publisher = true;
        app.apply_filter();
        assert_eq!(
            listed_names(&app),
            ["Code", "Edge", "Zed", "Git", "Nameless"],
            "publishers group case-insensitively, unknown publisher last"
        );

        app.sort_dir = SortDir::Desc;
        app.apply_filter();
        assert_eq!(
            listed_names(&app),
            ["Zed", "Edge", "Code", "Git", "Nameless"]
        );
    }

    #[test]
    fn group_by_publisher_follows_descending_publisher_sort() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            published("A", "Alpha"),
            published("Nameless", ""),
            published("Z", "Zeta"),
        ];
        app.sort_field = SortField::Publisher;
        app.sort_dir = SortDir::Desc;
        app.group_by_publisher = true;
        app.apply_filter();
        assert_eq!(listed_names(&app), ["Z", "A", "Nameless"]);
    }

    #[test]
    fn group_by_publisher_is_ignored_in_search_view() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Search;
        app.packages = vec![published("B", "Zeta"), published("A", "Alpha")];
        app.group_by_publisher = true;
        app.apply_filter();
        assert_eq!(listed_names(&app), ["B", "A"]);
    }

    #[test]
    fn apply_filter_sort_by_version_numeric_multi_digit() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("A", "A.A", "10.0"),
            make_package("B", "B.B", "2.0"),
            make_package("C", "C.C", "1.9"),
        ];
        app.sort_field = crate::models::SortField::Version;
        app.sort_dir = crate::models::SortDir::Asc;
        app.apply_filter();
        let versions: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.version.as_str())
            .collect();
        assert_eq!(versions, ["1.9", "2.0", "10.0"]);
    }

    #[test]
    fn apply_filter_sort_by_version_desc() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.packages = vec![
            make_package("A", "A.A", "1.9"),
            make_package("B", "B.B", "10.0"),
            make_package("C", "C.C", "2.0"),
        ];
        app.sort_field = crate::models::SortField::Version;
        app.sort_dir = crate::models::SortDir::Desc;
        app.apply_filter();
        let versions: Vec<&str> = app
            .filtered_packages
            .iter()
            .map(|p| p.version.as_str())
            .collect();
        assert_eq!(versions, ["10.0", "2.0", "1.9"]);
    }

    #[test]
    fn local_filter_narrows_installed_list_by_name_substring() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            make_package("Visual Studio Code", "Microsoft.VisualStudioCode", "1.0"),
            make_package("Google Chrome", "Google.Chrome", "120.0"),
            make_package("VLC Media Player", "VideoLAN.VLC", "3.0"),
        ];
        app.local_filter = "vis".to_string();
        app.apply_filter();

        assert_eq!(app.filtered_packages.len(), 1);
        assert_eq!(app.filtered_packages[0].id, "Microsoft.VisualStudioCode");
    }

    #[test]
    fn local_filter_is_case_insensitive_and_matches_id() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            make_package("Google Chrome", "Google.Chrome", "120.0"),
            make_package("Signal", "OpenWhisperSystems.Signal", "7.0"),
        ];
        app.local_filter = "WHISPER".to_string();
        app.apply_filter();

        assert_eq!(app.filtered_packages.len(), 1);
        assert_eq!(app.filtered_packages[0].id, "OpenWhisperSystems.Signal");
    }

    #[test]
    fn local_filter_is_ignored_in_search_mode() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Search;
        app.packages = vec![
            make_package("Google Chrome", "Google.Chrome", "120.0"),
            make_package("Mozilla Firefox", "Mozilla.Firefox", "115.0"),
        ];
        app.local_filter = "chrome".to_string();
        app.apply_filter();

        assert_eq!(app.filtered_packages.len(), 2);
    }

    #[test]
    fn apply_filter_pinned_only_keeps_pinned_packages() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        let mut pinned = make_package("Pinned", "Pinned.App", "1.0");
        pinned.pin_state = PinState::Pinned;
        let unpinned = make_package("Regular", "Regular.App", "1.0");
        app.mode = AppMode::Installed;
        app.pin_filter = PinFilter::PinnedOnly;
        app.packages = vec![pinned, unpinned];
        app.apply_filter();
        assert_eq!(app.filtered_packages.len(), 1);
        assert_eq!(app.filtered_packages[0].id, "Pinned.App");
    }

    #[test]
    fn apply_filter_unpinned_only_excludes_pinned() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        let mut pinned = make_package("Pinned", "Pinned.App", "1.0");
        pinned.pin_state = PinState::Blocking;
        let unpinned = make_package("Regular", "Regular.App", "1.0");
        app.mode = AppMode::Installed;
        app.pin_filter = PinFilter::UnpinnedOnly;
        app.packages = vec![pinned, unpinned];
        app.apply_filter();
        assert_eq!(app.filtered_packages.len(), 1);
        assert_eq!(app.filtered_packages[0].id, "Regular.App");
    }

    #[test]
    fn cycle_pin_filter_updates_state() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        assert_eq!(app.pin_filter, PinFilter::All);
        app.cycle_pin_filter();
        assert_eq!(app.pin_filter, PinFilter::PinnedOnly);
        app.cycle_pin_filter();
        assert_eq!(app.pin_filter, PinFilter::UnpinnedOnly);
    }

    // ── annotate_pins ──────────────────────────────────────────────────────

    #[test]
    fn annotate_pins_applies_matching_pin_state() {
        let mut packages = vec![
            make_package("Chrome", "Google.Chrome", "120.0"),
            make_package("VS Code", "Microsoft.VisualStudioCode", "1.95"),
        ];
        let pins = vec![PackagePin {
            id: "Google.Chrome".to_string(),
            pin_state: PinState::Blocking,
        }];
        App::annotate_pins(&mut packages, pins);
        assert_eq!(packages[0].pin_state, PinState::Blocking);
        assert_eq!(packages[1].pin_state, PinState::None);
    }

    #[test]
    fn annotate_pins_unmatched_pin_is_ignored() {
        let mut packages = vec![make_package("Chrome", "Google.Chrome", "120.0")];
        let pins = vec![PackagePin {
            id: "NoSuch.Id".to_string(),
            pin_state: PinState::Pinned,
        }];
        App::annotate_pins(&mut packages, pins);
        assert_eq!(packages[0].pin_state, PinState::None);
    }

    #[test]
    fn annotate_pins_empty_pins_leaves_packages_unchanged() {
        let mut packages = vec![make_package("Chrome", "Google.Chrome", "120.0")];
        App::annotate_pins(&mut packages, vec![]);
        assert_eq!(packages[0].pin_state, PinState::None);
    }

    // ── size_key ──────────────────────────────────────────────────────────────

    #[test]
    fn size_key_parses_kib() {
        assert_eq!(size_key("512 KiB"), 512 * 1024);
    }

    #[test]
    fn size_key_parses_mib() {
        assert_eq!(size_key("1.5 MiB"), (1.5 * 1024.0 * 1024.0) as u64);
    }

    #[test]
    fn size_key_parses_gib() {
        assert_eq!(size_key("2 GiB"), 2 * 1024 * 1024 * 1024);
    }

    #[test]
    fn size_key_empty_string_returns_zero() {
        assert_eq!(size_key(""), 0);
    }

    #[test]
    fn size_key_missing_unit_separator_returns_zero() {
        assert_eq!(size_key("1024"), 0);
    }

    #[test]
    fn size_key_unknown_unit_returns_zero() {
        assert_eq!(size_key("5 TiB"), 0);
    }

    #[test]
    fn size_key_non_numeric_amount_returns_zero() {
        assert_eq!(size_key("abc MiB"), 0);
    }

    // ── compare_versions ─────────────────────────────────────────────────────

    #[test]
    fn compare_versions_numeric_beats_lexicographic() {
        assert_eq!(compare_versions("2.0", "10.0"), std::cmp::Ordering::Less);
        assert_eq!(compare_versions("1.9", "1.10"), std::cmp::Ordering::Less);
    }

    #[test]
    fn compare_versions_equal() {
        assert_eq!(
            compare_versions("1.2.3", "1.2.3"),
            std::cmp::Ordering::Equal
        );
    }

    #[test]
    fn compare_versions_windows_quad() {
        assert_eq!(
            compare_versions("10.0.19041.0", "10.0.22621.0"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn compare_versions_text_suffixes_sort_lexicographically() {
        assert_eq!(
            compare_versions("1.0-beta", "1.0-rc"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn compare_versions_prerelease_beats_older_minor() {
        // "1.0-beta" splits as [1, 0-beta]; "1.0" splits as [1, 0]
        // "0-beta" has no numeric part so it compares as text; "0" is numeric.
        // The key point: a prerelease suffix should not break the numeric comparison
        // between the leading segment, so "2.0-beta" still beats "1.9".
        assert_eq!(
            compare_versions("2.0-beta", "1.9"),
            std::cmp::Ordering::Greater
        );
    }

    #[test]
    fn compare_versions_build_metadata_separator() {
        // Build metadata delimited by '+' — version_key splits on '+' as well.
        // "1.0+20240101" => [1, 0, 20240101]; "1.0+20230101" => [1, 0, 20230101]
        assert_eq!(
            compare_versions("1.0+20240101", "1.0+20230101"),
            std::cmp::Ordering::Greater
        );
    }

    // ── version_key ──────────────────────────────────────────────────────────

    #[test]
    fn version_key_splits_on_dot_dash_and_plus() {
        let key = version_key("1.2-3+4");
        assert_eq!(key.len(), 4);
        assert_eq!(key[0].num, Some(1));
        assert_eq!(key[1].num, Some(2));
        assert_eq!(key[2].num, Some(3));
        assert_eq!(key[3].num, Some(4));
    }

    #[test]
    fn version_key_empty_string_yields_single_unparsed_part() {
        // "".split(...) yields one empty segment, not zero segments.
        let key = version_key("");
        assert_eq!(key.len(), 1);
        assert_eq!(key[0].num, None);
        assert_eq!(key[0].src, "");
    }

    #[test]
    fn version_key_non_numeric_segment_keeps_src_and_no_num() {
        let key = version_key("beta");
        assert_eq!(key.len(), 1);
        assert_eq!(key[0].num, None);
        assert_eq!(key[0].src, "beta");
    }

    #[test]
    fn version_key_mixed_numeric_and_text_segments() {
        let key = version_key("1.0-rc1");
        assert_eq!(key[0].num, Some(1));
        assert_eq!(key[1].num, Some(0));
        // "rc1" doesn't parse as a plain u64, so it falls back to text.
        assert_eq!(key[2].num, None);
        assert_eq!(key[2].src, "rc1");
    }

    #[test]
    fn version_key_equal_strings_produce_equal_keys() {
        assert_eq!(version_key("1.2.3"), version_key("1.2.3"));
    }

    #[test]
    fn local_filter_returns_empty_when_no_match() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.packages = vec![
            make_package("Google Chrome", "Google.Chrome", "120.0"),
            make_package("Mozilla Firefox", "Mozilla.Firefox", "115.0"),
        ];
        app.local_filter = "xyzzy".to_string();
        app.apply_filter();
        assert!(
            app.filtered_packages.is_empty(),
            "filter matching nothing should yield an empty list"
        );
        assert_eq!(app.selected, 0, "selection should clamp to 0 on empty list");
    }

    // ── process_messages ──────────────────────────────────────────────────────

    #[test]
    fn process_messages_error_clears_loading_and_post_refresh_status() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.loading = true;
        app.post_refresh_status = Some("Upgrading Foo — done".to_string());
        app.message_tx
            .send(AppMessage::Error("network timeout".to_string()))
            .unwrap();
        app.process_messages();
        assert!(!app.loading, "loading flag should be cleared by an error");
        assert!(
            app.post_refresh_status.is_none(),
            "post_refresh_status should be cleared by an error"
        );
    }

    #[tokio::test]
    async fn process_messages_operation_complete_single_op_invalidates_cache() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        // Pre-populate the detail cache
        app.detail_cache.insert(
            "Google.Chrome".to_string(),
            PackageDetail {
                id: "Google.Chrome".to_string(),
                name: "Google Chrome".to_string(),
                version: "131.0".to_string(),
                ..PackageDetail::default()
            },
        );
        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Upgrade {
                    id: "Google.Chrome".to_string(),
                    scope: crate::models::InstallScope::Unknown,
                },
                success: true,
                message: String::new(),
            }))
            .unwrap();
        app.process_messages();
        assert!(
            !app.detail_cache.contains_key("Google.Chrome"),
            "detail cache should be invalidated after a successful upgrade"
        );
    }

    #[test]
    fn process_messages_operation_complete_failure_no_refresh() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Install {
                    id: "7zip.7zip".to_string(),
                    version: None,
                },
                success: false,
                message: "Access denied".to_string(),
            }))
            .unwrap();
        app.process_messages();
        assert!(
            app.status_message.contains("failed"),
            "failed status should be reported"
        );
        assert!(
            app.status_message.contains("Access denied"),
            "status should include the failure message"
        );
        assert!(
            !app.loading,
            "loading should be false after a failed operation"
        );
        assert!(
            app.post_refresh_status.is_none(),
            "no refresh should be triggered after a failed single-op"
        );
    }

    #[tokio::test]
    async fn process_messages_operation_complete_success_sets_post_refresh_status() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Pin {
                    id: "7zip.7zip".to_string(),
                },
                success: true,
                message: "Pin added successfully".to_string(),
            }))
            .unwrap();
        app.process_messages();
        // A successful mutation sets post_refresh_status and triggers a reload
        assert!(
            app.post_refresh_status.is_some(),
            "post_refresh_status should be set after a successful operation"
        );
        assert!(
            app.post_refresh_status
                .as_ref()
                .unwrap()
                .contains("Pin added successfully"),
            "post_refresh_status should contain the operation message"
        );
    }

    #[tokio::test]
    async fn process_messages_operation_complete_unpin_invalidates_cache() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_cache.insert(
            "7zip.7zip".to_string(),
            PackageDetail {
                id: "7zip.7zip".to_string(),
                name: "7-Zip".to_string(),
                version: "24.0".to_string(),
                ..PackageDetail::default()
            },
        );
        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Unpin {
                    id: "7zip.7zip".to_string(),
                },
                success: true,
                message: String::new(),
            }))
            .unwrap();
        app.process_messages();
        assert!(
            !app.detail_cache.contains_key("7zip.7zip"),
            "detail cache should be invalidated after unpin"
        );
    }

    #[test]
    fn process_messages_error_sets_status() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_loading = true;
        app.message_tx
            .send(AppMessage::Error("something broke".to_string()))
            .unwrap();
        app.process_messages();
        assert!(
            app.status_message.contains("something broke"),
            "status should contain the error text"
        );
        assert!(
            !app.detail_loading,
            "detail loading should stop after an error"
        );
    }

    #[test]
    fn process_messages_status_update() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.message_tx
            .send(AppMessage::StatusUpdate("hello".to_string()))
            .unwrap();
        app.process_messages();
        assert_eq!(app.status_message, "hello");
    }

    #[tokio::test]
    async fn process_messages_batch_upgrade_completion_clears_multi_select() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.selected_packages = [0usize, 1usize].into_iter().collect();
        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::BatchUpgrade {
                    packages: vec![
                        crate::models::UpgradeTarget {
                            id: "Pkg.One".into(),
                            scope: crate::models::InstallScope::Unknown,
                        },
                        crate::models::UpgradeTarget {
                            id: "Pkg.Two".into(),
                            scope: crate::models::InstallScope::Unknown,
                        },
                    ],
                },
                success: true,
                message: "done".into(),
            }))
            .unwrap();

        app.process_messages();

        assert!(app.selected_packages.is_empty());
        assert!(app.status_message.contains("done"));
    }

    #[tokio::test]
    async fn process_messages_packages_loaded_updates_list() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.view_generation = 1;
        let pkgs = make_packages(3);
        app.message_tx
            .send(AppMessage::PackagesLoaded {
                generation: 1,
                packages: pkgs,
            })
            .unwrap();
        app.process_messages();
        assert_eq!(app.filtered_packages.len(), 3);
        assert!(!app.loading);
    }

    #[tokio::test]
    async fn process_messages_packages_loaded_preserves_post_refresh_status() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.view_generation = 1;
        app.post_refresh_status = Some("Pinning 7zip.7zip — Pin added successfully".into());
        app.message_tx
            .send(AppMessage::PackagesLoaded {
                generation: 1,
                packages: Vec::new(),
            })
            .unwrap();

        app.process_messages();

        assert_eq!(
            app.status_message,
            "Pinning 7zip.7zip — Pin added successfully"
        );
        assert!(app.post_refresh_status.is_none());
    }

    #[test]
    fn export_list_csv_empty_list_returns_error() {
        let spy = SpyBackend::new();
        let app = make_app(spy as Arc<dyn WingetBackend>);
        assert!(app.export_list_csv().is_err());
    }

    #[test]
    fn write_csv_installed_uses_four_column_header() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Installed;
        app.filtered_packages = make_packages(1);

        let mut buf = Vec::new();
        app.write_csv(&mut buf, false).unwrap();

        let content = String::from_utf8(buf).unwrap();
        assert!(content.starts_with("Name,Id,Version,Source,Publisher,EstimatedSize\n"));
    }

    #[test]
    fn write_csv_upgrades_uses_five_column_header() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.mode = AppMode::Upgrades;
        app.filtered_packages = make_packages(1);

        let mut buf = Vec::new();
        app.write_csv(&mut buf, true).unwrap();

        let content = String::from_utf8(buf).unwrap();
        assert!(content
            .starts_with("Name,Id,Version,Source,Publisher,EstimatedSize,AvailableVersion\n"));
    }

    #[test]
    fn write_csv_quotes_commas_and_embedded_quotes() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.filtered_packages = vec![Package {
            name: "App, \"Pro\"".to_string(),
            id: "App.Pro".to_string(),
            version: "1.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: "winget".to_string(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        let mut buf = Vec::new();
        app.write_csv(&mut buf, false).unwrap();

        let content = String::from_utf8(buf).unwrap();
        assert!(content.contains("\"App, \"\"Pro\"\"\""));
    }

    #[test]
    fn write_csv_row_count_matches_package_count() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.filtered_packages = make_packages(5);

        let mut buf = Vec::new();
        app.write_csv(&mut buf, false).unwrap();

        let content = String::from_utf8(buf).unwrap();
        assert_eq!(content.lines().count(), 6);
    }

    #[test]
    fn process_messages_stale_packages_discarded() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.view_generation = 2;
        let pkgs = make_packages(3);
        app.message_tx
            .send(AppMessage::PackagesLoaded {
                generation: 1,
                packages: pkgs,
            })
            .unwrap();
        app.process_messages();
        assert!(
            app.filtered_packages.is_empty(),
            "stale packages should not update the list"
        );
    }

    #[test]
    fn process_messages_detail_loaded_updates_detail() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_generation = 1;
        let detail = PackageDetail {
            id: "Google.Chrome".to_string(),
            name: "Google Chrome".to_string(),
            version: "132.0".to_string(),
            ..PackageDetail::default()
        };
        app.message_tx
            .send(AppMessage::DetailLoaded {
                generation: 1,
                detail,
            })
            .unwrap();
        app.process_messages();
        let loaded = app.detail.as_ref().expect("detail should be set");
        assert_eq!(loaded.id, "Google.Chrome");
        assert!(!app.detail_loading);
    }

    #[test]
    fn sparse_detail_gets_fallback_description() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_generation = 1;
        app.detail = Some(PackageDetail {
            id: "ARP\\Machine\\X64\\Steam App 3065800".to_string(),
            name: "Marathon".to_string(),
            version: "Unknown".to_string(),
            source: "local".to_string(),
            ..PackageDetail::default()
        });
        app.message_tx
            .send(AppMessage::DetailLoaded {
                generation: 1,
                detail: PackageDetail::default(),
            })
            .unwrap();
        app.process_messages();
        let loaded = app.detail.as_ref().expect("detail should be set");
        assert!(
            loaded
                .description
                .contains("Additional metadata is not available"),
            "sparse details should explain why rich metadata is missing"
        );
    }

    #[test]
    fn process_messages_detail_loaded_preserves_installed_version() {
        // Issue #146: winget show returns the latest manifest version, but the
        // detail pane should show the installed version from the package list.
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_generation = 1;
        app.mode = AppMode::Upgrades;
        // Package list has installed version 0.96.0
        app.filtered_packages = vec![Package {
            id: "Microsoft.PowerToys".to_string(),
            name: "PowerToys".to_string(),
            version: "0.96.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: "winget".to_string(),
            available_version: "0.98.1".to_string(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];
        // winget show returns the latest manifest version 0.98.1
        let detail = PackageDetail {
            id: "Microsoft.PowerToys".to_string(),
            name: "PowerToys".to_string(),
            version: "0.98.1".to_string(),
            publisher: "Microsoft".to_string(),
            ..PackageDetail::default()
        };
        app.message_tx
            .send(AppMessage::DetailLoaded {
                generation: 1,
                detail,
            })
            .unwrap();
        app.process_messages();
        let loaded = app.detail.as_ref().expect("detail should be set");
        assert_eq!(
            loaded.version, "0.96.0",
            "detail should show installed version, not manifest version"
        );
        assert_eq!(loaded.publisher, "Microsoft");
    }

    #[test]
    fn process_messages_stale_detail_discarded() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_generation = 3;
        let detail = PackageDetail {
            id: "Old.Package".to_string(),
            ..PackageDetail::default()
        };
        app.message_tx
            .send(AppMessage::DetailLoaded {
                generation: 2,
                detail,
            })
            .unwrap();
        app.process_messages();
        assert!(app.detail.is_none(), "stale detail should not be displayed");
    }

    // ── FocusZone ────────────────────────────────────────────────────────────

    #[test]
    fn focus_zone_toggle_list_to_detail() {
        assert_eq!(FocusZone::PackageList.toggle(), FocusZone::DetailPanel);
    }

    #[test]
    fn focus_zone_toggle_detail_to_list() {
        assert_eq!(FocusZone::DetailPanel.toggle(), FocusZone::PackageList);
    }

    #[test]
    fn focus_zone_toggle_is_involution() {
        let zone = FocusZone::PackageList;
        assert_eq!(zone.toggle().toggle(), zone);
    }

    // ── cycle_sort ────────────────────────────────────────────────────────────

    #[test]
    fn cycle_sort_progresses_through_all_states() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::Name);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::Id);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::Version);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::Publisher);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::Size);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::InstallDate);
        assert_eq!(app.sort_dir, crate::models::SortDir::Asc);
        app.cycle_sort();
        assert_eq!(app.sort_dir, crate::models::SortDir::Desc);
        app.cycle_sort();
        assert_eq!(app.sort_field, crate::models::SortField::None);
    }

    // ── scroll_detail ─────────────────────────────────────────────────────────

    #[test]
    fn scroll_detail_forward_clamps_at_max() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.layout.detail_panel.height = 10;
        app.detail_content_lines = 20;
        app.detail_scroll = 0;
        app.scroll_detail(100);
        assert_eq!(app.detail_scroll, 13);
    }

    #[test]
    fn scroll_detail_backward_clamps_at_zero() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.layout.detail_panel.height = 10;
        app.detail_content_lines = 20;
        app.detail_scroll = 5;
        app.scroll_detail(-100);
        assert_eq!(app.detail_scroll, 0);
    }

    #[test]
    fn scroll_detail_with_short_content_stays_at_zero() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.layout.detail_panel.height = 20;
        app.detail_content_lines = 5;
        app.detail_scroll = 0;
        app.scroll_detail(10);
        assert_eq!(app.detail_scroll, 0);
    }

    // ── detail_cache ──────────────────────────────────────────────────────────

    #[test]
    fn detail_loaded_is_cached() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_generation = 1;
        let detail = PackageDetail {
            id: "Google.Chrome".to_string(),
            name: "Google Chrome".to_string(),
            version: "132.0".to_string(),
            ..PackageDetail::default()
        };
        app.message_tx
            .send(AppMessage::DetailLoaded {
                generation: 1,
                detail,
            })
            .unwrap();
        app.process_messages();
        assert!(app.detail_cache.contains_key("Google.Chrome"));
    }

    // ── load_detail: ARP / MSIX / locally-sourced stubs ──────────────────────

    #[test]
    fn load_detail_arp_id_creates_local_stub_without_backend_call() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let arp_id = "ARP\\Machine\\X64\\Git_is1";
        // Pre-populate filtered_packages so load_detail can build the stub
        app.filtered_packages = vec![Package {
            id: arp_id.to_string(),
            name: "Git".to_string(),
            version: "2.43.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: String::new(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.load_detail(arp_id);

        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for ARP packages"
        );
        assert!(
            !app.detail_loading,
            "should not be loading for ARP packages"
        );
        let detail = app
            .detail
            .as_ref()
            .expect("detail should be set to local stub");
        assert_eq!(detail.id, arp_id);
        assert_eq!(detail.name, "Git");
        assert!(
            detail.description.contains("Add/Remove Programs"),
            "ARP stub description should mention the registry source"
        );
    }

    #[test]
    fn load_detail_msix_id_creates_local_stub_without_backend_call() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let msix_id = "MSIX\\bsky.app-C52C8C38_1.0.0.0_neutral__zpdnekdrzrea0";
        app.filtered_packages = vec![Package {
            id: msix_id.to_string(),
            name: "Bluesky".to_string(),
            version: "1.0.0.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: String::new(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.load_detail(msix_id);

        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for MSIX packages"
        );
        assert!(!app.detail_loading);
        let detail = app
            .detail
            .as_ref()
            .expect("detail should be set to local stub");
        assert_eq!(detail.id, msix_id);
        assert!(
            detail.description.contains("MSIX"),
            "MSIX stub description should mention MSIX"
        );
    }

    #[test]
    fn load_detail_truncated_id_creates_local_stub_without_backend_call() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        // Plain winget truncation (not ARP/MSIX) — e.g. a long community package ID
        let truncated_id = "Microsoft.Sysinternals.R...";
        app.filtered_packages = vec![Package {
            id: truncated_id.to_string(),
            name: "Sysinternals Suite".to_string(),
            version: "2024.01.01".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: "winget".to_string(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.load_detail(truncated_id);

        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for packages with truncated IDs"
        );
        assert!(
            !app.detail_loading,
            "detail_loading should be false for truncated-ID stub"
        );
        let detail = app
            .detail
            .as_ref()
            .expect("detail should be populated with a local stub");
        assert_eq!(detail.id, truncated_id);
        assert_eq!(detail.name, "Sysinternals Suite");
        assert!(
            detail.description.contains("truncated"),
            "stub description should mention that the ID was truncated"
        );
        assert!(
            app.detail_cache.contains_key(truncated_id),
            "stub should be cached to avoid rebuilding on subsequent calls"
        );
    }

    #[test]
    fn load_detail_empty_source_creates_local_stub_without_backend_call() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let id = "LocalApp.Unlisted";
        // A package with an empty source is treated as locally installed
        app.filtered_packages = vec![Package {
            id: id.to_string(),
            name: "Unlisted App".to_string(),
            version: "3.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: String::new(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.load_detail(id);

        assert!(
            spy.show_calls().is_empty(),
            "winget show must not be called for locally-installed (no source) packages"
        );
        assert!(!app.detail_loading);
        let detail = app
            .detail
            .as_ref()
            .expect("detail should be set for local package");
        assert_eq!(detail.source, "local", "stub should set source to 'local'");
    }

    #[test]
    fn load_detail_local_stub_is_cached() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let arp_id = "ARP\\Machine\\X64\\SomeApp";
        app.filtered_packages = vec![Package {
            id: arp_id.to_string(),
            name: "Some App".to_string(),
            version: "1.0".to_string(),
            publisher: String::new(),
            size: String::new(),
            install_date: String::new(),
            source: String::new(),
            available_version: String::new(),
            install_scope: Default::default(),
            pin_state: PinState::None,
        }];

        app.load_detail(arp_id);

        assert!(
            app.detail_cache.contains_key(arp_id),
            "local stub should be cached so a second call skips the stub-building logic"
        );
    }

    // ── OperationComplete: detail cache invalidation ───────────────────────────

    #[tokio::test]
    async fn operation_complete_upgrade_invalidates_detail_cache() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_cache.insert(
            "Google.Chrome".to_string(),
            PackageDetail {
                id: "Google.Chrome".to_string(),
                name: "Google Chrome".to_string(),
                version: "131.0".to_string(),
                ..PackageDetail::default()
            },
        );

        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Upgrade {
                    id: "Google.Chrome".to_string(),
                    scope: crate::models::InstallScope::Unknown,
                },
                success: true,
                message: "Successfully upgraded".to_string(),
            }))
            .unwrap();
        app.process_messages();

        assert!(
            !app.detail_cache.contains_key("Google.Chrome"),
            "detail cache should be invalidated after a successful upgrade"
        );
    }

    #[tokio::test]
    async fn operation_complete_pin_invalidates_detail_cache() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.detail_cache.insert(
            "Microsoft.VisualStudioCode".to_string(),
            PackageDetail {
                id: "Microsoft.VisualStudioCode".to_string(),
                ..PackageDetail::default()
            },
        );

        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Pin {
                    id: "Microsoft.VisualStudioCode".to_string(),
                },
                success: true,
                message: "Pin added".to_string(),
            }))
            .unwrap();
        app.process_messages();

        assert!(
            !app.detail_cache.contains_key("Microsoft.VisualStudioCode"),
            "detail cache should be invalidated after pinning a package"
        );
    }

    #[test]
    fn operation_complete_failed_single_op_sets_status_and_does_not_refresh() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.loading = true;

        app.message_tx
            .send(AppMessage::OperationComplete(OpResult {
                operation: Operation::Uninstall {
                    id: "Pkg.ToRemove".to_string(),
                    source: None,
                    scope: crate::models::InstallScope::Unknown,
                },
                success: false,
                message: "Access is denied".to_string(),
            }))
            .unwrap();
        app.process_messages();

        assert!(
            app.status_message.contains("Access is denied"),
            "failed operation status should include the error message"
        );
        assert!(
            app.post_refresh_status.is_none(),
            "a failed single-package operation should not queue a post-refresh status"
        );
    }

    #[test]
    fn load_detail_uses_cache_on_second_call() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy.clone() as Arc<dyn WingetBackend>);
        let cached = PackageDetail {
            id: "Google.Chrome".to_string(),
            name: "Google Chrome".to_string(),
            version: "132.0".to_string(),
            publisher: "Google LLC".to_string(),
            ..PackageDetail::default()
        };
        app.detail_cache.insert("Google.Chrome".to_string(), cached);
        let calls_before = spy.show_calls().len();
        app.load_detail("Google.Chrome");
        assert_eq!(spy.show_calls().len(), calls_before);
        assert_eq!(app.detail.as_ref().unwrap().name, "Google Chrome");
        assert!(!app.detail_loading);
    }

    // ── csv_escape ────────────────────────────────────────────────────────────

    #[test]
    fn csv_escape_plain_string_is_unchanged() {
        assert_eq!(csv_escape("Google.Chrome"), "Google.Chrome");
    }

    #[test]
    fn csv_escape_string_with_comma_is_quoted() {
        assert_eq!(csv_escape("Foo, Bar"), "\"Foo, Bar\"");
    }

    #[test]
    fn csv_escape_embedded_quote_is_doubled() {
        assert_eq!(csv_escape("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn csv_escape_newline_triggers_quoting() {
        assert_eq!(csv_escape("line1\nline2"), "\"line1\nline2\"");
    }

    // ── process_messages return value ─────────────────────────────────────────

    #[test]
    fn process_messages_returns_false_when_channel_empty() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        assert!(
            !app.process_messages(),
            "should return false when no messages are pending"
        );
    }

    #[test]
    fn process_messages_returns_true_when_message_present() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.message_tx
            .send(AppMessage::StatusUpdate("hello".to_string()))
            .unwrap();
        assert!(
            app.process_messages(),
            "should return true when a message was processed"
        );
    }

    #[test]
    fn process_messages_returns_true_for_multiple_messages() {
        let spy = SpyBackend::new();
        let mut app = make_app(spy as Arc<dyn WingetBackend>);
        app.message_tx
            .send(AppMessage::StatusUpdate("a".to_string()))
            .unwrap();
        app.message_tx
            .send(AppMessage::StatusUpdate("b".to_string()))
            .unwrap();
        assert!(
            app.process_messages(),
            "should return true when multiple messages were drained"
        );
        // All messages consumed — subsequent call returns false
        assert!(
            !app.process_messages(),
            "should return false on second call when channel is now empty"
        );
    }
}
