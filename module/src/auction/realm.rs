use super::*;
use crate::mail_text::game_item_text;

pub(crate) type Reserved = (AuctionOperationReceipt, Option<DynFlags>, DetachedItem);

pub(crate) fn reserve_listing(
    ctx: &ReducerContext,
    operation_id: u64,
    seller_guid: u64,
    auctioneer_guid: u64,
    item_guid: u64,
    terms: ListingTerms,
) -> Result<Reserved, AuctionRefusal> {
    let house = auction_house_for_interaction(ctx, seller_guid, auctioneer_guid)
        .ok_or(AuctionRefusal::Database)?;
    reserve(ctx, operation_id, seller_guid, item_guid, house, terms)
}

/// `reserve_listing` in house 1 at the 15% deposit and 5% cut, with no auctioneer.
#[cfg(feature = "package_test_fixture")]
pub(crate) fn reserve_fixture_listing(
    ctx: &ReducerContext,
    operation_id: u64,
    seller_guid: u64,
    item_guid: u64,
    terms: ListingTerms,
) -> Result<Reserved, AuctionRefusal> {
    let house = AuctionHousePolicy {
        id: 1,
        deposit_rate: 15,
        consignment_rate: 5,
    };
    reserve(ctx, operation_id, seller_guid, item_guid, house, terms)
}

fn reserve(
    ctx: &ReducerContext,
    operation_id: u64,
    seller_guid: u64,
    item_guid: u64,
    house: AuctionHousePolicy,
    terms: ListingTerms,
) -> Result<Reserved, AuctionRefusal> {
    let listing = prepare_from_source(
        &CtxSource { ctx },
        ListingRequest {
            operation_id,
            seller_guid,
            item_guid,
            house,
            terms,
        },
    )?;
    if listing.snapshot.item_text_id != 0
        && ctx
            .db
            .game_item_text()
            .id()
            .find(listing.snapshot.item_text_id)
            .is_none()
    {
        return Err(AuctionRefusal::Database);
    }
    let original = consume_listing_value(ctx, &listing);
    let dynflags = listing.snapshot.dynflags;
    Ok((receipt_from_listing(listing, 0), dynflags, original))
}

pub(crate) fn accept_listing(
    ctx: &ReducerContext,
    receipt: AuctionOperationReceipt,
    dynflags: Option<DynFlags>,
) -> u32 {
    let mut listing = listing_from_receipt(receipt).listing;
    listing.snapshot.dynflags = dynflags;
    let id = insert_active_auction(ctx, &listing);
    store_receipt(ctx, receipt_from_listing(listing, id))
        .expect("the Realm Shard accepts a Listing operation once");
    id
}

pub(crate) fn return_listing(
    ctx: &ReducerContext,
    receipt: AuctionOperationReceipt,
    dynflags: Option<DynFlags>,
    original: Option<DetachedItem>,
) {
    let mut listing = listing_from_receipt(receipt).listing;
    listing.snapshot.dynflags = dynflags;
    deliver_auction_mail(
        ctx,
        original,
        AuctionMail {
            recipient_guid: listing.request.seller_guid,
            house: listing.request.house.id,
            action: AuctionMailAction::Cancelled,
            item_entry: listing.snapshot.entry,
            money: 0,
            attached_guid: listing.request.item_guid,
            attached_item: listing.snapshot,
            counterparty_guid: 0,
            bid: 0,
            buyout: 0,
            deposit: 0,
            cut: 0,
        },
    )
    .expect("refused Listing releases its Item once");
}

pub(crate) fn bid(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    house: u32,
    id: u32,
    offer: u32,
    funded: bool,
) -> Result<BidAcceptance, native::BidRefusal> {
    let mut market = CtxBidMarket { ctx };
    let request = bid_request(BidOperation::Bid, operation, guid, id, house, offer);
    let auction = market.auction(id);
    let decision = decide_bid(ctx, auction, request, market.now_micros());
    let accepted = native::accepted_bid(decision, funded)?;
    market.apply_decision(request, auction, decision)?;
    Ok(accepted)
}

pub(crate) fn cancellation_cut(
    ctx: &ReducerContext,
    guid: u64,
    house: u32,
    id: u32,
) -> Result<u32, AuctionRefusal> {
    let market = CtxBidMarket { ctx };
    let row = market
        .auction(id)
        .filter(|row| {
            row.owner_guid == guid
                && row.expires_micros >= market.now_micros()
                && lyracore_shared::auction::market_of(row.house)
                    == lyracore_shared::auction::market_of(house)
        })
        .ok_or(AuctionRefusal::ItemNotFound)?;
    auction_cut(row.highest_bid, row.consignment_rate).ok_or(AuctionRefusal::Database)
}

pub(crate) fn cancel(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    house: u32,
    id: u32,
    paid: u32,
) -> Result<(), AuctionRefusal> {
    let mut market = CtxBidMarket { ctx };
    let row = market.auction(id);
    let request = bid_request(BidOperation::Cancel, operation, guid, id, house, paid);
    let decision = decide_cancel(row, request, market.now_micros());
    if !matches!(decision, BidDecision::Cancelled { .. }) {
        return Err(AuctionRefusal::Database);
    }
    market.apply_decision(request, row, decision)
}
