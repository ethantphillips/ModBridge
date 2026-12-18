//! Explicit, single-log submissions. Never attach a profile, path, or credentials.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::Duration;
use uuid::Uuid;

const SUBMIT: &str = "https://br-mute-sun-avpguohr-logs.compute.c-11.us-east-1.aws.neon.tech/submit";
const LIMIT: usize = 1 << 20;
const ERROR: &str = "Could not send the log to the ModBridge service.";
const EMPTY: &str = "The selected log has no reportable lines.";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
	Live,
	Saved,
}

#[derive(Serialize)]
pub struct Report {
	id: Uuid,
	truncated: bool,
}

#[derive(Deserialize)]
struct Receipt {
	id: Uuid,
}

static PRIVATE_LINE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(concat!(
		r"(?i)(?:\[(?:system )?chat\]|\b(?:bearer|basic)\s+[a-z0-9+/._-]{8,}",
		r"|(?:authorization|cookie|(?:access|refresh|session|auth|api|id)[_-]?token",
		r"|token|password|passwd|api[_-]?key|client[_-]?secret|private[_-]?key",
		r"|--username|setting user)\b[\x22'\s:=]+",
		r"|[a-z][a-z0-9+.-]*://[^\s/]*@|-----BEGIN [A-Z ]*PRIVATE KEY-----)"
	))
	.unwrap()
});

static REDACTIONS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
	[
		(
			r"(?i)(?:[a-z]:[\\/]users[\\/]|/(?:home|users)/)[^\\/]+",
			"[home]",
		),
		(r"(?i)(?:https?|wss?)://[^\s]+[?#][^\s]+", "[private URL]"),
		(r"(?i)\b[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}\b", "[email]"),
		(
			r"(?i)\b(?:[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}|[a-z0-9_-]{32,})\b",
			"[id]",
		),
		(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b", "[ip]"),
		(r"(?i)(?:[0-9a-f]{0,4}:){3,7}[0-9a-f]{0,4}", "[ip]"),
		(
			r"(?i)\b(connecting to|can't ping|connection to) [a-z0-9._-]+",
			"$1 [server]",
		),
	]
	.into_iter()
	.map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), replacement))
	.collect()
});

fn sanitize(
	content: &str,
	accounts: &[(String, String, String)],
) -> Result<(String, bool), &'static str> {
	let mut recent = Vec::new();
	let mut size = 0;
	let mut truncated = false;
	let mut hidden = false;
	for line in content.lines().rev() {
		if line.contains("-----END ") && line.contains("PRIVATE KEY-----") {
			hidden = true;
		}
		if hidden {
			if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----")
			{
				hidden = false;
			}
			continue;
		}
		if line.len() > LIMIT {
			truncated = true;
			break;
		}
		if PRIVATE_LINE.is_match(line) {
			continue;
		}
		size += line.len() + usize::from(!recent.is_empty());
		if size > LIMIT {
			truncated = true;
			break;
		}
		recent.push(line);
	}
	recent.reverse();
	let mut content = recent.join("\n").replace('\0', "");
	for (name, access, refresh) in accounts {
		for value in [access, refresh] {
			if !value.is_empty() && value != "0" {
				content = content.replace(value, "[credential]");
			}
		}
		if !name.is_empty() {
			content = content.replace(name, "[player]");
		}
	}
	for (regex, replacement) in REDACTIONS.iter() {
		content = regex.replace_all(&content, *replacement).into_owned();
	}
	if content.len() > LIMIT {
		truncated = true;
		let start = content.ceil_char_boundary(content.len() - LIMIT);
		content.drain(..start);
	}
	if content.trim().is_empty() {
		return Err(EMPTY);
	}
	Ok((content, truncated))
}

pub async fn send(content: String, kind: Kind) -> Result<Report, &'static str> {
	let state = crate::State::get().await.map_err(|_| ERROR)?;
	// Read local identities for masking without refreshing a Minecraft session.
	let accounts = sqlx::query_as::<_, (String, String, String)>(
		"SELECT username, access_token, refresh_token FROM minecraft_users",
	)
	.fetch_all(&state.pool)
	.await
	.map_err(|_| ERROR)?;
	let (content, truncated) =
		tokio::task::spawn_blocking(move || sanitize(&content, &accounts))
			.await
			.map_err(|_| ERROR)??;
	submit(content, kind, truncated).await
}

async fn submit(
	content: String,
	kind: Kind,
	truncated: bool,
) -> Result<Report, &'static str> {
	let id = Uuid::new_v4();
	let body = serde_json::json!({
		"id": id, "content": content, "kind": kind, "version": env!("CARGO_PKG_VERSION")
	});
	let response = reqwest::Client::builder()
		.https_only(true)
		.redirect(reqwest::redirect::Policy::none())
		.timeout(Duration::from_secs(25))
		.build()
		.map_err(|_| ERROR)?
		.post(SUBMIT)
		.header("x-modbridge-client", "launcher")
		.json(&body)
		.send()
		.await
		.map_err(|_| ERROR)?
		.error_for_status()
		.map_err(|_| ERROR)?;
	if !response.status().is_success()
		|| response.content_length().unwrap_or_default() > 1024
	{
		return Err(ERROR);
	}
	let receipt: Receipt = response.json().await.map_err(|_| ERROR)?;
	if receipt.id != id {
		return Err(ERROR);
	}
	Ok(Report { id, truncated })
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn removes_private_values_and_preserves_errors() {
		let accounts = vec![("PlayerX".into(), "0".into(), "sensitive".into())];
		let raw = concat!(
			"[11:39:38] PlayerX Connecting to server.example, 25565\n",
			"[CHAT] hello stranger\n",
			"Authorization: Bearer fixture\n--accessToken secret\n",
			"X=C:\\Users\\Real Name\\mods\\test\nsensitive\n",
			"foo@bar.org 192.0.2.1 2001:db8::1 https://example.org/a?code=redact-this-query\n",
			"SSLHandshakeException: 100 connections failed"
		);
		let (clean, cut) = sanitize(raw, &accounts).unwrap();
		assert!(!cut);
		for value in [
			"PlayerX",
			"server.example",
			"stranger",
			"fixture",
			"secret",
			"Real Name",
			"sensitive",
			"foo@",
			"192.0.2",
			"db8",
			"redact-this-query",
		] {
			assert!(!clean.contains(value));
		}
		assert!(clean.contains("[11:39:38]"));
		assert!(clean.contains("100 connections failed"));
	}

	#[test]
	fn keeps_recent_complete_lines_and_rejects_empty_reports() {
		assert!(sanitize(" \n[CHAT] private\npassword=private", &[]).is_err());
		assert_eq!(
			sanitize(&format!("{}\n終わり", "é".repeat(LIMIT / 2)), &[])
				.unwrap(),
			("終わり".to_owned(), true)
		);
	}
}
