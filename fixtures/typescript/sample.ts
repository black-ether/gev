// Sample TypeScript fixture for rrg tier-1 tests.

import { Parser } from "./parser";

/** A user record. */
export interface User {
  name: string;
  age: number;
}

// A string union type.
export type Status =
  | "active"
  | "idle";

/** Kinds of fruit. */
export enum Fruit {
  Apple = "apple",
  Banana = "banana",
}

export class Store {
  private users: User[] = [];

  add(user: User): void {
    this.users.push(user);
  }
}

export const greet = (name: string): string => {
  return `hello ${name}`;
};
