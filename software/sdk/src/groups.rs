//! Sensor groups: named sets of sensors an app edits together. The master
//! stores them so they follow the pad between computers. A group holds no
//! thresholds; those stay per sensor, in the config.

/// How many groups a master stores.
pub const MAX_GROUPS: usize = 10;
/// Longest group name, in UTF-8 bytes.
pub const GROUP_NAME_LEN: usize = 20;

pub(crate) const GROUPS_VERSION: u8 = 1;
const MASK_LEN: usize = 5;
const ENTRY_LEN: usize = MASK_LEN + GROUP_NAME_LEN;
/// Count u8, then `MAX_GROUPS` entries of (mask, zero-padded name).
pub(crate) const GROUPS_LEN: usize = 1 + MAX_GROUPS * ENTRY_LEN;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SensorGroup {
    pub name: String,
    /// Bit `panel * 4 + channel`, 36 bits.
    pub sensors: u64,
}

/// None if there are too many groups or a name is too long.
pub(crate) fn to_bytes(groups: &[SensorGroup]) -> Option<[u8; GROUPS_LEN]> {
    if groups.len() > MAX_GROUPS || groups.iter().any(|g| g.name.len() > GROUP_NAME_LEN) {
        return None;
    }
    let mut b = [0; GROUPS_LEN];
    b[0] = groups.len() as u8;
    for (g, e) in groups.iter().zip(b[1..].as_chunks_mut::<ENTRY_LEN>().0) {
        e[..MASK_LEN].copy_from_slice(&g.sensors.to_le_bytes()[..MASK_LEN]);
        e[MASK_LEN..MASK_LEN + g.name.len()].copy_from_slice(g.name.as_bytes());
    }
    Some(b)
}

pub(crate) fn from_bytes(b: &[u8]) -> Option<Vec<SensorGroup>> {
    if b.len() < GROUPS_LEN || b[0] as usize > MAX_GROUPS {
        return None;
    }
    let entries = b[1..].as_chunks::<ENTRY_LEN>().0;
    Some(
        entries
            .iter()
            .take(b[0] as usize)
            .map(|e| {
                let mut mask = [0; 8];
                mask[..MASK_LEN].copy_from_slice(&e[..MASK_LEN]);
                let name = &e[MASK_LEN..];
                let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                SensorGroup {
                    name: String::from_utf8_lossy(&name[..end]).into_owned(),
                    sensors: u64::from_le_bytes(mask),
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_limits() {
        let g = vec![SensorGroup {
            name: "abcdefghij0123456789".into(),
            sensors: 1 << 35 | 1,
        }];
        assert_eq!(from_bytes(&to_bytes(&g).unwrap()).unwrap(), g);
        assert_eq!(from_bytes(&[0; GROUPS_LEN]).unwrap(), []);
        assert!(to_bytes(&vec![g[0].clone(); MAX_GROUPS + 1]).is_none());
        let long = SensorGroup {
            name: "x".repeat(GROUP_NAME_LEN + 1),
            sensors: 1,
        };
        assert!(to_bytes(&[long]).is_none());
    }
}
