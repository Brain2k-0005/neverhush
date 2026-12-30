//! Lets Spotify find Soloist in every network while it waits for pairing.
//!
//! Soloist listens for device searches on a single network adapter only. With WSL, Docker, Hyper-V or a VPN that is
//! often a virtual one, and searches from the real network go unanswered. Windows can answer them itself: its own
//! discovery service listens on all adapters and is already allowed through the firewall.

use std::net::{Ipv4Addr, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::NetworkManagement::Dns::{
    DNS_SERVICE_INSTANCE, DNS_SERVICE_REGISTER_REQUEST, DnsServiceConstructInstance, DnsServiceDeRegister,
    DnsServiceFreeInstance, DnsServiceRegister,
};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, GetExtendedTcpTable, IP_ADAPTER_ADDRESSES_LH,
    MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::core::{HSTRING, PCWSTR, w};

const SERVICE: &str = "_spotify-connect._tcp.local";
/// Soloist shortens its ID to this length when it announces itself.
const SHORT: usize = 31;

/// Announces Soloist for as long as it is kept.
pub struct Beacon {
    _stop: Sender<()>,
}

impl Beacon {
    pub fn new(process: u32, data: PathBuf) -> Self {
        let (stop, stopped) = channel();
        let _ = thread::Builder::new().name("beacon".into()).spawn(move || {
            let mut announced: Vec<(u32, u16, Announcement)> = Vec::new();
            // Networks come and go, for example when Wi-Fi connects only after the start.
            loop {
                let id = std::fs::read_to_string(data.join(".device_id")).unwrap_or_default();
                let id = id.trim().get(..SHORT).unwrap_or_default();
                let port = open_port(process).filter(|_| !id.is_empty());
                let adapters = adapters();
                announced.retain(|(index, at, _)| port == Some(*at) && adapters.iter().any(|a| a.0 == *index));
                if let Some(port) = port {
                    for (index, address) in adapters {
                        if announced.iter().all(|a| a.0 != index) && !answers(address, id) {
                            announced.extend(Announcement::new(index, port, id).map(|a| (index, port, a)));
                        }
                    }
                }
                let wait = Duration::from_secs(if port.is_some() { 5 } else { 1 });
                if stopped.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
        });
        Self { _stop: stop }
    }
}

struct Announcement(&'static DNS_SERVICE_REGISTER_REQUEST);

impl Announcement {
    fn new(adapter: u32, port: u16, id: &str) -> Option<Self> {
        // Not Soloist's own name, two devices must not answer to the same one. Spotify asks Soloist for the real name.
        let name = HSTRING::from(format!("neverhush-{id}.{SERVICE}"));
        let host = HSTRING::from(format!("{}.local", std::env::var("COMPUTERNAME").ok()?));
        let keys = [w!("CPath"), w!("VERSION"), w!("Stack")];
        let values = [w!("/zc"), w!("1.0"), w!("SP")];
        // SAFETY: Windows copies all texts, and both lists have the length given.
        let instance = unsafe {
            DnsServiceConstructInstance(
                &name,
                &host,
                None,
                None,
                port,
                0,
                0,
                keys.len() as u32,
                keys.as_ptr().cast::<PCWSTR>(),
                values.as_ptr().cast::<PCWSTR>(),
            )
        };
        if instance.is_null() {
            return None;
        }
        // Windows reports back at any later time, so the request stays in memory. It is small, and there is only one
        // per network while pairing.
        let request = Box::leak(Box::new(DNS_SERVICE_REGISTER_REQUEST {
            Version: 1,
            InterfaceIndex: adapter,
            pServiceInstance: instance,
            pRegisterCompletionCallback: Some(done),
            ..Default::default()
        }));
        // SAFETY: The request lives until the end of the program.
        unsafe { DnsServiceRegister(request, None) };
        Some(Self(request))
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        // SAFETY: As when registering, with the very same request.
        unsafe { DnsServiceDeRegister(self.0, None) };
    }
}

unsafe extern "system" fn done(_: u32, _: *const core::ffi::c_void, instance: *const DNS_SERVICE_INSTANCE) {
    if !instance.is_null() {
        // SAFETY: Windows hands over a copy that the recipient has to free.
        unsafe { DnsServiceFreeInstance(instance) };
    }
}

/// Does Soloist answer a device search in this network itself?
fn answers(address: Ipv4Addr, id: &str) -> bool {
    let search = || -> std::io::Result<bool> {
        let socket = UdpSocket::bind((address, 0))?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let mut answer = [0; 4096];
        for _ in 0..2 {
            socket.send_to(&question(), ("224.0.0.251", 5353))?;
            let until = Instant::now() + Duration::from_millis(600);
            while Instant::now() < until {
                if let Ok((n, _)) = socket.recv_from(&mut answer)
                    && mentions(&answer[..n], id)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    search().unwrap_or(false)
}

/// The search for Spotify devices as a DNS message. The reply should come directly to the sender.
fn question() -> Vec<u8> {
    let mut m = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in SERVICE.split('.') {
        m.push(part.len() as u8);
        m.extend(part.as_bytes());
    }
    m.extend([0, 0, 12, 0x80, 1]);
    m
}

/// Soloist's own entry, not the one Windows spreads for us.
fn mentions(answer: &[u8], id: &str) -> bool {
    let entry = [&[id.len() as u8], id.as_bytes()].concat();
    answer.windows(entry.len()).any(|w| w == entry)
}

/// The port where Soloist accepts pairing. The one for Neverhush is only reachable from this PC.
fn open_port(process: u32) -> Option<u16> {
    let mut size = 0;
    let mut table: Vec<u32> = Vec::new();
    // The table may grow between two calls.
    for _ in 0..5 {
        let to = (!table.is_empty()).then(|| table.as_mut_ptr().cast());
        // SAFETY: The buffer has at least the size given, and u32 is aligned like the table.
        let result = unsafe {
            GetExtendedTcpTable(to, &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        if result == 0 && !table.is_empty() {
            break;
        }
        table = vec![0; size as usize / 4 + 64];
        size = table.len() as u32 * 4;
    }
    let row = size_of::<MIB_TCPROW_OWNER_PID>() / 4;
    let count = *table.first()? as usize;
    table[1..].chunks_exact(row).take(count).find_map(|r| {
        // SAFETY: The row consists of numbers only and is completely there.
        let r = unsafe { r.as_ptr().cast::<MIB_TCPROW_OWNER_PID>().read() };
        (r.dwOwningPid == process && r.dwLocalAddr == 0).then(|| u16::from_be(r.dwLocalPort as u16))
    })
}

/// Connected adapters that lead to a router, with index and address. Virtual ones without a network don't count.
fn adapters() -> Vec<(u32, Ipv4Addr)> {
    let mut size = 32 * 1024;
    let mut buffer: Vec<u64> = Vec::new();
    let mut result = 1;
    for _ in 0..3 {
        buffer = vec![0; size as usize / 8 + 1];
        // SAFETY: The buffer has at least the size given and is aligned for the structure.
        result = unsafe {
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                GAA_FLAG_INCLUDE_GATEWAYS,
                None,
                Some(buffer.as_mut_ptr().cast()),
                &mut size,
            )
        };
        if result == 0 {
            break;
        }
    }
    let mut found = Vec::new();
    let mut next = if result == 0 { buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>() } else { std::ptr::null() };
    // SAFETY: Windows links the entries within `buffer`, which lives until the end of the function.
    while let Some(a) = unsafe { next.as_ref() } {
        next = a.Next;
        if a.OperStatus != IfOperStatusUp || a.FirstGatewayAddress.is_null() {
            continue;
        }
        // SAFETY: As above, and only IPv4 was requested.
        unsafe {
            if let Some(address) = a.FirstUnicastAddress.as_ref()
                && let Some(ip) = address.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()
            {
                found.push((a.Anonymous1.Anonymous.IfIndex, Ipv4Addr::from(ip.sin_addr.S_un.S_addr.to_ne_bytes())));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_open_port_of_a_process() {
        let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = open_port(std::process::id());
        assert_ne!(port, Some(local.local_addr().unwrap().port()), "only reachable from this PC");
        assert_eq!(open_port(u32::MAX), None);
    }

    #[test]
    fn asks_for_spotify_devices_and_recognizes_only_soloist_itself() {
        let q = question();
        assert_eq!(&q[12..30], b"\x10_spotify-connect\x04");
        assert!(q.ends_with(b"\x05local\0\0\x0c\x80\x01"));
        let id = "5a60fd16-9f18-41ca-9e23-7efff7b";
        assert_eq!(id.len(), SHORT);
        assert!(mentions(format!("..\x1f{id}\u{0}").as_bytes(), id));
        assert!(!mentions(format!("..\x29neverhush-{id}\u{0}").as_bytes(), id));
    }

    #[test]
    fn adapters_have_real_addresses() {
        for (index, address) in adapters() {
            assert!(index > 0 && !address.is_loopback() && !address.is_unspecified());
        }
    }
}
