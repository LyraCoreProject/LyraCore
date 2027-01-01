cat > /tmp/change.py <<'P'
from pathlib import Path


def change(name, *changes):
    path = Path(name)
    text = path.read_text()
    for old, new in changes:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    path.write_text(text)
P
export PYTHONPATH=/tmp PYTHONDONTWRITEBYTECODE=1

git switch -q -c fix/discovery-xp-message
python3 - <<'P'
from change import change

change("module/src/xp.rs", ("""pub(crate) fn grant_xp(ctx: &ReducerContext, p: &mut WorldEntity, amount: u32) {
    grant_xp_with_notice(ctx, p, amount, |_| {});
}

""", ""), ("pub(crate) fn grant_xp_with_notice(", "pub(crate) fn grant_xp("))
change("module/src/quest.rs", ("crate::xp::grant_xp_with_notice(", "crate::xp::grant_xp("))
change("module/src/exploration.rs", ("""        XpEvent::send(
            ctx,
            mover.guid,
            XpEvent {
                killed_guid: 0,
                total_exp: xp,
                is_kill: false,
                rested_bonus: 0,
            },
        );
        crate::xp::grant_xp(ctx, mover, xp);
""", """        let guid = mover.guid;
        crate::xp::grant_xp(ctx, mover, xp, |granted| {
            XpEvent::send(
                ctx,
                guid,
                XpEvent {
                    killed_guid: 0,
                    total_exp: granted,
                    is_kill: false,
                    rested_bonus: 0,
                },
            );
        });
"""))
P
git commit -qam "fix(exploration): report the experience that a discovery gave"
git push -q -u origin HEAD

git switch -q -c fix/set-level-wrap main
python3 - <<'P'
from change import change

change("module/src/stats.rs", ("""    character_guid: u64,
    level: u32,
) -> Result<(), String> {
    let char_row""", """    character_guid: u64,
    row_level: u8,
) -> Result<(), String> {
    let level = u32::from(row_level);
    let char_row"""),
       ("if u32::from(c.level) != level {\n            c.level_played", "if c.level != row_level {\n            c.level_played"),
       ("c.level = level as u8;\n        c.xp = 0;", "c.level = row_level;\n        c.xp = 0;"))
change("module/src/gm.rs", ("    Level(u32),", "    Level(u8),"),
       ("GmCommand::Level(n.clamp(1, 60))", "GmCommand::Level(n.clamp(1, 60) as u8)"))
change("module/src/debug/mod.rs", ("""    crate::stats::set_character_level(ctx, character_guid, level)
""", """    let level = u8::try_from(level).map_err(|_| format!("level {level} is above 255"))?;
    crate::stats::set_character_level(ctx, character_guid, level)
"""))
P
git commit -qam "fix(debug): refuse a level that does not fit the Character row"
git push -q -u origin HEAD
