//! Wording for shared emergency transcripts.
//!
//! When someone contacts emergency services via satellite, Messages can share
//! the conversation with their emergency contacts in a transcript sharing chat
//! ([`Chat::is_transcript_sharing`](imessage_database::tables::chat::Chat::is_transcript_sharing)).
//! Messages shows a notice before the first message and labels each message
//! with who it was sent to. The wording here follows Messages.

use imessage_database::tables::messages::models::TranscriptSharingTarget;

/// Paragraphs of the notice shown before the first message of a transcript
/// sharing chat. `sharer` is the person who contacted emergency services.
pub(crate) fn transcript_notice(sharer: &str) -> [String; 2] {
    [
        format!(
            "{sharer} has contacted emergency services via satellite and cannot receive calls or text messages at this time. You're receiving this transcript because {sharer} has listed you as an emergency contact."
        ),
        "There may be delays due to satellite connection.".to_string(),
    ]
}

/// Label for a message in a transcript sharing chat. `sender` is the resolved
/// sender name. `None` for an unrecognized target.
pub(crate) fn transcript_label(target: TranscriptSharingTarget, sender: &str) -> Option<String> {
    match target {
        TranscriptSharingTarget::EmergencyServices => {
            Some(format!("{sender} to: Emergency Services"))
        }
        TranscriptSharingTarget::Dispatcher => Some("Information sent to dispatcher".to_string()),
        TranscriptSharingTarget::Unknown(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use imessage_database::tables::messages::models::TranscriptSharingTarget;

    use super::{transcript_label, transcript_notice};

    #[test]
    fn notice_names_the_sharer() {
        let [first, second] = transcript_notice("Sample Contact");
        assert_eq!(
            first,
            "Sample Contact has contacted emergency services via satellite and cannot receive calls or text messages at this time. You're receiving this transcript because Sample Contact has listed you as an emergency contact."
        );
        assert_eq!(second, "There may be delays due to satellite connection.");
    }

    #[test]
    fn labels_each_target() {
        assert_eq!(
            transcript_label(TranscriptSharingTarget::EmergencyServices, "Sample Contact")
                .as_deref(),
            Some("Sample Contact to: Emergency Services")
        );
        assert_eq!(
            transcript_label(TranscriptSharingTarget::Dispatcher, "Sample Contact").as_deref(),
            Some("Information sent to dispatcher")
        );
        assert_eq!(
            transcript_label(TranscriptSharingTarget::Unknown(9), "Sample Contact"),
            None
        );
    }
}
