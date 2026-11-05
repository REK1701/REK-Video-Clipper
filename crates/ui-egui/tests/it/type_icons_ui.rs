//! The kind-of-item icons (video, sequence, audio, picture, graphic, bin) are told apart by colour and by the mark in them, and
//! every icon is drawn larger and heavier than the rectangle it is given. With `FILMCRAFT_UI_SHOTS=<dir>` the test also renders a
//! sheet of the icons and the Project panel with wgpu and writes PNGs there.

use egui::{Color32, Rect, pos2, vec2};
use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::icons::{self, Icon};
use serde_json::json;

const KINDS: [Icon; 6] = [Icon::Film, Icon::Sequence, Icon::Audio, Icon::Image, Icon::Adjust, Icon::Folder];

#[test]
fn each_kind_has_its_own_colour_and_none_else_has_one() {
    let colors: Vec<Color32> = KINDS.iter().map(|k| icons::type_color(*k).expect("a colour")).collect();
    for (i, a) in colors.iter().enumerate() {
        for b in &colors[..i] {
            // far enough apart to tell at a glance
            let d = (a.r() as i32 - b.r() as i32).abs() + (a.g() as i32 - b.g() as i32).abs() + (a.b() as i32 - b.b() as i32).abs();
            assert!(d > 120, "{a:?} and {b:?} are too alike");
        }
    }
    for other in [Icon::Trash, Icon::Export, Icon::Search, Icon::Plus, Icon::Captions] {
        assert!(icons::type_color(other).is_none(), "{other:?}");
    }
}

/// With `FILMCRAFT_UI_SHOTS`: the icons side by side at the sizes the bins use, and the real Project panel with one of each.
#[test]
fn icon_sheet_and_project_panel_shots() {
    let Some(dir) = std::env::var_os("FILMCRAFT_UI_SHOTS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let mut sheet = Harness::builder().with_size(vec2(520.0, 330.0)).wgpu().with_pixels_per_point(1.0).build_ui(|ui| {
        ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(0x1b, 0x1c, 0x24));
        for (row, size) in [16.0f32, 20.0, 28.0, 48.0].iter().enumerate() {
            for (i, k) in KINDS.iter().enumerate() {
                let c = pos2(40.0 + i as f32 * 64.0, 30.0 + [0.0, 40.0, 90.0, 170.0][row]);
                icons::paint_type(ui.painter(), Rect::from_center_size(c, vec2(*size, *size)), *k, false);
            }
            let c = pos2(40.0 + 6.0 * 64.0, 30.0 + [0.0, 40.0, 90.0, 170.0][row]);
            icons::paint_type(ui.painter(), Rect::from_center_size(c, vec2(*size, *size)), Icon::Film, true);
        }
        // the toolbar kind of icon, drawn the way the buttons draw them (a 14 px glyph in a button)
        for (i, k) in [Icon::Trash, Icon::Export, Icon::Plus, Icon::Search, Icon::Razor, Icon::Type, Icon::Link, Icon::Wrench].iter().enumerate() {
            let c = pos2(40.0 + i as f32 * 50.0, 290.0);
            icons::paint(ui.painter(), Rect::from_center_size(c, vec2(14.0, 14.0)), *k, Color32::from_rgb(0xc8, 0xca, 0xd8));
        }
    });
    sheet.run();
    sheet.render().expect("wgpu render").save(dir.join("icons-sheet.png")).unwrap();

    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.execute("file.newBin", json!({"name": "Master Videos"})).unwrap();
    s.execute("file.newAdjustmentLayer", json!({})).ok();
    s.execute("file.newBarsAndTone", json!({})).ok();
    s.execute("project.view.set", json!({"view": "List"})).unwrap();
    let mut app = FilmcraftApp::new(s);
    app.hooks = Default::default();
    let mut h = Harness::builder().with_size(vec2(1600.0, 980.0)).wgpu().with_pixels_per_point(1.0).build_eframe(move |_cc| app);
    for _ in 0..8 {
        h.step();
    }
    h.render().expect("wgpu render").save(dir.join("icons-project-panel.png")).unwrap();
}
