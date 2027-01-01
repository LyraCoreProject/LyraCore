//! Sparse test fixtures for tables with Option columns. SQL INSERT has no
//! literal for None. The test client supplies every field in published order.
use crate::creatures::eventai::tables::{game_creature_ai_state, CreatureAiState};
use crate::game_events::{game_event_creature_data, GameEventCreatureData};
use crate::raid_lockout::{game_raid_lockout, RaidLockout};
use crate::transport::{game_transport_passenger, TransportPassenger};
use crate::WorldEntity;
use spacetimedb::{reducer, ReducerContext, SpacetimeType, Table};

#[derive(SpacetimeType)]
pub enum FixtureRows {
    CreatureAiState(Vec<CreatureAiState>),
    EventCreatureData(Vec<GameEventCreatureData>),
    RaidLockout(Vec<RaidLockout>),
    TransportPassenger(Vec<TransportPassenger>),
    WorldEntity(Vec<WorldEntity>),
}

#[reducer]
pub fn debug_insert_fixture_rows(ctx: &ReducerContext, rows: FixtureRows) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    match rows {
        FixtureRows::CreatureAiState(rows) => {
            let states = ctx.db.game_creature_ai_state();
            for row in rows {
                // A creature round can add the state between two calls of a test.
                states.creature_guid().delete(row.creature_guid);
                states.insert(row);
            }
        }
        FixtureRows::EventCreatureData(rows) => {
            for row in rows {
                ctx.db.game_event_creature_data().insert(row);
            }
        }
        FixtureRows::RaidLockout(rows) => {
            for row in rows {
                ctx.db.game_raid_lockout().insert(row);
            }
        }
        FixtureRows::TransportPassenger(rows) => {
            for row in rows {
                ctx.db.game_transport_passenger().insert(row);
            }
        }
        FixtureRows::WorldEntity(rows) => {
            for row in rows {
                row.insert(ctx);
            }
        }
    }
    Ok(())
}
