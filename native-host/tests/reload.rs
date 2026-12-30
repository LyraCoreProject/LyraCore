
// Extra reducers on the generated table handles example.
#[reducer]
fn native_shard_publish(_: &ReducerContext, _tables: Vec<String>) {}

#[reducer]
fn native_shard_start(_: &ReducerContext, _tables: Vec<String>) {}

#[reducer]
fn native_shard_stop(_: &ReducerContext) {}

#[reducer]
fn before_reload(ctx: &ReducerContext) {
    for value in [5, 3, 9] {
        ctx.db.live().insert(Live {
            id: 0,
            value,
            area: 1,
            flag: false,
        });
    }
    assert!(ctx.db.live().value().delete(3));
}

#[reducer]
fn after_reload(ctx: &ReducerContext) {
    let table = ctx.db.live();
    let last = table.value().find(9).unwrap().id;
    assert_eq!(table.by_area().filter((1i16, 5u32..)).count(), 2);
    let row = table.insert(Live {
        id: 0,
        value: 3,
        area: 2,
        flag: true,
    });
    assert!(row.id > last, "the sequence keeps its position");
}

#[cfg(feature = "more")]
#[table(accessor = more)]
struct More {
    #[primary_key]
    id: u32,
}
