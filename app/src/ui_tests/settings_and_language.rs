//! Settings page and interface language.

use super::*;

// The other tests run with the English interface; this one checks the German translation.
#[test]
fn german_interface_shows_german_texts() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
    crate::i18n::use_for_test(crate::i18n::Language::German);
    app.toggle_pause("A");
    let single = app.track_status.clone();
    app.toggle_pause("B");
    let several = app.track_status.clone();
    app.task_selection = ["C", "D"].map(str::to_owned).into();
    let texts = task_page_texts(&mut app);
    crate::i18n::use_for_test(crate::i18n::Language::English);
    assert_eq!(
        single,
        "„Track A“ pausiert; die automatische Aufnahme überspringt ihn."
    );
    assert_eq!(
        several,
        "2 Titel pausiert; die automatische Aufnahme überspringt sie."
    );
    for label in [
        "Aufnahmen",
        "Auswahl pausieren (2)",
        "Auswahl entfernen (2)",
    ] {
        assert!(texts.iter().any(|text| text == label), "{texts:?}");
    }
    assert!(
        !texts.iter().any(|text| text.contains("selection")),
        "{texts:?}"
    );
}

#[test]
fn settings_show_the_log_folder_with_its_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let shown = |app: &mut AudioLibraryApp| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| app.render_settings(ui),
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    };
    let output = dir.path().join("Output");
    app.output_folder = Some(output.clone());
    app.log_folder = None;
    let texts = shown(&mut app);
    let default = output.join("log").display().to_string();
    assert!(texts.iter().any(|t| t == "Log"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Log folder"), "{texts:?}");
    assert!(texts.contains(&default), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Default"), "{texts:?}");
    let custom = dir.path().join("Logs");
    app.log_folder = Some(custom.clone());
    let texts = shown(&mut app);
    assert!(
        texts.iter().any(|t| *t == custom.display().to_string()),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Default"), "{texts:?}");
}

#[test]
fn side_views_get_the_language_again_after_every_new_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    assert!(app.side_view_language().is_none());
    // Each view reports a new document through the same channel; its start script set the
    // language the view was opened with.
    for _ in 0..2 {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::RecognitionReady))
            .unwrap();
        app.poll_tracks();
        let script = app.side_view_language().unwrap();
        assert!(
            script.contains(&format!(
                "__audioLibrarySetLanguage(\"{}\")",
                i18n::current().code()
            )),
            "{script}"
        );
        assert!(app.side_view_language().is_none());
    }
}

#[test]
fn notices_after_adding_follow_the_interface_language() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks.clear();
    let added = app.add_tracks([track("A")]);
    let again = app.add_tracks([track("A")]);
    let unchanged = app.notice.as_ref().map(|notice| notice.0.clone());
    app.tasks_load_error = Some("broken".into());
    let refused = app.add_tracks([track("B")]);
    let failed = app.notice.as_ref().map(|notice| notice.0.clone());
    assert!(added && again && !refused);
    assert_eq!(unchanged.as_deref(), Some("Already in the task list"));
    assert_eq!(failed.as_deref(), Some("Not added: task list not loaded"));
}

#[test]
fn log_lines_name_the_area_in_english_and_the_filter_follows_the_interface() {
    let english = app_log::Area::Recording.screen_label();
    crate::i18n::use_for_test(crate::i18n::Language::German);
    let german = app_log::Area::Recording.screen_label();
    crate::i18n::use_for_test(crate::i18n::Language::English);
    assert_eq!(german, "Aufnahme");
    assert_eq!(english, "Recording");
    assert_eq!(app_log::Area::Recording.label(), "Recording");
}
