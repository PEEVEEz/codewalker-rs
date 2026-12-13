//! Small modal dialogs of the explorer (`Prompt.ShowDialog`, `MessageBox.Show`).

use cw_render::egui;

/// Which buttons a dialog has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buttons {
    /// OK only.
    #[allow(dead_code)] // kept for parity/state; not read yet
    Ok,
    /// OK and Cancel (prompts).
    OkCancel,
    /// Yes and No (confirmations).
    YesNo,
}

/// What the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// OK / Yes, with the text of the input field (if any).
    Yes(String),
    /// Cancel / No / closed.
    No,
}

/// A modal dialog.
#[derive(Clone, Debug)]
pub struct Dialog {
    /// Window title.
    pub title: String,
    /// Message text.
    pub message: String,
    /// Input field (prompt dialogs).
    pub input: Option<String>,
    /// Buttons.
    pub buttons: Buttons,
    focus: bool,
}

impl Dialog {
    /// `MessageBox` with OK.
    #[allow(dead_code)] // kept as API; its old UI caller was replaced by the tool panel
    pub fn message(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            input: None,
            buttons: Buttons::Ok,
            focus: true,
        }
    }
    /// `MessageBox` with Yes / No.
    pub fn confirm(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            input: None,
            buttons: Buttons::YesNo,
            focus: true,
        }
    }
    /// `Prompt.ShowDialog`: a text prompt with a default value.
    pub fn prompt(
        title: impl Into<String>,
        message: impl Into<String>,
        default: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            input: Some(default.into()),
            buttons: Buttons::OkCancel,
            focus: true,
        }
    }

    /// Draw; returns the answer once the user decided.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Answer> {
        let mut answer = None;
        egui::Window::new(&self.title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                egui::ScrollArea::vertical()
                    .id_salt("dialog_message")
                    .max_height(320.0)
                    .auto_shrink([true, true])
                    .show(ui, |ui| ui.label(&self.message));
                let mut submit = false;
                if let Some(t) = &mut self.input {
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(t).desired_width(400.0));
                    if self.focus {
                        r.request_focus();
                        self.focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = true;
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (yes, no) = match self.buttons {
                        Buttons::Ok => ("OK", None),
                        Buttons::OkCancel => ("OK", Some("Cancel")),
                        Buttons::YesNo => ("Yes", Some("No")),
                    };
                    if ui.button(yes).clicked() || submit {
                        answer = Some(Answer::Yes(self.input.clone().unwrap_or_default()));
                    }
                    if let Some(no) = no
                        && ui.button(no).clicked()
                    {
                        answer = Some(Answer::No);
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(Answer::No);
                }
            });
        answer
    }
}
