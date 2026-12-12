# Behavior evidence

Wire harness `6aca9e34627e75204307dfd1b081d59e27f9b897`. 137 Behaviors, 208 Ledger links, 0 excluded. Links include generated variants.

Numbers link to one Golden example per cell. **?** means unknown, including cases where the rule cannot classify a packet. It says nothing about implementation support. No cell establishes LyraCore parity or coverage of the full Behavior. The Ledger links lead to documented gaps and deviations.

Scenarios must match the Ledger, Golden header and scenario digest. When the Ledger lists requests, only those sends count. Examples require a matching checkpoint, recipient and positive field assertion count except for reconnect and a declared spell launch reply matching the caster and requested spell. Outcomes describe an event in the scenario, which can be a prerequisite for the Behavior.

- Success and refusal use [specific packet fields and values](../behavior_coverage.py). Success includes spell launch, item receipt, quest reward or training. Silence is unknown.
- Interaction requires an explicit fixture or named Character target and an asserted actor packet.
- State change requires different asserted values of the same object field and GUID at two steps for one actor.
- Reconnect requires a reconnect action or timed event and login verification (566). State on return also requires asserted tutorial flags, faction data or buttons. Neither proves durable storage or survival of a server restart.
- Multiplayer requires an asserted packet for another Character at the actor’s step. An observer can qualify. This does not establish combat or honor awards.

| Behavior | Links | Success | Refusal | Interaction | State change | Reconnect | State on return | Multiplayer |
| --- |  ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [`action_buttons`](../features/actions/action_buttons.toml) | 1 | ? | ? | ? | ? | [1](#e1) | [2](#e2) | ? |
| [`legacy_macro_request`](../features/actions/legacy_macro_request.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`stand_state`](../features/actions/stand_state.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`account_controls`](../features/administration/account_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_presence`](../features/administration/character_presence.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_progression`](../features/administration/character_progression.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`corpse_controls`](../features/administration/corpse_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`creature_controls`](../features/administration/creature_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`item_controls`](../features/administration/item_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`operator_commands`](../features/administration/operator_commands.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`world_controls`](../features/administration/world_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`auction_house`](../features/auctions/auction_house.toml) | 1 | [3](#e3) | [4](#e4) | [5](#e5) | ? | ? | ? | ? |
| [`battleground_entry`](../features/battlegrounds/battleground_entry.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`battleground_queue`](../features/battlegrounds/battleground_queue.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`battleground_state`](../features/battlegrounds/battleground_state.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`channel_membership`](../features/channels/channel_membership.toml) | 1 | ? | ? | ? | ? | ? | ? | [6](#e6) |
| [`channel_settings`](../features/channels/channel_settings.toml) | 1 | ? | ? | ? | ? | ? | ? | [7](#e7) |
| [`chat_emotes`](../features/chat/chat_emotes.toml) | 1 | ? | ? | ? | ? | ? | ? | [8](#e8) |
| [`chat_messages`](../features/chat/chat_messages.toml) | 1 | ? | ? | ? | ? | ? | ? | [9](#e9) |
| [`auto_attack`](../features/combat/auto_attack.toml) | 3 | ? | ? | [10](#e10) | ? | ? | ? | ? |
| [`combo_points`](../features/combat/combo_points.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`death_and_resurrection`](../features/combat/death_and_resurrection.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`duel_response`](../features/combat/duel_response.toml) | 1 | ? | ? | ? | ? | ? | ? | [11](#e11) |
| [`kill_experience`](../features/combat/kill_experience.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`resource_regeneration`](../features/combat/resource_regeneration.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`account_preferences`](../features/connection/account_preferences.toml) | 1 | ? | ? | ? | ? | [12](#e12) | [13](#e13) | ? |
| [`character_management`](../features/connection/character_management.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_visibility`](../features/connection/character_visibility.toml) | 2 | ? | ? | ? | ? | ? | ? | ? |
| [`client_security`](../features/connection/client_security.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`connection_identity`](../features/connection/connection_identity.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`legacy_session_requests`](../features/connection/legacy_session_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`world_entry`](../features/connection/world_entry.toml) | 1 | ? | ? | ? | ? | [14](#e14) | ? | ? |
| [`creature_script_behavior`](../features/creatures/creature_script_behavior.toml) | 6 | ? | ? | [15](#e15) | ? | ? | ? | ? |
| [`creature_world_behavior`](../features/creatures/creature_world_behavior.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`gameobject_interaction`](../features/gameobjects/gameobject_interaction.toml) | 7 | ? | ? | [16](#e16) | ? | ? | ? | ? |
| [`gameobject_world`](../features/gameobjects/gameobject_world.toml) | 1 | ? | ? | [17](#e17) | [18](#e18) | ? | ? | ? |
| [`gossip_conditions`](../features/gossip/gossip_conditions.toml) | 5 | ? | ? | [19](#e19) | ? | ? | ? | ? |
| [`gossip_menu`](../features/gossip/gossip_menu.toml) | 2 | ? | ? | [20](#e20) | ? | ? | ? | ? |
| [`party_leadership`](../features/groups/party_leadership.toml) | 1 | ? | ? | [21](#e21) | ? | ? | ? | [22](#e22) |
| [`party_membership`](../features/groups/party_membership.toml) | 1 | [23](#e23) | [24](#e24) | [25](#e25) | ? | ? | ? | [26](#e26) |
| [`party_status`](../features/groups/party_status.toml) | 1 | ? | ? | [27](#e27) | ? | ? | ? | [28](#e28) |
| [`raid_management`](../features/groups/raid_management.toml) | 1 | [29](#e29) | ? | ? | ? | ? | ? | [30](#e30) |
| [`guild_authority`](../features/guilds/guild_authority.toml) | 1 | ? | [31](#e31) | ? | ? | ? | ? | [32](#e32) |
| [`guild_emblem`](../features/guilds/guild_emblem.toml) | 1 | [33](#e33) | [34](#e34) | [35](#e35) | ? | ? | ? | ? |
| [`guild_membership`](../features/guilds/guild_membership.toml) | 1 | [36](#e36) | [37](#e37) | ? | ? | ? | ? | [38](#e38) |
| [`guild_roster`](../features/guilds/guild_roster.toml) | 1 | ? | [39](#e39) | ? | ? | ? | ? | [40](#e40) |
| [`home_binding`](../features/inns/home_binding.toml) | 1 | ? | ? | [41](#e41) | ? | ? | ? | ? |
| [`rested_experience`](../features/inns/rested_experience.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`ammunition`](../features/inventory/ammunition.toml) | 1 | ? | [42](#e42) | ? | [43](#e43) | ? | ? | ? |
| [`bag_management`](../features/inventory/bag_management.toml) | 6 | ? | [44](#e44) | ? | [45](#e45) | ? | ? | ? |
| [`bank_slot_purchase`](../features/inventory/bank_slot_purchase.toml) | 3 | ? | ? | [46](#e46) | ? | ? | ? | ? |
| [`equipment_display`](../features/inventory/equipment_display.toml) | 1 | ? | ? | ? | [47](#e47) | ? | ? | ? |
| [`item_inspection`](../features/inventory/item_inspection.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`item_use`](../features/inventory/item_use.toml) | 4 | [48](#e48) | [49](#e49) | ? | ? | ? | ? | ? |
| [`lfg_preferences`](../features/lfg/lfg_preferences.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`meeting_stone`](../features/lfg/meeting_stone.toml) | 1 | ? | ? | [50](#e50) | ? | ? | ? | [51](#e51) |
| [`corpse_loot`](../features/loot/corpse_loot.toml) | 1 | [52](#e52) | [53](#e53) | [54](#e54) | ? | ? | ? | ? |
| [`loot_collection`](../features/loot/loot_collection.toml) | 1 | [55](#e55) | ? | [56](#e56) | ? | ? | ? | [57](#e57) |
| [`world_loot`](../features/loot/world_loot.toml) | 3 | [58](#e58) | ? | [59](#e59) | ? | ? | ? | ? |
| [`mail_delivery`](../features/mail/mail_delivery.toml) | 1 | [60](#e60) | [61](#e61) | [62](#e62) | ? | ? | ? | ? |
| [`mailbox`](../features/mail/mailbox.toml) | 1 | [63](#e63) | ? | [64](#e64) | ? | ? | ? | ? |
| [`active_mover`](../features/movement/active_mover.toml) | 1 | ? | ? | ? | ? | ? | ? | [65](#e65) |
| [`character_movement`](../features/movement/character_movement.toml) | 1 | ? | ? | ? | ? | ? | ? | [66](#e66) |
| [`debug_motion_controls`](../features/movement/debug_motion_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`environmental_timers`](../features/movement/environmental_timers.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`failed_transfer`](../features/movement/failed_transfer.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`legacy_motion_controls`](../features/movement/legacy_motion_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`mount_flourish`](../features/movement/mount_flourish.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`movement_receipts`](../features/movement/movement_receipts.toml) | 1 | ? | ? | ? | ? | ? | ? | [67](#e67) |
| [`remote_camera`](../features/movement/remote_camera.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`summon_response`](../features/movement/summon_response.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`transport_movement`](../features/movement/transport_movement.toml) | 1 | ? | ? | ? | ? | ? | ? | [68](#e68) |
| [`transport_routes`](../features/movement/transport_routes.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`guild_petitions`](../features/petitions/guild_petitions.toml) | 1 | [69](#e69) | [70](#e70) | [71](#e71) | ? | ? | ? | [72](#e72) |
| [`charm`](../features/pets/charm.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`hunter_pet_lifecycle`](../features/pets/hunter_pet_lifecycle.toml) | 1 | [73](#e73) | [74](#e74) | [75](#e75) | ? | ? | ? | ? |
| [`hunter_pet_rename`](../features/pets/hunter_pet_rename.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_commands`](../features/pets/pet_commands.toml) | 1 | ? | ? | [76](#e76) | ? | ? | ? | ? |
| [`pet_debug_controls`](../features/pets/pet_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_progression`](../features/pets/pet_progression.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_stables`](../features/pets/pet_stables.toml) | 1 | ? | ? | [77](#e77) | ? | ? | ? | ? |
| [`unavailable_pet_controls`](../features/pets/unavailable_pet_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`portal_entry`](../features/portals/portal_entry.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`plaguelands_towers`](../features/pvp/plaguelands_towers.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`pvp_debug_controls`](../features/pvp/pvp_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pvp_flags_and_honor`](../features/pvp/pvp_flags_and_honor.toml) | 1 | ? | ? | ? | [78](#e78) | ? | ? | [79](#e79) |
| [`silithyst_competition`](../features/pvp/silithyst_competition.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`readable_pages`](../features/queries/readable_pages.toml) | 1 | ? | [80](#e80) | ? | ? | ? | ? | ? |
| [`world_queries`](../features/queries/world_queries.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`quest_completion`](../features/quests/quest_completion.toml) | 1 | ? | ? | [81](#e81) | ? | ? | ? | ? |
| [`quest_debug_controls`](../features/quests/quest_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`quest_log`](../features/quests/quest_log.toml) | 1 | ? | ? | ? | [82](#e82) | ? | ? | ? |
| [`quest_offers`](../features/quests/quest_offers.toml) | 1 | ? | ? | [83](#e83) | ? | ? | ? | ? |
| [`quest_progress`](../features/quests/quest_progress.toml) | 5 | [84](#e84) | [85](#e85) | [86](#e86) | [87](#e87) | ? | ? | ? |
| [`quest_reward`](../features/quests/quest_reward.toml) | 2 | [88](#e88) | ? | [89](#e89) | [90](#e90) | ? | ? | ? |
| [`quest_sharing`](../features/quests/quest_sharing.toml) | 1 | ? | ? | ? | ? | ? | ? | [91](#e91) |
| [`faction_debug_controls`](../features/reputation/faction_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`faction_preferences`](../features/reputation/faction_preferences.toml) | 1 | ? | ? | ? | ? | [92](#e92) | [93](#e93) | ? |
| [`reputation_gain`](../features/reputation/reputation_gain.toml) | 1 | [94](#e94) | ? | [95](#e95) | ? | ? | ? | ? |
| [`skill_progression`](../features/skills/skill_progression.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`skill_unlearning`](../features/skills/skill_unlearning.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`friends_and_ignores`](../features/social/friends_and_ignores.toml) | 1 | ? | ? | [96](#e96) | ? | ? | ? | ? |
| [`who_search`](../features/social/who_search.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`cast_and_interrupt`](../features/spells/cast_and_interrupt.toml) | 2 | [97](#e97) | [98](#e98) | [99](#e99) | ? | ? | ? | ? |
| [`diminishing_returns`](../features/spells/diminishing_returns.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`legacy_spell_controls`](../features/spells/legacy_spell_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`spell_cast_kinds`](../features/spells/spell_cast_kinds.toml) | 41 | [100](#e100) | [101](#e101) | [102](#e102) | ? | ? | ? | [103](#e103) |
| [`spell_cooldowns`](../features/spells/spell_cooldowns.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`spell_learning_links`](../features/spells/spell_learning_links.toml) | 1 | [104](#e104) | ? | [105](#e105) | ? | ? | ? | ? |
| [`client_telemetry`](../features/support/client_telemetry.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`gm_tickets`](../features/support/gm_tickets.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`ticket_administration`](../features/support/ticket_administration.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`talent_learning`](../features/talents/talent_learning.toml) | 1 | ? | ? | [106](#e106) | ? | ? | ? | ? |
| [`taxi_chains`](../features/taxi/taxi_chains.toml) | 1 | [107](#e107) | [108](#e108) | [109](#e109) | ? | ? | ? | ? |
| [`taxi_node_controls`](../features/taxi/taxi_node_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`taxi_single_hop`](../features/taxi/taxi_single_hop.toml) | 3 | [110](#e110) | ? | [111](#e111) | ? | [112](#e112) | ? | ? |
| [`direct_trade`](../features/trade/direct_trade.toml) | 1 | ? | ? | ? | ? | ? | ? | [113](#e113) |
| [`trainer_offers`](../features/trainers/trainer_offers.toml) | 1 | ? | ? | [114](#e114) | ? | ? | ? | ? |
| [`trainer_purchases`](../features/trainers/trainer_purchases.toml) | 8 | [115](#e115) | [116](#e116) | [117](#e117) | [118](#e118) | ? | ? | ? |
| [`vendor_offers`](../features/vendors/vendor_offers.toml) | 1 | ? | [119](#e119) | [120](#e120) | ? | ? | ? | ? |
| [`vendor_transactions`](../features/vendors/vendor_transactions.toml) | 1 | [121](#e121) | [122](#e122) | [123](#e123) | [124](#e124) | ? | ? | ? |
| [`area_discovery`](../features/world/area_discovery.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`area_updates`](../features/world/area_updates.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`bug_reports`](../features/world/bug_reports.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_leveling`](../features/world/character_leveling.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`cinematics`](../features/world/cinematics.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`game_events`](../features/world/game_events.toml) | 7 | [125](#e125) | ? | [126](#e126) | ? | ? | ? | ? |
| [`instance_encounter_state`](../features/world/instance_encounter_state.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`instance_reset`](../features/world/instance_reset.toml) | 1 | ? | ? | ? | ? | [127](#e127) | ? | ? |
| [`lottery_requests`](../features/world/lottery_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`map_and_trigger_rules`](../features/world/map_and_trigger_rules.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`minigame_requests`](../features/world/minigame_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`restart_recovery`](../features/world/restart_recovery.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`time_and_played`](../features/world/time_and_played.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`time_controls`](../features/world/time_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`world_state_controls`](../features/world/world_state_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`zone_weather`](../features/world/zone_weather.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| **Behaviors with evidence** | | 24 | 21 | 40 | 10 | 6 | 3 | 23 |

## Excluded Ledger links

None.

## Base scenarios outside the Ledger (0)

None.

## Evidence

<a id="e1"></a>1. **action_buttons · Reconnect** [`action_buttons`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/action_buttons.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/action_buttons.json) `relogin reconnect → actor 566`

<a id="e2"></a>2. **action_buttons · State on return** [`action_buttons`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/action_buttons.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/action_buttons.json) `relogin reconnect → actor 297 buttons.button_20.action=78`

<a id="e3"></a>3. **auction_house · Success** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/auction_house.json) `sell CMSG_AUCTION_SELL_ITEM → seller 603 error=0`

<a id="e4"></a>4. **auction_house · Refusal** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/auction_house.json) `bid_own CMSG_AUCTION_PLACE_BID → seller 603 error=10`

<a id="e5"></a>5. **auction_house · Interaction** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/auction_house.json) `nothing_listed CMSG_AUCTION_LIST_OWNER_ITEMS → seller 605 auction_count=0 target=chilton`

<a id="e6"></a>6. **channel_membership · Multiplayer** [`channel_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/channel_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/channel_membership.json) `host invite CMSG_CHANNEL_INVITE → guest 153 notice=24`

<a id="e7"></a>7. **channel_settings · Multiplayer** [`channel_settings`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/channel_settings.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/channel_settings.json) `founder password CMSG_CHANNEL_PASSWORD → member 153 notice=7`

<a id="e8"></a>8. **chat_emotes · Multiplayer** [`chat_emotes`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/chat_emotes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/chat_emotes.json) `emoter wave_at CMSG_TEXT_EMOTE → viewer 261 text_emote=101`

<a id="e9"></a>9. **chat_messages · Multiplayer** [`chat_messages`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/chat_messages.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/chat_messages.json) `speaker whisper CMSG_MESSAGECHAT → listener 150 kind=6`

<a id="e10"></a>10. **auto_attack · Interaction** [`inner_fire_swing`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/inner_fire_swing.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/inner_fire_swing.json) `swing CMSG_ATTACKSWING → challenger 330 damage=2 target=challenged`

<a id="e11"></a>11. **duel_response · Multiplayer** [`duel_response`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/duel_response.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/duel_response.json) `challenged decline CMSG_DUEL_CANCELLED → challenger 362 ended=0`

<a id="e12"></a>12. **account_preferences · Reconnect** [`account_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/account_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/account_preferences.json) `relog reconnect → settler 566`

<a id="e13"></a>13. **account_preferences · State on return** [`account_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/account_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/account_preferences.json) `relog reconnect → settler 253 flags.0=32`

<a id="e14"></a>14. **world_entry · Reconnect** [`world_entry`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/world_entry.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/world_entry.json) `enter_again reconnect → traveler 566`

<a id="e15"></a>15. **creature_script_behavior · Interaction** [`creature_script_behavior`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/creature_script_behavior.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/creature_script_behavior.json) `flex_ignored CMSG_TEXT_EMOTE 261 text_emote=41 target=general`

<a id="e16"></a>16. **gameobject_interaction · Interaction** [`gameobject_chair`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/gameobject_chair.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/gameobject_chair.json) `sit CMSG_GAMEOBJ_USE 199 position.x=16002.0 target=chair`

<a id="e17"></a>17. **gameobject_world · Interaction** [`gameobject_world`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/gameobject_world.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/gameobject_world.json) `pull CMSG_GAMEOBJ_USE 169 objects.0.values.field_14=0 target=lever`

<a id="e18"></a>18. **gameobject_world · State change** [`gameobject_world`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/gameobject_world.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/gameobject_world.json) `pull CMSG_GAMEOBJ_USE 169 objects.0.values.field_14=0 → closes_itself CMSG_NAME_QUERY 169 objects.0.values.field_14=1 GUID=17370384050601919411`

<a id="e19"></a>19. **gossip_conditions · Interaction** [`gossip_aura_conditions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/gossip_aura_conditions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/gossip_aura_conditions.json) `john_greeting CMSG_GOSSIP_HELLO 381 text_id=2713 target=john`

<a id="e20"></a>20. **gossip_menu · Interaction** [`gossip_menu`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/gossip_menu.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/gossip_menu.json) `hello CMSG_GOSSIP_HELLO 381 text_id=7792 target=guide`

<a id="e21"></a>21. **party_leadership · Interaction** [`party_leadership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_leadership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_leadership.json) `master_loot CMSG_LOOT_METHOD → lead 125 loot_method=2 target=second`

<a id="e22"></a>22. **party_leadership · Multiplayer** [`party_leadership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_leadership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_leadership.json) `lead master_loot CMSG_LOOT_METHOD → second 125 loot_method=2`

<a id="e23"></a>23. **party_membership · Success** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_membership.json) `invite_third CMSG_GROUP_INVITE → lead 127 result=0`

<a id="e24"></a>24. **party_membership · Refusal** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_membership.json) `invite_unknown CMSG_GROUP_INVITE → lead 127 result=1`

<a id="e25"></a>25. **party_membership · Interaction** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_membership.json) `remove_by_guid CMSG_GROUP_UNINVITE_GUID → lead 125 member_count=1 target=third`

<a id="e26"></a>26. **party_membership · Multiplayer** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_membership.json) `third third_declines CMSG_GROUP_DECLINE → lead 116 name=98e04bacc4a586bf8a20cc6aeab25c03d493e756c8b69a5288d70729b8afdbcc`

<a id="e27"></a>27. **party_status · Interaction** [`party_status`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_status.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_status.json) `stats_of_a_stranger CMSG_REQUEST_PARTY_MEMBER_STATS → lead 754 status=0 target=second`

<a id="e28"></a>28. **party_status · Multiplayer** [`party_status`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/party_status.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/party_status.json) `lead ping MSG_MINIMAP_PING → second 469 x=16010.0`

<a id="e29"></a>29. **raid_management · Success** [`raid_management`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/raid_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/raid_management.json) `convert CMSG_GROUP_RAID_CONVERT → lead 127 result=0`

<a id="e30"></a>30. **raid_management · Multiplayer** [`raid_management`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/raid_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/raid_management.json) `third ready_answer MSG_RAID_READY_CHECK → lead 802 state=1`

<a id="e31"></a>31. **guild_authority · Refusal** [`guild_authority`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_authority.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_authority.json) `member_cannot_promote CMSG_GUILD_PROMOTE → one 147 result=8`

<a id="e32"></a>32. **guild_authority · Multiplayer** [`guild_authority`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_authority.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_authority.json) `lead promote_one CMSG_GUILD_PROMOTE → one 169 objects.0.values.field_192=3`

<a id="e33"></a>33. **guild_emblem · Success** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_emblem.json) `buy_emblem MSG_SAVE_GUILD_EMBLEM → lead 497 result=0`

<a id="e34"></a>34. **guild_emblem · Refusal** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_emblem.json) `emblem_without_guild MSG_SAVE_GUILD_EMBLEM → lead 497 result=2`

<a id="e35"></a>35. **guild_emblem · Interaction** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_emblem.json) `emblem_without_guild MSG_SAVE_GUILD_EMBLEM → lead 497 result=2 target=master`

<a id="e36"></a>36. **guild_membership · Success** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_membership.json) `nine_leaves CMSG_GUILD_LEAVE → nine 147 result=0`

<a id="e37"></a>37. **guild_membership · Refusal** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_membership.json) `leave_again CMSG_GUILD_LEAVE → nine 147 result=9`

<a id="e38"></a>38. **guild_membership · Multiplayer** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_membership.json) `nine nine_leaves CMSG_GUILD_LEAVE → lead 146 event=4`

<a id="e39"></a>39. **guild_roster · Refusal** [`guild_roster`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_roster.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_roster.json) `member_cannot_set_motd CMSG_GUILD_MOTD → one 147 result=8`

<a id="e40"></a>40. **guild_roster · Multiplayer** [`guild_roster`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_roster.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_roster.json) `lead set_motd CMSG_GUILD_MOTD → one 146 event=2`

<a id="e41"></a>41. **home_binding · Interaction** [`home_binding`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/home_binding.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/home_binding.json) `bind CMSG_BINDER_ACTIVATE 341 map=1 target=innkeeper`

<a id="e42"></a>42. **ammunition · Refusal** [`ammunition`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/ammunition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/ammunition.json) `not_carried CMSG_SET_AMMO 274 reason=23`

<a id="e43"></a>43. **ammunition · State change** [`ammunition`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/ammunition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/ammunition.json) `clear CMSG_SET_AMMO 169 objects.0.values.field_1223=0 → choose CMSG_SET_AMMO 169 objects.0.values.field_1223=2512 GUID=21`

<a id="e44"></a>44. **bag_management · Refusal** [`bag_management`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/bag_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/bag_management.json) `wrong_slot CMSG_SWAP_INV_ITEM 274 reason=20`

<a id="e45"></a>45. **bag_management · State change** [`equipment_armor`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/equipment_armor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/equipment_armor.json) `store_recruit_shirt CMSG_SWAP_INV_ITEM 169 objects.0.values.field_296=0 → equip_shirt CMSG_SWAP_INV_ITEM 169 objects.0.values.field_296=45 GUID=6`

<a id="e46"></a>46. **bank_slot_purchase · Interaction** [`bank_slot_purchase`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/bank_slot_purchase.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/bank_slot_purchase.json) `buy_slot CMSG_BUY_BANK_SLOT 169 objects.0.values.field_1176=9000 target=banker`

<a id="e47"></a>47. **equipment_display · State change** [`equipment_display`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/equipment_display.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/equipment_display.json) `hide_helm CMSG_TOGGLE_HELM 169 objects.0.values.field_190=1024 → hide_cloak CMSG_TOGGLE_CLOAK 169 objects.0.values.field_190=3072 GUID=12`

<a id="e48"></a>48. **item_use · Success** [`item_hearthstone`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/item_hearthstone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/item_hearthstone.json) `recall CMSG_USE_ITEM 306 spell=8690`

<a id="e49"></a>49. **item_use · Refusal** [`item_use`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/item_use.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/item_use.json) `too_low CMSG_USE_ITEM 274 reason=1`

<a id="e50"></a>50. **meeting_stone · Interaction** [`meeting_stone`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/meeting_stone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/meeting_stone.json) `join_alone CMSG_MEETINGSTONE_JOIN → lead 661 area=719 target=stone`

<a id="e51"></a>51. **meeting_stone · Multiplayer** [`meeting_stone`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/meeting_stone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/meeting_stone.json) `lead join_party CMSG_MEETINGSTONE_JOIN → second 661 area=719`

<a id="e52"></a>52. **corpse_loot · Success** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/corpse_loot.json) `take_item CMSG_AUTOSTORE_LOOT_ITEM 358 entry=5206`

<a id="e53"></a>53. **corpse_loot · Refusal** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/corpse_loot.json) `too_far CMSG_LOOT 352 error=4`

<a id="e54"></a>54. **corpse_loot · Interaction** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/corpse_loot.json) `too_far CMSG_LOOT 352 loot_type=0 target=distant`

<a id="e55"></a>55. **loot_collection · Success** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/loot_collection.json) `master_gives CMSG_LOOT_MASTER_GIVE → lead 358 entry=5206`

<a id="e56"></a>56. **loot_collection · Interaction** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/loot_collection.json) `release_roll_corpse CMSG_LOOT_RELEASE → lead 353 result=1 target=roll_corpse`

<a id="e57"></a>57. **loot_collection · Multiplayer** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/loot_collection.json) `lead leader_passes CMSG_LOOT_ROLL → member 674 roll_marker=128`

<a id="e58"></a>58. **world_loot · Success** [`loot_plugger_spazzring`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/loot_plugger_spazzring.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/loot_plugger_spazzring.json) `stealth CMSG_CAST_SPELL 306 spell=1784`

<a id="e59"></a>59. **world_loot · Interaction** [`loot_muddy_churning_waters`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/loot_muddy_churning_waters.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/loot_muddy_churning_waters.json) `open CMSG_GAMEOBJ_USE 352 loot_type=3 target=pool`

<a id="e60"></a>60. **mail_delivery · Success** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/mail_delivery.json) `send_letter CMSG_SEND_MAIL → first 569 error=0`

<a id="e61"></a>61. **mail_delivery · Refusal** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/mail_delivery.json) `unknown_receiver CMSG_SEND_MAIL → first 569 error=4`

<a id="e62"></a>62. **mail_delivery · Interaction** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/mail_delivery.json) `unknown_receiver CMSG_SEND_MAIL → first 569 action=0 target=box`

<a id="e63"></a>63. **mailbox · Success** [`mailbox`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/mailbox.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/mailbox.json) `delete CMSG_MAIL_DELETE → owner 569 error=0`

<a id="e64"></a>64. **mailbox · Interaction** [`mailbox`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/mailbox.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/mailbox.json) `empty_list CMSG_GET_MAIL_LIST → owner 571 mail_count=0 target=box`

<a id="e65"></a>65. **active_mover · Multiplayer** [`active_mover`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/active_mover.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/active_mover.json) `mover release CMSG_MOVE_NOT_ACTIVE_MOVER → watcher 183 position.y=14502.0`

<a id="e66"></a>66. **character_movement · Multiplayer** [`character_movement`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/character_movement.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/character_movement.json) `walker walk walk → watcher 181 position.y=14500.0`

<a id="e67"></a>67. **movement_receipts · Multiplayer** [`movement_receipts`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/movement_receipts.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/movement_receipts.json) `runner acknowledge CMSG_FORCE_RUN_SPEED_CHANGE_ACK → watcher 205 speed=10.5`

<a id="e68"></a>68. **transport_movement · Multiplayer** [`transport_movement`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/transport_movement.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/transport_movement.json) `rider aboard MSG_MOVE_HEARTBEAT → watcher 238 transport_position.x=4.0`

<a id="e69"></a>69. **guild_petitions · Success** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_petitions.json) `buy_charter CMSG_PETITION_BUY → lead 358 entry=5863`

<a id="e70"></a>70. **guild_petitions · Refusal** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_petitions.json) `sign_own CMSG_PETITION_SIGN → lead 449 result=3`

<a id="e71"></a>71. **guild_petitions · Interaction** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_petitions.json) `list_charters CMSG_PETITION_SHOWLIST → lead 444 offers.0.cost=1000 target=master`

<a id="e72"></a>72. **guild_petitions · Multiplayer** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/guild_petitions.json) `lead offer_charter CMSG_OFFER_PETITION → one 447 signature_count=0`

<a id="e73"></a>73. **hunter_pet_lifecycle · Success** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/hunter_pet_lifecycle.json) `tame CMSG_CAST_SPELL 306 spell=1515`

<a id="e74"></a>74. **hunter_pet_lifecycle · Refusal** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/hunter_pet_lifecycle.json) `tame_again CMSG_CAST_SPELL 371 reason=5`

<a id="e75"></a>75. **hunter_pet_lifecycle · Interaction** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/hunter_pet_lifecycle.json) `tame CMSG_CAST_SPELL 377 command=1 target=beast`

<a id="e76"></a>76. **pet_commands · Interaction** [`pet_commands`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/pet_commands.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/pet_commands.json) `attack CMSG_PET_ACTION 316 reaction=2 target=totem`

<a id="e77"></a>77. **pet_stables · Interaction** [`pet_stables`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/pet_stables.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/pet_stables.json) `no_slot CMSG_STABLE_PET 627 result=6 target=master`

<a id="e78"></a>78. **pvp_flags_and_honor · State change** [`pvp_flags_and_honor`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/pvp_flags_and_honor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/pvp_flags_and_honor.json) `toggle_on CMSG_TOGGLE_PVP → flagger 169 objects.0.values.field_190=512 → toggle_off CMSG_TOGGLE_PVP → flagger 169 objects.0.values.field_190=0 GUID=5`

<a id="e79"></a>79. **pvp_flags_and_honor · Multiplayer** [`pvp_flags_and_honor`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/pvp_flags_and_honor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/pvp_flags_and_honor.json) `flagger toggle_on CMSG_TOGGLE_PVP → watcher 169 objects.0.values.field_190=512`

<a id="e80"></a>80. **readable_pages · Refusal** [`readable_pages`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/readable_pages.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/readable_pages.json) `too_low CMSG_READ_ITEM 274 reason=1`

<a id="e81"></a>81. **quest_completion · Interaction** [`quest_completion`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_completion.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_completion.json) `incomplete CMSG_QUESTGIVER_COMPLETE_QUEST 395 entry=7 target=marshal`

<a id="e82"></a>82. **quest_log · State change** [`quest_log`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_log.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_log.json) `swap CMSG_QUESTLOG_SWAP_QUEST 169 objects.0.values.field_198=15 → swap_back CMSG_QUESTLOG_SWAP_QUEST 169 objects.0.values.field_198=7 GUID=19`

<a id="e83"></a>83. **quest_offers · Interaction** [`quest_offers`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_offers.json) `status CMSG_QUESTGIVER_STATUS_QUERY 387 status=5 target=giver`

<a id="e84"></a>84. **quest_progress · Success** [`quest_creature_credit`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_creature_credit.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_creature_credit.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=4921`

<a id="e85"></a>85. **quest_progress · Refusal** [`quest_progress`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_progress.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_progress.json) `missing_prerequisite CMSG_QUESTGIVER_ACCEPT_QUEST 399 reason=0`

<a id="e86"></a>86. **quest_progress · Interaction** [`quest_cave_mushrooms_turn`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_cave_mushrooms_turn.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_cave_mushrooms_turn.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=947 target=barithras`

<a id="e87"></a>87. **quest_progress · State change** [`quest_progress`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_progress.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_progress.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=870 → accept_next CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=877 GUID=6`

<a id="e88"></a>88. **quest_reward · Success** [`quest_item_payment`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_item_payment.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_item_payment.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=5514`

<a id="e89"></a>89. **quest_reward · Interaction** [`quest_item_payment`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_item_payment.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_item_payment.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=5514 target=krinkle`

<a id="e90"></a>90. **quest_reward · State change** [`quest_reward`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_reward.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_reward.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=2158 → turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 169 objects.0.values.field_198=0 GUID=60`

<a id="e91"></a>91. **quest_sharing · Multiplayer** [`quest_sharing`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/quest_sharing.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/quest_sharing.json) `fellow decline MSG_QUEST_PUSH_RESULT → sharer 630 message=3`

<a id="e92"></a>92. **faction_preferences · Reconnect** [`faction_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/faction_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/faction_preferences.json) `relog reconnect → diplomat 566`

<a id="e93"></a>93. **faction_preferences · State on return** [`faction_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/faction_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/faction_preferences.json) `relog reconnect → diplomat 290 factions.1.flags=2`

<a id="e94"></a>94. **reputation_gain · Success** [`reputation_gain`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/reputation_gain.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/reputation_gain.json) `below_level CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=244`

<a id="e95"></a>95. **reputation_gain · Interaction** [`reputation_gain`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/reputation_gain.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/reputation_gain.json) `below_level CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=244 target=gnoll_ender`

<a id="e96"></a>96. **friends_and_ignores · Interaction** [`friends_and_ignores`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/friends_and_ignores.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/friends_and_ignores.json) `remove_friend CMSG_DEL_FRIEND → owner 104 result=5 target=other`

<a id="e97"></a>97. **cast_and_interrupt · Success** [`cast_and_interrupt`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cast_and_interrupt.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cast_and_interrupt.json) `finish CMSG_CAST_SPELL 306 spell=5504`

<a id="e98"></a>98. **cast_and_interrupt · Refusal** [`cast_and_interrupt`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cast_and_interrupt.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cast_and_interrupt.json) `bad_target CMSG_CAST_SPELL 304 result=2`

<a id="e99"></a>99. **cast_and_interrupt · Interaction** [`spell_direct_damage_outcomes`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/spell_direct_damage_outcomes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/spell_direct_damage_outcomes.json) `cast CMSG_CAST_SPELL 305 spell=2948 target=target`

<a id="e100"></a>100. **spell_cast_kinds · Success** [`cheetah_impact`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cheetah_impact.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cheetah_impact.json) `challenge CMSG_CAST_SPELL → challenger 306 spell=7266`

<a id="e101"></a>101. **spell_cast_kinds · Refusal** [`cheetah_impact`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cheetah_impact.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cheetah_impact.json) `challenge_again CMSG_CAST_SPELL → challenger 304 result=2`

<a id="e102"></a>102. **spell_cast_kinds · Interaction** [`cheetah_impact`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cheetah_impact.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cheetah_impact.json) `challenge CMSG_CAST_SPELL → challenger 304 result=0 target=challenged`

<a id="e103"></a>103. **spell_cast_kinds · Multiplayer** [`cheetah_impact`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/cheetah_impact.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/cheetah_impact.json) `challenged decline CMSG_DUEL_CANCELLED → challenger 362 ended=0`

<a id="e104"></a>104. **spell_learning_links · Success** [`spell_learning_links`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/spell_learning_links.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/spell_learning_links.json) `linked_reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=6086`

<a id="e105"></a>105. **spell_learning_links · Interaction** [`spell_learning_links`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/spell_learning_links.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/spell_learning_links.json) `linked_reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=6086 target=ender`

<a id="e106"></a>106. **talent_learning · Interaction** [`talent_learning`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/talent_learning.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/talent_learning.json) `reset_nothing_spent MSG_TALENT_WIPE_CONFIRM 682 cost=10000 target=trainer`

<a id="e107"></a>107. **taxi_chains · Success** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_chains.json) `flight CMSG_ACTIVATETAXIEXPRESS 430 result=0`

<a id="e108"></a>108. **taxi_chains · Refusal** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_chains.json) `wrong_start CMSG_ACTIVATETAXIEXPRESS 430 result=4`

<a id="e109"></a>109. **taxi_chains · Interaction** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_chains.json) `wrong_start CMSG_ACTIVATETAXIEXPRESS 430 result=4 target=flight_master`

<a id="e110"></a>110. **taxi_single_hop · Success** [`taxi_single_hop`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/taxi_single_hop.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_single_hop.json) `flight CMSG_ACTIVATETAXI 430 result=0`

<a id="e111"></a>111. **taxi_single_hop · Interaction** [`taxi_single_hop`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/taxi_single_hop.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_single_hop.json) `status CMSG_TAXINODE_STATUS_QUERY 427 known=1 target=flight_master`

<a id="e112"></a>112. **taxi_single_hop · Reconnect** [`taxi_single_hop__reconnect`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/generated/taxi_single_hop__reconnect.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/taxi_single_hop__reconnect.json) `flight reconnect → actor 566 at 40254 ms`

<a id="e113"></a>113. **direct_trade · Multiplayer** [`direct_trade`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/direct_trade.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/direct_trade.json) `alice initiate CMSG_INITIATE_TRADE → bob 288 status=1`

<a id="e114"></a>114. **trainer_offers · Interaction** [`trainer_offers`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/trainer_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/trainer_offers.json) `list CMSG_TRAINER_LIST 433 trainer_type=0 target=trainer`

<a id="e115"></a>115. **trainer_purchases · Success** [`profession_alchemy`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/profession_alchemy.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/profession_alchemy.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 435 spell=2275`

<a id="e116"></a>116. **trainer_purchases · Refusal** [`trainer_purchases`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/trainer_purchases.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/trainer_purchases.json) `level_too_low CMSG_TRAINER_BUY_SPELL 436 reason=2`

<a id="e117"></a>117. **trainer_purchases · Interaction** [`profession_alchemy`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/profession_alchemy.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/profession_alchemy.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 299 spell=2259 target=trainer`

<a id="e118"></a>118. **trainer_purchases · State change** [`trainer_purchases`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/trainer_purchases.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/trainer_purchases.json) `buy CMSG_TRAINER_BUY_SPELL 169 objects.0.values.field_1176=10 → buy_exact CMSG_TRAINER_BUY_SPELL 169 objects.0.values.field_1176=0 GUID=3`

<a id="e119"></a>119. **vendor_offers · Refusal** [`vendor_offers`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_offers.json) `condition_refusal CMSG_BUY_ITEM 421 reason=0`

<a id="e120"></a>120. **vendor_offers · Interaction** [`vendor_offers`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_offers.json) `condition_list CMSG_LIST_INVENTORY 415 items.0.entry=3371 target=alchemist`

<a id="e121"></a>121. **vendor_transactions · Success** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_transactions.json) `buy CMSG_BUY_ITEM 358 entry=2320`

<a id="e122"></a>122. **vendor_transactions · Refusal** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_transactions.json) `too_little_money CMSG_BUY_ITEM 421 reason=2`

<a id="e123"></a>123. **vendor_transactions · Interaction** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_transactions.json) `browse CMSG_LIST_INVENTORY 415 items.0.entry=7005 target=vendor`

<a id="e124"></a>124. **vendor_transactions · State change** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/vendor_transactions.json) `buy CMSG_BUY_ITEM 169 objects.0.values.field_1176=0 → sell CMSG_SELL_ITEM 169 objects.0.values.field_1176=26 GUID=8`

<a id="e125"></a>125. **game_events · Success** [`game_event_ai_39_start`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/game_event_ai_39_start.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/game_event_ai_39_start.json) `kiss_reveler CMSG_TEXT_EMOTE 306 spell=25947`

<a id="e126"></a>126. **game_events · Interaction** [`game_event_39_start`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/game_event_39_start.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/game_event_39_start.json) `reveler_greeting CMSG_GOSSIP_HELLO 381 text_id=8137 target=reveler`

<a id="e127"></a>127. **instance_reset · Reconnect** [`instance_reset`](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/scenarios/instance_reset.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/6aca9e34627e75204307dfd1b081d59e27f9b897/traces/instance_reset.json) `arrive reconnect → owner 566`
