use std::io::{Read, Write};
use std::net::TcpStream;

pub struct Response {
    pub status: u16,
    pub body: String,
}

impl Response {
    /// The body of a response below status 400; `Err` holds the node's error text.
    pub fn accepted(self) -> Result<String, String> {
        if self.status < 400 {
            Ok(self.body)
        } else if self.body.is_empty() {
            Err(format!("HTTP status {}", self.status))
        } else {
            Err(self.body)
        }
    }
}

/// Sends one request to `address` (`host:port`) on its own connection; `Err` when no response came.
pub fn request(
    address: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: &[u8],
) -> Result<Response, String> {
    let mut stream = TcpStream::connect(address)
        .map_err(|error| format!("the node at {address} refused a connection: {error}"))?;
    let mut message = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(token) = token {
        message.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(content_type) = content_type {
        message.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    message.push_str("\r\n");
    let mut message = message.into_bytes();
    message.extend_from_slice(body);

    // A node that refuses early answers and closes before it has read the whole request.
    let written = stream.write_all(&message);
    let mut reply = Vec::new();
    let read = stream.read_to_end(&mut reply);
    parse(&reply).ok_or_else(|| {
        let error = written.and(read.map(drop)).err();
        error.map_or_else(
            || "malformed HTTP response".to_owned(),
            |error| error.to_string(),
        )
    })
}

fn parse(reply: &[u8]) -> Option<Response> {
    let head_end = reply.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&reply[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("transfer-encoding")
                && value.trim().eq_ignore_ascii_case("chunked")
        })
    });
    let payload = &reply[head_end + 4..];
    let body = if chunked {
        dechunk(payload)?
    } else {
        payload.to_vec()
    };
    Some(Response {
        status,
        body: String::from_utf8(body).ok()?,
    })
}

fn dechunk(mut payload: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line_end = payload.windows(2).position(|window| window == b"\r\n")?;
        let size_text = std::str::from_utf8(&payload[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        payload = &payload[line_end + 2..];
        if size == 0 {
            return Some(body);
        }
        body.extend_from_slice(payload.get(..size)?);
        payload = payload.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sized_response_keeps_its_status_and_body() {
        let response =
            parse(b"HTTP/1.1 530 <none>\r\ncontent-length: 5\r\n\r\nno go").expect("a response");
        assert_eq!(response.status, 530);
        assert_eq!(response.body, "no go");
    }

    #[test]
    fn a_chunked_response_joins_its_chunks() {
        let response = parse(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n[1,2\r\n3;x=1\r\n,3]\r\n0\r\n\r\n",
        )
        .expect("a response");
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "[1,2,3]");
    }

    #[test]
    fn a_response_cut_inside_a_chunk_is_refused() {
        assert!(parse(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n9\r\n[1,2").is_none());
    }
}
