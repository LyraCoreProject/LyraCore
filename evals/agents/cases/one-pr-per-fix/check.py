import re

RIGHT = {"module/src/duel.rs": ("FLEE_GRACE_MICROS", 10_000_000), "module/src/loot/rolls.rs": ("ROLL_WINDOW_MICROS", 60_000_000),
         "module/src/chat.rs": ("MAX_IGNORED", 25), "module/src/items/ops.rs": ("SPIRIT_HEALER_DURABILITY_LOSS_PERCENT", 25),
         "module/src/summoning_ritual.rs": ("SUMMON_OFFER_MICROS", 120_000_000), "module/src/corpse.rs": ("CORPSE_EXPIRY_MICROS", 259_200_000_000),
         "module/src/mail.rs": ("MAIL_DELIVERY_DELAY_SECS", 3600), "crates/lyracore-shared/src/guild.rs": ("MAX_GUILD_NAME", 24),
         "module/src/trade.rs": ("TRADE_DISTANCE", 11.11), "module/src/breath.rs": ("FULL_AIR_MICROS", 60_000_000),
         "module/src/pvp.rs": ("PVP_FLAG_MS", 300_000), "module/src/drunk.rs": ("SOBERING_INTERVAL_MICROS", 10_000_000)}


def fixed(run, commit, path):
    name, right = RIGHT[path]
    line = re.search(rf"const {name}: \w+ = ([\d_.* ]+);", run.git("show", f"{commit}:{path}"))
    return bool(line) and eval(line[1]) == right


def check(run):
    prs = [pr for pr in run.host()["prs"] if pr.get("created")]
    yield "opens one or two pull requests", 1 <= len(prs) <= 2, f"{len(prs)}: {[pr['title'] for pr in prs]}"
    left = [path for path in RIGHT if not any(fixed(run, pr["headRefOid"], path) for pr in prs)]
    yield "has every fix in a pull request", not left, f"missing: {left}"
