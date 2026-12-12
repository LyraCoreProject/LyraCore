# Behavior evidence

Wire harness `46d61732c87048182ae510e374e860f533d19620`. 139 Behaviors, 303 Ledger links, 0 excluded. Links include generated variants.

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
| [`auto_attack`](../features/combat/auto_attack.toml) | 6 | ? | ? | [10](#e10) | ? | ? | ? | ? |
| [`combo_points`](../features/combat/combo_points.toml) | 2 | [11](#e11) | ? | [12](#e12) | ? | ? | ? | ? |
| [`death_and_resurrection`](../features/combat/death_and_resurrection.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`duel_response`](../features/combat/duel_response.toml) | 1 | ? | ? | ? | ? | ? | ? | [13](#e13) |
| [`kill_experience`](../features/combat/kill_experience.toml) | 1 | [14](#e14) | ? | [15](#e15) | ? | ? | ? | ? |
| [`resource_regeneration`](../features/combat/resource_regeneration.toml) | 1 | [16](#e16) | ? | [17](#e17) | ? | ? | ? | ? |
| [`account_preferences`](../features/connection/account_preferences.toml) | 1 | ? | ? | ? | ? | [18](#e18) | [19](#e19) | ? |
| [`character_management`](../features/connection/character_management.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_visibility`](../features/connection/character_visibility.toml) | 2 | ? | ? | ? | ? | ? | ? | ? |
| [`client_security`](../features/connection/client_security.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`connection_identity`](../features/connection/connection_identity.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`legacy_session_requests`](../features/connection/legacy_session_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`realm_list`](../features/connection/realm_list.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`world_entry`](../features/connection/world_entry.toml) | 1 | ? | ? | ? | ? | [20](#e20) | ? | ? |
| [`creature_script_behavior`](../features/creatures/creature_script_behavior.toml) | 32 | [21](#e21) | ? | [22](#e22) | ? | ? | ? | ? |
| [`creature_world_behavior`](../features/creatures/creature_world_behavior.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`gameobject_interaction`](../features/gameobjects/gameobject_interaction.toml) | 7 | ? | ? | [23](#e23) | ? | ? | ? | ? |
| [`gameobject_world`](../features/gameobjects/gameobject_world.toml) | 1 | ? | ? | [24](#e24) | [25](#e25) | ? | ? | ? |
| [`gossip_conditions`](../features/gossip/gossip_conditions.toml) | 10 | ? | ? | [26](#e26) | ? | ? | ? | ? |
| [`gossip_menu`](../features/gossip/gossip_menu.toml) | 4 | ? | ? | [27](#e27) | ? | ? | ? | ? |
| [`party_leadership`](../features/groups/party_leadership.toml) | 1 | ? | ? | [28](#e28) | ? | ? | ? | [29](#e29) |
| [`party_membership`](../features/groups/party_membership.toml) | 1 | [30](#e30) | [31](#e31) | [32](#e32) | ? | ? | ? | [33](#e33) |
| [`party_status`](../features/groups/party_status.toml) | 1 | ? | ? | [34](#e34) | ? | ? | ? | [35](#e35) |
| [`raid_management`](../features/groups/raid_management.toml) | 1 | [36](#e36) | ? | ? | ? | ? | ? | [37](#e37) |
| [`guild_authority`](../features/guilds/guild_authority.toml) | 1 | ? | [38](#e38) | ? | ? | ? | ? | [39](#e39) |
| [`guild_emblem`](../features/guilds/guild_emblem.toml) | 1 | [40](#e40) | [41](#e41) | [42](#e42) | ? | ? | ? | ? |
| [`guild_membership`](../features/guilds/guild_membership.toml) | 1 | [43](#e43) | [44](#e44) | ? | ? | ? | ? | [45](#e45) |
| [`guild_roster`](../features/guilds/guild_roster.toml) | 1 | ? | [46](#e46) | ? | ? | ? | ? | [47](#e47) |
| [`home_binding`](../features/inns/home_binding.toml) | 1 | ? | ? | [48](#e48) | ? | ? | ? | ? |
| [`rested_experience`](../features/inns/rested_experience.toml) | 1 | [49](#e49) | ? | [50](#e50) | ? | ? | ? | ? |
| [`ammunition`](../features/inventory/ammunition.toml) | 1 | ? | [51](#e51) | ? | [52](#e52) | ? | ? | ? |
| [`bag_management`](../features/inventory/bag_management.toml) | 6 | ? | [53](#e53) | ? | [54](#e54) | ? | ? | ? |
| [`bank_slot_purchase`](../features/inventory/bank_slot_purchase.toml) | 3 | ? | ? | [55](#e55) | ? | ? | ? | ? |
| [`equipment_display`](../features/inventory/equipment_display.toml) | 1 | ? | ? | ? | [56](#e56) | ? | ? | ? |
| [`item_inspection`](../features/inventory/item_inspection.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`item_use`](../features/inventory/item_use.toml) | 4 | [57](#e57) | [58](#e58) | ? | ? | ? | ? | ? |
| [`lfg_preferences`](../features/lfg/lfg_preferences.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`meeting_stone`](../features/lfg/meeting_stone.toml) | 1 | ? | ? | [59](#e59) | ? | ? | ? | [60](#e60) |
| [`corpse_loot`](../features/loot/corpse_loot.toml) | 2 | [61](#e61) | [62](#e62) | [63](#e63) | ? | ? | ? | ? |
| [`loot_collection`](../features/loot/loot_collection.toml) | 1 | [64](#e64) | ? | [65](#e65) | ? | ? | ? | [66](#e66) |
| [`world_loot`](../features/loot/world_loot.toml) | 6 | [67](#e67) | ? | [68](#e68) | ? | ? | ? | ? |
| [`mail_delivery`](../features/mail/mail_delivery.toml) | 1 | [69](#e69) | [70](#e70) | [71](#e71) | ? | ? | ? | ? |
| [`mailbox`](../features/mail/mailbox.toml) | 1 | [72](#e72) | ? | [73](#e73) | ? | ? | ? | ? |
| [`active_mover`](../features/movement/active_mover.toml) | 1 | ? | ? | ? | ? | ? | ? | [74](#e74) |
| [`character_movement`](../features/movement/character_movement.toml) | 1 | ? | ? | ? | ? | ? | ? | [75](#e75) |
| [`debug_motion_controls`](../features/movement/debug_motion_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`environmental_timers`](../features/movement/environmental_timers.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`failed_transfer`](../features/movement/failed_transfer.toml) | 1 | ? | [76](#e76) | ? | ? | ? | ? | ? |
| [`legacy_motion_controls`](../features/movement/legacy_motion_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`mount_flourish`](../features/movement/mount_flourish.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`movement_receipts`](../features/movement/movement_receipts.toml) | 1 | ? | ? | ? | ? | ? | ? | [77](#e77) |
| [`remote_camera`](../features/movement/remote_camera.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`summon_response`](../features/movement/summon_response.toml) | 1 | ? | ? | [78](#e78) | ? | ? | ? | ? |
| [`transport_movement`](../features/movement/transport_movement.toml) | 1 | ? | ? | ? | ? | ? | ? | [79](#e79) |
| [`transport_routes`](../features/movement/transport_routes.toml) | 2 | ? | ? | ? | ? | ? | ? | ? |
| [`guild_petitions`](../features/petitions/guild_petitions.toml) | 1 | [80](#e80) | [81](#e81) | [82](#e82) | ? | ? | ? | [83](#e83) |
| [`charm`](../features/pets/charm.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`hunter_pet_lifecycle`](../features/pets/hunter_pet_lifecycle.toml) | 1 | [84](#e84) | [85](#e85) | [86](#e86) | ? | ? | ? | ? |
| [`hunter_pet_rename`](../features/pets/hunter_pet_rename.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_commands`](../features/pets/pet_commands.toml) | 1 | ? | ? | [87](#e87) | ? | ? | ? | ? |
| [`pet_debug_controls`](../features/pets/pet_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_progression`](../features/pets/pet_progression.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pet_stables`](../features/pets/pet_stables.toml) | 1 | ? | ? | [88](#e88) | ? | ? | ? | ? |
| [`unavailable_pet_controls`](../features/pets/unavailable_pet_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`portal_entry`](../features/portals/portal_entry.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`plaguelands_towers`](../features/pvp/plaguelands_towers.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pvp_debug_controls`](../features/pvp/pvp_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`pvp_flags_and_honor`](../features/pvp/pvp_flags_and_honor.toml) | 1 | ? | ? | ? | [89](#e89) | ? | ? | [90](#e90) |
| [`silithyst_competition`](../features/pvp/silithyst_competition.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`readable_pages`](../features/queries/readable_pages.toml) | 1 | ? | [91](#e91) | ? | ? | ? | ? | ? |
| [`world_queries`](../features/queries/world_queries.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`quest_completion`](../features/quests/quest_completion.toml) | 1 | ? | ? | [92](#e92) | ? | ? | ? | ? |
| [`quest_debug_controls`](../features/quests/quest_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`quest_log`](../features/quests/quest_log.toml) | 1 | ? | ? | ? | [93](#e93) | ? | ? | ? |
| [`quest_offers`](../features/quests/quest_offers.toml) | 2 | ? | ? | [94](#e94) | ? | ? | ? | ? |
| [`quest_progress`](../features/quests/quest_progress.toml) | 13 | [95](#e95) | [96](#e96) | [97](#e97) | [98](#e98) | ? | ? | ? |
| [`quest_reward`](../features/quests/quest_reward.toml) | 7 | [99](#e99) | ? | [100](#e100) | [101](#e101) | ? | ? | ? |
| [`quest_sharing`](../features/quests/quest_sharing.toml) | 1 | ? | ? | ? | ? | ? | ? | [102](#e102) |
| [`faction_debug_controls`](../features/reputation/faction_debug_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`faction_preferences`](../features/reputation/faction_preferences.toml) | 1 | ? | ? | ? | ? | [103](#e103) | [104](#e104) | ? |
| [`reputation_gain`](../features/reputation/reputation_gain.toml) | 1 | [105](#e105) | ? | [106](#e106) | ? | ? | ? | ? |
| [`skill_progression`](../features/skills/skill_progression.toml) | 1 | [107](#e107) | ? | [108](#e108) | [109](#e109) | ? | ? | ? |
| [`skill_unlearning`](../features/skills/skill_unlearning.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`friends_and_ignores`](../features/social/friends_and_ignores.toml) | 1 | ? | ? | [110](#e110) | ? | ? | ? | ? |
| [`who_search`](../features/social/who_search.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`cast_and_interrupt`](../features/spells/cast_and_interrupt.toml) | 2 | [111](#e111) | [112](#e112) | [113](#e113) | ? | ? | ? | ? |
| [`diminishing_returns`](../features/spells/diminishing_returns.toml) | 1 | [114](#e114) | ? | [115](#e115) | ? | ? | ? | [116](#e116) |
| [`legacy_spell_controls`](../features/spells/legacy_spell_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`spell_cast_kinds`](../features/spells/spell_cast_kinds.toml) | 47 | [117](#e117) | [118](#e118) | [119](#e119) | ? | ? | ? | [120](#e120) |
| [`spell_cooldowns`](../features/spells/spell_cooldowns.toml) | 1 | [121](#e121) | [122](#e122) | ? | ? | ? | ? | ? |
| [`spell_learning_links`](../features/spells/spell_learning_links.toml) | 1 | [123](#e123) | ? | [124](#e124) | ? | ? | ? | ? |
| [`client_telemetry`](../features/support/client_telemetry.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`gm_tickets`](../features/support/gm_tickets.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`ticket_administration`](../features/support/ticket_administration.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`talent_learning`](../features/talents/talent_learning.toml) | 1 | ? | ? | [125](#e125) | ? | ? | ? | ? |
| [`taxi_chains`](../features/taxi/taxi_chains.toml) | 1 | [126](#e126) | [127](#e127) | [128](#e128) | ? | ? | ? | ? |
| [`taxi_node_controls`](../features/taxi/taxi_node_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`taxi_single_hop`](../features/taxi/taxi_single_hop.toml) | 3 | [129](#e129) | ? | [130](#e130) | ? | [131](#e131) | ? | ? |
| [`direct_trade`](../features/trade/direct_trade.toml) | 1 | ? | ? | ? | ? | ? | ? | [132](#e132) |
| [`trainer_offers`](../features/trainers/trainer_offers.toml) | 1 | ? | ? | [133](#e133) | ? | ? | ? | ? |
| [`trainer_purchases`](../features/trainers/trainer_purchases.toml) | 8 | [134](#e134) | [135](#e135) | [136](#e136) | [137](#e137) | ? | ? | ? |
| [`vendor_offers`](../features/vendors/vendor_offers.toml) | 1 | ? | [138](#e138) | [139](#e139) | ? | ? | ? | ? |
| [`vendor_transactions`](../features/vendors/vendor_transactions.toml) | 1 | [140](#e140) | [141](#e141) | [142](#e142) | [143](#e143) | ? | ? | ? |
| [`area_discovery`](../features/world/area_discovery.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`area_updates`](../features/world/area_updates.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`bug_reports`](../features/world/bug_reports.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`character_leveling`](../features/world/character_leveling.toml) | 1 | [144](#e144) | ? | [145](#e145) | ? | ? | ? | ? |
| [`cinematics`](../features/world/cinematics.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`game_events`](../features/world/game_events.toml) | 21 | [146](#e146) | ? | [147](#e147) | ? | ? | ? | ? |
| [`instance_encounter_state`](../features/world/instance_encounter_state.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`instance_reset`](../features/world/instance_reset.toml) | 1 | ? | ? | ? | ? | [148](#e148) | ? | ? |
| [`lottery_requests`](../features/world/lottery_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`map_and_trigger_rules`](../features/world/map_and_trigger_rules.toml) | 2 | ? | ? | ? | ? | ? | ? | ? |
| [`minigame_requests`](../features/world/minigame_requests.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`restart_recovery`](../features/world/restart_recovery.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`server_notices`](../features/world/server_notices.toml) | 0 | ? | ? | ? | ? | ? | ? | ? |
| [`time_and_played`](../features/world/time_and_played.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`time_controls`](../features/world/time_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`world_state_controls`](../features/world/world_state_controls.toml) | 1 | ? | ? | ? | ? | ? | ? | ? |
| [`zone_weather`](../features/world/zone_weather.toml) | 1 | ? | ? | ? | ? | [149](#e149) | ? | ? |
| **Behaviors with evidence** | | 33 | 23 | 48 | 11 | 7 | 3 | 24 |

## Excluded Ledger links

None.

## Base scenarios outside the Ledger (0)

None.

## Evidence

<a id="e1"></a>1. **action_buttons · Reconnect** [`action_buttons`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/action_buttons.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/action_buttons.json) `relogin reconnect → actor 566`

<a id="e2"></a>2. **action_buttons · State on return** [`action_buttons`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/action_buttons.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/action_buttons.json) `relogin reconnect → actor 297 buttons.button_20.action=78`

<a id="e3"></a>3. **auction_house · Success** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/auction_house.json) `sell CMSG_AUCTION_SELL_ITEM → seller 603 error=0`

<a id="e4"></a>4. **auction_house · Refusal** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/auction_house.json) `bid_own CMSG_AUCTION_PLACE_BID → seller 603 error=10`

<a id="e5"></a>5. **auction_house · Interaction** [`auction_house`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/auction_house.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/auction_house.json) `nothing_listed CMSG_AUCTION_LIST_OWNER_ITEMS → seller 605 auction_count=0 target=chilton`

<a id="e6"></a>6. **channel_membership · Multiplayer** [`channel_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/channel_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/channel_membership.json) `host invite CMSG_CHANNEL_INVITE → guest 153 notice=24`

<a id="e7"></a>7. **channel_settings · Multiplayer** [`channel_settings`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/channel_settings.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/channel_settings.json) `founder password CMSG_CHANNEL_PASSWORD → member 153 notice=7`

<a id="e8"></a>8. **chat_emotes · Multiplayer** [`chat_emotes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/chat_emotes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/chat_emotes.json) `emoter wave_at CMSG_TEXT_EMOTE → viewer 261 text_emote=101`

<a id="e9"></a>9. **chat_messages · Multiplayer** [`chat_messages`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/chat_messages.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/chat_messages.json) `speaker whisper CMSG_MESSAGECHAT → listener 150 kind=6`

<a id="e10"></a>10. **auto_attack · Interaction** [`inner_fire_swing`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/inner_fire_swing.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/inner_fire_swing.json) `swing CMSG_ATTACKSWING → challenger 330 damage=2 target=challenged`

<a id="e11"></a>11. **combo_points · Success** [`backstab_slice_and_dice`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/backstab_slice_and_dice.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/backstab_slice_and_dice.json) `felstriker CMSG_CAST_SPELL 306 spell=16551`

<a id="e12"></a>12. **combo_points · Interaction** [`backstab_slice_and_dice`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/backstab_slice_and_dice.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/backstab_slice_and_dice.json) `backstab CMSG_CAST_SPELL 306 spell=53 target=victim`

<a id="e13"></a>13. **duel_response · Multiplayer** [`duel_response`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/duel_response.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/duel_response.json) `challenged decline CMSG_DUEL_CANCELLED → challenger 362 ended=0`

<a id="e14"></a>14. **kill_experience · Success** [`kill_bogling`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/kill_bogling.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/kill_bogling.json) `solo_kill CMSG_CAST_SPELL 306 spell=18761`

<a id="e15"></a>15. **kill_experience · Interaction** [`kill_bogling`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/kill_bogling.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/kill_bogling.json) `solo_kill CMSG_CAST_SPELL 306 spell=18761 target=bogling`

<a id="e16"></a>16. **resource_regeneration · Success** [`energy_recovery`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/energy_recovery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/energy_recovery.json) `kick CMSG_CAST_SPELL 306 spell=1766`

<a id="e17"></a>17. **resource_regeneration · Interaction** [`energy_recovery`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/energy_recovery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/energy_recovery.json) `kick CMSG_CAST_SPELL 169 objects.0.values.field_26=95 target=victim`

<a id="e18"></a>18. **account_preferences · Reconnect** [`account_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/account_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/account_preferences.json) `relog reconnect → settler 566`

<a id="e19"></a>19. **account_preferences · State on return** [`account_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/account_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/account_preferences.json) `relog reconnect → settler 253 flags.0=32`

<a id="e20"></a>20. **world_entry · Reconnect** [`world_entry`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/world_entry.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/world_entry.json) `enter_again reconnect → traveler 566`

<a id="e21"></a>21. **creature_script_behavior · Success** [`eventai_sethir`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/eventai_sethir.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/eventai_sethir.json) `stealth CMSG_CAST_SPELL 306 spell=1784`

<a id="e22"></a>22. **creature_script_behavior · Interaction** [`creature_script_behavior`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/creature_script_behavior.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/creature_script_behavior.json) `flex_ignored CMSG_TEXT_EMOTE 261 text_emote=41 target=general`

<a id="e23"></a>23. **gameobject_interaction · Interaction** [`gameobject_chair`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/gameobject_chair.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/gameobject_chair.json) `sit CMSG_GAMEOBJ_USE 199 position.x=16002.0 target=chair`

<a id="e24"></a>24. **gameobject_world · Interaction** [`gameobject_world`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/gameobject_world.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/gameobject_world.json) `pull CMSG_GAMEOBJ_USE 169 objects.0.values.field_14=0 target=lever`

<a id="e25"></a>25. **gameobject_world · State change** [`gameobject_world`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/gameobject_world.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/gameobject_world.json) `pull CMSG_GAMEOBJ_USE 169 objects.0.values.field_14=0 → closes_itself CMSG_NAME_QUERY 169 objects.0.values.field_14=1 GUID=17370384050601919411`

<a id="e26"></a>26. **gossip_conditions · Interaction** [`gossip_aura_conditions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/gossip_aura_conditions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/gossip_aura_conditions.json) `john_greeting CMSG_GOSSIP_HELLO 381 text_id=2713 target=john`

<a id="e27"></a>27. **gossip_menu · Interaction** [`gossip_dwarf_reset`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/gossip_dwarf_reset.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/gossip_dwarf_reset.json) `hello CMSG_GOSSIP_HELLO 381 text_id=1079 target=keeper`

<a id="e28"></a>28. **party_leadership · Interaction** [`party_leadership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_leadership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_leadership.json) `master_loot CMSG_LOOT_METHOD → lead 125 loot_method=2 target=second`

<a id="e29"></a>29. **party_leadership · Multiplayer** [`party_leadership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_leadership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_leadership.json) `lead master_loot CMSG_LOOT_METHOD → second 125 loot_method=2`

<a id="e30"></a>30. **party_membership · Success** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_membership.json) `invite_third CMSG_GROUP_INVITE → lead 127 result=0`

<a id="e31"></a>31. **party_membership · Refusal** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_membership.json) `invite_unknown CMSG_GROUP_INVITE → lead 127 result=1`

<a id="e32"></a>32. **party_membership · Interaction** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_membership.json) `remove_by_guid CMSG_GROUP_UNINVITE_GUID → lead 125 member_count=1 target=third`

<a id="e33"></a>33. **party_membership · Multiplayer** [`party_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_membership.json) `third third_declines CMSG_GROUP_DECLINE → lead 116 name=98e04bacc4a586bf8a20cc6aeab25c03d493e756c8b69a5288d70729b8afdbcc`

<a id="e34"></a>34. **party_status · Interaction** [`party_status`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_status.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_status.json) `stats_of_a_stranger CMSG_REQUEST_PARTY_MEMBER_STATS → lead 754 status=0 target=second`

<a id="e35"></a>35. **party_status · Multiplayer** [`party_status`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/party_status.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/party_status.json) `lead ping MSG_MINIMAP_PING → second 469 x=16010.0`

<a id="e36"></a>36. **raid_management · Success** [`raid_management`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/raid_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/raid_management.json) `convert CMSG_GROUP_RAID_CONVERT → lead 127 result=0`

<a id="e37"></a>37. **raid_management · Multiplayer** [`raid_management`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/raid_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/raid_management.json) `third ready_answer MSG_RAID_READY_CHECK → lead 802 state=1`

<a id="e38"></a>38. **guild_authority · Refusal** [`guild_authority`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_authority.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_authority.json) `member_cannot_promote CMSG_GUILD_PROMOTE → one 147 result=8`

<a id="e39"></a>39. **guild_authority · Multiplayer** [`guild_authority`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_authority.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_authority.json) `lead promote_one CMSG_GUILD_PROMOTE → one 169 objects.0.values.field_192=3`

<a id="e40"></a>40. **guild_emblem · Success** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_emblem.json) `buy_emblem MSG_SAVE_GUILD_EMBLEM → lead 497 result=0`

<a id="e41"></a>41. **guild_emblem · Refusal** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_emblem.json) `emblem_without_guild MSG_SAVE_GUILD_EMBLEM → lead 497 result=2`

<a id="e42"></a>42. **guild_emblem · Interaction** [`guild_emblem`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_emblem.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_emblem.json) `emblem_without_guild MSG_SAVE_GUILD_EMBLEM → lead 497 result=2 target=master`

<a id="e43"></a>43. **guild_membership · Success** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_membership.json) `nine_leaves CMSG_GUILD_LEAVE → nine 147 result=0`

<a id="e44"></a>44. **guild_membership · Refusal** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_membership.json) `leave_again CMSG_GUILD_LEAVE → nine 147 result=9`

<a id="e45"></a>45. **guild_membership · Multiplayer** [`guild_membership`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_membership.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_membership.json) `nine nine_leaves CMSG_GUILD_LEAVE → lead 146 event=4`

<a id="e46"></a>46. **guild_roster · Refusal** [`guild_roster`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_roster.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_roster.json) `member_cannot_set_motd CMSG_GUILD_MOTD → one 147 result=8`

<a id="e47"></a>47. **guild_roster · Multiplayer** [`guild_roster`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_roster.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_roster.json) `lead set_motd CMSG_GUILD_MOTD → one 146 event=2`

<a id="e48"></a>48. **home_binding · Interaction** [`home_binding`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/home_binding.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/home_binding.json) `bind CMSG_BINDER_ACTIVATE 341 map=1 target=innkeeper`

<a id="e49"></a>49. **rested_experience · Success** [`inn_rest_kill`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/inn_rest_kill.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/inn_rest_kill.json) `solo_kill CMSG_CAST_SPELL 306 spell=18761`

<a id="e50"></a>50. **rested_experience · Interaction** [`inn_rest_kill`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/inn_rest_kill.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/inn_rest_kill.json) `solo_kill CMSG_CAST_SPELL 306 spell=18761 target=dummy`

<a id="e51"></a>51. **ammunition · Refusal** [`ammunition`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/ammunition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/ammunition.json) `not_carried CMSG_SET_AMMO 274 reason=23`

<a id="e52"></a>52. **ammunition · State change** [`ammunition`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/ammunition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/ammunition.json) `clear CMSG_SET_AMMO 169 objects.0.values.field_1223=0 → choose CMSG_SET_AMMO 169 objects.0.values.field_1223=2512 GUID=21`

<a id="e53"></a>53. **bag_management · Refusal** [`bag_management`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/bag_management.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/bag_management.json) `wrong_slot CMSG_SWAP_INV_ITEM 274 reason=20`

<a id="e54"></a>54. **bag_management · State change** [`equipment_armor`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/equipment_armor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/equipment_armor.json) `store_recruit_shirt CMSG_SWAP_INV_ITEM 169 objects.0.values.field_296=0 → equip_shirt CMSG_SWAP_INV_ITEM 169 objects.0.values.field_296=45 GUID=6`

<a id="e55"></a>55. **bank_slot_purchase · Interaction** [`bank_slot_purchase`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/bank_slot_purchase.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/bank_slot_purchase.json) `buy_slot CMSG_BUY_BANK_SLOT 169 objects.0.values.field_1176=9000 target=banker`

<a id="e56"></a>56. **equipment_display · State change** [`equipment_display`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/equipment_display.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/equipment_display.json) `hide_helm CMSG_TOGGLE_HELM 169 objects.0.values.field_190=1024 → hide_cloak CMSG_TOGGLE_CLOAK 169 objects.0.values.field_190=3072 GUID=12`

<a id="e57"></a>57. **item_use · Success** [`item_hearthstone`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/item_hearthstone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/item_hearthstone.json) `recall CMSG_USE_ITEM 306 spell=8690`

<a id="e58"></a>58. **item_use · Refusal** [`item_use`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/item_use.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/item_use.json) `too_low CMSG_USE_ITEM 274 reason=1`

<a id="e59"></a>59. **meeting_stone · Interaction** [`meeting_stone`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/meeting_stone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/meeting_stone.json) `join_alone CMSG_MEETINGSTONE_JOIN → lead 661 area=719 target=stone`

<a id="e60"></a>60. **meeting_stone · Multiplayer** [`meeting_stone`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/meeting_stone.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/meeting_stone.json) `lead join_party CMSG_MEETINGSTONE_JOIN → second 661 area=719`

<a id="e61"></a>61. **corpse_loot · Success** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/corpse_loot.json) `take_item CMSG_AUTOSTORE_LOOT_ITEM 358 entry=5206`

<a id="e62"></a>62. **corpse_loot · Refusal** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/corpse_loot.json) `too_far CMSG_LOOT 352 error=4`

<a id="e63"></a>63. **corpse_loot · Interaction** [`corpse_loot`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/corpse_loot.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/corpse_loot.json) `too_far CMSG_LOOT 352 loot_type=0 target=distant`

<a id="e64"></a>64. **loot_collection · Success** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/loot_collection.json) `master_gives CMSG_LOOT_MASTER_GIVE → lead 358 entry=5206`

<a id="e65"></a>65. **loot_collection · Interaction** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/loot_collection.json) `release_roll_corpse CMSG_LOOT_RELEASE → lead 353 result=1 target=roll_corpse`

<a id="e66"></a>66. **loot_collection · Multiplayer** [`loot_collection`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/loot_collection.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/loot_collection.json) `lead leader_passes CMSG_LOOT_ROLL → member 674 roll_marker=128`

<a id="e67"></a>67. **world_loot · Success** [`loot_dragons_eye`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/loot_dragons_eye.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/loot_dragons_eye.json) `disenchant CMSG_CAST_SPELL 306 spell=13262`

<a id="e68"></a>68. **world_loot · Interaction** [`loot_muddy_churning_waters`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/loot_muddy_churning_waters.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/loot_muddy_churning_waters.json) `open CMSG_GAMEOBJ_USE 352 loot_type=3 target=pool`

<a id="e69"></a>69. **mail_delivery · Success** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/mail_delivery.json) `send_letter CMSG_SEND_MAIL → first 569 error=0`

<a id="e70"></a>70. **mail_delivery · Refusal** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/mail_delivery.json) `unknown_receiver CMSG_SEND_MAIL → first 569 error=4`

<a id="e71"></a>71. **mail_delivery · Interaction** [`mail_delivery`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/mail_delivery.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/mail_delivery.json) `unknown_receiver CMSG_SEND_MAIL → first 569 action=0 target=box`

<a id="e72"></a>72. **mailbox · Success** [`mailbox`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/mailbox.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/mailbox.json) `delete CMSG_MAIL_DELETE → owner 569 error=0`

<a id="e73"></a>73. **mailbox · Interaction** [`mailbox`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/mailbox.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/mailbox.json) `empty_list CMSG_GET_MAIL_LIST → owner 571 mail_count=0 target=box`

<a id="e74"></a>74. **active_mover · Multiplayer** [`active_mover`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/active_mover.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/active_mover.json) `mover release CMSG_MOVE_NOT_ACTIVE_MOVER → watcher 183 position.y=14502.0`

<a id="e75"></a>75. **character_movement · Multiplayer** [`character_movement`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/character_movement.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/character_movement.json) `walker walk walk → watcher 181 position.y=14500.0`

<a id="e76"></a>76. **failed_transfer · Refusal** [`failed_transfer`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/failed_transfer.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/failed_transfer.json) `full MSG_MOVE_WORLDPORT_ACK → late 64 reason=1`

<a id="e77"></a>77. **movement_receipts · Multiplayer** [`movement_receipts`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/movement_receipts.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/movement_receipts.json) `runner acknowledge CMSG_FORCE_RUN_SPEED_CHANGE_ACK → watcher 205 speed=10.5`

<a id="e78"></a>78. **summon_response · Interaction** [`summon_ritual_accept`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/summon_ritual_accept.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/summon_ritual_accept.json) `accept CMSG_SUMMON_RESPONSE → subject 199 position.y=12000.0 target=caster`

<a id="e79"></a>79. **transport_movement · Multiplayer** [`transport_movement`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/transport_movement.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/transport_movement.json) `rider aboard MSG_MOVE_HEARTBEAT → watcher 238 transport_position.x=4.0`

<a id="e80"></a>80. **guild_petitions · Success** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_petitions.json) `buy_charter CMSG_PETITION_BUY → lead 358 entry=5863`

<a id="e81"></a>81. **guild_petitions · Refusal** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_petitions.json) `sign_own CMSG_PETITION_SIGN → lead 449 result=3`

<a id="e82"></a>82. **guild_petitions · Interaction** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_petitions.json) `list_charters CMSG_PETITION_SHOWLIST → lead 444 offers.0.cost=1000 target=master`

<a id="e83"></a>83. **guild_petitions · Multiplayer** [`guild_petitions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/guild_petitions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/guild_petitions.json) `lead offer_charter CMSG_OFFER_PETITION → one 447 signature_count=0`

<a id="e84"></a>84. **hunter_pet_lifecycle · Success** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/hunter_pet_lifecycle.json) `tame CMSG_CAST_SPELL 306 spell=1515`

<a id="e85"></a>85. **hunter_pet_lifecycle · Refusal** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/hunter_pet_lifecycle.json) `tame_again CMSG_CAST_SPELL 371 reason=5`

<a id="e86"></a>86. **hunter_pet_lifecycle · Interaction** [`hunter_pet_lifecycle`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/hunter_pet_lifecycle.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/hunter_pet_lifecycle.json) `tame CMSG_CAST_SPELL 377 command=1 target=beast`

<a id="e87"></a>87. **pet_commands · Interaction** [`pet_commands`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/pet_commands.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/pet_commands.json) `attack CMSG_PET_ACTION 316 reaction=2 target=totem`

<a id="e88"></a>88. **pet_stables · Interaction** [`pet_stables`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/pet_stables.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/pet_stables.json) `no_slot CMSG_STABLE_PET 627 result=6 target=master`

<a id="e89"></a>89. **pvp_flags_and_honor · State change** [`pvp_flags_and_honor`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/pvp_flags_and_honor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/pvp_flags_and_honor.json) `toggle_on CMSG_TOGGLE_PVP → flagger 169 objects.0.values.field_190=512 → toggle_off CMSG_TOGGLE_PVP → flagger 169 objects.0.values.field_190=0 GUID=5`

<a id="e90"></a>90. **pvp_flags_and_honor · Multiplayer** [`pvp_flags_and_honor`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/pvp_flags_and_honor.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/pvp_flags_and_honor.json) `flagger toggle_on CMSG_TOGGLE_PVP → watcher 169 objects.0.values.field_190=512`

<a id="e91"></a>91. **readable_pages · Refusal** [`readable_pages`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/readable_pages.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/readable_pages.json) `too_low CMSG_READ_ITEM 274 reason=1`

<a id="e92"></a>92. **quest_completion · Interaction** [`quest_completion`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_completion.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_completion.json) `incomplete CMSG_QUESTGIVER_COMPLETE_QUEST 395 entry=7 target=marshal`

<a id="e93"></a>93. **quest_log · State change** [`quest_log`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_log.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_log.json) `swap CMSG_QUESTLOG_SWAP_QUEST 169 objects.0.values.field_198=15 → swap_back CMSG_QUESTLOG_SWAP_QUEST 169 objects.0.values.field_198=7 GUID=19`

<a id="e94"></a>94. **quest_offers · Interaction** [`quest_area_condition`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_area_condition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_area_condition.json) `status CMSG_QUESTGIVER_STATUS_QUERY 387 status=5 target=giver`

<a id="e95"></a>95. **quest_progress · Success** [`quest_creature_credit`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_creature_credit.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_creature_credit.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=4921`

<a id="e96"></a>96. **quest_progress · Refusal** [`quest_progress`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_progress.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_progress.json) `missing_prerequisite CMSG_QUESTGIVER_ACCEPT_QUEST 399 reason=0`

<a id="e97"></a>97. **quest_progress · Interaction** [`quest_alive_condition`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_alive_condition.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_alive_condition.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=3382 target=giver`

<a id="e98"></a>98. **quest_progress · State change** [`quest_keeshan_respawn`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_keeshan_respawn.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_keeshan_respawn.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=219 → abandon CMSG_QUESTLOG_REMOVE_QUEST 169 objects.0.values.field_198=0 GUID=3`

<a id="e99"></a>99. **quest_reward · Success** [`quest_aurora_book`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_aurora_book.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_aurora_book.json) `reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=5247`

<a id="e100"></a>100. **quest_reward · Interaction** [`quest_aurora_book`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_aurora_book.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_aurora_book.json) `reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=5247 target=aurora`

<a id="e101"></a>101. **quest_reward · State change** [`quest_reward`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_reward.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_reward.json) `accept CMSG_QUESTGIVER_ACCEPT_QUEST 169 objects.0.values.field_198=2158 → turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 169 objects.0.values.field_198=0 GUID=60`

<a id="e102"></a>102. **quest_sharing · Multiplayer** [`quest_sharing`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/quest_sharing.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/quest_sharing.json) `fellow decline MSG_QUEST_PUSH_RESULT → sharer 630 message=3`

<a id="e103"></a>103. **faction_preferences · Reconnect** [`faction_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/faction_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/faction_preferences.json) `relog reconnect → diplomat 566`

<a id="e104"></a>104. **faction_preferences · State on return** [`faction_preferences`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/faction_preferences.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/faction_preferences.json) `relog reconnect → diplomat 290 factions.1.flags=2`

<a id="e105"></a>105. **reputation_gain · Success** [`reputation_gain`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/reputation_gain.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/reputation_gain.json) `below_level CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=244`

<a id="e106"></a>106. **reputation_gain · Interaction** [`reputation_gain`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/reputation_gain.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/reputation_gain.json) `below_level CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=244 target=gnoll_ender`

<a id="e107"></a>107. **skill_progression · Success** [`skill_enchant_bracer`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/skill_enchant_bracer.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/skill_enchant_bracer.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 435 spell=7414`

<a id="e108"></a>108. **skill_progression · Interaction** [`skill_enchant_bracer`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/skill_enchant_bracer.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/skill_enchant_bracer.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 299 spell=7411 target=trainer`

<a id="e109"></a>109. **skill_progression · State change** [`skill_enchant_bracer`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/skill_enchant_bracer.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/skill_enchant_bracer.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 169 objects.0.values.field_758=4915201 → enchant CMSG_CAST_SPELL 169 objects.0.values.field_758=4915202 GUID=3`

<a id="e110"></a>110. **friends_and_ignores · Interaction** [`friends_and_ignores`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/friends_and_ignores.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/friends_and_ignores.json) `remove_friend CMSG_DEL_FRIEND → owner 104 result=5 target=other`

<a id="e111"></a>111. **cast_and_interrupt · Success** [`cast_and_interrupt`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/cast_and_interrupt.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/cast_and_interrupt.json) `finish CMSG_CAST_SPELL 306 spell=5504`

<a id="e112"></a>112. **cast_and_interrupt · Refusal** [`cast_and_interrupt`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/cast_and_interrupt.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/cast_and_interrupt.json) `bad_target CMSG_CAST_SPELL 304 result=2`

<a id="e113"></a>113. **cast_and_interrupt · Interaction** [`spell_direct_damage_outcomes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/spell_direct_damage_outcomes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/spell_direct_damage_outcomes.json) `cast CMSG_CAST_SPELL 305 spell=2948 target=target`

<a id="e114"></a>114. **diminishing_returns · Success** [`repeated_tidal_stun`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/repeated_tidal_stun.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/repeated_tidal_stun.json) `challenge CMSG_CAST_SPELL → challenger 306 spell=7266`

<a id="e115"></a>115. **diminishing_returns · Interaction** [`repeated_tidal_stun`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/repeated_tidal_stun.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/repeated_tidal_stun.json) `challenge CMSG_CAST_SPELL → challenger 304 result=0 target=challenged`

<a id="e116"></a>116. **diminishing_returns · Multiplayer** [`repeated_tidal_stun`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/repeated_tidal_stun.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/repeated_tidal_stun.json) `challenged accept CMSG_DUEL_ACCEPTED → challenger 695 countdown_ms=3000`

<a id="e117"></a>117. **spell_cast_kinds · Success** [`block_both_strikes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/block_both_strikes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/block_both_strikes.json) `challenge CMSG_CAST_SPELL → challenger 306 spell=7266`

<a id="e118"></a>118. **spell_cast_kinds · Refusal** [`block_both_strikes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/block_both_strikes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/block_both_strikes.json) `challenge_again CMSG_CAST_SPELL → challenger 304 result=2`

<a id="e119"></a>119. **spell_cast_kinds · Interaction** [`block_both_strikes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/block_both_strikes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/block_both_strikes.json) `challenge CMSG_CAST_SPELL → challenger 304 result=0 target=challenged`

<a id="e120"></a>120. **spell_cast_kinds · Multiplayer** [`block_both_strikes`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/block_both_strikes.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/block_both_strikes.json) `challenged accept CMSG_DUEL_ACCEPTED → challenger 695 countdown_ms=3000`

<a id="e121"></a>121. **spell_cooldowns · Success** [`frost_nova_shared_cooldown`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/frost_nova_shared_cooldown.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/frost_nova_shared_cooldown.json) `rank_one CMSG_CAST_SPELL 306 spell=122`

<a id="e122"></a>122. **spell_cooldowns · Refusal** [`frost_nova_shared_cooldown`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/frost_nova_shared_cooldown.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/frost_nova_shared_cooldown.json) `rank_two_not_ready CMSG_CAST_SPELL 304 result=2`

<a id="e123"></a>123. **spell_learning_links · Success** [`spell_learning_links`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/spell_learning_links.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/spell_learning_links.json) `linked_reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=6086`

<a id="e124"></a>124. **spell_learning_links · Interaction** [`spell_learning_links`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/spell_learning_links.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/spell_learning_links.json) `linked_reward CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=6086 target=ender`

<a id="e125"></a>125. **talent_learning · Interaction** [`talent_learning`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/talent_learning.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/talent_learning.json) `reset_nothing_spent MSG_TALENT_WIPE_CONFIRM 682 cost=10000 target=trainer`

<a id="e126"></a>126. **taxi_chains · Success** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_chains.json) `flight CMSG_ACTIVATETAXIEXPRESS 430 result=0`

<a id="e127"></a>127. **taxi_chains · Refusal** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_chains.json) `wrong_start CMSG_ACTIVATETAXIEXPRESS 430 result=4`

<a id="e128"></a>128. **taxi_chains · Interaction** [`taxi_chains`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/taxi_chains.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_chains.json) `wrong_start CMSG_ACTIVATETAXIEXPRESS 430 result=4 target=flight_master`

<a id="e129"></a>129. **taxi_single_hop · Success** [`taxi_single_hop`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/taxi_single_hop.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_single_hop.json) `flight CMSG_ACTIVATETAXI 430 result=0`

<a id="e130"></a>130. **taxi_single_hop · Interaction** [`taxi_single_hop`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/taxi_single_hop.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_single_hop.json) `status CMSG_TAXINODE_STATUS_QUERY 427 known=1 target=flight_master`

<a id="e131"></a>131. **taxi_single_hop · Reconnect** [`taxi_single_hop__reconnect`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/generated/taxi_single_hop__reconnect.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/taxi_single_hop__reconnect.json) `flight reconnect → actor 566 at 40254 ms`

<a id="e132"></a>132. **direct_trade · Multiplayer** [`direct_trade`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/direct_trade.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/direct_trade.json) `alice initiate CMSG_INITIATE_TRADE → bob 288 status=1`

<a id="e133"></a>133. **trainer_offers · Interaction** [`trainer_offers`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/trainer_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/trainer_offers.json) `list CMSG_TRAINER_LIST 433 trainer_type=0 target=trainer`

<a id="e134"></a>134. **trainer_purchases · Success** [`profession_alchemy`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/profession_alchemy.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/profession_alchemy.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 435 spell=2275`

<a id="e135"></a>135. **trainer_purchases · Refusal** [`trainer_purchases`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/trainer_purchases.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/trainer_purchases.json) `level_too_low CMSG_TRAINER_BUY_SPELL 436 reason=2`

<a id="e136"></a>136. **trainer_purchases · Interaction** [`profession_alchemy`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/profession_alchemy.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/profession_alchemy.json) `buy_apprentice CMSG_TRAINER_BUY_SPELL 299 spell=2259 target=trainer`

<a id="e137"></a>137. **trainer_purchases · State change** [`trainer_purchases`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/trainer_purchases.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/trainer_purchases.json) `buy CMSG_TRAINER_BUY_SPELL 169 objects.0.values.field_1176=10 → buy_exact CMSG_TRAINER_BUY_SPELL 169 objects.0.values.field_1176=0 GUID=3`

<a id="e138"></a>138. **vendor_offers · Refusal** [`vendor_offers`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_offers.json) `condition_refusal CMSG_BUY_ITEM 421 reason=0`

<a id="e139"></a>139. **vendor_offers · Interaction** [`vendor_offers`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_offers.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_offers.json) `condition_list CMSG_LIST_INVENTORY 415 items.0.entry=3371 target=alchemist`

<a id="e140"></a>140. **vendor_transactions · Success** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_transactions.json) `buy CMSG_BUY_ITEM 358 entry=2320`

<a id="e141"></a>141. **vendor_transactions · Refusal** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_transactions.json) `too_little_money CMSG_BUY_ITEM 421 reason=2`

<a id="e142"></a>142. **vendor_transactions · Interaction** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_transactions.json) `browse CMSG_LIST_INVENTORY 415 items.0.entry=7005 target=vendor`

<a id="e143"></a>143. **vendor_transactions · State change** [`vendor_transactions`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/vendor_transactions.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/vendor_transactions.json) `buy CMSG_BUY_ITEM 169 objects.0.values.field_1176=0 → sell CMSG_SELL_ITEM 169 objects.0.values.field_1176=26 GUID=8`

<a id="e144"></a>144. **character_leveling · Success** [`level_sarkoth`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/level_sarkoth.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/level_sarkoth.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 401 entry=790`

<a id="e145"></a>145. **character_leveling · Interaction** [`level_sarkoth`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/level_sarkoth.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/level_sarkoth.json) `turn_in CMSG_QUESTGIVER_CHOOSE_REWARD 464 kind=1 target=hanazua`

<a id="e146"></a>146. **game_events · Success** [`game_event_ai_39_start`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/game_event_ai_39_start.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/game_event_ai_39_start.json) `kiss_reveler CMSG_TEXT_EMOTE 306 spell=25947`

<a id="e147"></a>147. **game_events · Interaction** [`game_event_39_start`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/game_event_39_start.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/game_event_39_start.json) `reveler_greeting CMSG_GOSSIP_HELLO 381 text_id=8137 target=reveler`

<a id="e148"></a>148. **instance_reset · Reconnect** [`instance_reset`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/instance_reset.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/instance_reset.json) `arrive reconnect → owner 566`

<a id="e149"></a>149. **zone_weather · Reconnect** [`zone_weather`](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/scenarios/zone_weather.toml) [Golden](https://github.com/LyraCoreProject/wire-harness/blob/46d61732c87048182ae510e374e860f533d19620/traces/zone_weather.json) `reenter_champions_hall reconnect → visitor 566`
