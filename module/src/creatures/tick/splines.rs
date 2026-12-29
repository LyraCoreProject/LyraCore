//! Keep the advance pass's spline rows until the end of this firing.

use std::cell::RefCell;
use std::collections::BTreeMap;

use super::{game_creature_spline, CreatureSpline};
use spacetimedb::ReducerContext;

#[derive(Default)]
struct Splines {
    rows: BTreeMap<u64, CreatureSpline>,
    complete: bool,
}

thread_local! {
    static LEGS: RefCell<Option<Splines>> = const { RefCell::new(None) };
}

pub(in crate::creatures) fn begin() -> impl Drop {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            LEGS.take();
        }
    }
    LEGS.set(Some(Splines::default()));
    End
}

pub(in crate::creatures) fn scanned(rows: BTreeMap<u64, CreatureSpline>, complete: bool) {
    LEGS.with_borrow_mut(|legs| {
        if let Some(legs) = legs {
            *legs = Splines { rows, complete };
        }
    });
}

fn held(guid: u64) -> Option<Option<CreatureSpline>> {
    LEGS.with_borrow(|legs| {
        let legs = legs.as_ref()?;
        // An instance scan cannot rule out a leg in a different instance.
        match legs.rows.get(&guid) {
            Some(row) => Some(Some(row.clone())),
            None => legs.complete.then_some(None),
        }
    })
}

/// Whether the scan found `guid` on a leg, or one started since.
pub(in crate::creatures) fn on_leg(guid: u64) -> bool {
    LEGS.with_borrow(|legs| {
        legs.as_ref()
            .is_some_and(|legs| legs.rows.contains_key(&guid))
    })
}

impl CreatureSpline {
    pub(crate) fn find(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        let read = || ctx.db.game_creature_spline().guid().find(guid);
        let Some(row) = held(guid) else {
            return crate::pass::leg(ctx, guid);
        };
        let encoded = |leg: Option<&Self>| {
            leg.map(|s| spacetimedb::sats::bsatn::to_vec(s).unwrap_or_default())
        };
        crate::pass::audit(
            "creature spline",
            || encoded(row.as_ref()),
            || encoded(read().as_ref()),
        );
        row
    }

    pub(super) fn remember(&self) {
        LEGS.with_borrow_mut(|legs| {
            if let Some(legs) = legs {
                legs.rows.insert(self.guid, self.clone());
            }
        });
    }

    pub(crate) fn remove(ctx: &ReducerContext, guid: u64) {
        ctx.db.game_creature_spline().guid().delete(guid);
        Self::removed(guid);
    }

    fn removed(guid: u64) {
        LEGS.with_borrow_mut(|legs| {
            if let Some(legs) = legs {
                legs.rows.remove(&guid);
            }
        });
    }
}

#[test]
fn a_partial_scan_knows_only_its_movers_and_a_full_scan_tracks_replacements() {
    let round = begin();
    let leg = CreatureSpline {
        guid: 7,
        start_micros: 0,
        dur_ms: 0,
        sx: 0.,
        sy: 0.,
        sz: 0.,
        dx: 0.,
        dy: 0.,
        dz: 0.,
        map_id: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        spline_id: 1,
        run: false,
        cell: 0,
        facing: false,
        facing_angle: 0.,
        path: None,
        back_off_from: 0,
        inform_point: None,
        flying: false,
        ignore_ground: false,
        scripted_point: false,
        charge_victim: 0,
        walk_speed: 0.,
    };
    scanned(BTreeMap::from([(7, leg.clone())]), false);
    assert_eq!(held(7).flatten().unwrap().spline_id, 1);
    assert!(held(8).is_none());
    assert!(!on_leg(8));
    CreatureSpline {
        guid: 8,
        ..leg.clone()
    }
    .remember();
    assert!(on_leg(8), "a leg that starts after the scan counts");
    scanned(BTreeMap::new(), true);
    assert!(matches!(held(7), Some(None)));
    leg.remember();
    assert_eq!(held(7).flatten().unwrap().spline_id, 1);
    CreatureSpline {
        spline_id: 2,
        ..leg
    }
    .remember();
    assert_eq!(held(7).flatten().unwrap().spline_id, 2);
    CreatureSpline::removed(7);
    assert!(matches!(held(7), Some(None)));
    drop(round);
    assert!(held(7).is_none());
}
