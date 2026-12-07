//! New releases, through craft-update, the updater of the Craft apps: Help › Check for updates…,
//! the quiet check when HybridSlicer starts (Help › Check for updates at start turns it off),
//! and the prompt that offers a release it found.
//!
//! craft-update reads the newest release on GitHub, picks the file for this computer by its name
//! (`hybridslicer-<version>-<os>-<arch>.<ext>`, as the release workflow names them), checks
//! it against the SHA-256 GitHub publishes for it, and installs it the way this copy was
//! installed: the app from the disk image over this one on macOS, the AppImage in place of this
//! one, the `.deb` through `pkexec apt-get`. Where it can't (the Flatpak, an installer that isn't
//! code-signed, a copy built from source), the prompt offers the download page instead.
//!
//! The updater draws on a dialog host of its own, after the window's own dialogs. It takes its
//! words from HybridSlicer's catalogs through the craft-ui host (`craft.rs`), so its English
//! texts need lines in `translations.tsv` like any other.

use craft_ui::dialog::{DialogHost, DialogId};
use craft_update::stack_dialogs::{CheckChoice, UpdateCheckDialog};
use craft_update::updater::{Action, Status, Updater};

/// The version running.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// HybridSlicer, as craft-update knows it: its releases, the names of their files, and how
/// the prompt shows it.
pub static APP: craft_update::App = craft_update::App {
    icon_png: Some(include_bytes!("../../assets/icon-128.png")),
    // The filament mode's amber (its light-theme shade, which white text reads well on).
    accent: Some([204, 96, 14]),
    developer: "Jürgen Könnemann",
    // The macOS bundle id of the installers (`identifier` in the packager's settings).
    bundle_id_override: Some("io.github.jorgen-vikinggod.hybridslicer"),
    // Up to 0.29 the program was HybridSliceCraft: its release files and the name its Windows
    // installer registered.
    former_ids: &["hybridslicecraft"],
    former_names: &["HybridSliceCraft"],
    ..craft_update::App::new("hybridslicer", "HybridSlicer", "3D printing slicer", "Jorgen-VikingGod/HybridSlicer")
};

/// What the updater asks of the window.
pub enum Wish {
    /// Open a page in the browser (a release page, a download).
    OpenUrl(String),
    /// Close the window, so that the update installs and the new version starts.
    Close,
}

/// The updater's own messages in the interface language, with `{name}` filled in.
fn translate(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = crate::i18n::tr(text).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Finishes an update when this process was started as craft-update's helper (Windows), and
/// says so; the helper then starts the new version itself.
pub fn finish_update() -> bool {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match craft_update::self_update::finish(&APP, &args) {
        None => false,
        Some(Ok(())) => true,
        Some(Err(e)) => {
            eprintln!("HybridSlicer update helper failed: {e}");
            true
        }
    }
}

pub struct Updates {
    updater: Updater,
    dialogs: DialogHost,
    /// The open check dialog.
    result: Option<DialogId>,
    /// The check dialog is wanted: a check was asked for, or the last update has news.
    shown: bool,
    /// The last update's news opened the check dialog; it does so once.
    announced: bool,
    /// Whether the check at start may run. Copies started for pictures, exports, scripts or
    /// from a development build don't ask GitHub unless asked to.
    automatic: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Updates {
    pub fn new(automatic: bool) -> Self {
        Self {
            updater: Updater::new(&APP, VERSION).with_translator(translate),
            dialogs: DialogHost::new(),
            result: None,
            shown: false,
            announced: false,
            automatic,
        }
    }

    /// Help › Check for updates…: works with the check at start turned off too.
    pub fn check_now(&mut self) {
        self.updater.check_now();
        self.shown = true;
    }

    /// Whether one of the updater's dialogs is open.
    pub fn is_open(&self) -> bool {
        self.dialogs.shows_modal()
    }

    /// The newer version a check found, for the Help menu.
    pub fn available(&self) -> Option<String> {
        self.updater.available().map(|r| r.version.as_ref().map_or_else(|| r.tag.trim_start_matches('v').to_string(), |v| v.to_string()))
    }

    /// Once a frame, after the window's own dialogs. `check_at_start` is the setting; `can_start`
    /// is false while HybridSlicer is busy with something an update must not cut short.
    pub fn show(&mut self, ui: &mut egui::Ui, check_at_start: bool, can_start: bool) -> Option<Wish> {
        let ctx = ui.ctx().clone();
        let mut wish = None;
        if self.automatic && check_at_start {
            self.updater.check_at_start();
        } else {
            self.updater.read_last_update();
        }
        if !self.announced && matches!(self.updater.status(), Status::Updated(_) | Status::InstallFailed(_)) {
            self.announced = true;
            self.shown = true;
        }
        self.updater.tick(&ctx);
        match self.updater.run(&mut self.dialogs, can_start) {
            Action::OpenUrl(url) => wish = Some(Wish::OpenUrl(url)),
            // The usual close, which saves the session; the update's helper starts as the
            // window goes (`exit`).
            Action::Close => wish = Some(Wish::Close),
            _ => {}
        }
        if let Some(answer) = self.dialogs.take::<UpdateCheckDialog>() {
            self.result = None;
            match answer.ok() {
                Some(CheckChoice::CheckNow | CheckChoice::CheckAgain) => self.updater.check_now(),
                Some(CheckChoice::RestartToUpdate) => self.updater.restart_to_update(),
                _ => {
                    self.updater.dismiss_status();
                    self.shown = false;
                }
            }
        }
        // A release found shows in the updater's prompt rather than in the check dialog.
        let status = self.updater.status().clone();
        if self.shown && status != Status::Idle && !self.updater.prompt_open() {
            if let Ok(id) = self.dialogs.open_unless_open(UpdateCheckDialog::new(VERSION)) {
                self.result = Some(id);
            }
            if let Some(dialog) = self.result.and_then(|id| self.dialogs.get_mut_by_id::<UpdateCheckDialog>(id)) {
                dialog.set_app(&APP);
                dialog.set_status(status);
            }
        } else if let Some(id) = self.result.take() {
            self.dialogs.cancel_by_id(&ctx, id);
        }
        self.dialogs.run(ui);
        wish
    }

    /// Offers a made-up release `version`, as a check that found it would (`--window update-prompt`).
    pub fn preview(&mut self, version: &str) {
        self.updater.offer(craft_update::Release {
            tag: format!("v{version}"),
            version: craft_update::parse_version(version),
            name: format!("HybridSlicer {version}"),
            html_url: format!("{}/tag/v{version}", APP.releases_url()),
            ..Default::default()
        });
    }

    /// As the window closes: an update that is ready starts installing.
    pub fn exit(&mut self) {
        self.updater.start_pending_update();
    }
}

/// Open a web address in the browser.
pub fn open_in_browser(url: &str) {
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::APP;
    use craft_update::{Arch, Asset, Os, Platform, Release, pick_asset};

    /// The names the release workflow gives the installers.
    fn release(version: &str) -> Release {
        let names = [
            format!("hybridslicer-{version}-windows-x64.msi"),
            format!("hybridslicer-{version}-macos-aarch64.dmg"),
            format!("hybridslicer-{version}-macos-x86_64.dmg"),
            format!("hybridslicer-{version}-linux-x86_64.deb"),
            format!("hybridslicer-{version}-linux-x86_64.AppImage"),
            format!("hybridslicer-{version}-linux-x86_64.AppImage.zsync"),
            format!("HybridSlicer-{version}-x86_64.flatpak"),
        ];
        Release {
            tag: format!("v{version}"),
            version: craft_update::parse_version(version),
            assets: names.into_iter().map(|name| Asset { url: format!("https://example.invalid/{name}"), name, size: 1, sha256: None }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn each_system_finds_its_installer_in_a_release() {
        let release = release("1.2.3");
        let stems: Vec<&str> = APP.stems().collect();
        let picked = |os, arch| {
            let platform = Platform { os, arch };
            pick_asset(&release, &stems, platform, platform.default_kinds()).map(|(asset, _)| asset.name.clone())
        };
        assert_eq!(picked(Os::Windows, Arch::X64).as_deref(), Some("hybridslicer-1.2.3-windows-x64.msi"));
        assert_eq!(picked(Os::MacOs, Arch::Arm64).as_deref(), Some("hybridslicer-1.2.3-macos-aarch64.dmg"));
        assert_eq!(picked(Os::MacOs, Arch::X64).as_deref(), Some("hybridslicer-1.2.3-macos-x86_64.dmg"));
        assert_eq!(picked(Os::Linux, Arch::X64).as_deref(), Some("hybridslicer-1.2.3-linux-x86_64.AppImage"));
        let deb = Platform { os: Os::Linux, arch: Arch::X64 };
        assert_eq!(
            pick_asset(&release, &stems, deb, &[craft_update::PackageKind::Deb]).map(|(a, _)| a.name.as_str()),
            Some("hybridslicer-1.2.3-linux-x86_64.deb")
        );
    }

    #[test]
    fn the_running_version_is_a_release_version() {
        assert!(craft_update::parse_version(super::VERSION).is_some());
    }

    /// The updater finds a `.deb` install by its package name, which is the program's.
    #[test]
    fn the_debian_package_is_named_like_the_program() {
        let manifest = include_str!("../../Cargo.toml");
        assert!(manifest.contains(&format!("package-name = \"{}\"", APP.id)), "Cargo.toml's [package.metadata.packager.deb] needs package-name = \"{}\"", APP.id);
    }
}
