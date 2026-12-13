//! Dire Maul North. A world port drops the entity before the relocation hook
//! and recreates it at login. Remember only players currently inside the run.
use super::*;
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use spacetimedb::table;

pub(super) const MOLDAR: u32 = key(DIRE_MAUL, 10);
const INNER_KEY: u32 = 18268;
const KING_AURA: u32 = 22799;
const CHORUSH: u32 = 14324;

#[table(accessor = game_dire_maul_visit, index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct DireMaulVisit {
    #[primary_key]
    pub character_guid: u64,
    pub instance_id: u64,
}
crate::outside_table_catalog!(game_dire_maul_visit);

crate::character_owned!(delete, fn sweep_delete_game_dire_maul_visit(ctx, character_guid) {
    ctx.db.game_dire_maul_visit().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_dire_maul_visit());

fn transition(previous: u64, next: u64) -> (bool, bool) {
    (
        previous != 0 && previous != next,
        next != 0 && next != previous,
    )
}

fn visit(ctx: &ReducerContext, character_guid: u64, next: u64) {
    let visits = ctx.db.game_dire_maul_visit();
    let previous = visits
        .character_guid()
        .find(character_guid)
        .map_or(0, |v| v.instance_id);
    let (leave, enter) = transition(previous, next);
    if leave {
        visits.character_guid().delete(character_guid);
        crate::spell::strip_spell_auras(ctx, character_guid, &[KING_AURA]);
    }
    if enter {
        visits.insert(DireMaulVisit {
            character_guid,
            instance_id: next,
        });
        if get_encounter_state(ctx, next, MOLDAR) != ENCOUNTER_DONE
            && crate::items::item_count(ctx, character_guid, INNER_KEY) != 0
        {
            if let Err(error) = crate::items::remove_items(ctx, character_guid, INNER_KEY, 1) {
                spacetimedb::log::warn!("Dire Maul key on {character_guid}: {error}");
            }
        }
    }
}

pub(super) fn arrived(ctx: &ReducerContext, guid: u64, unit: Option<&WorldEntity>) {
    let next = unit
        .filter(|u| {
            u.map_id == DIRE_MAUL
                && u.instance_id != 0
                && crate::instance::run_is_live(ctx, u.instance_id, DIRE_MAUL)
        })
        .map_or(0, |u| u.instance_id);
    visit(ctx, guid, next);
}

crate::game_hook!(on_logout, fn leave_dire_maul(ctx, payload) {
    visit(ctx, payload.character_guid, 0);
});

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_dire_maul_visit().by_instance().delete(instance);
}

pub(super) fn king_died(ctx: &ReducerContext, king: &WorldEntity) {
    if let Err(error) = place_temporary_summon(
        ctx,
        king,
        14353,
        SummonLocation {
            x: 693.44,
            y: 480.806,
            z: 28.175,
            orientation: 0.02757,
            despawn: SummonDespawn::WithCorpse,
            lifetime_ms: 3_000_000,
        },
    ) {
        spacetimedb::log::warn!("Mizzle the Crafty: {error}");
    }
    let Some(observer) = living(ctx, king, CHORUSH) else {
        return;
    };
    if let Err(error) = apply_relay_faction(ctx, observer.guid, 35, false) {
        spacetimedb::log::warn!("Cho'Rush: {error}");
    }
    dialogue::after(ctx, &observer, 9472, 5);
}

#[test]
fn only_run_boundaries_change_the_key_or_kings_aura() {
    assert_eq!(transition(0, 0), (false, false));
    assert_eq!(transition(0, 42), (false, true));
    assert_eq!(transition(42, 42), (false, false));
    assert_eq!(transition(42, 43), (true, true));
    assert_eq!(transition(42, 0), (true, false));
}
