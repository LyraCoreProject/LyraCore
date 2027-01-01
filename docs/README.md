# Docs

Each page has one job. When two pages seem to disagree, the code wins, then the page named as the
authority below. [Danger zones](./danger-zones.md) is the authority for traps, schema migrations
and publishing. [The Package API](./package-api.md) is the authority for the Package contract.

| Doc | Kind | Read it when |
| --- | --- | --- |
| [Project overview](../README.md) | Guide | You want to install LyraCore or see how it works |
| [SECURITY.md](../SECURITY.md) | Policy | You check supported deployments or report a vulnerability |
| [SUPPORT.md](../SUPPORT.md) | Guide | You need help or want to report a problem |
| [CORE_TERMS.md](../CORE_TERMS.md) | Glossary | You make your first change |
| [CONTEXT.md](../CONTEXT.md) | Glossary | You look up a subsystem or retired term, or search the combined index |
| [CODING_STANDARDS.md](../CODING_STANDARDS.md) | Reference | You implement, refactor or review code, or run the comment review |
| [CONTRIBUTING.md](../CONTRIBUTING.md) | Reference | You file an issue or open a pull request (issue shape, what gets in) |
| [quickstart.md](./quickstart.md) | How-to | You choose between the Official Release and the source |
| [quickstart-release.md](./quickstart-release.md) | How-to | You run a Realm from the Official Release and connect a client |
| [updating.md](./updating.md) | How-to | You move a Realm to a later release, such as from 0.1 to 0.2, or go back |
| [release-notes-0.2.md](./release-notes-0.2.md) | Reference | You decide whether to run 0.2, or want its known limits |
| [release-notes-0.1.md](./release-notes-0.1.md) | Reference | Your Realm runs 0.1, or you look up what a 0.1 release changed |
| [commands.md](./commands.md) | Reference | You want to know which chat commands work and who can use them |
| [quickstart-source.md](./quickstart-source.md) | How-to | You set up a Source Checkout, run a local Realm and connect a client |
| [requirements.md](./requirements.md) | Reference | The installer or `doctor` reports something missing, or you set up by hand |
| [importing-the-world.md](./importing-the-world.md) | How-to | You replace the fixture with the imported world |
| [development-reload.md](./development-reload.md) | How-to | You change Module code while a client stays connected |
| [lan-play.md](./lan-play.md) | How-to | A client on another machine connects, or you weigh exposing a port |
| [releasing.md](./releasing.md) | How-to | You build a Release, or make and check the Official Release |
| [local-realm.md](./local-realm.md) | Reference | You run, update or check a local Realm, or need its files and Operator identity |
| [troubleshooting.md](./troubleshooting.md) | Runbook | `doctor` fails, or the client does not connect or log in |
| [windows.md](./windows.md) | How-to | You run the Realm in WSL2 on Windows |
| [triage.md](./triage.md) | Runbook | An agent helps someone with a problem: it finds the cause and drafts a report |
| [agents/triage-cases.md](./agents/triage-cases.md) | Verification | You change the triage playbook and check that agents still follow it |
| [danger-zones.md](./danger-zones.md) | Reference, authority | You change a schema, publish, or touch a §1 trap |
| [architecture.md](./architecture.md) | Reference | You need to know where a responsibility lives |
| [schema.md](./schema.md) | Reference | You add or change a table |
| [Conformance Audit baseline](../conformance/reports/2026-10-28-c5.md) | Verification | You check measured rule and data signatures and reference stability |
| [White melee Roll Conformance](../conformance/reports/2026-11-05-white-melee.md) | Verification | You check source-derived rates, delivered counts, cost or strictness |
| [Spell Roll Conformance](../conformance/reports/2026-11-05-spell-rolls.md) | Verification | You check the pinned spell rates or the blocked core measurement |
| [Feature Ledger](../conformance/README.md) | Reference | You add or assess a conformance Behavior and its evidence requirements |
| [climb-conformance](../.claude/skills/climb-conformance/SKILL.md) | Agent skill, maintainers | You implement a ranked Behavior or author its scenario |
| [contribute-fix](../.claude/skills/contribute-fix/SKILL.md) | Agent skill | An agent takes a known gap or a bug fix from a fork to a pull request |
| [Agent evals](../evals/agents/README.md) | How-to | You change `AGENTS.md`, a skill or another page that agents follow |
| [testing.md](./testing.md) | Reference | You run CI checks locally or choose a verification rung |
| [benilla-compatibility.md](./benilla-compatibility.md) | Reference | You change packet layouts or the opcode inventory |
| [native-operations.md](./native-operations.md) | Runbook | An Operator updates a deployed Realm, or bans an Account |
| [operations/disk-policy.md](./operations/disk-policy.md) | Runbook | You check built-in pruning, plan disk space or maintain a legacy disk monitor |
| [operations/vmap-rollout.md](./operations/vmap-rollout.md) | Runbook | A maintainer enables exact collision on a Realm |
| [operations/terrain-rollout.md](./operations/terrain-rollout.md) | Runbook | An Operator upgrades a Realm to terrain and navigation Geometry Generations or imports either |
| [data-ingestion.md](./data-ingestion.md) | How-to | You run importer stages or read a dry run |
| [operator-content-api.md](./operator-content-api.md) | Reference | A world editor edits spawns, templates, vendor offers or creature lists on a running Realm |
| [world-editor.md](./world-editor.md) | How-to | You edit spawns, items, creatures or spells on a local Realm with `lyracore editor` |
| [migrating-to-native-host.md](./migrating-to-native-host.md) | How-to | You port a Gateway-era branch, Package or local Realm |
| [Packages](../packages/README.md) | Guide | You install or create a Package |
| [package-api.md](./package-api.md) | Reference, authority | You write or review a Package |
| [package-delta-format.md](./package-delta-format.md) | Reference | You read or produce a Package Delta |
| [runtime-script-host.md](./runtime-script-host.md) | Reference | You change the Lua host for Runtime Scripts |
| [module-build.md](./module-build.md) | Reference | You change Package discovery in `module/build.rs` |
| [instance-lifecycle.md](./instance-lifecycle.md) | Reference | You change Instance leases, population or removal |
| [character-transfer.md](./character-transfer.md) | Reference | You change a cross-Shard Transfer or recover one that is stuck |
| [character-migration.md](./character-migration.md) | Reference | You migrate Characters from vmangos or cmangos, or change the migration reducers |
| [recipes/add-an-opcode.md](./recipes/add-an-opcode.md) | How-to | You handle a new client opcode |
| [recipes/add-a-spell-effect.md](./recipes/add-a-spell-effect.md) | How-to | You implement a spell effect |
| [AGENTS.md](../AGENTS.md) | Instructions | You work on the repository with a coding agent |
| [CLAUDE.md](../CLAUDE.md) | Instructions | You use Claude Code in this checkout |
| [agents/maintainer.md](./agents/maintainer.md) | Runbook | An agent works for a maintainer |
| [agents/cross-repo-cli.md](./agents/cross-repo-cli.md) | How-to | A change spans this repository and `lyracore-cli` |
| [adr/0001-ship-tools-not-data.md](./adr/0001-ship-tools-not-data.md) | Decision record | You decide what data LyraCore can ship |
| [adr/0002-opt-in-pinned-classic-db-pull.md](./adr/0002-opt-in-pinned-classic-db-pull.md) | Decision record | You need the history of the classic-db fetch that ADR 0004 replaced |
| [adr/0003-parse-world-data-never-execute.md](./adr/0003-parse-world-data-never-execute.md) | Decision record | You change how the importer reads source data |
| [adr/0004-import-world-data-from-vmangos.md](./adr/0004-import-world-data-from-vmangos.md) | Decision record | You update the vmangos World Source or its Source Profile |
| [adr/0005-1-12-conformance.md](./adr/0005-1-12-conformance.md) | Decision record | You change conformance scenarios, evidence or the Feature Ledger |
| [adr/0006-relay-motion-in-the-native-host.md](./adr/0006-relay-motion-in-the-native-host.md) | Decision record | You change Motion Permits, heartbeat sampling or movement delivery |
| [adr/0007-statistical-roll-conformance.md](./adr/0007-statistical-roll-conformance.md) | Decision record | You derive expected roll rates or change statistical conformance |
| [adr/0008-per-feature-cross-shard-retries.md](./adr/0008-per-feature-cross-shard-retries.md) | Decision record | You check per-feature revision fences or the history of delivery retries |
| [adr/0009-migrate-characters-from-mangos-servers.md](./adr/0009-migrate-characters-from-mangos-servers.md) | Decision record | You change how the Module translates MaNGOS Accounts and Characters |
| [adr/0010-peer-call-channel.md](./adr/0010-peer-call-channel.md) | Decision record | You add or change a cross-Shard call, report or retry |
| [adr/0011-load-world-data-through-one-row-loader.md](./adr/0011-load-world-data-through-one-row-loader.md) | Decision record | You change how the importer, Package Deltas or the Operator Content API write world-data rows |
| [adr/0012-narrow-unit-rows.md](./adr/0012-narrow-unit-rows.md) | Decision record | You change how `game_world_entity` is written, the creature advance pass or how combat reads modifiers |
| [adr/0013-volatile-tables.md](./adr/0013-volatile-tables.md) | Decision record | You add a table, or change what a restart keeps or how the world is rebuilt |
| [adr/](./adr/) | Decision records | You want the reason behind a standing decision |
| [verify-lyracore checks](../.claude/skills/verify-lyracore/checks.md) | Checklist | A change needs a check on a real 1.12.1 client |
