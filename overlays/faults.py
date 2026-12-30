#!/usr/bin/env python3
"""faults.py CHECKOUT [LIST]: puts planted faults into a checkout of the rules, one switch for each. Never commit the result to a step.
Without LIST it takes faults/$LABEL.py beside this script, for the image workflow.

LIST is a Python file with FAULTS = [(number, 'what is broken', 'file under module/src', 'old text', 'new text'), ...].
The old text must stand exactly once in the file. In the new text, FAULT means "this fault is on":

    FAULTS = [
        (1, 'a write to the unit does not wake its creature', 'creatures/due.rs', '    due.wake(guid);', '    if !FAULT { due.wake(guid); }'),
        (2, 'the bit for combat stays off', 'compact/special.rs', 'word.set(COMBAT, on)', 'word.set(COMBAT, on && !FAULT)'),
    ]

Build one image of this checkout, best with conformance_test_fixture. LYRA_FAULT=n in the environment of the Host turns fault n on."""
import os, runpy, sys
from pathlib import Path
if len(sys.argv) not in (2, 3): sys.exit(__doc__)
listed = sys.argv[2] if len(sys.argv) == 3 else Path(__file__).parent / 'faults' / f'{os.environ["LABEL"]}.py'
source, faults = Path(sys.argv[1]) / 'module/src', runpy.run_path(str(listed))['FAULTS']
if len({f[0] for f in faults}) != len(faults) or any(f[0] < 1 for f in faults): sys.exit('each fault needs its own number from 1')
texts, bad = {}, 0
for number, words, name, old, new in faults:
    text = texts.get(name) or (source / name).read_text(); n = text.count(old)
    if n != 1: print(f'fault {number} ({words}): the old text stands {n} times in {name}'); bad += 1; continue
    if 'FAULT' not in new: print(f'fault {number} ({words}): the new text does not use FAULT'); bad += 1; continue
    texts[name] = text.replace(old, new.replace('FAULT', f'crate::fault({number})'))
if bad: sys.exit(1)
library = texts.get('lib.rs') or (source / 'lib.rs').read_text()
texts['lib.rs'] = library.rstrip('\n') + '''

/// Only in a test build: the fault that LYRA_FAULT names.
pub(crate) fn fault(number: u32) -> bool {
    static CHOSEN: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let read = || std::env::var("LYRA_FAULT").ok().and_then(|text| text.parse().ok());
    *CHOSEN.get_or_init(|| read().unwrap_or(0)) == number
}
'''
for name, text in texts.items(): (source / name).write_text(text)
print(f'{len(faults)} faults in {len(texts) - 1} files: ' + '; '.join(f'{f[0]} {f[1]}' for f in faults))
