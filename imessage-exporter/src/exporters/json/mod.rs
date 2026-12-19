/*!
 JSON Lines exporter: one JSON object per message, one line per object.

 Every `String` this exporter hands to the shared dispatch is a serialized
 JSON value, so the [`PartBodyBuilder`] hooks parse it back into a
 [`JsonValue`] before nesting it in the message object.
*/

use std::{fs::File, io::BufWriter};

use jzon::{JsonValue, object};

use crate::{
    app::{error::RuntimeError, runtime::Config, zone::Zone},
    exporters::{
        formatter::{
            AttachmentRender, MessageFormatter, PartBodyBuilder, RenderContext, TextEffectFormatter,
        },
        shared::{
            announcement::{YOU, resolve_announcement},
            attachment::{AttachmentFailure, ExportFile, prepare_attachment},
            balloon::{dispatch_app_balloon, rewrite_fitness_receiver},
            driver::{ExportState, MessageWriter},
            edited::{Edit, normalize_edited},
            message::MessageContext,
            part::{AttachmentResolver, dispatch_part_body, resolve_run},
            reply::{build_replies, build_tapbacks},
            tapback::{TapbackKind, resolve_tapback},
        },
    },
};

use imessage_database::{
    message_types::{
        edited::EditedMessage,
        sticker::StickerDecoration,
        variants::{Announcement, KeptMessage, Tapback, UnknownEvent},
    },
    tables::{
        attachment::Attachment,
        messages::{
            Message,
            models::{
                AttachmentMeta, AttributedRange, ConversationAVMode, GroupAction, SharedLocation,
            },
        },
    },
    util::dates::to_utc,
};

mod balloons;
mod text_effects;

pub struct JSON<'a> {
    /// Data that is setup from the application's runtime
    pub config: &'a Config,
    /// Shared per-export state (file cache, orphaned writer, progress bar).
    pub state: ExportState,
}

impl<'a> JSON<'a> {
    pub fn new(config: &'a Config) -> Result<Self, RuntimeError> {
        Ok(JSON {
            config,
            state: ExportState::new(config, "jsonl")?,
        })
    }
}

// MARK: Driver hooks
impl<'a> MessageWriter<'a> for JSON<'a> {
    const LABEL: &'static str = "jsonl";
    const BUFFER_CAPACITY: usize = 1024;

    fn config(&self) -> &'a Config {
        self.config
    }

    fn state(&self) -> &ExportState {
        &self.state
    }

    fn state_mut(&mut self) -> &mut ExportState {
        &mut self.state
    }

    fn write_file_header(_file: &mut BufWriter<File>) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn write_file_footer(_file: &mut BufWriter<File>) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn footer_notice() -> Option<&'static str> {
        None
    }
}

// MARK: Writer
impl<'a> MessageFormatter<'a> for JSON<'a> {
    fn format_attachment(
        &self,
        attachment: &'a Attachment,
        message: &'a Message,
        metadata: &AttachmentMeta,
    ) -> AttachmentRender {
        match prepare_attachment(self.config, &self.state, attachment, message) {
            Ok(file) => {
                AttachmentRender::Embedded(self.attachment_json(attachment, &file, metadata).dump())
            }
            Err(why) => why.into(),
        }
    }

    fn format_sticker(&self, sticker: &'a Attachment, message: &'a Message) -> String {
        let who = self.sender(message);
        match prepare_attachment(self.config, &self.state, sticker, message) {
            Ok(file) => {
                let decoration = sticker.get_sticker_decoration(
                    self.config.data_source.db(),
                    &self.config.options.platform,
                    &self.config.options.db_path,
                    self.config.options.attachment_root.as_deref(),
                );
                let mut out = self.attachment_json(sticker, &file, &AttachmentMeta::default());
                out["type"] = "sticker".into();
                out["from"] = who.into();
                match decoration {
                    Some(StickerDecoration::GenmojiPrompt(prompt)) => {
                        out["genmoji_prompt"] = prompt.into();
                    }
                    Some(StickerDecoration::Memoji) => out["app"] = "Memoji".into(),
                    Some(StickerDecoration::Effect(effect)) => {
                        out["effect"] = effect.to_string().into();
                    }
                    Some(StickerDecoration::AppName(name)) => out["app"] = name.into(),
                    None => {}
                }
                out.dump()
            }
            Err(why) => object! {
                "type": "sticker",
                from: who,
                filename: match why {
                    AttachmentFailure::MissingFilename => None,
                    AttachmentFailure::NamedFile(name) => Some(name),
                },
                error: "Sticker could not be exported",
            }
            .dump(),
        }
    }

    fn format_app(
        &self,
        message: &'a Message,
        attachments: &[Attachment],
    ) -> Result<String, RuntimeError> {
        dispatch_app_balloon(self, message, attachments, self.config)
    }

    fn format_tapback(&self, msg: &Message) -> Result<String, RuntimeError> {
        let Some(kind) = resolve_tapback(msg, self.config, |sticker| {
            self.format_sticker(sticker, msg)
        })?
        else {
            return Ok(String::new());
        };
        let out = match kind {
            TapbackKind::Reaction { tapback, who } => {
                let mut out = object! {
                    kind: tapback_kind(&tapback),
                    from: who,
                };
                if let Tapback::Emoji(emoji) = tapback {
                    out["emoji"] = emoji.into();
                }
                out
            }
            TapbackKind::Sticker { payload, who } => object! {
                kind: "sticker",
                from: who,
                sticker: parse_fragment(&payload),
            },
            TapbackKind::StickerMissing { who } => object! {
                kind: "sticker",
                from: who,
                sticker: JsonValue::Null,
            },
        };
        Ok(out.dump())
    }

    fn format_announcement(&self, msg: &Message, out: &mut String) {
        let mut record = self.message_header(msg, "announcement");
        match resolve_announcement(msg, self.config, YOU) {
            Some(resolved) => {
                record["actor"] = resolved.who.into();
                record["failed"] = msg.is_failed().into();
                announcement_fields(
                    &mut record,
                    &resolved.announcement,
                    resolved.participant_name,
                );
            }
            None => record["event"] = "unknown".into(),
        }
        out.push_str(&record.dump());
        out.push('\n');
    }

    fn format_shareplay(&self, msg: &Message) -> &'static str {
        match msg.conversation_av_mode {
            Some(ConversationAVMode::AVLess) => "shareplay",
            _ => "facetime",
        }
    }

    fn format_shared_location(&self, kind: SharedLocation) -> &'static str {
        match kind {
            SharedLocation::Started => "started",
            SharedLocation::Stopped => "stopped",
        }
    }

    fn format_edited(
        &'a self,
        msg: &'a Message,
        edited_message: &'a EditedMessage,
        message_part_idx: usize,
        _attachments: &'a [Attachment],
        _resolver: &mut AttachmentResolver,
    ) -> Option<String> {
        let zone = &self.config.options.timezone;
        let out = match normalize_edited(msg, edited_message, message_part_idx, self.config, YOU)? {
            Edit::Edited { rows } => object! {
                history: rows
                    .iter()
                    .map(|event| object! {
                        date: date_json(event.date, zone),
                        text: event.text,
                    })
                    .collect::<Vec<JsonValue>>(),
            },
            Edit::Unsent { who, elapsed } => object! {
                unsent_by: who,
                unsent_after: elapsed,
            },
        };
        Some(out.dump())
    }

    fn format_attributes(&self, text: &str, ranges: &[AttributedRange]) -> String {
        JsonValue::Array(self.text_segments(text, ranges)).dump()
    }

    fn render_run(
        &'a self,
        message: &'a Message,
        ranges: &'a [AttributedRange],
        attachments: &'a [Attachment],
        resolver: &mut AttachmentResolver,
    ) -> <Self as PartBodyBuilder>::Body {
        let text = message.text.as_deref().unwrap_or_default();

        // Keep text and attachments in body order, as one content list.
        let mut content: Vec<JsonValue> = Vec::with_capacity(ranges.len());
        for (range, idx) in resolve_run(ranges, resolver) {
            if let (Some(meta), Some(idx)) = (range.attachment.as_ref(), idx) {
                let item = match attachments.get(idx) {
                    Some(attachment) if attachment.is_sticker => {
                        parse_fragment(&self.format_sticker(attachment, message))
                    }
                    Some(attachment) => match self.format_attachment(attachment, message, meta) {
                        AttachmentRender::Embedded(content) => parse_fragment(&content),
                        AttachmentRender::MissingFilename => self.body_attachment_missing(),
                        AttachmentRender::NamedFile(name) => self.body_attachment_error(&name),
                    },
                    None => self.body_attachment_missing(),
                };
                content.push(item);
            } else {
                content.extend(self.text_segments(text, std::slice::from_ref(range)));
            }
        }

        // A body with no parsed ranges still carries its text.
        if content.is_empty() && !text.is_empty() {
            content.push(object! { "type": "text", text: text });
        }

        self.body_text_with_translation(message, JsonValue::Array(content).dump())
    }

    fn format_message_into(
        &self,
        message: &Message,
        context: RenderContext,
        out: &mut String,
    ) -> Result<(), RuntimeError> {
        let mut ctx = MessageContext::resolve(
            message,
            self.config.data_source.db(),
            &self.config.data_source.capabilities,
        )?;
        let mut resolver = AttachmentResolver::new(&ctx.attachments);

        let mut parts = Vec::with_capacity(message.components.len());
        for (idx, message_part) in message.components.iter().enumerate() {
            let body = dispatch_part_body(
                self,
                message,
                idx,
                message_part,
                &ctx.attachments,
                &mut resolver,
            );
            let tapbacks = build_tapbacks(self, message, idx, |t| parse_fragment(&t))?;
            let replies = build_replies(
                self,
                ctx.replies_map.get_mut(&idx),
                Self::BUFFER_CAPACITY,
                |r| parse_fragment(&r),
            )?;
            parts.push(object! {
                body: body,
                tapbacks: tapbacks.unwrap_or_default(),
                replies: replies
                    .map(|entries| entries.into_iter().map(|entry| entry.body).collect())
                    .unwrap_or_else(Vec::<JsonValue>::new),
            });
        }

        let mut record = self.message_header(message, "message");
        record["date_read"] = date_json(message.date_read, &self.config.options.timezone);
        record["date_delivered"] = date_json(message.date_delivered, &self.config.options.timezone);
        record["date_edited"] = date_json(message.date_edited, &self.config.options.timezone);
        record["subject"] = message.subject.as_deref().into();
        record["is_deleted"] = message.is_deleted().into();
        record["is_reply"] = message.is_reply().into();
        record["thread_originator_guid"] = message.thread_originator_guid.as_deref().into();
        record["expressive"] = ctx.expressive.map(|e| e.to_string()).into();
        record["call"] = message
            .is_shareplay()
            .then(|| self.format_shareplay(message))
            .into();
        record["shared_location"] = message
            .shared_location_kind()
            .map(|kind| self.format_shared_location(kind))
            .into();
        record["parts"] = parts.into();

        out.push_str(&record.dump());
        // Each top-level message is one line; replies nest inside their parent.
        if context == RenderContext::TopLevel {
            out.push('\n');
        }
        Ok(())
    }
}

// MARK: Part Body
impl PartBodyBuilder for JSON<'_> {
    type Body = JsonValue;

    fn body_empty(&self) -> Self::Body {
        object! { "type": "empty" }
    }

    fn body_text_bubble(&self, content: String) -> Self::Body {
        text_body(parse_fragment(&content))
    }

    fn body_text_translated(&self, translated: String, original: String) -> Self::Body {
        let mut body = text_body(parse_fragment(&original));
        body["translation"] = parse_fragment(&translated);
        body
    }

    /// Pair the run with its translation, if any, and rewrite the Fitness
    /// receiver sentinel in the first text segment.
    fn body_text_with_translation(&self, message: &Message, original: String) -> Self::Body {
        if let Ok(Some(translation)) = self.config.translation_for(message) {
            let safe_translated = self.body_escape(&translation.translated_text);
            return self.body_text_translated(safe_translated, original);
        }
        let mut content = parse_fragment(&original);
        if let Some(first) = content.members_mut().next()
            && let Some(text) = first["text"].as_str()
        {
            first["text"] = rewrite_fitness_receiver(text.to_string()).into();
        }
        text_body(content)
    }

    fn body_text_edited(&self, content: String) -> Self::Body {
        let mut body = parse_fragment(&content);
        body["type"] = "edited".into();
        body
    }

    fn body_attachment(&self, content: String) -> Self::Body {
        parse_fragment(&content)
    }

    fn body_attachment_error(&self, error: &str) -> Self::Body {
        object! {
            "type": "attachment",
            filename: error,
            error: "Attachment could not be exported",
        }
    }

    fn body_attachment_missing(&self) -> Self::Body {
        object! {
            "type": "attachment",
            filename: JsonValue::Null,
            error: "Attachment missing",
        }
    }

    fn body_sticker(&self, content: String) -> Self::Body {
        parse_fragment(&content)
    }

    fn body_app(&self, content: String) -> Self::Body {
        object! {
            "type": "app",
            app: parse_fragment(&content),
        }
    }

    fn body_app_error(&self, _message: &Message, why: String) -> Self::Body {
        object! {
            "type": "app",
            app: JsonValue::Null,
            error: format!("Unable to format app message: {why}"),
        }
    }

    fn body_retracted(&self, content: String) -> Self::Body {
        let mut body = parse_fragment(&content);
        body["type"] = "retracted".into();
        body
    }

    fn body_escape(&self, text: &str) -> String {
        JsonValue::from(text).dump()
    }

    fn config(&self) -> &Config {
        self.config
    }
}

// MARK: Impl
impl JSON<'_> {
    /// Resolve the display name for the sender of `message`.
    fn sender<'m>(&'m self, message: &'m Message) -> &'m str {
        self.config.who(
            message.handle_id,
            message.is_from_me(),
            &message.destination_caller_id,
        )
    }

    /// Fields shared by message and announcement records.
    fn message_header(&self, message: &Message, kind: &str) -> JsonValue {
        let zone = &self.config.options.timezone;
        object! {
            "type": kind,
            rowid: message.rowid,
            guid: message.guid.as_str(),
            chat_id: message.chat_rowid(),
            service: message.service().to_string(),
            date: message
                .date()
                .ok()
                .map(|date| date.with_timezone(zone).to_rfc3339()),
            is_from_me: message.is_from_me(),
            sender: self.sender(message),
            handle_id: message.handle_id,
        }
    }

    /// Describe an exported attachment file.
    fn attachment_json(
        &self,
        attachment: &Attachment,
        file: &ExportFile<'_>,
        metadata: &AttachmentMeta,
    ) -> JsonValue {
        object! {
            "type": "attachment",
            path: self.config.relative_path(&file.path),
            filename: file.name,
            mime_type: attachment.mime_type.as_deref(),
            uti: attachment.uti.as_deref(),
            total_bytes: attachment.total_bytes,
            guid: attachment.guid.as_deref(),
            transcription: metadata.transcription.as_deref(),
        }
    }

    /// Split `text` into one segment per text range, each with its effects.
    /// Attachment ranges and repeated ranges are skipped.
    fn text_segments(&self, text: &str, ranges: &[AttributedRange]) -> Vec<JsonValue> {
        let mut segments = Vec::with_capacity(ranges.len());
        let mut previous = None;
        for range in ranges {
            if range.attachment.is_some() || previous == Some((range.start, range.end)) {
                continue;
            }
            if let Some(slice) = text.get(range.start..range.end) {
                previous = Some((range.start, range.end));
                let effects: Vec<JsonValue> = range
                    .effects
                    .iter()
                    .map(|effect| parse_fragment(&self.format_effect(slice, effect)))
                    .filter(|effect| !effect.is_null())
                    .collect();
                segments.push(object! {
                    "type": "text",
                    text: slice,
                    effects: effects,
                });
            }
        }
        segments
    }
}

// MARK: Helpers

/// Parse a JSON fragment produced by this exporter. A fragment that fails to
/// parse is kept as a string so no content is lost.
fn parse_fragment(fragment: &str) -> JsonValue {
    jzon::parse(fragment).unwrap_or_else(|_| fragment.into())
}

/// Build a text body from a content array, with the plain text alongside.
fn text_body(content: JsonValue) -> JsonValue {
    let content = match content {
        JsonValue::Array(_) => content,
        // A bare string (an escaped fallback) becomes one text segment.
        other => JsonValue::Array(vec![object! { "type": "text", text: other }]),
    };
    let text: String = content
        .members()
        .filter(|item| item["type"] == "text")
        .filter_map(|item| item["text"].as_str())
        .collect();
    object! {
        "type": "text",
        text: text,
        content: content,
    }
}

/// Convert an iMessage timestamp to RFC 3339 in `zone`. Zero means unset.
fn date_json(timestamp: i64, zone: &Zone) -> JsonValue {
    if timestamp == 0 {
        return JsonValue::Null;
    }
    to_utc(timestamp)
        .ok()
        .map(|date| date.with_timezone(zone).to_rfc3339())
        .into()
}

/// Machine-readable name for a tapback.
fn tapback_kind(tapback: &Tapback) -> &'static str {
    match tapback {
        Tapback::Loved => "loved",
        Tapback::Liked => "liked",
        Tapback::Disliked => "disliked",
        Tapback::Laughed => "laughed",
        Tapback::Emphasized => "emphasized",
        Tapback::Questioned => "questioned",
        Tapback::Emoji(_) => "emoji",
        Tapback::Sticker => "sticker",
    }
}

/// Add the event name and its details to an announcement record.
fn announcement_fields(record: &mut JsonValue, announcement: &Announcement, participant: &str) {
    let event = match announcement {
        Announcement::EmergencyLocationSent => "emergency_location_sent",
        Announcement::FullyUnsent => "fully_unsent",
        Announcement::TranscriptSharingStopped => "transcript_sharing_stopped",
        Announcement::MessageKept(kept) => {
            record["kept"] = match kept {
                KeptMessage::Audio => "audio".into(),
                KeptMessage::Video => "video".into(),
                KeptMessage::App => "app".into(),
                KeptMessage::Unknown(code) => JsonValue::from(*code),
            };
            "message_kept"
        }
        Announcement::GroupAction(action) => match action {
            GroupAction::ParticipantAdded(_) => {
                record["participant"] = participant.into();
                "participant_added"
            }
            GroupAction::ParticipantRemoved(_) => {
                record["participant"] = participant.into();
                "participant_removed"
            }
            GroupAction::NameChange(name) => {
                record["name"] = (*name).into();
                "name_changed"
            }
            GroupAction::NameRemoved => "name_removed",
            GroupAction::ParticipantLeft => "participant_left",
            GroupAction::GroupIconChanged | GroupAction::GroupIconChangedHidden => {
                "group_photo_changed"
            }
            GroupAction::GroupIconRemoved => "group_photo_removed",
            GroupAction::ChatBackgroundChanged | GroupAction::ChatBackgroundChangedHidden => {
                "chat_background_changed"
            }
            GroupAction::ChatBackgroundSensitive => "chat_background_sensitive",
            GroupAction::ChatBackgroundRemoved => "chat_background_removed",
            GroupAction::PhoneNumberChanged(_) => "phone_number_changed",
        },
        Announcement::UnknownEvent(event) => {
            match event {
                UnknownEvent::Group {
                    item_type,
                    group_action_type,
                } => {
                    record["item_type"] = (*item_type).into();
                    record["group_action_type"] = (*group_action_type).into();
                }
                UnknownEvent::Location {
                    share_status,
                    share_direction,
                } => {
                    record["share_status"] = (*share_status).into();
                    record["share_direction"] = (*share_direction).into();
                }
                UnknownEvent::ItemType(item_type) => {
                    record["item_type"] = (*item_type).into();
                }
            }
            "unknown"
        }
    };
    record["event"] = event.into();
}

// MARK: Tests

#[cfg(test)]
mod tests;
