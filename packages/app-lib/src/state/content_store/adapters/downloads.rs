use crate::state::content_store::input;
use crate::util::fetch::{
    self, DownloadMeta, DownloadedFile, FetchProgressFn, StagedDownload,
};
use crate::util::relay::{
    ModrinthRoute, modrinth_route, route_url_through_relay,
};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::Path;

fn saved_source(source: String) -> Vec<String> {
    if let Ok(url) = url::Url::parse(&source)
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
    {
        vec![source]
    } else {
        Vec::new()
    }
}

fn missing_file(error: &crate::Error) -> bool {
    let status = match error.raw.as_ref() {
        crate::ErrorKind::FetchError(e) => e.status().map(|s| s.as_u16()),
        crate::ErrorKind::LabrinthError(e) => e.status,
        _ => None,
    };
    matches!(status, Some(404 | 410))
}

// Never publish or remember a mirror until its staged bytes match the pack.
struct MirrorAttempts<'a> {
    sha512: &'a str,
    pending: std::collections::VecDeque<String>,
    attempted: HashSet<String>,
    last_error: Option<crate::Error>,
    stale_cdn: bool,
}

impl<'a> MirrorAttempts<'a> {
    fn new(mirrors: &[&str], sha512: &'a str) -> Self {
        Self {
            sha512,
            pending: mirrors.iter().map(|s| s.to_string()).collect(),
            attempted: HashSet::new(),
            last_error: None,
            stale_cdn: false,
        }
    }

    fn next(&mut self) -> Option<String> {
        while let Some(source) = self.pending.pop_front() {
            let route = route_url_through_relay(&source)
                .unwrap_or_else(|_| source.clone());
            if self.attempted.insert(route) {
                return Some(source);
            }
        }
        None
    }

    fn check(
        &mut self,
        source: String,
        result: crate::Result<StagedDownload>,
    ) -> Option<(StagedDownload, Vec<String>)> {
        let cdn = modrinth_route(&source) == Some(ModrinthRoute::Cdn);
        self.last_error = Some(match result {
            Ok(file) if file.sha512 == self.sha512 => {
                return Some((file, saved_source(source)));
            }
            Ok(file) => {
                self.stale_cdn |= cdn;
                input(format!(
                    "Downloaded content SHA-512 mismatch: expected {}, got {}",
                    self.sha512, file.sha512,
                ))
            }
            Err(error) => {
                self.stale_cdn |= cdn && missing_file(&error);
                error
            }
        });
        None
    }
}

pub(in crate::state::content_store) async fn download(
    staging: &Path,
    mirrors: &[&str],
    sha512: &str,
    metadata: Option<&DownloadMeta>,
    state: &crate::State,
    mut progress: Option<&mut FetchProgressFn<'_>>,
) -> crate::Result<(StagedDownload, Vec<String>)> {
    let mut attempts = MirrorAttempts::new(mirrors, sha512);
    // Exhaust the manifest mirrors first, then allow one lookup by exact hash.
    for pass in 0..2 {
        while let Some(source) = attempts.next() {
            let result = fetch::fetch_file_in(
                &source,
                metadata,
                &state.fetch_semaphore,
                &state.pool,
                progress.as_deref_mut(),
                staging,
            )
            .await
            .and_then(DownloadedFile::into_staged);
            if let Some(verified) = attempts.check(source, result) {
                return Ok(verified);
            }
        }
        if !attempts.stale_cdn || pass == 1 {
            break;
        }
        attempts.pending =
            repair_sources(&state.pool, sha512, state).await.into();
    }
    Err(attempts
        .last_error
        .unwrap_or_else(|| input("No mirrors provided!")))
}

pub(in crate::state::content_store) async fn repair_sources(
    pool: &SqlitePool,
    sha512: &str,
    state: &crate::State,
) -> Vec<String> {
    let version = fetch::fetch_json::<crate::state::Version>(
        reqwest::Method::GET,
        &format!(
            "{}version_file/{sha512}?algorithm=sha512",
            env!("MODRINTH_API_URL")
        ),
        None,
        None,
        Some("/v2/version_file/:hash"),
        &state.api_semaphore,
        pool,
    )
    .await;
    match version {
        Ok(version) => version
            .files
            .into_iter()
            .filter(|file| {
                file.hashes.get("sha512").map(String::as_str) == Some(sha512)
                    && modrinth_route(&file.url) == Some(ModrinthRoute::Cdn)
            })
            .map(|file| file.url)
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha512};

    const OLD: &str = "https://cdn.modrinth.com/data/abc/versions/old/mod.jar";
    const NEW: &str = "https://cdn.modrinth.com/data/abc/versions/new/mod.jar";

    fn stage(bytes: &[u8]) -> crate::Result<StagedDownload> {
        let path = tempfile::NamedTempFile::new()?.into_temp_path();
        std::fs::write(&path, bytes)?;
        Ok(StagedDownload {
            path,
            size: bytes.len() as u64,
            sha512: format!("{:x}", Sha512::digest(bytes)),
        })
    }

    #[test]
    fn wrong_bytes_try_next_mirror_and_only_save_the_good_source() {
        let expected = format!("{:x}", Sha512::digest(b"right"));
        let mut attempts = MirrorAttempts::new(&[OLD, NEW], &expected);
        let first = attempts.next().unwrap();
        assert_eq!(first, OLD);
        let bad = stage(b"wrong").unwrap();
        let temp = bad.path.to_path_buf();
        assert!(attempts.check(first, Ok(bad)).is_none());
        assert!(!temp.exists());
        let second = attempts.next().unwrap();
        assert_eq!(second, NEW);
        let (file, sources) = attempts.check(second, stage(b"right")).unwrap();
        assert_eq!(std::fs::read(file.path).unwrap(), b"right");
        assert_eq!(sources, vec![NEW]);
    }

    #[test]
    fn retry_uses_only_new_sources_and_rechecks_their_bytes() {
        let expected = format!("{:x}", Sha512::digest(b"right"));
        let mut attempts = MirrorAttempts::new(&[OLD], &expected);
        let first = attempts.next().unwrap();
        assert!(attempts.check(first, stage(b"wrong")).is_none());
        assert!(attempts.stale_cdn);
        assert!(attempts.next().is_none());
        attempts
            .pending
            .extend([route_url_through_relay(OLD).unwrap(), NEW.to_owned()]);
        let second = attempts.next().unwrap();
        assert_eq!(second, NEW);
        assert!(attempts.check(second, stage(b"wrong")).is_none());
        assert!(attempts.next().is_none());
        assert!(
            attempts
                .last_error
                .unwrap()
                .to_string()
                .contains("SHA-512 mismatch")
        );
    }

    #[test]
    fn catalog_recovery_is_limited_to_stale_cdn_files() {
        let mut attempts = MirrorAttempts::new(&[], "expected");
        assert!(
            attempts
                .check(
                    "https://example.org/external.jar".into(),
                    stage(b"other")
                )
                .is_none()
        );
        assert!(!attempts.stale_cdn);
        assert!(saved_source(format!("{NEW}?key=temporary")).is_empty());
        for status in [403, 404, 410] {
            let error = crate::ErrorKind::LabrinthError(serde_json::from_value(
                serde_json::json!({"status":status, "error":"test", "description":"test"})
            ).unwrap());
            let mut attempts = MirrorAttempts::new(&[], "expected");
            assert!(
                attempts.check(OLD.to_owned(), Err(error.into())).is_none()
            );
            assert_eq!(attempts.stale_cdn, status != 403);
        }
    }
}
