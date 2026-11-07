//! `room serve [--bind <addr>]` (v1 Task 9; design §5.6 D31, §7): the
//! read-only web view of `paths.db`, by default on `127.0.0.1:8737`, for
//! Mustafa to open through an SSH tunnel (`docs/deploy.md`). Any other
//! bind must be named with `--bind` and prints a warning: the view has no
//! auth. It opens the DB read-only and never reads a key, `[smtp]` or
//! `[contact]`; approval stays in the CLI.

use std::net::SocketAddr;

use clap::Args;

use super::{CmdResult, Ctx, Exit, db_path, load_config, load_traits};

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Where to listen. Anything but loopback prints a warning.
    #[arg(long, default_value = room_web::DEFAULT_BIND)]
    pub bind: SocketAddr,
}

pub fn run(ctx: &Ctx, a: ServeArgs) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    // v2.2 Task 5: the library names atoms on the lineage, persona and
    // report pages.
    let web = room_web::Web::open(&db_path(&cfg), room_web::POLL)?.with_traits(load_traits(&cfg)?);
    if let Some(w) = room_web::bind_warning(&a.bind) {
        eprintln!("room serve: {w}");
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(a.bind)
            .await
            .map_err(|e| format!("bind {}: {e}", a.bind))?;
        let at = listener.local_addr().map_err(|e| e.to_string())?;
        println!("room serve: listening on http://{at} (read-only; Ctrl-C stops)");
        room_web::serve(listener, web)
            .await
            .map_err(|e| format!("serve: {e}"))
    })?;
    Ok(Exit::Ok)
}
