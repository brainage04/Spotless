//! Spotless download worker (contract: "Worker behaviour").
//!
//! Polls `<root>/.spotless/requests/`, processes requests oldest first, one
//! at a time, and reports progress in `<root>/.spotless/status/`. See
//! `--help` for the options.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use spotless_core::merge::{self, Bases};
use spotless_core::request::{self, Request, RequestState, Status};
use spotless_worker::config::{self, Args, Parsed, USAGE, VERSION};
use spotless_worker::job::{self, Ctx};
use spotless_worker::{ffshim, http, leader, proxy, rundir, selftest, signals, tools};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!($($arg)*) };
}

const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

enum Fatal {
    Config(anyhow::Error),
    Other(anyhow::Error),
}

fn main() -> ExitCode {
    let _ = ffshim::exe();
    if let Some(program) = ffshim::invoked_as() {
        return ffshim::main(program);
    }
    spotless_core::fsx::raise_fd_limit();
    let args = match config::parse_args(std::env::args().skip(1)) {
        Ok(Parsed::Run(a)) => a,
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("spotless-worker {VERSION}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("spotless-worker: {e:#}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.self_test {
        return selftest::main(args.work_dir);
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fatal::Config(e)) => {
            eprintln!("spotless-worker: {e:#}");
            ExitCode::from(2)
        }
        Err(Fatal::Other(e)) => {
            eprintln!("spotless-worker: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn setup(args: &Args) -> Result<(std::path::PathBuf, std::path::PathBuf)> {
    let library = match &args.library {
        Some(l) => l.clone(),
        None => config::default_library()?,
    };
    if !library.is_dir() {
        bail!("library {} is not a directory", library.display());
    }
    let library = library.canonicalize()?;
    let work_dir = config::private_dir(
        &args
            .work_dir
            .clone()
            .unwrap_or_else(config::default_work_dir),
    )?;
    if work_dir.starts_with(&library) || library.starts_with(&work_dir) {
        bail!("the work directory and the library must not contain each other");
    }
    Ok((library, work_dir))
}

fn run(args: Args) -> Result<(), Fatal> {
    signals::install();
    let (library, work_dir) = setup(&args).map_err(Fatal::Config)?;
    // Worker-only devices have no app to write the ignore rule for the
    // temporary files moved into the library.
    match spotless_core::stignore::ensure(&library) {
        Ok(true) => log!("added the Spotless rule to {}/.stignore", library.display()),
        Ok(false) => {}
        Err(e) => log!("could not update .stignore: {e}"),
    }
    let run = rundir::RunDir::claim(&work_dir)
        .with_context(|| format!("setting up {}", work_dir.display()))
        .map_err(Fatal::Other)?;
    let proxy = proxy::Proxy::start()
        .context("starting the egress proxy")
        .map_err(Fatal::Other)?;
    let http = http::Http::new(&proxy.url()).map_err(|e| Fatal::Other(anyhow::anyhow!(e)))?;
    let device = args.device.clone().unwrap_or_else(config::host_name);
    let state_dir = merge::state_dir();
    log!(
        "spotless-worker {VERSION}: library {}, work dir {}, state dir {}, device {device:?}",
        library.display(),
        work_dir.display(),
        state_dir
            .as_deref()
            .map_or_else(|| "none".into(), Path::to_string_lossy)
    );
    let leader = leader::Leader::new(&library, device, config::machine_id());
    let bases = Bases::new(&library);
    let kept = job::Kept::new(state_dir.as_deref().unwrap_or(&work_dir), &library);
    let mut ctx = Ctx {
        root: library,
        work_dir,
        run,
        limits: args.limits.clone(),
        proxy,
        http,
        tools: tools::Tools::new(args.yt_dlp.clone()),
        source_ids: job::SourceIds::default(),
        bases,
        kept,
        reported: HashMap::new(),
        lost: leader.lost(),
    };

    let mut reported_bad: HashSet<String> = HashSet::new();
    let mut reported_pending = 0;
    let mut last_sweep: Option<Instant> = None;
    while !signals::stop_requested() {
        if !leader.may_work() {
            signals::sleep(args.poll);
            continue;
        }
        let root = ctx.root.clone();
        let (requests, bad, pending) = request::list_oldest_requests(&root, ctx.limits.max_pending);
        if pending > ctx.limits.max_pending && pending != reported_pending {
            log!(
                "{pending} requests waiting; looking at the oldest {} only",
                ctx.limits.max_pending
            );
        }
        reported_pending = pending;

        for (id, err) in bad {
            if reported_bad.insert(id.clone()) {
                log!("[{id}] invalid request file: {err}");
            }
            fail_invalid(&root, &id, &err.to_string());
        }

        if last_sweep.is_none_or(|t| t.elapsed() >= SWEEP_INTERVAL) {
            last_sweep = Some(Instant::now());
            sweep(&root, &ctx.bases);
        }

        let kept = job::retry_kept(&mut ctx);
        let requests: Vec<Request> = requests
            .into_iter()
            .filter(|r| !kept.contains(&*r.id))
            .collect();

        for r in &requests {
            if request::read_state(&root, &r.id).is_none()
                && let Err(e) = Status::new(r, RequestState::Queued).write(&root)
            {
                ctx.report(
                    &r.id,
                    &format!("writing status: {e}; the request is not run while its status cannot be written"),
                );
            }
        }

        if !job::run_next(&mut ctx, requests) {
            signals::sleep(args.poll);
        }
    }
    log!("spotless-worker: stopping");
    leader.release();
    Ok(())
}

fn sweep(root: &Path, bases: &Bases) {
    let done = request::sweep(root);
    for id in &done.cancelled {
        log!("[{id}] request file gone; marked cancelled");
    }
    if done.pruned > 0 {
        log!(
            "deleted {} finished status files no client lists",
            done.pruned
        );
    }
    if done.invalid > 0 {
        log!(
            "deleted {} status files that are not valid statuses",
            done.invalid
        );
    }
    for (id, e) in &done.errors {
        log!("[{id}] status file: {e}");
    }
    for (name, result) in merge::merge_conflicts(root, bases, None, SystemTime::now()) {
        match result {
            Ok(()) => log!("merged conflict copies into playlist {name:?}"),
            Err(e) => log!(
                "merging conflict copies into playlist {name:?}: {e} (a copy that cannot be merged stays until it can be or is deleted)"
            ),
        }
    }
}

fn fail_invalid(root: &Path, id: &str, err: &str) {
    let mut req = Request::new("", None, false, "");
    req.id = id.into();
    let mut status = Status::new(&req, RequestState::Failed);
    status.message = Some(format!("Invalid request file: {err}").into());
    if status.write(root).is_ok() {
        let _ = request::cancel(root, id);
    }
}
