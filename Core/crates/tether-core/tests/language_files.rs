//! `set_device_language`, `list_app_files`, `read_app_file` and `write_app_file` against the
//! scripted host and the fake device.

mod common;

use std::path::PathBuf;

use common::*;
use serde_json::json;
use tether_core::app_files::AppContainer;
use tether_core::host::ApprovalDecision;
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::testing::FakeEvent;
use tether_core::tools::{Content, Tool, ToolFailure, ToolOutput};

const APP: &str = "com.example.Notes";

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn invalid(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Invalid(message)) => message,
        other => panic!("expected invalid params, got {other:?}"),
    }
}

fn english() -> DeviceLocale {
    DeviceLocale::new("en", Some("US".into()))
}

fn simulator_restarts() -> LocaleChange {
    LocaleChange {
        restarted: vec!["the home screen".into()],
        running_apps_follow: false,
    }
}

fn with_language() -> Harness {
    let h = Harness::new(vec![]);
    h.phone()
        .set_locale_support(english(), simulator_restarts());
    h
}

/// The one folder under `parent` (the kept copy of a replaced file lives in a folder named by
/// the time).
fn only_child(parent: &std::path::Path) -> PathBuf {
    let mut children: Vec<PathBuf> = std::fs::read_dir(parent)
        .unwrap_or_else(|e| panic!("{}: {e}", parent.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(children.len(), 1, "{children:?}");
    children.pop().unwrap()
}

// MARK: Catalogue

#[test]
fn the_tools_are_in_the_catalogue_with_the_right_rules() {
    assert_eq!(
        Tool::from_name("set_device_language"),
        Some(Tool::SetDeviceLanguage)
    );
    for (tool, serialized, approval, read_only) in [
        (Tool::SetDeviceLanguage, true, false, false),
        (Tool::ListAppFiles, false, false, true),
        (Tool::ReadAppFile, false, false, true),
        (Tool::WriteAppFile, true, true, false),
    ] {
        assert_eq!(tool.is_serialized(), serialized, "{}", tool.name());
        assert_eq!(tool.needs_approval(), approval, "{}", tool.name());
        assert_eq!(tool.annotations().read_only, read_only, "{}", tool.name());
        // The old file is kept, so none of them erases data that cannot be got back.
        assert!(!tool.erases_data(), "{}", tool.name());
        assert!(tool.input_schema().contains_key("properties"));
    }
    // The descriptions say when to use which: one launch of one app, or the whole device.
    assert!(
        Tool::LaunchApp
            .description()
            .contains("set_device_language")
    );
    let launch = Tool::LaunchApp.input_schema();
    for key in ["language", "locale"] {
        let text = launch["properties"][key]["description"].as_str().unwrap();
        assert!(text.contains("for this launch only"), "{text}");
        assert!(text.contains("set_device_language"), "{text}");
    }
    assert!(Tool::SetDeviceLanguage.description().contains("launch_app"));
    assert_eq!(Tool::WriteAppFile.annotations().idempotent, Some(true));
    assert_eq!(Tool::WriteAppFile.annotations().destructive, Some(false));
}

// MARK: Language and region

#[tokio::test]
async fn setting_the_language_says_what_restarted_and_what_it_was() {
    let h = with_language();
    let text = h
        .text("set_device_language", json!({"locale": "fr_FR"}))
        .await;
    assert_eq!(
        h.phone().locale_now(),
        Some(DeviceLocale::new("fr", Some("FR".into())))
    );
    assert!(text.contains("French (fr)"), "{text}");
    assert!(text.contains("France (FR)"), "{text}");
    assert!(
        text.contains("It was language English (en), region United States (US)."),
        "{text}"
    );
    assert!(
        text.contains("Apps launched from now on use French; the home screen restarted."),
        "{text}"
    );
    assert!(text.contains("launch_app with terminate_running"), "{text}");
    assert!(
        text.contains("Set the old language and region again"),
        "{text}"
    );
    // It asks no one.
    assert!(h.approvals.asked_titles().is_empty());
    let activity = h.feed.finished();
    assert_eq!(
        activity.last().unwrap().summary,
        "Set the language of Fake iPhone to fr-FR"
    );
}

#[tokio::test]
async fn a_part_left_out_stays_as_it_is() {
    let h = with_language();
    h.text("set_device_language", json!({"language": "de"}))
        .await;
    assert_eq!(
        h.phone().locale_now(),
        Some(DeviceLocale::new("de", Some("US".into())))
    );
    let text = h.text("set_device_language", json!({"region": "at"})).await;
    assert_eq!(
        h.phone().locale_now(),
        Some(DeviceLocale::new("de", Some("AT".into())))
    );
    assert!(
        text.contains(
            "Set the region of Fake iPhone to Austria (AT); the language stays German (de)."
        ),
        "{text}"
    );
}

#[tokio::test]
async fn the_same_language_changes_nothing() {
    let h = with_language();
    let text = h
        .text(
            "set_device_language",
            json!({"language": "en", "region": "US"}),
        )
        .await;
    assert!(text.contains("already uses"), "{text}");
    assert!(text.contains("Nothing was changed."), "{text}");
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::LocaleSet(_)))
    );
}

#[tokio::test]
async fn a_device_that_follows_by_itself_says_so() {
    let h = Harness::new(vec![]);
    h.phone().set_locale_support(
        english(),
        LocaleChange {
            restarted: Vec::new(),
            running_apps_follow: true,
        },
    );
    let text = h
        .text("set_device_language", json!({"language": "ja"}))
        .await;
    assert!(
        text.contains("Apps launched from now on use Japanese."),
        "{text}"
    );
    assert!(
        text.contains("already running switch by themselves"),
        "{text}"
    );
}

#[tokio::test]
async fn bad_language_arguments_are_invalid_params() {
    let h = with_language();
    assert!(
        invalid(h.call("set_device_language", json!({})).await).contains("give a \"language\"")
    );
    assert!(
        invalid(
            h.call(
                "set_device_language",
                json!({"locale": "fr_FR", "region": "FR"})
            )
            .await
        )
        .contains("not both")
    );
    assert!(
        invalid(
            h.call("set_device_language", json!({"language": "french"}))
                .await
        )
        .contains("not a language code")
    );
}

#[tokio::test]
async fn a_device_that_cannot_change_it_says_so_in_one_sentence() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call("set_device_language", json!({"language": "fr"}))
            .await,
    );
    assert_eq!(
        message,
        "The language and region of Fake iPhone cannot be changed: it does not support it."
    );
}

#[tokio::test]
async fn get_device_settings_shows_the_language_and_region() {
    let h = with_language();
    let text = h.text("get_device_settings", json!({})).await;
    assert!(text.contains("\nlanguage: English (en)\n"), "{text}");
    assert!(text.contains("\nregion: United States (US)\n"), "{text}");
    assert!(text.contains("set_device_language"), "{text}");
    h.text("set_device_language", json!({"locale": "pt-BR"}))
        .await;
    let text = h.text("get_device_settings", json!({})).await;
    assert!(text.contains("\nlanguage: Portuguese (pt)\n"), "{text}");
    assert!(text.contains("\nregion: Brazil (BR)\n"), "{text}");
}

// MARK: list_app_files

fn with_files(script: Vec<Option<ApprovalDecision>>) -> Harness {
    let h = Harness::new(script);
    let phone = h.phone();
    phone.add_app_file(
        APP,
        &AppContainer::Data,
        "Documents/notes.txt",
        b"hello\nworld\n",
    );
    phone.add_app_file(APP, &AppContainer::Data, "Documents/big.bin", &[0u8; 5000]);
    phone.add_app_file(APP, &AppContainer::Data, "Documents/Sub/deep.txt", b"deep");
    phone.add_app_file(APP, &AppContainer::Data, "Library/prefs.plist", b"bplist00");
    phone.add_app_file(
        APP,
        &AppContainer::Group("group.example".into()),
        "shared.json",
        b"{}",
    );
    h
}

#[tokio::test]
async fn files_are_listed_with_folders_first_and_sizes() {
    let h = with_files(vec![]);
    let text = h.text("list_app_files", json!({"bundle_id": APP})).await;
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].contains("the data container of com.example.Notes on Fake iPhone: 2 entries."),
        "{text}"
    );
    assert!(
        lines[1].starts_with("folder") && lines[1].ends_with("Documents/"),
        "{text}"
    );
    assert!(
        lines[2].starts_with("folder") && lines[2].ends_with("Library/"),
        "{text}"
    );

    let text = h
        .text(
            "list_app_files",
            json!({"bundle_id": APP, "path": "Documents"}),
        )
        .await;
    let names: Vec<&str> = text
        .lines()
        .skip(1)
        .filter(|l| l.starts_with("file") || l.starts_with("folder"))
        .map(|l| l.rsplit("  ").next().unwrap())
        .collect();
    assert_eq!(names, ["Sub/", "big.bin", "notes.txt"], "{text}");
    assert!(text.contains("4.9 KB"), "{text}");
    assert!(text.contains("12 bytes"), "{text}");

    let text = h
        .text(
            "list_app_files",
            json!({"bundle_id": APP, "path": "Documents", "sort": "size"}),
        )
        .await;
    let names: Vec<&str> = text
        .lines()
        .skip(1)
        .filter(|l| l.starts_with("file") || l.starts_with("folder"))
        .map(|l| l.rsplit("  ").next().unwrap())
        .collect();
    assert_eq!(names, ["big.bin", "notes.txt", "Sub/"], "{text}");
}

#[tokio::test]
async fn a_long_listing_is_cut_and_says_so() {
    let h = with_files(vec![]);
    let text = h
        .text(
            "list_app_files",
            json!({"bundle_id": APP, "path": "Documents", "limit": 2}),
        )
        .await;
    assert!(text.contains("Showing 2 of 3, sorted by name"), "{text}");
    assert!(!text.contains("notes.txt"), "{text}");
}

#[tokio::test]
async fn an_app_group_is_listed_on_request() {
    let h = with_files(vec![]);
    let text = h
        .text(
            "list_app_files",
            json!({"bundle_id": APP, "group": "group.example"}),
        )
        .await;
    assert!(
        text.contains("the app group container group.example"),
        "{text}"
    );
    assert!(text.contains("shared.json"), "{text}");
    assert!(!text.contains("Documents"), "{text}");
}

#[tokio::test]
async fn listing_a_file_or_a_missing_folder_fails_with_the_devices_sentence() {
    let h = with_files(vec![]);
    let message = failure(
        h.call(
            "list_app_files",
            json!({"bundle_id": APP, "path": "Documents/notes.txt"}),
        )
        .await,
    );
    assert!(message.contains("is a file, not a folder"), "{message}");
    let message = failure(
        h.call("list_app_files", json!({"bundle_id": APP, "path": "Nope"}))
            .await,
    );
    assert!(message.contains("no folder Nope"), "{message}");
}

#[tokio::test]
async fn an_empty_or_unknown_container_is_empty() {
    let h = Harness::new(vec![]);
    let text = h
        .text("list_app_files", json!({"bundle_id": "com.example.Empty"}))
        .await;
    assert!(text.contains("is empty."), "{text}");
}

#[tokio::test]
async fn paths_that_leave_the_container_are_refused_before_the_device_is_asked() {
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    for tool in ["list_app_files", "read_app_file", "write_app_file"] {
        for path in ["../secret", "Documents/../../x", "/etc/hosts", "~/x"] {
            let message = invalid(
                h.call(
                    tool,
                    json!({"bundle_id": APP, "path": path, "content": "x"}),
                )
                .await,
            );
            assert!(message.contains("inside"), "{tool} {path}: {message}");
        }
    }
    // Nothing was asked and nothing was written.
    assert!(h.approvals.asked_titles().is_empty());
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::AppFileWritten(..)))
    );
}

#[tokio::test]
async fn a_device_without_app_files_says_so_in_one_sentence() {
    let h = with_files(vec![]);
    h.phone().set_app_files_supported(false);
    let message = failure(h.call("list_app_files", json!({"bundle_id": APP})).await);
    assert_eq!(
        message,
        "App files cannot be listed, read or written on Fake iPhone: it does not support it."
    );
}

// MARK: read_app_file

#[tokio::test]
async fn text_comes_back_as_text() {
    let h = with_files(vec![]);
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt"}),
        )
        .await;
    assert!(text.contains("(12 bytes), text:\nhello\nworld\n"), "{text}");
    assert!(!text.contains("Showing the first"), "{text}");
    // Nothing is left in the staging folder.
    let staging = h.host.paths.caches.join("Staging");
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

#[tokio::test]
async fn long_text_is_cut_and_says_how_much_there_is() {
    let h = with_files(vec![]);
    h.phone().add_app_file(
        APP,
        &AppContainer::Data,
        "Documents/log.txt",
        "é".repeat(500).as_bytes(),
    );
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/log.txt", "max_chars": 10}),
        )
        .await;
    assert!(text.contains(&"é".repeat(10)), "{text}");
    assert!(!text.contains(&"é".repeat(11)), "{text}");
    assert!(
        text.contains("[Showing the first 20 bytes of 1000 bytes."),
        "{text}"
    );
    assert!(text.contains("destination"), "{text}");
}

#[tokio::test]
async fn a_binary_file_is_saved_on_the_mac_and_named() {
    let h = with_files(vec![]);
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/big.bin"}),
        )
        .await;
    assert!(
        text.contains("is not text. Saved it (4.9 KB) to "),
        "{text}"
    );
    let saved = h
        .host
        .paths
        .caches
        .join("AppFiles")
        .join("FAKE-IPHONE")
        .join(APP);
    let file = only_child(&saved).join("Documents/big.bin");
    assert_eq!(std::fs::read(&file).unwrap(), vec![0u8; 5000]);
    assert!(text.contains(&file.display().to_string()), "{text}");
}

#[tokio::test]
async fn a_png_comes_back_as_an_image_too() {
    let h = with_files(vec![]);
    h.phone().add_app_file(
        APP,
        &AppContainer::Data,
        "Documents/pic.png",
        &tether_core::testing::TINY_PNG,
    );
    let output = h
        .call(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/pic.png"}),
        )
        .await
        .unwrap();
    assert_eq!(output.content.len(), 2);
    assert!(matches!(&output.content[0], Content::Text(t) if t.contains("It is an image")));
    assert!(matches!(
        &output.content[1],
        Content::Image { mime_type: "image/png", data } if data.len() == 68
    ));
}

#[tokio::test]
async fn a_destination_receives_the_whole_file() {
    let h = with_files(vec![]);
    let folder = tether_scratch::folder("dest");
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt",
                   "destination": folder.join("copy.txt").to_string_lossy()}),
        )
        .await;
    assert!(
        text.starts_with("Saved Documents/notes.txt (12 bytes) to "),
        "{text}"
    );
    assert_eq!(
        std::fs::read(folder.join("copy.txt")).unwrap(),
        b"hello\nworld\n"
    );
    // A folder keeps the file's name.
    h.text(
        "read_app_file",
        json!({"bundle_id": APP, "path": "Documents/big.bin",
               "destination": folder.to_string_lossy()}),
    )
    .await;
    assert_eq!(std::fs::read(folder.join("big.bin")).unwrap().len(), 5000);
}

#[tokio::test]
async fn a_destination_never_replaces_a_file_on_the_mac() {
    let h = with_files(vec![]);
    let folder = tether_scratch::folder("dest-kept");
    std::fs::write(folder.join("copy.txt"), b"mine").unwrap();
    std::fs::write(folder.join("notes.txt"), b"mine too").unwrap();
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt",
                   "destination": folder.join("copy.txt").to_string_lossy()}),
        )
        .await;
    assert!(text.contains("copy (2).txt"), "{text}");
    assert_eq!(std::fs::read(folder.join("copy.txt")).unwrap(), b"mine");
    assert_eq!(
        std::fs::read(folder.join("copy (2).txt")).unwrap(),
        b"hello\nworld\n"
    );
    // A folder that already holds a file of that name gets the next free name too.
    let text = h
        .text(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt",
                   "destination": folder.to_string_lossy()}),
        )
        .await;
    assert!(text.contains("notes (2).txt"), "{text}");
    assert_eq!(
        std::fs::read(folder.join("notes.txt")).unwrap(),
        b"mine too"
    );
}

#[tokio::test]
async fn reading_a_folder_or_a_missing_file_says_what_to_do() {
    let h = with_files(vec![]);
    let message = failure(
        h.call(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents"}),
        )
        .await,
    );
    assert!(message.contains("is a folder"), "{message}");
    assert!(message.contains("list_app_files"), "{message}");
    let message = failure(
        h.call(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/none.txt"}),
        )
        .await,
    );
    assert!(
        message.contains("There is no file Documents/none.txt"),
        "{message}"
    );
}

#[tokio::test]
async fn a_link_that_leaves_the_container_is_not_read() {
    let h = with_files(vec![]);
    h.phone()
        .add_app_link(APP, &AppContainer::Data, "Documents/escape");
    let message = failure(
        h.call(
            "read_app_file",
            json!({"bundle_id": APP, "path": "Documents/escape"}),
        )
        .await,
    );
    assert!(
        message.contains("link that leaves the app's container"),
        "{message}"
    );
}

// MARK: write_app_file

#[tokio::test]
async fn writing_asks_first_and_names_the_file_and_size_not_the_content() {
    let secret = "hunter2-the-password";
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    h.text(
        "write_app_file",
        json!({"bundle_id": APP, "path": "Documents/new.txt", "content": secret}),
    )
    .await;
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].title,
        "Write Documents/new.txt in com.example.Notes on Fake iPhone?"
    );
    assert!(!asked[0].erases_data);
    assert!(!asked[0].detail.clone().unwrap().contains(secret));
    // The activity list names the file and the size and never the content.
    let activity = h.feed.finished();
    for entry in &activity {
        assert!(!entry.summary.contains(secret), "{}", entry.summary);
        assert!(!format!("{:?}", entry.outcome).contains(secret));
    }
    assert_eq!(
        activity.last().unwrap().summary,
        "Wrote Documents/new.txt (20 bytes) in com.example.Notes"
    );
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Documents/new.txt"),
        Some(secret.as_bytes().to_vec())
    );
}

#[tokio::test]
async fn a_declined_write_changes_nothing() {
    let h = with_files(vec![Some(ApprovalDecision::Deny)]);
    let result = h
        .call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt", "content": "changed"}),
        )
        .await;
    assert!(matches!(result, Err(ToolFailure::Denied(_))), "{result:?}");
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Documents/notes.txt"),
        Some(b"hello\nworld\n".to_vec())
    );
    assert!(!h.host.paths.caches.join("Replaced").exists());
}

#[tokio::test]
async fn the_answer_can_be_remembered_for_the_session() {
    let h = with_files(vec![Some(ApprovalDecision::AllowForSession)]);
    for name in ["a.txt", "b.txt", "c.txt"] {
        h.text(
            "write_app_file",
            json!({"bundle_id": APP, "path": format!("tmp/{name}"), "content": name}),
        )
        .await;
    }
    assert_eq!(h.approvals.asked_titles().len(), 1);
}

#[tokio::test]
async fn copying_a_mac_file_is_asked_every_time_but_text_can_be_remembered() {
    let source = tether_scratch::folder("language-source").join("seed.txt");
    std::fs::write(&source, "seed").unwrap();
    let source = source.to_string_lossy().into_owned();
    // The first answer is for the session, and covers the text writes only.
    let h = with_files(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowAlways),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let write_text = |path: &str| json!({"bundle_id": APP, "path": path, "content": "x"});
    let copy = |path: &str| json!({"bundle_id": APP, "path": path, "source": source});
    h.text("write_app_file", write_text("tmp/a.txt")).await;
    h.text("write_app_file", write_text("tmp/b.txt")).await;
    {
        let asked = h.approvals.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "text stays remembered for the session");
        assert!(!asked[0].asked_every_time);
        assert_eq!(asked[0].action_key, "write_app_file");
    }
    // The session's choice for text does not cover a Mac file, and a Mac file's own choice
    // is not kept for the next one.
    for path in ["tmp/c.txt", "tmp/d.txt", "tmp/e.txt"] {
        h.text("write_app_file", copy(path)).await;
    }
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 4);
    for request in &asked[1..] {
        assert!(request.asked_every_time);
        assert!(!request.erases_data);
        assert_eq!(request.tool, "write_app_file");
        assert_eq!(request.action_key, "write_app_file:source");
    }
    // Text still runs without a question after the Mac file questions.
    h.text("write_app_file", write_text("tmp/f.txt")).await;
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_replaced_file_is_kept_on_the_mac_and_the_result_says_where() {
    let h = with_files(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let text = h
        .text(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt", "content": "new text"}),
        )
        .await;
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Documents/notes.txt"),
        Some(b"new text".to_vec())
    );
    let kept = h
        .host
        .paths
        .caches
        .join("Replaced")
        .join("FAKE-IPHONE")
        .join(APP);
    let folder = only_child(&kept);
    let copy = folder.join("Documents/notes.txt");
    assert_eq!(std::fs::read(&copy).unwrap(), b"hello\nworld\n");
    assert!(
        text.contains("It replaced a file of 12 bytes; the old file is kept at "),
        "{text}"
    );
    assert!(text.contains(&copy.display().to_string()), "{text}");
    assert!(text.contains("To undo, call write_app_file"), "{text}");
    assert!(
        h.host
            .paths
            .caches
            .starts_with(h.home.join("Library/Caches"))
    );
    assert!(
        h.host
            .paths
            .caches
            .ends_with("Library/Caches/dev.tether.Tether")
    );

    // The kept copy puts the old file back.
    h.text(
        "write_app_file",
        json!({"bundle_id": APP, "path": "Documents/notes.txt", "source": copy.to_string_lossy()}),
    )
    .await;
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Documents/notes.txt"),
        Some(b"hello\nworld\n".to_vec())
    );
}

#[tokio::test]
async fn a_new_file_replaces_nothing_and_keeps_nothing() {
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents/fresh/one.txt", "content": "x"}),
        )
        .await;
    assert!(
        text.contains("The file is new. Nothing was replaced."),
        "{text}"
    );
    assert!(!h.host.paths.caches.join("Replaced").exists());
    // The text staged on the Mac is removed again.
    let staging = h.host.paths.caches.join("Staging");
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

#[tokio::test]
async fn when_the_old_file_cannot_be_kept_nothing_is_changed() {
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    h.phone().set_pull_failure(Some("disk full"));
    let message = failure(
        h.call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents/notes.txt", "content": "new"}),
        )
        .await,
    );
    assert!(
        message.contains("Could not keep a copy of the old Documents/notes.txt first"),
        "{message}"
    );
    assert!(message.contains("nothing was changed"), "{message}");
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Documents/notes.txt"),
        Some(b"hello\nworld\n".to_vec())
    );
}

#[tokio::test]
async fn a_file_from_the_mac_is_copied_in() {
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    let folder = tether_scratch::folder("source");
    let source = folder.join("seed.db");
    std::fs::write(&source, [1u8, 2, 3, 0, 255]).unwrap();
    let text = h
        .text(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Library/seed.db", "source": source.to_string_lossy()}),
        )
        .await;
    assert!(
        text.starts_with("Wrote Library/seed.db (5 bytes)"),
        "{text}"
    );
    assert_eq!(
        h.phone()
            .app_file_now(APP, &AppContainer::Data, "Library/seed.db"),
        Some(vec![1, 2, 3, 0, 255])
    );
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert!(
        asked[0]
            .detail
            .clone()
            .unwrap()
            .contains(&format!("the file {} (5 bytes)", source.display()))
    );
}

#[tokio::test]
async fn a_missing_source_or_a_folder_in_the_way_is_one_sentence() {
    let h = with_files(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let message = failure(
        h.call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "x.txt", "source": "/nonexistent/seed.db"}),
        )
        .await,
    );
    assert_eq!(message, "There is no file at /nonexistent/seed.db.");
    let message = failure(
        h.call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents", "content": "x"}),
        )
        .await,
    );
    assert!(message.contains("is a folder"), "{message}");
    assert!(message.contains("Nothing was changed."), "{message}");
}

#[tokio::test]
async fn a_write_through_a_link_that_leaves_the_container_is_refused() {
    let h = with_files(vec![Some(ApprovalDecision::AllowOnce)]);
    h.phone()
        .add_app_link(APP, &AppContainer::Data, "Documents/escape");
    let result = h
        .call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "Documents/escape", "content": "x"}),
        )
        .await;
    let message = failure(result);
    assert!(
        message.contains("link that leaves the app's container"),
        "{message}"
    );
}

#[tokio::test]
async fn write_arguments_are_checked() {
    let h = with_files(vec![]);
    let message = invalid(
        h.call("write_app_file", json!({"bundle_id": APP, "path": "a"}))
            .await,
    );
    assert!(message.contains("\"content\""), "{message}");
    let message = invalid(
        h.call(
            "write_app_file",
            json!({"bundle_id": APP, "path": "a", "content": "x", "source": "/x"}),
        )
        .await,
    );
    assert!(message.contains("not both"), "{message}");
    assert!(h.approvals.asked_titles().is_empty());
}
