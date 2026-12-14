//! BattleGroundAV::HandleQuestComplete. NPC reward scripts run independently.
use super::{award, battle, game_alterac_valley, game_world_entity, status, AlteracValley};
use lyracore_shared::chat::broadcast_chat::{SAY, YELL};
use spacetimedb::ReducerContext;

const SCRAPS: usize = 0;
const OFFERINGS: usize = 4;
const MOUNTS: usize = 8;
const COUNTERS: usize = 9;

struct Contribution {
    slot: usize,
    amount: u32,
    reputation: i32,
}

fn contribution(quest: u32) -> Option<Contribution> {
    let (slot, amount, reputation) = match quest {
        7223 | 6781 | 7224 | 6741 => (SCRAPS, 20, 1),
        6942 | 6825 => (1, 1, 1),
        6941 | 6826 => (2, 1, 2),
        6943 | 6827 => (3, 1, 5),
        7386 | 7385 => (OFFERINGS, 5, 5),
        6881 | 6801 => (OFFERINGS, 1, 1),
        5892 | 5893 => (5, 1, 2),
        6982 | 6985 => (6, 1, 3),
        7026 | 7002 => (7, 1, 1),
        7027 | 7001 => (MOUNTS, 1, 1),
        7361..=7368 | 7401 | 7402 | 7421..=7428 => (0, 0, 1),
        _ => return None,
    };
    Some(Contribution {
        slot,
        amount,
        reputation,
    })
}

impl AlteracValley {
    fn contribute(&mut self, team: u8, delivery: &Contribution) -> u32 {
        let counts = self
            .quest_counts
            .get_or_insert_with(|| vec![0; COUNTERS * 2]);
        let count = &mut counts[usize::from(team) * COUNTERS + delivery.slot];
        *count = count.wrapping_add(delivery.amount);
        *count
    }

    // Four rows of crates reset at 500 scraps. The mounts stay out after the
    // first 25, even as subsequent hand-ins cycle through the same events.
    pub(super) fn display_variant(&self, event: u8) -> Option<u8> {
        let (slot, first, step) = match event {
            80..=87 => (SCRAPS, 80, 100),
            90..=97 => (MOUNTS, 90, 5),
            _ => return None,
        };
        let total = self.quest_counts.as_ref()?[usize::from(event % 2) * COUNTERS + slot];
        if total == 0 {
            return None;
        }
        let shown = if slot == SCRAPS { total % 500 } else { total };
        let threshold = (1 + u32::from((event - first) / 2)) * step;
        Some(if shown >= threshold { 0 } else { 2 })
    }
}

pub(crate) fn reward_quest(ctx: &ReducerContext, guid: u64, giver: u64, quest: u32) {
    let Some(delivery) = contribution(quest) else {
        return;
    };
    let Some((bg, player)) = super::super::participation(ctx, guid) else {
        return;
    };
    if !player.entered
        || bg.kind != lyracore_shared::battleground::ALTERAC_VALLEY
        || u32::from(bg.status) != status::IN_PROGRESS
    {
        return;
    }
    let team = player.side;
    award(ctx, &bg, team, delivery.reputation, 0);
    if delivery.amount == 0 {
        return;
    }
    let id = bg.instance_id;
    let table = ctx.db.game_alterac_valley();
    let Some(mut av) = table.instance_id().find(id) else {
        return;
    };
    let first = match delivery.slot {
        SCRAPS => Some(80),
        MOUNTS => Some(90),
        _ => None,
    };
    let events = first
        .into_iter()
        .flat_map(|base| (0..4).map(move |i| base + 2 * i + team));
    let previous: Vec<_> = events
        .map(|event| (event, av.display_variant(event)))
        .collect();
    let count = av.contribute(team, &delivery);
    let av = table.instance_id().update(av);
    for (event, old) in previous {
        let Some(new) = av.display_variant(event) else {
            continue;
        };
        if old != Some(new) {
            if let Some(old) = old {
                battle::show_event(ctx, id, event, old, false);
            }
            battle::show_event(ctx, id, event, new, true);
        }
    }
    let speak = |kind, text: String| {
        if let Some(actor) = ctx.db.game_world_entity().guid().find(giver) {
            let _ = crate::chat::apply_send_chat_to(ctx, actor, 0, kind, 0, text);
        }
    };
    match (delivery.slot, count) {
        (SCRAPS, n) if n.is_multiple_of(100) && !n.is_multiple_of(500) =>
            speak(SAY, "Great! Let's keep those supplies coming, people!".into()),
        (1, 90) | (2, 60) | (3, 30) => {
            let side = if team == 0 { "Stormpike" } else { "the Horde" };
            speak(YELL, format!("Soldiers of {side}, come to my aid! The beacon must be planted."));
        }
        (OFFERINGS, 200) => speak(YELL, if team == 0 {
            "Soldiers of Stormpike, aid and protect us! The Forest Lord has granted us his protection. The portal must now be opened!"
        } else {
            "Soldiers of Frostwolf, come to my aid! The Ice Lord has granted us his protection. He's accepted the offering! The time has come to unleash him upon the Stormpike Army!"
        }.into()),
        (MOUNTS, n) if n.is_multiple_of(5) => {
            if n.is_multiple_of(25) {
                speak(YELL, "The stables are filled up!".into());
            }
            if let Some(owner) = crate::helpers::character_by_guid(ctx, guid) {
                speak(SAY, format!("Thanks for the supplies, {}", owner.name));
            }
        }
        _ => (),
    }
}

#[test]
fn alterac_supplies_and_mounts_advance_only_the_donating_side_and_reset_differently() {
    let mut av = AlteracValley::reset(1);
    assert_eq!(av.display_variant(80), None);
    for i in 1..=25 {
        assert_eq!(av.contribute(0, &contribution(6781).unwrap()), 20 * i);
        assert_eq!(av.contribute(1, &contribution(7001).unwrap()), i);
        assert_eq!(av.display_variant(81), None);
        assert_eq!(av.display_variant(90), None);
        assert_eq!(
            av.display_variant(80),
            Some(if (5..25).contains(&i) { 0 } else { 2 })
        );
        assert_eq!(av.display_variant(97), Some(if i >= 20 { 0 } else { 2 }));
    }
    let blood = contribution(7385).unwrap();
    assert_eq!(blood.reputation, 5);
    assert_eq!(av.contribute(1, &blood), 5);
    assert_eq!(av.contribute(1, &contribution(6801).unwrap()), 6);
    assert!(contribution(0).is_none());
}

// BattleGroundAV::PopulateNode chooses new defenders from the team's total scraps.
// The armorer's gossip tracks a separate level for assault troops.
impl AlteracValley {
    fn scraps(&self, team: u8) -> u32 {
        self.quest_counts
            .as_ref()
            .and_then(|counts| counts.get(usize::from(team) * COUNTERS + SCRAPS))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn defender_tier(&self, team: u8) -> u8 {
        (self.scraps(team) / 500).min(3) as u8
    }

    fn armor(&self, team: u8) -> u8 {
        if team == 0 {
            self.alliance_armor
        } else {
            self.horde_armor
        }
    }

    fn upgrade_available(&self, team: u8, honored: bool) -> bool {
        honored && self.armor(team) < self.defender_tier(team)
    }
}

fn supplies_text(scraps: u32) -> u32 {
    match scraps {
        201..=399 => 6780,
        400..=499 => 6778,
        701..=899 => 6781,
        900..=999 => 6779,
        1201..=1399 => 6783,
        1400..=1499 => 6782,
        _ => 6784,
    }
}

fn armorer(
    ctx: &ReducerContext,
    guid: u64,
    npc: &crate::WorldEntity,
) -> Option<(AlteracValley, u8, bool)> {
    if !matches!(npc.entry, 13257 | 13176) || npc.map_id != 30 {
        return None;
    }
    let (bg, player) = super::super::participation(ctx, guid)?;
    if !player.entered
        || bg.instance_id != npc.instance_id
        || u32::from(bg.status) != status::IN_PROGRESS
    {
        return None;
    }
    let av = ctx
        .db
        .game_alterac_valley()
        .instance_id()
        .find(bg.instance_id)?;
    let honored = [729, 730].into_iter().any(|faction| {
        crate::reputation::rank_and_war(ctx, guid, faction).is_some_and(|(rank, _)| rank >= 5)
    });
    Some((av, player.side, honored))
}

const ARMOR_GREETINGS: [u32; 3] = [6073, 6217, 6218];

pub(crate) fn armor_menu(
    ctx: &ReducerContext,
    guid: u64,
    npc: &crate::WorldEntity,
) -> Option<(u32, u32, Vec<String>)> {
    use super::game_battleground_text;
    let (av, team, honored) = armorer(ctx, guid, npc)?;
    let level = usize::from(av.armor(team));
    let greeting = *ARMOR_GREETINGS.get(level)?;
    let text = |id: u32| {
        ctx.db
            .game_battleground_text()
            .id()
            .find(id)
            .map(|row| row.text)
    };
    let mut options = vec![text(9130)?];
    if av.upgrade_available(team, honored) {
        options.push(text([8718, 8719, 8723][level])?);
    }
    Some((greeting, supplies_text(av.scraps(team)), options))
}

pub(crate) fn upgrade_armor(
    ctx: &ReducerContext,
    guid: u64,
    npc: &crate::WorldEntity,
    greeting: u32,
) {
    let Some((mut av, team, honored)) = armorer(ctx, guid, npc) else {
        return;
    };
    let level = av.armor(team);
    if ARMOR_GREETINGS.get(usize::from(level)) != Some(&greeting)
        || !av.upgrade_available(team, honored)
    {
        return;
    }
    if team == 0 {
        av.alliance_armor += 1;
    } else {
        av.horde_armor += 1;
    }
    let id = av.instance_id;
    let av = ctx.db.game_alterac_valley().instance_id().update(av);
    let speak = |kind, line| {
        if let Some(actor) = ctx.db.game_world_entity().guid().find(npc.guid) {
            let _ = crate::chat::apply_send_chat_to(ctx, actor, 0, kind, 0, line);
        }
    };
    if let Some(owner) = crate::helpers::character_by_guid(ctx, guid) {
        speak(SAY, format!("Thanks for the supplies, {}", owner.name));
    }
    super::cast_team(ctx, id, team, 28418 + u32::from(level));
    let rank = ["Seasoned", "Veteran", "Champion"][usize::from(level)];
    speak(YELL, format!("{rank} units are entering the battle!"));
    if !matches!(av.scraps(team), 500 | 1000 | 1500) {
        return;
    }
    use super::game_alterac_node;
    for mut node in super::nodes(ctx, id)
        .into_iter()
        .filter(|n| n.controlled() && n.permanent_owner == team)
    {
        let old = team * 4 + node.defender_tier;
        node.defender_tier = av.defender_tier(team);
        let new = team * 4 + node.defender_tier;
        let index = node.node;
        ctx.db.game_alterac_node().key().update(node);
        let event = if index >= 7 {
            super::replace_guards(ctx, id, 15 + index, team * 2 + 1, team * 2 + 1);
            23 + index
        } else {
            15 + index
        };
        super::replace_guards(ctx, id, event, old, new);
    }
}

#[test]
fn defenders_use_collected_scraps_while_armor_upgrades_require_honored_and_a_new_tier() {
    let mut av = AlteracValley::reset(1);
    let scraps = contribution(7223).unwrap();
    for _ in 0..24 {
        av.contribute(0, &scraps);
    }
    assert_eq!(supplies_text(av.scraps(0)), 6778);
    assert!(!av.upgrade_available(0, true));
    av.contribute(0, &scraps);
    assert_eq!(av.defender_tier(0), 1);
    assert_eq!(av.defender_tier(1), 0);
    assert!(!av.upgrade_available(0, false));
    assert!(av.upgrade_available(0, true));
    av.alliance_armor = 1;
    assert!(!av.upgrade_available(0, true));
    for _ in 0..75 {
        av.contribute(0, &scraps);
    }
    assert_eq!(av.defender_tier(0), 3);
    av.alliance_armor = 3;
    assert!(!av.upgrade_available(0, true));
}
