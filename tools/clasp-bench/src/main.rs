//! clasp-bench: a load generator for CLASP routers and relays.
//!
//! One process drives many connections, each a small task on the raw
//! codec. A scenario (JSON) says what they do; the result is JSON with
//! connect and delivery latency (HDR histograms), throughput, sequence
//! gaps, the client's own CPU use (to tell a saturated client from a
//! saturated router) and, for a local router, its memory per connection.
//!
//! ```text
//! clasp-bench example fanout > fanout.json
//! clasp-bench run fanout.json --set connections=5000 --out result.json
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use clasp_bench::scenario::{Kind, Scenario};
use clasp_bench::{report, run};

#[derive(Parser)]
#[command(
    name = "clasp-bench",
    version,
    about = "Load generator for CLASP routers"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run a scenario file.
    Run {
        scenario: PathBuf,
        /// Override a field: key=value (JSON, or a bare string).
        #[arg(long = "set", value_name = "KEY=VALUE")]
        overrides: Vec<String>,
        /// Write the JSON result here (default: standard output).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Print an example scenario.
    Example {
        #[arg(value_parser = parse_kind)]
        kind: Kind,
    },
}

fn parse_kind(s: &str) -> Result<Kind, String> {
    serde_json::from_value(serde_json::Value::String(s.to_string()))
        .map_err(|_| "one of idle, fanout, fanin, rooms, reconnect_storm".to_string())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Example { kind } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&Scenario::example(kind))?
            );
            Ok(())
        }
        Command::Run {
            scenario,
            overrides,
            out,
        } => {
            let text = std::fs::read_to_string(&scenario)
                .with_context(|| format!("reading {}", scenario.display()))?;
            let mut s: Scenario = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", scenario.display()))?;
            for o in &overrides {
                s.set(o)?;
            }
            raise_fd_limit();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let report = runtime.block_on(run::run(s))?;
            eprintln!("{}", report::headline(&report));
            let json = serde_json::to_string_pretty(&report)?;
            match out {
                Some(path) => std::fs::write(&path, json + "\n")
                    .with_context(|| format!("writing {}", path.display()))?,
                None => println!("{json}"),
            }
            Ok(())
        }
    }
}

/// Raise the open-file limit to its hard maximum: every connection is a
/// descriptor.
fn raise_fd_limit() {
    // SAFETY: getrlimit and setrlimit read and write the struct given.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            let mut wanted = limit.rlim_max;
            if cfg!(target_os = "macos") {
                // macOS refuses RLIM_INFINITY here; OPEN_MAX is its ceiling.
                wanted = wanted.min(10_240);
            }
            if wanted > limit.rlim_cur {
                limit.rlim_cur = wanted;
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}
