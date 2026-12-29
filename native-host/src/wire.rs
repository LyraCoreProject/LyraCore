use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use wow_srp::vanilla_header::{DecrypterHalf, EncrypterHalf};

use super::feed::{Delivery, Packet};
use super::update_object;

const HEADER_BYTES: usize = 4;

pub(super) async fn read_logon(reader: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let opcode = reader.read_u8().await?;
    let mut frame = vec![opcode];
    match opcode {
        0 | 2 => {
            append(reader, &mut frame, 3).await?;
            let size = u16::from_le_bytes(frame[2..4].try_into()?);
            append(reader, &mut frame, usize::from(size)).await?;
        }
        1 => {
            append(reader, &mut frame, 73).await?;
            let telemetry_bytes = usize::from(frame[73]) * 30;
            append(reader, &mut frame, telemetry_bytes + 1).await?;
            match frame.last() {
                Some(0) => {}
                Some(1) => append(reader, &mut frame, 36).await?,
                _ => anyhow::bail!("unknown logon proof security flag"),
            }
        }
        0x10 => append(reader, &mut frame, 4).await?,
        _ => anyhow::bail!("unknown logon frame opcode"),
    }
    Ok(frame)
}

async fn append(
    reader: &mut (impl AsyncRead + Unpin),
    frame: &mut Vec<u8>,
    count: usize,
) -> Result<()> {
    ensure!(frame.len() + count <= 8192, "logon frame exceeds its bound");
    let start = frame.len();
    frame.resize(start + count, 0);
    reader.read_exact(&mut frame[start..]).await?;
    Ok(())
}

pub(super) async fn write_logon(
    writer: &mut (impl AsyncWrite + Unpin),
    delivery: Delivery,
) -> Result<bool> {
    ensure!(
        delivery.cipher.is_none(),
        "world cipher on logon connection"
    );
    let mut authenticated = false;
    for packet in &delivery.packets {
        ensure!(packet.opcode.is_none(), "world packet on logon connection");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_micros();
        if let Ok(not_before) = u128::try_from(packet.not_before_micros) {
            if not_before > now {
                tokio::time::sleep(Duration::from_micros(u64::try_from(not_before - now)?)).await;
            }
        }
        tokio::time::timeout(Duration::from_secs(2), writer.write_all(&packet.body)).await??;
        ensure!(!packet.close_after, "Module closed the native connection");
        authenticated |= packet.authentication_complete;
    }
    Ok(authenticated)
}

pub(super) async fn read_client(
    reader: &mut (impl AsyncRead + Unpin),
    cipher: Option<&mut DecrypterHalf>,
) -> Result<(u32, Vec<u8>)> {
    let mut header = [0; 6];
    header[0] = reader.read_u8().await?;
    tokio::time::timeout(Duration::from_secs(90), async {
        reader.read_exact(&mut header[1..]).await?;
        let (size, opcode) = match cipher {
            Some(cipher) => {
                let header = cipher.decrypt_client_header(header);
                (header.size, header.opcode)
            }
            None => (
                u16::from_be_bytes(header[..2].try_into()?),
                u32::from_le_bytes(header[2..].try_into()?),
            ),
        };
        ensure!(size >= 4, "invalid world request size");
        let mut body = vec![0; usize::from(size) - 4];
        reader.read_exact(&mut body).await?;
        Ok((opcode, body))
    })
    .await?
}

pub(super) async fn write_plain(
    writer: &mut (impl AsyncWrite + Unpin),
    delivery: Delivery,
) -> Result<()> {
    ensure!(
        delivery.cipher.is_none(),
        "unexpected cipher before authentication"
    );
    write_packets(writer, Vec::new(), None, delivery.packets).await
}

/// One player's world socket and the cipher of its packet headers.
pub(super) struct Line {
    pub socket: OwnedWriteHalf,
    pub cipher: EncrypterHalf,
}

impl Line {
    /// Returns the relays as the client reads them. The next bytes that it gets must be these.
    pub(super) fn encode(&mut self, relays: &[&Arc<Packet>]) -> Vec<u8> {
        let bodies: usize = relays.iter().map(|relay| relay.body.len()).sum();
        let mut bytes = Vec::with_capacity(bodies + relays.len() * HEADER_BYTES);
        for relay in relays {
            // `motion` lets only the few bytes of one movement through.
            let size = relay.body.len() as u16 + 2;
            let opcode = relay.opcode.unwrap_or_default();
            bytes.extend_from_slice(&header(Some(&mut self.cipher), size, opcode));
            bytes.extend_from_slice(&relay.body);
        }
        bytes
    }

    /// Sends what the socket takes at once and returns the rest.
    pub(super) fn try_send(
        &mut self,
        mut bytes: Vec<u8>,
        packets: Vec<Arc<Packet>>,
    ) -> Result<Vec<u8>> {
        let close = frame_packets(&mut bytes, Some(&mut self.cipher), packets)?;
        ensure!(!close, "Module closed the native connection");
        if !bytes.is_empty() {
            // The connection's own task meets the same error and ends the connection.
            let sent = self.socket.try_write(&bytes).unwrap_or(0);
            bytes.drain(..sent);
        }
        Ok(bytes)
    }

    /// Sends the encoded bytes, then the packets.
    pub(super) async fn send(&mut self, bytes: Vec<u8>, packets: Vec<Arc<Packet>>) -> Result<()> {
        write_packets(&mut self.socket, bytes, Some(&mut self.cipher), packets).await
    }
}

pub(super) async fn write_packets(
    writer: &mut (impl AsyncWrite + Unpin),
    mut bytes: Vec<u8>,
    cipher: Option<&mut EncrypterHalf>,
    packets: Vec<Arc<Packet>>,
) -> Result<()> {
    let close = frame_packets(&mut bytes, cipher, packets)?;
    // The deadline bounds each chunk's progress, so a joined Delivery gets no shorter allowance.
    for chunk in bytes.chunks(64 * 1024) {
        tokio::time::timeout(Duration::from_secs(2), writer.write_all(chunk)).await??;
    }
    ensure!(!close, "Module closed the native connection");
    Ok(())
}

fn header(cipher: Option<&mut EncrypterHalf>, size: u16, opcode: u16) -> [u8; HEADER_BYTES] {
    if let Some(cipher) = cipher {
        return cipher.encrypt_server_header(size, opcode);
    }
    let ([a, b], [c, d]) = (size.to_be_bytes(), opcode.to_le_bytes());
    [a, b, c, d]
}

/// Appends the packets to `bytes` and returns whether the connection closes after them.
fn frame_packets(
    bytes: &mut Vec<u8>,
    mut cipher: Option<&mut EncrypterHalf>,
    packets: Vec<Arc<Packet>>,
) -> Result<bool> {
    let mut close = false;
    let mut sent = Vec::with_capacity(packets.len());
    // A Delivery can join several transactions; output after a close is not sent.
    for packet in &packets {
        if close {
            break;
        }
        close = packet.close_after;
        let Some(opcode) = packet.opcode else {
            ensure!(
                packet.body.is_empty(),
                "native control record has packet bytes"
            );
            continue;
        };
        sent.push((opcode, &packet.body[..]));
    }
    for (opcode, body) in update_object::compress(&sent) {
        let size = u16::try_from(body.len() + 2).context("oversized world response")?;
        bytes.extend_from_slice(&header(cipher.as_deref_mut(), size, opcode));
        bytes.extend_from_slice(&body);
    }
    Ok(close)
}
