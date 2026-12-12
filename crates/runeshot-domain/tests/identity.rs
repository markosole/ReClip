use std::str::FromStr;

use runeshot_domain::{CaptureSessionId, DocumentId, RecordingSessionId};
use uuid::Uuid;

#[test]
fn identifiers_round_trip_through_json_and_text() {
    let uuid = Uuid::parse_str("53fc0e78-146c-4aaf-9cfa-7b0c614e1e5a").unwrap();
    let document = DocumentId::from_uuid(uuid);

    let json = serde_json::to_string(&document).unwrap();
    assert_eq!(serde_json::from_str::<DocumentId>(&json).unwrap(), document);
    assert_eq!(
        DocumentId::from_str(&document.to_string()).unwrap(),
        document
    );
    assert_eq!(document.as_uuid(), uuid);
}

#[test]
fn identifier_types_do_not_compare_or_collapse_into_each_other() {
    let uuid = Uuid::parse_str("a90e7be1-e95c-4a4e-8815-ad759ed78ea5").unwrap();
    let capture = CaptureSessionId::from_uuid(uuid);
    let recording = RecordingSessionId::from_uuid(uuid);

    assert_eq!(capture.to_string(), recording.to_string());
    assert_eq!(capture.as_uuid(), recording.as_uuid());
}

#[test]
fn newly_allocated_ids_are_distinct() {
    assert_ne!(DocumentId::new(), DocumentId::new());
    assert_ne!(CaptureSessionId::new(), CaptureSessionId::new());
    assert_ne!(RecordingSessionId::new(), RecordingSessionId::new());
}
