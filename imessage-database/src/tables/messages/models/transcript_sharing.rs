/*!
 Who a message in a shared emergency transcript was sent to.

 When someone contacts emergency services via satellite (`iMessageLite`),
 Messages can share the conversation with their emergency contacts. The
 shared copy lives in a chat whose `chat_identifier` starts with
 `tsharing:` (see [`Chat::is_transcript_sharing`](crate::tables::chat::Chat::is_transcript_sharing)).
*/

/// Target stored in the `tsmt` key of a message's `message_summary_info` in
/// a transcript sharing chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptSharingTarget {
    /// Value `1`: a message the sender sent to emergency services. Messages
    /// labels it `"%@ to: Emergency Services"`, where `%@` is the sender.
    EmergencyServices,
    /// Value `2`: information sent to the dispatcher. Messages labels it
    /// `"Information sent to dispatcher"`.
    Dispatcher,
    /// Unrecognized raw code.
    Unknown(u64),
}

impl TranscriptSharingTarget {
    /// Convert a raw `tsmt` code, preserving a missing value as `None`.
    #[must_use]
    pub fn from_code(code: Option<u64>) -> Option<Self> {
        Some(match code? {
            1 => Self::EmergencyServices,
            2 => Self::Dispatcher,
            other => Self::Unknown(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::TranscriptSharingTarget;

    #[test]
    fn reads_each_code() {
        assert_eq!(TranscriptSharingTarget::from_code(None), None);
        assert_eq!(
            TranscriptSharingTarget::from_code(Some(1)),
            Some(TranscriptSharingTarget::EmergencyServices)
        );
        assert_eq!(
            TranscriptSharingTarget::from_code(Some(2)),
            Some(TranscriptSharingTarget::Dispatcher)
        );
        assert_eq!(
            TranscriptSharingTarget::from_code(Some(7)),
            Some(TranscriptSharingTarget::Unknown(7))
        );
    }
}
