//! 64-bit IDs that carry their virtual shard in the low 8 bits:
//!
//! ```text
//!   id = (sequence << 8) | vshard        sequence: per physical shard, disjoint ranges
//! ```
//!
//! `GET /bookings/{id}` routes straight to the right database from the ID alone, no lookup
//! table. The sequence lives in each physical shard (`global_id_seq`) and starts at
//! `(shard_index + 1) * 2^40`, so IDs stay unique even after a virtual shard moves to another
//! physical database during resharding. The ID is built inside the INSERT itself
//! (`(nextval('global_id_seq') << 8) | $vshard`), so it costs no extra round trip.

pub const VSHARD_BITS: u32 = 8;
pub const VSHARD_MASK: i64 = (1 << VSHARD_BITS) - 1;

/// The virtual shard encoded in an ID.
pub fn vshard_of(id: i64) -> u32 {
    (id & VSHARD_MASK) as u32
}

/// Build an ID from a sequence value and a virtual shard (used by tests and the seeder).
pub fn compose(seq: i64, vshard: u32) -> i64 {
    (seq << VSHARD_BITS) | vshard as i64
}

/// First value of `global_id_seq` on a physical shard.
pub fn sequence_start(physical_index: usize) -> i64 {
    (physical_index as i64 + 1) << 40
}

/// SQL expression that produces a new ID for vshard `$n` inside an INSERT.
pub fn sql_next_id(param: usize) -> String {
    format!("((nextval('global_id_seq') << {VSHARD_BITS}) | ${param})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for v in [0, 1, 37, 255] {
            let id = compose(sequence_start(3) + 12345, v);
            assert_eq!(vshard_of(id), v);
            assert!(id > 0);
        }
    }

    #[test]
    fn ranges_are_disjoint() {
        // 2^40 values per physical shard before ranges could touch
        assert!(sequence_start(1) - sequence_start(0) == 1 << 40);
        assert!(compose(sequence_start(1000), 255) < i64::MAX);
    }
}
