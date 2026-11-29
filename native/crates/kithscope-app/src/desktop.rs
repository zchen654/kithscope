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
    let options = host::AppOptions {
        app_id: crate::APP_ID.into(),
        title: "Kithscope · TSX workspace".into(),
        size: (1440, 900),
        trace,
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
    let exit = host::run_app(host::AppSource::Bundle(crate::tsx::app_bundle()), options);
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
