"""Run Meld against a Disposable Host, kill the Host and check the same edits again."""

import argparse
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time
from urllib.request import urlopen

from host import Host, ROOT


def seed(host):
    host.ensure_home_map()
    if not host.rows('SELECT id FROM game_faction_template WHERE id = 35'):
        host.sql('INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,'
                 'enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3) '
                 'VALUES (35,0,0,0,0,0,0,0,0,0,0,0,0)')
    if not host.rows('SELECT map_id FROM game_creature_spawn_map WHERE map_id = 0'):
        host.sql('INSERT INTO game_creature_spawn_map (map_id) VALUES (0)')
    for entry, name in [(5080100, 'Patroller'), (5080101, 'Guard'), (5080102, 'Scout')]:
        host.sql('INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,'
                 'npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,'
                 'money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,'
                 'pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) '
                 f"VALUES ({entry},'{name}','',100,10,152,35,4,0,7,0,0,0,1,2000,0,0,10,152,0,1,2,0,0,0,0,0)")
    host.call('operator_create_creature_spawn', [5080100, dict(
        map_id=0, x=-60, y=-50, z=10, orientation=0, movement_type=2, respawn_secs=60, rest=None)])
    [[guid]] = host.rows('SELECT guid FROM game_creature_spawn WHERE entry = 5080100')
    for n in range(1, 4):
        host.sql('INSERT INTO game_creature_waypoint (id,creature_guid,x,y,z,wait_ms,orientation,wander_yd,'
                 f'script_id,source_point) VALUES ({7100+n},{guid},{-60-n},-50,10,{1000*n},1.5,2,{40+n},{n})')

    for entry in [5080103, 5080104]:
        host.sql('INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,'
                 f"respawn_secs,gather_gray,lock_id,size) VALUES ({entry},0,300,'Test door',0,0,0,0,0,0,1)")
    host.sql('INSERT INTO game_gameobject_pool (pool_id,max_active) VALUES (71,1)')
    host.sql('INSERT INTO game_gameobject_pool_member (point_id,pool_id,template_entry,map_id,x,y,z,orientation,'
             'weight,rotation_3) VALUES (71,71,5080104,0,-70,-100,10,0,100,1)')
    host.call('arm_pools', ['71'])

    host.sql('INSERT INTO game_gossip_condition (condition_id,kind,value1,value2,value3,value4,flags) '
             'VALUES (71,0,0,0,0,0,0)')
    host.sql('INSERT INTO game_creature_loot (id,creature_entry,item_entry,chance_bp,count,group_id,quest_only) '
             'VALUES (71,5080100,25,7500,1,0,false)')
    host.character('Melder', at=(0, 20, 0, 0))


def spell_source(path):
    tables = json.loads((ROOT / 'importer/manifests/vmangos-4641790.json').read_text())['tables']
    with sqlite3.connect(path) as db:
        for table, key in [('spell_template', 'entry,build'), ('spell_mod', 'Id'), ('spell_effect_mod', 'Id,EffectIndex')]:
            columns = []
            for kind, names in tables[table]['columns'].items():
                default = "''" if kind == 'text' else '0'
                columns.extend(f'"{name}" {kind} DEFAULT {default}' for name in names)
            db.execute(f'CREATE TABLE {table} ({",".join(columns)}, PRIMARY KEY ({key}))')
        db.execute('INSERT INTO spell_template (entry,build,name,school,spellIconId,effect1,effectBasePoints1,'
                   "effectImplicitTargetA1,equippedItemClass) VALUES (133,5875,'Test bolt',2,1,2,19,6,-1)")


def run_phase(meld, env, phase):
    print(f'Meld {phase}', flush=True)
    command = ['go', 'test', '-json', '-count=1', '-run', '^Test.*Lyra.*Live$', './internal/vmangos']
    result = subprocess.run(command, cwd=meld, env=dict(env, LYRA_PHASE=phase), stdout=subprocess.PIPE, text=True)
    passed = set()
    skipped = []
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if 'Output' in event:
            print(event['Output'], end='', flush=True)
        if event['Action'] == 'skip':
            skipped.append(event.get('Test', event['Package']))
        if event['Action'] == 'pass' and 'Test' in event:
            passed.add(event['Test'])
    result.check_returncode()
    if skipped or 'TestLyraEditorLive' not in passed or len(passed) < 2:
        raise RuntimeError(f'{phase}: missing or skipped live tests: passed={passed}, skipped={skipped}')
    return passed


def run_browser(host, meld, env, run, shots):
    """Drive the packaged editor and verify the writes from outside the browser."""
    shots.mkdir(parents=True, exist_ok=True)
    item = int(json.loads(Path(env['LYRA_STATE']).read_text())['Item'])
    creature = 5080102  # Scout, left untouched by the Go tests.
    local = run / 'editor-home'
    local.mkdir()
    client = run / 'editor-client'
    binary = run / 'Meld-page'
    page = 'http://127.0.0.1:34115'
    browser_env = dict(env, CGO_ENABLED='0', HOME=str(local),
                       XDG_CONFIG_HOME=str(local / 'config'), XDG_CACHE_HOME=str(local / 'cache'),
                       XDG_DATA_HOME=str(local / 'data'), XDG_STATE_HOME=str(local / 'state'),
                       MELD_WOW_PATH=str(client), MELD_LYRACORE_URL=env['LYRA_URL'],
                       MELD_LYRACORE_DATABASE=env['LYRA_DATABASE'],
                       MELD_LYRACORE_TOKEN_FILE=env['LYRA_TOKEN_FILE'],
                       WAILS_SERVER_HOST='127.0.0.1', MELD_URL=page + '/?nosave&nosession&defaults',
                       PROBE_REALM_DISPOSABLE='1', PROBE_REALM_ITEM=str(item), PROBE_TIMEOUT='75')
    deadline = time.monotonic() + 240

    def remaining():
        return max(1, deadline - time.monotonic())

    def build(command, cwd=meld):
        # Keep the runner's shared Bun and Go caches for the build.
        subprocess.run(command, cwd=cwd, env=dict(env, CGO_ENABLED='0'), check=True, timeout=remaining())

    build(['bun', 'install', '--frozen-lockfile'], meld / 'frontend')
    build(['bun', 'run', 'build'], meld / 'frontend')
    build(['go', 'build', '-tags', 'server', '-o', str(binary), '.'])
    build(['go', 'run', './cmd/meld-realm-fixture', str(client)])
    with (shots / 'server.log').open('w') as log:
        proc = subprocess.Popen([str(binary)], cwd=meld, env=browser_env, stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(40):
                if proc.poll() is not None:
                    raise RuntimeError(f'Meld browser server exited with status {proc.returncode}')
                try:
                    with urlopen(page + '/meld/backend.js', timeout=1) as response:
                        if b'window.__meldServerMode = true' in response.read():
                            break
                except OSError:
                    pass
                time.sleep(0.25)
            else:
                raise RuntimeError('Meld browser server did not start')

            # Chrome's first launch with this HOME prepares the font cache.
            chrome = ['google-chrome', '--headless=new', f'--user-data-dir={run / "warm-chrome"}']
            subprocess.run([*chrome, '--dump-dom', 'about:blank'], env=browser_env,
                           stdout=subprocess.DEVNULL, check=True, timeout=min(45, remaining()))
            with (shots / 'probe.log').open('w') as probe_log:
                result = subprocess.run(
                    ['bun', 'frontend/probes/run.mjs', '--page-only', 'realm-editor', '--shot', str(shots)],
                    cwd=meld, env=browser_env, stdout=probe_log, stderr=subprocess.STDOUT, timeout=remaining())
            print((shots / 'probe.log').read_text(), flush=True)
            result.check_returncode()
        except (RuntimeError, subprocess.SubprocessError):
            if not any(shots.glob('*.png')) and proc.poll() is None and remaining() > 1:
                diagnostic = shots / 'browser-diagnostic.png'
                with (shots / 'browser-diagnostic.log').open('w') as log:
                    try:
                        subprocess.run(
                            [*chrome, '--use-angle=swiftshader', '--enable-unsafe-swiftshader',
                             '--window-size=1400,900', '--timeout=10000',
                             f'--screenshot={diagnostic}', browser_env['MELD_URL']],
                            env=browser_env, stdout=log, stderr=subprocess.STDOUT, timeout=min(20, remaining()))
                    except subprocess.TimeoutExpired:
                        pass
            raise
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    expected = ['menu-file', 'menu-tools', 'menu-world', 'item-saved', 'creature-saved', 'creature-spells', 'creature-looks']
    for name in expected:
        if not (shots / f'realm-editor-{name}.png').stat().st_size:
            raise RuntimeError(f'Empty Realm editor screenshot: {name}')
    if host.rows(f'SELECT name FROM game_item_template WHERE entry = {item}') != [['Realm browser probe item']]:
        raise RuntimeError(f'Browser item save did not persist for entry {item}')
    if host.rows(f'SELECT level,max_level FROM game_creature_template WHERE entry = {creature}') != [[11, 11]]:
        raise RuntimeError(f'Browser creature save did not persist for entry {creature}')
    print(f'Meld browser saves confirmed by SQL for item {item} and creature {creature}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ['host', 'module', 'meld', 'importer']:
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--screenshots', type=Path)
    args = parser.parse_args()
    with Host(args.host.resolve(), args.module) as host:
        seed(host)
        run = Path(host.directory.name)
        source = run / 'world.sqlite'
        spell_source(source)
        env = dict(os.environ, LYRA_THROWAWAY='1', LYRA_URL=f'http://127.0.0.1:{host.http_port}',
                   LYRA_DATABASE=host.database, LYRA_TOKEN_FILE=str(host.operator_token),
                   LYRA_STATE=str(run / 'edits.json'), MELD_LYRACORE_WORLD_SOURCE=str(source),
                   MELD_LYRACORE_SPELL_COMPILER=str(ROOT / 'native-host/editor-spells.py'),
                   MELD_LYRACORE_IMPORTER=str(args.importer.resolve()))
        written = run_phase(args.meld, env, 'write')
        host.restart()
        read = run_phase(args.meld, env, 'read')
        if written != read:
            raise RuntimeError(f'live tests differed across restart: {written ^ read}')
        if args.screenshots:
            run_browser(host, args.meld.resolve(), env, run.resolve(), args.screenshots.resolve())


if __name__ == '__main__':
    main()
