"""One ticket per outdoor creature template, irrespective of spawn density."""
from collections import Counter, defaultdict
import sys

from frames import creatures, db, latest, save, used


def frame():
    maps = latest("map_template")
    factions = latest("faction_template", "build", 5875, "id")
    linked = {guid for query in ("select leader_guid,member_guid from creature_groups",
                                 "select guid,master_guid from creature_linking")
              for row in db.execute(query) for guid in row}
    locations = defaultdict(list)
    for row in db.execute("select * from creature where 10 between patch_min and patch_max"):
        for key in ("id", "id2", "id3", "id4", "id5"):
            if row[key]:
                locations[row[key]].append(row)

    def reject(c):
        rows = locations.get(c["entry"])
        if not rows:
            return "unspawned"
        outdoors = [r for r in rows if r["map"] in (0, 1)]
        if not outdoors:
            types = {maps[r["map"]]["map_type"] for r in rows if r["map"] in maps}
            return "raid_map" if 2 in types else "dungeon_map" if 1 in types else "other_map"
        if c["rank"] == 3 or c["static_flags1"] & 0x11000:
            return "raid_or_boss"
        if c["rank"] not in (0, 4):
            return "elite_or_rare_elite"
        if all(r["guid"] in linked for r in outdoors):
            return "group_or_link_only"
        if c["level_min"] < 1 or c["level_max"] > 60 or c["health_multiplier"] > 2:
            return "level_or_health"
        if not any(r["health_percent"] > 0 and r["guid"] not in linked for r in outdoors):
            return "dead_spawn"
        if c["static_flags1"] & 0x228 or c["flags_extra"] & 0x44080:
            return "immune_hidden_or_dead"
        if c["type"] in (10, 11, 12) or c["civilian"] or c["racial_leader"] or c["flags_extra"] & 1024:
            return "noncombat_or_guard"
        faction = factions.get(c["faction"])
        if not faction or faction["friendly_mask"] & 3 or faction["our_mask"] & 7 or faction["faction_id"] == 72:
            return "allied_or_player_faction"
        if any(w in c["name"].lower() for w in ("[ph]", "(dnd)", "trigger", "invisible", "unused", "test npc", "only gm")):
            return "placeholder"
        return None

    counts = Counter()
    selected = {}
    for entry, c in creatures.items():
        reason = reject(c)
        if reason:
            counts[reason] += 1
        else:
            selected[entry] = c
    assert sum(counts.values()) + len(selected) == len(creatures)
    return selected, counts


if __name__ == "__main__":
    selected, counts = frame()
    save("creatures", selected, used(sys.argv[1:])["creatures"], counts)
