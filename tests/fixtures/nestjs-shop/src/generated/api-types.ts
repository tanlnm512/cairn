// @generated from the API description. DO NOT EDIT.
export interface ApiOrder {
  id: string;
  total: number;
}

export function isApiOrder(value: unknown): value is ApiOrder {
  return typeof value === "object" && value !== null && "id" in value;
}
