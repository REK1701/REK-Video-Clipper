//! Software updates, background check at startup, and startup prompt modal.
//!
//! The check reads the newest release of REK Video Clipper's own GitHub repository ([`UPDATE_REPO`]). If that were
//! empty the app would have no release feed: the check at start stays off and Help ▸ Check for Updates says so.
//!
//! This app is installed by its Setup, which the user runs by hand, so the prompt only offers the release page (its
//! Download button). The library's one-click "update and restart" is not used: it needs a per-user package and a code
//! signature this app does not have.

use serde_json::Value;

use crate::FilmcraftApp;

/// The GitHub `owner/repo` whose releases hold this app's updates. The repository must be public so the app can read
/// it. Set it here and nowhere else.
pub const UPDATE_REPO: &str = "REK1701/REK-Video-Clipper";

/// This product, as its releases and installers know it.
#[cfg(not(target_arch = "wasm32"))]
pub const APP: craft_update::app::App = craft_update::app::App::new("rek-video-clipper", "REK Video Clipper", "Video editing, color and sound", UPDATE_REPO);

/// Whether there is a release feed to ask.
pub const fn configured() -> bool {
    !UPDATE_REPO.is_empty()
}

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError, channel},
};

#[cfg(not(target_arch = "wasm32"))]
use craft_update::dialog::{StartupPrompt, StartupPromptResponse};

/// What a check for a newer release came to: the release, nothing newer, or why it could not tell.
#[cfg(not(target_arch = "wasm32"))]
type Answer = Result<Option<craft_update::Release>, String>;

/// Asks for the newest release (blocking, on its own thread). Tests stand in for the network with one.
#[cfg(not(target_arch = "wasm32"))]
type Source = Arc<dyn Fn() -> Answer + Send + Sync>;

pub(crate) struct Runtime {
    /// The check running now, if any.
    #[cfg(not(target_arch = "wasm32"))]
    check: Option<Receiver<Answer>>,
    /// Replaces the network (tests).
    #[cfg(not(target_arch = "wasm32"))]
    source: Option<Source>,
    /// The desktop app turns the check at start on; tests and the web build leave it off.
    #[cfg(not(target_arch = "wasm32"))]
    startup_check: bool,
    /// The check at start has run (it runs once).
    #[cfg(not(target_arch = "wasm32"))]
    started: bool,
    /// Help ▸ Check for Updates was chosen and the check has not started yet.
    #[cfg(not(target_arch = "wasm32"))]
    check_requested: bool,
    /// The check running was asked for by the user, so its outcome is told in the window.
    #[cfg(not(target_arch = "wasm32"))]
    requested: bool,
    /// The prompt for a newer release.
    #[cfg(not(target_arch = "wasm32"))]
    prompt: Option<StartupPrompt>,
    /// The context of the last frame, to wake the UI when a check is queued from a menu callback.
    #[cfg(not(target_arch = "wasm32"))]
    repaint: Option<egui::Context>,
    pub(crate) manual_window_open: bool,
    pub(crate) status_message: Option<String>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            check: None,
            #[cfg(not(target_arch = "wasm32"))]
            source: None,
            #[cfg(not(target_arch = "wasm32"))]
            startup_check: false,
            #[cfg(not(target_arch = "wasm32"))]
            started: false,
            #[cfg(not(target_arch = "wasm32"))]
            check_requested: false,
            #[cfg(not(target_arch = "wasm32"))]
            requested: false,
            #[cfg(not(target_arch = "wasm32"))]
            prompt: None,
            #[cfg(not(target_arch = "wasm32"))]
            repaint: None,
            manual_window_open: false,
            status_message: None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Runtime {
    /// Starts a check on its own thread, unless one is running (which then becomes a requested one if this is).
    fn begin(&mut self, ctx: &egui::Context, requested: bool) {
        if requested {
            self.requested = true;
            (self.manual_window_open, self.status_message) = (true, Some(tl!("Checking for updates…").to_string()));
        }
        if self.check.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (source, ctx) = (self.source.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("update-check".into()).spawn(move || {
            let ask = || match source {
                Some(ask) => ask(),
                None => craft_update::Http::new(&format!("{}/Update", APP.name))
                    .and_then(|http| craft_update::check_for_update(&APP, &http, env!("CARGO_PKG_VERSION"))),
            };
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)).unwrap_or_else(|_| Err("the update check failed unexpectedly".into()));
            let _ = tx.send(answer);
            ctx.request_repaint();
        });
        match spawned {
            Ok(_) => self.check = Some(rx),
            Err(e) => self.finish(Err(format!("couldn't start the update check ({e})"))),
        }
    }

    /// Takes a finished check. A newer release opens the prompt; the other outcomes are told only to a user who asked.
    fn finish(&mut self, answer: Answer) {
        let requested = std::mem::take(&mut self.requested);
        match answer {
            Ok(Some(release)) => {
                if requested {
                    (self.manual_window_open, self.status_message) = (false, None);
                }
                if self.prompt.is_none() {
                    // Never the library's own "update and restart": this app is installed by its Setup, so the prompt
                    // offers the release page, where the new Setup is.
                    let mut prompt = StartupPrompt::new(&APP, release, env!("CARGO_PKG_VERSION"));
                    prompt.is_self_updating = false;
                    self.prompt = Some(prompt);
                }
            }
            Ok(None) => {
                if requested {
                    (self.manual_window_open, self.status_message) = (
                        true,
                        Some(tl!("REK Video Clipper {version} is currently the newest version available.").replace("{version}", env!("CARGO_PKG_VERSION"))),
                    );
                }
            }
            Err(e) => {
                log::warn!("update check failed: {e}");
                if requested {
                    (self.manual_window_open, self.status_message) = (true, Some(tl!("Could not check for updates:\n{error}").replace("{error}", &e)));
                }
            }
        }
    }
}

impl FilmcraftApp {
    /// Whether the app asks for a newer release when it starts (off until the desktop app turns it on, and always off
    /// while there is no release feed).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_startup_update_check(&mut self, on: bool) {
        self.updates_rt.startup_check = on && configured();
    }
}

/// Help ▸ Check for Updates…: asks the release feed for a newer version and says what it found.
pub(crate) fn check(app: &mut FilmcraftApp) -> Result<Value, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !configured() {
            app.updates_rt.manual_window_open = true;
            app.updates_rt.status_message = Some(tl!("This copy has no update feed set up yet.").to_string());
            return Ok(Value::Null);
        }
        app.updates_rt.check_requested = true;
        if let Some(ctx) = &app.updates_rt.repaint {
            ctx.request_repaint();
        }
        Ok(Value::Null)
    }
    #[cfg(target_arch = "wasm32")]
    {
        app.updates_rt.manual_window_open = true;
        app.updates_rt.status_message = Some("Update check is not supported in the web browser.".into());
        Ok(Value::Null)
    }
}

pub(crate) fn tick(app: &mut FilmcraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let rt = &mut app.updates_rt;
        rt.repaint = Some(ctx.clone());
        if std::mem::take(&mut rt.check_requested) {
            rt.begin(ctx, true);
        } else if rt.startup_check && !std::mem::replace(&mut rt.started, true) {
            rt.begin(ctx, false);
        }
        if let Some(rx) = &rt.check {
            match rx.try_recv() {
                Ok(answer) => {
                    rt.check = None;
                    rt.finish(answer);
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    rt.check = None;
                    rt.finish(Err("the update check stopped unexpectedly".into()));
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, ctx);
}

pub(crate) fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Download opens the release page; Later (or Escape) puts the prompt away until the next start.
        let mut open_url = None;
        if let Some(prompt) = &mut app.updates_rt.prompt {
            match prompt.show(ctx) {
                StartupPromptResponse::Pending => {}
                StartupPromptResponse::Download => {
                    open_url = Some(prompt.release.html_url.clone());
                    app.updates_rt.prompt = None;
                }
                StartupPromptResponse::Later | StartupPromptResponse::UpdateAndRestart => app.updates_rt.prompt = None,
            }
        }
        if let Some(url) = open_url {
            crate::links::open(app, ctx, &url);
        }
    }

    if app.updates_rt.manual_window_open {
        let mut open = true;
        egui::Window::new(crate::i18n::t("REK Video Clipper Updates"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                if let Some(msg) = &app.updates_rt.status_message {
                    ui.label(msg);
                }
                ui.add_space(8.0);
                if ui.button(crate::i18n::t("OK")).clicked() {
                    app.updates_rt.manual_window_open = false;
                }
            });
        if !open {
            app.updates_rt.manual_window_open = false;
        }
    }

    // Closing the window while a check still runs leaves that check quiet, like the one at start.
    #[cfg(not(target_arch = "wasm32"))]
    if !app.updates_rt.manual_window_open {
        app.updates_rt.requested = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_runtime_is_idle() {
        let rt = Runtime::default();
        assert!(!rt.manual_window_open);
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(!rt.startup_check);
            assert!(rt.prompt.is_none());
            assert!(rt.check.is_none());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn newer_release() -> craft_update::Release {
        craft_update::Release {
            tag: "v99.0.0".into(),
            version: craft_update::parse_version("99.0.0"),
            name: "REK Video Clipper 99.0.0".into(),
            html_url: "https://github.com/example/example/releases/tag/v99.0.0".into(),
            ..Default::default()
        }
    }

    /// An app whose check is answered by `answer`, which has asked once and been given the answer.
    #[cfg(not(target_arch = "wasm32"))]
    fn app_checked(answer: Answer) -> FilmcraftApp {
        let mut app = FilmcraftApp::new(filmcraft_engine::Session::default());
        app.updates_rt.source = Some(Arc::new(move || answer.clone()));
        let ctx = egui::Context::default();
        check(&mut app).expect("the check is queued");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            tick(&mut app, &ctx);
            if (app.updates_rt.check.is_none() && !app.updates_rt.check_requested) || std::time::Instant::now() > deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_newer_release_opens_a_prompt_that_downloads() {
        let app = app_checked(Ok(Some(newer_release())));
        let prompt = app.updates_rt.prompt.as_ref().expect("a prompt for the newer release");
        assert!(!prompt.is_self_updating, "the Setup is run by hand, so the button is Download, never Update and restart");
        assert_eq!(prompt.release.tag, "v99.0.0");
        assert!(!app.updates_rt.manual_window_open, "the prompt answers the check; no window besides it");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn nothing_newer_says_so_to_a_user_who_asked() {
        let app = app_checked(Ok(None));
        assert!(app.updates_rt.prompt.is_none());
        assert!(app.updates_rt.manual_window_open);
        let message = app.updates_rt.status_message.as_deref().unwrap_or_default();
        assert!(message.contains(env!("CARGO_PKG_VERSION")), "{message}");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_failed_check_says_why() {
        let app = app_checked(Err("no network".into()));
        assert!(app.updates_rt.prompt.is_none());
        assert!(app.updates_rt.manual_window_open);
        assert!(app.updates_rt.status_message.as_deref().unwrap_or_default().contains("no network"));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_check_at_start_stays_quiet_unless_there_is_a_release() {
        let mut app = FilmcraftApp::new(filmcraft_engine::Session::default());
        app.updates_rt.source = Some(Arc::new(|| Ok(None)));
        app.set_startup_update_check(true);
        let ctx = egui::Context::default();
        for _ in 0..400 {
            tick(&mut app, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
            if app.updates_rt.started && app.updates_rt.check.is_none() {
                break;
            }
        }
        assert!(app.updates_rt.started, "the check at start ran");
        assert!(app.updates_rt.prompt.is_none());
        assert!(!app.updates_rt.manual_window_open, "nobody asked, so nothing is said");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn later_puts_the_prompt_away() {
        let mut app = app_checked(Ok(Some(newer_release())));
        let ctx = egui::Context::default();
        let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut output = ctx.run_ui(egui::RawInput { events: vec![escape], ..Default::default() }, |ui| {
            show(&mut app, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(app.updates_rt.prompt.is_none());
    }
}
