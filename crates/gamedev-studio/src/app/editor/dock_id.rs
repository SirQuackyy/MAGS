//! Stable custom dock identities and bounded persistence for positional fields.
use serde::{
    Deserialize, Deserializer,
    de::{SeqAccess, Visitor},
};
use std::{fmt, marker::PhantomData, sync::LazyLock};

use crate::app::nav;

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct DockId(u8);

impl DockId {
    pub(super) const CAPACITY: usize = nav::ALL.len() - 1;
    pub(super) const LEGACY_COUNT: usize = 4;

    pub(super) const fn at(index: usize) -> Self {
        assert!(index < Self::CAPACITY && index <= u8::MAX as usize);
        Self(index as u8)
    }

    pub(super) const fn index(self) -> usize {
        self.0 as usize
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        let index = key
            .strip_prefix("group")?
            .parse::<usize>()
            .ok()?
            .checked_sub(1)?;
        let id = (index < Self::CAPACITY).then(|| Self::at(index))?;
        (id.names().key == key).then_some(id)
    }

    pub(super) fn names(self) -> &'static Names {
        static NAMES: LazyLock<[Names; DockId::CAPACITY]> = LazyLock::new(|| {
            std::array::from_fn(|i| {
                let n = i + 1;
                Names {
                    key: format!("group{n}"),
                    label: format!("Dock {n}"),
                    window: format!("MAGS · Dock {n}"),
                    transfer: format!("Move tab to Dock {n}"),
                    drop_id: format!("dock-tabs-group-{n}-drop"),
                    #[cfg(debug_assertions)]
                    debug_id: format!("dock-extra-{n}"),
                }
            })
        });
        &NAMES[self.index()]
    }
}

pub(super) struct Names {
    pub key: String,
    pub label: String,
    pub window: String,
    pub transfer: String,
    pub drop_id: String,
    #[cfg(debug_assertions)]
    pub debug_id: String,
}

/// Older builds write all of their slots. Keep that floor and accept only
/// entries addressable by this build, filling the unwritten tail with defaults.
pub(super) fn read_slots<'de, D, T, const N: usize>(
    deserializer: D,
    legacy_len: usize,
) -> Result<[T; N], D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    struct Slots<T, const N: usize>(usize, PhantomData<T>);
    impl<'de, T: Default + Deserialize<'de>, const N: usize> Visitor<'de> for Slots<T, N> {
        type Value = [T; N];

        fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(fmt, "a dock sequence containing {} to {N} entries", self.0)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<[T; N], A::Error> {
            let mut slots = std::array::from_fn(|_| T::default());
            for (index, slot) in slots.iter_mut().enumerate() {
                match seq.next_element()? {
                    Some(value) => *slot = value,
                    None if index < self.0 => {
                        return Err(serde::de::Error::invalid_length(index, &self));
                    }
                    None => return Ok(slots),
                }
            }
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::invalid_length(N + 1, &self));
            }
            Ok(slots)
        }
    }
    deserializer.deserialize_seq(Slots(legacy_len, PhantomData))
}
