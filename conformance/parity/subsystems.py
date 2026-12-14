import csv
from collections import defaultdict

from common import HERE, ROOT, VM

# A review location does not imply the two files implement the same rules.
HOMES = """
AI creatures/ai
Anticheat world
AuctionHouse auction
Battlegrounds battleground/queue
Chat native/chat
Commands gm
Database importer/src/world_import.rs
Group group
Guild guild/mod
Handlers native/mod
LFG meeting_stone/matching
Mail mail
Maps nav
Movement motion
Objects world
OutdoorPvP pvp/plaguelands
PacketBroadcast native/visibility
PlayerBots actor
Server native/mod
Spells spell/mod
Threat threat
Transports transport/mod
vmap vmap
AccountData account_data
AccountMgr auth
AuraRemovalMgr spell/dispel
AutoBroadCastMgr chat
Camera native/visibility
ClientDefines crates/lyracore-protocol/src/lib.rs
Conditions condition
CreatureGroups creatures/linking
Formulas xp
GMTicketMgr native/ticket
GameEventMgr game_events
Geometry geometry
GossipDef gossip
GuardMgr creatures/assistance
HardcodedEvents game_events
HonorMgr honor/standing
InstanceStatistics encounter
ItemEnchantmentMgr items/properties
Language native/chat
LootMgr loot/mod
LoveIsInTheAir game_events
ObjectAccessor world
ObjectGridLoader creatures/population
ObjectGuid native/object
ObjectMgr importer/src/world_import.rs
ObjectPosSelector geometry
PacketProcessing native/mod
PlayerDump character_migration
QuestDef quest
ReputationMgr reputation
ScriptMgr importer/src/eventai_vmangos.rs
ScriptedGossip gossip
SharedDefines crates/lyracore-shared/src/lib.rs
SniffFile conformance/README.md
SocialMgr chat
StatSystem stats
UnitAuraProcHandler spell/proc
UnitEvents spell/scheduler
Weather weather
World config
WorldStates native/world
pchdef Cargo.toml
"""


def main():
    base = VM / "src/game"
    homes = dict(row.split() for row in HOMES.strip().splitlines())
    groups = defaultdict(list)
    for path in sorted(base.rglob("*")):
        if path.suffix in (".cpp", ".h", ".hpp"):
            key = path.relative_to(base).parts[0] if path.parent != base else path.stem
            groups[key].append(path)
    if groups.keys() != homes.keys():
        raise ValueError(groups.keys() ^ homes.keys())
    with (HERE / "subsystems.tsv").open("w", newline="") as out:
        writer = csv.writer(out, delimiter="\t", lineterminator="\n")
        writer.writerow(["subsystem", "files", "first_source", "review_at"])
        for key, paths in sorted(groups.items()):
            local = homes[key]
            if "." not in local:
                local = f"module/src/{local}.rs"
            if not (ROOT / local).is_file():
                raise ValueError(local)
            writer.writerow([key, len(paths), f"{paths[0].relative_to(VM)}:1", local])


if __name__ == "__main__":
    main()
