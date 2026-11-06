//! v1 Task 2 (R4; design v1 §5.1 "one writer"): one [`Store`] shared by
//! every room of the process, behind a mutex.
//!
//! The guard is a plain `std::sync::Mutex` guard. It must never be held
//! across an `.await`: lock, read or append, drop. Its being `!Send` only
//! stops that inside a `tokio::spawn`ed (`Send`) task; the rooms run under
//! `spawn_local` on one thread (final whole-branch review M3), where a
//! `!Send` guard may cross an `.await` as far as the compiler is concerned.
//! The real guard is the per-thread `HELD` check: a second `lock()` on a
//! thread that already holds the same store (another room's task resumed
//! while the first still holds it, or a guard kept alive by a
//! `match`/`if let`/`for` scrutinee) panics instead of deadlocking, so it
//! shows up at once in tests.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::Store;

/// A cheap, cloneable handle to one shared [`Store`].
#[derive(Clone)]
pub struct SharedStore {
    inner: Arc<Mutex<Store>>,
}

thread_local! {
    /// The stores this thread holds a guard on, by address.
    static HELD: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

impl SharedStore {
    pub fn new(store: Store) -> Self {
        Self {
            inner: Arc::new(Mutex::new(store)),
        }
    }

    fn addr(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    /// Locks the store. A poisoned lock is recovered: every write is one
    /// SQLite transaction, so a panic mid-write leaves nothing half done.
    ///
    /// # Panics
    /// When this thread already holds this store's guard (a re-entrant
    /// lock would deadlock).
    pub fn lock(&self) -> StoreGuard<'_> {
        let addr = self.addr();
        HELD.with(|h| {
            assert!(
                !h.borrow().contains(&addr),
                "the shared store is already locked on this thread; \
                 drop the guard before locking it again"
            );
        });
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        HELD.with(|h| h.borrow_mut().push(addr));
        StoreGuard { guard, addr }
    }

    /// Whether `other` is the same store.
    pub fn same(&self, other: &SharedStore) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl From<Store> for SharedStore {
    fn from(store: Store) -> Self {
        Self::new(store)
    }
}

impl From<Arc<Mutex<Store>>> for SharedStore {
    fn from(inner: Arc<Mutex<Store>>) -> Self {
        Self { inner }
    }
}

/// A held lock on a [`SharedStore`]; derefs to the [`Store`].
pub struct StoreGuard<'a> {
    guard: MutexGuard<'a, Store>,
    addr: usize,
}

impl Deref for StoreGuard<'_> {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.guard
    }
}

impl DerefMut for StoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut Store {
        &mut self.guard
    }
}

impl Drop for StoreGuard<'_> {
    fn drop(&mut self) {
        let addr = self.addr;
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(i) = h.iter().position(|a| *a == addr) {
                h.swap_remove(i);
            }
        });
    }
}
