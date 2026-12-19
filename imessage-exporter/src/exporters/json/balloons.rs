use jzon::{JsonValue, object};

use imessage_database::{
    message_types::{
        app::AppMessage, app_store::AppStoreMessage, business_chat::BusinessMessage,
        collaboration::CollaborationMessage, digital_touch::DigitalTouchMessage,
        handwriting::HandwrittenMessage, music::MusicMessage, placemark::PlacemarkMessage,
        polls::Poll, url::URLMessage,
    },
    tables::{
        attachment::Attachment,
        messages::{Message, models::AttachmentMeta},
    },
};

use crate::{
    app::compatibility::attachment_manager::AttachmentManagerMode,
    exporters::{
        formatter::{AttachmentRender, BalloonFormatter, MessageFormatter},
        json::{JSON, parse_fragment},
        shared::balloon::resolve_check_in_footer,
    },
};

/// Fields shared by the app-card balloons that use [`AppMessage`].
fn app_fields(kind: &str, balloon: &AppMessage) -> JsonValue {
    object! {
        kind: kind,
        app_name: balloon.app_name,
        title: balloon.title,
        subtitle: balloon.subtitle,
        caption: balloon.caption,
        subcaption: balloon.subcaption,
        trailing_caption: balloon.trailing_caption,
        trailing_subcaption: balloon.trailing_subcaption,
        text: balloon.ldtext,
        url: balloon.url,
        image: balloon.image,
    }
}

// MARK: Balloon
/// Each hook returns one serialized JSON object with a `kind` field.
impl BalloonFormatter for JSON<'_> {
    fn format_url(&self, msg: &Message, balloon: &URLMessage) -> String {
        object! {
            kind: "url",
            url: balloon.get_url().or(msg.text.as_deref()),
            original_url: balloon.original_url,
            title: balloon.title,
            summary: balloon.summary,
            site_name: balloon.site_name,
        }
        .dump()
    }

    fn format_music(&self, balloon: &MusicMessage) -> String {
        object! {
            kind: "music",
            url: balloon.url,
            track_name: balloon.track_name,
            album: balloon.album,
            artist: balloon.artist,
            lyrics: balloon.lyrics.clone(),
        }
        .dump()
    }

    fn format_collaboration(&self, balloon: &CollaborationMessage) -> String {
        object! {
            kind: "collaboration",
            app_name: balloon.app_name.or(balloon.bundle_id),
            title: balloon.title,
            url: balloon.get_url(),
        }
        .dump()
    }

    fn format_app_store(&self, balloon: &AppStoreMessage) -> String {
        object! {
            kind: "app_store",
            app_name: balloon.app_name,
            description: balloon.description,
            platform: balloon.platform,
            genre: balloon.genre,
            url: balloon.get_url(),
        }
        .dump()
    }

    fn format_placemark(&self, balloon: &PlacemarkMessage) -> String {
        let place = &balloon.placemark;
        object! {
            kind: "placemark",
            place_name: balloon.place_name,
            url: balloon.get_url(),
            name: place.name,
            address: place.address,
            street: place.street,
            sub_locality: place.sub_locality,
            city: place.city,
            sub_administrative_area: place.sub_administrative_area,
            state: place.state,
            postal_code: place.postal_code,
            country: place.country,
            iso_country_code: place.iso_country_code,
        }
        .dump()
    }

    fn format_handwriting(&self, msg: &Message, balloon: &HandwrittenMessage) -> String {
        // Point to the exported image when one was written; otherwise embed the SVG.
        let path = match self.config.options.attachment_manager.mode {
            AttachmentManagerMode::Disabled => None,
            _ => self
                .config
                .options
                .attachment_manager
                .handle_handwriting(msg, balloon, self.config)
                .map(|filepath| self.config.relative_path(&filepath)),
        };
        let svg = path.is_none().then(|| balloon.render_svg());
        object! {
            kind: "handwriting",
            path: path,
            svg: svg,
        }
        .dump()
    }

    fn format_digital_touch(&self, _: &Message, balloon: &DigitalTouchMessage) -> String {
        object! {
            kind: "digital_touch",
            text: balloon.render_text(),
        }
        .dump()
    }

    fn format_apple_pay(&self, balloon: &AppMessage) -> String {
        app_fields("apple_pay", balloon).dump()
    }

    fn format_fitness(&self, balloon: &AppMessage) -> String {
        app_fields("fitness", balloon).dump()
    }

    fn format_slideshow(&self, balloon: &AppMessage) -> String {
        app_fields("slideshow", balloon).dump()
    }

    fn format_find_my(&self, balloon: &AppMessage) -> String {
        app_fields("find_my", balloon).dump()
    }

    fn format_check_in(&self, balloon: &AppMessage) -> String {
        let mut out = app_fields("check_in", balloon);
        out["status"] = resolve_check_in_footer(balloon, &self.config.options.timezone).into();
        out.dump()
    }

    fn format_poll(&self, poll: &Poll) -> String {
        let options: Vec<JsonValue> = poll
            .order
            .iter()
            .filter_map(|id| poll.options.get(id))
            .map(|option| {
                let voters: Vec<&str> = option.votes.iter().map(|v| v.voter.as_str()).collect();
                object! {
                    text: option.text.as_str(),
                    creator: option.creator.as_str(),
                    vote_count: option.votes.len(),
                    voters: voters,
                }
            })
            .collect();
        object! { kind: "poll", options: options }.dump()
    }

    fn format_business(&self, balloon: &BusinessMessage) -> String {
        match balloon {
            BusinessMessage::QuickReply(quick_reply) => {
                let options: Vec<JsonValue> = quick_reply
                    .options
                    .iter()
                    .enumerate()
                    .map(|(index, option)| {
                        object! {
                            text: option.title.as_str(),
                            selected: quick_reply.selected_index == Some(index),
                        }
                    })
                    .collect();
                object! {
                    kind: "business_quick_reply",
                    summary: quick_reply.summary.as_deref(),
                    options: options,
                }
            }
            BusinessMessage::FormResponse(form) => {
                let answers: Vec<JsonValue> = form
                    .answers
                    .iter()
                    .map(|answer| {
                        object! {
                            question: answer.question.as_str(),
                            answers: answer.answers.clone(),
                        }
                    })
                    .collect();
                object! {
                    kind: "business_form_response",
                    summary: form.summary.as_deref(),
                    answers: answers,
                }
            }
            BusinessMessage::FormRequest(form) => object! {
                kind: "business_form_request",
                title: form.title.as_deref(),
                subtitle: form.subtitle.as_deref(),
            },
            BusinessMessage::ListPicker(list_picker) => {
                let items: Vec<JsonValue> = list_picker
                    .items
                    .iter()
                    .map(|item| {
                        object! {
                            title: item.title.as_str(),
                            subtitle: item.subtitle.as_deref(),
                            selected: item.selected,
                        }
                    })
                    .collect();
                object! {
                    kind: "business_list_picker",
                    summary: list_picker.summary.as_deref(),
                    items: items,
                }
            }
        }
        .dump()
    }

    fn format_generic_app(
        &self,
        balloon: &AppMessage,
        bundle_id: &str,
        attachments: &[Attachment],
        msg: &Message,
    ) -> String {
        let mut out = app_fields("app", balloon);
        out["bundle_id"] = bundle_id.into();
        // Like the HTML export, show the first attachment when the card has no image.
        out["attachment"] = match (balloon.image, attachments.first()) {
            (None, Some(attachment)) => {
                match self.format_attachment(attachment, msg, &AttachmentMeta::default()) {
                    AttachmentRender::Embedded(json) => parse_fragment(&json),
                    AttachmentRender::MissingFilename | AttachmentRender::NamedFile(_) => {
                        JsonValue::Null
                    }
                }
            }
            _ => JsonValue::Null,
        };
        out.dump()
    }
}
