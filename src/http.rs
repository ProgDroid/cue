//! The one place that builds HTTP clients, so every outside request has a time limit.
//!
//! A request without one can stall for ever, and a stalled sync blocks every later one
//! until a restart. `clippy.toml` bans the `reqwest` constructors everywhere else.

use std::time::Duration;

/// A connection that takes longer than this will not be made.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whole-request limit for the nightly sync. Generous: a page is 2-4 MB and nobody waits.
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(120);

/// Whole-request limit for the AI services, which a person waits on in Ask.
pub const AI_TIMEOUT: Duration = Duration::from_secs(60);

/// A client builder whose requests, body included, fail after `timeout`.
#[allow(clippy::disallowed_methods)] // the one allowed use, see the module docs
pub fn builder(timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
}

/// A client whose requests, body included, fail after `timeout`.
///
/// # Panics
/// Panics if the TLS backend cannot start, as `reqwest::Client::new` does.
#[must_use]
pub fn client(timeout: Duration) -> reqwest::Client {
    builder(timeout).build().expect("build reqwest client")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    const LIMIT: Duration = Duration::from_millis(300);
    /// How long a test waits for the client to give up before calling it hung.
    const HUNG: Duration = Duration::from_secs(10);

    /// A server that answers one request with `reply`, then holds the connection open.
    fn stalling_server(reply: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0; 1024];
            let _ = socket.read(&mut buf);
            let _ = socket.write_all(reply);
            // Returns once the client hangs up.
            let _ = socket.read(&mut buf);
        });
        url
    }

    async fn get(url: String) -> reqwest::Result<String> {
        let client = builder(LIMIT).no_proxy().build().unwrap();
        let request = async { client.get(url).send().await?.text().await };
        tokio::time::timeout(HUNG, request)
            .await
            .expect("the client gives up on its own")
    }

    #[tokio::test]
    async fn a_server_that_never_answers_times_out() {
        let err = get(stalling_server(b"")).await.unwrap_err();
        assert!(err.is_timeout(), "{err:?}");
    }

    #[tokio::test]
    async fn a_body_that_stops_half_way_times_out() {
        let half = b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nhalf";
        let err = get(stalling_server(half)).await.unwrap_err();
        assert!(err.is_timeout(), "{err:?}");
    }

    #[tokio::test]
    async fn a_server_that_answers_is_read_in_full() {
        let whole = b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nfull";
        assert_eq!(get(stalling_server(whole)).await.unwrap(), "full");
    }
}
