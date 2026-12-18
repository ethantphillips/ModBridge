use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use async_tungstenite::WebSocketStream;
use async_tungstenite::tokio::{ConnectStream, connect_async_with_config};
use async_tungstenite::tungstenite::{
	Message,
	client::IntoClientRequest,
	http::{HeaderValue, Uri},
	protocol::WebSocketConfig,
};
use futures::{StreamExt, stream::FuturesUnordered};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::timeout;
use tracing::instrument::WithSubscriber;

const MAX_SESSIONS: usize = 8;
const CHUNK_SIZE: usize = 16 * 1024;
const MAX_WS_MESSAGE: usize = 1024 * 1024;
const DEFAULT_PORT: u16 = 25565;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Activity {
	Idle,
	Starting,
	StartFailed,
	Connecting,
	Waiting,
	Responded,
	Unreachable,
	NoReply,
}

struct Target {
	updates: watch::Sender<Activity>,
	local: SocketAddr,
	host: String,
	port: u16,
	endpoint: Uri,
}

struct Handshake {
	host: String,
	packet: Vec<u8>,
}

async fn cancelled(stop: &mut watch::Receiver<bool>) {
	let _ = stop.wait_for(|value| *value).await;
}

pub(super) async fn serve(
	listener: TcpListener,
	endpoint: String,
	host: String,
	port: u16,
	mut stop: watch::Receiver<bool>,
	updates: watch::Sender<Activity>,
) {
	let (Ok(local), Ok(endpoint)) =
		(listener.local_addr(), endpoint.parse::<Uri>())
	else {
		return;
	};
	let local_test = cfg!(test)
		&& endpoint.scheme_str() == Some("ws")
		&& endpoint.host() == Some("127.0.0.1");
	if !local.ip().is_loopback()
		|| host.is_empty()
		|| (endpoint.scheme_str() != Some("wss") && !local_test)
		|| endpoint.path() != "/play"
		|| endpoint.query().is_some()
	{
		return;
	}
	let target = Target {
		updates,
		local,
		host,
		port,
		endpoint,
	};
	let mut sessions = FuturesUnordered::new();
	loop {
		tokio::select! {
			biased;
			_ = cancelled(&mut stop) => break,
			Some(_) = sessions.next(), if !sessions.is_empty() => {},
			incoming = listener.accept() => {
				let Ok((client, peer)) = incoming else { return };
				if peer.ip().is_loopback() && sessions.len() < MAX_SESSIONS {
					// Tungstenite traces the serialized request and frames at TRACE.
					let session = bridge(client, &target, stop.clone());
					sessions.push(session.with_subscriber(tracing::Dispatch::none()));
				}
			}
		}
	}

	drop(listener);
	let _ = timeout(Duration::from_secs(1), async {
		while sessions.next().await.is_some() {}
	})
	.await;
}

async fn bridge(
	mut client: TcpStream,
	target: &Target,
	mut stop: watch::Receiver<bool>,
) {
	let _ = client.set_nodelay(true);
	let handshake = tokio::select! {
		biased;
		_ = cancelled(&mut stop) => return,
		result = timeout(Duration::from_secs(10), read_handshake(&mut client, target)) => result,
	};
	let Ok(Some(handshake)) = handshake else {
		return;
	};
	if is_login(&handshake.packet) {
		let result = tokio::select! {
			biased;
			_ = cancelled(&mut stop) => return,
			result = prepare_server(&target.updates) => result,
		};
		if let Err(message) = result {
			let _ = client.write_all(&login_message(message)).await;
			let _ = client.shutdown().await;
			return;
		}
	}
	target.updates.send_replace(Activity::Connecting);
	let socket = tokio::select! {
		biased;
		_ = cancelled(&mut stop) => return,
		result = timeout(Duration::from_secs(15), connect(handshake, target)) => result,
	};
	let Ok(Some(socket)) = socket else {
		target.updates.send_replace(Activity::Unreachable);
		return;
	};
	target.updates.send_replace(Activity::Waiting);
	let mut responded = false;
	let (mut sender, mut receiver) = socket.split();
	let (mut reader, mut writer) = client.split();
	let upload = async {
		let mut buffer = vec![0; CHUNK_SIZE];
		while let Ok(count) = reader.read(&mut buffer).await {
			if count == 0 {
				break;
			}
			let bytes = buffer[..count].to_vec().into();
			if sender.send(Message::Binary(bytes)).await.is_err() {
				break;
			}
		}
	};
	let download = async {
		while let Some(Ok(message)) = receiver.next().await {
			match message {
				Message::Binary(bytes) => {
					if !responded && !bytes.is_empty() {
						responded = true;
						target.updates.send_replace(Activity::Responded);
					}
					if writer.write_all(&bytes).await.is_err() {
						break;
					}
				}
				Message::Ping(_) | Message::Pong(_) => continue,
				_ => break,
			}
		}
	};
	tokio::select! {
		_ = cancelled(&mut stop) => {},
		_ = upload => {},
		_ = download => {},
	}
	if !responded {
		target.updates.send_replace(Activity::NoReply);
	}
	drop(client);
	let _ = timeout(Duration::from_secs(1), sender.close(None)).await;
}

/// The validated handshake ends in a single-byte next state. Status
/// requests (1) must never trigger a billed start, only player logins (2).
fn is_login(handshake: &[u8]) -> bool {
	handshake.last() == Some(&2)
}

async fn prepare_server(
	updates: &watch::Sender<Activity>,
) -> super::Outcome<()> {
	let Some(config) = super::RELAY.lock().await.start.clone() else {
		return Ok(());
	};
	let result = timeout(Duration::from_secs(20), async {
		if config.ensure_started().await? {
			updates.send_replace(Activity::Starting);
			loop {
				tokio::time::sleep(Duration::from_secs(3)).await;
				if config.online().await? {
					break;
				}
			}
		}
		Ok::<_, &'static str>(())
	})
	.await;
	match result {
		Ok(Ok(())) => Ok(()),
		Err(_) if *updates.borrow() == Activity::Starting => {
			Err("Exaroton is starting your server. Rejoin in a moment.")
		}
		_ => {
			updates.send_replace(Activity::StartFailed);
			Err(
				"ModBridge could not start your server. Check your Exaroton settings and credits.",
			)
		}
	}
}

fn login_message(reason: &str) -> Vec<u8> {
	let text = serde_json::json!({ "text": reason }).to_string();
	let mut packet = vec![0];
	put_varint(&mut packet, text.len() as u32);
	packet.extend_from_slice(text.as_bytes());
	let mut framed = Vec::new();
	put_varint(&mut framed, packet.len() as u32);
	framed.extend_from_slice(&packet);
	framed
}

/// Read exactly one handshake. Subsequent packets may already be buffered
/// by TCP and must follow the rewritten handshake unchanged.
async fn read_handshake(
	client: &mut TcpStream,
	target: &Target,
) -> Option<Handshake> {
	let mut length = 0;
	for shift in [0, 7, 14] {
		let byte = client.read_u8().await.ok()?;
		length |= usize::from(byte & 0x7f) << shift;
		if byte < 128 {
			break;
		}
		if shift == 14 {
			return None;
		}
	}
	if !(1..=4096).contains(&length) {
		return None;
	}
	let mut packet = vec![0; length];
	client.read_exact(&mut packet).await.ok()?;
	rewrite_handshake(&packet, target)
}

async fn connect(
	handshake: Handshake,
	target: &Target,
) -> Option<WebSocketStream<ConnectStream>> {
	let mut request = target.endpoint.clone().into_client_request().ok()?;
	let mut header = HeaderValue::from_str(&handshake.host).ok()?;
	header.set_sensitive(true);
	request.headers_mut().insert(super::SERVER_HEADER, header);
	let config = WebSocketConfig::default()
		.read_buffer_size(CHUNK_SIZE)
		.write_buffer_size(0)
		.max_write_buffer_size(CHUNK_SIZE * 4)
		.max_message_size(Some(MAX_WS_MESSAGE))
		.max_frame_size(Some(MAX_WS_MESSAGE));
	let (mut socket, _) = connect_async_with_config(request, Some(config))
		.await
		.ok()?;
	socket
		.send(Message::Binary(handshake.packet.into()))
		.await
		.ok()?;
	Some(socket)
}

fn take_varint(input: &mut &[u8]) -> Option<u32> {
	let mut value = 0;
	for shift in (0..=28).step_by(7) {
		let (&byte, rest) = input.split_first()?;
		*input = rest;
		if shift == 28 && byte > 0x0f {
			return None;
		}
		value |= u32::from(byte & 0x7f) << shift;
		if byte < 128 {
			return Some(value);
		}
	}
	None
}

fn put_varint(out: &mut Vec<u8>, mut value: u32) {
	while value >= 128 {
		out.push((value as u8) | 0x80);
		value >>= 7;
	}
	out.push(value as u8);
}

fn destination(
	target: &Target,
	name: &str,
	port: u16,
) -> Option<(Option<String>, u16)> {
	if (port == target.port || port == DEFAULT_PORT)
		&& let Some(host) = super::matched_host(&target.host, name)
	{
		return Some((Some(host), port));
	}
	let name = name.strip_suffix('.').unwrap_or(name);
	let ip = name
		.strip_prefix('[')
		.and_then(|v| v.strip_suffix(']'))
		.unwrap_or(name);
	if port == target.local.port()
		&& (name.eq_ignore_ascii_case("localhost")
			|| ip.parse::<IpAddr>().ok() == Some(target.local.ip()))
	{
		return Some((None, target.port));
	}
	None
}

/// Java 26.4 may append the originally entered address as an encoded _o
/// query parameter when the connection resolves to a different name.
fn handshake_destination(
	target: &Target,
	address: &str,
	port: u16,
) -> Option<(String, u16)> {
	let (name, query) = address.split_once('?').unwrap_or((address, ""));
	let mut selected = destination(target, name, port)?;
	let mut origins = url::form_urlencoded::parse(query.as_bytes())
		.filter(|(key, _)| key == "_o");
	if let Some((_, origin)) = origins.next() {
		if origins.next().is_some() {
			return None;
		}
		let (original, port) = origin.rsplit_once(':')?;
		selected = destination(target, original, port.parse().ok()?)?;
	}
	let host = match selected.0 {
		Some(host) => host,
		None if !target.host.starts_with(super::HASH_PREFIX) => {
			target.host.clone()
		}
		None => return None,
	};
	Some((host, selected.1))
}

fn rewrite_handshake(mut body: &[u8], target: &Target) -> Option<Handshake> {
	if take_varint(&mut body)? != 0 {
		return None;
	}
	let protocol = take_varint(&mut body)?;
	let length = take_varint(&mut body)? as usize;
	let (address, rest) = body.split_at_checked(length)?;
	let address = std::str::from_utf8(address).ok()?;
	let (port, mut rest) = rest.split_first_chunk::<2>()?;
	let state = take_varint(&mut rest)?;
	if !matches!(state, 1 | 2)
		|| !rest.is_empty()
		|| address.encode_utf16().count() > 1024
	{
		return None;
	}
	let (name, suffix) =
		address.split_at(address.find('\0').unwrap_or(address.len()));
	let (host, port) =
		handshake_destination(target, name, u16::from_be_bytes(*port))?;
	if !matches!(
		suffix,
		"" | "\0FML\0" | "\0FML2\0" | "\0FML3\0" | "\0FML4\0"
	) || host.len() + suffix.len() > 255
	{
		return None;
	}
	let mut packet = vec![0];
	put_varint(&mut packet, protocol);
	put_varint(&mut packet, (host.len() + suffix.len()) as u32);
	packet.extend_from_slice(host.as_bytes());
	packet.extend_from_slice(suffix.as_bytes());
	packet.extend_from_slice(&port.to_be_bytes());
	packet.push(state as u8);
	let mut framed = Vec::with_capacity(packet.len() + 2);
	put_varint(&mut framed, packet.len() as u32);
	framed.extend_from_slice(&packet);
	Some(Handshake {
		host,
		packet: framed,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use async_tungstenite::tokio::accept_hdr_async;
	use async_tungstenite::tungstenite::handshake::server::Request;

	const SERVER: &str = "play.example.org";
	const PORT: u16 = 25113;

	fn target() -> Target {
		Target {
			updates: watch::channel(Activity::Idle).0,
			local: "127.0.0.1:40001".parse().unwrap(),
			host: SERVER.into(),
			port: PORT,
			endpoint: "wss://relay.example.org/play".parse().unwrap(),
		}
	}

	fn body(name: &str, port: u16, state: u8) -> Vec<u8> {
		let mut packet = vec![0, 0x8a, 0x06];
		put_varint(&mut packet, name.len() as u32);
		packet.extend_from_slice(name.as_bytes());
		packet.extend_from_slice(&port.to_be_bytes());
		packet.push(state);
		packet
	}

	fn frame(packet: &[u8]) -> Vec<u8> {
		let mut bytes = Vec::new();
		put_varint(&mut bytes, packet.len() as u32);
		bytes.extend_from_slice(packet);
		bytes
	}

	#[test]
	fn status_requests_cannot_trigger_a_start() {
		let target = target();
		for state in [1, 2] {
			let validated =
				rewrite_handshake(&body(SERVER, DEFAULT_PORT, state), &target)
					.unwrap();
			assert_eq!(is_login(&validated.packet), state == 2);
		}
		let message = login_message("Rejoin");
		let mut data = message.as_slice();
		let size = take_varint(&mut data).unwrap();
		assert_eq!(size as usize, data.len());
		assert_eq!(take_varint(&mut data), Some(0));
		assert_eq!(take_varint(&mut data).unwrap() as usize, data.len());
		assert_eq!(
			serde_json::from_slice::<serde_json::Value>(data).unwrap()["text"],
			"Rejoin"
		);
	}

	#[test]
	fn preserves_virtual_host_port_and_mod_marker() {
		let target = target();
		for (address, port, expected, marker) in [
			("PLAY.Example.org.", DEFAULT_PORT, DEFAULT_PORT, "\0FML\0"),
			(SERVER, PORT, PORT, "\0FML2\0"),
			("127.0.0.1", target.local.port(), PORT, "\0FML3\0"),
			("localhost?_o=127.0.0.1%3A40001", 40001, PORT, "\0FML4\0"),
			(
				"localhost?_o=play.example.org%3A25565",
				40001,
				DEFAULT_PORT,
				"",
			),
			(
				"play.example.org?_id=session",
				DEFAULT_PORT,
				DEFAULT_PORT,
				"",
			),
		] {
			for state in [1, 2] {
				let input = body(&format!("{address}{marker}"), port, state);
				let output =
					body(&format!("{SERVER}{marker}"), expected, state);
				assert_eq!(
					rewrite_handshake(&input, &target).map(|h| h.packet),
					Some(frame(&output))
				);
			}
		}
	}

	#[test]
	fn pinned_handshakes_require_the_real_hostname() {
		let mut target = target();
		target.host = super::super::TEST_ROUTE.into();
		target.port = DEFAULT_PORT;
		for (name, port) in [
			("localhost", target.local.port()),
			("127.0.0.1", target.local.port()),
			("other.example.org", DEFAULT_PORT),
			("play.example.org", PORT),
			(
				"play.example.org?_o=other.example.org%3A25565",
				DEFAULT_PORT,
			),
		] {
			assert!(rewrite_handshake(&body(name, port, 2), &target).is_none());
		}
		for state in [1, 2] {
			let packet = body("PLAY.Example.org.\0FML2\0", DEFAULT_PORT, state);
			let valid = rewrite_handshake(&packet, &target).unwrap();
			assert_eq!(valid.host, SERVER);
			assert_eq!(
				valid.packet,
				frame(&body("play.example.org\0FML2\0", DEFAULT_PORT, state))
			);
		}
	}

	#[test]
	fn rejects_unintended_or_malformed_handshakes() {
		let target = target();
		let mut trailing = body(SERVER, PORT, 1);
		trailing.push(0);
		for input in [
			body("other.example.org", PORT, 2),
			body("127.0.0.1", PORT, 1),
			body(SERVER, 1234, 2),
			body("localhost?_o=other.example.org%3A25565", 40001, 1),
			body("localhost?_o=localhost:40001&_o=localhost:40001", 40001, 1),
			body("play.example.org\0other\0", PORT, 2),
			body(SERVER, PORT, 3),
			body(SERVER, PORT, 0),
			body(&format!("{SERVER}?x={}", "x".repeat(1024)), PORT, 1),
			trailing,
			vec![1, 0],
			vec![0, 128],
			vec![0, 128, 128, 128, 128, 16],
			vec![0, 1, 255, 10],
		] {
			assert!(rewrite_handshake(&input, &target).is_none());
		}
	}

	#[tokio::test]
	async fn transports_raw_bytes_and_closes_all_clients_on_shutdown() {
		for (stop_explicitly, pinned) in
			[(true, false), (false, false), (true, true)]
		{
			timeout(
				Duration::from_secs(5),
				round_trip(stop_explicitly, pinned),
			)
			.await
			.unwrap();
		}
	}

	async fn round_trip(stop_explicitly: bool, pinned: bool) {
		let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let local = listener.local_addr().unwrap();
		let (stop, stopped) = watch::channel(false);
		let (updates, activity) = watch::channel(Activity::Idle);
		let (route, port) = if pinned {
			(super::super::TEST_ROUTE, DEFAULT_PORT)
		} else {
			(SERVER, PORT)
		};
		let server = tokio::spawn(serve(
			listener,
			format!("ws://{}/play", backend.local_addr().unwrap()),
			route.into(),
			port,
			stopped,
			updates,
		));

		let mut rejected = TcpStream::connect(local).await.unwrap();
		rejected
			.write_all(&frame(&body("other.example.org", port, 2)))
			.await
			.unwrap();
		assert_eq!(rejected.read(&mut [0]).await.unwrap(), 0);

		let mut pending = TcpStream::connect(local).await.unwrap();
		let mut game = TcpStream::connect(local).await.unwrap();
		let address = format!(
			"localhost?_o=127.0.0.1%3A{}&x={}",
			local.port(),
			"a".repeat(128)
		);
		let mut data = if pinned {
			frame(&body("PLAY.Example.org.", DEFAULT_PORT, 1))
		} else {
			frame(&body(&address, local.port(), 1))
		};
		data.extend_from_slice(&[1, 0]);
		game.write_all(&data[..1]).await.unwrap();
		tokio::task::yield_now().await;
		game.write_all(&data[1..]).await.unwrap();

		let (peer, _) = backend.accept().await.unwrap();
		let mut socket =
			accept_hdr_async(peer, |request: &Request, response| {
				assert_eq!(request.uri(), "/play");
				assert_eq!(
					request.headers()[super::super::SERVER_HEADER],
					SERVER
				);
				assert!(!request.headers().contains_key("authorization"));
				Ok(response)
			})
			.await
			.unwrap();
		let mut expected = frame(&body(SERVER, port, 1));
		expected.extend_from_slice(&[1, 0]);
		let mut received = Vec::new();
		while received.len() < expected.len() {
			let Message::Binary(bytes) = socket.next().await.unwrap().unwrap()
			else {
				panic!("expected binary gameplay data");
			};
			received.extend_from_slice(&bytes);
		}
		assert_eq!(received, expected);
		assert_eq!(*activity.borrow(), Activity::Waiting);

		let reply = vec![0x9a; CHUNK_SIZE * 2 + 1];
		socket
			.send(Message::Binary(reply.clone().into()))
			.await
			.unwrap();
		let mut actual = vec![0; reply.len()];
		game.read_exact(&mut actual).await.unwrap();
		assert_eq!(actual, reply);
		assert_eq!(*activity.borrow(), Activity::Responded);

		if stop_explicitly {
			stop.send(true).unwrap();
		} else {
			drop(stop);
		}
		server.await.unwrap();
		assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
		assert_eq!(game.read(&mut [0]).await.unwrap(), 0);
		assert_eq!(pending.read(&mut [0]).await.unwrap(), 0);
		assert!(TcpStream::connect(local).await.is_err());
	}
}
