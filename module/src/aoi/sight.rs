//! The sorted lists in which a pass and its viewers find a Grant.

use std::ops::Deref;

use super::AoiGrant;

/// The layer and the GUID of what a viewer sees.
pub(crate) type Subject = (u8, u64);

pub(crate) trait Keyed {
    type Key: Copy + Ord;
    fn key(&self) -> Self::Key;
}

/// Items in the order of their keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct List<T>(Vec<T>);

impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Keyed> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut items: Vec<_> = items.into_iter().collect();
        items.sort_unstable_by_key(T::key);
        Self(items)
    }
}

impl<T: Keyed> List<T> {
    pub(crate) fn place(&self, key: T::Key) -> Option<usize> {
        self.0.binary_search_by_key(&key, T::key).ok()
    }

    pub(crate) fn holds(&self, key: T::Key) -> bool {
        self.place(key).is_some()
    }

    /// Puts the item with this key into the list, or takes it out.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set(&mut self, key: T::Key, item: Option<T>) {
        match (self.0.binary_search_by_key(&key, T::key), item) {
            (Ok(at), Some(item)) => self.0[at] = item,
            (Ok(at), None) => drop(self.0.remove(at)),
            (Err(at), Some(item)) => self.0.insert(at, item),
            (Err(_), None) => {}
        }
    }
}

impl Keyed for Held {
    type Key = Subject;
    fn key(&self) -> Subject {
        (self.layer, self.guid)
    }
}

impl Keyed for u64 {
    type Key = u64;
    fn key(&self) -> u64 {
        *self
    }
}

/// A Grant as its viewer holds it. Its size decides what a write in a crowd costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) guid: u64,
    /// Only the rows show it. Five bytes last 22 years at 1,000 new Grants a second, as the sequence skips numbers.
    id: [u8; 5],
    pub(crate) layer: u8,
    pub(crate) chest_active: Option<bool>,
    pub(crate) elevator: bool,
}

const _: () = assert!(size_of::<Held>() == 16);

impl Held {
    pub(crate) fn new(grant: &AoiGrant) -> Self {
        Self {
            guid: grant.entity_guid,
            id: grant.id.to_le_bytes()[..5].try_into().unwrap(),
            layer: grant.layer,
            chest_active: grant.chest_active,
            elevator: grant.elevator,
        }
    }

    pub(crate) fn row(&self, viewer: u64) -> AoiGrant {
        let mut id = [0; 8];
        id[..5].copy_from_slice(&self.id);
        AoiGrant {
            id: u64::from_le_bytes(id),
            viewer_guid: viewer,
            layer: self.layer,
            entity_guid: self.guid,
            chest_active: self.chest_active,
            elevator: self.elevator,
        }
    }
}
