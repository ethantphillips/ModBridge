//! The launcher owns the listener. Minecraft only sees the route for the
//! approved server, so its saved list and synced copies keep the real address.
mod exaroton;
mod transport;
use transport::Activity;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};

const ENDPOINT: &str =
	"br-mute-sun-avpguohr-gameplay.compute.c-11.us-east-1.aws.neon.tech";
const SERVER_HEADER: &str = "x-modbridge-server";
const DEFAULT_HOST: Option<&str> = option_env!("MODBRIDGE_GAMEPLAY_HOST");
const DEFAULT_HASH: Option<&str> =
	option_env!("MODBRIDGE_GAMEPLAY_HOST_SHA256");
const HASH_PREFIX: &str = "sha256:";
#[cfg(test)]
const TEST_ROUTE: &str =
	"sha256:89606f69eaf5235d1d8f5ab93e033a7ef9a88014831461e7b7bd87fea59b086f";
const SERVER_ERROR: &str = "The relay is unavailable for this server.";
const STORE_ERROR: &str = "Could not save relay settings. Check the permissions on the ModBridge data folder.";
const CONFIG_ERROR: &str =
	"The gameplay service did not return a valid server address.";
const UNAVAILABLE: &str = "Could not reach the gameplay service. Check your connection and try again.";
const BIND_ERROR: &str = "Could not start the local gameplay listener.";
const SAVED: &str = "gameplay.json";
const START: &str = "exaroton-start.dat";

type Outcome<T> = Result<T, &'static str>;

fn default_route() -> Option<String> {
	DEFAULT_HASH
		.map(|digest| format!("{HASH_PREFIX}{digest}"))
		.or_else(|| DEFAULT_HOST.map(str::to_owned))
}

/// A public build can recognize a name entered in Minecraft without
/// learning it from a directory service or storing it in launcher settings.
fn matched_host(route: &str, entered: &str) -> Option<String> {
	let name = entered.strip_suffix('.').unwrap_or(entered);
	if let Some(hash) = route.strip_prefix(HASH_PREFIX) {
		let name = name.to_ascii_lowercase();
		if name.starts_with(HASH_PREFIX)
			|| Target::minecraft(&name).validate().is_err()
		{
			return None;
		}
		return (format!("{:x}", Sha256::digest(name.as_bytes())) == hash)
			.then_some(name);
	}
	name.eq_ignore_ascii_case(route).then(|| route.to_owned())
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Target {
	host: String,
	port: u16,
}

impl Target {
	fn minecraft(host: &str) -> Self {
		Self {
			host: host.to_owned(),
			port: 25565,
		}
	}

	fn validate(&self) -> Outcome<()> {
		if let Some(hash) = self.host.strip_prefix(HASH_PREFIX) {
			return (self.port == 25565
				&& hash.len() == 64
				&& hash
					.bytes()
					.all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
			.then_some(())
			.ok_or(CONFIG_ERROR);
		}
		if self.port == 0
			|| self.host.len() > 253
			|| !self.host.contains('.')
			|| self.host.split('.').any(|label| {
				label.is_empty()
					|| label.len() > 63
					|| label.starts_with('-')
					|| label.ends_with('-')
					|| !label
						.bytes()
						.all(|b| b.is_ascii_alphanumeric() || b == b'-')
			}) {
			return Err(CONFIG_ERROR);
		}
		Ok(())
	}

	fn matches(&self, host: &str, port: u16) -> bool {
		(port == 25565 || port == self.port)
			&& matched_host(&self.host, host).is_some()
	}
}

#[derive(Serialize, Deserialize, Clone)]
struct Settings {
	enabled: bool,
	target: Target,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
	exaroton_enabled: bool,
	exaroton_server: Option<String>,
	activity: Activity,
	enabled: bool,
	configured: bool,
	host: Option<String>,
	port: Option<u16>,
	local_port: Option<u16>,
	error: Option<&'static str>,
}

struct Active {
	activity: watch::Receiver<Activity>,
	port: u16,
	stop: watch::Sender<bool>,
	task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct Runtime {
	start: Option<Arc<exaroton::Config>>,
	saved: Option<Settings>,
	active: Option<Active>,
	error: Option<&'static str>,
}

static RELAY: Mutex<Runtime> = Mutex::const_new(Runtime {
	start: None,
	saved: None,
	active: None,
	error: None,
});

pub(crate) fn route_path(dir: &Path) -> PathBuf {
	dir.join("gameplay.route")
}

fn write_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> Outcome<()> {
	let mut file =
		tempfile::NamedTempFile::new_in(dir).map_err(|_| STORE_ERROR)?;
	file.write_all(bytes).map_err(|_| STORE_ERROR)?;
	file.as_file().sync_all().map_err(|_| STORE_ERROR)?;
	file.persist(path).map_err(|_| STORE_ERROR)?;
	Ok(())
}

fn clear_route(dir: &Path) -> Outcome<()> {
	match std::fs::remove_file(route_path(dir)) {
		Ok(()) => Ok(()),
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(_) => Err(STORE_ERROR),
	}
}

#[cfg(windows)]
fn credential(input: &[u8], encrypt: bool) -> Outcome<Vec<u8>> {
	use std::ptr::{null, null_mut};
	use windows_sys::Win32::Foundation::LocalFree;
	use windows_sys::Win32::Security::Cryptography::{
		CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
		CryptUnprotectData,
	};

	let blob = CRYPT_INTEGER_BLOB {
		cbData: input.len().try_into().map_err(|_| STORE_ERROR)?,
		pbData: input.as_ptr().cast_mut(),
	};
	let mut output = CRYPT_INTEGER_BLOB::default();
	// SAFETY: DPAPI reads the input only for the call. The returned data
	// belongs to the current Windows user and must be released with LocalFree.
	unsafe {
		let ok = if encrypt {
			CryptProtectData(
				&blob,
				null(),
				null(),
				null(),
				null(),
				CRYPTPROTECT_UI_FORBIDDEN,
				&mut output,
			)
		} else {
			CryptUnprotectData(
				&blob,
				null_mut(),
				null(),
				null(),
				null(),
				CRYPTPROTECT_UI_FORBIDDEN,
				&mut output,
			)
		};
		if ok == 0 || output.pbData.is_null() {
			return Err(STORE_ERROR);
		}
		let result =
			std::slice::from_raw_parts(output.pbData, output.cbData as usize)
				.to_vec();
		LocalFree(output.pbData.cast());
		Ok(result)
	}
}

#[cfg(not(windows))]
fn credential(input: &[u8], _: bool) -> Outcome<Vec<u8>> {
	// NamedTempFile creates the user-private settings file with mode 0600 on Unix.
	Ok(input.to_vec())
}

/// The private build knows the Minecraft hostname. Neon independently
/// checks it before returning the configured port or opening a connection.
async fn fetch_target(host: &str) -> Outcome<Target> {
	Target::minecraft(host).validate()?;
	let response = reqwest::Client::builder()
		.redirect(reqwest::redirect::Policy::none())
		.timeout(Duration::from_secs(10))
		.build()
		.map_err(|_| UNAVAILABLE)?
		.get(format!("https://{ENDPOINT}/config"))
		.header(SERVER_HEADER, host)
		.send()
		.await
		.map_err(|_| UNAVAILABLE)?;
	match response.status().as_u16() {
		200 => {}
		403 => return Err(SERVER_ERROR),
		_ => return Err(UNAVAILABLE),
	}
	let target: Target = response.json().await.map_err(|_| CONFIG_ERROR)?;
	target.validate()?;
	if !target.host.eq_ignore_ascii_case(host) {
		return Err(CONFIG_ERROR);
	}
	Ok(target)
}

impl Settings {
	fn save(&self, dir: &Path) -> Outcome<()> {
		let bytes = serde_json::to_vec(self).map_err(|_| STORE_ERROR)?;
		write_atomic(dir, &dir.join(SAVED), &bytes)
	}
}

impl Runtime {
	fn status(&self) -> Status {
		let visible = self
			.saved
			.as_ref()
			.filter(|s| !s.target.host.starts_with(HASH_PREFIX));
		let local_port = self
			.active
			.as_ref()
			.filter(|a| !a.task.is_finished())
			.map(|a| a.port);
		Status {
			enabled: local_port.is_some(),
			exaroton_enabled: self.start.is_some(),
			exaroton_server: self.start.as_ref().map(|c| c.name().to_owned()),
			activity: self
				.active
				.as_ref()
				.map(|a| *a.activity.borrow())
				.unwrap_or(Activity::Idle),
			configured: self.saved.is_some(),
			local_port: visible.and(local_port),
			host: visible.map(|s| s.target.host.clone()),
			port: self.saved.as_ref().map(|s| s.target.port),
			error: self.error.or_else(|| {
				(self.active.is_some() && local_port.is_none())
					.then_some(BIND_ERROR)
			}),
		}
	}

	async fn stop(&mut self) {
		if let Some(active) = self.active.take() {
			let _ = active.stop.send(true);
			let _ = active.task.await;
		}
	}

	async fn activate(
		&mut self,
		dir: &Path,
		settings: Settings,
		persist: bool,
	) -> Outcome<()> {
		settings.target.validate()?;
		let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
			.await
			.map_err(|_| BIND_ERROR)?;
		let port = listener.local_addr().map_err(|_| BIND_ERROR)?.port();
		let target = &settings.target;
		let route = format!("{}\n{}\n{port}\n", target.host, target.port);
		if persist {
			settings.save(dir)?;
		}
		if let Err(e) = write_atomic(dir, &route_path(dir), route.as_bytes()) {
			if persist {
				if let Some(previous) = &self.saved {
					previous.save(dir)?;
				} else {
					std::fs::remove_file(dir.join(SAVED))
						.map_err(|_| STORE_ERROR)?;
				}
			}
			return Err(e);
		}
		let (stop, rx) = watch::channel(false);
		let (updates, activity) = watch::channel(Activity::Idle);
		let task = tokio::spawn(transport::serve(
			listener,
			format!("wss://{ENDPOINT}/play"),
			target.host.clone(),
			target.port,
			rx,
			updates,
		));
		self.stop().await;
		self.active = Some(Active {
			port,
			stop,
			task,
			activity,
		});
		self.saved = Some(settings);
		Ok(())
	}

	async fn restore(
		&mut self,
		dir: &Path,
		default_host: Option<&str>,
	) -> Outcome<()> {
		if self.active.is_some() {
			return Ok(());
		}
		clear_route(dir)?;
		let data = match std::fs::read(dir.join(SAVED)) {
			Ok(data) => data,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
				let Some(host) = default_host else {
					return Ok(());
				};
				// Bind locally without waiting on the network during launcher startup.
				// The server resolves its current Minecraft port on each connection.
				let settings = Settings {
					enabled: true,
					target: Target::minecraft(host),
				};
				return self.activate(dir, settings, true).await;
			}
			Err(_) => return Err(STORE_ERROR),
		};
		let settings: Settings =
			serde_json::from_slice(&data).map_err(|_| STORE_ERROR)?;
		settings.target.validate()?;
		if settings.target.host.starts_with(HASH_PREFIX)
			&& Some(settings.target.host.as_str()) != default_host
		{
			return Err(CONFIG_ERROR);
		}
		// Strip the obsolete encrypted relay key when upgrading a test profile.
		if serde_json::from_slice::<serde_json::Value>(&data)
			.is_ok_and(|v| v.get("credential").is_some())
		{
			settings.save(dir)?;
		}
		if settings.enabled {
			self.activate(dir, settings, false).await
		} else {
			self.saved = Some(settings);
			Ok(())
		}
	}

	async fn apply(&mut self, dir: &Path, enabled: bool) -> Outcome<()> {
		if !enabled {
			let mut disabled = self.saved.clone();
			if let Some(s) = disabled.as_mut() {
				s.enabled = false;
				s.save(dir)?;
			}
			clear_route(dir)?;
			self.stop().await;
			self.saved = disabled;
			return Ok(());
		}
		let host = self
			.saved
			.as_ref()
			.map(|s| s.target.host.clone())
			.or_else(default_route)
			.ok_or(SERVER_ERROR)?;
		let target = if host.starts_with(HASH_PREFIX) {
			Target::minecraft(&host)
		} else {
			fetch_target(&host).await?
		};
		if self.start.is_some()
			&& self
				.saved
				.as_ref()
				.is_some_and(|saved| saved.target != target)
		{
			return Err(
				"Remove the saved Exaroton credentials before changing relay servers.",
			);
		}
		let settings = Settings { enabled, target };
		self.activate(dir, settings, true).await
	}
}

pub async fn restore(dir: &Path) {
	let mut relay = RELAY.lock().await;
	relay.error = relay.restore(dir, default_route().as_deref()).await.err();
	if relay.saved.is_some() && dir.join(START).exists() {
		match std::fs::read(dir.join(START))
			.ok()
			.and_then(|bytes| exaroton::Config::decode(&bytes).ok())
		{
			Some(config) => relay.start = Some(Arc::new(config)),
			None => {
				relay.error = Some(
					"Could not read the saved Exaroton credentials. Enter them again to restore automatic startup.",
				)
			}
		}
	}
}

pub async fn set_exaroton_start(
	dir: &Path,
	server_id: Option<String>,
	token: Option<String>,
) -> Status {
	let mut relay = RELAY.lock().await;
	relay.error = async {
		let path = dir.join(START);
		match (server_id, token) {
			(None, None) => {
				match std::fs::remove_file(path) {
					Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
						return Err(STORE_ERROR);
					}
					_ => {}
				}
				relay.start = None;
			}
			(Some(server_id), Some(token)) if relay.saved.is_some() => {
				let config = exaroton::Config::verify(server_id, token).await?;
				write_atomic(dir, &path, &config.encode()?)?;
				relay.start = Some(Arc::new(config));
			}
			_ => {
				return Err(
					"Set up the relay, then enter your Exaroton server ID and API token.",
				);
			}
		}
		Ok(())
	}
	.await
	.err();
	relay.status()
}

pub async fn status() -> Status {
	RELAY.lock().await.status()
}

pub async fn set(dir: &Path, enabled: bool) -> Status {
	let mut relay = RELAY.lock().await;
	relay.error = relay.apply(dir, enabled).await.err();
	relay.status()
}

pub(crate) async fn quick_play_endpoint(
	host: &str,
	port: u16,
) -> Option<(String, u16)> {
	let relay = RELAY.lock().await;
	let target = &relay.saved.as_ref()?.target;
	let active = relay.active.as_ref()?;
	if !target.matches(host, port) || active.task.is_finished() {
		return None;
	}
	// The Java agent directs a matching hostname to loopback while keeping
	// the original DNS name in the handshake for verification.
	if target.host.starts_with(HASH_PREFIX) {
		Some((host.to_owned(), port))
	} else {
		Some(("127.0.0.1".to_owned(), active.port))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn settings() -> Settings {
		Settings {
			enabled: true,
			target: Target {
				host: "mc.example.org".into(),
				port: 25565,
			},
		}
	}

	#[tokio::test]
	async fn unconfigured_build_stays_direct() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path();
		let mut first = Runtime::default();
		first.restore(path, None).await.unwrap();
		assert!(!first.status().enabled);
		assert!(!route_path(path).exists());
		assert!(!path.join(SAVED).exists());
	}

	#[tokio::test]
	async fn pinned_route_stays_private_and_respects_opt_out() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path();
		let mut runtime = Runtime::default();
		runtime.restore(path, Some(TEST_ROUTE)).await.unwrap();
		let status = runtime.status();
		assert!(status.enabled && status.configured);
		assert!(status.host.is_none() && status.local_port.is_none());
		assert!(!serde_json::to_string(&status).unwrap().contains(TEST_ROUTE));
		let port = runtime.active.as_ref().unwrap().port;
		assert_eq!(
			std::fs::read_to_string(route_path(path)).unwrap(),
			format!("{TEST_ROUTE}\n25565\n{port}\n")
		);
		let target = &runtime.saved.as_ref().unwrap().target;
		assert!(target.matches("PLAY.Example.org.", 25565));
		assert!(!target.matches("play.example.org", 25113));
		assert!(!target.matches("other.example.org", 25565));
		runtime.apply(path, false).await.unwrap();
		let mut restored = Runtime::default();
		restored.restore(path, Some(TEST_ROUTE)).await.unwrap();
		assert!(!restored.status().enabled && !route_path(path).exists());
		restored.apply(path, true).await.unwrap();
		assert!(restored.status().enabled && restored.status().host.is_none());
		restored.stop().await;
		assert!(
			!std::fs::read_to_string(path.join(SAVED))
				.unwrap()
				.contains("play.example.org")
		);
	}

	#[test]
	fn invalid_public_routes_fail_closed() {
		for hash in ["a".repeat(63), "A".repeat(64), "g".repeat(64)] {
			assert!(
				Target::minecraft(&format!("sha256:{hash}"))
					.validate()
					.is_err()
			);
		}
	}

	#[tokio::test]
	async fn default_on_and_explicit_opt_out_survive_restarts() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path();
		let mut first = Runtime::default();
		let host = Some("mc.example.org");
		first.restore(path, host).await.unwrap();
		let status = first.status();
		let port = status.local_port.unwrap();
		assert!(status.enabled && status.configured);
		assert!(!status.exaroton_enabled);
		assert_eq!(status.activity, Activity::Idle);
		let data = std::fs::read(path.join(SAVED)).unwrap();
		let saved: serde_json::Value = serde_json::from_slice(&data).unwrap();
		assert_eq!(saved.as_object().unwrap().len(), 2);
		assert!(saved.get("credential").is_none());
		assert_eq!(
			std::fs::read_to_string(route_path(path)).unwrap(),
			format!("mc.example.org\n25565\n{port}\n")
		);
		let mut invalid = settings();
		invalid.target.host = "invalid".into();
		assert!(first.activate(path, invalid, true).await.is_err());
		assert_eq!(first.status().local_port, Some(port));
		first.stop().await;

		let mut restarted = Runtime::default();
		restarted.restore(path, host).await.unwrap();
		assert!(restarted.status().enabled);
		let port = restarted.status().local_port.unwrap();
		let client = tokio::net::TcpStream::connect(("127.0.0.1", port))
			.await
			.unwrap();
		drop(client);
		restarted.apply(path, false).await.unwrap();
		assert!(
			tokio::net::TcpStream::connect(("127.0.0.1", port))
				.await
				.is_err()
		);
		assert!(!route_path(path).exists());
		let mut disabled = Runtime::default();
		disabled.restore(path, host).await.unwrap();
		assert!(!disabled.status().enabled);
		assert!(!route_path(path).exists());
		assert_eq!(disabled.saved.unwrap().target.host, "mc.example.org");
	}

	#[tokio::test]
	async fn upgrades_legacy_settings_without_reading_a_relay_key() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path();
		let mut old = serde_json::to_value(settings()).unwrap();
		old["credential"] = serde_json::json!([1, 2, 3]);
		std::fs::write(path.join(SAVED), old.to_string()).unwrap();
		let mut runtime = Runtime::default();
		runtime
			.restore(path, Some("other.example.org"))
			.await
			.unwrap();
		assert!(runtime.status().enabled);
		assert_eq!(runtime.status().host.as_deref(), Some("mc.example.org"));
		let data = std::fs::read_to_string(path.join(SAVED)).unwrap();
		assert!(!data.contains("credential"));
		runtime.stop().await;
	}

	#[test]
	fn only_the_selected_server_matches() {
		let mut target = settings().target;
		target.validate().unwrap();
		assert!(target.matches("MC.EXAMPLE.ORG.", 25565));
		assert!(!target.matches("mc.example.org.evil", 25565));
		assert!(!target.matches("mc.example.org", 23456));
		for invalid in
			["mc.test\n1", "example.org:443", "", "a..b", "localhost"]
		{
			target.host = invalid.to_owned();
			assert!(target.validate().is_err());
		}
	}
}
