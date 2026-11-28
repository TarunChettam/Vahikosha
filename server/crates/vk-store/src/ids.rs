/// A new record ID: UUIDv7, which sorts by creation time and can be made on any device offline.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}
