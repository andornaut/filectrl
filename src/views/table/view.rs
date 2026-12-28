use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    widgets::{Fill, StatefulWidget, TableState, Widget},
};

use super::{
    TableView,
    row_map::LineItemMap,
    widget::{item_height, row_widget_and_height, table_widget},
};
use crate::app::config::theme::Theme;
use crate::file_system::path_info::{PathInfo, now_local};
use crate::views::View;

const MIN_HEIGHT: u16 = 3; // header and two data lines
const MIN_WIDTH: u16 = 8;

impl View for TableView {
    fn constraint(&self, _: Rect) -> Constraint {
        Constraint::Min(MIN_HEIGHT)
    }

    fn render(&mut self, theme: &Theme, area: Rect, frame: &mut Frame<'_>) {
        if area.height < MIN_HEIGHT || area.width < MIN_WIDTH {
            self.hide();
            return;
        }

        let (block_area, scrollbar_area, table_area) = layout(area);

        // The scrollbar reads the mapper the table render builds.
        self.render_table_and_init_mapper(theme, table_area, frame.buffer_mut());
        self.render_scrollbar(theme, scrollbar_area, frame.buffer_mut());
        Self::render_1x1_block(theme, block_area, frame.buffer_mut());
    }
}

impl TableView {
    /// For a frame that draws no table, so clicks are not tested against the
    /// last layout.
    pub(in crate::views) fn hide(&mut self) {
        self.table_area = Rect::default();
        self.scrollbar_view.hide();
    }

    #[cfg(test)]
    pub(in crate::views) fn scrollbar_mut(&mut self) -> &mut super::ScrollbarView {
        &mut self.scrollbar_view
    }

    fn render_1x1_block(theme: &Theme, area: Rect, buf: &mut Buffer) {
        Fill::new(" ")
            .style(theme.table.header())
            .render(Rect { height: 1, ..area }, buf);
    }

    fn render_scrollbar(&mut self, theme: &Theme, area: Rect, buf: &mut Buffer) {
        let total = self.mapper.total_lines_count();
        let visible = self.mapper.visible_lines_count();
        let max_position = total.saturating_sub(visible);
        let position = scrollbar_position(
            self.drag_line,
            self.mapper.first_visible_line(),
            max_position,
        );
        self.scrollbar_view
            .render(theme, area, buf, position, max_position, visible);
    }

    fn render_table_and_init_mapper(&mut self, theme: &Theme, area: Rect, buf: &mut Buffer) {
        self.table_area = area;

        let column_constraints = self.columns.constraints(self.table_area.width);
        let relative_to_datetime = now_local();
        let search_root = self.content.search_root();
        let is_bookmarks = self.content.is_showing_bookmarks();
        let name_width = self.columns.name_width();
        let visible_lines_count = self.table_area.height.saturating_sub(1) as usize;

        let items = self.content.items_sorted();

        // Heights depend only on the name column width, the viewport height and
        // the listing, so they are cached across frames.
        let height = |item: &PathInfo| {
            item_height(
                name_width,
                visible_lines_count,
                item,
                is_bookmarks,
                search_root,
            ) as usize
        };
        let key = (name_width, visible_lines_count, self.content.revision());
        if self.height_cache_key != Some(key) || self.cached_heights.len() > items.len() {
            self.cached_heights = items.iter().map(height).collect();
            self.mapper = LineItemMap::new(&self.cached_heights, visible_lines_count, 0);
            self.height_cache_key = Some(key);
        } else if self.cached_heights.len() < items.len() {
            // An append does not bump the revision; measure only the new entries.
            let appended_from = self.cached_heights.len();
            self.cached_heights
                .extend(items[appended_from..].iter().map(height));
            self.mapper.extend(&self.cached_heights[appended_from..]);
        }

        // Own the scroll offset so only the visible window's rows are built.
        let selected = self.table_state.selected();
        let (start, end) = if self.wheel_scrolled {
            wheel_window(
                &self.cached_heights,
                visible_lines_count,
                self.first_visible_item,
            )
        } else {
            visible_window(
                &self.cached_heights,
                visible_lines_count,
                selected.unwrap_or(0),
                self.first_visible_item,
            )
        };
        self.first_visible_item = start;

        let rows: Vec<_> = items[start..end]
            .iter()
            .enumerate()
            .map(|(offset, item)| {
                let i = start + offset;
                let is_pending_delete = self.pending_delete.contains(item);
                let (row, _height) = row_widget_and_height(
                    theme,
                    self.clipboard.as_ref(),
                    name_width,
                    visible_lines_count,
                    relative_to_datetime,
                    item,
                    self.marks.contains(i),
                    is_pending_delete,
                    is_bookmarks,
                    search_root,
                );
                row
            })
            .collect();

        let table = table_widget(
            theme,
            column_constraints,
            rows,
            &self.header_labels,
            self.columns.sort_column(),
            self.columns.sort_direction(),
        );

        // A throwaway state: offset 0 and a window-relative selection.
        let mut render_state = TableState::default();
        if let Some(selected) = selected
            && selected >= start
            && selected < end
        {
            render_state.select(Some(selected - start));
        }
        StatefulWidget::render(table, area, buf, &mut render_state);

        self.mapper.set_window(start, visible_lines_count);
    }
}

/// The `[start, end)` range of items to render so `selected` stays visible,
/// keeping `prev_first` as the top item when possible.
pub(super) fn visible_window(
    item_heights: &[usize],
    viewport_lines: usize,
    selected: usize,
    prev_first: usize,
) -> (usize, usize) {
    let n = item_heights.len();
    if n == 0 || viewport_lines == 0 {
        return (0, 0);
    }
    let selected = selected.min(n - 1);
    let mut start = prev_first.min(selected);
    if !fits_from(item_heights, start, selected, viewport_lines) {
        start = highest_start_keeping_visible(item_heights, selected, viewport_lines);
    }

    window_from(item_heights, viewport_lines, start)
}

/// Whether items `start..=selected` fit within `viewport_lines`.
fn fits_from(item_heights: &[usize], start: usize, selected: usize, viewport_lines: usize) -> bool {
    let mut lines = 0;
    for &height in &item_heights[start..=selected] {
        lines += height;
        if lines > viewport_lines {
            return false;
        }
    }
    true
}

/// The window the wheel left: `first`, clamped so the window never starts past
/// the one that shows the last row.
fn wheel_window(item_heights: &[usize], viewport_lines: usize, first: usize) -> (usize, usize) {
    let n = item_heights.len();
    if n == 0 || viewport_lines == 0 {
        return (0, 0);
    }
    let start = first.min(highest_start_keeping_visible(
        item_heights,
        n - 1,
        viewport_lines,
    ));
    window_from(item_heights, viewport_lines, start)
}

fn window_from(item_heights: &[usize], viewport_lines: usize, start: usize) -> (usize, usize) {
    let mut end = start;
    let mut lines = 0;
    while end < item_heights.len() && lines < viewport_lines {
        lines += item_heights[end];
        end += 1;
    }
    (start, end)
}

/// The smallest `start` that still shows the selected item's last line, or
/// `selected` if that item is taller than the viewport.
pub(super) fn highest_start_keeping_visible(
    item_heights: &[usize],
    selected: usize,
    viewport_lines: usize,
) -> usize {
    let mut start = selected;
    let mut lines = item_heights[selected];
    while start > 0 && lines + item_heights[start - 1] <= viewport_lines {
        lines += item_heights[start - 1];
        start -= 1;
    }
    start
}

/// The thumb position: the dragged-to line during a drag, else the first
/// visible line. Clamped because the bottom-most window can underfill.
fn scrollbar_position(
    drag_line: Option<usize>,
    first_visible_line: usize,
    max_position: usize,
) -> usize {
    drag_line.unwrap_or(first_visible_line).min(max_position)
}

fn layout(area: Rect) -> (Rect, Rect, Rect) {
    let [table_area, mut scrollbar_area] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(1), Constraint::Length(1)].as_ref())
        .areas(area);
    let block_area = Rect {
        height: 1,
        ..scrollbar_area
    };
    scrollbar_area.y += 1;
    scrollbar_area.height -= 1;
    (block_area, scrollbar_area, table_area)
}

#[cfg(test)]
mod tests {
    use ratatui::{buffer::Buffer, layout::Rect};
    use test_case::test_case;

    use ratatui::crossterm::event::{
        KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    use super::{
        super::{
            TableView, columns::SortColumn, navigation::Reselect, row_map::LineItemMap,
            widget::item_height,
        },
        scrollbar_position, visible_window,
    };
    use crate::{
        app::{clipboard::ClipboardEntry, config::Config},
        command::{Command, handler::CommandHandler},
        file_system::path_info::PathInfo,
        test_support::TempDir,
    };

    #[test_case(Some(3), 5, 4 => 3 ; "a live drag tracks the cursor")]
    #[test_case(None, 5, 4 => 4 ; "after release, clamped to the end of the scale")]
    #[test_case(None, 2, 4 => 2 ; "with no drag, follows the first visible line")]
    fn scrollbar_position_cases(
        drag_line: Option<usize>,
        first_visible_line: usize,
        max_position: usize,
    ) -> usize {
        scrollbar_position(drag_line, first_visible_line, max_position)
    }

    #[test_case(&[1, 1, 1, 1], 2, 0 => (0, 2) ; "a window at the top")]
    #[test_case(&[1, 1, 1, 1], 2, 1 => (1, 3) ; "a window left where the wheel put it")]
    #[test_case(&[1, 1, 1, 1], 2, 9 => (2, 4) ; "no further than the one showing the last row")]
    #[test_case(&[], 2, 3 => (0, 0) ; "nothing to show")]
    fn wheel_window_cases(
        heights: &[usize],
        viewport_lines: usize,
        first: usize,
    ) -> (usize, usize) {
        super::wheel_window(heights, viewport_lines, first)
    }

    #[test_case(&[], 5, 0, 0 => (0, 0) ; "no items")]
    #[test_case(&[1, 1, 1], 0, 0, 0 => (0, 0) ; "no viewport")]
    #[test_case(&[1, 1, 1], 5, 0, 0 => (0, 3) ; "everything fits, filled from the top")]
    #[test_case(&[1; 10], 3, 3, 2 => (2, 5) ; "the selection is already visible")]
    #[test_case(&[1; 10], 3, 1, 5 => (1, 4) ; "the selection moved above the window")]
    #[test_case(&[1; 10], 3, 7, 0 => (5, 8) ; "the selection moved below, so it sits at the bottom")]
    #[test_case(&[1; 100], 3, 99, 0 => (97, 100) ; "a jump to the end anchors at the end")]
    #[test_case(&[1; 5], 3, 9, 0 => (2, 5) ; "a selection past the end anchors at the end")]
    #[test_case(&[1, 5, 1], 3, 1, 0 => (1, 2) ; "an item taller than the viewport")]
    #[test_case(&[1, 1, 3, 1], 3, 2, 0 => (2, 3) ; "narrowing grows the heights")]
    fn visible_window_cases(
        heights: &[usize],
        viewport_lines: usize,
        selected: usize,
        prev_first: usize,
    ) -> (usize, usize) {
        visible_window(heights, viewport_lines, selected, prev_first)
    }

    /// A table listing `dir`, loading but with nothing appended yet.
    fn loading_table(dir: &TempDir) -> TableView {
        Config::init_test();
        let mut table = TableView::default();
        table.begin_directory(PathInfo::try_from(dir.path()).unwrap(), Reselect::Top);
        table
    }

    fn entries(dir: &TempDir, names: &[&str]) -> Vec<PathInfo> {
        names
            .iter()
            .map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, b"x").unwrap();
                PathInfo::try_from(path.as_path()).unwrap()
            })
            .collect()
    }

    fn render(table: &mut TableView, width: u16, height: u16) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        table.render_table_and_init_mapper(Config::global().theme(), area, &mut buf);
        buf
    }

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn a_row_taller_than_the_viewport_is_cut_to_fit_and_rendered() {
        let dir = TempDir::new("table_tall_row");
        let mut table = loading_table(&dir);
        table.content.append(&entries(
            &dir,
            &["abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHI"],
        ));
        table.finish_directory();
        table.select(0);

        let buf = render(&mut table, 10, 4);

        let rows: Vec<String> = (1..4).map(|y| row_text(&buf, y)).collect();
        assert_eq!(vec!["abcdefghi…", "jklmnopqr…", "stuvwxyz0…"], rows);
        assert_eq!(3, table.mapper.total_lines_count());
    }

    fn assert_cache_is_a_full_rebuild(table: &TableView, visible_lines_count: usize) {
        let heights: Vec<usize> = table
            .content
            .items_sorted()
            .iter()
            .map(|item| {
                item_height(
                    table.columns.name_width(),
                    visible_lines_count,
                    item,
                    false,
                    None,
                ) as usize
            })
            .collect();
        assert_eq!(heights, table.cached_heights);
        let mut rebuilt = LineItemMap::new(&heights, visible_lines_count, 0);
        rebuilt.set_window(table.first_visible_item, visible_lines_count);
        assert_eq!(rebuilt, table.mapper);
    }

    /// A table listing `names`, loaded and sorted.
    fn loaded_table(dir: &TempDir, names: &[&str]) -> TableView {
        let mut table = loading_table(dir);
        table.content.append(&entries(dir, names));
        table.finish_directory();
        table
    }

    // Thirty rows with nine visible, scrolled to rows 5-13; every key lands on
    // a different row.
    #[test_case(7, KeyCode::Char('j') => 8 ; "next row")]
    #[test_case(7, KeyCode::Char('k') => 6 ; "previous row")]
    #[test_case(7, KeyCode::Char('g') => 0 ; "first row")]
    #[test_case(7, KeyCode::Char('G') => 29 ; "last row")]
    #[test_case(7, KeyCode::Char('z') => 14 ; "middle row of the listing")]
    #[test_case(7, KeyCode::Char('H') => 5 ; "top visible row")]
    #[test_case(7, KeyCode::Char('M') => 9 ; "middle visible row")]
    #[test_case(7, KeyCode::Char('L') => 13 ; "bottom visible row")]
    #[test_case(13, KeyCode::PageDown => 21 ; "page down from the bottom row")]
    #[test_case(5, KeyCode::PageUp => 0 ; "page up from the top row")]
    fn each_movement_key_moves_the_cursor_its_own_way(cursor: usize, code: KeyCode) -> usize {
        let dir = TempDir::new("table_movement_keys");
        let names: Vec<String> = (0..30).map(|i| format!("{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut table = loaded_table(&dir, &names);
        table.select(13);
        render(&mut table, 20, 10);
        table.select(cursor);
        render(&mut table, 20, 10);

        let modifiers = if matches!(code, KeyCode::Char(c) if c.is_ascii_uppercase()) {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        table.handle_key(code, modifiers);

        table.table_state.selected().unwrap()
    }

    #[test]
    fn a_click_after_scrolling_lands_on_the_row_drawn_under_it() {
        let dir = TempDir::new("table_scrolled_click");
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let mut table = loaded_table(&dir, &names);
        table.select(9);
        render(&mut table, 20, 4);
        table.select(8);
        render(&mut table, 20, 4);

        table.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });

        assert_eq!(
            Some("h"),
            table.selected_path().map(|path| path.display_name.as_str())
        );
    }

    /// One row per state, in a window scrolled off the top. Precedence: pending
    /// delete, then clipboard, then mark.
    #[test]
    fn each_row_is_drawn_in_the_style_of_its_state() {
        let dir = TempDir::new("table_row_styles");
        let mut table = loaded_table(&dir, &["a", "b", "c", "d", "e", "f"]);
        let items = table.content.items_sorted().to_vec();
        table.select(4);
        table.delete(); // `e` awaits confirmation
        table.select(3);
        table.toggle_mark();
        table.select(5);
        table.toggle_mark();
        table.handle_command(&Command::SetClipboardEntry(Some(ClipboardEntry::Copy(
            vec![items[4].clone(), items[5].clone()],
        ))));
        render(&mut table, 20, 5);
        table.select(2);

        let buf = render(&mut table, 20, 5);

        let theme = Config::global().theme();
        let background = |y: u16| buf[(0, y)].bg;
        assert_eq!(
            [
                theme.table.selected().bg,
                theme.table.marked().bg,
                theme.table.delete().bg,
                theme.clipboard.copy().bg,
            ],
            [1, 2, 3, 4].map(|y| Some(background(y)))
        );
    }

    #[test]
    fn the_header_points_the_way_the_sorted_column_runs() {
        let dir = TempDir::new("table_header");
        let mut table = loaded_table(&dir, &["a"]);

        let ascending = row_text(&render(&mut table, 20, 4), 0);
        table.sort_by(SortColumn::Name);
        let descending = row_text(&render(&mut table, 20, 4), 0);

        assert!(ascending.starts_with("[N]ame⌃"), "{ascending:?}");
        assert!(descending.starts_with("[N]ame⌄"), "{descending:?}");
    }

    #[test]
    fn the_row_height_cache_follows_appends_reorders_and_resizes() {
        let dir = TempDir::new("table_height_cache");
        let mut table = loading_table(&dir);
        let batches = [
            ["dddddddddddddddddddddddd", "a"],
            ["cc", "bbbbbbbbbbbbbbbbbbbbbbbb"],
            ["e", "ffffffffffffffffffffffff"],
        ];
        for batch in batches {
            table.content.append(&entries(&dir, &batch));
            render(&mut table, 20, 10);
            assert_cache_is_a_full_rebuild(&table, 9);
        }
        let appended = table.cached_heights.clone();

        table.finish_directory();
        render(&mut table, 20, 10);

        assert_ne!(appended, table.cached_heights, "the sort must move heights");
        assert_cache_is_a_full_rebuild(&table, 9);

        table.sort_by(SortColumn::Name);
        render(&mut table, 20, 10);

        assert_cache_is_a_full_rebuild(&table, 9);

        let wrapped = table.cached_heights.clone();
        render(&mut table, 30, 10);

        assert_ne!(
            wrapped, table.cached_heights,
            "the widening must unwrap rows"
        );
        assert_cache_is_a_full_rebuild(&table, 9);
    }
}
