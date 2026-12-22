#![forbid(unsafe_code)]

mod app;
mod hook;

/// Request dispatch and generated contract validation keep large frames in
/// unoptimized builds; Tokio's 2 MiB default has overflowed under them.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(WORKER_STACK_BYTES)
        .build()?
        .block_on(app::run())
}
