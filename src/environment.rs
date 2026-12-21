use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::{fmt, slice};

use crate::error::{InvalidKeyReason, check_value};
use crate::path::check_entry;
use crate::{EnvError, Platform, Result, append_path_platform, prepend_path_platform};

const LINEAR_LIMIT: usize = 32;
const DEMOTE_LIMIT: usize = 16;
const EMPTY_POS: usize = usize::MAX;
const TOMBSTONE_HASH: u64 = u64::MAX;

/// A platform-aware, insertion-ordered text environment.
///
/// Updating a key keeps its original spelling and position. Removal preserves
/// the order of surviving entries. Windows keys compare without ASCII case.
/// Equality compares the platform and the ordered pairs byte-for-byte,
/// including key spelling even on Windows. The lookup index does not affect equality.
#[derive(Clone)]
pub struct Environment {
    platform: Platform,
    entries: Vec<(String, String)>,
    index: Option<Box<Index>>,
}

/// A safe open-addressed hash index from normalized keys to entry positions.
///
/// Only hashes and `usize` positions into [`Environment::entries`] are stored,
/// so no key string is duplicated on the heap. Keys are hashed with `std`'s
/// randomly keyed `SipHash` (`RandomState`), so slot placement is unpredictable
/// to an attacker crafting colliding keys (a deterministic hash such as
/// FNV-1a would allow HashDoS-style probe clustering). `state` lives on the
/// index itself: cloning an [`Environment`] clones the `RandomState`, so a
/// cloned index keeps identical slot hashes without rehashing, and the boxed
/// index keeps [`Environment`] itself compact. Linear probing with
/// tombstones is used for deletions.
#[derive(Clone)]
struct Index {
    state: RandomState,
    slots: Box<[Slot]>,
    occupied: usize,
    tombstones: usize,
}

#[derive(Clone, Copy)]
struct Slot {
    hash: u64,
    pos: usize,
}

impl Slot {
    const EMPTY: Self = Self {
        hash: 0,
        pos: EMPTY_POS,
    };
    const fn is_empty(self) -> bool {
        self.pos == EMPTY_POS && self.hash != TOMBSTONE_HASH
    }
    const fn is_tombstone(self) -> bool {
        self.pos == EMPTY_POS && self.hash == TOMBSTONE_HASH
    }
    const fn is_occupied(self) -> bool {
        self.pos != EMPTY_POS
    }
}

impl Index {
    /// Smallest power-of-two capacity holding `count` entries at load <= 1/2.
    ///
    /// Saturates and uses `checked_next_power_of_two` so counts near
    /// `usize::MAX` cannot overflow into a non-power-of-two capacity: an
    /// overflowing request saturates to
    /// the largest representable power of two (allocation of that size will
    /// fail in practice, but the power-of-two invariant `mask` relies on is
    /// preserved).
    fn capacity_for(count: usize) -> usize {
        let needed = count.saturating_mul(2).max(64);
        needed
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX / 2 + 1)
    }

    fn doubled_capacity(current: usize) -> usize {
        // `current` is a power of two; doubling keeps it one unless it
        // overflows, in which case keep `current` (a same-capacity rehash
        // clearing tombstones is the only possible progress).
        current.checked_mul(2).unwrap_or(current)
    }

    fn with_capacity_for(count: usize) -> Self {
        Self {
            state: RandomState::new(),
            slots: vec![Slot::EMPTY; Self::capacity_for(count)].into_boxed_slice(),
            occupied: 0,
            tombstones: 0,
        }
    }

    fn hash_key(&self, platform: Platform, key: &str) -> u64 {
        let mut hasher = self.state.build_hasher();
        // `index_key` is zero-allocation on Unix and on lowercase Windows
        // keys, and lowercases on Windows otherwise, matching `text_eq`.
        hasher.write(platform.index_key(key).as_bytes());
        let hash = hasher.finish();
        if hash == TOMBSTONE_HASH {
            TOMBSTONE_HASH - 1
        } else {
            hash
        }
    }

    fn mask(&self) -> usize {
        self.slots.len() - 1
    }

    fn start(&self, hash: u64) -> usize {
        let mask = u64::try_from(self.mask()).unwrap_or(u64::MAX);
        usize::try_from(hash & mask).unwrap_or(0)
    }

    fn get(&self, platform: Platform, entries: &[(String, String)], key: &str) -> Option<usize> {
        self.get_hashed(platform, entries, key, self.hash_key(platform, key))
    }

    fn get_hashed(
        &self,
        platform: Platform,
        entries: &[(String, String)],
        key: &str,
        hash: u64,
    ) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        let mut slot_index = self.start(hash);
        loop {
            let slot = self.slots[slot_index];
            if slot.is_empty() {
                return None;
            }
            if slot.is_occupied()
                && slot.hash == hash
                && entries
                    .get(slot.pos)
                    .is_some_and(|(stored, _)| platform.text_eq(stored, key))
            {
                return Some(slot.pos);
            }
            slot_index = (slot_index + 1) & self.mask();
        }
    }

    fn insert_hashed(
        &mut self,
        platform: Platform,
        entries: &[(String, String)],
        key: &str,
        hash: u64,
        pos: usize,
    ) {
        // Saturating arithmetic: near `usize::MAX` capacities the plain
        // products could overflow. Rehash when the used load warrants it,
        // but only double capacity when live entries actually do: under
        // insert/remove churn the table fills with tombstones, and doubling
        // on that signal alone would grow capacity without bound. A
        // same-capacity rehash clears the tombstones instead.
        let used = self
            .occupied
            .saturating_add(self.tombstones)
            .saturating_add(1);
        if used.saturating_mul(10) > self.slots.len().saturating_mul(7) {
            let new_capacity = if self.occupied.saturating_mul(2) >= self.slots.len() {
                Self::doubled_capacity(self.slots.len())
            } else {
                self.slots.len()
            };
            self.rehash(new_capacity);
        }
        let mut slot_index = self.start(hash);
        let mut first_tombstone: Option<usize> = None;
        loop {
            let slot = self.slots[slot_index];
            if slot.is_tombstone() {
                first_tombstone.get_or_insert(slot_index);
            } else if slot.is_empty() {
                let target = first_tombstone.unwrap_or(slot_index);
                if self.slots[target].is_tombstone() {
                    self.tombstones -= 1;
                }
                self.slots[target] = Slot { hash, pos };
                self.occupied += 1;
                return;
            } else if slot.hash == hash
                && entries
                    .get(slot.pos)
                    .is_some_and(|(stored, _)| platform.text_eq(stored, key))
            {
                self.slots[slot_index].pos = pos;
                return;
            }
            slot_index = (slot_index + 1) & self.mask();
        }
    }

    /// Rebuilds the table at `new_capacity` (which may equal the current
    /// capacity, clearing tombstones), preserving this index's `RandomState`
    /// so stored slot hashes stay valid.
    fn rehash(&mut self, new_capacity: usize) {
        let mut fresh = Index {
            state: self.state.clone(),
            slots: vec![Slot::EMPTY; new_capacity].into_boxed_slice(),
            occupied: 0,
            tombstones: 0,
        };
        for slot in &self.slots {
            if slot.is_occupied() {
                fresh.place(*slot);
            }
        }
        *self = fresh;
    }

    fn place(&mut self, slot: Slot) {
        let mut slot_index = self.start(slot.hash);
        while !self.slots[slot_index].is_empty() && !self.slots[slot_index].is_tombstone() {
            slot_index = (slot_index + 1) & self.mask();
        }
        if self.slots[slot_index].is_tombstone() {
            self.tombstones -= 1;
        }
        self.slots[slot_index] = slot;
        self.occupied += 1;
    }

    fn remove_hashed(&mut self, hash: u64, pos: usize) -> bool {
        if self.slots.is_empty() {
            return false;
        }
        let mut slot_index = self.start(hash);
        loop {
            let slot = &mut self.slots[slot_index];
            if slot.is_empty() {
                return false;
            }
            if slot.is_occupied() && slot.hash == hash && slot.pos == pos {
                *slot = Slot {
                    hash: TOMBSTONE_HASH,
                    pos: EMPTY_POS,
                };
                self.occupied -= 1;
                self.tombstones += 1;
                return true;
            }
            slot_index = (slot_index + 1) & self.mask();
        }
    }

    fn decrement_positions_after(&mut self, removed: usize) {
        for slot in &mut self.slots {
            if slot.is_occupied() && slot.pos > removed {
                slot.pos -= 1;
            }
        }
    }

    fn rebuild_for(&mut self, platform: Platform, entries: &[(String, String)], count: usize) {
        let mut fresh = Self::with_capacity_for(count);
        fresh.state = self.state.clone();
        for (pos, (key, _)) in entries.iter().enumerate() {
            let hash = fresh.hash_key(platform, key);
            fresh.insert_hashed(platform, entries, key, hash, pos);
        }
        *self = fresh;
    }
}

impl Environment {
    /// Creates an empty environment with explicit platform rules.
    #[must_use]
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            entries: Vec::new(),
            index: None,
        }
    }

    /// Creates an empty environment with room for at least `capacity` bindings.
    /// When `capacity` exceeds the linear-scan limit, the hash index is
    /// pre-allocated.
    #[must_use]
    pub fn with_capacity(platform: Platform, capacity: usize) -> Self {
        Self {
            platform,
            entries: Vec::with_capacity(capacity),
            index: (capacity > LINEAR_LIMIT).then(|| Box::new(Index::with_capacity_for(capacity))),
        }
    }

    /// Returns the rules used for keys and PATH values.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Returns a value, preserving the distinction between missing and empty.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.binding(key).map(|(_, value)| value)
    }

    /// Returns the stored key spelling and its value, if present.
    #[must_use]
    pub fn get_key_value(&self, key: &str) -> Option<(&str, &str)> {
        self.binding(key)
    }

    /// Reports whether `key` exists, including an empty value.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    /// Inserts or replaces a binding and returns the previous value, if any.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey)
    /// for an empty key or a key containing `=` or NUL, and
    /// [`EnvErrorKind::NulValue`](crate::EnvErrorKind::NulValue) for a value
    /// containing NUL.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Option<String>> {
        let key = key.into();
        if !valid_key(&key) {
            let reason = InvalidKeyReason::of(&key);
            return Err(EnvError::invalid_key(key, reason));
        }
        let value = value.into();
        check_value(&value)?;
        Ok(self.insert_valid(key, value))
    }

    pub(crate) fn insert_valid(&mut self, key: String, value: String) -> Option<String> {
        // Hash once when an index exists and reuse it for the lookup and the
        // insertion; with no index there is nothing to hash.
        let hash = self.index_hash(&key);
        if let Some(position) = self.lookup_position(&key, hash) {
            return Some(std::mem::replace(&mut self.entries[position].1, value));
        }
        self.push_new(key, value, hash);
        None
    }

    /// Inserts or replaces by borrowed key. If the key already exists its
    /// stored spelling is kept and `key` is not cloned; a new key is copied
    /// once into the entries.
    pub(crate) fn insert_borrowed(&mut self, key: &str, value: String) -> Option<String> {
        let hash = self.index_hash(key);
        if let Some(position) = self.lookup_position(key, hash) {
            return Some(std::mem::replace(&mut self.entries[position].1, value));
        }
        self.push_new(key.to_owned(), value, hash);
        None
    }

    /// Hash of `key` under the current index, or `None` when there is no
    /// index (linear scan) to avoid hashing for nothing.
    fn index_hash(&self, key: &str) -> Option<u64> {
        self.index
            .as_ref()
            .map(|index| index.hash_key(self.platform, key))
    }

    fn lookup_position(&self, key: &str, hash: Option<u64>) -> Option<usize> {
        match (&self.index, hash) {
            (Some(index), Some(hash)) => index.get_hashed(self.platform, &self.entries, key, hash),
            _ => self
                .entries
                .iter()
                .position(|(stored, _)| self.platform.text_eq(stored, key)),
        }
    }

    /// Appends a binding known to be absent, indexing it with `hash` (the
    /// hash already computed for the absence lookup, if any).
    fn push_new(&mut self, key: String, value: String, hash: Option<u64>) {
        let position = self.entries.len();
        if let (Some(index), Some(hash)) = (&mut self.index, hash) {
            index.insert_hashed(self.platform, &self.entries, &key, hash, position);
        }
        self.entries.push((key, value));
        if self.index.is_none() && self.entries.len() > LINEAR_LIMIT {
            self.build_index();
        }
    }

    fn build_index(&mut self) {
        self.build_index_for(self.entries.len());
    }

    fn build_index_for(&mut self, count: usize) {
        let mut index = Index::with_capacity_for(count);
        for (position, (key, _)) in self.entries.iter().enumerate() {
            let hash = index.hash_key(self.platform, key);
            index.insert_hashed(self.platform, &self.entries, key, hash, position);
        }
        self.index = Some(Box::new(index));
    }

    /// Removes a binding and returns its value. Other bindings retain their order.
    pub fn remove(&mut self, key: &str) -> Option<String> {
        // Compute the normalized hash only when an index exists, and reuse
        // it for lookup and index deletion.
        let hash = self.index_hash(key);
        let position = self.lookup_position(key, hash)?;
        let (_stored, value) = self.entries.remove(position);
        if self.entries.len() <= DEMOTE_LIMIT {
            self.index = None;
        } else if let (Some(index), Some(hash)) = (&mut self.index, hash) {
            index.remove_hashed(hash, position);
            index.decrement_positions_after(position);
        }
        Some(value)
    }

    /// Removes every PATH field matching `entry` under this platform's
    /// comparison. Returns `true` if any field was removed. If the last
    /// field is removed the PATH binding remains present with an empty value.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::NulValue`](crate::EnvErrorKind::NulValue) for
    /// NUL and [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// for an empty entry or one containing the target separator.
    pub fn remove_path(&mut self, entry: &str) -> Result<bool> {
        crate::path::check_entry(entry, Some(self.platform))?;
        let Some(existing) = self.path().map(ToOwned::to_owned) else {
            return Ok(false);
        };
        let updated = self.platform.remove_path(&existing, entry);
        if updated == existing {
            return Ok(false);
        }
        self.insert_borrowed(self.platform.path_key(), updated);
        Ok(true)
    }

    /// Returns the number of bindings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Reports whether there are no bindings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes all bindings, retaining allocated capacity.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.index = None;
    }

    /// Reserves room for at least `additional` more bindings. If the
    /// resulting size would exceed the linear-scan limit, the hash index is
    /// built now.
    pub fn reserve(&mut self, additional: usize) {
        let total = self.entries.len().saturating_add(additional);
        self.entries.reserve(additional);
        if total > LINEAR_LIMIT {
            if self.index.is_none() {
                // Size the new index for the reserved total, not just the
                // current length, so reserving does not immediately rehash.
                self.build_index_for(total);
            } else {
                let needed = Index::capacity_for(total);
                if let Some(index) = &mut self.index
                    && index.slots.len() < needed
                {
                    index.rehash(needed);
                }
            }
        }
    }

    /// Shrinks entry and index allocations to fit the current contents.
    pub fn shrink_to_fit(&mut self) {
        self.entries.shrink_to_fit();
        if self.entries.is_empty() {
            self.index = None;
        } else if let Some(index) = &mut self.index {
            index.rebuild_for(self.platform, &self.entries, self.entries.len());
        }
    }

    /// Builds an environment from an iterator under explicit platform rules.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::insert`]; entries before the failing one
    /// are discarded with the partially built environment.
    pub fn from_iter_platform<K, V>(
        platform: Platform,
        iter: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self>
    where
        K: Into<String>,
        V: Into<String>,
    {
        let iter = iter.into_iter();
        let (lower, upper) = iter.size_hint();
        let mut env = Self::with_capacity(platform, upper.unwrap_or(lower));
        env.try_extend(iter)?;
        Ok(env)
    }

    /// Inserts every pair from `iter`, stopping at the first error. Pairs
    /// inserted before the error remain.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::insert`].
    pub fn try_extend<K, V>(&mut self, iter: impl IntoIterator<Item = (K, V)>) -> Result<()>
    where
        K: Into<String>,
        V: Into<String>,
    {
        for (key, value) in iter {
            self.insert(key, value)?;
        }
        Ok(())
    }

    /// Borrows the pairs in insertion order.
    #[must_use]
    pub fn iter(&self) -> EnvironmentIter<'_> {
        EnvironmentIter(self.entries.iter())
    }

    /// Borrows the original key spellings in insertion order.
    pub fn keys(
        &self,
    ) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator + Clone + std::iter::FusedIterator + '_
    {
        self.iter().map(|(key, _)| key)
    }

    /// Returns this platform's PATH value, if present.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        self.get(self.platform.path_key())
    }

    /// Splits PATH on the target separator. Missing and entirely empty PATH yield no entries.
    pub fn split_path(
        &self,
    ) -> impl DoubleEndedIterator<Item = &str> + Clone + fmt::Debug + std::iter::FusedIterator + '_
    {
        self.path()
            .filter(|value| !value.is_empty())
            .into_iter()
            .flat_map(|value| self.platform.split_path(value))
    }

    /// Tests for a nonempty entry in the target PATH.
    #[must_use]
    pub fn has_path(&self, entry: &str) -> bool {
        self.path()
            .is_some_and(|value| self.platform.has_path(value, entry))
    }

    /// Prepends one PATH entry. Returns `false` if it already matches the first entry.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::NulValue`](crate::EnvErrorKind::NulValue) for
    /// NUL and [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// for an empty entry or one containing the target separator.
    pub fn prepend_path(&mut self, entry: &str) -> Result<bool> {
        self.edit_path(entry, true)
    }

    /// Appends one PATH entry. Returns `false` if it already matches the last entry.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::prepend_path`].
    pub fn append_path(&mut self, entry: &str) -> Result<bool> {
        self.edit_path(entry, false)
    }

    fn edit_path(&mut self, entry: &str, prepend: bool) -> Result<bool> {
        let platform = self.platform;
        check_entry(entry, Some(platform))?;
        // Single PATH lookup: compute the edge test and the composed value
        // from one borrowed slice, then mutate through insert_borrowed.
        let prior = self.path();
        let edge_matches = prior.is_some_and(|value| {
            if value.is_empty() {
                false
            } else if prepend {
                platform
                    .split_path(value)
                    .next()
                    .is_some_and(|edge| platform.text_eq(edge, entry))
            } else {
                platform
                    .split_path(value)
                    .next_back()
                    .is_some_and(|edge| platform.text_eq(edge, entry))
            }
        });
        if edge_matches {
            return Ok(false);
        }
        let value = if prepend {
            prepend_path_platform(prior, [entry], platform)
        } else {
            append_path_platform(prior, [entry], platform)
        };
        self.insert_borrowed(platform.path_key(), value);
        Ok(true)
    }

    fn position(&self, key: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            index.get(self.platform, &self.entries, key)
        } else {
            self.entries
                .iter()
                .position(|(stored, _)| self.platform.text_eq(stored, key))
        }
    }

    pub(crate) fn binding(&self, key: &str) -> Option<(&str, &str)> {
        let (key, value) = &self.entries[self.position(key)?];
        Some((key, value))
    }
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0'])
}

impl PartialEq for Environment {
    fn eq(&self, other: &Self) -> bool {
        self.platform == other.platform && self.entries == other.entries
    }
}

impl Eq for Environment {}

impl Hash for Environment {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.platform.hash(state);
        self.entries.hash(state);
    }
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("platform", &self.platform)
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

/// A borrowed iterator over an [`Environment`]'s ordered bindings.
#[derive(Clone)]
pub struct EnvironmentIter<'a>(slice::Iter<'a, (String, String)>);

impl fmt::Debug for EnvironmentIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvironmentIter")
            .field("remaining", &self.len())
            .finish()
    }
}

impl<'a> Iterator for EnvironmentIter<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for EnvironmentIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0
            .next_back()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

impl ExactSizeIterator for EnvironmentIter<'_> {}
impl std::iter::FusedIterator for EnvironmentIter<'_> {}

impl<'a> IntoIterator for &'a Environment {
    type Item = (&'a str, &'a str);
    type IntoIter = EnvironmentIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for Environment {
    type Item = (String, String);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_stays_compact() {
        assert!(
            std::mem::size_of::<Environment>() <= 40,
            "{}",
            std::mem::size_of::<Environment>()
        );
    }

    // Unit test for the internal promotion threshold and index synchronization,
    // which cannot be observed through the public collection API.
    #[test]
    fn index_tracks_order_across_promotion_and_demotion() {
        let mut env = Environment::new(Platform::Windows);
        for i in 0..LINEAR_LIMIT {
            env.insert(format!("Key{i}"), i.to_string()).unwrap();
        }
        assert!(env.index.is_none());
        env.insert("After", "first value").unwrap();
        env.insert("Later", "later value").unwrap();
        assert!(env.index.is_some());
        assert_eq!(
            env.insert("AFTER", "updated").unwrap().as_deref(),
            Some("first value")
        );
        assert_eq!(env.get("aFtEr"), Some("updated"));
        assert_eq!(env.remove("KEY1").as_deref(), Some("1"));
        assert!(env.index.is_some());
        assert_eq!(env.get("LATER"), Some("later value"));
        // Grow well past the limit, then demote only at <= 16 (hysteresis).
        for i in 0..40 {
            env.insert(format!("Extra{i}"), "x").unwrap();
        }
        let full = env.len();
        for _ in 0..(full - (DEMOTE_LIMIT + 1)) {
            let key = env.iter().next().unwrap().0.to_owned();
            env.remove(&key);
        }
        assert_eq!(env.len(), DEMOTE_LIMIT + 1);
        assert!(env.index.is_some());
        let key = env.iter().next().unwrap().0.to_owned();
        env.remove(&key);
        assert_eq!(env.len(), DEMOTE_LIMIT);
        assert!(env.index.is_none());
        env.insert("AFTER", "reinserted").unwrap();
        assert_eq!(env.iter().next_back(), Some(("AFTER", "reinserted")));
        // with_capacity beyond the linear limit pre-allocates the index.
        let pre = Environment::with_capacity(Platform::Unix, LINEAR_LIMIT + 1);
        assert!(pre.index.is_some());
    }

    // Regression: insert/remove churn fills the table with tombstones; the
    // rehash must clear them at the same capacity instead of doubling on
    // tombstone load alone, which grew capacity without bound.
    #[test]
    fn index_capacity_stays_bounded_under_tombstone_churn() {
        let mut env = Environment::with_capacity(Platform::Unix, LINEAR_LIMIT + 1);
        for i in 0..33 {
            env.insert(format!("Key{i}"), "value").unwrap();
        }
        let initial = env.index.as_ref().unwrap().slots.len();
        for _ in 0..500 {
            env.insert("Churn", "value").unwrap();
            assert_eq!(env.get("Churn"), Some("value"));
            assert_eq!(env.remove("Churn").as_deref(), Some("value"));
            assert_eq!(env.get("Churn"), None);
        }
        assert_eq!(env.len(), 33);
        let capacity = env.index.as_ref().unwrap().slots.len();
        assert!(
            capacity <= initial,
            "capacity {capacity} grew beyond initial {initial} under tombstone churn"
        );
    }
}
