use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const DEFAULT_REPO: &str = "mytischi/bimplot";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const REVIT_YEARS: [&str; 3] = ["2024", "2025", "2026"];

#[derive(Args, Debug, Clone, Default)]
pub struct UpdateArgs {
    /// Only check for a newer release without downloading or modifying files
    #[arg(long)]
    pub check: bool,

    /// Install a specific release version or tag (e.g. 0.2.0 or v0.2.0)
    #[arg(long)]
    pub version: Option<String>,

    /// Update from a local release ZIP archive (offline / air-gapped mode)
    #[arg(long)]
    pub from: Option<PathBuf>,

    /// Optional expected SHA-256 hex digest when updating via --from
    #[arg(long)]
    pub sha256: Option<String>,

    /// Reinstall even if the current version is already up to date
    #[arg(long)]
    pub force: bool,

    /// Only apply previously staged Revit bridge DLL updates (when Revit has been closed)
    #[arg(long)]
    pub apply_pending: bool,

    /// Override installation directory (defaults to current bimplot install dir or %LOCALAPPDATA%\bimplot)
    #[arg(long)]
    pub install_dir: Option<PathBuf>,

    /// Override GitHub repository in owner/name form (defaults to mytischi/bimplot or BIMPLOT_REPO)
    #[arg(long)]
    pub repo: Option<String>,

    /// Skip updating Revit add-in DLLs and manifests
    #[arg(long)]
    pub skip_revit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        if trimmed.is_empty() {
            return None;
        }
        let main_and_build = trimmed.split('+').next().unwrap_or(trimmed);
        let mut parts_pre = main_and_build.splitn(2, '-');
        let core = parts_pre.next()?;
        let pre = parts_pre
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let nums: Vec<&str> = core.split('.').collect();
        if nums.len() < 2 || nums.len() > 3 {
            return None;
        }
        let major = nums[0].parse::<u64>().ok()?;
        let minor = nums[1].parse::<u64>().ok()?;
        let patch = if nums.len() == 3 {
            nums[2].parse::<u64>().ok()?
        } else {
            0
        };
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (SemVer::parse(candidate), SemVer::parse(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => {
            candidate.trim().trim_start_matches(['v', 'V'])
                != current.trim().trim_start_matches(['v', 'V'])
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UpdateCheckCache {
    repo: String,
    checked_at_unix: u64,
    latest_version: String,
    tag_name: String,
    release_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckStatus {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub from_cache: bool,
    pub revit_pending: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PendingRevitReport {
    pub applied: Vec<String>,
    pub still_pending: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInstallResult {
    pub ok: bool,
    pub already_up_to_date: bool,
    pub previous_version: String,
    pub installed_version: String,
    pub install_dir: String,
    pub sha256_verified: bool,
    pub sha256: String,
    pub revit_updated: Vec<String>,
    pub revit_pending: Vec<String>,
    pub restart_required: bool,
}

#[derive(Debug, Clone)]
struct ReleaseInfo {
    version: String,
    tag_name: String,
    release_url: String,
    zip_url: String,
    sha_url: Option<String>,
}

pub fn bimplot_data_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("bimplot")
}

fn update_cache_path() -> PathBuf {
    bimplot_data_dir().join("update-check.json")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn default_repo(override_repo: Option<&str>) -> String {
    if let Some(r) = override_repo {
        let t = r.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if let Ok(env_r) = std::env::var("BIMPLOT_REPO") {
        let t = env_r.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    DEFAULT_REPO.to_string()
}

fn hidden_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Best-effort cleanup of `.old` binaries left behind by an in-place Windows self-update.
pub fn cleanup_stale_old_files() {
    let mut dirs = vec![bimplot_data_dir()];
    if let Ok(cur) = std::env::current_exe() {
        if let Some(parent) = cur.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    for dir in dirs {
        for name in ["bimplot.exe.old", "bimplot.com.old"] {
            let p = dir.join(name);
            if p.exists() {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

fn revit_addins_paths(year: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let appdata = std::env::var("APPDATA").ok()?;
    if appdata.trim().is_empty() {
        return None;
    }
    let addins = PathBuf::from(appdata)
        .join("Autodesk")
        .join("Revit")
        .join("Addins")
        .join(year);
    let dll_dir = addins.join("Bimplot");
    Some((
        addins,
        dll_dir.join("Bimplot.RevitBridge.dll"),
        dll_dir.join("Bimplot.RevitBridge.dll.pending"),
    ))
}

/// Applies any staged `Bimplot.RevitBridge.dll.pending` files whose Revit process is closed.
pub fn apply_pending_revit_dlls() -> PendingRevitReport {
    let mut report = PendingRevitReport::default();
    for year in REVIT_YEARS {
        let Some((_, dest, pending)) = revit_addins_paths(year) else {
            continue;
        };
        if !pending.exists() {
            continue;
        }
        match fs::copy(&pending, &dest) {
            Ok(_) => {
                let _ = fs::remove_file(&pending);
                report.applied.push(year.to_string());
            }
            Err(_) => {
                report.still_pending.push(year.to_string());
            }
        }
    }
    report
}

pub fn check_for_update(force_refresh: bool, repo_override: Option<&str>) -> UpdateCheckStatus {
    let pending_rep = apply_pending_revit_dlls();
    let repo = default_repo(repo_override);

    if !force_refresh && std::env::var("BIMPLOT_NO_UPDATE_CHECK").ok().as_deref() == Some("1") {
        return UpdateCheckStatus {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            from_cache: false,
            revit_pending: pending_rep.still_pending,
            error: None,
        };
    }

    if !force_refresh {
        if let Some(cached) = read_cache(&repo) {
            let avail = is_newer_version(&cached.latest_version, CURRENT_VERSION);
            return UpdateCheckStatus {
                current_version: CURRENT_VERSION.to_string(),
                latest_version: Some(cached.latest_version),
                update_available: avail,
                release_url: Some(cached.release_url),
                from_cache: true,
                revit_pending: pending_rep.still_pending,
                error: None,
            };
        }
    }

    match fetch_release(&repo, None) {
        Ok(rel) => {
            write_cache(&UpdateCheckCache {
                repo,
                checked_at_unix: now_unix_secs(),
                latest_version: rel.version.clone(),
                tag_name: rel.tag_name.clone(),
                release_url: rel.release_url.clone(),
            });
            let avail = is_newer_version(&rel.version, CURRENT_VERSION);
            UpdateCheckStatus {
                current_version: CURRENT_VERSION.to_string(),
                latest_version: Some(rel.version),
                update_available: avail,
                release_url: Some(rel.release_url),
                from_cache: false,
                revit_pending: pending_rep.still_pending,
                error: None,
            }
        }
        Err(err) => UpdateCheckStatus {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            from_cache: false,
            revit_pending: pending_rep.still_pending,
            error: Some(err),
        },
    }
}

fn read_cache(repo: &str) -> Option<UpdateCheckCache> {
    let raw = fs::read_to_string(update_cache_path()).ok()?;
    let cache: UpdateCheckCache = serde_json::from_str(&raw).ok()?;
    if !cache.repo.eq_ignore_ascii_case(repo) {
        return None;
    }
    let age = now_unix_secs().saturating_sub(cache.checked_at_unix);
    if age > CACHE_TTL_SECS {
        return None;
    }
    Some(cache)
}

fn write_cache(cache: &UpdateCheckCache) {
    let path = update_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cache) {
        let _ = fs::write(path, json);
    }
}

fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let out = hidden_cmd("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            &timeout_secs.to_string(),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: bimplot/{}", CURRENT_VERSION),
            url,
        ])
        .output();

    if let Ok(o) = out {
        if o.status.success() {
            return Ok(String::from_utf8_lossy(&o.stdout).to_string());
        }
        let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
        if !stderr.is_empty() {
            return Err(format!("HTTP request failed: {}", stderr));
        }
    }

    // PowerShell fallback
    let ps_cmd = format!(
        "$ProgressPreference='SilentlyContinue'; (Invoke-WebRequest -UseBasicParsing -TimeoutSec {} -Headers @{{'User-Agent'='bimplot/{}';'Accept'='application/vnd.github+json'}} -Uri '{}').Content",
        timeout_secs,
        CURRENT_VERSION,
        url.replace('\'', "''")
    );
    let ps = hidden_cmd("powershell.exe")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
        .map_err(|e| format!("Failed invoking HTTP client: {}", e))?;
    if !ps.status.success() {
        let stderr = String::from_utf8_lossy(&ps.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("HTTP GET failed for {}", url)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&ps.stdout).to_string())
}

fn http_download_file(url: &str, dest: &Path, timeout_secs: u64) -> Result<(), String> {
    let out = hidden_cmd("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            &timeout_secs.to_string(),
            "-H",
            &format!("User-Agent: bimplot/{}", CURRENT_VERSION),
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .output();

    if let Ok(o) = out {
        if o.status.success() && dest.exists() {
            return Ok(());
        }
    }

    let ps_cmd = format!(
        "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -UseBasicParsing -TimeoutSec {} -Headers @{{'User-Agent'='bimplot/{}'}} -Uri '{}' -OutFile '{}'",
        timeout_secs,
        CURRENT_VERSION,
        url.replace('\'', "''"),
        dest.to_string_lossy().replace('\'', "''")
    );
    let ps = hidden_cmd("powershell.exe")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
        .map_err(|e| format!("Failed downloading update: {}", e))?;
    if !ps.status.success() || !dest.exists() {
        let stderr = String::from_utf8_lossy(&ps.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("Failed downloading {}", url)
        } else {
            stderr
        });
    }
    Ok(())
}

fn parse_tag_from_redirect_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let trimmed = line.trim();
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("location") {
            continue;
        }
        let loc = value.trim();
        let marker = "/releases/tag/";
        if let Some(idx) = loc.find(marker) {
            let after = &loc[idx + marker.len()..];
            let tag = after
                .split(['?', '#', '/'])
                .next()
                .unwrap_or("")
                .trim();
            if !tag.is_empty() {
                return Some(tag.to_string());
            }
        }
    }
    None
}

fn release_info_from_tag(repo: &str, tag_name: String) -> ReleaseInfo {
    let version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let release_url = format!("https://github.com/{}/releases/tag/{}", repo, tag_name);
    let zip_url = format!(
        "https://github.com/{}/releases/download/{}/bimplot-windows-x64.zip",
        repo, tag_name
    );
    let sha_url = Some(format!(
        "https://github.com/{}/releases/download/{}/bimplot-windows-x64.zip.sha256",
        repo, tag_name
    ));
    ReleaseInfo {
        version,
        tag_name,
        release_url,
        zip_url,
        sha_url,
    }
}

fn fetch_latest_release_via_redirect(repo: &str) -> Result<ReleaseInfo, String> {
    let url = format!("https://github.com/{}/releases/latest", repo);
    let out = hidden_cmd("curl.exe")
        .args([
            "-sSI",
            "--max-time",
            "15",
            "-H",
            &format!("User-Agent: bimplot/{}", CURRENT_VERSION),
            &url,
        ])
        .output();

    if let Ok(o) = out {
        if o.status.success() {
            let headers = String::from_utf8_lossy(&o.stdout);
            if let Some(tag) = parse_tag_from_redirect_headers(&headers) {
                return Ok(release_info_from_tag(repo, tag));
            }
            if headers.to_ascii_lowercase().contains("location:") {
                return Err("No published releases found (404)".to_string());
            }
        }
    }

    // PowerShell fallback for environments where curl.exe cannot traverse system proxy
    let ps_cmd = format!(
        "$ProgressPreference='SilentlyContinue'; $req=[System.Net.HttpWebRequest]::Create('{}'); $req.AllowAutoRedirect=$false; $req.Timeout=15000; $req.UserAgent='bimplot/{}'; $resp=$req.GetResponse(); try {{ Write-Output ('Location: ' + $resp.Headers['Location']) }} finally {{ $resp.Close() }}",
        url.replace('\'', "''"),
        CURRENT_VERSION
    );
    let ps = hidden_cmd("powershell.exe")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
        .map_err(|e| format!("Failed resolving latest release redirect: {}", e))?;
    if ps.status.success() {
        let headers = String::from_utf8_lossy(&ps.stdout);
        if let Some(tag) = parse_tag_from_redirect_headers(&headers) {
            return Ok(release_info_from_tag(repo, tag));
        }
        return Err("No published releases found (404)".to_string());
    }
    let stderr = String::from_utf8_lossy(&ps.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        format!("Failed resolving latest release for {}", repo)
    } else {
        stderr
    })
}

fn fetch_release(repo: &str, explicit_version: Option<&str>) -> Result<ReleaseInfo, String> {
    let url = match explicit_version {
        Some(v) => {
            let tag = if v.trim().starts_with(['v', 'V']) {
                v.trim().to_string()
            } else {
                format!("v{}", v.trim())
            };
            format!("https://api.github.com/repos/{}/releases/tags/{}", repo, tag)
        }
        None => format!("https://api.github.com/repos/{}/releases/latest", repo),
    };

    let body = match http_get_text(&url, 15) {
        Ok(b) => b,
        Err(api_err) => {
            // Fall back to github.com/releases/latest redirect when api.github.com hits 504 or rate limits.
            if explicit_version.is_none() {
                if let Ok(rel) = fetch_latest_release_via_redirect(repo) {
                    return Ok(rel);
                }
            } else if let Some(v) = explicit_version {
                if !api_err.contains("404") {
                    let tag = if v.trim().starts_with(['v', 'V']) {
                        v.trim().to_string()
                    } else {
                        format!("v{}", v.trim())
                    };
                    return Ok(release_info_from_tag(repo, tag));
                }
            }
            return Err(api_err);
        }
    };
    let v: Value =
        serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub release JSON: {}", e))?;

    let tag_name = v["tag_name"]
        .as_str()
        .ok_or_else(|| "GitHub release JSON missing tag_name".to_string())?
        .to_string();
    let version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let release_url = v["html_url"]
        .as_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://github.com/{}/releases/tag/{}", repo, tag_name));

    let assets = v["assets"]
        .as_array()
        .ok_or_else(|| "GitHub release has no downloadable assets".to_string())?;

    let mut zip_url: Option<String> = None;
    let mut sha_url: Option<String> = None;

    for a in assets {
        let name = a["name"].as_str().unwrap_or("");
        let dl = a["browser_download_url"].as_str().unwrap_or("");
        if name.eq_ignore_ascii_case("bimplot-windows-x64.zip") {
            zip_url = Some(dl.to_string());
        } else if name.eq_ignore_ascii_case("bimplot-windows-x64.zip.sha256") {
            sha_url = Some(dl.to_string());
        }
    }
    if zip_url.is_none() {
        for a in assets {
            let name = a["name"].as_str().unwrap_or("");
            let dl = a["browser_download_url"].as_str().unwrap_or("");
            if name.ends_with("-windows-x64.zip") {
                zip_url = Some(dl.to_string());
            } else if name.ends_with("-windows-x64.zip.sha256") {
                sha_url = Some(dl.to_string());
            }
        }
    }

    let zip_url = zip_url.ok_or_else(|| {
        format!(
            "Release {} does not contain a bimplot-windows-x64.zip asset",
            tag_name
        )
    })?;

    Ok(ReleaseInfo {
        version,
        tag_name,
        release_url,
        zip_url,
        sha_url,
    })
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Failed opening '{}': {}", path.display(), e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{:02x}", b)).collect())
}

fn parse_sha256_text(text: &str) -> Option<String> {
    let tok = text.split_whitespace().next()?;
    let clean = tok.trim().to_ascii_lowercase();
    if clean.len() == 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(clean)
    } else {
        None
    }
}

fn extract_zip_safe(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let f = fs::File::open(zip_path)
        .map_err(|e| format!("Failed opening archive '{}': {}", zip_path.display(), e))?;
    let mut archive =
        zip::ZipArchive::new(f).map_err(|e| format!("Invalid ZIP archive: {}", e))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| {
                format!(
                    "Blocked unsafe ZIP entry path: {}",
                    entry.name().unwrap_or_default()
                )
            })?
            .to_path_buf();
        if rel
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(format!("Blocked unsafe ZIP path '{}'", rel.display()));
        }
        let out_path = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out_file = fs::File::create(&out_path).map_err(|e| e.to_string())?;
            io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn resolve_bundle_root(extract_dir: &Path) -> PathBuf {
    if extract_dir.join("bimplot.exe").exists() {
        return extract_dir.to_path_buf();
    }
    if let Ok(entries) = fs::read_dir(extract_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && p.join("bimplot.exe").exists() {
                return p;
            }
        }
    }
    extract_dir.to_path_buf()
}

fn resolve_install_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(d) = explicit {
        return d.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            // Avoid overwriting cargo target/release during dev runs
            let lower = parent.to_string_lossy().to_ascii_lowercase();
            if !lower.contains("\\target\\") && !lower.contains("/target/") {
                return parent.to_path_buf();
            }
        }
    }
    bimplot_data_dir()
}

fn hot_swap_binary(src: &Path, dest: &Path) -> Result<(), String> {
    if !src.exists() {
        return Err(format!("Release package missing '{}'", src.display()));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if dest.exists() {
        let old = dest.with_file_name(format!(
            "{}.old",
            dest.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "bimplot.bin".into())
        ));
        let _ = fs::remove_file(&old);
        fs::rename(dest, &old)
            .map_err(|e| format!("Failed staging running binary '{}': {}", dest.display(), e))?;
    }
    fs::copy(src, dest)
        .map_err(|e| format!("Failed copying updated binary to '{}': {}", dest.display(), e))?;
    Ok(())
}

fn update_revit_bridges(bundle_root: &Path) -> (Vec<String>, Vec<String>) {
    let mut updated = Vec::new();
    let mut pending = Vec::new();
    let matrix = [
        ("2024", "net48", "{9C4A2E71-2024-4B8F-A12E-7D3B5E100101}", "Bimplot.R24.addin"),
        ("2025", "net8.0-windows", "{9C4A2E71-2025-4B8F-A12E-7D3B5E100102}", "Bimplot.R25.addin"),
        ("2026", "net8.0-windows", "{9C4A2E71-2026-4B8F-A12E-7D3B5E100103}", "Bimplot.R26.addin"),
    ];

    for (yr, tfm, addin_id, addin_file) in matrix {
        let prog = PathBuf::from(format!(r"C:\Program Files\Autodesk\Revit {}", yr));
        let Some((addins_dir, dest_dll, pending_dll)) = revit_addins_paths(yr) else {
            continue;
        };
        if !prog.exists() && !addins_dir.exists() {
            continue;
        }
        let src_dll = bundle_root
            .join("revit-bridge")
            .join(tfm)
            .join("Bimplot.RevitBridge.dll");
        if !src_dll.exists() {
            continue;
        }
        if let Some(parent) = dest_dll.parent() {
            let _ = fs::create_dir_all(parent);
        }

        match fs::copy(&src_dll, &dest_dll) {
            Ok(_) => {
                let _ = fs::remove_file(&pending_dll);
                updated.push(yr.to_string());
            }
            Err(_) => {
                if fs::copy(&src_dll, &pending_dll).is_ok() {
                    pending.push(yr.to_string());
                }
            }
        }

        let manifest = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<RevitAddIns>\n  <AddIn Type=\"Application\">\n    <Name>bimplot ({{arch++}})</Name>\n    <Assembly>Bimplot\\Bimplot.RevitBridge.dll</Assembly>\n    <FullClassName>Bimplot.RevitBridge.App</FullClassName>\n    <AddInId>{}</AddInId>\n    <VendorId>archplusplus</VendorId>\n    <VendorDescription>{{arch++}} bimplot Read-Only Batch Exporter Bridge</VendorDescription>\n  </AddIn>\n</RevitAddIns>\n",
            addin_id
        );
        let _ = fs::write(addins_dir.join(addin_file), manifest);
    }

    (updated, pending)
}

pub fn install_update(args: &UpdateArgs) -> Result<UpdateInstallResult, String> {
    cleanup_stale_old_files();
    let repo = default_repo(args.repo.as_deref());
    let install_dir = resolve_install_dir(args.install_dir.as_deref());

    let tmp_root = std::env::temp_dir().join(format!(
        "bimplot_update_{}_{}",
        std::process::id(),
        now_unix_secs()
    ));
    fs::create_dir_all(&tmp_root).map_err(|e| e.to_string())?;

    let result = (|| -> Result<UpdateInstallResult, String> {
        let (zip_path, expected_sha, target_ver_hint) = if let Some(ref local_zip) = args.from {
            if !local_zip.exists() {
                return Err(format!("Archive not found: '{}'", local_zip.display()));
            }
            let sha = if let Some(ref explicit) = args.sha256 {
                parse_sha256_text(explicit)
                    .ok_or_else(|| "Invalid --sha256 hex digest (must be 64 hex chars)".to_string())?
            } else {
                let sibling_sha = PathBuf::from(format!("{}.sha256", local_zip.display()));
                if sibling_sha.exists() {
                    let raw = fs::read_to_string(&sibling_sha).map_err(|e| e.to_string())?;
                    parse_sha256_text(&raw)
                        .ok_or_else(|| format!("Invalid SHA-256 file '{}'", sibling_sha.display()))?
                } else {
                    String::new()
                }
            };
            (local_zip.clone(), sha, None)
        } else {
            let rel = fetch_release(&repo, args.version.as_deref())?;
            if !args.force
                && args.version.is_none()
                && !is_newer_version(&rel.version, CURRENT_VERSION)
            {
                let pending_rep = apply_pending_revit_dlls();
                return Ok(UpdateInstallResult {
                    ok: true,
                    already_up_to_date: true,
                    previous_version: CURRENT_VERSION.to_string(),
                    installed_version: CURRENT_VERSION.to_string(),
                    install_dir: install_dir.to_string_lossy().to_string(),
                    sha256_verified: false,
                    sha256: String::new(),
                    revit_updated: pending_rep.applied,
                    revit_pending: pending_rep.still_pending,
                    restart_required: false,
                });
            }

            let dl_zip = tmp_root.join("bimplot-windows-x64.zip");
            http_download_file(&rel.zip_url, &dl_zip, 120)?;

            let sha = if let Some(ref sha_url) = rel.sha_url {
                let text = http_get_text(sha_url, 15)?;
                parse_sha256_text(&text)
                    .ok_or_else(|| "Malformed SHA-256 checksum file in release".to_string())?
            } else {
                return Err(format!(
                    "Release {} is missing its .sha256 checksum asset — refusing unverified download.",
                    rel.tag_name
                ));
            };
            (dl_zip, sha, Some(rel.version))
        };

        let actual_sha = sha256_file(&zip_path)?;
        let sha_verified = if !expected_sha.is_empty() {
            if actual_sha != expected_sha {
                return Err(format!(
                    "CHECKSUM_MISMATCH: expected {}, got {}",
                    expected_sha, actual_sha
                ));
            }
            true
        } else {
            false
        };

        let extract_dir = tmp_root.join("extract");
        fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
        extract_zip_safe(&zip_path, &extract_dir)?;

        let bundle_root = resolve_bundle_root(&extract_dir);
        let installed_ver = fs::read_to_string(bundle_root.join("VERSION"))
            .ok()
            .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
            .filter(|s| !s.is_empty())
            .or(target_ver_hint)
            .unwrap_or_else(|| CURRENT_VERSION.to_string());

        hot_swap_binary(&bundle_root.join("bimplot.exe"), &install_dir.join("bimplot.exe"))?;
        if bundle_root.join("bimplot.com").exists() {
            hot_swap_binary(&bundle_root.join("bimplot.com"), &install_dir.join("bimplot.com"))?;
        }

        let (revit_updated, revit_pending) = if args.skip_revit {
            (Vec::new(), Vec::new())
        } else {
            update_revit_bridges(&bundle_root)
        };

        // Refresh global update check cache only for real online installs into the default install dir
        // (avoids polluting %LOCALAPPDATA%\bimplot\update-check.json during sandbox tests or offline --from runs)
        if args.install_dir.is_none() && args.from.is_none() {
            write_cache(&UpdateCheckCache {
                repo,
                checked_at_unix: now_unix_secs(),
                latest_version: installed_ver.clone(),
                tag_name: format!("v{}", installed_ver),
                release_url: String::new(),
            });
        }

        Ok(UpdateInstallResult {
            ok: true,
            already_up_to_date: false,
            previous_version: CURRENT_VERSION.to_string(),
            installed_version: installed_ver,
            install_dir: install_dir.to_string_lossy().to_string(),
            sha256_verified: sha_verified,
            sha256: actual_sha,
            revit_updated,
            revit_pending,
            restart_required: true,
        })
    })();

    let _ = fs::remove_dir_all(&tmp_root);
    result
}

pub fn spawn_restarted_gui(target: Option<&str>) -> Result<(), String> {
    let install_dir = resolve_install_dir(None);
    let candidate = install_dir.join("bimplot.exe");
    let exe = if candidate.exists() {
        candidate
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?
    };
    let mut cmd = Command::new(&exe);
    if let Some(t) = target {
        if !t.trim().is_empty() {
            cmd.args(["--target", t.trim()]);
        }
    }
    cmd.spawn()
        .map_err(|e| format!("Failed restarting '{}': {}", exe.display(), e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn semver_ordering_and_comparison() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0-rc.1", "0.1.0"));
        assert!(is_newer_version("0.1.0", "0.1.0-rc.1"));
    }

    #[test]
    fn parse_tag_from_redirect_headers_extracts_tag_and_rejects_empty_releases() {
        let ok_headers = "HTTP/1.1 302 Found\r\nLocation: https://github.com/mytischi/bimplot/releases/tag/v0.1.3\r\n";
        assert_eq!(
            parse_tag_from_redirect_headers(ok_headers).as_deref(),
            Some("v0.1.3")
        );

        let no_release = "HTTP/1.1 302 Found\r\nlocation: https://github.com/mytischi/bimplot/releases\r\n";
        assert_eq!(parse_tag_from_redirect_headers(no_release), None);

        let rel = release_info_from_tag("mytischi/bimplot", "v0.1.3".into());
        assert_eq!(rel.version, "0.1.3");
        assert_eq!(
            rel.zip_url,
            "https://github.com/mytischi/bimplot/releases/download/v0.1.3/bimplot-windows-x64.zip"
        );
    }

    #[test]
    fn offline_zip_self_update_and_bad_checksum_rejection() {
        let base = std::env::temp_dir().join(format!("bimplot_upd_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let install_dir = base.join("installed");
        fs::create_dir_all(&install_dir).unwrap();
        fs::write(install_dir.join("bimplot.exe"), b"old-gui-binary").unwrap();
        fs::write(install_dir.join("bimplot.com"), b"old-cli-binary").unwrap();

        let zip_path = base.join("bimplot-v0.2.0-windows-x64.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("bimplot-v0.2.0-windows-x64/VERSION", opts).unwrap();
            zw.write_all(b"0.2.0\n").unwrap();
            zw.start_file("bimplot-v0.2.0-windows-x64/bimplot.exe", opts).unwrap();
            zw.write_all(b"new-gui-v0.2.0").unwrap();
            zw.start_file("bimplot-v0.2.0-windows-x64/bimplot.com", opts).unwrap();
            zw.write_all(b"new-cli-v0.2.0").unwrap();
            zw.finish().unwrap();
        }
        let good_sha = sha256_file(&zip_path).unwrap();
        fs::write(
            format!("{}.sha256", zip_path.display()),
            format!("{}  bimplot-v0.2.0-windows-x64.zip\n", good_sha),
        )
        .unwrap();

        // 1. Bad SHA-256 must be rejected before touching files
        let bad_args = UpdateArgs {
            from: Some(zip_path.clone()),
            sha256: Some("0".repeat(64)),
            install_dir: Some(install_dir.clone()),
            skip_revit: true,
            ..UpdateArgs::default()
        };
        let err = install_update(&bad_args).unwrap_err();
        assert!(err.contains("CHECKSUM_MISMATCH"));
        assert_eq!(fs::read(install_dir.join("bimplot.exe")).unwrap(), b"old-gui-binary");

        // 2. Valid SHA-256 swaps binaries cleanly and preserves .old backup
        let ok_args = UpdateArgs {
            from: Some(zip_path),
            install_dir: Some(install_dir.clone()),
            skip_revit: true,
            ..UpdateArgs::default()
        };
        let res = install_update(&ok_args).unwrap();
        assert!(res.ok);
        assert!(res.sha256_verified);
        assert_eq!(res.installed_version, "0.2.0");
        assert!(res.restart_required);
        assert_eq!(fs::read(install_dir.join("bimplot.exe")).unwrap(), b"new-gui-v0.2.0");
        assert_eq!(fs::read(install_dir.join("bimplot.com")).unwrap(), b"new-cli-v0.2.0");
        assert_eq!(fs::read(install_dir.join("bimplot.exe.old")).unwrap(), b"old-gui-binary");

        let _ = fs::remove_dir_all(&base);
    }
}
