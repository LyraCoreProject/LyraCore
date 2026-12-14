import re
import tomllib
from collections import defaultdict

from common import ROOT, VM, emit

GAME = VM / "src/game"
MODULE = ROOT / "module/src"

PROBES = """
formula|Grey kill boundary|Formulas.h GetGrayLevel(|xp grey_level|kill_experience|implemented|Same bands through 5, through 39 and above.
formula|Party XP multiplier|Formulas.h xp_in_group_rate(|xp group_xp_rate|kill_experience|implemented|Same factors through five and same floor above five.
formula|Kill XP|Formulas.h uint32 Gain(|xp xp_for_kill|kill_experience|partial|Compare elite multipliers and rounding at the grey boundary.
formula|Rested XP|Objects/Player.cpp ::GetXPRestBonus(|xp rest_bonus|rested_experience|partial|Check the fractional pool after successive kills.
formula|Kill honor|Formulas.h GetHonorGain(|honor/gain honorable_kill_points|pvp_flags_and_honor|partial|Compare the repeated victim penalty and level scaling.
formula|Health regeneration|Objects/Player.cpp ::RegenerateHealth(|combat/regeneration health_per_tick|resource_regeneration|partial|Compare class and spirit bonuses in combat.
formula|Power regeneration|Objects/Player.cpp ::Regenerate(Powers|combat/regeneration regenerate_power|resource_regeneration|partial|Check tick phase when leaving combat.
formula|Reputation gain|Objects/Player.cpp ::CalculateReputationGain(|reputation gain_reputation|reputation_gain|partial|Compare low level kills and fractional gain.
formula|Weapon skill gain|Objects/Player.cpp ::UpdateCombatSkills(|skill weapon_skillup_chance_bp|skill_progression|partial|Compare chance against higher level victims.
formula|Death durability|Objects/Player.cpp ::DurabilityLossAll(|items/ops apply_death_durability_loss|death_and_resurrection|partial|Compare rounding and inventory eligibility.
formula|Landing damage|Objects/Player.cpp ::HandleFall(|world fall_damage|character_movement|partial|Compare landings on a moving deck.
formula|Melee attack table|Objects/SpellCaster.cpp ::RollMeleeOutcomeAgainst(|combat/attack_table roll_attack|auto_attack|partial|Check roll order and facing exemptions. The 5875 combat rating field alone supplies no formula.
timer|Creature corpse decay|Objects/Creature.cpp m_corpseDelay = sWorld|creatures/tick/lifecycle corpse_delay_secs|creature_world_behavior|partial|Check each rank before and after looting.
timer|Creature respawn|Objects/Creature.cpp m_respawnDelay = data|creatures/spawn respawn_delays|creature_world_behavior|partial|Check when each random delay is drawn.
timer|Forced despawn|Objects/Creature.cpp ::ForcedDespawn(|creatures/eventai/mobility force_despawn|creature_script_behavior|partial|Check delayed removal and the next spawn.
timer|Raid reset|Maps/MapPersistentStateMgr.cpp ::CalculateNextResetTime(|raid_lockout next_reset_micros|map_and_trigger_rules|partial|Compare the next weekly boundary across restart.
timer|Mail expiry|ObjectMgr.cpp ::ReturnOrDeleteOldMails(|mail_timer expires_at|mailbox|partial|Check return and deletion for unread attachments.
timer|Auction duration choices|Handlers/AuctionHouseHandler.cpp case 1*MIN_AUCTION_TIME|auction duration_multiplier|auction_house|implemented|Both accept 2, 8 and 24 hours before rate scaling.
timer|Breath timer|Objects/Player.cpp ::GetMirrorTimerMaxDuration(|breath advance_mirror_timer|environmental_timers|partial|Check the timer with a breathing Aura.
world_rule|Path construction|Maps/PathFinder.cpp ::calculate(|nav route_path||partial|Compare routes around dynamic obstacles and an unreachable destination.
world_rule|Static line of sight|vmap/VMapManager2.cpp ::isInLineOfSight(|vmap static_los_clear||partial|Compare a blocked ray with and without model filtering.
world_rule|Weather transitions|Weather.cpp ::ReGenerate(|weather regenerate|zone_weather|partial|Compare transitions at a season boundary.
world_rule|Pool selection|Maps/Pool/PoolManager.cpp ::RollOne(|pool roll_one|creature_world_behavior|partial|Compare nested rolls when the selected member is active.
world_rule|Linked aggression|Group/CreatureLinkingMgr.cpp ::DoCreatureLinkingEvent(|creatures/linking linked_aggro|creature_world_behavior|partial|Check master and follower in separate combat states.
world_rule|Formation offsets|CreatureGroups.cpp ::ComputeRelativePosition(|creatures/tick/lifecycle place_in_formation|creature_world_behavior|partial|Compare follower height on a slope.
world_rule|Threat switch thresholds|Threat/ThreatManager.cpp currentRef->getThreat() <= 1.1f|threat select_victim||implemented|Tests require more than 110 percent in reach and more than 130 percent outside.
world_rule|Evade distance|Objects/Creature.cpp ::IsOutOfThreatArea(|combat/leash should_evade|creature_world_behavior|partial|Compare a long pursuit in a dungeon.
world_rule|Loot generation|LootMgr.cpp Loot::FillLoot(|loot/mod roll_loot_rows|world_loot|partial|Compare tiny probabilities and condition timing.
world_rule|Group loot|Group/Group.cpp Group::GroupLoot(|loot/rolls apply_group_loot_rules|loot_collection|partial|Check eligibility and roll timers after a disconnect.
world_rule|Party admission|Group/Group.cpp Group::AddMember(|group accept_invite_on|party_membership|partial|Check competing joins for the last slot.
world_rule|Raid conversion|Group/Group.cpp Group::ConvertToRaid(|group raid_convert_on|raid_management|partial|Check retained membership and subgroup slots.
world_rule|Weekly standings|HonorMgr.cpp ::DistributeRankPoints(|honor/standing settle|pvp_flags_and_honor|partial|Compare tie handling per faction.
world_rule|Rank decay|HonorMgr.cpp ::CalculateRpDecay(|honor/standing decayed|pvp_flags_and_honor|partial|Compare negative changes after an idle week.
world_rule|Battleground backfill|Battlegrounds/BattleGroundMgr.cpp ::FillPlayersToBg(|battleground/queue fill_running|battleground_entry|partial|Compare balance when a party cannot fit.
world_rule|Premade queue wait|Battlegrounds/BattleGroundMgr.cpp ::CheckPremadeMatch(|battleground/queue update|battleground_entry|missing|The Ledger records the optional wait as missing.
world_rule|Channel join|Chat/Channel.cpp Channel::Join(|channel join|channel_membership|partial|Compare silent GM joins and password failures.
world_rule|Auction deposit|AuctionHouse/AuctionHouseMgr.cpp ::GetAuctionDeposit(|auction listing_deposit|auction_house|partial|Compare the minimum charge and duration scaling.
world_rule|Auction bot listings|AuctionHouse/AuctionHouseBotMgr.cpp ::AddItem(|auction create_local_listing|auction_house|missing|Found seller listings but no periodic AHBot supplier in module/src.
world_rule|Guard post budget|GuardMgr.cpp ::SummonGuard(|creatures/assistance call_for_help|creature_world_behavior|missing|Nearby help does not supply the shared guard budget.
world_rule|Random item property|ItemEnchantmentMgr.cpp GetItemEnchantMod(|items/properties property_pick||partial|Compare the floating roll with the Module's 10,000 possible draws at an exact cumulative boundary.
world_rule|Instance wipe counts|InstanceStatistics.cpp ::IncrementWipeCounter(|encounter set_encounter_state||missing|No matching per-creature wipe counter found in encounter state.
world_rule|Automatic announcements|AutoBroadCastMgr.cpp ::Update(|chat emit_system_message|server_notices|missing|The Ledger records the missing periodic job.
world_rule|Ferry interpolation|Transports/Transport.cpp ::CalculateSegmentPos(|transport/timetable pose|transport_routes|partial|Check passenger position during braking and at stops.
world_rule|Movement speed checks|Anticheat/MovementAnticheat/MovementAnticheat.cpp ::CheckSpeedHack(|world movement_is_accepted||missing|This admission check validates position and time but does not compute a speed budget.
world_rule|Chat flood limit|Chat/MasterPlayerChat.cpp ::UpdateSpeakTime(|native/chat_flood admit|chat_messages|partial|Compare bursts and whispers at the mute boundary.
"""


def locate(path, needle):
    for n, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
        if needle in line:
            return f"{path.relative_to(VM if path.is_relative_to(VM) else ROOT)}:{n}"
    raise ValueError((path, needle))


def probes():
    for row in PROBES.strip().splitlines():
        family, name, ref, local, ledger, status, note = row.split("|")
        file, needle = ref.split(" ", 1)
        path, symbol = local.split()
        source = locate(GAME / file, needle)
        if name == "Auction duration choices":
            source += ", " + locate(GAME / "AuctionHouse/AuctionHouseMgr.h", "#define MIN_AUCTION_TIME")
        if name == "Melee attack table":
            source += ", " + locate(GAME / "Objects/UpdateFields_1_12_1.h", "PLAYER_FIELD_COMBAT_RATING_1")
        target = locate(MODULE / f"{path}.rs", f"fn {symbol}")
        yield family, name, source, target, status, ledger, 1, note


def commands():
    chat = GAME / "Chat/Chat.cpp"
    tables = defaultdict(list)
    current = None
    for n, line in enumerate(chat.read_text().splitlines(), 1):
        if match := re.search(r"static ChatCommand (\w+)\[\]", line):
            current = match[1]
        if line.strip() == "};":
            current = None
        if current and line.strip().startswith('{ "'):
            name, access, _, handler, tail = line.strip()[2:].split(",", 4)
            child = tail.split("}")[0].split(",")[-1].strip()
            tables[current].append((name.strip('" '), access.strip(), handler.strip(), child, n))

    def descend(table, prefix):
        for name, access, handler, child, line in tables[table]:
            path = (prefix + " " + name).strip()
            if handler != "nullptr":
                yield path, access, handler, line
            if child != "nullptr":
                if child not in tables:
                    raise ValueError(child)
                yield from descend(child, path)

    player = MODULE / "native/chat.rs"
    gm = MODULE / "gm.rs"
    variants = {"account": "Account", "account cleardata": "ClearAccountData",
                "save": "Save", "dismount": "Dismount", "commands": "Commands",
                "help": "Help", "server motd": "ServerMotd", "wr": "WhisperRestriction"}
    aliases = {"modify speed": "speed", "modify money": "money", "cheat god": "god",
               "character level": "level", "die": "kill", "tele": "tele"}
    mapped = set(variants) | {"whispers", "start", "unstuck", "server info", "gm ingame", "modify xprate"}
    routes = list(descend("commandTable", ""))
    assert len(routes) == len(re.findall(r'^\s*\{\s*".*&ChatHandler::', chat.read_text(), re.M))
    for path, access, handler, n in routes:
        local = locate(gm, "fn parse_gm_command") + ", " + locate(player, "fn player_command")
        status, note = "missing", "No route in either chat command parser."
        if path in variants:
            local = locate(player, "PlayerCommand::" + variants[path])
            status, note = "partial", "Player route exists. Compare permissions and reply."
        elif path == "whispers":
            local = locate(player, "fn is_staff_whispers")
            status, note = "partial", "Staff whisper toggle in Say."
        elif path in aliases:
            local = locate(gm, f'"{aliases[path]}" =>')
            status, note = "partial", f"Related .{aliases[path]} operation. Check target and authority."
        yield ("chat_command", "." + path, f"src/game/Chat/Chat.cpp:{n}", local, status,
               "chat_messages" if path in mapped else "", 1, f"{access} {handler.split('::')[-1]}. {note}")


INFRA = re.compile(
    r"^(?:Log(?!in)|LoginDatabase|WorldDatabase|CharacterDatabase|ConfVersion|BindIP|WorldServerPort|"
    r"PidFile|DataDir|Network\.(?!KickOnBadPacket)|Console\.|Ra\.|SOAP\.|MaxCoreStuckTime|"
    r"ProcessPriority|UseProcessors|Compression|WaitAtStartupError|ShowProgressBars|BeepAtStart|"
    r"Async|Database\.|PerformanceLog|Smartlog|UpdateUptimeInterval|RealmID|GmLog)"
)


def options(ledger_keys):
    conf = VM / "src/mangosd/mangosd.conf.dist.in"
    keys = {}
    for n, line in enumerate(conf.read_text().splitlines(), 1):
        if match := re.match(r"^([\w.]+)\s*=", line):
            keys[match[1]] = f"src/mangosd/mangosd.conf.dist.in:{n}"
    world = GAME / "World.cpp"
    for n, line in enumerate(world.read_text().splitlines(), 1):
        if match := re.match(r'\s*setConfig\w*\([^,]+,\s*"([\w.]+)"', line):
            keys.setdefault(match[1], f"src/game/World.cpp:{n}")
    literals = {}
    for path in sorted(MODULE.rglob("*.rs")):
        if "remote_bindings" in path.parts:
            continue
        for n, line in enumerate(path.read_text().splitlines(), 1):
            if line.strip().startswith("//"):
                continue
            for key in re.findall(r'"([\w.]+)"', line):
                if key in keys:
                    literals.setdefault(key, f"{path.relative_to(ROOT)}:{n}")
    aliases = {
        "mmap.enabled": ("config", "pub nav_enabled"),
        "vmap.enableLOS": ("config", "pub vmap_enabled"),
        "vmap.enableHeight": ("config", "pub movement_height_checks_enabled"),
        "Rate.XP.Kill": ("xp", "xp_rate(ctx)"),
        "BattleGround.RandomizeQueues": ("battleground/queue", "fn operator_set_battleground_queue_randomization"),
        "Battleground.InvitationType": ("battleground/queue", "fn operator_set_battleground_balanced_invitations"),
    }
    default = locate(MODULE / "config.rs", "pub struct ServerConfig")
    for key, ref in keys.items():
        local = default
        status, note = "missing", "No matching key found in Module settings. A fixed default can still match."
        if key in literals:
            local = literals[key]
            status, note = "implemented", "Module reads this option name. Values and defaults need comparison."
        elif key in aliases:
            file, needle = aliases[key]
            local = locate(MODULE / f"{file}.rs", needle)
            status, note = "partial", "Related setting with different name or scope."
        elif INFRA.match(key):
            status, note = "excluded", "Deployment or diagnostics outside the gameplay comparison."
        yield "world_option", key, ref, local, status, ledger_keys.get(key, ""), 1, note


if __name__ == "__main__":

    ledger_keys = {
        "BattleGround.RandomizeQueues": "battleground_entry",
        "Battleground.InvitationType": "battleground_entry",
        "BattleGround.PremadeGroupWaitForMatch": "battleground_entry",
        "Rate.XP.Personal.Min": "chat_messages",
        "Rate.XP.Personal.Max": "chat_messages",
        "Motd": "chat_messages",
        **{f"MailSpam.{key}": "mail_delivery" for key in ("ExpireSecs", "Item", "Level", "MaxMails", "Money")},
    }
    for path in sorted((ROOT / "conformance/features").rglob("*.toml")):
        entry = tomllib.loads(path.read_text())
        for text in [entry["scope"], *(g["description"] for g in entry.get("known_gaps", []))]:
            for token in re.findall(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z0-9_]+)*", text):
                ledger_keys.setdefault(token, entry["id"])
    emit("rules", [*commands(), *probes(), *options(ledger_keys)])
