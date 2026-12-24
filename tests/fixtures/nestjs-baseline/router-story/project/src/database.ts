import { execute } from "sql-driver";

export async function query(statement: string, values: string[]) {
  return execute(statement, values);
}
