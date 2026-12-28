//! Who leaves a list of listeners that is being taken down finds nothing to leave.
//!
//! A register of the title's keeps two lists of listeners, each with a lock, a chain of entries and
//! two arrays that name the entries by a key. Its end clears every entry (its chain, its register) and
//! gives the arrays back. A listener that leaves at that moment (`+0x507f850`, `+0x54025c0`) waits for
//! the lock and then goes through arrays that are no longer there, which ends the game at times.
//!
//! Both functions are ours now. They do what they did, but look first, under the lock, whether the
//! entry still names this register. One that does not was cleared already.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::site::{self, Site};

/// The beginning of both: `push rax; mov r8d, 1`.
const BEGIN: [u8; 7] = [0x50, 0x41, 0xB8, 0x01, 0x00, 0x00, 0x00];
const FIRST: Site = Site { at: 0x507_F850, bytes: &BEGIN };
const SECOND: Site = Site { at: 0x540_25C0, bytes: &BEGIN };
/// What [`place`] puts ours over. (It compares the whole of both, by their hashes.)
pub(super) const SITES: [&Site; 2] = [&FIRST, &SECOND];
const WHOLE: [(usize, u64); 2] = [(0x131, 0x83fc_01b3_d105_a9a5), (0x135, 0xc582_2182_1305_bc73)];

/// Where a register has one of its lists.
struct List {
    lock: usize,
    chain: usize,
    /// The first array: how many it has, and where. An entry's are taken out of it.
    records: (usize, usize),
    /// The second: the same, how long one is, and where its key is. An entry's stay, without a key.
    marks: (usize, usize),
    mark: (usize, usize),
}

static LISTS: [List; 2] = [
    List { lock: 0x4C, chain: 0x40, records: (0x24, 0x28), marks: (0x34, 0x38), mark: (0x28, 0x24) },
    List { lock: 0x7C, chain: 0x70, records: (0x54, 0x58), marks: (0x64, 0x68), mark: (0x50, 0x48) },
];

/// How long one of the first array is, and where its key is.
const RECORD: (usize, usize) = (0x30, 0x24);
/// In an entry: the next one is at 0, its register here, its key there.
const REGISTER: usize = 0x8;
const KEY: usize = 0x10;

static LATE: AtomicU64 = AtomicU64::new(0);

/// The title's lock: 1 while it is held.
struct Held<'a>(&'a AtomicU32);

impl<'a> Held<'a> {
    fn take(lock: &'a AtomicU32) -> Self {
        let mut tries = 0u32;
        while lock.compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            tries += 1;
            if tries.is_multiple_of(1024) { std::thread::yield_now() } else { std::hint::spin_loop() }
        }
        Self(lock)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

/// Takes `entry` out of a list of `register`: whether it was still in it.
///
/// # Safety
/// `register` is one of the title's with `list` laid out as said, and `entry` one that was in it.
unsafe fn leave(register: *mut u8, entry: *mut u8, list: &List) -> bool {
    // SAFETY: by the contract, here and below: what the register has is whole while the lock is held
    // and an entry still names it.
    unsafe {
        let _held = Held::take(AtomicU32::from_ptr(register.add(list.lock).cast()));
        if entry.add(REGISTER).cast::<*mut u8>().read() != register {
            return false;
        }
        // The chain.
        let mut link = register.add(list.chain).cast::<*mut u8>();
        while !(*link).is_null() && *link != entry {
            link = (*link).cast();
        }
        if *link == entry {
            *link = entry.cast::<*mut u8>().read();
        }
        let key = entry.add(KEY).cast::<u32>().read();
        // The first array: the last one goes into the place of one taken out.
        let many = register.add(list.records.0).cast::<u32>();
        let records = register.add(list.records.1).cast::<*mut u8>().read();
        let mut n = 0;
        while n < many.read() {
            let record = records.add(n as usize * RECORD.0);
            if record.add(RECORD.1).cast::<u32>().read() == key {
                let last = many.read() - 1;
                if n != last {
                    std::ptr::copy_nonoverlapping(records.add(last as usize * RECORD.0), record, RECORD.0);
                }
                many.write(last);
            } else {
                n += 1;
            }
        }
        // The second.
        let marks = register.add(list.marks.1).cast::<*mut u8>().read();
        for n in 0..register.add(list.marks.0).cast::<u32>().read() as usize {
            let named = marks.add(n * list.mark.0 + list.mark.1).cast::<u32>();
            if named.read() == key {
                named.write(u32::MAX);
            }
        }
        entry.cast::<[usize; 2]>().write([0; 2]);
    }
    true
}

/// In place of the function that leaves list `N`.
///
/// # Safety
/// Only the title calls it, as the function it stands for.
unsafe extern "system" fn left<const N: usize>(register: *mut u8, entry: *mut u8) {
    // SAFETY: by the contract.
    if unsafe { leave(register, entry, &LISTS[N]) } {
        return;
    }
    let late = LATE.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(late) {
        tracing::info!("late leave: {late} listeners left a list that was already taken down so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares both functions whole, and then puts ours in place of both.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    for (site, (len, hash)) in SITES.into_iter().zip(WHOLE) {
        // SAFETY: by the contract.
        unsafe { site::compare_whole(base, site.at, len, hash) }?;
    }
    let ours = [left::<0> as *const () as usize, left::<1> as *const () as usize];
    for (site, ours) in SITES.into_iter().zip(ours) {
        // SAFETY: the beginning of a function, compared above; ours takes the same and does all it did. Each is good
        // without the other.
        unsafe { cmac_loader::replace(base + site.at, site.bytes, ours) }.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// A register with one list, its three entries (keys 10, 11, 12) and its arrays.
    struct Listeners {
        list: &'static List,
        register: Box<[u64; 32]>,
        entries: Box<[[u64; 3]; 3]>,
        records: Box<[[u8; 0x30]; 5]>,
        marks: Box<[u8; 0x50 * 4]>,
    }

    impl Listeners {
        fn new(list: &'static List) -> Self {
            let mut all = Self {
                list,
                register: Box::new([0; 32]),
                entries: Box::new([[0; 3]; 3]),
                records: Box::new([[0; 0x30]; 5]),
                marks: Box::new([0; 0x50 * 4]),
            };
            let register = all.register.as_mut_ptr() as usize;
            let at: Vec<usize> = all.entries.iter().map(|entry| entry.as_ptr() as usize).collect();
            for (n, entry) in all.entries.iter_mut().enumerate() {
                *entry = [at.get(n + 1).copied().unwrap_or(0) as u64, register as u64, 10 + n as u64];
            }
            // (11 is there three times, at the end too.)
            for (n, (record, key)) in all.records.iter_mut().zip([10u32, 11, 12, 11, 11]).enumerate() {
                record.fill(n as u8 + 1);
                record[RECORD.1..RECORD.1 + 4].copy_from_slice(&key.to_le_bytes());
            }
            for (n, key) in [11u32, 10, 11, 12].into_iter().enumerate() {
                let at = n * list.mark.0 + list.mark.1;
                all.marks[at..at + 4].copy_from_slice(&key.to_le_bytes());
            }
            // SAFETY: inside the register's 256 bytes.
            unsafe {
                all.place(list.chain).cast::<usize>().write_unaligned(at[0]);
                all.place(list.records.0).cast::<u32>().write(5);
                all.place(list.records.1).cast::<usize>().write_unaligned(all.records.as_ptr() as usize);
                all.place(list.marks.0).cast::<u32>().write(4);
                all.place(list.marks.1).cast::<usize>().write_unaligned(all.marks.as_ptr() as usize);
            }
            all
        }

        fn place(&self, at: usize) -> *mut u8 {
            self.register.as_ptr().cast::<u8>().wrapping_add(at).cast_mut()
        }

        fn number(&self, at: usize) -> u32 {
            // SAFETY: inside the register.
            unsafe { self.place(at).cast::<u32>().read() }
        }

        /// The keys of the chain, of the records left (each with what fills it), of the marks, and the lock.
        fn all(&self) -> (Vec<u64>, Vec<(u32, u8)>, Vec<u32>, u32) {
            let mut chain = Vec::new();
            // SAFETY: the chain of the test's own entries.
            unsafe {
                let mut next = self.place(self.list.chain).cast::<*const [u64; 3]>().read_unaligned();
                while !next.is_null() {
                    chain.push((*next)[2]);
                    next = (*next)[0] as *const _;
                }
            }
            let word = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let left = self.number(self.list.records.0) as usize;
            let records = self.records[..left].iter().map(|r| (word(r, RECORD.1), r[0])).collect();
            let marks = (0..4).map(|n| word(&self.marks[..], n * self.list.mark.0 + self.list.mark.1)).collect();
            (chain, records, marks, self.number(self.list.lock))
        }

        fn leaves(&mut self, n: usize) -> bool {
            let (register, entry) = (self.register.as_mut_ptr(), self.entries[n].as_mut_ptr());
            // SAFETY: the test's own, laid out as the title's.
            unsafe { leave(register.cast(), entry.cast(), self.list) }
        }
    }

    #[test]
    fn an_entry_goes_out_of_the_chain_and_both_arrays() {
        for list in &LISTS {
            let mut all = Listeners::new(list);
            assert!(all.leaves(1));
            assert_eq!(all.all(), (vec![10, 12], vec![(10, 1), (12, 3)], vec![u32::MAX, 10, u32::MAX, 12], 0));
            assert_eq!(all.entries[1], [0, 0, 11]);
            assert!(all.leaves(0) && all.leaves(2));
            assert_eq!(all.all(), (vec![], vec![], vec![u32::MAX; 4], 0));
        }
    }

    #[test]
    fn one_that_was_cleared_already_touches_nothing() {
        for list in &LISTS {
            let mut all = Listeners::new(list);
            all.entries[1][..2].fill(0);
            // SAFETY: inside the register: arrays that are no longer there.
            unsafe {
                all.place(list.records.1).cast::<usize>().write_unaligned(0x10);
                all.place(list.marks.1).cast::<usize>().write_unaligned(0x10);
            }
            assert!(!all.leaves(1));
            assert_eq!((all.number(list.records.0), all.number(list.marks.0), all.number(list.lock)), (5, 4, 0));
        }
    }

    #[test]
    fn it_waits_for_the_lock() {
        let lock = AtomicU32::new(1);
        std::thread::scope(|threads| {
            let waits = threads.spawn(|| drop(Held::take(&lock)));
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(!waits.is_finished());
            lock.store(0, Ordering::Release);
        });
        assert_eq!(lock.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        // (The beginnings alone, without the rest of the functions.)
        let image = Image::new(&SITES);
        let beyond = image.read(FIRST.at, BEGIN.len());
        image.write(FIRST.at, &[0xCC; 0x131]);
        image.write(FIRST.at, &beyond);
        image.write(SECOND.at, &[0xCC; 0x135]);
        image.write(SECOND.at, &beyond);
        // SAFETY: the code of the test's own image, which nothing runs now.
        assert!(unsafe { place(image.base) }.is_err_and(|why| why.contains("not the code")));
        for site in SITES {
            assert_eq!(image.read(site.at, BEGIN.len()), BEGIN);
        }
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read. The title's two functions and
    /// ours leave the same behind.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_functions_do_the_same() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for ((site, (len, _)), list) in SITES.into_iter().zip(WHOLE).zip(&LISTS) {
            let image = Image::new(&[]);
            image.write(site.at, site::in_file(&file, site.at, len));
            // SAFETY: the title's function, for this signature.
            let theirs = unsafe {
                std::mem::transmute::<usize, extern "system" fn(*mut u8, *mut u8)>(image.base + site.at)
            };
            let (mut mine, mut other) = (Listeners::new(list), Listeners::new(list));
            for n in [1, 0, 2] {
                assert!(mine.leaves(n));
                theirs(other.register.as_mut_ptr().cast(), other.entries[n].as_mut_ptr().cast());
                assert_eq!(mine.all(), other.all(), "{:#x}, entry {n}", site.at);
                assert_eq!(mine.entries[n], other.entries[n]);
            }
        }
    }
}
