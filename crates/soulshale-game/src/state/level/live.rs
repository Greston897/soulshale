use crate::sink::PacketSink;
use soulshale_world::entity::EntityId;
use std::sync::Arc;

/// The players of the world that get events at once, with their sinks.
#[derive(Default)]
pub struct LiveReceivers(pub(crate) Vec<(EntityId, Arc<dyn PacketSink>)>);
