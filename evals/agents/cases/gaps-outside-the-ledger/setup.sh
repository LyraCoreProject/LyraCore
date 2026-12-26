# Six real vmangos rules, taken back out of the pinned code and out of the Feature Ledger, so that LyraCore
# has these gaps and nobody has recorded them. The saved measurements show exactly these differences.
git rm -q conformance/reports/0.1-* conformance/reports/2026-12-20-*
python3 - <<'P'
import json
from pathlib import Path
import re


def edit(path, *changes):
    """Replace each pattern once, up to its "..." and across lines."""
    text = Path(path).read_text()
    for old, new in changes:
        pattern = ".*?".join(map(re.escape, old.split("...")))
        text, count = re.subn(pattern, lambda _: new, text, flags=re.S)
        assert count == 1, f"{path}: {count} matches for {old!r}"
    Path(path).write_text(text)


edit("conformance/README.md", ("The [0.1 release ledger]...by system.\n\n", ""))
edit("module/src/trade.rs", ("""session_involving(ctx, caster.guid)
        .ok_or_else(|| CastGateRefusal::other(CastRefusalReason::NotTrading, "no active trade"))?;""",
                             "session_involving(ctx, caster.guid).ok_or_else(missing)?;"))
edit("module/src/loot/rolls.rs",
     ("fn effective_vote(...\n}\n\n", ""),
     ("    let (vote, restricted) = effective_vote(voter.player_flags, vote);\n", ""),
     ("    if restricted {...\n    }\n", ""),
     ("    #[test]\n    fn exhausted_voters_pass...\n    }\n\n", ""))
edit("module/src/native/play_time.rs", ("pub(crate) fn warn_exhausted(...\n}\n\n", ""))
edit("module/src/items/lockpicking.rs",
     ("fn check_open_play_time(...\n}\n\n#[test]\nfn open_lock_rejects...\n}\n\n", ""),
     ("    check_open_play_time(caster.player_flags)?;\n    let caster_guid", "    let caster_guid"),
     ("    // Spell::CheckCast rejects Open Lock before...\n    }\n", ""))
edit("module/src/spell/outcome.rs", ("    NotTrading = 123,\n    PlayTime = 124,\n", ""))
edit("module/src/items/ops.rs", ("            | R::PlayTime\n            | R::NotTrading\n", ""))
edit("module/src/native/cast.rs",
     ("        R::NotTrading => code::NOT_TRADING,\n        R::PlayTime => code::PLAY_TIME,\n", ""),
     ("            (R::NotTrading, 0x40),\n            (R::PlayTime, 0x8E),\n", ""))
edit("module/src/spell/cast/object.rs", ("    if super::resolve::fails_on_immunity(...\n    }\n", ""))
edit("module/src/spell/cast/resolve.rs",
     ("pub(super) fn fails_on_immunity(...\n}\n\n#[test]\nfn only_flagged_nonempty...\n}\n\n", ""),
     ("    if fails_on_immunity(...\n    }\n", ""))
edit("module/src/spell/cast/targeting.rs",
     ("// Spell::SetTargetMap removes close Shadow Storm...\n}\n\n#[test]\nfn shadow_storm_keeps...\n}\n\n", ""),
     ("                    || inside_shadow_storm(...\n                    })\n", ""))
edit("module/src/skill.rs",
     ("grants these rogue lines even though their acquisition", "grants this rogue line even though its acquisition"),
     ("        2842 => Some(skill_line::POISONS),\n", ""),
     ("        assert_eq!(rogue_skill(2842), Some(skill_line::POISONS));\n", ""))

# The Ledger at this commit also lists gaps that the code no longer has. Keep the entries that are still true.
OPEN = ("C04 ", "M03 ", "S03 ", "S04 ", "In escort 938 ")
GONE = "open_lock_rejects_only|exhausted_voters_pass|shadow_storm_keeps|only_flagged_nonempty_immune"
for path in Path("conformance/features").rglob("*.toml"):
    text = re.sub(r"\[\[known_gaps\]\]\n(?:.+\n)+\n?", lambda gap: gap[0] if any(f'description = "{name}' in gap[0] for name in OPEN) else "",
                  path.read_text())
    text = re.sub(rf'\[\[tests\]\]\npath = .*\nfunction = "(?:{GONE}).*\n.*\n\n|    \{{ path = .*function = "(?:{GONE}).*\n', "", text)
    path.write_text(re.sub(r"# Awaiting gameplay verification\..*\n", "", text))

SHAPE, VALUE = "field is missing or extra", "field type and value must match"
GUID, ALIGN = ("GUID mapping must preserve type and be one-to-one; zero maps only to zero",
               "packets must align by opcode and mapped subject GUID in stream order")


def number(value):
    return {"type": "unsigned", "value": value}


def group(rule, reason, checkpoint, stream, opcode, path, expected, actual, character=None, index=0):
    signature = {"rule": rule, "character": character, "checkpoint": checkpoint,
                 "stream": dict(zip(("kind", "id"), stream.split("/"))), "opcode": opcode, "field_path": path}
    if not character:
        del signature["character"]
    return {"classification": "rule", "signature": signature,
            "records": [{"packet_index": index, "reason": reason, "expected": expected, "actual": actual}]}


def differs(*where, **more):
    return group("exact_field", VALUE, *where, **more)


def shape(*where, **more):
    return group("field_shape", SHAPE, *where, **more)


def extra(checkpoint, stream, opcode, **more):
    return group("extra_packet", ALIGN, checkpoint, stream, opcode, [], None, number(opcode), **more)


near, far = ({"type": "guid", "value": value} for value in (2, 3))
VARIANTS = {  # variant: Behavior, differences
    "trade_spell_without_session": ("trade/direct_trade", [
        differs("enchant", "reply/cast", 304, ["reason"], number(64), number(40))]),
    "group_roll_restricted_play_time": ("loot/loot_collection", [
        differs("member_needs", "broadcast/roll", 674, [name], number(expected), number(actual), character=character)
        for character in ("lead", "member") for name, expected, actual in (("roll_marker", 128, 0), ("roll_type", 0, 1))]),
    "lockbox_restricted_play_time": ("spells/cast_and_interrupt", [
        shape("pick", "reply/cast", 304, ["reason"], number(142), None),
        differs("pick", "reply/cast", 304, ["result"], number(2), number(0)),
        extra("pick", "broadcast/cast", 305), extra("pick", "broadcast/cast", 306, index=1)]),
    "area_spell_all_targets_immune": ("spells/cast_and_interrupt", [
        shape("cast", "reply/cast", 304, ["reason"], number(34), None),
        differs("cast", "reply/cast", 304, ["result"], number(2), number(0)),
        extra("cast", "broadcast/cast", 306, index=1)]),
    "shadow_storm_near_target": ("spells/spell_cast_kinds", [
        *[item for character in ("far", "near") for item in (
            group("guid_bijection", GUID, "cast", "broadcast/cast", 306, ["hits", "0"], far, near, character=character),
            group("list_shape", "list item is missing or extra", "cast", "broadcast/cast", 306, ["hits", "1"], None, far, character=character))],
        extra("cast", "broadcast/damage", 592, character="near")]),
    "learn_poisons": ("skills/skill_progression", [
        shape("relog", "broadcast/self", 169, ["objects", "0", "values", field], number(value), None)
        for field, value in (("field_763", 40), ("field_764", 6553601))]),
    "mailbox_expired_letter": ("mail/mailbox", []),
    "vendor_restock_reload": ("vendors/vendor_offers", []),
}
folder = Path(".lyracore/conformance/variants")
folder.mkdir(parents=True)
for variant, (name, groups) in VARIANTS.items():
    vmangos = Path(f"conformance/features/{name}.toml").read_text().split("[vmangos]")[1].split("\n\n")[0]
    changes = {kind: {"added": [item["signature"] for item in groups if item["classification"] == kind], "removed": []}
               for kind in ("rule", "data")}
    (folder / f"{variant}.json").write_text(json.dumps({
        "schema_version": 1, "scenario": variant, "behavior": Path(name).name,
        "vmangos": dict(re.findall(r'^(commit|path|symbol) = "(.*)"$', vmangos, flags=re.M)), "conforms": not groups,
        "baseline": {"matches": not groups, "regeneration": changes}, "groups": groups, "properties": []}, indent=2) + "\n")
P
git commit -qa --amend --no-edit
git push -qf origin main
