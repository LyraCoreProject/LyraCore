import re,sys
from pathlib import Path
S=Path(__file__).parent; ROOT=Path(sys.argv[1]) if len(sys.argv)>1 else S/'core'; ENGINE=Path(sys.argv[2]) if len(sys.argv)>2 else S/'engine'; TEST=ROOT/'tests/native-replay'
def write(path,data):
    if not path.exists() or path.read_bytes()!=data: path.write_bytes(data)
host=ENGINE/'crates/core/src/host/native'; replay=host/'replay'; replay.mkdir(exist_ok=True)
feed=(ROOT/'native-host/src/feed.rs').read_text()
types=feed[feed.index('#[derive(SpacetimeType, Clone, Copy)]'):feed.index('impl Cipher {')]
router=feed[feed.index('#[derive(Default)]\nstruct Router {'):feed.index('#[derive(Default)]\npub(super) struct Feed(')]
write(replay/'route.rs',(types.replace('struct MotionPermit {','#[allow(dead_code)]\nstruct MotionPermit {')+router).encode())
for source in TEST.glob('src/*.rs'):
    data=source.read_bytes()
    if source.name=='native.rs':
        data+=b'\n#[path = "bench.rs"]\nmod bench;\n'
        memory=b'let db = TestDB::in_memory()?.db;'
        assert data.count(memory)==1
        # METRICS=1: as in the live Host, a task takes the metrics of each transaction.
        data=data.replace(memory,b"""let db = if std::env::var_os("METRICS").is_none() {
            TestDB::in_memory()?.db
        } else {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).build()?;
            let runtime = spacetimedb_runtime::Handle::tokio(Box::leak(Box::new(runtime)).handle().clone());
            let (queue, _) = crate::db::spawn_tx_metrics_recorder(&runtime);
            Arc::new(TestDB::open_db(spacetimedb_durability::EmptyHistory::new(), None, Some(queue), 0)?)
        };""")
    write(replay/source.name,data)
write(replay/'bench.rs',(S/'bench.rs').read_bytes())
mod=(ROOT/'native-host/src/native/mod.rs').read_text()
write(host/'mod.rs',(mod+'\n#[cfg(test)]\nmod replay;\n').encode())
tx=(ROOT/'native-host/src/native/tx.rs').read_text()
sig='pub(crate) fn finish(&mut self, mut prepared: Prepared, saved: Arc<TxData>)'
assert tx.count(sig)==1
write(host/'tx.rs',tx.replace(sig,'''pub(crate) fn finish(&mut self, prepared: Prepared, saved: Arc<TxData>) -> Arc<TxData> {
        let delta = self.finish_and_observe(prepared, saved);
        #[cfg(test)]
        super::replay::capture(delta.clone());
        delta
    }

    fn finish_and_observe(&mut self, mut prepared: Prepared, saved: Arc<TxData>)''').encode())

# A whole reload between two calls of a scene, without the program in the database.
write(host/'reload.rs',(ROOT/'native-host/src/native/reload.rs').read_bytes()+b"""
#[cfg(test)]
pub(super) fn swap(old: &mut Instance, image: crate::host::native::loader::Image) -> Result<()> {
    let env = crate::host::instance_env::InstanceEnv::new(
        old.env.replica_ctx.clone(), old.env.scheduler.clone(), old.env.idc_sender.clone());
    let mut next = Instance {
        env, def: old.def.clone(), current: old.current.clone(), fenced: false, image: Some(image), world: None,
        query_panic: Default::default(), live_sizes: Default::default(), last_writer: Default::default(),
        committed_live: Default::default(), unreported: Default::default(), stale: Some("start"),
    };
    let tables = old.world.as_ref().context("missing world")?.tables.clone();
    next.world = Some(World::from_tables(next.image.as_ref().unwrap(), &next.env, tables)?);
    next.transfer(old)?;
    drop(old.world.take());
    *old = next;
    Ok(())
}
""")
