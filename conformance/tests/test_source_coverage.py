import importlib.util
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location('source_coverage', Path(__file__).parents[1] / 'source_coverage.py')
source = importlib.util.module_from_spec(spec)
spec.loader.exec_module(source)


class SourceCoverage(unittest.TestCase):
    def test_latest_empty_binding_clears_prior_script(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE map_template(entry INTEGER, patch INTEGER, script_name TEXT);
            INSERT INTO map_template VALUES (1, 1, 'old'), (1, 10, ''), (2, 1, 'keep'), (2, 11, 'future');
        """)
        self.assertEqual(source.script_counts(db, 'map_template'), {'keep': 1})

    def test_never_credit_commented_or_overwritten_registrations(self):
        path = 'src/scripts/example.cpp'
        text = '''// s->Name = "commented"; s->RegisterSelf();
        /* s->Name = "disabled"; s->RegisterSelf(); */
        s->Name = "lost";
        s->Name = "live"; s->RegisterSelf();'''
        self.assertEqual(list(source.registrations({path: text})), [('live', path, 4)])

    def test_dispatch_keeps_rejections_separate_from_handlers(self):
        text = '''DEFINE_HANDLER(CMSG_CAST, STATUS, MAP, &WorldSession::Cast);
        INVALID_PACKET(MSG_IGNORE, UnhandleReason::Unhandled);
        INVALID_PACKET(SMSG_OTHER, UnhandleReason::SendByServer);'''
        self.assertEqual(source.dispatch(text), {
            'CMSG_CAST': ('handler', 'Cast'), 'MSG_IGNORE': ('Unhandled', 'Unhandled')})
        with self.assertRaises(ValueError):
            source.dispatch(text + '\n' + text)
