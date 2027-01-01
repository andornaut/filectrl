mod handler;
mod view;
mod widget;

use std::path::{Path, PathBuf};

use ratatui::{layout::Rect, style::Style};

use self::widget::{Position, spans};
use super::{ListingMode, as_dimension};
use crate::{
    command::result::CommandResult,
    file_system::path_info::{PathInfo, breadcrumbs},
};

#[derive(Default)]
pub(super) struct BreadcrumbsView {
    /// Each component as shown, with disguising characters escaped.
    breadcrumbs: Vec<String>,
    /// The path each breadcrumb names, index for index, since shown text is not always the real
    /// name.
    ancestors: Vec<PathBuf>,
    /// The directory behind the bookmarks view, which a search walks.
    directory: PathBuf,
    mode: ListingMode,
    area: Rect,
    positions: Vec<Vec<Position>>,
}

impl BreadcrumbsView {
    fn tag(&self) -> Option<&'static str> {
        match self.mode {
            ListingMode::Normal => None,
            ListingMode::Search => Some("[Search] "),
            ListingMode::Bookmarks => Some("[Bookmarks] "),
        }
    }

    fn display_breadcrumbs(&self) -> Vec<String> {
        match self.tag() {
            Some(tag) => {
                let mut display = vec![tag.to_string()];
                display.extend(self.breadcrumbs.iter().cloned());
                display
            }
            None => self.breadcrumbs.clone(),
        }
    }

    fn height(&self, width: u16) -> u16 {
        // The tag placeholder must match render(): a tag has no trailing separator.
        let tag_style = self.tag().map(|_| Style::default());
        let (container, _) = spans(
            &self.display_breadcrumbs(),
            width,
            tag_style,
            Style::default(),
            Style::default(),
            Style::default(),
        );
        as_dimension(container.len())
    }

    fn set_path(&mut self, path: &Path) {
        self.breadcrumbs = breadcrumbs(path);
        self.ancestors = path.ancestors().map(Path::to_path_buf).collect();
        self.ancestors.reverse();
    }

    fn set_directory(&mut self, directory: &PathInfo) -> CommandResult {
        self.directory.clone_from(&directory.path);
        self.set_path(directory.as_path());
        CommandResult::Handled
    }

    fn restore_directory(&mut self) -> CommandResult {
        if !self.directory.as_os_str().is_empty() {
            self.set_path(&self.directory.clone());
        }
        CommandResult::Handled
    }

    fn to_path(&self, index: usize) -> Option<PathInfo> {
        self.ancestors
            .get(index)
            .and_then(|path| PathInfo::try_from(path.as_path()).ok())
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use test_case::test_case;

    use super::*;
    use crate::{
        app::config::Config,
        command::{Command, handler::CommandHandler},
    };

    fn view(path: impl AsRef<Path>, mode: ListingMode) -> BreadcrumbsView {
        let mut view = BreadcrumbsView {
            mode,
            ..Default::default()
        };
        view.set_path(path.as_ref());
        view
    }

    #[test]
    fn a_refresh_while_showing_bookmarks_keeps_the_bookmarks_breadcrumbs() {
        Config::init_test();
        let mut v = view("/home/bookmarks", ListingMode::Bookmarks);

        // Following the watcher would show the working directory above a bookmarks listing.
        v.handle_command(&Command::RefreshedDirectory {
            directory: crate::file_system::path_info::PathInfo::try_from("/tmp").unwrap(),
            generation: 1,
        });

        assert_eq!(vec!["", "home", "bookmarks"], v.breadcrumbs);
    }

    /// A search from the bookmarks view walks, and the header names, the working directory.
    #[test]
    fn a_search_from_the_bookmarks_view_shows_the_directory_it_walks() {
        Config::init_test();
        let dir = |path: &str| crate::file_system::path_info::PathInfo::try_from(path).unwrap();
        let mut v = view("/", ListingMode::Normal);
        v.handle_command(&Command::NavigatedDirectory {
            directory: dir("/tmp"),
            generation: 1,
        });
        v.handle_command(&Command::Bookmarks { bookmarks: vec![] });
        v.handle_command(&Command::RefreshedDirectory {
            directory: dir("/usr"),
            generation: 2,
        });

        v.handle_command(&Command::StartSearch("q".into()));

        assert_eq!(vec!["", "usr"], v.breadcrumbs);
    }

    #[test]
    fn height_with_tag_does_not_wrap_at_the_exact_width() {
        // "[Search] "(9) + ""(0+1 sep) + "home"(4+1 sep) + "abcde"(5, last) = 20 columns.
        let v = view("/home/abcde", ListingMode::Search);
        assert_eq!(1, v.height(20));
        assert_eq!(2, v.height(19));
    }

    #[test]
    fn height_without_tag_is_unchanged() {
        // ""(0+1 sep) + "home"(4+1 sep) + "abcde"(5, last) = 11 columns.
        let v = view("/home/abcde", ListingMode::Normal);
        assert_eq!(1, v.height(11));
        assert_eq!(2, v.height(10));
    }

    #[test]
    fn clicking_a_breadcrumb_resolves_the_path_it_spells() {
        Config::init_test();
        let view = view("/tmp", ListingMode::Normal);

        assert_eq!(
            Some(std::path::PathBuf::from("/")),
            view.to_path(0).map(|info| info.path)
        );
        assert_eq!(
            Some(std::path::PathBuf::from("/tmp")),
            view.to_path(1).map(|info| info.path)
        );
        assert_eq!(None, view.to_path(2).map(|info| info.path));
    }

    /// The shown component escapes the bidi override, so a path joined from it would not exist.
    #[test]
    fn clicking_an_escaped_breadcrumb_resolves_the_real_name() {
        let dir = crate::test_support::TempDir::new("breadcrumbs_escaped");
        let escaped = dir.join("a\u{202e}b");
        let sub = escaped.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let view = view(&sub, ListingMode::Normal);
        let index = view.ancestors.len() - 2;
        assert_eq!("a\\u{202e}b", view.breadcrumbs[index]);

        assert_eq!(Some(escaped), view.to_path(index).map(|info| info.path));
    }

    /// Populates `positions` as `render` does, so a click can be dispatched without a terminal.
    fn lay_out(view: &mut BreadcrumbsView, width: u16) {
        let display = view.display_breadcrumbs();
        let tag_style = (view.mode != ListingMode::Normal).then(Style::default);
        let (_, positions) = super::widget::spans(
            &display,
            width,
            tag_style,
            Style::default(),
            Style::default(),
            Style::default(),
        );
        view.area = ratatui::layout::Rect {
            x: 5,
            y: 3,
            width,
            height: u16::try_from(positions.len()).expect("the fixture is a few rows"),
        };
        view.positions = positions;
    }

    fn click(view: &mut BreadcrumbsView, x: u16, y: u16) -> CommandResult {
        view.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: view.area.x + x,
            row: view.area.y + y,
            modifiers: KeyModifiers::NONE,
        })
    }

    // "[Search] " is 9 columns and "[Bookmarks] " 12, then the root's separator and "tmp".
    #[test_case(ListingMode::Search, 11 ; "search")]
    #[test_case(ListingMode::Bookmarks, 14 ; "bookmarks")]
    fn clicking_a_breadcrumb_while_a_tag_is_shown_addresses_the_directory_under_the_column(
        mode: ListingMode,
        x: u16,
    ) {
        Config::init_test();
        let mut v = view("/tmp", mode);
        lay_out(&mut v, 40);

        // The tag names no directory, so a click lands one breadcrumb earlier than its position.
        let result = click(&mut v, x, 0);

        let Ok(Command::Open(path)) = Command::try_from(result) else {
            panic!("expected the clicked breadcrumb to open");
        };
        assert_eq!(std::path::PathBuf::from("/tmp"), path.path);
    }

    #[test]
    fn clicking_a_wrapped_row_opens_the_breadcrumb_on_that_row() {
        Config::init_test();
        let dir = crate::test_support::TempDir::new("breadcrumbs_wrapped");
        let sub = dir.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let mut v = view(&sub, ListingMode::Normal);
        // One breadcrumb per row: the root, then each component.
        lay_out(&mut v, 1);

        for (y, expected) in [(0, Path::new("/")), (v.area.height - 1, sub.as_path())] {
            let Ok(Command::Open(path)) = Command::try_from(click(&mut v, 0, y)) else {
                panic!("expected the breadcrumb on row {y} to open");
            };
            assert_eq!(expected, path.path);
        }
    }

    #[test]
    fn clicking_the_tag_itself_opens_nothing() {
        Config::init_test();
        let mut v = view("/tmp", ListingMode::Search);
        lay_out(&mut v, 40);

        assert_eq!(CommandResult::Handled, click(&mut v, 2, 0));
    }

    #[test]
    fn search_after_bookmarks_shows_the_search_tag() {
        Config::init_test();
        let mut v = BreadcrumbsView::default();
        v.handle_command(&Command::Bookmarks { bookmarks: vec![] });
        assert_eq!(v.display_breadcrumbs()[0], "[Bookmarks] ");

        v.handle_command(&Command::StartSearch("q".into()));
        assert_eq!(v.display_breadcrumbs()[0], "[Search] ");
    }
}
