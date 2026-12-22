//! vmangos Spell::EffectDummy, Spell::EffectScriptEffect and per-hit SpellScript hooks.
mod custom;
#[cfg(test)]
mod exceptions_tests;
mod holiday;
mod summon;
pub(super) use summon::destination;
mod threat;

use lyracore_protocol::codec::ExecuteLog;
use lyracore_shared::packing::power_type;
use lyracore_shared::spell::taxonomy::{A_FLAG, E_DAMAGE, E_RESURRECT, E_SCRIPTED, E_TRIGGER};
use spacetimedb::{log, ReducerContext};

use super::resolve::{apply_spell_auras, cast_trigger_request, CastRequest};
use crate::conformance_rolls::{draw, RollStream};
use crate::spell::{delayed_script::SpellAction, rolls::integer_candidate, SpellCastEventKind};
use crate::{game_world_entity, SpellCastEvent, SpellEffect, WorldEntity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Continue,
    Custom(custom::Effect),
    ActivateBombFace,
    CaptureGrark,
    DimensionalPortal,
    SandTrap,
    ManaFiends,
    Viscidus,
    ConjureRift,
    HarvestEgg,
    DespawnTentacles,
    WidowsEmbrace,
    HakkarPowerDown,
    Delayed(SpellAction),
    Nothing,
    Cast(u32),
    SelfCast(u32),
    ExtraSelfCast(u32),
    TargetSelfCast(u32),
    TargetCasts(&'static [u32]),
    TeleportGroup,
    Despawn(u32),
    Transform(u32),
    Reindeer,
    BattleTank,
    Snowball,
    Wondervolt,
    Summon(summon::Summon),
    DrainMana,
    Polly,
    MergeOozes,
    DragonMarks,
    Valentine,
    ValentineTimer(u32),
    ValentineEnd,
    Bracelet,
    CupidsDart,
    SilithusFlagClick,
    TowerCapture,
    TowerCredit,
    Snufflenose,
    Muglash,
    CrystalPrison,
    ResetThreat(Option<u32>),
    ArcaneVacuum,
    DreamFog,
    RandomAggro,
    Chains,
    Tesla { aura: u32, chain: u32 },
    ExtraCast(u32),
    Clear(&'static [u32]),
    Reverse(u32),
    ItemCast(u32),
    ItemSelfCast(u32),
    ConsumeStack(u32),
    GrowTarget,
    SelfAura(u32),
    Kalimdor,
    Emote(Participant, u32),
    DirectSound(u32),
    RestoreCaster,
    RestoreRas,
    TrickOrTreat,
    StartSelfCast(Participant, u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Participant {
    Caster,
    Target,
}

/// Each draw includes both endpoints. The Gadgetzan failure branch takes a second draw.
#[expect(
    clippy::too_many_lines,
    reason = "Keep script outcome selection together by spell ID"
)]
fn outcome(
    spell: u32,
    kind: u8,
    index: u8,
    has_item: bool,
    shifted: impl FnOnce() -> bool,
    player_gender: impl Fn(Participant) -> Option<u8>,
    mut roll: impl FnMut(u32) -> u32,
) -> Outcome {
    use custom::{Effect, HealthBuff};
    use Outcome::*;
    match (spell, kind, index) {
        (24693, E_SCRIPTED, 0) => HakkarPowerDown,
        (9009, E_SCRIPTED, 0) => Delayed(SpellAction::Dynamite(9002 + roll(2))),
        (28697, E_SCRIPTED, 0) => Delayed(SpellAction::Forgiveness),
        (16031, E_SCRIPTED, 1) => Summon(summon::Summon::Wild(10290, Some(0))),
        (14814, E_SCRIPTED, 0) => Summon(summon::Summon::Object(165578)),
        (14250, E_SCRIPTED, 0) => CaptureGrark,
        (6700, E_SCRIPTED, 0) => DimensionalPortal,
        (11511 | 11795, E_SCRIPTED, 0) => ActivateBombFace,
        (26524, E_SCRIPTED, 0) => SandTrap,
        (28560, E_SCRIPTED, 0) => TargetSelfCast(28561),
        (25684, E_SCRIPTED, 0) => ManaFiends,
        (25813, E_SCRIPTED, 0) => ConjureRift,
        (25865..=25884 | 25938 | 26002 | 26003 | 27934, E_SCRIPTED, 0)
        | (25904, lyracore_shared::spell::taxonomy::E_TELEPORT_UNITS, 0) => Viscidus,
        (5166, E_SCRIPTED, 1 | 2) => HarvestEgg,
        (5229, E_SCRIPTED, 1) => Custom(Effect::Enrage),
        (12162, E_SCRIPTED, 0) => Custom(Effect::DeepWounds(1)),
        (12850, E_SCRIPTED, 0) => Custom(Effect::DeepWounds(2)),
        (12868, E_SCRIPTED, 0) => Custom(Effect::DeepWounds(3)),
        (12975, E_SCRIPTED, 0) => Custom(Effect::Health(HealthBuff::LastStand)),
        (23725, E_SCRIPTED, 0) => Custom(Effect::Health(HealthBuff::GiftOfLife)),
        (20572, E_SCRIPTED, _) => Custom(Effect::BloodFury),
        (20554 | 26296 | 26297, E_SCRIPTED, _) => Custom(Effect::Berserking),
        (19593, E_SCRIPTED, 0) => Custom(Effect::EggExplosion),
        (19593, E_SCRIPTED, 1) => Summon(summon::Summon::Wild(15964, None)),
        (26399, E_SCRIPTED, _) => DespawnTentacles,
        (28732, E_SCRIPTED, 1) => WidowsEmbrace,
        (18955 | 18993, E_SCRIPTED, _) => Clear(&[18953]),
        (26879, E_SCRIPTED, _) => Clear(&[26869]),
        (26899, E_SCRIPTED, _) => Bracelet,
        (27662, E_SCRIPTED, 0) => CupidsDart,
        (29518, E_SCRIPTED, _) => SilithusFlagClick,
        (8283, E_SCRIPTED, 0) => Snufflenose,
        (20863, E_SCRIPTED, 0) => Muglash,
        (23019, E_SCRIPTED, 0) => CrystalPrison,
        (32061, E_SCRIPTED, 0) => {
            if player_gender(Participant::Caster).is_some() {
                TowerCredit
            } else {
                Nothing
            }
        }
        (30882, E_SCRIPTED, 0) => TowerCapture,
        (31929, E_SCRIPTED, 1) => {
            if player_gender(Participant::Target).is_some() {
                TargetSelfCast(32061)
            } else {
                Nothing
            }
        }
        (25860, E_SCRIPTED, _) => Reindeer,
        (26656, E_SCRIPTED, _) => BattleTank,
        (21343, E_SCRIPTED, _) => Snowball,
        (26275, E_SCRIPTED, 0) => Wondervolt,
        (25671 | 25755, E_SCRIPTED, 0) => DrainMana,
        (23185 | 25044, E_SCRIPTED, _) => DragonMarks,
        (26923 | 26663 | 27541 | 27547..=27550, E_SCRIPTED, _) => Valentine,
        (27654, E_SCRIPTED, _) => ValentineTimer(27741),
        (26870, E_SCRIPTED, _) => ValentineTimer(26869),
        (27657, E_SCRIPTED, _) => ValentineEnd,
        (9204, E_SCRIPTED, 0) | (10101, E_SCRIPTED, 2) => ResetThreat(None),
        (17950, E_SCRIPTED, 0) => ResetThreat(Some(
            [17863, 17939, 17943, 17944, 17946, 17948][roll(5) as usize],
        )),
        (21147, E_SCRIPTED, 0) => ResetThreat(Some(21150)),
        (21150, E_SCRIPTED, 0) => ArcaneVacuum,
        (24781, E_SCRIPTED, 0) => DreamFog,
        (25680, E_SCRIPTED, 0) => RandomAggro,
        (28408, E_SCRIPTED, 0) => Chains,
        (28098, E_SCRIPTED, 0) => Tesla {
            aura: 28097,
            chain: 28096,
        },
        (28110, E_SCRIPTED, 0) => Tesla {
            aura: 28109,
            chain: 28111,
        },
        (23777, E_SCRIPTED, 0) => RestoreCaster,
        (17190, E_SCRIPTED, 0) => RestoreRas,
        (6655, E_SCRIPTED, 0) => Emote(Participant::Target, 2),
        (25716, E_SCRIPTED, 0) => Emote(Participant::Caster, 2),
        (17512 | 24751 | 17009, E_SCRIPTED, 0) if player_gender(Participant::Target).is_none() => {
            Nothing
        }
        (17512, E_SCRIPTED, 0) => Emote(Participant::Target, 10),
        (24751, E_SCRIPTED, 0) => TrickOrTreat,
        (24714, E_SCRIPTED, 0) if player_gender(Participant::Caster).is_none() => Nothing,
        (28091, E_SCRIPTED, 0) => StartSelfCast(Participant::Caster, 17680),
        (28345, E_SCRIPTED, 0) => TargetSelfCast(28281),
        (29710, E_SCRIPTED, 0) if player_gender(Participant::Target).is_some() => {
            StartSelfCast(Participant::Target, [29705, 29726, 29727][roll(2) as usize])
        }
        (17009, E_SCRIPTED, 0) => {
            Cast([16707, 16708, 16709, 16711, 16712, 16713, 16716][roll(6) as usize])
        }
        (28414, E_SCRIPTED, 0) if player_gender(Participant::Caster).is_some() => DirectSound(
            [
                8906, 8907, 8908, 8920, 8921, 8922, 8923, 8924, 8925, 8926, 8927, 8928,
            ][roll(11) as usize],
        ),
        (29421, E_TRIGGER, 0) if roll(99) >= 10 => Nothing,
        (23427, A_FLAG, 0) => TargetCasts(&[23426, 23426]),
        (23424, E_SCRIPTED, 0) => SelfCast([23419, 23420, 23422, 23423][roll(3) as usize]),
        (26137, E_SCRIPTED, 0) => TargetSelfCast(if roll(1) == 0 { 26136 } else { 26009 }),
        (17271 | 8856, E_SCRIPTED, 0)
            if !has_item && player_gender(Participant::Caster).is_none() =>
        {
            Nothing
        }
        (17271, E_SCRIPTED, 0) => SelfCast(17269 + roll(1)),
        (8856, E_SCRIPTED, 0) => SelfCast(if roll(4) == 0 { 8854 } else { 8855 }),
        (19411, E_SCRIPTED, 0) => TargetSelfCast(20494),
        (20474, E_SCRIPTED, 0) => TargetSelfCast(20495),
        (27687, E_SCRIPTED, 0) => TargetCasts(&[27690, 27691, 27692, 27693]),
        (27695, E_SCRIPTED, 0) => TargetCasts(&[27696, 27697, 27698, 27699]),
        (24933, E_DAMAGE, 0) => ExtraCast(27766),
        (25754 | 26559, E_SCRIPTED, 0) => Cast(25671),
        (25676 | 26457, E_SCRIPTED, 0) => Cast(25755),
        (25671 | 25755, E_SCRIPTED, 1) => Reverse(26639),
        (24731, E_SCRIPTED, 0) if player_gender(Participant::Caster).is_some() => Reverse(24742),
        (24742, E_SCRIPTED, 0) => Clear(&[24754]),
        (23645, E_SCRIPTED, 0) => Clear(&[23170]),
        (30132, E_SCRIPTED, 1) if player_gender(Participant::Target).is_some() => {
            Clear(&[31800, 28522])
        }
        (27686, E_SCRIPTED, 0) => TeleportGroup,
        (29182, E_SCRIPTED, 0) if player_gender(Participant::Target).is_some() => {
            TargetSelfCast(29181)
        }
        (29188, E_SCRIPTED, 0) if player_gender(Participant::Target).is_some() => {
            TargetSelfCast(29190)
        }
        // vMaNGOS casts 29296, an Aura that casts this flag quest after two seconds. The attunement
        // to Naxxramas has to come with the turn-in, which cannot be repeated.
        (28006, E_SCRIPTED, 0) if player_gender(Participant::Target).is_some() => Cast(29294),
        // Each effect gets its own inclusive roll. On zero, run the ordinary trigger.
        (15712, E_TRIGGER, 1) if roll(30) != 0 => Nothing,
        (15712, E_TRIGGER, 2) | (6410, E_TRIGGER, 1) if roll(10) != 0 => Nothing,
        (8063 | 8213 | 16589, E_SCRIPTED, 0) => {
            let Some(gender) = player_gender(Participant::Caster) else {
                return Nothing;
            };
            SelfCast(match spell {
                8063 => [8064, 8065, 8066, 8067, 8068, 8070][roll(5) as usize],
                // Build 5875 offers only ninja and pirate.
                8213 => 8219 + 2 * roll(1) + u32::from(gender != 0),
                _ => match roll(9) {
                    0..=1 => 16595,
                    2..=3 => 16593,
                    _ => 16591,
                },
            })
        }
        (24930, E_SCRIPTED, _) => SelfCast(24924 + roll(3)),
        (26678, E_SCRIPTED, _) => {
            SelfCast([26668, 26670, 26671, 26672, 26673, 26674, 26675, 26676][roll(7) as usize])
        }
        (26004, E_SCRIPTED, _) => TargetSelfCast(26005),
        (26218, E_SCRIPTED, _) => match player_gender(Participant::Target) {
            Some(_) => Cast(26207 - roll(1)),
            None => Nothing,
        },
        (8897, E_SCRIPTED, _) => Cast(8893),
        (28352, E_SCRIPTED, _) => Cast(28342),
        (29284, E_SCRIPTED, 0) => Cast(24575),
        (29286, E_SCRIPTED, 0) => Cast(26464),
        (24590, E_SCRIPTED, _) => ConsumeStack(24575),
        (24660, E_SCRIPTED, _) => ConsumeStack(24659),
        (26465, E_SCRIPTED, _) => ConsumeStack(26464),
        (8342, E_RESURRECT, 0) if roll(99) < 67 => ItemSelfCast(8338),
        (22999, E_RESURRECT, 0) if roll(99) < 50 => ItemSelfCast(23055),
        (23442, _, 0) => match roll(119) {
            0..=69 => Continue,
            70..=99 => ExtraSelfCast(23445),
            _ => ExtraSelfCast(23449),
        },
        (8344, E_SCRIPTED, _) => match roll(2) {
            0 => Cast(8345),
            1 => Cast(8346),
            _ => TargetSelfCast(8599),
        },
        (13006, E_SCRIPTED, _) => match roll(99) {
            // Party areas centre on the user. A hostile explicit target would fail the ally gate.
            0..=4 => SelfCast(13004),
            5..=9 => SelfCast(13010),
            10..=11 => GrowTarget,
            12..=13 => SelfAura(13010),
            14..=15 => SelfAura(13004),
            _ => Cast(13003),
        },
        (13180, E_SCRIPTED, _) => match roll(5) {
            0 => Nothing,
            1 if shifted() => Nothing,
            1 => Reverse(13181),
            _ => Cast(13181),
        },
        (13120, E_SCRIPTED, _) => match roll(99) {
            0..=9 => Cast(16566),
            10..=19 => Cast(13119),
            _ => Cast(13099),
        },
        (14537, E_SCRIPTED, _) => match roll(99) {
            0..=24 => ItemCast(11921),
            25..=49 => ItemCast(13322),
            50..=69 => ItemCast(21179),
            70..=76 => ItemCast(13323),
            77..=79 => ItemSelfCast(13323),
            80..=94 => ItemCast(25189),
            _ => ItemSelfCast(14642),
        },
        (23074..=23076 | 23133 | 23134, E_SCRIPTED, _) if !has_item => Nothing,
        (23074, E_SCRIPTED, _) => ItemSelfCast(19804),
        (23075, E_SCRIPTED, _) => ItemSelfCast(12749),
        (23076, E_SCRIPTED, _) => ItemSelfCast(4073),
        (23133, E_SCRIPTED, _) => ItemSelfCast(13166),
        (23134, E_SCRIPTED, _) if roll(99) < 10 => Reverse(13261),
        (23134, E_SCRIPTED, _) => ItemSelfCast(13258),
        (23448, E_SCRIPTED, _) => match roll(119) {
            0..=19 => SelfCast(23444),
            20..=99 => SelfCast(23445),
            _ => Nothing,
        },
        (23453, E_SCRIPTED, _) => match roll(99) {
            0..=49 => SelfCast(23441),
            _ if roll(99) < 50 => SelfCast(23446),
            _ => Kalimdor,
        },
        (_, E_SCRIPTED, 0) => summon::child(spell).map_or(Continue, Summon),
        _ => Continue,
    }
}

// Evaluate conditions on the hit unit after earlier effects have landed. Only scripts
// that inspect a unit or one of its auras pay for the corresponding indexed lookup.
fn conditional(
    spell: u32,
    index: u8,
    unit: impl FnOnce() -> Option<WorldEntity>,
    has_aura: impl Fn(u32) -> bool,
    roll: impl FnOnce(u32) -> u32,
) -> Outcome {
    use Outcome::*;
    match (spell, index) {
        (9976 | 16032 | 11885..=11889 | 12699 | 15998 | 18954 | 19614 | 7671, _) => {
            let Some(target) = unit().filter(|u| !u.is_player()) else {
                return Nothing;
            };
            match spell {
                9976 => Polly,
                16032 => MergeOozes,
                15998 | 18954 | 19614 => Despawn(0),
                7671 => match target.entry {
                    1891 | 1893 | 1895 | 3528 | 3530 | 3532 => Transform(target.entry + 1),
                    1892 | 1894 | 1896 | 3529 | 3531 | 3533 => Transform(target.entry - 1),
                    _ => Nothing,
                },
                _ if target.dead => Despawn(1000),
                _ => Nothing,
            }
        }
        (24714 | 24717..=24720 | 24737, 0) => {
            unit().map_or(Nothing, |target| disguise(spell, &target, roll))
        }
        (3360, 0) => match unit() {
            Some(target) if gender(&target) == 0 => Cast(10651),
            Some(_) => Cast(10653),
            None => Nothing,
        },
        (24150, 0) => Cast(if has_aura(25187) { 25191 } else { 25190 }),
        (22539 | 22985, 1) | (22972 | 22975..=22984, 2) => {
            if unit().is_some_and(|u| !u.dead) && !has_aura(22683) {
                Cast(22682)
            } else {
                Nothing
            }
        }
        (24324, 0) => {
            if unit().is_some_and(|u| !u.dead) {
                Reverse(if has_aura(24321) { 24323 } else { 24322 })
            } else {
                Nothing
            }
        }
        (29201, 0) => match unit().map(|u| u.class()) {
            // Loatheb uses the druid version for priests too.
            Some(5 | 11) => Cast(29194),
            Some(2) => Cast(29196),
            Some(7) => Cast(29198),
            _ => Nothing,
        },
        (26626, 0) => match unit().map(|u| u.power_type()) {
            Some(power_type::MANA) => Cast(25779),
            _ => Nothing,
        },
        (27798, 0) => match unit().map(|u| u.power_type()) {
            Some(power_type::RAGE) => TargetSelfCast(27783),
            Some(power_type::ENERGY) => TargetSelfCast(27784),
            Some(power_type::MANA) => TargetSelfCast(27782),
            _ => Nothing,
        },
        (24194 | 24195, 0) => match (spell, unit().filter(|u| u.is_player()).map(|u| u.race())) {
            (24194, Some(1)) => SelfCast(24105),
            (24194, Some(3)) => SelfCast(24107),
            (24194, Some(4)) => SelfCast(24108),
            (24194, Some(7)) => SelfCast(24106),
            (24195, Some(2)) => SelfCast(24104),
            (24195, Some(5)) => SelfCast(24103),
            (24195, Some(6)) => SelfCast(24102),
            (24195, Some(8)) => SelfCast(24101),
            _ => Nothing,
        },
        _ => Continue,
    }
}

fn gender(unit: &WorldEntity) -> u8 {
    lyracore_shared::packing::unpack4(unit.unit_bytes_0).2
}

// Trick uses the target's gender but disguises its caster. Hallowed Wands
// disguise the target and have a different ordering and no critter outcome.
fn disguise(spell: u32, target: &WorldEntity, roll: impl FnOnce(u32) -> u32) -> Outcome {
    let [pirate, ninja, leper, ghost] = if gender(target) == 0 {
        [24708, 24711, 24712, 24735]
    } else {
        [24709, 24710, 24713, 24736]
    };
    if spell == 24714 {
        return Outcome::SelfCast(
            [pirate, ninja, leper, ghost, 24723, 24732, 24740, 24753][roll(7) as usize],
        );
    }
    if !target.is_player()
        || target.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
    {
        return Outcome::Nothing;
    }
    Outcome::Cast(match spell {
        24717 => pirate,
        24718 => ninja,
        24719 => leper,
        24737 => ghost,
        24720 => [pirate, ninja, leper, 24723, 24732, ghost, 24740][roll(6) as usize],
        _ => return Outcome::Continue,
    })
}

fn mount_spells(ctx: &ReducerContext, rider: u64) -> Vec<u32> {
    crate::spell::auras_on(ctx, rider)
        .filter(|a| a.eff_kind == crate::spell::A_MOUNTED)
        .map(|a| a.spell_id)
        .collect()
}

// MapEntry::IsMountAllowed excludes dungeons and raids except these four maps.
fn battle_tank(map_id: u32, map_type: u32) -> u32 {
    if matches!(map_type, 1 | crate::instance::MAP_TYPE_RAID)
        && !matches!(map_id, 209 | 269 | 309 | 509)
    {
        25863
    } else {
        26655
    }
}

fn reindeer(run_rate: f32) -> u32 {
    if run_rate >= 2.0 {
        25859
    } else {
        25858
    }
}

fn candle(entry: u32, roll: impl FnOnce(u32) -> u32) -> u32 {
    match entry {
        15466 => 26624,
        15467 => [26622, 26623, 26624, 26625, 26649][roll(4) as usize],
        _ => 26636,
    }
}

// Some areas have no spell_script_target row. They still use script-area targeting.
pub(super) fn source_area(spell: u32, index: u8) -> Option<&'static [u32]> {
    match (spell, index) {
        (8913, 0 | 2) => Some(&[1200]),
        (24211, 0) => Some(&[15101]),
        (20544, 0..=2) | (26644 | 28404, 0) => Some(&[]),
        (17278, 0) => Some(&[11054]),
        (10252, 0) => Some(&[7076]),
        (10258, 0) => Some(&[10120]),
        (28441, 0) => Some(crate::encounter::dungeons::scarlet_monastery::ashbringer::REACTORS),
        (20863, 0) => Some(&[12717]),
        (28373, 0) => Some(&[16398]),
        (28732, 0) => Some(&[15953]),
        (19593, 0) | (26399, 0 | 1) => Some(&[]),
        _ => None,
    }
}

// Collecting Fallout picks one trigger for the whole cast, before iterating hit units.
pub(super) fn selected_effect(spell: u32, roll: impl FnOnce(u32) -> u32) -> Option<u8> {
    (spell == 12709).then(|| roll(1) as u8)
}

// Elune's Candle runs once at launch, independently of the dummy effect's hit.
pub(super) fn on_cast(ctx: &ReducerContext, request: &CastRequest) {
    if request.spell_id == 27517 {
        crate::encounter::blackrock_depths::arena::challenge(ctx, request.caster_guid);
        return;
    }
    if request.spell_id != 26374 {
        return;
    }
    let entry = ctx
        .db
        .game_world_entity()
        .guid()
        .find(request.target_guid)
        .map_or(0, |u| u.entry);
    let id = candle(entry, |max| caster_roll(ctx, request.caster_guid, max));
    if let Err(err) = super::cast_triggered(
        ctx,
        request.caster_guid,
        id,
        request.level,
        request.target_guid,
    ) {
        log::info!("Elune's Candle could not cast {id}: {err}");
    }
}

pub(super) fn caster_roll(ctx: &ReducerContext, caster: u64, max: u32) -> u32 {
    loop {
        if let Some(value) = integer_candidate(draw(ctx, RollStream::Caster(caster)), max) {
            return value;
        }
    }
}

// Teleport to Razelikh uses the target's group, including other subgroups,
// but measures each member's distance from the caster.
fn teleport_group(ctx: &ReducerContext, caster: u64, target: u64) {
    let Some(group) = crate::group::active_group_of(ctx, target) else {
        return;
    };
    let entities = ctx.db.game_world_entity();
    let Some(caster) = entities.guid().find(caster) else {
        return;
    };
    let radius = 20.0 + crate::combat::reach::bounding_radius(ctx, &caster);
    for member in crate::group::members_of(ctx, group.group_id) {
        let Some(unit) = entities.guid().find(member.character_guid) else {
            continue;
        };
        if !crate::helpers::in_same_partition(&unit, caster.map_id, caster.instance_id) {
            continue;
        }
        let limit = radius + crate::combat::reach::bounding_radius(ctx, &unit);
        if crate::world::distance_sq(ctx, &unit, &caster) < limit * limit {
            if let Err(err) =
                super::cast_triggered(ctx, unit.guid, 13142, unit.level as u8, unit.guid)
            {
                log::info!("Teleport to Razelikh failed for {}: {err}", unit.guid);
            }
        }
    }
}

fn trigger_self(ctx: &ReducerContext, guid: u64, spell: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        if let Err(err) = super::cast_triggered(ctx, guid, spell, unit.level as u8, guid) {
            log::info!("self-cast {spell} by {guid} did not resolve: {err}");
        }
    }
}

fn dragon_marks(ctx: &ReducerContext, target: u64) {
    use crate::spell::control::SPELL_ATTR_NO_IMMUNITIES;
    use crate::{game_spell, game_spell_effect};

    // Both dragons check both marks, in this order.
    for (mark, child) in [(25040, 25043), (23182, 23186)] {
        if crate::spell::has_aura(ctx, target, mark) {
            trigger_self(ctx, target, child);
        }
    }

    // RemoveAurasAtMechanicImmunity removes the entire spell when any held
    // effect has the bandage mechanic, including positive bandages.
    const BANDAGE: u8 = 16;
    let bandages: Vec<_> = crate::spell::auras_on(ctx, target)
        .filter(|a| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|s| {
                    s.attributes & SPELL_ATTR_NO_IMMUNITIES == 0
                        && (s.mechanic == BANDAGE
                            || ctx
                                .db
                                .game_spell_effect()
                                .id()
                                .find(a.effect_id)
                                .is_some_and(|e| e.effect_mechanic == BANDAGE))
                })
        })
        .map(|a| a.spell_id)
        .collect();
    if !bandages.is_empty() {
        clear(ctx, target, &bandages);
    }
    crate::spell::break_stealth(ctx, target);
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(target) {
        if !unit.is_standing_up() {
            unit.unit_bytes_1 &= !0xff;
            unit.update(ctx);
            crate::spell::break_auras_on_standing(ctx, target);
        }
    }
}

fn clear(ctx: &ReducerContext, target: u64, ids: &[u32]) {
    let removed = crate::spell::auras_on(ctx, target)
        .filter(|a| ids.contains(&a.spell_id))
        .collect();
    crate::spell::shed_auras(ctx, removed);
}

// The two raid drains have fixed base points, one die side, and a 2.0 multiplier.
// Their second effect sends the visual back even if the drain found no mana.
fn drain_mana(
    ctx: &ReducerContext,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
) -> Option<ExecuteLog> {
    use crate::game_spell;
    use crate::spell::bonuses;

    let units = ctx.db.game_world_entity();
    let mut victim = units.guid().find(target)?;
    if victim.dead || victim.power_type() != power_type::MANA || effect.base_points < 0 {
        return None;
    }
    let header = ctx.db.game_spell().spell_id().find(effect.spell_id)?;
    let done = bonuses::spell_damage_done_float(
        ctx,
        &header,
        effect,
        caster,
        target,
        effect.base_points as f32,
        false,
    );
    let taken = bonuses::spell_damage_taken(ctx, &header, effect, caster, target, done, 1);
    let drained = victim.power.min(taken as u32);
    victim.spend_power(power_type::MANA, drained);
    victim.update(ctx);
    if caster != target {
        if let Some(mut source) = units.guid().find(caster) {
            source.gain_power(power_type::MANA, drained.saturating_mul(2));
            source.update(ctx);
        }
    }
    Some(ExecuteLog::PowerDrain {
        guid: target,
        amount: drained,
        power: power_type::MANA,
        multiplier: if caster == target { 0.0 } else { 2.0 },
    })
}

fn brazier_flags(flags: u32) -> u32 {
    flags | 0x10 // GO_FLAG_NO_INTERACT
}

fn lock_brazier(ctx: &ReducerContext, caster: u64, dest: Option<(f32, f32, f32)>) {
    use crate::{game_gameobject, game_gameobject_template, gameobject};
    const BRAZIER: u32 = 178247;
    let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let (x, y, z) = dest.unwrap_or_else(|| {
        let at = crate::world::position(ctx, &unit);
        (at.x, at.y, at.z)
    });
    let objects = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((BRAZIER, unit.map_id, unit.instance_id))
        .filter(|go| !go.despawned);
    let Some(object) = gameobject::nearest_object(objects, [x, y, z], 30.) else {
        return;
    };
    if let Some(template) = ctx.db.game_gameobject_template().entry().find(BRAZIER) {
        let flags = gameobject::script::flags(ctx, object.guid, template.flags);
        gameobject::script::set_flags(ctx, &object, brazier_flags(flags));
    }
}

pub(in crate::spell) fn start_self(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    let request = CastRequest::new(unit.guid, id, unit.level as u8, unit.guid);
    if let Err(err) = super::begin_cast(ctx, &request, super::CreatureSpellCasterAdmission::Living)
    {
        log::info!("self-cast {id} by {} could not start: {err:?}", unit.guid);
    }
}

pub(super) fn template_summon(
    ctx: &ReducerContext,
    e: &SpellEffect,
    (caster, original, target): (u64, u64, u64),
    cast: crate::creatures::guardian::GuardianCast,
    points: i32,
    dest: Option<(f32, f32, f32)>,
    execute: &mut Vec<ExecuteLog>,
) -> bool {
    if e.kind != E_SCRIPTED || crate::quest::smokey::explosives(e) {
        return false;
    }
    let Some(child) = summon::from_template(e) else {
        return false;
    };
    let Some(dest) = summon::destination(ctx, e, caster, target, dest) else {
        return true;
    };
    if let summon::Summon::Guardian(entry) = child {
        use crate::game_spell;
        let (Some(owner), Some(spell)) = (
            ctx.db.game_world_entity().guid().find(caster),
            ctx.db.game_spell().spell_id().find(e.spell_id),
        ) else {
            return true;
        };
        if !crate::creatures::guardian::admit_player_cast(ctx, &owner, &spell, entry, cast) {
            return true;
        }
    }
    let count = if matches!(
        child,
        summon::Summon::Guardian(_) | summon::Summon::Wild(..)
    ) {
        points.max(1)
    } else {
        1
    };
    for _ in 0..count {
        summon::place(ctx, (caster, original), cast.item, e, child, dest, execute);
    }
    true
}

/// Returns whether the outcome replaces the base effect. Everlook still teleports on malfunction.
#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::too_many_lines,
    reason = "Keep script effect handlers together by spell ID"
)]
pub(super) fn apply(
    ctx: &ReducerContext,
    e: &SpellEffect,
    (immediate, original): (u64, u64),
    target: u64,
    level: u8,
    item: Option<u64>,
    item_target: Option<u64>,
    points: i32,
    dest: Option<(f32, f32, f32)>,
    execute: &mut Vec<ExecuteLog>,
) -> bool {
    use Outcome::*;
    let caster = script_caster(e.spell_id, e.effect_index, immediate, original);
    if e.spell_id == 27517 && e.kind == E_SCRIPTED {
        crate::encounter::blackrock_depths::begin_theldren(ctx, original);
        return true;
    }
    if e.kind == E_SCRIPTED && e.effect_index == 0 && matches!(e.spell_id, 14813 | 23845) {
        summon::mug(ctx, e.spell_id, immediate, original, target);
        return true;
    }
    if e.kind == E_SCRIPTED && e.p1 == 84 {
        crate::world::unstuck(ctx, target);
        return true;
    }
    if matches!(e.spell_id, 126 | 6272 | 11403)
        && e.kind == E_SCRIPTED
        && e.p0_kind == lyracore_shared::spell::taxonomy::P_ENTRY
        && e.p0 > 0
    {
        crate::spell::charm::possessed::create(ctx, caster, e, dest);
        return true;
    }
    if e.spell_id == 3617
        && e.effect_index == 0
        && immediate == target
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(immediate)
            .is_some_and(|u| u.entry == 2675 && !u.dead)
    {
        crate::native::spell::instant_kill(ctx, immediate, target, 3617);
        crate::combat::force_creature_death(ctx, immediate);
        return true;
    }
    if e.spell_id == 13278 && e.effect_index == 1 {
        trigger_self(ctx, caster, 13493);
    }
    if e.spell_id == 12766 && e.effect_index == 1 && e.p0 > 0 {
        summon::place(
            ctx,
            (caster, original),
            item,
            e,
            summon::Summon::Wild(e.p0 as u32, None),
            dest,
            execute,
        );
        return true;
    }
    if crate::spell::winter_veil::apply(ctx, e, caster) {
        return true;
    }
    let participant_guid = |who| match who {
        Participant::Caster => caster,
        Participant::Target => target,
    };
    let result = outcome(
        e.spell_id,
        e.kind,
        e.effect_index,
        // Bending Shinbone and Test Fetid Skull check the target, mechanical summons
        // check the item that cast the spell.
        if matches!(e.spell_id, 8856 | 17271) {
            item_target.is_some()
        } else {
            item.is_some()
        },
        || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(caster)
                .is_none_or(|unit| unit.form() != 0)
        },
        |participant| {
            let guid = participant_guid(participant);
            let unit = ctx.db.game_world_entity().guid().find(guid)?;
            unit.is_player().then(|| gender(&unit))
        },
        |max| caster_roll(ctx, caster, max),
    );
    // SpellModMgr adds a dummy second effect to Summon Screecher Spirit. Our
    // import has only the summon, so attach the despawn without replacing it.
    let screecher = e.spell_id == 12699 && e.effect_index == 0;
    let result = if result == Continue && (e.kind == E_SCRIPTED || screecher) {
        conditional(
            e.spell_id,
            e.effect_index,
            || ctx.db.game_world_entity().guid().find(target),
            |id| crate::spell::has_aura(ctx, target, id),
            |max| caster_roll(ctx, caster, max),
        )
    } else {
        result
    };
    let (from, to, spell, cast_item) = match result {
        Continue => return false,
        Nothing => return !screecher,
        Custom(effect) => {
            if effect == custom::Effect::Enrage {
                effect.apply(ctx, target, target, points);
                return false;
            }
            effect.apply(ctx, caster, target, points);
            return true;
        }
        DespawnTentacles => {
            use crate::combat::{apply_hit, final_damage, Hit, HitSource};
            if let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .filter(|u| !u.dead)
            {
                let damage = final_damage(ctx, target, unit.health);
                apply_hit(
                    ctx,
                    caster,
                    target,
                    damage,
                    Hit::spell(HitSource::Triggered, 0, false),
                );
            }
            return true;
        }
        Delayed(action) => {
            action.queue(ctx, immediate, target);
            return true;
        }
        HakkarPowerDown => {
            crate::encounter::dungeons::zulgurub::power_down(ctx, immediate);
            return true;
        }
        WidowsEmbrace => {
            if let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster)
                .filter(|u| !u.dead)
            {
                if unit.is_player() {
                    crate::combat::kill_player(ctx, caster, caster);
                } else {
                    crate::combat::force_creature_death(ctx, caster);
                }
            }
            return true;
        }
        Reindeer => {
            let mounts = mount_spells(ctx, caster);
            if mounts.is_empty() {
                return true;
            }
            let rate = crate::modifiers::effective_move_speed(ctx, caster, 1.0);
            clear(ctx, caster, &mounts);
            (caster, caster, reindeer(rate), None)
        }
        BattleTank => {
            use crate::game_map;
            clear(ctx, target, &mount_spells(ctx, target));
            let Some(map) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .and_then(|u| ctx.db.game_map().id().find(u.map_id))
            else {
                return true;
            };
            (target, target, battle_tank(map.id, map.map_type), item)
        }
        Despawn(_) | Polly => {
            let delay = if let Despawn(delay) = result {
                delay
            } else {
                trigger_self(ctx, target, 9998);
                100
            };
            if let Err(err) = crate::creatures::eventai::mobility::force_despawn(ctx, target, delay)
            {
                log::info!("spell {} could not despawn {target}: {err}", e.spell_id);
            }
            return !screecher;
        }
        Transform(entry) => {
            if let Err(err) = crate::creatures::presentation::update_entry(ctx, target, entry) {
                log::info!("Pyrewood transformation of {target} failed: {err}");
            }
            return true;
        }
        DragonMarks => {
            dragon_marks(ctx, target);
            return true;
        }
        Wondervolt => {
            holiday::wondervolt(ctx, caster, target, dest);
            return true;
        }
        DimensionalPortal => {
            return crate::encounter::dungeons::shadowfang::portal(ctx, target);
        }
        CaptureGrark => return crate::creatures::grark::capture(ctx, target),
        ActivateBombFace => {
            return crate::encounter::dungeons::thermaplugg::activate(ctx, target);
        }
        SandTrap => {
            summon::sand_trap(ctx, caster, e, execute);
            return true;
        }
        ConjureRift => return crate::creatures::remulos::conjure_rift(ctx, caster),
        Viscidus => return crate::creatures::viscidus::effect(ctx, caster, e.spell_id),
        ManaFiends => {
            summon::mana_fiends(ctx, caster);
            return false;
        }
        HarvestEgg => {
            summon::harvest_egg(ctx, caster, e, execute);
            return true;
        }
        Summon(child) => {
            summon::place(ctx, (caster, original), item, e, child, dest, execute);
            return true;
        }
        MergeOozes => {
            summon::merge_oozes(ctx, caster, target);
            return true;
        }
        DrainMana => {
            execute.extend(drain_mana(ctx, e, caster, target));
            return true;
        }
        Snowball => {
            holiday::snowball(ctx, caster, target);
            return true;
        }
        Valentine => {
            holiday::valentine(ctx, caster, target, e.spell_id == 26923);
            return true;
        }
        ValentineTimer(child) => {
            holiday::timer(ctx, target, child);
            return true;
        }
        ValentineEnd => {
            if !crate::game_events::running(ctx, 8) {
                clear(ctx, caster, &[26870, 27742, 26869, 27654, 27741]);
            }
            return true;
        }
        Snufflenose => {
            crate::encounter::dungeons::razorfen::gopher::command(ctx, caster, target);
            return true;
        }
        Muglash => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .is_some_and(|u| !u.is_player() && u.entry == 12717)
            {
                crate::creatures::eventai::mobility::change_state(ctx, target, |state| {
                    state.phase = 2
                });
                lock_brazier(ctx, caster, dest);
            }
            return true;
        }
        CrystalPrison => {
            summon::crystal_prison(ctx, caster, target);
            return true;
        }
        TowerCredit => {
            if let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .filter(|u| !u.is_player())
            {
                crate::quest::on_creature_killed(ctx, caster, unit.entry);
            }
            return true;
        }
        TowerCapture => {
            crate::pvp::plaguelands::capture_credit(ctx, caster);
            return true;
        }
        SilithusFlagClick => {
            trigger_self(ctx, target, crate::pvp::silithyst::CARRY);
            crate::pvp::mark_contested(ctx, target);
            return true;
        }
        CupidsDart => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .is_some_and(|unit| {
                    unit.is_player() && crate::creatures::mini_pet::current(ctx, &unit).is_none()
                })
            {
                trigger_self(ctx, target, 27570);
            }
            return true;
        }
        Bracelet => {
            if crate::spell::has_aura(ctx, target, 26898) {
                clear(ctx, target, &[26898]);
                trigger_self(ctx, target, 26921);
                trigger_self(ctx, caster, 26664);
            }
            return true;
        }
        Cast(id) | ExtraCast(id) => (caster, target, id, None),
        ResetThreat(child) => {
            crate::threat::scale_selected_threat(
                ctx,
                crate::threat::ScaleSelectedThreat {
                    creature_guid: caster,
                    source_guid: target,
                    percent: -100,
                },
            );
            let Some(id) = child else {
                return true;
            };
            (caster, target, id, None)
        }
        ArcaneVacuum => {
            threat::arcane_vacuum(ctx, caster, target, e.radius_yd);
            return true;
        }
        DreamFog | RandomAggro => {
            threat::attack(ctx, caster, (result == DreamFog).then_some(target));
            return true;
        }
        Chains => {
            threat::chains(ctx, caster, level);
            return true;
        }
        Tesla { aura, chain } => {
            threat::tesla(ctx, caster, target, aura, chain);
            return true;
        }
        Emote(who, animation) => {
            let guid = participant_guid(who);
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                let _ = crate::chat::emit_emote(ctx, unit, 0, animation, 0, None);
            }
            return true;
        }
        DirectSound(sound) => {
            crate::native::chat::script_sound(
                ctx,
                caster,
                sound,
                crate::creatures::eventai::SoundPlayback::Direct(Some(caster)),
            );
            return true;
        }
        RestoreCaster | RestoreRas => {
            let guid = if result == RestoreCaster {
                caster
            } else {
                target
            };
            if result == RestoreRas {
                trigger_self(ctx, target, 17186);
            }
            // Load after Human Form so the vital update preserves its display and stats.
            if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
                unit.health = unit.max_health;
                if result == RestoreCaster {
                    unit.spend_power(power_type::MANA, u32::MAX);
                }
                unit.update(ctx);
            }
            return true;
        }
        TrickOrTreat => {
            trigger_self(ctx, target, 24755);
            let child = if caster_roll(ctx, caster, 99) < 50 {
                24714
            } else {
                24715
            };
            trigger_self(ctx, target, child);
            return true;
        }
        StartSelfCast(who, id) => {
            let guid = participant_guid(who);
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                if e.spell_id == 28091
                    && unit.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
                {
                    return true;
                }
                start_self(ctx, &unit, id);
            }
            return true;
        }
        Clear(ids) => {
            clear(ctx, target, ids);
            return true;
        }
        TeleportGroup => {
            teleport_group(ctx, caster, target);
            return true;
        }
        TargetCasts(ids) => {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(target) {
                for &id in ids {
                    if let Err(err) =
                        super::cast_triggered(ctx, target, id, unit.level as u8, target)
                    {
                        log::info!(
                            "spell {} triggered {id} which did not resolve: {err}",
                            e.spell_id
                        );
                    }
                }
            }
            // Nefarian's class call also applies the original dummy aura.
            return e.kind != A_FLAG;
        }
        SelfCast(id) | ExtraSelfCast(id) => (caster, caster, id, None),
        TargetSelfCast(id) => (target, target, id, None),
        Reverse(id) => (target, caster, id, None),
        ItemCast(id) => (caster, target, id, item),
        ItemSelfCast(id) => (caster, caster, id, item),
        ConsumeStack(id) => {
            crate::spell::dispel::consume_stack(ctx, target, id);
            return true;
        }
        GrowTarget | SelfAura(_) => {
            let (unit, id) = if let SelfAura(id) = result {
                (caster, id)
            } else {
                (target, 13004)
            };
            if let Some(recipient) = ctx.db.game_world_entity().guid().find(unit) {
                apply_spell_auras(ctx, id, unit, recipient.level as u8, 1);
                let launch = SpellCastEvent {
                    target_guid: unit,
                    ..SpellCastEvent::signal(ctx, caster, id, SpellCastEventKind::Go)
                };
                crate::native::spell::cast_launch(
                    ctx,
                    &launch,
                    None,
                    &[(unit, 0)],
                    true,
                    crate::spell::CAST_MISS_NONE,
                );
            }
            return true;
        }
        Kalimdor => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster)
                .is_some_and(|unit| unit.is_player())
            {
                if let Err(err) =
                    crate::world::teleport(ctx, caster, 1, 0, [-7341.38, -3908.11, 150.7, 0.51])
                {
                    log::info!("Gadgetzan transporter teleport failed: {err}");
                }
            }
            return true;
        }
    };
    let level = if from == caster {
        level
    } else if let Some(unit) = ctx.db.game_world_entity().guid().find(from) {
        unit.level as u8
    } else {
        return true;
    };
    let request = CastRequest {
        cast_item,
        original_caster: child_credit(e.spell_id, immediate, original),
        ..CastRequest::new(from, spell, level, to)
    };
    if let Err(err) = cast_trigger_request(ctx, &request) {
        log::info!(
            "spell {} triggered {spell} which did not resolve: {err}",
            e.spell_id
        );
    }
    !matches!(result, ExtraSelfCast(_) | ExtraCast(_))
}

// Voodoo forwards original credit. Blizzard starts from the selected unit
// with the parent's immediate caster credited. Egg Explosion's damage child
// originates at the credited unit while the summon remains at the egg.
fn script_caster(spell: u32, index: u8, immediate: u64, original: u64) -> u64 {
    match (spell, index) {
        (17009 | 28560 | 28561, _) | (19593, 1) => immediate,
        _ => original,
    }
}
fn child_credit(spell: u32, immediate: u64, original: u64) -> Option<u64> {
    match spell {
        17009 => Some(original),
        28560 => Some(immediate),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn voodoo_blizzard_and_egg_explosion_distinguish_launch_from_credit() {
        assert_eq!(super::script_caster(17009, 0, 7, 42), 7);
        assert_eq!(super::child_credit(17009, 7, 42), Some(42));
        assert_eq!(super::child_credit(28560, 7, 42), Some(7));
        assert_eq!(super::script_caster(28561, 0, 11, 7), 11);
        assert_eq!(super::script_caster(19593, 0, 7, 42), 42);
        assert_eq!(super::script_caster(19593, 1, 7, 42), 7);
    }

    use super::{
        outcome, reindeer,
        Outcome::{self, *},
        E_RESURRECT, E_SCRIPTED, E_TRIGGER,
    };

    #[test]
    fn coarse_dynamite_picks_one_of_three_normal_casts_before_queueing() {
        use super::SpellAction::Dynamite;
        distribution(
            9009,
            E_SCRIPTED,
            &[
                (1, Delayed(Dynamite(9002))),
                (1, Delayed(Dynamite(9003))),
                (1, Delayed(Dynamite(9004))),
            ],
        );
    }

    #[test]
    fn hakkar_power_down_refreshes_the_instance_on_the_script_effect_only() {
        distribution(24693, E_SCRIPTED, &[(1, HakkarPowerDown)]);
        assert_eq!(
            outcome(24693, E_TRIGGER, 0, false, || false, |_| None, |_| panic!()),
            Continue
        );
    }

    #[test]
    fn capture_grark_only_handles_the_first_dummy_effect() {
        distribution(14250, E_SCRIPTED, &[(1, CaptureGrark)]);
        for (kind, index) in [(E_SCRIPTED, 1), (E_TRIGGER, 0)] {
            assert_eq!(
                outcome(14250, kind, index, false, || false, |_| None, |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn remulos_conjure_rift_handles_only_the_first_dummy_effect() {
        distribution(25813, E_SCRIPTED, &[(1, ConjureRift)]);
        for (kind, index) in [(E_SCRIPTED, 1), (E_TRIGGER, 0)] {
            assert_eq!(
                outcome(25813, kind, index, false, || false, |_| None, |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn viscidus_routes_only_the_encounter_effects_once() {
        for id in (25865..=25884).chain([25938, 26003, 26002, 27934]) {
            distribution(id, E_SCRIPTED, &[(1, Viscidus)]);
            assert_eq!(
                outcome(id, E_SCRIPTED, 1, false, || false, |_| None, |_| panic!()),
                Continue
            );
        }
        // The visual itself must not summon another wave.
        distribution(25885, E_SCRIPTED, &[(1, Continue)]);
        distribution(
            25904,
            lyracore_shared::spell::taxonomy::E_TELEPORT_UNITS,
            &[(1, Viscidus)],
        );
    }

    #[test]
    fn arugal_leaves_on_dimensional_portals_dummy_effect() {
        distribution(6700, E_SCRIPTED, &[(1, DimensionalPortal)]);
        for (kind, index) in [(E_SCRIPTED, 1), (E_TRIGGER, 0)] {
            assert_eq!(
                outcome(6700, kind, index, false, || false, |_| None, |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn snufflenose_command_only_handles_the_first_dummy_slot() {
        distribution(8283, E_SCRIPTED, &[(1, Snufflenose)]);
        for (kind, slot) in [(E_SCRIPTED, 1), (E_TRIGGER, 0)] {
            assert_eq!(
                outcome(8283, kind, slot, false, || false, |_| None, |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn thermaplugg_activates_a_face_only_on_the_first_dummy_effect() {
        for spell in [11511, 11795] {
            distribution(spell, E_SCRIPTED, &[(1, ActivateBombFace)]);
            for (kind, index) in [(E_SCRIPTED, 1), (E_TRIGGER, 0)] {
                assert_eq!(
                    outcome(spell, kind, index, false, || false, |_| None, |_| panic!()),
                    Continue
                );
            }
        }
    }

    fn distribution(spell: u32, kind: u8, chances: &[(u32, Outcome)]) {
        let total: u32 = chances.iter().map(|&(count, _)| count).sum();
        let expected = chances
            .iter()
            .flat_map(|&(count, action)| std::iter::repeat_n(action, count as usize));
        for (roll, action) in expected.enumerate() {
            let actual = outcome(
                spell,
                kind,
                0,
                true,
                || false,
                |_| Some(0),
                |max| {
                    assert_eq!(max + 1, total);
                    roll as u32
                },
            );
            assert_eq!(actual, action, "spell {spell}, roll {roll}");
        }
    }

    #[test]
    fn tower_capture_chains_credit_only_through_players() {
        distribution(30882, E_SCRIPTED, &[(1, TowerCapture)]);
        let hit = |spell, index, caster, target| {
            outcome(
                spell,
                E_SCRIPTED,
                index,
                false,
                || false,
                |who| match who {
                    super::Participant::Caster => caster,
                    super::Participant::Target => target,
                },
                |_| panic!(),
            )
        };
        // The first slot awards honor. Only the second slot casts the credit spell.
        assert_eq!(hit(31929, 0, Some(0), Some(0)), Continue);
        assert_eq!(hit(31929, 1, None, Some(0)), TargetSelfCast(32061));
        assert_eq!(hit(31929, 1, Some(0), None), Nothing);
        assert_eq!(hit(32061, 0, Some(0), None), TowerCredit);
        assert_eq!(hit(32061, 0, None, Some(0)), Nothing);
    }

    #[test]
    fn locking_the_brazier_preserves_other_flags_and_never_toggles() {
        assert_eq!(super::brazier_flags(5), 21);
        assert_eq!(super::brazier_flags(21), 21);
    }

    #[test]
    fn brazier_trap_selects_only_muglash_on_its_dummy_slot() {
        assert_eq!(super::source_area(20863, 0), Some([12717].as_slice()));
        assert_eq!(super::source_area(20863, 1), None);
        distribution(20863, E_SCRIPTED, &[(1, Muglash)]);
    }

    #[test]
    fn quest_despawns_distinguish_dead_creatures_from_live_captures() {
        let hit = |spell, player, dead| {
            let mut unit = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
            unit.type_mask = if player {
                lyracore_shared::constants::type_mask::PLAYER
            } else {
                0
            };
            unit.dead = dead;
            super::conditional(spell, 0, || Some(unit), |_| panic!(), |_| panic!())
        };
        for spell in [11885, 11886, 11887, 11888, 11889, 12699] {
            assert_eq!(hit(spell, false, true), Despawn(1000));
            assert_eq!(hit(spell, false, false), Nothing);
            assert_eq!(hit(spell, true, true), Nothing);
        }
        for (spell, action) in [(9976, Polly), (16032, MergeOozes)] {
            assert_eq!(hit(spell, false, false), action);
            assert_eq!(hit(spell, true, false), Nothing);
        }
        for spell in [15998, 18954, 19614] {
            assert_eq!(hit(spell, false, false), Despawn(0));
            assert_eq!(hit(spell, true, false), Nothing);
        }
        for spell in [18955, 18993] {
            distribution(spell, E_SCRIPTED, &[(1, Clear(&[18953]))]);
        }
    }

    #[test]
    fn pyrewood_transformation_swaps_only_the_six_creature_pairs() {
        let hit = |entry| {
            let mut unit = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
            unit.type_mask = 0;
            unit.entry = entry;
            super::conditional(7671, 0, || Some(unit), |_| panic!(), |_| panic!())
        };
        for first in [1891, 1893, 1895, 3528, 3530, 3532] {
            assert_eq!(hit(first), Transform(first + 1));
            assert_eq!(hit(first + 1), Transform(first));
        }
        for other in [1890, 1897, 3527, 3534] {
            assert_eq!(hit(other), Nothing);
        }
    }

    #[test]
    fn valentine_scripts_distinguish_timer_auras_rewards_and_cleanup() {
        for spell in [26923, 26663, 27541, 27547, 27548, 27549, 27550] {
            distribution(spell, E_SCRIPTED, &[(1, Valentine)]);
        }
        for (spell, action) in [
            (26870, ValentineTimer(26869)),
            (27654, ValentineTimer(27741)),
            (27657, ValentineEnd),
            (26879, Clear(&[26869])),
            (26899, Bracelet),
        ] {
            distribution(spell, E_SCRIPTED, &[(1, action)]);
        }
    }

    #[test]
    fn trick_and_wands_use_different_disguises_and_combat_rules() {
        use super::disguise;
        let mut target = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
        target.type_mask = 0;
        assert_eq!(disguise(24720, &target, |_| panic!()), Nothing);
        target.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        for (gender, choices) in [
            (0, [24708, 24711, 24712, 24735]),
            (1, [24709, 24710, 24713, 24736]),
        ] {
            target.unit_bytes_0 = gender << 16;
            target.unit_flags = 0;
            for (wand, child) in [24717, 24718, 24719, 24737].into_iter().zip(choices) {
                assert_eq!(disguise(wand, &target, |_| panic!()), Cast(child));
            }
            let [pirate, ninja, leper, ghost] = choices;
            for (roll, id) in [pirate, ninja, leper, 24723, 24732, ghost, 24740]
                .into_iter()
                .enumerate()
            {
                assert_eq!(
                    disguise(24720, &target, |max| {
                        assert_eq!(max, 6);
                        roll as u32
                    }),
                    Cast(id)
                );
            }
            target.unit_flags = lyracore_shared::constants::unit_flags::IN_COMBAT;
            assert_eq!(disguise(24720, &target, |_| panic!()), Nothing);
            for (roll, id) in [pirate, ninja, leper, ghost, 24723, 24732, 24740, 24753]
                .into_iter()
                .enumerate()
            {
                assert_eq!(
                    disguise(24714, &target, |max| {
                        assert_eq!(max, 7);
                        roll as u32
                    }),
                    SelfCast(id)
                );
            }
        }
    }

    #[test]
    fn battle_tank_uses_the_outdoor_spell_on_mountable_instance_maps() {
        use super::battle_tank;
        assert_eq!(battle_tank(1, 0), 26655);
        assert_eq!(battle_tank(30, 3), 26655);
        assert_eq!(battle_tank(531, 2), 25863);
        assert_eq!(battle_tank(33, 1), 25863);
        for map in [209, 269, 309, 509] {
            assert_eq!(battle_tank(map, 2), 26655);
        }
    }

    #[test]
    fn reindeer_uses_the_run_rate_before_dismounting() {
        assert_eq!(reindeer(1.6), 25858);
        assert_eq!(reindeer(1.999), 25858);
        assert_eq!(reindeer(2.0), 25859);
        assert_eq!(reindeer(2.1), 25859);
    }

    #[test]
    fn scripted_emotes_sounds_and_self_casts_keep_the_source_unit() {
        use super::Participant::{Caster, Target};
        distribution(
            29710,
            E_SCRIPTED,
            &[29705, 29726, 29727].map(|id| (1, StartSelfCast(Target, id))),
        );
        distribution(
            28414,
            E_SCRIPTED,
            &[
                8906, 8907, 8908, 8920, 8921, 8922, 8923, 8924, 8925, 8926, 8927, 8928,
            ]
            .map(|id| (1, DirectSound(id))),
        );
        distribution(
            17009,
            E_SCRIPTED,
            &[16707, 16708, 16709, 16711, 16712, 16713, 16716].map(|id| (1, Cast(id))),
        );
        for (id, expected) in [
            (6655, Emote(Target, 2)),
            (25716, Emote(Caster, 2)),
            (17512, Emote(Target, 10)),
            (24751, TrickOrTreat),
            (28091, StartSelfCast(Caster, 17680)),
            (28345, TargetSelfCast(28281)),
            (17190, RestoreRas),
            (23777, RestoreCaster),
        ] {
            assert_eq!(
                outcome(
                    id,
                    E_SCRIPTED,
                    0,
                    false,
                    || false,
                    |_| Some(0),
                    |_| panic!()
                ),
                expected
            );
        }
        for id in [17512, 17009, 24751, 24714] {
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, false, || false, |_| None, |_| panic!()),
                Nothing
            );
        }
    }

    #[test]
    fn encounter_scripts_reset_only_the_hit_target_and_cast_the_matching_child() {
        let hit = |id, index| {
            outcome(
                id,
                E_SCRIPTED,
                index,
                false,
                || false,
                |_| None,
                |_| panic!(),
            )
        };
        assert_eq!(hit(9204, 0), ResetThreat(None));
        assert_eq!(hit(10101, 0), Continue);
        assert_eq!(hit(10101, 1), Continue);
        assert_eq!(hit(10101, 2), ResetThreat(None));
        assert_eq!(hit(21147, 0), ResetThreat(Some(21150)));
        assert_eq!(hit(21150, 0), ArcaneVacuum);
        assert_eq!(
            hit(28098, 0),
            Tesla {
                aura: 28097,
                chain: 28096
            }
        );
        assert_eq!(
            hit(28110, 0),
            Tesla {
                aura: 28109,
                chain: 28111
            }
        );
        assert_eq!(hit(24781, 0), DreamFog);
        assert_eq!(hit(25680, 0), RandomAggro);
        assert_eq!(hit(28408, 0), Chains);
        distribution(
            17950,
            E_SCRIPTED,
            &[17863, 17939, 17943, 17944, 17946, 17948].map(|id| (1, ResetThreat(Some(id)))),
        );
    }

    #[test]
    fn item_and_encounter_scripts_use_independent_source_distributions() {
        distribution(29421, E_TRIGGER, &[(10, Continue), (90, Nothing)]);
        distribution(
            23424,
            E_SCRIPTED,
            &[
                (1, SelfCast(23419)),
                (1, SelfCast(23420)),
                (1, SelfCast(23422)),
                (1, SelfCast(23423)),
            ],
        );
        distribution(
            26137,
            E_SCRIPTED,
            &[(1, TargetSelfCast(26136)), (1, TargetSelfCast(26009))],
        );
        distribution(
            17271,
            E_SCRIPTED,
            &[(1, SelfCast(17269)), (1, SelfCast(17270))],
        );
        distribution(
            8856,
            E_SCRIPTED,
            &[(1, SelfCast(8854)), (4, SelfCast(8855))],
        );
        assert_eq!(super::candle(15466, |_| panic!()), 26624);
        assert_eq!(super::candle(0, |_| panic!()), 26636);
        assert_eq!(
            [0, 1, 2, 3, 4].map(|roll| super::candle(15467, |max| {
                assert_eq!(max, 4);
                roll
            })),
            [26622, 26623, 26624, 26625, 26649]
        );
    }

    #[test]
    fn scripted_hits_distinguish_target_casts_and_reversed_casts() {
        let hit = |id, index, player| {
            outcome(
                id,
                E_SCRIPTED,
                index,
                false,
                || false,
                |_| player,
                |_| panic!(),
            )
        };
        for (parent, child) in [
            (25754, 25671),
            (26559, 25671),
            (25676, 25755),
            (26457, 25755),
        ] {
            assert_eq!(hit(parent, 0, None), Cast(child));
            assert_eq!(hit(child, 0, None), DrainMana);
            assert_eq!(hit(child, 1, None), Reverse(26639));
        }
        assert_eq!(
            outcome(
                23427,
                super::A_FLAG,
                0,
                false,
                || false,
                |_| None,
                |_| panic!()
            ),
            TargetCasts(&[23426, 23426])
        );
        assert_eq!(
            outcome(
                24933,
                super::E_DAMAGE,
                0,
                false,
                || false,
                |_| None,
                |_| panic!()
            ),
            ExtraCast(27766)
        );
        assert_eq!(hit(24731, 0, Some(0)), Reverse(24742));
        assert_eq!(hit(24731, 0, None), Continue);
        assert_eq!(hit(24742, 0, None), Clear(&[24754]));
        assert_eq!(hit(23645, 0, None), Clear(&[23170]));
        assert_eq!(hit(30132, 1, Some(1)), Clear(&[31800, 28522]));
        assert_eq!(hit(30132, 1, None), Continue);
        assert_eq!(
            hit(27687, 0, None),
            TargetCasts(&[27690, 27691, 27692, 27693])
        );
        assert_eq!(
            hit(27695, 0, None),
            TargetCasts(&[27696, 27697, 27698, 27699])
        );
        assert_eq!(hit(19411, 0, None), TargetSelfCast(20494));
        assert_eq!(hit(20474, 0, None), TargetSelfCast(20495));
        assert_eq!(hit(28006, 0, Some(0)), Cast(29294));
        assert_eq!(hit(28006, 0, None), Continue);
        assert_eq!(hit(27686, 0, Some(1)), TeleportGroup);
        assert_eq!(hit(29182, 0, Some(1)), TargetSelfCast(29181));
        assert_eq!(hit(29188, 0, Some(1)), TargetSelfCast(29190));
        assert_eq!(hit(29188, 0, None), Continue);
    }

    #[test]
    fn encounter_children_check_the_hit_units_auras_life_class_and_power() {
        use super::{conditional, power_type};
        let hit = |id, index, dead, aura, class: u8, power: u8| {
            conditional(
                id,
                index,
                || {
                    let mut unit = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
                    unit.dead = dead;
                    unit.unit_bytes_0 = (u32::from(class) << 8) | (u32::from(power) << 24);
                    Some(unit)
                },
                |held| held == aura,
                |_| panic!(),
            )
        };
        for (id, index) in [(22539, 1), (22972, 2), (22975, 2), (22984, 2), (22985, 1)] {
            assert_eq!(hit(id, index, false, 0, 0, 0), Cast(22682));
            assert_eq!(hit(id, index, false, 22683, 0, 0), Nothing);
            assert_eq!(hit(id, index, true, 0, 0, 0), Nothing);
            assert_eq!(hit(id, 0, false, 0, 0, 0), Continue);
        }
        assert_eq!(hit(24150, 0, false, 25187, 0, 0), Cast(25191));
        assert_eq!(hit(24150, 0, false, 0, 0, 0), Cast(25190));
        assert_eq!(hit(24324, 0, false, 24321, 0, 0), Reverse(24323));
        assert_eq!(hit(24324, 0, false, 0, 0, 0), Reverse(24322));
        assert_eq!(hit(24324, 0, true, 0, 0, 0), Nothing);
        for (class, expected) in [
            (5, Cast(29194)),
            (11, Cast(29194)),
            (2, Cast(29196)),
            (7, Cast(29198)),
            (8, Nothing),
        ] {
            assert_eq!(hit(29201, 0, false, 0, class, 0), expected);
        }
        for (power, expected) in [
            (power_type::MANA, 27782),
            (power_type::RAGE, 27783),
            (power_type::ENERGY, 27784),
        ] {
            assert_eq!(hit(27798, 0, false, 0, 0, power), TargetSelfCast(expected));
            assert_eq!(
                hit(26626, 0, false, 0, 0, power),
                if power == power_type::MANA {
                    Cast(25779)
                } else {
                    Nothing
                }
            );
        }
    }

    #[test]
    fn tribute_matches_only_the_casters_faction_and_race() {
        let tribute = |id, race, player| {
            super::conditional(
                id,
                0,
                || {
                    let mut unit = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
                    unit.type_mask = if player {
                        lyracore_shared::constants::type_mask::PLAYER
                    } else {
                        0
                    };
                    unit.unit_bytes_0 = race;
                    Some(unit)
                },
                |_| panic!(),
                |_| panic!(),
            )
        };
        for (id, race, child) in [
            (24194, 1, 24105),
            (24194, 3, 24107),
            (24194, 4, 24108),
            (24194, 7, 24106),
            (24195, 2, 24104),
            (24195, 5, 24103),
            (24195, 6, 24102),
            (24195, 8, 24101),
        ] {
            assert_eq!(tribute(id, race, true), SelfCast(child));
            assert_eq!(tribute(id, race, false), Nothing);
            assert_eq!(
                tribute(if id == 24194 { 24195 } else { 24194 }, race, true),
                Nothing
            );
        }
    }

    #[test]
    fn fish_and_elixir_use_player_only_self_casts() {
        distribution(
            8063,
            E_SCRIPTED,
            &[
                (1, SelfCast(8064)),
                (1, SelfCast(8065)),
                (1, SelfCast(8066)),
                (1, SelfCast(8067)),
                (1, SelfCast(8068)),
                (1, SelfCast(8070)),
            ],
        );
        distribution(
            8213,
            E_SCRIPTED,
            &[(1, SelfCast(8219)), (1, SelfCast(8221))],
        );
        distribution(
            16589,
            E_SCRIPTED,
            &[
                (2, SelfCast(16595)),
                (2, SelfCast(16593)),
                (6, SelfCast(16591)),
            ],
        );
        for (roll, child) in [(0, 8220), (1, 8222)] {
            assert_eq!(
                outcome(8213, E_SCRIPTED, 0, true, || false, |_| Some(1), |_| roll),
                SelfCast(child)
            );
        }
        for id in [8063, 8213, 16589] {
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, true, || false, |_| None, |_| panic!()),
                Nothing
            );
            assert_eq!(
                outcome(id, E_SCRIPTED, 1, true, || false, |_| Some(0), |_| panic!()),
                Continue
            );
        }
    }

    #[test]
    fn boomerang_and_scorpid_triggers_require_independent_zero_rolls() {
        for (spell, index, max) in [(15712, 1, 30), (15712, 2, 10), (6410, 1, 10)] {
            for roll in 0..=max {
                assert_eq!(
                    outcome(
                        spell,
                        E_TRIGGER,
                        index,
                        true,
                        || false,
                        |_| None,
                        |limit| {
                            assert_eq!(limit, max);
                            roll
                        }
                    ),
                    if roll == 0 { Continue } else { Nothing }
                );
            }
        }
    }

    #[test]
    fn holiday_candy_and_mistletoe_choose_the_correct_caster() {
        distribution(
            24930,
            E_SCRIPTED,
            &[
                (1, SelfCast(24924)),
                (1, SelfCast(24925)),
                (1, SelfCast(24926)),
                (1, SelfCast(24927)),
            ],
        );
        distribution(
            26678,
            E_SCRIPTED,
            &[26668, 26670, 26671, 26672, 26673, 26674, 26675, 26676].map(|id| (1, SelfCast(id))),
        );
        distribution(26004, E_SCRIPTED, &[(1, TargetSelfCast(26005))]);
        distribution(26218, E_SCRIPTED, &[(1, Cast(26207)), (1, Cast(26206))]);
        assert_eq!(
            outcome(
                26218,
                E_SCRIPTED,
                0,
                false,
                || false,
                |who| {
                    assert!(matches!(who, super::Participant::Target));
                    None
                },
                |_| panic!()
            ),
            Nothing
        );
    }

    #[test]
    fn scripted_item_hits_trigger_or_spend_the_matching_aura() {
        for (spell, result) in [
            (8897, Cast(8893)),
            (28352, Cast(28342)),
            (29284, Cast(24575)),
            (29286, Cast(26464)),
            (24590, ConsumeStack(24575)),
            (24660, ConsumeStack(24659)),
            (26465, ConsumeStack(26464)),
        ] {
            assert_eq!(
                outcome(
                    spell,
                    E_SCRIPTED,
                    0,
                    false,
                    || false,
                    |_| None,
                    |_| panic!()
                ),
                result
            );
        }
    }

    #[test]
    fn only_failed_cables_replace_resurrection() {
        distribution(
            8342,
            E_RESURRECT,
            &[(67, ItemSelfCast(8338)), (33, Continue)],
        );
        distribution(
            22999,
            E_RESURRECT,
            &[(50, ItemSelfCast(23055)), (50, Continue)],
        );
        for (id, index) in [(8342, 1), (22999, 2), (2006, 0)] {
            assert_eq!(
                outcome(
                    id,
                    E_RESURRECT,
                    index,
                    true,
                    || false,
                    |_| None,
                    |_| panic!()
                ),
                Continue
            );
        }
    }

    #[test]
    fn control_backfires_change_the_caster_and_shifting_prevents_reversal() {
        distribution(
            8344,
            E_SCRIPTED,
            &[(1, Cast(8345)), (1, Cast(8346)), (1, TargetSelfCast(8599))],
        );
        distribution(
            13180,
            E_SCRIPTED,
            &[(1, Nothing), (1, Reverse(13181)), (4, Cast(13181))],
        );
        assert_eq!(
            outcome(13180, E_SCRIPTED, 0, true, || true, |_| None, |_| 1),
            Nothing
        );
        distribution(
            13120,
            E_SCRIPTED,
            &[(10, Cast(16566)), (10, Cast(13119)), (80, Cast(13099))],
        );
    }

    #[test]
    fn shrink_ray_distinguishes_single_auras_from_party_casts() {
        distribution(
            13006,
            E_SCRIPTED,
            &[
                (5, SelfCast(13004)),
                (5, SelfCast(13010)),
                (2, GrowTarget),
                (2, SelfAura(13010)),
                (2, SelfAura(13004)),
                (84, Cast(13003)),
            ],
        );
    }

    #[test]
    fn six_demon_bag_keeps_the_item_for_both_targets() {
        distribution(
            14537,
            E_SCRIPTED,
            &[
                (25, ItemCast(11921)),
                (25, ItemCast(13322)),
                (20, ItemCast(21179)),
                (7, ItemCast(13323)),
                (3, ItemSelfCast(13323)),
                (15, ItemCast(25189)),
                (5, ItemSelfCast(14642)),
            ],
        );
    }

    #[test]
    fn mechanical_summons_require_the_item_and_only_the_bomb_can_backfire() {
        for (id, child) in [
            (23074, 19804),
            (23075, 12749),
            (23076, 4073),
            (23133, 13166),
            (23134, 13258),
        ] {
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, false, || false, |_| None, |_| panic!()),
                Nothing
            );
            assert_eq!(
                outcome(id, E_SCRIPTED, 0, true, || false, |_| None, |_| 99),
                ItemSelfCast(child)
            );
        }
        distribution(
            23134,
            E_SCRIPTED,
            &[(10, Reverse(13261)), (90, ItemSelfCast(13258))],
        );
    }

    #[test]
    fn everlook_adds_a_cast_and_gadgetzan_rerolls_only_on_failure() {
        use lyracore_shared::spell::taxonomy::E_TELEPORT_UNITS;
        distribution(
            23442,
            E_TELEPORT_UNITS,
            &[
                (70, Continue),
                (30, ExtraSelfCast(23445)),
                (20, ExtraSelfCast(23449)),
            ],
        );
        distribution(
            23448,
            E_SCRIPTED,
            &[(20, SelfCast(23444)), (80, SelfCast(23445)), (20, Nothing)],
        );
        for (first, second, expected) in [
            (49, None, SelfCast(23441)),
            (50, Some(49), SelfCast(23446)),
            (50, Some(50), Kalimdor),
        ] {
            let mut rolls = [Some(first), second].into_iter().flatten();
            assert_eq!(
                outcome(
                    23453,
                    E_SCRIPTED,
                    0,
                    true,
                    || false,
                    |_| None,
                    |max| {
                        assert_eq!(max, 99);
                        rolls.next().unwrap()
                    }
                ),
                expected
            );
            assert_eq!(rolls.next(), None);
        }
    }
}
