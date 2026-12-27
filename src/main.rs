#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::sync::Arc;

#[cfg(unix)]
use clap::Parser;
#[cfg(unix)]
use nix::sys::socket::{getsockopt, sockopt};
#[cfg(unix)]
use tokio::net::UnixListener;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

#[cfg(unix)]
use niuterm::auth::PeerCred;
#[cfg(unix)]
use niuterm::config::Config;
#[cfg(unix)]
use niuterm::{diag, gateway};

#[cfg(unix)]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Arc::new(Config::parse());
    diag::init_tracing();

    if let Some(parent) = cfg.socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if cfg.socket_path.exists() {
        tokio::fs::remove_file(&cfg.socket_path).await?;
    }
    let listener = UnixListener::bind(&cfg.socket_path)?;
    std::fs::set_permissions(
        &cfg.socket_path,
        std::fs::Permissions::from_mode(cfg.socket_mode()),
    )?;

    let router = gateway::router(cfg.clone());
    tracing::info!(socket = %cfg.socket_path.display(), ui = %cfg.ui_dir.display(), "niuterm listening");

    let mut terminate = signal(SignalKind::terminate())?;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let cred = match getsockopt(&stream, sockopt::PeerCredentials) {
                    Ok(raw) => PeerCred {
                        uid: raw.uid(),
                        gid: raw.gid(),
                        pid: raw.pid(),
                    },
                    Err(err) => {
                        tracing::warn!(%err, "failed to read SO_PEERCRED, dropping connection");
                        continue;
                    }
                };
                let router = router.clone();
                let cfg = cfg.clone();
                tokio::spawn(async move {
                    gateway::serve_connection(stream, router, cred, cfg).await;
                });
            }
            _ = terminate.recv() => {
                tracing::info!("SIGTERM received, shutting down");
                break;
            }
        }
    }

    if cfg.socket_path.exists() {
        tokio::fs::remove_file(&cfg.socket_path).await?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("niuterm requires a Linux host (fnOS) with Unix Socket support.");
    std::process::exit(1);
}
