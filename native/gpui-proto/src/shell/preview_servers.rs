//! Verify development addresses reported by live terminals in the selected folder.
use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use url::{Host, Url};

#[derive(Default)]
pub(super) struct PreviewServers {
    folder: Option<run::RunScope>,
    candidates: Vec<String>,
    pub(super) verified: Vec<String>,
    generation: u64,
    pending: bool,
    next_check: Option<Instant>,
}

/// A verified local development origin.  The overview deliberately receives
/// only an origin and a short label, so it cannot accidentally expose an
/// unverified terminal hint as a browser launcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PreviewService {
    pub(super) url: String,
    pub(super) port_label: String,
}

impl PreviewServers {
    fn update_candidates(&mut self, folder: Option<run::RunScope>, candidates: Vec<String>) {
        if self.folder == folder && self.candidates == candidates {
            return;
        }
        if self.folder != folder {
            self.verified.clear();
        } else {
            self.verified.retain(|url| candidates.contains(url));
        }
        self.folder = folder;
        self.candidates = candidates;
        self.generation = self.generation.wrapping_add(1);
        self.pending = false;
        self.next_check = None;
    }
}

fn loopback_targets(candidate: &str) -> Option<Vec<SocketAddr>> {
    let url = Url::parse(candidate).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let port = url.port_or_known_default()?;
    let hosts = match url.host()? {
        Host::Domain("localhost") => vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ],
        Host::Ipv4(addr) if addr.is_loopback() => vec![IpAddr::V4(addr)],
        Host::Ipv6(addr) if addr.is_loopback() => vec![IpAddr::V6(addr)],
        _ => return None,
    };
    Some(
        hosts
            .into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect(),
    )
}

impl Shell {
    pub(super) fn overview_preview_services(&self) -> Vec<PreviewService> {
        self.folder_preview_urls()
            .into_iter()
            .filter_map(|url| {
                let port = Url::parse(&url).ok()?.port_or_known_default()?;
                Some(PreviewService {
                    url,
                    port_label: format!(":{port}"),
                })
            })
            .collect()
    }

    pub(super) fn sync_terminal_preview_servers(&mut self, cx: &mut Context<Self>) {
        let folder = self
            .run_scope()
            .filter(|_| !self.store.read(cx).is_peer())
            .map(|(project, cwd)| run::RunScope { project, cwd });
        let mut candidates = Vec::new();
        if let Some(folder) = &folder {
            for session in &self.sessions {
                if session.archived
                    || session.read_only
                    || !matches!(
                        session.status.as_str(),
                        "starting" | "running" | "idle" | "waiting"
                    )
                    || !run::session_in_run_scope(session, folder, &self.projects)
                {
                    continue;
                }
                if let Some((terminal, _)) = self.terminals.get(&session.id)
                    && let Some(url) = terminal.read(cx).dev_server_candidate()
                    && loopback_targets(&url).is_some()
                {
                    candidates.push(url);
                }
            }
        }
        candidates.sort();
        candidates.dedup();
        let state = &mut self.preview_servers;
        state.update_candidates(folder, candidates);
        if state.candidates.is_empty()
            || state.pending
            || state.next_check.is_some_and(|at| at > Instant::now())
        {
            return;
        }
        state.pending = true;
        let generation = state.generation;
        let candidates = state.candidates.clone();
        let check = cx.background_spawn(async move {
            candidates
                .into_iter()
                .filter(|candidate| {
                    loopback_targets(candidate).is_some_and(|targets| {
                        targets.into_iter().any(|addr| {
                            TcpStream::connect_timeout(&addr, Duration::from_millis(160)).is_ok()
                        })
                    })
                })
                .collect()
        });
        cx.spawn(async move |this, cx| {
            let verified = check.await;
            let applied = this
                .update(cx, |shell, cx| {
                    let state = &mut shell.preview_servers;
                    if state.generation != generation {
                        return false;
                    }
                    state.pending = false;
                    state.next_check = Some(Instant::now() + Duration::from_secs(4));
                    if state.verified != verified {
                        state.verified = verified;
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if applied {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.preview_servers.generation == generation {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{PreviewServers, loopback_targets, run};
    #[test]
    fn verifies_only_the_reported_loopback_port() {
        assert_eq!(
            loopback_targets("http://localhost:5173/ui").unwrap().len(),
            2
        );
        assert_eq!(
            loopback_targets("https://[::1]:8443").unwrap()[0].port(),
            8443
        );
        assert!(loopback_targets("http://127.0.0.7:5173").is_some());
        for url in [
            "ftp://localhost:5173",
            "http://remote.test:5173",
            "http://192.168.1.4:5173",
        ] {
            assert!(loopback_targets(url).is_none());
        }
    }
    #[test]
    fn changing_folders_invalidates_results_even_with_the_same_url() {
        let url = "http://localhost:8000".to_owned();
        let mut state = PreviewServers::default();
        let folder = |cwd: &str| {
            Some(run::RunScope {
                project: "p".into(),
                cwd: cwd.into(),
            })
        };
        state.update_candidates(folder("a"), vec![url.clone()]);
        let first = state.generation;
        state.verified.push(url.clone());
        state.update_candidates(folder("b"), vec![url]);
        assert!(state.verified.is_empty());
        assert_ne!(state.generation, first);
    }
}
