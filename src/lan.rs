#[cfg(not(target_os = "ios"))]
use hbb_common::whoami;
use hbb_common::{
    allow_err,
    anyhow::bail,
    config::Config,
    config::{self, RENDEZVOUS_PORT},
    log,
    protobuf::Message as _,
    rendezvous_proto::*,
    tokio::{
        self,
        sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender},
    },
    ResultType,
};

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    time::Instant,
};

type Message = RendezvousMessage;

#[cfg(not(target_os = "ios"))]
pub(super) fn start_listening() -> ResultType<()> {
    let addr = SocketAddr::from(([0, 0, 0, 0], get_broadcast_port()));
    let socket = std::net::UdpSocket::bind(addr)?;
    socket.set_read_timeout(Some(std::time::Duration::from_millis(1000)))?;
    log::info!("lan discovery listener started");
    loop {
        let mut buf = [0; 2048];
        if let Ok((len, addr)) = socket.recv_from(&mut buf) {
            if let Ok(msg_in) = Message::parse_from_bytes(&buf[0..len]) {
                match msg_in.union {
                    Some(rendezvous_message::Union::PeerDiscovery(p)) => {
                        if p.cmd == "ping"
                            && config::option2bool(
                                "enable-lan-discovery",
                                &Config::get_option("enable-lan-discovery"),
                            )
                        {
                            let id = Config::get_id();
                            if p.id == id {
                                continue;
                            }
                            if let Some(self_addr) = get_ipaddr_by_peer(&addr) {
                                let mut msg_out = Message::new();
                                let mut hostname = crate::whoami_hostname();
                                // The default hostname is "localhost" which is a bit confusing
                                if hostname == "localhost" {
                                    hostname = "unknown".to_owned();
                                }
                                let peer = PeerDiscovery {
                                    cmd: "pong".to_owned(),
                                    mac: get_mac(&self_addr),
                                    id,
                                    hostname,
                                    username: crate::platform::get_active_username(),
                                    platform: whoami::platform().to_string(),
                                    ..Default::default()
                                };
                                msg_out.set_peer_discovery(peer);
                                socket.send_to(&msg_out.write_to_bytes()?, addr).ok();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn discover() -> ResultType<()> {
    let sockets = send_query()?;
    let rx = spawn_wait_responses(sockets);
    handle_received_peers(rx).await?;

    log::info!("discover ping done");
    Ok(())
}

pub fn send_wol(id: String) {
    let interfaces = default_net::get_interfaces();
    for peer in &config::LanPeers::load().peers {
        if peer.id == id {
            for (_, mac) in peer.ip_mac.iter() {
                if let Ok(mac_addr) = mac.parse() {
                    for interface in &interfaces {
                        for ipv4 in &interface.ipv4 {
                            // remove below mask check to avoid unexpected bug
                            // if (u32::from(ipv4.addr) & u32::from(ipv4.netmask)) == (u32::from(peer_ip) & u32::from(ipv4.netmask))
                            log::info!("Send wol to {mac_addr} of {}", ipv4.addr);
                            allow_err!(wol::send_wol(mac_addr, None, Some(IpAddr::V4(ipv4.addr))));
                        }
                    }
                }
            }
            break;
        }
    }
}

#[inline]
fn get_broadcast_port() -> u16 {
    (RENDEZVOUS_PORT + 3) as _
}

fn get_mac(_ip: &IpAddr) -> String {
    #[cfg(not(target_os = "ios"))]
    if let Ok(mac) = get_mac_by_ip(_ip) {
        mac.to_string()
    } else {
        "".to_owned()
    }
    #[cfg(target_os = "ios")]
    "".to_owned()
}

#[cfg(not(target_os = "ios"))]
fn get_mac_by_ip(ip: &IpAddr) -> ResultType<String> {
    for interface in default_net::get_interfaces() {
        match ip {
            IpAddr::V4(local_ipv4) => {
                if interface.ipv4.iter().any(|x| x.addr == *local_ipv4) {
                    if let Some(mac_addr) = interface.mac_addr {
                        return Ok(mac_addr.address());
                    }
                }
            }
            IpAddr::V6(local_ipv6) => {
                if interface.ipv6.iter().any(|x| x.addr == *local_ipv6) {
                    if let Some(mac_addr) = interface.mac_addr {
                        return Ok(mac_addr.address());
                    }
                }
            }
        }
    }
    bail!("No interface found for ip: {:?}", ip);
}

// Mainly from https://github.com/shellrow/default-net/blob/cf7ca24e7e6e8e566ed32346c9cfddab3f47e2d6/src/interface/shared.rs#L4
fn get_ipaddr_by_peer<A: ToSocketAddrs>(peer: A) -> Option<IpAddr> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(_) => return None,
    };

    match socket.connect(peer) {
        Ok(()) => (),
        Err(_) => return None,
    };

    match socket.local_addr() {
        Ok(addr) => return Some(addr.ip()),
        Err(_) => return None,
    };
}

fn create_broadcast_sockets() -> Vec<UdpSocket> {
    let mut ipv4s = Vec::new();
    // TODO: maybe we should use a better way to get ipv4 addresses.
    // But currently, it's ok to use `[Ipv4Addr::UNSPECIFIED]` for discovery.
    // `default_net::get_interfaces()` causes undefined symbols error when `flutter build` on iOS simulator x86_64
    #[cfg(not(any(target_os = "ios")))]
    for interface in default_net::get_interfaces() {
        for ipv4 in &interface.ipv4 {
            ipv4s.push(ipv4.addr.clone());
        }
    }
    ipv4s.push(Ipv4Addr::UNSPECIFIED); // for robustness
    let mut sockets = Vec::new();
    for v4_addr in ipv4s {
        // removing v4_addr.is_private() check, https://github.com/rustdesk/rustdesk/issues/4663
        if let Ok(s) = UdpSocket::bind(SocketAddr::from((v4_addr, 0))) {
            if s.set_broadcast(true).is_ok() {
                sockets.push(s);
            }
        }
    }
    sockets
}

fn send_query() -> ResultType<Vec<UdpSocket>> {
    let sockets = create_broadcast_sockets();
    if sockets.is_empty() {
        bail!("Found no bindable ipv4 addresses");
    }

    let mut msg_out = Message::new();
    // We may not be able to get the mac address on mobile platforms.
    // So we need to use the id to avoid discovering ourselves.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let id = crate::ui_interface::get_id();
    // `crate::ui_interface::get_id()` will cause error:
    // `get_id()` uses async code with `current_thread`, which is not allowed in this context.
    //
    // No need to get id for desktop platforms.
    // We can use the mac address to identify the device.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let id = "".to_owned();
    let peer = PeerDiscovery {
        cmd: "ping".to_owned(),
        id,
        ..Default::default()
    };
    msg_out.set_peer_discovery(peer);
    let out = msg_out.write_to_bytes()?;
    let maddr = SocketAddr::from(([255, 255, 255, 255], get_broadcast_port()));
    for socket in &sockets {
        allow_err!(socket.send_to(&out, maddr));
    }
    log::info!("discover ping sent");
    Ok(sockets)
}

fn wait_response(
    socket: UdpSocket,
    timeout: Option<std::time::Duration>,
    tx: UnboundedSender<config::DiscoveryPeer>,
) -> ResultType<()> {
    let mut last_recv_time = Instant::now();

    let local_addr = socket.local_addr();
    let try_get_ip_by_peer = match local_addr.as_ref() {
        Err(..) => true,
        Ok(addr) => addr.ip().is_unspecified(),
    };
    let mut mac: Option<String> = None;

    socket.set_read_timeout(timeout)?;
    loop {
        let mut buf = [0; 2048];
        if let Ok((len, addr)) = socket.recv_from(&mut buf) {
            if let Ok(msg_in) = Message::parse_from_bytes(&buf[0..len]) {
                match msg_in.union {
                    Some(rendezvous_message::Union::PeerDiscovery(p)) => {
                        last_recv_time = Instant::now();
                        if p.cmd == "pong" {
                            if !crate::common::is_valid_untrusted_peer_id(&p.id) {
                                log::warn!(
                                    "Ignoring LAN discovery response from {} with invalid peer id",
                                    addr
                                );
                                continue;
                            }

                            let local_mac = if try_get_ip_by_peer {
                                if let Some(self_addr) = get_ipaddr_by_peer(&addr) {
                                    get_mac(&self_addr)
                                } else {
                                    "".to_owned()
                                }
                            } else {
                                match mac.as_ref() {
                                    Some(m) => m.clone(),
                                    None => {
                                        let m = if let Ok(local_addr) = local_addr {
                                            get_mac(&local_addr.ip())
                                        } else {
                                            "".to_owned()
                                        };
                                        mac = Some(m.clone());
                                        m
                                    }
                                }
                            };

                            if local_mac.is_empty() && p.mac.is_empty() || local_mac != p.mac {
                                allow_err!(tx.send(config::DiscoveryPeer {
                                    id: p.id.clone(),
                                    ip_mac: HashMap::from([
                                        (addr.ip().to_string(), p.mac.clone(),)
                                    ]),
                                    username: p.username.clone(),
                                    hostname: p.hostname.clone(),
                                    platform: p.platform.clone(),
                                    online: true,
                                }));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if last_recv_time.elapsed().as_millis() > 3_000 {
            break;
        }
    }
    Ok(())
}

fn spawn_wait_responses(sockets: Vec<UdpSocket>) -> UnboundedReceiver<config::DiscoveryPeer> {
    let (tx, rx) = unbounded_channel::<_>();
    for socket in sockets {
        let tx_clone = tx.clone();
        std::thread::spawn(move || {
            allow_err!(wait_response(
                socket,
                Some(std::time::Duration::from_millis(10)),
                tx_clone
            ));
        });
    }
    rx
}

async fn handle_received_peers(mut rx: UnboundedReceiver<config::DiscoveryPeer>) -> ResultType<()> {
    let mut peers = config::LanPeers::load().peers;
    peers.iter_mut().for_each(|peer| {
        peer.online = false;
    });

    let mut response_set = HashSet::new();
    let mut last_write_time: Option<Instant> = None;
    loop {
        tokio::select! {
            data = rx.recv() => match data {
                Some(mut peer) => {
                    let in_response_set = !response_set.insert(peer.id.clone());
                    if let Some(pos) = peers.iter().position(|x| x.is_same_peer(&peer) ) {
                        let peer1 = peers.remove(pos);
                        if in_response_set {
                            peer.ip_mac.extend(peer1.ip_mac);
                            peer.online = true;
                        }
                    }
                    peers.insert(0, peer);
                    if last_write_time.map(|t| t.elapsed().as_millis() > 300).unwrap_or(true)  {
                        config::LanPeers::store(&peers);
                        #[cfg(feature = "flutter")]
                        crate::flutter_ffi::main_load_lan_peers();
                        last_write_time = Some(Instant::now());
                    }
                }
                None => {
                    break
                }
            }
        }
    }

    config::LanPeers::store(&peers);
    #[cfg(feature = "flutter")]
    crate::flutter_ffi::main_load_lan_peers();
    Ok(())
}

static RECENT_LAN_DIRECT_CACHE: std::sync::OnceLock<
    std::sync::Mutex<HashMap<String, Vec<IpAddr>>>,
> = std::sync::OnceLock::new();

fn recent_lan_cache() -> &'static std::sync::Mutex<HashMap<String, Vec<IpAddr>>> {
    RECENT_LAN_DIRECT_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Record a successful LAN direct connection address for `peer_id` so subsequent
/// ID-based connections can probe it immediately.
pub fn record_lan_direct_success(peer_id: &str, ip: IpAddr) {
    if peer_id.is_empty() || ip.is_loopback() {
        return;
    }
    if let Ok(mut cache) = recent_lan_cache().lock() {
        let entry = cache.entry(peer_id.to_owned()).or_default();
        entry.retain(|x| *x != ip);
        entry.insert(0, ip);
        entry.truncate(4);
    }
}

/// Return deduplicated `ip:21118` (`RELAY_PORT + 1`) socket addresses for `peer_id`
/// from the in-memory recent LAN direct cache and persisted `LanPeers`.
pub fn get_lan_direct_addrs_for_peer(peer_id: &str) -> Vec<SocketAddr> {
    if peer_id.is_empty() {
        return Vec::new();
    }
    let port = (config::RELAY_PORT + 1) as u16;
    let mut addrs = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(cache) = recent_lan_cache().lock() {
        if let Some(ips) = cache.get(peer_id) {
            for &ip in ips {
                if seen.insert(ip) {
                    addrs.push(SocketAddr::new(ip, port));
                }
            }
        }
    }

    let peers = config::LanPeers::load().peers;
    // Prefer online entries first, then offline cached entries.
    for online_only in [true, false] {
        for peer in &peers {
            if peer.id == peer_id && peer.online == online_only {
                for ip_str in peer.ip_mac.keys() {
                    if let Ok(ip) = ip_str.parse::<IpAddr>() {
                        if !ip.is_loopback() && seen.insert(ip) {
                            addrs.push(SocketAddr::new(ip, port));
                        }
                    }
                }
            }
        }
    }
    addrs
}

/// Return true if the interface name belongs to a virtual/TUN/VPN adapter.
pub fn is_virtual_or_tun_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "lo", "utun", "tun", "tap", "ppp", "wg", "tailscale", "docker", "br-", "veth", "virbr",
        "vmnet", "vboxnet", "zt", "ham", "clash", "mihomo", "sing-box",
    ];
    PREFIXES.iter().any(|p| lower.starts_with(p) || lower.contains(p))
}

/// Return true if `ip` is not a valid physical-LAN private IPv4 candidate
/// (excludes non-private, loopback, link-local 169.254.0.0/16, CGNAT 100.64.0.0/10,
/// and benchmark/Clash fake-ip 198.18.0.0/15).
pub fn is_excluded_lan_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (octets[1] & 0xC0) == 64;
    let is_fake_ip = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
    !ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || is_cgnat || is_fake_ip
}

/// Filter and prioritize physical LAN private IPv4 candidates from `(if_name, ip, has_gateway)` tuples.
pub fn filter_lan_ipv4_candidates(candidates: &[(String, Ipv4Addr, bool)]) -> Vec<Ipv4Addr> {
    let mut with_gw = Vec::new();
    let mut without_gw = Vec::new();
    let mut seen = HashSet::new();

    for (name, ip, has_gw) in candidates {
        if is_virtual_or_tun_interface(name) || is_excluded_lan_ipv4(*ip) {
            continue;
        }
        if seen.insert(*ip) {
            if *has_gw {
                with_gw.push(*ip);
            } else {
                without_gw.push(*ip);
            }
        }
    }
    with_gw.extend(without_gw);
    with_gw
}

/// Collect local physical-NIC private IPv4 candidates, filtering out loopback,
/// link-local, 198.18.0.0/15, and virtual/TUN interfaces.
pub fn get_local_lan_ipv4_candidates() -> Vec<Ipv4Addr> {
    #[cfg(not(target_os = "ios"))]
    {
        let mut raw = Vec::new();
        for interface in default_net::get_interfaces() {
            let has_gw = interface.gateway.is_some();
            for ipv4 in &interface.ipv4 {
                raw.push((interface.name.clone(), ipv4.addr, has_gw));
            }
        }
        filter_lan_ipv4_candidates(&raw)
    }
    #[cfg(target_os = "ios")]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_lan_ipv4_candidates_excludes_virtual_and_prioritizes_gateway() {
        let input = vec![
            ("lo0".to_owned(), Ipv4Addr::new(127, 0, 0, 1), false),
            ("utun3".to_owned(), Ipv4Addr::new(198, 18, 0, 1), false),
            ("utun4".to_owned(), Ipv4Addr::new(10, 0, 0, 2), true),
            ("docker0".to_owned(), Ipv4Addr::new(172, 17, 0, 1), false),
            ("en1".to_owned(), Ipv4Addr::new(169, 254, 10, 5), false),
            ("tailscale0".to_owned(), Ipv4Addr::new(100, 64, 1, 2), false),
            ("eth1".to_owned(), Ipv4Addr::new(192, 168, 50, 10), false),
            ("en0".to_owned(), Ipv4Addr::new(192, 168, 1, 88), true),
            ("en0".to_owned(), Ipv4Addr::new(192, 168, 1, 88), true), // duplicate
            ("eth0".to_owned(), Ipv4Addr::new(8, 8, 8, 8), true),       // public
        ];
        let out = filter_lan_ipv4_candidates(&input);
        assert_eq!(
            out,
            vec![
                Ipv4Addr::new(192, 168, 1, 88),
                Ipv4Addr::new(192, 168, 50, 10),
            ]
        );
    }
}
