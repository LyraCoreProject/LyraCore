import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { ClaimRegistry } from "../lib/authoring.ts";
import { buildClaim, spellKey } from "../lib/delta.ts";
import { DeltaRefusal, BaseDataError } from "../lib/refusals.ts";
import { BaseSnapshot } from "../lib/snapshot.ts";
import { SPELL_COLUMNS, SPELL_EFFECT_COLUMNS } from "../lib/schema.ts";

const SNAPSHOT_PATH = join(import.meta.dir, "fixtures", "base-snapshot.json");

const BOLT = 133;
const FIXTURE_SPELL = 50_000;
const PACKAGE_SPELL = 6_000_100;

function registry(): ClaimRegistry {
  const snapshot = BaseSnapshot.parse(
    readFileSync(SNAPSHOT_PATH, "utf8"),
    SNAPSHOT_PATH,
  );
  return new ClaimRegistry(snapshot);
}

function refusalKind(run: () => void): string {
  try {
    run();
  } catch (error) {
    if (error instanceof DeltaRefusal) return error.kind;
    throw error;
  }
  throw new Error("expected a refusal");
}

test("an assignment on an existing spell claims that column and no other", () => {
  const claims = registry();
  claims.spell(BOLT).set("cooldownMs", 1500);

  const emitted = claims.claims();

  expect(emitted).toHaveLength(1);
  expect(emitted[0]!.operation).toBe("update");
  expect([...emitted[0]!.fields.keys()]).toEqual(["cooldown_ms"]);
});

test("a spell read but never assigned contributes no claim", () => {
  const claims = registry();
  claims.spell(BOLT);

  expect(claims.claims()).toHaveLength(0);
});

test("a clone carries the whole row and every effect the source has", () => {
  const claims = registry();
  claims.spell(BOLT).clone(PACKAGE_SPELL);

  const emitted = claims.claims();

  expect(emitted).toHaveLength(3);
  const header = emitted.find((c) => c.key.kind === "spell")!;
  expect(header.operation).toBe("insert");
  expect([...header.fields.keys()].sort()).toEqual(
    Object.values(SPELL_COLUMNS)
      .map((column) => column.column)
      .sort(),
  );
  for (const effect of emitted.filter((c) => c.key.kind === "spellEffect")) {
    expect(effect.operation).toBe("insert");
    expect(effect.fields.size).toBe(Object.keys(SPELL_EFFECT_COLUMNS).length);
  }
});

test("a cloned effect keeps the source's effect index, so its packed key follows", () => {
  const claims = registry();
  claims.spell(BOLT).clone(PACKAGE_SPELL);

  const indexes = claims
    .claims()
    .filter((c) => c.key.kind === "spellEffect")
    .map((c) => (c.key.kind === "spellEffect" ? c.key.effectIndex : -1));

  expect(indexes.sort()).toEqual([0, 1]);
});

test("a clone reads the source's values and an assignment overwrites just that column", () => {
  const claims = registry();
  const nova = claims.spell(BOLT).clone(PACKAGE_SPELL);
  nova.set("cost", 40);

  const header = claims.claims().find((c) => c.key.kind === "spell")!;

  expect(header.fields.get("cost")).toEqual({ type: "u32", value: 40 });
  expect(header.fields.get("cast_time_ms")).toEqual({ type: "u32", value: 2500 });
  expect(nova.get("name")).toBe("Test Bolt");
});

test("an inserted spell outside the Package Spell Range is refused", () => {
  expect(refusalKind(() => registry().spell(BOLT).clone(200_000))).toBe(
    "IdOutsidePackageRange",
  );
});

test("a fixture-reserved spell is refused even though the base data holds it", () => {
  expect(refusalKind(() => registry().spell(FIXTURE_SPELL))).toBe(
    "IdFixtureReserved",
  );
});

test("an effect index above the third slot is refused", () => {
  expect(
    refusalKind(() => registry().spell(BOLT).effect(3 as 0 | 1 | 2)),
  ).toBe("EffectIndexOutOfRange");
});

test("a primary-key column is never settable", () => {
  expect(
    refusalKind(() =>
      registry()
        .spell(BOLT)
        .set("spellId" as never, 1 as never),
    ),
  ).toBe("KeyColumnClaimed");
});

test("a column the table does not have is refused", () => {
  expect(
    refusalKind(() =>
      registry()
        .spell(BOLT)
        .set("sharpness" as never, 1 as never),
    ),
  ).toBe("UnknownField");
});

test("a value the column cannot hold is refused", () => {
  expect(refusalKind(() => registry().spell(BOLT).set("powerType", 300))).toBe(
    "ValueOutOfRange",
  );
  expect(refusalKind(() => registry().spell(BOLT).set("cost", -1))).toBe(
    "ValueOutOfRange",
  );
  expect(
    refusalKind(() => registry().spell(BOLT).set("familyFlags", -1n)),
  ).toBe("ValueOutOfRange");
});

test("two clones onto one identifier are refused", () => {
  expect(
    refusalKind(() => {
      const claims = registry();
      claims.spell(BOLT).clone(PACKAGE_SPELL);
      claims.spell(BOLT).clone(PACKAGE_SPELL);
    }),
  ).toBe("DuplicateClaim");
});

test("one spell read twice is one handle, so its columns merge into one claim", () => {
  const claims = registry();
  claims.spell(BOLT).set("cooldownMs", 1500);
  claims.spell(BOLT).set("gcdMs", 1000);

  const emitted = claims.claims();

  expect(emitted).toHaveLength(1);
  expect([...emitted[0]!.fields.keys()].sort()).toEqual(["cooldown_ms", "gcd_ms"]);
});

test("an insert that does not carry the whole row is refused, and names what is absent", () => {
  let refusal: DeltaRefusal | undefined;
  try {
    buildClaim(spellKey(PACKAGE_SPELL), "insert", new Map());
  } catch (error) {
    refusal = error as DeltaRefusal;
  }

  expect(refusal?.kind).toBe("IncompleteInsert");
  expect(refusal?.message).toContain("is_negative");
  expect(refusal?.message).not.toContain("proc_charges");
  expect(refusal?.message).toContain("name");
});

test("an update that states no change is refused", () => {
  expect(
    refusalKind(() => buildClaim(spellKey(BOLT), "update", new Map())),
  ).toBe("EmptyUpdate");
});

test("a spell another Package would have invented is not readable", () => {
  expect(() => registry().spell(PACKAGE_SPELL)).toThrow(BaseDataError);
});

test("an effect slot the base row does not fill cannot be claimed", () => {
  expect(() => registry().spell(BOLT).effect(2)).toThrow(BaseDataError);
});

test("a core synthetic slot does not block unrelated Datascripts or widen Package slots", () => {
  const input = JSON.parse(readFileSync(SNAPSHOT_PATH, "utf8"));
  const coreSpell = 21082;
  input.game_spell.push({ ...input.game_spell[0], spell_id: coreSpell });
  input.game_spell_effect.push({ ...input.game_spell_effect[0], spell_id: coreSpell, effect_index: 3 });
  const snapshot = BaseSnapshot.parse(JSON.stringify(input), "core synthetic fixture");
  const claims = new ClaimRegistry(snapshot);
  claims.spell(BOLT).clone(PACKAGE_SPELL);
  expect(claims.claims().length).toBeGreaterThan(1);
  expect(refusalKind(() => claims.spell(coreSpell))).toBe("EffectIndexOutOfRange");
});

test("a snapshot that lacks a column the first snapshots carried does not match this build", () => {
  for (const [table, column] of [
    ["game_spell", "proc_chance"],
    ["game_spell_effect", "enters_combat"],
  ] as const) {
    const input = JSON.parse(readFileSync(SNAPSHOT_PATH, "utf8"));
    delete input[table][0][column];
    expect(() => BaseSnapshot.parse(JSON.stringify(input), "stale fixture")).toThrow(
      `has no column \`${column}\``,
    );
  }
});

test("a snapshot written before an appended column existed reads its declared default", () => {
  const input = JSON.parse(readFileSync(SNAPSHOT_PATH, "utf8"));
  expect(input.game_spell[0].equipped_item_class).toBeUndefined();
  const snapshot = BaseSnapshot.parse(JSON.stringify(input), "older fixture");
  expect(snapshot.spell(input.game_spell[0].spell_id).get("equipped_item_class")).toEqual({
    type: "i32",
    value: -1,
  });
});

test("the snapshot rejects malformed effects even when no spell is read", () => {
  const input = JSON.parse(readFileSync(SNAPSHOT_PATH, "utf8"));
  input.game_spell_effect[1].base_points = "invalid";
  expect(() => BaseSnapshot.parse(JSON.stringify(input), "bad effect")).toThrow(/effect 1.*base_points/);
});
