#[cfg(test)]
pub(crate) mod character_owned_tripwire {
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::source_scan::{code_only, files_under};

    const NON_UNIT_GUID_FIELDS: &[&str] = &[
        "corpse_guid",
        "creature_guid",
        "flag_guid",
        "go_guid",
        "item_guid",
        "live_pet_guid",
        "npc_guid",
        "pet_guid",
    ];

    const NOT_CHARACTER_OWNED: &[(&[&str], &str)] = &[
        (
            &["game_auction_dynflags", "game_mail_dynflags"],
            "The listing or letter owns the Item signature. It still names the original crafter after that Character leaves or is deleted.",
        ),
        (
            &["game_deleted_item"],
            "The realm retains recovery records after the owner transfers or is deleted.",
        ),
        (
            &["game_battlefield_status_request"],
            "A one-shot request belongs to the connection and is discarded if its Character changed before the session update.",
        ),
        (
            &["game_regional_ai"],
            "The creature owns its timers. Grenka checks the initiating player before each attack and teardown discards the reference.",
        ),
        (
            &["game_aq_actor"],
            "A creature owns its portal and current cast or devour target. Targets are resolved against living units and the creature's teardown clears the row.",
        ),
        (
            &["game_solenor"],
            "Solenor owns the challenge until evade, expiry or despawn. The hunter identifies the first attacker.",
        ),
        (
            &["game_affray"],
            "Twiggy owns the arena. A missing challenger ends the event at its next stage.",
        ),
        (
            &["game_scepter_run"],
            "The Blackwing Lair run owns the champion selection until instance teardown. A departing or deleted champion cannot transfer the shard to another Character.",
        ),
        (
            &["game_native_camera"],
            "The connection owns its pending camera change. Detaching the player cancels it, and the viewed guid is only a target.",
        ),
        (
            &["game_script_object", "game_fishing_channel"],
            "WorldEntity::delete removes temporary objects owned by the departing unit. GameObject::delete ends the associated fishing channel.",
        ),
        (
            &["game_event_mailing"],
            "A Game Event mailing's next_guid and last_guid are a queue cursor and bound over Character guids, not a Character's rows; a deleted Character is no longer held, so the mailing skips it",
        ),
        (
            &["game_script_object_flags", "game_gameobject_copy", "game_gameobject_summoned_spawn", "game_active_door_or_button", "game_gameobject_uses"],
            "GameObject spawns, Instance copies, activation and use counts refer to object guids. Object deletion clears activation and uses.",
        ),
        (
            &["game_gameobject_requirement"],
            "A placement requires another GameObject or creature spawn. Both guids belong to world data.",
        ),
        (
            &["game_ghost_magnet"],
            "The field is keyed by GameObject GUID and expires with the magnet aura.",
        ),
        (
            &["game_plaguelands_banner"],
            "The banner guid identifies a GameObject whose art reflects control of the tower.",
        ),
        (
            &["game_tervosh_arrival"],
            "The map and Instance own the pending visit. The summoner identifies who triggered it.",
        ),
        (
            &["game_stitches_watchman"],
            "Stitches owns each summoned watchman. Dismissal checks the creature life sequence before despawning a survivor.",
        ),
        (
            &["game_sandstalker_attack"],
            "The scheduled attack belongs to a Sandstalker and checks its creature life sequence before attacking.",
        ),
        (
            &["game_sapphiron_blizzard"],
            "The guid identifies a summoned blizzard. Instance cleanup removes its steering timer.",
        ),
        (
            &["game_sylvanas", "game_jeklik_timer", "game_anastari", "game_foulweald_retry", "game_krug", "game_silithus_scene", "game_romankhan_hits", "game_saurfang_march"],
            "Per-encounter timers keyed by the boss creature's guid. The encounter tick reads the creature first and drops the row when it is gone.",
        ),
        (
            &["game_scourge_action"],
            "The scheduled action checks the creature's life sequence and rejects players.",
        ),
        (
            &["game_murloc_wave"],
            "The camp owns the wave timer. Each wave checks that the entrant is still alive beside the bonfire.",
        ),
        (
            &["game_stratholme_resident"],
            "The creature owns the timer. The tagger may leave before death, so credit and Follow resolve the player in the same Instance at expiry.",
        ),
        (
            &["game_stratholme_ultimatum"],
            "The Instance owns the timer. ysida_guid names the Ysida creature spawned for that run.",
        ),
        (
            &["game_item_text"],
            "The letter copies own the text. creator_guid is the original sender's signature and survives sender deletion. drop_letter_text releases counted copies.",
        ),
        (
            &["game_deleted_mail_item"],
            "Recovery records retain the original recipient guid after an unknown attachment is removed, including across Character deletion and Transfer",
        ),
        (
            &["game_mail_transaction", "game_auction_sale", "game_trade_transaction"],
            "Transaction logs retain participant guids across Character deletion and Transfer",
        ),
        (
            &["game_instance"],
            "A run's holder_guid outlives its holder: the Transfer cascade runs the delete sweeps when the holder leaves the Instance Shard, and a deleted holder's run routes nobody and is reaped when empty",
        ),
        (
            &["game_gm_survey"],
            "Operator record of a post-support survey outlives the Character, as vmangos gm_surveys does",
        ),
        (
            &["game_migration_gift_creator"],
            "A source creator reserves a destination GUID before the Character exists, independent of the gift holder",
        ),
        (
            &["game_character_migration"],
            "Operator record of a Character Migration outlives the Character, so a rerun does not migrate a deleted Character again",
        ),
        (
            &["game_auction_deletion"],
            "Realm-owned deletion guard rejects late Auction requests until the World reports the deletion outcome, independent of the client connection",
        ),
        (
            &["game_auction_transaction"],
            "World-owned auction settlement blocks Character Transfer and deletion until the outcome and any refund are applied",
        ),
        (
            &["game_realm_auction_request", "game_world_auction_answer"],
            "Shard-owned IDC outboxes retained until delivery completes; result callbacks settle payments or schedule refused answer delivery",
        ),
        (&["game_guild_transaction", "game_guild_transaction_retry"], "World-owned guild settlement blocks Character Transfer and deletion until the IDC result and any refund are applied"),
        (&["game_guild_character", "game_guild_membership_projection"], "Realm-owned guild presence and membership revisions retained across Character Transfer; directory deletion removes presence and projects membership removal"),
        (
            &["game_character_profile"],
            "Realm-owned directory projections retain deletion tombstones across Character deletion and Transfer",
        ),
        (
            &["game_character_name"],
            "Realm-owned name reservations survive Character Transfer and pending selection expiry; confirmed deletion releases the name",
        ),
        (&["game_party_character", "game_party_membership"], "Realm-owned party facts and projection revisions retained across Character Transfer; deletion publishes offline facts and a membership tombstone"),
        (
            &["game_unconfirmed_deletion"],
            "World-owned record of a deleted Character's tombstone kept until the Realm Shard accepts it, so a full profile report can carry the deletion again",
        ),
        (
            &["game_character_fact_report", "game_character_guild_fact_report"],
            "World-owned unsent Character facts held by value until the Realm Shard accepts them; a Transfer's departure facts must outlive the Character on the source, and stale facts of a deleted or moved Character are skipped by the Realm Shard's ownership check",
        ),
        (
            &["game_package_party_authority"],
            "Shard-owned Package social authority revisions retained after body removal and Character cleanup to fence stale requests; the Realm directory separately gates the current owner",
        ),
        (
            &["game_package_guild_invitation"],
            "Realm-owned guild invitation projections retain revisions on the World after clearing an invitation so delayed delivery cannot restore it",
        ),
        (
            &["game_package_relocation"],
            "Shard-owned relocation results survive source Character cleanup until the Package consumes them",
        ),
        (&["game_instance_entry_lease"], "destination-owned admission reservation expires after sixty seconds or is consumed by Transfer import"),
        (
            &["game_native_client_mover"],
            "The unit a native connection's client says it moves, keyed by connection and removed when the client takes its own Character back or the World Session ends",
        ),
        (
            &["game_native_recent_logout"],
            "Connection-owned routing for late preference writes. Selection requests and disconnect clear it, and each write rechecks Character ownership",
        ),
        (
            &["game_native_away"],
            "Realm Shard World Session routing keyed by Account, removed on return or connection close",
        ),
        (
            &["game_character_directory", "game_character_directory_version"],
            "Realm Shard routing and delete revisions, updated by World Shards over IDC",
        ),
        (
            &["game_native_handoff", "game_world_entry", "game_native_transfer", "game_native_transfer_moved", "game_native_transfer_release"],
            "pending World Session routing, settled by Handoff adoption or IDC results",
        ),
        (
            &["game_transfer_departure", "game_transfer_refusal"],
            "Transfer saga state keyed by Transfer id: a departure is deleted with its source fence, and a refusal records an answer that must outlive the Character",
        ),
        (
            &[
                "game_native_conformance_projection",
                "game_native_conformance_cache",
                "game_native_conformance_birth",
            ],
            "fixture-only evidence confined to a disposable tier 1 Shard",
        ),
        (
            &[
                "game_conformance_swing_random",
                "game_conformance_spell_random",
                "game_conformance_wear_random",
                "game_conformance_scripted_swing_draw",
                "game_conformance_held_spell_draw",
            ],
            "fixture-only random input state retained for the lifetime of its disposable Shard",
        ),
        (
            &["game_account_claim"],
            "Account Claim keyed by Account and retained across Character deletion",
        ),
        (
            &["game_auction", "game_auction_operation_receipt"],
            "Shard-owned Listings and receipts retained across Character Transfer; settlement and expiry consume the listed value",
        ),
        (
            &["game_bot_transfer_intent"],
            "durable source-side Transfer Intent consumed by its Transfer completion",
        ),
        (
            &["game_party_command_intent"],
            "command results retained through issuer Transfer until completion or event GC",
        ),
        (
            &[
                "game_chat_event_live",
                "game_combat_event_live",
                "game_emote_event_live",
                "game_spell_cast_event_live",
                "game_spell_impact_event_live",
            ],
            "native Relay events discarded after their creating transaction",
        ),
        (
            &[
                "game_auction_notice",
                "game_hunter_pet_protocol",
                "game_chat_channel_notice_event",
                "game_group_event",
                "game_guild_event",
                "game_mail_arrival",
                "game_realm_chat_event",
                "game_system_message_event",
                "game_teleport_event",
                "game_trade_event",
            ],
            "short-lived Relay event reaped by event GC",
        ),
        (
            &[
                "game_creature_ai_movement_intent",
                "game_creature_ai_relay_arrival",
                "game_creature_ai_relay_run",
                "game_creature_ai_summon_origin",
                "game_creature_targeted_emote",
                "game_creature_quest_tap",
                "game_creature_quest_tap_member",
                "game_creature_script_follow",
                "game_patrol_member",
                "game_maleki",
                "game_scarlet_trainee",
                "game_zulian_prowler",
            ],
            "creature-owned state cleared by `despawn_creature_entity`; `creature_teardown_architecture_test` checks each",
        ),
        (
            &[
                "game_combo_point",
                "game_dr_state",
                "game_extra_attack",
                "game_melee_attack",
                "game_spell_victim",
                "game_taunt_lock",
                "game_threat",
            ],
            "transient combat state cleared when its engagement ends",
        ),
        (
            &[
                "game_channel_delay",
                "game_creature_dead_callback_cast_admission",
                "game_dynamic_object",
                "game_generic_launch",
                "game_global_cooldown",
                "game_ground_area",
                "game_ground_area_visit",
                "game_pending_cast",
                "game_pending_spell_impact",
                "game_ranged_impact_schedule",
                "game_school_lockout",
                "game_self_resurrect_option",
                "game_spell_cd",
                "game_triggered_channel",
            ],
            "transient spell state removed, consumed, or made inert by its deadline",
        ),
        (
            &[
                "game_summon_offer",
                "game_summoning_ritual",
                "game_summoning_ritual_participant",
            ],
            "Summoning Ritual channels end when their Character leaves its map, Instance or the world; a Summon Offer also ends when answered or replaced, and an answer after its deadline deletes it",
        ),
        (
            &["game_hunter_trap"],
            "a placed Hunter Trap ends when it fires or expires, or once its owner leaves its map, Instance or the world",
        ),
        (
            &[
                "game_corpse_kill_group",
                "game_corpse_loot",
                "game_corpse_loot_eligible",
            ],
            "corpse-owned loot state removed when the corpse decays",
        ),
        (
            &["game_group"],
            "Group authority shared by all members",
        ),
        (
            &[
                "game_guild",
                "game_guild_member",
                "game_guild_invite",
                "game_guild_petition",
                "game_guild_petition_signature",
            ],
            "shared Guild state; single-Shard deletion cleans membership and petitions, while split topology preserves World projections and applies directory deletion on the Realm",
        ),
        (
            &["game_loot_roll_vote"],
            "Loot Roll-owned vote snapshot resolved or removed with the roll",
        ),
        (
            &[
                "game_chat_channel",
                "game_chat_channel_ban",
                "game_chat_channel_member",
            ],
            "Chat Channel state; membership ends at World Session end or with its Account Claim",
        ),
        (
            &["game_meeting_stone_seeker"],
            "Meeting Stone Queue; a solo Seeker ends at World Session end or with its Account Claim, a party Seeker with its party membership",
        ),
        (
            &["game_movement_violation"],
            "short-lived movement diagnostic reaped by event GC",
        ),
        (
            &["game_character"],
            "the root Character row deleted directly after its dependent state",
        ),
        (
            &["game_world_entity"],
            "live unit state removed directly when the unit leaves the world",
        ),
        (
            &[
                "game_creature_spawn",
                "game_gossip_spawn_greeting",
                "game_creature_population_member",
                "game_creature_spawn_link",
                "game_creature_aggro_link",
                "game_creature_formation",
                "game_creature_spline",
                "game_encounter_spawn",
            ],
            "creature-owned spawn or movement state keyed by the creature guid",
        ),
        (
            &["game_vendor_stock"],
            "vendor spawn stock survives ordinary respawn; spawn removal, items import or a new Native Host process clears it",
        ),
        (
            &["game_gameobject"],
            "World GameObject state keyed by the GameObject's own guid",
        ),
        (
            &["game_event_link"],
            "imported Game Event Link to a creature spawn or world GameObject, never a Character",
        ),
        (
            &["game_event_creature_data"],
            "imported Game Event creature data for a creature spawn's source guid, never a Character",
        ),
    ];

    pub(crate) fn scanned_files() -> Vec<PathBuf> {
        let root = crate::test_scan::repo_root();
        let mut files = rust_files(&root.join("module/src"));
        let packages_dir = root.join("packages");
        if packages_dir.is_dir() {
            for entry in fs::read_dir(&packages_dir).expect("readable packages/") {
                let pkg_src = entry.expect("readable dir entry").path().join("src");
                if pkg_src.is_dir() {
                    files.extend(rust_files(&pkg_src));
                }
            }
        }
        files
    }

    pub(crate) fn rust_files(dir: &Path) -> Vec<PathBuf> {
        files_under(dir, &[], &|path| {
            path.extension().is_some_and(|extension| extension == "rs")
        })
    }

    /// Production code in which every table attribute is written `#[table(`.
    pub(super) fn table_code(content: &str) -> String {
        code_only(content).replace("#[spacetimedb::table(", "#[table(")
    }

    pub(super) fn extract_tables(content: &str) -> Vec<(String, String, bool)> {
        let code = table_code(content);
        let mut out = Vec::new();
        let mut search_from = 0usize;
        while let Some(rel) = code[search_from..].find("#[table(") {
            let attr_start = search_from + rel;
            let attr_rest = &code[attr_start..];
            let attr_end = attr_rest.find(")]").expect("table attribute must close");
            let attributes = &attr_rest["#[table(".len()..attr_end];
            let mut depth = 0i32;
            let is_event = attributes.split(',').any(|argument| {
                let top_level = depth == 0;
                for byte in argument.bytes() {
                    match byte {
                        b'(' | b'[' => depth += 1,
                        b')' | b']' => depth -= 1,
                        _ => {}
                    }
                }
                top_level && argument.trim() == "event"
            });
            let accessor = attributes
                .find("accessor")
                .and_then(|i| attributes[i..].find('=').map(|eq| i + eq + 1))
                .map(|name_start| {
                    let name_rest = attributes[name_start..].trim_start();
                    let end = name_rest
                        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .unwrap_or(name_rest.len());
                    name_rest[..end].to_string()
                })
                .unwrap_or_else(|| {
                    panic!(
                        "malformed #[table(...)] (no accessor=NAME found) near byte {attr_start}"
                    )
                });
            let struct_kw = attr_rest.find("struct ").unwrap_or_else(|| {
                panic!("#[table(accessor = {accessor}, ...)] not followed by a struct")
            });
            let after_struct = &attr_rest[struct_kw..];
            let body_start = after_struct
                .find('{')
                .unwrap_or_else(|| panic!("struct for accessor {accessor} has no body"));
            let mut depth = 0i32;
            let mut body_end = None;
            for (i, c) in after_struct[body_start..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            body_end = Some(body_start + i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let body_end = body_end
                .unwrap_or_else(|| panic!("unterminated struct body for accessor {accessor}"));
            let fields = after_struct[body_start..=body_end].to_string();
            out.push((accessor, fields, is_event));
            search_from = attr_start + "#[table(".len();
        }
        out
    }

    fn character_owned_markers(content: &str) -> Vec<String> {
        let code = code_only(content);
        let needle = format!("{}{}(", "character_owned", "!");
        let mut markers = Vec::new();
        let mut search_from = 0usize;
        while let Some(offset) = code[search_from..].find(&needle) {
            let start = search_from + offset;
            let open = start + needle.len() - 1;
            let mut depth = 0i32;
            let mut end = None;
            for (offset, byte) in code.as_bytes()[open..].iter().enumerate() {
                match byte {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(open + offset + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let end = end.unwrap_or_else(|| panic!("unterminated character_owned marker"));
            let marker = &code[start..end];
            let kind = code[open + 1..].trim_start();
            if kind.starts_with("delete") {
                markers.push(marker.to_string());
            }
            search_from = end;
        }
        markers
    }

    fn marker_covers_accessor(marker: &str, accessor: &str) -> bool {
        fn contains_identifier(text: &str, identifier: &str) -> bool {
            text.match_indices(identifier).any(|(start, _)| {
                let before = text[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
                let after = text[start + identifier.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
                before && after
            })
        }

        contains_identifier(marker, &format!("sweep_delete_{accessor}"))
            || marker.contains(&format!(".{accessor}()"))
    }

    fn character_capable_guid_fields(fields: &str) -> Vec<&str> {
        let tokens = fields
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|token| !token.is_empty())
            .collect::<Vec<_>>();
        let mut guids = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            if !(token.ends_with("_guid") || *token == "guid")
                || NON_UNIT_GUID_FIELDS.contains(token)
            {
                continue;
            }
            let is_u64 = tokens.get(index + 1) == Some(&"u64")
                || (tokens.get(index + 1) == Some(&"Option")
                    && tokens.get(index + 2) == Some(&"u64"));
            if is_u64 && !guids.contains(token) {
                guids.push(*token);
            }
        }
        guids
    }

    fn unclassified_tables(content: &str) -> Vec<(String, Vec<String>)> {
        let markers = character_owned_markers(content);
        extract_tables(content)
            .into_iter()
            .filter_map(|(accessor, fields, _)| {
                let guids = character_capable_guid_fields(&fields);
                if guids.is_empty()
                    || NOT_CHARACTER_OWNED
                        .iter()
                        .any(|(excluded, _)| excluded.contains(&accessor.as_str()))
                    || markers
                        .iter()
                        .any(|marker| marker_covers_accessor(marker, &accessor))
                {
                    None
                } else {
                    Some((accessor, guids.into_iter().map(str::to_string).collect()))
                }
            })
            .collect()
    }

    #[test]
    fn every_character_capable_guid_table_is_classified() {
        let files = scanned_files();

        let mut missing = Vec::new();
        for file in &files {
            let content = fs::read_to_string(file)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
            for (accessor, guids) in unclassified_tables(&content) {
                missing.push(format!("{accessor} ({guids:?}, in {})", file.display()));
            }
        }

        assert!(
            missing.is_empty(),
            "table(s) with a Character-capable guid lack a `character_owned` sweep marker or a `NOT_CHARACTER_OWNED` entry: {missing:?}"
        );
    }

    #[test]
    fn an_unclassified_target_guid_table_fails_the_scanner() {
        let fixture = r#"
            #[table(accessor = game_unclassified_target, public)]
            pub struct UnclassifiedTarget {
                #[primary_key]
                pub id: u64,
                pub target_guid: u64,
            }
        "#;

        assert_eq!(
            unclassified_tables(fixture),
            vec![(
                "game_unclassified_target".to_string(),
                vec!["target_guid".to_string()]
            )]
        );
    }

    #[test]
    fn an_unclassified_bare_guid_table_fails_the_scanner() {
        let source = r#"
            #[spacetimedb::table(accessor = game_unclassified)]
            pub struct Unclassified {
                pub guid: u64,
            }
        "#;

        assert_eq!(
            unclassified_tables(source),
            vec![("game_unclassified".to_owned(), vec!["guid".to_owned()])]
        );
    }

    #[test]
    fn a_marker_for_another_table_does_not_classify_the_target_table() {
        let fixture = r#"
            #[table(accessor = game_owned)]
            pub struct Owned { pub character_guid: u64 }
            crate::character_owned!(delete, fn sweep_delete_game_owned(ctx, character_guid) {
                ctx.db.game_owned().character_guid().delete(character_guid);
            });

            #[table(accessor = game_unclassified_target)]
            pub struct UnclassifiedTarget { pub target_guid: u64 }
        "#;

        assert_eq!(
            unclassified_tables(fixture),
            vec![(
                "game_unclassified_target".to_string(),
                vec!["target_guid".to_string()]
            )]
        );
    }

    #[test]
    fn a_prefix_sharing_marker_does_not_classify_the_shorter_accessor() {
        let fixture = r#"
            #[table(accessor = game_owned)]
            pub struct Owned { pub target_guid: u64 }

            #[table(accessor = game_owned_extra)]
            pub struct OwnedExtra { pub character_guid: u64 }
            crate::character_owned!(delete, fn sweep_delete_game_owned_extra(ctx, character_guid) {
                ctx.db.game_owned_extra().character_guid().delete(character_guid);
            });
        "#;

        assert_eq!(
            unclassified_tables(fixture),
            vec![("game_owned".to_string(), vec!["target_guid".to_string()])]
        );
    }

    #[test]
    fn comments_and_literals_do_not_declare_tables() {
        let fixture = r##"
            // #[table(accessor = game_line_comment)]
            // struct LineComment { target_guid: u64 }
            /*
            #[table(accessor = game_block_comment)]
            struct BlockComment { target_guid: u64 }
            */
            const EXAMPLE: &str = "#[table(accessor = game_string)] struct StringTable { target_guid: u64 }";
            const RAW_EXAMPLE: &str = r#"#[table(accessor = game_raw_string)]
                struct RawStringTable { target_guid: u64 }"#;
        "##;

        assert!(unclassified_tables(fixture).is_empty());
    }

    #[test]
    fn test_only_declarations_do_not_enter_the_census() {
        let fixture = r#"
            #[cfg(test)]
            #[table(accessor = game_test_fixture)]
            pub struct TestFixture {
                #[primary_key]
                pub target_guid: u64,
            }
        "#;

        assert!(unclassified_tables(fixture).is_empty());
    }

    #[test]
    fn a_table_attribute_before_cfg_test_does_not_attach_to_the_next_struct() {
        let fixture = r#"
            #[table(accessor = game_test_fixture)]
            #[cfg(test)]
            pub struct TestFixture { pub target_guid: u64 }

            #[table(accessor = game_production)]
            pub struct Production { pub source_guid: u64 }
        "#;

        assert_eq!(
            unclassified_tables(fixture),
            vec![("game_production".to_owned(), vec!["source_guid".to_owned()])]
        );
    }

    #[test]
    fn lifetimes_do_not_hide_following_table_declarations() {
        let fixture = r#"
            fn borrow<'a>(value: &'a str) -> &'a str { value }
            #[table(accessor = game_after_lifetime)]
            pub struct AfterLifetime { pub target_guid: u64 }
        "#;

        assert_eq!(
            unclassified_tables(fixture),
            vec![(
                "game_after_lifetime".to_string(),
                vec!["target_guid".to_string()]
            )]
        );
    }

    #[test]
    fn exclusions_match_the_current_table_census_and_give_reasons() {
        let mut candidates = Vec::new();
        for file in scanned_files() {
            let content = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
            for (accessor, fields, _) in extract_tables(&content) {
                if !character_capable_guid_fields(&fields).is_empty() {
                    candidates.push(accessor);
                }
            }
        }

        let mut stale_or_unreasoned = NOT_CHARACTER_OWNED
            .iter()
            .flat_map(|(accessors, reason)| {
                accessors.iter().filter_map(|accessor| {
                    (reason.trim().is_empty()
                        || !candidates.iter().any(|candidate| candidate == accessor))
                    .then_some(*accessor)
                })
            })
            .collect::<Vec<_>>();
        stale_or_unreasoned.sort_unstable();

        assert!(
            stale_or_unreasoned.is_empty(),
            "stale or unreasoned `NOT_CHARACTER_OWNED` entries: {stale_or_unreasoned:?}"
        );
    }
}

#[cfg(test)]
fn tail(source: &str, offset: usize) -> String {
    source[offset..]
        .chars()
        .take(96)
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Whether the code after a table handle calls one of `methods` on the table, or one of `indexed`
/// through any of its indexes.
#[cfg(test)]
fn calls(tail: &str, methods: &[&str], indexed: &[&str]) -> bool {
    let Some(rest) = tail.strip_prefix('.') else {
        return false;
    };
    methods.iter().any(|method| rest.starts_with(method))
        || rest.split_once("().").is_some_and(|(index, call)| {
            index.chars().all(|c| c.is_alphanumeric() || c == '_')
                && indexed.iter().any(|method| call.starts_with(method))
        })
}

/// Whether the code after a table handle writes a row: any write of SpacetimeDB 2.14, on the table
/// or through an index, or the handle passed to another function.
#[cfg(test)]
fn writes_row(source: &str, offset: usize) -> bool {
    let tail = tail(source, offset);
    calls(
        &tail,
        &["insert(", "try_insert(", "delete(", "clear("],
        &[
            "update(",
            "insert_or_update(",
            "try_insert_or_update(",
            "delete(",
        ],
    ) || tail.starts_with([')', ','])
}

#[cfg(test)]
mod native_delivery_write_discipline {
    fn raw_writes(source: &str) -> Vec<(usize, &'static str)> {
        let source = source.replace("self.ctx", "ctx");
        let mut writes = crate::test_scan::raw_table_reads(
            &source,
            &[
                "game_aoi_grant",
                "game_aoi_viewer",
                "game_world_entity",
                "game_gameobject",
                "game_dynamic_object",
                "game_encounter_equip",
                "game_instance_removal",
                "game_addon_message",
                "game_corpse",
                "game_zone_weather",
                "game_breath_relay_event",
                "game_chat_event_live",
                "game_emote_event_live",
                "game_system_message_event",
                "game_realm_chat_event",
                "game_chat_channel_notice_event",
                "game_group_event",
                "game_guild_event",
                "game_trade_event",
                "game_guild_petition",
                "game_auction_notice",
                "game_hunter_pet_protocol",
                "game_mail_arrival",
                "game_guild_member",
                "game_resurrect_request",
                "game_self_resurrect_option",
                "game_melee_attack",
                "game_combat_event_live",
                "game_spell_cast_event_live",
                "game_spell_impact_event_live",
                "game_aura",
                "game_item_instance",
                "game_character_quest",
                "game_character_quest_event_credit",
                "game_player_skill",
                "game_player_spell",
                "game_player_reputation",
            ],
            super::writes_row,
        );
        writes.extend(crate::test_scan::raw_table_reads(
            &source,
            &["game_mail"],
            |source, offset| {
                super::calls(
                    &super::tail(source, offset),
                    &["insert(", "try_insert("],
                    &["insert_or_update(", "try_insert_or_update("],
                )
            },
        ));
        writes.extend(crate::test_scan::raw_table_reads(
            &source,
            &["game_creature_spline"],
            |source, offset| {
                super::calls(
                    &super::tail(source, offset),
                    &["insert(", "try_insert("],
                    &["update(", "insert_or_update(", "try_insert_or_update("],
                )
            },
        ));
        writes
    }

    #[test]
    fn the_scan_detects_entity_writes_and_ignores_comments_and_test_code() {
        let source = r#"
            fn f(ctx: &ReducerContext) {
                ctx.db.game_world_entity().insert(row);
                let entities = self.ctx.db.game_world_entity();
                entities.guid().update(row);
                entities.guid().delete(7);
                let attacks = ctx.db.game_melee_attack();
                attacks.attacker_guid().update(row);
                attacks.attacker_guid().delete(7);
                ctx.db.game_combat_event_live().insert(event);
                ctx.db.game_spell_cast_event_live().insert(event);
                ctx.db.game_spell_impact_event_live().insert(event);
                let auras = ctx.db.game_aura();
                auras.id().update(row);
                auras.id().delete(7);
                ctx.db.game_item_instance().guid().update(row);
                ctx.db.game_item_instance().guid().delete(7);
                ctx.db.game_character_quest().id().update(row);
                ctx.db.game_character_quest_event_credit().id().delete(7);
                ctx.db.game_player_skill().id().update(row);
                ctx.db.game_player_spell().insert(row);
                ctx.db.game_player_reputation().insert(row);
                ctx.db.game_corpse().guid().delete(7);
                ctx.db.game_zone_weather().zone_id().update(row);
                ctx.db.game_breath_relay_event().insert(row);
                ctx.db.game_chat_event_live().insert(row);
                ctx.db.game_emote_event_live().insert(row);
                ctx.db.game_system_message_event().insert(row);
                ctx.db.game_realm_chat_event().insert(row);
                ctx.db.game_chat_channel_notice_event().insert(row);
                ctx.db.game_group_event().insert(row);
                ctx.db.game_guild_event().insert(row);
                ctx.db.game_trade_event().insert(row);
                ctx.db.game_creature_spline().insert(row);
                ctx.db.game_creature_spline().guid().update(row);
                ctx.db.game_creature_spline().guid().delete(7);
                ctx.db.game_gameobject().insert(row);
                ctx.db.game_gameobject().guid().update(row);
                ctx.db.game_gameobject().guid().delete(7);
                ctx.db.game_dynamic_object().insert(row);
                ctx.db.game_dynamic_object().guid().delete(7);
                ctx.db.game_encounter_equip().insert(row);
                ctx.db.game_encounter_equip().creature_guid().update(row);
                ctx.db.game_encounter_equip().creature_guid().delete(7);
                ctx.db.game_addon_message().insert(row);
                ctx.db.game_instance_removal().insert(row);
                ctx.db.game_instance_removal().character_guid().delete(7);
                ctx.db.game_instance_removal().scheduled_id().delete(7);
                ctx.db.game_auction_notice().insert(row);
                ctx.db.game_hunter_pet_protocol().insert(row);
                ctx.db.game_hunter_pet_protocol().pet_id().update(row);
                ctx.db.game_mail_arrival().insert(row);
                ctx.db.game_guild_petition().insert(row);
                ctx.db.game_guild_member().character_guid().update(row);
                ctx.db.game_resurrect_request().target_guid().delete(7);
                ctx.db.game_self_resurrect_option().character_guid().update(row);
                ctx.db.game_aura().delete(row);
                ctx.db.game_aura().by_target().delete(7);
                clear_auras(ctx.db.game_aura());
                let mails = ctx.db.game_mail();
                mails.insert(row);
                mails.id().update(row);
                // entities.insert(row);
                row.update(ctx);
            }
            #[cfg(test)]
            fn fixture(ctx: &ReducerContext) {
                ctx.db.game_world_entity().insert(row);
            }
        "#;
        assert_eq!(raw_writes(source).len(), 54);
    }

    #[test]
    fn the_scan_knows_every_method_that_stores_a_row() {
        const INSERTS: [&str; 4] = [
            "insert(row)",
            "try_insert(row)",
            "id().insert_or_update(row)",
            "id().try_insert_or_update(row)",
        ];
        for table in [
            "game_aoi_grant",
            "game_aoi_viewer",
            "game_world_entity",
            "game_aura",
            "game_creature_spline",
            "game_mail",
        ] {
            let update = (table != "game_mail").then_some("id().update(row)");
            for write in INSERTS.into_iter().chain(update) {
                let source =
                    format!("fn f(ctx: &ReducerContext) {{\n ctx.db.{table}().{write};\n}}");
                assert_eq!(raw_writes(&source), [(2, table)], "{table}().{write}");
            }
        }
    }

    #[test]
    fn writes_maintain_simulation_aoi_and_native_delivery() {
        let root = crate::test_scan::repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let relative = file.strip_prefix(&root).unwrap_or(&file);
            let source = std::fs::read_to_string(&file).expect("readable Module source");
            for (line, table) in raw_writes(&source) {
                let owner = match table {
                    "game_aoi_grant" | "game_aoi_viewer" => "module/src/aoi/grants.rs",
                    "game_creature_spline" => "module/src/creatures/tick/mod.rs",
                    "game_gameobject" => "module/src/gameobject.rs",
                    "game_dynamic_object" => "module/src/spell/tables.rs",
                    "game_encounter_equip" => "module/src/encounter.rs",
                    "game_instance_removal" => "module/src/instance.rs",
                    "game_addon_message" => "module/src/bridge.rs",
                    "game_corpse" => "module/src/corpse.rs",
                    "game_zone_weather" => "module/src/weather.rs",
                    "game_breath_relay_event" => "module/src/breath_relay.rs",
                    "game_chat_event_live"
                    | "game_emote_event_live"
                    | "game_system_message_event" => "module/src/chat.rs",
                    "game_realm_chat_event" => "module/src/realm_chat.rs",
                    "game_chat_channel_notice_event" => "module/src/channel.rs",
                    "game_group_event" => "module/src/group.rs",
                    "game_trade_event" => "module/src/trade.rs",
                    "game_auction_notice" => "module/src/auction.rs",
                    "game_hunter_pet_protocol" => "module/src/creatures/hunter_pet.rs",
                    "game_mail_arrival" => "module/src/mail_timer.rs",
                    "game_mail" => "module/src/mail.rs",
                    "game_guild_petition" => "module/src/guild/petition.rs",
                    "game_guild_event" | "game_guild_member" => "module/src/guild/mod.rs",
                    "game_player_skill" => "module/src/skill.rs",
                    "game_player_spell" => "module/src/spell/spellbook.rs",
                    "game_player_reputation" => "module/src/reputation.rs",
                    "game_character_quest" | "game_character_quest_event_credit" => {
                        "module/src/quest.rs"
                    }
                    "game_item_instance" => "module/src/items/tables.rs",
                    "game_world_entity" => "module/src/world/simulation.rs",
                    "game_melee_attack" | "game_combat_event_live" => "module/src/combat/engage.rs",
                    _ => "module/src/spell/tables.rs",
                };
                if relative == std::path::Path::new(owner) {
                    continue;
                }
                violations.push(format!("{}:{line}", relative.display()));
            }
        }
        assert!(
            violations.is_empty(),
            "Native delivery tables must be written through their methods: {}",
            violations.join(", ")
        );
    }
}

// ADR 0012 §5 and §11: a write that can change what a pass holds must drop it.
#[cfg(test)]
mod equipped_summary_tripwire {
    const ITEM_TABLES: &str = "module/src/items/tables.rs";
    const TEMPORARY: &str = "module/src/items/temporary_enchantment.rs";
    const SUMMARY: &str = "module/src/items/equipped.rs";
    const PASS: &str = "module/src/pass.rs";
    const AURA_TABLES: &str = "module/src/spell/tables.rs";
    const AURA_WRITERS: [&str; 3] = ["delete_row", "insert_from_item", "update"];
    const UNIT_ROWS: &str = "module/src/world/simulation.rs";
    const UNIT_WRITERS: [&str; 3] = ["apply", "register", "remove_from_world"];
    // Writes that change only a temporary enchantment's charges, which no summary reads.
    const CHARGE_ONLY: [&str; 1] = ["spend_one_of_several"];
    // What the summary reads; a new table or helper needs clears on its writers and an audit first.
    const SUMMARY_TABLES: [&str; 4] = [
        "game_item_enchantment",
        "game_item_instance",
        "game_item_random_property",
        "game_item_template",
    ];
    const SUMMARY_HELPERS: [&str; 7] = [
        "equipped_items",
        "item_in_slot",
        "ops::fresh_equipped_stat_bonus",
        "ops::fresh_resistance_items",
        "ops::item_stat_bonus_for_school",
        "ops::resistance_template",
        "temporary_enchant_id",
    ];
    const SCOPES: [&str; 6] = [
        "module/src/combat/swing.rs",
        "module/src/creatures/tick/lifecycle.rs",
        "module/src/creatures/tick/mod.rs",
        "module/src/spell/cast/resolve.rs",
        "module/src/spell/effects.rs",
        "module/src/spell/scheduler.rs",
    ];

    fn ends_function(line: &str) -> bool {
        let line = line.trim_start();
        if line.starts_with("#[reducer]") || line.starts_with("crate::character_owned!") {
            return true;
        }
        let mut rest = line;
        if let Some(public) = rest.strip_prefix("pub") {
            rest = match public.strip_prefix('(') {
                Some(scope) => scope.split_once(')').map_or("", |(_, after)| after),
                None => public,
            }
            .trim_start();
        }
        for qualifier in ["const ", "async ", "unsafe "] {
            rest = rest.strip_prefix(qualifier).unwrap_or(rest);
        }
        rest.starts_with("fn ")
    }

    fn function_at<'a>(lines: &[&'a str], line: usize) -> Option<&'a str> {
        lines[..line].iter().rev().find_map(|text| {
            let (_, after) = text.split_once("fn ")?;
            after.split('(').next().filter(|name| {
                ends_function(text) && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
        })
    }

    /// The clears that drop what a pass holds of each table.
    fn clears(table: &str) -> &'static [&'static str] {
        match table {
            "game_item_instance" => &["forget_owners("],
            "game_temporary_enchantment" => &["equipped::forget", "forget_owner("],
            "game_aura" => &["pass::forget_auras("],
            _ => &[],
        }
    }

    /// Raw writes their table's clear (`clears`) does not follow; lexical, so any owner passes. It
    /// does not see a write through a macro that names the table only as a parameter, through an
    /// index bound to a name, nor a handle passed into another function and written there.
    fn unforgotten_writes(source: &str, table: &'static str) -> Vec<usize> {
        writes_without(clears(table), source, table)
    }

    fn writes_without(clears: &[&str], source: &str, table: &'static str) -> Vec<usize> {
        changes_without(clears, source, table, super::writes_row)
    }

    fn changes_without(
        clears: &[&str],
        source: &str,
        table: &'static str,
        changes: impl Fn(&str, usize) -> bool,
    ) -> Vec<usize> {
        let code = crate::source_scan::code_only(source);
        let lines: Vec<&str> = code.lines().collect();
        crate::test_scan::raw_table_reads(&code, &[table], changes)
            .into_iter()
            .map(|(line, _)| line)
            .filter(|&line| {
                !function_at(&lines, line).is_some_and(|name| CHARGE_ONLY.contains(&name))
            })
            .filter(|&line| {
                !lines[line..]
                    .iter()
                    .take_while(|rest| !ends_function(rest))
                    .any(|rest| clears.iter().any(|clear| rest.contains(clear)))
            })
            .collect()
    }

    #[test]
    fn the_summary_reads_only_the_tables_and_helpers_whose_writers_clear_it() {
        let source = std::fs::read_to_string(crate::test_scan::repo_root().join(SUMMARY))
            .expect("readable Module source");
        let code = crate::source_scan::code_only(&source);
        let summary = code
            .split("mod fixture {")
            .next()
            .expect("the summary source");
        let mut tables: Vec<&str> = summary
            .match_indices("game_")
            .filter_map(|(at, _)| {
                let name = &summary[at..];
                let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
                name[end..].starts_with("()").then(|| &name[..end])
            })
            .collect();
        tables.sort();
        tables.dedup();
        assert_eq!(tables, SUMMARY_TABLES, "the summary reads a new table");
        let mut helpers: Vec<&str> = summary
            .match_indices("super::")
            .filter_map(|(at, prefix)| {
                let name = &summary[at + prefix.len()..];
                let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))?;
                name[end..].starts_with('(').then(|| &name[..end])
            })
            .collect();
        helpers.sort();
        helpers.dedup();
        assert_eq!(helpers, SUMMARY_HELPERS, "the summary calls a new helper");
    }

    #[test]
    fn writes_drop_what_a_pass_holds() {
        let root = crate::test_scan::repo_root();
        let mut violations = Vec::new();
        for (file, table) in [
            (ITEM_TABLES, "game_item_instance"),
            (TEMPORARY, "game_temporary_enchantment"),
            (AURA_TABLES, "game_aura"),
        ] {
            let source = std::fs::read_to_string(root.join(file)).expect("readable Module source");
            violations.extend(
                unforgotten_writes(&source, table)
                    .into_iter()
                    .map(|line| format!("{file}:{line}")),
            );
        }
        assert!(
            violations.is_empty(),
            "an Item or Aura write must drop what the pass holds of it: {}",
            violations.join(", ")
        );
    }

    // A viewer scan trusts its copy of a unit until a write names the unit.
    const SIGHT: [&str; 1] = ["aoi::held::touched("];

    #[test]
    fn writes_name_the_unit_that_a_viewer_scan_holds() {
        let root = crate::test_scan::repo_root();
        for (file, table) in [
            (AURA_TABLES, "game_aura"),
            (UNIT_ROWS, "game_world_entity"),
            ("module/src/creatures/tick/mod.rs", "game_creature_spline"),
        ] {
            let source = std::fs::read_to_string(root.join(file)).expect("readable Module source");
            let lines = writes_without(&SIGHT, &source, table);
            assert!(lines.is_empty(), "{file}:{lines:?} writes {table} silently");
        }
    }

    #[test]
    fn a_change_in_camera_count_drops_the_pass_read() {
        let root = crate::test_scan::repo_root().join("module/src");
        for (file, table, notice) in [
            ("spell/charm/mod.rs", "game_charm", "Count::Charms.changed("),
            (
                "spell/ground_area.rs",
                "game_ground_area",
                "Count::GroundAreas.changed(",
            ),
        ] {
            let source = std::fs::read_to_string(root.join(file)).unwrap();
            let check = |source: &str| {
                changes_without(&[notice], source, table, |code, offset| {
                    let tail = super::tail(code, offset);
                    super::calls(
                        &tail,
                        &["insert(", "try_insert("],
                        &["insert_or_update(", "try_insert_or_update("],
                    ) || super::calls(&tail, &["delete(", "clear("], &["delete("])
                })
            };
            let lines = check(&source);
            assert!(
                lines.is_empty(),
                "{file}:{lines:?} changes {table} silently"
            );
            assert!(
                !check(&source.replace(notice, "")).is_empty(),
                "missed a silent write in {file}"
            );
        }
    }

    /// One file knows how the Grants are kept, so a change of their home needs no new readers.
    #[test]
    fn rules_ask_the_sight_code_and_not_the_table_who_sees_whom() {
        let reads = |source: &str| {
            crate::test_scan::raw_table_reads(source, &["game_aoi_grant"], |_, _| true).len()
        };
        let root = crate::test_scan::repo_root();
        let mut readers = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let source = std::fs::read_to_string(&file).expect("readable Module source");
            if reads(&source) != 0 {
                readers.push(file.strip_prefix(&root).unwrap_or(&file).to_path_buf());
            }
        }
        assert_eq!(
            readers,
            [std::path::Path::new("module/src/aoi/grants.rs")],
            "use the functions that `aoi` exports"
        );
        assert_eq!(reads("fn f() { ctx.db.game_aoi_grant().count(); }"), 1);
    }

    #[test]
    fn writes_drop_the_held_grants_and_cameras() {
        // `AoiGrant::write` runs the write that it gets, then calls `changed`.
        const WRITE: &str = "self.write(ctx,";
        let file = "module/src/aoi/grants.rs";
        let source = std::fs::read_to_string(crate::test_scan::repo_root().join(file)).unwrap();
        let silent = |source: &str, table| {
            let code = crate::source_scan::code_only(source);
            let lines: Vec<&str> = code.lines().collect();
            let mut silent = writes_without(&[".changed("], source, table);
            silent.retain(|&line| {
                !lines[..line]
                    .iter()
                    .rev()
                    .take_while(|line| !line.contains("fn "))
                    .any(|line| line.contains(WRITE))
            });
            silent
        };
        for table in ["game_aoi_grant", "game_aoi_viewer"] {
            let lines = silent(&source, table);
            assert!(lines.is_empty(), "{file}:{lines:?} writes {table} silently");
        }
        assert!(source.contains("self.changed(ctx.timestamp);"));
        assert_eq!(
            silent(&source.replace(WRITE, "run("), "game_aoi_grant").len(),
            3
        );
    }

    #[test]
    fn temporary_enchantments_and_summary_scopes_stay_where_the_tripwire_looks() {
        let root = crate::test_scan::repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let relative = file.strip_prefix(&root).unwrap_or(&file);
            let path = relative.to_string_lossy();
            let source = std::fs::read_to_string(&file).expect("readable Module source");
            let code = crate::source_scan::code_only(&source);
            if path != TEMPORARY
                && !crate::test_scan::raw_table_reads(
                    &code,
                    &["game_temporary_enchantment"],
                    super::writes_row,
                )
                .is_empty()
            {
                violations.push(format!("{path} writes game_temporary_enchantment"));
            }
            if !SCOPES.contains(&path.as_ref()) && path != SUMMARY && code.contains("pass::run(") {
                violations.push(format!("{path} opens a pass"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join(", "));
    }

    fn writers(source: &str, table: &'static str) -> Vec<String> {
        let code = crate::source_scan::code_only(source);
        let lines: Vec<&str> = code.lines().collect();
        let mut writers: Vec<String> =
            crate::test_scan::raw_table_reads(&code, &[table], super::writes_row)
                .into_iter()
                .map(|(line, _)| function_at(&lines, line).unwrap_or("?").to_string())
                .collect();
        if code.contains(&format!("table = {table}")) {
            writers.push(format!("character_owned! table = {table}"));
        }
        writers.sort();
        writers.dedup();
        writers
    }

    fn aura_writers(source: &str) -> Vec<String> {
        writers(source, "game_aura")
    }

    #[test]
    fn auras_are_written_only_by_the_writers_that_clear_the_pass() {
        let root = crate::test_scan::repo_root();
        let source =
            std::fs::read_to_string(root.join(AURA_TABLES)).expect("readable Module source");
        assert_eq!(
            aura_writers(&source),
            AURA_WRITERS,
            "a new game_aura writer needs its clear"
        );
        for file in super::character_owned_tripwire::scanned_files() {
            let code = crate::source_scan::code_only(
                &std::fs::read_to_string(&file).expect("readable Module source"),
            );
            for table in ["game_aura", "game_world_entity"] {
                assert!(
                    !code.contains(&format!("table = {table}")),
                    "{} sweeps {table} through the generic macro, which writes past the clears",
                    file.display()
                );
            }
        }
        let pass = std::fs::read_to_string(crate::test_scan::repo_root().join(PASS))
            .expect("readable Module source");
        let pass = crate::source_scan::code_only(&pass);
        let pass = pass.split("mod fixture {").next().expect("the pass source");
        let mut tables: Vec<&str> = pass
            .match_indices("game_")
            .filter_map(|(at, _)| {
                let name = &pass[at..];
                let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
                name[end..].starts_with("()").then(|| &name[..end])
            })
            .collect();
        tables.sort();
        tables.dedup();
        assert_eq!(
            tables,
            ["game_aura", "game_world_entity"],
            "the pass memo reads a new table"
        );
        let units = std::fs::read_to_string(root.join(UNIT_ROWS)).expect("readable Module source");
        assert_eq!(
            writers(&units, "game_world_entity"),
            UNIT_WRITERS,
            "a new game_world_entity writer needs its clear"
        );
    }

    #[test]
    fn the_scan_finds_every_write_that_names_no_unit() {
        for table in ["game_aura", "game_world_entity", "game_creature_spline"] {
            for write in [
                "insert(row)",
                "try_insert(row)",
                "delete(row)",
                "clear()",
                "id().update(row)",
                "id().insert_or_update(row)",
                "id().try_insert_or_update(row)",
                "id().delete(7)",
            ] {
                let write = format!("ctx.db.{table}().{write};");
                let silent = format!("fn f(ctx: &ReducerContext) {{\n {write}\n}}");
                assert_eq!(writes_without(&SIGHT, &silent, table), [2], "{write}");
                let named = silent.replace(";", ";\n crate::aoi::held::touched(ctx, 7, None);");
                assert!(writes_without(&SIGHT, &named, table).is_empty(), "{write}");
            }
        }
    }

    #[test]
    fn the_scan_finds_a_write_without_a_forget() {
        let source = r#"
            fn kept(ctx: &ReducerContext) {
                let row = ctx.db.game_item_instance().insert(row);
                forget_owners(ctx, None, &row);
            }
            fn dropped(ctx: &ReducerContext) {
                ctx.db.game_item_instance().guid().delete(guid);
            }
            fn later(ctx: &ReducerContext) {
                forget_owners(ctx, None, &row);
                ctx.db.game_item_instance().guid().delete(guid);
            }
            fn spend_one_of_several(ctx: &ReducerContext, row: TemporaryEnchantment) {
                ctx.db.game_temporary_enchantment().scheduled_id().update(row);
            }
            fn spend_last(ctx: &ReducerContext, row: TemporaryEnchantment) {
                ctx.db.game_temporary_enchantment().scheduled_id().delete(row.scheduled_id);
            }
        "#;
        assert_eq!(
            unforgotten_writes(source, "game_item_instance"),
            vec![7, 11]
        );
        assert_eq!(
            unforgotten_writes(source, "game_temporary_enchantment"),
            vec![17]
        );
        let auras = r#"
            fn cleared(ctx: &ReducerContext) {
                let aura = ctx.db.game_aura().insert(self);
                crate::pass::forget_auras(aura.target_guid);
            }
            pub(in crate::spell) fn scoped(ctx: &ReducerContext) {
                let auras = &ctx.db.game_aura();
                auras.id().delete(id);
            }
            const fn constant(ctx: &ReducerContext) {
                let db = &ctx.db;
                let auras = db.game_aura();
                auras.id().update(row);
            }
        "#;
        assert_eq!(unforgotten_writes(auras, "game_aura"), vec![8, 13]);
        assert_eq!(aura_writers(auras), ["cleared", "constant", "scoped"]);
        let swept = "crate::character_owned!(transfer, fn sweep(ctx, guid, io) {\n    table = game_aura,\n});";
        assert!(aura_writers(swept).contains(&"character_owned! table = game_aura".to_string()));
    }
}

#[cfg(test)]
mod partition_discipline_tripwire {
    use crate::test_scan::repo_root;

    const SPATIAL_ACCESSORS: &[&str] = &[
        "game_world_entity",
        "game_corpse",
        "game_creature_spawn",
        "game_gameobject",
        "game_dynamic_object",
    ];

    const WHITELIST: &[(&str, usize, &str)] = &[
        ("module/src/aoi.rs", 2, "row counts only: a viewer scan skips the lookups in each cell while the Shard has no Corpse or DynamicObject"),
        ("module/src/compact.rs", 2, "the first read of the compact world after a load of the rules; its watchers follow each later write"),
        ("module/src/debug/mod.rs", 11, "Debug fixture and Operator migration reducers inspect the whole Shard, including the DynamicObject cell backfill."),
        ("module/src/debug/instance.rs", 1, "The GameObject grid backfill reads every placement."),
        ("module/src/creatures/spawn.rs", 3, "World import replaces authored spawns and entities; timer normalization scans all spawns."),
        ("module/src/go_collider.rs", 1, "Operator reconciliation rebuilds derived colliders for every hosted partition"),
        ("module/src/gameobject.rs", 2, "a base import `game_gameobject` Clear drops every gameobject row before reloading the world; `debug_pick_lock_entry` finds any spawn of one entry"),
        ("module/src/gameobject/script.rs", 1, "a Shard Start removes every summoned object; only the guid band tells one from a placement"),
        ("module/src/package_import/creatures.rs", 1, "a Package Delta apply clears the whole Package creature range before it writes, so a Package that left the enabled set takes its spawns with it — realm-wide reconciliation, and the band has no index"),
        ("module/src/package_import/gameobjects.rs", 1, "the same whole-band clear for the Package gameobject range"),
        ("module/src/instance.rs", 2, "Snapshot creature GUID reservations before spawn events change entries. GameObject copies also need global IDs and table order."),
        ("module/src/operator_content.rs", 2, "Operator Spawn Range high-water marks over spawn and gameobject rows when allocating a spawn identifier, not live-world reads"),
        ("module/src/encounter.rs", 2, "guid high-water marks over spawn/gameobject TEMPLATE rows when allocating a wave guid, not live-world reads"),
        ("packages/deadmines/src/choreography.rs", 1, "single instance-scoped boss-liveness check inside one encounter"),
    ];

    fn opens_whole_table_read(content: &str, byte_idx: usize) -> bool {
        let tail: String = content[byte_idx..]
            .chars()
            .take(64)
            .filter(|c| !c.is_whitespace())
            .collect();
        tail.starts_with(".iter()") || tail.starts_with(".count()")
    }

    const CHARACTER_QUEST_ACCESSORS: &[&str] = &["game_character_quest"];

    // A Character's quest rows hold its whole rewarded history; runtime paths read one Character.
    const CHARACTER_QUEST_WHITELIST: &[(&str, usize, &str)] = &[];

    fn raw_scans(content: &str) -> Vec<(usize, &'static str)> {
        crate::test_scan::raw_table_reads(content, SPATIAL_ACCESSORS, opens_whole_table_read)
    }

    fn raw_character_quest_scans(content: &str) -> Vec<(usize, &'static str)> {
        crate::test_scan::raw_table_reads(
            content,
            CHARACTER_QUEST_ACCESSORS,
            opens_whole_table_read,
        )
    }

    fn over_budget(
        scans: fn(&str) -> Vec<(usize, &'static str)>,
        whitelist: &[(&str, usize, &str)],
    ) -> Vec<String> {
        let root = repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let content =
                std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {rel}: {e}"));
            let found = scans(&content);
            let allowed = whitelist
                .iter()
                .find(|(p, _, _)| *p == rel)
                .map(|(_, n, _)| *n)
                .unwrap_or(0);
            if found.len() > allowed {
                for (line, accessor) in found {
                    violations.push(format!("{rel}:{line} scans {accessor} (budget {allowed})"));
                }
            }
        }
        violations
    }

    fn stale_budgets(
        scans: fn(&str) -> Vec<(usize, &'static str)>,
        whitelist: &[(&str, usize, &str)],
    ) -> Vec<String> {
        let root = repo_root();
        let mut stale = Vec::new();
        for (rel, allowed, _) in whitelist {
            if !crate::test_scan::is_installed(rel) {
                continue;
            }
            let actual = std::fs::read_to_string(root.join(rel))
                .map(|c| scans(&c).len())
                .unwrap_or(0);
            if actual < *allowed {
                stale.push(format!("{rel}: budget {allowed}, actual {actual}"));
            }
        }
        stale
    }

    #[test]
    fn the_scan_counts_inline_and_bound_handle_scans_but_not_comments() {
        let src =
            "fn f(ctx: &ReducerContext) {\n    for e in ctx.db.game_world_entity().iter() {}\n    \
                   let spawns = ctx.db.game_creature_spawn();\n    let n = spawns.count();\n    \
                   // ctx.db.game_world_entity().iter()\n}\n";
        assert_eq!(
            raw_scans(src),
            vec![(2, "game_world_entity"), (4, "game_creature_spawn")]
        );
    }

    #[test]
    fn the_character_quest_scan_counts_whole_table_reads_but_not_per_character_reads() {
        let src = "fn f(ctx: &ReducerContext) {\n    \
                   let log = ctx.db.game_character_quest();\n    \
                   let expired: Vec<_> = log\n.iter()\n.collect();\n    \
                   let mine = log.by_character().filter(guid).count();\n    \
                   ctx.db.game_character_quest_log().iter();\n}\n";
        assert_eq!(
            raw_character_quest_scans(src),
            vec![(3, "game_character_quest")]
        );
    }

    #[test]
    fn no_unwhitelisted_raw_spatial_scans() {
        let violations = over_budget(raw_scans, WHITELIST);
        assert!(
            violations.is_empty(),
            "whole-table scan(s) of a spatial table over budget:\n  {}\nUse `helpers::entities_near` or `helpers::in_same_partition`, or raise the file's `WHITELIST` budget with a reason ({} scan(s) across {} file(s) today).",
            violations.join("\n  "),
            WHITELIST.iter().map(|(_, n, _)| n).sum::<usize>(),
            WHITELIST.len(),
        );
    }

    #[test]
    fn no_unwhitelisted_raw_character_quest_scans() {
        let violations = over_budget(raw_character_quest_scans, CHARACTER_QUEST_WHITELIST);
        assert!(
            violations.is_empty(),
            "whole-table scan(s) of game_character_quest over budget:\n  {}\nRead one Character's rows through `by_character_active` or `by_character`, or add a startup, Operator or repair site with its reason to `CHARACTER_QUEST_WHITELIST`.",
            violations.join("\n  "),
        );
    }

    #[test]
    fn whitelist_has_no_stale_entries() {
        let stale: Vec<_> = stale_budgets(raw_scans, WHITELIST)
            .into_iter()
            .chain(stale_budgets(
                raw_character_quest_scans,
                CHARACTER_QUEST_WHITELIST,
            ))
            .collect();
        assert!(
            stale.is_empty(),
            "WHITELIST budget(s) larger than the scans that actually exist — lower them:\n  {}",
            stale.join("\n  ")
        );
    }
}

#[cfg(test)]
mod character_fence_tripwire {
    use crate::test_scan::repo_root;

    const WHITELIST: &[(&str, usize, &str)] = &[
        ("module/src/native/directory.rs", 1, "FENCED: the Operator directory census skips Characters behind the Transfer Gate"),
        ("module/src/native/instance_shard.rs", 1, "the occupancy census reads the Instance of a Character imported behind the Transfer Gate that has not entered the world; no write"),
        ("module/src/native/package_relocation.rs", 1, "a refused Package relocation Import checks that its escrowed Character row, which the Transfer Gate hides, still exists before it aborts the Escrow; no write"),
        ("module/src/native/transfer.rs", 1, "a Transfer's result reads the Account of its escrowed Character, which the Transfer Gate hides, before it confirms; no write"),
        ("module/src/native/transfer_resolve.rs", 1, "a target asked about a Transfer looks for any copy of its Character, fenced ones included, before it answers never; no write"),
        ("module/src/helpers.rs", 1, "`character_by_guid` applies the Transfer Gate to raw Character reads"),
        ("module/src/transfer/mod.rs", 4, "Transfer reads the fenced Character for export, destination materialization, durability checks, and the in-transit Instance census."),
        ("module/src/world.rs", 1, "`teleport` takes a guid already resolved through a fenced live entity"),
        ("module/src/character.rs", 10, "World entry carries its own `is_in_transit` fence (2 reads); `set_home` and `persist_entity` take a guid resolved through a fenced entity (`begin_transfer` calls `persist_entity`); `debug_delete_character` keeps a raw existence probe so a missing Character stays a no-op while an in-transit one is refused, and `cascade_delete_character`'s raw delete is the sweep that probe guards; creation checks name uniqueness; the deletion Gate distinguishes absence, ownership and the Transfer fence; `depart_at_restart` scans for the Characters that were in the world and leaves out those that a Transfer holds"),
        ("module/src/group.rs", 1, "the Shard invite Gate refuses a target with no Character row here; no write"),
        ("module/src/instance.rs", 2, "the Group join reset reads the rows a Transfer fence hides, so a fenced joiner on this Shard is reset here and gets no marker"),
        ("module/src/auth.rs", 2, "the guid allocator seeds from every Character guid; `adopt_character_gm_levels` is the Realm-wide repair scan that moves legacy Character GM levels onto Accounts"),
        ("module/src/items/ops.rs", 1, "race/class read for the starter loadout — no write to the character"),
        ("module/src/spell/cast/targeting.rs", 1, "caster NAME for the resurrect prompt — no write"),
        ("module/src/client_state.rs", 1, "the one-time backfill after a publish chooses ammunition for every stored Character, one behind the Transfer Gate included: a Character that turns back keeps the choice and a moved one's row is swept with it; no write to the character"),
        ("module/src/spell/repair.rs", 1, "the absent-unit Aura repair probes every Character row, one behind the Transfer Gate included, so a fenced Character keeps its Auras — no write to the character"),
        ("module/src/reputation.rs", 1, "a new rep row needs a live or stored Character — no write to the character"),
        ("module/src/stats.rs", 2, "set_character_level reads (race, class) and writes level/xp for a guid the caller already resolved through a fenced entity (the GM command caller's live entity) or through the FENCED `debug::debug_set_level`; the core itself also serves guids with no character row, so the gate belongs at its callers"),
        ("module/src/xp.rs", 1, "rested-pool drain keyed on the ATTACKER's guid, which came from a live entity (kill credit)"),
        ("module/src/rest.rs", 1, "the rest-state flip looks up the live mover by guid. The indexed background scan separately checks is_in_transit"),
        ("module/src/talent.rs", 1, "the guid comes from the caller's live entity"),
        ("module/src/trainer.rs", 1, "the learn target repair after a publish reads every Character guid, one behind the Transfer Gate included, and adds missed spellbook rows; no write to the Character row"),
        ("module/src/gm.rs", 1, "set_gm_level is FENCED (character_by_name); the raw read is gm_command's own Account authority probe, on the GM command caller's live-entity guid"),
        ("module/src/game_events/mail.rs", 1, "Game Event mail reads the race of every Character the Shard holds; one behind the Transfer Gate still gets its letter, which `insert_letter` routes to its new home — no write to the character"),
    ];

    const PACKAGE_FILE_BUDGET: &[(&str, usize, &str)] = &[(
        "src/mod.rs",
        2,
        "roster bookkeeping over rows this same reducer just created: the free-name probe and the post-create fetch",
    )];

    fn package_relative_path(rel: &str) -> Option<&str> {
        let after = rel.strip_prefix("packages/")?;
        let (_pkg, tail) = after.split_once('/')?;
        Some(tail)
    }

    fn budget_for(rel: &str) -> usize {
        if let Some(pkg_rel) = package_relative_path(rel) {
            return PACKAGE_FILE_BUDGET
                .iter()
                .find(|(p, _, _)| *p == pkg_rel)
                .map(|(_, n, _)| *n)
                .unwrap_or(0);
        }
        WHITELIST
            .iter()
            .find(|(p, _, _)| *p == rel)
            .map(|(_, n, _)| *n)
            .unwrap_or(0)
    }

    const LOOKUP_FORMS: &[&str] = &[
        ".guid().find(",
        ".name().find(",
        ".guid().delete(",
        ".iter()",
    ];

    const ACCESSOR: &[&str] = &["game_character"];

    fn opens_raw_lookup(content: &str, byte_idx: usize) -> bool {
        let tail: String = content[byte_idx..]
            .chars()
            .take(64)
            .filter(|c| !c.is_whitespace())
            .collect();
        LOOKUP_FORMS.iter().any(|f| tail.starts_with(f))
    }

    fn raw_lookups(content: &str) -> Vec<usize> {
        let mut out: Vec<usize> =
            crate::test_scan::raw_table_reads(content, ACCESSOR, opens_raw_lookup)
                .into_iter()
                .map(|(line, _)| line)
                .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    #[test]
    fn the_scan_counts_raw_lookups_and_deletes_but_not_the_fence() {
        let src = "fn f(ctx: &ReducerContext, guid: u64) {\n    \
                   let c = ctx.db.game_character().guid().find(guid);\n    \
                   let chars = ctx.db.game_character();\n    chars.guid().delete(guid);\n    \
                   let fenced = crate::helpers::character_by_guid(ctx, guid);\n}\n";
        assert_eq!(raw_lookups(src), vec![2, 4]);
    }

    #[test]
    fn no_unwhitelisted_raw_character_lookups() {
        let root = repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let content =
                std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {rel}: {e}"));
            let found = raw_lookups(&content);
            let allowed = budget_for(&rel);
            if found.len() > allowed {
                violations.push(format!(
                    "{rel}: {} raw game_character lookup(s) (budget {allowed}) at line(s) {found:?}",
                    found.len()
                ));
            }
        }

        assert!(
            violations.is_empty(),
            "raw `game_character` lookup(s) outside the Transfer fence:\n  {}\nRead through `helpers::character_by_guid` or `character_by_name`, or add the site with its reason to `WHITELIST` or `PACKAGE_FILE_BUDGET` ({} Core lookup(s) across {} Core file(s), {} Package lookup(s) across {} Package file shape(s) today).",
            violations.join("\n  "),
            WHITELIST.iter().map(|(_, n, _)| n).sum::<usize>(),
            WHITELIST.len(),
            PACKAGE_FILE_BUDGET.iter().map(|(_, n, _)| n).sum::<usize>(),
            PACKAGE_FILE_BUDGET.len(),
        );
    }

    #[test]
    fn character_whitelist_has_no_stale_entries() {
        let root = repo_root();
        let mut stale = Vec::new();
        for (rel, allowed, _) in WHITELIST {
            let actual = std::fs::read_to_string(root.join(rel))
                .map(|c| raw_lookups(&c).len())
                .unwrap_or(0);
            if actual < *allowed {
                stale.push(format!("{rel}: budget {allowed}, actual {actual}"));
            }
        }
        assert!(
            stale.is_empty(),
            "WHITELIST budget(s) larger than the lookups that actually exist — lower them:\n  {}",
            stale.join("\n  ")
        );
    }
}

#[cfg(test)]
mod gc_reap_tripwire {
    use crate::source_scan::code_only;

    const EXEMPT_ACCESSORS: &[&str] = &[
        // group::end_invitations removes unanswered invites on logout. Formed
        // parties also cancel them on disband. Only notifications have a TTL.
        "game_group_invite",
        "game_mail",
        // Keep source Intents until their Transfer completes.
        "game_bot_transfer_intent",
    ];

    // Sweep helpers that delete the table's rows in the owner's module.
    const DELEGATED_REAPS: &[(&str, &str)] = &[("game_trade_session", "cancel_trade_for(")];

    fn sweep_body(code: &str) -> &str {
        let Some(start) = code.find("fn sweep_expired(") else {
            return "";
        };
        let Some(open) = code[start..].find('{').map(|i| start + i) else {
            return "";
        };
        let mut depth = 0usize;
        for (offset, byte) in code[open..].bytes().enumerate() {
            match byte {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &code[open..open + offset + 1];
                    }
                }
                _ => {}
            }
        }
        &code[open..]
    }

    fn sweep_reaps(sweep: &str, accessor: &str) -> bool {
        if sweep.contains(&format!("reap_expired!(ctx, {accessor},")) {
            return true;
        }
        if DELEGATED_REAPS
            .iter()
            .any(|&(table, helper)| table == accessor && sweep.contains(helper))
        {
            return true;
        }
        let handle = format!("ctx.db.{accessor}()");
        sweep.match_indices(&handle).any(|(at, _)| {
            let line_start = sweep[..at].rfind('\n').map_or(0, |i| i + 1);
            let after = &sweep[at + handle.len()..];
            let binding = sweep[line_start..at]
                .trim()
                .strip_prefix("let ")
                .and_then(|rest| rest.strip_suffix('='))
                .map(|name| name.trim().trim_start_matches("mut "));
            match binding {
                Some(name) => {
                    let scope = after
                        .find(&format!("let {name} "))
                        .map_or(after, |end| &after[..end]);
                    deletes_through(scope, &format!("{name}."))
                }
                None => after.starts_with('.') && index_delete_follows(&after[1..]),
            }
        })
    }

    fn deletes_through(code: &str, receiver: &str) -> bool {
        code.match_indices(receiver).any(|(at, _)| {
            let bounded = code[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            bounded && index_delete_follows(&code[at + receiver.len()..])
        })
    }

    fn index_delete_follows(code: &str) -> bool {
        let index_end = code
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(code.len());
        index_end > 0 && code[index_end..].starts_with("().delete(")
    }

    fn is_ttl_shaped(fields: &str) -> bool {
        fields.contains("pub id: u64,")
            && (fields.contains("pub created_at: Timestamp,")
                || fields.contains("pub created_at: spacetimedb::Timestamp,"))
    }

    fn module_path(relative: &str) -> String {
        let path = relative
            .strip_prefix("module/src/")
            .unwrap_or(relative)
            .trim_end_matches(".rs");
        let path = path.strip_suffix("/mod").unwrap_or(path);
        format!("crate::{}", path.replace('/', "::"))
    }

    fn unswept_tables(content: &str, module: &str, gc_src: &str) -> Vec<String> {
        let code = code_only(content);
        let gc_code = code_only(gc_src);
        let called = gc_code.contains(&format!("{module}::sweep_expired(ctx)"));
        let sweep = sweep_body(&code);
        super::character_owned_tripwire::extract_tables(content)
            .into_iter()
            .filter(|(accessor, fields, is_event)| {
                !is_event
                    && is_ttl_shaped(fields)
                    && !EXEMPT_ACCESSORS.contains(&accessor.as_str())
                    && !(called && sweep_reaps(sweep, accessor))
            })
            .map(|(accessor, _, _)| accessor)
            .collect()
    }

    #[test]
    fn every_ttl_shaped_table_is_reaped_by_its_owner_sweep() {
        let gc_src = crate::test_scan::read_scanned("module/src/gc.rs")
            .expect("module/src/gc.rs ships in every checkout — module/ is never optional");
        let root = crate::test_scan::repo_root();

        let mut missing = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let relative = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let content = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
            for accessor in unswept_tables(&content, &module_path(&relative), &gc_src) {
                missing.push(format!("{accessor} (in {relative})"));
            }
        }

        assert!(
            missing.is_empty(),
            "TTL-shaped table(s) without a `reap_expired!` in their module's `sweep_expired` called from gc.rs: {missing:?}; or list them in `EXEMPT_ACCESSORS` with a reason"
        );
    }

    const FIXTURE_TABLE: &str = "#[table(accessor = game_fixture_event)]\n\
                                 pub struct FixtureEvent {\n    #[primary_key]\n    pub id: u64,\n    \
                                 pub created_at: Timestamp,\n}\n";
    const FIXTURE_GC: &str = "fn reap(ctx: &ReducerContext) {\n    \
                              crate::fixture::sweep_expired(ctx);\n}\n";

    fn swept_by(sweep: &str) -> String {
        format!(
            "{FIXTURE_TABLE}pub(crate) fn sweep_expired(ctx: &ReducerContext) {{\n{sweep}\n}}\n"
        )
    }

    #[test]
    fn the_module_path_names_the_declaring_module() {
        assert_eq!(module_path("module/src/xp.rs"), "crate::xp");
        assert_eq!(module_path("module/src/guild/mod.rs"), "crate::guild");
        assert_eq!(
            module_path("module/src/guild/membership.rs"),
            "crate::guild::membership"
        );
    }

    #[test]
    fn the_scan_flags_a_ttl_table_without_a_sweep_or_a_gc_call() {
        let reaped = swept_by("    crate::gc::reap_expired!(ctx, game_fixture_event, TTL);");
        assert!(unswept_tables(&reaped, "crate::fixture", FIXTURE_GC).is_empty());
        assert_eq!(
            unswept_tables(FIXTURE_TABLE, "crate::fixture", FIXTURE_GC),
            vec!["game_fixture_event"]
        );
        assert_eq!(
            unswept_tables(
                &reaped,
                "crate::fixture",
                "fn reap(ctx: &ReducerContext) {}\n"
            ),
            vec!["game_fixture_event"]
        );
        let elsewhere = format!(
            "{FIXTURE_TABLE}fn other(ctx: &ReducerContext) {{\n    \
             crate::gc::reap_expired!(ctx, game_fixture_event, TTL);\n}}\n\
             pub(crate) fn sweep_expired(ctx: &ReducerContext) {{}}\n"
        );
        assert_eq!(
            unswept_tables(&elsewhere, "crate::fixture", FIXTURE_GC),
            vec!["game_fixture_event"]
        );
    }

    #[test]
    fn the_scan_flags_a_ttl_table_that_the_sweep_only_mentions_in_a_comment() {
        let mentioned = swept_by("    // crate::gc::reap_expired!(ctx, game_fixture_event, TTL);");
        assert_eq!(
            unswept_tables(&mentioned, "crate::fixture", FIXTURE_GC),
            vec!["game_fixture_event"]
        );
    }

    #[test]
    fn the_scan_flags_a_ttl_table_that_the_sweep_only_reads() {
        let read_only = swept_by(
            "    let t = ctx.db.game_fixture_event();\n    \
             let count = t.iter().count();\n    \
             let t = ctx.db.game_other_event();\n    \
             t.id().delete(1);",
        );
        assert_eq!(
            unswept_tables(&read_only, "crate::fixture", FIXTURE_GC),
            vec!["game_fixture_event"]
        );
        let chained_read = swept_by("    for row in ctx.db.game_fixture_event().iter() {}");
        assert_eq!(
            unswept_tables(&chained_read, "crate::fixture", FIXTURE_GC),
            vec!["game_fixture_event"]
        );

        let bound = swept_by(
            "    let t = ctx.db.game_fixture_event();\n    \
             for id in stale {\n        t.id().delete(id);\n    }",
        );
        assert!(unswept_tables(&bound, "crate::fixture", FIXTURE_GC).is_empty());

        let chained = swept_by("    ctx.db.game_fixture_event().id().delete(1);");
        assert!(unswept_tables(&chained, "crate::fixture", FIXTURE_GC).is_empty());
    }

    #[test]
    fn only_a_native_event_attribute_exempts_a_table_from_gc() {
        let source = r#"
            #[table(accessor = game_legacy_event, public,
                index(accessor = by_payload, btree(columns = [id, event, created_at])))]
            #[table(accessor = game_native_event, public, event)]
            pub struct Notification {
                pub id: u64,
                pub event: u8,
                pub created_at: Timestamp,
            }
        "#;
        assert_eq!(
            unswept_tables(source, "crate::fixture", ""),
            ["game_legacy_event"]
        );
        let ordinary = source.replace("public, event)", "public)");
        assert_eq!(
            unswept_tables(&ordinary, "crate::fixture", ""),
            ["game_legacy_event", "game_native_event"]
        );
    }
}

#[cfg(test)]
pub(crate) mod grid_cell_tripwire {
    use crate::test_scan::{line_of, on_comment_line};

    const WINDOW: usize = 400;

    fn is_field_declaration(code: &str, idx: usize) -> bool {
        let line_start = code[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_end = code[idx..]
            .find('\n')
            .map(|i| idx + i)
            .unwrap_or(code.len());
        let line = code[line_start..line_end].trim();
        line.starts_with("pub grid_x") || line.starts_with("grid_x: i32")
    }

    fn is_field_position(code: &str, idx: usize) -> bool {
        let bytes = code.as_bytes();
        let mut i = idx;
        while i > 0 {
            let c = bytes[i - 1];
            if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' {
                i -= 1;
                continue;
            }
            return c == b'{' || c == b',';
        }
        false
    }

    fn resolve_self_type(code: &str, idx: usize) -> Option<&str> {
        let impl_pos = code[..idx].rfind("impl")?;
        let after = code[impl_pos + "impl".len()..].trim_start();
        let bytes = after.as_bytes();
        let mut i = 0usize;
        if bytes.first() == Some(&b'<') {
            let mut depth = 0i32;
            while i < bytes.len() {
                match bytes[i] {
                    b'<' => depth += 1,
                    b'>' => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            break;
                        }
                        continue;
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        let rest = after[i..].trim_start();
        fn ident_at(s: &str) -> Option<&str> {
            let end = s
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(s.len());
            if end == 0 {
                None
            } else {
                Some(&s[..end])
            }
        }
        if let Some(for_pos) = rest.find(" for ") {
            return ident_at(rest[for_pos + " for ".len()..].trim_start());
        }
        ident_at(rest)
    }

    fn enclosing_struct_literal_type(code: &str, idx: usize) -> Option<&str> {
        let bytes = code.as_bytes();
        let mut depth = 0i32;
        let mut i = idx;
        while i > 0 {
            i -= 1;
            match bytes[i] {
                b'}' => depth += 1,
                b'{' => {
                    if depth > 0 {
                        depth -= 1;
                        continue;
                    }
                    let mut end = i;
                    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
                        end -= 1;
                    }
                    let mut start = end;
                    while start > 0 {
                        let c = bytes[start - 1];
                        if c.is_ascii_alphanumeric() || c == b'_' {
                            start -= 1;
                        } else {
                            break;
                        }
                    }
                    if start == end {
                        return None;
                    }
                    let ident = &code[start..end];
                    if ident == "Self" {
                        return resolve_self_type(code, i);
                    }
                    return ident
                        .chars()
                        .next()
                        .filter(|c| c.is_ascii_uppercase())
                        .map(|_| ident);
                }
                _ => {}
            }
        }
        None
    }

    fn struct_has_cell_field(code: &str, type_name: &str) -> bool {
        let needle = format!("struct {type_name}");
        let mut search_from = 0usize;
        while let Some(rel) = code[search_from..].find(&needle) {
            let start = search_from + rel;
            let after = start + needle.len();
            let boundary_ok = code[after..]
                .chars()
                .next()
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if boundary_ok {
                if let Some(rel_brace) = code[after..].find('{') {
                    let body_start = after + rel_brace;
                    let mut depth = 0i32;
                    let mut body_end = None;
                    for (i, c) in code[body_start..].char_indices() {
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    body_end = Some(body_start + i);
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(end) = body_end {
                        if code[body_start..=end].contains("pub cell: i64") {
                            return true;
                        }
                    }
                }
            }
            search_from = start + needle.len();
        }
        false
    }

    fn grid_x_writes_missing_cell(code: &str) -> Vec<usize> {
        let field_init = format!("{}{}", "grid_x", ": ");
        let assign = format!("{}{}", ".grid_x", " = ");
        let shorthand = format!("{}{}", "grid_x", ",");
        let cell_token = "cell";

        let mut violations = Vec::new();
        for needle in [field_init.as_str(), assign.as_str(), shorthand.as_str()] {
            for (idx, _) in code.match_indices(needle) {
                if on_comment_line(code, idx) || is_field_declaration(code, idx) {
                    continue;
                }
                if needle == shorthand.as_str() {
                    if !is_field_position(code, idx) {
                        continue;
                    }
                    let Some(type_name) = enclosing_struct_literal_type(code, idx) else {
                        continue;
                    };
                    if !struct_has_cell_field(code, type_name) {
                        continue;
                    }
                }
                let mut end = (idx + WINDOW).min(code.len());
                while !code.is_char_boundary(end) {
                    end += 1;
                }
                if !code[idx..end].contains(cell_token) {
                    violations.push(line_of(code, idx));
                }
            }
        }
        violations
    }

    #[test]
    fn every_package_grid_x_write_also_writes_the_packed_cell() {
        let packages = crate::test_scan::repo_root().join("packages");
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            if !file.starts_with(&packages) {
                continue;
            }
            let display = file.display().to_string();
            let code = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("cannot read {display}: {e}"));
            for line in grid_x_writes_missing_cell(&code) {
                violations.push(format!("{display}:{line}"));
            }
        }

        assert!(
            violations.is_empty(),
            "a `grid_x` write without a `cell` write beside it:\n  {}\nWrite `cell` with `grid_cell_id` in the same statement run.",
            violations.join("\n  ")
        );
    }

    #[test]
    fn the_scan_rejects_a_grid_write_with_no_cell_beside_it() {
        let bad = "fn f(e: &mut E) {\n    e.grid_x = gx;\n    e.grid_y = gy;\n}\n";
        let needle = format!("{}{}", ".grid_x", " = ");
        let idx = bad.find(&needle).expect("fixture must contain the shape");
        let end = (idx + WINDOW).min(bad.len());
        assert!(
            !bad[idx..end].contains("cell"),
            "the fixture is supposed to be a VIOLATION"
        );
        let good = "fn f(e: &mut E) {\n    e.grid_x = gx;\n    e.grid_y = gy;\n    \
                    e.cell = spatial::grid_cell_id(gx, gy);\n}\n";
        let idx = good.find(&needle).unwrap();
        let end = (idx + WINDOW).min(good.len());
        assert!(
            good[idx..end].contains("cell"),
            "the accompanied form must PASS"
        );
    }

    #[test]
    fn the_scan_catches_a_broken_shorthand_initializer() {
        let cell_bearing_struct =
            "struct E {\n    pub grid_x: i32,\n    pub grid_y: i32,\n    pub cell: i64,\n}\n";

        let bad = format!(
            "{cell_bearing_struct}fn f() -> E {{\n    E {{\n        grid_x,\n        grid_y,\n    }}\n}}\n"
        );
        assert_eq!(
            grid_x_writes_missing_cell(&bad).len(),
            1,
            "a shorthand `grid_x,` field with no `cell` field beside it must be a VIOLATION"
        );

        let good = format!(
            "{cell_bearing_struct}fn f() -> E {{\n    E {{\n        grid_x,\n        grid_y,\n        cell,\n    }}\n}}\n"
        );
        assert!(
            grid_x_writes_missing_cell(&good).is_empty(),
            "a shorthand initializer that also sets `cell` must PASS"
        );

        let read = "fn f() {\n    let cell = grid_cell_id(grid_x, grid_y);\n}\n";
        assert!(
            grid_x_writes_missing_cell(read).is_empty(),
            "`grid_x,` as a function-call ARGUMENT (a read) must not be mistaken for a write"
        );

        let no_cell_struct = "struct NoCell {\n    pub grid_x: i32,\n    pub grid_y: i32,\n}\n";
        let no_cell_use = format!(
            "{no_cell_struct}fn f() -> NoCell {{\n    NoCell {{\n        grid_x,\n        grid_y,\n    }}\n}}\n"
        );
        assert!(
            grid_x_writes_missing_cell(&no_cell_use).is_empty(),
            "a type with no `cell` column must not be flagged for lacking one"
        );
    }

    #[test]
    fn the_scan_catches_a_broken_self_shorthand_initializer() {
        let bad = "struct E {\n    pub grid_x: i32,\n    pub grid_y: i32,\n    pub cell: i64,\n}\n\
                   impl E {\n    fn f() -> Self {\n        Self {\n            grid_x,\n            grid_y,\n        }\n    }\n}\n";
        assert_eq!(
            grid_x_writes_missing_cell(bad).len(),
            1,
            "a broken `Self {{ .. }}` shorthand initializer must be a VIOLATION"
        );

        let good = "struct E {\n    pub grid_x: i32,\n    pub grid_y: i32,\n    pub cell: i64,\n}\n\
                    impl E {\n    fn f() -> Self {\n        Self {\n            grid_x,\n            grid_y,\n            cell,\n        }\n    }\n}\n";
        assert!(
            grid_x_writes_missing_cell(good).is_empty(),
            "a `Self {{ .. }}` shorthand initializer that also sets `cell` must PASS"
        );
    }

    #[test]
    fn the_scan_catches_a_broken_compact_one_line_shorthand() {
        let cell_bearing_struct =
            "struct E {\n    pub grid_x: i32,\n    pub grid_y: i32,\n    pub cell: i64,\n}\n";

        let bad = format!("{cell_bearing_struct}fn f() -> E {{ E {{ grid_x, grid_y }} }}\n");
        assert_eq!(
            grid_x_writes_missing_cell(&bad).len(),
            1,
            "a broken compact one-line shorthand initializer must be a VIOLATION"
        );

        let good = format!("{cell_bearing_struct}fn f() -> E {{ E {{ grid_x, grid_y, cell }} }}\n");
        assert!(
            grid_x_writes_missing_cell(&good).is_empty(),
            "a compact one-line shorthand initializer that also sets `cell` must PASS"
        );
    }
}

#[cfg(test)]
pub(crate) mod grid_address_writes {
    use std::collections::BTreeSet;

    use crate::source_scan::code_only;
    use crate::test_scan::line_of;

    /// Each function derives grid and cell from its row's position, or cell from its grid. A sleeping
    /// patrol is in no cell.
    const PLACEMENT_OPERATIONS: &[(&str, &str)] = &[
        ("module/src/world/placement.rs", "place"),
        ("module/src/world/placement.rs", "sleep_in"),
        ("module/src/corpse.rs", "insert"),
        ("module/src/corpse.rs", "update"),
        ("module/src/spell/tables.rs", "insert"),
        ("module/src/spell/tables.rs", "repair_cell"),
        ("module/src/creatures/tick/mod.rs", "stamp_cell"),
        ("module/src/gameobject.rs", "stamp_cell"),
        ("module/src/debug/instance.rs", "debug_backfill_go_grid"),
        ("module/src/debug/mod.rs", "debug_backfill_cell_ids"),
    ];

    const FIELDS: &[&str] = &[".grid_x", ".grid_y", ".cell"];

    pub(super) fn is_assignment(code: &str, after: usize) -> bool {
        let rest = code[after..].trim_start();
        (rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>"))
            || rest.starts_with("+=")
            || rest.starts_with("-=")
    }

    // `(e.grid_x, e.grid_y) = ...` assigns through its closing parenthesis.
    pub(super) fn is_tuple_assignment(code: &str, after: usize) -> bool {
        let mut depth = 0usize;
        for (offset, c) in code[after..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return is_assignment(code, after + offset + 1),
                ')' => depth -= 1,
                ';' | '{' | '}' => return false,
                _ => {}
            }
        }
        false
    }

    fn enclosing_fn(code: &str, idx: usize) -> Option<&str> {
        let start = code[..idx].rfind("fn ")? + "fn ".len();
        let name = &code[start..];
        let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
        Some(&name[..end])
    }

    fn grid_address_writes(code: &str) -> BTreeSet<(usize, String)> {
        let mut writes = BTreeSet::new();
        for field in FIELDS {
            for (idx, _) in code.match_indices(field) {
                let after = idx + field.len();
                let whole_field = code[after..]
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                if whole_field && (is_assignment(code, after) || is_tuple_assignment(code, after)) {
                    let function = enclosing_fn(code, idx).unwrap_or_default().to_string();
                    writes.insert((line_of(code, idx), function));
                }
            }
        }
        writes
    }

    // A file whose `mod` declaration carries `#[cfg(test)]` holds only test code.
    pub(super) fn is_test_only_file(file: &std::path::Path) -> bool {
        let (Some(stem), Some(dir)) = (file.file_stem().and_then(|s| s.to_str()), file.parent())
        else {
            return false;
        };
        let declaring = [dir.join("mod.rs"), dir.with_extension("rs")];
        let declaration = format!("mod {stem};");
        declaring.iter().any(|parent| {
            std::fs::read_to_string(parent).is_ok_and(|code| {
                code.match_indices(&declaration).any(|(idx, _)| {
                    let before = code[..idx].trim_end();
                    let before = before
                        .strip_suffix("pub(crate)")
                        .or_else(|| before.strip_suffix("pub"))
                        .unwrap_or(before)
                        .trim_end();
                    before.ends_with("#[cfg(test)]")
                })
            })
        })
    }

    fn violations(path: &str, source: &str) -> Vec<String> {
        let code = code_only(source);
        grid_address_writes(&code)
            .into_iter()
            .filter(|(_, function)| {
                !PLACEMENT_OPERATIONS
                    .iter()
                    .any(|(file, allowed)| path.ends_with(file) && function == allowed)
            })
            .map(|(line, function)| format!("{path}:{line} in `{function}`"))
            .collect()
    }

    #[test]
    fn only_placement_operations_write_a_grid_address() {
        let src = crate::test_scan::repo_root().join("module/src");
        let mut found = Vec::new();
        for file in super::character_owned_tripwire::rust_files(&src) {
            let path = file.display().to_string().replace('\\', "/");
            if is_test_only_file(&file) {
                continue;
            }
            let source = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
            found.extend(violations(&path, &source));
        }
        assert!(
            found.is_empty(),
            "only a placement operation writes `grid_x`, `grid_y` and `cell`; call `WorldEntity::place`:\n  {}",
            found.join("\n  ")
        );
    }

    #[test]
    fn the_scan_finds_grid_writes_outside_placement_operations() {
        let source =
            "fn carry(e: &mut E) {\n    e.grid_x = 1;\n    (e.grid_x, e.grid_y) = g;\n    \
                      e.cell = 2;\n}\nfn place(e: &mut E) {\n    e.cell = 3;\n}\n";
        assert_eq!(
            violations("module/src/transport/mod.rs", source),
            [
                "module/src/transport/mod.rs:2 in `carry`",
                "module/src/transport/mod.rs:3 in `carry`",
                "module/src/transport/mod.rs:4 in `carry`",
                "module/src/transport/mod.rs:7 in `place`",
            ]
        );
        assert_eq!(
            violations("module/src/world/placement.rs", source),
            [
                "module/src/world/placement.rs:2 in `carry`",
                "module/src/world/placement.rs:3 in `carry`",
                "module/src/world/placement.rs:4 in `carry`",
            ]
        );
    }

    #[test]
    fn the_scan_ignores_reads_comparisons_tests_and_comments() {
        let source = "fn f(e: &E) -> bool {\n    let cell = e.cell;\n    \
                      let (gx, gy) = (e.grid_x, e.grid_y);\n    // e.cell = 1;\n    \
                      e.cell == cell && e.cell_count >= 0\n}\n\
                      #[cfg(test)]\nmod tests {\n    fn g(e: &mut E) {\n        e.grid_x = 1;\n    }\n}\n";
        assert!(violations("module/src/aoi.rs", source).is_empty());
    }
}

#[cfg(test)]
pub(crate) mod package_name_tripwire {
    use crate::source_scan::files_under;

    /// Each official Package and the lowercase spellings that name it; an ordinary word lists strict forms.
    const OFFICIAL_PACKAGES: &[(&str, &[&str])] = &[
        ("playerbots", &["playerbots"]),
        (
            "dungeons",
            &[
                "packages/dungeons",
                "pkg_dungeons",
                "\"dungeons\"",
                "`dungeons`",
                "dungeons package",
            ],
        ),
    ];

    const CORE_TREES: &[&str] = &["module", "native-host", "crates", "importer"];

    fn is_exempt(rel: &str) -> bool {
        rel == "crates/lyracore-source-scan/src/tripwires.rs"
            || rel.ends_with("_tests.rs")
            || rel.ends_with("/tests.rs")
            || rel.split('/').any(|part| part == "tests")
    }

    fn named_packages(content: &str) -> Vec<(usize, &'static str)> {
        let content = content.to_ascii_lowercase();
        let mut found = Vec::new();
        for (index, line) in content.lines().enumerate() {
            for (name, spellings) in OFFICIAL_PACKAGES {
                if spellings.iter().any(|spelling| line.contains(spelling)) {
                    found.push((index + 1, *name));
                }
            }
        }
        found
    }

    #[test]
    fn core_source_names_no_official_package() {
        let root = crate::test_scan::repo_root();
        let files = CORE_TREES
            .iter()
            .flat_map(|tree| files_under(&root.join(tree), &[], &|_| true));
        let mut found = Vec::new();
        for file in files {
            let rel = file
                .strip_prefix(&root)
                .expect("walked from the repo root")
                .to_string_lossy()
                .replace('\\', "/");
            if is_exempt(&rel) {
                continue;
            }
            let bytes = std::fs::read(&file).expect("readable Core file");
            for (line, name) in named_packages(&String::from_utf8_lossy(&bytes)) {
                found.push(format!("{rel}:{line} names {name}"));
            }
        }
        assert!(
            found.is_empty(),
            "Core source names an official Package; name the capability instead:\n  {}",
            found.join("\n  ")
        );
    }

    #[test]
    fn the_scan_reads_comments_and_native_host_source_but_not_tests() {
        let source = "let x = 1;\n/// a Playerbots brain\nlet t = \"pkg_playerbots_bot\";\n";
        assert_eq!(
            named_packages(source),
            vec![(2, "playerbots"), (3, "playerbots")]
        );
        assert!(!is_exempt("native-host/src/feed.rs"));
        assert!(is_exempt("module/src/group_tests.rs"));
        assert!(is_exempt("module/tests/package_account.rs"));
    }

    #[test]
    fn dungeons_matches_only_its_strict_spellings() {
        let source = "// dungeons are instanced\nconst BOOTSTRAP_DUNGEONS: u8 = 0;\n\
                      // the dungeons Package\nlet p = \"packages/dungeons/src\";\n\
                      let n = \"dungeons\";\nuse crate::pkg_dungeons::x;\n\
                      // the `dungeons` Package\n";
        assert_eq!(
            named_packages(source),
            vec![
                (3, "dungeons"),
                (4, "dungeons"),
                (5, "dungeons"),
                (6, "dungeons"),
                (7, "dungeons")
            ]
        );
    }
}

#[cfg(test)]
mod creature_teardown_architecture_test {
    use super::character_owned_tripwire::{extract_tables, scanned_files};
    use crate::source_scan::code_only;
    use crate::test_scan::repo_root;

    const TEARDOWN: (&str, &str) = (
        "module/src/creatures/tick/lifecycle.rs",
        "despawn_creature_entity",
    );

    /// Each table a creature keeps for its life, and the call path from the teardown to the
    /// function that deletes its row. An empty path means the teardown deletes the row itself.
    pub(super) const CLEARED: &[(&str, &[(&str, &str)])] = &[
        (
            "game_silithus_scene",
            &[("module/src/creatures/silithus.rs", "forget")],
        ),
        (
            "game_romankhan_hits",
            &[("module/src/creatures/silithus.rs", "forget")],
        ),
        (
            "game_saurfang_march",
            &[
                ("module/src/creatures/silithus.rs", "forget"),
                ("module/src/creatures/silithus/march.rs", "forget"),
            ],
        ),
        (
            "game_creature_spline",
            &[("module/src/creatures/tick/mod.rs", "remove")],
        ),
        (
            "game_creature_movement_counter",
            &[(
                "module/src/native/movement_orders.rs",
                "forget_creature_counter",
            )],
        ),
        (
            "game_critter_escape",
            &[("module/src/creatures/tick/critter.rs", "forget")],
        ),
        (
            "game_active_totem",
            &[("module/src/creatures/totem.rs", "forget")],
        ),
        (
            "game_ground_area",
            &[("module/src/world.rs", "end_spells_before_leaving")],
        ),
        (
            "game_pending_spell_impact",
            &[("module/src/world.rs", "end_spells_before_leaving")],
        ),
        (
            "game_aura",
            &[
                ("module/src/spell/tables.rs", "shed_auras"),
                ("module/src/spell/tables.rs", "shed"),
                ("module/src/spell/tables.rs", "shed_in_scope"),
                ("module/src/spell/tables.rs", "delete_row"),
            ],
        ),
        (
            "game_encounter_equip",
            &[("module/src/encounter.rs", "forget_equipment")],
        ),
        (
            "game_world_entity",
            &[
                ("module/src/world/simulation.rs", "delete"),
                ("module/src/world/simulation.rs", "remove_from_world"),
            ],
        ),
        (
            "game_melee_attack",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
                ("module/src/combat/engage.rs", "delete"),
                ("module/src/combat/engage.rs", "stop_attack"),
            ],
        ),
        (
            "game_spell_victim",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
                ("module/src/combat/engage.rs", "delete"),
                ("module/src/combat/engage.rs", "release_spell_victim"),
            ],
        ),
        (
            "game_threat",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
            ],
        ),
        (
            "game_creature_spell_list_state",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
                ("module/src/creatures/spell_list.rs", "end_engagement"),
            ],
        ),
        (
            "game_taunt_lock",
            &[("module/src/threat.rs", "clear_taunt_lock")],
        ),
        (
            "game_creature_damage_origin",
            &[("module/src/loot/tag.rs", "reset_damage")],
        ),
        (
            "game_creature_lethal_damage_floor",
            &[("module/src/combat/damage.rs", "clear_lethal_damage_floor")],
        ),
        (
            "game_creature_ai_relay_arrival",
            &[(
                "module/src/creatures/eventai/relay.rs",
                "cancel_relay_runs_for_source",
            )],
        ),
        (
            "game_creature_ai_relay_run",
            &[
                (
                    "module/src/creatures/eventai/relay.rs",
                    "cancel_relay_runs_for_source",
                ),
                ("module/src/creatures/eventai/relay.rs", "cancel_run_tree"),
            ],
        ),
        (
            "game_creature_presentation",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                (
                    "module/src/creatures/presentation.rs",
                    "clear_eventai_presentation",
                ),
                ("module/src/creatures/presentation.rs", "clear_if"),
            ],
        ),
        (
            "game_creature_relay_temporary_faction",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                (
                    "module/src/creatures/presentation.rs",
                    "clear_eventai_presentation",
                ),
            ],
        ),
        (
            "game_creature_targeted_emote",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/eventai/targeted_emote.rs", "cancel"),
            ],
        ),
        (
            "game_creature_stealth_alert",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/distraction.rs", "clear_alert"),
            ],
        ),
        (
            "game_creature_distraction",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/distraction.rs", "clear"),
            ],
        ),
        (
            "game_creature_ai_movement_intent",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/eventai/movement.rs", "drop_lifecycle"),
                ("module/src/creatures/eventai/movement.rs", "reset_revision"),
            ],
        ),
        (
            "game_creature_script_follow",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/eventai/movement.rs", "drop_lifecycle"),
                ("module/src/creatures/eventai/movement.rs", "stop_follow"),
            ],
        ),
        (
            "game_creature_ai_forced_despawn",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                (
                    "module/src/creatures/eventai/mobility.rs",
                    "drop_forced_despawn",
                ),
            ],
        ),
        (
            "game_creature_ai_returning_home",
            &[(
                "module/src/creatures/eventai/edges.rs",
                "reset_creature_lifecycle",
            )],
        ),
        (
            "game_creature_patrol",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/patrol.rs", "forget"),
            ],
        ),
        (
            "game_creature_ai_rule_state",
            &[(
                "module/src/creatures/eventai/edges.rs",
                "reset_creature_lifecycle",
            )],
        ),
        (
            "game_creature_ai_state",
            &[(
                "module/src/creatures/eventai/edges.rs",
                "reset_creature_lifecycle",
            )],
        ),
        (
            "game_creature_ai_summon_expiry",
            &[(
                "module/src/creatures/eventai/mobility.rs",
                "drop_summon_expiry",
            )],
        ),
        (
            "game_creature_ai_summon_origin",
            &[(
                "module/src/creatures/eventai/mobility.rs",
                "drop_summon_expiry",
            )],
        ),
        (
            "game_creature_group_pursuit",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
                ("module/src/combat/engage.rs", "delete"),
                ("module/src/combat/engage.rs", "stop_attack"),
            ],
        ),
        (
            "game_stratholme_dancer",
            &[("module/src/instance/stratholme/residents.rs", "forget")],
        ),
        (
            "game_alterac_command",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/alterac_command.rs", "forget"),
            ],
        ),
        (
            "game_alterac_troops",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/alterac_troops.rs", "forget"),
            ],
        ),
        (
            "game_death_talon",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/death_talon.rs", "forget"),
            ],
        ),
        (
            "game_naxx_hazard",
            &[("module/src/creatures/naxx_hazards.rs", "forget")],
        ),
        (
            "game_anubisath",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/anubisath.rs", "forget"),
            ],
        ),
        (
            "game_ruins_callback",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/ruins.rs", "forget"),
            ],
        ),
        (
            "game_viscidus",
            &[
                (
                    "module/src/creatures/eventai/edges.rs",
                    "reset_creature_lifecycle",
                ),
                ("module/src/creatures/viscidus.rs", "forget"),
            ],
        ),
        (
            "game_nefarian_call",
            &[("module/src/creatures/nefarian.rs", "forget")],
        ),
        (
            "game_dathrohan",
            &[("module/src/creatures/dathrohan.rs", "forget")],
        ),
        (
            "game_cleaner",
            &[("module/src/creatures/cleaner.rs", "forget")],
        ),
        (
            "game_spirit_shade",
            &[("module/src/creatures/spirit_shade.rs", "forget")],
        ),
        (
            "game_pending_battle_standard",
            &[("module/src/creatures/battle_standards.rs", "forget")],
        ),
        (
            "game_clockwork",
            &[("module/src/creatures/clockwork.rs", "forget")],
        ),
        (
            "game_dark_touched",
            &[("module/src/creatures/dark_touched.rs", "forget")],
        ),
        (
            "game_training_dummy",
            &[("module/src/creatures/training_dummy.rs", "forget")],
        ),
        ("game_maws", &[("module/src/creatures/maws.rs", "forget")]),
        (
            "game_minion_casts",
            &[("module/src/creatures/minion_casts.rs", "forget")],
        ),
        (
            "game_plugger",
            &[("module/src/creatures/plugger.rs", "forget")],
        ),
        (
            "game_wyrmthalak",
            &[("module/src/creatures/wyrmthalak.rs", "forget")],
        ),
        (
            "game_shahram",
            &[("module/src/creatures/shahram.rs", "forget")],
        ),
        (
            "game_havenfire",
            &[("module/src/creatures/havenfire.rs", "forget")],
        ),
        (
            "game_triage",
            &[("module/src/creatures/triage.rs", "forget")],
        ),
        (
            "game_arlokk",
            &[("module/src/creatures/arlokk.rs", "forget")],
        ),
        (
            "game_zulian_prowler",
            &[("module/src/creatures/arlokk.rs", "forget")],
        ),
        (
            "game_venoxis",
            &[("module/src/creatures/venoxis.rs", "forget")],
        ),
        ("game_faulk", &[("module/src/creatures/faulk.rs", "forget")]),
        ("game_doan", &[("module/src/creatures/doan.rs", "forget")]),
        (
            "game_creature_reaction",
            &[("module/src/creatures/u2_e.rs", "forget")],
        ),
        (
            "game_vekniss",
            &[("module/src/creatures/vekniss.rs", "forget")],
        ),
        (
            "game_regional_ai",
            &[("module/src/creatures/regional_ai.rs", "forget")],
        ),
        (
            "game_redpath_reunion",
            &[("module/src/creatures/redpath.rs", "forget")],
        ),
        (
            "game_renataki",
            &[("module/src/creatures/renataki.rs", "forget")],
        ),
        (
            "game_mandokir",
            &[("module/src/creatures/mandokir.rs", "forget")],
        ),
        (
            "game_scarlet_trainee",
            &[("module/src/creatures/scarlet_trainees.rs", "forget")],
        ),
        (
            "game_chained_spirit",
            &[("module/src/creatures/mandokir.rs", "forget")],
        ),
        (
            "game_wing_buffet",
            &[("module/src/creatures/wing_buffet.rs", "forget")],
        ),
        (
            "game_brood_afflictions",
            &[("module/src/creatures/brood_afflictions.rs", "forget")],
        ),
        (
            "game_corrupted_totem",
            &[("module/src/creatures/brood_afflictions.rs", "forget")],
        ),
        (
            "game_unbagwa_event",
            &[("module/src/creatures/unbagwa.rs", "forget")],
        ),
        (
            "game_alzzin_patrol",
            &[("module/src/creatures/u2_d.rs", "forget")],
        ),
        (
            "game_salve_cure",
            &[("module/src/creatures/u2_d.rs", "forget")],
        ),
        (
            "game_quest_release",
            &[("module/src/creatures/quest_releases.rs", "forget")],
        ),
        (
            "game_willey",
            &[("module/src/creatures/willey.rs", "forget")],
        ),
        (
            "game_patrol_member",
            &[("module/src/creatures/u2_b.rs", "forget")],
        ),
        (
            "game_maleki",
            &[("module/src/creatures/maleki.rs", "forget")],
        ),
        (
            "game_bat_rider",
            &[("module/src/creatures/bat_rider.rs", "forget")],
        ),
        (
            "game_affray",
            &[("module/src/creatures/affray.rs", "forget")],
        ),
        (
            "game_darter",
            &[("module/src/creatures/darters.rs", "forget")],
        ),
        (
            "game_solenor",
            &[("module/src/creatures/solenor.rs", "forget")],
        ),
        ("game_smite", &[("module/src/creatures/smite.rs", "forget")]),
        (
            "game_darkshore_follow",
            &[("module/src/creatures/darkshore_follow.rs", "forget")],
        ),
        (
            "game_vaelastrasz",
            &[("module/src/creatures/vaelastrasz.rs", "forget")],
        ),
        (
            "game_blackwing_technician",
            &[("module/src/creatures/blackwing.rs", "forget")],
        ),
        (
            "game_kernobee",
            &[("module/src/creatures/kernobee.rs", "forget")],
        ),
        (
            "game_obsidion_event",
            &[("module/src/creatures/obsidion.rs", "forget")],
        ),
        (
            "game_piznik_defense",
            &[("module/src/creatures/piznik.rs", "forget")],
        ),
        (
            "game_demetria",
            &[("module/src/creatures/demetria.rs", "forget")],
        ),
        (
            "game_onyxia",
            &[("module/src/creatures/onyxia.rs", "forget")],
        ),
        ("game_ouro", &[("module/src/creatures/ouro.rs", "forget")]),
        (
            "game_aq_actor",
            &[("module/src/creatures/aq_actors.rs", "forget")],
        ),
        (
            "game_ouro_mound",
            &[("module/src/creatures/ouro.rs", "forget")],
        ),
        (
            "game_ragnaros_phase",
            &[
                ("module/src/combat/engage.rs", "disengage"),
                ("module/src/combat/engage.rs", "disengage_with_combat_check"),
                ("module/src/creatures/eventai/edges.rs", "on_combat_stop"),
                ("module/src/instance/molten_core/ragnaros.rs", "reset"),
            ],
        ),
        ("game_creature_corpse_timer", &[]),
        ("game_creature_event_mount", &[]),
        ("game_murloc_wave", &[]),
        ("game_uldaman_timer", &[]),
        (
            "game_temple_fight",
            &[("module/src/encounter/dungeons/temple.rs", "forget")],
        ),
        (
            "game_scholomance_phase",
            &[("module/src/encounter/dungeons/scholomance.rs", "forget")],
        ),
        (
            "game_core_hound_revival",
            &[("module/src/instance/molten_core/core_hound.rs", "forget")],
        ),
        (
            "game_creature_gossip_menu_override",
            &[(
                "module/src/creatures/spawn.rs",
                "clear_gossip_menu_override",
            )],
        ),
        (
            "game_live_pet_kind",
            &[("module/src/creatures/hunter_pet.rs", "clear_live_pet_kind")],
        ),
        (
            "game_pet_autocast",
            &[("module/src/creatures/pet_spell.rs", "stop_autocast")],
        ),
        (
            "game_creature_quest_tap",
            &[("module/src/loot/tag.rs", "clear")],
        ),
        (
            "game_creature_quest_tap_member",
            &[("module/src/loot/tag.rs", "clear")],
        ),
        (
            "game_creature_loot_tag_group",
            &[("module/src/loot/tag.rs", "clear")],
        ),
        (
            "game_corpse_kill_group",
            &[("module/src/loot/mod.rs", "reap_corpse_loot_family")],
        ),
        (
            "game_corpse_loot",
            &[
                ("module/src/loot/mod.rs", "reap_corpse_loot_family"),
                ("module/src/loot/mod.rs", "clear_drops"),
            ],
        ),
        (
            "game_loot_quest_slots",
            &[
                ("module/src/loot/mod.rs", "reap_corpse_loot_family"),
                ("module/src/loot/mod.rs", "clear_drops"),
                ("module/src/loot/mod.rs", "remove"),
            ],
        ),
        (
            "game_corpse_loot_eligible",
            &[("module/src/loot/mod.rs", "reap_corpse_loot_family")],
        ),
        (
            "game_creature_wielded_loot",
            &[("module/src/loot/wielded.rs", "forget_wielded_loot")],
        ),
    ];

    const KEPT: &[(&str, &str)] = &[(
        "game_slaughter_abomination",
        "Stratholme retains its selected spawns across evades and respawns until instance teardown",
    ),(
        "game_creature_ai_reset_deferral",
        "death dispatch marker, removed when the dispatch finishes",
    ),(
        "game_creature_spread",
        "the next global pass of the creature cycle deletes it, because the teardown ends its attack",
    ),(
        "game_creature_tick_cell",
        "retired: nothing writes it",
    )];

    fn body<'a>(code: &'a str, function: &str) -> Option<&'a str> {
        let start = code.find(&format!("fn {function}("))?;
        let open = start + code[start..].find('{')?;
        let mut depth = 0usize;
        for (offset, c) in code[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&code[open..open + offset + 1]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn calls(body: &str, function: &str) -> bool {
        body.match_indices(&format!("{function}(")).any(|(at, _)| {
            body[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
    }

    fn function_body(file: &str, function: &str) -> String {
        let code = code_only(
            &std::fs::read_to_string(repo_root().join(file))
                .unwrap_or_else(|e| panic!("cannot read {file}: {e}")),
        );
        body(&code, function)
            .unwrap_or_else(|| panic!("{file} has no fn {function}"))
            .to_string()
    }

    fn creature_keyed(source: &str) -> Vec<String> {
        extract_tables(source)
            .into_iter()
            .filter(|(_, fields, _)| {
                let primary = fields
                    .split_once("#[primary_key]")
                    .and_then(|(_, rest)| rest.split(':').next())
                    .and_then(|field| field.split_whitespace().last());
                matches!(primary, Some("creature_guid" | "pet_guid"))
            })
            .map(|(accessor, _, _)| accessor)
            .collect()
    }

    fn creature_keyed_tables() -> Vec<String> {
        scanned_files()
            .iter()
            .flat_map(|file| {
                creature_keyed(&std::fs::read_to_string(file).expect("readable source"))
            })
            .collect()
    }

    #[test]
    fn despawn_clears_every_row_a_creature_keeps_for_its_life() {
        let teardown = function_body(TEARDOWN.0, TEARDOWN.1);
        let mut missing = Vec::new();
        for (table, path) in CLEARED {
            let mut caller = teardown.clone();
            for (file, function) in path.iter() {
                if !calls(&caller, function) {
                    missing.push(format!("{table}: no call to {function}"));
                }
                caller = function_body(file, function);
            }
            if !caller.contains(&format!("{table}()")) {
                missing.push(format!("{table}: the last step never names the table"));
            }
        }
        assert!(
            missing.is_empty(),
            "despawn_creature_entity lost a creature row: {}",
            missing.join(", ")
        );
    }

    #[test]
    fn every_creature_keyed_table_is_cleared_or_kept_on_purpose() {
        let unlisted: Vec<String> = creature_keyed_tables()
            .into_iter()
            .filter(|table| {
                !CLEARED.iter().any(|(listed, _)| listed == table)
                    && !KEPT.iter().any(|(listed, _)| listed == table)
            })
            .collect();
        assert!(
            unlisted.is_empty(),
            "creature-keyed tables missing from the teardown inventory: {}",
            unlisted.join(", ")
        );
    }

    #[test]
    fn the_scan_finds_creature_keyed_tables_and_skips_others() {
        let source = r#"
            #[table(accessor = game_kept, public)]
            pub struct Kept {
                #[primary_key]
                pub creature_guid: u64,
            }
            #[spacetimedb::table(accessor = game_qualified)]
            struct Qualified {
                #[primary_key]
                creature_guid: u64,
            }
            #[table(accessor = game_other)]
            pub struct Other {
                #[primary_key]
                #[auto_inc]
                pub id: u64,
                pub creature_guid: u64,
            }
            fn teardown(ctx: &ReducerContext) {
                crate::creatures::clear_kept(ctx, guid);
                ctx.db.game_kept().creature_guid().delete(guid);
            }
        "#;
        assert_eq!(creature_keyed(source), ["game_kept", "game_qualified"]);
        let teardown = body(source, "teardown").expect("teardown body");
        assert!(calls(teardown, "clear_kept"));
        assert!(!calls(teardown, "kept"));
        assert!(teardown.contains("game_kept()"));
    }
}

#[cfg(test)]
mod fixture_row_discipline {
    use std::fs;

    use crate::source_scan::{files_under, in_comment};

    fn raw_inserts(source: &str) -> Vec<usize> {
        source
            .to_ascii_lowercase()
            .match_indices("insert into")
            .filter(|(at, _)| !in_comment(source, *at))
            .map(|(at, _)| source[..at].matches('\n').count() + 1)
            .collect()
    }

    #[test]
    fn the_scan_detects_a_planted_insert_and_ignores_comments() {
        let source = "fn seed(shard: &Standalone) {\n    // INSERT INTO game_spell was here\n    \
                      shard.assert_sql(&format!(\"insert into {table} (id) VALUES (1)\"));\n}\n";
        assert_eq!(raw_inserts(source), [3]);
    }

    #[test]
    fn durable_tests_write_fixture_rows_through_the_writer() {
        let tests = crate::test_scan::repo_root().join("module/tests");
        let violations: Vec<String> = files_under(&tests, &[], &|path| {
            path.extension().is_some_and(|extension| extension == "rs")
        })
        .into_iter()
        .flat_map(|path| {
            let source = fs::read_to_string(&path).expect("readable test source");
            raw_inserts(&source)
                .into_iter()
                .map(move |line| format!("{}:{line}", path.display()))
        })
        .collect();
        assert!(
            violations.is_empty(),
            "write fixture rows with Standalone::insert_row, not raw SQL:\n{}",
            violations.join("\n")
        );
    }
}

#[cfg(test)]
mod combat_rows_forget_tripwire {
    use crate::source_scan::code_only;
    use crate::test_scan::repo_root;

    const CTX_WORLD: &str = "module/src/creatures/cycle/ctx.rs";

    /// The `CtxWorld` methods that cannot write melee or threat rows, so they keep `CombatRows`.
    const KEEP_COMBAT_ROWS: &[&str] = &[
        "aim_at_waypoint",
        "commit_back_off",
        "commit_oriented_leg",
        "commit_path",
        "commit_patrol_walk",
        "drop_autocaster",
        "drop_leg",
        "face",
        "halt",
        "hold_idle", // Only changes leg_ends_ms, like a waypoint stay.
        "note_spread",
        "queue_mound_player", // Only changes the target queue in game_ouro_mound.
        "reached_owner",      // Only clears command_follow on game_pet_command.
        "restore",
        "retry_escape_at",
        "set_autocast_due",
        "start_running", // Only changes WALK_MODE and broadcasts the gait.
        "stopped",       // Only advances CreatureSpread.next_leash_ms on the local copy.
        "store_list_timers",
        "teleport_facing",
        "try_wander_step", // Starts a leg with no previous leg and writes a pause without a script.
        "turn",            // Only changes orientation, like face without a spline.
        "watch_autocast",
    ];

    /// Each `&mut self` method, with whether its body calls `combat_rows.forget()`.
    fn mut_self_methods(source: &str) -> Vec<(String, bool)> {
        let code = code_only(source);
        let mut methods = Vec::new();
        for (at, _) in code.match_indices("fn ") {
            let rest = &code[at + 3..];
            let Some(open_paren) = rest.find('(') else {
                continue;
            };
            let name = rest[..open_paren].trim();
            let params = rest[open_paren + 1..].trim_start();
            if !params.starts_with("&mut self") || name.contains(char::is_whitespace) {
                continue;
            }
            let Some(open_brace) = rest.find('{') else {
                continue;
            };
            if rest[..open_brace].contains(';') {
                continue;
            }
            let mut depth = 0usize;
            let mut close = rest.len();
            for (offset, character) in rest[open_brace..].char_indices() {
                match character {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            close = open_brace + offset;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let forgets = rest[open_brace..close].contains("combat_rows.forget()");
            methods.push((name.to_string(), forgets));
        }
        methods
    }

    fn violations(source: &str) -> Vec<String> {
        mut_self_methods(source)
            .into_iter()
            .filter(|(name, forgets)| !forgets && !KEEP_COMBAT_ROWS.contains(&name.as_str()))
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn the_scan_flags_a_mut_method_that_neither_forgets_nor_keeps_the_rows() {
        let source = "impl S for CtxWorld<'_> {\n    \
                      fn retarget(&mut self, guid: u64) {\n        \
                      // self.combat_rows.forget();\n        write(guid);\n    }\n    \
                      fn evade(&mut self, guid: u64) {\n        \
                      self.combat_rows.forget();\n        if guid > 0 { evade(guid); }\n    }\n    \
                      fn face(&mut self, guid: u64) { turn(guid); }\n    \
                      fn casting(&self, guid: u64) -> bool { false }\n}\n\
                      #[cfg(test)]\nmod tests {\n    \
                      fn helper(&mut self) { write(0); }\n}\n";
        assert_eq!(violations(source), vec!["retarget".to_string()]);
    }

    #[test]
    fn every_ctx_world_mut_method_forgets_the_combat_rows_or_cannot_write_them() {
        let source = std::fs::read_to_string(repo_root().join(CTX_WORLD))
            .unwrap_or_else(|e| panic!("cannot read {CTX_WORLD}: {e}"));
        let methods = mut_self_methods(&source);
        assert!(
            violations(&source).is_empty(),
            "{CTX_WORLD}: these `&mut self` methods must call `self.combat_rows.forget()` or join \
             KEEP_COMBAT_ROWS: {:?}",
            violations(&source)
        );
        let stale: Vec<_> = KEEP_COMBAT_ROWS
            .iter()
            .filter(|kept| {
                !methods
                    .iter()
                    .any(|(name, forgets)| name == *kept && !forgets)
            })
            .collect();
        assert!(
            stale.is_empty(),
            "KEEP_COMBAT_ROWS names methods that are gone or now forget: {stale:?}"
        );
    }
}

#[cfg(test)]
mod retired_owner_identity_tripwire {
    use crate::source_scan::code_only;

    /// `owner_identity` and the columns that copied it; docs/schema.md#1-conventions lists them.
    const RETIRED_FIELDS: &[&str] = &[
        "owner_identity",
        "recipient_identity",
        "reply_identity",
        "target_identity",
    ];
    const RETIRED_VALUE: &str = "crate::tables::RETIRED_OWNER_IDENTITY";

    const WHITELIST: &[(&str, usize, &str)] = &[
        ("module/src/native/debug.rs", 2, "the conformance connection's owner_identity is the fixture Account's login identity, not the retired column"),
        ("module/src/transfer/legacy_item_rows.rs", 2, "the legacy Escrow row shapes declare the column so persisted bytes still decode"),
    ];

    fn is_exempt(rel: &str) -> bool {
        rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs")
    }

    fn is_allowed(code: &str, start: usize, field: &str) -> bool {
        let line_start = code[..start].rfind('\n').map_or(0, |i| i + 1);
        let declared_public = code[line_start..start].trim() == "pub";
        let Some(value) = code[start + field.len()..].trim_start().strip_prefix(':') else {
            return false;
        };
        let value = value.trim_start();
        let value = value[..value.find([',', '\n', '}']).unwrap_or(value.len())].trim();
        let declares = value == "Identity" || value == "spacetimedb::Identity";
        value == RETIRED_VALUE || declared_public && declares
    }

    fn uses(content: &str) -> Vec<usize> {
        let code = code_only(content);
        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let mut lines: Vec<usize> = RETIRED_FIELDS
            .iter()
            .flat_map(|field| {
                code.match_indices(field)
                    .filter(|&(start, _)| {
                        !is_word(code[..start].chars().next_back())
                            && !is_word(code[start + field.len()..].chars().next())
                            && !is_allowed(&code, start, field)
                    })
                    .map(|(start, _)| crate::test_scan::line_of(&code, start))
            })
            .collect();
        lines.sort_unstable();
        lines
    }

    #[test]
    fn the_scan_flags_reads_and_other_values_but_not_the_retired_write() {
        let source = "pub struct Row {\n    pub owner_identity: Identity,\n}\n\
                      fn f(row: Row) {\n    let a = row.owner_identity;\n    \
                      Row { owner_identity: crate::tables::RETIRED_OWNER_IDENTITY };\n    \
                      Row { owner_identity: Identity::ZERO };\n    Row { owner_identity };\n    \
                      // row.owner_identity\n}\nfn g(owner_identity: Identity) {}\n\
                      #[cfg(test)]\nmod tests {\n    fn h(row: Row) { let _ = row.owner_identity; }\n}\n";
        assert_eq!(uses(source), vec![5, 7, 8, 11]);
    }

    #[test]
    fn the_scan_covers_the_copy_columns_and_refuses_a_local_constant() {
        let source = "const RETIRED_OWNER_IDENTITY: Identity = Identity::ZERO;\n\
                      fn f(event: Event) {\n    \
                      Event { recipient_identity: crate::tables::RETIRED_OWNER_IDENTITY };\n    \
                      Event { recipient_identity: RETIRED_OWNER_IDENTITY };\n    \
                      let a = event.reply_identity;\n    let b = event.target_identity;\n\
                      }\n#[table(accessor = t, index(accessor = r, btree(columns = [recipient_identity])))]\n";
        assert_eq!(uses(source), vec![4, 5, 6, 8]);
    }

    #[test]
    fn nothing_reads_the_retired_owner_identity() {
        let root = crate::test_scan::repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            if is_exempt(&rel) {
                continue;
            }
            let content =
                std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {rel}: {e}"));
            let found = uses(&content);
            let allowed = WHITELIST
                .iter()
                .find(|(path, _, _)| *path == rel)
                .map_or(0, |(_, count, _)| *count);
            if found.len() != allowed {
                violations.push(format!(
                    "{rel}: {} use(s) of a retired Identity column (allowed {allowed}) at line(s) {found:?}",
                    found.len()
                ));
            }
        }
        assert!(
            violations.is_empty(),
            "{RETIRED_FIELDS:?} are retired columns (docs/schema.md#1-conventions): write {RETIRED_VALUE} and read nothing from them:\n  {}",
            violations.join("\n  ")
        );
    }
}

// Clippy refuses `WorldEntity`'s pose columns; this keeps the ways around it to listed files.
#[cfg(test)]
mod stored_position_tripwire {
    use crate::source_scan::code_only;
    use crate::test_scan::repo_root;

    #[rustfmt::skip]
    const STORED_POSITION_READERS: &[(&str, usize, &str)] = &[
        ("module/src/aoi.rs", 1, "AOI grants from the stored cell"),
        ("module/src/character.rs", 1, "a Character's saved position is its stored position"),
        ("module/src/combat/swing.rs", 1, "chase change detection compares the last received movement sample before spline lookup"),
        ("module/src/compact/body.rs", 1, "a compact body copies the stored pose, and its leg says where the unit is"),
        ("module/src/creatures/aq_actors.rs", 1, "the encounter restores the spawn facing after combat"),
        ("module/src/creatures/cycle/ctx/instance_target.rs", 1, "the guardian slot belongs to the room of its spawn"),
        ("module/src/creatures/cycle/ctx.rs", 6, "player extrapolation, grid origins, missing tangents, stationary peers and stale navigation use the recorded pose"),
        ("module/src/creatures/herd.rs", 1, "a written row carries the stored position, and only that tells whether it is still at home"),
        ("module/src/creatures/leg.rs", 1, "the leg writer moves its mover's stored position to where each leg starts"),
        ("module/src/creatures/patrol_sleep.rs", 2, "a sleeping patrol without a timetable stands where it fell asleep"),
        ("module/src/creatures/spawn.rs", 1, "a spawn places the row it inserts"),
        ("module/src/creatures/tick/mod.rs", 1, "cells wake by the stored positions of Characters"),
        ("module/src/debug/mod.rs", 1, "debug reducers report and stage stored rows"),
        ("module/src/exploration.rs", 1, "a debug reducer stands the unit at a point"),
        ("module/src/go_collider_fixture.rs", 1, "debug fixtures stage stored rows"),
        ("module/src/helpers.rs", 2, "the debug `nearest_entity` compares stored rows"),
        ("module/src/lib.rs", 1, "tests stage and assert stored positions"),
        ("module/src/loot/tag.rs", 1, "a debug fixture moves its unit along x"),
        ("module/src/native/creature.rs", 1, "CREATE before the first spline update keeps the launch facing"),
        ("module/src/native/taxi.rs", 1, "a taxi correction sends the flyer's stored position"),
        ("module/src/native/teleport.rs", 2, "a teleport's origin and acknowledgement are the Character's stored position"),
        ("module/src/native/transport.rs", 1, "a passenger's movement carries its stored position"),
        ("module/src/native/visibility.rs", 1, "a pet turn sends the explicit heading even during a spline"),
        ("module/src/native/world.rs", 1, "a dead Character's echoed movement holds its stored position"),
        ("module/src/quest/fixtures.rs", 1, "debug fixtures stage stored rows"),
        ("module/src/rest.rs", 1, "a debug reducer stands the unit at a point"),
        ("module/src/taxi.rs", 6, "a taxi flight writes and reads its flyer's stored position"),
        ("module/src/transport/mod.rs", 1, "a passenger holds its stored position until the crossing reducer changes maps"),
        ("module/src/world.rs", 1, "the world module owns the stored position"),
        ("module/src/world/position.rs", 1, "`world::position` falls back to the stored position"),
    ];

    const POSE_COLUMNS: [&str; 4] = ["x", "y", "z", "orientation"];

    // Lint groups that contain `clippy::disallowed_fields`, or every lint.
    const BROAD_LINTS: [&str; 3] = ["clippy::all", "clippy::style", "warnings"];

    // Generated by `scripts/idc-bindings.py`: peer reducer bindings that name no `WorldEntity`.
    const GENERATED_BINDINGS: &str = "module/src/remote_bindings/peer/mod.rs";

    fn compact_code(source: &str) -> String {
        code_only(source)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    }

    fn stored_position_reads(source: &str) -> usize {
        let code = compact_code(source);
        code.matches("Position::stored(").count() + code.matches("disallowed_fields").count()
    }

    /// The broad lints an `allow` or `expect` names, which would silence the stored-column lint.
    fn broad_lint_levels(source: &str) -> Vec<&'static str> {
        let code = compact_code(source);
        let mut found = Vec::new();
        for level in ["allow(", "expect("] {
            for (at, _) in code.match_indices(level) {
                let names = &code[at + level.len()..];
                let names = &names[..names.find(')').unwrap_or(names.len())];
                found.extend(
                    BROAD_LINTS
                        .into_iter()
                        .filter(|lint| names.split(',').any(|name| name == *lint)),
                );
            }
        }
        found
    }

    fn module_files() -> Vec<(String, String)> {
        let root = repo_root();
        super::character_owned_tripwire::rust_files(&root.join("module/src"))
            .into_iter()
            .map(|file| {
                let rel = file
                    .strip_prefix(&root)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/");
                let source = std::fs::read_to_string(&file)
                    .unwrap_or_else(|error| panic!("cannot read {rel}: {error}"));
                (rel, source)
            })
            .collect()
    }

    #[test]
    fn the_scan_counts_a_lint_listed_with_others_and_finds_broad_allows() {
        let source = "#[allow(dead_code, clippy::disallowed_fields)]\nfn f() {}\n\
                      #[allow(clippy::style)]\nfn g() {}\n\
                      #[expect(unused, warnings)]\nfn h() {}\n\
                      #[allow(clippy::all_targets_ok)]\nfn i() {}\n";
        assert_eq!(stored_position_reads(source), 1);
        assert_eq!(broad_lint_levels(source), ["clippy::style", "warnings"]);
    }

    #[test]
    fn no_module_file_allows_a_lint_group_that_silences_the_stored_column_lint() {
        let files = module_files();
        assert!(
            files
                .iter()
                .any(|(rel, source)| rel == GENERATED_BINDINGS && !source.contains("WorldEntity")),
            "{GENERATED_BINDINGS} is exempt only while it exists and names no WorldEntity"
        );
        let found: Vec<String> = files
            .into_iter()
            .filter(|(rel, _)| rel != GENERATED_BINDINGS)
            .flat_map(|(rel, source)| {
                broad_lint_levels(&source)
                    .into_iter()
                    .map(move |lint| format!("{rel}: {lint}"))
            })
            .collect();
        assert!(
            found.is_empty(),
            "a broad lint level silences `clippy::disallowed_fields`:\n  {}\nAllow the one lint \
             you mean instead.",
            found.join("\n  ")
        );
    }

    #[test]
    fn the_scan_counts_stored_reads_and_exemptions_but_not_comments_or_tests() {
        let source = "fn f(unit: &WorldEntity) {\n    \
                      let at = Position::stored(unit);\n    \
                      // let at = Position::stored(unit);\n}\n\
                      #[expect(\n    clippy::disallowed_fields,\n    reason = \"why\"\n)]\n\
                      fn g() {}\n\
                      #[cfg(test)]\nmod tests {\n    \
                      fn h(unit: &WorldEntity) { Position::stored(unit); }\n}\n";
        assert_eq!(stored_position_reads(source), 2);
    }

    #[test]
    fn clippy_refuses_every_stored_pose_column() {
        let config = std::fs::read_to_string(repo_root().join("clippy.toml"))
            .expect("the workspace has a clippy.toml");
        for column in POSE_COLUMNS {
            let path = format!("\"lyracore_module::world::WorldEntity::{column}\"");
            assert!(
                config.contains(&path),
                "clippy.toml must list {path} under disallowed-fields"
            );
        }
    }

    #[test]
    fn only_listed_files_read_the_stored_position() {
        let mut violations = Vec::new();
        for (rel, source) in module_files() {
            let found = stored_position_reads(&source);
            let allowed = STORED_POSITION_READERS
                .iter()
                .find(|(path, _, _)| *path == rel)
                .map_or(0, |(_, budget, _)| *budget);
            if found != allowed {
                violations.push(format!("{rel}: {found} stored reads, budget {allowed}"));
            }
        }
        assert!(
            violations.is_empty(),
            "stored-position reads differ from STORED_POSITION_READERS:\n  {}\nRead where a unit is \
             with `world::position`. A read that means the stored position goes in the list with \
             its reason.",
            violations.join("\n  ")
        );
    }
}

#[cfg(test)]
mod outbox_ceiling_architecture_test {
    use crate::test_scan::repo_root;

    // Files that insert into an outbox directly, with the bound that keeps each row small.
    const RAW_OUTBOX_INSERTS: &[(&str, usize, &str)] = &[(
        "module/src/native/peer_call/fixture.rs",
        8,
        "debug reducers of the Package test fixture queue raw calls, reports and snapshots on disposable Shards",
    )];

    fn outbox_accessors(content: &str) -> Vec<String> {
        let code = super::character_owned_tripwire::table_code(content);
        let mut accessors = Vec::new();
        for (start, open) in code.match_indices("#[table(") {
            let rest = &code[start + open.len()..];
            let attributes = &rest[..rest.find(")]").expect("a table attribute closes")];
            if !attributes.contains("outbox(") {
                continue;
            }
            let name = attributes
                .split("accessor")
                .nth(1)
                .and_then(|after| after.split('=').nth(1))
                .map(|after| {
                    after
                        .trim_start()
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect::<String>()
                })
                .expect("an outbox table names its accessor");
            accessors.push(name);
        }
        accessors
    }

    fn census() -> Vec<&'static str> {
        let mut accessors: Vec<&'static str> = super::character_owned_tripwire::scanned_files()
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok())
            .flat_map(|content| outbox_accessors(&content))
            .map(|name| &*Box::leak(name.into_boxed_str()))
            .collect();
        accessors.sort_unstable();
        accessors.dedup();
        accessors
    }

    fn inserts(content: &str, accessors: &[&'static str]) -> Vec<(usize, &'static str)> {
        crate::test_scan::raw_table_reads(content, accessors, |code, after| {
            let tail: String = code[after..]
                .chars()
                .take(32)
                .filter(|c| !c.is_whitespace())
                .collect();
            tail.starts_with(".insert(") || tail.starts_with(".try_insert(")
        })
    }

    #[test]
    fn the_census_finds_outbox_tables_by_their_attribute() {
        let source =
            "#[table(accessor = game_hello, outbox(remote::idc_hello))]\nstruct Hello {}\n\
            #[spacetimedb::table(accessor = game_path, outbox(remote::idc_path))]\nstruct Path {}\n\
            #[table(accessor = game_local)]\nstruct Local {}\n\
            // #[table(accessor = game_commented, outbox(remote::idc_x))]\n";
        assert_eq!(outbox_accessors(source), ["game_hello", "game_path"]);
        let accessors = census();
        for known in [
            "game_native_transfer",
            "game_peer_call",
            "game_mail_forward",
        ] {
            assert!(
                accessors.contains(&known),
                "{known} is missing from {accessors:?}"
            );
        }
    }

    #[test]
    fn the_scan_finds_direct_and_bound_inserts_but_not_queued_rows_or_comments() {
        let source = "fn f(ctx: &ReducerContext) {
    ctx.db.game_hello().insert(Hello { id: 0 });
    ctx.db
        .game_hello()
        .try_insert(Hello { id: 0 });
    crate::peer::queue(ctx.db.game_hello(), Hello { id: 0 })?;
    // ctx.db.game_hello().insert(Hello { id: 0 });
    ctx.db.game_hello().iter().count();
}
fn g(ctx: &ReducerContext) {
    let hellos = ctx.db.game_hello();
    hellos.insert(Hello { id: 0 });
}";
        assert_eq!(
            inserts(source, &["game_hello"]),
            [(2, "game_hello"), (4, "game_hello"), (12, "game_hello")]
        );
    }

    #[test]
    fn every_outbox_insert_goes_through_the_message_ceiling() {
        let accessors = census();
        let root = repo_root();
        let mut violations = Vec::new();
        for file in super::character_owned_tripwire::scanned_files() {
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let content = std::fs::read_to_string(&file).expect("a scanned file reads");
            let found = inserts(&content, &accessors);
            let allowed = RAW_OUTBOX_INSERTS
                .iter()
                .find(|(path, _, _)| *path == rel)
                .map_or(0, |(_, budget, _)| *budget);
            if found.len() != allowed {
                violations.push(format!("{rel}: {found:?}, budget {allowed}"));
            }
        }
        assert!(
            violations.is_empty(),
            "outbox inserts differ from RAW_OUTBOX_INSERTS:\n  {}\nQueue a message to a Peer Shard \
             with `crate::peer::queue`, which refuses a row over the Message Ceiling. Read \
             `docs/danger-zones.md#peer-message-ceiling`.",
            violations.join("\n  ")
        );
    }
}

#[cfg(test)]
mod aura_relay_architecture_test {
    use crate::source_scan::code_only;

    const AURA_WRITERS: &str = "module/src/spell/tables.rs";
    /// The only functions that write `game_aura`; each hands every write to the Relay.
    const WRITERS: &[&str] = &["insert_from_item", "update", "delete_row"];
    const RELAY: &str = "native::aura::changed(";

    struct Function {
        name: String,
        lines: std::ops::RangeInclusive<usize>,
        relays: bool,
    }

    fn functions(code: &str) -> Vec<Function> {
        let mut functions = Vec::new();
        for (at, _) in code.match_indices("fn ") {
            let named = code[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            let Some(open) = code[at..].find('{').map(|offset| at + offset) else {
                continue;
            };
            if !named || code[at..open].contains(';') {
                continue;
            }
            let name: String = code[at + 3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let mut depth = 0usize;
            for (offset, c) in code[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            let body = &code[open..open + offset];
                            functions.push(Function {
                                name,
                                lines: crate::test_scan::line_of(code, at)
                                    ..=crate::test_scan::line_of(code, open + offset),
                                relays: body.contains(RELAY),
                            });
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        functions
    }

    /// The lines of `game_aura` writes outside a listed writer, or in a writer that never relays.
    fn unrelayed_writes(source: &str) -> Vec<usize> {
        let functions = functions(&code_only(source));
        crate::test_scan::raw_table_reads(source, &["game_aura"], super::writes_row)
            .into_iter()
            .map(|(line, _)| line)
            .filter(|line| {
                functions
                    .iter()
                    .filter(|function| function.lines.contains(line))
                    .max_by_key(|function| *function.lines.start())
                    .is_none_or(|function| {
                        !WRITERS.contains(&function.name.as_str()) || !function.relays
                    })
            })
            .collect()
    }

    #[test]
    fn the_scan_detects_an_aura_write_that_skips_the_relay() {
        let source = r#"
            fn insert_from_item(ctx: &ReducerContext, row: Aura) {
                let aura = ctx.db.game_aura().insert(row);
                crate::native::aura::changed(ctx, None, Some(&aura));
            }
            fn update(ctx: &ReducerContext, row: Aura) {
                let auras = ctx.db.game_aura();
                auras.id().update(row);
                // crate::native::aura::changed(ctx, None, None);
            }
            fn delete_row(ctx: &ReducerContext, row: Aura) {
                ctx.db.game_aura().delete(row);
            }
            fn branches(ctx: &ReducerContext, row: Aura, relay: bool) {
                if relay {
                    crate::native::aura::changed(ctx, None, Some(&row));
                } else {
                    ctx.db.game_aura().by_target().delete(row.target_guid);
                }
            }
            fn hands_on(ctx: &ReducerContext) {
                clear(ctx.db.game_aura());
            }
            #[cfg(test)]
            fn fixture(ctx: &ReducerContext, row: Aura) {
                ctx.db.game_aura().insert(row);
            }
        "#;
        assert_eq!(unrelayed_writes(source), [8, 12, 18, 22]);
    }

    #[test]
    fn every_aura_write_reaches_the_scope_aware_relay() {
        let source = std::fs::read_to_string(crate::test_scan::repo_root().join(AURA_WRITERS))
            .expect("readable Aura writers");
        let unrelayed = unrelayed_writes(&source);
        assert!(
            unrelayed.is_empty(),
            "{AURA_WRITERS} writes game_aura at lines {unrelayed:?} outside {WRITERS:?} or \
             without `{RELAY}`; docs/architecture.md#aura-relay"
        );
    }
}

#[cfg(test)]
mod character_save_architecture_test {
    use super::grid_address_writes::{is_assignment, is_test_only_file, is_tuple_assignment};
    use crate::source_scan::code_only;
    use crate::test_scan::repo_root;
    use std::collections::BTreeSet;

    const SAVE: (&str, &str) = ("module/src/character.rs", "store_entity");

    /// The other functions that write a column of [`SAVE`], and why the row stays a state that the
    /// Character was in. The scan reads one Module function at a time, so it sees neither a Package
    /// nor a row that a function changes and leaves to its caller, as
    /// `native::world::redirect_login` and `pvp::save` do.
    const WRITERS: &[(&str, &str, &str)] = &[
        (
            "module/src/actor.rs",
            "restore_sessionless_body",
            ENDS_WITH_THE_SAVE,
        ),
        (
            "module/src/battleground/battle.rs",
            "rest_at_return_point",
            NO_UNIT,
        ),
        (
            "module/src/character.rs",
            "apply_player_login",
            ENDS_WITH_THE_SAVE,
        ),
        ("module/src/character.rs", "recall_to_home", NO_UNIT),
        (
            "module/src/character.rs",
            "remove_loading_character",
            NO_UNIT,
        ),
        (
            "module/src/character.rs",
            "save_dungeon_exit",
            MOVES_THE_SAVED,
        ),
        (
            "module/src/debug/instance.rs",
            "debug_stage_instance_removal_fixture",
            FIXTURE,
        ),
        (
            "module/src/debug/meeting_stone.rs",
            "debug_stage_meeting_stone_character",
            FIXTURE,
        ),
        ("module/src/debug/mod.rs", "debug_set_money", FIXTURE),
        ("module/src/ghost.rs", "resurrect_saved", NO_UNIT),
        (
            "module/src/ghost.rs",
            "save_deferred_graveyard",
            MOVES_THE_SAVED,
        ),
        (
            "module/src/gm.rs",
            "revoke_character_state",
            ENDS_WITH_THE_SAVE,
        ),
        ("module/src/helpers.rs", "credit_purse", NO_UNIT),
        (
            "module/src/native/instance_shard.rs",
            "return_from_reaped",
            NO_UNIT,
        ),
        (
            "module/src/native/realm_auction.rs",
            "debit_stored",
            FIXTURE,
        ),
        ("module/src/native/teleport.rs", "restore_origin", NO_UNIT),
        ("module/src/native/teleport.rs", "turn_back", NO_UNIT),
        (
            "module/src/native/transfer.rs",
            "begin_character",
            MOVES_THE_SAVED,
        ),
        (
            "module/src/native/transfer.rs",
            "clear_pending_playtest",
            NO_UNIT,
        ),
        (
            "module/src/operator_content/characters.rs",
            "operator_teleport_character",
            NO_UNIT,
        ),
        (
            "module/src/stats.rs",
            "set_character_level",
            ENDS_WITH_THE_SAVE,
        ),
        ("module/src/transfer/mod.rs", "import_character", NO_UNIT),
        ("module/src/world.rs", "relocate", MOVES_THE_SAVED),
    ];
    const NO_UNIT: &str = "the Character has no unit, so the row is all there is of it";
    const ENDS_WITH_THE_SAVE: &str = "its transaction saves the unit afterwards";
    const MOVES_THE_SAVED: &str = "the departure in its transaction saved the unit, which is gone";
    const FIXTURE: &str = "it exists only in builds with debug_reducers";

    fn names(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    fn word_at(code: &str) -> &str {
        &code[..code.find(|c| !names(c)).unwrap_or(code.len())]
    }

    /// Every function with its body. An array type in a signature holds a `;` of its own.
    fn functions(code: &str) -> Vec<(&str, &str)> {
        let mut found = Vec::new();
        for (at, _) in code.match_indices("fn ") {
            if code[..at].ends_with(names) {
                continue;
            }
            let signature = &code[at + "fn ".len()..];
            let (mut nested, mut open, mut braces) = (0, None, 0);
            for (offset, c) in signature.char_indices() {
                match (c, open) {
                    ('(' | '[', None) => nested += 1,
                    (')' | ']', None) => nested -= 1,
                    (';', None) if nested == 0 => break,
                    ('{', _) => {
                        open.get_or_insert(offset);
                        braces += 1;
                    }
                    ('}', Some(start)) => {
                        braces -= 1;
                        if braces == 0 {
                            found.push((word_at(signature), &signature[start..offset]));
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        found
    }

    fn assigns(body: &str, row: &str, column: &str) -> bool {
        let field = format!("{row}.{column}");
        body.match_indices(&field).any(|(at, _)| {
            let after = at + field.len();
            !body[..at].ends_with(|c| names(c) || c == '.')
                && !body[after..].starts_with(names)
                && (is_assignment(body, after) || is_tuple_assignment(body, after))
        })
    }

    /// The columns that the save copies from the unit or stamps with it.
    fn saved_columns() -> BTreeSet<String> {
        let (file, save) = SAVE;
        let source = std::fs::read_to_string(repo_root().join(file)).expect("readable save");
        let code = code_only(&source);
        let (_, body) = functions(&code)
            .into_iter()
            .find(|(name, _)| *name == save)
            .expect("the save is a function");
        body.match_indices("c.")
            .filter(|(at, _)| !body[..*at].ends_with(|c| names(c) || c == '.'))
            .map(|(at, _)| word_at(&body[at + 2..]))
            .filter(|column| assigns(body, "c", column))
            .map(String::from)
            .collect()
    }

    fn partial_writers(source: &str, saved: &BTreeSet<String>) -> Vec<String> {
        let code = code_only(source);
        functions(&code)
            .into_iter()
            .filter(|(_, body)| body.contains("game_character()"))
            .filter(|(_, body)| {
                body.split(".update(").skip(1).any(|argument| {
                    let row = word_at(argument);
                    !row.is_empty()
                        && (body.contains(&format!("{row}.relocate("))
                            || saved.iter().any(|column| assigns(body, row, column)))
                })
            })
            .map(|(name, _)| name.to_string())
            .collect()
    }

    #[test]
    fn the_scan_finds_the_columns_of_the_save() {
        let saved = saved_columns();
        for column in [
            "map_id",
            "x",
            "health",
            "power",
            "money",
            "resting",
            "zone_id",
            "saved_at_micros",
        ] {
            assert!(saved.contains(column), "{column} is not in {saved:?}");
        }
        for column in ["rested_xp", "home_map", "name"] {
            assert!(!saved.contains(column), "the unit does not hold {column}");
        }
    }

    #[test]
    fn the_scan_finds_a_partial_write_and_ignores_reads_comments_and_other_columns() {
        let source = r#"
            fn lands(ctx: &ReducerContext, [x, y]: [f32; 2]) {
                let chars = ctx.db.game_character();
                if let Some(mut c) = chars.guid().find(1) {
                    c.x = x;
                    chars.guid().update(c);
                }
            }
            fn pays(ctx: &ReducerContext, mut character: Character) {
                character.money -= 5;
                ctx.db.game_character().guid().update(character);
            }
            fn seats(ctx: &ReducerContext, mut c: Character) {
                (c.x, c.y) = (1.0, 2.0);
                ctx.db.game_character().guid().update(c);
            }
            fn moves(ctx: &ReducerContext, mut character: Character) {
                character.relocate(home);
                ctx.db.game_character().guid().update(character);
            }
            fn renames(ctx: &ReducerContext, mut character: Character) {
                // character.money = 0;
                if character.money == 0 {
                    character.name = character.money.to_string();
                }
                ctx.db.game_character().guid().update(character);
            }
            fn walks(ctx: &ReducerContext, mut unit: WorldEntity) {
                let owner = ctx.db.game_character().guid().find(unit.guid);
                unit.x = 1.0;
                unit.update(ctx);
            }
            #[cfg(test)]
            fn fixture(ctx: &ReducerContext, mut c: Character) {
                c.money = 1;
                ctx.db.game_character().guid().update(c);
            }
        "#;
        assert_eq!(
            partial_writers(source, &saved_columns()),
            ["lands", "pays", "seats", "moves"]
        );
    }

    #[test]
    fn only_the_save_copies_a_part_of_a_unit_to_its_character() {
        let saved = saved_columns();
        let mut found = BTreeSet::new();
        let root = repo_root();
        for file in super::character_owned_tripwire::rust_files(&root.join("module/src")) {
            if is_test_only_file(&file) {
                continue;
            }
            let path = file
                .strip_prefix(&root)
                .expect("a Module source file")
                .display()
                .to_string()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&file).expect("readable Module source");
            for function in partial_writers(&source, &saved) {
                if (path.as_str(), function.as_str()) != SAVE {
                    found.insert((path.clone(), function));
                }
            }
        }
        let listed: BTreeSet<_> = WRITERS
            .iter()
            .map(|(file, function, _)| (file.to_string(), function.to_string()))
            .collect();
        let new: Vec<_> = found.difference(&listed).collect();
        assert!(
            new.is_empty(),
            "a part of a unit beside older columns is a Character that never existed (ADR 0013 \
             section 6). Write the unit and call `character::checkpoint_entity`: {new:?}"
        );
        let stale: Vec<_> = listed.difference(&found).collect();
        assert!(stale.is_empty(), "no longer partial writers: {stale:?}");
    }

    #[test]
    fn no_character_is_created_without_the_time_of_its_save() {
        for file in super::character_owned_tripwire::rust_files(&repo_root().join("module/src")) {
            let source = std::fs::read_to_string(&file).expect("readable Module source");
            assert!(
                !source.contains("saved_at_micros: 0"),
                "{} creates a Character whose restart would count from 1970",
                file.display()
            );
        }
    }
}

#[cfg(test)]
mod restart_table_architecture_test {
    use std::collections::{BTreeMap, BTreeSet};

    use super::character_owned_tripwire::{extract_tables, scanned_files};
    use super::creature_teardown_architecture_test::CLEARED;
    use crate::restart_tables::{Group, KEPT, SETTLED, VOLATILE};

    const LISTS: [(&str, &[Group]); 3] =
        [("VOLATILE", VOLATILE), ("SETTLED", SETTLED), ("KEPT", KEPT)];

    /// Each declared table and the code of its fields.
    fn tables(source: &str) -> BTreeMap<String, String> {
        extract_tables(source)
            .into_iter()
            .map(|(table, fields, _)| (table, fields))
            .collect()
    }

    fn sources() -> impl Iterator<Item = String> {
        let files = scanned_files().into_iter();
        files.map(|file| {
            std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()))
        })
    }

    /// Every table of Core. A Package settles its own tables at a restart, so no list names one.
    fn declared() -> BTreeMap<String, String> {
        sources()
            .flat_map(|source| tables(&source))
            .filter(|(table, _)| !table.starts_with("pkg_"))
            .collect()
    }

    /// The accessor and the stored name of each table that declares both.
    fn stored_names(source: &str) -> BTreeSet<(String, String)> {
        let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
        let declarations = source.split("accessor = ").skip(1);
        declarations
            .filter_map(|declaration| {
                let (accessor, rest) = declaration.split_once(", name = \"")?;
                let (stored, _) = rest.split_once('"')?;
                let is_name = accessor.chars().all(|c| c.is_alphanumeric() || c == '_');
                is_name.then(|| (accessor.to_string(), stored.to_string()))
            })
            .collect()
    }

    fn named(groups: &[Group]) -> BTreeSet<&'static str> {
        groups
            .iter()
            .flat_map(|(_, tables)| *tables)
            .copied()
            .collect()
    }

    /// What is wrong with the lists: a table that none names, a name without a table, and a table
    /// that is named twice.
    fn faults(declared: &BTreeSet<&str>, lists: &[(&str, &[Group])]) -> Vec<String> {
        let mut places: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (list, groups) in lists {
            for table in groups.iter().flat_map(|(_, tables)| *tables) {
                places.entry(table).or_default().push(list);
            }
        }
        let unnamed = declared
            .iter()
            .filter(|table| !places.contains_key(*table))
            .map(|table| format!("{table}: no list names it"));
        let wrong = places.iter().filter_map(|(table, lists)| {
            if !declared.contains(table) {
                Some(format!("{table}: no such table"))
            } else if lists.len() > 1 {
                Some(format!("{table}: named in {}", lists.join(" and ")))
            } else {
                None
            }
        });
        unnamed.chain(wrong).collect()
    }

    #[test]
    fn every_table_says_what_a_restart_does_with_it() {
        let declared = declared();
        assert!(!declared.is_empty(), "the scan found no table");
        let faults = faults(&declared.keys().map(String::as_str).collect(), &LISTS);
        assert!(
            faults.is_empty(),
            "`restart_tables.rs` puts every table in one of VOLATILE, SETTLED and KEPT; its first \
             lines and docs/adr/0013-volatile-tables.md §7 say which:\n{}",
            faults.join("\n")
        );
    }

    /// The Host refuses such a Module too, but only when it is published.
    #[test]
    fn a_volatile_table_has_the_name_that_makes_it_one() {
        let listed: BTreeSet<_> = named(VOLATILE)
            .into_iter()
            .map(|table| (table.to_string(), format!("volatile_{table}")))
            .collect();
        let declared: BTreeSet<_> = sources().flat_map(|source| stored_names(&source)).collect();
        let wrong: Vec<_> = listed.symmetric_difference(&declared).collect();
        assert!(
            wrong.is_empty(),
            "a table declares `name = \"volatile_<accessor>\"` exactly if `VOLATILE` in \
             restart_tables.rs lists it: {wrong:?}"
        );
    }

    #[test]
    fn a_restart_keeps_nothing_that_belongs_to_a_unit() {
        let volatile = named(VOLATILE);
        let lives: Vec<_> = declared()
            .into_iter()
            .filter(|(table, fields)| {
                fields.contains("life: u64") && !volatile.contains(table.as_str())
            })
            .map(|(table, _)| table)
            .collect();
        assert!(
            lives.is_empty(),
            "a `life` names a unit that a restart ends, so these belong in VOLATILE: {lives:?}"
        );
        let kept = named(KEPT);
        let left: Vec<_> = CLEARED
            .iter()
            .map(|(table, _)| *table)
            .filter(|table| kept.contains(table))
            .collect();
        assert!(
            left.is_empty(),
            "the teardown of a creature deletes its rows here, so a restart must too: {left:?}"
        );
    }

    #[test]
    fn the_check_reads_the_stored_name_of_either_layout() {
        let found = stored_names(
            "#[table(accessor = game_a, name = \"volatile_game_a\", index(accessor = by_b, btree(columns = [b])))]\n\
             #[spacetimedb::table(\n    accessor = game_b,\n    name = \"volatile_game_x\",\n    public\n)]\n\
             #[table(accessor = game_c, index(accessor = by_b, btree(columns = [b])))]",
        );
        let pair = |accessor: &str, stored: &str| (accessor.to_string(), stored.to_string());
        assert_eq!(
            found,
            BTreeSet::from([
                pair("game_a", "volatile_game_a"),
                pair("game_b", "volatile_game_x")
            ])
        );
    }

    #[test]
    fn the_check_sees_both_attributes_and_each_fault() {
        let declared = tables(
            "#[table(accessor = game_a, scheduled(run))]\npub struct A { pub life: u64 }\n\
             #[spacetimedb::table(accessor = game_b)]\nstruct B { id: u64 }\n\
             #[table(accessor = game_c)]\nstruct C { id: u64 }",
        );
        assert!(declared["game_a"].contains("life: u64"));
        let found = faults(
            &declared.keys().map(String::as_str).collect(),
            &[
                ("ONE", &[("", &["game_a", "game_gone"])]),
                ("TWO", &[("", &["game_a", "game_b"])]),
            ],
        );
        assert_eq!(
            found,
            [
                "game_c: no list names it",
                "game_a: named in ONE and TWO",
                "game_gone: no such table"
            ]
        );
    }
}

#[cfg(test)]
mod reducer_caller_architecture_test {
    use syn::{BinOp, Expr, Item, ItemFn, Stmt, UnOp};

    use super::character_owned_tripwire::rust_files;

    const OPEN: &[(&str, &str)] = &[
        ("claim_operator", ""), // The first claim establishes the Operator.
        ("init", "init"),       // SpacetimeDB creates the Shard before there is an Operator.
        ("on_disconnect", "client_disconnected"), // The Host ends a client connection.
    ];

    fn call(expr: &Expr) -> Option<String> {
        let Expr::Call(call) = expr else { return None };
        let Expr::Path(path) = call.func.as_ref() else {
            return None;
        };
        let Expr::Path(context) = call.args.first()? else {
            return None;
        };
        context
            .path
            .is_ident("ctx")
            .then(|| path.path.segments.last().unwrap().ident.to_string())
    }

    fn checked_result(expr: &Expr) -> Option<String> {
        let Expr::Try(check) = expr else { return None };
        if !check.attrs.is_empty() {
            return None;
        }
        let mut inner = check.expr.as_ref();
        if let Expr::MethodCall(map) = inner {
            if map.method != "map_err" {
                return None;
            }
            inner = &map.receiver;
        }
        call(inner)
    }

    fn condition(expr: &Expr, positive: bool) -> Option<String> {
        match expr {
            Expr::Binary(test)
                if matches!(
                    (&test.op, positive),
                    (BinOp::And(_), true) | (BinOp::Or(_), false)
                ) =>
            {
                condition(&test.left, positive)
            }
            Expr::Unary(test) if !positive && matches!(test.op, UnOp::Not(_)) => call(&test.expr),
            Expr::MethodCall(test) if !positive && test.method == "is_err" => call(&test.receiver),
            _ if positive => call(expr),
            _ => None,
        }
    }

    fn guarded(function: &ItemFn) -> bool {
        let name = function.sig.ident.to_string();
        let mut statements = function
            .block
            .stmts
            .iter()
            .filter(|s| !matches!(s, Stmt::Item(Item::Use(_))));
        let Some(first) = statements.next() else {
            return false;
        };
        let expr = match first {
            Stmt::Expr(expr, _) => expr,
            Stmt::Local(local) => {
                let Some(init) = &local.init else {
                    return false;
                };
                &init.expr
            }
            _ => return false,
        };
        let check = checked_result(expr);
        if check.as_deref() == Some("require_operator") {
            return true;
        }
        if name.starts_with("debug_") {
            return false;
        }
        if let Some(check) = check {
            return matches!(
                check.as_str(),
                "require_vmap_import"
                    | "require_host"
                    | "require_host_result"
                    | "connection_id"
                    | "require_world"
                    | "require_sender"
                    | "require_forwarder"
                    | "require_profile_sender"
                    | "require_world_peer"
            );
        }
        if let Expr::If(test) = expr {
            if matches!(
                test.then_branch.stmts.first(),
                Some(Stmt::Expr(Expr::Return(_), _))
            ) {
                return matches!(
                    condition(&test.cond, false).as_deref(),
                    Some(
                        "scheduler_authorized"
                            | "called_by_host"
                            | "require_host_result"
                            | "is_peer"
                    )
                );
            }
            // Positive scheduler checks enclose all work. A final Ok(()) is harmless.
            return condition(&test.cond, true).as_deref() == Some("scheduler_authorized")
                && test.else_branch.is_none()
                && statements.all(|stmt| {
                    matches!(stmt, Stmt::Expr(Expr::Call(ok), None)
                    if matches!(ok.func.as_ref(), Expr::Path(path) if path.path.is_ident("Ok"))
                    && matches!(ok.args.first(), Some(Expr::Tuple(unit)) if unit.elems.is_empty()))
                });
        }
        // These entry points return a shared handler's Result. The handler checks the caller.
        matches!(first, Stmt::Expr(_, None))
            && matches!(
                (name.as_str(), call(expr).as_deref()),
                ("establish_session", Some("establish_session_with_locale"))
                    | ("idc_native_transfer_release", Some("release"))
                    | ("idc_world_instance_reset", Some("reset"))
                    | ("idc_realm_instance_entry", Some("request_entry"))
                    | ("idc_world_instance_entry", Some("admit"))
                    | (
                        "idc_instance_entry_answer" | "idc_world_auction_answer",
                        Some("answer")
                    )
                    | ("idc_realm_auction_request", Some("request"))
                    | (
                        "operator_create_creature_spawn"
                            | "operator_update_creature_spawn"
                            | "operator_delete_creature_spawn"
                            | "operator_set_creature_waypoints"
                            | "operator_create_gameobject"
                            | "operator_update_gameobject"
                            | "operator_delete_gameobject",
                        Some("apply_one")
                    )
                    | (
                        "operator_set_battleground_queue_randomization"
                            | "operator_set_battleground_balanced_invitations",
                        Some("configure_queue")
                    )
            )
    }

    fn inspect(items: &[Item], faults: &mut Vec<String>) {
        for item in items {
            if let Item::Mod(module) = item {
                if let Some((_, items)) = &module.content {
                    inspect(items, faults);
                }
            }
            let Item::Fn(function) = item else { continue };
            for attr in &function.attrs {
                if attr
                    .path()
                    .segments
                    .last()
                    .is_none_or(|s| s.ident != "reducer")
                {
                    continue;
                }
                let name = function.sig.ident.to_string();
                let kind = match &attr.meta {
                    syn::Meta::Path(_) => String::new(),
                    syn::Meta::List(list) => list.tokens.to_string(),
                    _ => panic!("unexpected reducer attribute on {name}"),
                };
                if !OPEN.contains(&(name.as_str(), kind.as_str())) && !guarded(function) {
                    faults.push(name.clone());
                }
            }
        }
    }

    #[test]
    fn every_reducer_checks_its_caller_before_work() {
        let mut faults = Vec::new();
        for path in rust_files(&crate::test_scan::repo_root().join("module/src")) {
            let source = std::fs::read_to_string(&path).unwrap();
            if source.contains("reducer") {
                let file =
                    syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                inspect(&file.items, &mut faults);
            }
        }
        assert!(
            faults.is_empty(),
            "missing initial caller checks: {faults:?}"
        );
    }

    #[test]
    fn an_ignored_late_or_conditional_check_does_not_guard_a_reducer() {
        let file = syn::parse_file(
            r#"
            mod inner {
                #[spacetimedb::reducer] fn missing() { /* require_operator(ctx)?; */ }
                #[reducer] fn ignored() { let _ = require_operator(ctx); }
                #[reducer] fn late() { write(ctx); require_operator(ctx)?; }
                #[reducer] fn conditional() { if flag { require_operator(ctx)?; } }
                #[reducer] fn compiled_out() { #[cfg(test)] require_operator(ctx)?; }
                #[reducer] fn init() {}
                #[reducer] fn guarded() { crate::helpers::require_operator(ctx)?; write(ctx); }
            }
        "#,
        )
        .unwrap();
        let mut faults = Vec::new();
        inspect(&file.items, &mut faults);
        assert_eq!(
            faults,
            [
                "missing",
                "ignored",
                "late",
                "conditional",
                "compiled_out",
                "init"
            ]
        );
    }
}

#[cfg(test)]
mod unit_row_tripwire {
    use syn::{Item, Type};

    const COLUMNS: usize = 125;

    /// Columns whose size varies, which #1981 moves to their own tables.
    const VARYING: &[(&str, &str)] = &[
        ("redemption_killer", "who killed a Spirit of Redemption"),
        ("sheet_scaled_stats", "talent-scaled sheet values"),
        ("sheet_details", "character sheet details"),
    ];

    const FIXED_SIZE: &[&str] = &[
        "bool",
        "u8",
        "u16",
        "u32",
        "u64",
        "u128",
        "i8",
        "i16",
        "i32",
        "i64",
        "i128",
        "f32",
        "f64",
        "Identity",
        "ConnectionId",
        "Timestamp",
    ];

    /// The number of `WorldEntity` columns, and those without a type in `FIXED_SIZE`.
    fn columns(source: &str) -> (usize, Vec<String>) {
        let file = syn::parse_file(source).expect("the source parses");
        let row = (file.items.iter())
            .find_map(|item| match item {
                Item::Struct(row) if row.ident == "WorldEntity" => Some(row),
                _ => None,
            })
            .expect("the source declares WorldEntity");
        let varying = row.fields.iter().filter(|field| {
            !matches!(&field.ty, Type::Path(ty) if ty.path.segments.last()
                .is_some_and(|name| FIXED_SIZE.contains(&name.ident.to_string().as_str())))
        });
        let varying = varying.map(|field| field.ident.as_ref().unwrap().to_string());
        (row.fields.len(), varying.collect())
    }

    #[test]
    fn the_unit_row_grows_no_wider() {
        let path = crate::test_scan::repo_root().join("module/src/world.rs");
        let (count, varying) = columns(&std::fs::read_to_string(path).unwrap());
        assert_eq!(
            count, COLUMNS,
            "WorldEntity has {count} columns, not {COLUMNS}. Every step, hit and movement sample \
             rewrites the whole row, so docs/adr/0012-narrow-unit-rows.md makes it narrower. Does \
             the value belong in its own table? If the row must hold it, or lost a column, change \
             COLUMNS."
        );
        let listed: Vec<_> = VARYING.iter().map(|(column, _)| *column).collect();
        assert_eq!(
            varying, listed,
            "The WorldEntity columns whose type is not in FIXED_SIZE differ from VARYING. A column \
             that varies in size belongs in its own table: docs/adr/0012-narrow-unit-rows.md."
        );
    }

    #[test]
    fn the_scan_counts_columns_and_finds_types_that_vary_in_size() {
        let source = "struct Other { a: u8 }\n\
                      pub struct WorldEntity {\n    #[primary_key]\n    pub guid: u64,\n    \
                      pub owner: spacetimedb::Identity,\n    pub killer: Option<u64>,\n    \
                      // pub gone: String,\n    pub auras: Vec<u8>,\n    pub sheet: Sheet,\n}\n";
        let (count, varying) = columns(source);
        assert_eq!(count, 5);
        assert_eq!(varying, ["killer", "auras", "sheet"]);
    }
}

#[cfg(test)]
mod creature_script_tripwire {
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};
    use std::rc::Rc;

    use rustc_lexer::TokenKind;

    use crate::source_scan::code_only;

    /// The modules that hold shared creature code; their submodules belong to them.
    const SHARED_CODE: [&str; 4] = ["creatures::cycle", "creatures::tick", "combat", "aoi"];

    const FAMILIES: [&str; 3] = ["creatures", "encounter", "instance"];

    /// Modules under `FAMILIES` that serve every creature. Any other module is a script.
    #[rustfmt::skip]
    const SHARED_MODULES: &[&str] = &[
        "creatures::ai", "creatures::assistance", "creatures::catalogue",
        "creatures::current_summon", "creatures::cycle", "creatures::distraction",
        "creatures::event_data", "creatures::eventai", "creatures::guard_posts",
        "creatures::guardian", "creatures::habitat", "creatures::herd", "creatures::hostile_summon",
        "creatures::hunter_pet", "creatures::hunter_pet_aura", "creatures::leg",
        "creatures::linking", "creatures::mini_pet", "creatures::patrol", "creatures::patrol_sleep",
        "creatures::pet",
        "creatures::pet_care", "creatures::pet_power", "creatures::pet_progression",
        "creatures::pet_spell", "creatures::pet_stats", "creatures::pet_training",
        "creatures::population", "creatures::presentation", "creatures::rest",
        "creatures::spawn", "creatures::spell_list", "creatures::stable", "creatures::tick", "creatures::totem",
        "encounter::conditions", "encounter::script",
    ];

    /// The scripts that each file of shared code names, one on each line. #1982 empties these.
    #[rustfmt::skip]
    const NAMED_SCRIPTS: &[(&str, &str, &[&str])] = &[
        ("creatures::tick", "the tick runs the fishing contest and a ritual of Dire Maul", &[
            "creatures::riggle",
            "encounter::dungeons",
        ]),
        ("creatures::tick::scripts", "the start of a tick updates each script in turn", &[
            "creatures::affray",
            "creatures::alterac_command",
            "creatures::alterac_troops",
            "creatures::andorhal",
            "creatures::aq_actors",
            "creatures::arlokk",
            "creatures::artorius",
            "creatures::bat_rider",
            "creatures::battle_standards",
            "creatures::blackwing",
            "creatures::brood_afflictions",
            "creatures::cleaner",
            "creatures::clockwork",
            "creatures::dark_touched",
            "creatures::darkshore_follow",
            "creatures::darters",
            "creatures::dathrohan",
            "creatures::death_talon",
            "creatures::demetria",
            "creatures::doan",
            "creatures::faulk",
            "creatures::guardian_scripts",
            "creatures::havenfire",
            "creatures::kernobee",
            "creatures::magrami",
            "creatures::maleki",
            "creatures::mandokir",
            "creatures::maws",
            "creatures::minion_casts",
            "creatures::naxx_hazards",
            "creatures::nefarian",
            "creatures::nightmare",
            "creatures::obsidion",
            "creatures::onyxia",
            "creatures::ouro",
            "creatures::piznik",
            "creatures::plugger",
            "creatures::quest_releases",
            "creatures::redpath",
            "creatures::regional_ai",
            "creatures::renataki",
            "creatures::ruins",
            "creatures::scarlet_trainees",
            "creatures::shahram",
            "creatures::silithus",
            "creatures::simone",
            "creatures::smite",
            "creatures::solenor",
            "creatures::spirit_shade",
            "creatures::stratholme_named",
            "creatures::training_dummy",
            "creatures::triage",
            "creatures::u2_d",
            "creatures::u2_e",
            "creatures::unbagwa",
            "creatures::vaelastrasz",
            "creatures::vekniss",
            "creatures::venoxis",
            "creatures::viscidus",
            "creatures::willey",
            "creatures::windsor",
            "creatures::wing_buffet",
            "creatures::wyrmthalak",
            "encounter::dungeons",
            "encounter::foulweald",
            "encounter::krug",
            "encounter::sylvanas",
            "instance::molten_core",
        ]),
        ("creatures::tick::lifecycle", "spawn, reset and removal prepare or forget each script in turn", &[
            "creatures::affray",
            "creatures::alterac_command",
            "creatures::aq_actors",
            "creatures::bat_rider",
            "creatures::battle_standards",
            "creatures::blackwing",
            "creatures::brood_afflictions",
            "creatures::cleaner",
            "creatures::clockwork",
            "creatures::dark_touched",
            "creatures::darkshore_follow",
            "creatures::darters",
            "creatures::dathrohan",
            "creatures::demetria",
            "creatures::doan",
            "creatures::faulk",
            "creatures::festival",
            "creatures::gizelton",
            "creatures::gothik_adds",
            "creatures::havenfire",
            "creatures::kernobee",
            "creatures::maleki",
            "creatures::minion_casts",
            "creatures::naxx_hazards",
            "creatures::nefarian",
            "creatures::obsidion",
            "creatures::onyxia",
            "creatures::ouro",
            "creatures::piznik",
            "creatures::plugger",
            "creatures::quest_releases",
            "creatures::shahram",
            "creatures::silithus",
            "creatures::simone",
            "creatures::smite",
            "creatures::solenor",
            "creatures::spirit_shade",
            "creatures::stitches",
            "creatures::training_dummy",
            "creatures::triage",
            "creatures::u2_b",
            "creatures::u2_c",
            "creatures::u2_d",
            "creatures::u2_e",
            "creatures::unbagwa",
            "creatures::vaelastrasz",
            "creatures::vekniss",
            "creatures::venoxis",
            "creatures::willey",
            "creatures::wyrmthalak",
            "encounter::dungeons",
            "encounter::foulweald",
            "encounter::krug",
            "encounter::ruins",
            "encounter::sylvanas",
            "instance::blackwing_lair",
            "instance::molten_core",
            "instance::stratholme",
        ]),
        ("creatures::cycle", "Ouro, the death talons, Alterac and Naxxramas units choose whom they notice", &[
            "creatures::alterac_command",
            "creatures::alterac_troops",
            "creatures::death_talon",
            "creatures::ouro",
            "creatures::u2_e",
            "encounter::dungeons",
        ]),
        ("creatures::cycle::ctx", "scripts choose targets, hold movement and block swings or casts", &[
            "creatures::ahnqiraj",
            "creatures::alterac_command",
            "creatures::alterac_troops",
            "creatures::aq_actors",
            "creatures::bat_rider",
            "creatures::blackwing",
            "creatures::cauldron",
            "creatures::daphne",
            "creatures::darkshore_follow",
            "creatures::dire_maul_brute",
            "creatures::dire_maul_reactions",
            "creatures::guardian_scripts",
            "creatures::kernobee",
            "creatures::minion_casts",
            "creatures::naxx_hazards",
            "creatures::nightmare",
            "creatures::obsidion",
            "creatures::onyxia",
            "creatures::ouro",
            "creatures::quest_releases",
            "creatures::regional_ai",
            "creatures::renataki",
            "creatures::ruins",
            "creatures::silithus",
            "creatures::smite",
            "creatures::spirit_shade",
            "creatures::stratholme_named",
            "creatures::target_dummy",
            "creatures::twilight",
            "creatures::twins",
            "creatures::u2_c",
            "creatures::u2_d",
            "creatures::u2_e",
            "encounter::dungeons",
            "instance::molten_core",
        ]),
        ("creatures::cycle::ctx::instance_target", "dungeon and `u2_b` scripts choose targets", &[
            "creatures::u2_b",
            "encounter::dungeons",
        ]),
        ("creatures::cycle::spell_list::named", "Ahn'Qiraj and dungeon scripts own whole Spell Lists", &[
            "creatures::ahnqiraj",
            "encounter::dungeons",
        ]),
        ("creatures::cycle::spell_list::named::alterac", "the casts of the Alterac commanders", &[
            "creatures::alterac_command",
        ]),
        ("creatures::cycle::spell_list::named::aq_trash", "the casts of Ahn'Qiraj trash", &[
            "creatures::ahnqiraj",
        ]),
        ("creatures::cycle::spell_list::named::gordok_brute", "the casts of the Gordok brutes", &[
            "creatures::dire_maul_brute",
        ]),
        ("creatures::cycle::spell_list::named::kalimdor", "the casts of Ahn'Qiraj creatures", &[
            "creatures::ahnqiraj",
        ]),
        ("creatures::cycle::spell_list::named::nightmare", "the casts of the Dragons of Nightmare", &[
            "creatures::nightmare",
        ]),
        ("creatures::cycle::spell_list::named::noxxion", "the casts of Noxxion", &[
            "encounter::dungeons",
        ]),
        ("combat::damage", "scripts change or react to damage", &[
            "creatures::anubisath",
            "creatures::aq_actors",
            "creatures::dire_maul_reactions",
            "creatures::maws",
            "creatures::minion_casts",
            "creatures::ruins",
            "creatures::stormwind_duels",
            "creatures::tapoke",
            "creatures::training_dummy",
            "creatures::twins",
            "creatures::u2_e",
            "creatures::vekniss",
            "encounter::dungeons",
            "instance::molten_core",
        ]),
        ("combat::death", "scripts react to a death", &[
            "creatures::aq_actors",
            "creatures::blackwing",
            "creatures::breen",
            "creatures::brood_afflictions",
            "creatures::mandokir",
            "creatures::nefarian",
            "creatures::onyxia",
            "creatures::ouro",
            "creatures::regional_ai",
            "creatures::twilight",
            "encounter::dungeons",
            "instance::blackwing_lair",
            "instance::molten_core",
        ]),
        ("combat::engage", "scripts refuse or react to a fight", &[
            "creatures::aq_actors",
            "creatures::didier",
            "creatures::ignatz",
            "creatures::naxx_hazards",
            "creatures::training_dummy",
        ]),
        ("combat::swing", "scripts hold, replace or react to a swing", &[
            "creatures::aq_actors",
            "creatures::doan",
            "creatures::nefarian",
            "creatures::obsidion",
            "creatures::onyxia",
            "creatures::ouro",
            "creatures::regional_ai",
            "creatures::renataki",
            "creatures::silithus",
            "creatures::smite",
            "creatures::stratholme_named",
            "creatures::viscidus",
            "encounter::dungeons",
            "instance::molten_core",
        ]),
        ("aoi", "scripts hide units or decide who sees them", &[
            "creatures::aq_actors",
            "creatures::blackwing",
            "creatures::malfurion",
            "creatures::ouro",
            "creatures::regional_ai",
            "creatures::renataki",
            "creatures::spirit_shade",
            "creatures::stratholme_named",
            "creatures::viscidus",
            "encounter::blackrock_depths",
            "encounter::dungeons",
        ]),
    ];

    type Path = Vec<String>;

    /// What the production code of one module names.
    #[derive(Default)]
    struct Names {
        modules: BTreeSet<String>,
        inline: HashMap<String, String>,
        imports: HashMap<String, Path>,
        globs: Vec<Path>,
        paths: Vec<Path>,
    }

    impl Names {
        fn read(source: &str) -> Self {
            let code = code_only(source);
            let mut at = 0;
            let tokens: Vec<&str> = rustc_lexer::tokenize(&code)
                .filter_map(|token| {
                    at += token.len;
                    let text = &code[at - token.len..at];
                    (token.kind != TokenKind::Whitespace)
                        .then(|| text.strip_prefix("r#").unwrap_or(text))
                })
                .collect();
            let mut names = Self::default();
            let mut i = 0;
            while i < tokens.len() {
                let before = |back: usize| i.checked_sub(back).map(|i| tokens[i]);
                let continues = matches!(
                    (before(2), before(1)),
                    (Some(":"), Some(":")) | (None, Some("."))
                ) || (before(1) == Some(".") && before(2) != Some("."));
                match tokens[i] {
                    // `use<..>` in a return type names no path.
                    "use" if tokens[i + 1] != "<" => {
                        i += 1;
                        names.import(&tokens, &mut i, &[]);
                    }
                    "mod" => {
                        let name = tokens[i + 1].to_string();
                        i += 2;
                        if tokens[i] == "{" {
                            let body = i + 1;
                            let mut depth = 1;
                            while depth > 0 {
                                i += 1;
                                depth += i32::from(tokens[i] == "{") - i32::from(tokens[i] == "}");
                            }
                            (names.inline).insert(name.clone(), tokens[body..i].join(" "));
                        }
                        names.modules.insert(name);
                    }
                    name if is_name(name) && !continues => {
                        let mut path = vec![name.to_string()];
                        i += 1;
                        while let Some([":", ":", next]) = tokens.get(i..i + 3) {
                            if !is_name(next) && *next != "$" {
                                break;
                            }
                            path.push(next.to_string());
                            i += 3;
                        }
                        names.paths.push(path);
                    }
                    _ => i += 1,
                }
            }
            names
        }

        /// Reads one branch of a `use` tree, up to the `,`, `}` or `;` after it.
        fn import(&mut self, tokens: &[&str], i: &mut usize, prefix: &[String]) {
            let mut path = prefix.to_vec();
            loop {
                match tokens[*i] {
                    "{" => {
                        *i += 1;
                        while tokens[*i] != "}" {
                            assert_ne!(tokens[*i], ";", "a `use` tree has no end");
                            self.import(tokens, i, &path);
                            *i += usize::from(tokens[*i] == ",");
                        }
                        *i += 1;
                        return;
                    }
                    "*" => {
                        *i += 1;
                        self.paths.push(path.clone());
                        self.globs.push(path);
                        return;
                    }
                    "," | "}" | ";" | "as" => {
                        let renamed = tokens[*i] == "as";
                        let name = if renamed {
                            Some(tokens[*i + 1].to_string())
                        } else {
                            path.last().cloned()
                        };
                        *i += 2 * usize::from(renamed);
                        self.paths.push(path.clone());
                        self.imports.extend(name.map(|name| (name, path)));
                        return;
                    }
                    ":" => {}
                    "self" if !path.is_empty() => {}
                    name => path.push(name.to_string()),
                }
                *i += 1;
            }
        }
    }

    fn is_name(token: &str) -> bool {
        token.starts_with(|c: char| c.is_alphabetic() || c == '_')
    }

    fn path(text: &str) -> Path {
        text.split("::").map(str::to_string).collect()
    }

    /// The Module's source, read by module path as each path leads into it.
    struct Tree<'a> {
        read: &'a dyn Fn(&str) -> Option<String>,
        names: RefCell<HashMap<Path, Option<Rc<Names>>>>,
        imported: RefCell<HashMap<(Path, String), Option<Path>>>,
    }

    impl<'a> Tree<'a> {
        fn new(read: &'a dyn Fn(&str) -> Option<String>) -> Self {
            Self {
                read,
                names: RefCell::default(),
                imported: RefCell::default(),
            }
        }

        fn names(&self, module: &[String]) -> Option<Rc<Names>> {
            if let Some(known) = self.names.borrow().get(module) {
                return known.clone();
            }
            let inline = module.split_last().and_then(|(name, parent)| {
                self.names(parent)
                    .and_then(|names| names.inline.get(name).cloned())
            });
            let source = inline.or_else(|| (self.read)(&module.join("::")));
            let names = source.map(|source| Rc::new(Names::read(&source)));
            self.names
                .borrow_mut()
                .insert(module.to_vec(), names.clone());
            names
        }

        /// The absolute path that `path`, written in `module`, names once every `use` on its way is
        /// followed. A local, a prelude name or another crate has none.
        fn resolve(&self, module: &[String], path: &[String]) -> Option<Path> {
            let mut at = module.to_vec();
            let mut rest = path;
            let bare = !matches!(rest.first()?.as_str(), "crate" | "self" | "super");
            while let Some(anchor) = rest.first() {
                match anchor.as_str() {
                    "crate" => at.clear(),
                    "self" => {}
                    "super" => drop(at.pop()),
                    _ => break,
                }
                rest = &rest[1..];
            }
            for (i, name) in rest.iter().enumerate() {
                let declared = (self.names(&at)).is_none_or(|names| names.modules.contains(name));
                if !declared {
                    if let Some(target) = self.imported(&at, name) {
                        at = target;
                        continue;
                    }
                    if bare && i == 0 {
                        return None;
                    }
                }
                at.push(name.clone());
            }
            Some(at)
        }

        /// What a `use` in `module` gives the name, directly or through a glob.
        fn imported(&self, module: &[String], name: &str) -> Option<Path> {
            let key = (module.to_vec(), name.to_string());
            if let Some(known) = self.imported.borrow().get(&key) {
                return known.clone();
            }
            // An import that leads back to itself finds this entry.
            self.imported.borrow_mut().insert(key.clone(), None);
            let names = self.names(module)?;
            let target = match names.imports.get(name) {
                Some(path) => self.resolve(module, path),
                None => names.globs.iter().find_map(|glob| {
                    let mut from = self.resolve(module, glob)?;
                    if self.names(&from)?.modules.contains(name) {
                        from.push(name.to_string());
                        return Some(from);
                    }
                    self.imported(&from, name)
                }),
            };
            self.imported.borrow_mut().insert(key, target.clone());
            target
        }

        /// The scripts that the paths of `module` lead to. A module that a macro fills in is
        /// `creatures::$`, which NAMED_SCRIPTS never holds.
        fn scripts(&self, module: &[String]) -> BTreeSet<String> {
            let Some(names) = self.names(module) else {
                return BTreeSet::new();
            };
            (names.paths.iter())
                .filter_map(|path| {
                    let target = self.resolve(module, path)?;
                    let [family, script, ..] = target.as_slice() else {
                        return None;
                    };
                    let name = format!("{family}::{script}");
                    let is_module = || {
                        script == "$"
                            || self
                                .names(&target[..1])
                                .is_some_and(|names| names.modules.contains(script))
                    };
                    (FAMILIES.contains(&family.as_str())
                        && !SHARED_MODULES.contains(&name.as_str())
                        && is_module())
                    .then_some(name)
                })
                .collect()
        }

        /// `module` and its submodules, without test modules.
        fn with_submodules(&self, module: Path) -> Vec<Path> {
            let Some(names) = self.names(&module) else {
                return Vec::new();
            };
            let submodules = names.modules.iter().flat_map(|name| {
                let mut submodule = module.clone();
                submodule.push(name.clone());
                self.with_submodules(submodule)
            });
            let submodules: Vec<_> = submodules.collect();
            std::iter::once(module).chain(submodules).collect()
        }
    }

    fn read_module(module: &str) -> Option<String> {
        let source = crate::test_scan::repo_root().join("module/src");
        let file = module.replace("::", "/");
        let files = if module.is_empty() {
            vec!["lib.rs".to_string()]
        } else {
            vec![format!("{file}.rs"), format!("{file}/mod.rs")]
        };
        files
            .iter()
            .find_map(|file| std::fs::read_to_string(source.join(file)).ok())
    }

    // A function in a shared module or in `creatures/mod.rs` that calls a script hides it.
    #[test]
    fn shared_creature_code_names_no_new_script() {
        let tree = Tree::new(&read_module);
        let mut wrong = Vec::new();
        let mut listed: HashMap<&str, &[&str]> = NAMED_SCRIPTS
            .iter()
            .map(|(module, _, scripts)| (*module, *scripts))
            .collect();
        for root in SHARED_CODE {
            let modules = tree.with_submodules(path(root));
            assert!(!modules.is_empty(), "{root} is gone");
            for module in modules {
                let named = tree.scripts(&module);
                let module = module.join("::");
                let listed = listed.remove(module.as_str()).unwrap_or_default();
                let listed: BTreeSet<_> = listed.iter().map(|name| name.to_string()).collect();
                wrong.extend(
                    (named.difference(&listed)).map(|script| format!("{module} names {script}")),
                );
                wrong.extend(
                    (listed.difference(&named))
                        .map(|script| format!("{module} no longer names {script}")),
                );
            }
        }
        wrong.extend((listed.keys()).map(|module| format!("{module} is gone")));
        assert!(
            wrong.is_empty(),
            "shared creature code names other scripts than NAMED_SCRIPTS says:\n  {}\nCall a hook \
             that the script implements, or move the rule into data, so that shared code names no \
             boss. A module that serves every creature goes in SHARED_MODULES. Remove a script \
             from NAMED_SCRIPTS when its last path goes.",
            wrong.join("\n  ")
        );
    }

    /// The scripts that `code` names when it is the source of `creatures::cycle::ctx`.
    fn planted(code: &str) -> Vec<String> {
        let read = |module: &str| {
            let source = match module {
                "" => "mod creatures;",
                "creatures" => {
                    "pub(crate) mod cycle; mod boss; mod raid; pub(crate) use raid::raid_hit;"
                }
                "creatures::cycle" => {
                    "mod ctx; #[cfg(test)] mod harness; use super::boss as chief;"
                }
                "creatures::cycle::ctx" => code,
                _ => return None,
            };
            Some(source.to_string())
        };
        let tree = Tree::new(&read);
        (tree.with_submodules(path("creatures::cycle::ctx")).iter())
            .flat_map(|module| tree.scripts(module))
            .collect()
    }

    #[test]
    fn the_scan_follows_each_way_to_a_script() {
        for code in [
            "fn f() { crate::creatures::boss::holds(ctx); }",
            "fn f() { super::super::boss::holds(ctx); }",
            "fn f() { crate::creatures::r#boss::holds(ctx); }",
            "use crate::creatures::{cycle::{self, step}, boss};",
            "use crate::creatures::boss::{Phase, rage as roar};",
            "use super::*; fn f() { chief::holds(ctx); }",
            "use super::*; fn f() { self::chief::holds(ctx); }",
            "mod inner { fn f() { super::super::super::boss::holds(ctx); } }",
            "mod inner { use super::*; fn f() { crate::creatures::boss::holds(ctx); } }",
        ] {
            assert_eq!(planted(code), ["creatures::boss"], "{code}");
        }
        assert_eq!(
            planted("fn f() { crate::creatures::raid_hit(ctx); }"),
            ["creatures::raid"]
        );
        for code in [
            "macro_rules! each { ($b:ident) => { crate::creatures::$b::holds(ctx) } }",
            "macro_rules! each { ($b:ident) => { use crate::creatures::$b; } }",
        ] {
            assert_eq!(planted(code), ["creatures::$"], "{code}");
        }
    }

    #[test]
    fn the_scan_ignores_comments_tests_and_shared_modules() {
        for code in [
            "// crate::creatures::boss::holds(ctx);",
            "fn f() { log(\"crate::creatures::boss::holds\"); }",
            "#[cfg(test)] mod tests { fn g() { crate::creatures::boss::holds(ctx); } }",
            "use crate::creatures::cycle::{self, step}; fn f() { cycle::step(ctx); step(ctx); }",
            "fn f(ctx: &ReducerContext) { ctx.boss(boss_guid); std::mem::take(ctx); }",
        ] {
            assert!(planted(code).is_empty(), "{code}");
        }
    }

    #[test]
    fn a_scan_leaves_out_test_modules() {
        let read = |module: &str| match module {
            "" => Some("mod aoi;".to_string()),
            "aoi" => Some("mod grid; #[cfg(test)] mod harness;".to_string()),
            "aoi::grid" | "aoi::harness" => Some(String::new()),
            _ => None,
        };
        let modules = Tree::new(&read).with_submodules(path("aoi"));
        assert_eq!(modules, [path("aoi"), path("aoi::grid")]);
    }
}
