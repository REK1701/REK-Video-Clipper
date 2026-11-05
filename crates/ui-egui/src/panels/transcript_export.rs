//! File ▸ Export ▸ Transcript… and the Transcript tab's Export… button: the transcript export settings dialog.
//! The File Format menu lists what `transcript.export` writes (Word `.docx`, Word `.doc`, Rich Text `.rtf`, plain text
//! `.txt`); two checkboxes leave the speaker names or the times out. OK asks for the file name with only that format's
//! extension (the host's save panel) and runs `transcript.export` with it. A name typed with another of these
//! extensions is written in that format, since that is the file the save dialog asked about; any other name gets the
//! chosen format's extension ([`destination`]). The format written last (`transcript_export_format` in the UI state) is
//! offered the next time. With a `path` the command runs directly (agents).
//!
//! Automation ids: `transcriptExport.format`, `transcriptExport.format.option.<ext>` (`docx`, `doc`, `rtf`, `txt`),
//! `transcriptExport.speakers`, `transcriptExport.timecodes`, `transcriptExport.ok`, `transcriptExport.cancel`.

use crate::widgets::CenteredDialog as _;
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::native_dialogs::FileDialog;

/// The formats, as the command names them, with how each is described.
const FORMATS: [(&str, &str); 4] =
    [("docx", "Word Document (.docx)"), ("doc", "Word 97–2003 Document (.doc)"), ("rtf", "Rich Text Format (.rtf)"), ("txt", "Plain Text (.txt)")];

#[derive(Clone, Debug)]
struct Draft {
    /// Index in [`FORMATS`].
    format: usize,
    speakers: bool,
    timecodes: bool,
}

fn draft_id() -> egui::Id {
    egui::Id::unique("transcript-export-draft")
}

fn index_of(ext: &str) -> Option<usize> {
    FORMATS.iter().position(|(e, _)| e.eq_ignore_ascii_case(ext))
}

/// Open the dialog with `transcript.export`'s parameters (no `path`). A `format`, `speakers` or `timecodes` among them
/// is taken; otherwise the format chosen last, or Word.
pub fn open(app: &FilmcraftApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let format =
        params.get("format").and_then(Value::as_str).and_then(index_of).or_else(|| app.ui.transcript_export_format.as_deref().and_then(index_of)).unwrap_or(0);
    let flag = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(true);
    ctx.data_mut(|m| m.insert_temp(draft_id(), Some(Draft { format, speakers: flag("speakers"), timecodes: flag("timecodes") })));
    Ok(json!({"dialog": "transcriptExport"}))
}

pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(Some(mut d)) = ctx.data(|m| m.get_temp::<Option<Draft>>(draft_id())) else { return };
    let mut close = false;
    let mut apply = false;
    let mut elems: Vec<(String, egui::Rect, String)> = Vec::new();
    let shown = tl!("Transcript Export Settings");
    egui::Window::new(shown).id(egui::Id::unique("Transcript Export Settings")).collapsible(false).resizable(false).centered(ctx).show(ctx, |ui| {
        ui.set_min_width(360.0);
        egui::Grid::new("transcript-export-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(tl!("File Format"));
            let current = FORMATS.get(d.format).map_or("", |f| f.1);
            let r = craft_ui::ComboBox::from_id_salt("transcript-export-format").selected_text(current).width(260.0).show_ui(ui, |ui| {
                for (i, (ext, label)) in FORMATS.iter().enumerate() {
                    let o = ui.selectable_value(&mut d.format, i, *label);
                    elems.push((format!("transcriptExport.format.option.{ext}"), o.rect, (*label).into()));
                }
            });
            elems.push(("transcriptExport.format".into(), r.response.rect, current.into()));
            ui.end_row();
            ui.label("");
            let sp = ui.checkbox(&mut d.speakers, tl!("Speaker names"));
            elems.push(("transcriptExport.speakers".into(), sp.rect, "Speaker names".into()));
            ui.end_row();
            ui.label("");
            let tc = ui.checkbox(&mut d.timecodes, tl!("Timecodes"));
            elems.push(("transcriptExport.timecodes".into(), tc.rect, "Timecodes".into()));
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let c = ui.button(tl!("Cancel"));
            elems.push(("transcriptExport.cancel".into(), c.rect, "Cancel".into()));
            if c.clicked() {
                close = true;
            }
            let o = ui.add(egui::Button::new(egui::RichText::new(tl!("OK")).color(egui::Color32::WHITE)).fill(app.tokens.accent));
            elems.push(("transcriptExport.ok".into(), o.rect, "OK".into()));
            if o.clicked() {
                apply = true;
            }
        });
    });
    for (id, r, l) in elems {
        app.auto.add(&id, r, &l);
    }
    if crate::widgets::escape_closes(ctx) {
        close = true;
    }
    if apply {
        close = true;
        let (ext, label) = FORMATS.get(d.format).copied().unwrap_or(FORMATS[0]);
        app.ui.transcript_export_format = Some(ext.to_string());
        let name = app.session.state.active_sequence.and_then(|s| app.session.project.item(s)).map(|i| i.name.clone()).unwrap_or_default();
        let stem = if name.trim().is_empty() { "Transcript".to_string() } else { name.replace([' ', '/', '\\', ':'], "_") };
        let dialog = FileDialog::save_as(label, &[ext], &format!("{stem}.{ext}"));
        if dialog.available(&app.hooks) {
            let (speakers, timecodes) = (d.speakers, d.timecodes);
            app.pick_ui(dialog, move |app, paths| {
                let Some(answered) = paths.into_iter().next() else { return };
                let (path, format) = destination(&answered, ext);
                // the save dialog asked before replacing what was typed, not the name with the extension added
                if path != answered {
                    match app.session.services.file_size(&path) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Ok(_) => {
                            let name = std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                            app.ui.status = tlf!("{name} already exists, so nothing was exported. To replace it, choose it in the save dialog.", name);
                            return;
                        }
                        Err(e) => {
                            app.ui.status = format!("Cannot check export destination: {e}");
                            return;
                        }
                    }
                }
                app.ui.transcript_export_format = Some(format.to_string());
                let p = json!({"path": path, "format": format, "speakers": speakers, "timecodes": timecodes});
                match app.session.execute("transcript.export", p) {
                    Ok(v) => {
                        let path = v["path"].as_str().unwrap_or_default();
                        app.ui.status = tlf!("Exported {path}", path);
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            });
        } else {
            app.ui.status = "no save dialog available: run the command with a `path`".into();
        }
    }
    ctx.data_mut(|m| m.insert_temp(draft_id(), if close { None } else { Some(d) }));
}

/// Where to write, and in which format, from the save dialog's answer and the chosen format: a name typed with one of
/// the formats' extensions, in any case (`talk.RTF`), is the user's choice (that file, in that format); any other name
/// gets the chosen format's extension (`talk` and `talk.` give `talk.docx`, `talk.final` gives `talk.final.docx`).
fn destination(path: &str, chosen: &'static str) -> (String, &'static str) {
    let typed = std::path::Path::new(path).extension().and_then(|e| e.to_str());
    match typed.and_then(index_of).and_then(|i| FORMATS.get(i)) {
        Some((ext, _)) => (path.to_string(), *ext),
        None => (format!("{}.{}", path.trim_end_matches('.'), chosen), chosen),
    }
}

#[cfg(test)]
mod tests {
    use super::destination;

    #[test]
    fn a_saved_name_gives_the_file_and_its_format() {
        for (typed, saved, format) in [
            ("talk", "talk.docx", "docx"),
            ("talk.", "talk.docx", "docx"),
            ("talk.docx", "talk.docx", "docx"),
            ("TALK.RTF", "TALK.RTF", "rtf"),
            ("talk.doc", "talk.doc", "doc"),
            ("talk.txt", "talk.txt", "txt"),
            ("talk.final", "talk.final.docx", "docx"),
            ("/home/a.b/talk", "/home/a.b/talk.docx", "docx"),
        ] {
            assert_eq!(destination(typed, "docx"), (saved.to_string(), format), "{typed}");
        }
    }
}
