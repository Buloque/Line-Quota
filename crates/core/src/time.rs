//! A hora atual, num lugar só.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Tempo desde 1970; zero se o relógio do sistema estiver antes disso (nunca entra em pânico).
fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Segundos desde 1970.
pub fn now_secs() -> i64 {
    i64::try_from(since_epoch().as_secs()).unwrap_or(i64::MAX)
}

/// Milissegundos desde 1970.
pub fn now_ms() -> i64 {
    i64::try_from(since_epoch().as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_and_millis_agree() {
        let (s, ms) = (now_secs(), now_ms());
        assert!(s > 1_700_000_000);
        assert!((ms / 1000 - s).abs() <= 1);
    }
}
