"""Invented ground for `release_load.py`: flat terrain with houses, ruins, trees and doors. It holds no world data."""

import math
import random
import struct

MAP_EDGE, CELL, WALK_DIM, OBSTACLE_DIM = 17066.666, 100 / 3, 64, 32
TERRAIN, NAVIGATION = 0, 1
WALLS_ACTIVE = 2
GENERATION = 1
# The kind of a triangle, its group and its flags: an indoor group, an outdoor group and a doodad.
HOUSE, RUIN, TREE = (struct.pack('<BII', *kind) for kind in ((0, 1, 0), (0, 2, 0x8000), (1, 0, 0)))
DOOR = 5090910


def box(x, y, width, depth, height, squares):
    """The triangles of a box on the ground, each side cut into squares by squares."""
    faces = [((x, y, 0), (width, 0, 0), (0, 0, height)), ((x, y + depth, 0), (width, 0, 0), (0, 0, height)),
             ((x, y, 0), (0, depth, 0), (0, 0, height)), ((x + width, y, 0), (0, depth, 0), (0, 0, height)),
             ((x, y, height), (width, 0, 0), (0, depth, 0))]
    for corner, along, up in faces:
        def at(i, j):
            return tuple(c + (a * i + u * j) / squares for c, a, u in zip(corner, along, up))
        for i in range(squares):
            for j in range(squares):
                yield at(i, j), at(i + 1, j), at(i, j + 1)
                yield at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)


def walls(runs):
    """Writes (class, triangles) runs as `lyracore_shared::vmap::encode_shared_corners` does."""
    corners, codes, count = [], b'', 0
    for kind, triangles in runs:
        codes += kind + struct.pack('<H', len(triangles))
        count += len(triangles)
        for corner in (corner for triangle in triangles for corner in triangle):
            back = corners[::-1].index(corner) + 1 if corner in corners else 0
            if back < 255:
                codes += bytes([back])
            else:
                codes += struct.pack('<BH', 255, len(corners) - back)
            if not back:
                corners.append(corner)
    return struct.pack('<BII', 2, count, len(corners)) + b''.join(struct.pack('<3f', *c) for c in corners) + codes


def footprint(boxes, near_x, near_y, dim):
    """Which squares of a cell the boxes cover, in the order of its navigation maps."""
    for row in range(dim):
        for column in range(dim):
            x, y = near_x - (column + 0.5) * CELL / dim, near_y - (row + 0.5) * CELL / dim
            yield any(left - 0.5 <= x <= left + width + 0.5 and low - 0.5 <= y <= low + depth + 0.5
                      for left, low, width, depth, _ in boxes)


def store(host, kind, reducer, rows):
    """Imports one generation of terrain or navigation cells the way the importer does."""
    generation = GENERATION + kind
    host.call('stage_geometry_generation', [generation, kind, 0, len(rows), [0] * 32, 'release load'])
    packed = struct.pack('<I', len(rows)) + b''.join(struct.pack('<QQ', generation, key) + row for key, row in rows)
    host.call(reducer, [generation, packed.hex()])
    host.call('activate_geometry_generation', [generation])


def rows_of_cell(boxes, near_x, near_y):
    """Flat ground as a terrain row, and a navigation row on which the boxes stand in the way."""
    free = [not covered for covered in footprint(boxes, near_x, near_y, WALK_DIM)]
    walk = bytes(sum(free[at + bit] << bit for bit in range(8)) for at in range(0, len(free), 8))
    tops = bytes(16 if covered else 255 for covered in footprint(boxes, near_x, near_y, OBSTACLE_DIM))
    return (struct.pack('<I145ff?IQBQ', 145, *[0.0] * 145, 0.0, False, 0, 0, 1, 0),
            struct.pack('<fI', 0.0, len(walk)) + walk + struct.pack('<I', len(tops)) + tops + b'\1')


def lay(host, first_x, last_x, y, open_yards):
    """Lays ground from first_x to last_x around y. Houses keep open_yards from y, so that fights see each other."""
    draw = random.Random(1)
    terrain, navigation = [], []
    host.sql('INSERT INTO game_vmap_generation (id,map_id,state,expected_chunks,accepted_chunks,expected_bytes,'
             'manifest_digest,source_identity,selection_identity) '
             f"VALUES ({GENERATION},0,{WALLS_ACTIVE},0,0,0,0x{'00' * 32},'release load','release load')")
    index = [int((MAP_EDGE - edge) / CELL) for edge in (last_x, first_x, y + 100, y - 100)]
    for cell_x in range(index[0], index[1] + 1):
        for cell_y in range(index[2], index[3] + 1):
            key = cell_x << 16 | cell_y
            near_x, near_y = MAP_EDGE - cell_x * CELL, MAP_EDGE - cell_y * CELL
            trees = [(near_x - draw.uniform(3, 32), near_y - draw.uniform(3, 32), 1, 1, 8) for _ in range(6)]
            houses = [(near_x - 22, near_y - 20, 12, 8, 5)] if abs(near_y - 16 - y) > open_yards + 4 else []
            # A step that many rays test and that nobody walks around.
            ruins = [(near_x - 20, near_y - 20, 8, 8, 0.4)]
            runs = [(kind, [triangle for shape in shapes for triangle in box(*shape, squares)])
                    for kind, shapes, squares in ((HOUSE, houses, 8), (RUIN, ruins, 6), (TREE, trees, 2)) if shapes]
            host.sql('INSERT INTO game_vmap_generation_chunk (id,generation_id,shard_ordinal,key,map_id,cell_x,cell_y,blob) '
                     f'VALUES ({key},{GENERATION},0,{key},0,{cell_x},{cell_y},0x{walls(runs).hex()})')
            if houses:
                host.sql('INSERT INTO game_vmap_indoor_cell (id,generation_id,key) '
                         f'VALUES ({key},{GENERATION},{key})')
            ground, paths = rows_of_cell(houses + trees, near_x, near_y)
            terrain.append((key, ground))
            navigation.append((key, paths))
    store(host, TERRAIN, 'append_terrain_cells', terrain)
    store(host, NAVIGATION, 'append_navigation_cells', navigation)
    door = walls([(TREE, list(box(-1, -0.1, 2, 0.2, 3, 1)))]).hex()
    for number in range(math.ceil((last_x - first_x) / 25)):
        entry = DOOR + number
        host.sql(f'INSERT INTO game_go_model (entry,scale,radius,blob) VALUES ({entry},1.0,4.0,0x{door})')
        host.call('debug_spawn_gameobject', [entry, 0, 259, 0, 0, first_x + 25 * number, y + open_yards, 0, 0, 0, 0, 0])
    host.call('debug_set_vmap_enabled', [True])
