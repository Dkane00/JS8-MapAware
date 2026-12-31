//! Checking GitHub for a newer JS8-MapAware, and putting it in place of
//! this copy.
//!
//! A copy put there by tools/install-linux.sh, an unpacked Linux download
//! and the Windows .exe can update themselves. A program built from source
//! (in target/) or put somewhere else on Linux is only told a new version
//! is out. Settings and data live elsewhere, so an update loses nothing.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

const LATEST_API: &str = "https://api.github.com/repos/Dkane00/JS8-MapAware/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/Dkane00/JS8-MapAware/releases/latest";
/// The version that is running.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PROGRAM: &str = if cfg!(windows) { "js8-mapaware.exe" } else { "js8-mapaware" };

/// Set after an update: main starts this once the window has closed and
/// the settings are saved.
pub static RESTART: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// "0.2.0" (the tag without its "v").
    pub version: String,
    pub notes: String,
    pub url: String,
    /// The download for this kind of computer, if the release has one.
    pub asset: Option<Asset>,
}

/// "v0.10.1" -> [0, 10, 1]. Anything that isn't a number counts as 0.
fn version_parts(v: &str) -> Vec<u64> {
    v.trim_start_matches(['v', 'V'])
        .split('.')
        .map(|p| p.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0))
        .collect()
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    version_parts(latest) > version_parts(current)
}

/// The release file made for this kind of computer
/// (.github/workflows/release.yml names them).
fn asset_name(tag: &str) -> Option<String> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(format!("js8-mapaware-{tag}-linux-x86_64.tar.gz"))
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        Some(format!("js8-mapaware-{tag}-windows-x86_64.zip"))
    } else {
        None
    }
}

/// Read GitHub's description of a release.
fn parse_release(json: &str) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("unexpected answer: {e}"))?;
    let tag = v["tag_name"].as_str().ok_or("unexpected answer: no version number")?;
    let asset = asset_name(tag).and_then(|name| {
        let a = v["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(name.as_str()))?;
        Some(Asset {
            url: a["browser_download_url"].as_str().filter(|u| u.starts_with("https://"))?.to_string(),
            sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
            name,
        })
    });
    Ok(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes: v["body"].as_str().unwrap_or("").trim().to_string(),
        url: v["html_url"].as_str().filter(|u| u.starts_with("https://")).unwrap_or(RELEASES_PAGE).to_string(),
        asset,
    })
}

fn agent() -> ureq::Agent {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(concat!("JS8-MapAware/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Ask GitHub for the latest published release.
pub fn fetch_latest() -> Result<Release, String> {
    let text = agent()
        .get(LATEST_API)
        .header("Accept", "application/vnd.github+json")
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| e.to_string())?;
    parse_release(&text)
}

/// Whether the program at `exe` is a copy an update may replace.
fn may_replace(exe: &Path, home: Option<&Path>) -> bool {
    let built_from_source = exe.parent().is_some_and(|d| {
        (d.ends_with("release") || d.ends_with("debug")) && d.ancestors().any(|a| a.ends_with("target"))
    });
    if built_from_source {
        return false;
    }
    if cfg!(windows) {
        return true;
    }
    // Where the install script puts it, or an unpacked download.
    home.is_some_and(|h| exe == h.join(".local/bin").join(PROGRAM))
        || exe.parent().is_some_and(|d| d.join("tools/install-linux.sh").is_file())
}

/// This program's file, if it can update itself.
pub fn self_update_target() -> Option<PathBuf> {
    asset_name("")?;
    let exe = std::env::current_exe().ok()?;
    let home = dirs::home_dir().map(|h| h.canonicalize().unwrap_or(h));
    may_replace(&exe, home.as_deref()).then_some(exe)
}

fn old_copy(exe: &Path) -> PathBuf {
    exe.with_extension("old")
}

/// Remove what an earlier update left behind (Windows keeps the old program
/// until it has stopped running).
pub fn clean_up() {
    if let Some(exe) = self_update_target() {
        if cfg!(windows) {
            let _ = std::fs::remove_file(old_copy(&exe));
        }
    }
}

fn download(url: &str, to: &Path, progress: &mut dyn FnMut(String)) -> Result<String, String> {
    let mut resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut out = File::create(to).map_err(|e| e.to_string())?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let (mut got, mut said) = (0u64, 0u64);
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        got += n as u64;
        if got - said >= 500_000 {
            said = got;
            let of = total.map_or(String::new(), |t| format!(" of {:.0}", t as f64 / 1e6));
            progress(format!("Downloading: {:.0}{of} MB", got as f64 / 1e6));
        }
    }
    Ok(hash.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Unpack a release download into `to`. It holds one folder, named as the
/// file is without its ending.
fn unpack(archive: &Path, to: &Path) -> Result<PathBuf, String> {
    let name = archive.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let folder = if let Some(stem) = name.strip_suffix(".tar.gz") {
        let status = Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(to).status().map_err(|e| format!("can't run tar: {e}"))?;
        if !status.success() {
            return Err("tar couldn't unpack the download".into());
        }
        stem
    } else {
        let mut z = zip::ZipArchive::new(File::open(archive).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        z.extract(to).map_err(|e| e.to_string())?;
        name.strip_suffix(".zip").unwrap_or(name)
    };
    let folder = to.join(folder);
    if !folder.join(PROGRAM).is_file() {
        return Err("the download doesn't look like JS8-MapAware".into());
    }
    Ok(folder)
}

/// Make sure the downloaded program starts on this computer and is the
/// version expected, before the working one is given up.
fn check_runs(program: &Path, version: &str) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.arg("--version");
    let out = cmd.output().map_err(|e| format!("the new program doesn't start: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || said.trim() != format!("JS8-MapAware {version}") {
        return Err("the new program doesn't run on this computer".into());
    }
    Ok(())
}

/// Put the program `new` where `exe` is.
fn swap_in(new: &Path, exe: &Path) -> Result<(), String> {
    if cfg!(windows) {
        // A running program can't be overwritten there, only renamed.
        let old = old_copy(exe);
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old).map_err(|e| format!("can't replace the program: {e}"))?;
        if let Err(e) = std::fs::rename(new, exe) {
            let _ = std::fs::rename(&old, exe);
            return Err(format!("can't put the new program in place: {e}"));
        }
    } else {
        std::fs::rename(new, exe).map_err(|e| format!("can't replace the program: {e}"))?;
    }
    Ok(())
}

/// Download `release` and put it in place of `exe`. Nothing is changed if
/// it fails.
pub fn install(release: &Release, exe: &Path, progress: &mut dyn FnMut(String)) -> Result<(), String> {
    let asset = release.asset.as_ref().ok_or("this release has no download for this computer")?;
    let dir = exe.parent().ok_or("can't tell where the program is")?;
    // Beside the program, so the last step is a rename on the same disk.
    let work = dir.join(".js8-mapaware-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir(&work).map_err(|e| format!("can't write in {}: {e}", dir.display()))?;
    let result = (|| {
        let archive = work.join(&asset.name);
        let sha = download(&asset.url, &archive, progress)?;
        if asset.sha256.as_ref().is_some_and(|want| *want != sha) {
            return Err("the download is damaged (checksum doesn't match)".to_string());
        }
        progress("Installing".into());
        let folder = unpack(&archive, &work)?;
        let new = folder.join(PROGRAM);
        check_runs(&new, &release.version)?;
        swap_in(&new, exe)?;
        // The manual and notes that came beside an unpacked copy.
        for name in ["JS8-MapAware-User-Manual.pdf", "README.md", "LICENSE"] {
            if dir.join(name).is_file() {
                let _ = std::fs::copy(folder.join(name), dir.join(name));
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("v0.2.0", "0.1.5"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("v0.1.5", "0.1.5"));
        assert!(!is_newer("0.1.4", "0.1.5"));
    }

    #[test]
    fn release_answer_is_read() {
        let name = asset_name("v9.0.0").unwrap();
        let json = format!(
            r#"{{"tag_name":"v9.0.0","body":" New things \n","html_url":"https://example.invalid/r",
            "assets":[{{"name":"JS8-MapAware-User-Manual.pdf","browser_download_url":"https://example.invalid/m"}},
            {{"name":"{name}","browser_download_url":"https://example.invalid/a","digest":"sha256:ABC1"}}]}}"#
        );
        let r = parse_release(&json).unwrap();
        assert_eq!(r.version, "9.0.0");
        assert_eq!(r.notes, "New things");
        assert_eq!(r.asset, Some(Asset { name, url: "https://example.invalid/a".into(), sha256: Some("abc1".into()) }));
        assert!(parse_release(r#"{"message":"rate limited"}"#).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn only_installed_or_downloaded_copies_are_replaced() {
        let home = Path::new("/home/x");
        assert!(may_replace(Path::new("/home/x/.local/bin/js8-mapaware"), Some(home)));
        assert!(!may_replace(Path::new("/home/x/JS8-MapAware/target/release/js8-mapaware"), Some(home)));
        assert!(!may_replace(Path::new("/opt/elsewhere/js8-mapaware"), Some(home)));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_is_not_the_expected_version_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("js8ma-up-{}", std::process::id()));
        std::fs::write(&p, "#!/bin/sh\necho JS8-MapAware 9.0.0\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check_runs(&p, "9.0.0").is_ok());
        assert!(check_runs(&p, "9.0.1").is_err());
        std::fs::remove_file(&p).unwrap();
    }
}
