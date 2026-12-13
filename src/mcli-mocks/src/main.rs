use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use mcli_mocks::{start_on, Fault, Service};

/// Stand-in upstream services for development and tests.
#[derive(Parser)]
struct Args {
    service: Service,
    /// Loopback address; port 0 picks a free one.
    #[arg(long, default_value = "127.0.0.1:0")]
    listen: SocketAddr,
    #[arg(long, value_enum, default_value = "normal")]
    fault: Fault,
    /// Only used by `--fault delay`.
    #[arg(long, default_value_t = 2000)]
    delay_ms: u64,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let delay = Duration::from_millis(args.delay_ms);
    match start_on(args.listen, args.service, args.fault, delay) {
        Ok(mock) => {
            println!("listening on {}", mock.addr);
            mock.wait();
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
