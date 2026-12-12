//! The platform facades against the calls they stand for: the same time per call (the
//! facades are inline and bind to the native backend at compile time).

use microbench::{Bench, bench_group, bench_main, black_box};
use soulshale_platform::{limits, thread, time};

fn clocks(c: &mut Bench) {
    c.bench_function("time_now", |b| b.iter(|| black_box(time::now())));
    c.bench_function("std_instant_now", |b| {
        b.iter(|| black_box(std::time::Instant::now()));
    });
    c.bench_function("time_wall", |b| b.iter(|| black_box(time::wall())));
    c.bench_function("std_system_time_now", |b| {
        b.iter(|| black_box(std::time::SystemTime::now()));
    });
    let start = time::now();
    c.bench_function("instant_elapsed", |b| b.iter(|| black_box(start.elapsed())));
}

fn process(c: &mut Bench) {
    c.bench_function("limits_process_cpu", |b| {
        b.iter(|| black_box(limits::process_cpu()));
    });
    c.bench_function("thread_cores", |b| b.iter(|| black_box(thread::cores())));
    c.bench_function("std_available_parallelism", |b| {
        b.iter(|| black_box(std::thread::available_parallelism().ok()));
    });
}

bench_group!(benches, clocks, process);
bench_main!(benches);
