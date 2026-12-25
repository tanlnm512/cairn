export interface Store<T> {
  get(id: string): T | undefined;
}
