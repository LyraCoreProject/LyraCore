import re
import unittest

from sql_defaults import canonical, in_table_order, published_columns


def definition():
    column = lambda name, kind: {'name': {'some': name}, 'algebraic_type': kind}
    identity = {'Product': {'elements': [column('__identity__', {'U256': []})]}}
    option = {'Sum': {'variants': [column('some', {'U32': []}), column('none', {'Product': {'elements': []}})]}}
    return {'sections': [
        {'Typespace': {'types': [{'Product': {'elements': [
            column('id', {'U32': []}), column('hostile', {'Bool': []}), column('radius', {'F32': []}),
            column('class', {'I32': []}), column('owner', identity), column('label', {'String': []}),
            column('cap', option), column('ppm', {'F32': []}),
        ]}}]}},
        {'Tables': [{'source_name': 'game_fixture', 'product_type_ref': 0, 'default_values': [
            {'col_id': 1, 'value': '01'}, {'col_id': 2, 'value': '022bc73e'}, {'col_id': 3, 'value': 'ffffffff'},
            {'col_id': 4, 'value': '01' + '00' * 31}, {'col_id': 5, 'value': '050000004f27426f62'},
            {'col_id': 6, 'value': '01'},
        ]}]},
    ]}


class PublishedColumnsTest(unittest.TestCase):
    def test_each_declared_default_reads_as_its_sql_literal(self):
        self.assertEqual(published_columns(definition())['game_fixture'], [
            ('id', None), ('hostile', 'true'), ('radius', '0.389'), ('class', '-1'),
            ('owner', '0x' + '0' * 62 + '01'), ('label', "'O''Bob'"), ('cap', None), ('ppm', None),
        ])

    def test_omitted_columns_take_their_published_default(self):
        columns = published_columns(definition())['game_fixture']
        query = "INSERT INTO game_fixture (ppm,id,cap) VALUES (0.0,7,0);SELECT ';' FROM game_fixture"
        self.assertEqual(in_table_order(query, lambda table: columns),
                         "INSERT INTO game_fixture (id,hostile,radius,class,owner,label,cap,ppm) "
                         f"VALUES (7,true,0.389,-1,0x{'0' * 62}01,'O''Bob',0,0.0);SELECT ';' FROM game_fixture")

    def test_an_omitted_column_without_a_default_is_refused(self):
        columns = published_columns(definition())['game_fixture']
        with self.assertRaisesRegex(ValueError, r'^game_fixture\.ppm has no value and no default$'):
            in_table_order("INSERT INTO game_fixture (id,cap) VALUES (7,0)", lambda table: columns)


class TableOrderTest(unittest.TestCase):
    ORDER = {
        'game_faction': [('faction_id', None), ('base_standing', None), ('base_standing_2', None), ('base_race_mask_1', None)],
        'game_gossip_condition': [('condition_id', None), ('value_1', None), ('value_2', None)],
    }

    def order(self, query):
        return in_table_order(query, self.ORDER.__getitem__)

    def test_named_columns_and_every_row_follow_the_table_order(self):
        query = "INSERT INTO game_faction (faction_id,base_race_mask_1,base_standing_2,base_standing) VALUES (1,2,1000,-42000),(3,'a,(b)',0,7)"
        self.assertEqual(self.order(query), "INSERT INTO game_faction (faction_id,base_standing,base_standing_2,base_race_mask_1) VALUES (1,-42000,1000,2),(3,7,0,'a,(b)')")

    def test_source_names_match_their_published_snake_case_names(self):
        query = "INSERT INTO game_gossip_condition (value2,condition_id,value1) VALUES (2,7,1)"
        self.assertEqual(self.order(query), "INSERT INTO game_gossip_condition (condition_id,value_1,value_2) VALUES (7,1,2)")

    def test_ordered_and_unrelated_statements_are_unchanged(self):
        for query in [
            "INSERT INTO game_gossip_condition (condition_id,value_1,value_2) VALUES (1,2,3)",
            "SELECT * FROM game_faction",
        ]:
            self.assertEqual(self.order(query), query)

    def test_an_insert_the_table_cannot_hold_is_refused(self):
        for query, error in [
            ("INSERT INTO game_faction (faction_id,other) VALUES (1,2)", "game_faction has no column `other`"),
            ("INSERT INTO game_faction (faction_id,faction_id) VALUES (1,2)", "game_faction.faction_id is named twice"),
            ("INSERT INTO game_faction (faction_id,base_standing) VALUES (1,2,3)", "game_faction: 3 values for 2 columns"),
            ("INSERT INTO game_faction (base_standing,faction_id) VALUES 1, 2", "game_faction: malformed VALUES"),
        ]:
            with self.assertRaisesRegex(ValueError, f'^{re.escape(error)}$'):
                self.order(query)

    def test_canonical_names_split_where_convert_case_snake_splits(self):
        for source, published in [('value1', 'value_1'), ('p0_kind', 'p_0_kind'), ('data10', 'data_10'), ('x2y', 'x_2_y'),
                                  ('base_standing_2', 'base_standing_2'), ('castTimeIndex', 'cast_time_index'),
                                  ('HTTPServer', 'http_server'), ('a__b', 'a_b'), ('_x1', 'x_1'), ('9lives', '9_lives'),
                                  ('ABC1', 'abc_1'), ('IDs', 'i_ds')]:
            self.assertEqual(canonical(source), published)


if __name__ == '__main__':
    unittest.main()
