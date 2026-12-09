export interface Row {
  [column: string]: unknown;
}

const tables = new Map<string, Row[]>();

export function table(name: string): Row[] {
  let rows = tables.get(name);
  if (!rows) {
    rows = [];
    tables.set(name, rows);
  }
  return rows;
}

let sequence = 0;

export function nextId(): number {
  sequence += 1;
  return sequence;
}
