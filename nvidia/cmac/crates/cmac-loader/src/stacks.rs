//! Where every thread is: `CMAC_STACKS=<seconds>[,<seconds>...]` prints
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
//! `crates/larp-loader/src/stacks.rs` (ee6a282, #4766), 2026-12-22: a thread
//! stopped in the title's own code has its registers said too, and in the two
//! table lookups that can run for ever the table's state ([`report_title`]).

use std::ffi::c_void;
use std::io::Write;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread,
    ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    THREAD_SUSPEND_RESUME,
};

use crate::crash::{MAX_FRAMES, diagnostic_bytes, locate, unwind_copy};

/// The most of a stack copied for a walk ([`frames_of`]), and the zeros after.
const COPY_BYTES: usize = 512 << 10;
const COPY_SLACK: usize = 64 << 10;

thread_local! {
    /// A walking thread's copy of the stack it walks, made before any suspend.
    static COPY: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; COPY_BYTES + COPY_SLACK]);
}

/// Reads `CMAC_STACKS` and, if set, starts a thread that prints every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("CMAC_STACKS") else {
        return;
    };
    let times = parse_times(&list);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for at in times {
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// Parses the comma-separated seconds of `CMAC_STACKS` into sorted
/// durations. Non-finite or overflowing values saturate to
/// [`std::time::Duration::MAX`] instead of panicking (which would kill the
/// dump thread and print no stacks at all); finite negatives clamp to
/// zero, as before (non-finite values, including `-inf`, saturate to MAX).
fn parse_times(list: &str) -> Vec<std::time::Duration> {
    let mut times: Vec<std::time::Duration> = list
        .split(',')
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .map(|t| {
            if !t.is_finite() {
                std::time::Duration::MAX
            } else if t <= 0.0 {
                std::time::Duration::ZERO
            } else if t >= u64::MAX as f64 {
                std::time::Duration::MAX
            } else {
                std::time::Duration::from_secs_f64(t)
            }
        })
        .collect();
    times.sort();
    times
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// Prints every other thread's stack to stderr. Each thread is suspended
/// only while its context is read and unwound into a buffer allocated
/// beforehand (it may hold the heap lock).
pub fn dump_stacks() {
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }
    let mut ids = Vec::new();
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    eprintln!("cmac: stacks of {} threads", ids.len());
    let title = crate::threads::title_bounds();
    for id in ids {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        let (frames, (priority, base)) = frames_of(thread, &mut context);
        eprintln!(
            "  thread {id} \"{}\" start {} priority {priority} (base {base})",
            name_of(thread),
            locate(start_of(thread))
        );
        if let Some((image, size)) = title
            && let Some(&pc) = frames.first()
            && let Some(rva) = title_frame(pc as usize, image, size)
        {
            let mut text = Vec::new();
            let _ = report_title(&mut text, &context.0, image, rva);
            eprint!("{}", String::from_utf8_lossy(&text));
        }
        for (i, pc) in frames.into_iter().enumerate() {
            eprintln!("    #{i:<2} {}", locate(pc as usize));
        }
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
}

/// Reads `(StackBase, StackLimit)` from a thread's `NT_TIB` (`teb + 8`,
/// `teb + 0x10`) through `ReadProcessMemory`, so an unmapped TEB of an
/// exiting thread fails cleanly instead of faulting inside the stack dumper.
fn read_stack_bounds(teb: *const usize) -> Option<(usize, usize)> {
    if teb.is_null() {
        return None;
    }
    let base_ptr = (teb as usize).checked_add(size_of::<usize>())?;
    let mut bounds = [0usize; 2];
    let mut read = 0usize;
    // SAFETY: reads our own process through the kernel into a stack buffer;
    // fails cleanly with 0 if `teb` was unmapped as the thread exited.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            base_ptr as *const c_void,
            bounds.as_mut_ptr().cast(),
            size_of::<[usize; 2]>(),
            &mut read,
        )
    } != 0;
    (ok && read == size_of::<[usize; 2]>()).then_some((bounds[0], bounds[1]))
}

/// The thread's frames and its current and base scheduling priority (0-31);
/// its registers go to `context`.
fn frames_of(thread: HANDLE, context: &mut Aligned) -> (Vec<u64>, (i32, i32)) {
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    // The copy's buffer is made now, before the suspend below (a suspended
    // thread may hold the heap's lock).
    COPY.with(|_| ());
    let mut info: BasicInfo = BasicInfo {
        exit_status: 0,
        teb: std::ptr::null(),
        client_id: [0; 2],
        affinity: 0,
        priority: 0,
        base_priority: 0,
    };
    // SAFETY: writes `info`, whose layout and size are the system's.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadBasicInformation,
            (&raw mut info).cast(),
            size_of::<BasicInfo>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || info.teb.is_null() {
        return (frames, (0, 0));
    }
    context.0.ContextFlags = CONTEXT_FULL_AMD64;
    // The stack is copied while the thread is suspended and unwound after
    // the resume, in the copy (`unwind_copy`): unwinding the live stack can
    // read pages the thread never committed and fault. The read goes through
    // the kernel, which fails where memory is missing instead of faulting;
    // the buffer was made before the suspend.
    COPY.with(|copy| {
        let mut copy = copy.borrow_mut();
        let mut got = None;
        // SAFETY: suspends, reads and resumes a thread that is not this one;
        // nothing between suspend and resume allocates or takes a lock the
        // thread could hold.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return;
            }
            if GetThreadContext(thread, &mut context.0) != 0
                && let Some((high, low)) = read_stack_bounds(info.teb)
            {
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(COPY_BYTES);
                let mut read = 0usize;
                let ok = rsp >= low
                    && want > 0
                    && ReadProcessMemory(
                        GetCurrentProcess(),
                        rsp as *const c_void,
                        copy.as_mut_ptr().cast(),
                        want,
                        &mut read,
                    ) != 0;
                got = Some(if ok { want } else { read });
            }
            ResumeThread(thread);
        }
        if let Some(len) = got {
            copy[len..].fill(0);
            unwind_copy(context.0, &copy, len, &mut frames);
        }
    });
    (frames, (info.priority, info.base_priority))
}

fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

fn title_frame(pc: usize, base: usize, size: usize) -> Option<usize> {
    pc.checked_sub(base).filter(|&rva| rva < size)
}

const GROUP_BYTES: usize = 0x510;
const SAMPLE_LIMIT: usize = 256;

#[derive(Default, Debug, PartialEq)]
struct Histogram {
    empty: usize,
    deleted: usize,
    zero: usize,
}

impl Histogram {
    fn add(&mut self, controls: [u8; 16]) {
        for byte in controls {
            match byte {
                0x80 => self.empty += 1,
                0xfe => self.deleted += 1,
                0 => self.zero += 1,
                _ => {}
            }
        }
    }
}

// The group offset register is scratch by the time a stall is observed.
// Recover the stable data register from the loop's load, then recompute
// the offset from the masked index. Never follow an unrecognized operand.
fn data_register(code: &[u8]) -> Option<usize> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};
    let mut offset = None;
    for ins in Decoder::new(64, code, DecoderOptions::NONE) {
        if ins.mnemonic() == Mnemonic::Imul
            && ins.op_count() == 3
            && ins.immediate(2) == GROUP_BYTES as u64
        {
            offset = Some(ins.op0_register().full_register());
        }
        if matches!(ins.mnemonic(), Mnemonic::Vmovdqa | Mnemonic::Vmovdqu)
            && ins.op1_kind() == OpKind::Memory
            && ins.memory_index_scale() == 1
            && ins.memory_displacement64() == 0
        {
            let (a, b) = (ins.memory_base(), ins.memory_index());
            let data = if a == offset? {
                b
            } else if b == offset? {
                a
            } else {
                return None;
            };
            return data.is_gpr64().then(|| data.number());
        }
    }
    None
}

fn report_title(out: &mut impl Write, c: &CONTEXT, base: usize, rva: usize) -> std::io::Result<()> {
    // In x86 register encoding order.
    let regs = [
        c.Rax, c.Rcx, c.Rdx, c.Rbx, c.Rsp, c.Rbp, c.Rsi, c.Rdi, c.R8, c.R9, c.R10, c.R11, c.R12,
        c.R13, c.R14, c.R15,
    ];
    let names = [
        "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15",
    ];
    write!(out, "    title+{rva:#x}")?;
    for (name, value) in names.into_iter().zip(regs) {
        write!(out, " {name}={value:#x}")?;
    }
    writeln!(out)?;
    let (start, index, mask) = match rva {
        0x1c607..=0x1c658 => (0x1c607, c.Rcx as u32, c.Rdx as u32),
        0x73b1..=0x7400 => (0x73b1, c.R10 as u32, c.R8 as u32),
        _ => return Ok(()),
    };
    let Some(reg) = diagnostic_bytes::<32>(base + start).and_then(|code| data_register(&code))
    else {
        return writeln!(out, "    table probe: unrecognized group load");
    };
    report_table(out, regs[reg] as usize, index & mask, mask)
}

fn report_table(out: &mut impl Write, data: usize, index: u32, mask: u32) -> std::io::Result<()> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: zero is valid for this plain data record.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the output is sized for one record. The address is only queried.
    let queried = unsafe { VirtualQuery(data as *const _, &mut info, size_of_val(&info)) };
    write!(
        out,
        "    table probe data={data:#x} group={index} mask={mask:#x}"
    )?;
    if queried == 0 {
        write!(out, " VirtualQuery failed")?;
    } else {
        write!(
            out,
            " state={:#x} protection={:#x}",
            info.State, info.Protect
        )?;
    }
    let read = |i: usize| {
        data.checked_add(i.checked_mul(GROUP_BYTES)?)
            .and_then(diagnostic_bytes::<16>)
    };
    match read(index as usize) {
        Some(bytes) => write!(out, " controls={bytes:02x?}")?,
        None => write!(out, " controls=unreadable")?,
    }
    // The mask and pointer may both be corrupt. Stop at the first failed
    // read and always identify partial samples. The thread has resumed.
    let groups = mask as usize + 1;
    let mut sampled = 0;
    let mut counts = Histogram::default();
    for i in 0..groups.min(SAMPLE_LIMIT) {
        let Some(bytes) = read(i) else { break };
        counts.add(bytes);
        sampled += 1;
    }
    writeln!(
        out,
        " sampled={sampled}/{groups} 0x80={} 0xfe={} 0x00={}",
        counts.empty, counts.deleted, counts.zero
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };

    /// Valid inputs are unchanged by the clamp: sorted, exact durations.
    #[test]
    fn parse_times_keeps_valid_values() {
        assert_eq!(
            parse_times("5,2.5"),
            vec![
                std::time::Duration::from_secs_f64(2.5),
                std::time::Duration::from_secs_f64(5.0)
            ]
        );
    }

    /// Non-finite or overflowing values saturate instead of panicking:
    /// pre-fix, `Duration::from_secs_f64(inf)` panicked and killed the dump
    /// thread, so no stacks were ever printed.
    #[test]
    fn parse_times_saturates_non_finite() {
        assert_eq!(
            parse_times("inf,1e30"),
            vec![std::time::Duration::MAX, std::time::Duration::MAX]
        );
    }

    #[test]
    fn read_stack_bounds_reads_valid_tib_and_rejects_null() {
        assert_eq!(read_stack_bounds(std::ptr::null()), None);
        assert_eq!(read_stack_bounds(usize::MAX as *const usize), None);

        let tib: [usize; 3] = [0x1111, 0x7fff_0000, 0x7ffe_0000];
        assert_eq!(
            read_stack_bounds(tib.as_ptr()),
            Some((0x7fff_0000, 0x7ffe_0000))
        );
    }

    #[test]
    fn read_stack_bounds_returns_none_for_unmapped_teb() {
        // SAFETY: reserves and commits one inaccessible page for this test,
        // then frees it before returning.
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_NOACCESS,
            )
        };
        assert!(!page.is_null());
        assert_eq!(read_stack_bounds(page.cast()), None);
        // SAFETY: `page` was returned by `VirtualAlloc` above.
        assert_ne!(unsafe { VirtualFree(page, 0, MEM_RELEASE) }, 0);
    }

    #[inline(never)]
    fn grow_stack_and_wait(
        depth: usize,
        tid_tx: &mpsc::Sender<u32>,
        gate: &(Mutex<bool>, Condvar),
    ) {
        let mut buf = [0u8; 4096];
        std::hint::black_box(&mut buf);
        if depth > 0 {
            grow_stack_and_wait(depth - 1, tid_tx, gate);
            return;
        }
        // SAFETY: plain query of the calling thread's id.
        let tid = unsafe { GetCurrentThreadId() };
        tid_tx.send(tid).unwrap();
        let (lock, cv) = gate;
        let mut ready = lock.lock().unwrap();
        while !*ready {
            ready = cv.wait(ready).unwrap();
        }
    }

    #[test]
    fn frames_of_unwinds_live_worker_after_stack_growth_and_survives_exited_thread() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (tid_tx, tid_rx) = mpsc::channel();
        let worker_gate = Arc::clone(&gate);
        let worker = std::thread::spawn(move || {
            grow_stack_and_wait(6, &tid_tx, &worker_gate);
        });

        let tid = tid_rx.recv().unwrap();
        // SAFETY: opens a live worker thread owned by this test.
        let handle = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                tid,
            )
        };
        assert!(!handle.is_null());

        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        let (frames, _) = frames_of(handle, &mut context);
        assert_eq!(context.0.Rip, frames[0]);
        assert!(
            frames.len() >= 2,
            "expected multi-frame unwind after stack growth, got {}",
            frames.len()
        );

        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        worker.join().unwrap();

        let (after_exit, _) = frames_of(handle, &mut context);
        assert!(after_exit.is_empty());
        // SAFETY: `handle` was opened above.
        unsafe { CloseHandle(handle) };
    }

    #[test]
    fn title_frame_excludes_other_images_and_the_end() {
        assert_eq!(title_frame(99, 100, 10), None);
        assert_eq!(title_frame(100, 100, 10), Some(0));
        assert_eq!(title_frame(109, 100, 10), Some(9));
        assert_eq!(title_frame(110, 100, 10), None);
    }

    #[test]
    fn histogram_counts_only_exact_markers_across_groups() {
        let mut h = Histogram::default();
        h.add([0; 16]);
        h.add([
            0x80, 0xfe, 0xfe, 0xff, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
        ]);
        assert_eq!(
            h,
            Histogram {
                empty: 1,
                deleted: 2,
                zero: 16
            }
        );
    }

    #[test]
    fn unreadable_control_group_stops_the_sample() {
        assert_eq!(diagnostic_bytes::<16>(1), None);
        let mut log = Vec::new();
        report_table(&mut log, 1, 0, u32::MAX).unwrap();
        assert!(
            String::from_utf8(log)
                .unwrap()
                .contains("controls=unreadable sampled=0/")
        );
    }

    #[test]
    fn group_load_and_current_controls_use_the_masked_index() {
        // and ecx,edx / imul r8,rcx,510h / vmovdqa xmm0,[rax+r8]
        let mut code = [0u8; 32];
        code[..15].copy_from_slice(&[
            0x21, 0xd1, 0x4c, 0x69, 0xc1, 0x10, 5, 0, 0, 0xc4, 0xa1, 0x79, 0x6f, 4, 0,
        ]);
        let mut groups = [0u8; GROUP_BYTES * 2];
        groups[GROUP_BYTES] = 0x80;
        // SAFETY: zeroed is a valid CONTEXT.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        c.Rax = groups.as_ptr() as u64;
        c.Rcx = 3;
        c.Rdx = 1;
        let mut log = Vec::new();
        report_title(&mut log, &c, code.as_ptr() as usize - 0x1c607, 0x1c658).unwrap();
        let log = String::from_utf8(log).unwrap();
        assert!(log.contains("controls=[80, 00"), "{log}");
        assert!(log.contains("sampled=2/2 0x80=1 0xfe=0 0x00=31"));

        // Second register layout with a synthetic [rcx+r11] load.
        code[..16].copy_from_slice(&[
            0x45, 0x21, 0xc2, 0x4d, 0x69, 0xda, 0x10, 5, 0, 0, 0xc4, 0xa1, 0x79, 0x6f, 0x0c, 0x19,
        ]);
        c.Rcx = c.Rax;
        c.R10 = 2;
        c.R8 = 1;
        let mut log = Vec::new();
        report_title(&mut log, &c, code.as_ptr() as usize - 0x73b1, 0x73b1).unwrap();
        let log = String::from_utf8(log).unwrap();
        assert!(log.contains("group=0 mask=0x1"), "{log}");
        assert!(log.contains("controls=[00, 00"));
        assert!(log.contains("sampled=2/2 0x80=1 0xfe=0 0x00=31"));
    }
}
