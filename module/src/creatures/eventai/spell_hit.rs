//! Named SpellHit and SpellHitTarget handlers from vMaNGOS d9173eca.
//! World Source 46417908 binds these scripts by creature entry, including
//! both forms of Artorius and Klinfran but only the summoned Simone.
use super::{mobility, movement, relay, RelayForcedMovement, RelayMovement};
use crate::{game_world_entity, spell, WorldEntity};
use spacetimedb::ReducerContext;

const RELAY: u32 = 16386;
const PROXY: u32 = 16398;
const HEALTH: u32 = 16421;
const CAMP_DEATH: u32 = 28351;
const COMMUNIQUE_TIMER: u32 = 28395;

#[derive(Debug, PartialEq)]
enum Reaction {
    CastOnSelf(u32, Option<&'static str>),
    ReplaceAura { remove: u32, cast: u32 },
    ClearAuras([u32; 2]),
    StopAndDespawn(u32),
    RestoreAura(u32),
    ForwardDeath(u32),
    ProjectionLeech,
}

fn reaction(entry: u32, spell: u32) -> Option<Reaction> {
    use Reaction::*;
    Some(match (entry, spell) {
        // winterspring.cpp and ungoro_crater.cpp, broadcast_text 9786 and 9762.
        (14531 | 14535, 13555 | 25295) => {
            CastOnSelf(23299, Some("%s is stricken by a virulent poison."))
        }
        (14533, 14280) => CastOnSelf(23207, Some("%s is silenced by the venomous sting.")),
        (14529 | 14534, 14277) => ReplaceAura {
            remove: 23257,
            cast: 23260,
        },
        (11263, 17652) => ProjectionLeech,
        (10980, 17163) => StopAndDespawn(1000),
        (5925, 8178 | 8179) => return None,
        (5925, _) => ClearAuras([spell, 8178]),
        // scourge_invasion.cpp, NecropolisAI, NecropolisProxyAI and NecropolisRelayAI.
        (16401, 28367) => RestoreAura(COMMUNIQUE_TIMER),
        (PROXY, 28373) => CastOnSelf(28366, None),
        (PROXY, 28365) => CastOnSelf(28367, None),
        (RELAY, 28366) => CastOnSelf(28326, None),
        (RELAY, 28281) => CastOnSelf(28365, None),
        (RELAY, CAMP_DEATH) => ForwardDeath(PROXY),
        (PROXY, CAMP_DEATH) => ForwardDeath(HEALTH),
        _ => return None,
    })
}

pub(super) fn on_hit(ctx: &ReducerContext, target: &WorldEntity, caster_guid: u64, spell_id: u32) {
    if target.is_player() {
        return;
    }
    if target.entry == crate::creatures::windsor::WINDSOR && spell_id == 20465 {
        crate::creatures::windsor::feign_death(ctx, target.guid);
        return;
    }
    let Some(action) = reaction(target.entry, spell_id) else {
        return;
    };
    let guid = target.guid;
    let cast = |id, recipient| spell::cast_triggered(ctx, guid, id, target.level as u8, recipient);
    match action {
        Reaction::CastOnSelf(id, emote) => {
            if let (Ok(()), Some(text)) = (cast(id, guid), emote) {
                // A cast can change the speaker before chat writes it back.
                if let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) {
                    let _ = crate::chat::apply_send_chat_to(
                        ctx,
                        speaker,
                        0,
                        crate::chat::CHAT_TEXT_EMOTE,
                        0,
                        text.into(),
                    );
                }
            }
        }
        Reaction::ReplaceAura { remove, cast: id } => {
            spell::strip_spell_auras(ctx, guid, &[remove]);
            let _ = cast(id, guid);
        }
        Reaction::ClearAuras(ids) => {
            spell::strip_spell_auras(ctx, guid, &ids);
        }
        Reaction::StopAndDespawn(delay_ms) => {
            if let Some(mut yeti) = ctx.db.game_world_entity().guid().find(guid) {
                crate::creatures::leg::stop(ctx, &mut yeti);
                yeti.update(ctx);
            }
            let _ = movement::apply_relay_idle(
                ctx,
                guid,
                RelayMovement::Stationary,
                RelayForcedMovement::Inherit,
            );
            let _ = mobility::force_despawn(ctx, guid, delay_ms);
        }
        Reaction::RestoreAura(id) => {
            if !spell::has_aura(ctx, guid, id) {
                spell::cast::resolve::apply_script_auras(ctx, id, guid, target, false);
            }
        }
        Reaction::ProjectionLeech => {
            // scholo_trash.cpp adds health directly, even when the caster is already full.
            if let Some(mut caster) = ctx.db.game_world_entity().guid().find(caster_guid) {
                caster.health = caster.health.saturating_add(1000).min(caster.max_health);
                caster.update(ctx);
                crate::creatures::despawn_creature_entity(ctx, guid);
            }
        }
        Reaction::ForwardDeath(entry) => {
            let links = relay::creatures_in_range(
                ctx,
                target.map_id,
                target.instance_id,
                relay::SearchCenter::unit(ctx, target),
                relay::RelayNearby {
                    entry,
                    radius_yd: 200,
                },
            );
            if let Some(&next) = links.first() {
                let _ = cast(CAMP_DEATH, next);
            }
        }
    }
}

// SpellHitTarget runs only on delivery, which can be later than the cast.
pub(super) fn despawn_after_hit(entry: u32, spell_id: u32) -> bool {
    spell_id == CAMP_DEATH && matches!(entry, RELAY | PROXY | 16172)
}

// boss_warmaster_voone.cpp. His visible hands are also the count of remaining axes.
// A missed missile never reaches SpellHitTarget.
fn after_throw(main: u32) -> Option<u32> {
    match main {
        12290 => Some(12348),
        12348 => Some(0),
        _ => None,
    }
}

pub(super) fn axe_landed(ctx: &ReducerContext, caster: &WorldEntity) {
    use crate::game_encounter_equip;
    let guid = caster.guid;
    let Some(main) = ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(guid)
        .and_then(|row| after_throw(row.main_hand_item))
    else {
        return;
    };
    if crate::creatures::presentation::equip_swap(ctx, guid, main, 0, 0).is_ok() && main == 0 {
        let _ = spell::cast_triggered(ctx, guid, 16076, caster.level as u8, guid);
    }
}

#[test]
fn voone_removes_one_axe_per_landed_throw_and_goes_unarmed_once() {
    assert_eq!(after_throw(12290), Some(12348));
    assert_eq!(after_throw(12348), Some(0));
    assert_eq!(after_throw(0), None);
}

#[cfg(test)]
mod tests {
    use super::{despawn_after_hit, reaction, Reaction::*};

    #[test]
    fn only_projection_leech_consumes_the_spectral_projection() {
        assert_eq!(reaction(11263, 17652), Some(ProjectionLeech));
        assert_eq!(reaction(11263, 17651), None);
        assert_eq!(reaction(11263, 17653), None);
        assert_eq!(reaction(10480, 17652), None);
    }

    #[test]
    fn hunter_demons_react_only_to_their_sting_ranks() {
        for entry in [14531, 14535] {
            for sting in [13555, 25295] {
                assert!(matches!(
                    reaction(entry, sting),
                    Some(CastOnSelf(23299, Some(_)))
                ));
            }
            assert_eq!(reaction(entry, 13554), None);
            assert_eq!(reaction(entry, 23299), None);
        }
        for entry in [14529, 14534] {
            assert_eq!(
                reaction(entry, 14277),
                Some(ReplaceAura {
                    remove: 23257,
                    cast: 23260
                })
            );
            assert_eq!(reaction(entry, 14276), None);
        }
        assert!(matches!(
            reaction(14533, 14280),
            Some(CastOnSelf(23207, Some(_)))
        ));
        assert_eq!(reaction(14533, 14279), None);
        assert_eq!(reaction(14527, 14280), None);
    }

    #[test]
    fn grounding_exempts_both_of_its_own_spells_and_only_the_yeti_unsummons() {
        assert_eq!(reaction(5925, 8178), None);
        assert_eq!(reaction(5925, 8179), None);
        assert_eq!(reaction(5925, 17163), Some(ClearAuras([17163, 8178])));
        assert_eq!(reaction(10980, 17163), Some(StopAndDespawn(1000)));
        assert_eq!(reaction(10980, 17166), None);
    }

    #[test]
    fn necropolis_messages_return_through_the_proxy_without_consuming_the_links() {
        for (entry, incoming, outgoing) in [
            (16398, 28373, 28366),
            (16386, 28366, 28326),
            (16386, 28281, 28365),
            (16398, 28365, 28367),
        ] {
            assert_eq!(reaction(entry, incoming), Some(CastOnSelf(outgoing, None)));
            assert!(!despawn_after_hit(entry, outgoing));
        }
        assert_eq!(reaction(16401, 28367), Some(RestoreAura(28395)));
        assert_eq!(reaction(16401, 28395), None);
    }

    #[test]
    fn camp_death_moves_from_relay_to_proxy_to_health_and_consumes_only_the_senders() {
        assert_eq!(reaction(16386, 28351), Some(ForwardDeath(16398)));
        assert_eq!(reaction(16398, 28351), Some(ForwardDeath(16421)));
        assert!(despawn_after_hit(16386, 28351));
        assert!(despawn_after_hit(16398, 28351));
        assert!(!despawn_after_hit(16421, 28351));
        assert!(despawn_after_hit(16172, 28351));
        assert!(!despawn_after_hit(16136, 28351));
    }
}
