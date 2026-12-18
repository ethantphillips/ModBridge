use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use tokio::sync::Mutex;

use super::{Outcome, credential};

const INVALID: &str = "Check the exaroton server ID and API token.";
const UNAVAILABLE: &str = "Could not reach exaroton. Try again later.";
const BUSY: &str = "Check the server status on exaroton before joining.";
const START_ERROR: &str =
	"Could not start the server. Check your exaroton account and credits.";
const STORE_ERROR: &str = "Could not access saved exaroton settings.";

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
	id: String,
	token: String,
	name: String,
	address: String,
}

#[derive(Clone)]
pub(super) struct Config {
	saved: Saved,
	client: reqwest::Client,
	last_start: Arc<Mutex<Option<Instant>>>,
	#[cfg(test)]
	test_server: Option<std::net::SocketAddr>,
}

#[derive(Deserialize)]
struct Reply<T> {
	success: bool,
	data: Option<T>,
}

#[derive(Deserialize)]
struct Server {
	id: String,
	name: String,
	address: String,
	status: u8,
	shared: bool,
}

#[derive(Debug, PartialEq)]
enum Action {
	Start,
	Join,
	Wait,
}

fn action(status: u8) -> Outcome<Action> {
	match status {
		0 => Ok(Action::Start),
		1 => Ok(Action::Join),
		2 | 4 | 6 | 8 | 10 => Ok(Action::Wait),
		_ => Err(BUSY),
	}
}

impl Config {
	fn new(saved: Saved) -> Outcome<Self> {
		if saved.id.len() != 16
			|| !saved.id.bytes().all(|b| b.is_ascii_alphanumeric())
			|| saved.token.is_empty()
			|| !saved.token.bytes().all(|b| b.is_ascii_graphic())
		{
			return Err(INVALID);
		}
		let mut auth =
			HeaderValue::from_str(&format!("Bearer {}", saved.token))
				.map_err(|_| INVALID)?;
		auth.set_sensitive(true);
		let mut headers = HeaderMap::new();
		headers.insert(AUTHORIZATION, auth);
		let client = reqwest::Client::builder()
			.https_only(true)
			.no_proxy()
			.default_headers(headers)
			.redirect(reqwest::redirect::Policy::none())
			.retry(reqwest::retry::never())
			.timeout(Duration::from_secs(6))
			.build()
			.map_err(|_| UNAVAILABLE)?;
		Ok(Self {
			saved,
			client,
			last_start: Arc::default(),
			#[cfg(test)]
			test_server: None,
		})
	}

	pub(super) async fn verify(
		server_id: String,
		token: String,
	) -> Outcome<Self> {
		let mut config = Self::new(Saved {
			id: server_id.trim().into(),
			token: token.trim().into(),
			name: String::new(),
			address: String::new(),
		})?;
		let server = config.details().await?;
		config.saved.name = server.name;
		config.saved.address = server.address;
		Ok(config)
	}

	pub(super) fn name(&self) -> &str {
		&self.saved.name
	}

	pub(super) fn encode(&self) -> Outcome<Vec<u8>> {
		let bytes = serde_json::to_vec(&self.saved).map_err(|_| STORE_ERROR)?;
		credential(&bytes, true).map_err(|_| STORE_ERROR)
	}

	pub(super) fn decode(bytes: &[u8]) -> Outcome<Self> {
		let data = credential(bytes, false).map_err(|_| STORE_ERROR)?;
		let saved: Saved =
			serde_json::from_slice(&data).map_err(|_| STORE_ERROR)?;
		if saved.name.is_empty() || saved.address.is_empty() {
			return Err(STORE_ERROR);
		}
		Self::new(saved)
	}

	async fn request<T: serde::de::DeserializeOwned>(
		&self,
		suffix: &str,
		error: &'static str,
	) -> Outcome<Option<T>> {
		let url = format!(
			"https://api.exaroton.com/v1/servers/{}{suffix}",
			self.saved.id
		);
		#[cfg(test)]
		let url = match self.test_server {
			Some(addr) => url
				.replace("https://api.exaroton.com", &format!("http://{addr}")),
			None => url,
		};
		let response =
			self.client.get(url).send().await.map_err(|_| UNAVAILABLE)?;
		match response.status().as_u16() {
			200 => {}
			401 | 403 | 404 => return Err(INVALID),
			429 | 500..=599 => return Err(UNAVAILABLE),
			_ => return Err(error),
		}
		let reply: Reply<T> = response.json().await.map_err(|_| error)?;
		reply.success.then_some(reply.data).ok_or(error)
	}

	async fn details(&self) -> Outcome<Server> {
		let server: Server = self.request("", INVALID).await?.ok_or(INVALID)?;
		if server.shared {
			return Err(
				"Use the server owner's exaroton account for automatic starts.",
			);
		}
		if server.id != self.saved.id
			|| server.name.trim().is_empty()
			|| server.address.trim().is_empty()
			|| (!self.saved.address.is_empty()
				&& !server.address.eq_ignore_ascii_case(&self.saved.address))
		{
			return Err(INVALID);
		}
		Ok(server)
	}

	pub(super) async fn online(&self) -> Outcome<bool> {
		Ok(action(self.details().await?.status)? == Action::Join)
	}

	/// Serialize join attempts and allow time for an accepted start to be
	/// reflected in the server status. Never retry an ambiguous start request.
	pub(super) async fn ensure_started(&self) -> Outcome<bool> {
		let mut last = self.last_start.lock().await;
		match action(self.details().await?.status)? {
			Action::Join => Ok(false),
			Action::Wait => Ok(true),
			Action::Start => {
				if last.is_some_and(|at| at.elapsed() < Duration::from_secs(30))
				{
					return Ok(true);
				}
				*last = Some(Instant::now());
				self.request::<IgnoredAny>("/start/", START_ERROR).await?;
				Ok(true)
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_offline_servers_can_start() {
		assert_eq!(action(0), Ok(Action::Start));
		assert_eq!(action(1), Ok(Action::Join));
		for status in [2, 4, 6, 8, 10] {
			assert_eq!(action(status), Ok(Action::Wait));
		}
		for status in [3, 5, 7, 9, 11, 255] {
			assert!(action(status).is_err());
		}
	}

	#[test]
	fn validates_saved_credentials_and_shares_start_lock() {
		let mut saved = Saved {
			id: "0123456789abcdef".into(),
			token: "test-fixture".into(),
			name: "example".into(),
			address: "example.exaroton.me".into(),
		};
		let config = Config::new(saved.clone()).unwrap();
		assert!(Arc::ptr_eq(&config.last_start, &config.clone().last_start));
		let restored = Config::decode(&config.encode().unwrap()).unwrap();
		assert_eq!(restored.name(), "example");
		assert_eq!(restored.saved.address, "example.exaroton.me");
		assert!(Config::decode(b"invalid").is_err());
		for id in ["abcd", "../3456789abcdef", "0123456789abcde?"] {
			saved.id = id.into();
			assert!(Config::new(saved.clone()).is_err());
		}
		saved.id = "0123456789abcdef".into();
		saved.token = "invalid\nheader".into();
		assert!(Config::new(saved).is_err());
	}
}

#[cfg(test)]
#[tokio::test]
async fn owner_join_starts_once_then_uses_the_running_server() {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpListener;
	let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let mut config = Config::new(Saved {
		id: "0123456789abcdef".into(),
		token: "fixture".into(),
		name: "Example".into(),
		address: "example.exaroton.me".into(),
	})
	.unwrap();
	config.test_server = Some(api.local_addr().unwrap());
	config.client = reqwest::Client::builder()
		.no_proxy()
		.timeout(Duration::from_secs(3))
		.build()
		.unwrap();
	let mock = tokio::spawn(async move {
		for status in [Some(0), None, Some(0), Some(2), Some(1), Some(1)] {
			let (socket, _) = api.accept().await.unwrap();
			let mut reader = BufReader::new(socket);
			let mut line = String::new();
			let suffix = if status.is_none() { "/start/" } else { "" };
			reader.read_line(&mut line).await.unwrap();
			assert_eq!(
				line,
				format!(
					"GET /v1/servers/0123456789abcdef{suffix} HTTP/1.1\r\n"
				)
			);
			while line != "\r\n" {
				line.clear();
				assert!(reader.read_line(&mut line).await.unwrap() > 0);
			}
			let data = match status {
				Some(state) => {
					serde_json::json!({"id":"0123456789abcdef", "name":"Example","address":"example.exaroton.me","status":state,"shared":false})
				}
				None => serde_json::json!("Starting"),
			};
			let body =
				serde_json::json!({"success":true,"data":data}).to_string();
			let reply = format!(
				"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}",
				body.len()
			);
			reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
		}
	});
	let (one, two) =
		tokio::join!(config.ensure_started(), config.ensure_started());
	assert_eq!(one, Ok(true));
	assert_eq!(two, Ok(true));
	assert_eq!(config.online().await, Ok(false));
	assert_eq!(config.online().await, Ok(true));
	assert_eq!(config.ensure_started().await, Ok(false));
	mock.await.unwrap();
}
