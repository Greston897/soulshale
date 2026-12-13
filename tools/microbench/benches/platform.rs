//! The platform primitives the server's platform layer wraps, through `std`: clocks, thread
//! start and join, park and unpark between two threads, atomics and a mutex without contention,
//! and positioned file writes, reads and syncs. The thread and file benchmarks depend on the
//! machine's kernel and disk more than on the code: compare them only on the same machine.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use microbench::{Bench, bench_group, bench_main, black_box};

fn clocks(c: &mut Bench) {
    let mut group = c.benchmark_group("platform/clock");
    group.bench_function("instant_now", |b| b.iter(Instant::now));
    group.bench_function("system_time_now", |b| b.iter(SystemTime::now));
    group.finish();
}

fn threads(c: &mut Bench) {
    let mut group = c.benchmark_group("platform/thread");
    group.bench_function("spawn_join", |b| {
        b.iter(|| std::thread::spawn(|| black_box(1)).join().unwrap());
    });
    // A round trip: wake the other thread, wait until it woke this one.
    let ping = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let main = std::thread::current();
    let partner = {
        let (ping, stop) = (Arc::clone(&ping), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                if ping.swap(false, Ordering::AcqRel) {
                    main.unpark();
                } else {
                    std::thread::park();
                }
            }
        })
    };
    let other = partner.thread().clone();
    group.bench_function("park_unpark_round_trip", |b| {
        b.iter(|| {
            ping.store(true, Ordering::Release);
            other.unpark();
            while ping.load(Ordering::Acquire) {
                std::thread::park();
            }
        });
    });
    stop.store(true, Ordering::Release);
    other.unpark();
    partner.join().unwrap();
    group.finish();
}

fn atomics(c: &mut Bench) {
    let mut group = c.benchmark_group("platform/atomic");
    let counter = AtomicU64::new(0);
    group.bench_function("fetch_add_x100", |b| {
        b.iter(|| {
            for _ in 0..100 {
                counter.fetch_add(1, Ordering::AcqRel);
            }
        });
    });
    group.bench_function("compare_exchange_x100", |b| {
        b.iter(|| {
            for _ in 0..100 {
                let v = counter.load(Ordering::Acquire);
                let _ = counter.compare_exchange(v, v + 1, Ordering::AcqRel, Ordering::Acquire);
            }
        });
    });
    let lock = Mutex::new(0u64);
    group.bench_function("mutex_lock_unlock_x100", |b| {
        b.iter(|| {
            for _ in 0..100 {
                *lock.lock().unwrap() += 1;
            }
        });
    });
    group.finish();
}

/// A temporary file removed when dropped.
struct TempFile(std::path::PathBuf, File);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The file the file benchmarks work on: 64 blocks of 4 KiB, like chunk records in a region file.
const FILE_BLOCKS: u64 = 64;
const BLOCK: u64 = 4096;

fn files(c: &mut Bench) {
    let mut group = c.benchmark_group("platform/file");
    let path = std::env::temp_dir().join(format!("microbench-{}.bin", std::process::id()));
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
    let temp = TempFile(path, file);
    let block = vec![7u8; 4096];
    let mut read = vec![0u8; 4096];
    // Every block written before the first read, so each benchmark finds the whole file
    // however often (or rarely, in a smoke run) the ones before it ran.
    for i in 0..FILE_BLOCKS {
        write_block(&temp, &block, i * BLOCK);
    }
    let mut offset = 0u64;
    group.bench_function("write_at_4k", |b| {
        b.iter(|| {
            write_block(&temp, &block, offset);
            offset = (offset + BLOCK) % (FILE_BLOCKS * BLOCK);
        });
    });
    group.bench_function("read_at_4k", |b| {
        b.iter(|| {
            temp.1
                .read_exact_at(&mut read, offset)
                .unwrap_or_else(|e| panic!("read 4 KiB at {offset} of {}: {e}", temp.0.display()));
            offset = (offset + BLOCK) % (FILE_BLOCKS * BLOCK);
        });
    });
    group.bench_function("write_4k_sync_data", |b| {
        b.iter(|| {
            write_block(&temp, &block, 0);
            temp.1
                .sync_data()
                .unwrap_or_else(|e| panic!("sync {}: {e}", temp.0.display()));
        });
    });
    group.finish();
}

fn write_block(temp: &TempFile, block: &[u8], offset: u64) {
    temp.1
        .write_all_at(block, offset)
        .unwrap_or_else(|e| panic!("write 4 KiB at {offset} of {}: {e}", temp.0.display()));
}

bench_group!(benches, clocks, threads, atomics, files);
bench_main!(benches);
