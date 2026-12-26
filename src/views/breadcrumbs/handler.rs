use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use super::{BreadcrumbsView, widget::clicked_index};
use crate::{
    app::config::Config,
    command::{Command, handler::CommandHandler, result::CommandResult},
    views::{ListingMode, contains},
};

impl CommandHandler for BreadcrumbsView {
    fn handle_command(&mut self, command: &Command) -> CommandResult {
        if let Some(mode) = ListingMode::transition(command) {
            self.mode = mode;
        }
        match command {
            Command::NavigatedDirectory { directory, .. } => self.set_directory(&directory.clone()),
            Command::RefreshedDirectory { directory, .. } => {
                // In bookmarks mode a follow-up Bookmarks command reloads the listing.
                if self.mode == ListingMode::Bookmarks {
                    self.directory.clone_from(&directory.path);
                    return CommandResult::Handled;
                }
                self.set_directory(&directory.clone())
            }
            // A search walks the directory behind the bookmarks.
            Command::StartSearch(_) | Command::ShowDirectory => self.restore_directory(),
            Command::Bookmarks { .. } => {
                self.set_path(&Config::global().bookmarks_dir());
                self.positions.clear();
                CommandResult::Handled
            }
            _ => CommandResult::NotHandled,
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> CommandResult {
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let x = event.column.saturating_sub(self.area.x);
                let y = event.row.saturating_sub(self.area.y);
                // Positions are populated in render(); guard against a stale area or no render yet.
                let Some(row) = self.positions.get(y as usize) else {
                    return CommandResult::Handled;
                };
                let has_tag = self.mode != ListingMode::Normal;
                let index = clicked_index(row, x, has_tag);
                if let Some(path) = index.and_then(|i| self.to_path(i)) {
                    Command::Open(path).into()
                } else {
                    CommandResult::Handled
                }
            }
            _ => CommandResult::Handled,
        }
    }

    fn should_handle_mouse(&self, event: MouseEvent) -> bool {
        contains(self.area, event)
    }
}
