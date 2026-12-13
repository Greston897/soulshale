//! The answers to plugin forms of Bedrock players, handed to the plugins.

use std::sync::Weak;

use crate::frame::Frame;
use crate::global::Global;

/// Hands the answers to plugin forms of Bedrock players to the plugins, in the next global
/// pre-phase (on the global owner, not on the frontend's threads).
pub(crate) struct BedrockForms(pub(crate) Weak<Global>, pub(crate) Weak<Frame>);

impl soulshale_bedrock::FormHandler for BedrockForms {
    fn response(&self, _player: u128, _id: u32, _response: soulshale_bedrock::forms::FormResponse) {
    }

    fn raw_response(&self, player: u128, id: u32, data: Option<&str>) {
        let Some(global) = self.0.upgrade() else {
            return;
        };
        if !global
            .plugin
            .plugins
            .wants(soulshale_abi::events::event::BEDROCK_FORM_RESPONSE)
        {
            return;
        }
        let Some(frame) = self.1.upgrade() else {
            return;
        };
        let Some(handle) = frame.handle.get() else {
            return;
        };
        let data = data.map(str::to_owned);
        handle.run_global(move |server| {
            server
                .global()
                .plugin
                .plugins
                .bedrock_form_response(player, id, data.as_deref());
        });
    }
}
