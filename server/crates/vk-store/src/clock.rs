/// Current time as Unix milliseconds, UTC. All stored times use this form.
pub fn now_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}
