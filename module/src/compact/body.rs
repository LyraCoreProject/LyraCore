//! A unit or a GameObject in one cache line.

use lyracore_shared::constants::{creature_traits, player_flags};
use spacetimedb::ReducerContext;

use super::lanes::Word;
use crate::gameobject::GameObject;
use crate::world::{Position, WorldEntity};

pub(super) const NONE: u32 = u32::MAX;

#[repr(C, align(64))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) guid: u64,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) facing: f32,
    pub(crate) radius: f32,
    pub(crate) movement_flags: u32,
    pub(crate) client_ms: u32,
    pub(crate) state: u32,
    /// The map and the Instance.
    pub(super) place: u32,
    pub(super) block: u32,
    pub(super) slot: u32,
    pub(super) leg: u32,
    /// Its own sight range, 0 for the range of the map.
    pub(crate) far_milliyards: u32,
    /// The template of a GameObject.
    pub(crate) template: u32,
}

impl Body {
    pub(crate) const EXISTS: u32 = 1;
    pub(crate) const CHARACTER: u32 = 1 << 1;
    pub(crate) const OBJECT: u32 = 1 << 2;
    /// Its row says that something other than range can decide who sees it.
    pub(crate) const HIDES: u32 = 1 << 3;
    /// An Aura says so.
    pub(crate) const VEILED: u32 = 1 << 4;
    /// Nobody sees it: it belongs to a sleeping patrol, or it is a despawned GameObject.
    pub(crate) const ABSENT: u32 = 1 << 5;
    pub(crate) const DEAD: u32 = 1 << 6;
    pub(crate) const GHOST: u32 = 1 << 7;
    /// Rows other than its own have to be read again.
    pub(super) const STALE: u32 = 1 << 8;
    /// Its place is all that changed since every pair with it was tested, and it changed once.
    pub(super) const WALKED: u32 = 1 << 9;
    /// Its leg is on its map, and so moves it.
    pub(super) const ON_ITS_LEG: u32 = 1 << 10;

    pub(super) fn new(guid: u64) -> Self {
        Self {
            guid,
            x: 0.,
            y: 0.,
            z: 0.,
            facing: 0.,
            radius: 0.,
            movement_flags: 0,
            client_ms: 0,
            state: 0,
            place: NONE,
            block: NONE,
            slot: 0,
            leg: NONE,
            far_milliyards: 0,
            template: 0,
        }
    }

    pub(crate) fn is(&self, state: u32) -> bool {
        self.state & state != 0
    }

    pub(super) fn with_unit(self, unit: &WorldEntity, place: u32) -> Self {
        let kind = |is: bool, kind: u32| if is { kind } else { 0 };
        let stored = Position::stored(unit);
        let leg = kind(place == self.place, Self::ON_ITS_LEG);
        Self {
            x: stored.x,
            y: stored.y,
            z: stored.z,
            facing: stored.orientation,
            movement_flags: unit.movement_flags,
            client_ms: unit.last_move_ms,
            state: self.state & (Self::VEILED | Self::STALE | Self::WALKED | leg)
                | Self::EXISTS
                | kind(unit.is_player(), Self::CHARACTER)
                | kind(hides(unit), Self::HIDES)
                | kind(unit.sleeps(), Self::ABSENT)
                | kind(unit.dead, Self::DEAD)
                | kind(unit.player_flags & player_flags::GHOST != 0, Self::GHOST),
            place,
            far_milliyards: unit.visibility_milliyards,
            ..self
        }
    }

    pub(super) fn with_object(self, ctx: &ReducerContext, object: &GameObject) -> Self {
        let hides = crate::hunter_trap::may_hide(ctx, object.guid, object.template_entry);
        Self {
            x: object.x,
            y: object.y,
            z: object.z,
            facing: object.orientation,
            radius: crate::aoi::OBJECT_RADIUS,
            template: object.template_entry,
            state: Self::EXISTS
                | Self::OBJECT
                | if hides { Self::HIDES } else { 0 }
                | if object.despawned { Self::ABSENT } else { 0 },
            ..self
        }
    }

    pub(super) fn kinds(&self) -> u32 {
        let kind = |state: u32, kind: u32| if self.is(state) { kind } else { 0 };
        kind(Self::HIDES | Self::VEILED, Word::HIDES)
            | kind(Self::CHARACTER, Word::CHARACTER)
            | if self.leg == NONE { 0 } else { Word::WALKS }
    }
}

/// Whether anything but range and Auras can decide who sees the unit. Reads its row only.
pub(crate) fn hides(unit: &WorldEntity) -> bool {
    unit.has_trait(creature_traits::FRIENDLY_ONLY)
        || crate::aoi::may_hide_from_viewers(unit)
        || if unit.is_player() {
            unit.gm_invisible || unit.player_flags & player_flags::GHOST != 0
        } else {
            crate::npc_interaction::serves_spirits(unit)
        }
}
