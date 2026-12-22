//! Instance death and home transitions from vMaNGOS d9173eca. Field numbers
//! are local to each map, as in the corresponding instance script headers.
pub(crate) mod blackfathom;
pub(crate) mod blackrock_spire;
mod deadmines;
pub(crate) mod dialogue;
pub(crate) mod dire_maul;
pub(crate) mod grubbis;
pub(crate) mod maraudon;
pub(crate) mod naxxramas;
pub(crate) mod notifications;
mod progress;
pub(crate) mod razorfen;
pub(super) mod razorfen_kraul;
pub(super) mod ruins;
pub(crate) mod scarlet_monastery;
pub(crate) mod scholomance;
pub(crate) mod shadowfang;
pub(crate) mod stratholme;
pub(crate) mod sunken_temple;
pub(crate) mod temple;
pub(crate) mod thermaplugg;
pub(crate) mod uldaman;
pub(crate) mod wailing_caverns;
pub(crate) mod zulfarrak;
pub(crate) mod zulgurub;

use spacetimedb::{ReducerContext, Table};

use super::{
    conditions::key, get_encounter_state, upsert_state_row, ENCOUNTER_DONE, ENCOUNTER_FAILED,
    ENCOUNTER_IN_PROGRESS,
};
use crate::areatrigger::named::temple as twins_intro;
use crate::creatures::{
    eventai::RelayFlagOperation,
    presentation::{apply_relay_faction, apply_relay_unit_flags},
};
use crate::gameobject::{game_active_door_or_button, script::ObjectSummon, ActiveDoorOrButton};
use crate::{
    game_creature_ai_broadcast_text, game_creature_spawn, game_gameobject, game_world_entity,
    CreatureSpawn, GameObject, WorldEntity,
};

use lyracore_shared::map_scripts::bound;

pub(crate) fn script_enabled(ctx: &ReducerContext, map: u32) -> bool {
    use crate::game_map;
    ctx.db
        .game_map()
        .id()
        .find(map)
        .is_none_or(|row| bound(map, &row.script_name))
}

#[test]
fn instance_callbacks_require_the_selected_map_script() {
    assert!(bound(230, "instance_blackrock_depths"));
    assert!(!bound(230, "instance_blackrock_spire"));
    assert!(!bound(230, ""));
    assert!(bound(230, "<legacy>"));
}

const SHADOWFANG: u32 = 33;
const RETHILGORE: u32 = key(SHADOWFANG, 2);
const FENRUS: u32 = key(SHADOWFANG, 3);
const NANDOS: u32 = key(SHADOWFANG, 4);
const GNOMEREGAN: u32 = 90;
const ULDAMAN: u32 = 70;
const TEMPLE: u32 = 109;
const MARAUDON: u32 = 349;
const DIRE_MAUL: u32 = 429;
const AQ: u32 = 531;

const THERMAPLUGG: u32 = key(GNOMEREGAN, 1);
const ARCHAEDAS: u32 = key(ULDAMAN, 2);
const PROTECTORS: u32 = key(TEMPLE, 5);
const IMMOL_THAR: u32 = key(DIRE_MAUL, 2);
const TENDRIS: u32 = key(DIRE_MAUL, 3);
const KING_GORDOK: u32 = key(DIRE_MAUL, 0);
const CELEBRAS: u32 = key(MARAUDON, 1);
const KURINNAXX: u32 = key(509, 0);
const SKERAM: u32 = key(AQ, 0);
const HUHURAN: u32 = key(AQ, 3);
const TWINS: u32 = key(AQ, 4);
const CTHUN: u32 = key(AQ, 5);

fn entrance(map: u32, entry: u32) -> Option<u32> {
    match (map, entry) {
        (GNOMEREGAN, 142207) => Some(THERMAPLUGG),
        (ULDAMAN, 141869) => Some(ARCHAEDAS),
        _ => None,
    }
}

pub(crate) fn locked(ctx: &ReducerContext, go: &GameObject) -> bool {
    go.instance_id != 0
        && script_enabled(ctx, go.map_id)
        && entrance(go.map_id, go.template_entry)
            .is_some_and(|id| get_encounter_state(ctx, go.instance_id, id) == ENCOUNTER_IN_PROGRESS)
}

fn gate(map: u32, entry: u32) -> Option<u32> {
    match (map, entry) {
        (blackrock_spire::MAP, blackrock_spire::stadium::EXIT) => {
            Some(blackrock_spire::stadium::ID)
        }
        (razorfen_kraul::MAP, razorfen_kraul::WARD) => Some(razorfen_kraul::AGATHELOS),
        (429, dire_maul::CRUMBLE_WALL | dire_maul::CORRUPT_VINE) => Some(dire_maul::ALZZIN),
        (531, 180635) => Some(key(531, 4)),
        (229, 175946 | 175947) => Some(key(229, 7)),
        (329, 175373 | 175374) => Some(key(329, 6)),
        (SHADOWFANG, 18895) => Some(shadowfang::COURTYARD),
        (SHADOWFANG, 18972) => Some(FENRUS),
        (SHADOWFANG, 18971) => Some(NANDOS),
        (deadmines::MAP, 13965) => Some(deadmines::RHAHK),
        (deadmines::MAP, 16400) => Some(deadmines::SNEED),
        (deadmines::MAP, 16399) => Some(deadmines::GILNID),
        (zulfarrak::MAP, 146084) => Some(zulfarrak::END_DOOR),
        (TEMPLE, 149431) => Some(PROTECTORS),
        (blackrock_spire::MAP, blackrock_spire::rooms::DOOR) => Some(blackrock_spire::rooms::EVENT),
        (ULDAMAN, 124367) => Some(uldaman::KEEPERS),
        (ULDAMAN, 124372) => Some(uldaman::SEAL),
        (ULDAMAN, 124369) => Some(ARCHAEDAS),
        (naxxramas::MAP, 181125) => Some(naxxramas::gothik::ID),
        (naxxramas::MAP, 181201 | 181202) => Some(naxxramas::NOTH),
        (naxxramas::MAP, 181241 | 181496) => Some(naxxramas::HEIGAN),
        (naxxramas::MAP, 181225 | 181228) => Some(naxxramas::sapphiron::ID),
        (naxxramas::MAP, naxxramas::patchwerk::EXIT_DOOR) => Some(naxxramas::patchwerk::ID),
        (AQ, 180636) => Some(SKERAM),
        (AQ, 180634) => Some(HUHURAN),
        _ => None,
    }
}

pub(crate) fn reopen(ctx: &ReducerContext, go: &GameObject) -> bool {
    if go.instance_id != 0 && !script_enabled(ctx, go.map_id) {
        return false;
    }
    if go.map_id == blackfathom::MAP && go.instance_id != 0 {
        return blackfathom::reopen(ctx, go);
    }
    go.instance_id != 0
        && gate(go.map_id, go.template_entry)
            .or_else(|| entrance(go.map_id, go.template_entry))
            .is_some_and(|id| get_encounter_state(ctx, go.instance_id, id) == ENCOUNTER_DONE)
}

pub(crate) fn open_slaughter_square(ctx: &ReducerContext, crystal: &WorldEntity) {
    upsert_state_row(ctx, crystal.instance_id, key(329, 6), ENCOUNTER_DONE, 0);
    for entry in [175374, 175373] {
        set_object(ctx, crystal, entry, true);
    }
}

fn set_object(ctx: &ReducerContext, boss: &WorldEntity, entry: u32, active: bool) {
    set_object_in(ctx, boss.map_id, boss.instance_id, entry, active);
}

fn set_object_in(ctx: &ReducerContext, map: u32, instance: u64, entry: u32, active: bool) {
    let activations = ctx.db.game_active_door_or_button();
    for mut go in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, map, instance))
    {
        if !active {
            activations.guid().delete(go.guid);
        } else if activations.guid().find(go.guid).is_none() {
            activations.insert(ActiveDoorOrButton { guid: go.guid });
        }
        go.state = u8::from(active);
        go.respawn_at_micros = 0;
        go.update(ctx);
    }
}

fn fight_objects(id: u32, state: u8, mut set: impl FnMut(u32, bool)) {
    let fighting = state == ENCOUNTER_IN_PROGRESS;
    match id {
        THERMAPLUGG => {
            set(142207, !fighting);
            if fighting {
                // DoActivateBombFace(2), indexed in script order.
                set(thermaplugg::FACES[2], true);
            } else {
                for face in 142208..=142213 {
                    set(face, false);
                }
            }
        }
        ARCHAEDAS => {
            set(141869, !fighting);
            if state == ENCOUNTER_DONE {
                set(124369, true);
            }
        }
        _ => unreachable!(),
    }
}

fn fight(ctx: &ReducerContext, boss: &WorldEntity, id: u32, state: u8) {
    let prior = get_encounter_state(ctx, boss.instance_id, id);
    if prior == ENCOUNTER_DONE
        || prior == state
        || (state == ENCOUNTER_FAILED && prior != ENCOUNTER_IN_PROGRESS)
    {
        return;
    }
    upsert_state_row(ctx, boss.instance_id, id, state, 0);
    fight_objects(id, state, |entry, active| {
        set_object(ctx, boss, entry, active)
    });
    if id == THERMAPLUGG {
        thermaplugg::transition(ctx, boss, state);
    }
    if id == ARCHAEDAS && state != ENCOUNTER_IN_PROGRESS {
        uldaman::finish(ctx, boss, state);
    }
    if id == ARCHAEDAS && state == ENCOUNTER_DONE {
        // Map summon with no owner, so corpse cleanup cannot remove it.
        let treasure = ObjectSummon {
            entry: 141979,
            seconds: 0,
            x_bits: 153.39f32.to_bits(),
            y_bits: 289.091f32.to_bits(),
            z_bits: (-52.2262f32).to_bits(),
            orientation_bits: 2.68781f32.to_bits(),
        };
        if let Err(error) = treasure.place_at(
            ctx,
            (ULDAMAN, boss.instance_id),
            crate::world::position(ctx, boss),
            0,
            [0.0, 0.0, 0.97437, 0.224951],
        ) {
            spacetimedb::log::warn!("Ancient Treasure in instance {}: {error}", boss.instance_id);
        }
    }
}

pub(crate) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    if unit.instance_id != 0 && !script_enabled(ctx, unit.map_id) {
        return;
    }
    progress::combat(ctx, unit, engaged);
    if unit.map_id == AQ {
        return temple::combat(ctx, unit, engaged);
    }
    if unit.map_id == naxxramas::MAP && unit.entry == naxxramas::sapphiron::ENTRY {
        naxxramas::sapphiron::combat(ctx, unit, engaged);
    }
    if unit.map_id == naxxramas::MAP && unit.entry == naxxramas::gothik::ENTRY {
        return naxxramas::gothik::combat(ctx, unit, engaged);
    }
    if unit.map_id == naxxramas::MAP && unit.entry == naxxramas::HEIGAN_ENTRY {
        naxxramas::combat(ctx, unit, engaged);
    }
    if unit.map_id == naxxramas::MAP && unit.entry == naxxramas::patchwerk::ENTRY {
        return naxxramas::patchwerk::combat(ctx, unit, engaged);
    }
    if unit.map_id == naxxramas::MAP && naxxramas::horsemen::rider(unit.entry) {
        return naxxramas::horsemen::combat(ctx, unit, engaged);
    }
    if unit.map_id == zulgurub::MAP && unit.instance_id != 0 {
        zulgurub::gahzranka_combat(ctx, unit, engaged);
        zulgurub::creatures::combat(ctx, unit, engaged);
    }
    if unit.map_id == ULDAMAN && unit.instance_id != 0 {
        uldaman::combat(ctx, unit, engaged);
    }
    if !engaged && unit.map_id == MARAUDON && unit.entry == 13282 {
        return maraudon::reset(ctx, unit.guid);
    }
    let id = match (unit.map_id, unit.entry) {
        (DIRE_MAUL, dire_maul::tribute::MIZZLE) if !engaged && unit.instance_id != 0 => {
            return dire_maul::tribute::arrived(ctx, unit);
        }
        (DIRE_MAUL, 11489 | 11501) if engaged && unit.instance_id != 0 => {
            return dire_maul::aggro(ctx, unit);
        }
        (scholomance::MAP, _) if engaged && unit.instance_id != 0 => {
            return scholomance::aggro(ctx, unit);
        }
        (TEMPLE, 5709 | 5710 | 5721) if engaged && unit.instance_id != 0 => {
            return sunken_temple::aggro(ctx, unit);
        }
        (SHADOWFANG, 4274) if engaged && unit.instance_id != 0 => {
            return crate::native::chat::creature_sound(ctx, unit.guid, 6017, 0);
        }
        (blackrock_spire::MAP, blackrock_spire::GIZRUL) if !engaged => {
            return blackrock_spire::gizrul_arrived(ctx, unit.guid);
        }
        (GNOMEREGAN, 7800) => THERMAPLUGG,
        (ULDAMAN, 2748) => ARCHAEDAS,
        _ => return,
    };
    if unit.instance_id != 0 && crate::instance::run_is_live(ctx, unit.instance_id, unit.map_id) {
        fight(
            ctx,
            unit,
            id,
            if engaged {
                ENCOUNTER_IN_PROGRESS
            } else {
                ENCOUNTER_FAILED
            },
        );
    }
}

fn hidden_by(map: u32, entry: u32, done: impl FnOnce(u32) -> bool) -> bool {
    match (map, entry) {
        (ULDAMAN, 4857) => done(uldaman::KEEPERS),
        (ULDAMAN, 7076 | 7077 | 7309 | 10120) => done(ARCHAEDAS),
        (TEMPLE, 8580) => !done(sunken_temple::CIRCLE),
        (TEMPLE, 5720 | 5721) => !done(sunken_temple::JAMMALAN),
        (MARAUDON, 13533) => done(maraudon::LARVA_SPEWER),
        (MARAUDON, 13716) => !done(CELEBRAS),
        (AQ, 15262 | 15264) => done(SKERAM),
        _ => false,
    }
}

pub(crate) fn hidden(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if spawn.instance_id != 0 && !script_enabled(ctx, spawn.map_id) {
        return false;
    }
    if spawn.map_id == SHADOWFANG && spawn.instance_id != 0 {
        return shadowfang::hidden(ctx, spawn);
    }
    if spawn.map_id == scarlet_monastery::MAP && spawn.instance_id != 0 {
        return scarlet_monastery::hidden(ctx, spawn);
    }
    if spawn.map_id == deadmines::MAP && spawn.instance_id != 0 {
        return deadmines::hidden(ctx, spawn);
    }
    if spawn.map_id == AQ && spawn.entry == twins_intro::MASTERS_EYE && spawn.instance_id != 0 {
        return twins_intro::started(ctx, spawn.instance_id)
            || get_encounter_state(ctx, spawn.instance_id, TWINS) == ENCOUNTER_DONE;
    }
    if spawn.map_id == ULDAMAN && spawn.entry == 10120 && !uldaman::in_room(spawn.x, spawn.y) {
        return false;
    }
    spawn.instance_id != 0
        && hidden_by(spawn.map_id, spawn.entry, |id| {
            get_encounter_state(ctx, spawn.instance_id, id) == ENCOUNTER_DONE
        })
}

fn remove_immunity(ctx: &ReducerContext, guid: u64) {
    const IMMUNE_TO_PLAYER: u32 = 0x100;
    if let Err(error) =
        apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, RelayFlagOperation::Remove)
    {
        spacetimedb::log::warn!("Removing player immunity from {guid}: {error}");
    }
}

pub(crate) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.instance_id == 0 || !script_enabled(ctx, unit.map_id) {
        return;
    }
    crate::creatures::cycle::instance_creature_created(ctx, unit);
    match unit.map_id {
        230 => super::blackrock_depths::arena::created(ctx, unit),
        blackrock_spire::MAP if unit.entry == 9259 => blackrock_spire::bannok(ctx, unit),
        AQ if unit.entry == temple::CTHUN_ENTRY => temple::start_whispers(ctx, unit),
        DIRE_MAUL if unit.entry == dire_maul::CHORUSH => {
            dire_maul::tribute::observer_created(ctx, unit)
        }
        SHADOWFANG => shadowfang::created(ctx, unit),
        naxxramas::MAP if unit.entry == naxxramas::sapphiron::BLIZZARD => {
            naxxramas::sapphiron::created(ctx, unit)
        }
        deadmines::MAP => deadmines::created(ctx, unit),
        GNOMEREGAN if unit.entry == grubbis::EMI => grubbis::created(ctx, unit),
        ULDAMAN => uldaman::created(ctx, unit),
        scholomance::MAP => scholomance::reset(ctx, unit),
        razorfen_kraul::MAP if unit.entry == 4781 => razorfen::gopher::created(ctx, unit),
        razorfen_kraul::MAP if unit.entry == 4508 => razorfen::respawn(ctx, unit),
        razorfen_kraul::MAP => razorfen_kraul::created(ctx, unit),
        wailing_caverns::MAP => wailing_caverns::created(ctx, unit),
        zulgurub::MAP => zulgurub::created(ctx, unit),
        TEMPLE => sunken_temple::created(ctx, unit),
        _ => {}
    }
}

fn living(ctx: &ReducerContext, boss: &WorldEntity, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|unit| {
            unit.map_id == boss.map_id
                && unit.instance_id == boss.instance_id
                && !unit.dead
                && !unit.is_player()
        })
}

fn last_protector(alive: impl FnMut(u32) -> bool) -> bool {
    !(5712..=5717).any(alive)
}

fn release_priests(ctx: &ReducerContext, boss: &WorldEntity) {
    // SetData stores DONE on every death, but opens the barrier only on the last.
    let state = get_encounter_state(ctx, boss.instance_id, PROTECTORS);
    upsert_state_row(ctx, boss.instance_id, PROTECTORS, state, 3);
    if state == ENCOUNTER_DONE || !last_protector(|entry| living(ctx, boss, entry).is_some()) {
        return;
    }
    upsert_state_row(ctx, boss.instance_id, PROTECTORS, ENCOUNTER_DONE, 3);
    set_object(ctx, boss, 149431, true);
    if let Some(ogom) = living(ctx, boss, 5711) {
        remove_immunity(ctx, ogom.guid);
    }
    if let Some(jammalan) = living(ctx, boss, 5710) {
        remove_immunity(ctx, jammalan.guid);
        dialogue::say(ctx, jammalan, 4490);
    }
}

fn death_event(entry: u32, authored: impl FnOnce() -> bool) -> Option<(u32, u32)> {
    match entry {
        // Halycon triggers a summon without a persistent encounter field.
        10220 => Some((blackrock_spire::MAP, 0)),
        scarlet_monastery::MOGRAINE | scarlet_monastery::WHITEMANE => {
            Some((scarlet_monastery::MAP, scarlet_monastery::PAIR))
        }
        12876 => Some((blackfathom::MAP, blackfathom::AQUANIS)),
        3887 => Some((SHADOWFANG, shadowfang::SILVERLAINE)),
        4278 => Some((SHADOWFANG, shadowfang::SPRINGVALE)),
        3914 => Some((SHADOWFANG, RETHILGORE)),
        4274 => Some((SHADOWFANG, FENRUS)),
        3927 => Some((SHADOWFANG, NANDOS)),
        razorfen_kraul::KEEPER => Some((razorfen_kraul::MAP, razorfen_kraul::AGATHELOS)),
        644 => Some((deadmines::MAP, deadmines::RHAHK)),
        643 => Some((deadmines::MAP, deadmines::SNEED)),
        1763 => Some((deadmines::MAP, deadmines::GILNID)),
        entry if dire_maul::tribute::guard(entry) => Some((DIRE_MAUL, dire_maul::tribute::TRIBUTE)),
        11501 => Some((DIRE_MAUL, KING_GORDOK)),
        7800 => Some((GNOMEREGAN, THERMAPLUGG)),
        4857 => Some((ULDAMAN, uldaman::KEEPERS)),
        2748 => Some((ULDAMAN, ARCHAEDAS)),
        5710 => Some((TEMPLE, sunken_temple::JAMMALAN)),
        5712..=5717 => Some((TEMPLE, PROTECTORS)),
        11489 => Some((DIRE_MAUL, TENDRIS)),
        11496 => Some((DIRE_MAUL, IMMOL_THAR)),
        12225 => Some((MARAUDON, CELEBRAS)),
        15348 => Some((509, KURINNAXX)),
        // Skeram's images share his entry but have no authored spawn.
        15263 => authored().then_some((AQ, SKERAM)),
        15509 => Some((AQ, HUHURAN)),
        15727 => Some((AQ, CTHUN)),
        15956 => Some((naxxramas::MAP, key(naxxramas::MAP, 0))),
        15953 => Some((naxxramas::MAP, key(naxxramas::MAP, 1))),
        15952 => Some((naxxramas::MAP, key(naxxramas::MAP, 2))),
        16011 => Some((naxxramas::MAP, key(naxxramas::MAP, 5))),
        16061 => Some((naxxramas::MAP, key(naxxramas::MAP, 6))),
        15931 => Some((naxxramas::MAP, key(naxxramas::MAP, 10))),
        15932 => Some((naxxramas::MAP, key(naxxramas::MAP, 11))),
        15928 => Some((naxxramas::MAP, key(naxxramas::MAP, 12))),
        15954 => Some((naxxramas::MAP, naxxramas::NOTH)),
        naxxramas::sapphiron::ENTRY => Some((naxxramas::MAP, naxxramas::sapphiron::ID)),
        naxxramas::gothik::ENTRY => Some((naxxramas::MAP, naxxramas::gothik::ID)),
        naxxramas::HEIGAN_ENTRY => Some((naxxramas::MAP, naxxramas::HEIGAN)),
        15114 => Some((zulgurub::MAP, zulgurub::GAHZRANKA)),
        16062..=16065 => Some((naxxramas::MAP, naxxramas::horsemen::ID)),
        naxxramas::patchwerk::ENTRY => Some((naxxramas::MAP, naxxramas::patchwerk::ID)),
        _ => scholomance::encounter(entry)
            .map(|id| (scholomance::MAP, id))
            .or_else(|| wailing_caverns::encounter(entry).map(|id| (wailing_caverns::MAP, id)))
            .or_else(|| zulgurub::encounter(entry).map(|id| (zulgurub::MAP, id))),
    }
}

fn player_arrived(ctx: &ReducerContext, guid: u64) {
    let unit = ctx.db.game_world_entity().guid().find(guid);
    dire_maul::arrived(ctx, guid, unit.as_ref());
    if let Some(player) = unit.filter(|u| {
        u.map_id == scholomance::MAP
            && u.instance_id != 0
            && crate::instance::run_is_live(ctx, u.instance_id, scholomance::MAP)
    }) {
        scholomance::restore(ctx, &player);
    }
}

crate::game_hook!(on_login, fn dungeon_login(ctx, payload) {
    player_arrived(ctx, payload.character_guid);
});

crate::game_hook!(on_character_relocated, fn dungeon_relocation(ctx, payload) {
    player_arrived(ctx, payload.character_guid);
});

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let instance = death.instance_id;
    if instance == 0 {
        return;
    }
    use crate::game_instance;
    if ctx
        .db
        .game_instance()
        .instance_id()
        .find(instance)
        .is_some_and(|run| !script_enabled(ctx, run.map_id))
    {
        return;
    }
    progress::died(ctx, death);
    blackrock_spire::stadium::died(ctx, death);
    if death.entry == 15589 {
        temple::eye_died(ctx, instance);
    }
    if matches!(death.entry, 15263 | 15589 | 15727) {
        temple::forget(ctx, death.creature_guid);
    }
    if death.entry == 8580 && crate::instance::run_is_live(ctx, instance, TEMPLE) {
        return sunken_temple::unlock_idol(ctx, instance);
    }
    if death.entry == 8497 && crate::instance::run_is_live(ctx, instance, TEMPLE) {
        return sunken_temple::hakkar::suppressor_died(ctx, instance, death.creature_guid);
    }
    if matches!(death.entry, 8440 | 8443) && crate::instance::run_is_live(ctx, instance, TEMPLE) {
        return sunken_temple::hakkar::open_doors(ctx, instance);
    }
    if matches!(death.entry, grubbis::EMI | 7361) {
        return grubbis::died(ctx, death);
    }
    if death.entry == 3678 {
        return wailing_caverns::escort::died(ctx, death.creature_guid);
    }
    if matches!(death.entry, 4508 | 8516) {
        return razorfen::died(ctx, death.creature_guid);
    }
    if death.entry == 13282 && crate::instance::run_is_live(ctx, instance, MARAUDON) {
        return maraudon::reset(ctx, death.creature_guid);
    }
    if matches!(death.entry, 10601 | 10602) {
        blackrock_spire::urok::died(ctx, death.creature_guid);
    }
    if death.entry == 9819 && crate::instance::run_is_live(ctx, instance, blackrock_spire::MAP) {
        return blackrock_spire::rooms::remove_guard(ctx, instance, death.creature_guid);
    }
    if death.entry == 9499 {
        return super::blackrock_depths::bar::plugger_died(ctx, death);
    }
    if death.entry == 11831 {
        zulgurub::creatures::doctor_died(ctx, death);
        return;
    }
    if matches!(
        death.entry,
        scholomance::UNSTABLE_CORPSE | scholomance::JANDICE
    ) {
        return scholomance::death_cast(ctx, death);
    }
    let Some((map, id)) = death_event(death.entry, || {
        ctx.db
            .game_creature_spawn()
            .guid()
            .find(death.creature_guid)
            .is_some_and(|s| s.source_guid != 0)
    }) else {
        return;
    };
    if !crate::instance::run_is_live(ctx, instance, map) {
        return;
    }
    let Some(boss) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    match id {
        naxxramas::sapphiron::ID => naxxramas::sapphiron::died(ctx, &boss),
        naxxramas::gothik::ID => naxxramas::gothik::died(ctx, &boss),
        naxxramas::horsemen::ID => naxxramas::horsemen::died(ctx, &boss),
        naxxramas::patchwerk::ID => naxxramas::patchwerk::died(ctx, &boss),
        _ if map == naxxramas::MAP => naxxramas::died(ctx, &boss, id),
        _ if map == blackrock_spire::MAP => blackrock_spire::halycon_died(ctx, boss),
        _ if map == wailing_caverns::MAP => wailing_caverns::died(ctx, &boss, id),
        _ if map == zulgurub::MAP => zulgurub::died(ctx, &boss, id),
        KURINNAXX => {
            upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 3);
            ruins::load_squad(ctx, instance);
        }
        blackfathom::AQUANIS => upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 3),
        scarlet_monastery::PAIR => scarlet_monastery::died(ctx, &boss),
        razorfen_kraul::AGATHELOS => razorfen_kraul::died(ctx, &boss),
        _ if map == SHADOWFANG => shadowfang::died(ctx, &boss, id),
        _ if map == scholomance::MAP => scholomance::died(ctx, &boss, id),
        _ if map == deadmines::MAP => deadmines::died(ctx, &boss, id),
        dire_maul::tribute::TRIBUTE => dire_maul::tribute::died(ctx, boss),
        TENDRIS => dire_maul::tendris_died(ctx, &boss, death.killer_guid),
        KING_GORDOK => dire_maul::king_died(ctx, &boss),
        uldaman::KEEPERS => uldaman::next_keeper(ctx, &boss),
        THERMAPLUGG | ARCHAEDAS => fight(ctx, &boss, id, ENCOUNTER_DONE),
        PROTECTORS => release_priests(ctx, &boss),
        sunken_temple::JAMMALAN => sunken_temple::release_dragons(ctx, &boss),
        IMMOL_THAR => {
            upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0);
            if let Some(prince) = living(ctx, &boss, 11486) {
                dialogue::say_by_guid(ctx, prince.guid, 9407);
                remove_immunity(ctx, prince.guid);
                if let Err(error) = apply_relay_faction(ctx, prince.guid, 14, false) {
                    spacetimedb::log::warn!("Tortheldrin in instance {instance}: {error}");
                }
            }
        }
        CELEBRAS => {
            upsert_state_row(ctx, instance, CELEBRAS, ENCOUNTER_DONE, 0);
            // Wake the dormant copy through the normal population path.
            let spawns = ctx.db.game_creature_spawn();
            for mut spawn in spawns.by_entry_map().filter((13716u32, MARAUDON)) {
                if spawn.instance_id == instance
                    && ctx.db.game_world_entity().guid().find(spawn.guid).is_none()
                {
                    spawn.respawn_at = crate::time::now(ctx);
                    spawns.guid().update(spawn);
                }
            }
        }
        CTHUN => upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0),
        SKERAM | HUHURAN => {
            if id == SKERAM {
                dialogue::say_by_guid(ctx, boss.guid, 11447);
            }
            upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0);
            set_object(ctx, &boss, if id == SKERAM { 180636 } else { 180634 }, true);
        }
        _ => unreachable!(),
    }
}

/// A scripted approach with a new evade destination for this life only.
pub(crate) fn approach_home(
    ctx: &ReducerContext,
    guid: u64,
    home: (f32, f32, f32),
    facing: f32,
    first: (f32, f32, f32),
    pathfinding: bool,
) {
    use crate::creatures::eventai::{self, HomePose, HomePosition, MovementOperation};
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(HomePosition::Provided(HomePose {
            x: home.0.to_bits(),
            y: home.1.to_bits(),
            z: home.2.to_bits(),
            facing: facing.to_bits(),
        })),
    );
    approach_point(ctx, guid, first, pathfinding, 0);
}

pub(crate) fn approach_point(
    ctx: &ReducerContext,
    guid: u64,
    to: (f32, f32, f32),
    pathfinding: bool,
    point: u32,
) {
    let leg = crate::creatures::leg::ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding,
        inform_point: Some(point),
    };
    if let Err(error) = leg.start(ctx, guid) {
        spacetimedb::log::warn!("Approach for {guid}: {error}");
    }
}

pub(crate) fn face(ctx: &ReducerContext, guid: u64, facing: f32) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        crate::creatures::leg::face(ctx, &mut unit, facing);
        let _ = unit.update(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(id: u32, state: u8) -> Vec<(u32, bool)> {
        let mut result = Vec::new();
        fight_objects(id, state, |entry, active| result.push((entry, active)));
        result
    }

    #[test]
    fn wing_deaths_cover_the_thirteen_frostwyrm_requirements() {
        let entries = [
            15956, 15953, 15952, 15954, 15936, 16011, 16061, 16060, 16062, 16028, 15931, 15932,
            15928,
        ];
        for (field, entry) in (0..).zip(entries) {
            assert_eq!(
                death_event(entry, || true),
                Some((naxxramas::MAP, key(naxxramas::MAP, field)))
            );
        }
        for rider in 16063..=16065 {
            assert_eq!(death_event(rider, || true), death_event(16062, || true));
        }
    }

    #[test]
    fn slaughter_square_restores_both_ports_from_the_crystal_field() {
        assert_eq!(gate(329, 175373), Some(key(329, 6)));
        assert_eq!(gate(329, 175374), Some(key(329, 6)));
        assert_eq!(gate(329, 175358), None);
    }

    #[test]
    fn shadowfang_restores_each_door_from_its_own_boss() {
        for (entry, door) in [(4274, 18972), (3927, 18971)] {
            assert_eq!(
                death_event(entry, || false),
                gate(SHADOWFANG, door).map(|id| (SHADOWFANG, id))
            );
        }
        assert_eq!(gate(SHADOWFANG, 18895), Some(key(SHADOWFANG, 1)));
        assert_ne!(gate(SHADOWFANG, 18972), gate(SHADOWFANG, 18971));
    }

    #[test]
    fn thermaplugg_resets_all_six_faces_on_both_exits() {
        assert_eq!(
            changes(THERMAPLUGG, ENCOUNTER_IN_PROGRESS),
            [(142207, false), (142209, true)]
        );
        for state in [ENCOUNTER_FAILED, ENCOUNTER_DONE] {
            let objects = changes(THERMAPLUGG, state);
            assert_eq!(objects.len(), 7);
            assert!(objects.contains(&(142207, true)));
            for face in 142208..=142213 {
                assert!(objects.contains(&(face, false)));
            }
        }
    }

    #[test]
    fn archaedas_wipe_reopens_only_the_entrance() {
        assert_eq!(changes(ARCHAEDAS, ENCOUNTER_IN_PROGRESS), [(141869, false)]);
        assert_eq!(changes(ARCHAEDAS, ENCOUNTER_FAILED), [(141869, true)]);
        assert_eq!(
            changes(ARCHAEDAS, ENCOUNTER_DONE),
            [(141869, true), (124369, true)]
        );
        assert_eq!(gate(ULDAMAN, 124369), Some(ARCHAEDAS));
        assert_eq!(entrance(ULDAMAN, 124369), None);
    }

    #[test]
    fn any_living_protector_keeps_the_priests_immune() {
        for survivor in 5712..=5717 {
            assert!(!last_protector(|entry| entry == survivor));
        }
        assert!(last_protector(|entry| matches!(entry, 5710 | 5711)));
        assert_eq!(gate(TEMPLE, 149431), Some(PROTECTORS));
    }

    #[test]
    fn dire_maul_north_counts_the_observer_and_moldar_but_not_the_king() {
        assert_eq!(
            death_event(14326, || true),
            Some((DIRE_MAUL, dire_maul::tribute::TRIBUTE))
        );
        assert_eq!(death_event(11501, || true), Some((DIRE_MAUL, KING_GORDOK)));
        assert_eq!(death_event(14324, || true), death_event(14326, || true));
        assert_eq!(death_event(14353, || true), None);
    }

    #[test]
    fn only_immol_thar_releases_the_prince_in_dire_maul() {
        assert_eq!(death_event(11489, || true), Some((DIRE_MAUL, TENDRIS)));
        assert_eq!(death_event(11496, || true), Some((DIRE_MAUL, IMMOL_THAR)));
        for entry in [11486, 11466, 11492] {
            assert_eq!(death_event(entry, || true), None);
        }
        // The prince's temporary faction and immunity overrides expire on respawn.
        assert!(!hidden_by(DIRE_MAUL, 11486, |_| true));
    }

    #[test]
    fn redeemed_celebras_waits_for_the_cursed_form() {
        assert!(hidden_by(MARAUDON, 13716, |_| false));
        assert!(!hidden_by(MARAUDON, 13716, |id| id == CELEBRAS));
        assert!(!hidden_by(MARAUDON, 12225, |_| false));
        assert!(!hidden_by(DIRE_MAUL, 13716, |_| false));
    }

    #[test]
    fn only_the_true_prophet_suppresses_sentinel_and_eradicator_respawns() {
        assert_eq!(death_event(15263, || false), None);
        assert_eq!(death_event(15263, || true), Some((AQ, SKERAM)));
        assert_eq!(gate(AQ, 180636), Some(SKERAM));
        for entry in [15262, 15264] {
            assert!(!hidden_by(AQ, entry, |_| false));
            assert!(hidden_by(AQ, entry, |id| id == SKERAM));
            assert!(!hidden_by(AQ, entry, |id| id == HUHURAN));
        }
        assert!(!hidden_by(AQ, 15263, |_| true));
    }

    #[test]
    fn huhuran_opens_only_the_twin_entrance() {
        assert_eq!(death_event(15509, || false), Some((AQ, HUHURAN)));
        assert_eq!(gate(AQ, 180634), Some(HUHURAN));
        assert_eq!(gate(AQ, 180635), Some(key(AQ, 4)));
        assert_ne!(gate(AQ, 180635), Some(HUHURAN));
        assert_eq!(gate(TEMPLE, 180634), None);
    }
}
