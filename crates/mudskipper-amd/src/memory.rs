//! What the game side gives the engine at device creation: the title's
//! general allocator (committed resources come from it, as on the console,
//! where titles hook it to place graphics memory themselves) and the page
//! mappers that carry out the queue's page-mapping copies.

use std::ffi::c_void;
use std::sync::OnceLock;

/// `XMemAlloc(size, attributes)`.
pub type AllocRoutine = extern "system" fn(usize, u64) -> *mut c_void;
/// `XMemFree(address, attributes)`.
pub type FreeRoutine = extern "system" fn(*mut c_void, u64);
/// Maps the pages shown at `[from, from + len)` at `to` as well; `from` 0
/// unmaps. False if a source page is not mapped memory.
pub type PageMapper = fn(u64, u64, u64) -> bool;
/// The same for many `(to, from, len)` ranges, in order.
pub type ManyPageMapper = fn(&[(u64, u64, u64)]) -> bool;

static ALLOCATOR: OnceLock<(AllocRoutine, FreeRoutine)> = OnceLock::new();
static PAGE_MAPPER: OnceLock<PageMapper> = OnceLock::new();
static MANY_PAGE_MAPPER: OnceLock<ManyPageMapper> = OnceLock::new();

/// The title's allocator, for committed resources.
pub fn use_allocator(alloc: AllocRoutine, free: FreeRoutine) {
    let _ = ALLOCATOR.set((alloc, free));
}

pub fn use_page_mapper(mapper: PageMapper) {
    let _ = PAGE_MAPPER.set(mapper);
}

pub fn use_many_page_mapper(mapper: ManyPageMapper) {
    let _ = MANY_PAGE_MAPPER.set(mapper);
}

#[allow(dead_code)]
pub(crate) fn allocator() -> Option<(AllocRoutine, FreeRoutine)> {
    ALLOCATOR.get().copied()
}

/// Carries out `ranges` (`(to, from, len)`, in order): through the many-range
/// mapper if there is one, else one by one. False if any failed or there is
/// no mapper.
pub(crate) fn map(ranges: &[(u64, u64, u64)]) -> bool {
    let ok = if let Some(many) = MANY_PAGE_MAPPER.get() {
        many(ranges)
    } else if let Some(one) = PAGE_MAPPER.get() {
        ranges.iter().fold(true, |ok, &(to, from, len)| one(to, from, len) && ok)
    } else {
        return false;
    };
    // Other pages show at `to` now, with no write the kernel saw: copies
    // of it take it again.
    #[cfg(windows)]
    for &(to, _, len) in ranges {
        crate::watch::pages::forget(to, len);
    }
    ok
}

pub(crate) fn have_mapper() -> bool {
    PAGE_MAPPER.get().is_some() || MANY_PAGE_MAPPER.get().is_some()
}

// ------------------------------------------------------------ memory events

/// Held while the game side changes what title memory shows (maps, unmaps,
/// frees); our reads of title memory hold [`reading`], so a read never sees
/// half a remap.
static REMAP: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// The game side is changing what title memory shows until this drops.
pub struct Remapping(#[allow(dead_code)] std::sync::RwLockWriteGuard<'static, ()>);

pub fn remapping() -> Remapping {
    Remapping(REMAP.write().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Held by our reads of title memory.
pub(crate) fn reading() -> std::sync::RwLockReadGuard<'static, ()> {
    REMAP.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Other pages show at `[at, at + len)` now (streaming, page mappings): no
/// write the kernel saw, so copies and textures of it take it again.
pub fn remapped(at: usize, len: usize) {
    if crate::chosen() {
        #[cfg(windows)]
        crate::watch::pages::forget(at as u64, len as u64);
    }
}

/// `[at, at + len)` is being unmapped: what comes there next is new.
pub fn unmapping(at: usize, len: usize) {
    remapped(at, len);
}

/// The title freed `[at, at + len)`: nothing noted of it holds for what is
/// made there next, and copies of loose memory wholly in it go (lists and
/// slots that hold one keep it until they are done).
pub fn freed(at: usize, len: usize) {
    if crate::chosen() {
        #[cfg(windows)]
        {
            crate::watch::pages::forget(at as u64, len as u64);
            crate::copies::freed(at as u64, len as u64);
            crate::resource::host::freed(at as u64, len as u64);
            crate::descriptor::host::changed();
        }
    }
}

/// Something other than the title's threads wrote `[at, at + len)` (file
/// reads landing in its pages).
pub fn written(at: usize, len: usize) {
    remapped(at, len);
}
