"""Build the two fixture libraries without changing the checkout or Cargo cache."""
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def replace(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"{path} no longer has a unique {old!r}")
    path.write_text(text.replace(old, new))


def instrument(bindings):
    shutil.copy(HERE / 'trace.rs', bindings)
    rng = bindings / 'rng.rs'
    for bits in [32, 64]:
        draw = f'rng.next_u{bits}()'
        replace(rng, draw, f'let n = {draw}; crate::trace::record("draw", "u{bits}", &n); n')
    replace(rng, 'rng.fill_bytes(dest)\n',
            'rng.fill_bytes(dest); crate::trace::record("draw", "bytes", &&*dest);\n')
    replace(rng, 'rng.try_fill_bytes(dest)\n',
            'rng.try_fill_bytes(dest)?; crate::trace::record("draw", "try_bytes", &&*dest); Ok(())\n')
    replace(bindings / 'rt.rs', '    reducer.invoke(ctx, args)\n',
            '    crate::trace::end(reducer.invoke(ctx, args))\n')
    replace(bindings / 'rt/registry.rs', 'reducer.invoke(ctx, args).map_err',
            'crate::trace::end(reducer.invoke(ctx, args)).map_err')
    lib = bindings / 'lib.rs'
    replace(lib, 'mod rng;', 'mod rng;\npub mod trace;')

def table_calls(path):
    source = path.read_text()

    def wrap(signature, effect, table='Tbl', before=''):
        nonlocal source
        start = source.index(signature)
        indent = source[source.rindex('\n', 0, start) + 1:start]
        if indent.strip():
            raise ValueError(f'unexpected signature {signature}')
        body = source.index('{', start) + 1
        end = source.index('\n' + indent + '}', body)
        trace = effect.replace('@', f'{table}::TABLE_NAME')
        source = source[:body] + f"""
        {before}
        let result = (move || {{ {source[body:end]} }})();
        {trace}
        result""" + source[end:]

    def value(kind):
        return f'crate::trace::record("{kind}", @, &result);'

    def inserted(kind):
        return f'if let Ok(row) = &result {{ crate::trace::record("{kind}", @, row); }}'

    def scan(index):
        return f'''crate::trace::record("scan", @, &{index});
        let result = Rows(RowSource::Traced(Box::new(result),
            |row| crate::trace::record("read", @, row)));'''

    wrap('fn count(&self)', value('count'), 'Self')
    wrap('fn iter(&self)', scan('""'), 'Self')
    wrap('fn try_insert(&self,', inserted('insert'), 'Self')
    wrap('fn delete(&self, row:', value('deleted'), 'Self',
         'crate::trace::record("delete", Self::TABLE_NAME, &row);')
    wrap('fn clear(&self)', value('clear'), 'Self')
    wrap('pub fn count<Tbl: Table>', value('count'))
    wrap('pub fn delete(&self, col_val:', value('deleted'),
         before='crate::trace::record("key", Col::INDEX_NAME, col_val.borrow());')
    wrap('pub fn update(&self, new_row:', value('update'))
    wrap('pub fn try_insert_or_update(', inserted('upsert'))
    wrap('fn find<Tbl: Table,', value('find'), before='crate::trace::record("key", Col::INDEX_NAME, col_val);')
    for signature in ('pub fn delete<P, K>', 'pub fn delete<B, K>'):
        wrap(signature, value('remove'))
    for signature in ('fn filter_point<Tbl,', 'fn filter<Tbl, Idx,'):
        wrap(signature, scan('Idx::INDEX_NAME'))
    path.write_text(source)
    # Trace each row when the rules take it, as a copy or shared.
    replace(path, '    Encoded(TableIter<R>),', '    Encoded(TableIter<R>), Traced(Box<Rows<R>>, fn(&R)),')
    replace(path, 'RowSource::Encoded(rows) => rows.next(),', '''RowSource::Encoded(rows) => rows.next(),
            RowSource::Traced(rows, trace) => rows.next().inspect(|row| trace(row)),''')
    replace(path, '_ => self.next().map(Rc::new),', '''
            RowSource::Traced(rows, trace) => rows.next_shared().inspect(|row| trace(row)),
            _ => self.next().map(Rc::new),''')
    replace(path, 'return handles::find_shared::<Tbl>(Col::ORDINAL, col_val.borrow());', '''
            crate::trace::record("key", Col::INDEX_NAME, col_val.borrow());
            let row = handles::find_shared::<Tbl>(Col::ORDINAL, col_val.borrow());
            crate::trace::record("find", Tbl::TABLE_NAME, &row.as_deref());
            return row;''')
    replace(path, 'return handles::write_shared::<Self>(row, None)',
            'return handles::write_shared::<Self>(row, None)'
            '.inspect(|row| crate::trace::record("insert", Self::TABLE_NAME, &**row))')


def host_reads(durable):
    """Marks each read that leaves the rules and reaches the Host."""
    replace(durable, 'let mut count = 0;\n        check(unsafe { (self.host.count)',
            'let mut count = 0;\n        crate::trace::record("host", "", &table.0);\n'
            '        check(unsafe { (self.host.count)')
    replace(durable, 'let mut request = scan.request(table);',
            'crate::trace::record("host", "", &table.0);\n        let mut request = scan.request(table);')
    # These follow the mark of their lookup.
    replace(durable, 'let bytes = unsafe { row.get() };\n                let row = if',
            'crate::trace::record("host_row", "", &());\n'
            '                let bytes = unsafe { row.get() };\n                let row = if')


def prepare(root, work, native):
    packages = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--format-version=1'], cwd=root))['packages']
    work.mkdir(exist_ok=True, parents=True)
    for name in ['.cargo', 'crates', 'conformance', 'datascripts', 'importer', 'migrator', 'native-host']:
        if (work / name).is_symlink():
            (work / name).unlink()
        (work / name).symlink_to(root / name)
    for name in ['Cargo.lock', 'rust-toolchain.toml']:
        shutil.copy(root / name, work)
    for name in ['module', 'spacetimedb']:
        src = root / name if name == 'module' else next(
            Path(p['manifest_path']).parent for p in packages if p['name'] == name)
        dest = work / name
        if dest.exists():
            shutil.rmtree(dest)
        shutil.copytree(src, dest, ignore=shutil.ignore_patterns('.git', 'target'))
    manifest, count = re.subn(r'(?m)^spacetimedb = \{ git = .*$', 'spacetimedb = { path = "spacetimedb" }',
                              (root / 'Cargo.toml').read_text())
    if count != 1:
        raise ValueError('check the bindings pin for replay')
    (work / 'Cargo.toml').write_text(manifest)
    (work / 'packages').mkdir(exist_ok=True)
    replace(work / "module/Cargo.toml", 'crate-type = ["cdylib", "rlib"]', 'crate-type = ["cdylib"]')
    # A fixture reducer logs in with a proof.
    replace(work / 'module/Cargo.toml', '\n[dependencies]\n', '\n[dependencies]\nsha1 = "0.10"\n')
    # The replay driver runs no Shard Start, so `init` runs it in both builds.
    replace(work / 'module/src/seed.rs', ', target_arch = "wasm32"))]', '))]')
    module = work / 'module/src/native'
    shutil.copy(HERE / 'fixtures.rs', module / 'replay.rs')
    with (module / 'mod.rs').open('a') as out:
        print('\nmod replay;', file=out)
    bindings = work / 'spacetimedb/src'
    instrument(bindings)
    table_calls(bindings / 'table.rs')
    if native:
        host_reads(bindings / 'native/durable.rs')
        handles = bindings / 'native/handles.rs'
        replace(handles, '(kind.generate)(own, &mut |column| a.ctx.next(bound.id, column).map_err(errno))?;', '''
            let mut id = None;
            (kind.generate)(own, &mut |column| {
                a.ctx.next(bound.id, column).inspect(|n| id = Some(*n as u64)).map_err(errno)
            })?;''')
        replace(handles, '''            return match index {
                Some(n) => table.update(n, row),
                None => table.insert(row),
            };''', '''            let stored = match index {
                Some(n) => table.update(n, row),
                None => table.insert(row),
            }?;
            if let Some(id) = id { crate::trace::record("id", kind.name, &id); }
            return Ok(stored);''')
        replace(handles, '(bound.kind.generate)(row, &mut |column| a.ctx.next(bound.id, column).map_err(errno))', '''
            (bound.kind.generate)(row, &mut |column| {
                let next = a.ctx.next(bound.id, column).map_err(errno)?;
                crate::trace::record("id", bound.kind.name, &(next as u64));
                Ok(next)
            })''')
        replace(handles, '(kind.integrate)(own, &generated);', '''
            if !generated.is_empty() {
                let mut bytes = [0; 8];
                bytes[..generated.len()].copy_from_slice(&generated);
                crate::trace::record("id", kind.name, &u64::from_le_bytes(bytes));
            }
            (kind.integrate)(own, &generated);''')


if __name__ == '__main__':
    prepare(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3] == 'native')
