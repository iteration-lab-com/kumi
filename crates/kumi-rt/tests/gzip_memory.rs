//! What compressing an answer costs in memory (an open note of the fourth review,
//! 2026-12-05). The matcher kept one earlier place for every byte of its input, four bytes
//! each: a 20 MB answer cost 80 MB beside itself, for every request that accepts gzip. It
//! keeps them for one window now, and what it needs is the same for an answer of any size.
//!
//! One test in this file, because it counts every allocation of the process.
//!
//!   cargo test -p kumi-rt --test gzip_memory
use kumi_rt::gzip::{MATCHER_BYTES, crc32, gzip};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// The system's allocator, counting what is held and the most that was held.
struct Counting;

// SAFETY: every call is handed to the system's allocator unchanged; the counters are atomics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            PEAK.fetch_max(NOW.fetch_add(layout.size(), Ordering::SeqCst) + layout.size(), Ordering::SeqCst);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::SeqCst);
        unsafe { System.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            NOW.fetch_sub(layout.size(), Ordering::SeqCst);
            PEAK.fetch_max(NOW.fetch_add(new_size, Ordering::SeqCst) + new_size, Ordering::SeqCst);
        }
        q
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most that was held at once while `f` ran, above what was held when it began.
fn held_by<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = NOW.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let out = f();
    (out, PEAK.load(Ordering::SeqCst) - before)
}

fn gunzip(z: &[u8]) -> Option<Vec<u8>> {
    let mut child = std::process::Command::new("gunzip")
        .arg("-c")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let z = z.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&z);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    assert!(out.status.success(), "gunzip refused the stream: {}", String::from_utf8_lossy(&out.stderr));
    Some(out.stdout)
}

#[test]
fn compressing_costs_the_same_memory_whatever_the_size_of_the_answer() {
    // Rows as a JSON answer has them, with numbers that differ: something to find, never a
    // whole row, and repeats at every distance up to the window and beyond it.
    let rows = |bytes: usize| -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes + 128);
        let mut i = 0u64;
        while out.len() < bytes {
            let _ = write!(
                out,
                "{{\"id\":{i},\"customer\":\"customer {}\",\"total\":{},\"status\":\"{}\"}},",
                i * 7919 % 1009,
                i * 104_729 % 1_000_003,
                ["draft", "sent", "paid"][(i % 3) as usize]
            );
            i += 1;
        }
        out.truncate(bytes);
        out
    };
    let mut seen = Vec::new();
    for size in [1usize << 20, 8 << 20] {
        let data = rows(size);
        let (z, held) = held_by(|| gzip(&data));
        // What it may hold: the matcher, and the compressed copy it writes (room for half
        // the input is taken at the start; these answers come to less).
        let room = size / 2 + 34;
        assert!(z.len() < room, "{size} bytes became {}", z.len());
        assert!(
            held <= MATCHER_BYTES + room + 64 * 1024,
            "compressing {size} bytes held {held} bytes: the matcher's {MATCHER_BYTES} and the {room} of the output account for less"
        );
        seen.push(held - room);
        assert_eq!(&z[z.len() - 8..z.len() - 4], crc32(&data).to_le_bytes());
        match gunzip(&z) {
            Some(back) => assert!(back == data, "gunzip gave back {} bytes that are not the {size} that went in", back.len()),
            None => println!("skipped: no gunzip on this machine, so the {size} bytes were not read back"),
        }
    }
    // Eight times the answer, the same matcher.
    assert!(seen[1] <= seen[0] + 64 * 1024, "beside its output, compressing held {} bytes for 1 MB and {} for 8 MB", seen[0], seen[1]);
}
