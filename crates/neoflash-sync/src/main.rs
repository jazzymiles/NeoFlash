//! An optional relay for the WebSocket transport used by published remote SharedObjects.
//! Room updates are serialized in arrival order. The server validates and stores AMF values per key.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{self, Write},
    net::{Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use neoflash_core::{AmfNode, AmfValue, amf_decode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore, mpsc},
    time::timeout,
};
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
        protocol::WebSocketConfig,
    },
};

const MAX_FRAME: usize = 512 * 1024;
const MAX_STATE: usize = 256 * 1024;
const MAX_FIELDS: usize = 1024;
type Fields = BTreeMap<String, WireValue>;
#[derive(Clone)]
struct Outbox {
    tx: mpsc::Sender<String>,
    overflow: Arc<Notify>,
}

impl Outbox {
    fn send(&self, message: String) -> Result<(), &'static str> {
        self.tx.try_send(message).map_err(|_| {
            self.overflow.notify_one();
            "Client send queue is full."
        })
    }
}
type RoomKey = (String, String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireValue {
    encoding: u8,
    bytes: String,
}

impl WireValue {
    fn version(&self) -> String {
        let mut hash = Sha256::new();
        hash.update([self.encoding]);
        hash.update(self.bytes.as_bytes());
        format!("{:x}", hash.finalize())
    }

    fn valid(&self, arguments: bool) -> bool {
        if self.bytes.len() > MAX_STATE {
            return false;
        }
        let Ok(bytes) = STANDARD.decode(&self.bytes) else {
            return false;
        };
        let Ok(decoded) = amf_decode(self.encoding, &bytes) else {
            return false;
        };
        if decoded.consumed != bytes.len() {
            return false;
        }
        if !arguments {
            return true;
        }
        let AmfValue::Ref(index) = decoded.graph.root else {
            return false;
        };
        matches!(decoded.graph.nodes.get(index), Some(AmfNode::Array{dense,entries,..}) if entries.is_empty() && dense.len() <= 256)
    }
}

#[derive(Default)]
struct Room {
    persistent: bool,
    fields: Fields,
    peers: HashMap<u64, (u64, Outbox)>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StorageOp {
    Load,
    Save,
}

#[cfg(test)]
type StorageHook = Arc<dyn Fn(&RoomKey, StorageOp) + Send + Sync>;

struct RoomActor {
    state: tokio::sync::Mutex<RoomSlot>,
}

enum RoomSlot {
    Uninitialized,
    Active(Room),
    Evicted,
}

#[derive(Default)]
struct RelayIndex {
    rooms: HashMap<RoomKey, Arc<RoomActor>>,
    peer_rooms: HashMap<u64, HashSet<RoomKey>>,
}

#[derive(Default)]
struct Relay {
    store: Option<PathBuf>,
    index: Mutex<RelayIndex>,
    #[cfg(test)]
    storage_hook: Option<StorageHook>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
}

fn field_name(name: &str) -> bool {
    valid_name(name) && !matches!(name, "__proto__" | "constructor" | "prototype")
}

fn parse_origin_inner(raw: &str, allow_root_slash: bool) -> Result<String, &'static str> {
    use tokio_tungstenite::tungstenite::http::Uri;
    const BAD_ORIGIN: &str = "Use an exact HTTP(S) origin with no credentials, path or query.";
    if raw.is_empty()
        || raw != raw.trim()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains(['@', '*', '#', '?', '\\'])
    {
        return Err(BAD_ORIGIN);
    }
    if !allow_root_slash && raw.ends_with('/') {
        return Err(BAD_ORIGIN);
    }
    let uri: Uri = raw
        .parse()
        .map_err(|_| "Supply an HTTP(S) publication origin.")?;
    let authority = uri
        .authority()
        .ok_or("The publication origin needs a host.")?;
    let scheme_raw = uri
        .scheme_str()
        .ok_or("The publication origin needs a scheme.")?;
    let scheme = if scheme_raw.eq_ignore_ascii_case("http") {
        "http"
    } else if scheme_raw.eq_ignore_ascii_case("https") {
        "https"
    } else {
        return Err(BAD_ORIGIN);
    };
    if uri.query().is_some() || uri.path() != "/" {
        return Err(BAD_ORIGIN);
    }
    let auth_str = authority.as_str();
    if auth_str.is_empty() || auth_str.contains(['@', '*']) {
        return Err(BAD_ORIGIN);
    }
    let (host_canon, rest) = if auth_str.starts_with('[') {
        let close = auth_str.find(']').ok_or(BAD_ORIGIN)?;
        let ipv6_raw = &auth_str[1..close];
        let ipv6: Ipv6Addr = ipv6_raw.parse().map_err(|_| BAD_ORIGIN)?;
        (format!("[{ipv6}]"), &auth_str[close + 1..])
    } else {
        if auth_str.contains(['[', ']']) {
            return Err(BAD_ORIGIN);
        }
        let (host_part, port_part) = match auth_str.find(':') {
            Some(idx) => (&auth_str[..idx], &auth_str[idx..]),
            None => (auth_str, ""),
        };
        if host_part.is_empty() || port_part.strip_prefix(':').is_some_and(|p| p.contains(':')) {
            return Err(BAD_ORIGIN);
        }
        (host_part.to_ascii_lowercase(), port_part)
    };
    let port = if rest.is_empty() {
        None
    } else {
        let port_digits = rest.strip_prefix(':').ok_or(BAD_ORIGIN)?;
        if port_digits.is_empty() || !port_digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BAD_ORIGIN);
        }
        let parsed: u16 = port_digits.parse().map_err(|_| BAD_ORIGIN)?;
        if parsed == 0 {
            return Err(BAD_ORIGIN);
        }
        Some(parsed)
    };
    let default_port = if scheme == "http" { 80 } else { 443 };
    match port.filter(|&p| p != default_port) {
        Some(p) => Ok(format!("{scheme}://{host_canon}:{p}")),
        None => Ok(format!("{scheme}://{host_canon}")),
    }
}

fn publication_origin(raw: &str) -> Result<String, &'static str> {
    parse_origin_inner(raw, true)
}

fn request_origin(raw: &str) -> Option<String> {
    parse_origin_inner(raw, false).ok()
}

fn room_file_for_store(store: Option<&Path>, key: &RoomKey) -> Option<PathBuf> {
    let mut hash = Sha256::new();
    hash.update(key.0.as_bytes());
    hash.update([0]);
    hash.update(key.1.as_bytes());
    store.map(|dir| dir.join(format!("{:x}.json", hash.finalize())))
}

fn load_room_fields_from_disk(store: Option<&Path>, key: &RoomKey) -> Result<Fields, &'static str> {
    let file = room_file_for_store(store, key).ok_or("Persistent rooms require --store DIR.")?;
    match fs::metadata(&file) {
        Ok(m) if m.len() <= MAX_STATE as u64 => {
            let bytes = fs::read(&file).map_err(|_| "Cannot read stored room.")?;
            let fields: Fields =
                serde_json::from_slice(&bytes).map_err(|_| "Invalid stored room.")?;
            if fields.len() > MAX_FIELDS
                || fields
                    .iter()
                    .any(|(k, v)| !field_name(k) || !v.valid(false))
            {
                return Err("Invalid stored room fields.");
            }
            Ok(fields)
        }
        Ok(_) => Err("Stored room exceeds its limit."),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Fields::new()),
        Err(_) => Err("Cannot open stored room."),
    }
}

fn count_persisted_room_files(dir: &Path) -> Result<usize, &'static str> {
    let entries = fs::read_dir(dir).map_err(|_| "Cannot read room directory.")?;
    let mut count = 0usize;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(".json"))
        {
            count += 1;
            if count >= 1024 {
                break;
            }
        }
    }
    Ok(count)
}

fn save_room_bytes_to_disk(file: &Path, bytes: &[u8]) -> Result<(), &'static str> {
    let parent = file.parent().ok_or("Persistent storage unavailable.")?;
    if !file.exists() && count_persisted_room_files(parent)? >= 1024 {
        return Err("Persistent room limit reached.");
    }
    let mut tmp =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| "Cannot write stored room.")?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| "Cannot save stored room.")?;
    tmp.persist(file)
        .map_err(|_| "Cannot commit stored room.")?;
    Ok(())
}

struct PreparedMutation {
    next_fields: Fields,
    event: Value,
    rejected: BTreeMap<String, Option<WireValue>>,
    encoded_bytes: Vec<u8>,
}

fn prepare_room_mutation(
    room: &Room,
    key: &RoomKey,
    op: &str,
    message: &Value,
) -> Result<PreparedMutation, &'static str> {
    let mut event = json!({"type":"so","op":op,"room":key.1});
    let mut rejected: BTreeMap<String, Option<WireValue>> = BTreeMap::new();
    let mut fields = Fields::new();
    if op == "patch" {
        let patch: BTreeMap<String, Option<WireValue>> =
            serde_json::from_value(message["fields"].clone())
                .map_err(|_| "Invalid property updates.")?;
        if patch.len() > MAX_FIELDS {
            return Err("Too many property updates.");
        }
        let expected: Option<BTreeMap<String, Option<String>>> = message
            .get("expected")
            .map(|v| {
                serde_json::from_value(v.clone()).map_err(|_| "Invalid offline field versions.")
            })
            .transpose()?;
        if expected
            .as_ref()
            .is_some_and(|values| !values.keys().eq(patch.keys()))
        {
            return Err("Missing offline field version.");
        }
        if expected.as_ref().is_some_and(|fields| {
            fields
                .values()
                .flatten()
                .any(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
        }) {
            return Err("Invalid offline field version.");
        }
        let mut accepted = BTreeMap::new();
        let mut versions = BTreeMap::new();
        fields = room.fields.clone();
        for (field_key, value) in patch {
            if !field_name(&field_key) || value.as_ref().is_some_and(|v| !v.valid(false)) {
                return Err("Invalid AMF property update.");
            }
            let current = fields.get(&field_key);
            if let Some(checks) = &expected
                && current.map(WireValue::version) != checks[&field_key]
                && current != value.as_ref()
            {
                rejected.insert(field_key, current.cloned());
                continue;
            }
            accepted.insert(field_key.clone(), value.clone());
            match value {
                Some(v) => {
                    versions.insert(field_key.clone(), v.version());
                    fields.insert(field_key, v);
                }
                None => {
                    fields.remove(&field_key);
                }
            }
        }
        event["fields"] = json!(accepted);
        event["versions"] = json!(versions);
    }
    let encoded_bytes = serde_json::to_vec(&fields).map_err(|_| "Cannot encode room.")?;
    if fields.len() > MAX_FIELDS || encoded_bytes.len() > MAX_STATE {
        return Err("Room storage limit reached.");
    }
    Ok(PreparedMutation {
        next_fields: fields,
        event,
        rejected,
        encoded_bytes,
    })
}

fn broadcast_room_event(
    room: &Room,
    peer: u64,
    op: &str,
    event: &Value,
    rejected: &BTreeMap<String, Option<WireValue>>,
) {
    // A slow recipient is disconnected; it will obtain a fresh snapshot when it rejoins.
    for (id, (token, channel)) in &room.peers {
        if *id != peer && op == "patch" && event["fields"].as_object().is_some_and(|v| v.is_empty())
        {
            continue;
        }
        let mut outgoing = event.clone();
        outgoing["sub"] = json!(token);
        outgoing["own"] = json!(*id == peer);
        if *id == peer && !rejected.is_empty() {
            outgoing["rejected"] = json!(rejected.keys().collect::<Vec<_>>());
            for (key, value) in rejected {
                outgoing["fields"][key] = json!(value);
                if let Some(v) = value {
                    outgoing["versions"][key] = json!(v.version());
                }
            }
        }
        let _ = channel.send(outgoing.to_string());
    }
}

impl Relay {
    #[cfg(test)]
    fn file(&self, key: &RoomKey) -> Option<PathBuf> {
        room_file_for_store(self.store.as_deref(), key)
    }

    #[cfg(test)]
    fn load(&self, key: &RoomKey) -> Result<Fields, &'static str> {
        load_room_fields_from_disk(self.store.as_deref(), key)
    }

    #[cfg(test)]
    fn active_room_count(&self) -> usize {
        self.index.lock().unwrap().rooms.len()
    }

    async fn load_async(&self, key: &RoomKey) -> Result<Fields, &'static str> {
        let store = self.store.clone();
        if store.is_none() {
            return Err("Persistent rooms require --store DIR.");
        }
        let key_owned = key.clone();
        #[cfg(test)]
        let hook = self.storage_hook.clone();
        tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(ref h) = hook {
                h(&key_owned, StorageOp::Load);
            }
            load_room_fields_from_disk(store.as_deref(), &key_owned)
        })
        .await
        .map_err(|_| "Cannot open stored room.")?
    }

    async fn save_async(&self, key: &RoomKey, bytes: Vec<u8>) -> Result<(), &'static str> {
        let file = room_file_for_store(self.store.as_deref(), key)
            .ok_or("Persistent storage unavailable.")?;
        #[cfg(test)]
        let key_owned = key.clone();
        #[cfg(test)]
        let hook = self.storage_hook.clone();
        tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(ref h) = hook {
                h(&key_owned, StorageOp::Save);
            }
            save_room_bytes_to_disk(&file, &bytes)
        })
        .await
        .map_err(|_| "Cannot save stored room.")?
    }

    fn evict_actor_locked(&self, key: &RoomKey, actor: &Arc<RoomActor>, slot: &mut RoomSlot) {
        *slot = RoomSlot::Evicted;
        let mut idx = self.index.lock().unwrap();
        if idx
            .rooms
            .get(key)
            .is_some_and(|cur| Arc::ptr_eq(cur, actor))
        {
            idx.rooms.remove(key);
        }
    }

    fn record_peer_join(&self, peer: u64, key: &RoomKey) {
        let mut idx = self.index.lock().unwrap();
        idx.peer_rooms.entry(peer).or_default().insert(key.clone());
    }

    fn unrecord_peer_join(&self, peer: u64, key: &RoomKey) {
        let mut idx = self.index.lock().unwrap();
        if let Some(rooms) = idx.peer_rooms.get_mut(&peer) {
            rooms.remove(key);
            if rooms.is_empty() {
                idx.peer_rooms.remove(&peer);
            }
        }
    }

    async fn leave(&self, key: &RoomKey, peer: u64) {
        let actor = self.index.lock().unwrap().rooms.get(key).cloned();
        let Some(actor) = actor else {
            self.unrecord_peer_join(peer, key);
            return;
        };
        let mut slot = actor.state.lock().await;
        self.unrecord_peer_join(peer, key);
        if let RoomSlot::Active(room) = &mut *slot {
            room.peers.remove(&peer);
            if room.peers.is_empty() {
                self.evict_actor_locked(key, &actor, &mut slot);
            }
        }
    }

    async fn leave_if_subscribed(&self, key: &RoomKey, peer: u64, sub: u64) {
        let actor = self.index.lock().unwrap().rooms.get(key).cloned();
        let Some(actor) = actor else {
            return;
        };
        let mut slot = actor.state.lock().await;
        if let RoomSlot::Active(room) = &mut *slot
            && room.peers.get(&peer).is_some_and(|p| p.0 == sub)
        {
            room.peers.remove(&peer);
            self.unrecord_peer_join(peer, key);
            if room.peers.is_empty() {
                self.evict_actor_locked(key, &actor, &mut slot);
            }
        }
    }

    async fn leave_all(&self, peer: u64) {
        let joined: Vec<RoomKey> = self
            .index
            .lock()
            .unwrap()
            .peer_rooms
            .remove(&peer)
            .into_iter()
            .flatten()
            .collect();
        for key in joined {
            self.leave(&key, peer).await;
        }
    }

    async fn apply(
        &self,
        key: &RoomKey,
        peer: u64,
        sub: u64,
        out: &Outbox,
        message: &Value,
    ) -> Result<(), &'static str> {
        let op = message["op"].as_str().ok_or("Missing operation.")?;
        if op == "join" {
            let persistent = message["persistent"]
                .as_bool()
                .ok_or("Invalid persistence.")?;
            loop {
                let actor = {
                    let mut idx = self.index.lock().unwrap();
                    if let Some(existing) = idx.rooms.get(key) {
                        existing.clone()
                    } else {
                        if idx.rooms.len() >= 256 {
                            return Err("Active room limit reached.");
                        }
                        let created = Arc::new(RoomActor {
                            state: tokio::sync::Mutex::new(RoomSlot::Uninitialized),
                        });
                        idx.rooms.insert(key.clone(), created.clone());
                        created
                    }
                };
                let mut slot = actor.state.lock().await;
                if matches!(*slot, RoomSlot::Evicted) {
                    continue;
                }
                if matches!(*slot, RoomSlot::Uninitialized) {
                    let fields = if persistent {
                        match self.load_async(key).await {
                            Ok(loaded) => loaded,
                            Err(err) => {
                                self.evict_actor_locked(key, &actor, &mut slot);
                                return Err(err);
                            }
                        }
                    } else {
                        Fields::new()
                    };
                    *slot = RoomSlot::Active(Room {
                        persistent,
                        fields,
                        ..Room::default()
                    });
                }
                let RoomSlot::Active(room) = &mut *slot else {
                    unreachable!();
                };
                if room.persistent != persistent {
                    if room.peers.is_empty() {
                        self.evict_actor_locked(key, &actor, &mut slot);
                    }
                    return Err("Room persistence differs from its existing subscription.");
                }
                if room.peers.contains_key(&peer) {
                    return Err("Room is already joined.");
                }
                let versions: BTreeMap<_, _> =
                    room.fields.iter().map(|(k, v)| (k, v.version())).collect();
                if let Err(err) = out.send(
                    json!({"type":"so","op":"snapshot","room":key.1,"sub":sub,"fields":room.fields,"versions":versions})
                        .to_string(),
                ) {
                    if room.peers.is_empty() {
                        self.evict_actor_locked(key, &actor, &mut slot);
                    }
                    return Err(err);
                }
                room.peers.insert(peer, (sub, out.clone()));
                self.record_peer_join(peer, key);
                return Ok(());
            }
        }

        let actor = self
            .index
            .lock()
            .unwrap()
            .rooms
            .get(key)
            .cloned()
            .ok_or("Join the room first.")?;
        let mut slot = actor.state.lock().await;
        let RoomSlot::Active(room) = &mut *slot else {
            return Err("Join the room first.");
        };
        if room.peers.get(&peer).map(|p| p.0) != Some(sub) {
            return Err("Unknown room subscription.");
        }
        match op {
            "flush" => {
                out.send(json!({"type":"so","op":"flushed","room":key.1,"sub":sub}).to_string())
            }
            "leave" => {
                room.peers.remove(&peer);
                self.unrecord_peer_join(peer, key);
                if room.peers.is_empty() {
                    self.evict_actor_locked(key, &actor, &mut slot);
                }
                Ok(())
            }
            "patch" | "clear" => {
                let prepared = prepare_room_mutation(room, key, op, message)?;
                if room.persistent {
                    self.save_async(key, prepared.encoded_bytes).await?;
                }
                room.fields = prepared.next_fields;
                broadcast_room_event(room, peer, op, &prepared.event, &prepared.rejected);
                Ok(())
            }
            "call" => {
                let method = message["method"]
                    .as_str()
                    .filter(|s| field_name(s))
                    .ok_or("Invalid callback name.")?;
                let args: WireValue = serde_json::from_value(message["args"].clone())
                    .map_err(|_| "Invalid callback arguments.")?;
                if !args.valid(true) {
                    return Err("Invalid AMF callback arguments.");
                }
                let event = json!({
                    "type": "so",
                    "op": "call",
                    "room": key.1,
                    "method": method,
                    "args": message["args"].clone(),
                });
                let empty_rejected = BTreeMap::new();
                broadcast_room_event(room, peer, op, &event, &empty_rejected);
                Ok(())
            }
            _ => Err("Unknown room operation."),
        }
    }
}

type InFlightApply =
    Pin<Box<dyn std::future::Future<Output = (RoomKey, u64, Result<(), &'static str>)> + Send>>;

async fn session(stream: TcpStream, id: u64, relay: Arc<Relay>, origins: Arc<Vec<String>>) {
    let mut path = String::new();
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    // The tungstenite callback requires an owned HTTP response for handshake rejection.
    #[allow(clippy::result_large_err)]
    let handshake = accept_hdr_async_with_config(
        stream,
        |req: &Request, res: Response| {
            let origin = req
                .headers()
                .get("origin")
                .and_then(|s| s.to_str().ok())
                .and_then(request_origin);
            let allowed = origin.as_deref().is_some_and(|req_orig| {
                origins.iter().any(|o| {
                    o == req_orig || publication_origin(o).ok().as_deref() == Some(req_orig)
                })
            });
            if !allowed || req.uri().query().is_some() || req.uri().path().len() > 1024 {
                return Err(tokio_tungstenite::tungstenite::http::Response::builder()
                    .status(403)
                    .body(Some(
                        "Use an allowed publication Origin and a plain application path."
                            .to_owned(),
                    ))
                    .unwrap());
            }
            path = req.uri().path().to_owned();
            Ok(res)
        },
        Some(config),
    );
    let Ok(Ok(mut ws)) = timeout(Duration::from_secs(5), handshake).await else {
        return;
    };
    let (sender, mut rx) = mpsc::channel::<String>(32);
    let tx = Outbox {
        tx: sender,
        overflow: Arc::new(Notify::new()),
    };
    let mut in_flight: Option<InFlightApply> = None;
    loop {
        tokio::select! {
            biased;
            _ = tx.overflow.notified() => break,
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                if !matches!(timeout(Duration::from_secs(5), ws.send(Message::text(msg))).await, Ok(Ok(()))) {
                    break;
                }
            }
            done = async { in_flight.as_mut().unwrap().await }, if in_flight.is_some() => {
                in_flight = None;
                let (key, sub, result) = done;
                if let Err(reason) = result {
                    if tx.send(
                        json!({"type":"so","op":"error","room":key.1,"sub":sub,"description":reason}).to_string()
                    ).is_err() {
                        break;
                    }
                    relay.leave_if_subscribed(&key, id, sub).await;
                }
            }
            incoming = ws.next(), if in_flight.is_none() => {
                let Some(Ok(message)) = incoming else { break };
                if message.is_close() { break; }
                if !message.is_text() { continue; }
                let Ok(msg) = serde_json::from_str::<Value>(message.to_text().unwrap()) else { break };
                if msg["type"] == "nc_hello" { continue; }
                if msg["type"] != "so" { break; }
                let Some(name) = msg["room"].as_str().filter(|n| valid_name(n)) else { break };
                let Some(sub) = msg["sub"].as_u64().filter(|n| *n > 0) else { break };
                let key = (path.clone(), name.to_owned());
                let relay_task = relay.clone();
                let out_task = tx.clone();
                let key_task = key.clone();
                let handle = tokio::spawn(async move {
                    relay_task.apply(&key_task, id, sub, &out_task, &msg).await
                });
                in_flight = Some(Box::pin(async move {
                    let res = handle.await.unwrap_or(Err("Internal relay task error."));
                    (key, sub, res)
                }));
            }
        }
    }
    drop(in_flight);
    relay.leave_all(id).await;
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut bind: SocketAddr = "127.0.0.1:8090".parse()?;
    let mut origins = Vec::new();
    let mut store = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => bind = args.next().ok_or("missing bind address")?.parse()?,
            "--origin" => origins.push(publication_origin(
                &args.next().ok_or("missing publication origin")?,
            )?),
            "--store" => store = Some(PathBuf::from(args.next().ok_or("missing store directory")?)),
            "-h" | "--help" => {
                println!(
                    "neoflash-sync --origin ORIGIN [--origin ORIGIN] [--bind 127.0.0.1:8090] [--store DIR]"
                );
                return Ok(());
            }
            _ => return Err(format!("Unknown option: {arg}").into()),
        }
    }
    if origins.is_empty() {
        return Err("Supply --origin with the exact HTTP(S) publication origin.".into());
    }
    if let Some(dir) = &store {
        fs::create_dir_all(dir)?;
    }
    let relay = Arc::new(Relay {
        store,
        ..Relay::default()
    });
    let origins = Arc::new(origins);
    let listener = TcpListener::bind(bind).await?;
    println!("LISTENING {}", listener.local_addr()?);
    let limit = Arc::new(Semaphore::new(64));
    let mut next = 0;
    loop {
        let (s, _) = match listener.accept().await {
            Ok(conn) => conn,
            Err(err) => {
                eprintln!("neoflash-sync accept error: {err}");
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                continue;
            }
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        next += 1;
        let relay = relay.clone();
        let origins = origins.clone();
        tokio::spawn(async move {
            session(s, next, relay, origins).await;
            drop(permit);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_origins_and_complete_amf_fields() {
        assert_eq!(
            publication_origin("http://localhost:8000").unwrap(),
            "http://localhost:8000"
        );
        assert_eq!(
            publication_origin("https://movie.example/").unwrap(),
            "https://movie.example"
        );
        for origin in [
            "null",
            "*",
            "https://*.example",
            "file://host/",
            "https://movie.example/player",
        ] {
            assert!(publication_origin(origin).is_err());
        }
        let value = |bytes: &[u8]| WireValue {
            encoding: 3,
            bytes: STANDARD.encode(bytes),
        };
        assert!(value(&[3]).valid(false)); // AMF3 true
        assert!(!value(&[3, 3]).valid(false)); // Two top-level values
        assert!(!value(&[3]).valid(true)); // Calls carry a bounded argument array
        assert!(value(&[9, 1, 1]).valid(true)); // Empty array
    }

    const FUZZ_SEED: u64 = 0x4E46_3437_3200;

    struct DeterministicRng {
        state: u64,
    }

    impl DeterministicRng {
        fn new(seed: u64) -> Self {
            Self { state: seed }
        }

        fn next_u64(&mut self) -> u64 {
            self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn next_usize(&mut self, upper: usize) -> usize {
            if upper <= 1 {
                0
            } else {
                (self.next_u64() as usize) % upper
            }
        }

        fn mutate_bytes(&mut self, base: &[u8]) -> Vec<u8> {
            let mut buf = base.to_vec();
            if buf.is_empty() {
                return vec![self.next_u64() as u8];
            }
            let ops = 1 + self.next_usize(4);
            for _ in 0..ops {
                let pos = self.next_usize(buf.len());
                match self.next_usize(5) {
                    0 => buf[pos] ^= 1u8 << (self.next_usize(8) as u8),
                    1 => buf[pos] = self.next_u64() as u8,
                    2 => {
                        let del = 1 + self.next_usize((buf.len() - pos).min(8));
                        buf.drain(pos..pos + del);
                        if buf.is_empty() {
                            buf.push(b'{');
                        }
                    }
                    3 if buf.len() < 4096 => {
                        let snippet = [
                            b"\"__proto__\"".as_slice(),
                            b"\"constructor\"",
                            b"\"prototype\"",
                            b"18446744073709551615",
                            b"-1",
                            b"null",
                            b"\"\\u0000\"",
                        ][self.next_usize(7)];
                        buf.splice(pos..pos, snippet.iter().copied());
                    }
                    _ => buf[pos] = b'"',
                }
            }
            buf
        }
    }

    fn make_outbox(cap: usize) -> (Outbox, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel(cap);
        (
            Outbox {
                tx,
                overflow: Arc::new(Notify::new()),
            },
            rx,
        )
    }

    #[tokio::test(flavor = "current_thread")]
    async fn t472_sync_relay_protocol_and_storage_fuzz() {
        let mut rng = DeterministicRng::new(FUZZ_SEED);
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Origin validation boundaries
        for bad_origin in [
            "",
            "http://",
            "https://user:pass@example.com",
            "https://example.com?x=1",
            "https://example.com/subpath",
            "ws://example.com",
            "wss://example.com",
            "http://exam*ple.com",
            "http://example.com:99999",
            "http://\0bad.example",
        ] {
            assert!(publication_origin(bad_origin).is_err(), "{bad_origin}");
        }

        // 2. WireValue bounds (> MAX_STATE, > 256 callback args, associative AMF3 array)
        let oversized_wv = WireValue {
            encoding: 3,
            bytes: "A".repeat(MAX_STATE + 4),
        };
        assert!(!oversized_wv.valid(false));
        assert!(!oversized_wv.valid(true));

        // AMF3 dense array with 257 `true` items: header `(257 << 1) | 1 = 515` -> U29 `[0x84, 0x03]`
        let mut args_257 = vec![0x09, 0x84, 0x03, 0x01];
        args_257.resize(4 + 257, 0x03);
        let wv_257 = WireValue {
            encoding: 3,
            bytes: STANDARD.encode(&args_257),
        };
        assert!(wv_257.valid(false));
        assert!(!wv_257.valid(true)); // > 256 callback arguments must be rejected!

        // 3. Stored room corruption & size/field limits
        let relay = Relay {
            store: Some(dir.path().to_path_buf()),
            ..Relay::default()
        };
        let key = ("/app".to_owned(), "lobby".to_owned());
        let room_file = relay.file(&key).unwrap();

        // Oversized file > MAX_STATE
        fs::write(&room_file, vec![b' '; MAX_STATE + 1]).unwrap();
        assert_eq!(relay.load(&key), Err("Stored room exceeds its limit."));

        // Corrupted JSON prefix truncations
        let valid_wv = WireValue {
            encoding: 3,
            bytes: STANDARD.encode([0x04, 0x2A]), // AMF3 int 42
        };
        let valid_room_bytes =
            serde_json::to_vec(&BTreeMap::from([("score".to_owned(), valid_wv.clone())])).unwrap();
        for trunc in 0..valid_room_bytes.len() {
            fs::write(&room_file, &valid_room_bytes[..trunc]).unwrap();
            let _ = relay.load(&key);
        }

        // Prototype-pollution keys in stored file
        for forbidden in ["__proto__", "constructor", "prototype", "bad\u{0007}key"] {
            let bad_bytes =
                serde_json::to_vec(&BTreeMap::from([(forbidden.to_owned(), valid_wv.clone())]))
                    .unwrap();
            fs::write(&room_file, bad_bytes).unwrap();
            assert_eq!(relay.load(&key), Err("Invalid stored room fields."));
        }
        let _ = fs::remove_file(&room_file);

        // 4. Active room cap (256 rooms)
        let (out, mut rx) = make_outbox(512);
        for i in 0..256 {
            let rk = ("/app".to_owned(), format!("r_{i}"));
            relay
                .apply(&rk, 1, 1, &out, &json!({"op":"join","persistent":false}))
                .await
                .unwrap();
            let _ = rx.try_recv();
        }
        assert_eq!(
            relay
                .apply(
                    &("/app".to_owned(), "r_overflow".to_owned()),
                    1,
                    1,
                    &out,
                    &json!({"op":"join","persistent":false}),
                )
                .await,
            Err("Active room limit reached.")
        );
        for i in 0..256 {
            relay.leave(&("/app".to_owned(), format!("r_{i}")), 1).await;
        }
        assert_eq!(relay.active_room_count(), 0);

        // 5. Join persistent room + CAS conflict + forbidden keys + 300 seeded PRNG JSON mutations
        relay
            .apply(&key, 1, 7, &out, &json!({"op":"join","persistent":true}))
            .await
            .unwrap();
        let _ = rx.try_recv();

        for forbidden in ["__proto__", "constructor", "prototype", "", "a\0b"] {
            assert!(
                relay
                    .apply(
                        &key,
                        1,
                        7,
                        &out,
                        &json!({"op":"patch","fields":{forbidden: &valid_wv}}),
                    )
                    .await
                    .is_err()
            );
        }

        // Valid patch followed by stale-CAS patch (exercises `rejected` path)
        relay
            .apply(
                &key,
                1,
                7,
                &out,
                &json!({"op":"patch","fields":{"score": &valid_wv}}),
            )
            .await
            .unwrap();
        let _ = rx.try_recv();
        let stale_hex = "0".repeat(64);
        let alt_wv = WireValue {
            encoding: 3,
            bytes: STANDARD.encode([0x04, 0x07]),
        };
        relay
            .apply(
                &key,
                1,
                7,
                &out,
                &json!({
                    "op":"patch",
                    "fields":{"score": &alt_wv},
                    "expected":{"score": stale_hex}
                }),
            )
            .await
            .unwrap();
        let cas_reply: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(cas_reply["rejected"], json!(["score"]));

        let seed_frames = [
            json!({"type":"so","room":"lobby","sub":7,"op":"patch","fields":{"hp":{"encoding":3,"bytes":"BC o="}}}),
            json!({"type":"so","room":"lobby","sub":7,"op":"call","method":"ping","args":{"encoding":3,"bytes":"CQEB"}}),
            json!({"type":"so","room":"lobby","sub":7,"op":"flush"}),
            json!({"type":"so","room":"lobby","sub":7,"op":"clear"}),
        ];
        for iter in 0..300 {
            let base = serde_json::to_vec(&seed_frames[iter % seed_frames.len()]).unwrap();
            let mutated = rng.mutate_bytes(&base);
            if let Ok(val) = serde_json::from_slice::<Value>(&mutated) {
                let (fuzz_out, _fuzz_rx) = make_outbox(64);
                let _ = relay.apply(&key, 1, 7, &fuzz_out, &val).await;
            }
        }
    }

    #[tokio::test]
    async fn t472_sync_websocket_handshake_and_oversized_frame_bounds() {
        use tokio::io::AsyncWriteExt;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let mut rng = DeterministicRng::new(FUZZ_SEED ^ 0x55AA);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = Arc::new(Relay::default());
        let origins = Arc::new(vec!["http://localhost:8000".to_owned()]);

        let srv_relay = relay.clone();
        let srv_origins = origins.clone();
        let server_task = tokio::spawn(async move {
            let mut next_id = 0u64;
            while let Ok((stream, _)) = listener.accept().await {
                next_id += 1;
                let r = srv_relay.clone();
                let o = srv_origins.clone();
                tokio::spawn(async move {
                    session(stream, next_id, r, o).await;
                });
            }
        });

        // 1. Raw truncated / garbage TCP bytes must close cleanly without panicking
        for raw_garbage in [
            b"".as_slice(),
            b"GET / HTTP/1.1\r\n",
            b"\xFF\x00\xFE\x01garbage\r\n\r\n",
        ] {
            let mut tcp = TcpStream::connect(addr).await.unwrap();
            let _ = tcp.write_all(raw_garbage).await;
            let _ = tcp.shutdown().await;
        }

        // 2. Disallowed Origin, query string, and >1024-byte path must be rejected with HTTP 403
        let long_path = format!("/{}", "a".repeat(1030));
        for (uri, origin) in [
            (format!("ws://{addr}/room"), "http://evil.example"),
            (format!("ws://{addr}/room?token=1"), "http://localhost:8000"),
            (format!("ws://{addr}{long_path}"), "http://localhost:8000"),
        ] {
            let mut req = uri.into_client_request().unwrap();
            req.headers_mut().insert("Origin", origin.parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let err = tokio_tungstenite::client_async(req, tcp)
                .await
                .expect_err("invalid handshake must be rejected");
            let msg = err.to_string();
            assert!(msg.contains("403"), "expected HTTP 403, got: {msg}");
        }

        // 3. Valid client sending binary frames, nc_hello, forbidden patch, and PRNG-mutated JSON frames
        {
            let mut req = format!("ws://{addr}/game").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "http://localhost:8000".parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let (mut ws, _) = tokio_tungstenite::client_async(req, tcp).await.unwrap();

            // Binary frames & nc_hello are ignored without disconnecting
            ws.send(Message::Binary(vec![0xDE, 0xAD, 0xBE, 0xEF].into()))
                .await
                .unwrap();
            ws.send(Message::text(r#"{"type":"nc_hello"}"#))
                .await
                .unwrap();

            // Join + error recovery
            ws.send(Message::text(
                r#"{"type":"so","room":"arena","sub":1,"op":"join","persistent":false}"#,
            ))
            .await
            .unwrap();
            let snap = ws.next().await.unwrap().unwrap();
            let snap_val: Value = serde_json::from_str(snap.to_text().unwrap()).unwrap();
            assert_eq!(snap_val["op"], "snapshot");

            ws.send(Message::text(
                r#"{"type":"so","room":"arena","sub":1,"op":"patch","fields":{"__proto__":null}}"#,
            ))
            .await
            .unwrap();
            let err_frame = ws.next().await.unwrap().unwrap();
            let err_val: Value = serde_json::from_str(err_frame.to_text().unwrap()).unwrap();
            assert_eq!(err_val["op"], "error");
            let _ = ws.close(None).await;
        }

        // 4. Deeply nested JSON (500 levels) & 25 mutated text frames + > MAX_FRAME (512 KiB) rejection
        for payload in [
            format!("{}0{}", "[".repeat(500), "]".repeat(500)),
            "x".repeat(MAX_FRAME + 4096),
        ] {
            let mut req = format!("ws://{addr}/game").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "http://localhost:8000".parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let (mut ws, _) = tokio_tungstenite::client_async_with_config(
                req,
                tcp,
                Some(
                    WebSocketConfig::default()
                        .max_message_size(None)
                        .max_frame_size(None),
                ),
            )
            .await
            .unwrap();
            let _ = ws.send(Message::text(payload)).await;
            // Server must close or reject cleanly without panicking
            let _ = timeout(Duration::from_millis(200), ws.next()).await;
        }

        for _ in 0..25 {
            let mut req = format!("ws://{addr}/game").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "http://localhost:8000".parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let (mut ws, _) = tokio_tungstenite::client_async(req, tcp).await.unwrap();
            let raw = rng.mutate_bytes(
                br#"{"type":"so","room":"r","sub":1,"op":"join","persistent":false}"#,
            );
            let txt = String::from_utf8_lossy(&raw).into_owned();
            let _ = ws.send(Message::text(txt)).await;
            let _ = ws.close(None).await;
        }

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            relay.active_room_count(),
            0,
            "all disconnected fuzz sessions must clean up relay rooms"
        );
        server_task.abort();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn t511_rt09_origin_canonicalization_and_handshake_parity() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let valid_cases = [
            ("HTTP://Example.COM:80", "http://example.com"),
            ("http://Example.COM:80/", "http://example.com"),
            ("HTTPS://Example.COM:443", "https://example.com"),
            ("https://Example.COM:443/", "https://example.com"),
            ("http://Example.COM:443", "http://example.com:443"),
            ("https://Example.COM:80", "https://example.com:80"),
            ("http://[::1]:8080", "http://[::1]:8080"),
            ("http://[::1]:80", "http://[::1]"),
            ("HTTPS://[2001:DB8::1]:443/", "https://[2001:db8::1]"),
            ("https://[2001:DB8::1]:8443", "https://[2001:db8::1]:8443"),
        ];
        for (raw, expected) in valid_cases {
            assert_eq!(publication_origin(raw).unwrap(), expected, "raw={raw}");
        }

        for rejected in [
            "https://example.com/path",
            "https://example.com//",
            "https://example.com/?",
            "https://example.com?query=1",
            "https://example.com#frag",
            "https://user@example.com",
            "https://user:pw@example.com",
            "https://*.example.com",
            "http://example.com:0",
            "http://example.com:",
            "http://example.com:+80",
            "http://[::1:8080",
            "http://[not-ipv6]:8080",
            " https://example.com",
            "https://example.com ",
        ] {
            assert!(
                publication_origin(rejected).is_err(),
                "expected rejection for {rejected:?}"
            );
        }

        // Configure relay with non-canonicalized CLI inputs (`HTTPS://Example.COM:443/`,
        // `http://Example.COM:443`, `http://[::1]:8080`) and verify browser-canonicalized
        // `Origin` headers succeed while cross-port/cross-scheme/path headers fail with 403.
        let configured_origins = Arc::new(vec![
            publication_origin("HTTPS://Example.COM:443/").unwrap(),
            publication_origin("http://Example.COM:443").unwrap(),
            publication_origin("http://[::1]:8080").unwrap(),
        ]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = Arc::new(Relay::default());
        let srv_relay = relay.clone();
        let srv_origins = configured_origins.clone();
        let server_task = tokio::spawn(async move {
            let mut next_id = 0u64;
            while let Ok((stream, _)) = listener.accept().await {
                next_id += 1;
                let r = srv_relay.clone();
                let o = srv_origins.clone();
                tokio::spawn(async move {
                    session(stream, next_id, r, o).await;
                });
            }
        });

        for accepted_header in [
            "https://example.com",
            "HTTPS://EXAMPLE.COM:443",
            "http://example.com:443",
            "http://[::1]:8080",
        ] {
            let mut req = format!("ws://{addr}/pub").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", accepted_header.parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let (mut ws, _) = tokio_tungstenite::client_async(req, tcp)
                .await
                .unwrap_or_else(|e| panic!("expected {accepted_header} to pass, got {e}"));
            let _ = ws.close(None).await;
        }

        for rejected_header in [
            "http://example.com",
            "https://example.com:80",
            "https://example.com/",
            "https://example.com/app",
            "http://[::1]",
        ] {
            let mut req = format!("ws://{addr}/pub").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", rejected_header.parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let err = tokio_tungstenite::client_async(req, tcp)
                .await
                .expect_err("mismatched or non-origin header must fail");
            assert!(
                err.to_string().contains("403"),
                "expected 403 for {rejected_header}, got {err}"
            );
        }

        server_task.abort();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn t511_rt05_slow_room_persistence_never_blocks_other_rooms_and_preserves_order() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let dir = tempfile::tempdir().expect("tempdir");
        let (entered_save_tx, mut entered_save_rx) = mpsc::unbounded_channel::<()>();
        let (release_save_tx, release_save_rx) = std::sync::mpsc::channel::<()>();
        let release_save_rx = Mutex::new(release_save_rx);
        let pause_first_save = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let pause_flag = pause_first_save.clone();

        let hook: StorageHook = Arc::new(move |key: &RoomKey, op: StorageOp| {
            if key.1 == "slow_room"
                && op == StorageOp::Save
                && pause_flag.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let _ = entered_save_tx.send(());
                let _ = release_save_rx.lock().unwrap().recv();
            }
        });

        let relay = Arc::new(Relay {
            store: Some(dir.path().to_path_buf()),
            storage_hook: Some(hook),
            ..Relay::default()
        });
        let origins = Arc::new(vec!["https://example.com".to_owned()]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_relay = relay.clone();
        let srv_origins = origins.clone();
        let server_task = tokio::spawn(async move {
            let mut next_id = 0u64;
            while let Ok((stream, _)) = listener.accept().await {
                next_id += 1;
                let r = srv_relay.clone();
                let o = srv_origins.clone();
                tokio::spawn(async move {
                    session(stream, next_id, r, o).await;
                });
            }
        });

        let connect_client = || async {
            let mut req = format!("ws://{addr}/app").into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "https://example.com".parse().unwrap());
            let tcp = TcpStream::connect(addr).await.unwrap();
            let (ws, _) = tokio_tungstenite::client_async(req, tcp).await.unwrap();
            ws
        };

        let mut ws_a1 = connect_client().await;
        let mut ws_a2 = connect_client().await;
        let mut ws_b1 = connect_client().await;
        let mut ws_b2 = connect_client().await;

        // Join Room A (persistent) on A1 and A2.
        for ws in [&mut ws_a1, &mut ws_a2] {
            ws.send(Message::text(
                r#"{"type":"so","room":"slow_room","sub":1,"op":"join","persistent":true}"#,
            ))
            .await
            .unwrap();
            let snap: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(snap["op"], "snapshot");
        }

        let wv_10 = WireValue {
            encoding: 3,
            bytes: STANDARD.encode([0x04, 0x0A]),
        };
        let wv_20 = WireValue {
            encoding: 3,
            bytes: STANDARD.encode([0x04, 0x14]),
        };

        // A1 sends persistent patch #1 on slow_room -> blocks inside save_room_bytes_to_disk on worker thread.
        ws_a1
            .send(Message::text(
                json!({
                    "type": "so",
                    "room": "slow_room",
                    "sub": 1,
                    "op": "patch",
                    "fields": { "score": &wv_10 }
                })
                .to_string(),
            ))
            .await
            .unwrap();

        timeout(Duration::from_secs(2), entered_save_rx.recv())
            .await
            .expect("Room A save should enter background worker")
            .unwrap();

        // Queue patch #2 from A2 onto Room A while patch #1 is mid-fsync (expects patch #1's version!).
        ws_a2
            .send(Message::text(
                json!({
                    "type": "so",
                    "room": "slow_room",
                    "sub": 1,
                    "op": "patch",
                    "fields": { "score": &wv_20 },
                    "expected": { "score": wv_10.version() }
                })
                .to_string(),
            ))
            .await
            .unwrap();

        // Durable ack for Room A patch #1 must NOT arrive before persistence finishes.
        assert!(
            timeout(Duration::from_millis(40), ws_a1.next())
                .await
                .is_err(),
            "Room A must not acknowledge durable patch before persistence completes"
        );

        // Meanwhile, Room B (also persistent!) joins, patches, calls, and flushes with zero stall!
        for ws in [&mut ws_b1, &mut ws_b2] {
            ws.send(Message::text(
                r#"{"type":"so","room":"fast_room","sub":2,"op":"join","persistent":true}"#,
            ))
            .await
            .unwrap();
            let snap: Value = serde_json::from_str(
                timeout(Duration::from_millis(500), ws.next())
                    .await
                    .expect("Room B join must not stall behind Room A")
                    .unwrap()
                    .unwrap()
                    .to_text()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(snap["op"], "snapshot");
        }

        ws_b1
            .send(Message::text(
                json!({
                    "type": "so",
                    "room": "fast_room",
                    "sub": 2,
                    "op": "patch",
                    "fields": { "turn": &wv_10 }
                })
                .to_string(),
            ))
            .await
            .unwrap();

        let b1_ack: Value = serde_json::from_str(
            timeout(Duration::from_millis(500), ws_b1.next())
                .await
                .expect("Room B persistent patch must complete while Room A is blocked")
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(b1_ack["op"], "patch");
        assert_eq!(b1_ack["own"], json!(true));

        let b2_bcast: Value = serde_json::from_str(
            timeout(Duration::from_millis(500), ws_b2.next())
                .await
                .expect("Room B peer must receive broadcast without delay")
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(b2_bcast["op"], "patch");
        assert_eq!(b2_bcast["own"], json!(false));

        ws_b1
            .send(Message::text(
                r#"{"type":"so","room":"fast_room","sub":2,"op":"call","method":"ping","args":{"encoding":3,"bytes":"CQEB"}}"#,
            ))
            .await
            .unwrap();
        let b2_call: Value = serde_json::from_str(
            timeout(Duration::from_millis(500), ws_b2.next())
                .await
                .expect("Room B call must deliver without delay")
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(b2_call["op"], "call");
        assert_eq!(b2_call["method"], "ping");
        let _ = timeout(Duration::from_millis(500), ws_b1.next())
            .await
            .unwrap();

        // Release Room A's blocked persistence and verify strict version order (patch #1 -> patch #2).
        release_save_tx.send(()).unwrap();

        let a1_msg1: Value = serde_json::from_str(
            timeout(Duration::from_secs(2), ws_a1.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        let a1_msg2: Value = serde_json::from_str(
            timeout(Duration::from_secs(2), ws_a1.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(a1_msg1["fields"]["score"], json!(wv_10));
        assert_eq!(a1_msg1["own"], json!(true));
        assert_eq!(a1_msg2["fields"]["score"], json!(wv_20));
        assert_eq!(a1_msg2["own"], json!(false));
        assert!(a1_msg2.get("rejected").is_none());

        let persisted = relay
            .load(&("/app".to_owned(), "slow_room".to_owned()))
            .unwrap();
        assert_eq!(persisted.get("score"), Some(&wv_20));

        for mut ws in [ws_a1, ws_a2, ws_b1, ws_b2] {
            let _ = ws.close(None).await;
        }
        server_task.abort();
    }
}
