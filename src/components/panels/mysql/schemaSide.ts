import type { Connection } from "../../../lib/types";

/** One side of a comparison: a database (SQLite: `main` or an attached one), or one table or view of it; PostgreSQL: a schema of it. */
export interface Side {
  conn: Connection;
  db: string;
  /** PostgreSQL only. */
  schema?: string;
  table?: string;
}

export const sideLabel = ({ conn, db, schema, table }: Side) =>
  [conn.name, db, schema, table].filter((p) => p !== undefined).join(".");
