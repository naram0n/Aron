//! Bassed's own copies of the programs that do the downloading, kept up to date from their official releases.
use crate::online;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Duration;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

struct Tool {
    name: &'static str,
    repo: &'static str,
    /// How the name of the right file in a release ends.
    asset: &'static str,
    files: &'static [&'static str],
}

const TOOLS: [Tool; 3] = [
    Tool { name: "yt-dlp", repo: "yt-dlp/yt-dlp", asset: "yt-dlp.exe", files: &["yt-dlp.exe"] },
    // yt-dlp needs it to run YouTube's JavaScript.
    Tool { name: "Deno", repo: "denoland/deno", asset: "deno-x86_64-pc-windows-msvc.zip", files: &["deno.exe"] },
    Tool { name: "ffmpeg", repo: "GyanD/codexffmpeg", asset: "essentials_build.zip", files: &["ffmpeg.exe", "ffprobe.exe"] },
];

static DIR: OnceLock<PathBuf> = OnceLock::new();
static STATUS: Mutex<String> = Mutex::new(String::new());
/// Held for reading while the programs run: Windows can't replace them then.
pub static IN_USE: RwLock<()> = RwLock::new(());

pub fn dir() -> &'static Path {
    DIR.get().map_or(Path::new(""), |d| d)
}

pub fn ready() -> bool {
    DIR.get().is_some_and(|dir| TOOLS.iter().flat_map(|t| t.files).all(|f| dir.join(f).exists()))
}

/// What to tell the user; mostly empty.
pub fn status() -> String {
    STATUS.lock().unwrap().clone()
}

fn say(ctx: &egui::Context, text: String) {
    *STATUS.lock().unwrap() = text;
    ctx.request_repaint();
}

/// Gets what is missing now, and looks for new versions every day.
pub fn keep_updated(dir: PathBuf, ctx: egui::Context) {
    if DIR.set(dir).is_err() {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let result = update(&ctx);
            let wait = match (&result, ready()) {
                (Ok(()), _) => 24 * 60 * 60,
                (Err(_), true) => 60 * 60,
                (Err(_), false) => 60,
            };
            // Without news of an update the present versions still do.
            say(&ctx, match result {
                Err(e) if !ready() => format!("Couldn't get the download programs, trying again in a minute. {e:#}"),
                _ => String::new(),
            });
            std::thread::sleep(Duration::from_secs(wait));
        }
    });
}

fn update(ctx: &egui::Context) -> Result<()> {
    fs::create_dir_all(dir())?;
    let mut result = Ok(());
    // One that fails doesn't hold back the others.
    for tool in &TOOLS {
        if let Err(e) = update_one(tool, dir(), ctx) {
            log::warn!("Updating {}: {e:#}", tool.name);
            result = Err(e.context(tool.name));
        }
    }
    result
}

fn update_one(tool: &Tool, dir: &Path, ctx: &egui::Context) -> Result<()> {
    let release = online::get(&format!("https://api.github.com/repos/{}/releases/latest", tool.repo), &[])?;
    let asset = release["assets"].as_array().into_iter().flatten()
        .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(tool.asset)))
        .context("The newest release has no file for Windows")?;
    let digest = asset["digest"].as_str().context("The newest release has no checksum")?;
    let url = asset["browser_download_url"].as_str().context("The newest release has no link")?;
    let size = asset["size"].as_u64().unwrap_or(0);
    let mark = dir.join(format!("{}.version", tool.name));
    let complete = tool.files.iter().all(|f| dir.join(f).exists());
    if complete && fs::read_to_string(&mark).is_ok_and(|have| have == digest) {
        return Ok(());
    }

    let verb = if complete { "Updating" } else { "Getting" };
    let bytes = download(url, size, |percent| say(ctx, format!("{verb} {}: {percent}%", tool.name)))?;
    ensure!(sha256(&bytes)? == digest, "The download was damaged");
    let package = dir.join("package.new");
    fs::write(&package, bytes)?;
    let new = |file: &str| dir.join(format!("{file}.new"));
    if tool.asset.ends_with(".zip") {
        for file in tool.files {
            unpack(&package, file, &new(file))?;
        }
        fs::remove_file(&package)?;
    } else {
        fs::rename(&package, new(tool.files[0]))?;
    }

    // Tried again and again, because waiting for the lock would hold up new lookups during a long download.
    let _alone = loop {
        match IN_USE.try_write() {
            Ok(guard) => break guard,
            Err(_) => {
                say(ctx, String::new());
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    };
    for file in tool.files {
        fs::rename(new(file), dir.join(file)).with_context(|| format!("Couldn't replace {file}"))?;
    }
    fs::write(mark, digest)?;
    log::info!("{} is now {}", tool.name, release["tag_name"]);
    Ok(())
}

fn download(url: &str, size: u64, progress: impl Fn(u64)) -> Result<Vec<u8>> {
    let mut answer = online::agent()
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(60 * 60)))
        .build()
        .call()
        .context("Couldn't reach the internet")?;
    let mut reader = answer.body_mut().as_reader().take(size);
    let (mut bytes, mut shown) = (Vec::new(), None);
    while reader.by_ref().take(1 << 20).read_to_end(&mut bytes)? > 0 {
        let percent = bytes.len() as u64 * 100 / size;
        if shown != Some(percent) {
            shown = Some(percent);
            progress(percent);
        }
    }
    Ok(bytes)
}

/// In the form GitHub gives it.
fn sha256(bytes: &[u8]) -> Result<String> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }.ok()?;
    Ok(format!("sha256:{}", hash.map(|b| format!("{b:02x}")).concat()))
}

/// Takes one file out of a zip, with the tar that comes with Windows.
fn unpack(package: &Path, file: &str, to: &Path) -> Result<()> {
    let windows = std::env::var_os("SystemRoot").context("No Windows folder")?;
    let done = Command::new(Path::new(&windows).join("System32/tar.exe"))
        .arg("-xOf")
        .arg(package)
        .arg(format!("*{file}"))
        .stdout(File::create(to)?)
        .creation_flags(super::engine::CREATE_NO_WINDOW)
        .status()
        .context("Couldn't start tar")?;
    ensure!(done.success() && fs::metadata(to)?.len() > 0, "Couldn't unpack {file}");
    Ok(())
}

/// The real programs, for the tests that download. They stay in the temp folder for the next run.
#[cfg(test)]
pub fn for_tests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        DIR.set(std::env::temp_dir().join("bassed-test-tools")).unwrap();
        update(&egui::Context::default()).unwrap();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_look_like_githubs() {
        let abc = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(b"abc").unwrap(), abc);
    }

    #[test]
    #[ignore = "network"]
    fn live_old_versions_are_replaced() {
        let dir = crate::test_dir("tools");
        fs::write(dir.join("yt-dlp.exe"), "old").unwrap();
        fs::write(dir.join("yt-dlp.version"), "old").unwrap();
        let running = IN_USE.read().unwrap();
        std::thread::scope(|s| {
            let updating = s.spawn(|| update_one(&TOOLS[0], &dir, &egui::Context::default()));
            while !dir.join("yt-dlp.exe.new").exists() {
                assert!(!updating.is_finished());
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(fs::read(dir.join("yt-dlp.exe")).unwrap(), b"old", "replaced while in use");
            drop(running);
            updating.join().unwrap().unwrap();
        });
        let version = Command::new(dir.join("yt-dlp.exe")).arg("--version").output().unwrap();
        assert!(version.status.success());
        // The second time there is nothing to do.
        let before = fs::metadata(dir.join("yt-dlp.exe")).unwrap().modified().unwrap();
        update_one(&TOOLS[0], &dir, &egui::Context::default()).unwrap();
        assert_eq!(fs::metadata(dir.join("yt-dlp.exe")).unwrap().modified().unwrap(), before);
        fs::remove_dir_all(dir).unwrap();
    }
}
