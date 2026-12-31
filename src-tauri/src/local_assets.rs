//! Secure loopback & `cid:` inline asset proxy (`mailgrid-asset://`).
//! Allows emails sent from local development apps (e.g. Laravel `http://localhost:8000/asset/image.jpg`,
//! `127.0.0.1:*`, `[::1]:*`, loopback-resolved `*.test` / `*.localhost`, and MIME `cid:` images)
//! to render inside the sandboxed HTML preview while blocking all external internet hosts.

use mailgrid_core::MailStore;
use std::net::ToSocketAddrs;
use std::sync::Arc;
use url::Url;

const MAX_ASSET_BYTES: usize = 10 * 1024 * 1024;

fn is_allowed_local_host(host: &str, port: u16) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]")
        || lower.ends_with(".localhost")
    {
        return true;
    }
    // Support local dev domains like Laravel Herd/Valet `*.test` or `*.local` ONLY if DNS resolves strictly to loopback!
    if lower.ends_with(".test") || lower.ends_with(".local") {
        if let Ok(addrs) = (lower.as_str(), port).to_socket_addrs() {
            let mut found = false;
            for addr in addrs {
                found = true;
                if !addr.ip().is_loopback() {
                    return false;
                }
            }
            return found;
        }
    }
    false
}

/// Normalize accidental double-colon port typo like `http://localhost::8000/img.jpg` -> `http://localhost:8000/img.jpg`.
fn normalize_local_url(raw: &str) -> String {
    raw.replace("localhost::", "localhost:")
        .replace("127.0.0.1::", "127.0.0.1:")
}

pub fn resolve_asset_request(
    store: &Arc<MailStore>,
    uri_str: &str,
) -> Result<(String, Vec<u8>), (u16, String)> {
    let parsed = Url::parse(uri_str).map_err(|_| (400, "invalid asset URI".into()))?;
    let path = parsed.path().trim_start_matches('/');

    // 1. Inline MIME `cid:` part: mailgrid-asset://localhost/cid?account=...&folder=...&uid=...&cid=...
    if path == "cid" {
        let mut account = String::new();
        let mut folder = "INBOX".to_string();
        let mut uid = 0u32;
        let mut cid = String::new();
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "account" => account = v.into_owned(),
                "folder" => folder = v.into_owned(),
                "uid" => uid = v.parse().unwrap_or(0),
                "cid" => cid = v.into_owned(),
                _ => {}
            }
        }
        return store
            .get_cid_asset(&account, &folder, uid, &cid)
            .map_err(|e| (404, e));
    }

    // 2. Local machine HTTP/HTTPS image: mailgrid-asset://localhost/local?url=http%3A%2F%2Flocalhost%3A8000%2Fasset%2Fimage.jpg
    if path == "local" {
        let raw_target = parsed
            .query_pairs()
            .find(|(k, _)| k == "url")
            .map(|(_, v)| v.into_owned())
            .ok_or_else(|| (400, "missing url parameter".into()))?;
        let normalized = normalize_local_url(&raw_target);
        let target = Url::parse(&normalized).map_err(|_| (400, "invalid target URL".into()))?;
        if !matches!(target.scheme(), "http" | "https") {
            return Err((403, "only http/https local assets allowed".into()));
        }
        let host = target.host_str().ok_or_else(|| (400, "missing host".into()))?;
        let port = target.port_or_known_default().unwrap_or(80);
        if !is_allowed_local_host(host, port) {
            return Err((403, "external network assets are blocked".into()));
        }

        // Perform a synchronous-friendly blocking fetch inside the protocol handler thread using reqwest via Tokio handle
        let target_str = target.to_string();
        let fetched = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let client = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(3))
                    .redirect(reqwest::redirect::Policy::none())
                    .danger_accept_invalid_certs(true) // Local self-signed dev certs (Valet/Herd) on loopback only
                    .build()
                    .map_err(|e| (500, e.to_string()))?;

                let resp = client
                    .get(&target_str)
                    .send()
                    .await
                    .map_err(|_| (502, "local dev server unreachable".to_string()))?;
                if !resp.status().is_success() {
                    return Err((resp.status().as_u16(), "local asset not found".to_string()));
                }
                let content_type = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("application/octet-stream")
                    .split(';')
                    .next()
                    .unwrap_or("application/octet-stream")
                    .trim()
                    .to_ascii_lowercase();
                if !content_type.starts_with("image/") {
                    return Err((415, "only image assets may be proxied".to_string()));
                }
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|_| (502, "failed reading local asset".to_string()))?;
                if bytes.len() > MAX_ASSET_BYTES {
                    return Err((413, "local asset exceeds 10 MB limit".to_string()));
                }
                Ok((content_type, bytes.to_vec()))
            })
        })?;

        return Ok(fetched);
    }

    Err((404, "unknown asset route".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_local_asset_policy_normalization_and_cid() {
        assert_eq!(
            normalize_local_url("http://localhost::8000/asset/image.jpg"),
            "http://localhost:8000/asset/image.jpg"
        );
        assert!(is_allowed_local_host("localhost", 8000));
        assert!(is_allowed_local_host("127.0.0.1", 8000));
        assert!(is_allowed_local_host("::1", 8000));
        assert!(is_allowed_local_host("laravel.localhost", 8000));
        assert!(!is_allowed_local_host("tracker.example.com", 443));
        assert!(!is_allowed_local_host("169.254.169.254", 80));
        assert!(!is_allowed_local_host("10.0.0.1", 80));

        let dir = TempDir::new().unwrap();
        let store = MailStore::open(dir.path()).unwrap();
        store.create_account("dev@mailgrid.test", "secret").unwrap();

        // External tracker URL must be rejected with 403
        let blocked = resolve_asset_request(
            &store,
            "mailgrid-asset://localhost/local?url=https%3A%2F%2Ftracker.example.com%2Fpixel.png",
        );
        assert_eq!(blocked.unwrap_err().0, 403);

        // Inline MIME cid: part must resolve cleanly
        let raw = concat!(
            "From: app@localhost\r\n",
            "To: dev@mailgrid.test\r\n",
            "Subject: Inline CID\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/related; boundary=\"rel\"\r\n\r\n",
            "--rel\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<img src=\"cid:logo@mailgrid\">\r\n",
            "--rel\r\n",
            "Content-Type: image/png\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "Content-ID: <logo@mailgrid>\r\n\r\n",
            "iVBORw0KGgo=\r\n",
            "--rel--\r\n"
        );
        store
            .deliver(raw.as_bytes(), &["dev@mailgrid.test".into()], None)
            .unwrap();
        let msgs = store.list_messages("dev@mailgrid.test", "INBOX", "", 10).unwrap();
        let uri = format!(
            "mailgrid-asset://localhost/cid?account=dev%40mailgrid.test&folder=INBOX&uid={}&cid=logo%40mailgrid",
            msgs[0].uid
        );
        let (mime, bytes) = resolve_asset_request(&store, &uri).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(&bytes[..4], b"\x89PNG");
    }
}
