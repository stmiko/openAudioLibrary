//! Closing the app while work is running.

use super::*;

#[test]
fn close_question_parks_the_webplayer() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.page = Page::Music;
    assert!(app.slot_shown());
    let _sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    close_frame(&mut app, &ctx, true, Vec::new());
    assert!(app.close_prompt);
    // The web view lies as a separate window above the surface and would conceal the
    // query.
    assert!(!app.slot_shown());
    app.apply_close_choice(&ctx, CloseChoice::KeepRunning);
    assert!(app.slot_shown());
}

#[test]
fn browse_view_is_wanted_only_on_the_music_page_of_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.page = Page::Music;
    assert!(!app.browse_wanted());
    app.automatic_session = true;
    assert!(app.browse_wanted());
    // Under dialogue and on other sides, no view emerges.
    app.selection_open = true;
    assert!(!app.browse_wanted());
    app.selection_open = false;
    app.page = Page::Tasks;
    assert!(!app.browse_wanted());
    // After an error, it remains in this run with the blocked web player.
    app.page = Page::Music;
    app.browse_error = Some("test error".into());
    assert!(!app.browse_wanted());
    assert!(app.slot_shown());
}

#[test]
fn closing_while_idle_is_not_held_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(!cancels_close(&commands));
    assert!(!app.close_prompt);
}

#[test]
fn closing_while_converting_asks_first() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let _sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(cancels_close(&commands));
    assert!(!closes(&commands));
    assert!(app.close_prompt);
    let (_, texts) = close_frame(&mut app, &ctx, false, Vec::new());
    for text in [
        "Conversion is running",
        "Keep running",
        "Quit when finished",
        "Quit now",
    ] {
        assert!(texts.iter().any(|shown| shown == text), "{text}: {texts:?}");
    }
}

#[test]
fn keep_running_closes_the_question_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let _sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    close_frame(&mut app, &ctx, true, Vec::new());
    app.apply_close_choice(&ctx, CloseChoice::KeepRunning);
    let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
    assert!(!app.close_prompt && !app.close_after_recording && !app.close_now);
    assert!(!closes(&commands));
    assert!(app.slot.conversion.is_some());
}

#[test]
fn finish_first_closes_once_the_conversion_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    close_frame(&mut app, &ctx, true, Vec::new());
    app.apply_close_choice(&ctx, CloseChoice::AfterFinish);
    let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
    assert!(!closes(&commands));
    assert!(app.close_after_recording);
    // Another click on the cross shows the query again.
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(cancels_close(&commands) && app.close_prompt);
    app.close_prompt = false;
    drop(sender);
    app.slot.conversion = None;
    let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
    assert!(closes(&commands));
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(!cancels_close(&commands));
}

#[test]
fn finish_first_ends_runs_that_do_not_record_yet() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    let ctx = egui::Context::default();
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(cancels_close(&commands));
    app.apply_close_choice(&ctx, CloseChoice::AfterFinish);
    assert!(!app.automatic_session);
    assert!(app.slot.automatic_recording.is_none());
    let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
    assert!(closes(&commands));
}

#[test]
fn close_now_is_not_held_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let _sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    close_frame(&mut app, &ctx, true, Vec::new());
    app.apply_close_choice(&ctx, CloseChoice::Now);
    assert!(app.close_now && !app.close_prompt);
    let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
    assert!(!cancels_close(&commands));
}

#[test]
fn question_closes_the_app_when_work_ended_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let sender = busy_conversion(&mut app);
    let ctx = egui::Context::default();
    close_frame(&mut app, &ctx, true, Vec::new());
    drop(sender);
    app.slot.conversion = None;
    let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
    assert!(closes(&commands));
    assert!(!app.close_prompt);
}
