import { capitalize } from "./text";

export class Greeter {
  greet(name: string): string {
    return this.wrap(capitalize(name));
  }

  wrap(text: string): string {
    return "Hello, " + text;
  }
}
