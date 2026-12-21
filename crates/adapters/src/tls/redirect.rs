//! The answer to a plain `http` request on the TLS port: a redirect to `https`.

use std::time::Duration;

use aegis_application::OwnName;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;

/// How long a plain client may take to send its request line or take the answer.
const PLAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest request line read: a longer one is answered with the root path.
const REQUEST_LINE_LIMIT: u64 = 4096;

/// Where a plain `http` request is sent: the node's own full name, never the `Host` it carried,
/// so the redirect cannot lead anywhere else.
#[derive(Debug, Clone)]
pub(super) struct Redirect {
    name: OwnName,
    port: u16,
}

impl Redirect {
    pub(super) const fn new(name: OwnName, port: u16) -> Self {
        Self { name, port }
    }

    /// The `https` address of `path` on this node. A port of 443 is left out.
    fn location(&self, path: &str) -> String {
        let name = self.name.as_str();
        match self.port {
            443 => format!("https://{name}{path}"),
            port => format!("https://{name}:{port}{path}"),
        }
    }

    /// Answer `308` to the request `stream` carries and close it. A client that sends nothing in
    /// time, or no request line, gets the root path.
    pub(super) async fn answer(&self, mut stream: TcpStream) {
        let path = read_path(&mut stream).await;
        let location = self.location(&path);
        let response = format!(
            "HTTP/1.1 308 Permanent Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let sent = timeout(PLAIN_TIMEOUT, stream.write_all(response.as_bytes())).await;
        drop(sent);
        drop(stream.shutdown().await);
    }
}

/// The path of the request line `stream` starts with: visible ASCII beginning with `/`, else `/`.
async fn read_path(stream: &mut TcpStream) -> String {
    let mut reader = BufReader::new(stream.take(REQUEST_LINE_LIMIT));
    let mut line = String::new();
    let read = timeout(PLAIN_TIMEOUT, reader.read_line(&mut line)).await;
    match read {
        Ok(Ok(_)) => path_of(&line),
        Ok(Err(_)) | Err(_) => "/".to_owned(),
    }
}

fn path_of(request_line: &str) -> String {
    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let visible = target.bytes().all(|byte| byte.is_ascii_graphic());
    if target.starts_with('/') && visible {
        target.to_owned()
    } else {
        "/".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redirect(port: u16) -> Redirect {
        let name = OwnName::new("ctl.tail1234.ts.net").unwrap();
        Redirect::new(name, port)
    }

    #[test]
    fn the_path_of_a_request_line_is_kept() {
        assert_eq!(path_of("GET /v1/fleet?x=1 HTTP/1.1\r\n"), "/v1/fleet?x=1");
    }

    #[test]
    fn a_request_target_that_is_not_a_path_becomes_the_root() {
        let targets = ["GET http://evil.example/ HTTP/1.1", "GARBAGE", ""];
        assert!(targets.iter().all(|line| path_of(line) == "/"));
    }

    #[test]
    fn a_double_slash_path_stays_on_the_node() {
        let location = redirect(7480).location(&path_of("GET //evil.example HTTP/1.1"));
        assert_eq!(location, "https://ctl.tail1234.ts.net:7480//evil.example");
    }

    #[test]
    fn the_location_names_the_node_and_its_port() {
        let location = redirect(7480).location("/v1/fleet");
        assert_eq!(location, "https://ctl.tail1234.ts.net:7480/v1/fleet");
    }

    #[test]
    fn port_443_is_left_out_of_the_location() {
        assert_eq!(redirect(443).location("/"), "https://ctl.tail1234.ts.net/");
    }
}
