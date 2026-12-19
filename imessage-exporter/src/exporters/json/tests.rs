use std::collections::HashMap;

use jzon::JsonValue;

use crate::{
    Config, JSON,
    app::export_type::ExportType,
    exporters::{
        formatter::{
            AttachmentRender, BalloonFormatter, MessageFormatter, PartBodyBuilder, RenderContext,
        },
        shared::test_support::{
            SAMPLE_DATE, SAMPLE_DATE_LATER, config, received, render, sent, with_contact, with_me,
        },
    },
};

use imessage_database::{
    message_types::{
        app::AppMessage,
        business_chat::{BusinessMessage, QuickReply, QuickReplyOption},
        edited::{EditStatus, EditedEvent, EditedMessage, EditedMessagePart},
        music::MusicMessage,
        polls::{Poll, PollOption, PollOptionID, PollVote},
        text_effects::{
            animation::Animation, detected::currency::DetectedCurrency, style::Style,
            text_effect::TextEffect,
        },
        url::URLMessage,
    },
    tables::{
        messages::{
            Message,
            models::{AttachmentMeta, AttributedRange, BubbleComponent, ConversationAVMode},
        },
        table::FITNESS_RECEIVER,
    },
};

/// Render a top-level message and parse its single line.
fn render_json(exporter: &JSON, message: &Message) -> JsonValue {
    let line = render(exporter, message);
    assert!(line.ends_with('\n'), "a record must end its line: {line:?}");
    assert_eq!(
        line.matches('\n').count(),
        1,
        "one record per line: {line:?}"
    );
    jzon::parse(&line).unwrap()
}

// MARK: Messages

#[test]
fn can_format_json_from_me_normal() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let actual = render_json(&exporter, &sent("Hello world"));

    assert_eq!(actual["type"], "message");
    assert_eq!(actual["date"], "2022-05-17T17:29:42-07:00");
    assert_eq!(actual["sender"], "Me");
    assert_eq!(actual["is_from_me"], true);
    assert_eq!(actual["chat_id"], 0);
    assert_eq!(actual["parts"].len(), 1);
    assert_eq!(actual["parts"][0]["body"]["type"], "text");
    assert_eq!(actual["parts"][0]["body"]["text"], "Hello world");
    assert_eq!(actual["parts"][0]["tapbacks"].len(), 0);
    assert_eq!(actual["parts"][0]["replies"].len(), 0);
}

#[test]
fn can_format_json_from_contact() {
    let mut config = config(ExportType::Json);
    with_contact(&mut config, 999999, "Sample Contact");
    let exporter = JSON::new(&config).unwrap();

    let actual = render_json(&exporter, &received("Hi", 999999));

    assert_eq!(actual["sender"], "Sample Contact");
    assert_eq!(actual["handle_id"], 999999);
    assert_eq!(actual["is_from_me"], false);
}

#[test]
fn can_format_json_escapes_special_characters() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let text = "Quote \" backslash \\ newline\nand tab\t";
    let actual = render_json(&exporter, &sent(text));

    assert_eq!(actual["parts"][0]["body"]["text"], text);
}

#[test]
fn can_format_json_fitness_receiver_rewrite() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let message = sent(&format!("{FITNESS_RECEIVER} closed all three rings"));
    let actual = render_json(&exporter, &message);

    assert_eq!(
        actual["parts"][0]["body"]["text"],
        "You closed all three rings"
    );
}

#[test]
fn can_format_json_read_and_delivered_dates() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = received("Hi", 1);
    message.date_delivered = SAMPLE_DATE;
    message.date_read = SAMPLE_DATE_LATER;
    let actual = render_json(&exporter, &message);

    assert_eq!(actual["date_delivered"], "2022-05-17T17:29:42-07:00");
    assert_eq!(actual["date_read"], "2022-05-17T18:30:31-07:00");
    assert!(actual["date_edited"].is_null());
}

#[test]
fn can_format_json_deleted_subject_expressive() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("Hello world");
    message.deleted_from = Some(0);
    message.subject = Some("Subject".to_string());
    message.expressive_send_style_id =
        Some("com.apple.messages.effect.CKConfettiEffect".to_string());
    let actual = render_json(&exporter, &message);

    assert_eq!(actual["is_deleted"], true);
    assert_eq!(actual["subject"], "Subject");
    assert_eq!(actual["expressive"], "Sent with Confetti");
}

#[test]
fn can_format_json_shareplay_and_facetime() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("");
    message.item_type = 6;
    message.conversation_av_mode = Some(ConversationAVMode::AVLess);
    assert_eq!(render_json(&exporter, &message)["call"], "shareplay");

    message.conversation_av_mode = None;
    assert_eq!(render_json(&exporter, &message)["call"], "facetime");
}

#[test]
fn reply_context_has_no_trailing_newline() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut out = String::new();
    exporter
        .format_message_into(&sent("Reply"), RenderContext::Reply, &mut out)
        .unwrap();

    assert!(!out.ends_with('\n'));
    assert_eq!(
        jzon::parse(&out).unwrap()["parts"][0]["body"]["text"],
        "Reply"
    );
}

// MARK: Text effects

#[test]
fn can_format_json_text_segments_with_effects() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("Underline normal jitter $5");
    message.components = vec![BubbleComponent::Run(vec![
        AttributedRange::text(0, 9, vec![TextEffect::Styles(vec![Style::Underline])]),
        AttributedRange::text(9, 17, vec![TextEffect::Default]),
        AttributedRange::text(17, 23, vec![TextEffect::Animated(Animation::Jitter)]),
        AttributedRange::text(
            23,
            26,
            vec![TextEffect::Currency(DetectedCurrency {
                symbol: "$".to_string(),
                amount: "5".to_string(),
            })],
        ),
    ])];
    let body = &render_json(&exporter, &message)["parts"][0]["body"];

    assert_eq!(body["text"], "Underline normal jitter $5");
    let content = &body["content"];
    assert_eq!(content.len(), 4);
    assert_eq!(content[0]["text"], "Underline");
    assert_eq!(content[0]["effects"][0]["type"], "styles");
    assert_eq!(content[0]["effects"][0]["styles"][0], "underline");
    // Plain text carries no effects.
    assert_eq!(content[1]["effects"].len(), 0);
    assert_eq!(content[2]["effects"][0]["animation"], "jitter");
    assert_eq!(content[3]["effects"][0]["type"], "currency");
    assert_eq!(content[3]["effects"][0]["amount"], "5");
}

#[test]
fn can_format_json_link_and_mention() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("@Sam see example.com");
    message.components = vec![BubbleComponent::Run(vec![
        AttributedRange::text(0, 4, vec![TextEffect::Mention("+15555550100".to_string())]),
        AttributedRange::text(4, 9, vec![TextEffect::Default]),
        AttributedRange::text(
            9,
            20,
            vec![
                TextEffect::Animated(Animation::Big),
                TextEffect::Link("https://example.com".to_string()),
            ],
        ),
    ])];
    let content = &render_json(&exporter, &message)["parts"][0]["body"]["content"];

    assert_eq!(content[0]["effects"][0]["type"], "mention");
    assert_eq!(content[0]["effects"][0]["handle"], "+15555550100");
    assert_eq!(content[2]["effects"][0]["animation"], "big");
    assert_eq!(content[2]["effects"][1]["type"], "link");
    assert_eq!(content[2]["effects"][1]["url"], "https://example.com");
}

#[test]
fn format_attributes_returns_a_json_array() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let ranges = vec![
        AttributedRange::text(0, 5, vec![TextEffect::OTP]),
        // A repeated range is written once.
        AttributedRange::text(0, 5, vec![TextEffect::OTP]),
    ];
    let actual = jzon::parse(&exporter.format_attributes("12345", &ranges)).unwrap();

    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0]["text"], "12345");
    assert_eq!(actual[0]["effects"][0]["type"], "one_time_code");
}

// MARK: Attachments

#[test]
fn can_format_json_attachment() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let message = Config::fake_message();
    let attachment = Config::fake_attachment();
    let meta = AttachmentMeta {
        transcription: Some("Hello".to_string()),
        ..AttachmentMeta::default()
    };

    let AttachmentRender::Embedded(json) = exporter.format_attachment(&attachment, &message, &meta)
    else {
        panic!("expected an embedded attachment");
    };
    let actual = jzon::parse(&json).unwrap();

    assert_eq!(actual["type"], "attachment");
    assert_eq!(actual["path"], "a/b/c/d.jpg");
    assert_eq!(actual["mime_type"], "image/png");
    assert_eq!(actual["filename"], "d.jpg");
    assert_eq!(actual["transcription"], "Hello");
}

#[test]
fn can_format_json_attachment_missing_filename() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let message = Config::fake_message();
    let mut attachment = Config::fake_attachment();
    attachment.filename = None;
    attachment.transfer_name = None;

    assert_eq!(
        exporter.format_attachment(&attachment, &message, &AttachmentMeta::default()),
        AttachmentRender::MissingFilename
    );
}

#[test]
fn missing_inline_attachment_keeps_body_order() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("Before\u{FFFC}After");
    message.components = vec![BubbleComponent::Run(vec![
        AttributedRange::text(0, 6, vec![TextEffect::Default]),
        AttributedRange::attachment(6, 9, AttachmentMeta::default()),
        AttributedRange::text(9, 14, vec![TextEffect::Default]),
    ])];
    let content = &render_json(&exporter, &message)["parts"][0]["body"]["content"];

    assert_eq!(content.len(), 3);
    assert_eq!(content[0]["text"], "Before");
    assert_eq!(content[1]["type"], "attachment");
    assert_eq!(content[1]["error"], "Attachment missing");
    assert_eq!(content[2]["text"], "After");
}

// MARK: Tapbacks

#[test]
fn can_format_json_tapback() {
    let mut config = config(ExportType::Json);
    with_me(&mut config);
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.date = SAMPLE_DATE;
    message.associated_message_type = Some(2000);
    message.associated_message_guid = Some("fake_guid".to_string());

    let actual = jzon::parse(&exporter.format_tapback(&message).unwrap()).unwrap();

    assert_eq!(actual["kind"], "loved");
    assert_eq!(actual["from"], "Me");
}

#[test]
fn can_format_json_tapback_custom_emoji() {
    let mut config = config(ExportType::Json);
    with_contact(&mut config, 999999, "Sample Contact");
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.associated_message_type = Some(2006);
    message.associated_message_guid = Some("fake_guid".to_string());
    message.handle_id = Some(999999);
    message.associated_message_emoji = Some("☕️".to_string());

    let actual = jzon::parse(&exporter.format_tapback(&message).unwrap()).unwrap();

    assert_eq!(actual["kind"], "emoji");
    assert_eq!(actual["emoji"], "☕️");
    assert_eq!(actual["from"], "Sample Contact");
}

#[test]
fn removed_tapback_renders_nothing() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.associated_message_type = Some(3000);
    message.associated_message_guid = Some("fake_guid".to_string());

    assert_eq!(exporter.format_tapback(&message).unwrap(), "");
}

// MARK: Announcements

#[test]
fn can_format_json_announcement_name_change() {
    let mut config = config(ExportType::Json);
    with_me(&mut config);
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.date = SAMPLE_DATE;
    message.group_title = Some("Hello world".to_string());
    message.is_from_me = true;
    message.item_type = 2;

    let mut out = String::new();
    exporter.format_announcement(&message, &mut out);
    assert!(out.ends_with('\n'));
    let actual = jzon::parse(&out).unwrap();

    assert_eq!(actual["type"], "announcement");
    assert_eq!(actual["event"], "name_changed");
    assert_eq!(actual["name"], "Hello world");
    assert_eq!(actual["actor"], "You");
    assert_eq!(actual["date"], "2022-05-17T17:29:42-07:00");
}

#[test]
fn can_format_json_announcement_participant_left() {
    let mut config = config(ExportType::Json);
    with_contact(&mut config, 999999, "Sample Contact");
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.handle_id = Some(999999);
    message.item_type = 3;

    let mut out = String::new();
    exporter.format_announcement(&message, &mut out);
    let actual = jzon::parse(&out).unwrap();

    assert_eq!(actual["event"], "participant_left");
    assert_eq!(actual["actor"], "Sample Contact");
}

#[test]
fn can_format_json_announcement_unknown_event() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = Config::fake_message();
    message.item_type = 99;

    let mut out = String::new();
    exporter.format_announcement(&message, &mut out);
    let actual = jzon::parse(&out).unwrap();

    assert_eq!(actual["event"], "unknown");
    assert!(actual["actor"].is_null());
}

// MARK: Edited

fn edited_part(status: EditStatus, edit_history: Vec<EditedEvent>) -> EditedMessagePart {
    EditedMessagePart {
        status,
        edit_history,
        unsend_failed: false,
    }
}

#[test]
fn can_format_json_edit_history() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("second");
    message.date_edited = SAMPLE_DATE_LATER;
    message.edited_parts = Some(EditedMessage {
        parts: vec![edited_part(
            EditStatus::Edited,
            vec![
                EditedEvent {
                    date: SAMPLE_DATE,
                    text: "first".to_string(),
                    components: vec![],
                    guid: None,
                },
                EditedEvent {
                    date: SAMPLE_DATE_LATER,
                    text: "second".to_string(),
                    components: vec![],
                    guid: None,
                },
            ],
        )],
        unsupported_handles: vec![],
    });
    let actual = render_json(&exporter, &message);
    let body = &actual["parts"][0]["body"];

    assert_eq!(actual["date_edited"], "2022-05-17T18:30:31-07:00");
    assert_eq!(body["type"], "edited");
    assert_eq!(body["history"].len(), 2);
    assert_eq!(body["history"][0]["text"], "first");
    assert_eq!(body["history"][0]["date"], "2022-05-17T17:29:42-07:00");
    assert_eq!(body["history"][1]["text"], "second");
}

#[test]
fn can_format_json_unsent_part() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let mut message = sent("");
    message.date_edited = SAMPLE_DATE_LATER;
    message.edited_parts = Some(EditedMessage {
        parts: vec![edited_part(EditStatus::Unsent, vec![])],
        unsupported_handles: vec![],
    });
    message.components = vec![BubbleComponent::Retracted];
    let body = &render_json(&exporter, &message)["parts"][0]["body"];

    assert_eq!(body["type"], "retracted");
    assert_eq!(body["unsent_by"], "You");
    assert_eq!(body["unsent_after"], "1 hour, 49 seconds");
}

// MARK: Balloons

#[test]
fn can_format_json_url() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let balloon = URLMessage {
        title: Some("title"),
        summary: Some("summary"),
        url: Some("url"),
        original_url: Some("original_url"),
        item_type: Some("item_type"),
        images: vec!["images"],
        icons: vec!["icons"],
        site_name: Some("site_name"),
        placeholder: false,
    };
    let actual = jzon::parse(&exporter.format_url(&Config::fake_message(), &balloon)).unwrap();

    assert_eq!(actual["kind"], "url");
    assert_eq!(actual["url"], "url");
    assert_eq!(actual["title"], "title");
    assert_eq!(actual["summary"], "summary");
    assert_eq!(actual["site_name"], "site_name");
}

#[test]
fn can_format_json_music() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let balloon = MusicMessage {
        url: Some("url"),
        preview: Some("preview"),
        artist: Some("artist"),
        album: Some("album"),
        track_name: Some("track_name"),
        lyrics: Some(vec!["a", "b"]),
    };
    let actual = jzon::parse(&exporter.format_music(&balloon)).unwrap();

    assert_eq!(actual["kind"], "music");
    assert_eq!(actual["artist"], "artist");
    assert_eq!(actual["lyrics"][1], "b");
}

#[test]
fn can_format_json_poll() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let id: PollOptionID = "1".to_string();
    let mut options = HashMap::new();
    options.insert(
        id.clone(),
        PollOption {
            text: "Rust".to_string(),
            creator: "alice".to_string(),
            votes: vec![PollVote {
                voter: "carol".to_string(),
                option_id: id.clone(),
            }],
        },
    );
    let poll = Poll {
        options,
        order: vec![id],
    };
    let actual = jzon::parse(&exporter.format_poll(&poll)).unwrap();

    assert_eq!(actual["kind"], "poll");
    assert_eq!(actual["options"][0]["text"], "Rust");
    assert_eq!(actual["options"][0]["vote_count"], 1);
    assert_eq!(actual["options"][0]["voters"][0], "carol");
}

#[test]
fn can_format_json_business_quick_reply() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let balloon = BusinessMessage::QuickReply(QuickReply {
        summary: Some("Pick one".to_string()),
        options: vec![
            QuickReplyOption {
                title: "Yes".to_string(),
            },
            QuickReplyOption {
                title: "No".to_string(),
            },
        ],
        selected_index: Some(1),
    });
    let actual = jzon::parse(&exporter.format_business(&balloon)).unwrap();

    assert_eq!(actual["kind"], "business_quick_reply");
    assert_eq!(actual["options"][0]["selected"], false);
    assert_eq!(actual["options"][1]["selected"], true);
}

#[test]
fn can_format_json_generic_app() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let balloon = AppMessage {
        image: None,
        url: Some("url"),
        title: Some("title"),
        subtitle: None,
        caption: Some("caption"),
        subcaption: None,
        trailing_caption: None,
        trailing_subcaption: None,
        app_name: Some("App"),
        ldtext: Some("ldtext"),
    };
    let actual = jzon::parse(&exporter.format_generic_app(
        &balloon,
        "com.example.app",
        &[],
        &Config::fake_message(),
    ))
    .unwrap();

    assert_eq!(actual["kind"], "app");
    assert_eq!(actual["bundle_id"], "com.example.app");
    assert_eq!(actual["app_name"], "App");
    assert_eq!(actual["text"], "ldtext");
    assert!(actual["subtitle"].is_null());
    assert!(actual["attachment"].is_null());
}

#[test]
fn app_error_is_recorded() {
    let config = config(ExportType::Json);
    let exporter = JSON::new(&config).unwrap();

    let actual = exporter.body_app_error(&Config::fake_message(), "bad payload".to_string());

    assert_eq!(actual["type"], "app");
    assert_eq!(actual["error"], "Unable to format app message: bad payload");
}
