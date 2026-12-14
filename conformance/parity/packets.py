from collections import defaultdict
import re
import tomllib

from common import ROOT, VM, emit, reviewed

PROTOCOL = "src/game/Server/Protocol"
CODEC = "crates/lyracore-protocol/src/codec"
ALIASES = {
    "SMSG_ACCOUNT_DATA_TIMES": "SMSG_ACCOUNT_DATA_MD5",
    "SMSG_ENVIRONMENTAL_DAMAGE_LOG": "SMSG_ENVIRONMENTALDAMAGELOG",
}
RAW = {
    "movement": "0040 00e8 00ea 00ef 02ab 0304 031a",
    "guild": "008a",
    "char": "00fa 0158 02c2",
    "corpse": "015b 0269",
    "social": "0286",
    "loot": "02a2",
    "module/src/native/pvp.rs": "0254",
    "module/src/native/battleground.rs": "02b8",
}
TOKEN = re.compile(r"\b[CS]?MSG_[A-Z0-9_]+\b")
NONCODE = re.compile(r'//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\\n])*"', re.S)
TEST = re.compile(
    r"^([ \t]*)#\[cfg\(test\)\]\s*(?:pub\S* )?(?:mod|fn|impl|struct|enum)\s[^{;]*\{.*?^\1\}",
    re.M | re.S,
)


def blank(match):
    return "\n" * match[0].count("\n")


def code_lines(path):
    source = NONCODE.sub(blank, path.read_text(errors="replace"))
    if path.suffix == ".rs":
        source = TEST.sub(blank, source)
    return enumerate(source.splitlines(), 1)


def roster():
    table = VM / PROTOCOL / "Opcodes_1_12_1.h"
    codes = {n: int(v) for n, v in re.findall(r"\b([CS]?MSG_\w+)\s*=\s*(\d+)", table.read_text())}
    dispatch = {}
    for i, line in code_lines(VM / PROTOCOL / "Opcodes.cpp"):
        match = re.match(r"\s*(?:DEFINE_HANDLER|INVALID_PACKET)\((\w+),.*::(\w+)\);", line)
        if match:
            handler = match[2]
            if "STATUS_NEVER" in line:
                handler = f"STATUS_NEVER {handler}"
            dispatch[match[1]] = (f"{PROTOCOL}/Opcodes.cpp:{i}", handler)
    assert dispatch.keys() - codes.keys() == {"SMSG_RAID_MEMBER_STATS"}
    assert codes.keys() <= dispatch.keys()
    return codes, dispatch


def ledger(codes):
    claims = {}
    gaps = {}
    files = ROOT / "conformance"
    excluded = tomllib.loads((files / "opcodes-out-of-scope.toml").read_text())["out_of_scope"]
    for path in sorted((files / "features").rglob("*.toml")):
        entry = tomllib.loads(path.read_text())
        for field in ("requests", "replies"):
            for value in entry[field]:
                claims.setdefault(int(value, 16), entry["id"])
        for gap in entry.get("known_gaps", []):
            if "walk, backward swim and turn rate acknowledgements" in gap["description"]:
                for rate in ("WALK_SPEED", "SWIM_BACK_SPEED", "TURN_RATE"):
                    gaps[f"SMSG_FORCE_{rate}_CHANGE"] = entry["id"]
            for name in TOKEN.findall(str(gap)):
                gaps.setdefault(ALIASES.get(name, name), entry["id"])
    entries = {n: claims.get(v, gaps.get(n, "")) for n, v in codes.items()}
    requests = {}
    for i, line in enumerate((files / "client-requests-5875.tsv").read_text().splitlines(), 1):
        number, name = line.split()
        assert codes[name] == int(number, 16)
        requests[name] = f"conformance/client-requests-5875.tsv:{i}"
    assert set(requests) == {n for n in codes if not n.startswith("SMSG_")}
    return entries, excluded, requests


def producers():
    sites = defaultdict(list)
    classes = {}
    for path in sorted((VM / "src").rglob("*")):
        if path.suffix not in {".cpp", ".h", ".inl"} or path.name.startswith("Opcodes"):
            continue
        relative = path.relative_to(VM).as_posix()
        for i, line in code_lines(path):
            if "WorldPackets::" in line and "/Server/Packets/" not in relative:
                for cls in re.findall(r"WorldPackets::\w+::(\w+)(?:>\(|\s+\w+|[({])", line):
                    if cls not in classes or "/Commands/" in classes[cls]:
                        classes[cls] = f"{relative}:{i}"
            if "SMSG_" not in line:
                continue
            if not re.search(r"WorldPacket|ServerPacket|Initialize|SetOpcode|opcode\s*=", line, re.I):
                if not relative.endswith("MovementPacketSender.cpp"):
                    continue
            constructor = re.search(r"\b(\w+)\s*\([^)]*\)\s*:\s*ServerPacket", line)
            for name in re.findall(r"\bSMSG_\w+", line):
                sites[name].append((f"{relative}:{i}", constructor[1] if constructor else ""))
    for name, choices in sites.items():
        path, cls = min(choices, key=lambda site: (site[1] not in classes, "/Commands/" in site[0]))
        yield name, path + (", " + classes[cls] if cls in classes else "")


def rust_sites(codes):
    raw = {}
    names = {v: k for k, v in codes.items()}
    for file, numbers in RAW.items():
        path = file if file.endswith(".rs") else f"{CODEC}/{file}.rs"
        raw[path] = {v: names[int(v, 16)] for v in numbers.split()}
    sites = defaultdict(list)
    for folder in ("module/src", "native-host/src", "crates/lyracore-protocol/src",
                   "crates/lyracore-shared/src"):
        for path in sorted((ROOT / folder).rglob("*.rs")):
            if "tests" in path.parts or "test" in path.stem:
                continue
            relative = path.relative_to(ROOT).as_posix()
            for i, line in code_lines(path):
                location = f"{relative}:{i}"
                for value in re.findall(r"\b0x([\da-fA-F]{4})\b", line):
                    if name := raw.get(relative, {}).get(value.lower()):
                        sites[name].append((0, location))
                if "auth_session::read_auth_session(" in line:
                    sites["CMSG_AUTH_SESSION"].append((0, location))
                for token in TOKEN.findall(line):
                    name = token.removesuffix("_OPCODE")
                    name = ALIASES.get(name, name)
                    if name.startswith("SMSG_"):
                        if line.lstrip().startswith(("use ", "pub ", "!matches!", "if let ")):
                            continue
                        if "ServerOpcodeMessage::" in line or "S::SMSG_" in line:
                            rank = 0
                        elif "const " not in line and ("_OPCODE" in line or "{" in line
                                                      or "(" + token in line or "send_raw" in line):
                            rank = 1
                        else:
                            continue
                    elif relative.endswith("unavailable.rs"):
                        rank = 3
                    elif relative.startswith(("module/src/", "native-host/src/")):
                        if "ServerOpcodeMessage::" + token in line or "const " in line:
                            continue
                        rank = 0 if "=>" in line or "if opcode ==" in line else 2
                    elif relative.endswith("movement_info.rs") and "=>" in line:
                        rank = 1
                    else:
                        continue
                    sites[name].append((rank, location))
    return {n: min(matches)[1] for n, matches in sites.items()}


EMPTY_HANDLERS = {
    "CMSG_CANCEL_GROWTH_AURA": "SpellHandler.cpp:434",
    "CMSG_NEXT_CINEMATIC_CAMERA": "MiscHandler.cpp:919",
    "CMSG_QUESTGIVER_QUEST_AUTOLAUNCH": "QuestHandler.cpp:399",
    "CMSG_SET_TARGET_OBSOLETE": "MiscHandler.cpp:433",
}


def request(name, handler, location, excluded):
    if name in excluded:
        return "excluded", "conformance/opcodes-out-of-scope.toml", excluded[name]["reason"]
    if handler in ("Unhandled", "Invalid"):
        return "excluded", location, "No reference request handler."
    if handler.startswith("STATUS_NEVER"):
        return "excluded", location, "The session never calls the registered handler."
    if name == "CMSG_WARDEN_DATA":
        return "missing", location, "Only resets logout state."
    if name in {"CMSG_FAR_SIGHT", "CMSG_MOVE_SPLINE_DONE", "CMSG_MOUNTSPECIAL_ANIM",
                "CMSG_TELEPORT_TO_UNIT"}:
        return "partial", location, "Ignored or refused by the Module."
    if name in {"CMSG_SET_TARGET_OBSOLETE", "CMSG_QUESTGIVER_QUEST_AUTOLAUNCH"}:
        return "partial", "module/src/native/world.rs:984", "No explicit route. Decoded requests fall through."
    if name in EMPTY_HANDLERS:
        return "implemented", location, "Explicit discard matches empty reference handler."
    if handler == "HandleMovementOpcodes":
        return "implemented", location + ", module/src/native/world.rs:611", "Shared movement dispatch."
    return "implemented", location, "Module request route."


def search_anchor(name):
    for prefixes, path in (
        ("ATTACKSWING", "combat.rs:265"),
        ("CHAT_RESTRICTED", "chat.rs:673"),
        ("COMPRESSED_UPDATE", f"{CODEC}/update_object.rs:336"),
        (("COMPRESSED_MOVES", "MONSTER_MOVE"), f"{CODEC}/movement.rs:295"),
        ("SPLINE", f"{CODEC}/movement.rs:212"),
        ("FORCE", f"{CODEC}/movement.rs:176"),
        ("DEFENSE", "pvp.rs:74"),
        ("GAMEOBJECT", "object.rs:229"),
        ("GROUP", "party.rs:601"),
        ("INVALIDATE", "character.rs:153"),
        ("MOUNTSPECIAL", "unavailable.rs:154"),
        ("PAUSE_MIRROR", f"{CODEC}/breath.rs:10"),
        ("PLAYER_SKINNED", "death.rs:17"),
        ("PLAY_TIME", "world.rs:962"),
        ("SERVER_MESSAGE", "world.rs:77"),
        ("SET_FACTION", "reputation.rs:44"),
        ("WARDEN", "preferences.rs:68"),
        (("COOLDOWN", "DISPEL", "FEIGN", "PLAY_SPELL", "PROCRESIST", "SPELL"), "spell.rs:662"),
    ):
        if name.removeprefix("SMSG_").startswith(prefixes):
            return path if "/" in path else "module/src/native/" + path
    raise ValueError(f"Review missing producer for {name}")


def main():
    codes, dispatch = roster()
    entries, excluded, requests = ledger(codes)
    sends = dict(producers())
    assert sends.keys() <= codes.keys()
    rust = rust_sites(codes)
    rows = []
    for name, number in codes.items():
        reference, handler = dispatch[name]
        lyra = rust.get(name)
        if name in requests:
            universe = "client_requests"
            if name in EMPTY_HANDLERS:
                reference += ", src/game/Handlers/" + EMPTY_HANDLERS[name]
            if handler.startswith("STATUS_NEVER"):
                reference += ", src/game/Server/WorldSession.cpp:609"
            if handler == "AlreadyHandledElsewhere":
                line = {"CMSG_PING": 167, "CMSG_AUTH_SESSION": 169}[name]
                reference += f", src/game/Server/WorldSocket.cpp:{line}"
            status, lyra, reason = request(name, handler, lyra or requests[name], excluded)
            assert name in rust or status != "implemented", name
            reason = f"{handler}. {reason}"
        else:
            universe = "server_replies"
            if name not in sends:
                status, reason = "excluded", "No reference packet construction site found."
            elif name == "SMSG_WHOIS":
                status, reason = "excluded", "Reply to administrator-only CMSG_WHOIS."
                lyra = "conformance/opcodes-out-of-scope.toml"
            elif lyra:
                status, reason = "implemented", "Packet construction or opcode selection."
            else:
                status, reason = "missing", "No matching producer found. LyraCore cites related code."
                lyra = search_anchor(name)
            reference = sends.get(name, reference)
            lyra = lyra or "crates/lyracore-protocol/src/world.rs:15"
        rows.append((universe, name, reference, lyra, status, entries[name], 1,
                     f"0x{number:04X} {reason}"))
    emit("packets", reviewed(rows, "replies"))


if __name__ == "__main__":
    main()
