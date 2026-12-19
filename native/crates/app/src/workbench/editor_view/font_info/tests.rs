use gpui::FontFeatureTag;
use serde_json::json;

use super::*;

/// fontInfo.ts `BareFontInfo._create`: 0 is the golden ratio of the font size, under 8 a multiple of it, rounded and
/// at least 8; the zoom scales the size and the line height, which `FontInfo` truncates.
#[test]
fn the_line_height_follows_the_font_size_like_upstream() {
    let golden = if cfg!(target_os = "macos") { 1.5 } else { 1.35 };
    assert_eq!(bare_font_info(EDITOR_FONT, gpui::FontWeight::NORMAL, 12., 0., 1.), EditorFont { family: EDITOR_FONT, weight: gpui::FontWeight::NORMAL, size: 12., line_height: (12. * golden as f32).round() });
    assert_eq!(bare_font_info(EDITOR_FONT, gpui::FontWeight::NORMAL, 13.5, 1.6, 1.).line_height, 22.);
    assert_eq!(bare_font_info(EDITOR_FONT, gpui::FontWeight::NORMAL, 12., 30., 1.).line_height, 30.);
    assert_eq!(bare_font_info(EDITOR_FONT, gpui::FontWeight::NORMAL, 6., 1., 1.).line_height, 8.);
    let zoomed = bare_font_info(EDITOR_FONT, gpui::FontWeight::NORMAL, 12., 18., 1.1);
    assert!((zoomed.size - 13.2).abs() < 1e-4);
    assert_eq!(zoomed.line_height, 19.);
}

/// A CSS font-family list keeps its order and drops quotes and blanks. A generic name resolves once.
#[test]
fn a_font_family_list_is_split_like_css() {
    let families: Vec<_> = installed_families(" 'JetBrains Mono', \"Fira Code\",, MonoSpace ", &["A", "B"], |name| Some(name.to_owned())).collect();
    assert_eq!(families, ["JetBrains Mono", "Fira Code", "A"]);
}

/// rscode#269: a Linux installation without Droid Sans Mono should still use a monospace font.
#[test]
fn monospace_takes_the_first_installed_family_else_menlo() {
    let liberation_only = |name: &str| (name == "Liberation Mono").then(|| name.to_owned());
    for list in ["'Droid Sans Mono', monospace", "'No Such Font'"] {
        assert_eq!(installed_families(list, LINUX_MONOSPACE_FAMILIES, liberation_only).next().as_deref(), Some("Liberation Mono"));
        assert_eq!(resolve_families(list, LINUX_MONOSPACE_FAMILIES, liberation_only, &[]), ("Liberation Mono", None));
        assert_eq!(resolve_families(list, LINUX_MONOSPACE_FAMILIES, |_| None, &[]), (EDITOR_FONT, None));
    }
}

#[test]
fn fontconfig_probe_skips_relative_search_directories() {
    use std::path::Path;
    let bin = std::env::current_dir().unwrap().join("bin");
    let path = std::env::join_paths([Path::new(""), Path::new("."), Path::new("tools"), &bin]).unwrap();
    assert_eq!(fontconfig_candidates(&path).collect::<Vec<_>>(), [bin.join("fc-match")]);
}

#[test]
fn parse_fc_match_family_reads_first_localized_name() {
    assert_eq!(parse_fc_match_family("JetBrainsMono Nerd Font\n").as_deref(), Some("JetBrainsMono Nerd Font"));
    assert_eq!(parse_fc_match_family("Noto Sans Mono,Noto Sans Mono CJK\n").as_deref(), Some("Noto Sans Mono"));
    assert_eq!(parse_fc_match_family("  \n"), None);
    assert_eq!(parse_fc_match_family(""), None);
}

/// rscode#1021: model CosmicTextSystem's exact lookup, including a miss before the canonical retry.
#[test]
fn resolve_families_keeps_explicit_fallbacks_in_order_and_deduplicates() {
    let available = ["JetBrains Mono", "Symbols Nerd Font Mono", "MesloLGS NF", "DejaVu Sans Mono"];
    // CosmicTextSystem::can_be_primary requires 'm'. An icon font can still supply fallback glyphs.
    let exact = |name: &str| (name != "Symbols Nerd Font Mono" && available.contains(&name)).then(|| name.to_owned());
    let names = available.map(str::to_owned);
    let installed = |name: &str| linux_family(name, exact, &names);
    assert_eq!(installed("JetBrains Mono").as_deref(), Some("JetBrains Mono"));
    assert!(installed("Symbols Nerd Font Mono").is_none());
    let monospace = ["MesloLGS NF", "DejaVu Sans Mono", "Liberation Mono"];
    let list = "'jetbrains mono', 'symbols nerd font mono', missing, monospace, JetBrains Mono, Symbols Nerd Font Mono";
    let (primary, fallbacks) = resolve_families(list, &monospace, installed, &names);
    assert_eq!(primary, "JetBrains Mono");
    assert_eq!(fallbacks.unwrap().fallback_list(), ["Symbols Nerd Font Mono", "MesloLGS NF"]);
    let (primary, fallbacks) = resolve_families("Symbols Nerd Font Mono, JetBrains Mono", &monospace, installed, &names);
    assert_eq!(primary, "JetBrains Mono");
    assert_eq!(fallbacks.unwrap().fallback_list(), ["Symbols Nerd Font Mono", "MesloLGS NF"]);
    assert_eq!(resolve_families("'No Such Font', monospace", &monospace, installed, &names), ("MesloLGS NF", None));
    assert_eq!(linux_family("meslolgs nf", exact, &names).as_deref(), Some("MesloLGS NF"));
}

/// terminalConfigurationService.ts getFont appends monospace even to a list of installed names.
#[test]
fn terminal_appends_the_system_alias_after_explicit_fallbacks() {
    let available = ["JetBrains Mono", "Symbols Nerd Font Mono", "MesloLGS NF"];
    let installed = |name: &str| available.contains(&name).then(|| name.to_owned());
    let (_, fallbacks) = resolve_families("JetBrains Mono, Symbols Nerd Font Mono", &["MesloLGS NF"], installed, &[]);
    assert_eq!(fallbacks.unwrap().fallback_list(), ["Symbols Nerd Font Mono", "MesloLGS NF"]);
}

fn editor_with_settings<'a>(cx: &'a mut gpui::TestAppContext, name: &str, settings: &str) -> (gpui::Entity<Workbench>, &'a mut gpui::VisualTestContext, std::path::PathBuf) {
    let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-editor-font-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("User")).unwrap();
    std::fs::write(dir.join("User/settings.json"), settings).unwrap();
    std::fs::write(dir.join("a.txt"), "fi <= => ===\n").unwrap();
    let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
    let settings = std::sync::Arc::new(std::sync::Mutex::new(settings));
    let host = crate::host_sync::HostSync::new(std::sync::mpsc::channel().0);
    let (workbench, cx) = cx.add_window_view(|window, cx| {
        let mut workbench = Workbench::new(theme, app_root, None, crate::languages::Languages::new(&[]), settings, host, cx);
        workbench.open_file(dir.join("a.txt"), true, window, cx);
        workbench
    });
    cx.run_until_parked();
    (workbench, cx, dir)
}

/// textEditor.ts updateEditorConfiguration applies the language override to measurement and drawing.
#[gpui::test]
fn the_code_editor_draws_with_the_configured_font(cx: &mut gpui::TestAppContext) {
    let settings = r#"{ "editor.fontSize": 13.5, "editor.fontFamily": "'No Such Font', monospace", "editor.fontWeight": "bold", "[plaintext]": { "editor.lineHeight": 24, "editor.fontWeight": "300", "editor.letterSpacing": 1.25, "editor.fontLigatures": "'ss01', 'calt' off, 'cv02' 2, 'ss01' off" } }"#;
    let (workbench, cx, dir) = editor_with_settings(cx, "override", settings);
    // `GOLDEN_LINE_HEIGHT_RATIO` of 13.5: 20.25 on macOS, 18.225 elsewhere.
    let golden = if cfg!(target_os = "macos") { 20. } else { 18. };
    workbench.update_in(cx, |workbench, window, _| {
        let metrics = workbench.editor_metrics(workbench.editors.active().unwrap(), window);
        assert_eq!((metrics.font_size, metrics.line_height, metrics.font_weight), (13.5, 24., gpui::FontWeight(300.)));
        let style = workbench.editor_text_style(workbench.editors.active().unwrap(), window);
        let id = window.text_system().resolve_font(&style.font);
        let advance = f32::from(window.text_system().layout_width(id, gpui::px(metrics.font_size), 'n'));
        assert!((metrics.char_width - (advance + 1.25)).abs() < 0.005, "the editor's measured advance must include its language's letter spacing");
        assert_eq!(style.font.features.tag_value_list(), [(FontFeatureTag::CALT, 0), (FontFeatureTag::expect_valid(*b"cv02"), 2), (FontFeatureTag::expect_valid(*b"ss01"), 0)]);
        assert!(!style.fast_ascii);
        assert!(MONOSPACE_FAMILIES.contains(&metrics.font_family) || metrics.font_family == EDITOR_FONT, "{}", metrics.font_family);
        assert_eq!(workbench.global_editor_font(window), EditorFont { family: metrics.font_family, weight: gpui::FontWeight::BOLD, size: 13.5, line_height: golden });
        assert_eq!(workbench.global_editor_font_info().line_height, golden);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_same_line_takes_the_current_font_features_and_spacing(cx: &mut gpui::TestAppContext) {
    let (workbench, cx, dir) = editor_with_settings(cx, "features", "{}");
    workbench.update_in(cx, |workbench, window, _| {
        let style = |workbench: &Workbench| workbench.editor_text_style(workbench.editors.active().unwrap(), window);
        let original = style(workbench);
        assert!(original.fast_ascii);
        assert!(!original.two_cells);
        let liga = FontFeatureTag::expect_valid(*b"liga");
        assert_eq!(original.font.features.tag_value_list(), [(FontFeatureTag::CALT, 0), (liga, 0)]);
        workbench.update_setting("editor.fullwidthCharacterWidth", json!("twoCells"));
        assert!(style(workbench).two_cells);
        workbench.update_setting("editor.fontLigatures", json!(true));
        let enabled = style(workbench);
        assert!(!enabled.fast_ascii);
        assert_eq!(enabled.font.features.tag_value_list(), [(FontFeatureTag::CALT, 1), (liga, 1)]);
        workbench.update_setting("editor.fontLigatures", json!("false"));
        assert!(style(workbench).fast_ascii);
        workbench.update_setting("editor.letterSpacing", json!(40));
        workbench.update_setting("editor.fontVariations", json!("'wdth' 96, \"wght\" 545"));
        let custom = style(workbench);
        assert_eq!((custom.font.weight, custom.letter_spacing), (FontWeight(545.), 20.));
        assert!(!custom.fast_ascii);
        workbench.update_setting("editor.fontLigatures", json!("'ss01', 'ßbad'"));
        assert!(style(workbench).font.features.tag_value_list().is_empty());
    });
    std::fs::remove_dir_all(dir).unwrap();
}
