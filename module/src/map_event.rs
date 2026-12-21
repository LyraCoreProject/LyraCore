//! vmangos Map::UpdateScriptedEvents and script commands 61–66, 69.

use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

use crate::condition::{Check, Party};
use crate::{game_gameobject, game_world_entity};

#[derive(SpacetimeType, Clone, Copy, Default)]
pub struct MapEventRules {
    success_condition: u32,
    success_script: u32,
    failure_condition: u32,
    failure_script: u32,
}

impl MapEventRules {
    fn new(params: [i32; 4]) -> Self {
        let mut rules = Self::default();
        rules.edit(params);
        rules
    }

    fn edit(&mut self, params: [i32; 4]) {
        for (field, value) in [
            &mut self.success_condition,
            &mut self.success_script,
            &mut self.failure_condition,
            &mut self.failure_script,
        ]
        .into_iter()
        .zip(params)
        {
            if let Ok(value) = u32::try_from(value) {
                *field = value;
            }
        }
    }

    fn outcome(self, mut holds: impl FnMut(u32) -> bool) -> Option<bool> {
        if self.failure_condition != 0 && holds(self.failure_condition) {
            Some(false)
        } else if self.success_condition != 0 && holds(self.success_condition) {
            Some(true)
        } else {
            None
        }
    }

    fn script(self, success: bool) -> u32 {
        if success {
            self.success_script
        } else {
            self.failure_script
        }
    }
}

#[derive(SpacetimeType)]
pub struct MapEventTarget {
    guid: u64,
    rules: MapEventRules,
}

#[derive(SpacetimeType)]
pub struct MapEventValue {
    index: u32,
    value: u32,
}

#[table(accessor = game_scripted_map_event)]
pub struct ScriptedMapEvent {
    #[primary_key]
    pub key: u128,
    #[index(btree)]
    pub instance_id: u64,
    pub map_id: u32,
    pub source: u64,
    pub target: u64,
    pub expires_at_secs: u64,
    pub ended: bool,
    pub rules: MapEventRules,
    pub extras: Vec<MapEventTarget>,
    pub values: Vec<MapEventValue>,
}

crate::outside_table_catalog!(game_scripted_map_event);

fn key(map: u32, instance: u64, event: u32) -> u128 {
    (u128::from(instance) << 64) | (u128::from(map) << 32) | u128::from(event)
}

pub(crate) fn locate(ctx: &ReducerContext, guid: u64) -> Option<(u32, u64, Party)> {
    if guid == 0 {
        return None;
    }
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        return Some((unit.map_id, unit.instance_id, Party::Unit(guid)));
    }
    let object = ctx.db.game_gameobject().guid().find(guid)?;
    (!object.despawned).then_some((object.map_id, object.instance_id, Party::Object(guid)))
}

impl ScriptedMapEvent {
    fn party(&self, ctx: &ReducerContext, guid: u64) -> Option<Party> {
        let (map, instance, party) = locate(ctx, guid)?;
        (map == self.map_id && instance == self.instance_id).then_some(party)
    }

    fn add(&mut self, guid: u64, rules: MapEventRules) {
        if let Some(extra) = self.extras.iter_mut().find(|extra| extra.guid == guid) {
            extra.rules = rules;
        } else {
            self.extras.push(MapEventTarget { guid, rules });
        }
    }

    fn remove(&mut self, source: u64, mode: u32, mut matches: impl FnMut(u64) -> bool) {
        match mode {
            0 => self.extras.retain(|extra| extra.guid != source),
            1 => {
                if let Some(i) = self.extras.iter().position(|extra| matches(extra.guid)) {
                    self.extras.remove(i);
                }
            }
            2 => self.extras.retain(|extra| !matches(extra.guid)),
            3 => self.extras.clear(),
            _ => {}
        }
    }

    fn value(&self, index: u32) -> u32 {
        self.values
            .iter()
            .find(|v| v.index == index)
            .map_or(0, |v| v.value)
    }

    fn set(&mut self, index: u32, amount: u32, mode: u32) {
        let value = match mode {
            0 => amount,
            1 => self.value(index).wrapping_add(amount),
            2 => self.value(index).saturating_sub(amount),
            _ => return,
        };
        if let Some(slot) = self.values.iter_mut().find(|v| v.index == index) {
            slot.value = value;
        } else {
            self.values.push(MapEventValue { index, value });
        }
    }

    fn outcome(
        &self,
        now: u64,
        mut evaluate: impl FnMut(Option<u64>, MapEventRules) -> Option<bool>,
    ) -> Option<bool> {
        if now > self.expires_at_secs {
            return Some(false);
        }
        evaluate(None, self.rules).or_else(|| {
            self.extras
                .iter()
                .find_map(|extra| evaluate(Some(extra.guid), extra.rules))
        })
    }

    fn callbacks(
        &self,
        success: bool,
        mut live: impl FnMut(u64) -> bool,
        mut start: impl FnMut(u32, u64, u64),
    ) {
        // ScriptedEvent::EndEvent checks presence only for additional targets.
        let main = self.rules.script(success);
        if main != 0 {
            start(main, self.source, self.target);
        }
        for extra in &self.extras {
            let script = extra.rules.script(success);
            if script != 0 && live(extra.guid) {
                start(script, extra.guid, self.target);
            }
        }
    }

    fn recipients(&self, audience: u32) -> impl Iterator<Item = u64> + '_ {
        [self.source, self.target]
            .into_iter()
            .filter(move |_| matches!(audience, 0 | 2))
            .chain(
                self.extras
                    .iter()
                    .filter(move |_| matches!(audience, 1 | 2))
                    .map(|extra| extra.guid),
            )
    }

    fn end(&self, ctx: &ReducerContext, success: bool) {
        self.callbacks(
            success,
            |guid| self.party(ctx, guid).is_some(),
            |script, source, target| {
                crate::creatures::eventai::relay::queue_map_callback(
                    ctx,
                    (self.map_id, self.instance_id),
                    script,
                    source,
                    target,
                );
            },
        );
    }
}

fn check(ctx: &ReducerContext, source: Option<Party>, target: Option<Party>) -> Check<'_> {
    let mut check = Check::new(ctx);
    if let Some(source) = source {
        check = check.source(source);
    }
    if let Some(target) = target {
        check = check.target(target);
    }
    check
}

pub(crate) fn execute(
    ctx: &ReducerContext,
    source: u64,
    target: u64,
    command: u32,
    data: [u32; 4],
    params: [i32; 4],
) -> bool {
    let Some((map_id, instance_id, _)) = locate(ctx, source).or_else(|| locate(ctx, target)) else {
        return false;
    };
    let [event, arg, value, mode] = data;
    let key = key(map_id, instance_id, event);
    let events = ctx.db.game_scripted_map_event();
    let Some(mut row) = events.key().find(key) else {
        if command == 61 {
            events.insert(ScriptedMapEvent {
                key,
                instance_id,
                map_id,
                source,
                target,
                expires_at_secs: crate::time::now_secs(ctx) + u64::from(arg),
                ended: false,
                rules: MapEventRules::new(params),
                extras: Vec::new(),
                values: Vec::new(),
            });
        }
        return command == 61;
    };
    match command {
        62 => {
            // EndEvent marks the event before callbacks. A callback can modify the row
            // before the next update erases it, so never write this snapshot back afterward.
            row.ended = true;
            events.key().update(row).end(ctx, arg != 0);
            return true;
        }
        63 if row.party(ctx, source).is_some() => row.add(source, MapEventRules::new(params)),
        64 if (value == 0 && source == 0) || (matches!(value, 1 | 2) && arg == 0) => return false,
        64 => {
            // Remove checks the candidate as condition source and the caller as target.
            let caller = row.party(ctx, source);
            row.remove(source, value, |guid| {
                arg != 0
                    && locate(ctx, guid).is_some_and(|(map, instance, party)| {
                        map == map_id
                            && instance == instance_id
                            && check(ctx, Some(party), caller).holds(arg)
                    })
            });
        }
        65 => row.set(arg, value, mode),
        66 => {
            // A recipient can synchronously change the event. Never write our snapshot back.
            thread_local! {
                static SENDING: std::cell::RefCell<Vec<(u128,u32)>> = const { std::cell::RefCell::new(Vec::new()) };
            }
            SENDING.with(|stack| {
                if stack.borrow().len() >= 16 || stack.borrow().contains(&(key, arg)) {
                    return;
                }
                stack.borrow_mut().push((key, arg));
                for guid in row.recipients(value) {
                    if matches!(row.party(ctx, guid), Some(Party::Unit(_))) {
                        crate::creatures::eventai::eventai_on_script_event(ctx, guid, event, arg);
                    }
                }
                stack.borrow_mut().pop();
            });
            return true;
        }
        69 => row.rules.edit(params),
        _ => return false,
    }
    events.key().update(row);
    true
}

pub(crate) fn tick(ctx: &ReducerContext, covers: impl Fn(u64) -> bool) {
    let events = ctx.db.game_scripted_map_event();
    let now = crate::time::now_secs(ctx);
    for row in events.iter().filter(|row| covers(row.instance_id)) {
        if !row.ended {
            let outcome = row.outcome(now, |extra, rules| {
                if rules.failure_condition == 0 && rules.success_condition == 0 {
                    return None;
                }
                let target = match extra {
                    Some(guid) => Some(row.party(ctx, guid)?),
                    None => row.party(ctx, row.target),
                };
                let mut check = check(ctx, row.party(ctx, row.source), target);
                rules.outcome(|id| check.holds(id))
            });
            let Some(success) = outcome else { continue };
            row.end(ctx, success);
        }
        events.key().delete(row.key);
    }
}

pub(crate) fn clear_instance(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_scripted_map_event()
        .instance_id()
        .delete(instance);
}

pub(crate) fn active(ctx: &ReducerContext, map: u32, instance: u64, event: u32) -> bool {
    ctx.db
        .game_scripted_map_event()
        .key()
        .find(key(map, instance, event))
        .is_some()
}

pub(crate) fn data(ctx: &ReducerContext, map: u32, instance: u64, event: u32, index: u32) -> u32 {
    ctx.db
        .game_scripted_map_event()
        .key()
        .find(key(map, instance, event))
        .map_or(0, |row| row.value(index))
}

/// WorldObject selectors 22 through 24 from vmangos GetTargetByType.
/// The legacy ExtraCreature name also covers GameObjects with that entry.
#[derive(Clone, Copy)]
pub(crate) enum Participant {
    Source,
    Target,
    ExtraCreature(u32),
}

impl ScriptedMapEvent {
    fn select_participant(
        &self,
        role: Participant,
        mut entry: impl FnMut(u64) -> Option<u32>,
    ) -> Option<u64> {
        match role {
            Participant::Source => entry(self.source).map(|_| self.source),
            Participant::Target => entry(self.target).map(|_| self.target),
            Participant::ExtraCreature(wanted) => self
                .extras
                .iter()
                .map(|extra| extra.guid)
                .find(|&guid| entry(guid) == Some(wanted)),
        }
    }
}

pub(crate) fn participant(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    event: u32,
    role: Participant,
) -> Option<u64> {
    let row = ctx
        .db
        .game_scripted_map_event()
        .key()
        .find(key(map, instance, event))?;
    row.select_participant(role, |guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|unit| unit.map_id == map && unit.instance_id == instance)
            .map(|unit| unit.entry)
            .or_else(|| {
                ctx.db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .filter(|go| !go.despawned && go.map_id == map && go.instance_id == instance)
                    .map(|go| go.template_entry)
            })
    })
}

pub(crate) fn targets(ctx: &ReducerContext, map: u32, instance: u64, event: u32) -> Vec<u64> {
    let Some(row) = ctx
        .db
        .game_scripted_map_event()
        .key()
        .find(key(map, instance, event))
    else {
        return Vec::new();
    };
    row.extras
        .iter()
        .map(|extra| extra.guid)
        .filter(|&guid| row.party(ctx, guid).is_some())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> ScriptedMapEvent {
        ScriptedMapEvent {
            key: key(1, 2, 3),
            instance_id: 2,
            map_id: 1,
            source: 10,
            target: 20,
            expires_at_secs: 100,
            ended: false,
            rules: MapEventRules::new([1, 2, 3, 4]),
            extras: Vec::new(),
            values: Vec::new(),
        }
    }

    #[test]
    fn map_event_objects_compete_with_units_in_registration_order() {
        let mut row = event();
        row.source = 31;
        row.target = 32;
        for guid in [32, 33, 31] {
            row.add(guid, MapEventRules::default());
        }
        let objects = [(31, 180), (32, 180)];
        let units = [(33, 180)];
        let entry = |guid| {
            objects
                .iter()
                .chain(&units)
                .find(|(id, _)| *id == guid)
                .map(|(_, entry)| *entry)
        };
        assert_eq!(row.select_participant(Participant::Source, entry), Some(31));
        assert_eq!(row.select_participant(Participant::Target, entry), Some(32));
        let extra = Participant::ExtraCreature(180);
        assert_eq!(row.select_participant(extra, entry), Some(32));
        row.remove(32, 0, |_| false);
        assert_eq!(row.select_participant(extra, entry), Some(33));
    }

    #[test]
    fn participant_selection_skips_missing_units_and_keeps_extra_target_order() {
        let mut row = event();
        row.source = 1;
        row.target = 2;
        for guid in [3, 4, 6, 5] {
            row.add(guid, MapEventRules::new([0; 4]));
        }
        let entry = |guid| match guid {
            3 => None,
            4 => Some(100),
            _ => Some(1840),
        };
        assert_eq!(row.select_participant(Participant::Source, entry), Some(1));
        assert_eq!(row.select_participant(Participant::Target, entry), Some(2));
        assert_eq!(row.select_participant(Participant::Target, |_| None), None);
        assert_eq!(
            row.select_participant(Participant::ExtraCreature(1840), entry),
            Some(6)
        );
        assert_eq!(
            row.select_participant(Participant::ExtraCreature(99), entry),
            None
        );
    }

    #[test]
    fn map_event_notifications_visit_main_and_extra_targets_in_source_order() {
        let mut row = event();
        row.add(30, row.rules);
        row.add(10, row.rules);
        assert_eq!(row.recipients(0).collect::<Vec<_>>(), [10, 20]);
        assert_eq!(row.recipients(1).collect::<Vec<_>>(), [30, 10]);
        assert_eq!(row.recipients(2).collect::<Vec<_>>(), [10, 20, 30, 10]);
        assert_eq!(row.recipients(3).count(), 0);
    }

    #[test]
    fn event_keys_keep_every_bit_of_map_instance_and_id() {
        assert_eq!(key(u32::MAX, u64::MAX, u32::MAX), u128::MAX);
        assert_ne!(key(1, 0, 0), key(0, 1, 0));
        assert_ne!(key(0, 0, 1), key(1, 0, 0));
    }

    #[test]
    fn edits_keep_negative_fields_and_clear_zero_fields() {
        let mut row = event();
        row.rules.edit([-1, 0, 8, -2]);
        assert_eq!(row.rules.outcome(|id| id == 1), Some(true));
        assert_eq!(row.rules.outcome(|id| id == 8), Some(false));
        assert_eq!(row.rules.script(true), 0);
        assert_eq!(row.rules.script(false), 4);
    }

    #[test]
    fn event_data_defaults_to_zero_wraps_on_add_and_floors_on_subtract() {
        let mut row = event();
        assert_eq!(row.value(0), 0);
        row.set(0, u32::MAX, 0);
        row.set(0, 3, 1);
        row.set(1, 5, 1);
        assert_eq!(row.value(0), 2);
        row.set(0, 3, 2);
        assert_eq!(row.value(0), 0);
        assert_eq!(row.value(1), 5);
    }

    #[test]
    fn target_updates_preserve_order_for_first_match_and_all_removal_modes() {
        let mut row = event();
        for guid in [30, 40, 50, 60, 30] {
            row.add(guid, row.rules);
        }
        row.remove(0, 1, |guid| guid != 40);
        assert_eq!(row.extras[0].guid, 40);
        row.remove(40, 0, |_| false);
        row.remove(0, 2, |guid| guid < 60);
        assert_eq!(row.extras.len(), 1);
        assert_eq!(row.extras[0].guid, 60);
        row.remove(0, 3, |_| false);
        assert!(row.extras.is_empty());
    }

    #[test]
    fn expiry_is_strict_then_main_and_ordered_extras_check_failure_first() {
        let mut row = event();
        row.add(30, MapEventRules::new([5, 6, 7, 8]));
        row.add(40, MapEventRules::new([9, 10, 11, 12]));
        assert_eq!(row.outcome(101, |_, _| panic!()), Some(false));
        let outcome =
            |ids: &[u32]| row.outcome(100, |_, rules| rules.outcome(|id| ids.contains(&id)));
        assert_eq!(outcome(&[]), None);
        assert_eq!(outcome(&[1, 3]), Some(false));
        assert_eq!(outcome(&[1, 7]), Some(true));
        assert_eq!(outcome(&[5, 11]), Some(true));
        assert_eq!(outcome(&[5, 7]), Some(false));
    }

    #[test]
    fn callbacks_keep_the_original_pair_and_only_live_extra_targets() {
        let mut row = event();
        row.add(30, row.rules);
        row.add(40, row.rules);
        row.add(30, MapEventRules::new([0, 6, 0, 8]));
        row.add(50, MapEventRules::default());
        for (success, main, extra) in [(true, 2, 6), (false, 4, 8)] {
            let mut calls = Vec::new();
            row.callbacks(
                success,
                |guid| guid != 10 && guid != 40,
                |id, from, to| calls.push((id, from, to)),
            );
            assert_eq!(calls, [(main, 10, 20), (extra, 30, 20)]);
        }
    }
}
