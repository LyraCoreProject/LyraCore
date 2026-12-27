use super::*;
use lyracore_shared::auction::market_of;
use spacetimedb::rand::Rng;

#[table(accessor = game_auction_house_bot)]
pub struct BotStock {
    #[primary_key]
    pub id: u32,
    pub item: u32,
    pub stack: u32,
    pub bid: u32,
    pub buyout: u32,
}
crate::outside_table_catalog!(game_auction_house_bot);

#[table(accessor = game_auction_bot_clock)]
pub struct BotClock {
    #[primary_key]
    pub id: u8,
    pub next: u64,
}
crate::outside_table_catalog!(game_auction_bot_clock);

fn setting(ctx: &ReducerContext, key: &str, default: u32) -> u32 {
    crate::package_config::config_row(ctx, "auction", key)
        .and_then(|row| row.value.parse().ok())
        .unwrap_or(default)
}

fn shortage(house: u32, target: u32, houses: impl Iterator<Item = u32>) -> u32 {
    let current = houses
        .filter(|&id| market_of(id) == market_of(house))
        .take(target as usize)
        .count();
    target.saturating_sub(current as u32)
}

pub(super) fn update(ctx: &ReducerContext) {
    if !crate::package_config::enabled(ctx, "auction", "AHBot.Enable") {
        return;
    }
    let now = crate::time::now_secs(ctx);
    let clock = ctx.db.game_auction_bot_clock();
    let Some(mut tick) = clock.id().find(0) else {
        clock.insert(BotClock {
            id: 0,
            next: now + 60,
        });
        return;
    };
    if now < tick.next {
        return;
    }
    tick.next = now + 60;
    clock.id().update(tick);

    let faction = setting(ctx, "AHBot.ah.fid", 120);
    let group = ctx
        .db
        .game_faction_template()
        .id()
        .find(faction)
        .map_or(0, |row| row.faction_group);
    let id = lyracore_shared::auction::house_for_faction_template(faction, group);
    let Some(row) = ctx.db.game_auction_house().id().find(id) else {
        return;
    };
    let house = AuctionHousePolicy {
        id,
        deposit_rate: row.deposit_rate,
        consignment_rate: row.consignment_rate,
    };
    let count = shortage(
        id,
        setting(ctx, "AHBot.itemcount", 2),
        ctx.db.game_auction().iter().map(|auction| auction.house),
    );
    if count == 0 {
        return;
    }
    let entries: Vec<_> = ctx.db.game_auction_house_bot().iter().collect();
    if entries.is_empty() {
        return;
    }
    let created_micros = now as i64 * 1_000_000;
    let minimum = setting(ctx, "Auction.Deposit.Min", 0) as f32;
    let rate = crate::package_config::config_row(ctx, "auction", "Rate.Auction.Deposit")
        .and_then(|row| row.value.parse::<f32>().ok())
        .unwrap_or(1.0);
    // Each attempt counts, including a draw whose template has disappeared.
    for _ in 0..count {
        let entry = &entries[ctx.rng().gen_range(0..entries.len())];
        let Some(template) = ctx.db.game_item_template().entry().find(entry.item) else {
            continue;
        };
        let duration_minutes = [720, 1440, 2880][ctx.rng().gen_range(0..3)];
        let Ok(item_guid) = crate::items::next_item_guid(ctx) else {
            break;
        };
        let Ok(operations) = crate::auth::reserve_guids(ctx, 1, u64::MAX) else {
            break;
        };
        let deposit = template
            .sell_price
            .wrapping_mul(entry.stack)
            .wrapping_mul(duration_minutes / 120);
        let deposit = (deposit as f32 * house.deposit_rate as f32 / 100.0).max(minimum);
        let listing = PreparedListing {
            request: ListingRequest {
                operation_id: *operations.start(),
                seller_guid: 0,
                item_guid,
                house,
                terms: ListingTerms {
                    start_bid: entry.bid,
                    buyout: entry.buyout,
                    duration_minutes,
                },
            },
            snapshot: crate::items::ItemSnapshot {
                entry: entry.item,
                stack_count: entry.stack,
                durability: template.max_durability,
                random_property_id: crate::items::select_property(ctx, &template).unwrap_or(0),
                ..Default::default()
            },
            deposit: (deposit * rate) as u32,
            created_micros,
            expires_micros: created_micros + i64::from(duration_minutes) * MICROS_PER_MINUTE,
        };
        let auction_id = insert_active_auction(ctx, &listing);
        store_receipt(ctx, receipt_from_listing(listing, auction_id))
            .expect("a new Listing has a new operation id");
    }
}

#[test]
fn bot_counts_every_seller_in_the_same_market_before_filling_the_shortfall() {
    assert_eq!(shortage(1, 5, [2, 1, 3, 7, 4].into_iter()), 2);
    assert_eq!(shortage(7, 2, [7, 7, 7].into_iter()), 0);
    assert_eq!(shortage(7, 2, [4, 1].into_iter()), 2);
}
