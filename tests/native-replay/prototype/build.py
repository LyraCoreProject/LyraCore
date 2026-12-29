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
    lib = bindings / 'lib.rs'
    replace(lib, 'mod rng;', 'mod rng;\npub mod trace;')
    replace(lib, '    fn new(db: Local,', '    pub fn new(db: Local,')
    replace(lib, 'panic!("ReducerContext::identity() is only available in wasm or native test-utils contexts")',
            'Identity::ZERO')


def table_calls(path):
    source = path.read_text()

    def wrap(signature, native, effect, table='Tbl', before=''):
        nonlocal source
        name = f'{table}::TABLE_NAME'
        start = source.index(signature)
        indent = source[source.rindex('\n', 0, start) + 1:start]
        if indent.strip():
            raise ValueError(f'unexpected signature {signature}')
        body = source.index('{', start) + 1
        end = source.index('\n' + indent + '}', body)
        trace = effect.replace('@', name)
        source = source[:body] + f"""
        {before}
        #[cfg(target_arch="wasm32")]
        let result = {{ {source[body:end]} }};
        #[cfg(not(target_arch="wasm32"))]
        let result = {{ use crate::prototype as store; {native} }};
        {trace}
        result""" + source[end:]

    def value(kind):
        return f'crate::trace::record("{kind}", @, &result);'

    def inserted(kind):
        return f'if let Ok(row) = &result {{ crate::trace::record("{kind}", @, row); }}'

    def scan(index):
        return f'''crate::trace::record("scan", @, &{index});
        let result = result.inspect(|row| crate::trace::record("read", @, row));'''

    wrap('fn count(&self)', 'store::count::<Self>()', value('count'), 'Self')
    wrap('fn iter(&self)', 'store::all::<Self>()', scan('""'), 'Self')
    wrap('fn try_insert(&self,', 'store::insert::<Self>(row)', inserted('insert'), 'Self')
    wrap('fn delete(&self, row:', 'store::delete_row::<Self>(row)', value('deleted'), 'Self',
         'crate::trace::record("delete", Self::TABLE_NAME, &row);')
    wrap('fn clear(&self)', 'store::clear::<Self>()', value('clear'), 'Self')
    wrap('pub fn count<Tbl: Table>', 'store::count::<Tbl>()', value('count'))
    wrap('pub fn delete(&self, col_val:', 'store::delete::<Tbl, Col>(col_val.borrow())',
         value('deleted'), before='crate::trace::record("key", Col::INDEX_NAME, col_val.borrow());')
    wrap('pub fn update(&self, new_row:', 'store::update::<Tbl, Col>(new_row)', value('update'))
    wrap('pub fn try_insert_or_update(', 'self.delete(Col::get_field(&new_row)); store::insert::<Tbl>(new_row)',
         inserted('upsert'))
    wrap('fn find<Tbl: Table,', 'store::find::<Tbl, Col>(col_val)', value('find'),
         before='crate::trace::record("key", Col::INDEX_NAME, col_val);')
    for signature, ranged, operation in [
        ('pub fn delete<P, K>', False, 'remove'), ('fn filter_point<Tbl,', False, 'scan'),
        ('pub fn delete<B, K>', True, 'remove'), ('fn filter<Tbl, Idx,', True, 'scan')
    ]:
        method = f'store::{operation}::<Tbl, Idx>'
        point = f'with_point_arg(|key| {method}(key, None))'
        code = f'point.{point}'
        if ranged:
            code = f'''if const {{ is_point_scan::<Idx, B, _, _>() }} {{
                b.{point}
            }} else {{
                let args = b.get_range_args();
                let (key, n, lo, hi) = args.args_for_syscall();
                {method}(key, Some((n.0, lo, hi)))
            }}'''
        wrap(signature, code, scan('Idx::INDEX_NAME') if operation == 'scan' else value('remove'))
    path.write_text(source)


def prepare(work):
    packages = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--format-version=1'], cwd=ROOT))['packages']
    work.mkdir(exist_ok=True, parents=True)
    for name in ['.cargo', 'crates', 'conformance', 'datascripts', 'importer', 'migrator', 'native-host']:
        if (work / name).is_symlink():
            (work / name).unlink()
        if not (work / name).exists():
            (work / name).symlink_to(ROOT / name)
    for name in ['Cargo.lock', 'rust-toolchain.toml']:
        shutil.copy(ROOT / name, work)
    for name in ['module', 'spacetimedb', 'spacetimedb-bindings-macro']:
        src = ROOT / name if name == 'module' else next(
            Path(p['manifest_path']).parent for p in packages if p['name'] == name)
        dest = work / name
        if dest.exists():
            shutil.rmtree(dest)
        shutil.copytree(src, dest, ignore=shutil.ignore_patterns('.git', 'target'))
    manifest = (ROOT / 'Cargo.toml').read_text()
    manifest, count = re.subn(r'(?m)^spacetimedb = \{ git = .*$', '''spacetimedb = { path = "spacetimedb" }
spacetimedb-bindings-macro = { path = "spacetimedb-bindings-macro" }''', manifest)
    if count != 1:
        raise ValueError('check the bindings pin for replay')
    (work / 'Cargo.toml').write_text(manifest)
    replace(work / "module/Cargo.toml", 'crate-type = ["cdylib", "rlib"]', 'crate-type = ["cdylib"]')
    module = work / 'module/src/native'
    shutil.copy(HERE / 'fixtures.rs', module / 'replay.rs')
    with (module / 'mod.rs').open('a') as out:
        print('\nmod replay;', file=out)
    bindings = work / 'spacetimedb/src'
    instrument(bindings)
    table_calls(bindings / 'table.rs')
    prototype(work, bindings)


def prototype(work, bindings):
    shutil.copy(HERE / 'store.rs', bindings / 'prototype.rs')
    (bindings / 'prototype').mkdir(exist_ok=True)
    shutil.copy(HERE / 'abi.rs', bindings / 'prototype')
    lib = bindings / 'lib.rs'
    replace(lib, 'pub use spacetimedb_bindings_sys as sys;', '''
#[cfg(not(target_arch="wasm32"))]
pub mod prototype;
pub mod sys {
    pub use spacetimedb_bindings_sys::*;
    #[cfg(not(target_arch="wasm32"))]
    pub use crate::prototype::{datastore_clear, table_id_from_name};
}''')
    replace(lib, 'sys::table_id_from_name(table_name)', 'spacetimedb_bindings_sys::table_id_from_name(table_name)')
    macros = work / 'spacetimedb-bindings-macro/src'
    replace(macros / 'reducer.rs', '            #generated_describe_function', '''
            #[cfg(not(target_arch="wasm32"))]
            #[used]
            #[unsafe(link_section="live_reducers")]
            static LIVE: spacetimedb::prototype::Reducer = (#reducer_name, #func_name::invoke);
            #generated_describe_function''')
    macro = macros / 'table.rs'
    replace(macro, '    let tabletype_impl = quote! {', '''
    let tabletype_impl = quote! {
        #[cfg(not(target_arch="wasm32"))]
        #[used]
        #[unsafe(link_section="live_tables")]
        static LIVE: fn() -> &'static str = || <#tablehandle_ident as spacetimedb::table::TableInternal>::TABLE_NAME;''')


if __name__ == '__main__':
    prepare(Path(sys.argv[1]))
