//! Sending a message with files, counting the bytes as they go so the app
//! can show a progress bar like Discord's.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt as _;
use http_body_util::{BodyExt as _, StreamBody, combinators::BoxBody};
use hyper::body::Frame;
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;

use crate::session::{ApiError, Upload};

/// How much of each message's files is sent, by nonce: bytes sent, of all.
static PROGRESS: LazyLock<Mutex<HashMap<u64, (u64, u64)>>> = LazyLock::new(Default::default);

/// Pieces the files are sent in, so progress moves smoothly.
const PIECE: usize = 64 * 1024;
/// Times to wait out "too many requests" before giving up.
const TRIES: usize = 3;
const API: &str = "https://discord.com/api/v10";

type Body = BoxBody<Bytes, std::convert::Infallible>;
type Https = hyper_rustls::HttpsConnector<HttpConnector>;

static CLIENT: LazyLock<Result<Client<Https, Body>, String>> = LazyLock::new(|| {
    use hyper_rustls::ConfigBuilderExt as _;
    // The same ring provider the rest of the app installs.
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .try_with_platform_verifier().map_err(|error| error.to_string())?.with_no_client_auth();
    let connector = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls).https_only().enable_http1().enable_http2().build();
    Ok(Client::builder(TokioExecutor::new()).build(connector))
});

/// How far the files of the message with this nonce are: bytes sent and
/// all bytes. None when nothing is being sent for it.
pub fn progress(nonce: u64) -> Option<(u64, u64)> {
    PROGRESS.lock().unwrap().get(&nonce).copied()
}

/// Marks `sent` of `total` bytes of a message's files as sent. Ways of
/// sending other than Discord's, like the mock, call this too.
pub fn set_progress(nonce: u64, sent: u64, total: u64) {
    PROGRESS.lock().unwrap().insert(nonce, (sent.min(total), total));
}

/// Forgets a message's progress once it's sent or failed.
pub fn clear_progress(nonce: u64) {
    PROGRESS.lock().unwrap().remove(&nonce);
}

/// The multipart body: the message as JSON, then each file.
pub fn form(payload: &str, uploads: &[Upload], boundary: &str) -> Vec<Bytes> {
    let mut parts = Vec::new();
    parts.push(Bytes::from(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n"
    )));
    for (ix, upload) in uploads.iter().enumerate() {
        let name = upload.sent_name().replace(['"', '\r', '\n'], "_");
        parts.push(Bytes::from(format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files[{ix}]\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )));
        let bytes = Bytes::from_owner(upload.bytes.clone());
        let mut at = 0;
        while at < bytes.len() {
            let end = (at + PIECE).min(bytes.len());
            parts.push(bytes.slice(at..end));
            at = end;
        }
        parts.push(Bytes::from_static(b"\r\n"));
    }
    parts.push(Bytes::from(format!("--{boundary}--\r\n")));
    parts
}

/// Posts a message with files to Discord, keeping [`progress`] up to date.
/// Gives back the answer's body.
pub(crate) async fn post(token: &str, channel: u64, nonce: u64, payload: String, uploads: &[Upload]) -> Result<Vec<u8>, ApiError> {
    let result = send(token, channel, nonce, &payload, uploads).await;
    clear_progress(nonce);
    result
}

async fn send(token: &str, channel: u64, nonce: u64, payload: &str, uploads: &[Upload]) -> Result<Vec<u8>, ApiError> {
    let client = CLIENT.as_ref().map_err(|error| ApiError::Network(error.clone()))?;
    let boundary = format!("botcord{nonce:x}{:x}", payload.len());
    for _ in 0..TRIES {
        let parts = form(payload, uploads, &boundary);
        let total: u64 = parts.iter().map(|part| part.len() as u64).sum();
        set_progress(nonce, 0, total);
        let mut sent = 0u64;
        let stream = futures_util::stream::iter(parts).map(move |part| {
            sent += part.len() as u64;
            set_progress(nonce, sent, total);
            Ok(Frame::data(part))
        });
        let request = hyper::Request::post(format!("{API}/channels/{channel}/messages"))
            .header(hyper::header::AUTHORIZATION, token)
            .header(hyper::header::USER_AGENT, concat!("DiscordBot (https://github.com/Zynvie/BotCord, ", env!("CARGO_PKG_VERSION"), ")"))
            .header(hyper::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .header(hyper::header::CONTENT_LENGTH, total)
            .body(BoxBody::new(StreamBody::new(stream)))
            .map_err(|error| ApiError::Network(error.to_string()))?;
        let response = client.request(request).await.map_err(|error| ApiError::Network(crate::session::error_chain(&error)))?;
        let status = response.status().as_u16();
        let body = response.into_body().collect().await.map_err(|error| ApiError::Network(error.to_string()))?.to_bytes().to_vec();
        match status {
            200..=299 => return Ok(body),
            429 => {
                let wait = serde_json::from_slice::<serde_json::Value>(&body).ok().and_then(|value| value["retry_after"].as_f64()).unwrap_or(1.0);
                tokio::time::sleep(Duration::from_secs_f64(wait.clamp(0.1, 30.0))).await;
            }
            _ => return Err(answer_error(status, &body)),
        }
    }
    Err(ApiError::Rejected("Discord is getting too many requests. Try again in a moment.".into()))
}

/// What a refused upload means.
pub fn answer_error(status: u16, body: &[u8]) -> ApiError {
    if status == 403 {
        return ApiError::Forbidden;
    }
    if status == 413 {
        return ApiError::Rejected("The files are too big to send here.".into());
    }
    let message = serde_json::from_slice::<serde_json::Value>(body).ok().and_then(|value| value["message"].as_str().map(str::to_owned));
    ApiError::Rejected(message.unwrap_or_else(|| format!("Discord answered {status}.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_form() {
        use std::sync::Arc;
        let upload = Upload { name: "a\"b.txt".into(), bytes: Arc::from(&vec![7u8; PIECE + 10][..]), spoiler: true };
        let parts = form("{\"content\":\"hi\"}", &[upload], "XX");
        let all: Vec<u8> = parts.iter().flat_map(|part| part.to_vec()).collect();
        let text = String::from_utf8_lossy(&all);
        assert!(text.starts_with("--XX\r\nContent-Disposition: form-data; name=\"payload_json\""));
        assert!(text.contains("name=\"files[0]\"; filename=\"SPOILER_a_b.txt\""));
        assert!(text.ends_with("\r\n--XX--\r\n"));
        // The file is split in pieces.
        assert_eq!(parts.iter().filter(|part| part.len() == PIECE).count(), 1);
    }

    #[test]
    fn keeps_progress() {
        set_progress(5, 30, 10);
        assert_eq!(progress(5), Some((10, 10)));
        clear_progress(5);
        assert_eq!(progress(5), None);
    }
}
