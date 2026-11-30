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

/// Sends one request to `address` (`host:port`) on its own connection; `Err` unless a complete,
/// well-formed UTF-8 response came back.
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
    let closed_cleanly = read.is_ok();
    parse(&reply, closed_cleanly).ok_or_else(|| {
        let error = written.and(read.map(drop)).err();
        error.map_or_else(
            || "incomplete or malformed HTTP response".to_owned(),
            |error| error.to_string(),
        )
    })
}

/// A body without a length or chunking ends at the close, so it is whole only after a clean close.
fn parse(reply: &[u8], closed_cleanly: bool) -> Option<Response> {
    let head_end = reply.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&reply[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let mut chunked = false;
    let mut length = None;
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked |= value.trim().eq_ignore_ascii_case("chunked");
        } else if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse::<usize>().ok()?);
        }
    }
    let payload = &reply[head_end + 4..];
    let body = match (chunked, length) {
        (true, _) => dechunk(payload)?,
        (false, Some(length)) => payload.get(..length)?.to_vec(),
        (false, None) if closed_cleanly => payload.to_vec(),
        (false, None) => return None,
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
        let response = parse(
            b"HTTP/1.1 530 <none>\r\ncontent-length: 5\r\n\r\nno go",
            true,
        )
        .expect("a response");
        assert_eq!(response.status, 530);
        assert_eq!(response.body, "no go");
    }

    #[test]
    fn a_chunked_response_joins_its_chunks() {
        let response = parse(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n[1,2\r\n3;x=1\r\n,3]\r\n0\r\n\r\n",
            true,
        )
        .expect("a response");
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "[1,2,3]");
    }

    #[test]
    fn a_response_cut_inside_a_chunk_is_refused() {
        assert!(parse(
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n9\r\n[1,2",
            true
        )
        .is_none());
    }

    #[test]
    fn a_response_shorter_than_its_content_length_is_refused() {
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n[1,2", true).is_none());
    }

    #[test]
    fn an_unsized_response_cut_by_a_reset_is_refused() {
        let reply = b"HTTP/1.1 200 OK\r\n\r\n[1,2";
        assert!(parse(reply, false).is_none());
        assert_eq!(parse(reply, true).expect("a response").body, "[1,2");
    }
}
