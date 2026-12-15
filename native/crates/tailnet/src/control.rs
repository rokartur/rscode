//! The control plane, from the page: the node registers its keys, learns its tailnet, and stays online. The protocol
//! (ts2021: a Noise IK handshake, then HTTP/2 inside it) is `tailscale-core`'s; this carries it over a WebSocket, as
//! tsconnect does, and builds the three requests.

use tailscale_core::transport::{AsyncConn, base64_std};
use tailscale_core::{h2, noise};

use crate::netmap::{self, Netmap};
use crate::web::{self, Socket};

const HOST: &str = "controlplane.tailscale.com";
/// The capability version the requests are written for.
const VERSION: u32 = 90;
/// The node's name in the tailnet's list of machines.
const HOSTNAME: &str = "rscode-web";
/// The wait before a dropped connection is opened again.
const RETRY: u64 = 5_000;

/// The node's three private keys, kept in the page's storage so a reload is the same node and needs no new login.
#[derive(Clone)]
pub struct Identity {
    pub machine: [u8; 32],
    pub node: [u8; 32],
    pub disco: [u8; 32],
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(bytes)
}

pub fn public(private: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*private)).to_bytes()
}

const KEYS: [&str; 3] = ["rscode.tailnet.machineKey", "rscode.tailnet.nodeKey", "rscode.tailnet.discoKey"];

impl Identity {
    /// The stored keys, each made and stored when it is not there.
    pub fn load() -> Identity {
        let key = |name: &str| {
            web::stored(name).as_deref().and_then(unhex).unwrap_or_else(|| {
                let mut key = [0; 32];
                getrandom::getrandom(&mut key).expect("the page has a random source");
                web::store(name, Some(&hex(&key)));
                key
            })
        };
        Identity { machine: key(KEYS[0]), node: key(KEYS[1]), disco: key(KEYS[2]) }
    }

    /// The node is forgotten: the next `load` is a new one, to log in again.
    pub fn forget() {
        KEYS.iter().for_each(|name| web::store(name, None));
    }
}

pub enum Registration {
    /// The node is not in a tailnet yet: its owner lets it in at this page.
    Login(String),
    /// In, but waiting for an admin of the tailnet to approve the machine.
    Approval,
    Ready,
}

pub struct Control {
    session: h2::AsyncH2<Socket>,
    identity: Identity,
}

/// A text field of a JSON object; None when the text is no object or has no such field.
fn text_field(json: &str, field: &str) -> Option<String> {
    Some(serde_json::from_str::<serde_json::Value>(json).ok()?.get(field)?.as_str()?.to_owned())
}

impl Control {
    pub async fn open(identity: &Identity) -> Result<Control, String> {
        // {"legacyPublicKey":"mkey:…","publicKey":"mkey:…"}
        let keys = web::fetch_text(&format!("https://{HOST}/key?v={VERSION}")).await?;
        let key = text_field(&keys, "publicKey").and_then(|key| unhex(key.trim_start_matches("mkey:"))).ok_or("the control plane sent no key")?;
        let (handshake, initiation) = noise::start(&identity.machine, &key).map_err(|error| error.to_string())?;
        // controlhttp's browser dial: the handshake's first message in the query, the protocol as the subprotocol.
        let initiation = base64_std(&initiation).replace('+', "%2B").replace('/', "%2F").replace('=', "%3D");
        let socket = Socket::connect(&format!("wss://{HOST}/ts2021?X-Tailscale-Handshake={initiation}"), "tailscale-control-protocol").await?;
        let mut connection = AsyncConn::from_stream(socket);
        let (kind, payload) = connection.read_frame().await.map_err(|error| error.to_string())?;
        if kind != noise::MSG_RESPONSE {
            return Err("the control plane refused the handshake".into());
        }
        let transport = handshake.complete(&payload).map_err(|error| error.to_string())?;
        let (session, _) = h2::AsyncH2::start(connection, transport, HOST.into()).await.map_err(|error| error.to_string())?;
        Ok(Control { session, identity: identity.clone() })
    }

    fn hostinfo(home: u32) -> String {
        format!(r#"{{"Hostname":"{HOSTNAME}","OS":"js","GoArch":"wasm","NetInfo":{{"WorkingIPv4":true,"PreferredDERP":{home}}}}}"#)
    }

    /// Registers the node's keys. An ephemeral node: the tailnet drops it some time after its page is gone.
    pub async fn register(&mut self) -> Result<Registration, String> {
        let (machine, node, disco) = (hex(&public(&self.identity.machine)), hex(&public(&self.identity.node)), hex(&public(&self.identity.disco)));
        let request = format!(r#"{{"Version":{VERSION},"NodeKey":"nodekey:{node}","MachineKey":"mkey:{machine}","DiscoKey":"discokey:{disco}","Hostinfo":{},"Ephemeral":true}}"#, Self::hostinfo(0));
        let (status, response) = self.session.post_json("/machine/register", request.as_bytes()).await.map_err(|error| error.to_string())?;
        let response = String::from_utf8_lossy(&response);
        // The status is 0 when the core read none from the answer's headers: only an error status is one.
        if status >= 400 {
            return Err(format!("the control plane answered {status}: {}", response.chars().take(200).collect::<String>()));
        }
        if let Some(url) = text_field(&response, "AuthURL").filter(|url| !url.is_empty()) {
            return Ok(Registration::Login(url));
        }
        let authorized = serde_json::from_str::<serde_json::Value>(&response).is_ok_and(|response| response["MachineAuthorized"] == true);
        Ok(if authorized { Registration::Ready } else { Registration::Approval })
    }

    fn map_request(&self, home: u32, stream: bool) -> String {
        let (node, disco) = (hex(&public(&self.identity.node)), hex(&public(&self.identity.disco)));
        format!(r#"{{"Version":{VERSION},"NodeKey":"nodekey:{node}","DiscoKey":"discokey:{disco}","Endpoints":[],"Hostinfo":{},"Stream":{stream},"KeepAlive":{stream},"OmitPeers":false,"Compress":""}}"#, Self::hostinfo(home))
    }

    /// The tailnet as it is now. `home` is the DERP region this node says it listens on.
    pub async fn netmap(&mut self, home: u32) -> Result<Netmap, String> {
        let (status, mut body) = self.session.post_json("/machine/map", self.map_request(home, false).as_bytes()).await.map_err(|error| error.to_string())?;
        if status >= 400 {
            return Err(format!("the control plane answered {status} to the map request"));
        }
        let message = if body.first() == Some(&b'{') { body } else { netmap::messages(&mut body).into_iter().next().unwrap_or_default() };
        netmap::parse(&message).ok_or_else(|| "the control plane's map could not be read".into())
    }

    /// Keeps the node online, listening on DERP region `home`, until `superseded` says another call took over: the
    /// control plane tells the other machines where the node is, and an ephemeral node with no open map request is
    /// soon removed. A connection that drops is opened again.
    pub fn stay_online(self, home: u32, superseded: impl Fn() -> bool + 'static) {
        wasm_bindgen_futures::spawn_local(async move {
            let identity = self.identity.clone();
            let mut control = Some(self);
            while !superseded() {
                if let Some(mut control) = control.take() {
                    let request = control.map_request(home, true);
                    if let Ok(stream) = control.session.post_stream("/machine/map", request.as_bytes()).await {
                        // The updates themselves are not read: a connection is to the machine picked before it.
                        while control.session.read_data(stream).await.is_ok() {}
                    }
                }
                web::sleep(RETRY).await;
                if let Ok(mut opened) = Control::open(&identity).await {
                    control = matches!(opened.register().await, Ok(Registration::Ready)).then_some(opened);
                }
            }
        });
    }
}
