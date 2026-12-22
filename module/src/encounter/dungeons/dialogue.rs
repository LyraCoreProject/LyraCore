//! Instance script speech. A later line for the same actor replaces a pending
//! one (notably when Ysida is freed during the five-minute exchange).
use super::*;
use spacetimedb::{reducer, table, ScheduleAt, TimeDuration};

#[table(
    accessor = game_dungeon_speech,
    name = "volatile_game_dungeon_speech",
    scheduled(deliver_dungeon_speech),
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct DungeonSpeech {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance_id: u64,
    #[unique]
    pub creature_guid: u64,
    pub entry: u32,
    pub text: u32,
}
crate::outside_table_catalog!(game_dungeon_speech);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    use super::temple::game_cthun_whispers;
    ctx.db.game_cthun_whispers().instance_id().delete(instance);
    ctx.db.game_dungeon_speech().by_instance().delete(instance);
}

/// Preserve the signed DoScriptText key exactly as the importer does.
pub(crate) const fn script(entry: i32) -> u32 {
    entry as u32
}

pub(crate) fn say_by_guid(ctx: &ReducerContext, guid: u64, text: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        say(ctx, unit, text);
    }
}

pub(crate) fn say(ctx: &ReducerContext, unit: WorldEntity, text: u32) {
    say_to(ctx, unit, text, 0);
}

pub(crate) fn say_to(ctx: &ReducerContext, unit: WorldEntity, text: u32, target: u64) {
    speak(ctx, unit, text, target, None);
}

pub(crate) fn zone_emote(ctx: &ReducerContext, guid: u64, text: u32, target: u64) {
    use lyracore_shared::chat::broadcast_chat::CREATURE_ZONE_EMOTE;
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        speak(ctx, unit, text, target, Some(CREATURE_ZONE_EMOTE));
    }
}

pub(crate) fn zone_yell(ctx: &ReducerContext, unit: WorldEntity, text: u32) {
    use lyracore_shared::chat::broadcast_chat::CREATURE_ZONE_YELL;
    speak(ctx, unit, text, 0, Some(CREATURE_ZONE_YELL));
}

pub(crate) fn speak(
    ctx: &ReducerContext,
    unit: WorldEntity,
    text: u32,
    target: u64,
    mode: Option<u8>,
) {
    if let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(text) {
        let chat_type = mode.unwrap_or(line.chat_type);
        if line.sound_id != 0 {
            crate::native::chat::creature_sound(ctx, unit.guid, line.sound_id, chat_type);
        }
        if line.emote_id_1 != 0 {
            if let Some(actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
                let _ = crate::creatures::rest::play_emote(ctx, actor, line.emote_id_1, 0);
            }
        }
        let gender = crate::creatures::catalogue::display_gender(ctx, unit.display_id);
        let message = if matches!(gender, 1 | 2) && !line.female_text.is_empty() {
            line.female_text
        } else {
            line.male_text
        };
        if let Err(error) =
            crate::chat::apply_send_chat_to(ctx, unit, target, chat_type, line.language_id, message)
        {
            spacetimedb::log::warn!("Dungeon speech {text}: {error}");
        }
    }
}

pub(crate) fn after(ctx: &ReducerContext, unit: &WorldEntity, text: u32, seconds: i64) {
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(seconds * 1_000_000))
        .unwrap_or(now);
    at(ctx, unit, text, due);
}

pub(crate) fn at(ctx: &ReducerContext, unit: &WorldEntity, text: u32, due: spacetimedb::Timestamp) {
    let speeches = ctx.db.game_dungeon_speech();
    speeches.creature_guid().delete(unit.guid);
    speeches.insert(DungeonSpeech {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance_id: unit.instance_id,
        creature_guid: unit.guid,
        entry: unit.entry,
        text,
    });
}

#[reducer]
pub fn deliver_dungeon_speech(ctx: &ReducerContext, timer: DungeonSpeech) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_dungeon_speech()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.creature_guid)
        .filter(|u| {
            !u.dead
                && u.entry == timer.entry
                && u.instance_id == timer.instance_id
                && crate::instance::run_is_live(ctx, timer.instance_id, u.map_id)
        })
    {
        say(ctx, unit, timer.text);
    }
}
