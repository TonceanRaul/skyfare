//! Application-level sharding with virtual shards.
//!
//! Keys (flight_id for inventory/bookings, user_id for the per-user index) hash to one of
//! [`VSHARDS`] virtual shards; a [`ShardMap`] assigns virtual shards to physical databases.
//! With 256 virtual shards you can grow from 2 to 4 to 8 ... physical databases by moving whole
//! virtual shards (copy the rows whose `vshard` column matches, then flip the map) instead of
//! rehashing every row, which is what plain `hash % N` would force.
use sqlx::PgPool;

pub const VSHARDS: u32 = 256;

/// SplitMix64 finalizer: a fast, well-distributed, *stable* hash for integer keys.
/// (Never use std's `DefaultHasher` for sharding: it isn't guaranteed stable across releases.)
pub fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub fn vshard_for(key: i64) -> u32 {
    (mix64(key as u64) % VSHARDS as u64) as u32
}

#[derive(Debug, Clone)]
pub struct ShardMap {
    map: Vec<usize>,
    physical: usize,
}

impl ShardMap {
    /// Contiguous ranges: with 2 databases vshards 0-127 -> 0 and 128-255 -> 1. Going to 4
    /// splits each range in half, so only half of each database's data has to move.
    pub fn contiguous(physical: usize) -> Self {
        assert!(physical > 0 && physical <= VSHARDS as usize);
        let map = (0..VSHARDS as usize).map(|v| v * physical / VSHARDS as usize).collect();
        Self { map, physical }
    }

    /// Parse an explicit map like `0-127=0,128-255=1` (used while migrating a vshard).
    pub fn parse(spec: &str, physical: usize) -> anyhow::Result<Self> {
        let mut map = vec![usize::MAX; VSHARDS as usize];
        for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (range, target) = part.split_once('=').ok_or_else(|| anyhow::anyhow!("bad shard map entry {part}"))?;
            let target: usize = target.parse()?;
            anyhow::ensure!(target < physical, "shard map points to database {target}, only {physical} configured");
            let (a, b) = match range.split_once('-') {
                Some((a, b)) => (a.parse::<usize>()?, b.parse::<usize>()?),
                None => (range.parse()?, range.parse()?),
            };
            anyhow::ensure!(a <= b && b < VSHARDS as usize, "bad vshard range {range}");
            map[a..=b].iter_mut().for_each(|m| *m = target);
        }
        anyhow::ensure!(map.iter().all(|&m| m != usize::MAX), "shard map must cover all {VSHARDS} vshards");
        Ok(Self { map, physical })
    }

    pub fn physical_for_vshard(&self, vshard: u32) -> usize {
        self.map[vshard as usize]
    }

    pub fn physical_count(&self) -> usize {
        self.physical
    }

    /// The vshards that live on one physical database.
    pub fn vshards_on(&self, physical: usize) -> Vec<u32> {
        (0..VSHARDS).filter(|&v| self.map[v as usize] == physical).collect()
    }
}

/// Connection pools for every physical shard plus the map that routes keys to them.
#[derive(Clone)]
pub struct Shards {
    pub pools: Vec<PgPool>,
    pub map: ShardMap,
}

impl Shards {
    pub fn new(pools: Vec<PgPool>, map: ShardMap) -> Self {
        assert_eq!(pools.len(), map.physical_count());
        Self { pools, map }
    }

    /// Route by a sharding key (flight_id, user_id). Returns (vshard, physical index, pool).
    pub fn for_key(&self, key: i64) -> (u32, usize, &PgPool) {
        self.for_vshard(vshard_for(key))
    }

    /// Route by an ID that carries its vshard (booking_id, hold_id).
    pub fn for_id(&self, id: i64) -> (u32, usize, &PgPool) {
        self.for_vshard(crate::ids::vshard_of(id))
    }

    pub fn for_vshard(&self, vshard: u32) -> (u32, usize, &PgPool) {
        let p = self.map.physical_for_vshard(vshard);
        (vshard, p, &self.pools[p])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_is_even() {
        let mut counts = vec![0u32; VSHARDS as usize];
        for k in 0..256_000i64 {
            counts[vshard_for(k) as usize] += 1;
        }
        let (min, max) = (counts.iter().min().unwrap(), counts.iter().max().unwrap());
        // ~1000 keys per vshard; sequential keys must not cluster
        assert!(*min > 850 && *max < 1150, "min {min} max {max}");
    }

    #[test]
    fn contiguous_map_splits_cleanly() {
        let two = ShardMap::contiguous(2);
        let four = ShardMap::contiguous(4);
        assert_eq!(two.vshards_on(0).len(), 128);
        // going 2 -> 4, every vshard either stays or moves to the new database "next to" it
        for v in 0..VSHARDS {
            assert_eq!(four.physical_for_vshard(v) / 2, two.physical_for_vshard(v));
        }
    }

    #[test]
    fn parse_map() {
        let m = ShardMap::parse("0-99=0, 100-255=1", 2).unwrap();
        assert_eq!(m.physical_for_vshard(99), 0);
        assert_eq!(m.physical_for_vshard(100), 1);
        assert!(ShardMap::parse("0-99=0", 2).is_err());
        assert!(ShardMap::parse("0-255=2", 2).is_err());
    }
}
