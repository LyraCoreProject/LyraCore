use lyracore_module::{
    game_combat_event_live, game_spell_cast_event_live, game_spell_impact_event_live,
};
use spacetimedb::{Local, Table};

fn event<T: Table>(_table: fn(&Local) -> T) {
    assert!(T::IS_EVENT, "{} must be transient", T::TABLE_NAME);
}

#[test]
fn native_notifications_are_transient() {
    event(Local::game_combat_event_live);
    event(Local::game_spell_cast_event_live);
    event(Local::game_spell_impact_event_live);
}
