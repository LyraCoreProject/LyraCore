# Source-first review, 12 December 2026

The review found **301 additional gaps across 49 Behaviors** when comparing LyraCore
`c16fa4b8f` with [vmangos d9173eca](https://github.com/vmangos/core/tree/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src).
The [Feature Ledger](../features) at `05e6bbd14` includes those findings. It has 139 Behaviors
and 2,637 open entries, including questions that require a real client. A single missing rule
can explain many cases. The count does not estimate implementation effort.

Two subjects needed new Behaviors. The [Realm list](../features/connection/realm_list.toml)
can repeat one Account count across Realms. [Server notices](../features/world/server_notices.toml)
include restart countdowns, cancellations and optional automatic announcements. Neither has
a Golden Trace. The other three Behaviors without recordings are client security, instance
encounter state and restart recovery. The [Behavior report](behavior-coverage.md) links the
303 recordings at harness `46d61732c` to 134 Behaviors.

## Source scope

The [file review](2026-12-12-source-review.tsv) covers each of the 993 blobs under
`src/` once. File paths and Git blob hashes matched the complete pinned tree. Reviewers
started from assigned source paths, then compared representative rules with Core and the
Ledger. A second review revisited all 126 initially unresolved files.

| Disposition | Files | Interpretation |
| --- | ---: | --- |
| gap | 463 | A representative rule has a new or previously recorded gap. |
| handled | 129 | The cited path has a corresponding implementation. Other branches remain unverified. |
| excluded | 351 | The selected role falls outside the review or has no independent rule. The file review gives reasons. |
| unresolved | 50 | The review could not establish a reliable match, difference or exclusion. |

A file can contain hundreds of rules. A row describes one review decision and cannot
establish file-wide equivalence. Filter the TSV by `unresolved` for follow-up. A dash in
the Behavior column means no single owner was established. The TSV is a dated snapshot.
Use the Ledger to track and close gaps.

The largest remaining cluster concerns grid unloading, visibility, movement generators,
splines and terrain. Other open questions include event cancellation, AI selection,
database cleanup and the effect of timer and random-number helpers on their consumers.
The tree outside `src/` includes terrain and navigation extractors, dependencies and SQL
migrations. The review used a fixed World Source and did not validate that generation
pipeline, historical migrations, security internals or optional operator tooling.

## Independent checks

Each check below uses a different population. Results overlap. No combined percentage
would describe how much of vmangos LyraCore implements.

| Check | Evidence and remaining limits |
| --- | --- |
| Request dispatch | The [source inventory](source-coverage.md) accounts for 465 world request names, including four scope exclusions. The eight commands in `src/realmd/AuthSocket.cpp` belong to a separate protocol. The review covered Realm listing and left the four logon and reconnect commands and three patch-transfer commands outside the gameplay comparison. |
| Outgoing packets | Of 441 SMSG and MSG names, 350 were potential gameplay outputs after excluding 81 without identified sends and 10 protocol, privileged or inactive cases. The recordings contain 225 of those 350, including opening and observer packets. The other 125 need reachability or recording checks. A recorded opcode alone does not verify the trigger, audience, ordering or fields. |
| World Source | The immutable snapshot `464179081673cfd240f7ffe7f0daf96bca0b5a70` has 175 world tables and 2,123 columns, excluding SQLite internals. The initial table review left 101 representative mappings unresolved. Column-name searches cannot prove semantic use. Confirmed differences include creature group limits, quest greetings and localized map markers. |
| Client data | Of 158 DBC filenames, four were empty placeholders. All 46 active build-5875 loader tables had matching field counts. Of 638 field positions, 365 were retained or used as indexes. Sixteen file mappings remained unresolved. For example, bank slots five and six cost 50 and 100 gold in the reference data and 25 gold each in Core. |
| Configuration | The review grouped 498 shipped settings and 1,003 patch or build gate lines into 99 families. Of those, 34 remained unresolved. The shipped configuration and the fallback for an absent key can differ. No live settings were inspected. |
| Persistence | All 21 login queries and 19 additional save or recovery families were screened. Seventeen remained unresolved. Test actual interruption, restart and transfer boundaries before claiming durable equivalence. |
| Interactions | Fourteen selected timer and callback interactions exposed six gaps, including movement delaying drowning damage and camera changes after possession ends. This sample does not bound the total number of interactions. |

## Hardcoded rules

A syntax scan of 977 C++ sources and headers found 18,805 candidate definitions. It included
inactive code and 279 definitions with parse errors. Virtual methods, overrides and
name patterns identified 6,515 possible callbacks. These are discovery leads. The scan
cannot resolve every macro, build gate, indirect call or runtime dispatch.

- The two spell effect switches in `SpellEffects.cpp` had 174 outer spell-ID labels.
  Reviewers associated 159 with new findings, five with existing gaps and one with a
  handled path. Five were excluded. The four unresolved IDs were 23383, 23384, 27517
  and 17251. The Berserking icon selector was separate.
- In `SpellAuras.cpp`, 74 of 502 screened numeric occurrences remained unresolved.
  The debuff priority switch alone contained 238 labels, including two short IDs missed
  by the initial search. A missing eviction policy counts as one rule.
- All 353 case labels in `ObjectMgr::CorrectItemEffects` were inactive for patch 10.
  The remaining corrections changed none of 7,447 populated spell slots across 17,707
  selected item templates. Older patches and custom data were outside this comparison.

## Implementation handoff

Begin with confirmed Ledger entries and add a failing comparison for the observed rule.
For example, check the exact price charged for each bank slot, an offline timed quest
on return, or a battleground participant's return position after a restart. Pair
success and refusal cases where possible. Keep the unresolved source paths open until
the affected consumer and an observable result are identified. No new server runs or
implementation changes contributed to this review.
