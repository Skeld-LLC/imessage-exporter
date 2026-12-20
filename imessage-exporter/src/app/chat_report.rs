/*!
 Per-conversation activity report: participants, message count, and last
 message date.

 Rows follow the exporter's own idea of a conversation: chat rows that the
 exporter merges into one conversation (the same people across SMS and
 iMessage, or rows linked by `chat_lookup`) are reported together, and
 messages in Recently Deleted count toward the conversation they came from.
*/

use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    fs::File,
    io::{BufWriter, Write, stdout},
    path::PathBuf,
};

use imessage_database::{
    chrono::{DateTime, SecondsFormat, TimeZone, Utc},
    error::table::TableError,
    rusqlite::Connection,
    tables::{capabilities::Capabilities, chat::Chat, chat_handle::ChatToHandle, handle::Handle},
    util::{dates::to_utc, query_context::QueryContext},
};

use crate::app::{error::RuntimeError, runtime::Config, zone::Zone};

/// Supported report formats, as listed in the CLI help.
pub const SUPPORTED_REPORT_FORMATS: &str = "csv, json";

/// Column names, in output order.
const COLUMNS: [&str; 7] = [
    "chat_ids",
    "chat_identifier",
    "display_name",
    "services",
    "participants",
    "message_count",
    "last_message_date",
];

/// Separator between values in the CSV list columns.
const LIST_SEPARATOR: &str = ";";

// MARK: Options
/// Output format for the chat report.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum ReportFormat {
    /// Comma-separated values with a header row.
    Csv,
    /// A JSON array with one object per conversation.
    Json,
}

impl ReportFormat {
    /// Parse a report format from CLI input.
    pub fn from_cli(format: &str) -> Option<Self> {
        match format.to_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Settings for a chat report run.
#[derive(PartialEq, Eq, Debug)]
pub struct ChatReport {
    /// Output format.
    pub format: ReportFormat,
    /// Only include conversations whose last message is before this instant.
    pub last_message_before: Option<DateTime<Utc>>,
    /// File to write; `None` writes to stdout.
    pub path: Option<PathBuf>,
}

/// Parse `YYYY-MM-DD` as midnight on that date in `zone`.
///
/// Uses the same parsing and zone rules as `--start-date` and `--end-date`.
pub fn parse_cutoff(date: &str, zone: &Zone) -> Result<DateTime<Utc>, RuntimeError> {
    let mut context = QueryContext::default();
    context
        .set_end(date, zone)
        .map_err(|why| RuntimeError::InvalidOptions(format!("{why}")))?;
    let stamp = context
        .end
        .ok_or_else(|| RuntimeError::InvalidOptions(format!("{date} is not a valid date!")))?;
    Ok(to_utc(stamp)?)
}

// MARK: Rows
/// The exporter's view of how chat rows group into conversations.
pub struct Conversations<'a> {
    /// Chat rows keyed by row ID.
    pub chats: &'a HashMap<i32, Chat>,
    /// Map from each chat row ID to its conversation ID, from [`ChatToHandle::dedupe`].
    pub deduplicated_chats: &'a HashMap<i32, i32>,
    /// Map from each chat row ID to the row that names its conversation, from
    /// [`ChatToHandle::representatives`].
    pub representatives: &'a HashMap<i32, i32>,
    /// Participant handle row IDs keyed by chat row ID.
    pub participants_by_chat: &'a HashMap<i32, BTreeSet<i32>>,
}

/// One row of the report: one conversation as the exporter writes it.
#[derive(PartialEq, Eq, Debug)]
pub struct ChatSummary {
    /// Row IDs of every chat merged into this conversation, sorted.
    pub chat_ids: Vec<i32>,
    /// The `chat_identifier` of the row that names the conversation.
    pub chat_identifier: String,
    /// The non-empty custom display name of that row, if any.
    pub display_name: Option<String>,
    /// Service names across the merged rows, as shown in exports, sorted.
    pub services: Vec<String>,
    /// Handle IDs (phone numbers or emails) across the merged rows, sorted.
    pub participants: Vec<String>,
    /// Number of messages in the conversation, including Recently Deleted.
    pub message_count: i64,
    /// Date of the most recent message, if the conversation has any messages.
    pub last_message: Option<DateTime<Utc>>,
}

/// Build one summary per conversation, oldest last message first.
///
/// Conversations without messages come first, then conversations ordered by
/// last message date, then by lowest chat row ID.
pub fn build_summaries(
    db: &Connection,
    capabilities: &Capabilities,
    conversations: &Conversations,
) -> Result<Vec<ChatSummary>, TableError> {
    let handles = Handle::ids_by_rowid(Handle::load(db)?);
    let activity = ChatToHandle::get_conversation_activity(
        db,
        capabilities,
        conversations.deduplicated_chats,
    )?;

    let mut members: HashMap<i32, Vec<i32>> = HashMap::new();
    for (chat_id, conversation) in conversations.deduplicated_chats {
        members.entry(*conversation).or_default().push(*chat_id);
    }

    let mut summaries: Vec<ChatSummary> = members
        .into_iter()
        .map(|(conversation, mut chat_ids)| {
            chat_ids.sort_unstable();
            let representative = conversations
                .representatives
                .get(&chat_ids[0])
                .copied()
                .unwrap_or(chat_ids[0]);
            let named = conversations.chats.get(&representative);

            let services: BTreeSet<String> = chat_ids
                .iter()
                .filter_map(|id| conversations.chats.get(id))
                .map(|chat| chat.service().to_string())
                .collect();
            let participants: BTreeSet<String> = chat_ids
                .iter()
                .filter_map(|id| conversations.participants_by_chat.get(id))
                .flatten()
                .filter_map(|handle_id| handles.get(handle_id).cloned())
                .collect();
            let activity = activity.get(&conversation).copied().unwrap_or_default();

            ChatSummary {
                chat_identifier: named
                    .map(|chat| chat.chat_identifier.clone())
                    .unwrap_or_default(),
                display_name: named.and_then(Chat::display_name).map(str::to_string),
                services: services.into_iter().collect(),
                participants: participants.into_iter().collect(),
                message_count: activity.message_count,
                last_message: activity.last_message.and_then(|stamp| to_utc(stamp).ok()),
                chat_ids,
            }
        })
        .collect();

    summaries.sort_by(|a, b| {
        a.last_message
            .cmp(&b.last_message)
            .then(a.chat_ids.cmp(&b.chat_ids))
    });
    Ok(summaries)
}

/// Keep conversations whose last message is before `cutoff`, and
/// conversations with no messages.
pub fn filter_before(summaries: Vec<ChatSummary>, cutoff: &DateTime<Utc>) -> Vec<ChatSummary> {
    summaries
        .into_iter()
        .filter(|summary| match &summary.last_message {
            Some(date) => date < cutoff,
            None => summary.message_count == 0,
        })
        .collect()
}

// MARK: Output
/// Format a date as RFC 3339 in `zone`, or an empty string.
fn format_date<Tz: TimeZone>(date: Option<&DateTime<Utc>>, zone: &Tz) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    date.map(|date| {
        date.with_timezone(zone)
            .to_rfc3339_opts(SecondsFormat::Secs, false)
    })
}

/// Quote a CSV field when it contains a separator, quote, or line break.
fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Encode a JSON string literal, including the surrounding quotes.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Join chat row IDs for a CSV list column.
fn join_ids(ids: &[i32]) -> String {
    ids.iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(LIST_SEPARATOR)
}

/// Write the report as CSV with a header row.
pub fn write_csv<W: Write, Tz: TimeZone>(
    summaries: &[ChatSummary],
    zone: &Tz,
    out: &mut W,
) -> std::io::Result<()>
where
    Tz::Offset: std::fmt::Display,
{
    writeln!(out, "{}", COLUMNS.join(","))?;
    for summary in summaries {
        writeln!(
            out,
            "{},{},{},{},{},{},{}",
            join_ids(&summary.chat_ids),
            csv_field(&summary.chat_identifier),
            csv_field(summary.display_name.as_deref().unwrap_or_default()),
            csv_field(&summary.services.join(LIST_SEPARATOR)),
            csv_field(&summary.participants.join(LIST_SEPARATOR)),
            summary.message_count,
            format_date(summary.last_message.as_ref(), zone).unwrap_or_default(),
        )?;
    }
    Ok(())
}

/// Write the report as a JSON array with one object per line.
pub fn write_json<W: Write, Tz: TimeZone>(
    summaries: &[ChatSummary],
    zone: &Tz,
    out: &mut W,
) -> std::io::Result<()>
where
    Tz::Offset: std::fmt::Display,
{
    let optional = |value: Option<&str>| value.map_or_else(|| "null".to_string(), json_string);
    let strings = |values: &[String]| {
        values
            .iter()
            .map(|value| json_string(value))
            .collect::<Vec<_>>()
            .join(", ")
    };

    writeln!(out, "[")?;
    for (idx, summary) in summaries.iter().enumerate() {
        let separator = if idx + 1 < summaries.len() { "," } else { "" };
        writeln!(
            out,
            "  {{\"{}\": [{}], \"{}\": {}, \"{}\": {}, \"{}\": [{}], \"{}\": [{}], \"{}\": {}, \"{}\": {}}}{separator}",
            COLUMNS[0],
            summary
                .chat_ids
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            COLUMNS[1],
            json_string(&summary.chat_identifier),
            COLUMNS[2],
            optional(summary.display_name.as_deref()),
            COLUMNS[3],
            strings(&summary.services),
            COLUMNS[4],
            strings(&summary.participants),
            COLUMNS[5],
            summary.message_count,
            COLUMNS[6],
            optional(format_date(summary.last_message.as_ref(), zone).as_deref()),
        )?;
    }
    writeln!(out, "]")?;
    Ok(())
}

// MARK: Run
/// Build the report and write it to the selected file or stdout.
pub fn run(config: &Config, report: &ChatReport) -> Result<(), RuntimeError> {
    let conversations = Conversations {
        chats: &config.chatrooms,
        deduplicated_chats: &config.real_chatrooms,
        representatives: &config.chat_representatives,
        participants_by_chat: &config.chatroom_participants,
    };
    let mut summaries = build_summaries(
        config.data_source.db(),
        &config.data_source.capabilities,
        &conversations,
    )?;
    let zone = &config.options.timezone;
    if let Some(cutoff) = &report.last_message_before {
        summaries = filter_before(summaries, cutoff);
    }

    let mut out: BufWriter<Box<dyn Write>> = match &report.path {
        // Never overwrite an existing file
        Some(path) => BufWriter::new(Box::new(File::create_new(path)?)),
        None => BufWriter::new(Box::new(stdout().lock())),
    };

    match report.format {
        ReportFormat::Csv => write_csv(&summaries, zone, &mut out)?,
        ReportFormat::Json => write_json(&summaries, zone, &mut out)?,
    }
    out.flush()?;

    if let Some(path) = &report.path {
        eprintln!(
            "Wrote {} conversations to {}",
            summaries.len(),
            path.display()
        );
    }
    Ok(())
}

// MARK: Tests
#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use imessage_database::{
        chrono::{FixedOffset, TimeZone, Utc},
        rusqlite::Connection,
        tables::{capabilities::Capabilities, chat::Chat, chat_handle::ChatToHandle},
    };

    use super::{
        ChatSummary, Conversations, ReportFormat, build_summaries, csv_field, filter_before,
        json_string, parse_cutoff, write_csv, write_json,
    };
    use crate::app::zone::Zone;

    fn chat_ids(summaries: &[ChatSummary]) -> Vec<Vec<i32>> {
        summaries.iter().map(|s| s.chat_ids.clone()).collect()
    }

    /// Synthetic database. Dates are nanoseconds since 2001-01-01.
    ///
    /// - Chat 1: two people, named, two messages.
    /// - Chats 2 (SMS) and 4 (iMessage): the same person, so the exporter
    ///   writes them as one conversation. Chat 2's only message is old;
    ///   chat 4's is recent.
    /// - Chat 3: its only message is in Recently Deleted.
    /// - Chat 5: no messages.
    fn fake_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, service_name TEXT, display_name TEXT);
             CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT, person_centric_id TEXT);
             CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER);
             CREATE TABLE message (ROWID INTEGER PRIMARY KEY, date INTEGER);
             CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY);
             CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
             CREATE TABLE chat_recoverable_message_join (chat_id INTEGER, message_id INTEGER);
             INSERT INTO chat VALUES
                (1, 'chat100', 'iMessage', 'Book Club, \"Fridays\"'),
                (2, '+15555550100', 'SMS', ''),
                (3, 'steve@example.com', 'iMessage', NULL),
                (4, '+15555550100', 'iMessage', NULL),
                (5, 'quiet@example.com', 'iMessage', NULL);
             INSERT INTO handle VALUES
                (1, '+15555550100', NULL),
                (2, 'steve@example.com', NULL),
                (3, 'quiet@example.com', NULL);
             INSERT INTO chat_handle_join VALUES (1, 2), (1, 1), (2, 1), (3, 2), (4, 1), (5, 3);
             -- 2023-01-01, 2023-06-01, 2023-01-01, 2023-06-01, 2023-02-01 (UTC)
             INSERT INTO message VALUES
                (1, 694224000000000000),
                (2, 707270400000000000),
                (3, 694224000000000000),
                (4, 707270400000000000),
                (5, 696902400000000000);
             INSERT INTO chat_message_join VALUES (1, 1), (1, 2), (2, 3), (4, 4);
             INSERT INTO chat_recoverable_message_join VALUES (3, 5);",
        )
        .unwrap();
        db
    }

    /// Build the report the way the exporter's cache groups conversations.
    fn summaries() -> Vec<ChatSummary> {
        let db = fake_db();
        let chats = Chat::by_rowid(&db).unwrap();
        let participants = ChatToHandle::participants_by_chat(&db).unwrap();
        let deduplicated =
            ChatToHandle::dedupe(&participants, &HashMap::new(), &HashMap::new(), &chats);
        let last_activity = ChatToHandle::get_last_activity(&db).unwrap();
        let representatives =
            ChatToHandle::representatives(&deduplicated, &chats, &last_activity, &participants);
        let conversations = Conversations {
            chats: &chats,
            deduplicated_chats: &deduplicated,
            representatives: &representatives,
            participants_by_chat: &participants,
        };
        build_summaries(&db, &Capabilities::determine(&db).unwrap(), &conversations).unwrap()
    }

    fn utc() -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }

    #[test]
    fn can_parse_report_format_any_case() {
        assert_eq!(ReportFormat::from_cli("csv"), Some(ReportFormat::Csv));
        assert_eq!(ReportFormat::from_cli("JSON"), Some(ReportFormat::Json));
        assert_eq!(ReportFormat::from_cli("txt"), None);
    }

    #[test]
    fn can_build_summaries() {
        let summaries = summaries();

        // No-message conversation first, then oldest last message first
        assert_eq!(
            chat_ids(&summaries),
            vec![vec![5], vec![3], vec![1], vec![2, 4]]
        );

        let book_club = &summaries[2];
        assert_eq!(book_club.chat_identifier, "chat100");
        assert_eq!(
            book_club.display_name.as_deref(),
            Some("Book Club, \"Fridays\"")
        );
        assert_eq!(book_club.services, vec!["iMessage"]);
        assert_eq!(
            book_club.participants,
            vec!["+15555550100", "steve@example.com"]
        );
        assert_eq!(book_club.message_count, 2);
        assert_eq!(
            book_club.last_message,
            Some(Utc.with_ymd_and_hms(2023, 6, 1, 0, 0, 0).unwrap())
        );

        let quiet = &summaries[0];
        assert_eq!(quiet.message_count, 0);
        assert_eq!(quiet.last_message, None);
    }

    #[test]
    fn merged_rows_report_as_one_conversation() {
        let summaries = summaries();
        let merged = &summaries[3];

        // The old SMS row does not appear on its own as a quiet chat
        assert_eq!(merged.chat_ids, vec![2, 4]);
        assert_eq!(merged.services, vec!["SMS", "iMessage"]);
        assert_eq!(merged.participants, vec!["+15555550100"]);
        assert_eq!(merged.display_name, None);
        assert_eq!(merged.message_count, 2);
        assert_eq!(
            merged.last_message,
            Some(Utc.with_ymd_and_hms(2023, 6, 1, 0, 0, 0).unwrap())
        );
    }

    #[test]
    fn recently_deleted_messages_count() {
        let summaries = summaries();
        let deleted_only = &summaries[1];

        assert_eq!(deleted_only.chat_ids, vec![3]);
        assert_eq!(deleted_only.message_count, 1);
        assert_eq!(
            deleted_only.last_message,
            Some(Utc.with_ymd_and_hms(2023, 2, 1, 0, 0, 0).unwrap())
        );
    }

    #[test]
    fn filter_keeps_conversations_before_cutoff_and_without_messages() {
        let cutoff = Utc.with_ymd_and_hms(2023, 3, 1, 0, 0, 0).unwrap();

        assert_eq!(
            chat_ids(&filter_before(summaries(), &cutoff)),
            vec![vec![5], vec![3]]
        );
    }

    #[test]
    fn filter_excludes_conversation_with_message_at_cutoff() {
        let cutoff = Utc.with_ymd_and_hms(2023, 2, 1, 0, 0, 0).unwrap();

        assert_eq!(
            chat_ids(&filter_before(summaries(), &cutoff)),
            vec![vec![5]]
        );
    }

    #[test]
    fn can_parse_cutoff_in_zone() {
        let zone = Zone::Fixed(FixedOffset::west_opt(7 * 3600).unwrap());
        let cutoff = parse_cutoff("2023-03-01", &zone).unwrap();

        assert_eq!(cutoff, Utc.with_ymd_and_hms(2023, 3, 1, 7, 0, 0).unwrap());
    }

    #[test]
    fn cant_parse_invalid_cutoff() {
        assert!(parse_cutoff("2023-13-01", &Zone::Local).is_err());
        assert!(parse_cutoff("March 1", &Zone::Local).is_err());
    }

    #[test]
    fn can_write_csv() {
        let mut out = Vec::new();
        write_csv(&summaries(), &utc(), &mut out).unwrap();

        let expected = "\
chat_ids,chat_identifier,display_name,services,participants,message_count,last_message_date
5,quiet@example.com,,iMessage,quiet@example.com,0,
3,steve@example.com,,iMessage,steve@example.com,1,2023-02-01T00:00:00+00:00
1,chat100,\"Book Club, \"\"Fridays\"\"\",iMessage,+15555550100;steve@example.com,2,2023-06-01T00:00:00+00:00
2;4,+15555550100,,SMS;iMessage,+15555550100,2,2023-06-01T00:00:00+00:00
";
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }

    #[test]
    fn can_write_csv_in_zone() {
        let summaries = summaries();
        let zone = FixedOffset::west_opt(7 * 3600).unwrap();
        let mut out = Vec::new();
        write_csv(&summaries[1..2], &zone, &mut out).unwrap();

        assert!(
            String::from_utf8(out)
                .unwrap()
                .ends_with(",2023-01-31T17:00:00-07:00\n")
        );
    }

    #[test]
    fn can_write_json() {
        let mut out = Vec::new();
        write_json(&summaries(), &utc(), &mut out).unwrap();

        let expected = r#"[
  {"chat_ids": [5], "chat_identifier": "quiet@example.com", "display_name": null, "services": ["iMessage"], "participants": ["quiet@example.com"], "message_count": 0, "last_message_date": null},
  {"chat_ids": [3], "chat_identifier": "steve@example.com", "display_name": null, "services": ["iMessage"], "participants": ["steve@example.com"], "message_count": 1, "last_message_date": "2023-02-01T00:00:00+00:00"},
  {"chat_ids": [1], "chat_identifier": "chat100", "display_name": "Book Club, \"Fridays\"", "services": ["iMessage"], "participants": ["+15555550100", "steve@example.com"], "message_count": 2, "last_message_date": "2023-06-01T00:00:00+00:00"},
  {"chat_ids": [2, 4], "chat_identifier": "+15555550100", "display_name": null, "services": ["SMS", "iMessage"], "participants": ["+15555550100"], "message_count": 2, "last_message_date": "2023-06-01T00:00:00+00:00"}
]
"#;
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }

    #[test]
    fn can_write_empty_json() {
        let mut out = Vec::new();
        write_json(&Vec::<ChatSummary>::new(), &utc(), &mut out).unwrap();

        assert_eq!(String::from_utf8(out).unwrap(), "[\n]\n");
    }

    #[test]
    fn can_escape_fields() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("line\nbreak"), "\"line\nbreak\"");
        assert_eq!(json_string("a\"b\\c\n\u{1}"), r#""a\"b\\c\n\u0001""#);
        assert_eq!(json_string("🦭"), "\"🦭\"");
    }
}
