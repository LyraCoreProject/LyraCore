//! World-wide item discovery is independent of who currently owns the last copy.
use crate::{
    auction::game_auction,
    game_item_instance, game_item_template, game_npc_vendor, game_quest_objective,
    game_quest_reward_choice, game_quest_reward_item, game_quest_template, game_spell_effect,
    game_spell_reagent, game_spell_tool, game_start_item,
    helpers::require_operator,
    items::tables::game_item_wrapper,
    mail::game_mail,
    quest::{game_quest_source_requirement, objective_kind},
};
use spacetimedb::{reducer, table, ReducerContext, Table};

#[table(accessor = game_item_discovery_policy)]
struct DiscoveryPolicy {
    #[primary_key]
    id: u8,
    enabled: bool,
}

#[table(accessor = game_discovered_item)]
struct DiscoveredItem {
    #[primary_key]
    entry: u32,
}
crate::outside_table_catalog!(game_item_discovery_policy, game_discovered_item);

pub(crate) fn mark(ctx: &ReducerContext, entry: u32) {
    let known = ctx.db.game_discovered_item();
    if entry != 0 && known.entry().find(entry).is_none() {
        known.insert(DiscoveredItem { entry });
    }
}

fn includes(
    privileged: bool,
    restricted: bool,
    extra_flags: u32,
    known: impl FnOnce() -> bool,
) -> bool {
    const MAIL_STATIONERY: u32 = 1;
    privileged || !restricted || extra_flags & MAIL_STATIONERY != 0 || known()
}

fn restrictions(policy: Option<DiscoveryPolicy>) -> bool {
    policy.is_none_or(|row| row.enabled)
}

#[test]
fn discovery_is_restricted_until_an_operator_opts_out() {
    assert!(restrictions(None));
    for enabled in [true, false] {
        assert_eq!(
            restrictions(Some(DiscoveryPolicy { id: 0, enabled })),
            enabled
        );
    }
}

pub(super) fn visible(
    ctx: &ReducerContext,
    privileged: bool,
    entry: u32,
    extra_flags: u32,
) -> bool {
    let restricted = restrictions(ctx.db.game_item_discovery_policy().id().find(0));
    includes(privileged, restricted, extra_flags, || {
        ctx.db.game_discovered_item().entry().find(entry).is_some()
    })
}

#[reducer]
pub fn set_item_discovery_restrictions(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    require_operator(ctx)?;
    let policy = ctx.db.game_item_discovery_policy();
    policy.id().delete(0);
    policy.insert(DiscoveryPolicy { id: 0, enabled });
    if enabled {
        seed(ctx);
    }
    Ok(())
}

// Older realms can lack both the policy and the index of public items.
// Save the default with the index so later repairs skip the full scan.
pub(crate) fn initialize(ctx: &ReducerContext) {
    let policy = ctx.db.game_item_discovery_policy();
    if policy.id().find(0).is_none() {
        seed(ctx);
        policy.insert(DiscoveryPolicy {
            id: 0,
            enabled: true,
        });
    }
}

pub(crate) fn seed(ctx: &ReducerContext) {
    let db = &ctx.db;
    let mut entries = std::collections::BTreeSet::new();
    entries.extend(db.game_item_instance().iter().map(|r| r.entry));
    entries.extend(db.game_auction().iter().map(|r| r.item_entry));
    entries.extend(db.game_mail().iter().map(|r| r.item_entry));
    entries.extend(db.game_npc_vendor().iter().map(|r| r.item_entry));
    entries.extend(db.game_start_item().iter().map(|r| r.item_entry));
    entries.extend(db.game_item_template().iter().map(|r| r.wrapped_gift));
    entries.extend(db.game_item_wrapper().iter().map(|r| r.gift_entry));
    entries.extend(db.game_spell_reagent().iter().map(|r| r.item_entry));
    entries.extend(
        db.game_spell_tool()
            .iter()
            .flat_map(|row| [row.first_item, row.second_item]),
    );
    entries.extend(
        db.game_spell_effect()
            .iter()
            .filter(|r| r.kind == crate::spell::E_CREATE_ITEM && r.p0 > 0)
            .map(|r| r.p0 as u32),
    );
    entries.extend(db.game_quest_template().iter().map(|r| r.src_item));
    entries.extend(
        db.game_quest_source_requirement()
            .iter()
            .map(|r| r.item_entry),
    );
    entries.extend(
        db.game_quest_objective()
            .iter()
            .filter(|r| r.kind == objective_kind::COLLECT_ITEM)
            .map(|r| r.target_entry),
    );
    entries.extend(db.game_quest_reward_choice().iter().map(|r| r.item_entry));
    entries.extend(db.game_quest_reward_item().iter().map(|r| r.item_entry));
    for entry in entries {
        mark(ctx, entry);
    }
}

#[test]
fn ordinary_item_queries_hide_only_undiscovered_non_stationery_when_restricted() {
    assert!(!includes(false, true, 2, || false));
    assert!(includes(false, true, 0, || true));
    assert!(includes(true, true, 0, || unreachable!()));
    assert!(includes(false, false, 0, || unreachable!()));
    assert!(includes(false, true, 1, || unreachable!()));
}
