//! Script starts for nearby objects (68), groups (90) and zones (92). Each starts an independent
//! generic script on the next map update, keeping the command's final target.
use super::{nonzero_u32, parse_u32, queue_script, visit_objects, SearchCenter, OBJECT_RADIUS};
use crate::game_world_entity;
use spacetimedb::ReducerContext;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
enum ScriptObjectKind {
    GameObjects,
    Units,
    Creatures,
    Players,
    Group,
    Zone(ScriptZone),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
struct ScriptZone {
    id: u32,
    with_pets: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartForAll {
    pub relay_id: u32,
    kind: ScriptObjectKind,
    entry: u32,
    radius: u32,
}

impl StartForAll {
    pub(crate) fn parse(id: &str, kind: &str, entry: &str, radius: &str) -> Result<Self, String> {
        let relay_id = lyracore_shared::eventai::ScriptTable::Generic
            .relay_id(parse_u32(id)?)
            .ok_or("invalid start-for-all script id")?;
        let kind = match kind {
            "0" => ScriptObjectKind::GameObjects,
            "1" => ScriptObjectKind::Units,
            "2" => ScriptObjectKind::Creatures,
            "3" => ScriptObjectKind::Players,
            "group" if entry == "0" && radius == "0" => ScriptObjectKind::Group,
            "zone" if matches!(radius, "0" | "1") => ScriptObjectKind::Zone(ScriptZone {
                id: nonzero_u32(entry, "zone")?,
                with_pets: radius == "1",
            }),
            _ => return Err("invalid start-for-all object type".into()),
        };
        if matches!(kind, ScriptObjectKind::Group | ScriptObjectKind::Zone(_)) {
            return Ok(Self {
                relay_id,
                kind,
                entry: 0,
                radius: 0,
            });
        }
        Ok(Self {
            relay_id,
            kind,
            entry: parse_u32(entry)?,
            radius: nonzero_u32(radius, "start-for-all radius")?,
        })
    }

    fn matches(self, kind: ScriptObjectKind, entry: u32) -> bool {
        (self.entry == 0 || self.entry == entry)
            && (self.kind == kind
                || (self.kind == ScriptObjectKind::Units && kind != ScriptObjectKind::GameObjects))
    }

    // AllWorldObjectsInRange calls IsWithinDist with is3D=false and both bounding radii.
    fn contains(self, center: &SearchCenter, x: f32, y: f32, size: f32) -> bool {
        let dx = center.position.x - x;
        let dy = center.position.y - y;
        dx * dx + dy * dy < (self.radius as f32 + (center.radius + size)).powi(2)
    }

    pub(super) fn is_zone(self) -> bool {
        matches!(self.kind, ScriptObjectKind::Zone(_))
    }

    pub(super) fn queue_zone(
        self,
        ctx: &ReducerContext,
        scope: (u32, u64),
        target: u64,
        catalogue_version: u64,
    ) -> Result<(), String> {
        let ScriptObjectKind::Zone(ScriptZone { id, with_pets }) = self.kind else {
            return Err("zone script requires a zone".into());
        };
        let mut sources = Vec::new();
        for player in ctx.db.game_world_entity().by_entry().filter(0u32) {
            if !player.is_player()
                || (player.map_id, player.instance_id) != scope
                || player.zone_id != id
                || crate::transfer::is_in_transit(ctx, player.guid)
            {
                continue;
            }
            sources.push(player.guid);
            if with_pets {
                if let Some(pet) = crate::creatures::pet::pet_of(ctx, player.guid)
                    .filter(|pet| (pet.map_id, pet.instance_id) == scope)
                {
                    sources.push(pet.guid);
                }
            }
        }
        self.queue_sources(ctx, scope, sources, target, catalogue_version)
    }

    pub(in crate::creatures::eventai) fn queue(
        self,
        ctx: &ReducerContext,
        scope: (u32, u64),
        actor: u64,
        center: SearchCenter,
        target: u64,
        catalogue_version: u64,
    ) -> Result<(), String> {
        if self.is_zone() {
            return self.queue_zone(ctx, scope, target, catalogue_version);
        }
        if self.kind == ScriptObjectKind::Group {
            return self.queue_sources(
                ctx,
                scope,
                group_sources(ctx, actor, scope)?,
                target,
                catalogue_version,
            );
        }
        let mut area = Vec::new();
        if self.kind == ScriptObjectKind::GameObjects {
            visit_objects(ctx, scope, &center, self.radius as f32, |object| {
                if self.matches(ScriptObjectKind::GameObjects, object.template_entry)
                    && self.contains(&center, object.x, object.y, OBJECT_RADIUS)
                {
                    area.push((object.guid, object.x, object.y, false, false));
                }
            });
        } else {
            // Include the origin itself and corpses still in the world (e.g. script 48842).
            for unit in crate::helpers::area_candidates(
                ctx,
                scope.0,
                scope.1,
                center.position.x,
                center.position.y,
                self.radius as f32 + center.radius + lyracore_shared::spatial::GRID_CELL_SIZE,
            ) {
                let kind = if unit.is_player() {
                    ScriptObjectKind::Players
                } else {
                    ScriptObjectKind::Creatures
                };
                if !self.matches(kind, unit.entry)
                    || (unit.is_player() && crate::transfer::is_in_transit(ctx, unit.guid))
                {
                    continue;
                }
                let at = crate::world::position(ctx, &unit);
                let size = crate::combat::reach::bounding_radius(ctx, &unit);
                if self.contains(&center, at.x, at.y, size) {
                    area.push((
                        unit.guid,
                        at.x,
                        at.y,
                        unit.is_player() || unit.owner_guid != 0,
                        unit.is_player(),
                    ));
                }
            }
        }
        let nearby = area_sources(
            center.position.x,
            center.position.y,
            self.radius as f32 + center.radius,
            area,
        );
        self.queue_sources(ctx, scope, nearby, target, catalogue_version)
    }

    fn queue_sources(
        self,
        ctx: &ReducerContext,
        scope: (u32, u64),
        sources: impl IntoIterator<Item = u64>,
        target: u64,
        catalogue_version: u64,
    ) -> Result<(), String> {
        for source in sources {
            queue_script(
                ctx,
                self.relay_id,
                source,
                target,
                Some(catalogue_version),
                Some(scope),
            )?;
        }
        Ok(())
    }
}

fn area_sources(
    x: f32,
    y: f32,
    radius: f32,
    area: Vec<(u64, f32, f32, bool, bool)>,
) -> impl Iterator<Item = u64> {
    super::super::friendly::ordered_visitors(x, y, radius, area, |&source| source).map(|row| row.0)
}

fn group_sources(ctx: &ReducerContext, actor: u64, scope: (u32, u64)) -> Result<Vec<u64>, String> {
    use crate::creatures::patrol;

    let units = ctx.db.game_world_entity();
    let unit = super::script_unit(ctx, actor).ok_or("group script needs a unit")?;
    let mut sources = vec![actor];
    if unit.is_player() {
        if let Some(slot) = crate::group::group_of(ctx, actor) {
            for member in crate::group::members_of(ctx, slot.group_id) {
                let guid = member.character_guid;
                if guid != actor
                    && units
                        .guid()
                        .find(guid)
                        .is_some_and(|peer| (peer.map_id, peer.instance_id) == scope)
                    && !crate::transfer::is_in_transit(ctx, guid)
                {
                    sources.push(guid);
                }
            }
        }
    } else if let Some(slot) = patrol::slot(ctx, actor) {
        let (source, leader) = (slot.source_guid, slot.leader_guid);
        let members = patrol::members(ctx, scope.1, leader)
            .into_iter()
            .map(|row| row.source_guid);
        for peer in group_peers(source, leader, members) {
            // Group scripts include dead members even after corpse removal.
            let guid = super::local_creature(ctx, scope, peer);
            if super::script_unit(ctx, guid).is_some_and(|member| group_member(&member, scope)) {
                sources.push(guid);
            }
        }
    }
    Ok(sources)
}

fn group_member(member: &crate::WorldEntity, scope: (u32, u64)) -> bool {
    !member.is_player() && (member.map_id, member.instance_id) == scope
}

fn group_peers(source: u64, leader: u64, members: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut peers: Vec<_> = members
        .filter(|&guid| guid != source && guid != leader)
        .collect();
    peers.sort_unstable();
    if source != leader {
        peers.insert(0, leader);
    }
    peers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lunar_firecrackers_start_independently_in_cell_order() {
        let objects = vec![
            (10, -1., 1., false, false),
            (91, 2., 1., false, false),
            (92, 3., 2., false, false),
        ];
        assert_eq!(
            area_sources(1., 1., 25., objects).collect::<Vec<_>>(),
            [92, 91, 10]
        );
    }

    #[test]
    fn the_newest_spawn_of_a_cell_comes_first_in_any_row_order() {
        use lyracore_shared::guid::creature;
        // The entry leads the guid, so the older spawn has the higher guid here.
        let older = (creature(900, 11), 2., 1., false, false);
        let newer = (creature(100, 12), 3., 2., false, false);
        for rows in [[older, newer], [newer, older]] {
            assert_eq!(
                area_sources(1., 1., 25., rows.to_vec()).collect::<Vec<_>>(),
                [newer.0, older.0]
            );
        }
    }

    #[test]
    fn group_scripts_can_reach_corpses_only_in_the_original_instance() {
        let mut member = crate::WorldEntity::blank(3, 509, 12, [0.; 4]);
        member.dead = true;
        assert!(group_member(&member, (509, 12)));
        assert!(!group_member(&member, (509, 13)));
        assert!(!group_member(&member, (0, 12)));
    }

    #[test]
    fn group_runs_the_original_leader_before_other_members_and_never_repeats_the_source() {
        let members = || [9, 4, 1, 7].into_iter();
        assert_eq!(group_peers(4, 9, members()), [9, 1, 7]);
        assert_eq!(group_peers(9, 9, members()), [1, 4, 7]);
        assert_eq!(
            StartForAll::parse("5", "group", "0", "0").unwrap().kind,
            ScriptObjectKind::Group
        );
    }

    #[test]
    fn zone_starts_keep_pet_inclusion_separate_from_the_zone_id() {
        for flag in ["0", "1"] {
            assert_eq!(
                StartForAll::parse("21002", "zone", "1637", flag)
                    .unwrap()
                    .kind,
                ScriptObjectKind::Zone(ScriptZone {
                    id: 1637,
                    with_pets: flag == "1"
                })
            );
        }
        assert!(StartForAll::parse("21002", "zone", "0", "1").is_err());
        assert!(StartForAll::parse("21002", "zone", "1637", "2").is_err());
    }

    #[test]
    fn units_include_players_and_creatures_and_entry_zero_is_a_wildcard() {
        use ScriptObjectKind::*;
        for (selector, expected) in [
            ("0", [true, false, false]),
            ("1", [false, true, true]),
            ("2", [false, true, false]),
            ("3", [false, false, true]),
        ] {
            let start = StartForAll::parse("42", selector, "0", "20").unwrap();
            assert_eq!(
                [GameObjects, Creatures, Players].map(|kind| start.matches(kind, 73)),
                expected
            );
        }
        let soldiers = StartForAll::parse("1764702", "2", "17647", "20").unwrap();
        assert!(soldiers.matches(Creatures, 17647));
        assert!(!soldiers.matches(Creatures, 17635));
    }

    #[test]
    fn horizontal_radius_includes_the_origin_and_excludes_exact_contact() {
        let start = StartForAll::parse("915604", "2", "9178", "4").unwrap();
        let center = SearchCenter {
            position: crate::world::Position {
                x: 1.0,
                y: 2.0,
                z: 500.0,
                orientation: 0.0,
            },
            radius: 0.5,
        };
        assert!(start.contains(&center, 1.0, 2.0, 0.5));
        assert!(start.contains(&center, 1.0, 6.9, 0.5));
        assert!(!start.contains(&center, 4.0, 6.0, 0.5));
    }
}
