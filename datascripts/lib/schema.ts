import type { Spell, SpellEffect } from "../generated/types";
import catalogue from "./claim-columns.json" with { type: "json" };

export type FieldType =
  | "u8"
  | "u16"
  | "u32"
  | "u64"
  | "i32"
  | "f32"
  | "bool"
  | "string";

// Keys use generated names; column values use durable names.
export interface Column {
  readonly column: string;
  readonly type: FieldType;
  readonly defaultValue?: number | string | boolean;
}

interface CataloguedTable {
  readonly keyColumns: readonly string[];
  readonly columns: readonly Column[];
}

// The field types leave out each key and the columns `Table::unclaimable_columns` excludes.
export type SpellField = Exclude<keyof Spell, "spellId" | "maxDurationMs">;

export type SpellEffectField = Exclude<
  keyof SpellEffect,
  "id" | "spellId" | "effectIndex" | "pointsPerCombo"
>;

export const SPELL_TABLE = "game_spell";
export const SPELL_EFFECT_TABLE = "game_spell_effect";

function catalogued(table: string): CataloguedTable {
  const entry = (catalogue.tables as Record<string, CataloguedTable>)[table];
  if (!entry) throw new Error(`claim-columns.json catalogues no table \`${table}\``);
  return entry;
}

function byField<Field extends PropertyKey>(table: string): { readonly [K in Field]: Column } {
  return Object.fromEntries(
    catalogued(table).columns.map((column) => [snakeToCamel(column.column), column]),
  ) as { readonly [K in Field]: Column };
}

function snakeToCamel(column: string): string {
  return column.replace(/_([a-z0-9])/g, (_, next: string) => next.toUpperCase());
}

export const SPELL_COLUMNS = byField<SpellField>(SPELL_TABLE);
export const SPELL_EFFECT_COLUMNS = byField<SpellEffectField>(SPELL_EFFECT_TABLE);

export const SPELL_KEY_COLUMNS = catalogued(SPELL_TABLE).keyColumns;
export const SPELL_EFFECT_KEY_COLUMNS = catalogued(SPELL_EFFECT_TABLE).keyColumns;
