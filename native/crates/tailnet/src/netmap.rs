//! What the control plane tells a node about its tailnet (tailcfg.MapResponse), read for the three things a
//! connection needs: this node's address, the other machines, and the relay each is reached through.

use std::collections::HashMap;
use std::net::Ipv4Addr;

use serde::Deserialize;
use tailscale_core::peers::parse_keyed_hex;

/// A machine of the tailnet.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    /// Its host name.
    pub name: String,
    pub address: Ipv4Addr,
    pub os: String,
    /// Its node key: its WireGuard public key.
    pub key: [u8; 32],
    /// The DERP region it listens on.
    pub derp: u32,
    pub online: bool,
    /// When the control plane last heard from it, in seconds since 1970; None while it is online or never seen.
    pub last_seen: Option<u64>,
    /// The host keys of its Tailscale SSH server, in authorized_keys form; empty when it runs none.
    pub ssh_host_keys: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Netmap {
    /// This node's address; None until the tailnet let it in.
    pub address: Option<Ipv4Addr>,
    pub machines: Vec<Machine>,
    /// The host of each DERP region's first relay.
    pub relays: HashMap<u32, String>,
}

impl Netmap {
    /// The relay of `region`; Tailscale's own regions answer at this name when the map names none.
    pub fn relay(&self, region: u32) -> String {
        self.relays.get(&region).cloned().unwrap_or_else(|| format!("derp{region}.tailscale.com"))
    }
}

#[derive(Deserialize)]
struct Response {
    #[serde(rename = "Node")]
    node: Option<Node>,
    #[serde(rename = "Peers")]
    peers: Option<Vec<Node>>,
    #[serde(rename = "DERPMap")]
    derp_map: Option<DerpMap>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "Key")]
    key: Option<String>,
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Addresses")]
    addresses: Option<Vec<String>>,
    /// Before capability version 111: `127.3.3.40:<region>`.
    #[serde(rename = "DERP")]
    derp: Option<String>,
    #[serde(rename = "HomeDERP")]
    home_derp: Option<u32>,
    #[serde(rename = "Online")]
    online: Option<bool>,
    #[serde(rename = "LastSeen")]
    last_seen: Option<String>,
    #[serde(rename = "Hostinfo")]
    hostinfo: Option<Hostinfo>,
}

#[derive(Deserialize)]
struct Hostinfo {
    #[serde(rename = "Hostname")]
    hostname: Option<String>,
    #[serde(rename = "OS")]
    os: Option<String>,
    #[serde(rename = "sshHostKeys")]
    ssh_host_keys: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct DerpMap {
    #[serde(rename = "Regions")]
    regions: Option<HashMap<String, Region>>,
}

#[derive(Deserialize)]
struct Region {
    #[serde(rename = "Nodes")]
    nodes: Option<Vec<RelayNode>>,
}

#[derive(Deserialize)]
struct RelayNode {
    #[serde(rename = "HostName")]
    host_name: Option<String>,
}

fn address(node: &Node) -> Option<Ipv4Addr> {
    node.addresses.iter().flatten().find_map(|address| address.split('/').next()?.parse().ok())
}

/// An RFC 3339 time in UTC (`2024-05-01T12:34:56.789Z`), as the control plane writes them, in seconds since 1970.
fn unix_seconds(time: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<u64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if year < 1970 || !(1..=12).contains(&month) || !time.ends_with('Z') {
        return None;
    }
    // Days from the civil date, with the year starting in March so the leap day is its last.
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    const EPOCH: u64 = 1969 * 365 + 1969 / 4 - 1969 / 100 + 1969 / 400 + (10 * 153 + 2) / 5;
    Some((days - EPOCH) * 86400 + hour * 3600 + minute * 60 + second)
}

/// Reads one map response; None when it is not one.
pub fn parse(json: &[u8]) -> Option<Netmap> {
    let response: Response = serde_json::from_slice(json).ok()?;
    let machines = response.peers.unwrap_or_default().into_iter().filter_map(|node| {
        let address = address(&node)?;
        let key = parse_keyed_hex(node.key.as_deref()?)?;
        let derp = node.home_derp.filter(|&region| region != 0).or_else(|| node.derp.as_deref()?.rsplit(':').next()?.parse().ok())?;
        let hostinfo = node.hostinfo.unwrap_or(Hostinfo { hostname: None, os: None, ssh_host_keys: None });
        // A node's name is its DNS name; the host name is what its owner called it.
        let name = hostinfo.hostname.filter(|name| !name.is_empty()).or_else(|| Some(node.name?.split('.').next()?.to_owned()))?;
        Some(Machine { name, address, os: hostinfo.os.unwrap_or_default(), key, derp, online: node.online.unwrap_or(false), last_seen: node.last_seen.as_deref().and_then(unix_seconds), ssh_host_keys: hostinfo.ssh_host_keys.unwrap_or_default() })
    });
    let relays = response.derp_map.and_then(|map| map.regions).unwrap_or_default().into_iter().filter_map(|(id, region)| Some((id.parse().ok()?, region.nodes?.into_iter().next()?.host_name?)));
    Some(Netmap { address: response.node.as_ref().and_then(address), machines: machines.collect(), relays: relays.collect() })
}

/// The messages of a map response body: each is its length in 4 bytes, little endian, then its JSON. Takes the whole
/// ones from the front of `body`.
pub fn messages(body: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    loop {
        let Some(length) = body.get(..4).map(|length| u32::from_le_bytes(length.try_into().unwrap()) as usize) else { return found };
        if body.len() < 4 + length {
            return found;
        }
        found.push(body[4..4 + length].to_vec());
        body.drain(..4 + length);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "nodekey:0101010101010101010101010101010101010101010101010101010101010101";

    #[test]
    fn a_map_response_gives_the_address_the_machines_and_the_relays() {
        let json = format!(
            r#"{{"Node":{{"Addresses":["100.64.0.7/32","fd7a:115c:a1e0::7/128"]}},
            "Peers":[
              {{"Key":"{KEY}","Name":"build.example.ts.net.","Addresses":["100.64.0.9/32"],"DERP":"127.3.3.40:4","Online":true,"Hostinfo":{{"Hostname":"build","OS":"linux","sshHostKeys":["ssh-ed25519 AAAA"]}}}},
              {{"Key":"{KEY}","Name":"phone.example.ts.net.","Addresses":["100.64.0.10/32"],"HomeDERP":12,"LastSeen":"2024-03-01T00:00:10.5Z","Hostinfo":{{"OS":"iOS"}}}},
              {{"Key":"{KEY}","Name":"no-relay.example.ts.net.","Addresses":["100.64.0.11/32"]}}
            ],
            "DERPMap":{{"Regions":{{"4":{{"RegionID":4,"Nodes":[{{"HostName":"derp4f.example.com"}}]}}}}}}}}"#
        );
        let netmap = parse(json.as_bytes()).unwrap();
        assert_eq!(netmap.address, Some(Ipv4Addr::new(100, 64, 0, 7)));
        let build = Machine { name: "build".into(), address: Ipv4Addr::new(100, 64, 0, 9), os: "linux".into(), key: [1; 32], derp: 4, online: true, last_seen: None, ssh_host_keys: vec!["ssh-ed25519 AAAA".into()] };
        let phone = Machine { name: "phone".into(), address: Ipv4Addr::new(100, 64, 0, 10), os: "iOS".into(), key: [1; 32], derp: 12, online: false, last_seen: Some(1_709_251_210), ssh_host_keys: Vec::new() };
        assert_eq!(netmap.machines, [build, phone], "a machine without a relay cannot be reached and is left out");
        assert_eq!(netmap.relay(4), "derp4f.example.com");
        assert_eq!(netmap.relay(12), "derp12.tailscale.com");
    }

    #[test]
    fn times_are_seconds_since_1970() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2000-02-29T12:00:00.123456789Z"), Some(951_825_600));
        assert_eq!(unix_seconds("2026-12-14T08:30:15Z"), Some(1_797_237_015));
        assert_eq!(unix_seconds("0001-01-01T00:00:00Z"), None);
        assert_eq!(unix_seconds("soon"), None);
    }

    #[test]
    fn messages_are_taken_whole() {
        let mut body = vec![2, 0, 0, 0, b'{', b'}', 3, 0, 0, 0, b'{'];
        assert_eq!(messages(&mut body), [b"{}".to_vec()]);
        body.extend(b" }");
        assert_eq!(messages(&mut body), [b"{ }".to_vec()]);
        assert!(body.is_empty());
    }
}
