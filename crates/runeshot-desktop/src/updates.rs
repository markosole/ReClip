use semver::Version;
use serde::Deserialize;

use runeshot_ui::UpdateStatus;

pub(super) const INSTALLED_VERSION: &str = env!("CARGO_PKG_VERSION");
pub(super) const SUPPORTED: bool = cfg!(all(target_os = "windows", target_arch = "x86_64"));
const ORIGIN: &str = "https://reclip.reflect.ba";
const MAX_BYTES: usize = 8 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    installer_path: String,
}

fn release_path(version: &Version) -> String {
    format!("/ReClip_{version}_x64.exe")
}

fn evaluate(body: &[u8], installed: &Version) -> Option<Check> {
    if body.len() > MAX_BYTES {
        return None;
    }
    let manifest: Manifest = serde_json::from_slice(body).ok()?;
    let version = Version::parse(&manifest.version).ok()?;
    let path = manifest.installer_path;
    let expected = release_path(&version);
    if !version.pre.is_empty()
        || !version.build.is_empty()
        || (path != expected && path != format!("/downloads{expected}") && path != "/ReClip.exe")
    {
        return None;
    }
    if version.cmp_precedence(installed).is_gt() {
        Some(Check::Available { version, path })
    } else {
        Some(Check::Current)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Check {
    #[default]
    Idle,
    Checking {
        manual: bool,
    },
    Current,
    Available {
        version: Version,
        path: String,
    },
    Unavailable,
}

#[derive(Debug, Default)]
pub(super) struct UpdateController {
    check: Check,
    dismissed: Option<Version>,
}

impl UpdateController {
    pub(super) fn begin(&mut self, manual: bool) -> bool {
        if let Check::Checking { manual: pending } = &mut self.check {
            // A manual request queued during startup can use the in-flight response.
            *pending |= manual;
            return false;
        }
        self.check = Check::Checking { manual };
        true
    }

    pub(super) fn finish(&mut self, body: Option<&[u8]>) {
        let Check::Checking { manual } = self.check else {
            return;
        };
        let installed = Version::parse(INSTALLED_VERSION).expect("Cargo package version is SemVer");
        self.check = match body.and_then(|body| evaluate(body, &installed)) {
            Some(check) => check,
            None if manual => Check::Unavailable,
            None => Check::Idle,
        };
    }

    pub(super) fn status(&self) -> UpdateStatus {
        match &self.check {
            Check::Idle => UpdateStatus::Idle,
            Check::Checking { .. } => UpdateStatus::Checking,
            Check::Current => UpdateStatus::Current,
            Check::Available { version, .. } => UpdateStatus::Available {
                version: version.to_string(),
                show_banner: self.dismissed.as_ref() != Some(version),
            },
            Check::Unavailable => UpdateStatus::Unavailable,
        }
    }

    pub(super) fn dismiss(&mut self) {
        if let Check::Available { version, .. } = &self.check {
            self.dismissed = Some(version.clone());
        }
    }

    pub(super) fn download_url(&self) -> Option<String> {
        match &self.check {
            Check::Available { path, .. } => Some(format!("{ORIGIN}{path}")),
            _ => None,
        }
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) fn fetch_manifest() -> Option<Vec<u8>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let body = runtime.block_on(async {
        let client = manifest_client().https_only(true).build().ok()?;
        fetch(&client, &format!("{ORIGIN}/version/version.json")).await
    });
    // A canceled DNS lookup may still be running in Tokio's blocking pool.
    runtime.shutdown_background();
    body
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
pub(super) fn fetch_manifest() -> Option<Vec<u8>> {
    None
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn manifest_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
async fn fetch(client: &reqwest::Client, url: &str) -> Option<Vec<u8>> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .send()
        .await
        .ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str, path: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({ "version": version, "installerPath": path }))
            .unwrap()
    }

    #[test]
    fn compares_release_versions_numerically() {
        let latest = Version::new(1, 10, 0);
        let body = manifest("1.10.0", &release_path(&latest));
        assert_eq!(
            evaluate(&body, &Version::new(1, 9, 9)),
            Some(Check::Available {
                version: latest.clone(),
                path: release_path(&latest)
            })
        );
        assert_eq!(evaluate(&body, &latest), Some(Check::Current));
        assert_eq!(
            evaluate(&body, &Version::new(1, 10, 1)),
            Some(Check::Current)
        );
    }

    #[test]
    fn preserves_validated_download_paths() {
        for path in [
            "/ReClip_1.0.1_x64.exe",
            "/downloads/ReClip_1.0.1_x64.exe",
            "/ReClip.exe",
        ] {
            let check = evaluate(&manifest("1.0.1", path), &Version::new(1, 0, 0)).unwrap();
            let updates = UpdateController {
                check,
                dismissed: None,
            };
            assert_eq!(updates.download_url(), Some(format!("{ORIGIN}{path}")));
        }
    }

    #[test]
    fn rejects_invalid_and_untrusted_release_metadata() {
        let installed = Version::new(1, 9, 9);
        for path in [
            "/ReClip_1.9.9_x64.exe",
            "//example.com/ReClip_1.10.0_x64.exe",
            "/ReClip_1.10.0_x64.exe?source=update",
            "/../ReClip_1.10.0_x64.exe",
            "/ReClip_1.10.0_x64-setup.exe",
            "https://example.com/downloads/ReClip_1.10.0_x64.exe",
            "/downloads/../downloads/ReClip_1.10.0_x64.exe",
            "/downloads/ReClip_1.9.9_x64.exe",
            "/downloads/ReClip_1.10.0_arm64.exe",
            "/downloads/ReClip_1.10.0_x64.exe?source=update",
        ] {
            assert_eq!(evaluate(&manifest("1.10.0", path), &installed), None);
        }
        for version in ["1.010.0", "1.10.0-beta.1", "1.10.0+build", "1.10"] {
            let path = format!("/downloads/ReClip_{version}_x64.exe");
            assert_eq!(evaluate(&manifest(version, &path), &installed), None);
        }
        assert_eq!(evaluate(b"not JSON", &installed), None);
        assert_eq!(evaluate(br#"{"version":"1.10.0"}"#, &installed), None);
        let mut body = manifest("1.10.0", "/downloads/ReClip_1.10.0_x64.exe");
        body.resize(MAX_BYTES, b' ');
        assert!(evaluate(&body, &installed).is_some());
        body.push(b' ');
        assert_eq!(evaluate(&body, &installed), None);
    }

    #[test]
    fn coordinates_checks_and_keeps_dismissed_download_available() {
        let mut updates = UpdateController::default();
        assert!(updates.begin(false));
        assert!(!updates.begin(false));
        updates.finish(None);
        assert_eq!(updates.status(), UpdateStatus::Idle);

        assert!(updates.begin(false));
        assert!(!updates.begin(true));
        updates.finish(None);
        assert_eq!(updates.status(), UpdateStatus::Unavailable);

        let mut version = Version::parse(INSTALLED_VERSION).unwrap();
        version = Version::new(version.major, version.minor, version.patch + 1);
        let path = release_path(&version);
        let body = manifest(&version.to_string(), &path);
        assert!(updates.begin(true));
        assert_eq!(updates.status(), UpdateStatus::Checking);
        updates.finish(Some(&body));
        assert!(matches!(
            updates.status(),
            UpdateStatus::Available {
                show_banner: true,
                ..
            }
        ));
        updates.dismiss();
        assert!(updates.begin(true));
        updates.finish(Some(&body));
        assert_eq!(
            updates.status(),
            UpdateStatus::Available {
                version: version.to_string(),
                show_banner: false
            }
        );
        assert_eq!(updates.download_url(), Some(format!("{ORIGIN}{path}")));
    }

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn fetch_rejects_redirects_http_errors_oversized_bodies_and_timeouts() {
        use std::io::{BufRead, BufReader, Write as _};
        use std::net::TcpListener;
        use std::time::Duration;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for (status, body, delay, expected) in [
            (
                "200 OK",
                b"{}".to_vec(),
                Duration::ZERO,
                Some(b"{}".to_vec()),
            ),
            ("302 Found", vec![], Duration::ZERO, None),
            ("503 Service Unavailable", vec![], Duration::ZERO, None),
            ("200 OK", vec![b'x'; MAX_BYTES + 1], Duration::ZERO, None),
            ("200 OK", vec![], Duration::from_secs(2), None),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!(
                "http://{}/version/version.json",
                listener.local_addr().unwrap()
            );
            let redirect_target = TcpListener::bind("127.0.0.1:0").unwrap();
            redirect_target.set_nonblocking(true).unwrap();
            let redirect_url = format!(
                "http://{}/redirected",
                redirect_target.local_addr().unwrap()
            );
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&socket);
                let mut line = String::new();
                while request.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                    line.clear();
                }
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nLocation: {redirect_url}\r\n\r\n"
                );
                std::thread::sleep(delay);
                let _ = socket.write_all(&body);
            });
            let client = manifest_client()
                .no_proxy()
                .timeout(Duration::from_secs(1))
                .build()
                .unwrap();
            assert_eq!(runtime.block_on(fetch(&client, &url)), expected);
            server.join().unwrap();
            assert_eq!(
                redirect_target.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}
