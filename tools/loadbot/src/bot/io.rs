//! The connection's reading and writing: framing, compression and byte counters.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_protocol::codec::Reader;
use soulshale_protocol::compress::Codec;
use soulshale_protocol::frame::{FrameDecoder, FrameEncoder};
use soulshale_protocol::{Packet, State, ids};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use super::{BotResult, Conn};
use crate::Metrics;

/// Bytes read per `read` call.
const READ_CHUNK: usize = 16 * 1024;
/// Bytes read before the frames in them are handled: a bot that fell behind would otherwise
/// pull its whole socket backlog into its buffer and keep that memory.
const MAX_FILL: usize = 4 * READ_CHUNK;
/// Inflated bytes of a chunk packet: its position and heightmaps come first, the sections and
/// light after them are never read.
const CHUNK_PREFIX: usize = 4096;
/// Capacity of the inflate buffer kept after a large packet.
const KEEP_INFLATED: usize = 256 * 1024;

/// Inflates the compressed packets of the play state; chunk packets only as far as the bot
/// reads them, which saves most of the bots' CPU time at high player counts.
#[derive(Default)]
pub(super) struct Inflater {
    codec: Codec,
    stream: Option<flate2::Decompress>,
    head: Vec<u8>,
    full: Vec<u8>,
}

impl Inflater {
    /// The packet (`id` + body) of a compressed frame; a chunk packet may be cut after
    /// [`CHUNK_PREFIX`] bytes.
    pub(super) fn packet(
        &mut self,
        zlib: &[u8],
        data_len: usize,
    ) -> soulshale_protocol::Result<&[u8]> {
        if data_len > CHUNK_PREFIX {
            let stream = self
                .stream
                .get_or_insert_with(|| flate2::Decompress::new(true));
            stream.reset(true);
            self.head.resize(CHUNK_PREFIX, 0);
            if stream
                .decompress(zlib, &mut self.head, flate2::FlushDecompress::None)
                .is_ok()
            {
                let n = usize::try_from(stream.total_out()).unwrap_or(0);
                let head = self.head.get(..n).unwrap_or_default();
                if Reader::new(head).varint().ok()
                    == Some(ids::play::clientbound::LEVEL_CHUNK_WITH_LIGHT)
                {
                    return Ok(head);
                }
            }
        }
        if self.full.capacity() > KEEP_INFLATED {
            self.full = Vec::new();
        }
        self.codec.decompress(zlib, data_len, &mut self.full)?;
        Ok(&self.full)
    }
}

impl Conn {
    pub(super) fn new(stream: TcpStream, metrics: Arc<Metrics>) -> Self {
        let mut decoder = FrameDecoder::new();
        decoder.set_limits(State::Play.limits());
        Self {
            stream,
            decoder,
            encoder: FrameEncoder::new(),
            out: Vec::new(),
            inflater: Inflater::default(),
            metrics,
            view: crate::views::ClientView::default(),
        }
    }

    pub(crate) fn queue<P: Packet>(&mut self, packet: &P) -> BotResult<()> {
        self.encoder
            .packet(packet, &mut self.out)
            .map_err(|e| format!("encode {}: {e}", P::NAME))?;
        self.metrics.packets_out.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn queue_body(&mut self, body: &[u8]) -> BotResult<()> {
        self.encoder
            .body(body, &mut self.out)
            .map_err(|e| format!("encode: {e}"))?;
        self.metrics.packets_out.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub(super) async fn flush(&mut self) -> BotResult<()> {
        if self.out.is_empty() {
            return Ok(());
        }
        self.stream
            .write_all(&self.out)
            .await
            .map_err(|e| format!("write: {e}"))?;
        self.metrics
            .bytes_out
            .fetch_add(self.out.len() as u64, Ordering::Relaxed);
        self.out.clear();
        Ok(())
    }

    /// Reads what the socket has without waiting, at most [`MAX_FILL`] bytes: the socket stays
    /// readable for the next call.
    pub(super) fn fill(&mut self) -> BotResult<()> {
        for _ in 0..MAX_FILL / READ_CHUNK {
            let spare = self.decoder.spare(READ_CHUNK);
            match self.stream.try_read(spare) {
                Ok(0) => {
                    self.decoder.commit(READ_CHUNK, 0);
                    return Err("connection closed".into());
                }
                Ok(n) => {
                    self.decoder.commit(READ_CHUNK, n);
                    self.metrics.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
                    if n < READ_CHUNK {
                        return Ok(());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    self.decoder.commit(READ_CHUNK, 0);
                    return Ok(());
                }
                Err(e) => {
                    self.decoder.commit(READ_CHUNK, 0);
                    return Err(format!("read: {e}"));
                }
            }
        }
        Ok(())
    }

    /// The next frame, waiting for the socket if needed (login and configuration only).
    pub(super) async fn next_frame(&mut self) -> BotResult<Vec<u8>> {
        loop {
            if let Some(frame) = self
                .decoder
                .next_frame()
                .map_err(|e| format!("frame: {e}"))?
            {
                self.metrics.packets_in.fetch_add(1, Ordering::Relaxed);
                return Ok(frame.to_vec());
            }
            self.stream
                .readable()
                .await
                .map_err(|e| format!("read: {e}"))?;
            self.fill()?;
        }
    }
}
