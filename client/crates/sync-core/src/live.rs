//! Remote WebSocket live feed listener (`/v1/libraries/:id/live`).
//! Automatically reconnects with exponential backoff and notifies the sync worker
//! whenever another device, Web UI or WebDAV advances the library's head.

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

#[derive(Deserialize)]
struct LiveMsg {
    #[serde(rename = "type")]
    kind: String,
    commit: Option<String>,
    seq: Option<u64>,
}

fn ws_url(base_url: &str, library_id: &str) -> Option<String> {
    let base = base_url.trim_end_matches('/');
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return None;
    };
    Some(format!("{ws_base}/v1/libraries/{library_id}/live"))
}

pub async fn run_live_listener(
    base_url: String,
    token: String,
    library_id: String,
    notify_tx: mpsc::UnboundedSender<()>,
    connected: Arc<AtomicBool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    connected.store(false, Ordering::Relaxed);
    let Some(url) = ws_url(&base_url, &library_id) else {
        return;
    };

    let mut backoff = Duration::from_secs(2);
    let mut last_seq: Option<u64> = None;

    while !*stop_rx.borrow() {
        let req_res = url.as_str().into_client_request().and_then(|mut req| {
            let val = format!("Bearer {token}").parse().map_err(|_| {
                tokio_tungstenite::tungstenite::Error::Url(
                    tokio_tungstenite::tungstenite::error::UrlError::NoHostName,
                )
            })?;
            req.headers_mut().insert("Authorization", val);
            Ok(req)
        });

        let Ok(req) = req_res else {
            break;
        };

        let connect = tokio::select! {
            _ = stop_rx.changed() => break,
            res = tokio_tungstenite::connect_async(req) => res,
        };

        if let Ok((ws_stream, _)) = connect {
            connected.store(true, Ordering::Relaxed);
            backoff = Duration::from_secs(2);
            let (mut write, mut read) = ws_stream.split();
            let mut ping_interval = tokio::time::interval(Duration::from_secs(30));
            ping_interval.tick().await; // consume immediate tick

            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        connected.store(false, Ordering::Relaxed);
                        let _ = write.close().await;
                        return;
                    }
                    _ = ping_interval.tick() => {
                        if write.send(Message::Text(r#"{"type":"ping"}"#.into())).await.is_err() {
                            break;
                        }
                    }
                    msg = read.next() => {
                        match msg {
                            Some(Ok(Message::Text(text))) => {
                                if let Ok(parsed) = serde_json::from_str::<LiveMsg>(&text)
                                    && parsed.kind == "head"
                                {
                                    let seq = parsed.seq.unwrap_or(0);
                                    if last_seq.is_some() && last_seq != Some(seq) {
                                        let _ = notify_tx.send(());
                                    } else if last_seq.is_none() && parsed.commit.is_some() {
                                        // First head announcement on connect: wake once to catch up if needed.
                                        let _ = notify_tx.send(());
                                    }
                                    last_seq = Some(seq);
                                }
                            }
                            Some(Ok(Message::Ping(p))) => {
                                let _ = write.send(Message::Pong(p)).await;
                            }
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                            _ => {}
                        }
                    }
                }
            }
            connected.store(false, Ordering::Relaxed);
        }

        tokio::select! {
            _ = stop_rx.changed() => break,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}
