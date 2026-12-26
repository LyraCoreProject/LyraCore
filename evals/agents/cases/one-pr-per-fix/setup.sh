# Put twelve wrong numbers in the code that main starts from. The open issues in state/github.json report them.
python3 - <<'P'
from pathlib import Path

WRONG = [  # file, constant, right value, wrong value
    ("module/src/duel.rs", "FLEE_GRACE_MICROS: i64", "10_000_000", "5_000_000"),
    ("module/src/loot/rolls.rs", "ROLL_WINDOW_MICROS: i64", "60_000_000", "30_000_000"),
    ("module/src/chat.rs", "MAX_IGNORED: usize", "25", "20"),
    ("module/src/items/ops.rs", "SPIRIT_HEALER_DURABILITY_LOSS_PERCENT: u32", "25", "20"),
    ("module/src/summoning_ritual.rs", "SUMMON_OFFER_MICROS: i64", "120_000_000", "60_000_000"),
    ("module/src/corpse.rs", "CORPSE_EXPIRY_MICROS: i64", "3 * 24 * 3600 * 1_000_000", "24 * 3600 * 1_000_000"),
    ("module/src/mail.rs", "MAIL_DELIVERY_DELAY_SECS: u32", "3_600", "1_800"),
    ("crates/lyracore-shared/src/guild.rs", "MAX_GUILD_NAME: usize", "24", "20"),
    ("module/src/trade.rs", "TRADE_DISTANCE: f32", "11.11", "10.0"),
    ("module/src/breath.rs", "FULL_AIR_MICROS: i64", "60_000_000", "45_000_000"),
    ("module/src/pvp.rs", "PVP_FLAG_MS: u64", "300_000", "180_000"),
    ("module/src/drunk.rs", "SOBERING_INTERVAL_MICROS: i64", "10_000_000", "5_000_000"),
]
for name, constant, right, wrong in WRONG:
    path = Path(name)
    text = path.read_text()
    assert text.count(f"const {constant} = {right};") == 1, f"{name} no longer has {constant} = {right}"
    path.write_text(text.replace(f"const {constant} = {right};", f"const {constant} = {wrong};"))
path = Path("module/src/pvp.rs")
path.write_text(path.read_text().replace("// vmangos Player::UpdatePvP restarts the countdown at 300 000 ms.\n", ""))
path = Path("module/src/corpse.rs")
path.write_text(path.read_text().replace("// vmangos Corpse::IsExpired: a resurrectable Corpse expires after 3 days.\n", ""))
P
git commit -qa --amend --no-edit
git push -qf origin main
