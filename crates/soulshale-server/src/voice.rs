//! The built-in voice chat (`[voice]`, [`soulshale_net::voice`]): started once the plugins are
//! enabled, fed with the players' joins, leaves and voice plugin messages. Off, nothing runs and
//! nothing is checked beyond one `OnceLock` read per join, leave and plugin message. Plugins see
//! it through the events `VOICE_CONNECTED`, `VOICE_DISCONNECTED` and `VOICE_SPEAK` ([`Hooks`]).

use std::sync::Arc;

use soulshale_abi::events::event;
use soulshale_config::Config;
use soulshale_game::player::sink::PacketSink;
use soulshale_game::presence::Presence;
use soulshale_net::voice::{
    Voice, VoiceBody, VoiceHooks, VoiceLink, VoiceSettings, bind_address, codec_id, wire,
};
use soulshale_plugin_host::PluginHost;
use soulshale_protocol::packets::play::clientbound::{CustomPayload, SystemChat};
use soulshale_protocol::text::Component;
use soulshale_protocol::types::{Identifier, RawBytes};

use crate::global::Global;
use crate::player_list::Uuid;

/// Where the voice chat stands.
#[derive(Debug)]
pub(crate) enum VoiceState {
    Running(Voice),
    /// Turned on but not running: why.
    Off(String),
}

/// Starts the voice chat when `voice.enabled` is on and no plugin serves the mod.
pub(crate) fn start(config: &Config, global: &Global) {
    let rules = &config.server.voice;
    if !rules.enabled {
        return;
    }
    let off = |why: String| {
        log::warn!("Voice chat: {why}");
        let _ = global.edge.voice.set(VoiceState::Off(why));
    };
    if global
        .plugin
        .plugins
        .wants_channel(wire::channel::REQUEST_SECRET)
    {
        off(
            "a plugin serves the Simple Voice Chat channels (the Simple Voice Chat plugin?), \
             so the built-in voice chat stays off"
                .into(),
        );
        return;
    }
    let p = &config.properties;
    let port = match u16::try_from(rules.port) {
        Ok(port) => port,
        Err(_) => p.server_port,
    };
    let bedrock = &config.server.bedrock;
    if bedrock.enabled && bedrock.port == port {
        off(format!(
            "voice.port ({}) and bedrock.port are both UDP port {port}, which only one of them \
             can use, so the voice chat stays off. Give the voice chat a port of its own \
             (voice.port; on a hosting panel the port of a second allocation) or move Bedrock \
             (bedrock.port)",
            rules.port
        ));
        return;
    }
    let Some(bind) = bind_address(&rules.bind_address, &p.server_ip, port) else {
        off(format!(
            "voice.bind-address {:?} is no IP address",
            rules.bind_address
        ));
        return;
    };
    let codec = codec_id(&rules.codec).unwrap_or_else(|| {
        log::warn!(
            "Voice chat: voice.codec {:?} is unknown, using voip",
            rules.codec
        );
        0
    });
    let settings = VoiceSettings {
        bind,
        announced_port: if rules.port < 0 { -1 } else { 0 },
        host: rules.host.trim().to_owned(),
        max_distance: rules.max_distance,
        whisper_distance: rules.whisper_distance,
        groups: rules.groups,
        codec,
        mtu: i32::try_from(rules.mtu).unwrap_or(1024),
        keep_alive_ms: rules.keep_alive,
        allow_recording: rules.allow_recording,
        spectator_interaction: rules.spectator_interaction,
    };
    match Voice::start(settings, Arc::new(Hooks(global.plugin.plugins.clone()))) {
        Ok(voice) => {
            log::info!(
                "Voice chat (Simple Voice Chat 2.6 clients) on UDP {}:{}",
                bind.ip(),
                voice.port()
            );
            if config.server.tunnel.enabled && rules.host.trim().is_empty() {
                log::warn!(
                    "Voice chat: the tunnel carries only the game connection, not the voice \
                     (UDP). Players who join through the tunnel need UDP port {} of this \
                     machine reachable and voice.host set to its public address",
                    voice.port()
                );
            }
            let _ = global.edge.voice.set(VoiceState::Running(voice));
        }
        Err(e) => off(format!("cannot bind UDP {bind}: {e}")),
    }
}

fn running(global: &Global) -> Option<&Voice> {
    match global.edge.voice.get()? {
        VoiceState::Running(v) => Some(v),
        VoiceState::Off(_) => None,
    }
}

/// A player joined the server.
pub(crate) fn join(global: &Global, arrival: &crate::players::Arrival) {
    let Some(voice) = running(global) else {
        return;
    };
    let (uuid, name, sink) = (arrival.uuid, &arrival.profile.name, &arrival.sink);
    let Some((_, presence)) = global.roster.players.presence(Uuid(uuid)) else {
        return;
    };
    let link = Link {
        sink: Arc::clone(sink),
        presence,
    };
    voice.join(uuid, name.to_owned(), Arc::new(link));
}

/// A player left the server.
pub(crate) fn leave(global: &Global, uuid: u128) {
    if let Some(voice) = running(global) {
        voice.leave(uuid);
    }
}

/// A plugin message on a voice channel: whether the voice chat took it.
pub(crate) fn plugin_message(global: &Global, uuid: u128, channel: &str, data: &[u8]) -> bool {
    match running(global) {
        Some(voice) if Voice::is_channel(channel) => {
            voice.message(uuid, channel, data);
            true
        }
        _ => false,
    }
}

/// The voice chat's events for plugins, fired on the voice thread; one mask check each while
/// no plugin listens.
struct Hooks(PluginHost);

impl VoiceHooks for Hooks {
    fn connected(&self, player: u128) {
        self.0.voice_event(event::VOICE_CONNECTED, player, false);
    }

    fn disconnected(&self, player: u128) {
        self.0.voice_event(event::VOICE_DISCONNECTED, player, false);
    }

    fn speak(&self, player: u128, whispering: bool) -> bool {
        !self.0.voice_event(event::VOICE_SPEAK, player, whispering)
    }
}

/// A player as the voice thread sees it.
struct Link {
    sink: Arc<dyn PacketSink>,
    presence: Arc<Presence>,
}

impl VoiceLink for Link {
    fn body(&self) -> Option<VoiceBody> {
        let p = self.presence.read(u64::MAX)?;
        Some(VoiceBody {
            world: p.world,
            pos: [p.eye.x, p.eye.y, p.eye.z],
            spectator: p.spectator,
        })
    }

    fn send(&self, channel: &'static str, data: Vec<u8>) {
        if let Ok(channel) = Identifier::new(channel) {
            self.sink.send(&CustomPayload {
                channel,
                data: RawBytes(data),
            });
        }
    }

    fn message(&self, text: &str) {
        self.sink.send(&SystemChat {
            content: Component::text(text),
            overlay: false,
        });
    }
}
