//! silithus.cpp, go_wind_stoneAI. The activating player is the target of
//! each callback, even if someone else is closer when the timer fires.
use super::{
    eventai::{mobility::summon_life_seq, movement, RelayFlagOperation},
    presentation::apply_relay_unit_flags,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_world_entity, helpers::in_same_partition, loot,
    time,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_PLAYER;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

fn spawn_lines(entry: u32) -> Option<[u32; 4]> {
    match entry {
        15209 | 15211 | 15212 | 15307 => Some([10686, 10694, 10695, 10696]),
        15206 | 15207 | 15208 | 15220 => Some([10801, 10802, 10803, 10804]),
        15203..=15205 | 15305 => Some([10805, 10806, 10807, 10810]),
        _ => None,
    }
}

#[derive(SpacetimeType, Debug, PartialEq)]
pub enum WindStoneAction {
    Face,
    Speak(u32),
    Attack,
}

fn callbacks(lines: [u32; 4], roll: u32) -> [(i64, WindStoneAction); 3] {
    use WindStoneAction::*;
    [
        (1500, Face),
        (1600, Speak(lines[(roll % 4) as usize])),
        (8000, Attack),
    ]
}

#[table(
    accessor = game_wind_stone_intro,
    name = "volatile_game_wind_stone_intro",
    scheduled(advance_wind_stone_intro),
)]
pub struct WindStoneIntro {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub action: WindStoneAction,
}
crate::outside_table_catalog!(game_wind_stone_intro);

pub(super) fn on_summoned(ctx: &ReducerContext, player: u64, actor: u64, entry: u32) {
    let Some(lines) = spawn_lines(entry) else {
        return;
    };
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|u| u.is_player())
    {
        return;
    }
    let life = summon_life_seq(ctx, actor);
    if life == 0 {
        return;
    }
    // All twelve templates have static_flags1 0x20. The importer only
    // restores immunity when EventAI itself supplies the matching clear.
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_PLAYER, RelayFlagOperation::Add);
    let now = time::now(ctx);
    for (delay_ms, action) in callbacks(lines, ctx.random()) {
        let at = now + TimeDuration::from_micros(delay_ms * 1000);
        ctx.db.game_wind_stone_intro().insert(WindStoneIntro {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, at),
            actor,
            life,
            player,
            action,
        });
    }
}

#[reducer]
pub fn advance_wind_stone_intro(ctx: &ReducerContext, row: WindStoneIntro) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_wind_stone_intro()
            .scheduled_id()
            .delete(row.scheduled_id)
        || summon_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(actor) = entities
        .guid()
        .find(row.actor)
        .filter(|u| !u.dead && spawn_lines(u.entry).is_some())
    else {
        return;
    };
    // The eight-second immunity expires even if the summoner left the map.
    if row.action == WindStoneAction::Attack {
        let _ =
            apply_relay_unit_flags(ctx, row.actor, IMMUNE_TO_PLAYER, RelayFlagOperation::Remove);
    }
    let Some(player) = entities
        .guid()
        .find(row.player)
        .filter(|u| u.is_player() && in_same_partition(u, actor.map_id, actor.instance_id))
    else {
        return;
    };
    match row.action {
        WindStoneAction::Face => {
            let _ = movement::apply_relay_facing(ctx, actor.guid, Some(player.guid));
        }
        WindStoneAction::Speak(text) => dialogue::say_to(ctx, actor, text, player.guid),
        WindStoneAction::Attack => {
            combat::arm_creature_engagement(ctx, actor.guid, player.guid, false);
            loot::tag::record_first_threat(ctx, actor.guid, player.guid);
        }
    }
}

#[test]
fn wind_stone_chooses_once_from_the_summoned_rank_at_spawn() {
    use WindStoneAction::*;
    for (entries, texts) in [
        ([15209, 15212, 15307, 15211], [10686, 10694, 10695, 10696]),
        ([15206, 15220, 15208, 15207], [10801, 10802, 10803, 10804]),
        ([15203, 15204, 15205, 15305], [10805, 10806, 10807, 10810]),
    ] {
        for entry in entries {
            let lines = spawn_lines(entry).unwrap();
            for (roll, text) in texts.into_iter().enumerate() {
                assert_eq!(
                    callbacks(lines, roll as u32),
                    [(1500, Face), (1600, Speak(text)), (8000, Attack)]
                );
            }
        }
    }
    assert_eq!(spawn_lines(15210), None);
    assert_eq!(spawn_lines(15306), None);
}

// Columns are the database gossip option ids: random, fire, earth, air, water.
// The initial spell is a one-second periodic aura. Its child pays the reagents.
struct Stone {
    menu: u32,
    objects: &'static [u32],
    triggers: [u32; 5],
    children: [u32; 5],
    crests: [u32; 5],
    random: [u32; 4],
    named: [u32; 4],
}
const STONES: [Stone; 3] = [
    Stone {
        menu: 6540,
        objects: &[180456, 180518, 180529, 180544, 180549, 180564],
        triggers: [24745, 24747, 24759, 24757, 24761],
        children: [24734, 24744, 24758, 24756, 24760],
        crests: [0, 20416, 20419, 20418, 20420],
        random: [15209, 15211, 15212, 15307],
        named: [15209, 15307, 15212, 15211],
    },
    Stone {
        menu: 6542,
        objects: &[180461, 180534, 180554],
        triggers: [24762, 24766, 24771, 24769, 24773],
        children: [24763, 24765, 24770, 24768, 24772],
        crests: [0, 20432, 20435, 20433, 20436],
        random: [15206, 15207, 15208, 15220],
        named: [15206, 15208, 15220, 15207],
    },
    Stone {
        menu: 6543,
        objects: &[180466, 180539, 180559],
        triggers: [24785, 24787, 24792, 24791, 24793],
        children: [24784, 24786, 24789, 24788, 24790],
        crests: [0, 20447, 20449, 20448, 20450],
        random: [15203, 15204, 15205, 15305],
        named: [15203, 15205, 15204, 15305],
    },
];
const REGALIA: [u32; 5] = [20406, 20408, 20407, 20422, 20451];

// Wind Stone gossip checks the Twilight set aura and then the medallion and ring.
// The summoned child still consumes the actual items in REGALIA.
fn regalia_active(rank: usize, has_aura: impl Fn(u32) -> bool) -> bool {
    [24746, 24748, 24782][..=rank].iter().copied().all(has_aura)
}

#[test]
fn twilight_set_aura_unlocks_wind_stones_with_the_required_accessories() {
    for rank in 0..3 {
        let required = &[24746, 24748, 24782][..=rank];
        assert!(regalia_active(rank, |id| required.contains(&id)));
        for missing in required {
            assert!(!regalia_active(rank, |id| id != *missing));
        }
    }
}

pub(crate) struct StoneMenu {
    stone: &'static Stone,
    equipped: bool,
}

impl StoneMenu {
    pub(crate) fn for_player(ctx: &ReducerContext, player: u64, menu: u32) -> Option<Self> {
        let rank = STONES.iter().position(|s| s.menu == menu)?;
        let equipped = regalia_active(rank, |id| crate::spell::has_aura(ctx, player, id));
        Some(Self {
            stone: &STONES[rank],
            equipped,
        })
    }
    pub(crate) fn trigger(&self, ctx: &ReducerContext, player: u64, index: u32) -> Option<u32> {
        let i = index as usize;
        let crest = *self.stone.crests.get(i)?;
        (self.equipped && (crest == 0 || crate::items::item_count(ctx, player, crest) > 0))
            .then_some(self.stone.triggers[i])
    }
}

fn location(entry: u32, pose: [f32; 4]) -> super::SummonLocation {
    let [x, y, z, orientation] = match entry {
        180461 => [-7927.48, 1935.30, 5.61, 4.76475],
        180534 => [-6998.52, 1223.02, 9.16, 4.76475],
        180554 => [-6716.82, 1674.36, 8.51, 4.76475],
        _ => pose,
    };
    super::SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 60_000,
        despawn: super::eventai::mobility::SummonDespawn::TimedOrDead,
    }
}

pub(crate) struct Activation {
    object: crate::GameObject,
    entry: u32,
}
impl Activation {
    // Resolve the scripted object before taking reagents. A second player may
    // have activated the same stone while the trigger aura was ticking.
    pub(crate) fn prepare(
        ctx: &ReducerContext,
        player: u64,
        source: u32,
        child: u32,
    ) -> Result<Option<Self>, String> {
        use crate::{game_creature_template, game_gameobject, game_spell, game_spell_reagent};
        let Some((rank, stone, i)) = STONES.iter().enumerate().find_map(|(rank, s)| {
            s.triggers
                .iter()
                .position(|&t| t == source)
                .map(|i| (rank, s, i))
        }) else {
            return Ok(None);
        };
        if stone.children[i] != child {
            return Err("Wind Stone trigger has the wrong child".into());
        }
        // A partial spell import must not allow a free summon.
        let crest = stone.crests[i];
        let mut cost = REGALIA[..3 + rank].to_vec();
        if crest != 0 {
            cost.push(crest);
        }
        for row in ctx.db.game_spell_reagent().by_spell().filter(&child) {
            if row.count == 1 {
                cost.retain(|&id| id != row.item_entry);
            }
        }
        if !cost.is_empty() {
            return Err("incomplete Wind Stone reagents".into());
        }
        let caster = crate::helpers::live_entity(ctx, player)?;
        let at = crate::world::position(ctx, &caster);
        let range = ctx
            .db
            .game_spell()
            .spell_id()
            .find(child)
            .ok_or("missing Wind Stone spell")?
            .range_yd as f32;
        let objects = ctx.db.game_gameobject();
        let nearby = stone
            .objects
            .iter()
            .flat_map(|&entry| {
                objects
                    .by_template_scope()
                    .filter((entry, caster.map_id, caster.instance_id))
            })
            .filter(|o| !o.despawned);
        let object = crate::gameobject::nearest_object(nearby, [at.x, at.y, at.z], range)
            .ok_or("Wind Stone is no longer available")?;
        let entry = if i == 0 {
            stone.random[(ctx.random::<u32>() % 4) as usize]
        } else {
            stone.named[i - 1]
        };
        if ctx
            .db
            .game_creature_template()
            .entry()
            .find(entry)
            .is_none()
        {
            return Err(format!("missing Wind Stone summon {entry}"));
        }
        Ok(Some(Self { object, entry }))
    }
    pub(crate) fn activate(self, ctx: &ReducerContext, player: u64) -> Result<(), String> {
        let go = self.object;
        let at = location(go.template_entry, [go.x, go.y, go.z, go.orientation]);
        let actor = super::eventai::mobility::place_object_summon(ctx, &go, self.entry, at)?;
        on_summoned(ctx, player, actor, self.entry);
        crate::gameobject::deactivate_from_script(ctx, go, 0);
        Ok(())
    }
}

#[test]
fn every_wind_stone_choice_stays_in_its_rank_and_uses_the_source_element_order() {
    for (stone, expected) in STONES.iter().zip([
        [15209, 15307, 15212, 15211],
        [15206, 15208, 15220, 15207],
        [15203, 15205, 15204, 15305],
    ]) {
        assert_eq!(stone.named, expected);
        for entry in expected {
            assert!(stone.random.contains(&entry));
            assert!(spawn_lines(entry).is_some());
        }
        assert_eq!(stone.crests[0], 0);
        assert!(stone.crests[1..].iter().all(|&c| c != 0));
    }
}
#[test]
fn only_dukes_use_fixed_wind_stone_positions() {
    for stone in STONES {
        for &entry in stone.objects {
            let at = location(entry, [1., 2., 3., 4.]);
            assert_eq!(at.lifetime_ms, 60_000);
            assert_eq!(at.x == 1., stone.menu != 6542);
            assert_eq!(
                at.orientation,
                if stone.menu == 6542 { 4.76475 } else { 4. }
            );
        }
    }
}
