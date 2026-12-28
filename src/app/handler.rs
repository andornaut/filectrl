use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::Handlers;
use crate::{
    app::{
        clipboard::ClipboardEntry,
        config::{Config, keybindings::Action},
    },
    command::{Command, PromptAction, handler::CommandHandler, result::CommandResult},
};

impl CommandHandler for Handlers {
    fn visit_command_handlers(&mut self, visitor: &mut dyn FnMut(&mut dyn CommandHandler)) {
        visitor(&mut self.file_system);
        visitor(&mut self.root);
    }

    fn handle_command(&mut self, command: &Command) -> CommandResult {
        match command {
            Command::SetClipboardEntry(None) => {
                if let Err(error) = self.clipboard.clear() {
                    return Command::AlertError(format!(
                        "Failed to clear the clipboard: {error:#}"
                    ))
                    .into();
                }
                CommandResult::Handled
            }
            // A confirmed delete clears the clipboard, which may name the removed
            // entries. The derived SetClipboardEntry(None) does the clear.
            Command::ConfirmDelete => CommandResult::from(Command::SetClipboardEntry(None)),
            Command::Paste(dest) => match self.clipboard.get_clipboard_entry() {
                Ok(Some((entry, true))) => entry.into_paste(dest.clone()).into(),
                Ok(Some((entry, false))) => Command::OpenPrompt(PromptAction::ConfirmPaste {
                    entry,
                    dest: dest.clone(),
                })
                .into(),
                Ok(None) => nothing_to_paste(self.clipboard.is_available()).into(),
                Err(error) => Command::AlertWarn(format!("{error:#}")).into(),
            },
            // A paste consumes the entry even when another window wrote it.
            Command::Copy { srcs, .. } => {
                self.clipboard.adopt(&ClipboardEntry::Copy(srcs.clone()));
                CommandResult::NotHandled
            }
            Command::Move { srcs, .. } => {
                self.clipboard.adopt(&ClipboardEntry::Move(srcs.clone()));
                CommandResult::NotHandled
            }
            Command::SetClipboardEntry(Some(entry)) => {
                match self.clipboard.set_clipboard_entry(entry) {
                    Ok(()) => CommandResult::Handled,
                    Err(error) => {
                        Command::AlertError(format!("Failed to update the clipboard: {error:#}"))
                            .into()
                    }
                }
            }
            Command::GetClipboardText => {
                if let Some(text) = self.clipboard.get_text() {
                    Command::ClipboardText(text).into()
                } else {
                    CommandResult::Handled
                }
            }
            Command::SetClipboardText(text) => {
                self.clipboard.set_text(text);
                CommandResult::Handled
            }
            _ => CommandResult::NotHandled,
        }
    }

    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> CommandResult {
        match Config::global().keybindings.normal_action(code, modifiers) {
            Some(Action::CancelTask) => Command::CancelTask.into(),
            // Over help or the picker, RootView closes the overlay instead.
            Some(Action::Quit | Action::Dismiss) if self.root.is_overlay_visible() => {
                CommandResult::NotHandled
            }
            // Confirmed first, since quitting ends any running file operation.
            Some(Action::Quit) => match self.file_system.task_count() {
                0 => Command::Quit.into(),
                tasks => Command::OpenPrompt(PromptAction::ConfirmQuit(tasks)).into(),
            },
            // Esc clears errors even when it also dismisses a notice.
            Some(Action::Dismiss) => {
                self.root.clear_alerts();
                self.root.next_to_dismiss().into()
            }
            _ => CommandResult::NotHandled,
        }
    }
}

/// The warning for a paste that found no entry. Without a system clipboard,
/// an entry from another window is unreachable, so that is said instead.
fn nothing_to_paste(system_clipboard: bool) -> Command {
    Command::AlertWarn(
        if system_clipboard {
            "Cannot paste: nothing has been copied or cut"
        } else {
            "Cannot paste: no system clipboard available"
        }
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{
        app::{broadcast_commands, clipboard::ClipboardEntry, tests::test_handlers as handlers},
        file_system::path_info::PathInfo,
        test_support::TempDir,
    };

    #[test]
    fn the_dismiss_key_is_left_to_help_while_it_is_shown() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        assert_eq!(
            CommandResult::from(Command::SetClipboardEntry(None)),
            handlers.handle_key(KeyCode::Esc, KeyModifiers::NONE)
        );

        handlers
            .root
            .handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert_eq!(
            CommandResult::NotHandled,
            handlers.handle_key(KeyCode::Esc, KeyModifiers::NONE)
        );
    }

    #[test_case(KeyCode::Char('q') ; "the quit key")]
    #[test_case(KeyCode::Esc ; "the dismiss key")]
    fn a_closing_key_over_help_is_left_to_the_overlay(code: KeyCode) {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        handlers
            .root
            .handle_key(KeyCode::Char('?'), KeyModifiers::NONE);

        assert_eq!(
            CommandResult::NotHandled,
            handlers.handle_key(code, KeyModifiers::NONE)
        );
    }

    #[test]
    fn a_paste_becomes_the_operation_the_clipboard_entry_names() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let (srcs, dest) = (vec![fixture.file("file.txt", 1)], fixture.directory());

        handlers.handle_command(&Command::SetClipboardEntry(Some(ClipboardEntry::Copy(
            srcs.clone(),
        ))));
        assert_eq!(
            CommandResult::from(Command::Copy {
                srcs: srcs.clone(),
                dest: dest.clone()
            }),
            handlers.handle_command(&Command::Paste(dest.clone()))
        );

        handlers.handle_command(&Command::SetClipboardEntry(Some(ClipboardEntry::Move(
            srcs.clone(),
        ))));
        assert_eq!(
            CommandResult::from(Command::Move {
                srcs,
                dest: dest.clone()
            }),
            handlers.handle_command(&Command::Paste(dest))
        );
    }

    #[test]
    fn a_paste_of_an_entry_this_window_did_not_write_asks_first() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let (file, dest) = (fixture.file("file.txt", 1), fixture.directory());
        let text = format!("mv {}", shell_words::quote(&file.path.to_string_lossy()));
        handlers.handle_command(&Command::SetClipboardText(text));

        assert_eq!(
            CommandResult::from(Command::OpenPrompt(PromptAction::ConfirmPaste {
                entry: ClipboardEntry::Move(vec![file]),
                dest: dest.clone(),
            })),
            handlers.handle_command(&Command::Paste(dest))
        );
    }

    /// Confirming hands the keys back, so a second `y` cannot start the paste
    /// again.
    #[test]
    fn confirming_a_paste_from_elsewhere_closes_its_prompt() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let (file, dest) = (fixture.file("file.txt", 1), fixture.directory());
        let text = format!("cp {}", shell_words::quote(&file.path.to_string_lossy()));
        handlers.handle_command(&Command::SetClipboardText(text));
        let key = |c| Command::Key(KeyCode::Char(c), KeyModifiers::NONE);
        broadcast_commands(&mut handlers, vec![Command::Paste(dest)]);
        assert_eq!(crate::command::InputMode::Prompt, handlers.root.mode());

        broadcast_commands(&mut handlers, vec![key('y')]);

        assert_eq!(crate::command::InputMode::Normal, handlers.root.mode());
    }

    #[test]
    fn only_esc_clears_the_alerts() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let error = Command::AlertError("boom".into());

        broadcast_commands(&mut handlers, vec![error.clone()]);
        broadcast_commands(&mut handlers, vec![Command::ShowDirectory]);
        assert_eq!(1, handlers.root.alert_count(), "a notice click");

        broadcast_commands(
            &mut handlers,
            vec![Command::Key(KeyCode::Esc, KeyModifiers::NONE)],
        );
        assert_eq!(0, handlers.root.alert_count(), "Esc");
    }

    /// What the next Esc clears, and whether there is an entry to paste.
    fn left(handlers: &mut Handlers, dest: &PathInfo) -> (Command, bool) {
        let can_paste = !matches!(
            Command::try_from(handlers.handle_command(&Command::Paste(dest.clone()))),
            Ok(Command::AlertWarn(_))
        );
        (handlers.root.next_to_dismiss(), can_paste)
    }

    #[test_case(true ; "cut before searching")]
    #[test_case(false ; "searched before cutting")]
    fn each_dismissal_clears_one_thing_and_the_clipboard_last(cut_first: bool) {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let (dir, file) = (fixture.directory(), fixture.file("file.txt", 1));
        let cut = Command::SetClipboardEntry(Some(ClipboardEntry::Move(vec![file.clone()])));
        // Loading the directory is generation 1, so the search is 2.
        let search = vec![
            Command::StartSearch("file".into()),
            Command::ListingBatch {
                items: vec![file],
                generation: 2,
            },
            Command::FilterChanged("txt".into()),
        ];
        let opened = handlers
            .file_system
            .run_once(Some(fixture.path().to_path_buf()))
            .unwrap();
        broadcast_commands(&mut handlers, opened);
        let key = |code| vec![Command::Key(code, KeyModifiers::NONE)];
        if cut_first {
            broadcast_commands(&mut handlers, vec![cut]);
            broadcast_commands(&mut handlers, search);
        } else {
            broadcast_commands(&mut handlers, search);
            // Marking clears the clipboard, so the mark comes before the cut.
            broadcast_commands(&mut handlers, key(KeyCode::Char('v')));
            broadcast_commands(&mut handlers, vec![cut]);
            assert_eq!((Command::ClearMarks, true), left(&mut handlers, &dir));
            broadcast_commands(&mut handlers, key(KeyCode::Esc));
        }

        assert_eq!(
            (Command::FilterChanged(String::new()), true),
            left(&mut handlers, &dir)
        );
        broadcast_commands(&mut handlers, key(KeyCode::Esc));
        assert_eq!((Command::ShowDirectory, true), left(&mut handlers, &dir));
        broadcast_commands(&mut handlers, key(KeyCode::Esc));
        assert_eq!(
            (Command::SetClipboardEntry(None), true),
            left(&mut handlers, &dir)
        );
        broadcast_commands(&mut handlers, key(KeyCode::Esc));
        assert!(!left(&mut handlers, &dir).1);
    }

    #[test]
    fn a_clean_paste_of_an_entry_from_elsewhere_consumes_it() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let (file, dest) = (fixture.file("file.txt", 1), fixture.directory());
        let text = format!("mv {}", shell_words::quote(&file.path.to_string_lossy()));
        handlers.handle_command(&Command::SetClipboardText(text));
        let paste = ClipboardEntry::Move(vec![file]).into_paste(dest.clone());

        assert_eq!(CommandResult::NotHandled, handlers.handle_command(&paste));
        handlers.handle_command(&Command::SetClipboardEntry(None));

        assert_eq!(
            CommandResult::from(Command::AlertWarn(
                "Cannot paste: no system clipboard available".into()
            )),
            handlers.handle_command(&Command::Paste(dest))
        );
    }

    #[test]
    fn a_paste_with_nothing_to_paste_and_no_system_clipboard_warns() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);

        assert_eq!(
            CommandResult::from(Command::AlertWarn(
                "Cannot paste: no system clipboard available".into()
            )),
            handlers.handle_command(&Command::Paste(fixture.directory()))
        );
    }

    /// The clipboard was read; what it names is the problem.
    #[test]
    fn a_paste_of_an_entry_whose_path_is_gone_names_the_path() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let file = fixture.file("file.txt", 1);
        handlers.handle_command(&Command::SetClipboardEntry(Some(ClipboardEntry::Copy(
            vec![file.clone()],
        ))));
        std::fs::remove_file(&file.path).unwrap();

        let Ok(Command::AlertWarn(message)) =
            Command::try_from(handlers.handle_command(&Command::Paste(fixture.directory())))
        else {
            panic!("expected a warning");
        };
        assert!(message.starts_with("Failed to access "), "{message}");
    }

    #[test]
    fn clearing_the_clipboard_entry_leaves_nothing_to_paste() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        handlers.handle_command(&Command::SetClipboardEntry(Some(ClipboardEntry::Copy(
            vec![fixture.file("file.txt", 1)],
        ))));

        assert_eq!(
            CommandResult::Handled,
            handlers.handle_command(&Command::SetClipboardEntry(None))
        );

        assert!(matches!(
            Command::try_from(handlers.handle_command(&Command::Paste(fixture.directory()))),
            Ok(Command::AlertWarn(_))
        ));
    }

    #[test]
    fn only_a_confirmed_delete_clears_the_clipboard() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let entry = ClipboardEntry::Copy(vec![fixture.file("file.txt", 1)]);
        handlers.handle_command(&Command::SetClipboardEntry(Some(entry.clone())));

        assert_eq!(
            CommandResult::NotHandled,
            handlers.handle_command(&Command::OpenPrompt(PromptAction::Delete(1)))
        );
        assert_eq!(
            CommandResult::NotHandled,
            handlers.handle_command(&Command::CancelPrompt)
        );
        assert_eq!(
            CommandResult::from(entry.into_paste(fixture.directory())),
            handlers.handle_command(&Command::Paste(fixture.directory()))
        );

        assert_eq!(
            CommandResult::from(Command::SetClipboardEntry(None)),
            handlers.handle_command(&Command::ConfirmDelete)
        );
    }

    /// No system clipboard exists under test, so this case is only reachable here.
    #[test]
    fn a_paste_with_nothing_to_paste_and_a_system_clipboard_says_nothing_was_copied() {
        assert_eq!(
            Command::AlertWarn("Cannot paste: nothing has been copied or cut".into()),
            nothing_to_paste(true)
        );
    }

    #[test]
    fn clipboard_text_is_read_back_as_written() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);

        handlers.handle_command(&Command::SetClipboardText("text".into()));

        assert_eq!(
            CommandResult::from(Command::ClipboardText("text".into())),
            handlers.handle_command(&Command::GetClipboardText)
        );
    }

    /// A task counts until its terminal progress is handled, which nothing feeds
    /// back here.
    #[test]
    fn quit_asks_first_while_file_operations_are_running() {
        let fixture = TempDir::new("handler");
        let mut handlers = handlers(&fixture);
        let paths: Vec<_> = ["a.txt", "b.txt"]
            .map(|name| {
                let path = fixture.path().join(name);
                std::fs::write(&path, b"x").unwrap();
                PathInfo::try_from(path.as_path()).unwrap()
            })
            .into();
        handlers.file_system.handle_command(&Command::Delete(paths));

        assert_eq!(
            CommandResult::from(Command::OpenPrompt(PromptAction::ConfirmQuit(2))),
            handlers.handle_key(KeyCode::Char('q'), KeyModifiers::NONE)
        );
    }

    #[test_case(KeyCode::Char('q'), KeyModifiers::NONE => CommandResult::from(Command::Quit) ; "quit while idle")]
    #[test_case(KeyCode::Char('K'), KeyModifiers::SHIFT => CommandResult::from(Command::CancelTask) ; "cancel task")]
    #[test_case(KeyCode::Esc, KeyModifiers::NONE => CommandResult::from(Command::SetClipboardEntry(None)) ; "dismiss with nothing else to clear")]
    #[test_case(KeyCode::Char('j'), KeyModifiers::NONE => CommandResult::NotHandled ; "an action another handler owns")]
    fn a_global_key_becomes_its_command(code: KeyCode, modifiers: KeyModifiers) -> CommandResult {
        let fixture = TempDir::new("handler");
        handlers(&fixture).handle_key(code, modifiers)
    }
}
