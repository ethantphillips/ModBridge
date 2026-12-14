//! Windows portable updates run from a verified, staged copy so the original
//! process can release its executable and loader before either is replaced.
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use uuid::Uuid;
use zip::ZipArchive;

const EXE: &str = "ModBridge.exe";
const DLL: &str = "WebView2Loader.dll";
const PREFIX: &str = ".modbridge-update-";
const DONE: &str = ".finished";
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[cfg(windows)]
const APPLY: &str = "--apply-portable-update";

fn invalid(reason: &str) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn check_file(path: &Path) -> io::Result<()> {
	let metadata = path.symlink_metadata()?;
	#[cfg(windows)]
	{
		use std::os::windows::fs::MetadataExt;
		const REPARSE_POINT: u32 = 0x400;
		if metadata.file_attributes() & REPARSE_POINT != 0 {
			return Err(invalid("Cannot update a redirected file"));
		}
	}
	if !metadata.is_file() {
		return Err(invalid("Expected a regular portable application file"));
	}
	Ok(())
}

fn is_stage(dir: &Path) -> bool {
	dir.file_name()
		.and_then(|s| s.to_str())
		.and_then(|s| s.strip_prefix(PREFIX))
		.is_some_and(|s| s.len() == 36 && Uuid::parse_str(s).is_ok())
		&& dir.symlink_metadata().is_ok_and(|m| m.is_dir())
		&& !is_junction(dir)
}

#[cfg(windows)]
fn is_junction(dir: &Path) -> bool {
	use std::os::windows::fs::MetadataExt;
	dir.symlink_metadata()
		.is_ok_and(|m| m.file_attributes() & 0x400 != 0)
}

#[cfg(not(windows))]
fn is_junction(_: &Path) -> bool {
	false
}

pub(crate) struct StagedUpdate {
	// Keep both files read-only to other Windows handles until CreateProcess.
	_pins: [File; 2],
	dir: TempDir,
}

fn pin(path: &Path) -> io::Result<File> {
	let mut opts = File::options();
	opts.read(true);
	#[cfg(windows)]
	{
		use std::os::windows::fs::OpenOptionsExt;
		opts.share_mode(1); // FILE_SHARE_READ
	}
	opts.open(path)
}

impl StagedUpdate {
	/// Only called after the updater plugin verifies the complete ZIP signature.
	pub(crate) fn prepare(exe: &Path, bytes: &[u8]) -> io::Result<Self> {
		let root = exe.parent().ok_or_else(|| invalid("Missing app folder"))?;
		if !exe.file_name().is_some_and(|s| s.eq_ignore_ascii_case(EXE)) {
			return Err(invalid(
				"The portable executable must be named ModBridge.exe",
			));
		}
		for file in [EXE, DLL] {
			check_file(&root.join(file))?;
		}

		let mut zip = ZipArchive::new(Cursor::new(bytes))?;
		let dir = tempfile::Builder::new()
			.prefix(&format!("{PREFIX}{}", Uuid::new_v4()))
			.rand_bytes(0)
			.tempdir_in(root)
			.map_err(|e| io::Error::new(e.kind(), format!(
				"Could not stage the update. Move the portable folder to a location you can write to. {e}"
			)))?;
		for i in 0..zip.len() {
			let mut entry = zip.by_index(i)?;
			if entry.is_symlink() {
				return Err(invalid("Unexpected link in portable update"));
			}
			let name = match entry.name() {
				"ModBridge-Portable/ModBridge.exe" => EXE,
				"ModBridge-Portable/WebView2Loader.dll" => DLL,
				"ModBridge-Portable/"
				| "ModBridge-Portable/data/"
				| "ModBridge-Portable/.portable"
				| "ModBridge-Portable/portable.txt" => continue,
				_ => return Err(invalid("Unexpected file in portable update")),
			};
			let size = entry.size();
			if size == 0 || size > MAX_BYTES || !entry.is_file() {
				return Err(invalid("Invalid portable application file"));
			}
			let mut file = File::create_new(dir.path().join(name))?;
			if io::copy(&mut entry.by_ref().take(size + 1), &mut file)? != size
			{
				return Err(invalid("Incomplete portable update"));
			}
			file.sync_all()?;
		}
		let pins = [pin(&dir.path().join(EXE))?, pin(&dir.path().join(DLL))?];
		Ok(Self { _pins: pins, dir })
	}

	#[cfg(windows)]
	pub(crate) fn launch(self, restart: bool) -> io::Result<()> {
		let mut command = std::process::Command::new(self.dir.path().join(EXE));
		command
			.current_dir(self.dir.path())
			.arg(APPLY)
			.arg(std::process::id().to_string());
		if restart {
			command.arg("--restart");
		}
		command.spawn()?;
		let _ = self.dir.keep();
		Ok(())
	}
}

fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
	let mut file = File::create_new(to)?;
	io::copy(&mut File::open(from)?, &mut file)?;
	file.sync_all()
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
	for attempt in 0..=50 {
		match fs::rename(from, to) {
			Err(e)
				if attempt < 50
					&& matches!(e.raw_os_error(), Some(5 | 32 | 33)) =>
			{
				std::thread::sleep(Duration::from_millis(100));
			}
			result => return result,
		}
	}
	unreachable!()
}

/// Publish the executable last. A failed executable swap leaves the old EXE
/// in place and rolls back the loader. Never touch profiles or marker files.
fn apply(
	stage: &Path,
	swap: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
	if !is_stage(stage) {
		return Err(invalid("Invalid portable update directory"));
	}
	let root = stage
		.parent()
		.ok_or_else(|| invalid("Missing app folder"))?;
	for file in [EXE, DLL] {
		check_file(&stage.join(file))?;
		check_file(&root.join(file))?;
	}
	let new_exe = stage.join("new.exe");
	let new_dll = stage.join("new.dll");
	let old_dll = stage.join("previous.dll");
	let install = || -> io::Result<()> {
		copy_file(&stage.join(EXE), &new_exe)?;
		copy_file(&stage.join(DLL), &new_dll)?;
		copy_file(&root.join(DLL), &old_dll)?;
		swap(&new_dll, &root.join(DLL))
	};
	let result = match install() {
		Err(err) => Err(err),
		Ok(()) => {
			let result = swap(&new_exe, &root.join(EXE));
			if let Err(err) = &result {
				// Preserve the recovery DLL if restoring it fails.
				swap(&old_dll, &root.join(DLL)).map_err(|rollback| {
					io::Error::other(format!(
						"Update failed ({err}). Restore {} manually ({rollback}).",
						old_dll.display()
					))
				})?;
			}
			result
		}
	};
	for path in [new_exe, new_dll, old_dll] {
		let _ = fs::remove_file(path);
	}
	let _ = File::create_new(stage.join(DONE));
	result
}

/// Windows holds the helper open until it exits. Remove only the known
/// helper files on the next launch, never a directory tree or an active stage.
pub(crate) fn cleanup(root: &Path) {
	let Ok(entries) = fs::read_dir(root) else {
		return;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		if !is_stage(&path) || check_file(&path.join(DONE)).is_err() {
			continue;
		}
		for name in [EXE, DLL] {
			let _ = fs::remove_file(path.join(name));
		}
		if !path.join(EXE).exists() && !path.join(DLL).exists() {
			let _ = fs::remove_file(path.join(DONE));
			let _ = fs::remove_dir(path);
		}
	}
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) -> io::Result<()> {
	use windows::Win32::Foundation::{
		CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0,
	};
	use windows::Win32::System::Threading::{
		OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
	};

	// SAFETY: Request only synchronization on the launcher process and close
	// the owned handle before returning. The launcher may already have exited.
	unsafe {
		let handle = match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
			Ok(handle) => handle,
			Err(err) if err.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
				return Ok(());
			}
			Err(err) => return Err(io::Error::other(err)),
		};
		let status = WaitForSingleObject(handle, 60_000);
		CloseHandle(handle).map_err(io::Error::other)?;
		if status != WAIT_OBJECT_0 {
			return Err(io::Error::other(
				"Timed out waiting for ModBridge to close",
			));
		}
	}
	Ok(())
}

#[cfg(windows)]
pub(crate) fn run_if_helper() -> io::Result<bool> {
	let mut args = std::env::args_os().skip(1);
	if args.next().as_deref() != Some(std::ffi::OsStr::new(APPLY)) {
		return Ok(false);
	}
	let exe = std::env::current_exe()?;
	let stage = exe
		.parent()
		.filter(|d| is_stage(d))
		.ok_or_else(|| invalid("Invalid update location"))?;
	let root = stage
		.parent()
		.ok_or_else(|| invalid("Missing app folder"))?;
	let pid = args
		.next()
		.and_then(|p| p.to_str()?.parse().ok())
		.filter(|&p| p != 0)
		.ok_or_else(|| invalid("Missing launcher process"))?;
	let restart = args.next().is_some_and(|arg| arg == "--restart");
	wait_for_exit(pid)?;
	apply(stage, replace)?;
	if restart {
		std::process::Command::new(root.join(EXE))
			.current_dir(root)
			.env("MODBRIDGE_PORTABLE", "1")
			.spawn()?;
	}
	Ok(true)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Write;
	use zip::{ZipWriter, write::SimpleFileOptions};

	fn folder() -> TempDir {
		let dir = tempfile::Builder::new()
			.prefix("Moved launcher ")
			.tempdir()
			.unwrap();
		for name in [EXE, DLL, ".portable", "portable.txt", "extra.txt"] {
			fs::write(dir.path().join(name), b"old").unwrap();
		}
		for name in ["data", "portable_data"] {
			let data = dir.path().join(name);
			fs::create_dir(&data).unwrap();
			fs::write(data.join("world"), b"profile").unwrap();
		}
		dir
	}

	fn archive(files: &[&str]) -> Vec<u8> {
		let mut zip = ZipWriter::new(Cursor::new(vec![]));
		for file in files {
			let path = format!("ModBridge-Portable/{file}");
			if file.ends_with('/') {
				zip.add_directory(path, SimpleFileOptions::default())
					.unwrap();
			} else {
				zip.start_file(path, SimpleFileOptions::default()).unwrap();
				zip.write_all(b"new").unwrap();
			}
		}
		zip.finish().unwrap().into_inner()
	}

	#[test]
	fn replaces_only_the_application_in_the_running_folder() {
		let dir = folder();
		let root = dir.path();
		let zip = archive(&[EXE, DLL, ".portable", "portable.txt", "data/"]);
		let staged = StagedUpdate::prepare(&root.join(EXE), &zip).unwrap();
		assert_eq!(staged.dir.path().parent(), Some(root));
		cleanup(root);
		let stage = staged.dir.keep();
		drop(staged._pins);
		apply(&stage, replace).unwrap();
		cleanup(root);
		assert!(!stage.exists());
		for file in [EXE, DLL] {
			assert_eq!(fs::read(root.join(file)).unwrap(), b"new");
		}
		for file in ["data/world", "portable_data/world"] {
			assert_eq!(fs::read(root.join(file)).unwrap(), b"profile");
		}
		for file in [".portable", "portable.txt", "extra.txt"] {
			assert_eq!(fs::read(root.join(file)).unwrap(), b"old");
		}
	}

	#[test]
	fn failed_executable_swap_restores_the_loader() {
		let dir = folder();
		let root = dir.path();
		let staged =
			StagedUpdate::prepare(&root.join(EXE), &archive(&[EXE, DLL]))
				.unwrap();
		let error = apply(staged.dir.path(), |from, to| {
			if to == root.join(EXE) {
				return Err(io::ErrorKind::PermissionDenied.into());
			}
			replace(from, to)
		})
		.unwrap_err();
		assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
		assert!(staged.dir.path().join(DONE).is_file());
		assert!(!staged.dir.path().join("new.exe").exists());
		for file in [EXE, DLL] {
			assert_eq!(fs::read(root.join(file)).unwrap(), b"old");
		}
	}

	#[test]
	fn invalid_or_cancelled_updates_leave_no_staged_files() {
		let dir = folder();
		let root = dir.path();
		let count = || fs::read_dir(root).unwrap().count();
		let initial = count();
		for bytes in [
			vec![],
			archive(&[EXE]),
			archive(&[DLL]),
			archive(&["setup.exe"]),
			archive(&[EXE, DLL, "../outside"]),
			archive(&[EXE, DLL, "data/world"]),
			archive(&[EXE, DLL, "C:\\elsewhere"]),
		] {
			assert!(StagedUpdate::prepare(&root.join(EXE), &bytes).is_err());
		}
		drop(
			StagedUpdate::prepare(&root.join(EXE), &archive(&[EXE, DLL]))
				.unwrap(),
		);
		assert_eq!(count(), initial);
		assert!(apply(root, replace).is_err());
		assert_eq!(fs::read(root.join(EXE)).unwrap(), b"old");
		assert_eq!(fs::read(root.join("data/world")).unwrap(), b"profile");
	}

	#[cfg(unix)]
	#[test]
	fn refuses_a_linked_target() {
		let dir = folder();
		let root = dir.path();
		fs::remove_file(root.join(DLL)).unwrap();
		std::os::unix::fs::symlink(root.join("data/world"), root.join(DLL))
			.unwrap();
		assert!(
			StagedUpdate::prepare(&root.join(EXE), &archive(&[EXE, DLL]))
				.is_err()
		);
	}
}
