# COMBINED30 practice gates

The [63 disclosed checks](checks.tsv) cover the previously widespread causes. Each row reports the relevant sequence in wire order, across packet boundaries. The first two columns of observations are independent reference runs. The last is a new disposable Core replay.

| Check | Cases satisfying the check | Evidence |
| --- | ---: | --- |
| Signed item (crafts) | 21/21 | Unsigned item CREATE, item push 358, creator field 10 VALUES in that order on all three runs. Product and inventory slot also agree. |
| Skinnable death (corpse) | 27/27 | After health reaches zero the last field 46 contains the skinning bit 0x4000000 and clears combat 0x80000 on all three runs. |
| Repeated tap (dup) | 15/15 | Fifteen additional previously affected creatures reached death with a tap. No consecutive 12,12 in field 143 on Core. Other field transitions are shown for review. |

**Correction after scoring began.** The three targeted checks cleared. My original gate conclusion missed a separate widespread profession defect. The opening comparison saved skill words but the practice summary omitted them. [Opening readback](opening.tsv) shows step 4 on the reference and 0 on Core in 20 of the 21 selected spell cases. The [preceding full practice](../practice-656c9bc64/opening.tsv) already showed this in 44 cases. The spell gate should have stayed closed. The fixed build choice and the frozen scores stand.

These are targeted checks. They do not establish complete parity on any draw or change an earlier score.

The scored revision is ca879acbbe44861c1dd1071e131730f452f45ec7. The shared conformance Wasm was built at 73c554d74 before two fixture changes. SHA-256 is d6f5d87d441482336c1eb3788bec7276a63a550255acd564755caecbc2b65fe6. Each replay used a fresh database with COMBINED30 World inputs. The full export manifest SHA-256 is 91485c9786f9712786ba3f511f48a9ef1f10ab8f8e1e8711e63d70606517a833.
