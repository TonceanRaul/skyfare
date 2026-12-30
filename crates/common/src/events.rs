//! Domain events. Written to each shard's `outbox` table in the same transaction as the state
//! change, then relayed to NATS JetStream (transactional outbox: no lost or phantom events).
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const STREAM: &str = "BOOKING_EVENTS";
pub const SUBJECT_PREFIX: &str = "booking.events";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Seat count of a flight cabin changed (hold, release, cancel). `version` only grows, so
    /// consumers can ignore events that arrive out of order.
    InventoryChanged { flight_id: i64, cabin: String, available: i32, version: i64 },
    BookingConfirmed {
        booking_id: i64,
        user_id: i64,
        flight_id: i64,
        cabin: String,
        seats: i32,
        total_cents: i64,
        created_at: DateTime<Utc>,
    },
    /// The worker refunds `payment_id` when it sees this.
    BookingCancelled {
        booking_id: i64,
        user_id: i64,
        flight_id: i64,
        cabin: String,
        seats: i32,
        payment_id: Option<String>,
    },
}

impl Event {
    pub fn kind(&self) -> &'static str {
        match self {
            Event::InventoryChanged { .. } => "inventory_changed",
            Event::BookingConfirmed { .. } => "booking_confirmed",
            Event::BookingCancelled { .. } => "booking_cancelled",
        }
    }

    pub fn subject(&self) -> String {
        format!("{SUBJECT_PREFIX}.{}", self.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape() {
        let e = Event::InventoryChanged { flight_id: 7, cabin: "economy".into(), available: 3, version: 9 };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"type\":\"inventory_changed\""));
        assert_eq!(serde_json::from_str::<Event>(&s).unwrap(), e);
        assert_eq!(e.subject(), "booking.events.inventory_changed");
    }
}
