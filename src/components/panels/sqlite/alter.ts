// SQLite's table definition in and out of the structure editor Table info shares with MySQL.
// What SQLite has no word for (auto_increment, comments, collations, engines) stays empty. A
// partial index's WHERE rides in the index comment, which SQLite has no other use for, so the
// editor shows it and the definition keeps it.

import type {
  MysqlTableDef,
  SqliteTableDef,
  SqliteTableOptions,
} from "../../../lib/types";

export function toEditable(def: SqliteTableDef): MysqlTableDef {
  return {
    columns: def.columns.map((c) => ({
      name: c.name,
      columnType: c.columnType,
      nullable: c.nullable,
      default: c.default,
      autoIncrement: false,
      onUpdate: null,
      invisible: false,
      generated: c.generated,
      comment: "",
      collation: null,
      srid: null,
      check: null,
    })),
    primaryKey: def.primaryKey,
    indexes: def.indexes.map((i) => ({
      name: i.name,
      kind: i.unique ? "unique" : "index",
      columns: i.columns.map((p) => ({
        name: p.name ?? "",
        prefix: null,
        desc: p.desc,
        expression: null,
      })),
      comment: i.where ?? "",
    })),
    options: {
      engine: null,
      collation: null,
      comment: "",
      autoIncrement: null,
      convert: false,
    },
  };
}

/** The editor's definition as SQLite's desired side: no stored SQL, which only the loaded side has. */
export function fromEditable(
  def: MysqlTableDef,
  options: SqliteTableOptions,
): SqliteTableDef {
  return {
    columns: def.columns.map((c) => ({
      name: c.name,
      renamedFrom: c.renamedFrom ?? null,
      columnType: c.columnType,
      nullable: c.nullable,
      default: c.default,
      generated: c.generated,
    })),
    primaryKey: def.primaryKey,
    indexes: def.indexes.map((i) => ({
      name: i.name,
      unique: i.kind === "unique",
      columns: i.columns.map((p) => ({
        name: p.name === "" ? null : p.name,
        desc: p.desc,
      })),
      where: i.comment === "" ? null : i.comment,
      sql: null,
    })),
    options,
    sql: "",
    triggers: [],
  };
}
