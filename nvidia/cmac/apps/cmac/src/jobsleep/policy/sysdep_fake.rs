//! A stand-in for the title's job pool and worker slot, for the tests: the same offsets, in
//! memory of ours. From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `apps/larp/src/thread_policy.rs` (`mod sysdep_fake`), line for line. Ported 2026-12-22.

use std::cell::UnsafeCell;

const SLOT_POOL: usize = 0x08;
const SLOT_AWAKE: usize = 0x10;
const POOL_QUEUES: usize = 0x08;
const POOL_TOP_PRIORITY: usize = 0x18;
const POOL_LINKED: usize = 0x30;
const QUEUE_STRIDE: usize = 0x6008;
const QUEUE_DEQUEUE: usize = 0x04;
const QUEUE_SEQS: usize = 0x08;
const QUEUE_ITEMS: usize = 0x2008;
pub(crate) const QUEUE_SLOTS: u32 = 2048;

struct Words(Box<[UnsafeCell<u64>]>);

impl Words {
    fn new(count: usize) -> Self {
        Self((0..count).map(|_| UnsafeCell::new(0)).collect())
    }

    fn at(&self) -> usize {
        UnsafeCell::raw_get(self.0.as_ptr()) as usize
    }
}

fn read_u32(at: usize) -> u32 {
    unsafe { (at as *const u32).read_volatile() }
}

fn write_u32(at: usize, value: u32) {
    unsafe { (at as *mut u32).write_volatile(value) }
}

fn write_u64(at: usize, value: u64) {
    unsafe { (at as *mut u64).write_volatile(value) }
}

fn seq_at(queue: usize, pos: u32) -> usize {
    queue + QUEUE_SEQS + 4 * (pos % QUEUE_SLOTS) as usize
}

fn item_at(queue: usize, pos: u32) -> usize {
    queue + QUEUE_ITEMS + 8 * (pos % QUEUE_SLOTS) as usize
}

pub(crate) struct Pool {
    words: Words,
    queues: Words,
}

impl Pool {
    pub(crate) fn new(top: i32) -> Self {
        let count = usize::try_from(top + 1).unwrap_or(0).max(1);
        let pool = Self { words: Words::new(8), queues: Words::new(count * QUEUE_STRIDE / 8) };
        for queue in 0..count {
            for i in 0..QUEUE_SLOTS {
                write_u32(seq_at(pool.queue(queue), i), i);
            }
        }
        write_u64(pool.at() + POOL_QUEUES, pool.queues.at() as u64);
        pool.set_top(top);
        pool
    }

    pub(crate) fn at(&self) -> usize {
        self.words.at()
    }

    fn queue(&self, priority: usize) -> usize {
        self.queues.at() + priority * QUEUE_STRIDE
    }

    pub(crate) fn set_top(&self, top: i32) {
        write_u32(self.at() + POOL_TOP_PRIORITY, top as u32);
    }

    pub(crate) fn clear_queues(&self) {
        write_u64(self.at() + POOL_QUEUES, 0);
    }

    pub(crate) fn link_to(&self, other: Option<&Pool>) {
        write_u64(self.at() + POOL_LINKED, other.map_or(0, |p| p.at() as u64));
    }

    pub(crate) fn reserve(&self, priority: usize) -> u32 {
        let queue = self.queue(priority);
        let pos = read_u32(queue);
        assert_eq!(read_u32(seq_at(queue, pos)), pos);
        write_u32(queue, pos.wrapping_add(1));
        pos
    }

    pub(crate) fn publish(&self, priority: usize, pos: u32, job: u64) {
        let queue = self.queue(priority);
        write_u64(item_at(queue, pos), job);
        write_u32(seq_at(queue, pos), pos.wrapping_add(1));
    }

    pub(crate) fn push(&self, priority: usize, job: u64) {
        let pos = self.reserve(priority);
        self.publish(priority, pos, job);
    }

    pub(crate) fn pop(&self, priority: usize) -> Option<u64> {
        let queue = self.queue(priority);
        let pos = read_u32(queue + QUEUE_DEQUEUE);
        if read_u32(seq_at(queue, pos)) != pos.wrapping_add(1) {
            return None;
        }
        write_u32(queue + QUEUE_DEQUEUE, pos.wrapping_add(1));
        let job = unsafe { (item_at(queue, pos) as *const u64).read_volatile() };
        write_u32(seq_at(queue, pos), pos.wrapping_add(QUEUE_SLOTS));
        Some(job)
    }
}

pub(crate) struct Worker {
    words: Words,
}

impl Worker {
    pub(crate) fn of(pool: Option<&Pool>) -> Self {
        let worker = Self { words: Words::new(8) };
        write_u64(worker.at() + SLOT_POOL, pool.map_or(0, |p| p.at() as u64));
        worker
    }

    pub(crate) fn at(&self) -> usize {
        self.words.at()
    }

    pub(crate) fn awake(&self) -> u32 {
        read_u32(self.at() + SLOT_AWAKE)
    }

    pub(crate) fn set_awake(&self, value: u32) {
        write_u32(self.at() + SLOT_AWAKE, value);
    }
}
