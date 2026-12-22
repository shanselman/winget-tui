/// Startup configuration loaded from an optional config file.
///
/// On Windows the file lives at `%APPDATA%\winget-tui\config.toml`.
/// On other platforms (useful for testing) it falls back to
/// `$HOME/.config/winget-tui/config.toml`.
///
/// Supported keys (all optional):
/// ```toml
/// default_view       = "installed"   # "installed" | "search" | "upgrades"
/// default_source     = "all"         # "all" | "winget" | "msstore"
/// default_sort       = "none"        # name | name_desc | id | id_desc | version | version_desc | publisher | publisher_desc | size | size_desc | install_date | install_date_desc | none
/// default_pin_filter = "all"         # "all" | "pinned" | "hide_pinned"
/// default_group      = "none"        # "none" | "publisher"
/// theme              = "original"    # "original" | "retro" | "nord" | "terminal"
/// ```
use crate::app::AppMode;
use crate::models::{PinFilter, SortDir, SortField, SourceFilter};
use crate::theme::ThemeName;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub theme: ThemeName,
    pub default_view: AppMode,
    pub default_source: SourceFilter,
    pub default_sort_field: SortField,
    pub default_sort_dir: SortDir,
    pub default_pin_filter: PinFilter,
    /// Group the Installed and Upgrades lists by publisher at startup.
    pub default_group_by_publisher: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeName::Original,
            default_view: AppMode::Installed,
            default_source: SourceFilter::All,
            default_sort_field: SortField::None,
            default_sort_dir: SortDir::Asc,
            default_pin_filter: PinFilter::All,
            default_group_by_publisher: false,
        }
    }
}

impl Config {
    /// Load config from the platform config path, falling back to defaults
    /// for any missing or unrecognised keys.  Never returns an error — a
    /// missing or malformed file is silently ignored.
    pub fn load() -> Self {
        let path = Self::config_path();
        let text = match path.and_then(|p| std::fs::read_to_string(p).ok()) {
            Some(t) => t,
            None => return Self::default(),
        };
        Self::parse(&text)
    }

    /// Returns the platform-specific config file path, or `None` if the
    /// required environment variable is not set.
    fn config_path() -> Option<std::path::PathBuf> {
        // Windows: %APPDATA%\winget-tui\config.toml
        if let Ok(appdata) = std::env::var("APPDATA") {
            return Some(
                std::path::PathBuf::from(appdata)
                    .join("winget-tui")
                    .join("config.toml"),
            );
        }
        // Fallback for non-Windows (dev / CI)
        if let Ok(home) = std::env::var("HOME") {
            return Some(
                std::path::PathBuf::from(home)
                    .join(".config")
                    .join("winget-tui")
                    .join("config.toml"),
            );
        }
        None
    }

    /// Parse a minimal subset of TOML: bare `key = "value"` lines only.
    /// Comments (`#`), blank lines, and unrecognised keys are skipped.
    fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        for line in text.lines() {
            let line = line.trim();
            // Skip comments and blank lines
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            // Extract the bare value, handling both plain and inline-commented forms:
            //   "search"            → search
            //   "search" # comment  → search
            //   search # comment    → search
            let raw = value.trim();
            let value = if let Some(inner) = raw.strip_prefix('"') {
                inner.split_once('"').map(|(v, _)| v).unwrap_or(inner)
            } else {
                raw.split_once('#').map(|(v, _)| v.trim()).unwrap_or(raw)
            };
            match key {
                "theme" => {
                    cfg.theme = ThemeName::parse(value);
                }
                "default_view" => {
                    cfg.default_view = match value {
                        "search" => AppMode::Search,
                        "upgrades" => AppMode::Upgrades,
                        _ => AppMode::Installed,
                    };
                }
                "default_source" => {
                    cfg.default_source = match value {
                        "winget" => SourceFilter::Winget,
                        "msstore" => SourceFilter::MsStore,
                        _ => SourceFilter::All,
                    };
                }
                "default_sort" => {
                    let (field, dir) = match value {
                        "name" => (SortField::Name, SortDir::Asc),
                        "name_desc" => (SortField::Name, SortDir::Desc),
                        "id" => (SortField::Id, SortDir::Asc),
                        "id_desc" => (SortField::Id, SortDir::Desc),
                        "version" => (SortField::Version, SortDir::Asc),
                        "version_desc" => (SortField::Version, SortDir::Desc),
                        "publisher" => (SortField::Publisher, SortDir::Asc),
                        "publisher_desc" => (SortField::Publisher, SortDir::Desc),
                        "size" => (SortField::Size, SortDir::Asc),
                        "size_desc" => (SortField::Size, SortDir::Desc),
                        "install_date" => (SortField::InstallDate, SortDir::Asc),
                        "install_date_desc" => (SortField::InstallDate, SortDir::Desc),
                        _ => (SortField::None, SortDir::Asc),
                    };
                    cfg.default_sort_field = field;
                    cfg.default_sort_dir = dir;
                }
                "default_pin_filter" => {
                    cfg.default_pin_filter = match value {
                        "pinned" => PinFilter::PinnedOnly,
                        "hide_pinned" => PinFilter::UnpinnedOnly,
                        _ => PinFilter::All,
                    };
                }
                "default_group" => {
                    cfg.default_group_by_publisher = value == "publisher";
                }
                _ => {}
            }
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_installed_all() {
        let cfg = Config::default();
        assert_eq!(cfg.default_view, AppMode::Installed);
        assert_eq!(cfg.default_source, SourceFilter::All);
    }

    #[test]
    fn parse_empty_string_returns_defaults() {
        let cfg = Config::parse("");
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn parse_theme_names_case_insensitively() {
        assert_eq!(
            Config::parse(r#"theme = "original""#).theme,
            ThemeName::Original
        );
        assert_eq!(Config::parse(r#"theme = "ReTrO""#).theme, ThemeName::Retro);
        assert_eq!(Config::parse(r#"theme = "NORD""#).theme, ThemeName::Nord);
        assert_eq!(
            Config::parse(r#"theme = "terminal""#).theme,
            ThemeName::Terminal
        );
        assert_eq!(
            Config::parse(r#"theme = "system""#).theme,
            ThemeName::Terminal
        );
    }

    #[test]
    fn parse_unknown_theme_falls_back_to_original() {
        assert_eq!(
            Config::parse(r#"theme = "unknown""#).theme,
            ThemeName::Original
        );
    }

    #[test]
    fn parse_inline_comment_on_theme() {
        assert_eq!(
            Config::parse(r#"theme = "retro" # original | retro | nord"#).theme,
            ThemeName::Retro
        );
    }

    #[test]
    fn parse_default_view_search() {
        let cfg = Config::parse(r#"default_view = "search""#);
        assert_eq!(cfg.default_view, AppMode::Search);
        assert_eq!(cfg.default_source, SourceFilter::All);
    }

    #[test]
    fn parse_default_view_upgrades() {
        let cfg = Config::parse(r#"default_view = "upgrades""#);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
    }

    #[test]
    fn parse_default_source_winget() {
        let cfg = Config::parse(r#"default_source = "winget""#);
        assert_eq!(cfg.default_source, SourceFilter::Winget);
    }

    #[test]
    fn parse_default_source_msstore() {
        let cfg = Config::parse(r#"default_source = "msstore""#);
        assert_eq!(cfg.default_source, SourceFilter::MsStore);
    }

    #[test]
    fn parse_both_keys() {
        let input = "default_view = \"upgrades\"\ndefault_source = \"winget\"\n";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
        assert_eq!(cfg.default_source, SourceFilter::Winget);
    }

    #[test]
    fn parse_ignores_comments_and_blank_lines() {
        let input = "\
# This is a comment
default_view = \"search\"

# another comment
default_source = \"msstore\"
";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Search);
        assert_eq!(cfg.default_source, SourceFilter::MsStore);
    }

    #[test]
    fn parse_unknown_value_falls_back_to_default() {
        let cfg = Config::parse("default_view = \"unknown_value\"");
        assert_eq!(cfg.default_view, AppMode::Installed);
    }

    #[test]
    fn parse_unknown_key_is_ignored() {
        let cfg = Config::parse("unknown_key = \"foo\"");
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn parse_default_sort_name_asc() {
        let cfg = Config::parse(r#"default_sort = "name""#);
        assert_eq!(cfg.default_sort_field, SortField::Name);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_default_sort_name_desc() {
        let cfg = Config::parse(r#"default_sort = "name_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::Name);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_id_asc() {
        let cfg = Config::parse(r#"default_sort = "id""#);
        assert_eq!(cfg.default_sort_field, SortField::Id);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_default_sort_id_desc() {
        let cfg = Config::parse(r#"default_sort = "id_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::Id);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_version_asc() {
        let cfg = Config::parse(r#"default_sort = "version""#);
        assert_eq!(cfg.default_sort_field, SortField::Version);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_default_sort_version_desc() {
        let cfg = Config::parse(r#"default_sort = "version_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::Version);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_none_explicit() {
        let cfg = Config::parse(r#"default_sort = "none""#);
        assert_eq!(cfg.default_sort_field, SortField::None);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_default_sort_publisher_desc() {
        let cfg = Config::parse(r#"default_sort = "publisher_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::Publisher);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_size_desc() {
        let cfg = Config::parse(r#"default_sort = "size_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::Size);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_unknown_falls_back_to_none() {
        let cfg = Config::parse(r#"default_sort = "unknown""#);
        assert_eq!(cfg.default_sort_field, SortField::None);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_all_three_keys() {
        let input = "default_view = \"upgrades\"\ndefault_source = \"winget\"\ndefault_sort = \"version_desc\"\n";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
        assert_eq!(cfg.default_source, SourceFilter::Winget);
        assert_eq!(cfg.default_sort_field, SortField::Version);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_sort_install_date() {
        let cfg = Config::parse(r#"default_sort = "install_date""#);
        assert_eq!(cfg.default_sort_field, SortField::InstallDate);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
        let cfg = Config::parse(r#"default_sort = "install_date_desc""#);
        assert_eq!(cfg.default_sort_field, SortField::InstallDate);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
    }

    #[test]
    fn parse_default_group() {
        assert!(!Config::default().default_group_by_publisher);
        assert!(Config::parse(r#"default_group = "publisher""#).default_group_by_publisher);
        assert!(!Config::parse(r#"default_group = "none""#).default_group_by_publisher);
        assert!(!Config::parse(r#"default_group = "vendor""#).default_group_by_publisher);
    }

    #[test]
    fn default_pin_filter_is_all() {
        assert_eq!(Config::default().default_pin_filter, PinFilter::All);
    }

    #[test]
    fn parse_default_pin_filter_all() {
        let cfg = Config::parse(r#"default_pin_filter = "all""#);
        assert_eq!(cfg.default_pin_filter, PinFilter::All);
    }

    #[test]
    fn parse_default_pin_filter_pinned() {
        let cfg = Config::parse(r#"default_pin_filter = "pinned""#);
        assert_eq!(cfg.default_pin_filter, PinFilter::PinnedOnly);
    }

    #[test]
    fn parse_default_pin_filter_hide_pinned() {
        let cfg = Config::parse(r#"default_pin_filter = "hide_pinned""#);
        assert_eq!(cfg.default_pin_filter, PinFilter::UnpinnedOnly);
    }

    #[test]
    fn parse_default_pin_filter_unknown_falls_back_to_all() {
        let cfg = Config::parse(r#"default_pin_filter = "invalid""#);
        assert_eq!(cfg.default_pin_filter, PinFilter::All);
    }

    #[test]
    fn parse_inline_comment_on_value() {
        let cfg = Config::parse(r#"default_view = "search" # pick the search view"#);
        assert_eq!(cfg.default_view, AppMode::Search);
    }

    #[test]
    fn parse_inline_comment_on_all_keys() {
        let input = "\
default_view = \"upgrades\" # the upgrades view
default_source = \"winget\" # only winget
default_sort = \"name_desc\" # descending
default_pin_filter = \"pinned\" # pinned only
";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
        assert_eq!(cfg.default_source, SourceFilter::Winget);
        assert_eq!(cfg.default_sort_field, SortField::Name);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
        assert_eq!(cfg.default_pin_filter, PinFilter::PinnedOnly);
    }

    #[test]
    fn parse_all_four_keys() {
        let input = "default_view = \"upgrades\"\ndefault_source = \"winget\"\ndefault_sort = \"version_desc\"\ndefault_pin_filter = \"pinned\"\n";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
        assert_eq!(cfg.default_source, SourceFilter::Winget);
        assert_eq!(cfg.default_sort_field, SortField::Version);
        assert_eq!(cfg.default_sort_dir, SortDir::Desc);
        assert_eq!(cfg.default_pin_filter, PinFilter::PinnedOnly);
    }

    #[test]
    fn default_sort_field_is_none_and_dir_is_asc() {
        let cfg = Config::default();
        assert_eq!(cfg.default_sort_field, SortField::None);
        assert_eq!(cfg.default_sort_dir, SortDir::Asc);
    }

    #[test]
    fn parse_unquoted_values_are_accepted() {
        // Values without surrounding quotes should still parse correctly.
        let input = "default_view = search\ndefault_source = msstore\n";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Search);
        assert_eq!(cfg.default_source, SourceFilter::MsStore);
    }

    #[test]
    fn parse_lines_without_equals_sign_are_skipped() {
        // A line with no `=` has no key/value split and must be ignored
        // rather than panicking or corrupting later parsing.
        let input = "this is not a valid config line\ndefault_view = \"upgrades\"\n";
        let cfg = Config::parse(input);
        assert_eq!(cfg.default_view, AppMode::Upgrades);
    }
}
