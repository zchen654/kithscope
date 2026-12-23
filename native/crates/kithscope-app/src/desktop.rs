//! Desktop hosts for the same embedded workspace and Rust component registries.
#[cfg(target_os = "linux")]
use nsh_platform_linux as host;
#[cfg(target_os = "macos")]
use nsh_platform_macos as host;
#[cfg(target_os = "windows")]
use nsh_platform_windows as host;

pub(super) fn configure_window() {
    // On GTK and Win32 the system title bar supplies the window controls.
    #[cfg(target_os = "macos")]
    {
        use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes};
        use nsh_core::prelude::*;
        let mut title_bar = TitleBarOptions::default();
        title_bar.style = TitleBarStyle::Hidden;
        title_bar.height = Some(px(44.));
        title_bar.controls_offset = Some(Point::new(px(20.), px(15.)));
        let mut attributes = WindowAttributes::default();
        attributes.title_bar = Some(title_bar);
        nsh_core::element::desktop::current_window().set(attributes);
    }
}

pub(super) fn run(trace: bool) -> Result<(), Box<dyn std::error::Error>> {
    host::set_ui_sets(vec![nsh_base::registry(), crate::tsx::registry()]);
    #[cfg(target_os = "macos")]
    let secondary = std::env::var_os("KITHSCOPE_SETTINGS_PATH").is_some()
        && std::env::var("KITHSCOPE_CAPTURE_DISPLAY").as_deref() == Ok("secondary");
    let bundle = crate::tsx::app_bundle();
    #[cfg(target_os = "macos")]
    let (bundle, asset_base) = {
        let mut bundle = bundle;
        let assets = packaged_updater().and_then(|package| {
            bundle.app_id = Some(package.id.clone());
            // The package smoke test also runs offline from a mounted DMG.
            (!std::env::args().any(|argument| argument == "--smoke"))
                .then(|| host::AssetBase::Directory(package.assets.clone()))
        });
        (bundle, assets)
    };
    let options = host::AppOptions {
        app_id: bundle
            .app_id
            .clone()
            .unwrap_or_else(|| crate::APP_ID.into()),
        #[cfg(target_os = "macos")]
        asset_base,
        title: "Kithscope".into(),
        size: (1440, 900),
        trace,
        #[cfg(target_os = "macos")]
        display: secondary.then_some(host::WindowDisplay::Secondary),
        #[cfg(target_os = "macos")]
        // An interactive preview needs a normal, activatable window for AppKit input.
        background: secondary && std::env::var_os("KITHSCOPE_CAPTURE_DIR").is_some(),
        #[cfg(target_os = "macos")]
        components: {
            let registry = Default::default();
            crate::log_rotor::register(&registry);
            registry
        },
        #[cfg(target_os = "macos")]
        keep_alive_on_close: true,
        ..Default::default()
    };
    let exit = host::run_app(host::AppSource::Bundle(bundle), options);
    #[cfg(target_os = "linux")]
    let success = host::gtk4::glib::ExitCode::SUCCESS;
    #[cfg(not(target_os = "linux"))]
    let success = std::process::ExitCode::SUCCESS;
    if exit == success {
        Ok(())
    } else {
        Err("Native app failed".into())
    }
}

#[cfg(target_os = "macos")]
struct PackagedUpdater {
    id: String,
    version: String,
    assets: std::path::PathBuf,
}

/// The bundled identity also namespaces NSH's data directory and update cache.
#[cfg(target_os = "macos")]
fn packaged_updater() -> Option<&'static PackagedUpdater> {
    static PACKAGE: std::sync::OnceLock<Option<PackagedUpdater>> = std::sync::OnceLock::new();
    PACKAGE
        .get_or_init(|| {
            let executable = std::env::current_exe().ok()?;
            let macos = executable.parent()?;
            let contents = macos.parent()?;
            if macos.file_name()? != "MacOS"
                || contents.file_name()? != "Contents"
                || contents.parent()?.extension()? != "app"
            {
                return None;
            }
            let resources = contents.join("Resources/nsh");
            let info = std::fs::read(resources.join("app.json")).ok()?;
            let info: serde_json::Value = serde_json::from_slice(&info).ok()?;
            Some(PackagedUpdater {
                id: info.get("id")?.as_str()?.into(),
                version: info.get("version")?.as_str()?.into(),
                assets: resources.join("assets"),
            })
        })
        .as_ref()
}

pub(crate) fn app_version() -> &'static str {
    #[cfg(target_os = "macos")]
    if let Some(package) = packaged_updater() {
        return &package.version;
    }
    env!("CARGO_PKG_VERSION")
}

#[cfg(target_os = "macos")]
pub(crate) fn updater_fixture() -> bool {
    packaged_updater().is_some_and(|package| package.id == "local.kithscope.ui-fixtures.updater")
}
