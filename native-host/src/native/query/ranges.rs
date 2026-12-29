use super::Live;
use spacetimedb_physical_plan::plan::{
    BinOp, IndexProbe, IxScan, LogOp, PhysicalExpr, PhysicalPlan, ProjectListPlan,
};
use spacetimedb_schema::def::IndexAlgorithm;
use std::ops::Bound::{Excluded, Included, Unbounded};

impl Live<'_> {
    // The 2.14 planner leaves inequalities as filters. Keep its original row-limit estimate.
    pub(crate) fn push_ranges(&self, mut plan: ProjectListPlan) -> ProjectListPlan {
        if self.writer.is_none() {
            return plan;
        }
        let (inner, limit) = match &mut plan {
            ProjectListPlan::Limit(inner, n) => (&mut **inner, Some(*n)),
            inner => (inner, None),
        };
        match inner {
            ProjectListPlan::Name(plans) => {
                for p in plans {
                    self.range_scan(p, limit);
                }
            }
            ProjectListPlan::List(plans, _) => {
                for p in plans {
                    self.range_scan(p, limit);
                }
            }
            ProjectListPlan::Agg(plans, _) => {
                for p in plans {
                    self.range_scan(p, None);
                }
            }
            ProjectListPlan::Limit(..) => (),
        }
        plan
    }

    fn range_scan(&self, plan: &mut PhysicalPlan, limit: Option<u64>) {
        let PhysicalPlan::Filter(input, expr) = plan else {
            if let PhysicalPlan::TableScan(scan, _) = plan
                && scan.limit.is_none()
                && self.world(scan.schema.table_id).is_some()
            {
                scan.limit = limit;
            }
            return;
        };
        let PhysicalPlan::TableScan(scan, label) = &**input else {
            return;
        };
        if scan.limit.is_some()
            || scan.delta.is_some()
            || self.world(scan.schema.table_id).is_none()
        {
            return;
        }
        let terms = match &*expr {
            PhysicalExpr::LogOp(LogOp::And, terms) => terms.as_slice(),
            term => std::slice::from_ref(term),
        };
        let mut column = None;
        let (mut lower, mut upper) = (Unbounded, Unbounded);
        for term in terms {
            let PhysicalExpr::BinOp(op, lhs, rhs) = term else {
                return;
            };
            let (PhysicalExpr::Field(field), value @ PhysicalExpr::Value(_)) = (&**lhs, &**rhs)
            else {
                return;
            };
            if field.label != *label || *column.get_or_insert(field.field_pos) != field.field_pos {
                return;
            }
            match op {
                BinOp::Gt if matches!(lower, Unbounded) => lower = Excluded(value.clone()),
                BinOp::Gte if matches!(lower, Unbounded) => lower = Included(value.clone()),
                BinOp::Lt if matches!(upper, Unbounded) => upper = Excluded(value.clone()),
                BinOp::Lte if matches!(upper, Unbounded) => upper = Included(value.clone()),
                _ => return,
            }
        }
        let Some(index) = scan.schema.indexes.iter().find(|index| {
            matches!(&index.index_algorithm, IndexAlgorithm::BTree(tree)
                if tree.columns.iter().map(|id| id.idx()).eq(column))
        }) else {
            return;
        };
        *plan = PhysicalPlan::IxScan(
            IxScan {
                schema: scan.schema.clone(),
                limit,
                delta: None,
                index_id: index.index_id,
                probe: IndexProbe::Range(lower, upper),
            },
            *label,
        );
    }
}
