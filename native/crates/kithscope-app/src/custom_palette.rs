//! Imported palette seeds become Kithscope semantic roles; no UI or font code is imported.
use crate::appearance::{Accent, ColorOverrides};
use nsh_base::Theme;
use nsh_core::{
    Color,
    color::{Hsla, Rgba, rgb},
    element::AdaptiveColor,
};
use serde_json::Value;
use std::sync::LazyLock;
static PRESETS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../ui/themes/chatgpt-presets.json"))
        .expect("embedded palette seeds")
});
/// Each theme's own published light variant, for offered themes the catalogue
/// has dark only, so light and dark offer the same themes.
static COMPANIONS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../ui/themes/light-companions.json"))
        .expect("embedded light companions")
});
/// The seed for `key` in one mode: the catalogue's, else its published companion.
fn mode_seed(key: &str, dark: bool) -> Option<&'static Value> {
    let mode = if dark { "dark" } else { "light" };
    PRESETS
        .get(key)
        .and_then(|p| p.get(mode))
        .or_else(|| COMPANIONS["presets"].get(key).and_then(|p| p.get(mode)))
}
pub fn hex(color: Hsla) -> String {
    format!("#{:06X}", Color::from(color).0 >> 8)
}
pub fn packed(color: Hsla) -> u32 {
    Color::from(color).0 >> 8
}
pub fn contrast(a: Hsla, b: Hsla) -> f64 {
    fn luminance(c: Hsla) -> f64 {
        let c = c.to_rgb();
        let linear = |v: f32| {
            let v = v as f64;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn mix(a: Hsla, b: Hsla, fraction: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    Rgba {
        r: a.r + (b.r - a.r) * fraction,
        g: a.g + (b.g - a.g) * fraction,
        b: a.b + (b.b - a.b) * fraction,
        a: 1.,
    }
    .into()
}
fn readable(ink: Hsla, surfaces: &[Hsla], minimum: f64) -> Hsla {
    let endpoint = [rgb(0).into(), rgb(0xffffff).into()]
        .into_iter()
        .max_by(|a, b| {
            let score = |ink| {
                surfaces
                    .iter()
                    .map(|s| contrast(ink, *s))
                    .fold(f64::INFINITY, f64::min)
            };
            score(*a).total_cmp(&score(*b))
        })
        .unwrap();
    for step in 0..=100 {
        let candidate = mix(ink, endpoint, step as f32 / 100.);
        if surfaces.iter().all(|s| contrast(candidate, *s) >= minimum) {
            return candidate;
        }
    }
    endpoint
}
fn theme_color(theme: &Theme, role: &str, dark: bool) -> Hsla {
    let c = theme.color(role).expect("semantic color");
    if dark { c.dark } else { c.light }
}
fn set(theme: &mut Theme, role: &str, dark: bool, value: Hsla) {
    let old = theme.color(role).unwrap_or_else(|| value.into());
    theme.set_color(
        role,
        if dark {
            AdaptiveColor::new(old.light, value)
        } else {
            AdaptiveColor::new(value, old.dark)
        },
    );
}
fn seed(key: &str, dark: bool) -> &'static Value {
    mode_seed(key, dark).unwrap_or(&PRESETS["codex"][if dark { "dark" } else { "light" }])
}
pub fn supports(preset: Accent, dark: bool) -> bool {
    PRESETS.get(preset.key()).is_none() || mode_seed(preset.key(), dark).is_some()
}
fn derive(
    theme: &mut Theme,
    dark: bool,
    background: Hsla,
    foreground: Hsla,
    accent: Hsla,
    success: Hsla,
    danger: Hsla,
) {
    // Tint related surfaces while preserving readable text near the 4.5:1 boundary.
    let ink = readable(foreground, &[background], 4.5);
    let mut tint = 0.04;
    while tint > 0.001 && contrast(ink, mix(background, ink, tint * 1.5)) < 4.5 {
        tint /= 2.;
    }
    let card = mix(background, ink, tint);
    let raised = mix(background, ink, tint * 1.5);
    let surfaces = [background, card, raised];
    let muted = readable(mix(background, ink, 0.68), &surfaces, 4.5);
    let mut selection_tint = 0.12;
    while selection_tint > 0.001 && contrast(ink, mix(background, accent, selection_tint)) < 4.5 {
        selection_tint /= 2.;
    }
    let selection = mix(background, accent, selection_tint);
    let selected_ink = readable(accent, &[selection], 4.5);
    let boundary = readable(mix(background, ink, 0.3), &surfaces, 3.);
    let primary_ink = readable(ink, &[accent], 4.5);
    for role in ["background", "sidebar"] {
        set(theme, role, dark, background);
    }
    for role in ["card", "secondary", "muted"] {
        set(theme, role, dark, card);
    }
    for role in ["popover", "raised"] {
        set(theme, role, dark, raised);
    }
    for role in [
        "foreground",
        "card-foreground",
        "popover-foreground",
        "secondary-foreground",
        "sidebar-foreground",
        "accent-foreground",
    ] {
        set(theme, role, dark, ink);
    }
    for role in ["primary", "sidebar-primary"] {
        set(theme, role, dark, accent);
    }
    for role in ["primary-foreground", "sidebar-primary-foreground"] {
        set(theme, role, dark, primary_ink);
    }
    for role in ["selection", "sidebar-accent"] {
        set(theme, role, dark, selection);
    }
    set(theme, "sidebar-accent-foreground", dark, selected_ink);
    set(theme, "muted-foreground", dark, muted);
    for role in ["ring", "sidebar-ring", "code"] {
        set(theme, role, dark, readable(accent, &surfaces, 4.5));
    }
    for role in ["input", "border"] {
        set(theme, role, dark, boundary);
    }
    for role in ["line", "sidebar-border"] {
        set(theme, role, dark, mix(background, ink, 0.14));
    }
    for role in ["hover", "accent"] {
        set(theme, role, dark, mix(background, ink, tint));
    }
    set(theme, "success", dark, readable(success, &surfaces, 4.5));
    set(theme, "destructive", dark, readable(danger, &surfaces, 4.5));
    let warning = theme_color(theme, "warning", dark);
    set(theme, "warning", dark, readable(warning, &surfaces, 4.5));
    set(
        theme,
        "warning-surface",
        dark,
        mix(background, warning, 0.08),
    );
    set(theme, "danger-surface", dark, mix(background, danger, 0.08));
    // Kithscope Glass roles: tinted status pills, quiet chips and the glass tint.
    let success = theme_color(theme, "success", dark);
    set(
        theme,
        "success-surface",
        dark,
        mix(background, success, if dark { 0.13 } else { 0.11 }),
    );
    set(theme, "neutral-surface", dark, mix(background, ink, 0.06));
    set(
        theme,
        "glass",
        dark,
        Hsla {
            // Light glass stays light over any wallpaper; dark keeps more material.
            a: if dark { 0.46 } else { 0.88 },
            ..raised
        },
    );
}
pub fn preset_theme(key: &str) -> Theme {
    let mut theme = Theme::from_json(include_str!("../../../ui/themes/default.json"))
        .expect("base semantic palette");
    for dark in [false, true] {
        let seed = seed(key, dark);
        let parse = |name| {
            seed[name]
                .as_str()
                .expect("palette color")
                .parse::<Hsla>()
                .expect("valid palette color")
        };
        let status = |name, fallback| {
            seed["semanticColors"][name]
                .as_str()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| theme_color(&theme, fallback, dark))
        };
        let (success, danger) = (
            status("diffAdded", "success"),
            status("diffRemoved", "destructive"),
        );
        derive(
            &mut theme,
            dark,
            parse("surface"),
            parse("ink"),
            parse("accent"),
            success,
            danger,
        );
    }
    theme
}
pub fn resolve_modes(
    light_preset: Accent,
    dark_preset: Accent,
    light: ColorOverrides,
    dark: ColorOverrides,
) -> Theme {
    let mut theme = light_preset.theme().clone();
    // Copy every semantic color, including Kithscope's extension roles, by name.
    let roles = include_str!("../../../ui/themes/default.json");
    let roles: Value = serde_json::from_str(roles).expect("theme roles");
    for role in roles["cssVars"]["dark"]
        .as_object()
        .expect("dark roles")
        .keys()
    {
        set(
            &mut theme,
            role,
            true,
            theme_color(dark_preset.theme(), role, true),
        );
    }
    for (dark, colors) in [(false, light), (true, dark)] {
        if colors == ColorOverrides::default() {
            continue;
        }
        let value = |role, custom: Option<u32>| {
            custom
                .map(|v| rgb(v).into())
                .unwrap_or_else(|| theme_color(&theme, role, dark))
        };
        let (background, foreground, accent) = (
            value("background", colors.background),
            value("foreground", colors.foreground),
            value("primary", colors.accent),
        );
        let (success, danger) = (
            theme_color(&theme, "success", dark),
            theme_color(&theme, "destructive", dark),
        );
        derive(
            &mut theme, dark, background, foreground, accent, success, danger,
        );
    }
    theme
}
/// Preserve exact user accent fills and derive readable label/selection colors.
pub fn validate(settings: crate::appearance::Settings, dark: bool) -> Result<(), &'static str> {
    let colors = settings.colors(dark);
    let base = settings.preset(dark).theme();
    let bg = colors
        .background
        .map(|v| rgb(v).into())
        .unwrap_or_else(|| theme_color(base, "background", dark));
    let fg = colors
        .foreground
        .map(|v| rgb(v).into())
        .unwrap_or_else(|| theme_color(base, "foreground", dark));
    if contrast(fg, bg) < 4.5 {
        Err("Choose foreground and background colors with at least 4.5:1 contrast.")
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offered_open_palettes_keep_their_original_seed_colors() {
        // The catalogue keeps all thirty seeds (Codex seeds a missing mode); the
        // app offers seven of them beside its own five.
        assert_eq!(PRESETS.as_object().unwrap().len(), 30);
        let imported = Accent::ALL
            .into_iter()
            .filter(|p| PRESETS.get(p.key()).is_some())
            .collect::<Vec<_>>();
        assert_eq!(imported.len(), 7);
        for preset in imported {
            for dark in [false, true] {
                if !supports(preset, dark) {
                    continue;
                }
                let s = seed(preset.key(), dark);
                let theme = preset.theme();
                assert_eq!(
                    hex(theme_color(theme, "background", dark)).to_lowercase(),
                    s["surface"].as_str().unwrap()
                );
                assert_eq!(
                    hex(theme_color(theme, "primary", dark)).to_lowercase(),
                    s["accent"].as_str().unwrap()
                );
            }
        }
    }
    #[test]
    fn light_and_dark_offer_the_same_themes() {
        for preset in Accent::ALL {
            assert!(
                supports(preset, false),
                "{} has no light variant",
                preset.label()
            );
            assert!(
                supports(preset, true),
                "{} has no dark variant",
                preset.label()
            );
        }
        // Companions only fill modes the catalogue lacks; they never replace it.
        for (key, modes) in COMPANIONS["presets"].as_object().unwrap() {
            for mode in modes.as_object().unwrap().keys() {
                assert!(
                    PRESETS[key].get(mode).is_none(),
                    "{key} {mode} is already in the catalogue"
                );
            }
        }
    }
    #[test]
    fn light_companions_keep_their_published_seeds_and_readable_roles() {
        for preset in [Accent::Violet, Accent::Nord, Accent::TokyoNight] {
            let s = &COMPANIONS["presets"][preset.key()]["light"];
            let theme = preset.theme();
            let color = |role| theme_color(theme, role, false);
            assert_eq!(
                hex(color("background")).to_lowercase(),
                s["surface"].as_str().unwrap()
            );
            assert_eq!(
                hex(color("primary")).to_lowercase(),
                s["accent"].as_str().unwrap()
            );
            for role in [
                "foreground",
                "muted-foreground",
                "success",
                "destructive",
                "code",
            ] {
                assert!(
                    contrast(color(role), color("background")) >= 4.5,
                    "{} {role}",
                    preset.label()
                );
            }
        }
    }
    #[test]
    fn custom_palette_keeps_exact_colors_and_readable_roles() {
        for (bg, fg, accent) in [
            (0x101010, 0xfafafa, 0x222222),
            (0xfefefe, 0x242424, 0xffffff),
            (0x112d25, 0xcceedd, 0x70cdaa),
        ] {
            let settings = crate::appearance::Settings {
                dark_colors: ColorOverrides {
                    accent: Some(accent),
                    background: Some(bg),
                    foreground: Some(fg),
                },
                ..Default::default()
            };
            assert!(validate(settings, true).is_ok());
            let palette = settings.palette();
            assert_eq!(packed(palette.primary.dark), accent);
            assert_eq!(packed(palette.background.dark), bg);
            assert_eq!(packed(palette.foreground.dark), fg);
            assert!(contrast(palette.primary.dark, palette.primary_foreground.dark) >= 4.5);
            assert!(
                contrast(
                    palette.sidebar_accent_foreground.dark,
                    palette.selection().dark
                ) >= 4.5
            );
            for surface in [
                palette.background.dark,
                palette.card.dark,
                palette.popover.dark,
            ] {
                for ink in [palette.foreground.dark, palette.muted_foreground.dark] {
                    assert!(contrast(ink, surface) >= 4.5);
                }
            }
            assert_eq!(
                palette.background.light,
                settings.accent.theme().background.light
            );
        }
    }
}
