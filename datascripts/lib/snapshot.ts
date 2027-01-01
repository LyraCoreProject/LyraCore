import { MAX_SPELL_EFFECT_INDEX } from "./ids.ts";
import { BaseDataError } from "./refusals.ts";
import {
  SPELL_COLUMNS,
  SPELL_EFFECT_COLUMNS,
  type Column,
} from "./schema.ts";
import type { FieldValue } from "./canonical.ts";

const SNAPSHOT_VERSION = 1;
// The last column of each table the first version-1 snapshots carried. A snapshot written before a
// later column existed lacks it, and the row takes that column's declared default; a snapshot that
// lacks an earlier column does not match this build.
const LAST_ORIGINAL_COLUMN = { spell: "proc_charges", effect: "enters_combat" } as const;
// The core can use slot 3 for a synthetic effect; Package claims still stop at slot 2.
const CORE_SYNTHETIC_EFFECT_INDEX = 3;

export type BaseRow = ReadonlyMap<string, FieldValue>;

type ReadRow = () => BaseRow;
const spellColumns = Object.values(SPELL_COLUMNS);
const effectColumns = Object.values(SPELL_EFFECT_COLUMNS);

export class BaseSnapshot {
  private readonly spells: Map<number, ReadRow>;
  private readonly effects: Map<number, Map<number, ReadRow>>;

  private constructor(
    spells: Map<number, ReadRow>,
    effects: Map<number, Map<number, ReadRow>>,
  ) {
    this.spells = spells;
    this.effects = effects;
  }

  static parse(json: string, origin: string): BaseSnapshot {
    let root: unknown;
    try {
      root = JSON.parse(json);
    } catch (cause) {
      throw new BaseDataError(`${origin} is not valid JSON: ${cause}`);
    }
    if (typeof root !== "object" || root === null) {
      throw new BaseDataError(`${origin} is not a Base Snapshot`);
    }

    const record = root as Record<string, unknown>;
    if (record.version !== SNAPSHOT_VERSION) {
      throw new BaseDataError(
        `${origin} declares Base Snapshot version ${record.version}; this build reads version ${SNAPSHOT_VERSION}`,
      );
    }

    const spells = new Map<number, ReadRow>();
    for (const raw of expectArray(record.game_spell, origin, "game_spell")) {
      const spellId = expectNumber(raw, "spell_id", origin);
      spells.set(
        spellId,
        readRow(raw, spellColumns, LAST_ORIGINAL_COLUMN.spell, origin, `spell ${spellId}`),
      );
    }

    const effects = new Map<number, Map<number, ReadRow>>();
    for (const raw of expectArray(record.game_spell_effect, origin, "game_spell_effect")) {
      const spellId = expectNumber(raw, "spell_id", origin);
      const effectIndex = expectNumber(raw, "effect_index", origin);
      if (!Number.isInteger(effectIndex) || effectIndex < 0 || effectIndex > CORE_SYNTHETIC_EFFECT_INDEX) {
        throw new BaseDataError(
          `${origin}: spell ${spellId} carries an invalid core effect index ${effectIndex}; ` +
            `core effects stop at ${CORE_SYNTHETIC_EFFECT_INDEX}, Package claims at ${MAX_SPELL_EFFECT_INDEX}`,
        );
      }
      const slots = effects.get(spellId) ?? new Map<number, ReadRow>();
      slots.set(
        effectIndex,
        readRow(
          raw,
          effectColumns,
          LAST_ORIGINAL_COLUMN.effect,
          origin,
          `spell ${spellId} effect ${effectIndex}`,
        ),
      );
      effects.set(spellId, slots);
    }

    return new BaseSnapshot(spells, effects);
  }

  spell(spellId: number): BaseRow {
    const row = this.spells.get(spellId);
    if (!row) {
      throw new BaseDataError(
        `the Base Snapshot holds no spell ${spellId}. A Datascript reads base data only — it cannot ` +
          `see a row another Package invents, and it cannot clone a spell the import never loaded.`,
      );
    }
    return row();
  }

  effectsOf(spellId: number): ReadonlyMap<number, BaseRow> {
    const rows = new Map<number, BaseRow>();
    for (const [slot, read] of this.effects.get(spellId) ?? []) rows.set(slot, read());
    return rows;
  }

  get size(): { spells: number; effects: number } {
    let effects = 0;
    for (const slots of this.effects.values()) effects += slots.size;
    return { spells: this.spells.size, effects };
  }
}

function expectArray(
  value: unknown,
  origin: string,
  member: string,
): Record<string, unknown>[] {
  if (!Array.isArray(value)) {
    throw new BaseDataError(`${origin}: member \`${member}\` must be an array of rows`);
  }
  return value as Record<string, unknown>[];
}

function expectNumber(
  row: Record<string, unknown>,
  member: string,
  origin: string,
): number {
  const value = row[member];
  if (typeof value !== "number" || !Number.isInteger(value)) {
    throw new BaseDataError(`${origin}: row member \`${member}\` must be a whole number`);
  }
  return value;
}

function readRow(
  raw: Record<string, unknown>,
  columns: Column[],
  lastOriginalColumn: string,
  origin: string,
  where: string,
): ReadRow {
  // Validate the entire snapshot, but allocate field maps only for spells the Datascript reads.
  function fields(row?: Map<string, FieldValue>): void {
    let appended = false;
    for (const column of columns) {
      const value = raw[column.column] ?? (appended ? column.defaultValue : undefined);
      appended ||= column.column === lastOriginalColumn;
      if (value === undefined) {
        throw new BaseDataError(
          `${origin}: ${where} has no column \`${column.column}\`; the snapshot does not match this build's schema`,
        );
      }
      const checked = readValue(column, value, origin, where);
      if (row) row.set(column.column, checked);
    }
  }
  fields();
  return () => {
    const row = new Map<string, FieldValue>();
    fields(row);
    return row;
  };
}

function readValue(
  column: Column,
  value: unknown,
  origin: string,
  where: string,
): FieldValue {
  const refuse = () =>
    new BaseDataError(
      `${origin}: ${where} column \`${column.column}\` is not a \`${column.type}\``,
    );

  switch (column.type) {
    case "u64": {
      if (typeof value !== "string" || !/^\d+$/.test(value)) throw refuse();
      return { type: "u64", value: BigInt(value) };
    }
    case "bool":
      if (typeof value !== "boolean") throw refuse();
      return { type: "bool", value };
    case "string":
      if (typeof value !== "string") throw refuse();
      return { type: "string", value };
    case "f32":
      if (typeof value !== "number" || !Number.isFinite(value)) throw refuse();
      return { type: "f32", value: Math.fround(value) };
    default:
      if (typeof value !== "number" || !Number.isInteger(value)) throw refuse();
      return { type: column.type, value };
  }
}
