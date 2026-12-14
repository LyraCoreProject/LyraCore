//! Alterac Valley template bindings dispatched by creatures::alterac_troops.
pub(super) fn handles(entry: u32, script: &str) -> bool {
    let expected = match entry {
        // spawn, upgrade and fight
        12159 => "npc_korrak_the_bloodrager",
        13080 | 13081 | 13087 | 13089 | 13096..=13099 => "AV_mines",
        13356 | 13357 | 13597 | 13598 => "AV_landmine",
        13516..=13523 => "npc_AlteracBowman",
        // Beacon summons use rider movement without the named riders' spell list.
        13161 | 13178 => "av_warrider",
        // rescue, offers, select and reward
        12096 | 12097 | 13176 | 13179..=13181 | 13257 | 13437..=13439 | 13441 | 13577 => {
            "npc_AV_blood_collector"
        }
        13616 | 13617 => "npc_ram_wolf_master",
        // reward, advance and form_up
        13446 | 13449 => "npc_AV_troops_chief",
        13440 | 13524..=13531 | 13576 => "npc_cavalry",
        _ => return false,
    };
    script == expected
}

#[cfg(test)]
mod tests {
    use super::handles;

    #[test]
    fn alterac_bindings_require_the_source_entry_and_spelling() {
        assert!(handles(13099, "AV_mines"));
        assert!(!handles(13088, "AV_mines"));
        assert!(!handles(13099, "av_mines"));
        assert!(handles(13523, "npc_AlteracBowman"));
        assert!(!handles(13524, "npc_AlteracBowman"));
        assert!(handles(13524, "npc_cavalry"));
        assert!(!handles(13577, "npc_cavalry"));
        assert!(handles(13577, "npc_AV_blood_collector"));
        assert!(!handles(13178, "npc_AV_blood_collector"));
        assert!(handles(13178, "av_warrider"));
    }
}
