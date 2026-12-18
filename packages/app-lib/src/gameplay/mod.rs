//! The launcher owns the listener. Minecraft only sees the route for the
//! approved server, so its saved list and synced copies keep the real address.
mod exaroton;
mod transport;
use transport::Activity;

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};

const ENDPOINT: &str =
	"br-mute-sun-avpguohr-gameplay.compute.c-11.us-east-1.aws.neon.tech";
const KEY_ERROR: &str = "Enter the private gameplay key for this server.";
const STORE_ERROR: &str = "Could not save relay settings. Check the permissions on the ModBridge data folder.";
const CONFIG_ERROR: &str =
	"The gameplay service did not return a valid server address.";
const UNAVAILABLE: &str = "Could not reach the gameplay service. Check your connection and try again.";
const BIND_ERROR: &str = "Could not start the local gameplay listener.";
const SAVED: &str = "gameplay.json";
const START: &str = "exaroton-start.dat";

type Outcome<T> = Result<T, &'static str>;

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Target {
	host: String,
	port: u16,
}

impl Target {
	fn validate(&self) -> Outcome<()> {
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
			&& host.trim_end_matches('.').eq_ignore_ascii_case(&self.host)
	}
}

#[derive(Serialize, Deserialize, Clone)]
struct Settings {
	enabled: bool,
	target: Target,
	credential: Vec<u8>,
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
		cbData: input.len().try_into().map_err(|_| KEY_ERROR)?,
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
			return Err(KEY_ERROR);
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

fn checked_key(key: &str) -> Outcome<&str> {
	let key = key.trim();
	if !(32..=128).contains(&key.len())
		|| !key
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
	{
		return Err(KEY_ERROR);
	}
	Ok(key)
}

async fn fetch_target(key: &str) -> Outcome<Target> {
	let response = reqwest::Client::builder()
		.redirect(reqwest::redirect::Policy::none())
		.timeout(Duration::from_secs(10))
		.build()
		.map_err(|_| UNAVAILABLE)?
		.get(format!("https://{ENDPOINT}/config"))
		.bearer_auth(checked_key(key)?)
		.send()
		.await
		.map_err(|_| UNAVAILABLE)?;
	match response.status().as_u16() {
		200 => {}
		401 | 403 => return Err(KEY_ERROR),
		_ => return Err(UNAVAILABLE),
	}
	let target: Target = response.json().await.map_err(|_| CONFIG_ERROR)?;
	target.validate()?;
	Ok(target)
}

impl Settings {
	fn key(&self) -> Outcome<String> {
		let key = String::from_utf8(credential(&self.credential, false)?)
			.map_err(|_| KEY_ERROR)?;
		checked_key(&key)?;
		Ok(key)
	}

	fn save(&self, dir: &Path) -> Outcome<()> {
		let bytes = serde_json::to_vec(self).map_err(|_| STORE_ERROR)?;
		write_atomic(dir, &dir.join(SAVED), &bytes)
	}
}

impl Runtime {
	fn status(&self) -> Status {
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
			local_port,
			host: self.saved.as_ref().map(|s| s.target.host.clone()),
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
		let key = settings.key()?;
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
			key,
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

	async fn restore(&mut self, dir: &Path) -> Outcome<()> {
		if self.active.is_some() {
			return Ok(());
		}
		clear_route(dir)?;
		let data = match std::fs::read(dir.join(SAVED)) {
			Ok(data) => data,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
			Err(_) => return Err(STORE_ERROR),
		};
		let settings: Settings =
			serde_json::from_slice(&data).map_err(|_| KEY_ERROR)?;
		settings.target.validate()?;
		settings.key()?;
		if settings.enabled {
			self.activate(dir, settings, false).await
		} else {
			self.saved = Some(settings);
			Ok(())
		}
	}

	async fn apply(
		&mut self,
		dir: &Path,
		enabled: bool,
		key: Option<String>,
	) -> Outcome<()> {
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
		let key = match key {
			Some(value) => checked_key(&value)?.to_owned(),
			None => self.saved.as_ref().ok_or(KEY_ERROR)?.key()?,
		};
		let target = fetch_target(&key).await?;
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
		let settings = Settings {
			enabled,
			target,
			credential: credential(key.as_bytes(), true)?,
		};
		self.activate(dir, settings, true).await
	}
}

pub async fn restore(dir: &Path) {
	let mut relay = RELAY.lock().await;
	relay.error = relay.restore(dir).await.err();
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

pub async fn set(dir: &Path, enabled: bool, key: Option<String>) -> Status {
	let mut relay = RELAY.lock().await;
	relay.error = relay.apply(dir, enabled, key).await.err();
	relay.status()
}

pub(crate) async fn quick_play_port(host: &str, port: u16) -> Option<u16> {
	let relay = RELAY.lock().await;
	let target = &relay.saved.as_ref()?.target;
	let active = relay.active.as_ref()?;
	(target.matches(host, port) && !active.task.is_finished())
		.then_some(active.port)
}

#[cfg(test)]
mod tests {
	use super::*;

	const SAMPLE: &str = "test0123456789abcdef0123456789abcdef";

	fn settings() -> Settings {
		Settings {
			enabled: true,
			credential: credential(SAMPLE.as_bytes(), true).unwrap(),
			target: Target {
				host: "mc.example.org".into(),
				port: 25565,
			},
		}
	}

	#[tokio::test]
	async fn toggle_restart_and_key_isolation() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path();
		let mut first = Runtime::default();
		first.restore(path).await.unwrap();
		assert!(!first.status().enabled);
		assert!(!route_path(path).exists());
		assert!(first.apply(path, true, None).await.is_err());
		first.activate(path, settings(), true).await.unwrap();
		let status = first.status();
		let port = status.local_port.unwrap();
		assert!(status.enabled && status.configured);
		assert!(!serde_json::to_string(&status).unwrap().contains(SAMPLE));
		assert_eq!(
			std::fs::read_to_string(route_path(path)).unwrap(),
			format!("mc.example.org\n25565\n{port}\n")
		);
		assert!(first.apply(path, true, Some("wrong".into())).await.is_err());
		assert_eq!(first.status().local_port, Some(port));
		first.stop().await;

		let mut restarted = Runtime::default();
		restarted.restore(path).await.unwrap();
		assert!(restarted.status().enabled);
		let port = restarted.status().local_port.unwrap();
		let client = tokio::net::TcpStream::connect(("127.0.0.1", port))
			.await
			.unwrap();
		drop(client);
		restarted.apply(path, false, None).await.unwrap();
		assert!(
			tokio::net::TcpStream::connect(("127.0.0.1", port))
				.await
				.is_err()
		);
		assert!(!route_path(path).exists());
		let mut disabled = Runtime::default();
		disabled.restore(path).await.unwrap();
		assert!(!disabled.status().enabled);
		assert_eq!(disabled.saved.unwrap().key().unwrap(), SAMPLE);
	}

	#[test]
	fn only_the_server_in_the_grant_matches() {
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
