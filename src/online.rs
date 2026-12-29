//! Keeps track of whether there is a connection to Spotify. Without internet Neverhush plays nothing, which should be
//! visible right away.

use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

/// Is there any network at all? This sends nothing, it only asks the system for a route out.
fn has_route() -> bool {
    let out = |own: &str, there: &str| UdpSocket::bind(own).and_then(|s| s.connect(there)).is_ok();
    out("0.0.0.0:0", "1.1.1.1:443") || out("[::]:0", "[2606:4700:4700::1111]:443")
}

fn reaches_spotify() -> bool {
    let Ok(mut found) = ("api.spotify.com", 443).to_socket_addrs() else { return false };
    found.any(|at| TcpStream::connect_timeout(&at, Duration::from_secs(4)).is_ok())
}

/// Reports every change, `true` means offline.
pub fn watch(report: impl Fn(bool) + Send + 'static) {
    thread::spawn(move || {
        let (mut offline, mut checked) = (false, None::<Instant>);
        loop {
            let due = offline || checked.is_none_or(|at| at.elapsed() > Duration::from_secs(60));
            let mut now = !has_route();
            if !now && due {
                // A single dropout doesn't count.
                now = !reaches_spotify() && {
                    thread::sleep(Duration::from_secs(2));
                    !reaches_spotify()
                };
                checked = Some(Instant::now());
            }
            if now != offline {
                offline = now;
                report(offline);
            }
            thread::sleep(Duration::from_secs(4));
        }
    });
}
