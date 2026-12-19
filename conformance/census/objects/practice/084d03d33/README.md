# Object practice on 084d03d33

This rerun covers the 13 differences from [C36](../6f68db09e/). It leaves both original scores unchanged. Core was 084d03d33bb7302a8d9d94d0a5e7fa6c4490e168. The Argus Wasm SHA-256 was 9a16252499370f27a4cb3d0a1ff441a8ff4fedcc695f21a22771f038b6c6c496. Mapped comparisons used bb3105c97d676fcbf1bf494519c1ef3a55e4ae816da4ddc00304cb5a7bc48860 and static collision 69be3d57.

| Sample | Targeted | Action passes | Passes including login | Different on full comparison | Partial only |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 2 | 2 | 2 | 0 | 0 |
| 2 | 11 | 1 | 1 | 8 | 2 |

Both quest interactions matched. The cannon animation took 3600 ms on Core and 3609 and 3607 ms on the references. The separate cast completion took 5000 ms on Core. Both timers passed their own checks.

| Remaining observation | Full cases | Partial cases |
| --- | ---: | ---: |
| Extra health updates after damage and regeneration on adjacent ticks | 2 | 0 |
| Duplicate equipment creation and different update order | 4 | 2 |
| Button state arrived before the effect | 1 | 0 |
| One distant party member received an extra aura delta after pickup | 1 | 0 |

The equipment group includes three complete fishing comparisons and one other two-handed item. Only that item also differed in both damage bounds. All five fishing logins differed in field 46, with 4104 on the reference and 8 on Core. Two reference pairs included an open-water catch, so only the equipment comparison is usable there. An extended observation confirmed that the reset and object update both arrived at 7000 ms. It did not replace the original capture.

Four additional probes stay outside the 13. Two more pole equips showed the same duplicate creation and lacked verified pool catches. Two instance buttons reached their targets, but their packs omitted nearby actors and both logins lacked zone messages. Four portal setups stopped before comparison when SQL could not load the optional transport mesh.

The interrupted transfer left 33 files on Argus. Six reports passed Core revision, scenario hash and seed count checks. Three mapped cases had no report and ran on resumption. All 17 completed reports had zero property violations. No script tie was needed for a pass.
