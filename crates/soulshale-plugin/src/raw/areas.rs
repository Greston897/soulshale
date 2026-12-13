//! The raw functions per interface, generated from the definition.

pub mod lifecycle {
    //! `soulshale.lifecycle` ([`soulshale_abi::lifecycle`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::lifecycle::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_lifecycle!(crate::raw::generate::sdk_interface { lifecycle; });
}

pub mod data {
    //! `soulshale.data` ([`soulshale_abi::data`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::data::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_data!(crate::raw::generate::sdk_interface { data; });
}

pub mod events {
    //! `soulshale.events` ([`soulshale_abi::events`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::events::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_events!(crate::raw::generate::sdk_interface { events; });
}

pub mod commands {
    //! `soulshale.commands` ([`soulshale_abi::commands`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::commands::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_commands!(crate::raw::generate::sdk_interface { commands; });
}

pub mod players {
    //! `soulshale.players` ([`soulshale_abi::players`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::players::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_players!(crate::raw::generate::sdk_interface { players; });
}

pub mod scoreboard {
    //! `soulshale.scoreboard` ([`soulshale_abi::scoreboard`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::scoreboard::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_scoreboard!(crate::raw::generate::sdk_interface { scoreboard; });
}

pub mod bossbars {
    //! `soulshale.bossbars` ([`soulshale_abi::bossbars`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::bossbars::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_bossbars!(crate::raw::generate::sdk_interface { bossbars; });
}

pub mod server {
    //! `soulshale.server` ([`soulshale_abi::server`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::server::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_server!(crate::raw::generate::sdk_interface { server; });
}

pub mod entities {
    //! `soulshale.entities` ([`soulshale_abi::entities`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::entities::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_entities!(crate::raw::generate::sdk_interface { entities; });
}

pub mod ai {
    //! `soulshale.ai` ([`soulshale_abi::ai`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::ai::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_ai!(crate::raw::generate::sdk_interface { ai; });
}

#[allow(
    rustdoc::broken_intra_doc_links,
    reason = "the definition's `weather` names its constants, here also a function"
)]
pub mod worlds {
    //! `soulshale.worlds` ([`soulshale_abi::worlds`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::worlds::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_worlds!(crate::raw::generate::sdk_interface { worlds; });
}

pub mod blocks {
    //! `soulshale.blocks` ([`soulshale_abi::blocks`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::blocks::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_blocks!(crate::raw::generate::sdk_interface { blocks; });
}

pub mod chunks {
    //! `soulshale.chunks` ([`soulshale_abi::chunks`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::chunks::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_chunks!(crate::raw::generate::sdk_interface { chunks; });
}

pub mod items {
    //! `soulshale.items` ([`soulshale_abi::items`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::items::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid, Value,
        Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_items!(crate::raw::generate::sdk_interface { items; });
}

pub mod inventories {
    //! `soulshale.inventories` ([`soulshale_abi::inventories`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::inventories::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_inventories!(crate::raw::generate::sdk_interface { inventories; });
}

pub mod recipes {
    //! `soulshale.recipes` ([`soulshale_abi::recipes`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::recipes::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_recipes!(crate::raw::generate::sdk_interface { recipes; });
}

pub mod advancements {
    //! `soulshale.advancements` ([`soulshale_abi::advancements`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::advancements::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_advancements!(crate::raw::generate::sdk_interface { advancements; });
}

pub mod scheduler {
    //! `soulshale.scheduler` ([`soulshale_abi::scheduler`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::scheduler::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_scheduler!(crate::raw::generate::sdk_interface { scheduler; });
}

pub mod network {
    //! `soulshale.network` ([`soulshale_abi::network`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::network::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_network!(crate::raw::generate::sdk_interface { network; });
}

pub mod slots {
    //! `soulshale.slots` ([`soulshale_abi::slots`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::slots::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_slots!(crate::raw::generate::sdk_interface { slots; });
}

pub mod hosting {
    //! `soulshale.hosting` ([`soulshale_abi::hosting`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::hosting::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_hosting!(crate::raw::generate::sdk_interface { hosting; });
}

pub mod bedrock {
    //! `soulshale.bedrock` ([`soulshale_abi::bedrock`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::bedrock::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_bedrock!(crate::raw::generate::sdk_interface { bedrock; });
}

pub mod loot {
    //! `soulshale.loot` ([`soulshale_abi::loot`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::loot::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_loot!(crate::raw::generate::sdk_interface { loot; });
}

pub mod raids {
    //! `soulshale.raids` ([`soulshale_abi::raids`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::raids::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_raids!(crate::raw::generate::sdk_interface { raids; });
}

pub mod maps {
    //! `soulshale.maps` ([`soulshale_abi::maps`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::maps::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_maps!(crate::raw::generate::sdk_interface { maps; });
}

pub mod worldgen {
    //! `soulshale.worldgen` ([`soulshale_abi::worldgen`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::worldgen::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_worldgen!(crate::raw::generate::sdk_interface { worldgen; });
}

pub mod client {
    //! `soulshale.client` ([`soulshale_abi::client`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::client::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_client!(crate::raw::generate::sdk_interface { client; });
}

pub mod structures {
    //! `soulshale.structures` ([`soulshale_abi::structures`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::structures::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_structures!(crate::raw::generate::sdk_interface { structures; });
}

pub mod trim {
    //! `soulshale.trim` ([`soulshale_abi::trim`]).

    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::trim::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the documentation of the definition links to them"
    )]
    use soulshale_abi::*;
    #[allow(
        unused_imports,
        clippy::wildcard_imports,
        reason = "the definition names some of them"
    )]
    use soulshale_abi::{
        Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut,
        ItemStack, Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid,
        Value, Vec3, WorldHandle,
    };

    soulshale_abi::soulshale_trim!(crate::raw::generate::sdk_interface { trim; });
}
