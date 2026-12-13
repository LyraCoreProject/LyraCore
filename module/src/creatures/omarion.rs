//! Master Craftsman Omarion (instance_naxxramas.cpp).
use crate::{
    game_item_instance, game_world_entity, items, reputation,
    skill::{
        self,
        skill_line::{BLACKSMITHING, LEATHERWORKING, TAILORING},
    },
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 16365;
const ARGENT_DAWN: u32 = 529;
const REVERED: u8 = 6;
const EXALTED: u8 = 7;
const HANDBOOK: u32 = 22719;
const FAREWELL: &str = "I need to go. Evil stirs. Die well, Omarion.";

struct Recipe {
    skill: u32,
    rank: u8,
    pattern: u32,
    craft: u32,
    name: &'static str,
}

impl Recipe {
    const fn new(skill: u32, rank: u8, pattern: u32, craft: u32, name: &'static str) -> Self {
        Self {
            skill,
            rank,
            pattern,
            craft,
            name,
        }
    }

    fn can_learn(&self, rank: u8, skill: u32, known: bool) -> bool {
        rank >= self.rank && skill >= 300 && !known
    }
}

// Display order matters, especially the interleaved leather and mail recipes.
// The Glacial Vest pattern is named Glacial Gloves in spell_template.
const RECIPES: &[Recipe] = &[
    Recipe::new(TAILORING, REVERED, 28212, 28205, "Glacial Gloves"),
    Recipe::new(TAILORING, REVERED, 28215, 28209, "Glacial Wrists"),
    Recipe::new(TAILORING, EXALTED, 28213, 28207, "Glacial Vest"),
    Recipe::new(TAILORING, EXALTED, 28214, 28208, "Glacial Cloak"),
    Recipe::new(BLACKSMITHING, REVERED, 28248, 28243, "Icebane Gauntlets"),
    Recipe::new(BLACKSMITHING, REVERED, 28249, 28244, "Icebane Bracers"),
    Recipe::new(BLACKSMITHING, EXALTED, 28245, 28242, "Icebane Breastplate"),
    Recipe::new(LEATHERWORKING, REVERED, 28229, 28220, "Polar Gloves"),
    Recipe::new(LEATHERWORKING, REVERED, 28232, 28223, "Icy Scale Gauntlets"),
    Recipe::new(LEATHERWORKING, REVERED, 28230, 28221, "Polar Bracers"),
    Recipe::new(LEATHERWORKING, REVERED, 28233, 28224, "Icy Scale Bracers"),
    Recipe::new(LEATHERWORKING, EXALTED, 28228, 28219, "Polar Tunic"),
    Recipe::new(
        LEATHERWORKING,
        EXALTED,
        28231,
        28222,
        "Icy Scale Breastplate",
    ),
];

const PROFESSIONS: &[(u32, &str)] = &[
    (TAILORING, "I am a master tailor, Omarion."),
    (BLACKSMITHING, "I am a master blacksmith, Omarion."),
    (LEATHERWORKING, "I am a master leatherworker, Omarion."),
];

pub(crate) struct Page {
    pub(crate) source: u32,
    pub(crate) text: u32,
    pub(crate) lines: Vec<&'static str>,
}

// scripted_menu stores a single source ID per page. Save the offered professions
// as a mask so gaining a skill cannot redirect a click to another profession.
fn intro(skill: impl Fn(u32) -> u32) -> Page {
    let mut page = Page {
        source: 0,
        text: 8507,
        lines: Vec::new(),
    };
    for (i, &(line, label)) in PROFESSIONS.iter().enumerate() {
        if skill(line) >= 225 {
            page.source |= 1 << i;
            page.lines.push(label);
        }
    }
    page.lines
        .push("Omarion, I am not a craftsman. Can you still help me?");
    page
}

pub(crate) fn hello(ctx: &ReducerContext, player: u64, npc: u64) -> Page {
    if let Some(npc) = ctx.db.game_world_entity().guid().find(npc) {
        let _ = super::rest::play_emote(ctx, npc, Emote::OneshotLaugh.as_int(), 0);
    }
    intro(|line| skill::skill_value(ctx, player, line, false))
}

const CLOSE_ONLY: u32 = u32::MAX;

// The three skill IDs are distinct from intro masks 0..7. Keep the displayed
// tier too, since a gain to Exalted must leave the old farewell a farewell.
const EXALTED_MENU: u32 = 1 << 16;

fn recipes(source: u32) -> impl Iterator<Item = &'static Recipe> {
    RECIPES.iter().filter(move |recipe| {
        recipe.skill == (source & !EXALTED_MENU)
            && (recipe.rank == REVERED || source & EXALTED_MENU != 0)
    })
}

fn profession(source: u32, index: usize, rank: u8) -> Option<Page> {
    let (_, &(line, _)) = PROFESSIONS
        .iter()
        .enumerate()
        .filter(|(i, _)| source & (1 << i) != 0)
        .nth(index)?;
    let source = if rank >= EXALTED {
        line | EXALTED_MENU
    } else {
        line
    };
    let lines = recipes(source).map(|r| r.name).chain([FAREWELL]).collect();
    Some(Page {
        source,
        text: 8508,
        lines,
    })
}

fn handbook(ctx: &ReducerContext, player: u64) -> Page {
    let offered = crate::trade::offered_items(ctx, player);
    let owns_book = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(&player)
        .any(|item| {
            item.entry == HANDBOOK
                && (items::is_carried_slot(item.slot) || items::is_bank_slot(item.slot))
                && !offered.contains(&item.guid)
        });
    if !owns_book {
        let _ = items::grant_item(ctx, player, HANDBOOK, 1);
    }
    Page {
        source: CLOSE_ONLY,
        text: 8516,
        lines: vec!["Thank you, Omarion. You have taken a fatal blow for the team on this day."],
    }
}

/// Native gossip has already checked the interaction and displayed index.
pub(crate) fn select(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    source: u32,
    index: u32,
) -> Option<Page> {
    if source == CLOSE_ONLY {
        return None;
    }
    let player = actor.guid;
    let (rank, _) = reputation::rank_and_war(ctx, player, ARGENT_DAWN)?;
    if rank < REVERED {
        return None;
    }
    if source < 1 << PROFESSIONS.len() {
        if index == source.count_ones() {
            return Some(handbook(ctx, player));
        }
        return profession(source, index as usize, rank);
    }
    let recipe = recipes(source).nth(index as usize)?;
    if recipe.can_learn(
        rank,
        skill::skill_value(ctx, player, recipe.skill, false),
        spell::knows_spell(ctx, player, recipe.craft),
    ) {
        let request = CastRequest::new(player, recipe.pattern, actor.level as u8, player);
        let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
    }
    Some(Page {
        source: CLOSE_ONLY,
        text: 8508,
        lines: vec![FAREWELL],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intro_preserves_filtered_positions_and_always_offers_the_book() {
        let page = intro(|line| if line == BLACKSMITHING { 225 } else { 224 });
        assert_eq!(page.lines.len(), 2);
        assert_eq!(page.lines[0], PROFESSIONS[1].1);
        let smith = profession(page.source, 0, REVERED).unwrap();
        assert_eq!(
            smith.lines,
            ["Icebane Gauntlets", "Icebane Bracers", FAREWELL]
        );
        assert!(recipes(smith.source).nth(2).is_none());
        assert_eq!(intro(|_| 0).lines, page.lines[1..]);
    }

    #[test]
    fn displayed_tiers_and_teaching_spells_follow_menu_order() {
        let page = intro(|_| 300);
        for (index, revered, expected) in [
            (
                0,
                2,
                &[
                    (28212, 28205),
                    (28215, 28209),
                    (28213, 28207),
                    (28214, 28208),
                ][..],
            ),
            (1, 2, &[(28248, 28243), (28249, 28244), (28245, 28242)][..]),
            (
                2,
                4,
                &[
                    (28229, 28220),
                    (28232, 28223),
                    (28230, 28221),
                    (28233, 28224),
                    (28228, 28219),
                    (28231, 28222),
                ][..],
            ),
        ] {
            for (rank, count) in [(REVERED, revered), (EXALTED, expected.len())] {
                let menu = profession(page.source, index, rank).unwrap();
                assert_eq!(menu.lines.len(), count + 1);
                assert_eq!(menu.lines.last(), Some(&FAREWELL));
                assert_eq!(
                    recipes(menu.source)
                        .map(|r| (r.pattern, r.craft))
                        .collect::<Vec<_>>(),
                    expected[..count]
                );
            }
        }
    }

    #[test]
    fn learning_rechecks_current_rank_skill_and_recipe_knowledge() {
        for recipe in RECIPES {
            assert!(recipe.can_learn(recipe.rank, 300, false));
            assert!(!recipe.can_learn(recipe.rank - 1, 300, false));
            assert!(!recipe.can_learn(EXALTED, 299, false));
            assert!(!recipe.can_learn(EXALTED, 300, true));
        }
    }
}
