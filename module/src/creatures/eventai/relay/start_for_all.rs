//! Map::ScriptCommand_StartScriptForAll (68). Each match starts an independent
//! generic script on the next map update, keeping the command's final target.
use super::{nonzero_u32, parse_u32, queue_script, visit_objects, SearchCenter, OBJECT_RADIUS};
use spacetimedb::ReducerContext;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
enum ScriptObjectKind {
    GameObjects,
    Units,
    Creatures,
    Players,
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
            _ => return Err("invalid start-for-all object type".into()),
        };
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

    pub(in crate::creatures::eventai) fn queue(
        self,
        ctx: &ReducerContext,
        scope: (u32, u64),
        center: SearchCenter,
        target: u64,
        catalogue_version: u64,
    ) -> Result<(), String> {
        let mut sources = Vec::new();
        if self.kind == ScriptObjectKind::GameObjects {
            visit_objects(ctx, scope, &center, self.radius as f32, |object| {
                if self.matches(ScriptObjectKind::GameObjects, object.template_entry)
                    && self.contains(&center, object.x, object.y, OBJECT_RADIUS)
                {
                    sources.push(object.guid);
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
                    sources.push(unit.guid);
                }
            }
        }
        sources.sort_unstable();
        for source in sources {
            queue_script(ctx, self.relay_id, source, target, Some(catalogue_version))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
