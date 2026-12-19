//! The game's side of a player connection: a sink for clientbound packets.

use std::sync::Arc;
use std::sync::OnceLock;

use soulshale_protocol::frame::{encode_body, for_each_body};
use soulshale_protocol::packets::play::clientbound::Disconnect;
use soulshale_protocol::tap::BatchMark;
use soulshale_protocol::text::Component;
use soulshale_protocol::{Packet, SharedPacket};

/// A batch whose frames arrive after its place in the stream is taken: the world fan-out's
/// encode job fills it before the tick's one write ([`super::FanOut`]).
pub type BatchSlot = Arc<OnceLock<Vec<u8>>>;

/// Where a player's clientbound packets go. The network layer implements it for its connections
/// (the game never depends on the network crate); tests implement it in memory. Sends never
/// block; a connection that cannot keep up is closed by the implementation (SEC-17).
pub trait PacketSink: Send + Sync {
    /// Queues an encoded packet body (`id` + fields). Returns `false` if the connection is gone.
    fn send_body(&self, body: Vec<u8>) -> bool;
    /// Queues a packet encoded once for many receivers.
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool;
    /// Whether the connection cannot take more now: its writer waits for the socket (the
    /// link is slower than what was sent) or much is queued for it already. Chunks are held back meanwhile, so the ones sent
    /// next are the nearest at that time. The default never is.
    fn is_congested(&self) -> bool {
        false
    }
    /// Queues many packets as one entry: frames built with
    /// [`soulshale_protocol::frame::encode_frame`] for `threshold`, best the one of
    /// [`PacketSink::frame_threshold`]. The default queues the bodies one by one. Packet
    /// listeners of plugins see a batch's packets per receiver only: whoever encodes them for
    /// many receivers runs the broadcast stage ([`soulshale_protocol::tap::PacketTap::shared`]).
    /// `mark` tells the receiver stage whether it has to look into the batch
    /// ([`soulshale_protocol::tap::PacketTap::batch_mark`]).
    fn send_batch(&self, frames: Vec<u8>, threshold: Option<usize>, mark: BatchMark) -> bool {
        let _ = mark;
        let mut open = true;
        let _ = for_each_body(&frames, threshold, |body| {
            open = self.send_body(body.to_vec());
            Ok(open)
        });
        open
    }

    /// Like [`PacketSink::send_batch`] for a batch whose frames the world fan-out's encode job
    /// fills in (`slot`) before the tick's one write: the entry sits at this call's place in
    /// the stream now, and the frames arrive with the job. The default waits for the frames
    /// and queues them: sinks of tests run with the world's jobs inline and see them here.
    fn send_batch_slot(&self, slot: BatchSlot, threshold: Option<usize>, mark: BatchMark) -> bool {
        let frames = loop {
            if let Some(frames) = slot.get() {
                break frames;
            }
            std::thread::yield_now();
        };
        self.send_batch(frames.clone(), threshold, mark)
    }

    /// Queues an encoded packet body past the packet listeners of plugins (a packet a plugin
    /// sends itself). The default has no listeners to pass.
    fn send_untapped(&self, body: Vec<u8>) -> bool {
        self.send_body(body)
    }

    /// Feeds a serverbound play packet body into the connection as if the client sent it
    /// (packet listeners, validation and rate limits included; past the listeners with
    /// `skip_listeners`). Returns `false` if the connection is gone, too many fed packets wait,
    /// or the sink has no client to feed.
    fn inject(&self, body: Vec<u8>, skip_listeners: bool) -> bool {
        let _ = (body, skip_listeners);
        false
    }

    /// The compression threshold batches for this sink are best framed with: then they are
    /// written without re-framing.
    fn frame_threshold(&self) -> Option<usize> {
        None
    }

    /// Queues the play `login` packet (encoded body) that starts the game on the client. Before
    /// it, a client has no level and fails on most play packets (`set_time` ends in "Network
    /// Protocol Error"), and Vanilla lists a player only after sending `login`: implementations
    /// for clients drop every packet but `disconnect` until this call. The default sends it.
    fn send_login(&self, body: Vec<u8>) -> bool {
        self.send_body(body)
    }

    /// Asks for the player to go back to configuration (Paper's `reenterConfiguration`):
    /// `holder` keeps it there until it releases the connection; the player's world takes it
    /// out when it next handles its packets ([`Self::reconfigure_requested`]). False when the
    /// sink cannot (no network connection in play). The default cannot.
    fn request_reconfigure(&self, holder: u32) -> bool {
        let _ = holder;
        false
    }
    /// Whether the player is to go back to configuration.
    fn reconfigure_requested(&self) -> bool {
        false
    }
    /// Sends `start_configuration` once the world took the player out (`switchToConfig`):
    /// nothing sent through the sink reaches the client after it, and the connection stays
    /// open for the configuration and the next join.
    fn start_configuration(&self) {}

    /// Writes what is queued. The world calls this once per tick after the tick's packets;
    /// a sink may hold packets back until then (one write per tick). The default does nothing.
    fn flush(&self) {}
    /// Flushes what is queued and closes the connection.
    fn close(&self);
    /// Whether the connection is closed.
    fn is_closed(&self) -> bool;
    /// The smoothed keepalive round trip in milliseconds.
    fn latency_ms(&self) -> u32;
}

impl dyn PacketSink + '_ {
    /// Encodes and queues a packet.
    pub fn send<P: Packet>(&self, packet: &P) -> bool {
        self.send_body(encode_body(packet))
    }

    /// Sends the play `disconnect` packet and closes the connection.
    pub fn kick(&self, reason: Component) {
        self.send(&Disconnect { reason });
        self.close();
    }
}
