use std::borrow::Cow;

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Scrollbar, ScrollbarOrientation,
        ScrollbarState, Table, Wrap,
    },
    Frame,
};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, AppMode, ConfirmDialog, FocusZone, InputMode};
use crate::models::{SortDir, SortField};
use crate::theme;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn draw(f: &mut Frame, app: &mut App) {
    let palette = app.theme;
    f.render_widget(Block::default().style(theme::root(&palette)), f.area());

    let header_height = theme::LOGO_HEIGHT; // logo + tabs, no extra spacing
    let show_search_bar = app.mode == AppMode::Search
        || app.input_mode == InputMode::Search
        || app.input_mode == InputMode::LocalFilter
        || !app.local_filter.is_empty();

    if show_search_bar {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height), // header (logo + tabs)
                Constraint::Length(1),             // spacing after header
                Constraint::Length(1),             // search bar
                Constraint::Length(1),             // spacing before cards
                Constraint::Min(5),                // main content
                Constraint::Length(1),             // status bar
            ])
            .split(f.area());

        draw_header(f, app, chunks[0]);
        // chunks[1] is spacing after header
        draw_search_bar(f, app, chunks[2]);
        // chunks[3] is spacing before cards
        draw_main_content(f, app, chunks[4]);
        draw_status_bar(f, app, chunks[5]);
    } else {
        app.layout.search_bar = Rect::default();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height), // header (logo + tabs)
                Constraint::Length(1),             // spacing
                Constraint::Min(5),                // main content
                Constraint::Length(1),             // status bar
            ])
            .split(f.area());

        draw_header(f, app, chunks[0]);
        // chunks[1] is the spacing line
        draw_main_content(f, app, chunks[2]);
        draw_status_bar(f, app, chunks[3]);
    }

    if let Some(confirm) = &app.confirm {
        draw_confirm_dialog(f, confirm, &palette);
    }

    if app.input_mode == InputMode::VersionInput {
        draw_version_input_dialog(f, app, &palette);
    }

    if app.show_help {
        draw_help_overlay(f, app, &palette);
    }
}

fn draw_header(f: &mut Frame, app: &mut App, area: Rect) {
    let palette = &app.theme;
    // Split: logo on left (34 chars) | spacing (3 chars) | tabs on right
    let logo_width = 33u16; // 31 word-art + 1 padding each side
    let gap = 4u16;
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(logo_width),
            Constraint::Length(gap),
            Constraint::Min(1),
        ])
        .split(area);

    // Store tab bar region for mouse clicks
    app.layout.tab_bar = chunks[2];

    // Draw pixel-art logo (vertically centered in the area, excluding spacing row)
    let logo_lines = theme::logo_lines(palette);
    let logo = Paragraph::new(logo_lines)
        .style(theme::root(palette))
        .alignment(Alignment::Center);
    f.render_widget(logo, chunks[0]);

    // Draw tabs vertically centered in the right area
    let tabs_area = chunks[2];
    let tabs = [
        (AppMode::Search, "\u{25C7} Search"),       // ◇ Search
        (AppMode::Installed, "\u{25A3} Installed"), // ▣ Installed
        (AppMode::Upgrades, "\u{25B3} Upgrades"),   // △ Upgrades
    ];

    // Calculate vertical center row (center within the logo height, not the spacing)
    let center_y = tabs_area.y + theme::LOGO_HEIGHT / 2;

    // Build tab spans and track click regions
    let mut current_x = tabs_area.x;
    let mut tab_regions = Vec::new();

    let spans: Vec<Span> = tabs
        .iter()
        .flat_map(|(mode, label)| {
            let style = if *mode == app.mode {
                theme::navbar_active(palette)
            } else {
                theme::navbar_inactive(palette)
            };
            let tab_text = format!(" {} ", label);
            let tab_width = UnicodeWidthStr::width(tab_text.as_str()) as u16;
            tab_regions.push((current_x, current_x + tab_width, *mode));
            current_x += tab_width + 1;
            vec![Span::styled(tab_text, style), Span::raw(" ")]
        })
        .collect();

    let tab_line = Line::from(spans);
    let tab_rect = Rect {
        x: tabs_area.x,
        y: center_y,
        width: tabs_area.width,
        height: 1,
    };
    f.render_widget(Paragraph::new(tab_line), tab_rect);

    let version_rect = Rect {
        x: tabs_area.x,
        y: tabs_area.y,
        width: tabs_area.width,
        height: 1,
    };
    let version = Paragraph::new(format!("v{APP_VERSION}"))
        .style(theme::secondary(palette))
        .alignment(Alignment::Right);
    f.render_widget(version, version_rect);

    app.layout.tab_regions = tab_regions;
}

fn draw_search_bar(f: &mut Frame, app: &mut App, area: Rect) {
    let palette = &app.theme;
    // Store region for mouse clicks
    app.layout.search_bar = area;

    let search_style =
        if app.input_mode == InputMode::Search || app.input_mode == InputMode::LocalFilter {
            theme::surface(palette)
        } else {
            theme::secondary(palette)
        };

    let (active_text, placeholder) = if app.mode == AppMode::Search {
        (app.search_query.as_str(), " / to search...")
    } else {
        (app.local_filter.as_str(), " / to filter...")
    };

    let search_text = if active_text.is_empty()
        && app.input_mode != InputMode::Search
        && app.input_mode != InputMode::LocalFilter
    {
        placeholder.to_string()
    } else {
        format!(" {}", active_text)
    };

    let search = Paragraph::new(search_text).style(search_style);
    f.render_widget(search, area);

    // Show cursor in search mode
    if matches!(app.input_mode, InputMode::Search | InputMode::LocalFilter) {
        let cursor_x = area.x + 1 + UnicodeWidthStr::width(active_text) as u16;
        f.set_cursor_position((cursor_x, area.y));
    }
}

fn draw_main_content(f: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(area);

    // Store regions for mouse hit-testing
    app.layout.package_list = chunks[0];
    app.layout.detail_panel = chunks[1];
    // Content starts after border (1) + padding (1) + header row (1)
    app.layout.list_content_y = chunks[0].y + 3;

    draw_package_list(f, app, chunks[0]);
    draw_detail_panel(f, app, chunks[1]);
}

fn draw_package_list(f: &mut Frame, app: &mut App, area: Rect) {
    let palette = &app.theme;
    let is_focused = app.focus == FocusZone::PackageList;

    let title = match app.mode {
        AppMode::Search => "Search Results".to_string(),
        AppMode::Installed => {
            let sel = app.selected_packages.len();
            if sel > 0 {
                format!("Installed -- {} selected", sel)
            } else {
                "Installed".to_string()
            }
        }
        AppMode::Upgrades => {
            let sel = app.selected_packages.len();
            if sel > 0 {
                format!("Upgrades -- {} selected", sel)
            } else {
                "Upgrades".to_string()
            }
        }
    };
    let title = if app.mode != AppMode::Search {
        match app.pin_filter {
            crate::models::PinFilter::All => title,
            crate::models::PinFilter::PinnedOnly => format!("{title} -- only 📌"),
            crate::models::PinFilter::UnpinnedOnly => format!("{title} -- hide 📌"),
        }
    } else {
        title
    };
    let grouped = app.group_by_publisher && app.mode != AppMode::Search;
    let title = if grouped {
        format!("{title} -- by publisher")
    } else {
        title
    };

    let header_cells: Vec<Cow<'_, str>> = if app.mode == AppMode::Upgrades {
        let dir = app.sort_dir;
        vec![
            Cow::Owned(format!(
                "     {}",
                sort_header("Name", SortField::Name, app.sort_field, dir)
            )),
            sort_header("ID", SortField::Id, app.sort_field, dir),
            sort_header("Version", SortField::Version, app.sort_field, dir),
            Cow::Borrowed("Available"),
            sort_header("Publisher", SortField::Publisher, app.sort_field, dir),
            sort_header("Est.Size", SortField::Size, app.sort_field, dir),
            Cow::Borrowed("Source"),
            Cow::Borrowed("Scope"),
        ]
    } else if app.mode == AppMode::Installed {
        let dir = app.sort_dir;
        vec![
            sort_header("Name", SortField::Name, app.sort_field, dir),
            sort_header("ID", SortField::Id, app.sort_field, dir),
            sort_header("Version", SortField::Version, app.sort_field, dir),
            sort_header("Publisher", SortField::Publisher, app.sort_field, dir),
            sort_header("Est.Size", SortField::Size, app.sort_field, dir),
            sort_header("Installed", SortField::InstallDate, app.sort_field, dir),
            Cow::Borrowed("Source"),
            Cow::Borrowed("Scope"),
        ]
    } else {
        let dir = app.sort_dir;
        vec![
            sort_header("Name", SortField::Name, app.sort_field, dir),
            sort_header("ID", SortField::Id, app.sort_field, dir),
            sort_header("Version", SortField::Version, app.sort_field, dir),
            Cow::Borrowed("Publisher"),
            Cow::Borrowed("Est.Size"),
            Cow::Borrowed("Source"),
        ]
    };

    let header = Row::new(
        header_cells
            .iter()
            .map(|h| Cell::from(h.as_ref()).style(theme::table_header(palette))),
    )
    .height(1);

    let rows: Vec<Row> = app
        .filtered_packages
        .iter()
        .enumerate()
        .map(|(i, pkg)| {
            // When grouped, show the publisher only on the first row of each
            // group (and on the cursor row) so the groups stand out.
            let publisher = if grouped
                && i != app.selected
                && i > 0
                && app.filtered_packages[i - 1]
                    .publisher
                    .eq_ignore_ascii_case(&pkg.publisher)
            {
                ""
            } else {
                pkg.publisher.as_str()
            };
            let is_selected = i == app.selected;
            let is_marked = matches!(app.mode, AppMode::Installed | AppMode::Upgrades)
                && app.selected_packages.contains(&i);
            let style = if is_selected {
                theme::selected_row(palette)
            } else if is_marked {
                theme::marked_row(palette)
            } else {
                theme::root(palette)
            };

            let prefix = if matches!(app.mode, AppMode::Installed | AppMode::Upgrades) {
                if is_marked && is_selected {
                    "\u{25CF}[x] " // ● selected + marked
                } else if is_marked {
                    " [x] "
                } else if is_selected {
                    "\u{25CF}[ ] " // ● selected
                } else {
                    " [ ] "
                }
            } else if is_selected {
                "\u{25CF} " // ●
            } else {
                "  "
            };

            let cells: Vec<Cell> = if app.mode == AppMode::Upgrades {
                let available_style = if is_selected {
                    theme::selected_row(palette)
                } else {
                    theme::success_text(palette)
                };
                vec![
                    Cell::from(format!(
                        "{}{}{}",
                        prefix,
                        pkg.pin_state.short_marker(),
                        truncate(&pkg.name, 18)
                    )),
                    Cell::from(truncate(&pkg.id, 25)),
                    Cell::from(pkg.version.as_str()),
                    Cell::from(Span::styled(&pkg.available_version, available_style)),
                    Cell::from(truncate(publisher, 22)),
                    Cell::from(if pkg.size.is_empty() {
                        "—"
                    } else {
                        &pkg.size
                    }),
                    Cell::from(pkg.source.as_str()),
                    Cell::from(pkg.install_scope.label()),
                ]
            } else if app.mode == AppMode::Installed {
                vec![
                    Cell::from(format!(
                        "{}{}{}",
                        prefix,
                        pkg.pin_state.short_marker(),
                        truncate(&pkg.name, 18)
                    )),
                    Cell::from(truncate(&pkg.id, 28)),
                    Cell::from(pkg.version.as_str()),
                    Cell::from(truncate(publisher, 26)),
                    Cell::from(if pkg.size.is_empty() {
                        "—"
                    } else {
                        &pkg.size
                    }),
                    Cell::from(if pkg.install_date.is_empty() {
                        "—"
                    } else {
                        &pkg.install_date
                    }),
                    Cell::from(pkg.source.as_str()),
                    Cell::from(pkg.install_scope.label()),
                ]
            } else {
                vec![
                    Cell::from(format!(
                        "{}{}{}",
                        prefix,
                        pkg.pin_state.short_marker(),
                        truncate(&pkg.name, 18)
                    )),
                    Cell::from(truncate(&pkg.id, 28)),
                    Cell::from(pkg.version.as_str()),
                    Cell::from(truncate(&pkg.publisher, 26)),
                    Cell::from(if pkg.size.is_empty() {
                        "—"
                    } else {
                        &pkg.size
                    }),
                    Cell::from(pkg.source.as_str()),
                ]
            };

            Row::new(cells).style(style)
        })
        .collect();

    let widths: Vec<Constraint> = app
        .mode
        .package_column_percentages()
        .iter()
        .map(|&percentage| Constraint::Percentage(percentage))
        .collect();

    let border_style = if is_focused {
        theme::border_focused(palette)
    } else {
        theme::border_unfocused(palette)
    };
    let focus_marker = if is_focused { ">" } else { " " };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .title(format!(
            " {focus_marker} {} ({}) ",
            title,
            app.filtered_packages.len()
        ))
        .title_style(theme::title(palette))
        .style(theme::root(palette))
        .padding(ratatui::widgets::Padding::top(1));

    // Loading / empty state
    let loading_msg = if app.loading {
        Some(format!(" {} Loading...", app.spinner()))
    } else if app.filtered_packages.is_empty() {
        Some(
            match app.mode {
                AppMode::Search if app.search_query.is_empty() => " Type / to search for packages",
                AppMode::Search => " No results found",
                AppMode::Installed
                    if matches!(app.pin_filter, crate::models::PinFilter::PinnedOnly) =>
                {
                    " No pinned packages found"
                }
                AppMode::Installed
                    if matches!(app.pin_filter, crate::models::PinFilter::UnpinnedOnly) =>
                {
                    " All visible packages are pinned"
                }
                AppMode::Upgrades
                    if matches!(app.pin_filter, crate::models::PinFilter::PinnedOnly) =>
                {
                    " No pinned packages with upgrades found"
                }
                AppMode::Upgrades
                    if matches!(app.pin_filter, crate::models::PinFilter::UnpinnedOnly) =>
                {
                    " No unpinned packages with upgrades found"
                }
                AppMode::Installed => " No packages found",
                AppMode::Upgrades => " All packages are up to date!",
            }
            .to_string(),
        )
    } else {
        None
    };

    if let Some(msg) = loading_msg {
        let p = Paragraph::new(msg)
            .block(block)
            .style(theme::secondary(palette));
        f.render_widget(p, area);
        return;
    }

    let table = Table::new(rows, &widths).header(header).block(block);

    f.render_stateful_widget(table, area, &mut app.table_state);

    // Scrollbar
    if app.filtered_packages.len() > app.package_list_viewport_rows() {
        let mut scrollbar_state =
            ScrollbarState::new(app.filtered_packages.len()).position(app.selected);
        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("\u{25B2}")) // ▲
            .end_symbol(Some("\u{25BC}")) // ▼
            .track_symbol(Some("\u{2502}")) // │
            .thumb_symbol("\u{2588}"); // █
        f.render_stateful_widget(
            scrollbar,
            area.inner(ratatui::layout::Margin {
                vertical: 1,
                horizontal: 0,
            }),
            &mut scrollbar_state,
        );
    }
}

fn draw_detail_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let palette = &app.theme;
    let is_focused = app.focus == FocusZone::DetailPanel;

    let title = if app.detail_loading {
        format!(" {} Loading Details... ", app.spinner())
    } else {
        " Package Details ".to_string()
    };
    let focus_marker = if is_focused { ">" } else { " " };
    let title = format!(" {focus_marker}{title}");

    let border_style = if is_focused {
        theme::border_focused(palette)
    } else {
        theme::border_unfocused(palette)
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .title(title)
        .title_style(theme::title(palette))
        .style(theme::root(palette))
        .padding(ratatui::widgets::Padding::top(1));

    if let Some(detail) = &app.detail {
        let label_style = theme::detail_label(palette);

        let available_version = app
            .selected_package()
            .map(|p| p.available_version.as_str())
            .unwrap_or("");

        let mut lines = vec![
            Line::from(vec![
                Span::styled("  Name      ", label_style),
                Span::raw(&detail.name),
            ]),
            Line::from(vec![
                Span::styled("  ID        ", label_style),
                Span::styled(&detail.id, theme::info_text(palette)),
            ]),
            Line::from(vec![
                Span::styled("  Version   ", label_style),
                Span::raw(&detail.version),
            ]),
        ];

        if !available_version.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("  Available ", label_style),
                Span::styled(
                    available_version.to_string(),
                    theme::success_text(palette).add_modifier(Modifier::BOLD),
                ),
            ]));
        }

        lines.extend([
            Line::from(vec![
                Span::styled("  Publisher ", label_style),
                Span::raw(&detail.publisher),
            ]),
            Line::from(vec![
                Span::styled("  Source    ", label_style),
                Span::raw(&detail.source),
            ]),
        ]);

        if app.mode != AppMode::Search {
            if let Some(package) = app.selected_package() {
                lines.push(Line::from(vec![
                    Span::styled("  Scope     ", label_style),
                    Span::raw(package.install_scope.label()),
                ]));
            }
        }

        if detail.pin_state.is_pinned() {
            lines.push(Line::from(vec![
                Span::styled("  Pin       ", label_style),
                Span::styled("📌 ", theme::table_header(palette)),
                Span::raw(detail.pin_state.label()),
            ]));
        }

        if !detail.license.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("  License   ", label_style),
                Span::raw(&detail.license),
            ]));
        }

        if !detail.homepage.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    &detail.homepage,
                    theme::info_text(palette).add_modifier(Modifier::UNDERLINED),
                ),
            ]));
        }

        if !detail.release_notes_url.is_empty() {
            if detail.homepage.is_empty() {
                lines.push(Line::raw(""));
            }
            lines.push(Line::from(vec![
                Span::styled("  📋 ", theme::info_text(palette)),
                Span::styled(
                    &detail.release_notes_url,
                    theme::info_text(palette).add_modifier(Modifier::UNDERLINED),
                ),
            ]));
        }

        if !detail.description.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled("  Description", label_style)));
            // Manually word-wrap description to maintain consistent 2-space indent
            let desc_style = theme::secondary(palette);
            let indent = "  ";
            // Available width: area minus borders (2) minus block padding (0 horiz) minus indent (2)
            let max_width = (area.width as usize).saturating_sub(4);
            for wrapped_line in word_wrap(&detail.description, max_width) {
                lines.push(Line::from(vec![
                    Span::raw(indent),
                    Span::styled(wrapped_line, desc_style),
                ]));
            }
        }

        lines.push(Line::raw(""));

        // Show context-appropriate actions (stacked vertically with spacing)
        let has_upgrade = !available_version.is_empty();
        match app.mode {
            AppMode::Search => {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" i ", theme::action_install(palette)),
                    Span::raw(" Install"),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" I ", theme::action_install(palette)),
                    Span::raw(" Install specific version"),
                ]));
            }
            AppMode::Installed => {
                if has_upgrade {
                    lines.push(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(" u ", theme::action_key(palette)),
                        Span::raw(" Upgrade"),
                    ]));
                    lines.push(Line::raw(""));
                }
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" x ", theme::action_danger(palette)),
                    Span::raw(if app.selected_packages.is_empty() {
                        " Uninstall"
                    } else {
                        " Uninstall selected packages"
                    }),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" p ", theme::action_key(palette)),
                    Span::raw(if detail.pin_state.is_pinned() {
                        " Remove pin"
                    } else {
                        " Pin current version"
                    }),
                ]));
            }
            AppMode::Upgrades => {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" u ", theme::action_key(palette)),
                    Span::raw(" Upgrade"),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" x ", theme::action_danger(palette)),
                    Span::raw(" Uninstall"),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" Spc ", theme::action_key(palette)),
                    Span::raw(" Select"),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" a ", theme::action_key(palette)),
                    Span::raw(" All"),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(" p ", theme::action_key(palette)),
                    Span::raw(if detail.pin_state.is_pinned() {
                        " Remove pin"
                    } else {
                        " Pin current version"
                    }),
                ]));
                if !app.selected_packages.is_empty() {
                    lines.push(Line::raw(""));
                    lines.push(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(" U ", theme::action_key(palette)),
                        Span::raw(format!(" Upgrade {}", app.selected_packages.len())),
                    ]));
                }
            }
        }
        // Open homepage hint when available
        if !detail.homepage.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(" o ", theme::action_key(palette)),
                Span::raw(" Open homepage"),
            ]));
        }
        if !detail.release_notes_url.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(" c ", theme::action_key(palette)),
                Span::raw(" Open changelog"),
            ]));
        }

        // Store total line count for scroll clamping (used by scroll_detail)
        app.detail_content_lines = lines.len();

        let p = Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((app.detail_scroll as u16, 0));
        f.render_widget(p, area);

        // Scrollbar for detail panel (shown when content overflows)
        let viewport_height = area.height.saturating_sub(3) as usize;
        if app.detail_content_lines > viewport_height {
            let mut scrollbar_state =
                ScrollbarState::new(app.detail_content_lines).position(app.detail_scroll);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("\u{25B2}")) // ▲
                .end_symbol(Some("\u{25BC}")) // ▼
                .track_symbol(Some("\u{2502}")) // │
                .thumb_symbol("\u{2588}"); // █
            f.render_stateful_widget(
                scrollbar,
                area.inner(ratatui::layout::Margin {
                    vertical: 1,
                    horizontal: 0,
                }),
                &mut scrollbar_state,
            );
        }
    } else {
        let msg = if app.filtered_packages.is_empty() {
            "  No package selected".to_string()
        } else if app.loading {
            format!("  {} Loading...", app.spinner())
        } else if app.selected_package().is_some_and(|p| p.is_truncated()) {
            "  Package ID is truncated — details unavailable".to_string()
        } else {
            "  Select a package to view details".to_string()
        };
        let p = Paragraph::new(msg)
            .block(block)
            .style(theme::secondary(palette));
        f.render_widget(p, area);
    }
}

fn draw_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let palette = &app.theme;
    let filter_text = format!(" {} ", app.source_filter);
    let filter_len = UnicodeWidthStr::width(filter_text.as_str()) as u16 + 2; // + padding
    let show_pin_badge = app.mode != AppMode::Search;
    let pin_text = match app.pin_filter {
        crate::models::PinFilter::All => " 📌 all ".to_string(),
        crate::models::PinFilter::PinnedOnly => " 📌 only ".to_string(),
        crate::models::PinFilter::UnpinnedOnly => " 📌 hide ".to_string(),
    };
    let pin_len = if show_pin_badge {
        UnicodeWidthStr::width(pin_text.as_str()) as u16 + 1
    } else {
        0
    };

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(filter_len), // filter badge
            Constraint::Length(pin_len),    // pin badge
            Constraint::Min(1),             // status message
            Constraint::Length(88),         // global hotkeys
        ])
        .split(area);

    // Filter badge
    let filter_style = match app.source_filter {
        crate::models::SourceFilter::All => theme::surface(palette),
        crate::models::SourceFilter::Winget => theme::source_winget(palette),
        crate::models::SourceFilter::MsStore => theme::source_msstore(palette),
    };
    let filter_badge = Paragraph::new(filter_text).style(filter_style);
    f.render_widget(filter_badge, chunks[0]);

    if show_pin_badge {
        let pin_style = match app.pin_filter {
            crate::models::PinFilter::All => theme::surface(palette),
            crate::models::PinFilter::PinnedOnly => theme::navbar_active(palette),
            crate::models::PinFilter::UnpinnedOnly => theme::source_winget(palette),
        };
        let pin_badge = Paragraph::new(pin_text).style(pin_style);
        f.render_widget(pin_badge, chunks[1]);
    }

    // Status message with spinner when loading
    let status_text = if app.loading {
        format!(" {} {}", app.spinner(), app.status_message)
    } else {
        format!(" {}", app.status_message)
    };
    let status_style =
        if app.status_message.contains("failed") || app.status_message.contains("Error") {
            theme::status_error(palette)
        } else if app.loading {
            theme::status_loading(palette)
        } else {
            theme::status_normal(palette)
        };
    let status = Paragraph::new(status_text).style(status_style);
    f.render_widget(status, chunks[2]);

    // Global hotkey badges
    let key_style = theme::action_key(palette);
    let sep = Span::raw(" ");
    let label_style = theme::surface_secondary(palette);

    let hotkeys = match app.input_mode {
        InputMode::Search => Line::from(vec![
            Span::styled(" Esc ", key_style),
            Span::styled(" Cancel ", label_style),
            sep.clone(),
            Span::styled(" Enter ", key_style),
            Span::styled(" Search ", label_style),
        ]),
        InputMode::LocalFilter => Line::from(vec![
            Span::styled(" Esc ", key_style),
            Span::styled(" Clear ", label_style),
            sep.clone(),
            Span::styled(" Enter ", key_style),
            Span::styled(" Done ", label_style),
            sep.clone(),
            Span::styled(" Bksp ", key_style),
            Span::styled(" Delete ", label_style),
        ]),
        InputMode::VersionInput => Line::from(vec![
            Span::styled(" Esc ", key_style),
            Span::styled(" Cancel ", label_style),
            sep.clone(),
            Span::styled(" Enter ", key_style),
            Span::styled(" Confirm ", label_style),
            sep.clone(),
            Span::styled(" Bksp ", key_style),
            Span::styled(" Delete ", label_style),
        ]),
        InputMode::Normal => Line::from(vec![
            Span::styled(" / ", key_style),
            Span::styled(" Search/Filter ", label_style),
            sep.clone(),
            Span::styled(" f ", key_style),
            Span::styled(" Source ", label_style),
            sep.clone(),
            Span::styled(" p ", key_style),
            Span::styled(" Pin ", label_style),
            sep.clone(),
            Span::styled(" P ", key_style),
            Span::styled(" Pins ", label_style),
            sep.clone(),
            Span::styled(" r ", key_style),
            Span::styled(" Refresh ", label_style),
            sep.clone(),
            Span::styled(" e ", key_style),
            Span::styled(" Export ", label_style),
            sep.clone(),
            Span::styled(" ? ", key_style),
            Span::styled(" Help ", label_style),
            sep,
            Span::styled(" q ", key_style),
            Span::styled(" Quit ", label_style),
        ]),
    };

    let hints = Paragraph::new(hotkeys)
        .style(theme::surface(palette))
        .alignment(Alignment::Right);
    f.render_widget(hints, chunks[3]);
}

fn draw_confirm_dialog(f: &mut Frame, confirm: &ConfirmDialog, palette: &theme::Theme) {
    let area = centered_rect(50, 20, f.area());
    f.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(palette.accent).bg(palette.surface))
        .title(" Confirm ")
        .title_style(theme::help_section(palette))
        .style(theme::surface(palette));

    let lines = vec![
        Line::raw(""),
        Line::from(vec![Span::raw("  "), Span::raw(&confirm.message)]),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", theme::action_confirm(palette)),
            Span::raw(" Yes   "),
            Span::styled(" n ", theme::action_danger(palette)),
            Span::raw(" No"),
        ]),
    ];

    let p = Paragraph::new(lines)
        .block(block)
        .style(theme::surface(palette))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn draw_version_input_dialog(f: &mut Frame, app: &App, palette: &theme::Theme) {
    let area = centered_rect(55, 25, f.area());
    f.render_widget(Clear, area);

    let pkg_name = app
        .selected_package()
        .map(|p| p.name.as_str())
        .unwrap_or("package");

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(" 📦 Install Specific Version ")
        .title_style(theme::help_section(palette))
        .border_style(Style::default().fg(palette.accent).bg(palette.surface))
        .style(theme::surface(palette));

    let label_style = Style::default()
        .fg(palette.accent)
        .bg(palette.surface)
        .add_modifier(Modifier::BOLD);

    let lines = vec![
        Line::raw(""),
        Line::from(vec![
            Span::raw("  Package: "),
            Span::styled(pkg_name, label_style),
        ]),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  Version: "),
            Span::styled(
                &app.version_input,
                theme::surface(palette).add_modifier(Modifier::BOLD),
            ),
            Span::styled("█", Style::default().fg(palette.accent).bg(palette.surface)),
        ]),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" Enter ", theme::action_confirm(palette)),
            Span::raw(" Confirm   "),
            Span::styled(" Esc ", theme::action_danger(palette)),
            Span::raw(" Cancel"),
        ]),
    ];

    let p = Paragraph::new(lines)
        .block(block)
        .style(theme::surface(palette))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);

    // Position terminal cursor at end of version input field
    let cursor_x = area.x + 12 + UnicodeWidthStr::width(app.version_input.as_str()) as u16;
    let cursor_y = area.y + 4; // row 0: border, 1: blank, 2: package, 3: blank, 4: version
    f.set_cursor_position((cursor_x, cursor_y));
}

fn draw_help_overlay(f: &mut Frame, app: &mut App, palette: &theme::Theme) {
    let area = centered_rect(60, 70, f.area());
    f.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(palette.accent).bg(palette.surface))
        .title(format!(
            " Help -- winget-tui v{APP_VERSION} -- Keybindings  ↑↓ to scroll "
        ))
        .title_style(theme::help_section(palette))
        .style(theme::surface(palette));

    let section = theme::help_section(palette);
    let key = theme::help_key(palette);

    let help_text = vec![
        Line::raw(""),
        Line::from(Span::styled("  Navigation", section)),
        Line::from(vec![
            Span::styled("  up/k  dn/j  ", key),
            Span::raw("Move up / down"),
        ]),
        Line::from(vec![
            Span::styled("  PgUp/PgDn   ", key),
            Span::raw("Jump one page"),
        ]),
        Line::from(vec![
            Span::styled("  Home/End    ", key),
            Span::raw("Jump to first / last"),
        ]),
        Line::from(vec![
            Span::styled("  lt/h  rt/l  ", key),
            Span::raw("Switch view (Search / Installed / Upgrades)"),
        ]),
        Line::from(vec![
            Span::styled("  Tab/S-Tab   ", key),
            Span::raw("Toggle focus: package list ↔ detail panel"),
        ]),
        Line::from(vec![
            Span::styled("  / or s      ", key),
            Span::raw("Search or local filter"),
        ]),
        Line::from(vec![
            Span::styled("  f           ", key),
            Span::raw("Cycle source filter"),
        ]),
        Line::from(vec![
            Span::styled("  r           ", key),
            Span::raw("Refresh"),
        ]),
        Line::raw(""),
        Line::from(Span::styled("  Actions", section)),
        Line::from(vec![
            Span::styled("  i           ", key),
            Span::raw("Install selected package"),
        ]),
        Line::from(vec![
            Span::styled("  I           ", key),
            Span::raw("Install specific version"),
        ]),
        Line::from(vec![
            Span::styled("  u           ", key),
            Span::raw("Upgrade selected package"),
        ]),
        Line::from(vec![
            Span::styled("  p           ", key),
            Span::raw("Pin / unpin package (block upgrades)"),
        ]),
        Line::from(vec![
            Span::styled("  x           ", key),
            Span::raw("Uninstall selected package"),
        ]),
        Line::from(vec![
            Span::styled("  Space       ", key),
            Span::raw("Toggle select (Installed / Upgrades)"),
        ]),
        Line::from(vec![
            Span::styled("  a           ", key),
            Span::raw("Select / deselect all (Installed / Upgrades)"),
        ]),
        Line::from(vec![
            Span::styled("  U           ", key),
            Span::raw("Batch upgrade selected packages"),
        ]),
        Line::from(vec![
            Span::styled("  X           ", key),
            Span::raw("Batch uninstall selected packages (Installed view)"),
        ]),
        Line::from(vec![
            Span::styled("  e           ", key),
            Span::raw("Export current list to CSV"),
        ]),
        Line::from(vec![
            Span::styled("  P           ", key),
            Span::raw("Cycle pinned filter"),
        ]),
        Line::from(vec![
            Span::styled("  Enter       ", key),
            Span::raw("Show package details / activate nav"),
        ]),
        Line::from(vec![
            Span::styled("  o           ", key),
            Span::raw("Open homepage in browser"),
        ]),
        Line::from(vec![
            Span::styled("  c           ", key),
            Span::raw("Open changelog / release notes"),
        ]),
        Line::from(vec![
            Span::styled("  S           ", key),
            Span::raw("Cycle sort: Name → ID → Version → Publisher → Size → Installed → off"),
        ]),
        Line::from(vec![
            Span::styled("  g           ", key),
            Span::raw("Group Installed / Upgrades by publisher"),
        ]),
        Line::raw(""),
        Line::from(Span::styled("  Mouse", section)),
        Line::from(vec![
            Span::styled("  Click       ", key),
            Span::raw("Select nav items, rows, filter"),
        ]),
        Line::from(vec![
            Span::styled("  Header click", key),
            Span::raw("Sort by that column (click again to reverse)"),
        ]),
        Line::from(vec![
            Span::styled("  Scroll      ", key),
            Span::raw("Navigate list"),
        ]),
        Line::raw(""),
        Line::from(Span::styled("  General", section)),
        Line::from(vec![
            Span::styled("  ?           ", key),
            Span::raw("Toggle this help"),
        ]),
        Line::from(vec![
            Span::styled("  q / Esc     ", key),
            Span::raw("Quit / Close dialog"),
        ]),
        Line::from(vec![Span::styled("  Ctrl+C      ", key), Span::raw("Quit")]),
        Line::raw(""),
    ];

    let total_lines = help_text.len() as u16;
    // Inner height = overlay height minus top/bottom borders
    let inner_height = area.height.saturating_sub(2);
    // Update max_scroll so the keyboard handler can clamp correctly
    app.help_max_scroll = total_lines.saturating_sub(inner_height);
    // Clamp current scroll in case the terminal was resized
    app.help_scroll = app.help_scroll.min(app.help_max_scroll);

    let p = Paragraph::new(help_text)
        .block(block)
        .style(theme::surface(palette))
        .wrap(Wrap { trim: false })
        .scroll((app.help_scroll, 0));
    f.render_widget(p, area);

    // Vertical scrollbar on the right edge of the overlay
    if app.help_max_scroll > 0 {
        let mut scrollbar_state =
            ScrollbarState::new(app.help_max_scroll as usize).position(app.help_scroll as usize);
        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None);
        f.render_stateful_widget(scrollbar, area, &mut scrollbar_state);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

/// Build a column header string, appending a ↑/↓ indicator if this column is active.
fn sort_header(label: &str, field: SortField, active: SortField, dir: SortDir) -> Cow<'_, str> {
    if active == field {
        Cow::Owned(format!("{}{}", label, dir.indicator()))
    } else {
        Cow::Borrowed(label)
    }
}

/// Truncate `s` to at most `max` **display columns**, appending '…' if truncated.
/// Uses Unicode display widths so CJK characters (width 2) are counted correctly.
fn truncate(s: &str, max: usize) -> Cow<'_, str> {
    if max == 0 {
        return Cow::Borrowed("");
    }

    // Fast path: every Unicode code point occupies at least as many bytes as
    // display columns (ASCII: 1 byte = 1 col; multi-byte sequences: ≥2 bytes,
    // 1–2 display cols).  So if byte length ≤ max the string fits for certain,
    // avoiding the O(n) Unicode scan for the common case of short ASCII strings.
    if s.len() <= max {
        return Cow::Borrowed(s);
    }
    if UnicodeWidthStr::width(s) <= max {
        return Cow::Borrowed(s);
    }
    // Reserve one column for the ellipsis character.
    let budget = max.saturating_sub(1);
    let mut display_width = 0usize;
    let mut result = String::new();
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if display_width + cw > budget {
            break;
        }
        display_width += cw;
        result.push(ch);
    }
    Cow::Owned(format!("{result}\u{2026}"))
}

/// Word-wrap text into lines of at most `max_width` display columns.
/// Breaks on word boundaries when possible; forces a break mid-word if a
/// single word exceeds the line width.
fn word_wrap(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![text.to_string()];
    }

    // Force-break a single word that exceeds max_width into multiple lines
    let force_break = |word: &str, lines: &mut Vec<String>| -> (String, usize) {
        let mut w = 0usize;
        let mut buf = String::new();
        for ch in word.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if w + cw > max_width && !buf.is_empty() {
                lines.push(std::mem::take(&mut buf));
                w = 0;
            }
            buf.push(ch);
            w += cw;
        }
        (buf, w)
    };

    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut line_width = 0usize;
        for word in paragraph.split_whitespace() {
            let word_width = UnicodeWidthStr::width(word);
            if line_width == 0 {
                if word_width <= max_width {
                    line.push_str(word);
                    line_width = word_width;
                } else {
                    let (buf, w) = force_break(word, &mut lines);
                    line = buf;
                    line_width = w;
                }
            } else if line_width + 1 + word_width <= max_width {
                line.push(' ');
                line.push_str(word);
                line_width += 1 + word_width;
            } else {
                lines.push(std::mem::take(&mut line));
                if word_width <= max_width {
                    line = word.to_string();
                    line_width = word_width;
                } else {
                    let (buf, w) = force_break(word, &mut lines);
                    line = buf;
                    line_width = w;
                }
            }
        }
        lines.push(line);
        // line is moved, so next paragraph starts fresh
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use anyhow::Result;
    use async_trait::async_trait;
    use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};

    use super::*;
    use crate::backend::WingetBackend;
    use crate::models::{
        Operation, Package, PackageDetail, PackagePin, SortDir, SortField, Source, SourceFilter,
    };
    use crate::theme::Theme;

    struct NoopBackend;

    #[async_trait]
    impl WingetBackend for NoopBackend {
        async fn search(&self, _: &str, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(Vec::new())
        }

        async fn list_installed(&self, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(Vec::new())
        }

        async fn list_upgrades(&self, _: Option<&str>) -> Result<Vec<Package>> {
            Ok(Vec::new())
        }

        async fn show(&self, _: &str) -> Result<PackageDetail> {
            Ok(PackageDetail::default())
        }

        async fn install(&self, _: &str, _: Option<&str>) -> Result<String> {
            Ok(String::new())
        }

        async fn uninstall(
            &self,
            _: &str,
            _: Option<&str>,
            _: crate::models::InstallScope,
        ) -> Result<String> {
            Ok(String::new())
        }

        async fn upgrade(&self, _: &str, _: crate::models::InstallScope) -> Result<String> {
            Ok(String::new())
        }

        async fn list_pins(&self) -> Result<Vec<PackagePin>> {
            Ok(Vec::new())
        }

        async fn pin(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn unpin(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn list_sources(&self) -> Result<Vec<Source>> {
            Ok(Vec::new())
        }
    }

    fn render(theme: Theme, configure: impl FnOnce(&mut App)) -> Buffer {
        let mut app = App::new(Arc::new(NoopBackend), crate::config::Config::default());
        app.theme = theme;
        configure(&mut app);

        let backend = TestBackend::new(160, 40);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("render succeeds");
        terminal.backend().buffer().clone()
    }

    fn find_text(buffer: &Buffer, needle: &str) -> (u16, u16) {
        for y in 0..buffer.area().height {
            for start_x in 0..buffer.area().width {
                let suffix: String = (start_x..buffer.area().width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                if suffix.starts_with(needle) {
                    return (start_x, y);
                }
            }
        }
        panic!("did not find {needle:?} in rendered buffer");
    }

    fn is_wide_continuation(buffer: &Buffer, index: usize) -> bool {
        let width = buffer.area().width as usize;
        let x = index % width;
        x > 0 && UnicodeWidthStr::width(buffer.content()[index - 1].symbol()) > 1
    }

    fn assert_no_reset_cells(buffer: &Buffer, area: Rect) {
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let index = y as usize * buffer.area().width as usize + x as usize;
                if is_wide_continuation(buffer, index) {
                    continue;
                }
                let cell = &buffer[(x, y)];
                assert_ne!(cell.fg, Color::Reset, "reset foreground at ({x}, {y})");
                assert_ne!(cell.bg, Color::Reset, "reset background at ({x}, {y})");
            }
        }
    }

    fn assert_text_style(buffer: &Buffer, needle: &str, foreground: Color, background: Color) {
        let (x, y) = find_text(buffer, needle);
        let cell = &buffer[(x, y)];
        assert_eq!(cell.fg, foreground, "{needle:?} foreground");
        assert_eq!(cell.bg, background, "{needle:?} background");
    }

    #[test]
    fn every_preset_owns_the_rendered_root_colors() {
        for theme in [Theme::original(), Theme::retro(), Theme::nord()] {
            let buffer = render(theme, |_| {});
            assert_no_reset_cells(&buffer, *buffer.area());

            let spacer = &buffer[(0, theme::LOGO_HEIGHT)];
            assert_eq!(spacer.fg, theme.text_primary);
            assert_eq!(spacer.bg, theme.background);
        }
    }

    #[test]
    fn terminal_preset_preserves_terminal_default_colors() {
        let theme = Theme::terminal();
        let buffer = render(theme, |_| {});
        let spacer = &buffer[(0, theme::LOGO_HEIGHT)];
        assert_eq!(spacer.fg, Color::Reset);
        assert_eq!(spacer.bg, Color::Reset);
    }

    #[test]
    fn rendered_status_and_badges_use_concrete_theme_pairs() {
        for theme in [Theme::original(), Theme::retro(), Theme::nord()] {
            let error = render(theme, |app| {
                app.status_message = "Error: test".to_string();
            });
            assert_text_style(&error, "Error: test", theme.error, theme.surface);

            let msstore = render(theme, |app| {
                app.source_filter = SourceFilter::MsStore;
            });
            assert_text_style(&msstore, "msstore", theme.on_selection, theme.selection);
        }
    }

    #[test]
    fn overlays_repaint_cells_after_clear() {
        for theme in [Theme::original(), Theme::retro(), Theme::nord()] {
            let confirm = render(theme, |app| {
                app.confirm = Some(ConfirmDialog {
                    message: "Proceed with operation?".to_string(),
                    operation: Operation::Upgrade {
                        id: "Example.Package".to_string(),
                        scope: crate::models::InstallScope::Unknown,
                    },
                });
            });
            assert_text_style(
                &confirm,
                "Proceed with operation?",
                theme.text_primary,
                theme.surface,
            );
            assert_no_reset_cells(&confirm, centered_rect(50, 20, *confirm.area()));

            let help = render(theme, |app| app.show_help = true);
            assert_text_style(&help, "Move up / down", theme.text_primary, theme.surface);
            assert_no_reset_cells(&help, centered_rect(60, 70, *help.area()));

            let version = render(theme, |app| {
                app.input_mode = InputMode::VersionInput;
                app.version_input = "1.2.3".to_string();
            });
            assert_text_style(&version, "1.2.3", theme.text_primary, theme.surface);
            assert_no_reset_cells(&version, centered_rect(55, 25, *version.area()));
        }
    }

    fn buffer_lines(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area().height)
            .map(|y| {
                (0..buffer.area().width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn grouped_installed_view_shows_install_date_and_each_publisher_once() {
        let buffer = render(Theme::original(), |app| {
            app.mode = AppMode::Installed;
            app.group_by_publisher = true;
            app.packages = [
                ("Edge", "Microsoft", "2024-01-05"),
                ("Git", "Git Team", ""),
                ("Code", "Microsoft", "2025-02-10"),
            ]
            .into_iter()
            .map(|(name, publisher, date)| Package {
                name: name.to_string(),
                id: format!("{name}.App"),
                version: "1.0".to_string(),
                publisher: publisher.to_string(),
                size: String::new(),
                install_date: date.to_string(),
                available_version: String::new(),
                source: "winget".to_string(),
                install_scope: crate::models::InstallScope::Unknown,
                pin_state: Default::default(),
            })
            .collect();
            app.apply_filter();
            app.selected = 0; // Git: keep the cursor off the Microsoft rows
        });
        let lines = buffer_lines(&buffer);
        let row = |name: &str| {
            lines
                .iter()
                .find(|line| line.contains(&format!("{name}.App")))
                .unwrap_or_else(|| panic!("{name} row rendered"))
        };
        assert!(lines.iter().any(|line| line.contains("by publisher")));
        assert!(lines.iter().any(|line| line.contains("Installed")));
        assert!(row("Edge").contains("Microsoft") && row("Edge").contains("2024-01-05"));
        assert!(!row("Code").contains("Microsoft") && row("Code").contains("2025-02-10"));
        assert!(row("Git").contains("Git Team") && row("Git").contains('—'));
    }

    #[test]
    fn selected_upgrade_row_keeps_a_continuous_selection_background() {
        for theme in [Theme::original(), Theme::retro(), Theme::nord()] {
            let buffer = render(theme, |app| {
                app.mode = AppMode::Upgrades;
                app.packages = vec![Package {
                    name: "Example Package".to_string(),
                    id: "Example.Package".to_string(),
                    version: "1.0".to_string(),
                    publisher: String::new(),
                    size: String::new(),
                    install_date: String::new(),
                    available_version: "2.0".to_string(),
                    source: "winget".to_string(),
                    install_scope: crate::models::InstallScope::Unknown,
                    pin_state: Default::default(),
                }];
                app.filtered_packages = app.packages.clone();
            });
            assert_text_style(&buffer, "2.0", theme.on_accent, theme.accent);
        }
    }

    #[test]
    fn installed_and_upgrade_rows_show_install_scope() {
        for mode in [AppMode::Installed, AppMode::Upgrades] {
            let buffer = render(Theme::original(), |app| {
                app.mode = mode;
                app.packages = vec![Package {
                    name: "Example Package".to_string(),
                    id: "Example.Package".to_string(),
                    version: "1.0".to_string(),
                    publisher: String::new(),
                    size: String::new(),
                    install_date: String::new(),
                    available_version: "2.0".to_string(),
                    source: "winget".to_string(),
                    install_scope: crate::models::InstallScope::Machine,
                    pin_state: Default::default(),
                }];
                app.filtered_packages = app.packages.clone();
            });
            find_text(&buffer, "Scope");
            find_text(&buffer, "Machine");
        }
    }

    #[test]
    fn focused_panel_has_a_non_color_marker() {
        let list_focused = render(Theme::original(), |_| {});
        find_text(&list_focused, "> Installed");

        let detail_focused = render(Theme::original(), |app| {
            app.focus = FocusZone::DetailPanel;
        });
        find_text(&detail_focused, "> Package Details");
    }

    #[test]
    fn truncate_ascii_within_limit() {
        assert_eq!(truncate("hello", 10), "hello");
    }

    #[test]
    fn truncate_ascii_at_exact_limit() {
        assert_eq!(truncate("hello", 5), "hello");
    }

    #[test]
    fn truncate_ascii_over_limit() {
        // "hello world" = 11 chars; max=8 -> keep 7 + ellipsis
        assert_eq!(truncate("hello world", 8), "hello w\u{2026}");
    }

    #[test]
    fn truncate_cjk_within_limit() {
        // Each CJK char is 2 display columns; "你好" = 4 cols, max=5
        assert_eq!(truncate("你好", 5), "你好");
    }

    #[test]
    fn truncate_cjk_over_limit() {
        // "你好世界" = 8 display cols; max=5 -> keep 2 cols (one CJK) + ellipsis
        // budget=4 -> "你好" (4 cols) fits, "你好世" would be 6 > 4
        assert_eq!(truncate("你好世界", 5), "你好\u{2026}");
    }

    #[test]
    fn truncate_mixed_ascii_cjk() {
        // "hi你好" = 2 + 4 = 6 cols; max=5 -> keep "hi你" (4 cols) + ellipsis
        assert_eq!(truncate("hi你好", 5), "hi你\u{2026}");
    }

    #[test]
    fn truncate_empty_string_returns_empty() {
        assert_eq!(truncate("", 10), "");
        assert_eq!(truncate("", 0), "");
    }

    #[test]
    fn truncate_zero_max_returns_empty() {
        assert_eq!(truncate("hello", 0), "");
    }

    #[test]
    fn sort_header_returns_plain_label_when_inactive() {
        assert_eq!(
            sort_header("Version", SortField::Version, SortField::Name, SortDir::Asc),
            "Version"
        );
    }

    #[test]
    fn sort_header_appends_indicator_when_active() {
        assert_eq!(
            sort_header(
                "Version",
                SortField::Version,
                SortField::Version,
                SortDir::Desc
            ),
            "Version ↓"
        );
    }

    // ── centered_rect ─────────────────────────────────────────────────────────

    #[test]
    fn centered_rect_fills_at_100_percent() {
        let area = Rect::new(0, 0, 80, 24);
        let result = centered_rect(100, 100, area);
        // At 100% the margins are 0 each side; the middle constraint gets the full space
        assert_eq!(result.width, area.width);
        assert_eq!(result.height, area.height);
    }

    #[test]
    fn centered_rect_50_percent_is_roughly_centered() {
        let area = Rect::new(0, 0, 80, 24);
        let result = centered_rect(50, 50, area);
        // Width and height should be close to 50 % of parent
        assert!(
            result.width >= 38 && result.width <= 42,
            "width={}",
            result.width
        );
        assert!(
            result.height >= 10 && result.height <= 14,
            "height={}",
            result.height
        );
        // The rect must fit inside the parent area
        assert!(result.x >= area.x);
        assert!(result.y >= area.y);
        assert!(result.x + result.width <= area.x + area.width);
        assert!(result.y + result.height <= area.y + area.height);
    }

    #[test]
    fn centered_rect_is_contained_within_parent() {
        let area = Rect::new(5, 3, 60, 20);
        let result = centered_rect(60, 70, area);
        assert!(result.x >= area.x, "left edge outside parent");
        assert!(result.y >= area.y, "top edge outside parent");
        assert!(
            result.x + result.width <= area.x + area.width,
            "right edge outside parent"
        );
        assert!(
            result.y + result.height <= area.y + area.height,
            "bottom edge outside parent"
        );
    }

    // ── word_wrap ─────────────────────────────────────────────────────────────

    #[test]
    fn word_wrap_empty_string_returns_one_empty_line() {
        assert_eq!(word_wrap("", 40), vec![""]);
    }

    #[test]
    fn word_wrap_single_word_within_limit() {
        assert_eq!(word_wrap("hello", 10), vec!["hello"]);
    }

    #[test]
    fn word_wrap_single_line_fits_exactly() {
        // "hello world" = 11 chars, fits in max=11
        assert_eq!(word_wrap("hello world", 11), vec!["hello world"]);
    }

    #[test]
    fn word_wrap_wraps_at_word_boundary() {
        // "hello world" with max=7: "hello" fits (5), " world" would be 5+1+5=11 > 7
        assert_eq!(word_wrap("hello world", 7), vec!["hello", "world"]);
    }

    #[test]
    fn word_wrap_three_words_wrap_correctly() {
        // "one two three" with max=7: "one two" = 7 fits; "three" on next line
        assert_eq!(word_wrap("one two three", 7), vec!["one two", "three"]);
    }

    #[test]
    fn word_wrap_zero_max_returns_text_as_single_line() {
        // zero max_width is a special case that returns the whole text unchanged
        assert_eq!(word_wrap("hello world", 0), vec!["hello world"]);
    }

    #[test]
    fn word_wrap_long_word_force_breaks() {
        // A single word longer than max_width must be split mid-word
        // "abcde" with max=3: ["abc", "de"]
        let lines = word_wrap("abcde", 3);
        assert_eq!(lines, vec!["abc", "de"]);
    }

    #[test]
    fn word_wrap_very_long_word_splits_into_multiple_lines() {
        // "abcdefgh" with max=3: ["abc", "def", "gh"]
        let lines = word_wrap("abcdefgh", 3);
        assert_eq!(lines, vec!["abc", "def", "gh"]);
    }

    #[test]
    fn word_wrap_preserves_paragraph_breaks() {
        // Two paragraphs separated by a newline produce separate output lines
        let input = "first line\nsecond line";
        let lines = word_wrap(input, 80);
        assert_eq!(lines, vec!["first line", "second line"]);
    }

    #[test]
    fn word_wrap_each_line_is_within_max_width() {
        let text = "The quick brown fox jumps over the lazy dog";
        let max = 15;
        let lines = word_wrap(text, max);
        for line in &lines {
            let w = unicode_width::UnicodeWidthStr::width(line.as_str());
            assert!(
                w <= max,
                "line {:?} has display width {} > {}",
                line,
                w,
                max
            );
        }
        // Reassembled text should contain all words
        let rejoined = lines.join(" ");
        assert_eq!(
            rejoined.split_whitespace().collect::<Vec<_>>(),
            text.split_whitespace().collect::<Vec<_>>()
        );
    }

    #[test]
    fn word_wrap_cjk_respects_display_width() {
        // Each CJK char is 2 display columns; "你好世界" = 8 cols
        // With max=4: "你好" (4) fits on one line, "世界" on the next
        let lines = word_wrap("你好世界", 4);
        assert_eq!(lines, vec!["你好", "世界"]);
    }

    #[test]
    fn word_wrap_blank_line_between_paragraphs_preserved() {
        // `str::lines()` yields an empty string for a blank line, which must
        // surface as its own empty output line rather than being dropped.
        let lines = word_wrap("first\n\nsecond", 80);
        assert_eq!(lines, vec!["first", "", "second"]);
    }

    #[test]
    fn word_wrap_width_one_force_breaks_each_character() {
        let lines = word_wrap("abc", 1);
        assert_eq!(lines, vec!["a", "b", "c"]);
    }
}
