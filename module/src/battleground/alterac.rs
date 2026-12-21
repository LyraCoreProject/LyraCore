//! Alterac Valley, vmangos d9173eca BattleGroundAV.
use lyracore_shared::battleground::{event, status, Side};
use spacetimedb::{rand::Rng, ReducerContext, Table};

use super::battle;
use super::rewards::{self, Reward};
use super::rules::{Announcement, Rules};
use super::tables::{
    game_alterac_node, game_alterac_valley, game_battleground, game_battleground_object,
    game_battleground_text, AlteracNode, AlteracValley, Battleground, BattlegroundPlayer,
};
use super::Departure;
use crate::gameobject::GameObject;
use crate::quest::game_quest_objective;
use crate::{game_creature_spawn, game_world_entity, CreatureSpawn};

mod turnin;
pub(crate) use turnin::{armor_menu, reward_quest, upgrade_armor};

pub(super) struct Alterac;
pub(super) const INITIAL_SCORE: u32 = 600;
const NEUTRAL: u8 = 2;
const SNOWFALL: u8 = 3;
const CAPTURE: i64 = 300_000_000;
const GRAVES: [u32; 7] = [751, 689, 729, 169, 749, 690, 750];
const NAMES: [u32; 15] = [
    768, 771, 773, 775, 777, 779, 782, 769, 770, 772, 774, 776, 778, 780, 781,
];
// GetWorldStateType uses the event variant directly, including assaulted = 0.
const ICONS: [[u32; 4]; 15] = [
    [1326, 1325, 1328, 1327],
    [1335, 1333, 1336, 1334],
    [1304, 1302, 1303, 1301],
    [1343, 1341, 1344, 1342],
    [1348, 1346, 1349, 1347],
    [1339, 1337, 1340, 1338],
    [1331, 1329, 1332, 1330],
    [1375, 1361, 1378, 1370],
    [1374, 1362, 1379, 1371],
    [1376, 1363, 1380, 1372],
    [1377, 1364, 1381, 1373],
    [1390, 1368, 1395, 1385],
    [1389, 1367, 1394, 1384],
    [1388, 1366, 1393, 1383],
    [1387, 1365, 1392, 1382],
];
const MINES: [[u32; 3]; 2] = [[1358, 1359, 1360], [1355, 1356, 1357]];
const MINE_TICK: i64 = 45_000_000;
const RECLAIM: i64 = 1_200_000_000;
const GOOD: [u32; 2] = [8173, 8213];

fn home(node: u8) -> u8 {
    match node {
        0..=2 | 7..=10 => 0,
        SNOWFALL => NEUTRAL,
        _ => 1,
    }
}

fn reset_event(event: u8) -> Option<u8> {
    Some(match event {
        0..=14 => home(event) * 2 + 1,
        15..=21 => home(event - 15) * 4,
        22..=29 => home(event - 15) * 2 + 1,
        30..=37 => home(event - 23) * 4,
        46 | 47 | 50 | 51 => NEUTRAL,
        48 | 49 | 52..=62 | 65..=69 | 100 | 101 | event::DOOR | event::GHOST_GATE => 0,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Assault,
    Defense,
    Capture,
}

impl Change {
    fn banner_delay(self) -> u32 {
        match self {
            Self::Assault => 1,
            Self::Defense | Self::Capture => 5,
        }
    }

    fn sound(self, team: u8, tower: bool) -> Option<u32> {
        match self {
            Self::Assault => Some([8212, 8174][team as usize]),
            Self::Defense if tower => Some(8192),
            Self::Defense => Some(GOOD[team as usize]),
            Self::Capture => None,
        }
    }
}

impl AlteracNode {
    fn initial(instance_id: u64, node: u8) -> Self {
        Self {
            key: instance_id * 16 + u64::from(node),
            instance_id,
            node,
            variant: home(node) * 2 + 1,
            permanent_owner: home(node),
            defender_tier: 0,
            capture_due_micros: 0,
        }
    }

    fn icon(&self) -> u32 {
        if self.variant == 5 {
            1966
        } else {
            ICONS[self.node as usize][self.variant as usize]
        }
    }

    fn allows_spawn(&self, event: u8, variant: u8) -> bool {
        match event {
            0..=14 => self.variant == variant,
            22..=29 => self.controlled() && self.variant == variant,
            _ => self.controlled() && self.permanent_owner * 4 + self.defender_tier == variant,
        }
    }

    fn controlled(&self) -> bool {
        self.variant & 1 == 1
    }

    fn click(&mut self, phase: u32, variant: u8, side: Side, now: i64) -> Option<Change> {
        let team = side.index();
        if phase != status::IN_PROGRESS || variant != self.variant || self.variant / 2 == team {
            return None;
        }
        // While Snowfall has no permanent owner, either side can restart the assault.
        // At an owned point only its previous (permanent) owner can defend.
        if !self.controlled() && self.permanent_owner != NEUTRAL {
            if self.permanent_owner != team {
                return None;
            }
            self.variant = team * 2 + 1;
            self.capture_due_micros = 0;
            return Some(Change::Defense);
        }
        if self.permanent_owner == team {
            return None;
        }
        self.variant = team * 2;
        self.capture_due_micros = now + CAPTURE;
        Some(Change::Assault)
    }

    fn expire(&mut self, now: i64) -> bool {
        if self.controlled() || now < self.capture_due_micros {
            return false;
        }
        self.permanent_owner = self.variant / 2;
        self.variant += 1;
        self.capture_due_micros = 0;
        true
    }
}

fn nodes(ctx: &ReducerContext, id: u64) -> Vec<AlteracNode> {
    let mut rows: Vec<_> = ctx
        .db
        .game_alterac_node()
        .by_instance()
        .filter(id)
        .collect();
    rows.sort_unstable_by_key(|row| row.node);
    rows
}

fn yell(ctx: &ReducerContext, id: u64, event: u8, line: u32, args: &[u32]) {
    let Some(actor) = battle::event_objects(ctx, id, event)
        .into_iter()
        .find_map(|o| {
            (!o.is_gameobject && o.variant == 0)
                .then(|| ctx.db.game_world_entity().guid().find(o.copy))
                .flatten()
        })
    else {
        return;
    };
    let texts = ctx.db.game_battleground_text();
    let Some(mut text) = texts.id().find(line).map(|row| row.text) else {
        return;
    };
    for arg in args {
        let Some(value) = texts.id().find(*arg) else {
            return;
        };
        text = text.replacen("%s", &value.text, 1);
    }
    let _ = crate::chat::apply_send_chat_to(
        ctx,
        actor,
        0,
        lyracore_shared::chat::broadcast_chat::CREATURE_ZONE_YELL,
        0,
        text,
    );
}

fn complete(ctx: &ReducerContext, id: u64, entry: u32) {
    for player in battle::entered(ctx, id) {
        let guid = player.character_guid;
        let Some(mut quest) = crate::quest::character_quest_row(ctx, guid, entry)
            .filter(|q| q.is_active() && !crate::quest::quest_is_complete(ctx, q))
        else {
            continue;
        };
        for obj in ctx.db.game_quest_objective().by_quest().filter(entry) {
            if let Some(count) = quest.counts.get_mut(usize::from(obj.obj_index)) {
                *count = obj.required_count
            }
        }
        quest.update(ctx);
        crate::quest::event_happened(ctx, guid, entry);
    }
}

fn score(ctx: &ReducerContext, id: u64, team: u8, delta: i32) {
    let table = ctx.db.game_battleground();
    let Some(mut bg) = table.instance_id().find(id) else {
        return;
    };
    let points = if team == 0 {
        &mut bg.alliance_score
    } else {
        &mut bg.horde_score
    };
    *points = points.saturating_add_signed(delta);
    // Zero reinforcements doesn't end AV at this revision.
    battle::set_world_state(ctx, id, 3127 + u32::from(team), *points as i32);
    table.instance_id().update(bg);
}

fn replace_guards(ctx: &ReducerContext, id: u64, event: u8, old: u8, new: u8) {
    if old != new {
        battle::show_event(ctx, id, event, old, false)
    }
    battle::show_event(ctx, id, event, new, true);
    for guard in battle::event_objects(ctx, id, event) {
        if guard.variant == new && !guard.is_gameobject {
            crate::creatures::tick::respawn_corpse(ctx, guard.copy);
        }
    }
}

fn change(
    ctx: &ReducerContext,
    bg: &Battleground,
    old: AlteracNode,
    mut next: AlteracNode,
    action: Change,
) {
    let id = next.instance_id;
    let node = next.node;
    let team = next.variant / 2;
    let tower = node >= 7;
    let variant = next.variant;
    let icon = next.icon();
    if action != Change::Assault {
        next.defender_tier = ctx
            .db
            .game_alterac_valley()
            .instance_id()
            .find(id)
            .map_or(0, |av| av.defender_tier(team));
    }
    let defenders = team * 4 + next.defender_tier;
    // Guide removal can repop ghosts synchronously. Publish ownership first.
    ctx.db.game_alterac_node().key().update(next);
    battle::set_world_state(ctx, id, icon, 1);
    battle::set_world_state(ctx, id, old.icon(), 0);
    if action != Change::Assault {
        let former = old.permanent_owner;
        if tower {
            replace_guards(ctx, id, 15 + node, former * 2 + 1, team * 2 + 1);
            replace_guards(
                ctx,
                id,
                23 + node,
                former * 4 + old.defender_tier,
                defenders,
            );
        } else {
            replace_guards(
                ctx,
                id,
                15 + node,
                former * 4 + old.defender_tier,
                defenders,
            );
        }
    }
    battle::show_event(ctx, id, node, old.variant, false);
    battle::show_event_after(ctx, id, node, variant, action.banner_delay());
    let message = match (tower, action) {
        (true, Change::Capture) => 759,
        (true, Change::Assault) => 760,
        (true, Change::Defense) => 761,
        (false, Change::Capture) => 762,
        (false, Change::Defense) => 763,
        (false, Change::Assault) => 764,
    };
    yell(
        ctx,
        id,
        60,
        message,
        &[NAMES[node as usize], 650 + u32::from(team)],
    );
    if let Some(sound) = action.sound(team, tower) {
        battle::play_sound(ctx, id, sound);
    }
    if action == Change::Capture {
        if tower {
            score(ctx, id, 1 - team, -75);
            award(
                ctx,
                bg,
                team,
                if bg.holiday_at_creation { 18 } else { 12 },
                396,
            );
        }
        complete(
            ctx,
            id,
            (if tower { [7102, 7101] } else { [7081, 7082] })[team as usize],
        );
    }
}

fn initial_states(
    rows: &[AlteracNode],
    av: &AlteracValley,
    playing: bool,
    scores: [u32; 2],
) -> Vec<(u32, i32)> {
    let mut states = Vec::with_capacity(69);
    for row in rows {
        for variant in [0u8, 2, 1, 3] {
            states.push((
                ICONS[row.node as usize][variant as usize],
                i32::from(variant == row.variant),
            ));
        }
    }
    if rows.iter().any(|row| row.variant == 5) {
        states.push((1966, 1))
    }
    states.extend([
        (3127, scores[0] as i32),
        (3128, scores[1] as i32),
        (3134, i32::from(playing)),
        (3133, i32::from(playing)),
    ]);
    for (i, icons) in MINES.iter().enumerate() {
        states.push((icons[av.mine_owners[i] as usize], 1));
        if av.previous_owners[i] != av.mine_owners[i] {
            states.push((icons[av.previous_owners[i] as usize], 0))
        }
    }
    states
}

fn graveyard(
    rows: &[AlteracNode],
    side: Side,
    playing: bool,
    mut distance: impl FnMut(u32) -> Option<f32>,
) -> u32 {
    let mut best = [611, 610][side.index() as usize];
    if !playing {
        return best;
    }
    let mut closest = distance(best).unwrap_or(9_999_999.0);
    for node in rows
        .iter()
        .filter(|n| n.node < 7 && n.variant == side.index() * 2 + 1)
    {
        let grave = GRAVES[node.node as usize];
        if let Some(d) = distance(grave).filter(|d| *d < closest) {
            best = grave;
            closest = d;
        }
    }
    best
}

impl AlteracValley {
    fn reset(instance_id: u64) -> Self {
        Self {
            instance_id,
            mine_owners: vec![NEUTRAL; 2],
            previous_owners: vec![NEUTRAL; 2],
            mine_tick: vec![0; 2],
            mine_reclaim: vec![0; 2],
            dead_captains: 0,
            dead_commanders: 0,
            captain_buff: vec![0; 2],
            snivvle_spoke: false,
            quest_counts: None,
            alliance_armor: 0,
            horde_armor: 0,
        }
    }

    fn take_mine(&mut self, mine: usize, team: u8, now: i64) -> bool {
        self.mine_tick[mine] = now + MINE_TICK;
        if self.mine_owners[mine] == team {
            return false;
        }
        self.previous_owners[mine] = self.mine_owners[mine];
        self.mine_owners[mine] = team;
        self.mine_reclaim[mine] = if team == NEUTRAL { 0 } else { now + RECLAIM };
        true
    }

    fn event_active(&self, event: u8, variant: u8) -> bool {
        match event {
            46 | 47 | 50 | 51 => self.mine_owners[usize::from(event % 2)] == variant,
            52..=59 => self.dead_commanders & (1 << (event - 52)) == 0,
            63 | 64 => self.dead_captains & (1 << (event - 63)) != 0,
            80..=87 | 90..=97 => self.display_variant(event) == Some(variant),
            _ => reset_event(event) == Some(variant),
        }
    }
}

// RESPAWN_STOP leaves living defenders in combat. The normal respawn pass parks
// their copies until a defense or a capture forces that event back on.
pub(crate) fn blocks_respawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if spawn.map_id != 30 || spawn.instance_id == 0 {
        return false;
    }
    let id = spawn.instance_id;
    ctx.db
        .game_battleground_object()
        .by_copy()
        .filter(spawn.guid)
        .filter(|o| !o.is_gameobject && o.instance_id == id && o.event != event::NONE)
        .any(|binding| binding_blocked(ctx, id, binding.event, binding.variant))
}

fn binding_blocked(ctx: &ReducerContext, id: u64, event: u8, variant: u8) -> bool {
    if event <= 37 {
        let node = match event {
            0..=14 => event,
            15..=29 => event - 15,
            _ => event - 23,
        };
        let Some(row) = ctx
            .db
            .game_alterac_node()
            .key()
            .find(id * 16 + u64::from(node))
        else {
            return false;
        };
        return !row.allows_spawn(event, variant);
    }
    ctx.db
        .game_alterac_valley()
        .instance_id()
        .find(id)
        .is_some_and(|av| !av.event_active(event, variant))
}

fn mine_changed(ctx: &ReducerContext, av: &AlteracValley, i: usize) {
    let id = av.instance_id;
    let team = av.mine_owners[i];
    let old = av.previous_owners[i];
    battle::set_world_state(ctx, id, MINES[i][team as usize], 1);
    battle::set_world_state(ctx, id, MINES[i][old as usize], 0);
    for event in [50 + i as u8, 46 + i as u8] {
        // Unlike node captures, the previous mine occupants can fight their replacements.
        for o in battle::event_objects(ctx, id, event) {
            if o.is_gameobject && o.variant == old {
                crate::gameobject::show_for_events(ctx, o.copy, false);
            }
        }
        battle::show_event(ctx, id, event, team, true);
    }
    if team != NEUTRAL {
        battle::play_sound(ctx, id, GOOD[team as usize]);
        yell(ctx, id, 60, 765, &[650 + u32::from(team), 766 + i as u32]);
        complete(ctx, id, [7122, 7124][team as usize]);
    }
}

fn cast_team(ctx: &ReducerContext, id: u64, team: u8, spell: u32) {
    for player in battle::entered(ctx, id)
        .into_iter()
        .filter(|p| p.side == team)
    {
        let guid = player.character_guid;
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            let _ = crate::spell::cast_triggered(ctx, guid, spell, unit.level as u8, guid);
        }
    }
}

fn award(ctx: &ReducerContext, bg: &Battleground, team: u8, rep: i32, honor: u32) {
    for p in battle::entered(ctx, bg.instance_id)
        .into_iter()
        .filter(|p| p.side == team)
    {
        let guid = p.character_guid;
        rewards::reputation(ctx, guid, [730, 729][team as usize], rep);
        if honor > 0 && crate::honor::award_bonus(ctx, guid, honor) {
            battle::score(ctx, guid, |row| row.bonus_honor += honor);
        }
    }
}

// At level 60 a rank-one kill is worth 198. Only selected rewards scale with match age.
fn timed_honor(bg: &Battleground, now: i64, kills: u32) -> u32 {
    let hours = super::elapsed_ms(bg.prepared_micros, now) as f32 / 3_600_000.0;
    ((kills * 198) as f32 * 60_f32.powf(hours.min(1.0) - 1.0)) as u32
}

pub(super) fn end_rewards(ctx: &ReducerContext, bg: &Battleground, now: i64) {
    let id = bg.instance_id;
    let Some(av) = ctx.db.game_alterac_valley().instance_id().find(id) else {
        return;
    };
    let rows = nodes(ctx, id);
    let rep = if bg.holiday_at_creation { 18 } else { 12 };
    for team in [0, 1] {
        let held = rows
            .iter()
            .filter(|n| n.controlled() && n.permanent_owner == team);
        let towers = held
            .clone()
            .filter(|n| n.node >= 7 && home(n.node) == team)
            .count() as u32;
        // EndBattleGround counts all controlled points except the two base graveyards.
        let graves = held.filter(|n| !matches!(n.node, 0 | 6)).count() as u32;
        let mines = av
            .mine_owners
            .iter()
            .filter(|&&owner| owner == team)
            .count() as u32;
        for (count, reputation, kills) in [(towers, rep, 3), (graves, rep, 1), (mines, 2 * rep, 1)]
        {
            if count != 0 {
                award(
                    ctx,
                    bg,
                    team,
                    count as i32 * reputation,
                    timed_honor(bg, now, count * kills),
                )
            }
        }
        if av.dead_captains & (1 << team) == 0 {
            award(
                ctx,
                bg,
                team,
                if bg.holiday_at_creation { 175 } else { 125 },
                594,
            );
        }
    }
}

fn mine_event(expert: u32) -> Option<u8> {
    match expert {
        13597 => Some(100),
        13598 => Some(101),
        _ => None,
    }
}

#[test]
fn only_explosives_experts_remove_their_sides_mines() {
    assert_eq!(mine_event(13597), Some(100));
    assert_eq!(mine_event(13598), Some(101));
    assert_eq!(mine_event(13356), None);
    assert_eq!(mine_event(13357), None);
}

pub(crate) fn creature_died(
    ctx: &ReducerContext,
    id: u64,
    guid: u64,
    entry: u32,
    killer: Option<u64>,
) {
    if let Some(event) = mine_event(entry) {
        if ctx
            .db
            .game_battleground()
            .instance_id()
            .find(id)
            .is_some_and(|bg| u32::from(bg.status) == status::IN_PROGRESS)
        {
            battle::show_event(ctx, id, event, 0, false);
        }
        return;
    }
    let Some(mut binding) = ctx
        .db
        .game_battleground_object()
        .by_copy()
        .filter(guid)
        .find(|o| !o.is_gameobject && o.instance_id == id)
    else {
        return;
    };
    // npc_WarMasterAI::JustDied permanently retires this copy. Neither the
    // normal respawn pass nor a tower defense may select it again.
    if (22..=29).contains(&binding.event) && crate::creatures::alterac_command::warmaster(entry) {
        binding.variant = event::NONE;
        ctx.db.game_battleground_object().id().update(binding);
        return;
    }
    let Some((bg, player)) = killer
        .and_then(|k| super::participation(ctx, k))
        .filter(|(bg, p)| {
            p.entered && bg.instance_id == id && u32::from(bg.status) == status::IN_PROGRESS
        })
    else {
        return;
    };
    let table = ctx.db.game_alterac_valley();
    let Some(mut av) = table.instance_id().find(id) else {
        return;
    };
    let event = binding.event;
    let holiday = bg.holiday_at_creation;
    let now = super::now_micros(ctx);
    match event {
        61 | 62 => {
            let team = 62 - event;
            cast_team(ctx, id, team, 23658);
            award(
                ctx,
                &bg,
                team,
                if holiday { 525 } else { 350 },
                timed_honor(&bg, now, 6),
            );
            yell(ctx, id, 60, 789 + u32::from(team), &[]);
            battle::end(ctx, &bg, Side::from_index(team));
            return;
        }
        48 | 49 => {
            let team = event - 48;
            if av.dead_captains & (1 << team) != 0 {
                return;
            }
            av.dead_captains |= 1 << team;
            award(ctx, &bg, 1 - team, if holiday { 185 } else { 125 }, 594);
            score(ctx, id, team, -100);
            battle::show_event(ctx, id, 63 + team, 0, true);
        }
        52..=59 | 68 | 69 => {
            let team = if event < 60 {
                u8::from(event < 56)
            } else {
                69 - event
            };
            if event < 60 {
                av.dead_commanders |= 1 << (event - 52);
            }
            award(ctx, &bg, team, if holiday { 18 } else { 12 }, 198);
            if event == 54 {
                complete(ctx, id, 7281)
            }
            if event == 57 {
                complete(ctx, id, 7282)
            }
        }
        46 | 47 => {
            let i = usize::from(event - 46);
            if av.take_mine(i, player.side, now) {
                mine_changed(ctx, &av, i)
            } else {
                complete(ctx, id, [7122, 7124][player.side as usize])
            }
        }
        _ => return,
    }
    table.instance_id().update(av);
}

fn next_buff(ctx: &ReducerContext, now: i64) -> i64 {
    now + ctx.rng().gen_range(2i64..=6) * 60_000_000
}

pub(super) fn preparing(ctx: &ReducerContext, bg: &Battleground, now: i64) {
    if super::elapsed_ms(bg.created_micros, now) < 70_000 {
        return;
    }
    let table = ctx.db.game_alterac_valley();
    if let Some(mut av) = table
        .instance_id()
        .find(bg.instance_id)
        .filter(|av| !av.snivvle_spoke)
    {
        av.snivvle_spoke = true;
        table.instance_id().update(av);
        yell(ctx, bg.instance_id, 65, 791, &[]);
    }
}

fn update_timers(ctx: &ReducerContext, bg: &Battleground, now: i64) {
    let id = bg.instance_id;
    let table = ctx.db.game_alterac_valley();
    let Some(mut av) = table.instance_id().find(id) else {
        return;
    };
    let mut changed = false;
    for i in [1usize, 0] {
        if now > av.captain_buff[i] && av.dead_captains & (1 << i) == 0 {
            cast_team(ctx, id, i as u8, [23693, 22751][i]);
            yell(ctx, id, 48 + i as u8, 793 - i as u32, &[]);
            av.captain_buff[i] = next_buff(ctx, now);
            changed = true;
        }
        let owner = av.mine_owners[i];
        if owner == NEUTRAL {
            continue;
        }
        if now >= av.mine_tick[i] {
            score(ctx, id, owner, 1);
            av.mine_tick[i] = now + MINE_TICK;
            changed = true;
        }
        if now >= av.mine_reclaim[i] && av.take_mine(i, NEUTRAL, now) {
            mine_changed(ctx, &av, i);
            changed = true;
        }
    }
    if changed {
        table.instance_id().update(av);
    }
}

impl Rules for Alterac {
    fn created(&self, ctx: &ReducerContext, bg: &Battleground) {
        let id = bg.instance_id;
        ctx.db
            .game_alterac_valley()
            .insert(AlteracValley::reset(id));
        for node in 0..15 {
            ctx.db
                .game_alterac_node()
                .insert(AlteracNode::initial(id, node));
        }
        let mut events = std::collections::BTreeSet::new();
        for object in battle::objects(ctx, id) {
            if object.event == event::NONE {
                continue;
            }
            events.insert((
                reset_event(object.event) != Some(object.variant),
                object.event,
                object.variant,
            ));
            if !object.is_gameobject {
                let spawns = ctx.db.game_creature_spawn();
                if let Some(mut spawn) = spawns.guid().find(object.copy) {
                    spawn.set_respawn_secs(120);
                    spawns.guid().update(spawn);
                }
            }
        }
        // Hide last so an object with several links requires every link to be active.
        for (hidden, event, variant) in events {
            battle::show_event(ctx, id, event, variant, !hidden);
        }
    }

    fn started(&self, ctx: &ReducerContext, bg: &Battleground) {
        let id = bg.instance_id;
        battle::open_gates(ctx, id);
        battle::show_event(ctx, id, event::GHOST_GATE, 0, false);
        for state in [3134, 3133] {
            battle::set_world_state(ctx, id, state, 1)
        }
        let table = ctx.db.game_alterac_valley();
        if let Some(mut av) = table.instance_id().find(id) {
            let now = super::now_micros(ctx);
            av.captain_buff = vec![next_buff(ctx, now), next_buff(ctx, now)];
            table.instance_id().update(av);
        }
    }

    fn tick(&self, ctx: &ReducerContext, bg: &Battleground, now: i64) {
        preparing(ctx, bg, now);
        update_timers(ctx, bg, now);
        for mut row in nodes(ctx, bg.instance_id) {
            if row.controlled() {
                continue;
            }
            let old = row.clone();
            if row.expire(now) {
                change(ctx, bg, old, row, Change::Capture)
            }
        }
    }

    fn destroyed(&self, ctx: &ReducerContext, bg: &Battleground) {
        crate::creatures::alterac_troops::destroyed(ctx, bg.instance_id);
        ctx.db
            .game_alterac_node()
            .by_instance()
            .delete(bg.instance_id);
        ctx.db
            .game_alterac_valley()
            .instance_id()
            .delete(bg.instance_id);
    }

    fn object_used(
        &self,
        ctx: &ReducerContext,
        bg: &Battleground,
        player: &BattlegroundPlayer,
        object: &GameObject,
    ) {
        let id = bg.instance_id;
        if object.despawned
            || !player.entered
            || object.instance_id != id
            || player.instance_id != id
        {
            return;
        }
        let Some(side) = Side::from_index(player.side) else {
            return;
        };
        let Some(event) = ctx
            .db
            .game_battleground_object()
            .by_copy()
            .filter(object.guid)
            .find(|o| o.is_gameobject && o.instance_id == id && o.event < 15)
        else {
            return;
        };
        let Some(old) = ctx
            .db
            .game_alterac_node()
            .key()
            .find(id * 16 + u64::from(event.event))
        else {
            return;
        };
        let mut row = old.clone();
        let Some(action) = row.click(
            u32::from(bg.status),
            event.variant,
            side,
            super::now_micros(ctx),
        ) else {
            return;
        };
        change(ctx, bg, old, row, action);
        battle::score(ctx, player.character_guid, |p| {
            match (event.event >= 7, action) {
                (false, Change::Assault) => p.objective_1 += 1,
                (false, Change::Defense) => p.objective_2 += 1,
                (true, Change::Assault) => p.towers_assaulted += 1,
                (true, Change::Defense) => p.towers_defended += 1,
                (_, Change::Capture) => unreachable!(),
            }
        });
    }

    fn area_trigger(
        &self,
        ctx: &ReducerContext,
        _: &Battleground,
        player: &BattlegroundPlayer,
        trigger: u32,
    ) -> bool {
        match (player.side, trigger) {
            (0, 2608) | (1, 2606) => {
                super::leave(ctx, player.character_guid, Departure::Deserts);
                true
            }
            (_, 3326..=3331) => true,
            _ => false,
        }
    }

    fn player_killed(&self, ctx: &ReducerContext, bg: &Battleground, victim: &BattlegroundPlayer) {
        if !crate::spell::has_aura(ctx, victim.character_guid, 27827) {
            score(ctx, bg.instance_id, victim.side, -1)
        }
    }

    fn player_left(&self, _: &ReducerContext, _: &Battleground, _: &BattlegroundPlayer) {}
    fn flag_removed(&self, _: &ReducerContext, _: &Battleground, _: &BattlegroundPlayer) {}
    fn world_states(&self, ctx: &ReducerContext, bg: &Battleground) -> Vec<(u32, i32)> {
        let Some(av) = ctx
            .db
            .game_alterac_valley()
            .instance_id()
            .find(bg.instance_id)
        else {
            return vec![];
        };
        initial_states(
            &nodes(ctx, bg.instance_id),
            &av,
            u32::from(bg.status) == status::IN_PROGRESS,
            [bg.alliance_score, bg.horde_score],
        )
    }

    fn graveyard(
        &self,
        ctx: &ReducerContext,
        bg: &Battleground,
        side: Side,
        at: (f32, f32),
    ) -> u32 {
        graveyard(
            &nodes(ctx, bg.instance_id),
            side,
            u32::from(bg.status) == status::IN_PROGRESS,
            |id| {
                battle::safe_loc(ctx, id, None)
                    .map(|loc| (loc.x - at.0).powi(2) + (loc.y - at.1).powi(2))
            },
        )
    }

    fn spirit_guide_side(&self, entry: u32) -> Option<Side> {
        match entry {
            13116 => Some(Side::Alliance),
            13117 => Some(Side::Horde),
            _ => None,
        }
    }

    fn flag_carriers(&self, _: &ReducerContext, _: &Battleground, _: Side) -> Vec<u64> {
        vec![]
    }

    fn text(&self, line: Announcement) -> u32 {
        match line {
            Announcement::OneMinute => 10638,
            Announcement::HalfMinute => 10639,
            Announcement::Begun => 10640,
            Announcement::Wins(Side::Alliance) => 7335,
            Announcement::Wins(Side::Horde) => 7336,
        }
    }

    fn bonus_honor(&self, reward: Reward, _: u8) -> u32 {
        match reward {
            Reward::HolidayCompleted => 1584,
            Reward::HolidayWon => 396,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::battleground::{self as shared, ALTERAC_VALLEY};

    fn reset_nodes() -> Vec<AlteracNode> {
        (0..15).map(|node| AlteracNode::initial(17, node)).collect()
    }

    #[test]
    fn alterac_opens_with_faction_bases_neutral_snowfall_and_two_neutral_mines() {
        let rules = super::super::rules::of(shared::kind_of_map(30).unwrap()).unwrap();
        assert_eq!(shared::map_of(ALTERAC_VALLEY), Some(30));
        assert_eq!(rules.text(Announcement::OneMinute), 10638);
        assert_eq!(rules.text(Announcement::HalfMinute), 10639);
        assert_eq!(rules.text(Announcement::Begun), 10640);
        assert_eq!(reset_event(event::DOOR), Some(0));
        assert_eq!(reset_event(event::GHOST_GATE), Some(0));
        assert_eq!(reset_event(18), Some(8));
        assert_eq!(reset_event(63), None);
        let rows = reset_nodes();
        let av = AlteracValley::reset(17);
        assert_eq!(
            rows.iter().map(|n| n.variant).collect::<Vec<_>>(),
            [1, 1, 1, 5, 3, 3, 3, 1, 1, 1, 1, 3, 3, 3, 3]
        );
        for row in &rows {
            assert_eq!(reset_event(row.node), Some(row.variant));
        }
        let waiting = initial_states(&rows, &av, false, [INITIAL_SCORE; 2]);
        assert_eq!(
            &waiting[60..],
            &[
                (1966, 1),
                (3127, 600),
                (3128, 600),
                (3134, 0),
                (3133, 0),
                (1360, 1),
                (1357, 1)
            ]
        );
        let started = initial_states(&rows, &av, true, [600; 2]);
        assert_eq!(&started[63..65], &[(3134, 1), (3133, 1)]);
    }

    #[test]
    fn snowfall_click_assaults_the_neutral_graveyard_only_during_play() {
        for (side, variant, icon, sound) in [
            (Side::Alliance, 0, 1343, 8212),
            (Side::Horde, 2, 1344, 8174),
        ] {
            let mut n = AlteracNode::initial(17, SNOWFALL);
            assert_eq!(n.icon(), 1966);
            assert_eq!(n.click(status::WAIT_JOIN, 5, side, 10), None);
            assert_eq!(n.click(status::WAIT_LEAVE, 5, side, 10), None);
            assert_eq!(n.click(status::IN_PROGRESS, 0, side, 10), None);
            let action = n.click(status::IN_PROGRESS, 5, side, 10).unwrap();
            assert_eq!(action, Change::Assault);
            assert_eq!(action.banner_delay(), 1);
            assert_eq!(action.sound(side.index(), false), Some(sound));
            assert_eq!(
                (n.variant, n.icon(), n.capture_due_micros),
                (variant, icon, 300_000_010)
            );
            assert_eq!(n.click(status::IN_PROGRESS, variant, side, 40), None);
            assert_eq!(n.click(status::IN_PROGRESS, 5, side.other(), 50), None);
            assert_eq!(n.capture_due_micros, 300_000_010);
        }
    }

    #[test]
    fn contesting_neutral_snowfall_restarts_five_minutes_and_only_the_last_assault_captures() {
        let mut n = AlteracNode::initial(17, SNOWFALL);
        for (at, side, variant) in [
            (0, Side::Alliance, 5),
            (290_000_000, Side::Horde, 0),
            (410_000_000, Side::Alliance, 2),
        ] {
            assert_eq!(
                n.click(status::IN_PROGRESS, variant, side, at),
                Some(Change::Assault)
            );
            assert_eq!(n.permanent_owner, NEUTRAL);
            assert!(!n.allows_spawn(18, side.index() * 4));
        }
        assert!(!n.expire(709_999_999));
        assert!(n.expire(710_000_000));
        assert_eq!(
            (n.permanent_owner, n.variant, n.icon(), n.capture_due_micros),
            (0, 1, 1341, 0)
        );
        assert!(n.allows_spawn(18, 0));
        assert!(!n.expire(990_000_000));
        assert_eq!(Change::Capture.banner_delay(), 5);
        assert_eq!(Change::Capture.sound(0, false), None);
    }

    #[test]
    fn a_defense_restores_the_owner_cancels_capture_and_reopens_the_graveyard() {
        let mut n = AlteracNode::initial(17, SNOWFALL);
        let closest = |node: &AlteracNode, side| {
            graveyard(std::slice::from_ref(node), side, true, |id| {
                Some(if id == 169 { 1.0 } else { 20.0 })
            })
        };
        for (owner, icon, sound) in [(Side::Horde, 1342, 8213), (Side::Alliance, 1341, 8173)] {
            let attacker = owner.other();
            assert_eq!(
                n.click(status::IN_PROGRESS, n.variant, owner, 0),
                Some(Change::Assault)
            );
            assert!(n.expire(CAPTURE));
            assert_eq!(closest(&n, owner), 169);
            assert_ne!(closest(&n, attacker), 169);
            assert_eq!(
                n.click(status::IN_PROGRESS, n.variant, owner, CAPTURE),
                None
            );
            assert_eq!(
                n.click(status::IN_PROGRESS, n.variant, attacker, CAPTURE),
                Some(Change::Assault)
            );
            assert_ne!(closest(&n, owner), 169);
            assert_ne!(closest(&n, attacker), 169);
            let defense = n
                .click(status::IN_PROGRESS, n.variant, owner, CAPTURE + 1)
                .unwrap();
            assert_eq!(defense, Change::Defense);
            assert_eq!(defense.sound(owner.index(), false), Some(sound));
            assert_eq!(defense.banner_delay(), 5);
            assert_eq!((n.capture_due_micros, n.icon()), (0, icon));
            assert!(!n.expire(2 * CAPTURE));
            assert_eq!(closest(&n, owner), 169);
        }
    }

    #[test]
    fn late_join_icons_follow_assault_and_capture_and_a_new_instance_resets() {
        let mut rows = reset_nodes();
        let mut av = AlteracValley::reset(17);
        assert!(av.take_mine(0, 1, 20));
        assert_eq!(
            (av.mine_tick[0], av.mine_reclaim[0]),
            (45_000_020, 1_200_000_020)
        );
        assert_eq!(
            rows[3].click(status::IN_PROGRESS, 5, Side::Horde, 0),
            Some(Change::Assault)
        );
        let contested = initial_states(&rows, &av, true, [599, 601]);
        assert_eq!(
            &contested[12..16],
            &[(1343, 0), (1344, 1), (1341, 0), (1342, 0)]
        );
        assert!(!contested.iter().any(|&(id, _)| id == 1966));
        assert_eq!(
            &contested[60..],
            &[
                (3127, 599),
                (3128, 601),
                (3134, 1),
                (3133, 1),
                (1359, 1),
                (1360, 0),
                (1357, 1)
            ]
        );
        assert!(rows[3].expire(CAPTURE));
        let captured = initial_states(&rows, &av, true, [599, 601]);
        assert_eq!(
            &captured[12..16],
            &[(1343, 0), (1344, 0), (1341, 0), (1342, 1)]
        );
        let fresh = AlteracNode::initial(18, SNOWFALL);
        assert_ne!(fresh.key, rows[3].key);
        assert_eq!((fresh.icon(), fresh.capture_due_micros), (1966, 0));
        assert_eq!(AlteracValley::reset(18).mine_owners, [NEUTRAL; 2]);
    }

    #[test]
    fn tower_defense_restores_both_guard_events_and_capture_switches_them() {
        let mut tower = AlteracNode::initial(17, 10);
        assert_eq!(
            tower.click(status::IN_PROGRESS, 1, Side::Horde, 0),
            Some(Change::Assault)
        );
        assert!(!tower.allows_spawn(25, 1));
        assert!(!tower.allows_spawn(33, 0));
        let defense = tower
            .click(status::IN_PROGRESS, 2, Side::Alliance, 10)
            .unwrap();
        assert_eq!(defense.sound(0, true), Some(8192));
        assert!(tower.allows_spawn(25, 1));
        assert!(!tower.allows_spawn(25, event::NONE));
        assert!(tower.allows_spawn(33, 0));
        assert_eq!(
            tower.click(status::IN_PROGRESS, 1, Side::Horde, 20),
            Some(Change::Assault)
        );
        assert!(tower.expire(20 + CAPTURE));
        assert!(tower.allows_spawn(25, 3));
        assert!(!tower.allows_spawn(25, event::NONE));
        assert!(tower.allows_spawn(33, 4));
        assert!(!tower.allows_spawn(25, 1));
    }
}
