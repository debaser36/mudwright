//! Change tracking for the stored state, so capture copies stored records without visiting
//! every stored entity (ENG-SAVE, Capture and write).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A map by persistent ID that remembers which keys changed since the last [`take_dirty`].
///
/// [`take_dirty`]: Tracked::take_dirty
#[derive(Debug, Clone)]
pub struct Tracked<V> {
    map: HashMap<u64, V>,
    dirty: RefCell<HashSet<u64>>,
    /// Lookups and whole-map visits, which tests count (ENG-ENT-046).
    #[cfg(test)]
    pub(crate) visits: std::cell::Cell<(usize, usize)>,
}

impl<V> Default for Tracked<V> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            dirty: RefCell::default(),
            #[cfg(test)]
            visits: std::cell::Cell::default(),
        }
    }
}

impl<V> Tracked<V> {
    /// The value of a key.
    pub fn get(&self, id: &u64) -> Option<&V> {
        #[cfg(test)]
        {
            let (g, i) = self.visits.get();
            self.visits.set((g + 1, i));
        }
        self.map.get(id)
    }

    /// The value of a key, mutably; the key counts as changed.
    pub fn get_mut(&mut self, id: &u64) -> Option<&mut V> {
        self.dirty.get_mut().insert(*id);
        self.map.get_mut(id)
    }

    /// The value of a key, inserting the default; the key counts as changed.
    pub fn get_or_default(&mut self, id: u64) -> &mut V
    where
        V: Default,
    {
        self.dirty.get_mut().insert(id);
        self.map.entry(id).or_default()
    }

    /// Inserts a value; the key counts as changed.
    pub fn insert(&mut self, id: u64, v: V) -> Option<V> {
        self.dirty.get_mut().insert(id);
        self.map.insert(id, v)
    }

    /// Removes a key; it counts as changed.
    pub fn remove(&mut self, id: &u64) -> Option<V> {
        self.dirty.get_mut().insert(*id);
        self.map.remove(id)
    }

    /// Whether a key is present.
    pub fn contains_key(&self, id: &u64) -> bool {
        self.map.contains_key(id)
    }

    /// Every entry.
    pub fn iter(&self) -> impl Iterator<Item = (&u64, &V)> {
        #[cfg(test)]
        {
            let (g, i) = self.visits.get();
            self.visits.set((g, i + 1));
        }
        self.map.iter()
    }

    /// Every key.
    pub fn keys(&self) -> impl Iterator<Item = &u64> {
        #[cfg(test)]
        {
            let (g, i) = self.visits.get();
            self.visits.set((g, i + 1));
        }
        self.map.keys()
    }

    /// The keys changed since the last call.
    pub fn take_dirty(&self) -> HashSet<u64> {
        std::mem::take(&mut *self.dirty.borrow_mut())
    }
}

/// Entries per chunk of a [`Chunked`] table.
const CHUNK: usize = 4096;

/// A table whose copies share unchanged chunks: copying it copies one pointer per chunk, and
/// a change copies only the chunk it touches. A write keeps its copy as captured
/// (ENG-SAVE-029), and memory is freed once no copy refers to it (ENG-SAVE-081).
#[derive(Debug)]
pub struct Chunked<T: Clone> {
    chunks: Vec<Arc<Vec<Option<T>>>>,
    index: HashMap<u64, (usize, usize)>,
    free: Vec<(usize, usize)>,
}

impl<T: Clone> Default for Chunked<T> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            index: HashMap::new(),
            free: Vec::new(),
        }
    }
}

impl<T: Clone> Chunked<T> {
    /// Sets or replaces the entry of a key.
    pub fn set(&mut self, id: u64, value: T) {
        let (c, s) = match self.index.get(&id) {
            Some(&at) => at,
            None => {
                let at = self.free.pop().unwrap_or_else(|| {
                    if self.chunks.last().is_none_or(|c| c.len() == CHUNK) {
                        self.chunks.push(Arc::new(Vec::with_capacity(CHUNK)));
                    }
                    let c = self.chunks.len() - 1;
                    let chunk = Arc::make_mut(&mut self.chunks[c]);
                    chunk.push(None);
                    (c, chunk.len() - 1)
                });
                self.index.insert(id, at);
                at
            }
        };
        Arc::make_mut(&mut self.chunks[c])[s] = Some(value);
    }

    /// Removes the entry of a key.
    pub fn remove(&mut self, id: u64) {
        if let Some((c, s)) = self.index.remove(&id) {
            Arc::make_mut(&mut self.chunks[c])[s] = None;
            self.free.push((c, s));
        }
    }

    /// Entries held.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// A copy that shares every chunk: one pointer copy per chunk.
    pub fn share(&self) -> SharedChunks<T> {
        SharedChunks(self.chunks.clone())
    }
}

/// A copy of a [`Chunked`] table's entries, as a capture holds them.
#[derive(Debug, Clone)]
pub struct SharedChunks<T>(Vec<Arc<Vec<Option<T>>>>);

impl<T> Default for SharedChunks<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> SharedChunks<T> {
    /// Every entry.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter().flat_map(|c| c.iter().flatten())
    }

    /// The number of chunks.
    pub fn chunk_count(&self) -> usize {
        self.0.len()
    }

    /// Weak handles to the chunks, which show when their memory is freed.
    pub fn watch(&self) -> Vec<std::sync::Weak<Vec<Option<T>>>> {
        self.0.iter().map(Arc::downgrade).collect()
    }
}

#[cfg(test)]
mod tests;
