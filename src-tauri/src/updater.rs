//! Auto-update dalam app lewat GitHub Releases.
//! Alur: cek rilis terbaru -> download APK + verifikasi SHA-256 -> buka installer Android.
//!
//! Android tetap meminta konfirmasi user di dialog PackageInstaller (tidak ada install
//! senyap tanpa root/device-owner), dan Android sendiri menolak APK yang tanda tangannya
//! berbeda dari app yang sudah terpasang (jadi update palsu tidak bisa dipasang).

use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(target_os = "android")]
use tauri_plugin_android_installer::{AndroidInstallerExt, InstallRequest};

const REPO: &str = "Thecaracter/krativex";
const APK_ASSET: &str = "app-universal-release.apk";
const SHA_ASSET: &str = "app-universal-release.apk.sha256";
const UPDATE_FILE: &str = "krativex-update.apk";
const MAX_APK_SIZE: u64 = 256 * 1024 * 1024;
static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static UPDATE_CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
pub struct UpdateInfo {
    pub available: bool,
    pub current: String,
    pub latest: String,
    pub notes: String,
    pub size: u64,
    pub url: String,
    pub sha_url: String,
}

#[derive(Clone, Serialize)]
struct Progress {
    done: u64,
    total: u64,
}

/// Pecah versi "v0.3.1-beta" -> [0, 3, 1]. Bagian pre-release diabaikan untuk perbandingan.
fn parse_ver(v: &str) -> Vec<u64> {
    let t = v.trim().trim_start_matches(['v', 'V']);
    let core = t.split(|c| c == '-' || c == '+').next().unwrap_or("");
    core.split('.')
        .map(|s| s.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    let a = parse_ver(latest);
    let b = parse_ver(current);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    false
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

fn expected_checksum(text: &str) -> Result<String, String> {
    let expected = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("format checksum rilis tidak valid".into());
    }
    Ok(expected)
}

/// Update hanya boleh diunduh dari rilis repo Krativex (cegah command dipakai buat URL lain).
fn validate_release_url(u: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(u).map_err(|e| format!("URL update tidak valid: {}", e))?;
    if parsed.scheme() != "https" {
        return Err("URL update harus https".into());
    }
    if parsed.host_str() != Some("github.com") {
        return Err("URL update harus dari github.com".into());
    }
    let prefix = format!("/{}/releases/download/", REPO);
    if !parsed.path().starts_with(&prefix) {
        return Err("URL update bukan rilis Krativex".into());
    }
    Ok(parsed)
}

/// Ambil nama tag dari header Location GitHub (`.../releases/tag/v0.4.0`).
fn tag_from_release_location(loc: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let idx = loc.find(marker)?;
    let rest = &loc[idx + marker.len()..];
    let tag = rest.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

/// Cek rilis terbaru di GitHub. `available = true` kalau versi rilis > versi terpasang.
/// Pakai redirect `github.com/.../releases/latest` (tanpa API rate limit), lalu susun
/// URL asset rilis secara deterministik.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateInfo, String> {
    let current = app.package_info().version.to_string();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let resp = client
        .get(format!("https://github.com/{}/releases/latest", REPO))
        .header("User-Agent", "Krativex-Updater")
        .send()
        .await
        .map_err(|e| {
            eprintln!("[krativex-update] gagal menghubungi GitHub: {}", e);
            format!("gagal menghubungi GitHub: {}", e)
        })?;

    let status = resp.status();
    let location = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !status.is_redirection() {
        eprintln!(
            "[krativex-update] GitHub releases/latest HTTP {} (location: {})",
            status, location
        );
        return Err(format!(
            "GitHub releases/latest HTTP {} — rilis belum tersedia?",
            status
        ));
    }
    let tag = tag_from_release_location(&location)
        .ok_or_else(|| format!("tag rilis tidak terbaca dari redirect: {}", location))?;
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    if latest.is_empty() {
        return Err("rilis terbaru tidak punya tag versi".into());
    }

    let base = format!("https://github.com/{}/releases/download/{}", REPO, tag);
    let url = format!("{}/{}", base, APK_ASSET);
    let sha_url = format!("{}/{}", base, SHA_ASSET);

    let available = is_newer(&latest, &current);
    let size = if available {
        match reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
        {
            Ok(asset_client) => asset_client
                .head(&url)
                .header("User-Agent", "Krativex-Updater")
                .send()
                .await
                .ok()
                .and_then(|response| response.content_length())
                .unwrap_or(0),
            Err(_) => 0,
        }
    } else {
        0
    };
    eprintln!(
        "[krativex-update] check current={} latest={} available={} size={}",
        current, latest, available, size
    );

    Ok(UpdateInfo {
        available,
        current,
        latest,
        notes: String::new(),
        size,
        url,
        sha_url,
    })
}

/// Download APK update ke cache app + verifikasi SHA-256 terhadap asset checksum rilis.
/// Mengirim event `update-progress` { done, total } ke UI.
#[tauri::command]
pub async fn update_download(
    app: AppHandle,
    url: String,
    sha_url: String,
) -> Result<String, String> {
    if UPDATE_IN_PROGRESS.swap(true, Ordering::AcqRel) {
        return Err("Download update sedang berjalan.".into());
    }
    UPDATE_CANCELLED.store(false, Ordering::Release);
    let result = tokio::select! {
        result = update_download_inner(app.clone(), url, sha_url) => result,
        _ = wait_for_update_cancel() => Err("Download update dibatalkan.".into()),
    };
    if result.is_err() {
        if let Ok(dir) = app.path().app_cache_dir() {
            let _ = tokio::fs::remove_file(dir.join(format!("{}.part", UPDATE_FILE))).await;
            let _ = tokio::fs::remove_file(dir.join(UPDATE_FILE)).await;
        }
    }
    UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    result
}

async fn update_download_inner(
    app: AppHandle,
    url: String,
    sha_url: String,
) -> Result<String, String> {
    eprintln!("[krativex-update] mulai download APK update");
    let apk_url = validate_release_url(&url)?;
    let sha_target = validate_release_url(&sha_url)?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let ua = "Krativex-Updater";

    // 1) Ambil checksum yang diharapkan dulu.
    let sha_text = client
        .get(sha_target)
        .header("User-Agent", ua)
        .send()
        .await
        .map_err(|e| format!("gagal ambil checksum update: {}", e))?
        .text()
        .await
        .map_err(|e| format!("gagal baca checksum update: {}", e))?;
    let expected = expected_checksum(&sha_text)?;

    // 2) Stream APK ke file .part di app cache dir.
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let part: PathBuf = dir.join(format!("{}.part", UPDATE_FILE));
    let final_path: PathBuf = dir.join(UPDATE_FILE);
    // There is only one updater-owned APK. Remove stale artifacts before starting a
    // new transfer; application data and user downloads are outside this directory.
    let _ = tokio::fs::remove_file(&part).await;
    let _ = tokio::fs::remove_file(&final_path).await;

    let resp = client
        .get(apk_url)
        .header("User-Agent", ua)
        .send()
        .await
        .map_err(|e| format!("gagal mulai download update: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("download APK gagal: HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    if total > MAX_APK_SIZE {
        return Err(format!("Ukuran APK update melebihi batas aman {} MB.", MAX_APK_SIZE / 1024 / 1024));
    }

    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut done: u64 = 0;
    let mut last_emit: u64 = 0;
    if let Err(e) = app.emit(
        "update-progress",
        Progress {
            done: 0,
            total,
        },
    ) {
        eprintln!("gagal kirim event progress: {}", e);
    }

    loop {
        let next = tokio::select! {
            chunk = stream.next() => chunk,
            _ = wait_for_update_cancel() => {
                drop(file);
                let _ = tokio::fs::remove_file(&part).await;
                return Err("Download update dibatalkan.".into());
            }
        };
        let Some(chunk) = next else { break; };
        if UPDATE_CANCELLED.load(Ordering::Acquire) {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            return Err("Download update dibatalkan.".into());
        }
        let bytes = chunk.map_err(|e| format!("download update terputus: {}", e))?;
        file.write_all(&bytes)
            .await
            .map_err(|e| e.to_string())?;
        done += bytes.len() as u64;
        if done > MAX_APK_SIZE {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("Ukuran APK update melebihi batas aman {} MB.", MAX_APK_SIZE / 1024 / 1024));
        }
        if done - last_emit >= 256 * 1024 {
            last_emit = done;
            if let Err(e) = app.emit("update-progress", Progress { done, total }) {
                eprintln!("gagal kirim event progress: {}", e);
            }
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    if UPDATE_CANCELLED.load(Ordering::Acquire) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("Download update dibatalkan.".into());
    }
    if let Err(e) = app.emit("update-progress", Progress { done, total }) {
        eprintln!("gagal kirim event progress: {}", e);
    }

    // 3) Verifikasi SHA-256 sebelum file boleh dipakai.
    let mut hasher = Sha256::new();
    let mut verify_file = tokio::fs::File::open(&part).await.map_err(|e| e.to_string())?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = verify_file.read(&mut buffer).await.map_err(|e| e.to_string())?;
        if count == 0 { break; }
        hasher.update(&buffer[..count]);
    }
    drop(verify_file);
    let got = hex(&hasher.finalize());
    if UPDATE_CANCELLED.load(Ordering::Acquire) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("Download update dibatalkan.".into());
    }
    if got != expected {
        let _ = tokio::fs::remove_file(&part).await;
        eprintln!("[krativex-update] checksum tidak cocok: dapat {} harus {}", got, expected);
        return Err(format!(
            "checksum APK tidak cocok (dapat {}..., harus {}...)",
            &got[..12],
            &expected[..12]
        ));
    }
    eprintln!("[krativex-update] checksum cocok: {}", got);

    tokio::fs::rename(&part, &final_path)
        .await
        .map_err(|e| e.to_string())?;
    Ok(final_path.to_string_lossy().to_string())
}

async fn wait_for_update_cancel() {
    while !UPDATE_CANCELLED.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Batalkan download aktif. Penghapusan file parsial dilakukan oleh command download
/// sebelum ia mengembalikan error, supaya tidak ada file APK setengah jadi tertinggal.
#[tauri::command]
pub fn update_cancel() -> Result<(), String> {
    if !UPDATE_IN_PROGRESS.load(Ordering::Acquire) {
        return Err("Tidak ada download update yang sedang berjalan.".into());
    }
    UPDATE_CANCELLED.store(true, Ordering::Release);
    Ok(())
}

/// Hapus hanya file updater yang dikelola aplikasi. Dipanggil saat startup berikutnya,
/// setelah pengguna kembali dari installer (baik selesai maupun dibatalkan).
#[tauri::command]
pub async fn update_cleanup(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    for name in [UPDATE_FILE, "krativex-update.apk.part"] {
        match tokio::fs::remove_file(dir.join(name)).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("gagal membersihkan file update sementara: {error}")),
        }
    }
    Ok(())
}

/// Buka installer Android untuk APK yang sudah diunduh & diverifikasi.
/// Kalau izin "install unknown apps" belum aktif, buka layar Settings-nya dulu,
/// lalu cek lagi setelah user kembali.
#[tauri::command]
pub async fn update_install(app: AppHandle, path: String) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
        let expected = dir.join(UPDATE_FILE);
        if PathBuf::from(&path) != expected {
            return Err("path APK update tidak sah".into());
        }
        eprintln!("[krativex-update] membuka installer Android");
        tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
            let installer = app.android_installer();
            if !installer.can_install().map_err(|e| e.to_string())? {
                // Buka Settings "Install unknown apps"; return saat user kembali.
                installer
                    .request_install_permission()
                    .map_err(|e| e.to_string())?;
                if !installer.can_install().map_err(|e| e.to_string())? {
                    return Err(
                        "Izin 'Install unknown apps' belum aktif. Aktifkan untuk Krativex, lalu tekan Update lagi."
                            .into(),
                    );
                }
            }
            installer
                .install(InstallRequest { path })
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, path);
        Err("update APK hanya didukung di Android".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("v0.3.0-beta", "0.3.0"));
    }

    #[test]
    fn up_to_date_versions() {
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.0.1", "0.2.0"));
        assert!(!is_newer("", "0.2.0"));
    }

    #[test]
    fn release_tag_from_location() {
        assert_eq!(
            tag_from_release_location(
                "https://github.com/Thecaracter/krativex/releases/tag/v0.4.0"
            ),
            Some("v0.4.0".to_string())
        );
        assert_eq!(
            tag_from_release_location(
                "https://github.com/Thecaracter/krativex/releases/tag/v0.4.0?foo=1"
            ),
            Some("v0.4.0".to_string())
        );
        assert_eq!(tag_from_release_location("https://github.com/x/y"), None);
        assert_eq!(
            tag_from_release_location("https://github.com/x/y/releases/tag/"),
            None
        );
    }

    #[test]
    fn url_only_own_release() {
        assert!(validate_release_url(
            "https://github.com/Thecaracter/krativex/releases/download/v0.3.0/app-universal-release.apk"
        )
        .is_ok());
        assert!(validate_release_url(
            "https://evil.example/Thecaracter/krativex/releases/download/v0.3.0/app-universal-release.apk"
        )
        .is_err());
        assert!(validate_release_url(
            "http://github.com/Thecaracter/krativex/releases/download/v0.3.0/app-universal-release.apk"
        )
        .is_err());
        assert!(validate_release_url(
            "https://github.com/someoneelse/repo/releases/download/v1/app.apk"
        )
        .is_err());
    }

    #[test]
    fn checksum_sidecar_parsing_is_strict() {
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(expected_checksum(&format!("{hash}  app.apk\n")).unwrap(), hash);
        assert!(expected_checksum("not-a-checksum app.apk").is_err());
        assert!(expected_checksum(&"a".repeat(63)).is_err());
        assert!(expected_checksum(&"g".repeat(64)).is_err());
    }
}
